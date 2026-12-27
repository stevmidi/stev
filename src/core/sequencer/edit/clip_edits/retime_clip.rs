//! Undoable retime of one clip together with its section's tempo: Enter's
//! tempo fit to a section's only clip (`220-capture-without-pending-view.md`,
//! `740-tempo-sections.md` decision 5) and `⌥=`/`⌥-`'s one-bar stretch
//! (`010-keybindings.md`). While a section (the project, with no section
//! markers) has one clip, that clip *is* its tempo reference: `[`/`]` shape
//! its exact length by ear with the tempo left alone, Enter then makes that
//! length a whole number of bars by changing the tempo rather than by
//! rounding the edge, and `⌥=`/`⌥-` fix a bar count that came out wrong.
//! Enter on a clip that shares its section gives it one of its own first.
//! Nothing about any of it is stored: each acts on what's there when the key is
//! pressed.
//! Either is refused, with a footer line, when it would set a tempo the
//! BPM chip couldn't (issue #42).

use std::sync::Arc;

use uuid::Uuid;

use crate::core::time::{Meter, TEMPO_BPM_MAX, TEMPO_BPM_MIN, clamp_tempo_us, format_bpm};
use crate::metadata::clip_metadata::ClipMetadata;
use crate::models::{
    clip::{Clip, ClipBounds, EventSpaceRetime},
    event::Event,
};

use super::super::super::Sequencer;
use super::super::EditResult;

// ---------------------------------------------------------------------------
// RetimeClipEdit
// ---------------------------------------------------------------------------

/// Why a retime was refused. Nothing changes and no undo step is recorded,
/// and the footer says why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetimeRefusal {
    /// It would set the section's tempo (µs per quarter, held here) outside
    /// the app's range, `TEMPO_BPM_MIN`..=`TEMPO_BPM_MAX` — refused as a
    /// transpose leaving MIDI's range is, rather than clamped, which would
    /// stop the clip lasting as long as it was played (issue #42).
    TempoOutOfRange(i32),
    /// The clip runs, or would run, past the next section marker: fitted, it
    /// would play across two tempos (`740-tempo-sections.md` decision 7).
    CrossesSection,
    /// The clip shares its section and can't have one of its own: another
    /// clip, or a section marker, lies in the bar it starts in
    /// (`Sequencer::own_section`, decision 13).
    SharesItsBar,
    /// The clip shares its section, and fitted it would run past the bar the
    /// next clip starts in, which keeps the old tempo.
    NoRoomBeforeNextClip,
}

impl RetimeRefusal {
    /// The footer line.
    pub(crate) fn message(self) -> String {
        match self {
            RetimeRefusal::TempoOutOfRange(tempo_us) => format!(
                "That would set {} BPM; tempos run {TEMPO_BPM_MIN}–{TEMPO_BPM_MAX} BPM",
                format_bpm(tempo_us)
            ),
            RetimeRefusal::CrossesSection => {
                "The clip runs past the next tempo section: trim it with ] first".to_owned()
            }
            RetimeRefusal::SharesItsBar => {
                "Something else plays in this clip's first bar: it can't have its own tempo"
                    .to_owned()
            }
            RetimeRefusal::NoRoomBeforeNextClip => {
                "No room before the next clip to give this one its own tempo".to_owned()
            }
        }
    }
}

/// Everything a retime changes: where the clip sits, its events and its
/// section's tempo.
#[derive(Clone)]
struct RetimedState {
    /// The clip's bounds.
    bounds: ClipBounds,
    /// The clip's events, shared with the clip (`Clip::shared_events`).
    events: Arc<Vec<Event>>,
    /// The clip's section's tempo, µs per quarter note — what a retime of a
    /// section's only clip sets (`RetimeClipEdit::sets_tempo`).
    tempo_us: i32,
    /// The clip cursor, event ticks — a retime rescales it with the events.
    cursor_tick: i32,
}

/// Which retime a [`RetimeClipEdit`] makes.
#[derive(Clone, Copy)]
enum Retime {
    /// Enter: fit the tempo so the clip's length is a whole number of bars
    /// (`Sequencer::fit_first_clip_tempo`, with its octave correction).
    FitTempo,
    /// `⌥=`/`⌥-`: stretch the clip to this many ticks — a bar longer or
    /// shorter — its notes retimed to fill it (`Sequencer::rescale_clip_tempo`).
    Rescale(i32),
}

impl Retime {
    /// The tempo this retime of a clip `length` ticks long sets, from
    /// `current_tempo` — the same maths `edit()` runs on the clip, without
    /// touching it. `None` when the tempo wouldn't change.
    fn tempo_us(self, length: i32, current_tempo: i32, meter: Meter) -> Option<i32> {
        match self {
            Retime::FitTempo => Sequencer::fitted_tempo_us(length, current_tempo, meter),
            Retime::Rescale(target_length) => {
                Sequencer::rescaled_tempo_us(length, current_tempo, target_length)
            }
        }
    }
}

/// Retimes one clip's events and, when it is its section's only clip or
/// Enter gives it a section, that tempo with them — Enter's fit
/// ([`fit_tempo`](Self::fit_tempo))
/// or `⌥=`/`⌥-` ([`rescale_selected`](Self::rescale_selected)). Either way the
/// window start is then put back on a bar line
/// (`Clip::align_window_start_to_bar`). The first `edit()` computes that and
/// keeps the result, so a redo restores it exactly; `undo()` restores the
/// bounds, the events *and* the tempo together — unlike a capture commit's
/// undo, which leaves the tempo, because here the tempo is the point of the
/// edit and a clip retimed to one tempo is wrong at another.
pub(crate) struct RetimeClipEdit {
    /// Track the clip is on.
    track_idx: usize,
    /// The clip.
    clip_id: Uuid,
    /// Which retime.
    retime_kind: Retime,
    /// Whether the edit moves its section's tempo: only on the section's
    /// only clip, or one Enter gives a section of its own. When not, neither
    /// it nor its undo/redo touch the tempo, so a tap tempo in between
    /// survives.
    sets_tempo: bool,
    /// Where the clip's section starts: the section whose tempo it sets.
    section: i32,
    /// The section markers Enter places to give a clip that shares its
    /// section one of its own (`Sequencer::own_section`), taken away again
    /// by undo. Empty for every other retime.
    markers: Vec<i32>,
    /// State before the first `edit()`.
    before: RetimedState,
    /// State after the first `edit()`, replayed by redo.
    after: Option<RetimedState>,
    /// How the first `edit()` moved the clip's event ticks; undo reports
    /// its inverse.
    retime: EventSpaceRetime,
}

impl RetimeClipEdit {
    /// Enter: fits the tempo to a clip as it stands. The live section's only
    /// clip — the section at the cursor while stopped, under the playhead
    /// while running (`740-tempo-sections.md` decisions 5 and 8) — sets that
    /// section's tempo. In a section of several, the clip shaped last
    /// (`Sequencer::clip_to_fit`) gets a section of its own at the fitted
    /// tempo, the others keeping theirs (decision 13). `Ok(None)` without
    /// such a clip, or when it is already whole bars — nothing to fit;
    /// refused when the fitted tempo, after its one octave step, is outside
    /// the app's range, when the clip runs past the next section marker, or
    /// when it can't have a section of its own.
    pub(crate) fn fit_tempo(sequencer: &Sequencer) -> Result<Option<Self>, RetimeRefusal> {
        let meter = sequencer.meter();
        if let Some((track_idx, clip)) = sequencer.section_sole_clip(sequencer.live_tick()) {
            return if clip.is_whole_bars(meter) {
                Ok(None)
            } else {
                Self::new(sequencer, track_idx, clip, Retime::FitTempo).map(Some)
            };
        }
        let Some((track_idx, clip)) = sequencer.clip_to_fit() else {
            return Ok(None);
        };
        // Whole bars off a bar line would only shift its events: no tempo to
        // give it.
        if clip.region_length() % meter.bar_ticks() == 0 {
            return Ok(None);
        }

        Self::new(sequencer, track_idx, clip, Retime::FitTempo).map(Some)
    }

    /// Stretches the selected clip `direction` bars longer/shorter (`⌥=`/`⌥-`).
    /// `Ok(None)` without a selected clip, or when it is one bar and can't
    /// shrink; refused when it is its section's only clip and the tempo that
    /// keeps its wall-clock length is outside the app's range, or it would
    /// run past the next section marker.
    pub(crate) fn rescale_selected(
        sequencer: &Sequencer,
        direction: i32,
    ) -> Result<Option<Self>, RetimeRefusal> {
        let (Some(track_idx), Some(clip)) =
            (sequencer.selected_track_index(), sequencer.selected_clip())
        else {
            return Ok(None);
        };
        let Some(target_length) =
            Sequencer::rescaled_length(clip.region_length(), direction, sequencer.meter())
        else {
            return Ok(None);
        };

        Self::new(sequencer, track_idx, clip, Retime::Rescale(target_length)).map(Some)
    }

    /// The edit on `clip` (on `track_idx`), its state before taken now —
    /// refused when it sets the tempo and that tempo is outside the app's
    /// range ([`Retime::tempo_us`], the tempo `edit()` will set), or the
    /// clip runs, before or after, past the next section marker. A fit of a
    /// clip that shares its section plans it one of its own.
    fn new(
        sequencer: &Sequencer,
        track_idx: usize,
        clip: &Clip,
        retime_kind: Retime,
    ) -> Result<Self, RetimeRefusal> {
        let alone = sequencer.is_alone_in_its_section(clip);
        let own = match retime_kind {
            Retime::FitTempo if !alone => Some(
                sequencer
                    .own_section(clip)
                    .ok_or(RetimeRefusal::SharesItsBar)?,
            ),
            _ => None,
        };
        let sets_tempo = alone || own.is_some();
        let map = sequencer.tempo_map();
        let section = map.section_start(clip.start_tick());
        let (section, next_clip, markers) = match own {
            Some(own) => (own.start, own.next, own.markers),
            None => (section, None, Vec::new()),
        };
        let current_tempo = map.tempo_at(section);
        if sets_tempo
            && let Some(tempo_us) =
                retime_kind.tempo_us(clip.region_length(), current_tempo, sequencer.meter())
        {
            if clamp_tempo_us(tempo_us) != tempo_us {
                return Err(RetimeRefusal::TempoOutOfRange(tempo_us));
            }
            // The clip keeps its wall-clock length: its ticks scale by the
            // tempo's inverse.
            let after =
                i64::from(clip.region_length()) * i64::from(current_tempo) / i64::from(tempo_us);
            let reach = i64::from(clip.region_length()).max(after);
            let runs_past = |end: Option<i32>| {
                end.is_some_and(|end| i64::from(clip.start_tick()) + reach > i64::from(end))
            };
            if runs_past(next_clip) {
                return Err(RetimeRefusal::NoRoomBeforeNextClip);
            }
            if runs_past(map.section_end(clip.start_tick())) {
                return Err(RetimeRefusal::CrossesSection);
            }
        }

        Ok(Self {
            track_idx,
            clip_id: clip.id(),
            retime_kind,
            sets_tempo,
            section,
            markers,
            before: RetimedState {
                bounds: clip.bounds(),
                events: Arc::clone(clip.shared_events()),
                tempo_us: current_tempo,
                cursor_tick: clip.cursor_tick(),
            },
            after: None,
            retime: EventSpaceRetime::IDENTITY,
        })
    }

    /// First call: retimes the clip (and, for the only clip, the tempo) and
    /// keeps the result. Later calls (redo): restore that result. Returns
    /// [`EditResult::ClipResized`], or `NoOp` if the clip is gone.
    pub(in crate::core::sequencer::edit) fn edit(
        &mut self,
        sequencer: &mut Sequencer,
    ) -> EditResult {
        if let Some(after) = &self.after {
            return self.restore(sequencer, after, self.retime);
        }

        let current_tempo = sequencer.tempo_at(self.section);
        let meter = sequencer.meter();
        let Some(((after, metadata), retime)) = self.edit_clip(sequencer, |clip| {
            let (tempo_us, retime) = match self.retime_kind {
                Retime::FitTempo => Sequencer::fit_first_clip_tempo(clip, current_tempo, meter),
                Retime::Rescale(target_length) => {
                    Sequencer::rescale_clip_tempo(clip, current_tempo, target_length, meter)
                }
            }
            .unwrap_or((current_tempo, EventSpaceRetime::IDENTITY));
            let retime = retime.then(clip.align_window_start_to_bar(meter));
            let after = RetimedState {
                bounds: clip.bounds(),
                events: Arc::clone(clip.shared_events()),
                tempo_us,
                cursor_tick: clip.cursor_tick(),
            };
            (
                (after, ClipMetadata::from_clip(self.track_idx, clip)),
                retime,
            )
        }) else {
            return EditResult::NoOp;
        };
        self.retime = retime;

        self.set_tempo(sequencer, after.tempo_us);
        self.after = Some(after);
        EditResult::ClipResized {
            clip: metadata,
            was: self.before.bounds.span(),
            retime: Some(self.retime),
        }
    }

    /// Restores the clip and tempo from before the first `edit()`.
    pub(in crate::core::sequencer::edit) fn undo(
        &mut self,
        sequencer: &mut Sequencer,
    ) -> EditResult {
        let result = self.restore(sequencer, &self.before, self.retime.inverse());
        if !self.markers.is_empty() {
            sequencer.edit_tempo_map(|map| {
                for &tick in &self.markers {
                    map.remove_change(tick);
                }
            });
        }
        result
    }

    /// Sets the clip's section to `tempo_us`, its markers placed first when
    /// it gets a section of its own. Nothing for a retime that leaves the
    /// tempo alone.
    fn set_tempo(&self, sequencer: &mut Sequencer, tempo_us: i32) {
        if !self.sets_tempo {
            return;
        }
        sequencer.edit_tempo_map(|map| {
            for &tick in &self.markers {
                map.add_change(tick);
            }
            map.set_section_tempo(self.section, tempo_us);
        });
    }

    /// Runs `edit` on the clip; it returns its result and how it moved the
    /// clip's event ticks, both handed back. A retime that sets the tempo
    /// keeps the clip's wall-clock timing, so a running playhead moves with
    /// the notes ([`Sequencer::retime_clip_events`]); one that leaves the
    /// tempo changes how the clip sounds, and the playhead stays
    /// ([`Sequencer::edit_clip_events`]).
    fn edit_clip<R>(
        &self,
        sequencer: &mut Sequencer,
        edit: impl FnOnce(&mut Clip) -> (R, EventSpaceRetime),
    ) -> Option<(R, EventSpaceRetime)> {
        if self.sets_tempo {
            sequencer.retime_clip_events(self.track_idx, self.clip_id, edit)
        } else {
            sequencer.edit_clip_events(self.track_idx, self.clip_id, edit)
        }
    }

    /// Puts the clip and the tempo back to `state`, in place (the clip keeps
    /// its id and shared atomics); `retime` is how that moves its event ticks.
    /// Through [`edit_clip`](Self::edit_clip), as every retime.
    fn restore(
        &self,
        sequencer: &mut Sequencer,
        state: &RetimedState,
        retime: EventSpaceRetime,
    ) -> EditResult {
        let Some(((metadata, was), _)) = self.edit_clip(sequencer, |clip| {
            let was = clip.bounds().span();
            clip.set_bounds(state.bounds);
            clip.restore_shared_events(Arc::clone(&state.events));
            clip.set_cursor_tick(state.cursor_tick);
            let metadata = ClipMetadata::from_clip(self.track_idx, clip);
            ((metadata, was), retime)
        }) else {
            return EditResult::NoOp;
        };

        self.set_tempo(sequencer, state.tempo_us);
        EditResult::ClipResized {
            clip: metadata,
            was,
            retime: Some(retime),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    use rtrb::Consumer;
    use undo::Record;

    use crate::core::sequencer::{ClipInstrumentEvent, SequencerEdit};

    use crate::core::time::{self, Meter};
    use crate::models::clip::{Clip, ClipEdge};

    use crate::core::sequencer::test_support::{
        clip_at, drain, instrument_track_0, note_off, note_on, sections, sequencer_with,
    };

    use super::*;

    fn test_sequencer() -> Sequencer {
        let mut sequencer = sequencer_with(false).0;
        let track_id = sequencer.track_id_by_index(0).unwrap();
        sequencer.select_track(Some(track_id));
        sequencer
    }

    /// The project's only clip: at bar 1, a 2½-bar window starting 4 bars
    /// into its events, with a note per beat.
    fn sequencer_with_first_clip() -> (Sequencer, Uuid) {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut sequencer = test_sequencer();
        let mut clip = Clip::new();
        clip.region_mut()
            .set_region(Some(bar * 4), Some(bar * 4 + bar * 5 / 2));
        for beat in 0..10 {
            let tick = bar * 4 + beat * bar / 4;
            clip.add_event(Event::new(tick, 0, vec![0x90, 60, 100]));
            clip.add_event(Event::new(tick + 100, 0, vec![0x80, 60, 0]));
        }
        let clip_id = clip.id();
        sequencer.tracks_mut()[0].add_clip(&clip);
        sequencer.select_clip(Some(clip_id));
        (sequencer, clip_id)
    }

    fn clip(sequencer: &Sequencer) -> &Clip {
        sequencer.selected_clip().unwrap()
    }

    /// Enter on a project's only clip, 2¼ bars long: the length becomes whole
    /// bars by moving the tempo and the window lands on a bar line; one undo
    /// restores the bounds, the note timing, the cursor and the tempo
    /// together, and redo replays the fit.
    #[test]
    fn enter_fits_the_tempo_to_the_only_clip_and_undoes_with_it() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, clip_id) = sequencer_with_first_clip();
        let mut target = clip(&sequencer).bounds();
        target.region_end = target.region_start + bar * 9 / 4;
        sequencer.tracks_mut()[0]
            .get_clip_by_id_mut(clip_id)
            .unwrap()
            .set_bounds(target);

        let before_bounds = clip(&sequencer).bounds();
        let before_events: Vec<i32> = clip(&sequencer).events().iter().map(Event::tick).collect();
        let before_tempo = sequencer.tempo_us();
        let before_cursor = clip(&sequencer).cursor_tick();

        let edit = RetimeClipEdit::fit_tempo(&sequencer).unwrap().unwrap();
        let mut record = Record::new();
        record.edit(&mut sequencer, SequencerEdit::RetimeClip(edit));

        let fitted_tempo = sequencer.tempo_us();
        let fitted_bounds = clip(&sequencer).bounds();
        assert_ne!(fitted_tempo, before_tempo, "the tempo follows the length");
        assert_eq!(clip(&sequencer).region_length() % bar, 0, "whole bars");
        assert_eq!(fitted_bounds.region_start % bar, 0, "window on a bar line");

        record.undo(&mut sequencer);
        assert_eq!(clip(&sequencer).bounds(), before_bounds);
        assert_eq!(sequencer.tempo_us(), before_tempo);
        let events: Vec<i32> = clip(&sequencer).events().iter().map(Event::tick).collect();
        assert_eq!(events, before_events, "note timing restored");
        assert_eq!(
            clip(&sequencer).cursor_tick(),
            before_cursor,
            "cursor restored"
        );

        record.redo(&mut sequencer);
        assert_eq!(clip(&sequencer).bounds(), fitted_bounds);
        assert_eq!(sequencer.tempo_us(), fitted_tempo);
    }

    /// The fit and its undo each report how the clip's event ticks moved,
    /// so the open clip view can keep the notes where they were on screen:
    /// the window start onto the new one and back.
    #[test]
    fn the_fit_and_its_undo_report_the_retime() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, clip_id) = sequencer_with_first_clip();
        let mut target = clip(&sequencer).bounds();
        target.region_end = target.region_start + bar * 9 / 4;
        sequencer.tracks_mut()[0]
            .get_clip_by_id_mut(clip_id)
            .unwrap()
            .set_bounds(target);
        let before_start = target.region_start;

        let mut edit = RetimeClipEdit::fit_tempo(&sequencer).unwrap().unwrap();
        let EditResult::ClipResized {
            retime: Some(fit), ..
        } = edit.edit(&mut sequencer)
        else {
            panic!("a fit reports its retime");
        };
        let fitted_start = clip(&sequencer).region().start();
        assert!((fit.map_tick(before_start) - fitted_start).abs() <= 1);

        let EditResult::ClipResized {
            retime: Some(unfit),
            ..
        } = edit.undo(&mut sequencer)
        else {
            panic!("an undone fit reports its retime");
        };
        assert!((unfit.map_tick(fitted_start) - before_start).abs() <= 1);
    }

    /// Nothing to fit: a clip already whole bars from a bar line, alone or
    /// not.
    #[test]
    fn nothing_to_fit_on_a_whole_bar_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, clip_id) = sequencer_with_first_clip();
        let mut whole = clip(&sequencer).bounds();
        whole.region_end = whole.region_start + bar * 2;
        sequencer.tracks_mut()[0]
            .get_clip_by_id_mut(clip_id)
            .unwrap()
            .set_bounds(whole);
        assert!(
            RetimeClipEdit::fit_tempo(&sequencer).unwrap().is_none(),
            "already whole bars"
        );

        sequencer.tracks_mut()[0].add_clip(&clip_at(bar * 20, bar));
        assert!(
            RetimeClipEdit::fit_tempo(&sequencer).unwrap().is_none(),
            "with a second clip"
        );
    }

    /// Enter on bar 1's clip with another after it: the first tempo is
    /// fitted and a marker keeps the other clip's. A tap tempo after it
    /// survives the undo, which takes the marker away.
    #[test]
    fn enter_on_the_first_of_two_clips_keeps_the_seconds_tempo() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with_first_clip();
        sequencer.tracks_mut()[1].add_clip(&clip_at(bar * 20, bar));
        let tempo = sequencer.tempo_us();

        let mut edit = RetimeClipEdit::fit_tempo(&sequencer).unwrap().unwrap();
        edit.edit(&mut sequencer);
        assert_ne!(sequencer.tempo_map().first(), tempo);
        assert_eq!(sections(&sequencer), [(bar * 20, tempo)]);
        edit.undo(&mut sequencer);
        assert_eq!(sequencer.tempo_map().first(), tempo);
        assert!(sections(&sequencer).is_empty());
    }

    /// `]` in the arranger leaves the cursor on the clip's end, where no clip
    /// is the lead: Enter still fits the clip it trimmed.
    #[test]
    fn enter_fits_the_clip_ending_at_the_cursor() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with_first_clip();
        sequencer.tracks_mut()[1].add_clip(&clip_at(bar * 20, bar));
        sequencer.select_clip(None);
        assert!(RetimeClipEdit::fit_tempo(&sequencer).unwrap().is_none());
        sequencer.cursor_tick.store(bar * 5 / 2, Ordering::Relaxed);
        assert!(RetimeClipEdit::fit_tempo(&sequencer).unwrap().is_some());
    }

    /// A clip that can't have a section of its own is refused, with the
    /// reason: another clip in its first bar, or no room before the next.
    #[test]
    fn enter_refuses_a_clip_without_room_for_a_section() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        for (other, refusal) in [
            (0, RetimeRefusal::SharesItsBar),
            (bar * 2, RetimeRefusal::NoRoomBeforeNextClip),
        ] {
            let (mut sequencer, _) = sequencer_with_first_clip();
            sequencer.tracks_mut()[1].add_clip(&clip_at(other, bar));
            assert_eq!(RetimeClipEdit::fit_tempo(&sequencer).err(), Some(refusal));
        }
    }

    /// `]` ends the clip exactly at the cursor — the clip cursor in the
    /// clip view, the arranger cursor in the arranger: while the project has
    /// one clip, its length is what Enter fits the tempo to. A second clip
    /// changes nothing: the clip view's `]` stays exact.
    #[test]
    fn the_end_is_exact_with_one_clip_and_with_more() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, clip_id) = sequencer_with_first_clip();
        let length = bar * 2 + 123;
        let region_start = clip(&sequencer).region().start();
        sequencer.set_selected_clip_cursor_tick(region_start + length);
        sequencer.cursor_tick.store(length, Ordering::Relaxed);

        for in_clip_view in [false, true] {
            let target = sequencer
                .clip_edge_target(ClipEdge::End, in_clip_view)
                .unwrap();
            assert_eq!(target.clip_id, clip_id);
            assert_eq!(
                target.bounds.region_end - target.bounds.region_start,
                length,
                "exact (clip view: {in_clip_view})"
            );
        }

        let mut other = Clip::new();
        other.set_start_tick(bar * 20);
        other.region_mut().set_region(Some(0), Some(bar));
        sequencer.tracks_mut()[0].add_clip(&other);
        let target = sequencer.clip_edge_target(ClipEdge::End, true).unwrap();
        assert_eq!(
            target.bounds.region_end - target.bounds.region_start,
            length,
            "still exact with a second clip"
        );
    }

    /// A running sequencer whose only clip, 2¼ bars at bar 1 on an
    /// instrument track, holds one short note at bar 3 — Enter fits it to 2
    /// bars, pulling the note earlier by 1/9.
    fn running_with_unfitted_clip() -> (Sequencer, Consumer<ClipInstrumentEvent>) {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, plugin_rx) = sequencer_with(true);
        instrument_track_0(&mut sequencer);
        let mut clip = clip_at(0, bar * 9 / 4);
        clip.add_event(note_on(bar * 2));
        clip.add_event(note_off(bar * 2 + bar / 8));
        sequencer.tracks_mut()[0].add_clip(&clip);
        sequencer.running.store(true, Ordering::Relaxed);
        (sequencer, plugin_rx)
    }

    /// Starts playback at `tick` and plays that tick, as the tick pump does.
    fn play_from(sequencer: &mut Sequencer, tick: i32) {
        sequencer.reset_to_tick(tick);
        sequencer.playback_tick.store(tick, Ordering::Relaxed);
        sequencer.tick(Instant::now());
    }

    /// Plays on a tick at a time until the playhead reaches `until`,
    /// returning everything playback sent.
    fn play_until(
        sequencer: &mut Sequencer,
        plugin_rx: &mut Consumer<ClipInstrumentEvent>,
        until: i32,
    ) -> Vec<[u8; 3]> {
        let mut heard = Vec::new();
        while sequencer.playback_tick() < until {
            sequencer.playback_tick.fetch_add(1, Ordering::Relaxed);
            sequencer.tick(Instant::now());
            heard.extend(drain(plugin_rx));
        }
        heard
    }

    /// Enter while the only clip plays keeps playback in phase: the playhead
    /// moves to the same point of the fitted window, so the note sounding
    /// there goes on sounding — not cut, not sounded again — and ends where
    /// its fitted note-off falls. Before, the playhead stayed on its tick and
    /// the pass jumped to another point of the retimed notes.
    #[test]
    fn the_fit_keeps_playback_in_phase_and_a_sounding_note_sounding() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, mut plugin_rx) = running_with_unfitted_clip();
        play_from(&mut sequencer, bar * 2);
        assert_eq!(drain(&mut plugin_rx), vec![[0x90, 60, 100]]);

        let mut edit = RetimeClipEdit::fit_tempo(&sequencer).unwrap().unwrap();
        edit.edit(&mut sequencer);

        let fitted = &sequencer.tracks()[0].clips()[0];
        let (fitted_on, fitted_off) = (fitted.events()[0].tick(), fitted.events()[1].tick());
        assert!(
            (sequencer.playback_tick() - fitted_on).abs() <= 1,
            "still on the note it was on"
        );
        let held = play_until(&mut sequencer, &mut plugin_rx, fitted_off - 1);
        assert!(held.is_empty(), "held through the fit: {held:?}");
        let released = play_until(&mut sequencer, &mut plugin_rx, fitted_off);
        assert_eq!(released, vec![[0x80, 60, 0]], "released on time");
        assert!(sequencer.take_playback_retimed(), "the metronome is told");
        assert!(!sequencer.take_playback_retimed(), "once");
    }

    /// Undoing the fit while playing is in phase too: the playhead moves back
    /// to the same point of the unfitted window, and the note sounding there
    /// holds to its original note-off.
    #[test]
    fn undoing_the_fit_keeps_playback_in_phase_and_a_sounding_note_sounding() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, mut plugin_rx) = running_with_unfitted_clip();
        let mut edit = RetimeClipEdit::fit_tempo(&sequencer).unwrap().unwrap();
        edit.edit(&mut sequencer);
        let fitted_on = sequencer.tracks()[0].clips()[0].events()[0].tick();
        play_from(&mut sequencer, fitted_on);
        assert_eq!(drain(&mut plugin_rx), vec![[0x90, 60, 100]]);

        edit.undo(&mut sequencer);

        assert!(
            (sequencer.playback_tick() - bar * 2).abs() <= 1,
            "still on the note it was on"
        );
        let off = bar * 2 + bar / 8;
        let held = play_until(&mut sequencer, &mut plugin_rx, off - 1);
        assert!(held.is_empty(), "held through the undo: {held:?}");
        let released = play_until(&mut sequencer, &mut plugin_rx, off);
        assert_eq!(released, vec![[0x80, 60, 0]], "released on time");
    }

    /// Adds `clip` to track 0 of `sequencer` and selects it.
    fn add_selected(sequencer: &mut Sequencer, clip: &Clip) {
        sequencer.tracks_mut()[0].add_clip(clip);
        let track_id = sequencer.track_id_by_index(0).unwrap();
        sequencer.select_track(Some(track_id));
        sequencer.select_clip(Some(clip.id()));
    }

    /// Records `⌥=`/`⌥-` (`direction`) on the selected clip.
    fn rescale(sequencer: &mut Sequencer, record: &mut Record<SequencerEdit>, direction: i32) {
        let edit = RetimeClipEdit::rescale_selected(sequencer, direction)
            .unwrap()
            .unwrap();
        record.edit(sequencer, SequencerEdit::RetimeClip(edit));
    }

    /// `⌥-` on the project's only clip moves the tempo with it; one undo
    /// restores the bounds, the note timing and the tempo together, and redo
    /// replays it.
    #[test]
    fn rescale_moves_the_tempo_and_undoes_with_it() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with(false);
        let mut take = clip_at(0, bar * 2);
        take.add_event(note_on(bar));
        take.add_event(note_off(bar + bar / 2));
        add_selected(&mut sequencer, &take);
        let before_bounds = clip(&sequencer).bounds();
        let before_events: Vec<i32> = clip(&sequencer).events().iter().map(Event::tick).collect();
        let before_tempo = sequencer.tempo_us();

        let mut record = Record::new();
        rescale(&mut sequencer, &mut record, -1);
        let rescaled_tempo = sequencer.tempo_us();
        assert_eq!(clip(&sequencer).region_length(), bar);
        assert!(
            (rescaled_tempo - before_tempo * 2).abs() <= 1,
            "the same music in half the bars: half the BPM"
        );

        record.undo(&mut sequencer);
        assert_eq!(clip(&sequencer).bounds(), before_bounds);
        assert_eq!(
            sequencer.tempo_us(),
            before_tempo,
            "the tempo is undone too"
        );
        let events: Vec<i32> = clip(&sequencer).events().iter().map(Event::tick).collect();
        assert_eq!(events, before_events, "note timing restored");

        record.redo(&mut sequencer);
        assert_eq!(clip(&sequencer).region_length(), bar);
        assert_eq!(sequencer.tempo_us(), rescaled_tempo);
    }

    /// With a second clip, `⌥=` retimes the selected one against the tempo
    /// and leaves the tempo alone, through the edit, its undo and redo — a
    /// tap tempo set in between is kept; a one-bar
    /// clip can't shrink, so `⌥-` on it is no edit.
    #[test]
    fn rescale_leaves_the_tempo_with_a_second_clip_and_skips_a_one_bar_shrink() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with(false);
        let other = clip_at(bar * 20, bar);
        sequencer.tracks_mut()[0].add_clip(&other);
        add_selected(&mut sequencer, &clip_at(0, bar));
        let tempo = sequencer.tempo_us();
        assert!(
            RetimeClipEdit::rescale_selected(&sequencer, -1)
                .unwrap()
                .is_none()
        );

        let mut record = Record::new();
        rescale(&mut sequencer, &mut record, 1);
        assert_eq!(clip(&sequencer).region_length(), bar * 2);
        assert_eq!(sequencer.tempo_us(), tempo);

        // A tap tempo in between (not an edit) survives the undo and redo.
        let tapped = tempo + 1000;
        sequencer.set_tempo(tapped);
        record.undo(&mut sequencer);
        assert_eq!(clip(&sequencer).region_length(), bar);
        assert_eq!(sequencer.tempo_us(), tapped);
        record.redo(&mut sequencer);
        assert_eq!(sequencer.tempo_us(), tapped);
    }

    /// Regression: a `⌥-` rescale while a note sounds must release it when
    /// the retime takes it out from under the playhead — the halved note now
    /// ends before the playhead, where the walk would never meet its off.
    /// With a second clip the tempo stays, so the playhead does too (the
    /// only clip's rescale keeps playback in phase, as Enter's fit does).
    #[test]
    fn rescale_releases_a_note_it_moves_out_from_under_the_playhead() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, mut plugin_rx) = sequencer_with(true);
        instrument_track_0(&mut sequencer);
        let other = clip_at(bar * 20, bar);
        sequencer.tracks_mut()[0].add_clip(&other);
        let mut clip = clip_at(0, bar * 2);
        clip.add_event(note_on(bar));
        clip.add_event(note_off(bar + bar / 2));
        add_selected(&mut sequencer, &clip);

        sequencer.running.store(true, Ordering::Relaxed);
        play_from(&mut sequencer, bar);
        assert_eq!(drain(&mut plugin_rx), vec![[0x90, 60, 100]]);

        rescale(&mut sequencer, &mut Record::new(), -1);
        sequencer.tick(Instant::now());

        assert_eq!(drain(&mut plugin_rx), vec![[0x80, 60, 0]]);
    }

    /// Regression (issue #42): `⌥=` on the project's only clip, one bar at
    /// 80 BPM, goes to 160 and 240 BPM, then refuses the press that would
    /// make it 320 — the clip and the tempo stay as they were.
    #[test]
    fn rescale_refuses_a_tempo_above_the_range() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with(false);
        sequencer.set_tempo(time::bpm_to_tempo_us(80));
        add_selected(&mut sequencer, &clip_at(0, bar));

        let mut record = Record::new();
        rescale(&mut sequencer, &mut record, 1);
        rescale(&mut sequencer, &mut record, 1);
        assert_eq!(time::format_bpm(sequencer.tempo_us()), "240.00");

        let Err(refusal) = RetimeClipEdit::rescale_selected(&sequencer, 1) else {
            panic!("320 BPM is past the range");
        };
        assert_eq!(
            refusal,
            RetimeRefusal::TempoOutOfRange(time::bpm_to_tempo_us(320))
        );
        assert_eq!(clip(&sequencer).region_length(), bar * 3);
    }

    /// With a second clip `⌥=` leaves the tempo alone, so however far it
    /// stretches the clip there is nothing to refuse.
    #[test]
    fn rescale_with_a_second_clip_is_never_refused() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with(false);
        sequencer.set_tempo(time::bpm_to_tempo_us(TEMPO_BPM_MAX));
        sequencer.tracks_mut()[0].add_clip(&clip_at(bar * 20, bar));
        add_selected(&mut sequencer, &clip_at(0, bar));

        assert!(matches!(
            RetimeClipEdit::rescale_selected(&sequencer, 1),
            Ok(Some(_))
        ));
    }

    /// Regression (issue #42): Enter on a very short only clip — an eighth of
    /// a bar at 120 BPM fits to one bar at 960, 480 after its one octave step
    /// — is refused, the clip untouched.
    #[test]
    fn the_fit_refuses_a_tempo_above_the_range_after_its_octave_step() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with(false);
        sequencer.set_tempo(time::bpm_to_tempo_us(120));
        add_selected(&mut sequencer, &clip_at(0, bar / 8));

        let Err(refusal) = RetimeClipEdit::fit_tempo(&sequencer) else {
            panic!("480 BPM is past the range");
        };
        let RetimeRefusal::TempoOutOfRange(tempo_us) = refusal else {
            panic!("refused for its tempo");
        };
        assert_eq!(time::format_bpm(tempo_us), "480.00");
        assert_eq!(clip(&sequencer).region_length(), bar / 8);
    }

    /// Regression: `⌥-` on a fitted first clip whose window starts on an odd
    /// bar of its event space halved the start off the bar line, so a
    /// following Enter — with nothing left to fit — still shifted the event
    /// space. The rescale keeps the window on a bar line; Enter has nothing
    /// to do.
    #[test]
    fn rescale_keeps_the_window_on_a_bar_line_so_enter_has_nothing_to_fit() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with(false);
        let mut fitted = Clip::new();
        fitted.region_mut().set_region(Some(bar * 3), Some(bar * 5));
        fitted.add_event(note_on(bar * 3));
        fitted.add_event(note_off(bar * 4));
        add_selected(&mut sequencer, &fitted);

        rescale(&mut sequencer, &mut Record::new(), -1);

        assert_eq!(clip(&sequencer).region_length(), bar);
        assert_eq!(
            clip(&sequencer).region().start() % bar,
            0,
            "window on a bar line"
        );
        assert!(RetimeClipEdit::fit_tempo(&sequencer).unwrap().is_none());
    }
}
