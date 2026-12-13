//! One AU instance on the main thread: made, set up for an activation, read
//! and written, disposed. Every call into the plugin here goes through the
//! guard (`guard.rs`).

use std::ffi::c_void;
use std::ptr::NonNull;

use log::{debug, warn};
use objc2_audio_toolbox::{
    AURenderCallbackStruct, AudioComponent, AudioUnit, AudioUnitRenderActionFlags,
    HostCallbackInfo, kAudioUnitProperty_ClassInfo, kAudioUnitProperty_ElementCount,
    kAudioUnitProperty_HostCallbacks, kAudioUnitProperty_MaximumFramesPerSlice,
    kAudioUnitProperty_OfflineRender, kAudioUnitProperty_SetRenderCallback,
    kAudioUnitProperty_StreamFormat, kAudioUnitProperty_TailTime, kAudioUnitScope_Global,
    kAudioUnitScope_Input, kAudioUnitScope_Output,
};
use objc2_core_audio_types::{
    AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatFlagsNativeFloatPacked, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFPropertyList, CFRetained, CFType};

use crate::core::plugin_host::idle::INFINITE_TAIL;
use crate::core::plugin_host::voice::{Activation, ProcessMode};

use super::ffi::OSStatus;
use super::guard;
use super::state;

/// The most output channels Stev renders from an AU's main output, more
/// than an instrument's main bus ever has.
pub(super) const MAX_CHANNELS: usize = 8;

/// A tail longer than this many seconds is taken as infinite: the plugin
/// never sleeps.
const LONGEST_TAIL_SECONDS: f64 = 60.0;

/// A handle on a live AU instance, which the editor owns and disposes and
/// the voice renders through.
///
/// `Copy` so both halves can hold it; neither disposes it but
/// [`dispose`](Self::dispose), which the editor calls once the voice is
/// gone.
#[derive(Clone, Copy)]
pub(super) struct AuUnit(NonNull<c_void>);

// SAFETY: an AU instance may be rendered on any one thread at a time while
// the main thread sets it up: the voice renders it only inside the mixer,
// and the editor changes its activation only once the mixer has handed the
// voice back (`InstrumentEditor::reactivate`) and disposes it only once the
// voice is dropped.
unsafe impl Send for AuUnit {}

impl AuUnit {
    /// A new instance of `component`.
    pub(super) fn new(component: AudioComponent) -> Result<Self, String> {
        // SAFETY: a component the registry returned.
        unsafe { guard::instance_new(component) }.map(Self)
    }

    /// The raw `AudioUnit`.
    pub(super) fn raw(self) -> AudioUnit {
        self.0.as_ptr().cast()
    }

    /// Sets the unit up for `activation` and initializes it: the largest
    /// block, a non-interleaved `f32` stream at the rate on its main output
    /// (stereo if it takes that, else what it has), offline or not, and a
    /// silent feed for any audio input. Returns the main output's channels.
    pub(super) fn activate(self, activation: Activation, max_frames: u32) -> Result<usize, String> {
        let unit = self.raw();
        // SAFETY: a live unit, uninitialized, on the main thread; each value
        // is the type its property holds.
        unsafe {
            guard::set_property(
                unit,
                kAudioUnitProperty_MaximumFramesPerSlice,
                kAudioUnitScope_Global,
                0,
                &max_frames,
            )?;
            let channels = self.set_output_format(activation.sample_rate)?;
            let offline = u32::from(activation.mode == ProcessMode::Offline);
            if let Err(error) = guard::set_property(
                unit,
                kAudioUnitProperty_OfflineRender,
                kAudioUnitScope_Global,
                0,
                &offline,
            ) {
                // Rendering at its own pace is still right; it just isn't told.
                debug!("au: no offline mode: {error}");
            }
            self.feed_inputs(activation.sample_rate);
            guard::initialize(unit)?;
            Ok(channels)
        }
    }

    /// Uninitializes the unit, so [`activate`](Self::activate) can set it up
    /// again.
    pub(super) fn deactivate(self) -> Result<(), String> {
        // SAFETY: a live unit on the main thread, out of the mixer.
        unsafe { guard::uninitialize(self.raw()) }
    }

    /// Sets the main output's stream to non-interleaved `f32` at
    /// `sample_rate`: stereo, or the unit's own channel count if it refuses
    /// stereo. Returns the channel count.
    ///
    /// # Safety
    ///
    /// The unit is live and uninitialized, on the main thread.
    unsafe fn set_output_format(self, sample_rate: f64) -> Result<usize, String> {
        let unit = self.raw();
        let stereo = float_format(sample_rate, 2);
        // SAFETY: the caller's unit; the value is a stream description.
        if unsafe {
            guard::set_property(
                unit,
                kAudioUnitProperty_StreamFormat,
                kAudioUnitScope_Output,
                0,
                &stereo,
            )
        }
        .is_ok()
        {
            return Ok(2);
        }
        let mut own = float_format(sample_rate, 2);
        // SAFETY: as above.
        unsafe {
            guard::get_property(
                unit,
                kAudioUnitProperty_StreamFormat,
                kAudioUnitScope_Output,
                0,
                &mut own,
            )?;
        }
        let channels = own.mChannelsPerFrame as usize;
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(format!("its main output has {channels} channels"));
        }
        let format = float_format(sample_rate, own.mChannelsPerFrame);
        // SAFETY: as above.
        unsafe {
            guard::set_property(
                unit,
                kAudioUnitProperty_StreamFormat,
                kAudioUnitScope_Output,
                0,
                &format,
            )?;
        }
        Ok(channels)
    }

    /// Gives each of the unit's audio inputs (a vocoder's, say) silence to
    /// pull at `sample_rate`, so a render never waits on an input nobody
    /// feeds. Best effort: an instrument has none.
    ///
    /// # Safety
    ///
    /// The unit is live and uninitialized, on the main thread.
    unsafe fn feed_inputs(self, sample_rate: f64) {
        let unit = self.raw();
        let mut inputs = 0u32;
        // SAFETY: the caller's unit; the value is a count.
        if unsafe {
            guard::get_property(
                unit,
                kAudioUnitProperty_ElementCount,
                kAudioUnitScope_Input,
                0,
                &mut inputs,
            )
        }
        .is_err()
        {
            return;
        }
        let feed = AURenderCallbackStruct {
            inputProc: Some(silence),
            inputProcRefCon: NonNull::<u8>::dangling().as_ptr().cast(),
        };
        for element in 0..inputs {
            let mut format = float_format(sample_rate, 2);
            // SAFETY: as above; each value is its property's type.
            unsafe {
                if guard::get_property(
                    unit,
                    kAudioUnitProperty_StreamFormat,
                    kAudioUnitScope_Input,
                    element,
                    &mut format,
                )
                .is_ok()
                {
                    format.mSampleRate = sample_rate;
                    let _ = guard::set_property(
                        unit,
                        kAudioUnitProperty_StreamFormat,
                        kAudioUnitScope_Input,
                        element,
                        &format,
                    );
                }
                if let Err(error) = guard::set_property(
                    unit,
                    kAudioUnitProperty_SetRenderCallback,
                    kAudioUnitScope_Input,
                    element,
                    &feed,
                ) {
                    warn!("au: input {element} won't take a silent feed: {error}");
                }
            }
        }
    }

    /// Hands the unit `callbacks`, for the tempo and the transport. Best
    /// effort: a unit that won't take them plays without.
    pub(super) fn set_host_callbacks(self, callbacks: &HostCallbackInfo) {
        // SAFETY: a live unit on the main thread; the value is the struct
        // the property holds, whose user data outlives the unit.
        if let Err(error) = unsafe {
            guard::set_property(
                self.raw(),
                kAudioUnitProperty_HostCallbacks,
                kAudioUnitScope_Global,
                0,
                callbacks,
            )
        } {
            debug!("au: no host callbacks: {error}");
        }
    }

    /// How many frames of output the unit says may follow its last input, at
    /// `sample_rate` ([`INFINITE_TAIL`] for none it will name).
    pub(super) fn tail_samples(self, sample_rate: f64) -> u32 {
        let mut seconds = 0.0f64;
        // SAFETY: a live unit on the main thread; the value is a `Float64`.
        if unsafe {
            guard::get_property(
                self.raw(),
                kAudioUnitProperty_TailTime,
                kAudioUnitScope_Global,
                0,
                &mut seconds,
            )
        }
        .is_err()
        {
            return 0;
        }
        tail_frames(seconds, sample_rate)
    }

    /// The unit's state, its `ClassInfo` property list, as bytes.
    pub(super) fn save_state(self) -> Option<Vec<u8>> {
        let mut plist: *const CFType = std::ptr::null();
        // SAFETY: a live unit on the main thread; the value is a
        // `CFPropertyListRef`, which the unit hands over retained.
        unsafe {
            guard::get_property(
                self.raw(),
                kAudioUnitProperty_ClassInfo,
                kAudioUnitScope_Global,
                0,
                &mut plist,
            )
            .inspect_err(|error| warn!("au: state not saved: {error}"))
            .ok()?;
        }
        // SAFETY: ours to release, which `CFRetained` does.
        let plist: CFRetained<CFPropertyList> =
            unsafe { CFRetained::from_raw(NonNull::new(plist.cast_mut())?) };
        state::to_bytes(&plist)
    }

    /// Restores a state [`save_state`](Self::save_state) wrote.
    pub(super) fn restore_state(self, bytes: &[u8]) -> Result<(), String> {
        let plist = state::from_bytes(bytes).ok_or("the saved state is not a property list")?;
        let raw: *const CFPropertyList = &*plist;
        // SAFETY: a live unit on the main thread; the value is a
        // `CFPropertyListRef`, which the unit copies from.
        unsafe {
            guard::set_property(
                self.raw(),
                kAudioUnitProperty_ClassInfo,
                kAudioUnitScope_Global,
                0,
                &raw,
            )
        }
    }

    /// Disposes the unit. Called once, by the editor, after the voice is
    /// gone.
    pub(super) fn dispose(self) -> Result<(), String> {
        // SAFETY: a live unit on the main thread, never used again.
        unsafe {
            // Uninitializing a unit that never initialized only fails.
            let _ = guard::uninitialize(self.raw());
            guard::dispose(self.raw())
        }
    }
}

/// A tail of `seconds` in frames at `sample_rate`; [`INFINITE_TAIL`] for one
/// that isn't finite or is longer than [`LONGEST_TAIL_SECONDS`].
fn tail_frames(seconds: f64, sample_rate: f64) -> u32 {
    if !seconds.is_finite() || seconds > LONGEST_TAIL_SECONDS {
        INFINITE_TAIL
    } else {
        (seconds.max(0.0) * sample_rate).round() as u32
    }
}

/// Non-interleaved native `f32` at `sample_rate` with `channels` channels.
fn float_format(sample_rate: f64, channels: u32) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: sample_rate,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked | kAudioFormatFlagIsNonInterleaved,
        mBytesPerPacket: size_of::<f32>() as u32,
        mFramesPerPacket: 1,
        mBytesPerFrame: size_of::<f32>() as u32,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

/// The render callback an unfed audio input pulls: silence.
unsafe extern "C-unwind" fn silence(
    _ref_con: NonNull<c_void>,
    flags: NonNull<AudioUnitRenderActionFlags>,
    _time: NonNull<AudioTimeStamp>,
    _bus: u32,
    _frames: u32,
    data: *mut AudioBufferList,
) -> OSStatus {
    // SAFETY: the unit hands its own flags and buffer list, valid for the
    // call; each buffer holds `mDataByteSize` bytes.
    unsafe {
        let flags = flags.as_ptr();
        *flags = AudioUnitRenderActionFlags(
            (*flags).0 | AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence.0,
        );
        if let Some(list) = data.as_mut() {
            let buffers = std::slice::from_raw_parts_mut(
                list.mBuffers.as_mut_ptr(),
                list.mNumberBuffers as usize,
            );
            for buffer in buffers {
                if !buffer.mData.is_null() {
                    std::ptr::write_bytes(
                        buffer.mData.cast::<u8>(),
                        0,
                        buffer.mDataByteSize as usize,
                    );
                }
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_is_counted_in_frames_and_a_long_one_never_ends() {
        assert_eq!(tail_frames(0.5, 48_000.0), 24_000);
        assert_eq!(tail_frames(-1.0, 48_000.0), 0);
        assert_eq!(tail_frames(f64::INFINITY, 48_000.0), INFINITE_TAIL);
        assert_eq!(tail_frames(3600.0, 48_000.0), INFINITE_TAIL);
    }

    #[test]
    fn the_stream_is_non_interleaved_f32() {
        let format = float_format(44_100.0, 2);
        assert_eq!(format.mBytesPerFrame, 4, "one channel's sample per buffer");
        assert_ne!(format.mFormatFlags & kAudioFormatFlagIsNonInterleaved, 0);
        assert_eq!(format.mChannelsPerFrame, 2);
    }
}
