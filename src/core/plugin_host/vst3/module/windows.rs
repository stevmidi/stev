//! Loading a `.vst3` module on Windows: `LoadLibraryExW` on the DLL, the
//! optional `InitDll` / `ExitDll`, `FreeLibrary` (`630` decisions 8–10).

use std::ffi::{CStr, c_void};
use std::iter::once;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::Once;

use log::warn;
use windows_sys::Win32::Foundation::{FreeLibrary, GetLastError, HMODULE};
use windows_sys::Win32::System::Com::{
    APTTYPE, APTTYPE_MAINSTA, APTTYPE_STA, APTTYPEQUALIFIER, CoGetApartmentType,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};

use super::windows_dll;

/// `bool InitDll()` — the optional Windows module entry, the counterpart of
/// macOS's `bundleEntry`, taking no argument.
type InitDllFn = unsafe extern "system" fn() -> bool;

/// `bool ExitDll()` — the optional matching teardown for [`InitDllFn`].
type ExitDllFn = unsafe extern "system" fn() -> bool;

/// A loaded module DLL. Copyable as the handle it is: the module stays mapped
/// until [`Library::unload`] frees it, which only the scan does.
#[derive(Clone, Copy)]
pub(super) struct Library(HMODULE);

impl Library {
    /// Loads `bundle_path`'s DLL, from either `.vst3` layout, and runs its
    /// `InitDll` if it has one.
    pub(super) fn load(bundle_path: &Path) -> Result<Self, String> {
        check_apartment_once();
        let path = bundle_path.display();
        let dll = windows_dll(bundle_path)
            .ok_or_else(|| format!("vst3: {path} holds no x86_64-win module"))?;
        let wide: Vec<u16> = dll.as_os_str().encode_wide().chain(once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the
        // call. The altered search path makes the loader look for the
        // plugin's own dependencies beside its DLL first, which is where
        // plugins keep them. We trust the modules installed in the VST3
        // folders, as `clap::discovery` trusts installed `.clap` bundles.
        let handle =
            unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if handle.is_null() {
            // SAFETY: reads this thread's last error, set by the failed load.
            let error = unsafe { GetLastError() };
            return Err(format!(
                "vst3: could not load {} (error {error})",
                dll.display()
            ));
        }
        let library = Library(handle);
        if let Some(init) = library.symbol(c"InitDll") {
            // SAFETY: resolved out of this loaded DLL, with the signature the
            // VST3 module ABI fixes for it.
            let entered = unsafe {
                let init: InitDllFn = std::mem::transmute(init);
                init()
            };
            if !entered {
                // SAFETY: the handle came from `LoadLibraryExW` above, and
                // nothing was taken from the module.
                unsafe { FreeLibrary(handle) };
                return Err(format!("vst3: InitDll failed for {path}"));
            }
        }
        Ok(library)
    }

    /// Resolves one exported symbol, or `None` if the DLL doesn't export it.
    pub(super) fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: `self.0` is a loaded module and `name` is NUL-terminated.
        unsafe { GetProcAddress(self.0, name.as_ptr().cast()) }.map(|f| f as *mut c_void)
    }

    /// Runs `ExitDll` if the DLL has one, then frees it.
    pub(super) fn unload(self) {
        // SAFETY: `ExitDll` pairs with the `InitDll` `load` ran, and the caller
        // has released everything it took from the module; the handle came
        // from `LoadLibraryExW`.
        unsafe {
            if let Some(exit) = self.symbol(c"ExitDll") {
                let exit: ExitDllFn = std::mem::transmute(exit);
                exit();
            }
            FreeLibrary(self.0);
        }
    }
}

/// Logs once if the thread loading plugins is not a single-threaded COM
/// apartment. Plugins assume the host made it one, and some use OLE for drag
/// and drop in their editors (`630` decision 10). In the app winit has already
/// called `OleInitialize` on the main thread, and the scan child calls it
/// itself, so this should never fire.
fn check_apartment_once() {
    static CHECKED: Once = Once::new();
    CHECKED.call_once(|| {
        let mut kind: APTTYPE = 0;
        let mut qualifier: APTTYPEQUALIFIER = 0;
        // SAFETY: both out-pointers are valid for the call.
        let hr = unsafe { CoGetApartmentType(&mut kind, &mut qualifier) };
        if hr != 0 || !matches!(kind, APTTYPE_STA | APTTYPE_MAINSTA) {
            warn!("vst3: plugins load outside a COM STA (hr {hr:#x}, apartment {kind})");
        }
    });
}
