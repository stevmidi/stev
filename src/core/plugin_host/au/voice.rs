//! One hosted AU instrument as the audio thread sees it
//! (`680-audio-units.md` decision 5).
//!
//! [`AuVoice`] queues a block's MIDI and parameter moves, then at the render
//! hands them to the unit — each MIDI message through `MusicDeviceMIDIEvent`
//! and each move through `AudioUnitScheduleParameters`, both with their
//! sample offset — publishes the block's transport for the unit's host
//! callbacks, and renders its main output into the voice's own buffers. AU
//! has no sleep signal, so the voice sleeps on observed silence as a VST3
//! one does ([`SilenceIdle`]).

use std::any::Any;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

use objc2_audio_toolbox::{AudioUnitRender, AudioUnitRenderActionFlags, MusicDeviceMIDIEvent};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioTimeStamp, AudioTimeStampFlags, SMPTETime, SMPTETimeFlags,
    SMPTETimeType,
};

use crate::core::audio::MAX_FRAMES;
use crate::core::midi::message::Midi3;
use crate::core::plugin_host::buffers::{AudioIoLayout, PortBuffers};
use crate::core::plugin_host::idle::SilenceIdle;
use crate::core::plugin_host::transport::BlockTransport;
use crate::core::plugin_host::voice::{
    Activation, EVENT_CAPACITY, InstrumentVoice, VoiceMix, note_reset_messages,
};
use crate::core::sequencer::NoteSource;
use crate::models::knobs::ParamId;

use super::ffi::{AudioUnitScheduleParameters, ParameterEvent};
use super::host_clock::HostClock;
use super::params::{Ranges, range_of};
use super::unit::{AuUnit, MAX_CHANNELS};

/// `AudioBufferList` with room for [`MAX_CHANNELS`] buffers: the C struct
/// ends in a one-element array the caller makes as long as it needs.
#[repr(C)]
struct BufferList {
    /// `mNumberBuffers`.
    count: u32,
    /// `mBuffers`.
    buffers: [AudioBuffer; MAX_CHANNELS],
}

/// Buffers for one main output of `channels`, for blocks of up to
/// `MAX_FRAMES`.
fn output_buffers(channels: usize) -> PortBuffers {
    PortBuffers::new(
        &AudioIoLayout::new(Vec::new(), vec![channels as u16]),
        MAX_FRAMES,
    )
}

/// One hosted AU instrument: the unit it renders, its buffers and the
/// block's queued events.
pub(super) struct AuVoice {
    /// The instance. Rendered only here, on the audio thread; the editor
    /// owns and disposes it.
    unit: AuUnit,
    /// Where the unit reads the tempo and transport during a render.
    clock: Arc<HostClock>,
    /// The main output's buffers, one per channel.
    bufs: PortBuffers,
    /// This block's MIDI, with each message's offset into the block.
    midi: Vec<(Midi3, u32)>,
    /// This block's parameter moves, plain values at their offsets.
    params: Vec<ParameterEvent>,
    /// Every parameter's range, to map a knob's normalized value.
    ranges: Ranges,
    /// When the voice may sleep. See [`SilenceIdle`].
    idle: SilenceIdle,
    /// The mixer-owned render flags and gain ramp.
    mix: VoiceMix,
    /// The rate the unit was activated at, for the clock.
    sample_rate: f64,
}

impl AuVoice {
    /// A voice rendering `unit`'s `channels` main-output channels at
    /// `activation`'s rate.
    pub(super) fn new(
        unit: AuUnit,
        clock: Arc<HostClock>,
        channels: usize,
        ranges: Ranges,
        tail_samples: u32,
        activation: Activation,
    ) -> Self {
        Self {
            unit,
            clock,
            bufs: output_buffers(channels),
            midi: Vec::with_capacity(EVENT_CAPACITY),
            params: Vec::with_capacity(EVENT_CAPACITY),
            ranges,
            idle: SilenceIdle::new(tail_samples),
            mix: VoiceMix::default(),
            sample_rate: activation.sample_rate,
        }
    }

    /// Spreads this voice's heartbeats by `track` (`SilenceIdle::stagger_for`).
    pub(super) fn staggered_for(mut self, track: usize) -> Self {
        self.idle.stagger_for(track);
        self
    }

    /// The voice of the same unit activated again for `activation`, with
    /// `channels` on its main output and the `tail_samples` it now declares.
    pub(super) fn reactivated(
        &mut self,
        activation: Activation,
        channels: usize,
        tail_samples: u32,
    ) {
        self.sample_rate = activation.sample_rate;
        self.bufs = output_buffers(channels);
        self.idle.set_tail(tail_samples);
        self.idle.wake(&mut self.mix);
    }

    /// Hands the block's queued MIDI and parameter moves to the unit, each
    /// at its offset into the render that follows.
    fn dispatch_events(&self) {
        let unit = self.unit.raw();
        for &([status, data1, data2], offset) in &self.midi {
            // SAFETY: the live unit, on the render thread, before its render.
            unsafe {
                MusicDeviceMIDIEvent(unit, status.into(), data1.into(), data2.into(), offset);
            }
        }
        if !self.params.is_empty() {
            // SAFETY: as above; `params` is a slice of events valid for the
            // call.
            unsafe {
                AudioUnitScheduleParameters(unit, self.params.as_ptr(), self.params.len() as u32);
            }
        }
    }
}

impl InstrumentVoice for AuVoice {
    fn queue_midi(&mut self, bytes: Midi3, _source: NoteSource, time: u32) {
        if self.midi.len() < EVENT_CAPACITY {
            self.midi.push((bytes, time));
            self.idle.wake(&mut self.mix);
        }
    }

    fn queue_note_reset(&mut self) {
        for msg in note_reset_messages() {
            self.queue_midi(msg, NoteSource::Clip, 0);
        }
    }

    fn queue_param(&mut self, id: ParamId, value: f64, time: u32) {
        let Some(range) = range_of(&self.ranges, id) else {
            return;
        };
        if self.params.len() < EVENT_CAPACITY {
            self.params.push(ParameterEvent::immediate(
                id,
                range.plain(value) as f32,
                time,
            ));
            self.idle.wake(&mut self.mix);
        }
    }

    fn render_block(&mut self, frames: usize, steady: u64, transport: &BlockTransport) -> bool {
        self.bufs.prepare_outputs(frames);
        self.clock.publish(transport, self.sample_rate);
        self.dispatch_events();

        let Some(main) = self.bufs.outputs.first_mut() else {
            return false;
        };
        let bytes = (frames * size_of::<f32>()) as u32;
        let mut list = BufferList {
            count: main.len().min(MAX_CHANNELS) as u32,
            buffers: [AudioBuffer {
                mNumberChannels: 1,
                mDataByteSize: 0,
                mData: std::ptr::null_mut(),
            }; MAX_CHANNELS],
        };
        for (buffer, channel) in list.buffers.iter_mut().zip(main.iter_mut()) {
            buffer.mDataByteSize = bytes;
            buffer.mData = channel.as_mut_ptr().cast::<c_void>();
        }
        let mut stamp = time_stamp(steady);
        let mut flags = AudioUnitRenderActionFlags(0);
        // SAFETY: the live unit, rendered only here; `stamp` and `list` are
        // locals that outlive the call, and each buffer points at a channel
        // of at least `frames` samples (`prepare_outputs`). `BufferList` is
        // laid out as an `AudioBufferList` with `count` buffers.
        let status = unsafe {
            AudioUnitRender(
                self.unit.raw(),
                &mut flags,
                NonNull::from(&mut stamp),
                0,
                frames as u32,
                NonNull::from(&mut list).cast::<AudioBufferList>(),
            )
        };
        if status != 0 {
            return false;
        }
        // A unit may answer with buffers of its own rather than fill ours.
        for (buffer, channel) in list.buffers.iter().zip(main.iter_mut()) {
            let ours = channel.as_mut_ptr().cast::<c_void>();
            if buffer.mData != ours && !buffer.mData.is_null() {
                // SAFETY: the unit's buffer holds `frames` samples for this
                // render; ours has room for them.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        buffer.mData.cast::<f32>(),
                        channel.as_mut_ptr(),
                        frames,
                    );
                }
            }
        }
        let silent =
            self.bufs.main_output_silent(frames) && self.midi.is_empty() && self.params.is_empty();
        self.idle.after_render(&mut self.mix, silent, frames);
        true
    }

    fn sample(&self, channel: usize, frame: usize) -> f32 {
        self.bufs.main_sample(channel, frame)
    }

    fn clear_events(&mut self) {
        self.midi.clear();
        self.params.clear();
    }

    fn wake_on_request(&mut self, frames: usize) {
        self.idle.heartbeat(&mut self.mix, frames);
    }

    fn mix(&self) -> &VoiceMix {
        &self.mix
    }

    fn mix_mut(&mut self) -> &mut VoiceMix {
        &mut self.mix
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any + Send> {
        self
    }
}

/// A render's time stamp: the block's first frame in the engine's sample
/// timeline, which only ever moves forward.
fn time_stamp(steady: u64) -> AudioTimeStamp {
    AudioTimeStamp {
        mSampleTime: steady as f64,
        mHostTime: 0,
        mRateScalar: 1.0,
        mWordClockTime: 0,
        mSMPTETime: SMPTETime {
            mSubframes: 0,
            mSubframeDivisor: 0,
            mCounter: 0,
            mType: SMPTETimeType(0),
            mFlags: SMPTETimeFlags(0),
            mHours: 0,
            mMinutes: 0,
            mSeconds: 0,
            mFrames: 0,
        },
        mFlags: AudioTimeStampFlags::SampleTimeValid,
        mReserved: 0,
    }
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use objc2_core_audio_types::AudioBufferList;

    use super::*;

    #[test]
    fn the_buffer_list_is_laid_out_as_the_c_one() {
        // `mNumberBuffers`, padding, then the buffers, as in
        // `AudioBufferList`.
        assert_eq!(
            offset_of!(BufferList, buffers),
            offset_of!(AudioBufferList, mBuffers)
        );
        assert_eq!(
            size_of::<BufferList>(),
            offset_of!(AudioBufferList, mBuffers) + MAX_CHANNELS * size_of::<AudioBuffer>()
        );
    }

    #[test]
    fn a_render_is_stamped_with_its_place_in_the_sample_timeline() {
        let stamp = time_stamp(96_000);
        assert_eq!(stamp.mSampleTime, 96_000.0);
        assert!(stamp.mFlags.contains(AudioTimeStampFlags::SampleTimeValid));
    }
}
