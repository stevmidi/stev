//! Loading one `.vst3` module and getting at its plugin factory.
//!
//! Every VST3 module exports `GetPluginFactory` (the class factory) and a pair
//! of lifecycle calls. The loading itself is [`Library`]: a bundle loaded
//! through `CFBundle`, with `bundleEntry` / `bundleExit`. Not a bare `dlopen`,
//! because `bundleEntry` is *handed the `CFBundleRef`*: that is how a plugin
//! locates its own resources (JUCE-based plugins in particular rely on it),
//! and a null there leaves them unable to find their UI assets.
//!
//! [`Vst3Module`] is the loaded module plus its factory, and there are two ways
//! to get one, with deliberately opposite lifetimes:
//!
//! - [`with_module`] loads, hands it to a closure, and **unloads** — the
//!   catalog scan, where that unload is what keeps process exit alive.
//! - [`cached_module`] loads and **keeps it forever** — instantiation, where the
//!   module is the code the instance runs and must outlive it.
//!
//! See `docs/180-vst3-host.md`.

use std::collections::HashMap;
use std::ffi::{CStr, c_void};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use objc2_core_foundation::{CFBundle, CFRetained, CFString, CFURL, CFURLPathStyle};
use vst3::ComPtr;
use vst3::Steinberg::IPluginFactory;

use crate::core::plugin_host::catalog::{ScanFailure, ScanFailureKind};

use super::guard;

/// `IPluginFactory* GetPluginFactory()` — the class factory every VST3 module
/// exports. The returned pointer is already owned by the caller (the plugin
/// does the `addRef`), so it is adopted directly into a [`ComPtr`].
/// `extern "system"` is the SDK's `PLUGIN_API`, the C convention on macOS.
pub(super) type GetFactoryFn = unsafe extern "system" fn() -> *mut IPluginFactory;

/// One loaded VST3 module: the OS handle keeping its code mapped, plus the
/// plugin factory every class is created through.
///
/// Cheap to clone — both halves are handles, which is how a cached module is
/// handed out of [`cached_module`].
#[derive(Clone)]
pub(super) struct Vst3Module {
    /// The loaded module, as the OS holds it.
    library: Library,
    /// The module's class factory.
    factory: ComPtr<IPluginFactory>,
}

impl Vst3Module {
    /// The module's plugin factory, for enumerating and instantiating classes.
    pub(super) fn factory(&self) -> &ComPtr<IPluginFactory> {
        &self.factory
    }

    /// Releases the factory, then runs the module's exit call and unmaps it,
    /// letting the module tear its statics down now rather than at process
    /// exit. Only sound when this is the only handle to the module and nothing
    /// was instantiated from it — which is why it is private to
    /// [`with_module`].
    fn unload(self) {
        let Vst3Module { library, factory } = self;
        drop(factory);
        library.unload();
    }
}

/// Process-wide cache of loaded VST3 modules, keyed by bundle path — the
/// **load** path's counterpart to [`with_module`], and the exact opposite
/// policy.
///
/// The asymmetry is the whole point. A scan reads metadata and is done, so it
/// unloads (see [`with_module`] for why that is load-bearing). An instantiated
/// plugin, by contrast, *is* code in that module: the module must stay mapped
/// for at least as long as the instance lives, and its exit call must never
/// run underneath it. Since there is no point in the app's life at which we
/// can prove no instance from a bundle is still alive — the same reasoning that
/// leaves still-loaded voices to leak at app exit, see `HostShutdown` — a
/// module that has been loaded for instantiation is simply never unloaded.
///
/// This mirrors `clap::discovery`'s `ENTRY_CACHE`, and shares its other
/// benefit: several plugin instances from one bundle share one module, and the
/// second instrument loaded from a bundle skips straight to `createInstance`.
static MODULE_CACHE: LazyLock<Mutex<HashMap<PathBuf, Vst3Module>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

// SAFETY: `ComPtr<IPluginFactory>` is `Send` because the `vst3` bindings
// assert `IPluginFactory: Send + Sync` (a VST3 factory carries no thread
// affinity — it is a plain COM object with atomic refcounts), and `Library` is
// a process-wide OS handle to mapped code (a refcounted `CFBundle`, or an
// `HMODULE`) that any thread may hold. The declaration is needed because the
// struct is stored in a process-wide `static`; access to that static is
// serialised by its `Mutex` regardless.
unsafe impl Send for Vst3Module {}

/// Returns the cached module for `bundle_path`, loading and caching it on first
/// request. Used by the **load** path only — see [`MODULE_CACHE`].
///
/// Called on the eframe main thread, which matters: some plugins' module entry
/// requires it (see [`with_module`]).
pub(super) fn cached_module(bundle_path: &Path) -> Result<Vst3Module, String> {
    let mut cache = MODULE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(module) = cache.get(bundle_path) {
        return Ok(module.clone());
    }
    let module = load_module(bundle_path).map_err(|failure| failure.detail)?;
    cache.insert(bundle_path.to_path_buf(), module.clone());
    Ok(module)
}

/// Loads `bundle_path`'s module, runs `f` against it, and unloads it again.
///
/// **The unload is not a tidiness measure — it is what keeps app exit alive.**
/// A catalog scan touches every installed bundle, and a module's entry is not a
/// cheap metadata read: a big plugin spins up its real runtime there. Kontakt,
/// Komplete Kontrol, Massive X and Reaktor were each observed starting worker
/// thread pools (`boost::asio`, `spdlog`) during a scan. Leave ~60 of those
/// loaded and `exit()` eventually runs all their static destructors underneath
/// their own still-running threads, in an order nobody has ever tested — which
/// aborts in `__cxa_finalize_ranges` with a C++ exception escaping a
/// destructor. Running the module's exit call as soon as the metadata is read
/// lets each module tear itself down while its runtime is still healthy.
///
/// This is sound only because the scan instantiates nothing: the module is the
/// caller's alone and no plugin object outlives `f`. Instantiating a plugin
/// needs a module that stays loaded for as long as the instance lives — a
/// different lifetime, which gets its own entry point.
pub(super) fn with_module<T>(
    bundle_path: &Path,
    f: impl FnOnce(&Vst3Module) -> T,
) -> Result<T, ScanFailure> {
    let module = load_module(bundle_path)?;
    let out = f(&module);
    module.unload();
    Ok(out)
}

/// Loads one `.vst3` module: map its code, run its entry call, and adopt the
/// factory `GetPluginFactory` returns. A throw from either call is
/// [`ScanFailureKind::Threw`], any other failure
/// [`WouldNotLoad`](ScanFailureKind::WouldNotLoad), so the scan can say which.
fn load_module(bundle_path: &Path) -> Result<Vst3Module, ScanFailure> {
    let library = Library::load(bundle_path)?;
    let path = bundle_path.display();
    let Some(get_factory) = library.symbol(c"GetPluginFactory") else {
        library.unload();
        return Err(would_not_load(format!(
            "vst3: {path} exports no GetPluginFactory"
        )));
    };
    // SAFETY: the symbol was just resolved out of this loaded module, and the
    // signature is the one the VST3 module ABI fixes for it. The module's entry
    // call has already run (`Library::load`), as the spec requires before the
    // factory is fetched. What it returns is already `addRef`'d, which is what
    // `from_raw` adopts.
    let factory = unsafe {
        let get_factory: GetFactoryFn = std::mem::transmute(get_factory);
        guard::get_factory(get_factory).map(|raw| ComPtr::from_raw(raw))
    };
    match factory {
        Ok(Some(factory)) => Ok(Vst3Module { library, factory }),
        Ok(None) => {
            library.unload();
            Err(would_not_load(format!(
                "vst3: {path} returned a null plugin factory"
            )))
        }
        // Left mapped without its `bundleExit`, as for an entry that threw:
        // a module that just threw may throw again there, unguarded.
        Err(thrown) => Err(threw(format!("vst3: {path}: {thrown}"))),
    }
}

/// A load that failed without a throw.
fn would_not_load(detail: String) -> ScanFailure {
    ScanFailure::new(ScanFailureKind::WouldNotLoad, detail)
}

/// A load the plugin threw out of.
fn threw(detail: String) -> ScanFailure {
    ScanFailure::new(ScanFailureKind::Threw, detail)
}

/// The file holding a `.vst3`'s code, which the scan cache keys on: its
/// changes mean the plugin changed. That is the bundle's executable,
/// `Contents/MacOS/Name`, named after the bundle as it nearly always is, else
/// the one file in `Contents/MacOS`; `None` for none or several. Reading
/// `CFBundleExecutable` from `Info.plist` would be exact, but it means parsing
/// a plist for what the name already says.
pub(super) fn module_file(bundle: &Path) -> Option<PathBuf> {
    let dir = bundle.join("Contents").join("MacOS");
    let named = dir.join(bundle.file_stem()?);
    if named.is_file() {
        return Some(named);
    }
    let mut files = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file());
    match (files.next(), files.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

/// `bool bundleEntry(CFBundleRef)` — the macOS module entry point every `.vst3`
/// bundle exports. Called once per bundle, before the factory is fetched.
pub(super) type BundleEntryFn = unsafe extern "C" fn(*mut c_void) -> bool;

/// `bool bundleExit()` — the matching teardown for [`BundleEntryFn`]. The
/// module refcounts the pair, so calling it once per `bundleEntry` is correct.
type BundleExitFn = unsafe extern "C" fn() -> bool;

/// A loaded bundle. The `CFBundle` keeps the executable mapped, and its
/// `CFBundleRef` is what `bundleEntry` was handed so the plugin can find its
/// own resources.
#[derive(Clone)]
struct Library(CFRetained<CFBundle>);

impl Library {
    /// Maps `bundle_path`'s executable and runs `bundleEntry` on it.
    fn load(bundle_path: &Path) -> Result<Self, ScanFailure> {
        let path = bundle_path.to_str().ok_or_else(|| {
            would_not_load(format!(
                "vst3: bundle path is not valid UTF-8: {}",
                bundle_path.display()
            ))
        })?;
        let url = CFURL::with_file_system_path(
            None,
            Some(&CFString::from_str(path)),
            CFURLPathStyle::CFURLPOSIXPathStyle,
            true,
        )
        .ok_or_else(|| would_not_load(format!("vst3: could not build a URL for {path}")))?;

        let bundle = CFBundle::new(None, Some(&url))
            .ok_or_else(|| would_not_load(format!("vst3: {path} is not a loadable bundle")))?;

        // SAFETY: `bundle` is a live `CFBundle` we just created; loading its
        // executable is exactly what this call is for. We trust the `.vst3`
        // bundles installed on this machine to be well-formed VST3 modules —
        // the same trust `clap::discovery` extends to installed `.clap`
        // bundles.
        if !unsafe { bundle.load_executable() } {
            return Err(would_not_load(format!(
                "vst3: failed to load the executable in {path}"
            )));
        }
        let library = Library(bundle);
        let entry = library
            .symbol(c"bundleEntry")
            .ok_or_else(|| would_not_load(format!("vst3: {path} exports no bundleEntry")))?;
        // SAFETY: resolved out of this bundle's loaded executable, with the
        // signature the VST3 module ABI fixes for it. It takes the
        // `CFBundleRef` it will keep for resource lookup, so it is handed this
        // bundle and not null. The matching `bundleExit` runs in `unload`; a
        // module kept for instantiation deliberately never gets it, and nor
        // does one whose entry failed or threw.
        let entered = unsafe {
            let entry: BundleEntryFn = std::mem::transmute(entry);
            guard::bundle_entry(entry, CFRetained::as_ptr(&library.0).as_ptr().cast())
        };
        match entered {
            Ok(true) => Ok(library),
            Ok(false) => Err(would_not_load(format!(
                "vst3: bundleEntry failed for {path}"
            ))),
            Err(thrown) => Err(threw(format!("vst3: {path}: {thrown}"))),
        }
    }

    /// Resolves one exported symbol, or `None` if the bundle doesn't export
    /// it.
    fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        let name = CFString::from_str(name.to_str().ok()?);
        let ptr = self.0.function_pointer_for_name(Some(&name));
        (!ptr.is_null()).then_some(ptr)
    }

    /// Runs `bundleExit` and unmaps the executable. A bundle that exports no
    /// `bundleExit` is simply left loaded.
    fn unload(self) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::paths::scratch_dir;

    #[test]
    fn a_macos_bundle_resolves_to_its_executable() {
        let root = scratch_dir("vst3-macos-exe");
        let bundle = root.join("Repro-5.vst3");
        let dir = bundle.join("Contents").join("MacOS");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Repro-5"), b"").unwrap();
        assert_eq!(module_file(&bundle), Some(dir.join("Repro-5")));
        // Renamed, its one executable is still found.
        let renamed = root.join("Renamed.vst3");
        fs::rename(&bundle, &renamed).unwrap();
        let dir = renamed.join("Contents").join("MacOS");
        assert_eq!(module_file(&renamed), Some(dir.join("Repro-5")));
        fs::remove_dir_all(&root).unwrap();
    }
}
