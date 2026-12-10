//! Loading a `.vst3` bundle on macOS: `CFBundle`, `bundleEntry` /
//! `bundleExit`. See the parent module for why it is `CFBundle` and not a bare
//! `dlopen`.

use std::ffi::{CStr, c_void};
use std::path::Path;

use objc2_core_foundation::{CFBundle, CFRetained, CFString, CFURL, CFURLPathStyle};

/// `bool bundleEntry(CFBundleRef)` — the macOS module entry point every `.vst3`
/// bundle exports. Called once per bundle, before the factory is fetched.
type BundleEntryFn = unsafe extern "C" fn(*mut c_void) -> bool;

/// `bool bundleExit()` — the matching teardown for [`BundleEntryFn`]. The
/// module refcounts the pair, so calling it once per `bundleEntry` is correct.
type BundleExitFn = unsafe extern "C" fn() -> bool;

/// A loaded bundle. The `CFBundle` keeps the executable mapped, and its
/// `CFBundleRef` is what `bundleEntry` was handed so the plugin can find its
/// own resources.
#[derive(Clone)]
pub(super) struct Library(CFRetained<CFBundle>);

impl Library {
    /// Maps `bundle_path`'s executable and runs `bundleEntry` on it.
    pub(super) fn load(bundle_path: &Path) -> Result<Self, String> {
        let path = bundle_path.to_str().ok_or_else(|| {
            format!(
                "vst3: bundle path is not valid UTF-8: {}",
                bundle_path.display()
            )
        })?;
        let url = CFURL::with_file_system_path(
            None,
            Some(&CFString::from_str(path)),
            CFURLPathStyle::CFURLPOSIXPathStyle,
            true,
        )
        .ok_or_else(|| format!("vst3: could not build a URL for {path}"))?;

        let bundle = CFBundle::new(None, Some(&url))
            .ok_or_else(|| format!("vst3: {path} is not a loadable bundle"))?;

        // SAFETY: `bundle` is a live `CFBundle` we just created; loading its
        // executable is exactly what this call is for. We trust the `.vst3`
        // bundles installed on this machine to be well-formed VST3 modules —
        // the same trust `clap::discovery` extends to installed `.clap`
        // bundles.
        if !unsafe { bundle.load_executable() } {
            return Err(format!("vst3: failed to load the executable in {path}"));
        }
        let library = Library(bundle);
        let entry = library
            .symbol(c"bundleEntry")
            .ok_or_else(|| format!("vst3: {path} exports no bundleEntry"))?;
        // SAFETY: resolved out of this bundle's loaded executable, with the
        // signature the VST3 module ABI fixes for it. It takes the
        // `CFBundleRef` it will keep for resource lookup, so it is handed this
        // bundle and not null. The matching `bundleExit` runs in `unload`; a
        // module kept for instantiation deliberately never gets it.
        let entered = unsafe {
            let entry: BundleEntryFn = std::mem::transmute(entry);
            entry(CFRetained::as_ptr(&library.0).as_ptr().cast())
        };
        if !entered {
            return Err(format!("vst3: bundleEntry failed for {path}"));
        }
        Ok(library)
    }

    /// Resolves one exported symbol, or `None` if the bundle doesn't export
    /// it.
    pub(super) fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        let name = CFString::from_str(name.to_str().ok()?);
        let ptr = self.0.function_pointer_for_name(Some(&name));
        (!ptr.is_null()).then_some(ptr)
    }

    /// Runs `bundleExit` and unmaps the executable. A bundle that exports no
    /// `bundleExit` is simply left loaded.
    pub(super) fn unload(self) {
        // SAFETY: `bundleExit` pairs with the `bundleEntry` `load` ran on this
        // same bundle, and the caller has released everything it took from it.
        unsafe {
            if let Some(exit) = self.symbol(c"bundleExit") {
                let exit: BundleExitFn = std::mem::transmute(exit);
                exit();
            }
            self.0.unload_executable();
        }
    }
}
