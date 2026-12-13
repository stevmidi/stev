//! The few `AudioToolbox` declarations `objc2-audio-toolbox` 0.3 leaves out,
//! because their structs hold a union: the event listener the parameter
//! gestures arrive through, and scheduling a parameter at a sample offset.
//! Their layouts are the C headers' (`AudioUnitUtilities.h`,
//! `AUComponent.h`).

use std::ffi::c_void;

use objc2_audio_toolbox::{
    AUParameterListenerRef, AudioUnit, AudioUnitElement, AudioUnitParameter, AudioUnitParameterID,
    AudioUnitParameterValue, AudioUnitScope,
};
use objc2_core_foundation::{CFRunLoop, CFString};

/// `OSStatus`: `noErr` (0) or an error code.
pub(super) type OSStatus = i32;

/// Core Foundation's `Boolean`: 0 or 1.
pub(super) type Boolean = u8;

/// `kAudioUnitEvent_ParameterValueChange`.
pub(super) const EVENT_VALUE_CHANGE: u32 = 0;
/// `kAudioUnitEvent_BeginParameterChangeGesture`.
pub(super) const EVENT_BEGIN_GESTURE: u32 = 1;
/// `kAudioUnitEvent_EndParameterChangeGesture`.
pub(super) const EVENT_END_GESTURE: u32 = 2;
/// `kAudioUnitEvent_PropertyChange`.
pub(super) const EVENT_PROPERTY_CHANGE: u32 = 3;

/// `kParameterEvent_Immediate`.
const PARAMETER_EVENT_IMMEDIATE: u32 = 1;

/// `AudioUnitEvent`: an event type and, in a union, the parameter or the
/// property it is about. `AudioUnitProperty` has the same layout as
/// [`AudioUnitParameter`] (a unit, an ID, a scope, an element), so the union
/// is that one struct; for a property event its `mParameterID` is the
/// property's ID.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AudioUnitEvent {
    /// One of the `EVENT_*` values.
    pub(super) event_type: u32,
    /// The parameter, or the property.
    pub(super) argument: AudioUnitParameter,
}

/// `AUEventListenerProc`.
pub(super) type EventListenerProc = unsafe extern "C-unwind" fn(
    ref_con: *mut c_void,
    object: *mut c_void,
    event: *const AudioUnitEvent,
    host_time: u64,
    value: AudioUnitParameterValue,
);

/// `AudioUnitParameterEvent`, immediate kind only: a parameter set to a
/// value at a sample offset in the next render. The C union of its ramp and
/// immediate forms is 16 bytes, of which the immediate form uses the first
/// eight.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ParameterEvent {
    /// `scope`.
    scope: AudioUnitScope,
    /// `element`.
    element: AudioUnitElement,
    /// `parameter`.
    parameter: AudioUnitParameterID,
    /// `eventType`.
    event_type: u32,
    /// `eventValues.immediate.bufferOffset`.
    buffer_offset: u32,
    /// `eventValues.immediate.value`.
    value: AudioUnitParameterValue,
    /// The rest of the union, the ramp form's.
    unused: [u32; 2],
}

impl ParameterEvent {
    /// Parameter `id` in the global scope set to `value` at `offset` frames
    /// into the next render.
    pub(super) fn immediate(id: AudioUnitParameterID, value: f32, offset: u32) -> Self {
        Self {
            scope: 0,
            element: 0,
            parameter: id,
            event_type: PARAMETER_EVENT_IMMEDIATE,
            buffer_offset: offset,
            value,
            unused: [0; 2],
        }
    }
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C-unwind" {
    /// `AUEventListenerCreate`.
    pub(super) fn AUEventListenerCreate(
        proc_: EventListenerProc,
        ref_con: *mut c_void,
        run_loop: *const CFRunLoop,
        run_loop_mode: *const CFString,
        notification_interval: f32,
        value_granularity: f32,
        out_listener: *mut AUParameterListenerRef,
    ) -> OSStatus;

    /// `AUEventListenerAddEventType`.
    pub(super) fn AUEventListenerAddEventType(
        listener: AUParameterListenerRef,
        object: *mut c_void,
        event: *const AudioUnitEvent,
    ) -> OSStatus;

    /// `AudioUnitScheduleParameters`.
    pub(super) fn AudioUnitScheduleParameters(
        unit: AudioUnit,
        events: *const ParameterEvent,
        count: u32,
    ) -> OSStatus;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structs_are_the_c_headers_size() {
        // `sizeof(AudioUnitParameterEvent)` and `sizeof(AudioUnitEvent)` on
        // LP64.
        assert_eq!(size_of::<ParameterEvent>(), 32);
        assert_eq!(size_of::<AudioUnitEvent>(), 32);
    }
}
