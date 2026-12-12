# Rescanning Plugins That Failed, and Saying Why

**Status: agreed 2026-12-12 as proposed; both phases built 2026-12-12. Two phases. Issue: #54 (opened before this doc, from the Windows FM8 hunt; its Windows wording is history).** A plugin whose scan failed is listed in the browser's Plugins category with the reason it failed, and a refresh button on the Plugins row tries those plugins again without restarting Stev. The log says why each one failed. Today a VST3 plugin whose scan failed is skipped silently until its file changes, and a CLAP plugin that won't load is skipped with nothing logged.

## Why

- **There is no way back from inside Stev.** The VST3 scan cache (`vst3/cache.rs`) remembers a failed scan as `failed: true` and skips the bundle until its code file's mtime or size changes. With FM8 the cause was outside the plugin (a missing folder its init needed, #53). Once that was fixed, Stev still skipped FM8, and the only ways back were reinstalling it or editing `~/Library/Caches/stev/vst3-catalog-cache.json` by hand.
- **A throw is now cached as "no instruments here".** Since #53 a plugin that throws while loading no longer kills the scan child: `guard` catches the throw and `with_module` returns `Err`. But `classes_in_bundle` (`vst3/discovery.rs`) turns that into an empty list, the child writes a normal result, and the parent caches the bundle as an effect (`failed: false`). The plugin is skipped until its file changes, as before, and now without even a warning in the log.
- **The log doesn't say why.** A failed VST3 scan logs `scan child produced no result (exit status …)`, a raw status. A CLAP bundle that fails to load (`clap/discovery.rs`, `let Ok(entry) = cached_entry(..) else { continue }`) logs nothing.
- **"Why isn't X here" has no answer in the app.** The user sees a plugin missing from the browser and has nothing to go on.

## What this covers

| | VST3 | CLAP |
|---|---|---|
| Scan | a child process per bundle (`vst3/child.rs`) | in process, on `"plugin-catalog-scan"` |
| Cached across launches | yes, keyed by the code file's mtime and size | no: every launch scans again |
| Stuck after a failure | **yes**, until the plugin changes | no |
| Says why | no | no |

So the rescan matters for VST3 only, and the reasons matter for both. A CLAP plugin that **throws** while loading still closes Stev (#58); once #58 is fixed, that throw arrives here as an ordinary load error and is listed like any other (§ Decisions 6).

**Not covered:** the issue's VST2 bullet. On macOS a VST2 plugin is a `.vst` bundle, and `installed_bundles` walks only `.vst3` and `.clap`, so it is never seen. FM8's VST2 confusion (a `.dll` exporting `VSTPluginMain` in a VST3 folder) was Windows only.

## Decisions

1. **A failure has a kind and a detail.** The kind is one of a few words the log shows: `crashed`, `hung`, `threw`, `would not load`. The detail is the full message for the log: the signal (`SIGSEGV`), the timeout, the plugin's exception text when the guard has it, or the load error (`exports no GetPluginFactory`, the CLAP entry error). The kind is chosen by Stev from how the scan ended, never parsed from the detail.

2. **The VST3 child reports a load failure.** `classes_in_bundle` returns `Result<Vec<CachedClass>, ScanFailure>` instead of an empty list. The child writes that `Result` as its result file (`ScanResult`, `{"Ok":…}` or `{"Err":…}`), so a bundle that failed to load reports why. A bundle that loaded and has no instrument classes is still `Ok(vec![])`: an effect, cached as now, not listed.

3. **The parent names how the child ended.** With no result file, a child killed by a signal is `crashed` (the detail names the signal, read with `ExitStatusExt::signal`), one killed at the 30 s timeout is `hung`, and any other exit is no verdict (below). That turns the status into a kind and detail in a pure function, so it can be tested without spawning a child.

   **Only what the plugin did is cached.** When Stev itself can't run the scan (no path to its own binary, a spawn or wait that fails), or the child exits without a result and without a signal (it couldn't write the file, or the plugin ended the process itself), there is no verdict on the plugin: the log says so and nothing is cached, so the next launch tries again. A signal sent from outside can't be told from a crash and is cached as `crashed`; Rescan clears it.

4. **The cache keeps the failure, not just a flag.** `CachedBundle::failed: bool` becomes `failure: Option<ScanFailure>`, and `CACHE_VERSION` goes to 3. An older cache is discarded and the next launch is a cold scan (seconds, once), which is always safe because the scan can be repeated. On a cache hit with a failure, the log line keeps its current place and gains the reason: `vst3: skipping FM8.vst3: its last scan failed (threw: …); Rescan in the browser to try again`.

5. **A failure is never retried on its own.** Not at each launch and not after a few days. A plugin that hangs would cost 30 s of scanning every launch, and one that crashes would do it again each time. The plugin changing (an update or a reinstall) still clears the failure, as it does now. Otherwise only Rescan clears it.

6. **The catalog carries failures.** The scan thread's channel sends a `PluginCatalog { entries, failures }` instead of `Vec<PluginCatalogEntry>`. Each failure is `{ format, bundle_path, failure }`. VST3 fills it from fresh failures and failed cache hits, and CLAP from bundles that won't load or expose no plugin factory. Nothing else reading the catalog changes: the track picker, a load and a project open all read `entries`.

7. **Failed plugins are listed in the browser.** After the plugins in the Plugins category, each failure gets a dim row: the bundle's name (its file stem: a bundle that wouldn't load has no class names to show), then the format and `failed` where a plugin row shows the format, e.g. `FM8   VST3 · failed`; how it failed is the footer's, in plain words, and the kind's own word (`threw`) the log's. *(Revised after hand-testing: the tag first showed the kind, and `threw` meant nothing to a user.)* The rows are sorted like plugins, by name, ignoring case. A failed row is inert: Enter and a double-click do nothing, and it can't be dragged. Selecting it says what happened in the footer in plain words, e.g. `FM8 ran into an error while loading. The log has the details.`, in `fg_dim` (the footer hints, no alarm colours). The detail stays in the log: it is for whoever looks into the failure, not someone choosing a plugin. *(Revised after hand-testing: the footer first showed the detail.)*

8. **A refresh button on the Plugins row rescans.** *(Revised after hand-testing; first built as a Rescan row ending the category, which a long list of plugins hid.)* The hovered Plugins category row shows a refresh arrow at its right end, as Projects' and Templates' rows show a `+`, once the scan has finished. While a scan runs (the launch scan too) the same arrow turns in its place, hovered or not, dim and inert: no wash, no hint, a press selects the row as anywhere else on it. It is the scan's only sign; the `Scanning…` row that once ended the list is gone (issue #60). A press on the arrow starts a rescan. It isn't an `Action` with a key, and its footer hint says "Rescan plugins".

9. **A rescan retries the failures and picks up what changed.** It clears every failed entry in the VST3 cache and runs the whole catalog scan again on a fresh `"plugin-catalog-scan"` thread. Unchanged good bundles are cache hits (about 60 ms for 20 bundles). Failed ones, new installs and updated plugins are scanned. CLAP has no cache, so it is all scanned again. A plugin installed while Stev runs therefore shows up after a Rescan, without a restart, and so does a VST3 plugin updated in place; a CLAP plugin updated in place does not (decision 11). There is no "clear the whole cache": a good entry only goes stale when its plugin changes, and that already rescans it.

10. **The old list stays until the rescan is done.** The launch scan sends the catalog once per format, so the fast CLAP list shows first. A rescan that did the same would drop every VST3 plugin from the browser until VST3 finished, which can be 30 s per hung plugin. So a rescan sends the catalog once, at the end. Until then the browser shows the old list, the Plugins row's arrow turning in place of its button.

11. **Nothing already loaded moves.** Tracks hold their plugins by bundle path and plugin id, so a new catalog changes nothing on a track. A CLAP bundle already loaded in this process stays in `ENTRY_CACHE` and keeps its old code until a restart, as now. A rescan lists it again from that loaded entry. Every bundle a scan opens stays there, not only those on a track, so an updated CLAP plugin keeps its old descriptors until a restart (found by the code review; said so rather than unloading code mid-session).

## Phases

### Phase 1: the reasons

- `ScanFailure { kind, detail }` and its kinds, beside the catalog types (`plugin_host/catalog.rs`), shared by both formats.
- VST3: `classes_in_bundle` returning a `Result` (2), the child writing it as `ScanResult`, the parent's exit-status naming and no verdict (3), `CachedBundle::failure` and `CACHE_VERSION` 3 (4), the log lines with reasons.
- CLAP: a `warn!` with the reason for a bundle that won't load or has no factory.
- Until phase 2 the skip's log line ends `it is scanned again when the plugin changes`; phase 2 makes it point at Rescan (decision 4).
- Tests: the exit-status naming (a signal, the timeout, an exit without a result as no verdict); `ScanResult` round-tripping an error; a cached failure round-tripping its kind and detail; a version-2 cache discarded. Through `fixtures/plugins/thrower/`, by hand: the thrower is cached as `threw` (it was cached as an effect).
- Docs: `180` § The cache (a failure with its reason, version 3) and the child's protocol; `130` if it describes the CLAP scan's silence.
- `CHANGELOG.md` under `Changed`: the log says why a plugin's scan failed, and a VST3 plugin that throws while it is scanned is remembered as failed, not as an effect.

### Phase 2: the browser and Rescan

- `PluginCatalog { entries, failures }` on the channel (6), and `Display` holding both.
- The browser's failed rows and refresh button (7, 8): `BrowserItem::FailedPlugin` and `CategoryButton::Rescan`, `PluginListing` carrying the failures, the footer line.
- `start_plugin_catalog_scan` taking whether it is a rescan: a rescan clears the cache's failures and sends once at the end (9, 10). `Display` attaches the new receiver as at launch.
- Tests: the tree lists plugins, then failures; a failed row does nothing on Enter and can't be dragged; Enter on Rescan asks for a rescan; `ScanCache::clear_failures` drops failed entries and keeps the rest.
- Docs: `020` § Views (the browser's new rows), `030` § Browser Panel, `010` if it lists the browser's Enter actions, `130` and `180` (Rescan, the catalog shape).
- `CHANGELOG.md` under `Added`: the Plugins category lists plugins that failed to scan with the reason, and a refresh button on the Plugins row tries them again and picks up new installs.
- The hand test: FM8 (or the thrower) listed as failed, its reason in the footer; fixed and rescanned, it moves to the plugins; a plugin installed while Stev runs appears after a Rescan; the browser keeps its old list while a rescan with a hanging plugin runs. Done 2026-12-12 with the thrower, all but the last: no hanging plugin to hand on macOS, so it waits for a real one (the single delivery is covered by `a_rescan_is_delivered_once_at_the_end`).

## Changes while building

- **`ScanResult` is the `Result` itself** (from `/simplify`), not a struct with an `error` field beside the classes: the struct could hold both.
- **A failure's detail doesn't name the bundle.** The log line names it already, and the browser row will; only an instrument load's error (`cached_module`) adds the path.
- **The refresh button shows only once a scan has delivered and none is running** (`plugin_rescan_available`): while one runs its arrow turns in its place, and without a plugin host there is no button, where a rescan would list plugins nothing can load.
- **The Rescan row became a button on the Plugins row** (after hand-testing, decision 8): with many plugins the row at the end of the list was hard to find.
- **The format scans know nothing of a rescan** (from `/simplify`): `scan_catalog` clears the VST3 failures first (`vst3::forget_scan_failures`), and only the delivery depends on `CatalogScan`. The browser row keeps the `ScanFailure` itself, so the footer gives the failure as the log does, and its line comes through `footer_hint`.
- **A running scan turns the refresh arrow** (issue #60, after hand-testing): the `Scanning…` row ending the list was far from the button with many plugins, so the arrow turns on the Plugins row instead, shown hovered or not, and the row went (`draw_plugin_scan`). The arrow asks for frames only while it is drawn.
- **The scan wakes the UI** (from the code review): the thread calls the plugin host's `UiWake` after each message and when it ends, so the browser shows a finished rescan with the pointer at rest (`PluginAudioHandle::start_catalog_scan`).
- **The footer says what happened in plain words, never the detail** (after hand-testing, decision 7): the detail read as a log line, and a CLAP load error can list several paths; the log keeps it.
- **No verdict on a rescan leaves the plugin out of both lists** (code review, left as is): a plugin whose cached failure a Rescan cleared, retried while Stev can't run its scan, is listed nowhere until the next scan, the log saying why.
- **No verdict, nothing cached** (from the code review, decision 3). An exit without a result was first cached as `would not load`, as it had been as a plain failure before: a child that couldn't write its file on a full disk would have blamed the plugin until it changed.

## Open questions

- **Rescan always shown, or only when something failed?** Always shown answers "I just installed X" too. Decided as always (once a scan is done), now as the Plugins row's button.
- **Retrying one failed plugin** (Enter on its row) instead of all of them. Left out: retrying all of them costs only the failures' own time, and one row that does one thing is simpler.
- **A plugin whose factory is the bare `IPluginFactory`** has no sub-categories, so its instruments are filtered out as non-instruments (`is_instrument_class`), silently. It isn't a failure and isn't listed. Left alone until a real plugin turns up that does this.
