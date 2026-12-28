# Vendor Folders in the Plugins Category

**Status: agreed 2026-12-13; built 2026-12-13. One phase. Issue: #63.** The browser's Plugins category groups the installed instruments by vendor: one folder per vendor (Arturia, Native Instruments, u-he, …), each opening to that vendor's plugins, as Ableton's Plug-Ins list does. Plugin rows look and act as today; only where they sit changes.

## Why

- **The flat list has outgrown itself.** With CLAP, VST3 and now AU (`680`), the list is long (40 instrument AUs alone on the author's Mac, `680`), and many plugins appear two or three times, once per format. Scrolling one alphabetical list by plugin name is slow.
- **A plugin is known by its maker.** "The Arturia one", "something from u-he": the vendor is how most people remember where an instrument came from, and it is how Ableton and Logic list them.
- **Every format already says it.** Nothing new has to be loaded or guessed: the vendor is in data each scan already reads (§ Where the vendor comes from).

## Where the vendor comes from

| Format | Source | What changes |
|---|---|---|
| CLAP | `clap_plugin_descriptor::vendor` (optional) | read beside the name in `clap/discovery.rs::bundle_plugins` |
| VST3 | the class's `vendor` (`PClassInfo2`, `PClassInfoW`), else the factory's (`PFactoryInfo::vendor`, `getFactoryInfo`); the plain `PClassInfo` has none, so it takes the factory's | read in the scan child (`vst3/discovery.rs`), kept in the scan cache (`CachedClass`) |
| AU | the registered name, `Manufacturer: Name` (`AudioComponentCopyName`) | `au/component.rs::short_name` keeps the part before `: ` as the vendor instead of dropping it |

`PluginCatalogEntry` gets `vendor: String`, empty when the plugin names none.

## Decisions

1. **Every vendor gets a folder, even with one plugin.** As Ableton does: a list where some plugins sit in folders and others don't reads as two lists. The one exception is decision 3.

2. **Vendors are matched ignoring case and surrounding spaces.** A vendor's CLAP, AU and VST3 builds share a folder, named by the first spelling in catalog order (the catalog sorts by name, then format, `680` decision 11). There is no alias table: if one format says `u-he GmbH` and another `u-he`, they are two folders. An alias table waits until a real split shows up in use (§ Open questions).

3. **Plugins with no vendor are loose rows after the folders**, as loose projects follow the folders under Projects (`020` § Views), by name. **Failed bundles stay last** (`660`), after the loose plugins, as today: a bundle that wouldn't load can't say who made it.

4. **Folders are sorted by name, ignoring case; inside one, the catalog's order**, so a plugin's formats sit side by side, each row still carrying its format tag (`CLAP`, `AU`, `VST3`).

5. **Folders start collapsed**, as project folders do. Expansion survives hiding the panel and a rescan, and is not persisted. It is kept in a set of its own (`BrowserTree::expanded_vendors`), apart from the project folders' `expanded`, so a project folder and a vendor of the same name (a folder called `Arturia`) never open together.

6. **A vendor folder is a row kind of its own**, `BrowserItem::PluginVendor(String)`, not a project `Folder`: it can't be renamed, deleted, pasted into or be the default folder, and carries no format tag. It draws as a folder (the folder icon, open while expanded, and the disclosure triangle). Its plugins sit at depth 2 beneath it. Left on a plugin row steps to its vendor folder (to the Plugins category for a loose one); Right and Left open and close the folder; Enter toggles it, as on a project folder. A vendor folder can't be dragged.

7. **The grouping is the browser's.** The catalog stays one flat list, sorted as now; `BrowserTree::rebuild_rows` groups it, a pure function tested in `browser.rs`'s `mod tests`. Nothing else that reads the catalog (the track's output menu, project restore, the MCP server) changes.

8. **The VST3 scan cache goes to version 4.** The cache has to keep each class's vendor, and a version-3 cache has none, so it is thrown away and every VST3 bundle is scanned again, out of process, on the first launch after the change: a one-time wait of some seconds, said in the changelog. A failure the old cache held (`660`) is rescanned with the rest, as the refresh button would.

9. **Project files are unchanged.** A track names its plugin by bundle path and plugin id (`PluginCatalogEntry::is`), never by vendor. No `PROJECT_FORMAT` change (`620`).

## Not covered

- **Searching or filtering the list**, and a format filter (Ableton's "Plug-Ins" filter by VST2/VST3/AU): separate ideas, if the folders aren't enough.
- **Hiding duplicate formats** (`680` § Open questions): the folders make the copies easier to live with, and the question stays open.
- **Folders inside a vendor** (by product line, or by format).

## Phase

One phase:

- `vendor` on `PluginCatalogEntry`, read by each format (§ Where the vendor comes from); the cache's `CACHE_VERSION` 4 with the vendor on `CachedClass` (8).
- `BrowserItem::PluginVendor`, the grouping in `rebuild_rows`, `expanded_vendors`, the keys and the drawing (1–6).
- Tests: the grouping (case and spaces folded, first spelling kept, a single-plugin vendor still a folder, loose plugins after the folders, failures last, folder order, collapsed by default, expansion kept across a re-list); Left/Right/Enter on a vendor folder and its plugin rows; AU's `short_name` split into vendor and name; the cache round-trips the vendor.
- Docs: `020` § Views (the Plugins category), `030` § Browser Panel (the vendor folder row), `130` (the catalog entry), `180` (the cache, its version), `CHANGELOG.md` under `Changed` (vendor folders; the one-time VST3 rescan).
- The hand test: the Plugins category on the author's Mac, a vendor with CLAP, AU and VST3 builds in one folder, a plugin loaded by Enter and by drag from inside a folder, a rescan keeping the open folders.

## Changes while building

- **The grouping is done once per listing, not per row rebuild** (7): `PluginListing::new` groups the plugins by vendor as the catalog reports, and `rebuild_rows` lays out the groups; rows are rebuilt on every expand and collapse, the listing only when the catalog changes. It also spells each plugin's `vendor` as its folder is named, so Left on a plugin finds its folder from the row alone (6). Still the browser's, and tested in `browser.rs`.
- **The vendor folders' expansion is kept by the folded name and never pruned** (5): a folder whose plugins leave the list and come back (a plugin reinstalled, a rescan) opens as it was, and the set holds no more than the folders someone opened.

## Open questions

- **Vendor spellings that differ across formats** (2). If a vendor shows up as two folders in use, a small alias table, or folding a trailing `GmbH`/`Inc.`/`Ltd`, is the fix; decided then, against the real names.
- **A vendor of one plugin.** If the many one-plugin folders get in the way, listing those loose instead (1) is a later change.
