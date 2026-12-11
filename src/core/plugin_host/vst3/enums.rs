//! The VST3 C-enum constants the host uses, at the type the API takes.
//!
//! The bindings type a C enum's constants `u32`; the API takes `int32`. Every
//! constant is a small non-negative value, so each cast is exact.

use vst3::Steinberg::Vst::BusDirections_::{kInput, kOutput};
use vst3::Steinberg::Vst::MediaTypes_::{kAudio, kEvent};
use vst3::Steinberg::Vst::ProcessContext_::StatesAndFlags_::{
    kCycleActive, kPlaying, kProjectTimeMusicValid, kTempoValid, kTimeSigValid,
};
use vst3::Steinberg::Vst::ProcessModes_::{kOffline, kRealtime};
use vst3::Steinberg::Vst::SymbolicSampleSizes_::kSample32;
use vst3::Steinberg::int32;

/// `kInput`: a bus the plugin reads.
pub(super) const INPUT: int32 = kInput as int32;
/// `kOutput`: a bus the plugin writes.
pub(super) const OUTPUT: int32 = kOutput as int32;
/// `kAudio`: an audio bus.
pub(super) const AUDIO: int32 = kAudio as int32;
/// `kEvent`: an event (note) bus.
pub(super) const EVENT: int32 = kEvent as int32;

/// `kRealtime`: processing as it plays.
pub(super) const REALTIME: int32 = kRealtime as int32;
/// `kOffline`: an export's render, faster or slower than real time.
pub(super) const OFFLINE: int32 = kOffline as int32;
/// `kSample32`: 32-bit float samples.
pub(super) const SAMPLE_32: int32 = kSample32 as int32;

/// The `ProcessContext::state` flags, already the `u32` the field holds.
pub(super) mod state_flags {
    use super::{kCycleActive, kPlaying, kProjectTimeMusicValid, kTempoValid, kTimeSigValid};

    /// `kPlaying`: the transport is running.
    pub(in crate::core::plugin_host::vst3) const PLAYING: u32 = kPlaying;
    /// `kCycleActive`: the loop is on.
    pub(in crate::core::plugin_host::vst3) const CYCLE_ACTIVE: u32 = kCycleActive;
    /// `kTempoValid`: `tempo` is filled in.
    pub(in crate::core::plugin_host::vst3) const TEMPO_VALID: u32 = kTempoValid;
    /// `kTimeSigValid`: the time signature is filled in.
    pub(in crate::core::plugin_host::vst3) const TIME_SIG_VALID: u32 = kTimeSigValid;
    /// `kProjectTimeMusicValid`: `projectTimeMusic` is filled in.
    pub(in crate::core::plugin_host::vst3) const PROJECT_TIME_MUSIC_VALID: u32 =
        kProjectTimeMusicValid;
}
