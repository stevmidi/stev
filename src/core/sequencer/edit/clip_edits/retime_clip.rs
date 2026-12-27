//! Undoable retime of one clip together with its section's tempo: Enter's
//! tempo fit to a section's only clip (`220-capture-without-pending-view.md`,
//! `740-tempo-sections.md` decision 5) and `⌥=`/`⌥-`'s one-bar stretch
//! (`010-keybindings.md`). While a section (the project, with no section
//! markers) has one clip, that clip *is* its tempo reference: `[`/`]` shape
//! its exact length by ear with the tempo left alone, Enter then makes that
//! length a whole number of bars by changing the tempo rather than by
//! rounding the edge, and `⌥=`/`⌥-` fix a bar count that came out wrong.
//! Enter on a clip that shares its section gives it one of its own first.
//! Nothing about any of it is stored: each acts on what's there when the
//! key is pressed.
//! Either is refused, with a footer line, when it would set a tempo the
//! BPM chip couldn't (issue #42).

use std::sync::Arc;

use uuid::Uuid;

use crate::core::time::{Meter, TEMPO_BPM_MAX, TEMPO_BPM_MIN, clamp_tempo_us, format_bpm};
use crate::metadata::clip_metadata::ClipMetadata;
use crate::models::{
    clip::{Clip, ClipBounds, EventSpaceRetime},
    event::Event,
    tempo_map::TempoMap,
};

use super::super::super::{Sequencer, sections::OwnSection};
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
                "Another clip or section marker is in this clip's first bar: it can't have its own tempo"
                    .to_owned()
            }
            RetimeRefusal::NoRoomBeforeNextClip => {
                "No room before the next clip to give this one its own tempo".to_owned()
            }
        }
    }
}

/// What a retime changes on the clip: where it sits and its events.
#[derive(Clone)]
struct RetimedState {
    /// The clip's bounds.
    bounds: ClipBounds,
    /// The clip's events, shared with the clip (`Clip::shared_events`).
    events: Arc<Vec<Event>>,
    /// The clip cursor, event ticks — a retime rescales it with the events.
    cursor_tick: i32,
}

impl RetimedState {
    /// `clip` as it stands.
    fn of(clip: &Clip) -> Self {
        RetimedState {
            bounds: clip.bounds(),
            events: Arc::clone(clip.shared_events()),
            cursor_tick: clip.cursor_tick(),
        }
    }

    /// Makes `clip` as it was, in place.
    fn put_in(&self, clip: &mut Clip) {
        clip.set_bounds(self.bounds);
        clip.restore_shared_events(Arc::clone(&self.events));
        clip.set_cursor_tick(self.cursor_tick);
    }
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
    /// `current_tempo` — the same maths [`apply`](Self::apply) runs on
    /// the clip, without touching it. `None` when the tempo wouldn't change.
    fn tempo_us(self, length: i32, current_tempo: i32, meter: Meter) -> Option<i32> {
        match self {
            Retime::FitTempo => Sequencer::fitted_tempo_us(length, current_tempo, meter),
            Retime::Rescale(target_length) => {
                Sequencer::rescaled_tempo_us(length, current_tempo, target_length)
            }
        }
    }

    /// Retimes `clip` from `current_tempo` and puts its window start back on
    /// a bar line. Returns how its event ticks moved.
    fn apply(self, clip: &mut Clip, current_tempo: i32, meter: Meter) -> EventSpaceRetime {
        let retimed = match self {
            Retime::FitTempo => Sequencer::fit_first_clip_tempo(clip, current_tempo, meter),
            Retime::Rescale(target_length) => {
                Sequencer::rescale_clip_tempo(clip, current_tempo, target_length, meter)
            }
        };
        let retime = retimed.map_or(EventSpaceRetime::IDENTITY, |(_, retime)| retime);
        retime.then(clip.align_window_start_to_bar(meter))
    }
}

/// Retimes one clip's events and, when it is its section's only clip or
/// Enter gives it a section, that tempo with them — Enter's fit
/// ([`fit_tempo`](Self::fit_tempo))
/// or `⌥=`/`⌥-` ([`rescale_selected`](Self::rescale_selected)). Either way the
/// window start is then put back on a bar line
/// (`Clip::align_window_start_to_bar`). All of it is worked out on a copy of
/// the clip when the edit is made, so what is checked for room is exactly
/// what `edit()` and a redo put in; `undo()` restores the bounds, the events *and* the tempo together — unlike a capture commit's
/// undo, which leaves the tempo, because here the tempo is the point of the
/// edit and a clip retimed to one tempo is wrong at another.
pub(crate) struct RetimeClipEdit {
    /// Track the clip is on.
    track_idx: usize,
    /// The clip.
    clip_id: Uuid,
    /// The tempo map before and after, when the retime moves its section's
    /// tempo: on the section's only clip, or one Enter gives a section of
    /// its own (`Sequencer::own_section`). `None` leaves the tempo alone,
    /// through undo and redo too: also when a fit comes out at the tempo a
    /// shared section already has, which needs no section.
    tempo_maps: Option<(TempoMap, TempoMap)>,
    /// State before the first `edit()`.
    before: RetimedState,
    /// State after it, applied by `edit()`, a redo too.
    after: RetimedState,
    /// How it moves the clip's event ticks; undo reports its inverse.
    retime: EventSpaceRetime,
}

impl RetimeClipEdit {
    /// Enter: fits the tempo to a clip as it stands. The live section's only
    /// clip — the section at the cursor while stopped, under the playhead
    /// while running (`740-tempo-sections.md` decisions 5 and 8) — sets that
    /// section's tempo. When that has nothing to fit, or the section holds
    /// several, the clip shaped last (`Sequencer::clip_to_fit`) is fitted, in
    /// a section of its own when it shares one, the others keeping their
    /// tempo (decision 13). `Ok(None)` without
    /// such a clip, or when it is already whole bars — nothing to fit;
    /// refused when the fitted tempo, after its one octave step, is outside
    /// the app's range, when the clip runs past the next section marker, or
    /// when it can't have a section of its own.
    pub(crate) fn fit_tempo(sequencer: &Sequencer) -> Result<Option<Self>, RetimeRefusal> {
        let meter = sequencer.meter();
        let sole = sequencer
            .section_sole_clip(sequencer.live_tick())
            .filter(|(_, clip)| !clip.is_whole_bars(meter));
        // Whole bars off a bar line would only shift its events: no tempo to
        // give it.
        let shaped = || {
            sequencer
                .clip_to_fit()
                .filter(|(_, clip)| clip.region_length() % meter.bar_ticks() != 0)
        };
        let Some((track_idx, clip)) = sole.or_else(shaped) else {
            return Ok(None);
        };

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
    /// range, or the
    /// clip runs, before or after, past the next section marker. A fit of a
    /// clip that shares its section plans it one of its own.
    fn new(
        sequencer: &Sequencer,
        track_idx: usize,
        clip: &Clip,
        retime_kind: Retime,
    ) -> Result<Self, RetimeRefusal> {
        let start = clip.start_tick();
        let length = clip.region_length();
        let before = sequencer.tempo_map();
        let alone = sequencer.is_alone_in_its_section(clip);
        let own = if alone {
            Some(OwnSection {
                start: before.section_start(start),
                next: None,
                map: before.clone(),
            })
        } else if matches!(retime_kind, Retime::FitTempo) {
            let own = sequencer.own_section(clip);
            Some(own.ok_or(RetimeRefusal::SharesItsBar)?)
        } else {
            None
        };
        let current_tempo = before.tempo_at(start);
        let tempo_us = retime_kind
            .tempo_us(length, current_tempo, sequencer.meter())
            .unwrap_or(current_tempo);
        if own.is_some() && clamp_tempo_us(tempo_us) != tempo_us {
            return Err(RetimeRefusal::TempoOutOfRange(tempo_us));
        }

        // A clip of its own, not a clone: that would share the cursor.
        let state = RetimedState::of(clip);
        let mut retimed = Clip::new();
        state.put_in(&mut retimed);
        let retime = retime_kind.apply(&mut retimed, current_tempo, sequencer.meter());

        let mut tempo_maps = None;
        if let Some(mut own) = own {
            let end = start + length.max(retimed.region_length());
            let runs_past = |tick: Option<i32>| tick.is_some_and(|tick| end > tick);
            if runs_past(own.next) {
                return Err(RetimeRefusal::NoRoomBeforeNextClip);
            }
            if runs_past(before.section_end(start)) {
                return Err(RetimeRefusal::CrossesSection);
            }
            if alone || tempo_us != current_tempo {
                own.map.set_section_tempo(own.start, tempo_us);
                tempo_maps = Some((before.clone(), own.map));
            }
        }

        Ok(Self {
            track_idx,
            clip_id: clip.id(),
            tempo_maps,
            before: state,
            after: RetimedState::of(&retimed),
            retime,
        })
    }

    /// Puts the retimed clip in and, when the retime sets it, the tempo.
    /// Returns [`EditResult::ClipResized`], or `NoOp` if the clip is gone.
    pub(in crate::core::sequencer::edit) fn edit(
        &mut self,
        sequencer: &mut Sequencer,
    ) -> EditResult {
        let map = self.tempo_maps.as_ref().map(|(_, after)| after);
        self.restore(sequencer, &self.after, map, self.retime)
    }

    /// Restores the clip and tempo from before the first `edit()`.
    pub(in crate::core::sequencer::edit) fn undo(
        &mut self,
        sequencer: &mut Sequencer,
    ) -> EditResult {
        let map = self.tempo_maps.as_ref().map(|(before, _)| before);
        self.restore(sequencer, &self.before, map, self.retime.inverse())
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
        if self.tempo_maps.is_some() {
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
        tempo_map: Option<&TempoMap>,
        retime: EventSpaceRetime,
    ) -> EditResult {
        let Some(clip) = sequencer.clip_on(self.track_idx, self.clip_id) else {
            return EditResult::NoOp;
        };
        let was = clip.bounds().span();
        let Some((metadata, _)) = self.edit_clip(sequencer, |clip| {
            state.put_in(clip);
            (ClipMetadata::from_clip(self.track_idx, clip), retime)
        }) else {
            return EditResult::NoOp;
        };

        if let Some(map) = tempo_map {
            sequencer.set_tempo_map(map.clone());
        }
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
        set_sections,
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
    /// fitted and a marker keeps the other clip's. Undo takes the
    /// marker away.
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

    /// Regressions (code review 2026-12-27): the room check estimated the
    /// fitted length. Three beats from beat 2 fit to a whole bar, over the
    /// clip on the next bar, and must be refused; 27600 ticks fit to exactly
    /// the eight bars there are, and the estimate was a tick over.
    #[test]
    fn the_room_check_measures_the_fitted_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let shared = |start: i32, length: i32, next: i32| {
            let (mut sequencer, _) = sequencer_with(false);
            sequencer.set_tempo(time::bpm_to_tempo_us(120));
            sequencer.tracks_mut()[0].add_clip(&clip_at(next, bar));
            add_selected(&mut sequencer, &clip_at(start, length));
            sequencer
        };

        let sequencer = shared(bar / 4, bar * 3 / 4, bar);
        assert_eq!(
            RetimeClipEdit::fit_tempo(&sequencer).err(),
            Some(RetimeRefusal::NoRoomBeforeNextClip)
        );

        for length in [27_600, bar * 7 + bar / 2 + 1] {
            let mut sequencer = shared(0, length, bar * 8);
            let mut edit = RetimeClipEdit::fit_tempo(&sequencer).unwrap().unwrap();
            edit.edit(&mut sequencer);
            assert!(clip(&sequencer).end_tick() <= bar * 8);
        }
    }

    /// Regression (code review 2026-12-27): two beats at 120 fit to a bar at
    /// 240, an octave down to 120 again: the clip becomes a bar and no
    /// section is placed for a tempo that stays.
    #[test]
    fn a_fit_at_the_same_tempo_places_no_section() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with(false);
        sequencer.set_tempo(time::bpm_to_tempo_us(120));
        sequencer.tracks_mut()[0].add_clip(&clip_at(bar * 8, bar));
        add_selected(&mut sequencer, &clip_at(bar * 4, bar / 2));

        let mut edit = RetimeClipEdit::fit_tempo(&sequencer).unwrap().unwrap();
        edit.edit(&mut sequencer);
        assert_eq!(clip(&sequencer).region_length(), bar);
        assert!(sections(&sequencer).is_empty());
        edit.undo(&mut sequencer);
        assert_eq!(clip(&sequencer).region_length(), bar / 2);
    }

    /// With nothing to fit in the live section, Enter goes to the clip
    /// trimmed elsewhere, rather than doing nothing.
    #[test]
    fn enter_goes_on_to_the_trimmed_clip_when_the_live_section_is_whole() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut sequencer, _) = sequencer_with(false);
        sequencer.tracks_mut()[0].add_clip(&clip_at(0, bar));
        sequencer.tracks_mut()[0].add_clip(&clip_at(bar * 20, bar));
        let tempo = sequencer.tempo_us();
        set_sections(&mut sequencer, &[(bar * 4, tempo)]);
        add_selected(&mut sequencer, &clip_at(bar * 8, bar * 9 / 4));

        let mut edit = RetimeClipEdit::fit_tempo(&sequencer).unwrap().unwrap();
        edit.edit(&mut sequencer);
        assert_eq!(sequencer.tempo_map().first(), tempo, "the live one's kept");
        assert_eq!(clip(&sequencer).region_length(), bar * 2);
        assert_ne!(sequencer.tempo_at(bar * 8), tempo);
        assert_eq!(sequencer.tempo_at(bar * 20), tempo);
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
