//! Sleeping a voice whose format has no idle signal: VST3 and AU
//! (`180-vst3-host.md` § Rendering a block, `680-audio-units.md` decision 6).
//!
//! CLAP's `ProcessStatus::Sleep` lets a plugin say it is done until its next
//! event. VST3 and AU have nothing of the kind, so idling is inferred from
//! what the plugin renders: [`SilenceIdle`] counts consecutive digital
//! silence and lets the voice sleep once it has lasted both the plugin's
//! declared tail and a floor, with a heartbeat now and then so a plugin that
//! advances internal state per call doesn't freeze half way.

use crate::core::config::MAX_TRACKS;

use super::voice::VoiceMix;

/// The **floor** on how many consecutive silent samples a voice must produce
/// before it may sleep, on top of whatever tail the plugin declares.
///
/// Two things decide it together:
///
/// - the plugin's own tail (VST3's `getTailSamples`, AU's
///   `kAudioUnitProperty_TailTime`), the authoritative answer to "how much
///   longer might I still produce output", and
/// - this floor, which stops a voice thrashing in and out of sleep across the
///   gaps in a busy part.
///
/// Roughly a fifth of a second at 48 kHz. It is deliberately *not* the tail
/// estimate — [`SilenceIdle::tail_samples`] is.
pub(super) const MIN_SILENT_SAMPLES: u64 = 10_240;

/// Sleeping samples between heartbeats — one empty render, so a plugin that
/// advances internal state per call does not freeze mid-way and finish under
/// the next note. About 85 ms at 48 kHz. See "There is no
/// `ProcessStatus::Sleep`" in `180-vst3-host.md`.
pub(super) const HEARTBEAT_SAMPLES: u64 = 4_096;

/// The tail that means "this never settles" — a plugin with an infinite
/// reverb or a self-oscillating filter. Such a voice is never slept. VST3's
/// `getTailSamples` sentinel, and what an infinite AU tail time maps to.
pub(super) const INFINITE_TAIL: u32 = u32::MAX;

/// One voice's silence count and heartbeat. The voice owns it and tells it
/// what each block did.
pub(super) struct SilenceIdle {
    /// Consecutive fully-silent samples produced so far. Counted in samples
    /// rather than blocks so it can be compared against
    /// [`tail_samples`](Self::tail_samples) directly, and so a changed buffer
    /// size does not change the timing.
    silent_samples: u64,
    /// Samples slept towards the next heartbeat. See [`HEARTBEAT_SAMPLES`].
    asleep_samples: u64,
    /// Where [`asleep_samples`](Self::asleep_samples) restarts on a wake,
    /// spread by track so voices that fall asleep together (every one, after
    /// a transport stop) don't all beat in the same block.
    heartbeat_phase: u64,
    /// How much output the plugin says it may still produce after its last
    /// input, and therefore how long it must stay awake after falling
    /// silent. [`INFINITE_TAIL`] means never sleep.
    tail_samples: u32,
}

impl SilenceIdle {
    /// A count for a plugin declaring `tail_samples` of tail, awake.
    pub(super) fn new(tail_samples: u32) -> Self {
        Self {
            silent_samples: 0,
            asleep_samples: 0,
            heartbeat_phase: 0,
            tail_samples,
        }
    }

    /// Spreads this voice's heartbeats by `track` — see
    /// [`heartbeat_phase`](Self::heartbeat_phase).
    pub(super) fn stagger_for(&mut self, track: usize) {
        self.heartbeat_phase = (track % MAX_TRACKS) as u64 * HEARTBEAT_SAMPLES / MAX_TRACKS as u64;
        self.asleep_samples = self.heartbeat_phase;
    }

    /// The plugin now declares `tail_samples` of tail (a reactivation).
    pub(super) fn set_tail(&mut self, tail_samples: u32) {
        self.tail_samples = tail_samples;
    }

    /// Brings a sleeping voice back and restarts its silence count, so it
    /// stays awake at least the floor after whatever woke it.
    pub(super) fn wake(&mut self, mix: &mut VoiceMix) {
        mix.sleeping = false;
        self.silent_samples = 0;
        self.asleep_samples = self.heartbeat_phase;
    }

    /// Counts a block of `frames` towards a sleeping voice's next
    /// [heartbeat](HEARTBEAT_SAMPLES), waking it for one render when it is
    /// due. The silence count is left alone, so
    /// [`after_render`](Self::after_render) decides afresh.
    pub(super) fn heartbeat(&mut self, mix: &mut VoiceMix, frames: usize) {
        if mix.sleeping {
            self.asleep_samples = self.asleep_samples.saturating_add(frames as u64);
            if self.asleep_samples >= HEARTBEAT_SAMPLES {
                self.asleep_samples = 0;
                mix.sleeping = false;
            }
        }
    }

    /// Decides whether the voice may sleep, from a block of `frames` it just
    /// rendered: `silent` when its main output was all digital silence and
    /// it was handed no events.
    ///
    /// Sleeping means the plugin is not called again until an event arrives,
    /// so getting it wrong does not merely waste a block — **any output the
    /// plugin would have produced on its own is lost.** A feedback delay
    /// whose taps are separated by digital silence is the shape that would
    /// break, which is why the plugin's declared tail is respected rather
    /// than guessed at.
    pub(super) fn after_render(&mut self, mix: &mut VoiceMix, silent: bool, frames: usize) {
        if silent {
            self.silent_samples = self.silent_samples.saturating_add(frames as u64);
            mix.sleeping = may_sleep(self.silent_samples, self.tail_samples);
        } else {
            self.silent_samples = 0;
        }
    }
}

/// Whether a voice that has produced `silent_samples` of digital silence may
/// stop being processed.
///
/// It must have been silent for **both** the plugin's declared tail — after
/// which the plugin itself says nothing more can come — and a floor that stops
/// it thrashing across short gaps. A plugin declaring an infinite tail never
/// sleeps.
fn may_sleep(silent_samples: u64, tail_samples: u32) -> bool {
    if tail_samples == INFINITE_TAIL {
        return false;
    }
    silent_samples >= MIN_SILENT_SAMPLES.max(u64::from(tail_samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_sleeps_only_after_its_declared_tail_has_passed() {
        // The floor alone is not enough for a plugin with a long tail: sleeping
        // early would lose a delay tap that arrives after a silent gap.
        let long_tail: u32 = 48_000; // one second at 48 kHz
        assert!(!may_sleep(MIN_SILENT_SAMPLES, long_tail));
        assert!(!may_sleep(u64::from(long_tail) - 1, long_tail));
        assert!(may_sleep(u64::from(long_tail), long_tail));
    }

    #[test]
    fn a_short_tail_still_waits_out_the_floor() {
        // Most instruments report no tail at all; without a floor they would
        // sleep and wake on every gap between notes.
        assert!(!may_sleep(1, 0));
        assert!(!may_sleep(MIN_SILENT_SAMPLES - 1, 0));
        assert!(may_sleep(MIN_SILENT_SAMPLES, 0));
    }

    #[test]
    fn an_infinite_tail_never_sleeps() {
        // A self-oscillating filter or an infinite reverb: the plugin has said
        // it may produce output at any time, so it must keep being called.
        assert!(!may_sleep(u64::MAX, INFINITE_TAIL));
    }

    #[test]
    fn a_sound_restarts_the_silence_count() {
        let mut idle = SilenceIdle::new(0);
        let mut mix = VoiceMix::default();
        let frames = (MIN_SILENT_SAMPLES / 2) as usize;
        idle.after_render(&mut mix, true, frames);
        idle.after_render(&mut mix, false, frames);
        idle.after_render(&mut mix, true, frames);
        assert!(!mix.sleeping, "the floor counts only unbroken silence");
        idle.after_render(&mut mix, true, frames);
        assert!(mix.sleeping);
    }

    #[test]
    fn a_heartbeat_wakes_a_sleeping_voice_once_per_period() {
        let mut idle = SilenceIdle::new(0);
        let mut mix = VoiceMix {
            sleeping: true,
            ..VoiceMix::default()
        };
        let frames = (HEARTBEAT_SAMPLES / 4) as usize;
        for _ in 0..3 {
            idle.heartbeat(&mut mix, frames);
            assert!(mix.sleeping);
        }
        idle.heartbeat(&mut mix, frames);
        assert!(!mix.sleeping);
        // An awake voice counts nothing towards a beat.
        idle.heartbeat(&mut mix, frames * 8);
        assert!(!mix.sleeping);
    }
}
