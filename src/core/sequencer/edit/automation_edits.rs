//! Undoable operations on a track's automation (`archive/730-track-automation.md`),
//! and what the edits that carry it along share: [`AutomationSwap`], one
//! track's automation before and after an edit, and the whole arrangement's
//! snapshots a time edit puts back. Both are cheap to keep, since
//! [`Automation`] shares its curves until one is written.
//!
//! - [`LandRideEdit`]: a running `/` with knob moves and nothing for a clip.
//!   A take with notes lands its ride through its own edit instead, which
//!   holds a [`RideLanding`].
//! - [`ClearAutomationSpanEdit`]: the `Delete` of a knob's lane.

use crate::core::sequencer::capture::{MarqueeRefusal, RidePasses, TakenRide};
use crate::models::automation::Automation;
use crate::models::knobs::PluginParam;

use super::super::Sequencer;
use super::EditResult;
use super::pass_steps::{PassRefusal, PassStep, PassStepEdit, Passes};

/// One track's automation before and after an edit.
#[derive(Clone)]
pub(super) struct AutomationSwap {
    /// The track's position.
    track_idx: usize,
    /// Its automation before the edit.
    before: Automation,
    /// Its automation after.
    after: Automation,
}

impl AutomationSwap {
    /// The automation of the track at `track_idx` as `edit` leaves it.
    /// `None` with no such track.
    pub(super) fn editing(
        sequencer: &Sequencer,
        track_idx: usize,
        edit: impl FnOnce(&mut Automation),
    ) -> Option<Self> {
        let before = sequencer.tracks().get(track_idx)?.automation().clone();
        let mut after = before.clone();
        edit(&mut after);
        Some(Self {
            track_idx,
            before,
            after,
        })
    }

    /// Whether the edit leaves the automation as it was.
    fn is_noop(&self) -> bool {
        self.before == self.after
    }

    /// Gives the track its automation after the edit.
    pub(super) fn apply(&self, sequencer: &mut Sequencer) {
        sequencer.set_track_automation(self.track_idx, &self.after);
    }

    /// Gives it back the one before.
    pub(super) fn revert(&self, sequencer: &mut Sequencer) {
        sequencer.set_track_automation(self.track_idx, &self.before);
    }
}

impl Sequencer {
    /// Gives the track at `track_idx` `automation`.
    fn set_track_automation(&mut self, track_idx: usize, automation: &Automation) {
        if let Some(track) = self.tracks_mut().get_mut(track_idx) {
            track.set_automation(automation.clone());
        }
    }

    /// Runs `edit` on every track's automation, for an edit that moves time,
    /// and returns the automation from before, for its undo.
    pub(super) fn edit_all_automation(
        &mut self,
        edit: impl Fn(&mut Automation),
    ) -> Vec<Automation> {
        self.tracks_mut()
            .iter_mut()
            .map(|track| {
                let before = track.automation().clone();
                edit(track.automation_mut());
                before
            })
            .collect()
    }

    /// Puts back what [`edit_all_automation`](Self::edit_all_automation)
    /// returned.
    pub(super) fn restore_all_automation(&mut self, before: &[Automation]) {
        for (track, automation) in self.tracks_mut().iter_mut().zip(before) {
            track.set_automation(automation.clone());
        }
    }

    /// Whether the edit that returned `before` moved any automation.
    pub(super) fn automation_moved_from(&self, before: &[Automation]) -> bool {
        let mut pairs = self.tracks().iter().zip(before);
        pairs.any(|(track, before)| !track.automation().is_same(before))
    }

    /// Whether any track has a knob move at or after `tick`: whether an edit
    /// moving time from there has automation to move.
    pub(super) fn any_automation_at_or_after(&self, tick: i32) -> bool {
        self.tracks()
            .iter()
            .any(|track| track.automation().any_at_or_after(tick))
    }
}

/// The ride a running `/` lands on its track, in the same undo step as the
/// take's notes (decision 8).
pub(super) struct RideLanding {
    /// The track's automation without and with the pass shown.
    swap: AutomationSwap,
    /// The arrangement span a marquee limits it to.
    within: Option<(i32, i32)>,
}

impl RideLanding {
    /// `ride` landed on the track at `track_idx`: pass `pass` of it, or all
    /// of one that didn't loop, inside `within`. `None` with nothing ridden.
    pub(super) fn new(
        sequencer: &Sequencer,
        track_idx: usize,
        ride: &TakenRide,
        pass: Option<usize>,
        within: Option<(i32, i32)>,
    ) -> Option<Self> {
        if ride.is_empty() {
            return None;
        }
        let swap = AutomationSwap::editing(sequencer, track_idx, |automation| {
            *automation = ride.land(pass, within, automation);
        })?;
        Some(Self { swap, within })
    }

    /// Lands the ride.
    pub(super) fn apply(&self, sequencer: &mut Sequencer) {
        self.swap.apply(sequencer);
    }

    /// Takes it back.
    pub(super) fn revert(&self, sequencer: &mut Sequencer) {
        self.swap.revert(sequencer);
    }

    /// `,`/`.` to pass `pass` of `ride`: from the pass shown to that one,
    /// landed over the automation from before the commit, so passes never
    /// stack (decision 16).
    pub(super) fn step(&self, ride: &TakenRide, pass: usize) -> AutomationSwap {
        AutomationSwap {
            track_idx: self.swap.track_idx,
            before: self.swap.after.clone(),
            after: ride.land(Some(pass), self.within, &self.swap.before),
        }
    }

    /// Takes in a pass step's `swap`: the ride lands the pass it shows from
    /// now on.
    pub(super) fn absorb(&mut self, swap: &AutomationSwap) {
        self.swap.after = swap.after.clone();
    }
}

/// A running `/` with knob moves and nothing for a clip (decision 9): they
/// land on the selected track, whatever clips are there. Like the commits
/// with notes, the first `edit()` clears the capture buffer and a looping
/// one can be stepped through its earlier passes.
pub(crate) struct LandRideEdit {
    /// The ride on the track.
    landing: RideLanding,
    /// `true` until the first `edit()` has cleared the capture buffer.
    consume_capture: bool,
    /// What `,`/`.` can step the ride through.
    passes: Passes<RidePasses>,
}

impl LandRideEdit {
    /// The ride in the capture buffer, inside the arrangement span `within`
    /// when a marquee frames it. `Ok(None)` with nothing to land: nothing
    /// ridden, notes in the buffer (which a clip should have taken), or no
    /// change to what the track has. `Err` when the marquee holds none of
    /// it.
    pub(crate) fn from_running_capture(
        sequencer: &Sequencer,
        within: Option<(i32, i32)>,
    ) -> Result<Option<Self>, MarqueeRefusal> {
        let ride = sequencer.taken_ride();
        let Some(track_idx) = sequencer.selected_track_index() else {
            return Ok(None);
        };
        if sequencer.capture_clip.has_notes() || ride.is_empty() {
            return Ok(None);
        }
        let looping = sequencer.playback_is_looping();
        let pass = looping.then(|| ride.last_pass());
        if within.is_some() && !ride.reaches(pass, within) {
            return Err(MarqueeRefusal::NoKnobTurned);
        }
        let landing = RideLanding::new(sequencer, track_idx, &ride, pass, within)
            .filter(|landing| !landing.swap.is_noop());
        Ok(landing.map(|landing| Self {
            landing,
            consume_capture: true,
            passes: Passes::running(looping.then_some(RidePasses), ride),
        }))
    }

    /// Lands the ride and, once, clears the capture buffer.
    pub(super) fn edit(&mut self, sequencer: &mut Sequencer) -> EditResult {
        self.landing.apply(sequencer);
        if self.consume_capture {
            self.passes.keep(sequencer);
            sequencer.reset_capture();
            self.consume_capture = false;
        }
        EditResult::AutomationChanged
    }

    /// Takes it back.
    pub(super) fn undo(&mut self, sequencer: &mut Sequencer) -> EditResult {
        self.landing.revert(sequencer);
        EditResult::AutomationChanged
    }

    /// The step `,` or `.` makes, with its footer line, or why there is
    /// none. The caller has checked this is the newest undo step.
    pub(crate) fn step_pass(&self, step: PassStep) -> Result<(PassStepEdit, String), PassRefusal> {
        let (kept, index) = self.passes.step(step)?;
        let swap = self.landing.step(&kept.ride, kept.ride_pass(index));
        Ok((PassStepEdit::of_ride(swap, index), kept.label(index)))
    }

    /// Takes in the edit recorded on top, `step` when it is a pass step
    /// ([`Passes::absorb`]). Whether the step was taken in.
    pub(super) fn absorb(&mut self, step: Option<&PassStepEdit>) -> bool {
        let Some(step) = self.passes.absorb(step, None) else {
            return false;
        };
        step.put_in_ride(Some(&mut self.landing));
        true
    }
}

/// A knob lane's `Delete` (decision 21): the moves of one parameter of one
/// track in a span of arrangement ticks, removed and nothing written in
/// their place, so the value before the span holds until the next move.
pub(crate) struct ClearAutomationSpanEdit(AutomationSwap);

impl ClearAutomationSpanEdit {
    /// `param`'s moves in `start..end` on the track at `track_idx`. `None`
    /// when there are none.
    pub(crate) fn new(
        sequencer: &Sequencer,
        track_idx: usize,
        param: PluginParam,
        start: i32,
        end: i32,
    ) -> Option<Self> {
        AutomationSwap::editing(sequencer, track_idx, |automation| {
            automation.remove_span(param, start, end);
        })
        .filter(|swap| !swap.is_noop())
        .map(Self)
    }

    /// Removes the moves.
    pub(super) fn edit(&mut self, sequencer: &mut Sequencer) -> EditResult {
        self.0.apply(sequencer);
        EditResult::AutomationChanged
    }

    /// Puts them back.
    pub(super) fn undo(&mut self, sequencer: &mut Sequencer) -> EditResult {
        self.0.revert(sequencer);
        EditResult::AutomationChanged
    }
}

#[cfg(test)]
mod tests {
    use undo::Record;

    use crate::core::sequencer::edit::{
        DeleteTimeEdit, DuplicateClipsEdit, DuplicateTimeEdit, InsertSilenceEdit, SequencerEdit,
    };
    use crate::core::sequencer::test_support::{clip_at, test_sequencer};
    use crate::models::automation::AutomationMove;
    use crate::models::knobs::test_param;

    use super::*;

    const CUTOFF: PluginParam = test_param(714);

    /// Track 1 with a clip over `[0, 1000)` and moves of [`CUTOFF`] at 0,
    /// 500 and 2000; track 0 with neither.
    fn sequencer() -> Sequencer {
        let mut sequencer = test_sequencer();
        let track = &mut sequencer.tracks_mut()[1];
        track.add_clip(&clip_at(0, 1000));
        let moves = vec![(0, 0.1), (500, 0.5), (2000, 0.9)];
        track.set_automation(Automation::from_saved([(CUTOFF, moves)]));
        sequencer
    }

    fn moves(sequencer: &Sequencer) -> Vec<AutomationMove> {
        sequencer.tracks()[1].automation().moves(CUTOFF).to_vec()
    }

    /// Records `edit`, checks the moves it leaves, and that an undo and a
    /// redo go between the two.
    fn check(mut sequencer: Sequencer, edit: SequencerEdit, after: &[AutomationMove]) {
        let before = moves(&sequencer);
        let mut record = Record::new();
        record.edit(&mut sequencer, edit);
        assert_eq!(moves(&sequencer), after);
        record.undo(&mut sequencer);
        assert_eq!(moves(&sequencer), before);
        record.redo(&mut sequencer);
        assert_eq!(moves(&sequencer), after);
    }

    /// Inserting time moves the later moves on with it, even where no clip
    /// is left to move (decision 19).
    #[test]
    fn insert_time_carries_the_automation() {
        let sequencer = sequencer();
        let edit = InsertSilenceEdit::from_time_range(&sequencer, 1500, 1600).unwrap();
        let after = [(0, 0.1), (500, 0.5), (2100, 0.9)];
        check(sequencer, edit.into(), &after);
    }

    /// Deleting time takes the span's moves with it; the value they left in
    /// force still holds after the cut.
    #[test]
    fn delete_time_carries_the_automation() {
        let sequencer = sequencer();
        let edit = DeleteTimeEdit::from_time_range(&sequencer, 1500, 1900).unwrap();
        let after = [(0, 0.1), (500, 0.5), (1600, 0.9)];
        check(sequencer, edit.into(), &after);
    }

    /// Duplicating time moves what is later on and copies none (decision
    /// 20).
    #[test]
    fn duplicate_time_moves_the_automation_and_copies_none() {
        let sequencer = sequencer();
        let edit = DuplicateTimeEdit::from_time_range(&sequencer, 0, 1000).unwrap();
        let after = [(0, 0.1), (500, 0.5), (3000, 0.9)];
        check(sequencer, edit.into(), &after);
    }

    /// A duplicated clip brings no knob moves, which is what the track's
    /// automation is for.
    #[test]
    fn a_duplicated_clip_brings_no_automation() {
        let sequencer = sequencer();
        let edit = DuplicateClipsEdit::from_track_span(&sequencer, 0, 1, 0, 1000).unwrap();
        let before = moves(&sequencer);
        check(sequencer, edit.into(), &before);
    }

    /// A lane's `Delete` removes the span's moves and writes nothing: the
    /// value before it holds on. A span with none is no edit.
    #[test]
    fn clearing_a_span_removes_its_moves_only() {
        let sequencer = sequencer();
        let clear = |start, end| ClearAutomationSpanEdit::new(&sequencer, 1, CUTOFF, start, end);
        assert!(clear(501, 2000).is_none());
        let edit = clear(400, 2000).unwrap();
        check(sequencer, edit.into(), &[(0, 0.1), (2000, 0.9)]);
    }
}
