//! The knob half of the capture buffer (`archive/730-track-automation.md`): what the
//! hand did to the knobs while the transport ran, and how `/` lands it in a
//! track's [`Automation`].
//!
//! Each turn is a [`Grip`]: from the moment the hand takes a knob to the
//! moment it lets go, with the moves between. Grips are stamped in **take
//! ticks**, counted from the take's start and never wrapping, and the ride
//! keeps where playback was heard over them ([`HeardPass`]): a new pass
//! starts at every loop wrap and every jump. So a move lands exactly where
//! it was heard, whatever the loop or the cursor did meanwhile, where the
//! notes beside it are framed by the loop's phase alone (`passes.rs`).
//!
//! [`Ride`] is the live one, kept by the sequencer; a commit reads it as a
//! [`TakenRide`], closed at the moment of the `/` and cut to what can land
//! on the track. Pure data, unit-tested at the bottom of the file.

use uuid::Uuid;

use crate::models::automation::{Automation, AutomationMove, move_in_force};
use crate::models::knobs::{KnobParams, PluginParam, knob_holding};

/// A stretch playback ran through without a jump: one pass of the loop, the
/// run-in to it included, or a linear run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeardPass {
    /// The take tick it starts at.
    from: i32,
    /// The arrangement tick heard there.
    tick: i32,
}

/// One turn of a knob.
#[derive(Clone, Debug)]
struct Grip {
    /// The track whose knob it is.
    track_id: Uuid,
    /// The parameter the knob held.
    param: PluginParam,
    /// The take tick the hand took it at.
    start: i32,
    /// The take tick the hand let go at, `None` while it holds on.
    end: Option<i32>,
    /// Where the knob stood as the hand took it, if known, then its moves,
    /// at take ticks.
    moves: Vec<AutomationMove>,
}

impl Grip {
    /// The hand takes the knob on `param` of track `track_id`, standing at
    /// `value` if known, at take tick `start`.
    fn begin(track_id: Uuid, param: PluginParam, value: Option<f64>, start: i32) -> Self {
        let mut grip = Self {
            track_id,
            param,
            start,
            end: None,
            moves: Vec::new(),
        };
        if let Some(value) = value {
            grip.push(start, value);
        }
        grip
    }

    /// The take tick of its last move, its start without one.
    fn last_tick(&self) -> i32 {
        self.moves.last().map_or(self.start, |&(tick, _)| tick)
    }

    /// Puts the knob at `value` at take tick `at`.
    fn push(&mut self, at: i32, value: f64) {
        if value.is_finite() {
            self.moves
                .push((at.max(self.last_tick()), value.clamp(0.0, 1.0)));
        }
    }

    /// Where the hand let go, exclusive: past its last move, so a turn over
    /// within a tick still has one. `now` while it holds on.
    fn end_by(&self, now: i32) -> i32 {
        self.end.unwrap_or(now).max(self.last_tick() + 1)
    }

    /// The value the hand had it at by take tick `at`.
    fn value_at(&self, at: i32) -> Option<f64> {
        move_in_force(&self.moves, at).map(|(_, value)| value)
    }

    /// Whether the knob was turned, not only held where it stood.
    fn turns(&self) -> bool {
        self.moves
            .iter()
            .any(|&(_, value)| value != self.moves[0].1)
    }
}

/// A knob the hand holds now, running or not.
#[derive(Clone, Copy, Debug)]
struct HeldKnob {
    /// The track whose knob it is.
    track_id: Uuid,
    /// Its parameter.
    param: PluginParam,
    /// Where it stands, if known.
    value: Option<f64>,
}

/// The knob moves of the take being played. See the module docs.
#[derive(Debug, Default)]
pub(in crate::core::sequencer) struct Ride {
    /// Where playback was heard, in order. Empty until the take is heard
    /// from.
    passes: Vec<HeardPass>,
    /// The last arrangement tick played in the newest pass.
    last_played: Option<i32>,
    /// The capture clock's tick less the take's, at the latest input: what
    /// places a pass of the notes' grid among the ride's.
    clock_offset: i32,
    /// The turns, in the order they began.
    grips: Vec<Grip>,
    /// The knobs the hand holds now, kept across takes.
    held: Vec<HeldKnob>,
}

impl Ride {
    /// A new take begins at arrangement tick `tick`. A knob still held is
    /// part of it, from where it stands.
    pub(in crate::core::sequencer) fn restart(&mut self, tick: i32) {
        self.passes = vec![HeardPass { from: 0, tick }];
        self.last_played = None;
        self.grips = self
            .held
            .iter()
            .map(|held| Grip::begin(held.track_id, held.param, held.value, 0))
            .collect();
    }

    /// Forgets the knobs held but those `is_held` says still are: a knob
    /// given another parameter, or a plugin swapped out, under the hand is
    /// let go of without a [`release`](Self::release) here.
    pub(in crate::core::sequencer) fn retain_held(
        &mut self,
        is_held: impl Fn(Uuid, PluginParam) -> bool,
    ) {
        self.held.retain(|held| is_held(held.track_id, held.param));
    }

    /// Forgets the take, with the transport stopped: what the hand still
    /// holds joins the next one at its [`restart`](Self::restart).
    pub(in crate::core::sequencer) fn clear(&mut self) {
        let held = std::mem::take(&mut self.held);
        *self = Self {
            held,
            ..Self::default()
        };
    }

    /// Playback played arrangement tick `tick`.
    pub(in crate::core::sequencer) fn played(&mut self, tick: i32) {
        self.last_played = Some(tick);
    }

    /// Playback moved to `tick`: a loop wrap, a jump, the start itself.
    pub(in crate::core::sequencer) fn jump(&mut self, tick: i32) {
        match (self.passes.last_mut(), self.last_played.take()) {
            // Nothing heard of the newest pass: it starts here instead.
            (Some(pass), None) => pass.tick = tick,
            (Some(&mut HeardPass { from, tick: start }), Some(last)) => {
                self.passes.push(HeardPass {
                    from: from + (last + 1 - start).max(0),
                    tick,
                });
            }
            (None, _) => self.passes.push(HeardPass { from: 0, tick }),
        }
    }

    /// The take tick of arrangement tick `playback`, played or about to be
    /// in the newest pass.
    pub(in crate::core::sequencer) fn now(&mut self, playback: i32) -> i32 {
        if self.passes.is_empty() {
            self.restart(playback);
        }
        self.take_tick(playback)
    }

    /// The take tick of arrangement tick `playback` in the newest pass, 0
    /// with none.
    fn take_tick(&self, playback: i32) -> i32 {
        self.passes
            .last()
            .map_or(0, |pass| pass.from + (playback - pass.tick).max(0))
    }

    /// Input stamped `clock` by the capture clock came at take tick `at`.
    pub(in crate::core::sequencer) fn mark_clock(&mut self, clock: i32, at: i32) {
        self.clock_offset = clock - at;
    }

    /// The hand took the knob on `param` of track `track_id`, which stood at
    /// `value`, at take tick `at`, or with the transport stopped (`None`).
    pub(in crate::core::sequencer) fn hold(
        &mut self,
        track_id: Uuid,
        param: PluginParam,
        value: Option<f64>,
        at: Option<i32>,
    ) {
        self.release(track_id, param, at);
        self.held.push(HeldKnob {
            track_id,
            param,
            value,
        });
        if let Some(at) = at {
            self.grips.push(Grip::begin(track_id, param, value, at));
        }
    }

    /// The hand turned the knob it holds to `value`.
    pub(in crate::core::sequencer) fn turn(
        &mut self,
        track_id: Uuid,
        param: PluginParam,
        value: f64,
        at: Option<i32>,
    ) {
        let holds = |held: &&mut HeldKnob| held.track_id == track_id && held.param == param;
        if let Some(held) = self.held.iter_mut().find(holds) {
            held.value = Some(value);
        }
        if let (Some(at), Some(grip)) = (at, self.open_grip(track_id, param)) {
            grip.push(at, value);
        }
    }

    /// The hand let go of the knob on `param` of track `track_id`.
    pub(in crate::core::sequencer) fn release(
        &mut self,
        track_id: Uuid,
        param: PluginParam,
        at: Option<i32>,
    ) {
        self.held
            .retain(|held| held.track_id != track_id || held.param != param);
        if let (Some(at), Some(grip)) = (at, self.open_grip(track_id, param)) {
            grip.end = Some(at.max(grip.start));
        }
    }

    /// The turn of that knob still going on.
    fn open_grip(&mut self, track_id: Uuid, param: PluginParam) -> Option<&mut Grip> {
        self.grips
            .iter_mut()
            .find(|grip| grip.end.is_none() && grip.track_id == track_id && grip.param == param)
    }

    /// The ride as a `/` at arrangement tick `playback` takes it, for the
    /// track `track_id` with `knobs` and `automation`: the turns of another
    /// track, and of a parameter none of its knobs holds now, are left out,
    /// and so is a parameter that was held but never turned, unless it has
    /// automation the hold was heard over.
    pub(in crate::core::sequencer) fn taken(
        &self,
        track_id: Uuid,
        knobs: &KnobParams,
        automation: &Automation,
        playback: i32,
    ) -> TakenRide {
        let now = self.take_tick(playback);
        let of = |param: PluginParam| {
            move |grip: &&Grip| grip.track_id == track_id && grip.param == param
        };
        let lands = |grip: &&Grip| {
            grip.track_id == track_id
                && knob_holding(knobs, grip.param).is_some()
                && (automation.has_moves(grip.param)
                    || self.grips.iter().filter(of(grip.param)).any(Grip::turns))
        };
        TakenRide {
            passes: self.passes.clone(),
            clock_offset: self.clock_offset,
            grips: self
                .grips
                .iter()
                .filter(lands)
                .map(|grip| Grip {
                    end: Some(grip.end_by(now)),
                    ..grip.clone()
                })
                .collect(),
        }
    }
}

/// A ride as a commit takes it, and keeps it for `,`/`.`: the turns that can
/// land on its track, each with its end.
#[derive(Clone, Debug, Default)]
pub(crate) struct TakenRide {
    /// Where playback was heard, in order.
    passes: Vec<HeardPass>,
    /// The capture clock's tick less the take's.
    clock_offset: i32,
    /// The turns, in the order they began, each with an end.
    grips: Vec<Grip>,
}

impl TakenRide {
    /// Whether there is nothing to land.
    pub(crate) fn is_empty(&self) -> bool {
        self.grips.is_empty()
    }

    /// The take tick of the last move.
    fn last_move(&self) -> Option<i32> {
        self.grips
            .iter()
            .filter_map(|grip| grip.moves.last())
            .map(|&(tick, _)| tick)
            .max()
    }

    /// The last move in the capture clock's ticks, as the notes are stamped.
    pub(super) fn last_move_clock(&self) -> Option<i32> {
        self.last_move().map(|tick| tick + self.clock_offset)
    }

    /// Every move's tick in the capture clock's numbering.
    pub(super) fn moves_clock(&self) -> impl Iterator<Item = i32> + '_ {
        self.grips
            .iter()
            .flat_map(|grip| &grip.moves)
            .map(|&(tick, _)| tick + self.clock_offset)
    }

    /// The pass heard at take tick `at`, the first for a tick before it.
    fn pass_at(&self, at: i32) -> usize {
        self.passes
            .partition_point(|pass| pass.from <= at)
            .saturating_sub(1)
    }

    /// The pass heard at `clock`, a tick of the capture clock. Asked for the
    /// middle of a loop pass, so the few ticks the clock is nudged by at a
    /// wrap never name its neighbour.
    pub(super) fn pass_at_clock(&self, clock: i32) -> usize {
        self.pass_at(clock - self.clock_offset)
    }

    /// The pass holding the last move: what a ride alone lands while looping
    /// (decision 9).
    pub(in crate::core::sequencer) fn last_pass(&self) -> usize {
        self.last_move().map_or(0, |tick| self.pass_at(tick))
    }

    /// The passes a knob was moved in, in order, those after `last` left
    /// out.
    pub(super) fn passes_moved_in(&self, last: usize) -> Vec<usize> {
        let moves = self.grips.iter().flat_map(|grip| &grip.moves);
        let mut passes: Vec<usize> = moves
            .map(|&(tick, _)| self.pass_at(tick))
            .filter(|&pass| pass <= last)
            .collect();
        passes.sort_unstable();
        passes.dedup();
        passes
    }

    /// The stretch of pass `index` heard inside the arrangement span
    /// `within`, in take ticks, with what to add for the arrangement's.
    fn stretch(&self, index: usize, within: Option<(i32, i32)>) -> Option<(i32, i32, i32)> {
        let pass = self.passes.get(index)?;
        let shift = pass.tick - pass.from;
        let (first, end) = within.unwrap_or((0, i32::MAX));
        let next = self
            .passes
            .get(index + 1)
            .map_or(i32::MAX, |next| next.from);
        let from = pass.from.max(first.saturating_sub(shift));
        let to = next.min(end.saturating_sub(shift));
        (from < to).then_some((from, to, shift))
    }

    /// The stretches a landing takes: pass `pass`, or every pass of a take
    /// that didn't loop.
    fn stretches(&self, pass: Option<usize>, within: Option<(i32, i32)>) -> Vec<(i32, i32, i32)> {
        let passes = match pass {
            Some(pass) => pass..pass + 1,
            None => 0..self.passes.len(),
        };
        passes
            .filter_map(|index| self.stretch(index, within))
            .collect()
    }

    /// Whether the hand held a knob anywhere in what
    /// [`land`](Self::land) would take.
    pub(in crate::core::sequencer) fn reaches(
        &self,
        pass: Option<usize>,
        within: Option<(i32, i32)>,
    ) -> bool {
        self.stretches(pass, within).iter().any(|&(from, to, _)| {
            self.grips
                .iter()
                .any(|grip| grip.start < to && grip.end_by(0) > from)
        })
    }

    /// `old` with pass `pass` of the ride landed in it, or all of one that
    /// didn't loop (`None`), only what was heard inside the arrangement span
    /// `within` when a marquee frames it.
    ///
    /// Each grip replaces what it covered and nothing more (decision 11).
    /// Where the track had nothing for a parameter yet, the value it stood
    /// at before its first turn goes in at tick 0 (decision 10), and one
    /// turned before the pass began counts as a move at its start: nothing
    /// chased it back, so that is what was heard (decision 13).
    pub(in crate::core::sequencer) fn land(
        &self,
        pass: Option<usize>,
        within: Option<(i32, i32)>,
        old: &Automation,
    ) -> Automation {
        let stretches = self.stretches(pass, within);
        let mut landed = old.clone();
        let mut params: Vec<PluginParam> = self.grips.iter().map(|grip| grip.param).collect();
        params.sort_unstable();
        params.dedup();
        for param in params {
            let grips: Vec<&Grip> = self
                .grips
                .iter()
                .filter(|grip| grip.param == param)
                .collect();
            // `(start, end, moves)`, in arrangement ticks.
            let mut pieces: Vec<(i32, i32, Vec<AutomationMove>)> = Vec::new();
            for &(from, to, shift) in &stretches {
                let held_into = |grip: &&&Grip| grip.start <= from && grip.end_by(0) > from;
                if grips.iter().find(held_into).is_none()
                    && old.in_force(param, from + shift).is_none()
                    && let Some(value) = last_value_before(&grips, from)
                {
                    let tick = from + shift;
                    pieces.push((tick, tick + 1, vec![(tick, value)]));
                }
                for grip in &grips {
                    let (start, end) = (grip.start.max(from), grip.end_by(0).min(to));
                    if start >= end {
                        continue;
                    }
                    let entry = grip.value_at(start).map(|value| (start + shift, value));
                    let turned = grip
                        .moves
                        .iter()
                        .filter(|&&(tick, _)| tick > start)
                        .map(|&(tick, value)| (tick + shift, value));
                    pieces.push((
                        start + shift,
                        end + shift,
                        entry.into_iter().chain(turned).collect(),
                    ));
                }
            }
            let before_the_first = grips.iter().find_map(|grip| grip.moves.first());
            if let Some(&(_, value)) = before_the_first.filter(|_| !pieces.is_empty()) {
                landed.start_at(param, value);
            }
            for (start, end, moves) in pieces {
                landed.replace(param, start, end, &moves);
            }
        }
        landed
    }
}

/// Where the hand had left a parameter by take tick `at`, from its `grips`.
fn last_value_before(grips: &[&Grip], at: i32) -> Option<f64> {
    grips
        .iter()
        .filter(|grip| grip.start < at)
        .filter_map(|grip| grip.value_at(at))
        .next_back()
}

#[cfg(test)]
mod tests {
    use crate::models::knobs::{UNASSIGNED_KNOBS, test_param};

    use super::*;

    const CUTOFF: PluginParam = test_param(714);
    const TRACK: Uuid = Uuid::from_u128(1);
    const LOOP: i32 = 1000;

    /// The knobs of a track with knob 0 on the cutoff.
    fn knobs() -> KnobParams {
        let mut knobs = UNASSIGNED_KNOBS;
        knobs[0] = Some(CUTOFF);
        knobs
    }

    fn old(moves: &[AutomationMove]) -> Automation {
        Automation::from_saved([(CUTOFF, moves.to_vec())])
    }

    /// A ride over a loop of [`LOOP`] ticks from 0, `passes` of it played,
    /// with the turns `grips`: each the take ticks it was held over, where
    /// the knob stood, and its moves.
    fn looped(passes: i32, grips: &[(i32, i32, f64, &[AutomationMove])]) -> Ride {
        let mut ride = Ride::default();
        ride.restart(0);
        for _ in 1..passes {
            ride.played(LOOP - 1);
            ride.jump(0);
        }
        turn(&mut ride, grips);
        ride
    }

    fn turn(ride: &mut Ride, grips: &[(i32, i32, f64, &[AutomationMove])]) {
        for &(start, end, value, moves) in grips {
            ride.hold(TRACK, CUTOFF, Some(value), Some(start));
            for &(at, value) in moves {
                ride.turn(TRACK, CUTOFF, value, Some(at));
            }
            ride.release(TRACK, CUTOFF, Some(end));
        }
    }

    fn taken(ride: &Ride, old: &Automation) -> TakenRide {
        ride.taken(TRACK, &knobs(), old, LOOP)
    }

    /// The last pass of `ride` landed over `moves`.
    fn last_pass_over(ride: &Ride, moves: &[AutomationMove]) -> Vec<AutomationMove> {
        let old = old(moves);
        let taken = taken(ride, &old);
        let landed = taken.land(Some(taken.last_pass()), None, &old);
        landed.moves(CUTOFF).to_vec()
    }

    /// The first ride keeps the sound before it, and lands only its own
    /// pass, where it was heard.
    #[test]
    fn a_first_ride_lands_its_last_pass_and_the_value_before_it() {
        let ride = looped(3, &[(2100, 2300, 0.1, &[(2150, 0.2), (2200, 0.4)])]);
        assert_eq!(
            last_pass_over(&ride, &[]),
            [(0, 0.1), (100, 0.1), (150, 0.2), (200, 0.4)]
        );
    }

    /// Riding the same stretch twice leaves nothing of the first, and
    /// nothing is pinned where the second lets go.
    #[test]
    fn a_second_ride_replaces_the_first_over_its_grip() {
        let first = [(0, 0.1), (100, 0.2), (200, 0.3), (800, 0.9)];
        let ride = looped(1, &[(90, 400, 0.5, &[(150, 0.6)])]);
        assert_eq!(
            last_pass_over(&ride, &first),
            [(0, 0.1), (90, 0.5), (150, 0.6), (800, 0.9)]
        );
    }

    /// Between two grips the old curve was what played, so it stays.
    #[test]
    fn two_grips_keep_the_old_curve_between_them() {
        let curve = [(0, 0.1), (100, 0.2), (500, 0.3), (700, 0.4)];
        let ride = looped(
            1,
            &[(50, 200, 0.1, &[(60, 0.8)]), (600, 800, 0.3, &[(650, 0.7)])],
        );
        assert_eq!(
            last_pass_over(&ride, &curve),
            [
                (0, 0.1),
                (50, 0.1),
                (60, 0.8),
                (500, 0.3),
                (600, 0.3),
                (650, 0.7)
            ]
        );
    }

    /// Turned in pass 1 and played on: with nothing to chase it back, pass 2
    /// starts where the hand left it. With automation there it was chased.
    #[test]
    fn a_knob_turned_in_an_earlier_pass_counts_at_the_start() {
        let grips: &[(i32, i32, f64, &[AutomationMove])] = &[
            (100, 200, 0.1, &[(150, 0.5)]),
            (1600, 1700, 0.5, &[(1650, 0.8)]),
        ];
        let ride = looped(2, grips);
        assert_eq!(
            last_pass_over(&ride, &[]),
            [(0, 0.5), (600, 0.5), (650, 0.8)]
        );
        assert_eq!(
            last_pass_over(&ride, &[(0, 0.3)]),
            [(0, 0.3), (600, 0.5), (650, 0.8)]
        );
    }

    /// A pass of notes after the turn holds the value it was played at,
    /// and the song before the loop keeps the one from before the turn.
    #[test]
    fn a_pass_without_a_turn_still_lands_the_value_set_before_it() {
        let mut ride = Ride::default();
        ride.restart(4000);
        turn(&mut ride, &[(100, 200, 0.1, &[(150, 0.5)])]);
        ride.played(4999);
        ride.jump(4000);
        let none = old(&[]);
        let landed = taken(&ride, &none).land(Some(1), None, &none);
        assert_eq!(landed.moves(CUTOFF), [(0, 0.1), (4000, 0.5)]);
    }

    /// A knob held across the wrap lands from the pass's start, whatever
    /// was there.
    #[test]
    fn a_grip_held_across_the_wrap_lands_from_the_start() {
        let ride = looped(2, &[(900, 1300, 0.1, &[(950, 0.5), (1200, 0.6)])]);
        assert_eq!(
            last_pass_over(&ride, &[(0, 0.3), (250, 0.4), (500, 0.9)]),
            [(0, 0.5), (200, 0.6), (500, 0.9)]
        );
    }

    /// The run-in to a loop is heard where it plays, not at the loop's
    /// phase, and a jump goes on where it lands.
    #[test]
    fn moves_land_where_they_were_heard_across_a_run_in_and_a_jump() {
        let mut ride = Ride::default();
        ride.restart(0);
        turn(&mut ride, &[(100, 200, 0.1, &[(150, 0.2)])]);
        ride.played(499);
        ride.jump(8000);
        turn(&mut ride, &[(600, 700, 0.2, &[(650, 0.3)])]);
        let none = old(&[]);
        let landed = taken(&ride, &none).land(None, None, &none);
        assert_eq!(
            landed.moves(CUTOFF),
            [
                (0, 0.1),
                (100, 0.1),
                (150, 0.2),
                (8000, 0.2),
                (8100, 0.2),
                (8150, 0.3)
            ]
        );
    }

    /// A start reported after the take began moves the pass, not adds one.
    #[test]
    fn a_jump_before_anything_is_heard_moves_the_start() {
        let mut ride = Ride::default();
        ride.restart(0);
        ride.jump(500);
        assert_eq!(ride.passes, [HeardPass { from: 0, tick: 500 }]);
        assert_eq!(ride.now(510), 10);
    }

    /// Only what was heard inside a marquee lands, entering at the value
    /// the hand had there.
    #[test]
    fn a_marquee_limits_the_ride_to_its_span() {
        let moves: &[AutomationMove] = &[(200, 0.2), (400, 0.4), (600, 0.6)];
        let ride = looped(1, &[(100, 900, 0.1, moves)]);
        let curve = old(&[(0, 0.0), (350, 0.9), (700, 1.0)]);
        let taken = taken(&ride, &curve);
        let landed = taken.land(Some(0), Some((300, 500)), &curve);
        assert_eq!(
            landed.moves(CUTOFF),
            [(0, 0.0), (300, 0.2), (400, 0.4), (700, 1.0)]
        );
        assert!(taken.reaches(Some(0), Some((300, 500))));
        assert!(!taken.reaches(Some(0), Some((900, 1000))));
    }

    /// A knob only held where it stood is no ride, unless it was held over
    /// automation: that is how an old ride is cleared while playing.
    #[test]
    fn a_hold_without_a_turn_only_counts_over_automation() {
        let ride = looped(1, &[(100, 400, 0.5, &[])]);
        assert!(taken(&ride, &old(&[])).is_empty());
        assert_eq!(
            last_pass_over(&ride, &[(0, 0.1), (200, 0.2), (600, 0.3)]),
            [(0, 0.1), (100, 0.5), (600, 0.3)]
        );
    }

    /// Turned all at once (a ⌘-click to the default): one move, and the old
    /// curve goes on from its next.
    #[test]
    fn a_turn_within_one_tick_lands_its_last_value() {
        let ride = looped(1, &[(100, 100, 0.1, &[(100, 0.5)])]);
        assert_eq!(
            last_pass_over(&ride, &[(0, 0.2), (101, 0.3)]),
            [(0, 0.2), (100, 0.5), (101, 0.3)]
        );
    }

    /// Stopped, a turn is heard nowhere, but a knob held into a start is
    /// part of the take from where it stands.
    #[test]
    fn only_a_knob_held_into_the_start_is_kept_from_before_it() {
        let mut ride = Ride::default();
        ride.hold(TRACK, CUTOFF, Some(0.1), None);
        ride.turn(TRACK, CUTOFF, 0.4, None);
        ride.restart(0);
        ride.turn(TRACK, CUTOFF, 0.6, Some(50));
        assert_eq!(last_pass_over(&ride, &[(0, 0.0)]), [(0, 0.4), (50, 0.6)]);

        ride.release(TRACK, CUTOFF, None);
        ride.restart(0);
        assert!(taken(&ride, &old(&[(0, 0.0)])).is_empty());
    }

    /// Another track's knob, or one put on something else since, isn't this
    /// track's to land.
    #[test]
    fn only_the_tracks_own_knobs_are_taken() {
        let ride = looped(1, &[(0, 10, 0.1, &[(5, 0.5)])]);
        let none = old(&[]);
        assert!(!ride.taken(TRACK, &knobs(), &none, 10).is_empty());
        let other = Uuid::from_u128(2);
        assert!(ride.taken(other, &knobs(), &none, 10).is_empty());
        assert!(ride.taken(TRACK, &UNASSIGNED_KNOBS, &none, 10).is_empty());
    }

    #[test]
    fn the_passes_to_step_through_are_those_with_a_move() {
        let moved: &[AutomationMove] = &[(2500, 0.6)];
        let ride = looped(
            4,
            &[(100, 200, 0.1, &[(150, 0.5)]), (2400, 2600, 0.5, moved)],
        );
        let taken = taken(&ride, &old(&[]));
        assert_eq!(taken.last_pass(), 2);
        assert_eq!(taken.passes_moved_in(2), [0, 2]);
        assert_eq!(taken.pass_at_clock(-400), 0, "a take begun mid-pass");
    }
}
