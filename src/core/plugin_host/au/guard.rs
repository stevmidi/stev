//! The main-thread `AudioUnit` calls, made from a C++ shim (`guard.cpp`)
//! that catches a C++ exception the plugin throws and returns it as an `Err`
//! naming the call, the exception's type and its `what()`, since Rust cannot
//! catch one (`680-audio-units.md` decision 9). A call that returns a failing
//! status is an `Err` too, naming the call and the status.
//!
//! The render-thread calls (`AudioUnitRender`, `MusicDeviceMIDIEvent`,
//! `AudioUnitScheduleParameters`) are not made through it, as no format's
//! render is.

use std::ffi::c_void;
use std::ptr::NonNull;

use crate::core::plugin_host::guard::Thrown;
use objc2::runtime::AnyObject;
use objc2_audio_toolbox::{
    AUParameterListenerRef, AudioComponent, AudioUnit, AudioUnitElement, AudioUnitParameter,
    AudioUnitParameterID, AudioUnitPropertyID, AudioUnitScope, kAudioUnitScope_Global,
};

use super::ffi::OSStatus;

unsafe extern "C" {
    /// `AudioComponentInstanceNew`, caught; `guard.cpp`.
    fn stev_au_instance_new(
        component: AudioComponent,
        instance: *mut AudioUnit,
        out: *mut OSStatus,
        thrown: *mut Thrown,
    ) -> bool;

    /// `AudioUnitInitialize`, caught; `guard.cpp`.
    fn stev_au_initialize(unit: AudioUnit, out: *mut OSStatus, thrown: *mut Thrown) -> bool;

    /// `AudioUnitUninitialize`, caught; `guard.cpp`.
    fn stev_au_uninitialize(unit: AudioUnit, out: *mut OSStatus, thrown: *mut Thrown) -> bool;

    /// `AudioComponentInstanceDispose`, caught; `guard.cpp`.
    fn stev_au_dispose(unit: AudioUnit, out: *mut OSStatus, thrown: *mut Thrown) -> bool;

    /// `AudioUnitSetProperty`, caught; `guard.cpp`.
    fn stev_au_set_property(
        unit: AudioUnit,
        id: AudioUnitPropertyID,
        scope: AudioUnitScope,
        element: AudioUnitElement,
        data: *const c_void,
        size: u32,
        out: *mut OSStatus,
        thrown: *mut Thrown,
    ) -> bool;

    /// `AudioUnitGetProperty`, caught; `guard.cpp`.
    fn stev_au_get_property(
        unit: AudioUnit,
        id: AudioUnitPropertyID,
        scope: AudioUnitScope,
        element: AudioUnitElement,
        data: *mut c_void,
        size: *mut u32,
        out: *mut OSStatus,
        thrown: *mut Thrown,
    ) -> bool;

    /// `AudioUnitGetParameter`, caught; `guard.cpp`.
    fn stev_au_get_parameter(
        unit: AudioUnit,
        id: AudioUnitParameterID,
        scope: AudioUnitScope,
        element: AudioUnitElement,
        value: *mut f32,
        out: *mut OSStatus,
        thrown: *mut Thrown,
    ) -> bool;

    /// `AudioUnitSetParameter`, caught; `guard.cpp`.
    fn stev_au_set_parameter(
        unit: AudioUnit,
        id: AudioUnitParameterID,
        scope: AudioUnitScope,
        element: AudioUnitElement,
        value: f32,
        out: *mut OSStatus,
        thrown: *mut Thrown,
    ) -> bool;

    /// `AUParameterListenerNotify`, caught; `guard.cpp`.
    fn stev_au_notify(
        listener: AUParameterListenerRef,
        sender: *mut c_void,
        parameter: *const AudioUnitParameter,
        out: *mut OSStatus,
        thrown: *mut Thrown,
    ) -> bool;

    /// The Cocoa view factory's `uiViewForAudioUnit:withSize:`, caught;
    /// `guard.cpp`.
    fn stev_au_view_for(
        factory: *mut AnyObject,
        unit: AudioUnit,
        view: *mut *mut AnyObject,
        thrown: *mut Thrown,
    ) -> bool;

    /// `AudioUnitGetPropertyInfo`'s size, caught; `guard.cpp`.
    fn stev_au_property_size(
        unit: AudioUnit,
        id: AudioUnitPropertyID,
        scope: AudioUnitScope,
        element: AudioUnitElement,
        size: *mut u32,
        out: *mut OSStatus,
        thrown: *mut Thrown,
    ) -> bool;
}

/// Runs one shim `call` named `name`: `Ok` when it returned `noErr`, else
/// `Err("<name> threw <type>: <what>")` or `Err("<name> failed (<status>)")`.
fn guarded(
    name: &str,
    call: impl FnOnce(*mut OSStatus, *mut Thrown) -> bool,
) -> Result<(), String> {
    let mut thrown = Thrown::new();
    let mut status: OSStatus = 0;
    if !call(&mut status, &mut thrown) {
        return Err(thrown.message(name));
    }
    checked(name, status)
}

/// `Ok` for `noErr`, else `Err("<name> failed (<status>)")`, with the status
/// as Apple's tools print it.
pub(super) fn checked(name: &str, status: OSStatus) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{name} failed ({})", describe_status(status)))
    }
}

/// An `OSStatus` the way Apple's tools print one: a four-character code when
/// its bytes are printable (`'fmt?'`), else the number.
pub(super) fn describe_status(status: OSStatus) -> String {
    let bytes = status.to_be_bytes();
    if bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        format!("'{}'", String::from_utf8_lossy(&bytes))
    } else {
        status.to_string()
    }
}

/// A new instance of `component`.
///
/// # Safety
///
/// `component` is one the registry returned.
pub(super) unsafe fn instance_new(component: AudioComponent) -> Result<NonNull<c_void>, String> {
    let mut instance: AudioUnit = std::ptr::null_mut();
    guarded("AudioComponentInstanceNew", |out, thrown| {
        // SAFETY: the caller's `component`; every pointer is a local.
        unsafe { stev_au_instance_new(component, &mut instance, out, thrown) }
    })?;
    NonNull::new(instance.cast()).ok_or_else(|| "AudioComponentInstanceNew gave nothing".into())
}

/// `AudioUnitInitialize`.
///
/// # Safety
///
/// `unit` is a live instance, on the main thread.
pub(super) unsafe fn initialize(unit: AudioUnit) -> Result<(), String> {
    guarded("AudioUnitInitialize", |out, thrown| {
        // SAFETY: the caller's live `unit`; the pointers are locals.
        unsafe { stev_au_initialize(unit, out, thrown) }
    })
}

/// `AudioUnitUninitialize`.
///
/// # Safety
///
/// `unit` is a live instance, on the main thread, not rendering.
pub(super) unsafe fn uninitialize(unit: AudioUnit) -> Result<(), String> {
    guarded("AudioUnitUninitialize", |out, thrown| {
        // SAFETY: the caller's live `unit`; the pointers are locals.
        unsafe { stev_au_uninitialize(unit, out, thrown) }
    })
}

/// `AudioComponentInstanceDispose`.
///
/// # Safety
///
/// `unit` is a live instance, on the main thread, never used again.
pub(super) unsafe fn dispose(unit: AudioUnit) -> Result<(), String> {
    guarded("AudioComponentInstanceDispose", |out, thrown| {
        // SAFETY: the caller's live `unit`; the pointers are locals.
        unsafe { stev_au_dispose(unit, out, thrown) }
    })
}

/// Sets property `id` in `scope`/`element` to `value`.
///
/// # Safety
///
/// `unit` is a live instance, on the main thread, and `T` is the type the
/// property holds.
pub(super) unsafe fn set_property<T>(
    unit: AudioUnit,
    id: AudioUnitPropertyID,
    scope: AudioUnitScope,
    element: AudioUnitElement,
    value: &T,
) -> Result<(), String> {
    guarded(&format!("setting property {id}"), |out, thrown| {
        // SAFETY: the caller's live `unit`; `value` is a `T` the property
        // holds, read for `size_of::<T>()` bytes during the call.
        unsafe {
            stev_au_set_property(
                unit,
                id,
                scope,
                element,
                (value as *const T).cast(),
                size_of::<T>() as u32,
                out,
                thrown,
            )
        }
    })
}

/// Reads property `id` in `scope`/`element` into `value`.
///
/// # Safety
///
/// `unit` is a live instance, on the main thread, and `T` is the type the
/// property holds.
pub(super) unsafe fn get_property<T>(
    unit: AudioUnit,
    id: AudioUnitPropertyID,
    scope: AudioUnitScope,
    element: AudioUnitElement,
    value: &mut T,
) -> Result<(), String> {
    let mut size = size_of::<T>() as u32;
    guarded(&format!("reading property {id}"), |out, thrown| {
        // SAFETY: the caller's live `unit`; `value` has room for the `T` the
        // property holds.
        unsafe {
            stev_au_get_property(
                unit,
                id,
                scope,
                element,
                (value as *mut T).cast(),
                &mut size,
                out,
                thrown,
            )
        }
    })
}

/// Reads property `id`, whose size varies, into a buffer of `T`s as long
/// as the unit says it is.
///
/// # Safety
///
/// `unit` is a live instance, on the main thread, and the property is an
/// array of `T`.
pub(super) unsafe fn get_property_array<T: Copy + Default>(
    unit: AudioUnit,
    id: AudioUnitPropertyID,
    scope: AudioUnitScope,
    element: AudioUnitElement,
) -> Result<Vec<T>, String> {
    let mut size = 0u32;
    guarded(&format!("sizing property {id}"), |out, thrown| {
        // SAFETY: the caller's live `unit`; the pointers are locals.
        unsafe { stev_au_property_size(unit, id, scope, element, &mut size, out, thrown) }
    })?;
    let mut items = vec![T::default(); size as usize / size_of::<T>()];
    let mut size = (items.len() * size_of::<T>()) as u32;
    if items.is_empty() {
        return Ok(items);
    }
    guarded(&format!("reading property {id}"), |out, thrown| {
        // SAFETY: the caller's live `unit`; `items` has room for `size` bytes
        // of `T`s.
        unsafe {
            stev_au_get_property(
                unit,
                id,
                scope,
                element,
                items.as_mut_ptr().cast(),
                &mut size,
                out,
                thrown,
            )
        }
    })?;
    items.truncate(size as usize / size_of::<T>());
    Ok(items)
}

/// Global parameter `id`'s plain value.
///
/// # Safety
///
/// `unit` is a live instance, on the main thread.
pub(super) unsafe fn get_parameter(
    unit: AudioUnit,
    id: AudioUnitParameterID,
) -> Result<f32, String> {
    let mut value = 0.0;
    guarded("AudioUnitGetParameter", |out, thrown| {
        // SAFETY: the caller's live `unit`; the pointers are locals.
        unsafe {
            stev_au_get_parameter(unit, id, kAudioUnitScope_Global, 0, &mut value, out, thrown)
        }
    })?;
    Ok(value)
}

/// Sets global parameter `id` to the plain `value`, at once.
///
/// # Safety
///
/// `unit` is a live instance, on the main thread.
pub(super) unsafe fn set_parameter(
    unit: AudioUnit,
    id: AudioUnitParameterID,
    value: f32,
) -> Result<(), String> {
    guarded("AudioUnitSetParameter", |out, thrown| {
        // SAFETY: the caller's live `unit`; the pointers are locals.
        unsafe { stev_au_set_parameter(unit, id, kAudioUnitScope_Global, 0, value, out, thrown) }
    })
}

/// Tells `parameter`'s listeners, all but `listener` itself, that it moved.
///
/// # Safety
///
/// `listener` is live, `parameter` names a live unit, on the main thread.
pub(super) unsafe fn notify(
    listener: AUParameterListenerRef,
    parameter: &AudioUnitParameter,
) -> Result<(), String> {
    guarded("AUParameterListenerNotify", |out, thrown| {
        // SAFETY: the caller's live listener and parameter; the pointers
        // are locals.
        unsafe { stev_au_notify(listener, std::ptr::null_mut(), parameter, out, thrown) }
    })
}

/// The view `factory` makes for `unit` at its default size, autoreleased,
/// or null if it made none.
///
/// # Safety
///
/// `factory` answers `uiViewForAudioUnit:withSize:` (`AUCocoaUIBase`), and
/// `unit` is a live instance, on the main thread.
pub(super) unsafe fn view_for(
    factory: *mut AnyObject,
    unit: AudioUnit,
) -> Result<*mut AnyObject, String> {
    let mut view = std::ptr::null_mut();
    let mut thrown = Thrown::new();
    // SAFETY: the caller's factory and unit; the pointers are locals.
    if unsafe { stev_au_view_for(factory, unit, &mut view, &mut thrown) } {
        Ok(view)
    } else {
        Err(thrown.message("uiViewForAudioUnit:withSize:"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_prints_as_its_four_characters_when_it_has_them() {
        // `kAudioUnitErr_FormatNotSupported` is a number; `'fmt?'` isn't.
        assert_eq!(describe_status(-10868), "-10868");
        assert_eq!(
            describe_status(i32::from_be_bytes(*b"fmt?")),
            "'fmt?'".to_owned()
        );
        assert!(checked("x", 0).is_ok());
        assert_eq!(
            checked("AudioUnitInitialize", -50).unwrap_err(),
            "AudioUnitInitialize failed (-50)"
        );
    }
}
