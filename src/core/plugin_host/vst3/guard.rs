//! The plugin calls a C++ exception may escape from, made through a C++ shim
//! that catches it (`guard.cpp`).
//!
//! A VST3 plugin is C++, and nothing stops one from letting an exception out
//! of a call into it: FM8's `bundleEntry` throws when a folder it wants is
//! missing (#53). Rust cannot catch a foreign exception: one that reaches a
//! Rust frame unwinds through it without its cleanup and aborts the app at the
//! first `catch_unwind` it meets, unsaved work and all. So the call has to be
//! made from C++, inside `try`, and the throw turned into an `Err` there,
//! before any Rust frame is in its path. Each function here is one such call;
//! the `Err` names the exception's type and its `what()`.
//!
//! Guarded are the calls of a load, all on the main thread: the module entry,
//! the factory, `createInstance`, `initialize`, `setupProcessing` and
//! `setActive`. The audio thread's `process` is not: a guard there would cost
//! every block, and a plugin throwing mid-render is past saving anyway.
//!
//! See `docs/180-vst3-host.md` § A plugin that throws.

use std::ffi::{CStr, c_char, c_void};

use vst3::Steinberg::Vst::{IAudioProcessor, IComponent, ProcessSetup};
use vst3::Steinberg::{FIDString, FUnknown, IPluginBase, IPluginFactory, TBool, tresult};

use super::module::{BundleEntryFn, GetFactoryFn};

/// The bytes the shim may write an exception's description into, its
/// terminator included.
const WHAT_LEN: usize = 512;

unsafe extern "C" {
    /// `bundleEntry(bundle)`, caught; `guard.cpp`.
    fn stev_vst3_bundle_entry(
        entry: BundleEntryFn,
        bundle: *mut c_void,
        out: *mut bool,
        what: *mut c_char,
        what_len: usize,
    ) -> bool;

    /// `GetPluginFactory()`, caught; `guard.cpp`.
    fn stev_vst3_get_factory(
        get_factory: GetFactoryFn,
        out: *mut *mut IPluginFactory,
        what: *mut c_char,
        what_len: usize,
    ) -> bool;

    /// `IPluginFactory::createInstance`, caught; `guard.cpp`.
    fn stev_vst3_create_instance(
        create: unsafe extern "system" fn(
            *mut IPluginFactory,
            FIDString,
            FIDString,
            *mut *mut c_void,
        ) -> tresult,
        factory: *mut IPluginFactory,
        cid: FIDString,
        iid: FIDString,
        obj: *mut *mut c_void,
        out: *mut tresult,
        what: *mut c_char,
        what_len: usize,
    ) -> bool;

    /// `IPluginBase::initialize`, caught; `guard.cpp`.
    fn stev_vst3_initialize(
        initialize: unsafe extern "system" fn(*mut IPluginBase, *mut FUnknown) -> tresult,
        object: *mut IPluginBase,
        context: *mut FUnknown,
        out: *mut tresult,
        what: *mut c_char,
        what_len: usize,
    ) -> bool;

    /// `IAudioProcessor::setupProcessing`, caught; `guard.cpp`.
    fn stev_vst3_setup_processing(
        setup_processing: unsafe extern "system" fn(
            *mut IAudioProcessor,
            *mut ProcessSetup,
        ) -> tresult,
        processor: *mut IAudioProcessor,
        setup: *mut ProcessSetup,
        out: *mut tresult,
        what: *mut c_char,
        what_len: usize,
    ) -> bool;

    /// `IComponent::setActive`, caught; `guard.cpp`.
    fn stev_vst3_set_active(
        set_active: unsafe extern "system" fn(*mut IComponent, TBool) -> tresult,
        component: *mut IComponent,
        state: TBool,
        out: *mut tresult,
        what: *mut c_char,
        what_len: usize,
    ) -> bool;
}

/// Runs one shim `call`, handing it the buffer for an exception's
/// description: `Ok` when the plugin returned, else `Err("threw <type>:
/// <what>")`.
fn guarded(call: impl FnOnce(*mut c_char, usize) -> bool) -> Result<(), String> {
    let mut what = [0u8; WHAT_LEN];
    if call(what.as_mut_ptr().cast(), WHAT_LEN) {
        return Ok(());
    }
    let description = CStr::from_bytes_until_nul(&what)
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_default();
    Err(if description.is_empty() {
        "threw an exception".to_string()
    } else {
        format!("threw {description}")
    })
}

/// `entry(bundle)`: the module's `bundleEntry`, and whether it succeeded.
///
/// # Safety
///
/// `entry` is a loaded module's `bundleEntry` and `bundle` its `CFBundleRef`.
pub(super) unsafe fn bundle_entry(
    entry: BundleEntryFn,
    bundle: *mut c_void,
) -> Result<bool, String> {
    let mut entered = false;
    // SAFETY: the caller's contract; `entered` outlives the call.
    guarded(|what, len| unsafe { stev_vst3_bundle_entry(entry, bundle, &mut entered, what, len) })?;
    Ok(entered)
}

/// `get_factory()`: the module's factory, already `addRef`'d, or null.
///
/// # Safety
///
/// `get_factory` is a loaded module's `GetPluginFactory`, its entry call made.
pub(super) unsafe fn get_factory(get_factory: GetFactoryFn) -> Result<*mut IPluginFactory, String> {
    let mut factory = std::ptr::null_mut();
    // SAFETY: the caller's contract; `factory` outlives the call.
    guarded(|what, len| unsafe { stev_vst3_get_factory(get_factory, &mut factory, what, len) })?;
    Ok(factory)
}

/// `factory->createInstance(cid, iid, obj)`.
///
/// # Safety
///
/// `factory` is a live plugin factory; `cid` and `iid` point at 16-byte ids
/// and `obj` at a pointer the plugin may write.
pub(super) unsafe fn create_instance(
    factory: *mut IPluginFactory,
    cid: FIDString,
    iid: FIDString,
    obj: *mut *mut c_void,
) -> Result<tresult, String> {
    // SAFETY: the caller guarantees a live factory, whose vtable is read for
    // the method.
    let create = unsafe { (*(*factory).vtbl).createInstance };
    let mut result = 0;
    // SAFETY: the caller's contract; `result` outlives the call.
    guarded(|what, len| unsafe {
        stev_vst3_create_instance(create, factory, cid, iid, obj, &mut result, what, len)
    })?;
    Ok(result)
}

/// `object->initialize(context)`: a component's or an edit controller's.
///
/// # Safety
///
/// `object` is a live, uninitialised `IPluginBase` (a component or a
/// controller, whose vtables both begin with `IPluginBase`'s), and `context`
/// the host application.
pub(super) unsafe fn initialize(
    object: *mut IPluginBase,
    context: *mut FUnknown,
) -> Result<tresult, String> {
    // SAFETY: the caller guarantees a live object, whose vtable is read for
    // the method.
    let method = unsafe { (*(*object).vtbl).initialize };
    // SAFETY: the caller's contract.
    unsafe { call_initialize(method, object, context) }
}

/// [`initialize`] with the method given, which is what the tests can give.
///
/// # Safety
///
/// As [`initialize`], with `method` the object's `initialize`.
unsafe fn call_initialize(
    method: unsafe extern "system" fn(*mut IPluginBase, *mut FUnknown) -> tresult,
    object: *mut IPluginBase,
    context: *mut FUnknown,
) -> Result<tresult, String> {
    let mut result = 0;
    // SAFETY: the caller's contract; `result` outlives the call.
    guarded(|what, len| unsafe {
        stev_vst3_initialize(method, object, context, &mut result, what, len)
    })?;
    Ok(result)
}

/// `processor->setupProcessing(setup)`.
///
/// # Safety
///
/// `processor` is a live audio processor of an initialised, inactive
/// component, with no `process` call in flight.
pub(super) unsafe fn setup_processing(
    processor: *mut IAudioProcessor,
    setup: &mut ProcessSetup,
) -> Result<tresult, String> {
    // SAFETY: the caller guarantees a live processor, whose vtable is read
    // for the method.
    let method = unsafe { (*(*processor).vtbl).setupProcessing };
    let mut result = 0;
    // SAFETY: the caller's contract; `setup` and `result` outlive the call.
    guarded(|what, len| unsafe {
        stev_vst3_setup_processing(method, processor, setup, &mut result, what, len)
    })?;
    Ok(result)
}

/// `component->setActive(active)`.
///
/// # Safety
///
/// `component` is a live, initialised component, with no `process` call in
/// flight.
pub(super) unsafe fn set_active(
    component: *mut IComponent,
    active: bool,
) -> Result<tresult, String> {
    // SAFETY: the caller guarantees a live component, whose vtable is read
    // for the method.
    let method = unsafe { (*(*component).vtbl).setActive };
    let mut result = 0;
    // SAFETY: the caller's contract; `result` outlives the call.
    guarded(|what, len| unsafe {
        stev_vst3_set_active(
            method,
            component,
            TBool::from(active),
            &mut result,
            what,
            len,
        )
    })?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" {
        /// Throws `std::runtime_error("boom")`; `guard_test.cpp`.
        fn stev_test_throws_runtime_error(
            object: *mut IPluginBase,
            context: *mut FUnknown,
        ) -> tresult;
        /// Throws an `int`; `guard_test.cpp`.
        fn stev_test_throws_int(object: *mut IPluginBase, context: *mut FUnknown) -> tresult;
        /// Returns 7; `guard_test.cpp`.
        fn stev_test_returns_seven(object: *mut IPluginBase, context: *mut FUnknown) -> tresult;
    }

    unsafe extern "C" {
        /// Throws `std::logic_error("no folder")`; `guard_test.cpp`.
        fn stev_test_entry_throws(bundle: *mut c_void) -> bool;
    }

    /// Calls `method` through the `initialize` guard with null arguments,
    /// which the test methods ignore.
    fn initialize_with(
        method: unsafe extern "system" fn(*mut IPluginBase, *mut FUnknown) -> tresult,
    ) -> Result<tresult, String> {
        // SAFETY: the test methods touch neither argument.
        unsafe { call_initialize(method, std::ptr::null_mut(), std::ptr::null_mut()) }
    }

    #[test]
    fn a_thrown_std_exception_comes_back_with_its_type_and_text() {
        assert_eq!(
            initialize_with(stev_test_throws_runtime_error),
            Err("threw std::runtime_error: boom".to_string())
        );
    }

    #[test]
    fn a_thrown_value_that_is_no_std_exception_comes_back_with_its_type() {
        assert_eq!(
            initialize_with(stev_test_throws_int),
            Err("threw int".to_string())
        );
    }

    #[test]
    fn a_call_that_returns_passes_its_result_through() {
        assert_eq!(initialize_with(stev_test_returns_seven), Ok(7));
    }

    #[test]
    fn a_module_entry_that_throws_is_an_error_not_an_abort() {
        // SAFETY: the test entry ignores its bundle.
        let entered = unsafe { bundle_entry(stev_test_entry_throws, std::ptr::null_mut()) };
        assert_eq!(
            entered,
            Err("threw std::logic_error: no folder".to_string())
        );
    }
}
