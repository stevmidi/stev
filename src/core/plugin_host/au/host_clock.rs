//! Where an AU reads the tempo and the transport: `kAudioUnitProperty_HostCallbacks`
//! (`680-audio-units.md` § How AU maps onto the host).
//!
//! An AU asks rather than being told: during its render it calls back into
//! the host for the beat and tempo, the bar and meter, and whether the
//! transport is playing. The voice publishes each block's
//! [`BlockTransport`] into a [`HostClock`] just before the render, and the
//! callbacks answer from it. It is atomics, not plain fields, because a
//! plugin may also ask from its own editor's thread (to show the tempo, say)
//! while a render is publishing.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use objc2_audio_toolbox::HostCallbackInfo;

use crate::core::plugin_host::transport::BlockTransport;
use crate::core::time::ticks_to_beats_f64;

use super::ffi::{Boolean, OSStatus};

/// What the callbacks answer with, worked out from one block's transport.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ClockValues {
    /// The playhead, in quarter notes.
    beat: f64,
    /// Beats per minute.
    tempo: f64,
    /// Frames from the block's start to the next whole beat.
    to_next_beat: u32,
    /// The meter's numerator.
    numerator: f32,
    /// The meter's denominator.
    denominator: u32,
    /// Where the current bar starts, in quarter notes.
    bar_start: f64,
    /// The playhead, in frames.
    sample: f64,
    /// Whether the transport runs.
    playing: bool,
    /// Whether the loop is on.
    cycling: bool,
    /// The loop's start, in quarter notes.
    cycle_start: f64,
    /// The loop's end, in quarter notes.
    cycle_end: f64,
}

impl ClockValues {
    /// The values for `t`, at `sample_rate`.
    fn of(t: &BlockTransport, sample_rate: f64) -> Self {
        let beat = ticks_to_beats_f64(t.playback_tick);
        let tempo = t.bpm();
        let into_beat = beat.rem_euclid(1.0);
        let frames_per_beat = 60.0 / tempo * sample_rate;
        let to_next_beat = if into_beat == 0.0 {
            0
        } else {
            ((1.0 - into_beat) * frames_per_beat).round() as u32
        };
        Self {
            beat,
            tempo,
            to_next_beat,
            numerator: f32::from(t.meter.numerator()),
            denominator: u32::from(t.meter.denominator()),
            bar_start: t.bar_start_beats(),
            sample: t.seconds_at(t.playback_tick) * sample_rate,
            playing: t.running,
            cycling: t.looping,
            cycle_start: ticks_to_beats_f64(t.region_start),
            cycle_end: ticks_to_beats_f64(t.region_end),
        }
    }
}

/// An `f64` in an atomic, as its bits.
#[derive(Default)]
struct AtomicF64(AtomicU64);

impl AtomicF64 {
    /// Stores `value`.
    fn set(&self, value: f64) {
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }

    /// The value stored last.
    fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// One voice's clock, shared between the voice, which publishes into it,
/// and the editor, which keeps it alive until the unit is disposed (the
/// callbacks hold a pointer to it).
#[derive(Default)]
pub(super) struct HostClock {
    /// [`ClockValues::beat`].
    beat: AtomicF64,
    /// [`ClockValues::tempo`].
    tempo: AtomicF64,
    /// [`ClockValues::to_next_beat`].
    to_next_beat: AtomicU32,
    /// [`ClockValues::numerator`], as its bits.
    numerator: AtomicU32,
    /// [`ClockValues::denominator`].
    denominator: AtomicU32,
    /// [`ClockValues::bar_start`].
    bar_start: AtomicF64,
    /// [`ClockValues::sample`].
    sample: AtomicF64,
    /// [`ClockValues::playing`].
    playing: AtomicBool,
    /// Whether the last block started or stopped the transport.
    changed: AtomicBool,
    /// [`ClockValues::cycling`].
    cycling: AtomicBool,
    /// [`ClockValues::cycle_start`].
    cycle_start: AtomicF64,
    /// [`ClockValues::cycle_end`].
    cycle_end: AtomicF64,
}

impl HostClock {
    /// Publishes the block about to be rendered, at `sample_rate`. Called on
    /// the render thread, before `AudioUnitRender`.
    pub(super) fn publish(&self, t: &BlockTransport, sample_rate: f64) {
        let v = ClockValues::of(t, sample_rate);
        self.beat.set(v.beat);
        self.tempo.set(v.tempo);
        self.to_next_beat.store(v.to_next_beat, Ordering::Relaxed);
        self.numerator
            .store(v.numerator.to_bits(), Ordering::Relaxed);
        self.denominator.store(v.denominator, Ordering::Relaxed);
        self.bar_start.set(v.bar_start);
        self.sample.set(v.sample);
        let was_playing = self.playing.swap(v.playing, Ordering::Relaxed);
        self.changed
            .store(was_playing != v.playing, Ordering::Relaxed);
        self.cycling.store(v.cycling, Ordering::Relaxed);
        self.cycle_start.set(v.cycle_start);
        self.cycle_end.set(v.cycle_end);
    }

    /// The callbacks to hand the unit, pointing at this clock. The clock
    /// must outlive the unit.
    pub(super) fn callbacks(&self) -> HostCallbackInfo {
        HostCallbackInfo {
            hostUserData: (self as *const Self).cast_mut().cast(),
            beatAndTempoProc: Some(beat_and_tempo),
            musicalTimeLocationProc: Some(musical_time_location),
            transportStateProc: Some(transport_state),
            transportStateProc2: Some(transport_state2),
        }
    }
}

/// Writes `value` through `out` unless the plugin passed null, as it may
/// for any value it doesn't want.
///
/// # Safety
///
/// `out` is null or valid for a write.
unsafe fn put<T>(out: *mut T, value: T) {
    if !out.is_null() {
        // SAFETY: the caller's pointer, not null.
        unsafe { out.write(value) };
    }
}

/// The clock behind a callback's user data.
///
/// # Safety
///
/// `data` is [`HostClock::callbacks`]'s pointer, its clock alive.
unsafe fn clock<'a>(data: *mut c_void) -> &'a HostClock {
    // SAFETY: the caller's live clock.
    unsafe { &*data.cast::<HostClock>() }
}

/// `HostCallback_GetBeatAndTempo`.
unsafe extern "C-unwind" fn beat_and_tempo(
    data: *mut c_void,
    beat: *mut f64,
    tempo: *mut f64,
) -> OSStatus {
    // SAFETY: the unit hands back the user data it was given; the out
    // pointers are null or its own.
    unsafe {
        let clock = clock(data);
        put(beat, clock.beat.get());
        put(tempo, clock.tempo.get());
    }
    0
}

/// `HostCallback_GetMusicalTimeLocation`.
unsafe extern "C-unwind" fn musical_time_location(
    data: *mut c_void,
    to_next_beat: *mut u32,
    numerator: *mut f32,
    denominator: *mut u32,
    bar_start: *mut f64,
) -> OSStatus {
    // SAFETY: as `beat_and_tempo`.
    unsafe {
        let clock = clock(data);
        put(to_next_beat, clock.to_next_beat.load(Ordering::Relaxed));
        put(
            numerator,
            f32::from_bits(clock.numerator.load(Ordering::Relaxed)),
        );
        put(denominator, clock.denominator.load(Ordering::Relaxed));
        put(bar_start, clock.bar_start.get());
    }
    0
}

/// `HostCallback_GetTransportState`.
unsafe extern "C-unwind" fn transport_state(
    data: *mut c_void,
    playing: *mut Boolean,
    changed: *mut Boolean,
    sample: *mut f64,
    cycling: *mut Boolean,
    cycle_start: *mut f64,
    cycle_end: *mut f64,
) -> OSStatus {
    // SAFETY: as `beat_and_tempo`.
    unsafe {
        transport_state2(
            data,
            playing,
            std::ptr::null_mut(),
            changed,
            sample,
            cycling,
            cycle_start,
            cycle_end,
        )
    }
}

/// `HostCallback_GetTransportState2`: as the first, plus whether Stev is
/// recording, which it never is to a plugin.
unsafe extern "C-unwind" fn transport_state2(
    data: *mut c_void,
    playing: *mut Boolean,
    recording: *mut Boolean,
    changed: *mut Boolean,
    sample: *mut f64,
    cycling: *mut Boolean,
    cycle_start: *mut f64,
    cycle_end: *mut f64,
) -> OSStatus {
    // SAFETY: as `beat_and_tempo`.
    unsafe {
        let clock = clock(data);
        put(
            playing,
            Boolean::from(clock.playing.load(Ordering::Relaxed)),
        );
        put(recording, 0);
        put(
            changed,
            Boolean::from(clock.changed.load(Ordering::Relaxed)),
        );
        put(sample, clock.sample.get());
        put(
            cycling,
            Boolean::from(clock.cycling.load(Ordering::Relaxed)),
        );
        put(cycle_start, clock.cycle_start.get());
        put(cycle_end, clock.cycle_end.get());
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::time::{Meter, PPQN};

    fn transport(tick: i32) -> BlockTransport {
        BlockTransport {
            running: true,
            looping: true,
            tempo_us: 500_000,
            meter: Meter::new(7, 8).unwrap(),
            playback_tick: tick,
            region_start: PPQN * 4,
            region_end: PPQN * 12,
        }
    }

    #[test]
    fn the_values_follow_the_blocks_transport() {
        // Eight quarters in, at 120 BPM and 48 kHz.
        let v = ClockValues::of(&transport(PPQN * 8), 48_000.0);
        assert_eq!(v.beat, 8.0);
        assert_eq!(v.tempo, 120.0);
        assert_eq!((v.numerator, v.denominator), (7.0, 8));
        assert_eq!(v.sample, 4.0 * 48_000.0);
        assert_eq!((v.cycle_start, v.cycle_end), (4.0, 12.0));
        assert!(v.playing && v.cycling);
        assert_eq!(v.to_next_beat, 0, "on the beat");
    }

    #[test]
    fn the_next_beat_is_counted_in_frames() {
        // A quarter of the way into a beat at 120 BPM: three quarters of
        // half a second to go.
        let v = ClockValues::of(&transport(PPQN / 4), 48_000.0);
        assert_eq!(v.to_next_beat, 18_000);
    }

    #[test]
    fn the_callbacks_answer_what_was_published_and_skip_null_pointers() {
        let clock = HostClock::default();
        clock.publish(&transport(PPQN * 8), 48_000.0);
        let info = clock.callbacks();
        let (mut beat, mut tempo) = (0.0, 0.0);
        let mut playing: Boolean = 0;
        let mut changed: Boolean = 0;
        // SAFETY: the clock is alive; every pointer is a local or null.
        unsafe {
            info.beatAndTempoProc.unwrap()(info.hostUserData, &mut beat, &mut tempo);
            info.beatAndTempoProc.unwrap()(info.hostUserData, std::ptr::null_mut(), &mut tempo);
            info.transportStateProc2.unwrap()(
                info.hostUserData,
                &mut playing,
                std::ptr::null_mut(),
                &mut changed,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
        assert_eq!((beat, tempo), (8.0, 120.0));
        assert_eq!((playing, changed), (1, 1), "the first block started it");
        clock.publish(&transport(PPQN * 9), 48_000.0);
        assert!(!clock.changed.load(Ordering::Relaxed));
    }
}
