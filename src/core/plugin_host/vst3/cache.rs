//! On-disk cache of VST3 scan results, so the expensive part of discovery
//! happens once per plugin install rather than once per app start.
//!
//! Scanning a bundle means launching a child process that loads the plugin's
//! executable and runs `bundleEntry` — around half a second each, and several
//! seconds for the heavyweights, for ~60 bundles. That cost is unavoidable the
//! first time and pure waste every time after, since a plugin's class list only
//! changes when the plugin itself does. Each entry is therefore keyed by the
//! **modification time and size of the bundle's code** (its executable): an
//! unchanged bundle is never rescanned, and reinstalling
//! or updating one invalidates just that entry.
//!
//! Effects are cached too, as an entry with no classes. Most installed bundles
//! are effects, so *not* remembering them would leave most of the scan cost in
//! place. Bundles whose scan failed are remembered as well, with the reason —
//! see [`CachedBundle::failure`]. See `docs/180-vst3-host.md`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::core::paths::{VST3_CACHE_FILE_NAME, cache_dir};
use crate::core::plugin_host::catalog::ScanFailure;

use super::module::module_file;

/// Bumped whenever the meaning of a cached field changes, so an old cache is
/// discarded rather than misread. The scan is expensive but reproducible, so
/// throwing the file away is always safe. A new kind of [`ScanFailure`] is
/// such a change: an older Stev can't parse the kind and would drop the whole
/// file at every launch, while the two versions take turns.
///
/// 2: keyed on the module file's mtime and size, not the bundle folder's
/// mtime (`archive/630-windows-vst3-host.md` decision 12).
/// 3: a failure kept with its reason (`failure`), not a `failed` flag; a
/// plugin that threw while it was scanned, cached as an effect by version 2,
/// is scanned again (`docs/660-plugin-rescan.md`).
/// 4: each class keeps its vendor (`docs/690-plugin-vendor-folders.md`
/// decision 8); a version-3 cache has none, so every bundle is scanned again.
const CACHE_VERSION: u32 = 4;

/// One plugin class remembered from a scan.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(super) struct CachedClass {
    /// The class UID, as [`uid_to_hex`](super::discovery::uid_to_hex) renders it.
    pub(super) plugin_id: String,
    /// Display name.
    pub(super) name: String,
    /// Who made it; empty when neither the class nor its factory says.
    pub(super) vendor: String,
}

/// What one scanned bundle yielded.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(super) struct CachedBundle {
    /// The bundle's [`Stamp`] when it was scanned: the cache key proper — a
    /// bundle whose stamp still matches is not rescanned. Nested, not
    /// `#[serde(flatten)]`: flatten buffers the fields, and serde can't read a
    /// `u128` back through that buffer, so the whole file would fail to load.
    pub(super) stamp: Stamp,
    /// The instrument classes the bundle exposes. Empty for an effect-only
    /// bundle, which is a perfectly good thing to remember: most installed
    /// bundles are effects, and rescanning them every launch is most of the
    /// cost this cache exists to avoid.
    pub(super) classes: Vec<CachedClass>,
    /// Why the scan of this bundle failed, if it did — the child process
    /// crashed, hung past its timeout, or reported that the bundle would not
    /// load or threw. Such a bundle is **skipped on later runs** rather than
    /// retried, because retrying means paying its full cost (and possibly its
    /// crash) on every single app start. Updating or reinstalling the plugin
    /// changes its stamp and clears this, and so does a Rescan
    /// ([`ScanCache::clear_failures`]).
    #[serde(default)]
    pub(super) failure: Option<ScanFailure>,
}

/// When and how big the file holding a bundle's code was, which is what says
/// the plugin changed.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    /// Modification time, in nanoseconds since the Unix epoch.
    pub(super) mtime_ns: u128,
    /// Size in bytes. Caught when an update lands within the file system's
    /// time resolution, or a copy keeps the old time.
    pub(super) size: u64,
}

/// The whole cache file.
#[derive(Serialize, Deserialize, Default)]
struct CacheFile {
    /// [`CACHE_VERSION`] this file was written by.
    #[serde(default)]
    version: u32,
    /// Scan results, keyed by bundle path.
    #[serde(default)]
    bundles: HashMap<String, CachedBundle>,
}

/// The scan cache, held in memory for the duration of one scan and written back
/// once at the end.
pub(super) struct ScanCache {
    /// Scan results, keyed by bundle path.
    bundles: HashMap<String, CachedBundle>,
    /// Whether anything changed and the file is worth rewriting.
    dirty: bool,
}

impl ScanCache {
    /// Loads the cache, or starts an empty one if it is missing, unreadable, or
    /// written by a different [`CACHE_VERSION`].
    pub(super) fn load() -> Self {
        let bundles = fs::read_to_string(cache_path())
            .ok()
            .and_then(|text| read_bundles(&text))
            .unwrap_or_default();
        Self {
            bundles,
            dirty: false,
        }
    }

    /// The cached result for `bundle`, if one was stored against its current
    /// stamp. `None` means "needs scanning" — including the case where the
    /// stamp cannot be read at all, since then we cannot prove a cached entry
    /// still applies.
    pub(super) fn get(&self, bundle: &Path) -> Option<&CachedBundle> {
        let stamp = stamp(bundle)?;
        self.bundles
            .get(&bundle.to_string_lossy().into_owned())
            .filter(|cached| cached.stamp == stamp)
    }

    /// Records a scan result against the bundle's current stamp: its classes,
    /// or why its scan failed.
    pub(super) fn insert(
        &mut self,
        bundle: &Path,
        classes: Vec<CachedClass>,
        failure: Option<ScanFailure>,
    ) {
        let Some(stamp) = stamp(bundle) else {
            return;
        };
        self.bundles.insert(
            bundle.to_string_lossy().into_owned(),
            CachedBundle {
                stamp,
                classes,
                failure,
            },
        );
        self.dirty = true;
    }

    /// Drops entries for bundles that are no longer installed, so an
    /// uninstalled plugin doesn't linger in the file forever.
    pub(super) fn retain_installed(&mut self, installed: &[PathBuf]) {
        let installed: Vec<String> = installed
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        self.retain(|path, _| installed.contains(path));
    }

    /// Forgets every bundle whose scan failed, so this scan tries them again:
    /// a Rescan from the browser (`docs/660-plugin-rescan.md` decision 9).
    /// Good entries are kept, since one only goes stale when its plugin
    /// changes, and that already rescans it.
    pub(super) fn clear_failures(&mut self) {
        self.retain(|_, cached| cached.failure.is_none());
    }

    /// Keeps the entries `keep` accepts, marking the file worth rewriting
    /// if any went.
    fn retain(&mut self, keep: impl FnMut(&String, &mut CachedBundle) -> bool) {
        let before = self.bundles.len();
        self.bundles.retain(keep);
        if self.bundles.len() != before {
            self.dirty = true;
        }
    }

    /// Writes the cache back, if anything changed. A failure here is not worth
    /// reporting: the only cost is a slower scan next time.
    pub(super) fn save(&self) {
        if !self.dirty {
            return;
        }
        let file = CacheFile {
            version: CACHE_VERSION,
            bundles: self.bundles.clone(),
        };
        if let Ok(text) = serde_json::to_string_pretty(&file) {
            let _ = fs::write(cache_path(), text);
        }
    }
}

/// The bundles in a cache file's `text`, or `None` if it doesn't parse or was
/// written by a different [`CACHE_VERSION`].
fn read_bundles(text: &str) -> Option<HashMap<String, CachedBundle>> {
    serde_json::from_str::<CacheFile>(text)
        .ok()
        .filter(|file| file.version == CACHE_VERSION)
        .map(|file| file.bundles)
}

/// Where the cache file lives — the app's platform cache directory, since it
/// rebuilds itself if lost.
fn cache_path() -> PathBuf {
    cache_dir().join(VST3_CACHE_FILE_NAME)
}

/// `bundle`'s [`Stamp`], taken from the file holding its code
/// ([`module_file`]), or `None` if it cannot be read.
///
/// The file, not the bundle folder: on NTFS a folder's time changes only when
/// an entry directly in it is added, removed or renamed, so an installer that
/// overwrites `Contents\x86_64-win\Name.vst3` in place would leave the folder
/// key stale. A bundle whose code can't be found falls back to the folder, so
/// its failed scan is still remembered.
fn stamp(bundle: &Path) -> Option<Stamp> {
    let file = module_file(bundle).unwrap_or_else(|| bundle.to_path_buf());
    let metadata = fs::metadata(file).ok()?;
    let mtime_ns = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(Stamp {
        mtime_ns,
        size: metadata.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugin_host::catalog::ScanFailureKind;

    fn class(name: &str) -> CachedClass {
        CachedClass {
            plugin_id: "0".repeat(32),
            name: name.to_string(),
            vendor: "Vendor".to_string(),
        }
    }

    fn temp_bundle(tag: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("stev-cache-{}-{tag}.vst3", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// The file is read back whole: a cache that saves but won't load
    /// rescans every plugin on every launch, with nothing logged.
    #[test]
    fn the_cache_file_survives_a_round_trip() {
        let mut bundles = HashMap::new();
        bundles.insert(
            "/plugins/Synth.vst3".to_string(),
            CachedBundle {
                stamp: Stamp {
                    mtime_ns: 1_780_000_000_123_456_789,
                    size: 12_345,
                },
                classes: vec![class("Synth")],
                failure: None,
            },
        );
        // And a failure, whose reason the next launch's log still gives.
        bundles.insert(
            "/plugins/FM8.vst3".to_string(),
            CachedBundle {
                stamp: Stamp {
                    mtime_ns: 1,
                    size: 2,
                },
                classes: Vec::new(),
                failure: Some(ScanFailure::new(
                    ScanFailureKind::Crashed,
                    "the scan child crashed (signal: 11 (SIGSEGV))",
                )),
            },
        );
        let text = serde_json::to_string_pretty(&CacheFile {
            version: CACHE_VERSION,
            bundles: bundles.clone(),
        })
        .unwrap();
        let back: CacheFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back.version, CACHE_VERSION);
        assert_eq!(back.bundles, bundles);
    }

    #[test]
    fn a_bundle_is_cached_against_its_mtime_and_reused() {
        let bundle = temp_bundle("hit");
        let mut cache = ScanCache {
            bundles: HashMap::new(),
            dirty: false,
        };
        cache.insert(&bundle, vec![class("Synth")], None);
        let hit = cache.get(&bundle).expect("just inserted");
        assert_eq!(hit.classes, vec![class("Synth")]);
        assert!(hit.failure.is_none());
        fs::remove_dir_all(&bundle).ok();
    }

    #[test]
    fn a_changed_mtime_invalidates_the_entry() {
        let bundle = temp_bundle("stale");
        let mut cache = ScanCache {
            bundles: HashMap::new(),
            dirty: false,
        };
        cache.insert(&bundle, vec![class("Synth")], None);
        // Rewrite the stored mtime to something the bundle no longer has —
        // exactly what reinstalling the plugin does.
        let key = bundle.to_string_lossy().into_owned();
        cache.bundles.get_mut(&key).unwrap().stamp.mtime_ns = 1;
        assert!(cache.get(&bundle).is_none());
        fs::remove_dir_all(&bundle).ok();
    }

    #[test]
    fn an_effect_only_bundle_is_remembered_as_an_empty_result() {
        // Not caching these would leave most of the scan cost in place, since
        // most installed bundles are effects.
        let bundle = temp_bundle("effect");
        let mut cache = ScanCache {
            bundles: HashMap::new(),
            dirty: false,
        };
        cache.insert(&bundle, Vec::new(), None);
        let hit = cache.get(&bundle).expect("effects are cached too");
        assert!(hit.classes.is_empty());
        fs::remove_dir_all(&bundle).ok();
    }

    /// The module file inside `bundle`, where the bundle layout puts it.
    fn module_path(bundle: &Path) -> PathBuf {
        bundle
            .join("Contents")
            .join("MacOS")
            .join(bundle.file_stem().unwrap())
    }

    #[test]
    fn a_changed_module_under_an_unchanged_folder_rescans() {
        // An installer that overwrites the executable in place can leave the
        // bundle folder's time alone (`archive/630-windows-vst3-host.md`
        // decision 12).
        let bundle = temp_bundle("in-place");
        let module = module_path(&bundle);
        fs::create_dir_all(module.parent().unwrap()).unwrap();
        fs::write(&module, b"v1").unwrap();
        let mut cache = ScanCache {
            bundles: HashMap::new(),
            dirty: false,
        };
        cache.insert(&bundle, vec![class("Synth")], None);
        assert!(cache.get(&bundle).is_some());
        fs::write(&module, b"version 2").unwrap();
        assert!(cache.get(&bundle).is_none());
        fs::remove_dir_all(&bundle).ok();
    }

    #[test]
    fn a_missing_bundle_is_never_a_cache_hit() {
        let cache = ScanCache {
            bundles: HashMap::new(),
            dirty: false,
        };
        assert!(cache.get(Path::new("/nope/does-not-exist.vst3")).is_none());
    }

    #[test]
    fn uninstalled_bundles_are_dropped() {
        let kept = temp_bundle("kept");
        let gone = temp_bundle("gone");
        let mut cache = ScanCache {
            bundles: HashMap::new(),
            dirty: false,
        };
        cache.insert(&kept, vec![class("A")], None);
        cache.insert(&gone, vec![class("B")], None);
        cache.retain_installed(std::slice::from_ref(&kept));
        assert!(cache.get(&kept).is_some());
        assert!(cache.get(&gone).is_none());
        fs::remove_dir_all(&kept).ok();
        fs::remove_dir_all(&gone).ok();
    }

    #[test]
    fn a_cache_from_another_version_is_discarded_not_misread() {
        assert!(read_bundles(r#"{"version":0,"bundles":{}}"#).is_none());
        assert!(read_bundles("not json").is_none());
    }

    #[test]
    fn a_failed_scan_is_kept_with_its_reason() {
        let bundle = temp_bundle("failed");
        let mut cache = ScanCache {
            bundles: HashMap::new(),
            dirty: false,
        };
        let failure = ScanFailure::threw("bundleEntry threw std::runtime_error: thrower: entry");
        cache.insert(&bundle, Vec::new(), Some(failure.clone()));
        assert_eq!(cache.get(&bundle).expect("stored").failure, Some(failure));
        fs::remove_dir_all(&bundle).ok();
    }

    /// A Rescan clears the failures and keeps the good entries, which only
    /// go stale when their plugin changes.
    #[test]
    fn clear_failures_drops_failed_entries_and_keeps_the_rest() {
        let good = temp_bundle("clear-good");
        let bad = temp_bundle("clear-bad");
        let mut cache = ScanCache {
            bundles: HashMap::new(),
            dirty: false,
        };
        cache.insert(&good, vec![class("Synth")], None);
        cache.insert(&bad, Vec::new(), Some(ScanFailure::would_not_load("test")));
        cache.dirty = false;

        cache.clear_failures();
        assert!(cache.get(&bad).is_none(), "the failure is scanned again");
        assert_eq!(
            cache.get(&good).expect("kept").classes,
            vec![class("Synth")]
        );
        assert!(cache.dirty, "the cleared failure is written back");

        // Nothing to clear leaves the file alone.
        cache.dirty = false;
        cache.clear_failures();
        assert!(!cache.dirty);
        fs::remove_dir_all(&good).ok();
        fs::remove_dir_all(&bad).ok();
    }

    /// A version-2 file holds `"failed": false` for a plugin that threw
    /// while it was scanned, so it must be scanned again, not read.
    #[test]
    fn a_version_2_cache_is_discarded() {
        let entry = r#"{"/plugins/FM8.vst3":
            {"stamp":{"mtime_ns":1,"size":2},"classes":[],"failed":false}}"#;
        assert!(read_bundles(&format!(r#"{{"version":2,"bundles":{entry}}}"#)).is_none());
        // The same entry under the current version is read (the old field
        // ignored), so it is the version alone that discards it.
        let current = format!(r#"{{"version":{CACHE_VERSION},"bundles":{entry}}}"#);
        assert_eq!(read_bundles(&current).map(|b| b.len()), Some(1));
    }

    /// A version-3 file's classes have no vendor, so the browser could not
    /// put them in a folder: every bundle is scanned again
    /// (`docs/690-plugin-vendor-folders.md` decision 8).
    #[test]
    fn a_version_3_cache_is_discarded() {
        let entry = r#"{"/plugins/Synth.vst3":
            {"stamp":{"mtime_ns":1,"size":2},
             "classes":[{"plugin_id":"00","name":"Synth"}],"failure":null}}"#;
        assert!(read_bundles(&format!(r#"{{"version":3,"bundles":{entry}}}"#)).is_none());
    }
}
