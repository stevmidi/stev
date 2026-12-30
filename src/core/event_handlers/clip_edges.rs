//! `EventHandlers` workflows for moving one clip's edges through
//! `ResizeClipEdit` — the arranger edge drag, the clip view's window band
//! drag (`archive/290-framing-a-take.md`) and `[`/`]` in both views — and
//! for fitting the tempo to a clip with Enter
//! (`220-capture-without-pending-view.md`, `050-undo-redo.md`). An edit never
//! moves the playhead, and moves the loop region in one case only: with the
//! edited clip, when the loop lay exactly on it or the clip is its section's
//! only one (`clip_resized_workflow`).

use undo::Record;

use crate::core::sequencer::{
    EdgeTarget, ResizeClipEdit, RetimeClipEdit, RetimeRefusal, SequencerEdit, UndoStep, top_step,
};
use crate::models::clip::{ClipBounds, ClipEdge, EventSpaceRetime};

use super::*;

/// `edit` as the next step of its drag, when the newest undo step is an
/// earlier one ([`ResizeClipEdit::continuing`]).
fn next_drag_step(undo_record: &Record<UndoStep>, edit: ResizeClipEdit) -> ResizeClipEdit {
    match top_step(undo_record).map(UndoStep::sequencer_edit) {
        Some(SequencerEdit::ResizeClip(previous)) => edit.continuing(previous),
        _ => edit,
    }
}

impl EventHandlers {
    /// One step of the arranger edge drag: trims the selected clip's `edge`
    /// to `target_tick`, recorded under `drag_id` so the whole drag merges
    /// into one undo step. With `tied` clips (a drag over a marquee, fixed at
    /// the press) their edges move together by the same delta, as one edit.
    pub(super) fn drag_clip_edge_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        edge: ClipEdge,
        target_tick: i32,
        drag_id: u64,
        tied: &[(usize, Uuid)],
    ) {
        if !tied.is_empty() {
            let edit = ResizeClipEdit::for_tied_edges(sequencer, tied, edge, target_tick, drag_id)
                .map(|edit| next_drag_step(undo_record, edit));
            self.record_edit(sequencer, undo_record, edit);
            return;
        }
        let Some(clip_id) = sequencer.selected_clip_id() else {
            return;
        };
        let after = match edge {
            ClipEdge::Start => sequencer.clip_start_trimmed_to(clip_id, target_tick),
            ClipEdge::End => sequencer.clip_end_trimmed_to(clip_id, target_tick),
        };
        self.resize_clip_workflow(sequencer, undo_record, clip_id, after, Some(drag_id));
    }

    /// The clip view's window band drag, released: moves the lead clip's
    /// window `edge` to the event tick `tick`
    /// (`Sequencer::selected_clip_marker_at`) — the start as `[` does,
    /// the end as `]` — as one undo step. The drag before it was a view-local
    /// preview, so nothing is committed until the release.
    pub(super) fn window_edge_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        edge: ClipEdge,
        tick: i32,
    ) {
        let Some(EdgeTarget { clip_id, bounds }) = sequencer.selected_clip_marker_at(edge, tick)
        else {
            return;
        };
        self.resize_clip_workflow(sequencer, undo_record, clip_id, Some(bounds), None);
    }

    /// `[`/`]`: moves `edge` to the cursor, playing or not
    /// (`Sequencer::clip_edge_target`). In the arranger it trims the clip
    /// the arranger cursor is inside, or the nearest one on that side, and then
    /// re-syncs the lead clip to the cursor, since a `[` that grew a clip
    /// back to the cursor puts the cursor on it. In the clip view it sets the
    /// lead clip's start/end marker at the clip cursor. Anywhere else a no-op.
    pub(super) fn clip_edge_to_cursor_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        edge: ClipEdge,
    ) {
        let in_clip_view = self.view_state().is_clip_view();
        let Some(EdgeTarget {
            clip_id,
            bounds: target,
        }) = sequencer.clip_edge_target(edge, in_clip_view)
        else {
            return;
        };
        self.resize_clip_workflow(sequencer, undo_record, clip_id, Some(target), None);

        if !in_clip_view {
            self.sync_clip_selection_to_cursor_workflow(sequencer);
        }
    }

    /// Enter (`SequencerCommand::FitTempo`): fits the live section's tempo
    /// to its only clip (`RetimeClipEdit`, undoable), so its length becomes
    /// whole bars; with no section markers, the project's only clip. In a
    /// section of several, the clip trimmed off whole bars gets a section of
    /// its own at the fitted tempo (`archive/740-tempo-sections.md` decision 13). Nothing
    /// is stored about it: the edit decides from what's there — a no-op when
    /// the clip is already whole bars from a bar line. Works while playing:
    /// the edit moves the playhead with the retimed notes, so the pass plays
    /// on in phase (`Sequencer::retime_clip_events`).
    /// Refused in the footer when the fitted tempo is outside the app's range
    /// (issue #42), the clip would run past the next section marker, or it
    /// can't have a section of its own.
    pub(super) fn fit_tempo_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
    ) {
        let edit = RetimeClipEdit::fit_tempo(sequencer);
        self.record_retime(sequencer, undo_record, edit);
    }

    /// `⌥=`/`⌥-` (`SequencerCommand::RescaleSelectedClipTempo`): stretches the
    /// selected clip `direction` bars longer/shorter, retiming its notes and,
    /// for its section's only clip, that section's tempo (`RetimeClipEdit`, undoable —
    /// the tempo with it). A no-op on a one-bar clip shrinking; refused in
    /// the footer when the tempo would leave the app's range (issue #42) or
    /// the clip would run past the next section marker.
    pub(super) fn rescale_selected_clip_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        direction: i32,
    ) {
        let edit = RetimeClipEdit::rescale_selected(sequencer, direction);
        self.record_retime(sequencer, undo_record, edit);
    }

    /// Records a retime, or puts its refusal in the footer.
    fn record_retime(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        edit: Result<Option<impl Into<SequencerEdit>>, RetimeRefusal>,
    ) {
        match edit {
            Ok(edit) => {
                self.record_edit(sequencer, undo_record, edit);
            }
            Err(refusal) => self.send_status_ui_event(refusal.message()),
        }
    }

    /// Records a `ResizeClipEdit` moving `clip_id` (selected track) to
    /// `after` and fans out its result. A no-op when `after` is `None` or
    /// unchanged.
    fn resize_clip_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        clip_id: Uuid,
        after: Option<ClipBounds>,
        drag_id: Option<u64>,
    ) {
        let edit = after
            .and_then(|after| ResizeClipEdit::for_clip(sequencer, clip_id, after, drag_id))
            .map(|edit| next_drag_step(undo_record, edit));
        self.record_edit(sequencer, undo_record, edit);
    }

    /// A clip's edges moved (`EditResult::ClipResized`, either direction — an
    /// edge drag, `[`/`]`, Enter's tempo fit, `⌥=`/`⌥-`, their undo/redo): updates its
    /// shape and thumbnail and refreshes the open clip view's notes. A
    /// playing clip was re-seeked in place by the edit itself — at the same
    /// playhead for an edge edit, at the playhead moved with the notes for a
    /// retime of the only clip (`Sequencer::retime_clip_events`). The loop
    /// follows the clip when it lay exactly on it before the edit (`was`, its
    /// span then, `None` when a drag began with the loop elsewhere), and a section's only clip always has it: its end can be
    /// judged against the wrap while shaping it, before Enter sets the tempo
    /// (`archive/740-tempo-sections.md` decisions 5 and 13). A loop switched off
    /// stays off, and a playhead left past the new loop end runs on. It is
    /// the one exception to "edits never move the transport"
    /// (`220-capture-without-pending-view.md`); the `SetRegion` also realigns
    /// the clock onto the playhead.
    pub(super) fn clip_resized_workflow(
        &self,
        sequencer: &mut Sequencer,
        clip: ClipMetadata,
        was: Option<(i32, i32)>,
        retime: Option<EventSpaceRetime>,
    ) {
        let looped = was == Some((sequencer.region_start(), sequencer.region_end()));
        let span = sequencer
            .clip_on(clip.track_idx, clip.clip_id)
            .filter(|clip| looped || sequencer.is_alone_in_its_section(clip))
            .map(|clip| clip.bounds().span());
        if let Some((start, end)) = span {
            // The region is written here as well as by the command, so the
            // next step of a drag, which may be handled before it, finds the
            // loop on the clip.
            sequencer.set_global_region(start, end);
            self.send_transport(TransportCommand::SetRegion {
                start: Some(start),
                end: Some(end),
            });
        } else if retime.is_some() && sequencer.is_running() {
            // A retime may have moved the playhead with the notes: the loop
            // stays, and the clock is realigned onto it all the same (`150`).
            self.send_transport(TransportCommand::SetRegion {
                start: None,
                end: None,
            });
        }
        let clip_id = clip.clip_id;
        self.ui_event_tx.send(UiEvent::ClipUpdated { clip }).ok();
        // Refresh the open clip view's notes before sending the retime, so
        // the view maps its framing onto them (`UiEvent::ClipRetimed`).
        self.sync_clip_post_edit_workflow(sequencer);
        if let Some(retime) = retime {
            self.ui_event_tx
                .send(UiEvent::ClipRetimed { clip_id, retime })
                .ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use undo::Record;

    use crate::core::event_handlers::test_harness::{
        Harness, add_clip, harness, run_command as run, statuses,
    };
    use crate::core::sequencer::SequencerCommand;
    use crate::core::sequencer::test_support::set_sections;
    use crate::core::time::{self, Meter};
    use crate::core::transport::TransportCommand;
    use crate::core::view_state::ViewState;
    use crate::models::clip::ClipEdge;

    /// A running transport looping exactly over a one-bar clip at bar 1,
    /// the playhead three quarters through it, the clip the lead clip, the
    /// clip view focused — the setting where an edit is most tempted to
    /// touch the transport.
    fn playing_a_looped_clip() -> Harness {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = harness();
        add_clip(&mut h.sequencer, 0);
        h.handlers
            .sync_clip_selection_to_cursor_workflow(&mut h.sequencer);
        let clip_len = window_length(&h);
        h.region.0.store(0, Ordering::Relaxed);
        h.region.1.store(clip_len, Ordering::Relaxed);
        h.running.store(true, Ordering::Relaxed);
        h.playback_tick.store(clip_len * 3 / 4, Ordering::Relaxed);
        h.handlers.set_view_state(ViewState::Clip);
        assert!(clip_len <= bar);
        h
    }

    /// The lead clip's window length.
    fn window_length(h: &Harness) -> i32 {
        h.sequencer.selected_clip().unwrap().region_length()
    }

    /// The loop region each `SetRegion` the handlers sent set, and whether
    /// they sent anything else to the transport.
    fn loop_moves(h: &Harness) -> (Vec<(i32, i32)>, bool) {
        let mut spans = Vec::new();
        let mut other = false;
        for cmd in h.transport_commands.try_iter() {
            match cmd {
                TransportCommand::SetRegion {
                    start: Some(start),
                    end: Some(end),
                } => spans.push((start, end)),
                _ => other = true,
            }
        }
        (spans, other)
    }

    /// While the project has one clip the loop is that clip (`220`): an end
    /// pulled in behind the playhead, an edge drag, and Enter's tempo fit
    /// while playing each move the loop to the clip's new span — and do
    /// nothing else to the transport. (Enter's in-phase playhead is moved by
    /// the edit, `retime_clip.rs`, not by a transport command.)
    #[test]
    fn the_only_clip_keeps_the_loop_on_it_and_sends_nothing_else() {
        let mut h = playing_a_looped_clip();
        let mut record = Record::new();
        let span = |h: &Harness| {
            let start = h.sequencer.tracks()[0].clips()[0].start_tick();
            (start, h.sequencer.tracks()[0].clips()[0].end_tick())
        };

        // `]` behind the playhead at 1440 (the project's only clip: exact).
        let start = h.sequencer.selected_clip_region_start().unwrap();
        h.sequencer.set_selected_clip_cursor_tick(start + 1200);
        run(
            &mut h,
            &mut record,
            SequencerCommand::SetClipEdgeToCursor(ClipEdge::End),
        );
        assert_eq!(window_length(&h), 1200);
        assert_eq!(loop_moves(&h), (vec![span(&h)], false));

        // An arranger-style edge drag step.
        run(
            &mut h,
            &mut record,
            SequencerCommand::ResizeSelectedClipRegionEnd {
                target_tick: 1100,
                drag_id: 1,
                tied: Vec::new(),
            },
        );
        assert_eq!(loop_moves(&h), (vec![span(&h)], false));

        // Enter: fits the tempo to the only clip, while playing.
        let tempo_before = h.sequencer.tempo_us();
        run(&mut h, &mut record, SequencerCommand::FitTempo);
        assert_ne!(h.sequencer.tempo_us(), tempo_before, "the fit happened");
        assert_eq!(loop_moves(&h), (vec![span(&h)], false));
    }

    /// With more than one clip and the loop elsewhere no edit touches the
    /// transport at all: the loop stays where the user put it.
    #[test]
    fn with_two_clips_an_edge_edit_sends_nothing_to_the_transport() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        h.region.1.store(bar * 4, Ordering::Relaxed);
        add_clip(&mut h.sequencer, bar * 8);
        let mut record = Record::new();

        let start = h.sequencer.selected_clip_region_start().unwrap();
        h.sequencer.set_selected_clip_cursor_tick(start + 1200);
        run(
            &mut h,
            &mut record,
            SequencerCommand::SetClipEdgeToCursor(ClipEdge::End),
        );

        assert_eq!(record.len(), 1, "the edit happened");
        assert_eq!(h.transport_commands.try_iter().count(), 0);
    }

    /// With a second clip and none under or ending at the cursor, Enter is a
    /// no-op, stored nowhere and recorded nowhere.
    #[test]
    fn enter_does_nothing_with_more_than_one_clip_and_none_shaped() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = harness();
        add_clip(&mut h.sequencer, 0);
        add_clip(&mut h.sequencer, bar * 4);
        let mut record = Record::new();
        let tempo_before = h.sequencer.tempo_us();

        run(&mut h, &mut record, SequencerCommand::FitTempo);

        assert_eq!(h.sequencer.tempo_us(), tempo_before);
        assert_eq!(record.len(), 0);
    }

    /// Regression (issue #42): a retime that would leave the app's tempo
    /// range is refused in the footer, recorded nowhere, and leaves the clip
    /// and the tempo as they were. `⌥=` on the only clip, half a bar at 120
    /// BPM, would make it 1½ bars at 360.
    #[test]
    fn a_retime_past_the_tempo_range_is_refused_in_the_footer() {
        let mut h = harness();
        add_clip(&mut h.sequencer, 0);
        h.handlers
            .sync_clip_selection_to_cursor_workflow(&mut h.sequencer);
        h.sequencer.set_tempo(time::bpm_to_tempo_us(120));
        let mut record = Record::new();
        let tempo_before = h.sequencer.tempo_us();
        let length_before = window_length(&h);

        run(
            &mut h,
            &mut record,
            SequencerCommand::RescaleSelectedClipTempo(1),
        );

        assert_eq!(record.len(), 0);
        assert_eq!(h.sequencer.tempo_us(), tempo_before);
        assert_eq!(window_length(&h), length_before);
        assert_eq!(
            statuses(&h),
            vec!["That would set 360.00 BPM; tempos run 20–300 BPM".to_owned()]
        );
    }

    /// A window band drag released at event tick `tick`.
    fn band_drag(edge: ClipEdge, tick: i32) -> SequencerCommand {
        SequencerCommand::SetClipWindowEdge { edge, tick }
    }

    /// The lead clip's `(start_tick, region_start, region_end)`.
    fn lead_bounds(h: &Harness) -> (i32, i32, i32) {
        let clip = h.sequencer.selected_clip().unwrap();
        (
            clip.start_tick(),
            clip.region().start(),
            clip.region().end(),
        )
    }

    /// The start handle is clip-view `[`: dragged to a tick, the window
    /// starts where `[` at a cursor on that tick starts it, the end and the
    /// clip's place in the arrangement stay.
    #[test]
    fn a_band_start_drag_is_the_start_marker() {
        let mut by_key = playing_a_looped_clip();
        let mut by_band = playing_a_looped_clip();
        let mut record = Record::new();

        by_key.sequencer.set_selected_clip_cursor_tick(480);
        run(
            &mut by_key,
            &mut record,
            SequencerCommand::SetClipEdgeToCursor(ClipEdge::Start),
        );
        run(
            &mut by_band,
            &mut Record::new(),
            band_drag(ClipEdge::Start, 480),
        );

        assert_eq!(lead_bounds(&by_band), (0, 480, 1920));
        assert_eq!(lead_bounds(&by_band), lead_bounds(&by_key));
    }

    /// A click in the room a shortened clip left on screen puts the clip
    /// cursor there, so `]` makes the clip longer again: a bar past its end
    /// at a time, as the end handle does, and no further than the next clip
    /// (found 2026-12-30: the cursor stopped at the clip's end, and `]`
    /// could only shorten).
    #[test]
    fn a_click_past_the_end_lets_the_end_marker_lengthen_the_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        let mut record = Record::new();
        let mut end_at_click = |h: &mut Harness, tick| {
            run(
                h,
                &mut record,
                SequencerCommand::CommitClipClickByTicks(tick),
            );
            let to_cursor = SequencerCommand::SetClipEdgeToCursor(ClipEdge::End);
            run(h, &mut record, to_cursor);
            lead_bounds(h)
        };

        assert_eq!(end_at_click(&mut h, 1200), (0, 0, 1200));
        assert_eq!(end_at_click(&mut h, 1920), (0, 0, 1920), "back again");
        assert_eq!(end_at_click(&mut h, bar * 9), (0, 0, 1920 + bar));

        add_clip(&mut h.sequencer, bar * 2);
        assert_eq!(end_at_click(&mut h, bar * 9), (0, 0, bar * 2), "the room");
        assert_eq!(end_at_click(&mut h, bar * 9), (0, 0, bar * 2), "none left");
    }

    /// The room past the end is a click's alone (`220` § Reach): with the
    /// cursor put there the clip's reach, which the view scrolls and zooms
    /// out over, still ends with the clip, and the keys take the cursor no
    /// further out, nor there from inside the clip.
    #[test]
    fn a_click_past_the_end_leaves_the_reach_and_the_keys_at_the_end() {
        let mut h = playing_a_looped_clip();
        let mut record = Record::new();
        let cursor = |h: &Harness| h.sequencer.selected_clip_cursor_tick().unwrap();
        let reach = |h: &Harness| {
            let clip = h.sequencer.selected_clip().unwrap();
            clip.reach(Meter::FOUR_FOUR)
        };
        let (_, start, end) = lead_bounds(&h);
        assert_eq!(reach(&h), (start, end), "nothing kept outside the clip");
        let step = |step_ticks| SequencerCommand::NudgeClipCursorByGrid { step_ticks };

        run(&mut h, &mut record, SequencerCommand::MoveClipCursorToEnd);
        run(&mut h, &mut record, step(480));
        assert_eq!(cursor(&h), end, "→ stops at the end");
        run(&mut h, &mut record, SequencerCommand::NudgeClipCursor(480));
        assert_eq!(cursor(&h), end, "⇧→ too");

        let click = SequencerCommand::CommitClipClickByTicks(end + 960);
        run(&mut h, &mut record, click);
        assert_eq!(cursor(&h), end + 960);
        assert_eq!(reach(&h), (start, end), "no room to scroll or zoom into");
        assert_eq!(lead_bounds(&h), (0, start, end), "the clip is as it was");
        run(&mut h, &mut record, step(480));
        assert_eq!(cursor(&h), end + 960, "→ goes no further out");
        run(&mut h, &mut record, step(-480));
        assert_eq!(cursor(&h), end + 480, "← steps back in");
    }

    /// The end handle lands exactly on the tick it is dragged to, also with
    /// more than one clip, where `]` rounds up to whole bars: the view's grid
    /// does the snapping.
    #[test]
    fn a_band_end_drag_lands_on_its_tick_with_two_clips() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        add_clip(&mut h.sequencer, bar * 8);
        let mut record = Record::new();

        run(&mut h, &mut record, band_drag(ClipEdge::End, 1440));

        assert_eq!(lead_bounds(&h), (0, 0, 1440));
    }

    /// The end handle goes a bar past a clip with nothing kept after it, and
    /// the start sent past the end stops the minimum length before it.
    #[test]
    fn band_handles_stay_within_a_bar_of_the_clip_and_apart() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        let mut record = Record::new();
        let reach_end = 1920 + bar;

        run(&mut h, &mut record, band_drag(ClipEdge::End, bar * 20));
        assert_eq!(lead_bounds(&h).2, reach_end);

        run(
            &mut h,
            &mut record,
            band_drag(ClipEdge::Start, reach_end + 480),
        );
        let (_, start, end) = lead_bounds(&h);
        assert_eq!(end, reach_end);
        assert_eq!(end - start, time::min_clip_length_ticks());
    }

    /// A released band drag is one undo step, which puts the window back as
    /// it was before the drag; the next drag is its own step.
    #[test]
    fn a_band_drag_is_one_undo_step() {
        let mut h = playing_a_looped_clip();
        let mut record = Record::new();
        let before = lead_bounds(&h);

        run(&mut h, &mut record, band_drag(ClipEdge::End, 1200));
        assert_eq!(record.len(), 1);
        run(&mut h, &mut record, band_drag(ClipEdge::Start, 240));
        assert_eq!(record.len(), 2);

        record.undo(&mut h.sequencer);
        assert_eq!(lead_bounds(&h), (0, 0, 1200));
        record.undo(&mut h.sequencer);
        assert_eq!(lead_bounds(&h), before);
    }

    /// A loop lying exactly on a clip follows its edges, one drag step after
    /// another and back with an undo, with other clips in the section too;
    /// moved off the clip, it stays there.
    #[test]
    fn a_loop_on_a_clip_follows_its_edges() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        add_clip(&mut h.sequencer, bar * 8);
        let mut record = Record::new();
        let whole = window_length(&h);

        for target_tick in [1200, 1100] {
            run(
                &mut h,
                &mut record,
                SequencerCommand::ResizeSelectedClipRegionEnd {
                    target_tick,
                    drag_id: 1,
                    tied: Vec::new(),
                },
            );
        }
        run(&mut h, &mut record, SequencerCommand::Undo);
        assert_eq!(
            loop_moves(&h),
            (vec![(0, 1200), (0, 1100), (0, whole)], false)
        );

        h.region.1.store(bar * 4, Ordering::Relaxed);
        run(&mut h, &mut record, band_drag(ClipEdge::End, 1200));
        assert_eq!(loop_moves(&h), (vec![], false));
    }

    /// Regression (code review 2026-12-27): a drag passing over the loop's
    /// bounds caught it, and neither the rest of the drag nor its undo left
    /// the loop where it was.
    #[test]
    fn a_drag_over_the_loops_bounds_leaves_the_loop() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        add_clip(&mut h.sequencer, bar * 8);
        h.region.1.store(1200, Ordering::Relaxed);
        let mut record = Record::new();

        for target_tick in [1500, 1200, 1100] {
            run(
                &mut h,
                &mut record,
                SequencerCommand::ResizeSelectedClipRegionEnd {
                    target_tick,
                    drag_id: 1,
                    tied: Vec::new(),
                },
            );
        }
        assert_eq!(record.len(), 1, "one drag");
        assert_eq!(window_length(&h), 1100);
        run(&mut h, &mut record, SequencerCommand::Undo);
        assert_eq!(loop_moves(&h), (vec![], false));
        assert_eq!(h.region.1.load(Ordering::Relaxed), 1200);
    }

    /// Regression (code review 2026-12-27): undoing Enter while playing moves
    /// the playhead with the notes; with the loop moved off the clip nothing
    /// realigned the clock onto it.
    #[test]
    fn undoing_enter_while_playing_realigns_the_clock_with_the_loop_elsewhere() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        add_clip(&mut h.sequencer, bar * 8);
        let mut record = Record::new();
        run(&mut h, &mut record, band_drag(ClipEdge::End, 1700));
        run(&mut h, &mut record, SequencerCommand::FitTempo);
        assert_eq!(record.len(), 2, "fitted");
        h.region.1.store(bar * 4, Ordering::Relaxed);
        h.transport_commands.try_iter().for_each(drop);

        run(&mut h, &mut record, SequencerCommand::Undo);

        let sent: Vec<_> = h.transport_commands.try_iter().collect();
        assert!(
            matches!(
                sent[..],
                [TransportCommand::SetRegion {
                    start: None,
                    end: None
                }]
            ),
            "one realign and nothing else"
        );
    }

    /// While the project has one clip the loop follows a band drag wherever
    /// it was; with two and the loop elsewhere it is left alone. Neither
    /// moves the playhead.
    #[test]
    fn the_loop_elsewhere_follows_a_band_drag_only_with_one_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        let mut record = Record::new();

        run(&mut h, &mut record, band_drag(ClipEdge::End, 1440));
        assert_eq!(loop_moves(&h), (vec![(0, 1440)], false));

        add_clip(&mut h.sequencer, bar * 8);
        h.region.1.store(bar * 4, Ordering::Relaxed);
        run(&mut h, &mut record, band_drag(ClipEdge::End, 1200));
        assert_eq!(lead_bounds(&h).2, 1200, "the edit happened");
        assert_eq!(h.transport_commands.try_iter().count(), 0);
    }

    /// A section's only clip keeps the loop on it as a project's only clip
    /// does, though the project has other clips in other sections
    /// (`archive/740-tempo-sections.md` decision 5).
    #[test]
    fn the_loop_follows_a_sections_only_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut h = playing_a_looped_clip();
        let mut record = Record::new();
        add_clip(&mut h.sequencer, bar * 8);
        set_sections(&mut h.sequencer, &[(bar * 4, 600_000)]);

        run(&mut h, &mut record, band_drag(ClipEdge::End, 1440));
        assert_eq!(loop_moves(&h), (vec![(0, 1440)], false));
    }
}
