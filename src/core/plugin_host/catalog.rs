//! The installed-plugin catalog the Track modal offers, across every hosted
//! plugin format.
//!
//! [`scan_catalog`] merges each format's own scan into one [`PluginCatalog`]
//! sorted by display name: the plugins, and the bundles whose scan failed.
//! The bundle formats' scans are the same shape — walk the standard install
//! roots for bundles with the format's extension, then ask each bundle what
//! plugins it exposes — so the bundle walk lives here, and each of them calls
//! [`installed_bundles`]. AU has no bundles to walk: macOS keeps the list
//! (`680-audio-units.md` decision 2).
//!
//! Scanning loads each bundle's dylib just to read its metadata, so it is not
//! free: the caller runs it on the `"plugin-catalog-scan"` thread
//! ([`start_plugin_catalog_scan`](super::start_plugin_catalog_scan)).

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{au, clap, vst3};
use crate::core::project::file_stem;

/// A plugin format Stev can host. A track's instrument is one of these.
///
/// Declared in the order the browser lists a plugin installed in several
/// formats (the catalog sorts by name, then format): CLAP, AU, VST3, the
/// order Stev hosts them best in (`680-audio-units.md` § AU beside CLAP and
/// VST3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) enum PluginFormat {
    /// CLAP — hosted through `clack-host`. See `130-plugin-host.md`.
    #[default]
    Clap,
    /// Audio Units — hosted through the `AudioUnit` C API. See
    /// `680-audio-units.md`.
    Au,
    /// VST3 — hosted through the raw `vst3` bindings. See `180-vst3-host.md`.
    Vst3,
}

impl PluginFormat {
    /// Short name for the UI and for log lines.
    pub(crate) fn label(self) -> &'static str {
        match self {
            PluginFormat::Clap => "CLAP",
            PluginFormat::Au => "AU",
            PluginFormat::Vst3 => "VST3",
        }
    }
}

/// The formats whose plugins are bundles Stev finds itself, with each one's
/// bundle extension (without the dot). AU is not one: macOS lists them
/// (`680-audio-units.md` decision 2).
pub(crate) const BUNDLE_FORMATS: [BundleFormat; 2] = [CLAP_BUNDLES, VST3_BUNDLES];

/// A format Stev finds the bundles of, with their extension.
pub(crate) type BundleFormat = (PluginFormat, &'static str);

/// CLAP's bundles, `.clap`.
pub(crate) const CLAP_BUNDLES: BundleFormat = (PluginFormat::Clap, "clap");

/// VST3's bundles, `.vst3`.
pub(crate) const VST3_BUNDLES: BundleFormat = (PluginFormat::Vst3, "vst3");

/// One selectable plugin: a bundle plus the plugin id within it (a bundle can
/// expose several — e.g. u-he `Repro-1.clap` exposes `Repro-1` and `Repro-5`).
/// An AU has no bundle path: its id, `aumu/<subtype>/<manufacturer>`, is the
/// whole of it (`680-audio-units.md` decision 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PluginCatalogEntry {
    /// Which format's host loads this plugin.
    pub(crate) format: PluginFormat,
    /// Path to the plugin bundle; empty for an AU.
    pub(crate) bundle_path: PathBuf,
    /// Plugin id within the bundle.
    pub(crate) plugin_id: String,
    /// Display name.
    pub(crate) name: String,
    /// Who made it, as the plugin says, trimmed; empty when it names no one. The
    /// browser groups the Plugins category by it
    /// (`archive/690-plugin-vendor-folders.md`).
    pub(crate) vendor: String,
}

impl PluginCatalogEntry {
    /// Whether this is the plugin `plugin_id` in the bundle at `bundle_path`
    /// — a plugin's identity, whatever its display name.
    pub(crate) fn is(&self, bundle_path: &Path, plugin_id: &str) -> bool {
        self.bundle_path == bundle_path && self.plugin_id == plugin_id
    }
}

/// A plugin bundle whose scan failed, as the browser lists it
/// (`docs/archive/660-plugin-rescan.md` decision 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FailedPlugin {
    /// Which format's scan failed on it.
    pub(crate) format: PluginFormat,
    /// Path to the plugin bundle.
    pub(crate) bundle_path: PathBuf,
    /// Why its scan failed.
    pub(crate) failure: ScanFailure,
}

impl FailedPlugin {
    /// The `format` bundle at `bundle_path`, whose scan failed with `failure`.
    pub(crate) fn new(format: PluginFormat, bundle_path: &Path, failure: ScanFailure) -> Self {
        Self {
            format,
            bundle_path: bundle_path.to_path_buf(),
            failure,
        }
    }

    /// The name it is listed by: the bundle's file stem, since a bundle that
    /// would not load has no class names to show.
    pub(crate) fn name(&self) -> String {
        file_stem(&self.bundle_path)
    }
}

/// What a catalog scan found: the plugins to offer, and the bundles whose
/// scan failed. Each list is sorted by name, ignoring case, then format.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PluginCatalog {
    /// The plugins a track can load.
    pub(crate) entries: Vec<PluginCatalogEntry>,
    /// The bundles whose scan failed, with why.
    pub(crate) failures: Vec<FailedPlugin>,
}

impl PluginCatalog {
    /// Adds `other`'s plugins and failures, keeping both lists sorted.
    fn merge(&mut self, other: PluginCatalog) {
        self.entries.extend(other.entries);
        self.entries
            .sort_by_cached_key(|e| (e.name.to_lowercase(), e.format));
        self.failures.extend(other.failures);
        self.failures
            .sort_by_cached_key(|f| (f.name().to_lowercase(), f.format));
    }
}

/// Which catalog scan is running: the one at launch, or a Rescan from the
/// browser (`docs/archive/660-plugin-rescan.md` decisions 9 and 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CatalogScan {
    /// The launch scan: the catalog is sent after each format, so the fast
    /// CLAP list shows first.
    Launch,
    /// A rescan: the cached VST3 failures are cleared so they are tried
    /// again, and the catalog is sent once, at the end, so the browser keeps
    /// its old list until then.
    Rescan,
}

/// Why a plugin bundle's scan failed: a word for how it failed, chosen by
/// Stev from how the scan ended (never parsed out of the message), and the
/// full message for the log. Shared by every format; a VST3 failure is also
/// cached with its bundle (`vst3::cache`). See `docs/archive/660-plugin-rescan.md`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScanFailure {
    /// How the scan failed.
    pub(crate) kind: ScanFailureKind,
    /// What happened, in full: the signal, the timeout, what the plugin
    /// threw, or the load error.
    pub(crate) detail: String,
}

impl ScanFailure {
    /// A failure of `kind`, described by `detail`.
    pub(crate) fn new(kind: ScanFailureKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    /// A bundle that would not load, for want of something other than a
    /// throw.
    pub(crate) fn would_not_load(detail: impl Into<String>) -> Self {
        Self::new(ScanFailureKind::WouldNotLoad, detail)
    }

    /// A bundle that threw while it loaded.
    pub(crate) fn threw(detail: impl Into<String>) -> Self {
        Self::new(ScanFailureKind::Threw, detail)
    }
}

impl fmt::Display for ScanFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.label(), self.detail)
    }
}

/// How a plugin bundle's scan failed. Cached with VST3 bundles, so adding a
/// kind bumps `vst3::cache`'s `CACHE_VERSION`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ScanFailureKind {
    /// The scan child died of a signal: the plugin crashed it.
    Crashed,
    /// The scan child outlived its timeout and was killed.
    Hung,
    /// The plugin threw a C++ exception while it loaded.
    Threw,
    /// Anything else that stopped the bundle loading: no code, a missing
    /// export, an entry call or factory that refused.
    WouldNotLoad,
}

impl ScanFailureKind {
    /// The word for it, in the log and the browser.
    pub(crate) fn label(self) -> &'static str {
        match self {
            ScanFailureKind::Crashed => "crashed",
            ScanFailureKind::Hung => "hung",
            ScanFailureKind::Threw => "threw",
            ScanFailureKind::WouldNotLoad => "would not load",
        }
    }
}

/// The standard install roots for `format`: system-wide plus per-user.
fn install_roots(format: PluginFormat) -> Vec<PathBuf> {
    install_roots_under(format.label(), std::env::var_os("HOME"))
}

/// The roots for a format's `subdir` under `Audio/Plug-Ins`, the format's
/// [`label`](PluginFormat::label) (`CLAP`, `VST3`): `/Library/…` and, given
/// the user's `home`, `~/Library/…`.
fn install_roots_under(subdir: &str, home: Option<OsString>) -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/Library/Audio/Plug-Ins").join(subdir)];
    if let Some(home) = home {
        roots.push(
            PathBuf::from(home)
                .join("Library/Audio/Plug-Ins")
                .join(subdir),
        );
    }
    roots
}

/// Recursively collects bundle paths with `extension` under `dir` (bundles are
/// leaves — we don't descend into them). Depth-capped to keep it cheap; vendors
/// nest bundles one level deep (`CLAP/u-he/Repro-1.clap`).
fn collect_bundles(dir: &Path, extension: &str, depth: u8, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == extension) {
            out.push(path);
        } else if path.is_dir() {
            collect_bundles(&path, extension, depth - 1, out);
        }
    }
}

/// Every bundle of one of [`BUNDLE_FORMATS`] installed on this machine,
/// deduplicated and sorted.
pub(crate) fn installed_bundles((format, extension): BundleFormat) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for root in install_roots(format) {
        collect_bundles(&root, extension, BUNDLE_SCAN_DEPTH, &mut found);
    }
    found.sort();
    found.dedup();
    found
}

/// How deep under an install root a bundle may be nested before the scan gives
/// up. Vendors nest one level (`CLAP/u-he/Repro-1.clap`); four is generous.
const BUNDLE_SCAN_DEPTH: u8 = 4;

/// Scans every hosted format, calling `deliver` with the catalog so far after
/// each format completes at launch, or once at the end for a rescan.
///
/// The launch scan reports per format because the formats are nowhere near
/// equally expensive: a CLAP scan is close to instant, while scanning ~60
/// installed VST3 bundles cold takes the better part of a minute (see
/// [`super::vst3::scan_catalog`]). Waiting for the slow one would leave the
/// browser empty of *every* plugin for that whole time. A rescan has a list
/// to show already, so it keeps that one until it is done rather than drop
/// the VST3 plugins while VST3 is scanned. Each call hands over the full
/// catalog so far, already sorted, so the caller just replaces what it holds.
///
/// Sorting by name across formats — rather than grouping by format — is
/// deliberate: the user is looking for a plugin by its name, and several are
/// installed in both formats, so the two land adjacent and the format tag in
/// the browser is what tells them apart.
pub(crate) fn scan_catalog(scan: CatalogScan, deliver: impl FnMut(PluginCatalog)) {
    if scan == CatalogScan::Rescan {
        // Only VST3 remembers failures across scans; CLAP scans every bundle
        // each time.
        vst3::forget_scan_failures();
    }
    // Cheapest formats first, so something reaches the browser quickly: the
    // AU list is macOS's, read without loading a plugin.
    merge_scans(
        scan,
        [clap::scan_catalog, au::scan_catalog, vst3::scan_catalog],
        deliver,
    );
}

/// Runs each of `scans` in turn, delivering the merged, sorted catalog after
/// each one at launch, or once after the last for a rescan. Each scan only
/// *starts* after the previous one's delivery — which is the point: the
/// formats are handed over as functions rather than as their results, so a
/// slow scan cannot hold back a fast one's list.
fn merge_scans<const N: usize>(
    scan: CatalogScan,
    scans: [fn() -> PluginCatalog; N],
    mut deliver: impl FnMut(PluginCatalog),
) {
    let mut out = PluginCatalog::default();
    for (i, format_scan) in scans.into_iter().enumerate() {
        out.merge(format_scan());
        if scan == CatalogScan::Launch || i + 1 == N {
            deliver(out.clone());
        }
    }
}

/// A newline-indented list of every installed bundle, across formats —
/// appended to a load error so a wrong bundle path is easy to diagnose.
pub(crate) fn available_bundles_hint() -> String {
    let mut lines = String::new();
    for bundles in BUNDLE_FORMATS {
        for path in installed_bundles(bundles) {
            lines.push_str(&format!("\n  {}", path.display()));
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!("\nAvailable plugin bundles:{lines}")
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn macos_roots_cover_system_and_user() {
        let roots = install_roots_under("CLAP", Some("/Users/someone".into()));
        assert_eq!(
            roots,
            vec![
                PathBuf::from("/Library/Audio/Plug-Ins/CLAP"),
                PathBuf::from("/Users/someone/Library/Audio/Plug-Ins/CLAP"),
            ]
        );
        assert_eq!(install_roots_under("VST3", None).len(), 1);
    }

    #[test]
    fn every_format_has_a_distinct_extension_and_label() {
        // Guards against a copy-pasted arm when another format lands.
        let all = [PluginFormat::Clap, PluginFormat::Au, PluginFormat::Vst3];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.label(), b.label());
            }
        }
        let [(_, clap), (_, vst3)] = BUNDLE_FORMATS;
        assert_ne!(clap, vst3);
    }

    #[test]
    fn a_plugin_in_every_format_lists_clap_then_au_then_vst3() {
        // `680-audio-units.md` decision 11: the order Stev hosts them best in.
        let mut catalog = PluginCatalog::default();
        catalog.merge(PluginCatalog {
            entries: vec![
                entry(PluginFormat::Vst3, "Synth"),
                entry(PluginFormat::Au, "Synth"),
                entry(PluginFormat::Clap, "Synth"),
            ],
            failures: Vec::new(),
        });
        let formats: Vec<_> = catalog.entries.iter().map(|e| e.format).collect();
        assert_eq!(
            formats,
            vec![PluginFormat::Clap, PluginFormat::Au, PluginFormat::Vst3]
        );
    }

    thread_local! {
        /// Deliveries seen when each fake scan starts, for the ordering test.
        static SCAN_LOG: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    }

    fn entry(format: PluginFormat, name: &str) -> PluginCatalogEntry {
        PluginCatalogEntry {
            format,
            bundle_path: PathBuf::new(),
            plugin_id: name.to_owned(),
            name: name.to_owned(),
            vendor: String::new(),
        }
    }

    fn failed(format: PluginFormat, stem: &str) -> FailedPlugin {
        FailedPlugin::new(
            format,
            &PathBuf::from(format!("/Plug-Ins/{stem}.bundle")),
            ScanFailure::would_not_load("test"),
        )
    }

    fn fast() -> PluginCatalog {
        SCAN_LOG.with(|log| log.borrow_mut().push(0));
        PluginCatalog {
            entries: vec![
                entry(PluginFormat::Clap, "zeta"),
                entry(PluginFormat::Clap, "Alpha"),
            ],
            failures: vec![failed(PluginFormat::Clap, "Wobble")],
        }
    }

    fn slow() -> PluginCatalog {
        SCAN_LOG.with(|log| log.borrow_mut().push(1));
        PluginCatalog {
            entries: vec![
                entry(PluginFormat::Vst3, "alpha"),
                entry(PluginFormat::Vst3, "Mid"),
            ],
            failures: vec![failed(PluginFormat::Vst3, "fm8")],
        }
    }

    #[test]
    fn each_scan_is_delivered_before_the_next_one_starts() {
        let mut deliveries: Vec<Vec<String>> = Vec::new();
        let mut failures: Vec<Vec<String>> = Vec::new();
        merge_scans(CatalogScan::Launch, [fast, slow], |catalog| {
            SCAN_LOG.with(|log| log.borrow_mut().push(10 + deliveries.len()));
            deliveries.push(catalog.entries.into_iter().map(|e| e.name).collect());
            failures.push(catalog.failures.iter().map(FailedPlugin::name).collect());
        });

        // Regression: the slow scan must not run before the fast one's list
        // has been handed over.
        assert_eq!(
            SCAN_LOG.with(|log| log.borrow().clone()),
            vec![0, 10, 1, 11]
        );
        // Sorted case-insensitively by name; a tie keeps CLAP first.
        assert_eq!(deliveries[0], vec!["Alpha", "zeta"]);
        assert_eq!(deliveries[1], vec!["Alpha", "alpha", "Mid", "zeta"]);
        // The failures are merged and sorted the same way, by bundle stem.
        assert_eq!(failures[1], vec!["fm8", "Wobble"]);
    }

    #[test]
    fn a_rescan_is_delivered_once_at_the_end() {
        let mut deliveries: Vec<Vec<String>> = Vec::new();
        merge_scans(CatalogScan::Rescan, [fast, slow], |catalog| {
            deliveries.push(catalog.entries.into_iter().map(|e| e.name).collect());
        });
        // Regression: a delivery after the fast scan would drop every slow
        // plugin from the browser until the slow scan finished.
        assert_eq!(deliveries, vec![vec!["Alpha", "alpha", "Mid", "zeta"]]);
    }

    #[test]
    fn a_failed_plugin_is_named_by_its_bundle_stem() {
        assert_eq!(failed(PluginFormat::Vst3, "FM8").name(), "FM8");
    }

    #[test]
    fn collect_bundles_finds_nested_bundles_and_stops_at_the_depth_cap() {
        let root = std::env::temp_dir().join(format!("stev-catalog-{}", std::process::id()));
        let nested = root.join("vendor");
        std::fs::create_dir_all(nested.join("Deep.clap")).unwrap();
        std::fs::create_dir_all(root.join("Top.clap")).unwrap();
        std::fs::create_dir_all(root.join("Other.vst3")).unwrap();

        let mut found = Vec::new();
        collect_bundles(&root, "clap", 4, &mut found);
        found.sort();
        assert_eq!(found, vec![root.join("Top.clap"), nested.join("Deep.clap")]);

        // Depth 1 sees only the root's own entries, not the vendor subdirectory.
        let mut shallow = Vec::new();
        collect_bundles(&root, "clap", 1, &mut shallow);
        assert_eq!(shallow, vec![root.join("Top.clap")]);

        // The extension filter keeps the formats apart.
        let mut vst3 = Vec::new();
        collect_bundles(&root, "vst3", 4, &mut vst3);
        assert_eq!(vst3, vec![root.join("Other.vst3")]);

        std::fs::remove_dir_all(&root).ok();
    }
}
