//! A CLAP bundle's entry and plugin factory, called through a C++ shim
//! (`guard.cpp`) that catches a C++ exception the plugin throws, since Rust
//! cannot catch one (#58). `clack-host` makes these calls itself, so Stev
//! hands it a [`GuardedEntry`]: the bundle's entry table with `init` and
//! `get_factory` pointing at the shim's trampolines, and the plugin factory
//! `get_factory` returns wrapped the same way. A throw is kept on the
//! calling thread and read back by [`watch`] after the `clack-host` call.
//! The plugin's own calls (`init`, `activate`, its extensions) are not
//! covered. See `docs/670-clap-throw-guard.md`.

use std::ffi::{CStr, CString, c_char, c_void};
use std::mem::ManuallyDrop;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use clack_host::entry::{EntryDescriptor, EntryProvider, LibraryEntry};
use clack_host::prelude::PluginEntry;
use log::warn;
use objc2_core_foundation::{CFBundle, CFURL};

use crate::core::plugin_host::catalog::ScanFailure;
use crate::core::plugin_host::guard::Thrown;

/// `clap_plugin_entry.init`.
type InitFn = unsafe extern "C" fn(*const c_char) -> bool;

/// `clap_plugin_entry.get_factory`.
type GetFactoryFn = unsafe extern "C" fn(*const c_char) -> *const c_void;

unsafe extern "C" {
    /// Claims a slot for an entry with `init` and `get_factory`, writing its
    /// trampolines out; -1 when every slot is taken. `guard.cpp`.
    fn stev_clap_claim_slot(
        init: InitFn,
        get_factory: GetFactoryFn,
        init_out: *mut Option<InitFn>,
        get_factory_out: *mut Option<GetFactoryFn>,
    ) -> i32;

    /// Frees a claimed slot; whether its entry's `init` threw. `guard.cpp`.
    fn stev_clap_release_slot(slot: i32) -> bool;

    /// Moves this thread's kept throw out, clearing it; false when there is
    /// none. `guard.cpp`.
    fn stev_clap_take_thrown(call: *mut *const c_char, thrown: *mut Thrown) -> bool;
}

/// This thread's kept throw, cleared: `"<call> threw <type>: <what>"`.
fn take_thrown() -> Option<String> {
    let mut call = std::ptr::null();
    let mut thrown = Thrown::new();
    // SAFETY: both outlive the call, which writes them only when it returns
    // true; `call` is then one of the shim's static names.
    let call = unsafe {
        if !stev_clap_take_thrown(&mut call, &mut thrown) {
            return None;
        }
        CStr::from_ptr(call).to_string_lossy()
    };
    Some(thrown.message(&call))
}

/// Runs `call`, a `clack-host` call that may reach a guarded entry or
/// factory on this thread: its result, or the first throw the shim caught
/// during it. A throw wins over whatever `clack-host` made of the failed
/// call (`670` decision 5).
pub(super) fn watch<T>(call: impl FnOnce() -> T) -> Result<T, String> {
    // A throw an earlier call left unread belongs to that call, not this one.
    let _ = take_thrown();
    let value = call();
    take_thrown().map_or(Ok(value), Err)
}

/// Claims a slot for an entry's `init` and `get_factory`: the slot and its
/// two trampolines, or `None` when every slot is taken.
fn claim_slot(init: InitFn, get_factory: GetFactoryFn) -> Option<(i32, InitFn, GetFactoryFn)> {
    let mut guarded_init = None;
    let mut guarded_get_factory = None;
    // SAFETY: the shim only stores the originals; the outputs outlive the
    // call.
    let slot = unsafe {
        stev_clap_claim_slot(
            init,
            get_factory,
            &mut guarded_init,
            &mut guarded_get_factory,
        )
    };
    if slot < 0 {
        return None;
    }
    Some((slot, guarded_init?, guarded_get_factory?))
}

/// The `clack-host` entry provider for one bundle: its library and a copy of
/// its entry table, whose `init` and `get_factory` go through the shim's
/// slot for it. With no slot free, the copy is the plugin's own, unguarded.
struct GuardedEntry {
    /// The table `clack-host` calls, boxed so its address is stable.
    descriptor: Box<EntryDescriptor>,
    /// The loaded library; left mapped when its `init` threw
    /// (`670` decision 7).
    library: ManuallyDrop<LibraryEntry>,
    /// The shim's slot for the bundle, freed on drop.
    slot: Option<i32>,
}

impl GuardedEntry {
    /// Wraps `library`'s entry, claiming a slot for it.
    fn new(library: LibraryEntry, bundle: &Path) -> Self {
        // SAFETY: `LibraryEntry` keeps the table valid while it lives, and it
        // is read here, with the library held.
        let mut descriptor = Box::new(unsafe { library.entry_pointer().read() });
        let slot = match (descriptor.init, descriptor.get_factory) {
            (Some(init), Some(get_factory)) => match claim_slot(init, get_factory) {
                Some((slot, guarded_init, guarded_get_factory)) => {
                    descriptor.init = Some(guarded_init);
                    descriptor.get_factory = Some(guarded_get_factory);
                    Some(slot)
                }
                None => {
                    warn!(
                        "clap: no guard slot left for {}; a throw while it loads closes Stev",
                        bundle.display()
                    );
                    None
                }
            },
            // `clack-host` refuses an entry without `init`; one without
            // `get_factory` has nothing to guard after it.
            _ => None,
        };
        Self {
            descriptor,
            library: ManuallyDrop::new(library),
            slot,
        }
    }
}

impl Drop for GuardedEntry {
    fn drop(&mut self) {
        // SAFETY: `clack-host` drops the provider after its last call into
        // the entry (`deinit`, after a successful `init`), so the slot's
        // trampolines are not called again.
        let init_threw = self
            .slot
            .is_some_and(|slot| unsafe { stev_clap_release_slot(slot) });
        if init_threw {
            // Not unloading code that has just thrown (`670` decision 7).
            return;
        }
        // SAFETY: dropped once, here, and not used after.
        unsafe { ManuallyDrop::drop(&mut self.library) };
    }
}

// SAFETY: the table is boxed, so its address never moves, and every pointer
// in it stays valid while the library it came from is held: the slot's
// trampolines until the slot is freed in `drop`, the plugin's own pointers
// while `library` is (and forever, when it is leaked).
unsafe impl EntryProvider for GuardedEntry {
    fn entry_pointer(&self) -> NonNull<EntryDescriptor> {
        NonNull::from(&*self.descriptor)
    }
}

/// The executable of the `.clap` at `bundle`, as `clack-host`'s own loader
/// resolves it: the file itself for a `.clap` that is a bare executable,
/// else the one its bundle's `Info.plist` names. Either way `init` is
/// handed `bundle`, as `clack-host` hands it.
fn executable(bundle: &Path) -> Option<PathBuf> {
    if bundle.is_file() {
        return Some(bundle.to_path_buf());
    }
    let url = CFURL::from_directory_path(bundle)?;
    CFBundle::new(None, Some(&url))?
        .executable_url()?
        .to_file_path()
}

/// Loads and initialises the `.clap` bundle at `bundle`, its entry and
/// plugin factory guarded. A throw from its `init` fails as `threw`.
pub(super) fn load_entry(bundle: &Path) -> Result<PluginEntry, ScanFailure> {
    let executable = executable(bundle)
        .ok_or_else(|| ScanFailure::would_not_load("its executable could not be found"))?;
    let path = CString::new(bundle.as_os_str().as_bytes())
        .map_err(|_| ScanFailure::would_not_load("its path holds a NUL byte"))?;
    // SAFETY: we trust the CLAP bundles installed on this machine to be
    // compliant entry points, as `clack-host`'s own `PluginEntry::load` does.
    let library = unsafe { LibraryEntry::load_from_path(&executable) }
        .map_err(|e| ScanFailure::would_not_load(e.to_string()))?;
    let entry = GuardedEntry::new(library, bundle);
    // SAFETY: as above; `entry` keeps its table valid while it lives.
    watch(|| unsafe { PluginEntry::load_from(entry, &path) })
        .map_err(ScanFailure::threw)?
        .map_err(|e| ScanFailure::would_not_load(e.to_string()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::core::paths::scratch_dir;

    unsafe extern "C" {
        /// Throws `std::runtime_error("init")`, shaped as `init`;
        /// `guard_test.cpp`.
        fn stev_test_clap_init_throws(path: *const c_char) -> bool;
        /// Returns true, shaped as `init`; `guard_test.cpp`.
        fn stev_test_clap_init_returns(path: *const c_char) -> bool;
        /// Throws `std::runtime_error("get_factory")`; `guard_test.cpp`.
        fn stev_test_clap_get_factory_throws(id: *const c_char) -> *const c_void;
        /// A fake plugin factory for the plugin factory id, whose every
        /// method throws, and a marker for any other id; `guard_test.cpp`.
        fn stev_test_clap_get_factory(id: *const c_char) -> *const c_void;
        /// The marker [`stev_test_clap_get_factory`] returns for other ids.
        fn stev_test_clap_other_factory() -> *const c_void;
    }

    /// `clap_plugin_factory`, as the shim's wrapped factory lays it out.
    #[repr(C)]
    struct Factory {
        get_plugin_count: unsafe extern "C" fn(*const Factory) -> u32,
        get_plugin_descriptor: unsafe extern "C" fn(*const Factory, u32) -> *const c_void,
        create_plugin:
            unsafe extern "C" fn(*const Factory, *const c_void, *const c_char) -> *const c_void,
    }

    /// Claims a slot for `init` and `get_factory`, runs `test` with its
    /// trampolines, and frees it, returning whether `init` threw.
    fn with_slot(
        init: InitFn,
        get_factory: GetFactoryFn,
        test: impl FnOnce(InitFn, GetFactoryFn),
    ) -> bool {
        let (slot, guarded_init, guarded_get_factory) = claim_slot(init, get_factory).unwrap();
        test(guarded_init, guarded_get_factory);
        // SAFETY: claimed above, its trampolines no longer called.
        unsafe { stev_clap_release_slot(slot) }
    }

    /// What `watch` gives for the test function `call` throwing
    /// `std::runtime_error(call)`.
    fn threw<T>(call: &str) -> Result<T, String> {
        Err(format!("{call} threw std::runtime_error: {call}"))
    }

    #[test]
    fn a_clap_that_is_a_bare_file_is_its_own_executable() {
        let root = scratch_dir("clap-bare-file");
        let flat = root.join("Flat.clap");
        fs::write(&flat, b"").unwrap();
        assert_eq!(executable(&flat), Some(flat.clone()));
        // A folder that is no bundle has none.
        let empty = root.join("Empty.clap");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(executable(&empty), None);
    }

    #[test]
    fn a_throw_from_init_comes_back_with_its_call_and_marks_the_slot() {
        let threw_at_init = with_slot(
            stev_test_clap_init_throws,
            stev_test_clap_get_factory,
            |init, _| {
                // SAFETY: the test `init` ignores its path.
                assert_eq!(watch(|| unsafe { init(c"/x".as_ptr()) }), threw("init"));
            },
        );
        assert!(threw_at_init);
    }

    #[test]
    fn an_init_that_returns_passes_its_result_through() {
        let threw_at_init = with_slot(
            stev_test_clap_init_returns,
            stev_test_clap_get_factory,
            |init, _| {
                // SAFETY: the test `init` ignores its path.
                assert_eq!(watch(|| unsafe { init(c"/x".as_ptr()) }), Ok(true));
            },
        );
        assert!(!threw_at_init);
    }

    #[test]
    fn a_throw_from_get_factory_is_caught() {
        with_slot(
            stev_test_clap_init_returns,
            stev_test_clap_get_factory_throws,
            |_, get_factory| {
                // SAFETY: the test `get_factory` ignores its id.
                let factory = watch(|| unsafe { get_factory(c"clap.plugin-factory".as_ptr()) });
                assert_eq!(factory, threw("get_factory"));
            },
        );
    }

    #[test]
    fn each_factory_method_is_caught_and_named() {
        with_slot(
            stev_test_clap_init_returns,
            stev_test_clap_get_factory,
            |_, get_factory| {
                // SAFETY: the shim's wrapped factory, laid out as `Factory`,
                // around the test factory, whose methods touch no argument.
                // Unwrapped, the first call's throw would abort the test.
                unsafe {
                    let factory = get_factory(c"clap.plugin-factory".as_ptr()).cast::<Factory>();
                    assert_eq!(
                        watch(|| ((*factory).get_plugin_count)(factory)),
                        threw("get_plugin_count")
                    );
                    assert_eq!(
                        watch(|| ((*factory).get_plugin_descriptor)(factory, 0)),
                        threw("get_plugin_descriptor")
                    );
                    assert_eq!(
                        watch(|| ((*factory).create_plugin)(
                            factory,
                            std::ptr::null(),
                            c"id".as_ptr()
                        )),
                        threw("create_plugin")
                    );
                }
            },
        );
    }

    #[test]
    fn another_factory_comes_back_unwrapped() {
        with_slot(
            stev_test_clap_init_returns,
            stev_test_clap_get_factory,
            |_, get_factory| {
                // SAFETY: the test `get_factory` returns a marker for this id.
                let factory = unsafe { get_factory(c"clap.preset-discovery-factory".as_ptr()) };
                // SAFETY: the marker is a static.
                assert_eq!(factory, unsafe { stev_test_clap_other_factory() });
            },
        );
    }

    #[test]
    fn only_the_first_throw_is_kept_and_reading_it_clears_it() {
        with_slot(
            stev_test_clap_init_throws,
            stev_test_clap_get_factory_throws,
            |init, get_factory| {
                // SAFETY: the test functions ignore their arguments.
                let first = watch(|| unsafe {
                    init(c"/x".as_ptr());
                    get_factory(c"clap.plugin-factory".as_ptr());
                });
                assert_eq!(first, threw("init"));
                assert_eq!(take_thrown(), None);
            },
        );
    }
}
