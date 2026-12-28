//! CLAP's half of the plugin catalog: enumerate the instrument plugins each
//! installed `.clap` bundle exposes, so the Track modal can offer a pick list.
//! The bundle walk itself is shared with every other format — see
//! [`catalog`](crate::core::plugin_host::catalog).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use clack_host::plugin::PluginDescriptor;
use clack_host::prelude::*;
use log::warn;

use crate::core::plugin_host::catalog::{
    CLAP_BUNDLES, FailedPlugin, PluginCatalog, PluginCatalogEntry, PluginFormat, ScanFailure,
    installed_bundles,
};

use super::guard::{load_entry, watch};

/// Process-wide cache of loaded CLAP entries, keyed by bundle path. Loading a
/// bundle (dylib load + CLAP `init()`) is the expensive part of both
/// [`scan_catalog`] and [`super::engine::load`]; `PluginEntry` is cheap to
/// clone (it's a handle around a ref-counted, `Send + Sync` loaded library —
/// "Entries and factories are all thread-safe by the CLAP spec"), so caching
/// it lets a bundle be loaded at most once per app run, shared between
/// discovery and every later instrument load for that bundle. Hosting several
/// plugin instances off one shared entry/factory is the standard CLAP usage
/// pattern, not a new safety assumption. Never evicted for the process
/// lifetime: a Rescan finds a CLAP plugin installed while the app runs (a
/// bundle not yet here), but one updated in place keeps its old code and
/// descriptors until a restart (`docs/archive/660-plugin-rescan.md` decision 11).
static ENTRY_CACHE: LazyLock<Mutex<HashMap<PathBuf, PluginEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// A plugin's display name: its descriptor's `name`, or `plugin_id` when that
/// is missing or blank. Shared by the catalog and the loader so the Track modal
/// and the editor title agree.
pub(super) fn descriptor_name(descriptor: &PluginDescriptor, plugin_id: &str) -> String {
    descriptor
        .name()
        .map(|c| c.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| plugin_id.to_owned())
}

/// The descriptor's vendor, trimmed; empty when it names none (the field is
/// optional in CLAP).
fn descriptor_vendor(descriptor: &PluginDescriptor) -> String {
    descriptor
        .vendor()
        .map(|c| c.to_string_lossy().trim().to_owned())
        .unwrap_or_default()
}

/// Returns the cached entry for `bundle_path`, loading (and caching) it if
/// this is the first request for this bundle in the process's lifetime. The
/// entry and its plugin factory are guarded ([`load_entry`]): a throw from
/// its `init` fails as `threw`.
pub(super) fn cached_entry(bundle_path: &Path) -> Result<PluginEntry, ScanFailure> {
    let mut cache = ENTRY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = cache.get(bundle_path) {
        return Ok(entry.clone());
    }
    let entry = load_entry(bundle_path)?;
    cache.insert(bundle_path.to_path_buf(), entry.clone());
    Ok(entry)
}

/// Scans every installed `.clap` bundle and returns one entry per plugin
/// descriptor. A bundle that fails to load, throws while it loads
/// (`threw`) or exposes no factory is listed as a failure, with a warning in
/// the log. This loads each bundle's dylib to read its metadata, so it is not
/// free — the caller runs it on the `"plugin-catalog-scan"` thread
/// ([`start_catalog_scan`](crate::core::plugin_host::PluginAudioHandle::start_catalog_scan));
/// every entry it opens stays in [`ENTRY_CACHE`] afterward so a later
/// [`load`](super::engine::load) of the same bundle skips straight to
/// `instantiate()`. Sorting across formats is the shared
/// [`scan_catalog`](crate::core::plugin_host::catalog::scan_catalog)'s job.
pub(super) fn scan_catalog() -> PluginCatalog {
    let mut failures = Vec::new();
    let mut fail = |bundle: &Path, failure: ScanFailure| {
        warn!("clap: scan of {} failed: {failure}", bundle.display());
        failures.push(FailedPlugin::new(PluginFormat::Clap, bundle, failure));
    };
    let mut entries = Vec::new();
    for bundle in installed_bundles(CLAP_BUNDLES) {
        let entry = match cached_entry(&bundle) {
            Ok(entry) => entry,
            Err(failure) => {
                fail(&bundle, failure);
                continue;
            }
        };
        // A throw from the factory, even with some descriptors read, leaves
        // the plugin in no known state, so the whole bundle fails
        // (`670` decision 6).
        match watch(|| bundle_plugins(&entry, &bundle)) {
            Err(thrown) => fail(&bundle, ScanFailure::threw(thrown)),
            Ok(None) => fail(
                &bundle,
                ScanFailure::would_not_load("it exposes no plugin factory"),
            ),
            Ok(Some(listed)) => entries.extend(listed),
        }
    }
    PluginCatalog { entries, failures }
}

/// The plugins `entry`'s factory lists, as catalog entries for `bundle`;
/// `None` when it has no plugin factory.
fn bundle_plugins(entry: &PluginEntry, bundle: &Path) -> Option<Vec<PluginCatalogEntry>> {
    let factory = entry.get_plugin_factory()?;
    let listed = factory
        .plugin_descriptors()
        .filter_map(|descriptor| {
            let plugin_id = descriptor.id()?.to_string_lossy().into_owned();
            let name = descriptor_name(descriptor, &plugin_id);
            Some(PluginCatalogEntry {
                format: PluginFormat::Clap,
                bundle_path: bundle.to_path_buf(),
                plugin_id,
                name,
                vendor: descriptor_vendor(descriptor),
            })
        })
        .collect();
    Some(listed)
}
