//! `EventHandlers` workflows for the Arranger range operations — cut, and the
//! `time-bounds`-vs-selected-clip precedence for the carve/paste family. The
//! operand is resolved in the view; the precedence rule lives here
//! (`080-conventions.md`). See `020-views-and-state.md`, `050-undo-redo.md`.
//!
//! None of these workflows release notes themselves: every edit below queues
//! its own affected track's open notes for release, scoped to exactly the
//! clip(s) it touches, before mutating anything (`Track::release_sounding_notes_for_clip`,
//! `050-undo-redo.md`). A project-wide `NoteLogger` `ReleaseNotes` used to run
//! here instead, which silenced every sounding note on every track for a
//! single-track edit — see `050-undo-redo.md`.

use std::slice;

use undo::Record;

use crate::core::agent::span_label;
use crate::core::input_event::{CLIP_CLIPBOARD_SENTINEL, TimeSelectionRect};
use crate::core::sequencer::{
    CropClipEdit, DeleteInRangeEdit, PasteClipsEdit, PasteLead, QuantizeRangeEdit, QuantizeRefusal,
    TransposeClipsEdit, UndoStep,
};

use super::*;

/// The clip `rect` covers, with its track, when it is the only one and spans
/// exactly the tick range.
fn only_clip_spanning(sequencer: &Sequencer, rect: TimeSelectionRect) -> Option<(usize, Uuid)> {
    let mut covered = sequencer.clip_ids_in(rect);
    let (track_idx, clip_id) = covered.next().filter(|_| covered.next().is_none())?;
    let clip = sequencer.clip_on(track_idx, clip_id)?;
    ((clip.start_tick(), clip.end_tick()) == (rect.start, rect.end)).then_some((track_idx, clip_id))
}

/// The rect over exactly the lead clip, if there is one.
fn lead_clip_rect(sequencer: &Sequencer) -> Option<TimeSelectionRect> {
    let track_idx = sequencer.selected_track_index()?;
    let lead = sequencer.lead_clip()?;
    Some(TimeSelectionRect {
        start: lead.start_tick(),
        end: lead.end_tick(),
        track_start: track_idx,
        track_end: track_idx,
    })
}

/// The three UI buckets a range carve produces — trimmed originals (id kept),
/// new right-hand pieces, and clips cleared whole. Groups the `carve_*` fields
/// of `EditResult::ClipsPasted`/`ClipsUnpasted` so the paste workflows stay
/// under the argument-count lint.
pub(super) struct CarveResult<'a> {
    /// Trimmed originals (ids kept).
    pub updated: &'a [ClipMetadata],
    /// New right-hand pieces.
    pub added: &'a [ClipMetadata],
    /// Clips cleared whole.
    pub removed: &'a [ClipMetadata],
}

impl<'a> CarveResult<'a> {
    /// The buckets, in field order.
    pub(super) fn new(
        updated: &'a [ClipMetadata],
        added: &'a [ClipMetadata],
        removed: &'a [ClipMetadata],
    ) -> Self {
        CarveResult {
            updated,
            added,
            removed,
        }
    }
}

impl CarveResult<'static> {
    /// No carve: the edit's gap was cleared beforehand.
    pub(super) const EMPTY: Self = CarveResult {
        updated: &[],
        added: &[],
        removed: &[],
    };
}

/// The clip under the cursor on the selected track, with that track, if it
/// is one of `candidates` — the "the clip at the cursor becomes the
/// selection" rule a split, a paste and a range move share.
fn cursor_clip_among(sequencer: &Sequencer, candidates: &[ClipMetadata]) -> Option<(usize, Uuid)> {
    let clip_id = sequencer
        .find_selected_track_clip_id_at_cursor()
        .filter(|id| candidates.iter().any(|m| m.clip_id == *id));
    sequencer.selected_track_index().zip(clip_id)
}

impl EventHandlers {
    /// Sends a forward carve's buckets: trimmed originals, new pieces, then
    /// clips cleared whole.
    fn send_carve_ui_events(&self, carve: &CarveResult) {
        self.send_clips_updated_ui_event(carve.updated);
        self.send_clips_added_ui_event(carve.added);
        self.send_clips_removed_ui_event(carve.removed);
    }

    /// Sends an undone carve's buckets: cleared clips reappearing first, then
    /// the restored originals, then the pieces deleted again.
    fn send_uncarve_ui_events(&self, carve: &CarveResult) {
        self.send_clips_added_ui_event(carve.added);
        self.send_clips_updated_ui_event(carve.updated);
        self.send_clips_removed_ui_event(carve.removed);
    }

    /// Selects `selected_track_idx` and, on it, `selected_clip_id` if that
    /// clip is still there, otherwise no lead — what an undo or redo puts
    /// back (`restore_view_workflow`), and a forward edit's rule that the
    /// lead sticks if it survived, whose track is already the selected one.
    /// An undo after the user moved to another track selects the edit's
    /// track again, with no lead if the edit had none; that leaves an armed
    /// performance lane, as any track selection does.
    pub(super) fn reselect_surviving_clip(
        &self,
        sequencer: &mut Sequencer,
        selected_track_idx: Option<usize>,
        selected_clip_id: Option<Uuid>,
    ) {
        let track_moved = selected_track_idx
            .is_some_and(|track_idx| sequencer.selected_track_index() != Some(track_idx));
        let survivor = selected_track_idx
            .zip(selected_clip_id)
            .filter(|&(track_idx, clip_id)| sequencer.clip_on(track_idx, clip_id).is_some());
        if let Some(track_idx) = selected_track_idx.filter(|_| track_moved) {
            self.switch_track_workflow(sequencer, track_idx);
        }
        self.select_clip_workflow(sequencer, survivor);
    }

    /// Forward direction of a split: `updated` is each shrunk original
    /// (left) clip, `added` is each new remainder (right) clip. The cursor
    /// sits exactly on the boundary it split at, which is also where a
    /// user's attention naturally moves next — like Ableton, the right-hand
    /// piece on the current track becomes selected (same cursor-clip
    /// reselection rule as `paste_clips_workflow`).
    pub(super) fn split_clips_workflow(
        &self,
        sequencer: &mut Sequencer,
        updated: &[ClipMetadata],
        added: &[ClipMetadata],
    ) {
        sequencer.reset();

        self.send_clips_updated_ui_event(updated);
        self.send_clips_added_ui_event(added);

        if let Some(cursor_clip) = cursor_clip_among(sequencer, added) {
            self.select_clip_workflow(sequencer, Some(cursor_clip));
        }
    }

    /// Undo of a split: `updated` is each original clip restored to its
    /// pre-split bounds, `removed` is each right-hand piece being deleted.
    /// The selection from before the split goes back with the step
    /// (`restore_view_workflow`), as after every clip edit's undo; so does
    /// every undo workflow below.
    pub(super) fn unsplit_clips_workflow(
        &self,
        sequencer: &mut Sequencer,
        updated: &[ClipMetadata],
        removed: &[ClipMetadata],
    ) {
        sequencer.reset();

        self.send_clips_removed_ui_event(removed);
        self.send_clips_updated_ui_event(updated);
    }

    /// Forward direction of Insert Silence: `split_updated`/`split_added`
    /// mirror `split_clips_workflow`'s handling of a split performed to make
    /// room at the insertion point; `shifted` is every clip that moved right
    /// by the inserted duration. Unlike `split_clips_workflow`, there is no
    /// cursor-follow reselection here — a shifted or split-left clip keeps
    /// its id, so whatever was already selected stays valid and simply
    /// tracks its new position via the `ClipUpdated` events below.
    pub(super) fn insert_silence_workflow(
        &self,
        sequencer: &mut Sequencer,
        shifted: &[ClipMetadata],
        split_updated: &[ClipMetadata],
        split_added: &[ClipMetadata],
    ) {
        sequencer.reset();

        self.send_clips_updated_ui_event(split_updated);
        self.send_clips_added_ui_event(split_added);
        self.send_clips_updated_ui_event(shifted);
    }

    /// Undo of Insert Silence: `shifted` is every clip moved back left,
    /// `split_updated`/`split_removed` mirror `unsplit_clips_workflow`.
    /// Duplicate Time's undo shares it.
    pub(super) fn remove_silence_workflow(
        &self,
        sequencer: &mut Sequencer,
        shifted: &[ClipMetadata],
        split_updated: &[ClipMetadata],
        split_removed: &[ClipMetadata],
    ) {
        sequencer.reset();

        self.send_clips_removed_ui_event(split_removed);
        self.send_clips_updated_ui_event(split_updated);
        self.send_clips_updated_ui_event(shifted);
    }

    /// Forward direction of Ableton-style range delete: `carve.updated` is
    /// each clip trimmed at one edge (id kept), `carve.added` is each new
    /// right-hand piece a range-spanning clip produced, `carve.removed` is
    /// each clip cleared whole. Nothing shifts — a gap is left. Selection
    /// sticks to the pre-delete clip if it survived, otherwise clears. Every
    /// removal now flows through here (or a workflow composing the same
    /// carve) — there is no single-clip removal edit any more.
    pub(super) fn delete_in_range_workflow(
        &self,
        sequencer: &mut Sequencer,
        carve: CarveResult,
        selected_track_idx: Option<usize>,
        selected_clip_id: Option<Uuid>,
    ) {
        sequencer.reset();

        self.reselect_surviving_clip(sequencer, selected_track_idx, selected_clip_id);
        self.send_carve_ui_events(&carve);
    }

    /// Forward direction of "Delete Time" — the opposite of
    /// `insert_silence_workflow`: `carve` mirrors `delete_in_range_workflow`
    /// (the non-rippling carve that clears `[start, end)`), `shifted` is every
    /// clip — pre-existing or freshly carved — that moved left to close the
    /// gap. Selection sticks to the pre-delete clip if it survived (in place
    /// or shifted), otherwise clears, like `delete_in_range_workflow`.
    pub(super) fn delete_time_workflow(
        &self,
        sequencer: &mut Sequencer,
        shifted: &[ClipMetadata],
        carve: CarveResult,
        selected_track_idx: Option<usize>,
        selected_clip_id: Option<Uuid>,
    ) {
        sequencer.reset();

        self.reselect_surviving_clip(sequencer, selected_track_idx, selected_clip_id);
        self.send_carve_ui_events(&carve);
        self.send_clips_updated_ui_event(shifted);
    }

    /// Undo of Delete Time: `shifted` is every clip moved back right, `carve`
    /// mirrors `restore_range_workflow` (the carve unwinding — cleared
    /// material reappearing, trimmed clips restored, the carve's boundary
    /// piece deleted again).
    pub(super) fn restore_time_workflow(
        &self,
        sequencer: &mut Sequencer,
        shifted: &[ClipMetadata],
        carve: CarveResult,
    ) {
        sequencer.reset();

        self.send_clips_updated_ui_event(shifted);
        self.send_uncarve_ui_events(&carve);
    }

    /// Forward direction of "mute the time selection" (`M`): `updated` is
    /// each clip that changed in place (a split-trimmed original, id kept, or
    /// a pre-existing interior clip whose mute flag flipped), `added` is each
    /// new split-created piece (already carrying its final mute state).
    /// Nothing is removed and the selection is untouched — every affected
    /// clip keeps its id (or, for new pieces, is simply not the selection).
    pub(super) fn mute_in_range_workflow(
        &self,
        sequencer: &mut Sequencer,
        updated: &[ClipMetadata],
        added: &[ClipMetadata],
    ) {
        sequencer.reset();

        self.send_clips_updated_ui_event(updated);
        self.send_clips_added_ui_event(added);
    }

    /// Undo of "mute the time selection": `updated` is each trimmed clip
    /// restored to full bounds (mute flag already restored beforehand),
    /// `removed` is each split-created piece being deleted again.
    pub(super) fn unmute_in_range_workflow(
        &self,
        sequencer: &mut Sequencer,
        updated: &[ClipMetadata],
        removed: &[ClipMetadata],
    ) {
        sequencer.reset();

        self.send_clips_updated_ui_event(updated);
        self.send_clips_removed_ui_event(removed);
    }

    /// `Q` in the arranger (`SequencerCommand::QuantizeRange`): quantizes the
    /// notes starting in the marquee, on its tracks, or with no marquee
    /// spanning time every note of the lead clip, a take just captured
    /// included. The footer says what was quantized, or why nothing was
    /// (`070-quantization.md`).
    pub(super) fn quantize_range_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        marquee: Option<TimeSelectionRect>,
    ) {
        let marquee = marquee.filter(TimeSelectionRect::has_tick_range);
        let Some(rect) = marquee.or_else(|| lead_clip_rect(sequencer)) else {
            self.send_status_ui_event("No clip at the cursor to quantize".to_owned());
            return;
        };
        let edit = match QuantizeRangeEdit::from_rect(sequencer, rect) {
            Ok(edit) => edit,
            Err(refusal) => {
                let message = match refusal {
                    QuantizeRefusal::OnGrid => "Already on the grid",
                    QuantizeRefusal::NoNotes if marquee.is_some() => "No notes in the marquee",
                    QuantizeRefusal::NoNotes => "No notes in the clip at the cursor",
                };
                self.send_status_ui_event(message.to_owned());
                return;
            }
        };
        if self.record_edit(sequencer, undo_record, Some(edit)) {
            let message = if marquee.is_some() {
                let span = span_label(rect.start, rect.end, sequencer.meter());
                format!("Quantized {span}")
            } else {
                "Quantized the clip at the cursor".to_owned()
            };
            self.send_status_ui_event(message);
        }
    }

    /// The arranger's `⌘J` (`SequencerCommand::MergeClips`): one merged clip
    /// per marqueed track. With no marquee spanning time there is nothing to
    /// merge and it crops the lead clip; a marquee over exactly one clip
    /// crops that one, lead or not (a marquee drawn right to left leaves the
    /// cursor on the clip's end, outside it).
    pub(super) fn merge_clips_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        marquee: Option<TimeSelectionRect>,
    ) {
        let Some(rect) = marquee.filter(TimeSelectionRect::has_tick_range) else {
            self.crop_lead_clip_workflow(sequencer, undo_record);
            return;
        };
        if let Some(clip) = only_clip_spanning(sequencer, rect) {
            self.crop_clip_workflow(sequencer, undo_record, clip);
        } else {
            let edit = PasteClipsEdit::merging(sequencer, rect);
            self.record_edit(sequencer, undo_record, edit);
        }
    }

    /// `⌘J` in the clip view (`SequencerCommand::CropClip`), and in the
    /// arranger with no marquee: crops the lead clip to its window.
    pub(super) fn crop_lead_clip_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
    ) {
        let lead = sequencer
            .selected_track_index()
            .zip(sequencer.selected_clip_id());
        match lead {
            Some(clip) => self.crop_clip_workflow(sequencer, undo_record, clip),
            None => self.send_status_ui_event("No clip at the cursor to crop".to_owned()),
        }
    }

    /// Crops a clip, given with its track, to its window. The footer says so,
    /// or that nothing changed: the arranger doesn't show what a window
    /// hides.
    fn crop_clip_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        (track_idx, clip_id): (usize, Uuid),
    ) {
        let edit = CropClipEdit::new(sequencer, track_idx, clip_id);
        let message = if self.record_edit(sequencer, undo_record, edit) {
            "Cropped the clip to its window"
        } else {
            "Nothing outside the clip's window to crop"
        };
        self.send_status_ui_event(message.to_owned());
    }

    /// `⌥↑`/`⌥↓` over a marquee (`SequencerCommand::TransposeClips`): moves
    /// every note in the clips it covers whole as one undo step, and the
    /// footer names the span and the step, or why the press was refused
    /// (`archive/500-marquee-transpose.md` decision 7). The marquee stays, so
    /// presses chain.
    pub(super) fn transpose_clips_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        rect: TimeSelectionRect,
        semitones: i32,
    ) {
        let edit = match TransposeClipsEdit::from_marquee(sequencer, rect, semitones) {
            Ok(edit) => edit,
            Err(refusal) => {
                self.send_status_ui_event(refusal.message().to_owned());
                return;
            }
        };
        if self.record_edit(sequencer, undo_record, Some(edit)) {
            let span = span_label(rect.start, rect.end, sequencer.meter());
            let step = transpose_step_label(semitones);
            self.send_status_ui_event(format!("Transposed {span} {step}"));
        }
    }

    /// A marquee transpose or the arranger's quantize, its undo or its redo
    /// (`EditResult::ClipNotesChanged`): re-seeks, updates each clip's
    /// thumbnail, and refreshes the clip view if it shows one of them. The
    /// event selections are untouched.
    pub(super) fn clip_notes_changed_workflow(
        &self,
        sequencer: &mut Sequencer,
        clips: &[ClipMetadata],
    ) {
        sequencer.reset();
        self.send_clips_updated_ui_event(clips);
        if clips
            .iter()
            .any(|clip| sequencer.selected_clip_id() == Some(clip.clip_id))
        {
            self.sync_clip_post_edit_workflow(sequencer);
            // The refreshed notes come unselected.
            if let Some(clip) = sequencer.selected_clip() {
                self.send_events_selected_ui_event(clip.selected_event_ids());
            }
        }
    }

    /// Forward direction of a clip paste (`⌘V`): `pasted` is every clip added
    /// at the paste anchor; `carve` mirrors `delete_in_range_workflow`
    /// (existing material cleared to make room). `lead` picks the selection:
    /// the pasted clip under the cursor on the selected track (same
    /// cursor-clip reselection rule as `split_clips_workflow`; if none, the
    /// selection clears), a clip the edit names (Merge Clips, wherever the
    /// cursor sits), a named clip selected as its span (the MIDI clip
    /// import, landing like a dropped band drag — `select_clip_span_workflow`),
    /// a pasted block selected as a moved one is (the ⌥-drag copy and the
    /// Duplicates — `select_range_workflow`), or the lead left as it was (the agent
    /// bridge's writes).
    pub(super) fn paste_clips_workflow(
        &self,
        sequencer: &mut Sequencer,
        carve: CarveResult,
        pasted: &[ClipMetadata],
        lead: PasteLead,
    ) {
        sequencer.reset();

        self.send_carve_ui_events(&carve);
        self.send_clips_added_ui_event(pasted);

        match lead {
            PasteLead::CursorRule => {
                let clip_to_select = cursor_clip_among(sequencer, pasted);
                self.select_clip_workflow(sequencer, clip_to_select);
            }
            PasteLead::Clip { track_idx, clip_id } => {
                self.select_clip_workflow(sequencer, Some((track_idx, clip_id)));
            }
            PasteLead::ClipSpan { track_idx, clip_id } => {
                self.select_clip_span_workflow(sequencer, track_idx, clip_id);
            }
            PasteLead::Range(rect) => {
                // Cleared first, as for a move, so the reselect is a real
                // state change.
                self.clear_clip_selection_workflow(sequencer);
                self.select_range_workflow(sequencer, rect, pasted);
            }
            PasteLead::KeepSelection => {
                let (track_idx, clip_id) = (
                    sequencer.selected_track_index(),
                    sequencer.selected_clip_id(),
                );
                self.reselect_surviving_clip(sequencer, track_idx, clip_id);
            }
        }
    }

    /// Undo of a clip paste: `unpasted` is every pasted clip being removed;
    /// `carve` mirrors `restore_range_workflow` (carved material coming back).
    pub(super) fn unpaste_clips_workflow(
        &self,
        sequencer: &mut Sequencer,
        carve: CarveResult,
        unpasted: &[ClipMetadata],
    ) {
        sequencer.reset();

        self.send_clips_removed_ui_event(unpasted);
        self.send_uncarve_ui_events(&carve);
    }

    /// Forward direction of a clip move (the arranger band drag): `from` is
    /// the clip where it was lifted from, `to` the same clip (same id) at its
    /// destination; `carve` mirrors `paste_clips_workflow`'s buckets. Always a
    /// remove + add, even on the same track — clip shapes are keyed by
    /// `(track_idx, clip_id)` and `update_clip_shape` can't change lanes. The
    /// clip selection is cleared *first* so the reselect inside
    /// `select_clip_span_workflow` is a real state change on an unchanged id
    /// (model-only — nothing renders the lead clip). That final step leaves
    /// the clip exactly as a fresh band press would: cursor on its start,
    /// selected, its span marqueed.
    pub(super) fn move_clip_workflow(
        &self,
        sequencer: &mut Sequencer,
        from: &ClipMetadata,
        to: &ClipMetadata,
        carve: CarveResult,
    ) {
        sequencer.reset();
        self.clear_clip_selection_workflow(sequencer);

        self.send_clips_removed_ui_event(slice::from_ref(from));
        self.send_carve_ui_events(&carve);
        self.send_clips_added_ui_event(slice::from_ref(to));

        self.select_clip_span_workflow(sequencer, to.track_idx, to.clip_id);
    }

    /// Undo of a clip move: `from` is the clip at the destination it is being
    /// lifted from, `to` the clip back at its original position; `carve`
    /// mirrors `unpaste_clips_workflow`'s buckets (carved originals coming
    /// back). Same remove + add shape as `move_clip_workflow`, on the
    /// restored position.
    pub(super) fn unmove_clip_workflow(
        &self,
        sequencer: &mut Sequencer,
        from: &ClipMetadata,
        to: &ClipMetadata,
        carve: CarveResult,
    ) {
        sequencer.reset();

        self.send_clips_removed_ui_event(slice::from_ref(from));
        self.send_uncarve_ui_events(&carve);
        self.send_clips_added_ui_event(slice::from_ref(to));
    }

    /// Forward direction of a marquee move (the band drag started inside an
    /// active marquee): `moved_from`/`moved_to` are every piece at its
    /// source / destination, `split_updated`/`split_added` the source clips'
    /// pre-move split (sent like `split_clips_workflow` does, before the
    /// carve), `carve` mirrors `paste_clips_workflow`'s buckets. Same
    /// clear-first + remove + add shape as `move_clip_workflow`, for N
    /// pieces, then `select_range_workflow` puts the marquee on
    /// `new_selection` so the block stays selected where it landed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn move_range_workflow(
        &self,
        sequencer: &mut Sequencer,
        moved_from: &[ClipMetadata],
        moved_to: &[ClipMetadata],
        split_updated: &[ClipMetadata],
        split_added: &[ClipMetadata],
        carve: CarveResult,
        new_selection: TimeSelectionRect,
    ) {
        sequencer.reset();
        self.clear_clip_selection_workflow(sequencer);

        self.send_clips_removed_ui_event(moved_from);
        self.send_clips_updated_ui_event(split_updated);
        self.send_clips_added_ui_event(split_added);
        self.send_carve_ui_events(&carve);
        self.send_clips_added_ui_event(moved_to);

        self.select_range_workflow(sequencer, new_selection, moved_to);
    }

    /// Undo of a marquee move: `unmoved` is every piece at the destination
    /// it is leaving, `restored` every source clip back at its pre-move
    /// bounds (`ClipAdded`'s add-or-replace covers a leftover shape the UI
    /// still has and one that left with its piece alike), `split_removed`
    /// the right-hand leftovers deleted again, `carve` mirrors
    /// `unpaste_clips_workflow`'s buckets.
    pub(super) fn unmove_range_workflow(
        &self,
        sequencer: &mut Sequencer,
        unmoved: &[ClipMetadata],
        restored: &[ClipMetadata],
        split_removed: &[ClipMetadata],
        carve: CarveResult,
    ) {
        sequencer.reset();

        self.send_clips_removed_ui_event(unmoved);
        self.send_uncarve_ui_events(&carve);
        self.send_clips_removed_ui_event(split_removed);
        self.send_clips_added_ui_event(restored);
    }

    /// The marquee-block equivalent of `select_clip_span_workflow`: cursor
    /// to `rect.start`, `rect.track_start` selected, the clip under the
    /// cursor there selected if it is one of `candidates` (the moved pieces —
    /// same "the clip at the cursor becomes the selection" rule as
    /// `paste_clips_workflow`), then the marquee set to
    /// `rect` — sent last so the `TimeSelectionSet` handler re-latches
    /// the cursor and track it just moved (`020-views-and-state.md`).
    fn select_range_workflow(
        &self,
        sequencer: &mut Sequencer,
        rect: TimeSelectionRect,
        candidates: &[ClipMetadata],
    ) {
        sequencer.set_cursor_tick(rect.start);
        self.select_track_workflow(sequencer, rect.track_start);
        let clip_to_select = cursor_clip_among(sequencer, candidates);
        self.select_clip_workflow(sequencer, clip_to_select);

        self.set_marquee_workflow(sequencer, rect);
    }

    /// Undo of a range delete: `carve.added` is each cleared clip
    /// reappearing, `carve.updated` is each trimmed clip restored to full
    /// bounds, `carve.removed` is each right-hand piece being deleted again.
    pub(super) fn restore_range_workflow(&self, sequencer: &mut Sequencer, carve: CarveResult) {
        sequencer.reset();

        self.send_uncarve_ui_events(&carve);
    }

    /// Carves the marquee rectangle out of the marqueed tracks
    /// (`DeleteInRangeEdit::from_track_span`), undoably — `Delete`/`Backspace`,
    /// and the delete half of `cut_clips_scoped_workflow`. Marquee-only: there
    /// is no selected-clip fallback.
    pub(super) fn delete_rect_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        rect: TimeSelectionRect,
    ) {
        let edit = DeleteInRangeEdit::from_track_span(
            sequencer,
            rect.track_start,
            rect.track_end,
            rect.start,
            rect.end,
        );
        self.record_edit(sequencer, undo_record, edit);
    }

    /// Cut (`Shift+⌘+X`): fill the session clipboard exactly like
    /// `CopyClips` (non-undoable), then carve
    /// `[start, end)` out across all tracks (`DeleteInRangeEdit`, the same
    /// carve `Delete`/`Backspace` use) so undo restores it. Marquee-only,
    /// like `Delete`/`Backspace`: there is no selected-clip fallback — the
    /// view never sends this without a time selection.
    pub(super) fn cut_clips_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        start: i32,
        end: i32,
    ) {
        sequencer.copy_clips_to_clipboard(start, end);
        self.prime_os_clipboard_for_clips(sequencer);

        self.record_edit(
            sequencer,
            undo_record,
            DeleteInRangeEdit::from_time_range(sequencer, start, end),
        );
    }

    /// Cut, scoped to the marquee rectangle — the plain `⌘+X` binding
    /// (distinct from `cut_clips_workflow`, `Shift+⌘+X`'s all-track
    /// sibling that bypasses the marquee's track range). Same copy-then-delete
    /// shape, the delete being `delete_rect_workflow` — exactly what
    /// `Delete`/`Backspace` do. Marquee-only, no selected-clip fallback.
    pub(super) fn cut_clips_scoped_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        rect: TimeSelectionRect,
    ) {
        sequencer.copy_clips_scoped_to_clipboard(rect);
        self.prime_os_clipboard_for_clips(sequencer);

        self.delete_rect_workflow(sequencer, undo_record, rect);
    }

    /// After a copy/cut fills `Sequencer::clip_clipboard`, prime the OS
    /// clipboard ([`prime_os_clipboard`](Self::prime_os_clipboard)).
    pub(super) fn prime_os_clipboard_for_clips(&self, sequencer: &Sequencer) {
        if sequencer.clip_clipboard().is_some() {
            self.prime_os_clipboard();
        }
    }

    /// After a copy fills the clip or note clipboard, prime the OS text
    /// clipboard with `CLIP_CLIPBOARD_SENTINEL` so the next ⌘+V reliably
    /// fires `egui::Event::Paste` (egui-winit only emits it when the OS
    /// clipboard holds non-empty text). The real payload stays in memory. Same
    /// cross-thread wake pattern as `110-performance-lane.md`.
    pub(super) fn prime_os_clipboard(&self) {
        if let Some(ctx) = self.repaint_ctx.get() {
            ctx.copy_text(CLIP_CLIPBOARD_SENTINEL.to_owned());
            ctx.request_repaint();
        }
    }
}

/// How far a marquee transpose moved, as the footer says it: "up a
/// semitone", "down an octave", or "up 3 semitones" for any other step.
fn transpose_step_label(semitones: i32) -> String {
    let direction = if semitones < 0 { "down" } else { "up" };
    match semitones.unsigned_abs() {
        1 => format!("{direction} a semitone"),
        12 => format!("{direction} an octave"),
        n => format!("{direction} {n} semitones"),
    }
}
