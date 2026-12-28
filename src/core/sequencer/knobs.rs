//! The knob panel's sequencer side (`archive/400-parameter-knobs.md`): what each
//! track's knobs drive, set by a project load, and the hand turning them.
//! Turning a knob is not undoable, like volume and pan; assigning one is
//! (`SetKnobParamEdit`). The parameter itself is set by the view, straight on
//! the plugin; here a turn counts for the unsaved prompt, holds off playback
//! and goes into the [`Ride`](super::capture::Ride), which `/` lands on the
//! track (`archive/730-track-automation.md`).

use uuid::Uuid;

use crate::core::time;
#[cfg(test)]
use crate::models::knobs::KnobParams;
use crate::models::knobs::PluginParam;

use super::Sequencer;
use super::capture::TakenRide;

impl Sequencer {
    /// Gives the track at `track_idx` `knobs`. Out-of-range indices are
    /// ignored.
    #[cfg(test)]
    pub(crate) fn set_track_knobs(&mut self, track_idx: usize, knobs: KnobParams) {
        if let Some(track) = self.tracks.get_mut(track_idx) {
            track.set_knobs(knobs);
        }
    }

    /// The hand took hold of knob `knob` of the track at `track_idx`, which
    /// stood at `start` (normalized, if known), at `tick`, its `clock_tick`:
    /// a drag in the knob panel, or a turn beginning in the plugin's editor.
    /// Playback lets go of its parameter until
    /// [`release_knob`](Self::release_knob) (`400` decision 6), and while
    /// running the ride counts it as replacing what the track holds from
    /// here (`archive/730-track-automation.md` decision 11). Out-of-range indices
    /// are ignored.
    pub(crate) fn hold_knob(
        &mut self,
        track_idx: usize,
        knob: usize,
        start: Option<f64>,
        tick: i32,
    ) {
        let Some(track) = self.tracks.get_mut(track_idx) else {
            return;
        };
        track.hold_knob(knob);
        if let Some((track_id, param)) = self.ridden_param(track_idx, knob) {
            let at = self.mark_ride_clock(tick);
            self.ride.hold(track_id, param, start, at);
        }
    }

    /// The hand let go of knob `knob` of the track at `track_idx` at `tick`,
    /// its `clock_tick`. Out-of-range indices are ignored.
    pub(crate) fn release_knob(&mut self, track_idx: usize, knob: usize, tick: i32) {
        if let Some(track) = self.tracks.get_mut(track_idx) {
            track.release_knob(knob);
        }
        if let Some((track_id, param)) = self.ridden_param(track_idx, knob) {
            let at = self.mark_ride_clock(tick);
            self.ride.release(track_id, param, at);
        }
    }

    /// The hand turned knob `knob` of the track at `track_idx` to `value`
    /// (normalized, clamped to `0.0..=1.0`) at `tick`, its `clock_tick` — a
    /// drag in the knob panel, or the parameter's control turned in the
    /// plugin's editor. Counts toward the unsaved prompt
    /// (`archive/400-parameter-knobs.md` decision 9), and a held knob's turn goes
    /// into the ride: a move outside a turn is the plugin's own doing, a
    /// preset it loaded. Out-of-range indices are ignored.
    pub(crate) fn turn_knob(&mut self, track_idx: usize, knob: usize, value: f64, tick: i32) {
        let value = value.clamp(0.0, 1.0);
        let Some(track) = self.tracks.get_mut(track_idx) else {
            return;
        };
        track.set_knob_by_hand(knob, value);
        if !track.is_knob_held(knob) {
            return;
        }
        if let Some((track_id, param)) = self.ridden_param(track_idx, knob) {
            let at = self.mark_ride_clock(tick);
            self.ride.turn(track_id, param, value, at);
        }
    }

    /// The plugin on the track at `track_idx` loaded a preset. Out-of-range
    /// indices are ignored.
    pub(crate) fn count_plugin_change(&mut self, track_idx: usize) {
        if let Some(track) = self.tracks.get_mut(track_idx) {
            track.count_plugin_change();
        }
    }

    /// The track at `track_idx` and the parameter its knob `knob` drives, as
    /// the ride names them.
    fn ridden_param(&self, track_idx: usize, knob: usize) -> Option<(Uuid, PluginParam)> {
        let track = self.tracks.get(track_idx)?;
        Some((track.id(), (*track.knobs().get(knob)?)?))
    }

    /// The take tick of input stamped `tick` by the capture clock, telling
    /// the ride how the two numberings sit. A stamp is when the input
    /// happened and it is read a little later, so the take tick is
    /// playback's now less that lag: the clock agrees with playback in phase
    /// only (`150-clock-position-sync.md`), and the lag is far under half a
    /// loop. `None` while stopped, where a turn has no place in time.
    pub(super) fn mark_ride_clock(&mut self, tick: i32) -> Option<i32> {
        if !self.is_running() {
            return None;
        }
        let playback = self.playback_tick();
        let now = self.ride.now(playback);
        let apart = playback - tick;
        let lag = apart - time::snap_to_grid(apart, self.capture_loop_length());
        let at = (now - lag.max(0)).max(0);
        self.ride.mark_clock(tick, at);
        Some(at)
    }

    /// Playback moved to `tick` (a wrap, a jump, a start): the ride's next
    /// moves are heard from there.
    pub(crate) fn mark_ride_jump(&mut self, tick: i32) {
        self.ride.jump(tick);
    }

    /// The knob moves a `/` would land on the selected track now; none
    /// without one.
    pub(super) fn taken_ride(&self) -> TakenRide {
        self.selected_track()
            .map_or_else(TakenRide::default, |track| {
                self.ride.taken(
                    track.id(),
                    track.knobs(),
                    track.automation(),
                    self.playback_tick(),
                )
            })
    }
}
