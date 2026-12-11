//! The plugin calls of a load and a teardown, made from a C++ shim (`guard.cpp`) that
//! catches a C++ exception the plugin throws and returns it as an `Err`
//! naming the call, the exception's type and its `what()`, since Rust cannot
//! catch one (#53). See `docs/180-vst3-host.md` § A plugin that throws.

use std::ffi::{CStr, c_void};

use vst3::Steinberg::Vst::{IAudioProcessor, IComponent, IEditController, ProcessSetup};
use vst3::Steinberg::{FIDString, FUnknown, IBStream, IPluginBase, IPluginFactory, TBool, tresult};

use super::module::{BundleEntryFn, GetFactoryFn};

/// The size of [`Thrown`]'s text, which `guard.cpp`'s `Thrown` repeats.
const THROWN_LEN: usize = 512;

/// Where the shim writes what a plugin threw: its type and `what()`,
/// NUL-terminated. `guard.cpp`'s `Thrown`.
#[repr(C)]
struct Thrown {
    /// The description, cut to fit.
    text: [u8; THROWN_LEN],
}

unsafe extern "C" {
    /// `bundleEntry(bundle)`, caught; `guard.cpp`.
    fn stev_vst3_bundle_entry(
        entry: BundleEntryFn,
        bundle: *mut c_void,
        out: *mut bool,
        thrown: *mut Thrown,
    ) -> bool;

    /// `GetPluginFactory()`, caught; `guard.cpp`.
    fn stev_vst3_get_factory(
        get_factory: GetFactoryFn,
        out: *mut *mut IPluginFactory,
        thrown: *mut Thrown,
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
        thrown: *mut Thrown,
    ) -> bool;

    /// `IPluginBase::initialize`, caught; `guard.cpp`.
    fn stev_vst3_initialize(
        initialize: unsafe extern "system" fn(*mut IPluginBase, *mut FUnknown) -> tresult,
        object: *mut IPluginBase,
        context: *mut FUnknown,
        out: *mut tresult,
        thrown: *mut Thrown,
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
        thrown: *mut Thrown,
    ) -> bool;

    /// `IComponent::setState`, caught; `guard.cpp`.
    fn stev_vst3_component_state(
        set_state: unsafe extern "system" fn(*mut IComponent, *mut IBStream) -> tresult,
        component: *mut IComponent,
        stream: *mut IBStream,
        out: *mut tresult,
        thrown: *mut Thrown,
    ) -> bool;

    /// `IEditController::setComponentState` or `setState`, caught;
    /// `guard.cpp`.
    fn stev_vst3_controller_state(
        set_state: unsafe extern "system" fn(*mut IEditController, *mut IBStream) -> tresult,
        controller: *mut IEditController,
        stream: *mut IBStream,
        out: *mut tresult,
        thrown: *mut Thrown,
    ) -> bool;

    /// `IPluginBase::terminate`, caught; `guard.cpp`.
    fn stev_vst3_terminate(
        terminate: unsafe extern "system" fn(*mut IPluginBase) -> tresult,
        object: *mut IPluginBase,
        out: *mut tresult,
        thrown: *mut Thrown,
    ) -> bool;

    /// `IComponent::setActive`, caught; `guard.cpp`.
    fn stev_vst3_set_active(
        set_active: unsafe extern "system" fn(*mut IComponent, TBool) -> tresult,
        component: *mut IComponent,
        state: TBool,
        out: *mut tresult,
        thrown: *mut Thrown,
    ) -> bool;
}

/// Runs one shim `call` of the plugin's `name`d method: `Ok` when it
/// returned, else `Err("<name> threw <type>: <what>")`.
fn guarded(name: &str, call: impl FnOnce(*mut Thrown) -> bool) -> Result<(), String> {
    let mut thrown = Thrown {
        text: [0; THROWN_LEN],
    };
    if call(&mut thrown) {
        return Ok(());
    }
    let description = CStr::from_bytes_until_nul(&thrown.text)
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_default();
    Err(if description.is_empty() {
        format!("{name} threw an exception")
    } else {
        format!("{name} threw {description}")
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
    guarded("bundleEntry", |thrown| unsafe {
        stev_vst3_bundle_entry(entry, bundle, &mut entered, thrown)
    })?;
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
    guarded("GetPluginFactory", |thrown| unsafe {
        stev_vst3_get_factory(get_factory, &mut factory, thrown)
    })?;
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
    guarded("createInstance", |thrown| unsafe {
        stev_vst3_create_instance(create, factory, cid, iid, obj, &mut result, thrown)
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
    let mut result = 0;
    // SAFETY: the caller's contract; `result` outlives the call.
    guarded("initialize", |thrown| unsafe {
        stev_vst3_initialize(method, object, context, &mut result, thrown)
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
    guarded("setupProcessing", |thrown| unsafe {
        stev_vst3_setup_processing(method, processor, setup, &mut result, thrown)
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
    guarded("setActive", |thrown| unsafe {
        stev_vst3_set_active(method, component, TBool::from(active), &mut result, thrown)
    })?;
    Ok(result)
}

/// `component->setState(stream)`: the processor's half of a saved preset.
///
/// # Safety
///
/// `component` is a live, initialised, inactive component and `stream` a live
/// stream.
pub(super) unsafe fn component_set_state(
    component: *mut IComponent,
    stream: *mut IBStream,
) -> Result<tresult, String> {
    // SAFETY: the caller guarantees a live component, whose vtable is read
    // for the method.
    let method = unsafe { (*(*component).vtbl).setState };
    let mut result = 0;
    // SAFETY: the caller's contract; `result` outlives the call.
    guarded("setState", |thrown| unsafe {
        stev_vst3_component_state(method, component, stream, &mut result, thrown)
    })?;
    Ok(result)
}

/// `controller->setComponentState(stream)`: the processor's state, for the
/// controller to show.
///
/// # Safety
///
/// `controller` is a live, initialised edit controller and `stream` a live
/// stream.
pub(super) unsafe fn controller_set_component_state(
    controller: *mut IEditController,
    stream: *mut IBStream,
) -> Result<tresult, String> {
    // SAFETY: the caller guarantees a live controller, whose vtable is read
    // for the method.
    let method = unsafe { (*(*controller).vtbl).setComponentState };
    let mut result = 0;
    // SAFETY: the caller's contract; `result` outlives the call.
    guarded("setComponentState", |thrown| unsafe {
        stev_vst3_controller_state(method, controller, stream, &mut result, thrown)
    })?;
    Ok(result)
}

/// `controller->setState(stream)`: the controller's own half of a saved
/// preset.
///
/// # Safety
///
/// As [`controller_set_component_state`].
pub(super) unsafe fn controller_set_state(
    controller: *mut IEditController,
    stream: *mut IBStream,
) -> Result<tresult, String> {
    // SAFETY: the caller guarantees a live controller, whose vtable is read
    // for the method.
    let method = unsafe { (*(*controller).vtbl).setState };
    let mut result = 0;
    // SAFETY: the caller's contract; `result` outlives the call.
    guarded("setState", |thrown| unsafe {
        stev_vst3_controller_state(method, controller, stream, &mut result, thrown)
    })?;
    Ok(result)
}

/// `object->terminate()`: a component's or an edit controller's.
///
/// # Safety
///
/// `object` is a live, initialised `IPluginBase`, as in [`initialize`].
pub(super) unsafe fn terminate(object: *mut IPluginBase) -> Result<tresult, String> {
    // SAFETY: the caller guarantees a live object, whose vtable is read for
    // the method.
    let method = unsafe { (*(*object).vtbl).terminate };
    let mut result = 0;
    // SAFETY: the caller's contract; `result` outlives the call.
    guarded("terminate", |thrown| unsafe {
        stev_vst3_terminate(method, object, &mut result, thrown)
    })?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        /// Throws `std::runtime_error("boom")`; `guard_test.cpp`.
        fn stev_test_throws_runtime_error(bundle: *mut c_void) -> bool;
        /// Throws an `int`; `guard_test.cpp`.
        fn stev_test_throws_int(bundle: *mut c_void) -> bool;
        /// Returns true; `guard_test.cpp`.
        fn stev_test_returns_true(bundle: *mut c_void) -> bool;
        /// A fake component laid out as `IComponent`, every guarded method
        /// throwing when `throws`; `guard_test.cpp`.
        fn stev_test_fake_component(throws: bool) -> *mut IComponent;
        /// Frees a [`stev_test_fake_component`].
        fn stev_test_free_fake_component(component: *mut IComponent);
    }

    /// Runs `test` against a fake component, freed after.
    fn with_fake_component(throws: bool, test: impl FnOnce(*mut IComponent)) {
        // SAFETY: made here, used only by `test`, freed once.
        unsafe {
            let component = stev_test_fake_component(throws);
            test(component);
            stev_test_free_fake_component(component);
        }
    }

    /// Calls `entry` through the guard with a null bundle, which the test
    /// entries ignore.
    fn enter(entry: BundleEntryFn) -> Result<bool, String> {
        // SAFETY: the test entries touch nothing.
        unsafe { bundle_entry(entry, std::ptr::null_mut()) }
    }

    #[test]
    fn a_thrown_std_exception_comes_back_with_the_call_its_type_and_text() {
        assert_eq!(
            enter(stev_test_throws_runtime_error),
            Err("bundleEntry threw std::runtime_error: boom".to_string())
        );
    }

    #[test]
    fn a_thrown_value_that_is_no_std_exception_comes_back_with_its_type() {
        assert_eq!(
            enter(stev_test_throws_int),
            Err("bundleEntry threw int".to_string())
        );
    }

    #[test]
    fn a_call_that_returns_passes_its_result_through() {
        assert_eq!(enter(stev_test_returns_true), Ok(true));
    }

    #[test]
    fn each_wrapper_reaches_its_own_vtable_method_with_its_arguments() {
        with_fake_component(false, |component| {
            // SAFETY: a live fake whose methods touch no argument.
            unsafe {
                assert_eq!(initialize(component.cast(), std::ptr::null_mut()), Ok(11));
                assert_eq!(terminate(component.cast()), Ok(12));
                assert_eq!(component_set_state(component, std::ptr::null_mut()), Ok(13));
                assert_eq!(set_active(component, false), Ok(20));
                assert_eq!(set_active(component, true), Ok(21));
            }
        });
    }

    #[test]
    fn a_throw_from_a_vtable_method_is_named_by_its_call() {
        with_fake_component(true, |component| {
            // SAFETY: a live fake whose methods touch no argument.
            unsafe {
                assert_eq!(
                    initialize(component.cast(), std::ptr::null_mut()),
                    Err("initialize threw std::logic_error: initialize".to_string())
                );
                assert_eq!(
                    set_active(component, true),
                    Err("setActive threw std::logic_error: setActive".to_string())
                );
                assert_eq!(
                    terminate(component.cast()),
                    Err("terminate threw std::logic_error: terminate".to_string())
                );
            }
        });
    }
}
