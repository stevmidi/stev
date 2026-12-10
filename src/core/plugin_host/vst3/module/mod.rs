//! Loading one `.vst3` module and getting at its plugin factory.
//!
//! Every VST3 module exports `GetPluginFactory` (the class factory) and a pair
//! of lifecycle calls that differ by OS, so the loading itself is per-OS:
//!
//! - `macos`: a bundle loaded through `CFBundle`, with `bundleEntry` /
//!   `bundleExit`. Not a bare `dlopen`, because `bundleEntry` is *handed the
//!   `CFBundleRef`*: that is how a plugin locates its own resources (JUCE-based
//!   plugins in particular rely on it), and a null there leaves them unable to
//!   find their UI assets.
//! - `windows`: a DLL loaded with `LoadLibraryExW`, with the optional
//!   `InitDll` / `ExitDll`, from either `.vst3` layout ([`windows_dll`]).
//!
//! [`Vst3Module`] is the loaded module plus its factory, and there are two ways
//! to get one, with deliberately opposite lifetimes:
//!
//! - [`with_module`] loads, hands it to a closure, and **unloads** — the
//!   catalog scan, where that unload is what keeps process exit alive.
//! - [`cached_module`] loads and **keeps it forever** — instantiation, where the
//!   module is the code the instance runs and must outlive it.
//!
//! See `docs/180-vst3-host.md` and `docs/630-windows-vst3-host.md` decisions
//! 8–9.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use vst3::ComPtr;
use vst3::Steinberg::IPluginFactory;

#[cfg(target_os = "macos")]
use macos::Library;
#[cfg(target_os = "windows")]
use windows::Library;

/// `IPluginFactory* GetPluginFactory()` — the class factory every VST3 module
/// exports. The returned pointer is already owned by the caller (the plugin
/// does the `addRef`), so it is adopted directly into a [`ComPtr`].
/// `extern "system"` is the SDK's `PLUGIN_API`: `__stdcall` on Windows, which
/// on x86-64 is the C convention, and the C convention everywhere else.
type GetFactoryFn = unsafe extern "system" fn() -> *mut IPluginFactory;

/// The architecture folder of a Windows `.vst3` bundle, under `Contents`.
/// x86-64 only (`630` decision 1).
const WINDOWS_ARCH_DIR: &str = "x86_64-win";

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
    let module = load_module(bundle_path)?;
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
) -> Result<T, String> {
    let module = load_module(bundle_path)?;
    let out = f(&module);
    module.unload();
    Ok(out)
}

/// Loads one `.vst3` module: map its code, run its entry call, and adopt the
/// factory `GetPluginFactory` returns.
fn load_module(bundle_path: &Path) -> Result<Vst3Module, String> {
    let library = Library::load(bundle_path)?;
    let path = bundle_path.display();
    let Some(get_factory) = library.symbol(c"GetPluginFactory") else {
        library.unload();
        return Err(format!("vst3: {path} exports no GetPluginFactory"));
    };
    // SAFETY: the symbol was just resolved out of this loaded module, and the
    // signature is the one the VST3 module ABI fixes for it. The module's entry
    // call has already run (`Library::load`), as the spec requires before the
    // factory is fetched.
    let factory = unsafe {
        let get_factory: GetFactoryFn = std::mem::transmute(get_factory);
        ComPtr::from_raw(get_factory())
    };
    match factory {
        Some(factory) => Ok(Vst3Module { library, factory }),
        None => {
            library.unload();
            Err(format!("vst3: {path} returned a null plugin factory"))
        }
    }
}

/// The file holding a `.vst3`'s code on this OS: the one whose changes mean
/// the plugin changed, which is what the scan cache keys on (`630`
/// decision 12). `None` if the bundle has none to be found.
pub(super) fn module_file(bundle: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return macos_executable(bundle);
    #[cfg(target_os = "windows")]
    return windows_dll(bundle);
}

/// The executable of a macOS `.vst3` bundle: `Contents/MacOS/Name`, named
/// after the bundle as it nearly always is, else the one file in
/// `Contents/MacOS`. Reading `CFBundleExecutable` from `Info.plist` would be
/// exact, but it means parsing a plist for what the name already says.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn macos_executable(bundle: &Path) -> Option<PathBuf> {
    let dir = bundle.join("Contents").join("MacOS");
    let named = dir.join(bundle.file_stem()?);
    if named.is_file() {
        return Some(named);
    }
    only_file(&dir, |_| true)
}

/// The one file in `dir` that `keep` accepts, or `None` for none or several.
fn only_file(dir: &Path, keep: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut files = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && keep(path));
    match (files.next(), files.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

/// The DLL inside a Windows `.vst3`, which comes in two layouts
/// (`630` decision 8): a bundle folder (SDK 3.6.10 and later) whose DLL is
/// `Contents\x86_64-win\Name.vst3`, or the older single DLL file named
/// `Name.vst3`, which is the DLL itself.
///
/// A bundle folder whose DLL isn't named after it (a renamed folder) falls
/// back to the one `.vst3` file in its architecture folder. A folder with
/// no `x86_64-win` DLL at all (an ARM64-only bundle, say) has none.
///
/// Pure path logic over the file system, so it is tested on every OS.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(super) fn windows_dll(bundle: &Path) -> Option<PathBuf> {
    if !bundle.is_dir() {
        return bundle.is_file().then(|| bundle.to_path_buf());
    }
    let arch = bundle.join("Contents").join(WINDOWS_ARCH_DIR);
    let named = arch.join(bundle.file_name()?);
    if named.is_file() {
        return Some(named);
    }
    only_file(&arch, |path| path.extension().is_some_and(|e| e == "vst3"))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A fresh, empty folder under the temp dir for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("stev-vst3-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_bundle_folder_resolves_to_its_x86_64_dll() {
        let root = scratch("bundle-layout");
        let bundle = root.join("Spire.vst3");
        let arch = bundle.join("Contents").join(WINDOWS_ARCH_DIR);
        fs::create_dir_all(&arch).unwrap();
        fs::write(arch.join("Spire.vst3"), b"").unwrap();
        assert_eq!(windows_dll(&bundle), Some(arch.join("Spire.vst3")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_single_file_vst3_is_the_dll_itself() {
        let root = scratch("single-file");
        let dll = root.join("Old.vst3");
        fs::write(&dll, b"").unwrap();
        assert_eq!(windows_dll(&dll), Some(dll.clone()));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_renamed_bundle_folder_falls_back_to_its_one_dll() {
        let root = scratch("renamed");
        let bundle = root.join("Renamed.vst3");
        let arch = bundle.join("Contents").join(WINDOWS_ARCH_DIR);
        fs::create_dir_all(&arch).unwrap();
        fs::write(arch.join("Original.vst3"), b"").unwrap();
        assert_eq!(windows_dll(&bundle), Some(arch.join("Original.vst3")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_macos_bundle_resolves_to_its_executable() {
        let root = scratch("macos-exe");
        let bundle = root.join("Repro-5.vst3");
        let dir = bundle.join("Contents").join("MacOS");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Repro-5"), b"").unwrap();
        assert_eq!(macos_executable(&bundle), Some(dir.join("Repro-5")));
        // Renamed, its one executable is still found.
        let renamed = root.join("Renamed.vst3");
        fs::rename(&bundle, &renamed).unwrap();
        let dir = renamed.join("Contents").join("MacOS");
        assert_eq!(macos_executable(&renamed), Some(dir.join("Repro-5")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_bundle_folder_without_an_x86_64_dll_has_none() {
        let root = scratch("no-arch");
        let bundle = root.join("ArmOnly.vst3");
        fs::create_dir_all(bundle.join("Contents").join("arm64-win")).unwrap();
        assert_eq!(windows_dll(&bundle), None);
        // Nor does a path that doesn't exist.
        assert_eq!(windows_dll(&root.join("Missing.vst3")), None);
        fs::remove_dir_all(&root).unwrap();
    }
}
