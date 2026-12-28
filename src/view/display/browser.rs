//! The browser side panel: a toggleable panel on the left, its width dragged by
//! its right edge, with five categories. **Recent** lists the projects opened
//! or saved most recently, from every folder
//! (`archive/350-recent-projects.md`); a row opens and renames as the project's
//! own row, and Delete takes it off the list, leaving the file. **Projects**
//! holds the project folders under `paths::project_dir()`, each expandable to
//! its `.stev` files, then the loose projects at the projects root.
//! **Templates** lists the `.stev` files in `paths::templates_dir()`: Enter
//! opens one as a new, untitled project (`archive/340-templates.md`); ⌘R
//! renames one and Delete moves it to the Trash, as for a project. **Clips**
//! lists the `.mid` files in the `Clips` folder, where a clip export lands:
//! Enter or a drag imports one. **Plugins** lists every installed instrument
//! plugin: Enter puts the selected one on the selected track, a drag onto a
//! track puts it there; after them come the plugins whose scan failed, dim
//! and inert, the reason in the footer; the Plugins row's refresh button
//! scans them again (`docs/archive/660-plugin-rescan.md`). The panel replaced the
//! ⌘O Project modal. `⌘⌥B` toggles it, `⌘O` shows it.
//!
//! Its keyboard focus is view-local: while focused it takes the arrows,
//! Enter, Delete/Backspace, Esc and the clipboard chords (⌘C copies a
//! project, ⌘X cuts it, ⌘V pastes it into a folder, ⌥⌘V moves it there:
//! `archive/430-browser-clipboard.md`), and
//! every other key falls through to the
//! view underneath (`Arranger` or `Clip`), so Space still plays. The main
//! canvas is drawn shifted right by the panel's width (an egui layer
//! transform) and the pointer is shifted to match (`InputPoller`), so none of
//! the canvas's own layout knows the panel exists — a canvas x below `0` is
//! the panel. See `020-views-and-state.md` § Views and `030-ui-design.md`
//! § Browser Panel.
//!
//! [`BrowserTree`] is the pure tree model (rows, selection, expand/collapse,
//! what Enter means), unit-tested; the `impl Display` below drives it from
//! input and reads the filesystem.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    hash::Hash,
    path::PathBuf,
    time::Instant,
};

use egui::{Context, Key, Pos2, Vec2, vec2};

use crate::core::{
    config::BROWSER_W_DEFAULT,
    input_event::{CLIP_CLIPBOARD_SENTINEL, is_pane_focus_key},
    keymap::Action,
    plugin_host::catalog::{ScanFailure, ScanFailureKind},
    project::{
        Followed, LibraryChange, ProjectAction, ProjectOrigin, clip_path, copy_project,
        delete_clip, delete_project, delete_project_folder, delete_template, follow_recent,
        list_clips, list_project_folders, list_projects, list_templates, move_project, note_recent,
        project_exists, remove_recent, template_path,
    },
    settings::{load_settings, update_settings},
};

use super::fields::browser_rename::BrowserRename;
use super::state::scrolled_offset;
use super::*;

/// The narrowest the panel's edge drags it.
const BROWSER_W_MIN: f32 = 180.0;
/// The widest the panel's edge drags it.
const BROWSER_W_MAX: f32 = 600.0;
/// How far either side of the panel's right edge a press grabs it.
const BROWSER_EDGE_GRAB_X: f32 = 4.0;
/// Height of one row of the tree.
pub(super) const BROWSER_ROW_H: f32 = 26.0;
/// Size of the tree's text, and of the rename field over a row: what Zed's
/// project panel draws at its default 16pt UI size (its labels are 14/16 of
/// it), a point above `theme::FONT_SIZE_LABEL`.
pub(super) const BROWSER_FONT_SIZE: f32 = 14.0;
/// The list's gap below the window's top (where its first row starts) and
/// above the footer: a row the list cuts off is clipped this far short of
/// the footer's edge.
pub(super) const BROWSER_LIST_PAD_Y: f32 = 6.0;
/// Width of the disclosure triangle's hit zone, from a folder or category
/// row's indent — a click there toggles it rather than only selecting it.
pub(super) const BROWSER_DISCLOSURE_W: f32 = 26.0;
/// Indent per tree depth.
pub(super) const BROWSER_INDENT_X: f32 = 14.0;

/// `width` as the panel's width: whole points, so the shifted canvas keeps
/// its pixel-snapped seams, between [`BROWSER_W_MIN`] and [`BROWSER_W_MAX`].
/// A width read from `settings.json` passes through here too.
pub(in crate::view::display) fn clamp_browser_width(width: f32) -> f32 {
    if width.is_finite() {
        width.round().clamp(BROWSER_W_MIN, BROWSER_W_MAX)
    } else {
        BROWSER_W_DEFAULT
    }
}

/// Space above every category row but the first, so the categories read as
/// groups rather than one long list.
pub(super) const BROWSER_CATEGORY_GAP: f32 = 8.0;

/// Where each of `rows` starts in the list's content (its first row at 0),
/// then the content's height: `rows.len() + 1` values. A row is
/// `BROWSER_ROW_H` tall, and a category row after the first has
/// [`BROWSER_CATEGORY_GAP`] above it. Every row geometry reads these.
pub(super) fn browser_row_tops(rows: &[BrowserRow]) -> Vec<f32> {
    let mut tops = Vec::with_capacity(rows.len() + 1);
    let mut y = 0.0;
    for (i, row) in rows.iter().enumerate() {
        if i > 0 && matches!(row.item, BrowserItem::Category(_)) {
            y += BROWSER_CATEGORY_GAP;
        }
        tops.push(y);
        y += BROWSER_ROW_H;
    }
    tops.push(y);
    tops
}

/// The row starting `top` into the list's content ([`browser_row_tops`]) with
/// the list scrolled `scroll` points, in a panel `width` wide whose top-left
/// corner is `origin`: the panel's width less its separator. Where the rows
/// are drawn and the rename field sits.
pub(super) fn browser_row_rect(origin: Pos2, width: f32, top: f32, scroll: f32) -> Rect {
    let top = origin.y + BROWSER_LIST_PAD_Y + top - scroll;
    Rect::from_min_max(
        pos2(origin.x, top),
        pos2(origin.x + width - 1.0, top + BROWSER_ROW_H),
    )
}

/// The row index under `y`, measured from the panel's top, with the list
/// scrolled `scroll` points and its rows at `tops` ([`browser_row_tops`]) —
/// the inverse of [`browser_row_rect`]. `None` in the pad above the first row
/// and in the gap above a category; past the last row it is an index the
/// tree doesn't have.
pub(super) fn browser_row_at(tops: &[f32], y: f32, scroll: f32) -> Option<usize> {
    if y < BROWSER_LIST_PAD_Y {
        return None;
    }
    let content_y = y - BROWSER_LIST_PAD_Y + scroll;
    let idx = tops
        .partition_point(|&top| top <= content_y)
        .checked_sub(1)?;
    let past_end = idx + 1 >= tops.len();
    (past_end || content_y < tops[idx] + BROWSER_ROW_H).then_some(idx)
}

/// The footer band in canvas space, given the `canvas` rect, the footer's
/// top and the panel's width this frame: from the window's left edge (canvas
/// x `-browser_w`, the canvas being drawn shifted right by the panel) to the
/// canvas's right, so it spans the whole window under the panel and doesn't
/// move when the panel shows or hides.
pub(super) fn footer_rect(canvas: Rect, footer_top: f32, browser_w: f32) -> Rect {
    Rect::from_min_max(pos2(canvas.min.x - browser_w, footer_top), canvas.max)
}

/// The footer's panel toggle: a `STATUS_H` square at the footer's left
/// edge, `BROWSER_TOGGLE_INSET_X` in and centred on the whole band (status
/// bar and inset read as one panel), in the space of `footer` (see
/// [`footer_rect`]) — so it sits at the window's left edge either way and a
/// second click lands on it again.
pub(super) fn browser_toggle_rect(footer: Rect) -> Rect {
    let side = theme::STATUS_H;
    Rect::from_center_size(
        pos2(
            footer.min.x + BROWSER_TOGGLE_INSET_X + side * 0.5,
            footer.center().y,
        ),
        vec2(side, side),
    )
}

/// Side of the rounded square washed behind the panel toggle's icon under
/// the pointer, and of a category row's button (its wash and hit area).
pub(super) const TOGGLE_WASH_SIZE: f32 = 22.0;
/// Right inset of a category row's button from the panel's edge.
const CATEGORY_BUTTON_RIGHT_X: f32 = 6.0;

/// The button on the category row `row`: a square at the row's right end,
/// centred on it.
pub(super) fn category_button_rect(row: Rect) -> Rect {
    Rect::from_center_size(
        pos2(
            row.max.x - CATEGORY_BUTTON_RIGHT_X - TOGGLE_WASH_SIZE * 0.5,
            row.center().y,
        ),
        Vec2::splat(TOGGLE_WASH_SIZE),
    )
}

/// The Recent list from `settings.json`, less the projects whose file is
/// gone (deleted or moved, in the browser or in Finder), which are pruned
/// from it for good.
fn recent_projects() -> Vec<ProjectOrigin> {
    let mut recent = load_settings().recent_projects;
    let listed = recent.len();
    recent.retain(|project| project_exists(project.folder.as_deref(), &project.name));
    if recent.len() != listed {
        update_recent(|list| list.clone_from(&recent));
    }
    recent
}

/// Applies `change` to the Recent list in `settings.json`.
pub(super) fn update_recent(change: impl FnOnce(&mut Vec<ProjectOrigin>)) {
    update_settings("recent projects", |settings| {
        change(&mut settings.recent_projects);
    });
}

/// The footer's word for the project, template, clip or folder `name`
/// deleted: moved to the Trash.
fn deleted_message(name: &str) -> String {
    format!("Moved {name} to the Trash")
}

/// The footer's word for the project `from` pasted as `name` into `folder`
/// (`None`: the projects root), `moved` or copied: where it went, and the
/// name it took when that was taken — alone for a duplicate in its own
/// folder. A move into its own folder went nowhere.
fn pasted_message(moved: bool, from: &ProjectOrigin, folder: Option<&str>, name: &str) -> String {
    let source = &from.name;
    let verb = if moved { "Moved" } else { "Copied" };
    let to = folder.unwrap_or("Projects");
    match (folder == from.folder.as_deref(), name == source) {
        (true, true) => format!("{source} is already in {to}"),
        (true, false) => format!("{verb} {source} as {name}"),
        (false, true) => format!("{verb} {source} to {to}"),
        (false, false) => format!("{verb} {source} to {to} as {name}"),
    }
}

/// The panel toggle's gap from the window's left edge.
const BROWSER_TOGGLE_INSET_X: f32 = 4.0;

/// Width of the icon column of a row below a category: the icon and its gap
/// to the text.
pub(super) const BROWSER_ICON_W: f32 = 22.0;

/// Where the icon column of a row at `depth` starts, from the row's left
/// edge: past its indent and the disclosure triangle's zone.
pub(super) fn browser_icon_x(depth: u8) -> f32 {
    f32::from(depth) * BROWSER_INDENT_X + BROWSER_DISCLOSURE_W
}

/// Where the text of `row` starts, from the row's left edge: past the icon
/// column, which every row but a category has, so the names line up.
pub(super) fn browser_text_x(row: &BrowserRow) -> f32 {
    let icon = if matches!(row.item, BrowserItem::Category(_)) {
        0.0
    } else {
        BROWSER_ICON_W
    };
    browser_icon_x(row.depth) + icon
}

/// The button at a category row's right end, shown while the row is hovered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CategoryButton {
    /// Projects' `+`: name and make a new project folder.
    NewFolder,
    /// Templates' `+`: save the open project as a template.
    SaveTemplate,
    /// Plugins' refresh arrow: scan every plugin again. No key: it is the
    /// browser's own, as its rows are (`docs/archive/660-plugin-rescan.md`
    /// decision 8).
    Rescan,
}

impl CategoryButton {
    /// The command whose key does what a press does, for the footer hint;
    /// `None` for Rescan, which has no key.
    pub(super) fn action(self) -> Option<Action> {
        match self {
            CategoryButton::NewFolder => Some(Action::NewProjectFolder),
            CategoryButton::SaveTemplate => Some(Action::SaveAsTemplate),
            CategoryButton::Rescan => None,
        }
    }
}

/// A top-level category of the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum BrowserCategory {
    /// The projects saved most recently, from every folder.
    Recent,
    /// The project folders and their projects.
    Projects,
    /// The project templates.
    Templates,
    /// The MIDI clips in the `Clips` folder.
    Clips,
    /// The installed instrument plugins.
    Plugins,
}

impl BrowserCategory {
    /// The button at the hovered row's right end, for a row that has one:
    /// Projects' `+` makes a new folder, Templates' `+` saves the open
    /// project as a template, Plugins' refresh arrow scans every plugin
    /// again, while `rescan` (a scan has delivered and none is running;
    /// `docs/archive/660-plugin-rescan.md`). The one place a button is given its
    /// work — the press, the icon and the footer hint all read it, through
    /// `Display::browser_category_button`. While a scan runs, Plugins'
    /// arrow turns in the button's place, an indicator, not a button
    /// (`Display::browser_category_scanning`).
    pub(super) fn button(self, rescan: bool) -> Option<CategoryButton> {
        match self {
            BrowserCategory::Projects => Some(CategoryButton::NewFolder),
            BrowserCategory::Templates => Some(CategoryButton::SaveTemplate),
            BrowserCategory::Plugins => rescan.then_some(CategoryButton::Rescan),
            BrowserCategory::Recent | BrowserCategory::Clips => None,
        }
    }

    /// The category row's label.
    pub(super) fn label(self) -> &'static str {
        match self {
            BrowserCategory::Recent => "RECENT",
            BrowserCategory::Projects => "PROJECTS",
            BrowserCategory::Templates => "TEMPLATES",
            BrowserCategory::Clips => "CLIPS",
            BrowserCategory::Plugins => "PLUGINS",
        }
    }
}

/// An installed instrument plugin as the Plugins category lists it: a
/// format-free copy of the catalog entry's identity, so the tree stays pure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BrowserPlugin {
    /// Display name.
    pub(super) name: String,
    /// The format's short label (`CLAP`, `VST3`), shown dim after the name.
    pub(super) format: &'static str,
    /// Path to the plugin bundle.
    pub(super) bundle_path: PathBuf,
    /// Plugin id within the bundle.
    pub(super) plugin_id: String,
    /// Who made it, the folder it is listed in; empty for a loose plugin.
    /// [`PluginListing::new`] spells it as its folder is named, so a row's
    /// [`parent`](BrowserItem::parent) is its folder's row.
    pub(super) vendor: String,
}

/// A plugin bundle whose scan failed, as the Plugins category lists it after
/// the plugins: dim and inert, its reason in the footer while it is selected
/// (`docs/archive/660-plugin-rescan.md` decision 7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BrowserFailedPlugin {
    /// The bundle's file stem: a bundle that would not load has no class
    /// names to show.
    pub(super) name: String,
    /// The format's short label (`CLAP`, `VST3`).
    pub(super) format: &'static str,
    /// Why its scan failed.
    pub(super) failure: ScanFailure,
    /// Path to the plugin bundle: two failed rows of the same name (one per
    /// install root) are told apart by it.
    pub(super) bundle_path: PathBuf,
}

impl BrowserFailedPlugin {
    /// The dim text at the row's right end, where a plugin row shows its
    /// format: the format and that its scan failed, e.g. `VST3 · failed`.
    /// How it failed is the footer's, in plain words; the kind's own word
    /// (`threw`) is the log's.
    pub(super) fn tag(&self) -> String {
        format!("{} · failed", self.format)
    }

    /// The footer's line while the row is selected: what happened, in plain
    /// words. The technical detail (the signal, the exception, the load
    /// error) is the log's: it can run to several lines of paths and means
    /// little to someone choosing a plugin.
    pub(super) fn footer_line(&self) -> String {
        let what = match self.failure.kind {
            ScanFailureKind::Crashed => "crashed while it was being scanned",
            ScanFailureKind::Hung => "stopped responding while it was being scanned",
            ScanFailureKind::Threw => "ran into an error while loading",
            ScanFailureKind::WouldNotLoad => "could not be loaded",
        };
        format!("{} {what}. The log has the details.", self.name)
    }
}

/// What the Plugins category lists: the plugins found so far, grouped by
/// vendor, and the bundles whose scan failed. A running scan shows as the
/// Plugins row's turning arrow, not as a row (`docs/archive/660-plugin-rescan.md`
/// decision 8).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PluginListing {
    /// Each vendor's name and plugins, by name ignoring case; its plugins
    /// in the order given (`docs/archive/690-plugin-vendor-folders.md` decision 4).
    vendors: Vec<(String, Vec<BrowserPlugin>)>,
    /// The plugins naming no vendor, in the order given: listed after the
    /// folders (decision 3).
    loose: Vec<BrowserPlugin>,
    /// The failed bundles, in the order given: listed last.
    failures: Vec<BrowserFailedPlugin>,
}

/// What two vendor names are matched on: their text ignoring case, the
/// formats having trimmed it (`PluginCatalogEntry::vendor`,
/// `docs/archive/690-plugin-vendor-folders.md` decision 2).
fn vendor_key(vendor: &str) -> String {
    vendor.to_lowercase()
}

impl PluginListing {
    /// `plugins` grouped by vendor, and `failures`. The catalog already
    /// sorts each list by name, ignoring case, then format, so the same
    /// plugin as CLAP, AU and VST3 sits side by side inside its folder
    /// (`plugin_host::catalog`). A vendor's plugins share a folder however
    /// each spells its name, named by the first spelling in the order given
    /// and every plugin's [`vendor`](BrowserPlugin::vendor) set to it; every
    /// vendor gets a folder, even with one plugin
    /// (`docs/archive/690-plugin-vendor-folders.md` decisions 1–4).
    pub(super) fn new(plugins: Vec<BrowserPlugin>, failures: Vec<BrowserFailedPlugin>) -> Self {
        // By key, so the folders come out sorted ignoring case.
        let mut vendors: BTreeMap<String, (String, Vec<BrowserPlugin>)> = BTreeMap::new();
        let mut loose = Vec::new();
        for mut plugin in plugins {
            if plugin.vendor.is_empty() {
                loose.push(plugin);
                continue;
            }
            let (name, listed) = vendors
                .entry(vendor_key(&plugin.vendor))
                .or_insert_with(|| (plugin.vendor.clone(), Vec::new()));
            plugin.vendor.clone_from(name);
            listed.push(plugin);
        }
        Self {
            vendors: vendors.into_values().collect(),
            loose,
            failures,
        }
    }
}

/// One entry of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BrowserItem {
    /// A category heading, expandable like a folder.
    Category(BrowserCategory),
    /// A project folder.
    Folder(String),
    /// A `.stev` project, in `folder` (`None`: the projects root).
    Project {
        /// Its folder, `None` at the projects root.
        folder: Option<String>,
        /// The project name (file stem).
        name: String,
    },
    /// A project under Recent, in `folder` (`None`: the projects root). The
    /// same project as its [`Project`](Self::Project) row under its folder,
    /// and opens and renames as it does; Delete takes it off the list
    /// instead of deleting it. A row of its own, so the selection and the
    /// rename field tell the two apart.
    Recent {
        /// Its folder, `None` at the projects root.
        folder: Option<String>,
        /// The project name (file stem).
        name: String,
    },
    /// A `.stev` in the templates folder, by its file stem. Enter opens it
    /// as a new, untitled project; ⌘R renames it and Delete deletes it, as a
    /// project's.
    Template(String),
    /// A `.mid` in the `Clips` folder, by its file stem. Enter imports it on
    /// the selected track at the cursor; dragged out of the panel, it imports
    /// where it is dropped (`input/midi_drag.rs`).
    Clip(String),
    /// A vendor's folder under Plugins, by the vendor's name as its first
    /// plugin spells it. Expands like a project folder, but is not one: it
    /// can't be renamed, deleted, pasted into, dragged or be the default
    /// folder (`docs/archive/690-plugin-vendor-folders.md` decision 6).
    PluginVendor(String),
    /// An installed instrument plugin. Enter puts it on the selected track;
    /// dragged out of the panel, on the track it is dropped on
    /// (`input/plugin_drag.rs`).
    Plugin(BrowserPlugin),
    /// A plugin bundle whose scan failed. Inert: Enter and a double-click
    /// do nothing, and it can't be dragged.
    FailedPlugin(BrowserFailedPlugin),
    /// The row a new folder is named on: first under Projects while its
    /// name field is open (⌘⇧N, or the `+` on the Projects row). Nothing is
    /// on disk until Enter.
    NewFolder,
}

impl BrowserItem {
    /// The row Left steps out to: a project's folder (or the Projects
    /// category at the projects root), a plugin's vendor folder (or the
    /// Plugins category for a loose one), a recent project's, a folder's, a
    /// template's, a clip's or a failed plugin's category. A category has
    /// none.
    fn parent(&self) -> Option<BrowserItem> {
        match self {
            BrowserItem::Category(_) => None,
            BrowserItem::Project { folder, .. } => Some(folder.clone().map_or(
                BrowserItem::Category(BrowserCategory::Projects),
                BrowserItem::Folder,
            )),
            BrowserItem::Recent { .. } => Some(BrowserItem::Category(BrowserCategory::Recent)),
            BrowserItem::Folder(_) | BrowserItem::NewFolder => {
                Some(BrowserItem::Category(BrowserCategory::Projects))
            }
            BrowserItem::Template(_) => Some(BrowserItem::Category(BrowserCategory::Templates)),
            BrowserItem::Clip(_) => Some(BrowserItem::Category(BrowserCategory::Clips)),
            BrowserItem::Plugin(plugin) if !plugin.vendor.is_empty() => {
                Some(BrowserItem::PluginVendor(plugin.vendor.clone()))
            }
            BrowserItem::Plugin(_)
            | BrowserItem::FailedPlugin(_)
            | BrowserItem::PluginVendor(_) => Some(BrowserItem::Category(BrowserCategory::Plugins)),
        }
    }

    /// Whether `other` is this row's entry, perhaps spelled otherwise: a
    /// vendor folder of the same vendor ignoring case, or the same plugin
    /// listed under such a folder. A vendor folder is named by the first
    /// spelling in catalog order, which a plugin added by a running scan can
    /// change (`docs/archive/690-plugin-vendor-folders.md` decision 2). Any other row
    /// is its entry only when equal.
    fn is_same_entry(&self, other: &BrowserItem) -> bool {
        match (self, other) {
            (BrowserItem::PluginVendor(a), BrowserItem::PluginVendor(b)) => {
                vendor_key(a) == vendor_key(b)
            }
            (BrowserItem::Plugin(a), BrowserItem::Plugin(b)) => {
                a.format == b.format && a.bundle_path == b.bundle_path && a.plugin_id == b.plugin_id
            }
            _ => self == other,
        }
    }

    /// A project's, template's, clip's or folder's name (a file's stem) —
    /// the rows ⌘R renames and Delete deletes; `None` for anything else.
    pub(super) fn renamable_name(&self) -> Option<&str> {
        match self {
            BrowserItem::Project { name, .. }
            | BrowserItem::Recent { name, .. }
            | BrowserItem::Template(name)
            | BrowserItem::Clip(name)
            | BrowserItem::Folder(name) => Some(name),
            _ => None,
        }
    }

    /// Where a project row's project is (under its folder or Recent); `None`
    /// for any other row.
    pub(super) fn project_origin(&self) -> Option<ProjectOrigin> {
        match self {
            BrowserItem::Project { folder, name } | BrowserItem::Recent { folder, name } => {
                Some(ProjectOrigin::new(folder.as_deref(), name))
            }
            _ => None,
        }
    }

    /// The folder a project pasted with this row selected lands in
    /// (`archive/430-browser-clipboard.md`): the folder itself, a project's folder
    /// (under it or under Recent), the projects root (`Some(None)`) for the
    /// Projects category and a loose project. `None` where nothing is
    /// pasted: another category, a template, clip or plugin, the new
    /// folder's row — nothing crosses categories.
    fn paste_folder(&self) -> Option<Option<&str>> {
        match self {
            BrowserItem::Folder(name) => Some(Some(name)),
            BrowserItem::Project { folder, .. } | BrowserItem::Recent { folder, .. } => {
                Some(folder.as_deref())
            }
            BrowserItem::Category(BrowserCategory::Projects) => Some(None),
            _ => None,
        }
    }

    /// Whether this is `project`'s row, under its folder or Recent. Compared
    /// in place: the list is drawn every frame.
    fn is_project(&self, project: &ProjectOrigin) -> bool {
        match self {
            BrowserItem::Project { folder, name } | BrowserItem::Recent { folder, name } => {
                *folder == project.folder && *name == project.name
            }
            _ => false,
        }
    }

    /// The footer's line while this row is selected: a failed plugin's
    /// reason; `None` for every other row.
    fn footer_line(&self) -> Option<String> {
        match self {
            BrowserItem::FailedPlugin(failed) => Some(failed.footer_line()),
            _ => None,
        }
    }

    /// The dim text at the row's right end: a plugin's format, a failed
    /// plugin's format and `failed`; `None` for every other row.
    pub(super) fn tag(&self) -> Option<Cow<'static, str>> {
        match self {
            BrowserItem::Plugin(plugin) => Some(Cow::Borrowed(plugin.format)),
            BrowserItem::FailedPlugin(failed) => Some(Cow::Owned(failed.tag())),
            _ => None,
        }
    }

    /// Whether a press on this row can become a drag out of the panel: a
    /// clip (an import) or a plugin (onto a track). A failed plugin can't.
    pub(super) fn is_draggable(&self) -> bool {
        matches!(self, BrowserItem::Clip(_) | BrowserItem::Plugin(_))
    }

    /// Whether Delete arms a delete on this row: a project, template, clip
    /// or folder, but not a recent project, which Delete takes off the list
    /// instead ([`BrowserTree::delete_key`]).
    fn is_deletable(&self) -> bool {
        self.renamable_name().is_some() && !matches!(self, BrowserItem::Recent { .. })
    }

    /// The same project, template, clip or folder under `new_name` — what a
    /// rename leaves behind — or the folder the new folder's row made; `None`
    /// for a row ⌘R doesn't rename.
    pub(super) fn renamed(&self, new_name: String) -> Option<BrowserItem> {
        if *self == BrowserItem::NewFolder {
            return Some(BrowserItem::Folder(new_name));
        }
        let mut item = self.clone();
        let (BrowserItem::Project { name, .. }
        | BrowserItem::Recent { name, .. }
        | BrowserItem::Template(name)
        | BrowserItem::Clip(name)
        | BrowserItem::Folder(name)) = &mut item
        else {
            return None;
        };
        *name = new_name;
        Some(item)
    }
}

impl From<&ProjectOrigin> for BrowserItem {
    /// The project's row under its folder (or the projects root): the
    /// inverse of [`BrowserItem::project_origin`].
    fn from(ProjectOrigin { folder, name }: &ProjectOrigin) -> Self {
        BrowserItem::Project {
            folder: folder.clone(),
            name: name.clone(),
        }
    }
}

/// One visible row: the item and its indent depth (`0` for a category, `1`
/// for what sits directly under one, `2` inside a project or vendor folder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BrowserRow {
    /// What the row shows.
    pub(super) item: BrowserItem,
    /// Indent depth.
    pub(super) depth: u8,
}

/// What Enter (or a double-click) on the selected row asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BrowserAction {
    /// Open this project.
    OpenProject {
        /// Its folder, `None` at the projects root.
        folder: Option<String>,
        /// The project name.
        name: String,
    },
    /// Start a new project from this template (its file stem).
    OpenTemplate(String),
    /// Put this plugin on the selected track.
    LoadPlugin(BrowserPlugin),
    /// Import this clip (its file stem) on the selected track at the cursor.
    ImportClip(String),
    /// Delete this project, template, clip or folder — a folder with its
    /// projects (the confirmed second Enter).
    Delete(BrowserItem),
    /// Take this project off the Recent list, leaving its file.
    RemoveRecent(ProjectOrigin),
}

/// What [`BrowserTree::reload`] lists from disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DiskListing {
    /// Each project folder with its projects (newest first), alphabetical.
    pub(super) folders: Vec<(String, Vec<String>)>,
    /// The loose projects at the projects root, newest first.
    pub(super) root: Vec<String>,
    /// The templates in the templates folder, alphabetical.
    pub(super) templates: Vec<String>,
    /// The clips in the `Clips` folder, alphabetical.
    pub(super) clips: Vec<String>,
    /// The projects opened or saved most recently, newest first.
    pub(super) recent: Vec<ProjectOrigin>,
}

impl DiskListing {
    /// The projects in the folder `name`; `None` when there is no such
    /// folder.
    fn folder_projects(&self, name: &str) -> Option<&[String]> {
        self.folders
            .iter()
            .find(|(folder, _)| folder == name)
            .map(|(_, projects)| projects.as_slice())
    }
}

/// The tree: what is on disk (refreshed whenever the panel is shown and
/// after a delete), the plugins (refreshed as the catalog scan reports),
/// which categories and folders are expanded and which row is selected.
/// Expansion and selection survive a refresh and hiding the panel; neither is
/// persisted. Every category but Clips and Plugins (the long ones) starts expanded,
/// every folder (project or vendor) collapsed.
pub(super) struct BrowserTree {
    /// The projects and clips.
    disk: DiskListing,
    /// The Plugins category's contents; `None` leaves the category out (no
    /// plugin host).
    plugins: Option<PluginListing>,
    /// The collapsed categories.
    collapsed: HashSet<BrowserCategory>,
    /// Names of the expanded folders.
    expanded: HashSet<String>,
    /// The expanded vendor folders, by [`vendor_key`]: apart from
    /// `expanded`, so a project folder and a vendor of the same name never
    /// open together. Never pruned: a folder whose plugins leave the list
    /// and come back opens as it was, and the set holds no more than the
    /// folders someone opened (`docs/archive/690-plugin-vendor-folders.md`
    /// decision 5).
    expanded_vendors: HashSet<String>,
    /// The visible rows, derived from the fields above by
    /// [`rebuild_rows`](Self::rebuild_rows) whenever one of them changes —
    /// read every frame, so not rebuilt per read.
    rows: Vec<BrowserRow>,
    /// Where each of `rows` starts in the list, then the list's height
    /// ([`browser_row_tops`]): set with `rows`, so the two never disagree.
    row_tops: Vec<f32>,
    /// The selected item, `None` until something is selected.
    selected: Option<BrowserItem>,
    /// When the selected project, template, clip or folder was armed to be
    /// deleted, while it awaits its confirm (the second Enter): the footer
    /// shows the newer of its question and a passing message. Any selection
    /// change disarms it.
    pub(super) delete_armed: Option<Instant>,
    /// Whether the [`NewFolder`](BrowserItem::NewFolder) row is listed: while
    /// its name field is open. Set and cleared with the field only
    /// (`open_new_folder_field`, `close_browser_rename`), so the two never
    /// disagree.
    new_folder: bool,
}

impl Default for BrowserTree {
    fn default() -> Self {
        Self {
            disk: DiskListing::default(),
            plugins: None,
            collapsed: HashSet::from([BrowserCategory::Clips, BrowserCategory::Plugins]),
            expanded: HashSet::new(),
            expanded_vendors: HashSet::new(),
            rows: Vec::new(),
            row_tops: browser_row_tops(&[]),
            selected: None,
            delete_armed: None,
            new_folder: false,
        }
    }
}

/// Whether a click on a folder or category row toggles it: a press on its
/// disclosure triangle, or a double-click on the rest of the row. Not the
/// double-click on the triangle: its second press has toggled already, so
/// two quick clicks there open and close it as two slow ones do.
fn click_toggles(double: bool, on_disclosure: bool) -> bool {
    double != on_disclosure
}

/// Puts `key` in `set` (`member`) or takes it out; whether that changed it.
fn set_member<T: Eq + Hash>(set: &mut HashSet<T>, key: T, member: bool) -> bool {
    if member {
        set.insert(key)
    } else {
        set.remove(&key)
    }
}

/// Appends `projects`, in `folder` (`None`: the projects root), as rows at
/// `depth`.
fn push_project_rows(
    rows: &mut Vec<BrowserRow>,
    folder: Option<&str>,
    projects: &[String],
    depth: u8,
) {
    let folder = folder.map(str::to_owned);
    rows.extend(projects.iter().map(|name| BrowserRow {
        item: BrowserItem::Project {
            folder: folder.clone(),
            name: name.clone(),
        },
        depth,
    }));
}

/// The row to select in place of `rows[idx]` once it is gone, as list views
/// do after a delete: the next row with the same parent
/// ([`BrowserItem::parent`], the row Left steps out to), else the previous
/// one, else the parent itself, the first of them that is still `listed`.
/// The categories count as siblings of each other.
fn group_neighbour(
    rows: &[BrowserRow],
    idx: usize,
    listed: impl Fn(&BrowserItem) -> bool,
) -> Option<BrowserItem> {
    let parent = rows[idx].item.parent();
    let sibling = |row: &&BrowserRow| row.item.parent() == parent && listed(&row.item);
    rows[idx + 1..]
        .iter()
        .find(sibling)
        .or_else(|| rows[..idx].iter().rev().find(sibling))
        .map(|row| row.item.clone())
        .or_else(|| parent.filter(|item| listed(item)))
}

impl BrowserTree {
    /// Replaces what the tree lists, keeping expansion and selection. A
    /// selected item that is gone hands the selection to a neighbour in its
    /// own group ([`relist`](Self::relist)), so a delete lands on the next
    /// row, or the one above when it was the last.
    pub(super) fn reload(&mut self, disk: DiskListing) {
        self.disk = disk;
        self.expanded
            .retain(|name| self.disk.folder_projects(name).is_some());
        self.delete_armed = None;
        self.relist();
    }

    /// Replaces the Plugins category's contents (`None`: no category),
    /// keeping the selection like [`reload`](Self::reload).
    pub(super) fn set_plugins(&mut self, plugins: Option<PluginListing>) {
        if self.plugins == plugins {
            return;
        }
        self.plugins = plugins;
        self.relist();
    }

    /// Rebuilds the rows after what they list changed. A selected item that
    /// is gone follows its entry when it is listed under another spelling (a
    /// vendor folder renamed by a plugin the scan added, and the plugins in
    /// it, [`BrowserItem::is_same_entry`]); else it hands the selection to a
    /// neighbour in its own group ([`group_neighbour`]), so a delete never
    /// lands in the next category; else (its parent gone with it) to the row
    /// now at its old index (clamped).
    fn relist(&mut self) {
        let old_rows = std::mem::take(&mut self.rows);
        self.rebuild_rows();
        let Some(selected) = self.selected.as_ref().filter(|sel| !self.is_listed(sel)) else {
            return;
        };
        let old_index = old_rows.iter().position(|row| &row.item == selected);
        self.selected = self
            .rows
            .iter()
            .find(|row| row.item.is_same_entry(selected))
            .map(|row| row.item.clone())
            .or_else(|| group_neighbour(&old_rows, old_index?, |item| self.is_listed(item)))
            .or_else(|| {
                let row = self.rows.get(old_index?).or(self.rows.last())?;
                Some(row.item.clone())
            });
    }

    /// Re-derives [`rows`](Self::rows). Under **Recent** (when expanded):
    /// the recent projects, newest first. Under **Projects** (when expanded):
    /// the new folder's row while it is named, then each folder, followed (when expanded) by its projects newest first;
    /// then the projects root's loose projects. Under **Templates** (when
    /// expanded): the templates. Under **Clips** (when
    /// expanded): the clips. Under **Plugins** (when listed and expanded):
    /// each vendor's folder, followed (when expanded) by its plugins; then
    /// the plugins naming no vendor; then the failed ones.
    fn rebuild_rows(&mut self) {
        let mut rows = vec![BrowserRow {
            item: BrowserItem::Category(BrowserCategory::Recent),
            depth: 0,
        }];
        if self.is_category_expanded(BrowserCategory::Recent) {
            rows.extend(self.disk.recent.iter().map(|project| BrowserRow {
                item: BrowserItem::Recent {
                    folder: project.folder.clone(),
                    name: project.name.clone(),
                },
                depth: 1,
            }));
        }
        rows.push(BrowserRow {
            item: BrowserItem::Category(BrowserCategory::Projects),
            depth: 0,
        });
        if self.is_category_expanded(BrowserCategory::Projects) {
            if self.new_folder {
                rows.push(BrowserRow {
                    item: BrowserItem::NewFolder,
                    depth: 1,
                });
            }
            for (name, projects) in &self.disk.folders {
                rows.push(BrowserRow {
                    item: BrowserItem::Folder(name.clone()),
                    depth: 1,
                });
                if self.expanded.contains(name) {
                    push_project_rows(&mut rows, Some(name), projects, 2);
                }
            }
            push_project_rows(&mut rows, None, &self.disk.root, 1);
        }
        self.push_flat_category(
            &mut rows,
            BrowserCategory::Templates,
            &self.disk.templates,
            BrowserItem::Template,
        );
        self.push_flat_category(
            &mut rows,
            BrowserCategory::Clips,
            &self.disk.clips,
            BrowserItem::Clip,
        );
        if let Some(listing) = &self.plugins {
            rows.push(BrowserRow {
                item: BrowserItem::Category(BrowserCategory::Plugins),
                depth: 0,
            });
            if self.is_category_expanded(BrowserCategory::Plugins) {
                for (vendor, plugins) in &listing.vendors {
                    rows.push(BrowserRow {
                        item: BrowserItem::PluginVendor(vendor.clone()),
                        depth: 1,
                    });
                    if self.expanded_vendors.contains(&vendor_key(vendor)) {
                        rows.extend(plugins.iter().map(|plugin| BrowserRow {
                            item: BrowserItem::Plugin(plugin.clone()),
                            depth: 2,
                        }));
                    }
                }
                let loose = listing.loose.iter().cloned().map(BrowserItem::Plugin);
                let failures = listing
                    .failures
                    .iter()
                    .cloned()
                    .map(BrowserItem::FailedPlugin);
                rows.extend(
                    loose
                        .chain(failures)
                        .map(|item| BrowserRow { item, depth: 1 }),
                );
            }
        }
        self.row_tops = browser_row_tops(&rows);
        self.rows = rows;
    }

    /// Appends `category`'s row and, when it is expanded, one row per name
    /// under it, made by `item`.
    fn push_flat_category(
        &self,
        rows: &mut Vec<BrowserRow>,
        category: BrowserCategory,
        names: &[String],
        item: fn(String) -> BrowserItem,
    ) {
        rows.push(BrowserRow {
            item: BrowserItem::Category(category),
            depth: 0,
        });
        if self.is_category_expanded(category) {
            rows.extend(names.iter().map(|name| BrowserRow {
                item: item(name.clone()),
                depth: 1,
            }));
        }
    }

    /// The visible rows, top to bottom.
    pub(super) fn rows(&self) -> &[BrowserRow] {
        &self.rows
    }

    /// Where each visible row starts in the list's content, then the
    /// content's height ([`browser_row_tops`]).
    pub(super) fn row_tops(&self) -> &[f32] {
        &self.row_tops
    }

    /// Whether `item` is one of the visible rows.
    fn is_listed(&self, item: &BrowserItem) -> bool {
        self.rows.iter().any(|row| &row.item == item)
    }

    /// The selected item.
    pub(super) fn selected(&self) -> Option<&BrowserItem> {
        self.selected.as_ref()
    }

    /// The selected row's index in [`rows`](Self::rows).
    pub(super) fn selected_index(&self) -> Option<usize> {
        self.index_of(self.selected.as_ref()?)
    }

    /// `item`'s index in [`rows`](Self::rows), when it is listed.
    pub(super) fn index_of(&self, item: &BrowserItem) -> Option<usize> {
        self.rows.iter().position(|row| &row.item == item)
    }

    /// Whether `folder` is expanded.
    fn is_expanded(&self, folder: &str) -> bool {
        self.expanded.contains(folder)
    }

    /// Whether `category` is expanded.
    fn is_category_expanded(&self, category: BrowserCategory) -> bool {
        !self.collapsed.contains(&category)
    }

    /// Whether `item` is an expanded folder or category; `None` for a row
    /// that doesn't expand.
    pub(super) fn item_expanded(&self, item: &BrowserItem) -> Option<bool> {
        match item {
            BrowserItem::Category(category) => Some(self.is_category_expanded(*category)),
            BrowserItem::Folder(name) => Some(self.is_expanded(name)),
            BrowserItem::PluginVendor(vendor) => {
                Some(self.expanded_vendors.contains(&vendor_key(vendor)))
            }
            _ => None,
        }
    }

    /// Expands or collapses `item`, a project or vendor folder or a
    /// category; anything else is left alone.
    fn set_item_expanded(&mut self, item: &BrowserItem, expanded: bool) {
        let changed = match item {
            BrowserItem::Category(category) => {
                set_member(&mut self.collapsed, *category, !expanded)
            }
            BrowserItem::Folder(name) => set_member(&mut self.expanded, name.clone(), expanded),
            BrowserItem::PluginVendor(vendor) => {
                set_member(&mut self.expanded_vendors, vendor_key(vendor), expanded)
            }
            _ => false,
        };
        if changed {
            self.rebuild_rows();
        }
    }

    /// Lists the [`NewFolder`](BrowserItem::NewFolder) row first under
    /// Projects, expanding the category, or takes it away. The selection
    /// stays where it is.
    pub(super) fn set_new_folder(&mut self, shown: bool) {
        if shown {
            self.set_item_expanded(&BrowserItem::Category(BrowserCategory::Projects), true);
        }
        if self.new_folder != shown {
            self.new_folder = shown;
            self.rebuild_rows();
        }
    }

    /// Keeps a renamed folder's expansion under its new name — before the
    /// [`reload`](Self::reload) that lists it, which forgets the old one.
    pub(super) fn carry_folder_expansion(&mut self, old: &str, new: &str) {
        if self.expanded.remove(old) {
            self.expanded.insert(new.to_owned());
        }
    }

    /// What an armed delete asks of the selected row, in the footer (its
    /// width no matter how narrow the panel): a folder says how many
    /// projects go with it. `None` with no delete armed.
    pub(super) fn delete_prompt(&self) -> Option<String> {
        self.delete_armed?;
        let item = self.selected.as_ref()?;
        let name = item.renamable_name()?;
        let what = match item {
            BrowserItem::Folder(_) => {
                let count = self.disk.folder_projects(name).map_or(0, <[_]>::len);
                match count {
                    0 => name.to_owned(),
                    1 => format!("{name} and its project"),
                    n => format!("{name} and its {n} projects"),
                }
            }
            _ => name.to_owned(),
        };
        Some(format!("Delete {what}? Enter deletes, Esc cancels"))
    }

    /// The footer's line for the selected row, which only a failed plugin
    /// has: its name, how its scan failed and why.
    pub(super) fn selected_footer_line(&self) -> Option<String> {
        self.selected.as_ref()?.footer_line()
    }

    /// Selects `item` and disarms a pending delete.
    pub(super) fn select(&mut self, item: BrowserItem) {
        self.selected = Some(item);
        self.delete_armed = None;
    }

    /// Selects `project`'s row under its folder, expanding the folder (and
    /// the Projects category) to show it: where a pasted project is.
    pub(super) fn reveal_project(&mut self, project: &ProjectOrigin) {
        self.set_item_expanded(&BrowserItem::Category(BrowserCategory::Projects), true);
        if let Some(folder) = &project.folder {
            self.set_item_expanded(&BrowserItem::Folder(folder.clone()), true);
        }
        self.select(project.into());
    }

    /// The first time the panel shows (nothing selected yet): with no saved
    /// project open (an untitled one, as at launch), selects the first
    /// recent project; with one open (`open`), its row under Recent when
    /// listed there. Else the open project if it is listed — expanding its
    /// folder to show it — else the default folder, else the first row. A
    /// folder with no open project in it stays collapsed.
    pub(super) fn select_initial(
        &mut self,
        open: Option<&ProjectOrigin>,
        default_folder: Option<&str>,
    ) {
        if self.selected.is_some() {
            return;
        }
        let recent = match open {
            None => self.disk.recent.first(),
            Some(open) => Some(open),
        }
        .map(|ProjectOrigin { folder, name }| BrowserItem::Recent {
            folder: folder.clone(),
            name: name.clone(),
        })
        .filter(|item| self.is_listed(item));
        if let Some(item) = recent {
            self.selected = Some(item);
            return;
        }
        if let Some(ProjectOrigin {
            folder: Some(folder),
            name,
        }) = open
            && self
                .disk
                .folder_projects(folder)
                .is_some_and(|projects| projects.iter().any(|p| p == name))
        {
            self.set_item_expanded(&BrowserItem::Folder(folder.clone()), true);
        }
        let open = open.map(BrowserItem::from);
        let folder = default_folder.map(|f| BrowserItem::Folder(f.to_owned()));
        self.selected = [open, folder]
            .into_iter()
            .flatten()
            .find(|item| self.is_listed(item))
            .or_else(|| self.rows.first().map(|row| row.item.clone()));
    }

    /// Moves the selection `delta` rows, clamped to the list; with nothing
    /// selected, selects the first row.
    pub(super) fn move_selection(&mut self, delta: i32) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let idx = match self.selected_index() {
            Some(idx) => (idx as i64 + delta as i64).clamp(0, last as i64) as usize,
            None => 0,
        };
        self.select(self.rows[idx].item.clone());
    }

    /// Right: expands a collapsed folder or category, or steps into an
    /// expanded one's first entry. Nothing on any other row.
    pub(super) fn expand(&mut self) {
        let Some(item) = self.selected.clone() else {
            return;
        };
        match self.item_expanded(&item) {
            Some(true) => self.move_selection(1),
            Some(false) => self.set_item_expanded(&item, true),
            None => {}
        }
    }

    /// Left: collapses an expanded folder or category; on anything else,
    /// selects the row it sits under.
    pub(super) fn collapse(&mut self) {
        let Some(item) = self.selected.clone() else {
            return;
        };
        if self.item_expanded(&item) == Some(true) {
            self.set_item_expanded(&item, false);
        } else if let Some(parent) = item.parent() {
            self.select(parent);
        }
    }

    /// Expands or collapses `item`, a folder or a category (a click on its
    /// disclosure triangle).
    pub(super) fn toggle(&mut self, item: &BrowserItem) {
        if let Some(expanded) = self.item_expanded(item) {
            self.set_item_expanded(item, !expanded);
        }
    }

    /// Enter: confirms a pending delete (a project, template, clip or
    /// folder); else opens the selected project or template, expands/collapses
    /// the selected folder or category, imports the selected clip, puts the
    /// selected plugin on the selected track or rescans the plugins.
    /// A folder is never made the default here: Save As starts in the
    /// default folder, whatever is selected (`ProjectViewState`).
    pub(super) fn activate(&mut self) -> Option<BrowserAction> {
        let armed = self.delete_armed.take().is_some();
        let item = self.selected.clone()?;
        if armed && item.is_deletable() {
            return Some(BrowserAction::Delete(item));
        }
        match item {
            BrowserItem::Category(_) | BrowserItem::Folder(_) | BrowserItem::PluginVendor(_) => {
                self.toggle(&item);
                None
            }
            BrowserItem::Plugin(plugin) => Some(BrowserAction::LoadPlugin(plugin)),
            BrowserItem::FailedPlugin(_) | BrowserItem::NewFolder => None,
            BrowserItem::Project { folder, name } | BrowserItem::Recent { folder, name } => {
                Some(BrowserAction::OpenProject { folder, name })
            }
            BrowserItem::Template(name) => Some(BrowserAction::OpenTemplate(name)),
            BrowserItem::Clip(name) => Some(BrowserAction::ImportClip(name)),
        }
    }

    /// Delete/Backspace: takes a selected recent project off the list at
    /// once — nothing on disk changes, and opening it again brings it back —
    /// else arms the delete confirm ([`arm_delete`](Self::arm_delete)).
    pub(super) fn delete_key(&mut self) -> Option<BrowserAction> {
        if let Some(BrowserItem::Recent { folder, name }) = &self.selected {
            return Some(BrowserAction::RemoveRecent(ProjectOrigin::new(
                folder.as_deref(),
                name,
            )));
        }
        self.arm_delete();
        None
    }

    /// Arms the delete confirm on a selected project, template, clip or
    /// folder (not a recent project).
    fn arm_delete(&mut self) {
        self.delete_armed = self
            .selected
            .as_ref()
            .is_some_and(BrowserItem::is_deletable)
            .then(Instant::now);
    }
}

/// The browser list's scroll (points) after scrolling so the row starting
/// `top` into the list's content ([`browser_row_tops`]) is wholly on screen,
/// moving `scroll` as little as possible; the list is `list_h` points tall. A
/// list shorter than a row shows the row's top.
pub(super) fn browser_scroll_to_show(scroll: f32, top: f32, list_h: f32) -> f32 {
    if top < scroll {
        top
    } else if top + BROWSER_ROW_H > scroll + list_h {
        (top + BROWSER_ROW_H - list_h).min(top)
    } else {
        scroll
    }
}

/// The first visible row after scrolling so the row `selected` is on screen,
/// moving `scroll` as little as possible; `visible` rows fit.
pub(super) fn scroll_to_show(scroll: usize, selected: usize, visible: usize) -> usize {
    let visible = visible.max(1);
    if selected < scroll {
        selected
    } else if selected >= scroll + visible {
        selected + 1 - visible
    } else {
        scroll
    }
}

/// The panel's view-local state, grouped out of [`Display`] as
/// `Display::browser`.
#[derive(Default)]
pub(super) struct BrowserPanel {
    /// Shown or hidden. Hidden at startup.
    pub(super) visible: bool,
    /// The width while shown, in points ([`clamp_browser_width`]), kept in
    /// `settings.json` once its edge is dragged.
    pub(super) width: f32,
    /// While the right edge is dragged: the pointer's offset from the edge
    /// at the press, so the edge doesn't jump to the pointer.
    pub(super) resize_grab: Option<f32>,
    /// The tree.
    pub(super) tree: BrowserTree,
    /// How far the list is scrolled, in points: a float, so trackpad deltas
    /// move it smoothly and small ones add up rather than round away.
    pub(super) scroll: f32,
    /// A draggable row the primary button went down on — a Clips or a
    /// Plugins row — `Some` until the release: dragged out of the panel, it
    /// becomes the import drag (`GestureState::midi_drag`) or the plugin
    /// drag (`GestureState::plugin_drag`).
    pub(super) press: Option<BrowserPress>,
    /// The open rename field (⌘R on a project, template, clip or folder
    /// row), see `fields/browser_rename.rs`.
    pub(super) rename: Option<BrowserRename>,
    /// The project ⌘C copied or ⌘X cut, which ⌘V pastes into the selected
    /// folder (`archive/430-browser-clipboard.md`): the browser's own, apart from
    /// the clip and note clipboards and the system's, and gone with the
    /// session.
    pub(super) clipboard: Option<BrowserClipboard>,
}

/// What the browser's clipboard holds: a project, copied or cut.
#[derive(Clone)]
pub(super) struct BrowserClipboard {
    /// The project, where it is now: it follows every library change
    /// (`Display::library_changed`).
    pub(super) project: ProjectOrigin,
    /// Cut (⌘X): the paste moves it, and its rows are drawn dimmed until
    /// then. Copied (⌘C): the paste copies it, unless it is ⌥⌘V.
    pub(super) cut: bool,
}

impl BrowserPanel {
    /// The project a pending cut holds, its rows drawn dimmed.
    pub(super) fn cut_project(&self) -> Option<&ProjectOrigin> {
        self.clipboard
            .as_ref()
            .filter(|clipboard| clipboard.cut)
            .map(|clipboard| &clipboard.project)
    }

    /// Whether `item` is a row of the project a pending cut holds.
    pub(super) fn is_cut(&self, item: &BrowserItem) -> bool {
        self.cut_project()
            .is_some_and(|project| item.is_project(project))
    }
}

/// A draggable browser row under the held primary button, before it leaves
/// the panel.
pub(super) struct BrowserPress {
    /// The pressed row.
    pub(super) item: BrowserItem,
    /// Canvas-space press point.
    pub(super) origin: (f32, f32),
    /// Latched once the pointer has moved `DRAG_THRESHOLD_PX` off `origin`:
    /// the press is a drag from then on, and the pointer shows the closed
    /// hand while it is still over the panel — a plain click never does.
    pub(super) dragging: bool,
}

impl BrowserPress {
    /// What a press on `item` at `origin` leaves held: a drag about to start,
    /// on a draggable row. `None` for a double-click (`double`), which has
    /// acted on the row: loading a plugin can block the thread for seconds
    /// with the button still down, and a drag left held would then start from
    /// the pointer's move meanwhile and drop the plugin on a second track.
    fn on_row(item: &BrowserItem, origin: (f32, f32), double: bool) -> Option<Self> {
        (!double && item.is_draggable()).then(|| Self {
            item: item.clone(),
            origin,
            dragging: false,
        })
    }
}

impl Display {
    /// The panel's width this frame: its [`width`](BrowserPanel::width)
    /// while shown, else `0`.
    pub(super) fn browser_width(&self) -> f32 {
        if self.browser.visible {
            self.browser.width
        } else {
            0.0
        }
    }

    /// Whether canvas-space `(x, y)` is on the shown panel's right edge (at
    /// canvas x `0`), where a press drags its width.
    pub(super) fn is_on_browser_edge(&self, x: f32, y: f32) -> bool {
        self.browser.visible && x.abs() <= BROWSER_EDGE_GRAB_X && y < self.footer_top()
    }

    /// Whether the pointer is on the panel's edge or dragging it — the
    /// resize arrows.
    pub(super) fn is_pointer_on_browser_edge(&self) -> bool {
        self.browser.resize_grab.is_some()
            || self
                .hover_pointer()
                .is_some_and(|p| self.is_on_browser_edge(p.x, p.y))
    }

    /// The edge drag with the pointer at window-space x `window_x` (not
    /// canvas space, which shifts as the panel's width changes under it).
    /// `resize_grab` is the press's canvas x, which is its offset from the
    /// edge.
    pub(super) fn extend_browser_resize(&mut self, window_x: f32) {
        if let Some(grab) = self.browser.resize_grab {
            self.browser.width = clamp_browser_width(window_x - grab);
        }
    }

    /// Releases the edge drag, keeping the width in `settings.json`.
    pub(super) fn finish_browser_resize(&mut self) {
        if self.browser.resize_grab.take().is_some() {
            let width = self.browser.width;
            update_settings("browser width", |settings| {
                settings.browser_width = width;
            });
        }
    }

    /// The canvas: the window less the panel's width, in canvas space (its
    /// left edge at the window's — the canvas is drawn shifted right by the
    /// panel's width).
    pub(super) fn sync_canvas_rect(&mut self, window: Rect) {
        let mut canvas = window;
        canvas.max.x -= self.browser_width();
        self.render.canvas_rect = canvas;
    }

    /// The pointer in canvas space, as this frame's `InputPoller::poll` saw
    /// it (the shift lives there only), for the view under any modal:
    /// `None` with no pointer over the window, or while a modal is up and
    /// has the pointer itself ([`modal_pointer`](Self::modal_pointer)), so
    /// nothing under it hovers.
    pub(super) fn canvas_pointer(&self) -> Option<Pos2> {
        self.modal_pointer().filter(|_| !self.modal_up())
    }

    /// The pointer for a hover — a control lit, its pointing hand, its footer
    /// hint: [`canvas_pointer`](Self::canvas_pointer), or `None` while a press
    /// in a pane is held (`GestureState::press_pane`). The drag owns the
    /// pointer, so nothing it passes over lights up or offers a click
    /// (`refresh_hovers` holds the hovers set on a move the same way).
    pub(super) fn hover_pointer(&self) -> Option<Pos2> {
        self.canvas_pointer()
            .filter(|_| self.gesture.press_pane.is_none())
    }

    /// The pointer in canvas space whether or not a modal is up — for the
    /// modals' own hover tests.
    pub(super) fn modal_pointer(&self) -> Option<Pos2> {
        self.input_poller.pointer_pos()
    }

    /// Whether canvas-space `(x, y)` is on the footer's panel toggle.
    pub(super) fn is_on_browser_toggle(&self, x: f32, y: f32) -> bool {
        browser_toggle_rect(self.footer_rect()).contains(pos2(x, y))
    }

    /// Whether the pointer is on the panel toggle — its hover wash and
    /// pointing hand.
    pub(super) fn is_pointer_on_browser_toggle(&self) -> bool {
        self.hover_pointer()
            .is_some_and(|p| self.is_on_browser_toggle(p.x, p.y))
    }

    /// The row under the pointer — its hover wash — while nothing else owns
    /// the pointer: no edge drag or row drag, and not on the
    /// edge, whose resize arrows say a press drags rather than selects.
    pub(super) fn hovered_browser_row(&self) -> Option<usize> {
        let p = self.hover_pointer()?;
        let free = self.browser.resize_grab.is_none()
            && !self
                .browser
                .press
                .as_ref()
                .is_some_and(|press| press.dragging);
        (free
            && self.is_over_browser(p.x, p.y)
            && p.y < self.browser_list_bottom()
            && !self.is_on_browser_edge(p.x, p.y))
        .then(|| browser_row_at(self.browser.tree.row_tops(), p.y, self.browser.scroll))
        .flatten()
    }

    /// Whether canvas-space `(x, y)` is over the panel: left of the canvas
    /// and above the footer, which runs under it.
    pub(super) fn is_over_browser(&self, x: f32, y: f32) -> bool {
        x < 0.0 && y < self.footer_top()
    }

    /// Where the list stops: `BROWSER_LIST_PAD_Y` short of the footer, so a
    /// part-scrolled last row is clipped clear of its edge.
    pub(super) fn browser_list_bottom(&self) -> f32 {
        self.footer_top() - BROWSER_LIST_PAD_Y
    }

    /// The height of the panel's list this frame, in points.
    pub(super) fn browser_list_h(&self) -> f32 {
        self.browser_list_bottom() - self.render.canvas_rect.min.y - BROWSER_LIST_PAD_Y
    }

    /// The furthest the list scrolls: its last row's bottom at the list's.
    fn browser_max_scroll(&self) -> f32 {
        let content_h = self.browser.tree.row_tops().last().copied().unwrap_or(0.0);
        content_h - self.browser_list_h()
    }

    /// Re-lists the Plugins category from the plugin catalog — on showing
    /// the panel, whenever the background scan reports, and as a rescan
    /// starts.
    pub(super) fn sync_browser_plugins(&mut self) {
        let listing = Some(PluginListing::new(
            self.plugin_catalog()
                .iter()
                .map(|entry| BrowserPlugin {
                    name: entry.name.clone(),
                    format: entry.format.label(),
                    bundle_path: entry.bundle_path.clone(),
                    plugin_id: entry.plugin_id.clone(),
                    vendor: entry.vendor.clone(),
                })
                .collect(),
            self.plugin_scan_failures()
                .iter()
                .map(|failed| BrowserFailedPlugin {
                    name: failed.name(),
                    format: failed.format.label(),
                    failure: failed.failure.clone(),
                    bundle_path: failed.bundle_path.clone(),
                })
                .collect(),
        ));
        self.browser.tree.set_plugins(listing);
    }

    /// Re-reads the recent projects, projects, templates and clips from disk.
    pub(super) fn reload_browser(&mut self) {
        let folders = list_project_folders()
            .into_iter()
            .map(|name| {
                let projects = list_projects(Some(&name));
                (name, projects)
            })
            .collect();
        self.browser.tree.reload(DiskListing {
            folders,
            root: list_projects(None),
            templates: list_templates(),
            clips: list_clips(),
            recent: recent_projects(),
        });
        // A cut whose file has gone (deleted or moved in Finder) has nothing
        // left to move.
        if self
            .browser
            .cut_project()
            .is_some_and(|cut| !project_exists(cut.folder.as_deref(), &cut.name))
        {
            self.browser.clipboard = None;
        }
    }

    /// Shows the panel with the keyboard (`⌘⌥B` on a hidden panel, `⌘O`),
    /// re-reading the tree from disk.
    pub(super) fn show_browser(&mut self) {
        self.reload_browser();
        self.sync_browser_plugins();
        self.browser
            .tree
            .select_initial(self.project.open(), self.project.default_folder.as_deref());
        self.browser.visible = true;
        self.key_focus = KeyFocus::Browser;
        self.scroll_browser_to_selection();
    }

    /// `⌘⌥B`: shows and focuses a hidden panel, hides a shown one.
    pub(super) fn toggle_browser(&mut self) {
        if self.browser.visible {
            self.hide_browser();
        } else {
            self.show_browser();
        }
    }

    /// `⌘O`: hides the panel when it already has the keyboard, else shows
    /// and focuses it — so a shown panel the canvas has the keyboard from
    /// is focused, not hidden.
    pub(super) fn open_or_hide_browser(&mut self) {
        if self.browser.visible && self.key_focus == KeyFocus::Browser {
            self.hide_browser();
        } else {
            self.show_browser();
        }
    }

    /// Hides the panel, handing its keyboard back to the view underneath
    /// and disarming a pending delete.
    fn hide_browser(&mut self) {
        self.browser.visible = false;
        self.leave_browser();
    }

    /// Gives the keyboard to the focused pane, disarming a pending delete:
    /// one left behind must not fire on a later Enter, once ⌘O brings the
    /// keyboard back. Every way out of the panel's keyboard goes through
    /// here.
    pub(super) fn leave_browser(&mut self) {
        self.browser.tree.delete_armed = None;
        self.key_focus = KeyFocus::Pane;
    }

    /// Keeps the selected row on screen after a keyboard move.
    pub(super) fn scroll_browser_to_selection(&mut self) {
        match self.browser.tree.selected_index() {
            Some(selected) => self.scroll_browser_to_row(selected),
            None => self.clamp_browser_scroll(),
        }
    }

    /// Scrolls the list as little as needed to show row `idx` whole.
    pub(super) fn scroll_browser_to_row(&mut self, idx: usize) {
        let Some(&top) = self.browser.tree.row_tops().get(idx) else {
            return self.clamp_browser_scroll();
        };
        self.browser.scroll =
            browser_scroll_to_show(self.browser.scroll, top, self.browser_list_h());
        self.clamp_browser_scroll();
    }

    /// Keeps the scroll within the rows: a collapse can leave the list
    /// scrolled past its new end.
    fn clamp_browser_scroll(&mut self) {
        self.browser.scroll = self.browser.scroll.min(self.browser_max_scroll()).max(0.0);
    }

    /// Row `item`'s index and rect, in window space (the panel isn't
    /// shifted), while the panel shows and the row is wholly in the list —
    /// where something drawn over it, unclipped, may go.
    pub(super) fn browser_visible_row(&self, item: &BrowserItem) -> Option<(usize, Rect)> {
        if !self.browser.visible {
            return None;
        }
        let idx = self.browser.tree.index_of(item)?;
        let row = browser_row_rect(
            self.render.canvas_rect.min,
            self.browser.width,
            *self.browser.tree.row_tops().get(idx)?,
            self.browser.scroll,
        );
        let list_top = self.render.canvas_rect.min.y + BROWSER_LIST_PAD_Y;
        (row.min.y >= list_top && row.max.y <= self.browser_list_bottom()).then_some((idx, row))
    }

    /// The button on `category`'s row, in window space. `None` while the
    /// row isn't wholly on screen.
    pub(super) fn browser_category_button_rect(&self, category: BrowserCategory) -> Option<Rect> {
        self.browser_visible_row(&BrowserItem::Category(category))
            .map(|(_, row)| category_button_rect(row))
    }

    /// Whether `category`'s row turns its refresh arrow, in place of its
    /// button: the Plugins row while a plugin scan runs.
    pub(super) fn browser_category_scanning(&self, category: BrowserCategory) -> bool {
        category == BrowserCategory::Plugins && self.plugin_catalog_scanning()
    }

    /// The button `category`'s row shows now, if any
    /// ([`BrowserCategory::button`]).
    pub(super) fn browser_category_button(
        &self,
        category: BrowserCategory,
    ) -> Option<CategoryButton> {
        category.button(self.plugin_rescan_available())
    }

    /// The category row button canvas-space `(x, y)` is on, if any, with
    /// its category.
    fn browser_category_button_at(
        &self,
        x: f32,
        y: f32,
    ) -> Option<(BrowserCategory, CategoryButton)> {
        let BrowserItem::Category(category) = self
            .browser
            .tree
            .rows()
            .get(browser_row_at(
                self.browser.tree.row_tops(),
                y,
                self.browser.scroll,
            )?)?
            .item
        else {
            return None;
        };
        let button = self.browser_category_button(category)?;
        self.browser_category_button_rect(category)
            .is_some_and(|rect| {
                rect.translate(vec2(-self.browser_width(), 0.0))
                    .contains(pos2(x, y))
            })
            .then_some((category, button))
    }

    /// The category row button the pointer is on, with its category — the
    /// button shows while its row is hovered only (that row is the one
    /// under the pointer), its wash and pointing hand then.
    pub(super) fn browser_category_button_under_pointer(
        &self,
    ) -> Option<(BrowserCategory, CategoryButton)> {
        self.hovered_browser_row()?;
        let pointer = self.hover_pointer()?;
        self.browser_category_button_at(pointer.x, pointer.y)
    }

    /// Scrolls the list by a wheel / two-finger delta (points, positive =
    /// content moves down), clamped to the rows.
    pub(super) fn scroll_browser(&mut self, delta_y: f32) {
        self.browser.scroll =
            scrolled_offset(self.browser.scroll, delta_y, self.browser_max_scroll());
    }

    /// A key press while the panel has the keyboard. Returns `true` when the
    /// panel consumed it; everything else falls through to the view
    /// underneath. Every arrow is consumed, whatever its modifiers, so the
    /// arrows never act on two panes at once. Plain Tab gives the keyboard
    /// back to the focused pane — and only that: the pane focus stays where
    /// it was, so done-with-the-browser is one press. The clipboard chords
    /// are the panel's too, whatever their modifiers, and keep the keyboard
    /// here: ⌘C copies the selected project, ⌘V pastes it
    /// (`archive/430-browser-clipboard.md`); the ⇧ forms do nothing.
    pub(super) fn handle_browser_key(&mut self, event: &InputEvent, ctx: &Context) -> bool {
        if matches!(
            event,
            InputEvent::Copy { .. } | InputEvent::Cut { .. } | InputEvent::Paste { .. }
        ) {
            // A clipboard chord's footer line would hide an armed delete's
            // question, and the next Enter would carry it out unasked.
            self.browser.tree.delete_armed = None;
        }
        match *event {
            InputEvent::Copy { shift: false } => self.clip_browser_project(false, ctx),
            InputEvent::Cut { shift: false } => self.clip_browser_project(true, ctx),
            InputEvent::Paste { shift: false, alt } => self.paste_browser_project(alt),
            // The ⇧ forms only stay out of the pane.
            InputEvent::Copy { .. } | InputEvent::Cut { .. } | InputEvent::Paste { .. } => {}
            _ => return self.handle_browser_key_press(event),
        }
        true
    }

    /// [`handle_browser_key`](Self::handle_browser_key) for a key press.
    fn handle_browser_key_press(&mut self, event: &InputEvent) -> bool {
        let InputEvent::KeyPressed { key, modifiers } = event else {
            return false;
        };
        // ⌘+R — rename the selected project, template, `.mid` or
        // folder, as it renames the selected track over the lanes. Exact
        // chord.
        if *key == Key::R && modifiers.command && !modifiers.shift && !modifiers.alt {
            self.open_browser_rename();
            return true;
        }
        if is_pane_focus_key(*key, *modifiers) {
            self.leave_browser();
            return true;
        }
        let tree = &mut self.browser.tree;
        match key {
            Key::ArrowUp => tree.move_selection(-1),
            Key::ArrowDown => tree.move_selection(1),
            Key::ArrowRight => tree.expand(),
            Key::ArrowLeft => tree.collapse(),
            Key::Delete | Key::Backspace => {
                if let Some(action) = tree.delete_key() {
                    self.run_browser_action(action);
                }
            }
            Key::Enter => {
                if let Some(action) = tree.activate() {
                    self.run_browser_action(action);
                }
            }
            Key::Escape => {
                // A row dragged out of the panel is dropped nowhere first.
                let midi = self.gesture.midi_drag.take();
                let plugin = self.gesture.plugin_drag.take();
                if midi.is_some() || plugin.is_some() {
                    self.browser.press = None;
                } else if tree.delete_armed.take().is_none()
                    && self.browser.clipboard.take_if(|clip| clip.cut).is_none()
                {
                    // Nothing pending to cancel: the keyboard goes back.
                    self.leave_browser();
                }
            }
            // Any other key goes on to the pane. One that acts on a pane
            // (`⌘A`, `/`, ⌘Z, ...: `Action::acts_on_pane`) takes the
            // keyboard there first, so the Delete or Enter after it acts on
            // what it changed, not on the browser row; the transport and the
            // browser's own commands (Space, `⌘O`) leave it here.
            _ => {
                if self
                    .pressed_action(*key, *modifiers)
                    .is_some_and(Action::acts_on_pane)
                {
                    self.leave_browser();
                }
                return false;
            }
        }
        self.scroll_browser_to_selection();
        true
    }

    /// A press at canvas `(x, y)` inside the panel (`x < 0`): focuses it,
    /// opens the new folder's field on the Projects row's `+`, Save as
    /// template on the Templates row's, or rescans on the Plugins row's
    /// refresh button, else selects
    /// the row under the pointer, and toggles a folder or category
    /// pressed on its disclosure triangle. `double` is the double-click that
    /// follows a double-click's second press (already handled as a press): it
    /// toggles a folder or category, unless on its triangle, whose press just
    /// did ([`click_toggles`]), and acts like Enter on anything else.
    pub(super) fn handle_browser_click(&mut self, x: f32, y: f32, double: bool) {
        self.key_focus = KeyFocus::Browser;
        // A category row's button runs its command, selecting nothing.
        if let Some((_, button)) = self.browser_category_button_at(x, y) {
            if !double {
                match button {
                    CategoryButton::NewFolder => self.open_new_folder_field(),
                    CategoryButton::SaveTemplate => self.open_save_template(),
                    CategoryButton::Rescan => self.rescan_plugins(),
                }
            }
            return;
        }
        let Some(idx) = browser_row_at(self.browser.tree.row_tops(), y, self.browser.scroll) else {
            return;
        };
        let Some(item) = self
            .browser
            .tree
            .rows()
            .get(idx)
            .map(|row| row.item.clone())
        else {
            return;
        };
        let depth = self.browser.tree.rows()[idx].depth;
        let disclosure_x = f32::from(depth) * BROWSER_INDENT_X;
        let on_disclosure = (disclosure_x..disclosure_x + BROWSER_DISCLOSURE_W)
            .contains(&(x + self.browser_width()));
        self.browser.press = BrowserPress::on_row(&item, (x, y), double);
        let tree = &mut self.browser.tree;
        tree.select(item.clone());
        if tree.item_expanded(&item).is_some() {
            if click_toggles(double, on_disclosure) {
                tree.toggle(&item);
            }
        } else if double && let Some(action) = tree.activate() {
            self.run_browser_action(action);
        }
    }

    /// ⌘C (`cut` false) or ⌘X: puts the selected project (under its folder
    /// or Recent) on the browser's clipboard, replacing what was there, and
    /// primes the system clipboard so the next ⌘V arrives
    /// (`CLIP_CLIPBOARD_SENTINEL`). Nothing moves until the paste. Any other
    /// row leaves the clipboard as it was; the footer says why.
    fn clip_browser_project(&mut self, cut: bool, ctx: &Context) {
        let selected = self.browser.tree.selected();
        let (verb, does, only) = if cut {
            ("Cut", "move", "Only a project moves")
        } else {
            ("Copied", "copy", "Only a project copies")
        };
        let message = match selected.and_then(BrowserItem::project_origin) {
            Some(project) => {
                let message = format!("{verb} {}: paste in a folder to {does} it", project.name);
                self.browser.clipboard = Some(BrowserClipboard { project, cut });
                ctx.copy_text(CLIP_CLIPBOARD_SENTINEL.to_owned());
                message
            }
            None if matches!(selected, Some(BrowserItem::Folder(_))) => {
                format!("{only}, not a folder")
            }
            None => only.to_owned(),
        };
        self.render.status = Some(StatusMessage::new(message));
    }

    /// ⌘V (`alt` false) or ⌥⌘V: pastes the project on the browser's
    /// clipboard into the selected folder, or the selected project's
    /// ([`BrowserItem::paste_folder`]), under the next free name when its own
    /// is taken there, then selects it. A cut, or any ⌥⌘V, moves it and
    /// empties the clipboard; a copy copies it and keeps it there, so the
    /// next paste makes another copy. A failure leaves everything as it was.
    fn paste_browser_project(&mut self, alt: bool) {
        let Some(BrowserClipboard { project: from, cut }) = self.browser.clipboard.clone() else {
            self.render.status = Some(StatusMessage::new(
                "Nothing to paste: copy a project first".to_owned(),
            ));
            return;
        };
        let Some(folder) = self
            .browser
            .tree
            .selected()
            .and_then(BrowserItem::paste_folder)
            .map(|folder| folder.map(str::to_owned))
        else {
            self.render.status = Some(StatusMessage::new(
                "Paste in a project folder or Projects".to_owned(),
            ));
            return;
        };
        let moved = cut || alt;
        let pasted = if moved {
            move_project(&from, folder.as_deref())
        } else {
            copy_project(&from, folder.as_deref())
        };
        let message = match pasted {
            Ok(name) => {
                let to = ProjectOrigin::new(folder.as_deref(), &name);
                if moved {
                    self.browser.clipboard = None;
                    // The Recent list, the open project and ⌘S follow the
                    // move as they follow a rename. A copy is no library
                    // change: nothing anyone holds names the new file.
                    if to != from {
                        self.library_changed(LibraryChange::Moved {
                            old: from.clone(),
                            new: to.clone(),
                        });
                    }
                }
                self.reload_browser();
                self.browser.tree.reveal_project(&to);
                self.scroll_browser_to_selection();
                pasted_message(moved, &from, folder.as_deref(), &name)
            }
            Err(e) => {
                let verb = if moved { "move" } else { "copy" };
                format!("Could not {verb} {}: {e}", from.name)
            }
        };
        self.render.status = Some(StatusMessage::new(message));
    }

    /// Carries out what Enter asked for.
    fn run_browser_action(&mut self, action: BrowserAction) {
        match action {
            BrowserAction::OpenProject { folder, name } => {
                // Its folder becomes current once it has loaded
                // (`ProjectLoaded`): until then — through an unsaved-changes
                // prompt's Save — the open project's folder still is.
                self.request_project_action(ProjectAction::Open {
                    filename: name,
                    folder,
                });
            }
            BrowserAction::OpenTemplate(name) => {
                self.request_project_action(ProjectAction::NewFromTemplate {
                    path: template_path(&name),
                });
            }
            BrowserAction::LoadPlugin(plugin) => {
                if let Some(track_idx) = self.selected_track_idx {
                    self.put_plugin_on_track(track_idx, &plugin);
                }
            }
            BrowserAction::ImportClip(name) => {
                self.import_midi_file(&clip_path(&name));
            }
            BrowserAction::Delete(item) => self.delete_browser_item(&item),
            BrowserAction::RemoveRecent(project) => {
                update_recent(|list| remove_recent(list, &project));
                self.render.status = Some(StatusMessage::new(format!(
                    "Removed {} from Recent",
                    project.name
                )));
                self.reload_browser();
            }
        }
    }

    /// Makes `origin` the open project, as the sequencer reports it just
    /// loaded or saved: what ⌘S saves to, its folder the default one, and
    /// first in the Recent list. The caller re-lists a shown panel (a save's
    /// `ProjectFilesChanged` does).
    pub(super) fn adopt_project(&mut self, origin: ProjectOrigin) {
        let default_moved = self.project.adopt(origin.clone());
        self.update_library_settings(|list| note_recent(list, origin), default_moved);
    }

    /// Takes `origin` as where the open project is now, as the sequencer
    /// answers a library change (`UiEvent::OpenProjectFile`): its folder the
    /// default, remembered when that moved ([`ProjectViewState::follow_file`]).
    pub(super) fn follow_open_file(&mut self, origin: Option<ProjectOrigin>) {
        if self.project.follow_file(origin) {
            self.update_library_settings(|_| {}, true);
        }
    }

    /// Deletes the project, template, clip or folder `item` (to the Trash),
    /// then says how it went in the footer and re-reads the tree.
    fn delete_browser_item(&mut self, item: &BrowserItem) {
        let Some(name) = item.renamable_name() else {
            return;
        };
        let result = match item {
            BrowserItem::Project { folder, .. } => delete_project(folder.as_deref(), name),
            BrowserItem::Template(_) => delete_template(name),
            BrowserItem::Clip(_) => delete_clip(name),
            BrowserItem::Folder(_) => delete_project_folder(name),
            _ => return,
        };
        // A project or folder deleted changes the library: an open project
        // in it goes on untitled, the default folder falls back to the root.
        let change = match item {
            BrowserItem::Folder(_) => Some(LibraryChange::FolderDeleted(name.to_owned())),
            _ => item.project_origin().map(LibraryChange::Deleted),
        };
        if let (Ok(()), Some(change)) = (&result, change) {
            self.library_changed(change);
        }
        let message = match result {
            Ok(()) => deleted_message(name),
            Err(e) => format!("Could not delete {name}: {e}"),
        };
        self.render.status = Some(StatusMessage::new(message));
        self.reload_browser();
    }

    /// Tells everything that follows the project library about `change`,
    /// just made on disk: the Recent list, the default folder, and the
    /// sequencer's record of the open project, whose answer moves the view's
    /// copy (`UiEvent::OpenProjectFile`; #22), and the browser's clipboard.
    /// Every browser rename, move and delete of a project or folder comes
    /// through here.
    pub(super) fn library_changed(&mut self, change: LibraryChange) {
        self.browser
            .clipboard
            .take_if(|clipboard| clipboard.project.follow(&change) == Followed::Gone);
        let default_moved = self.project.follow_library(&change);
        self.update_library_settings(|list| follow_recent(list, &change), default_moved);
        self.input_event_tx
            .send(InputEvent::LibraryChanged(change))
            .ok();
    }

    /// Writes what the view keeps in `settings.json` about the library in
    /// one go: `recent` applied to the Recent list, and the default folder
    /// (as `last_project_folder`, remembered across sessions) when it moved.
    fn update_library_settings(
        &self,
        recent: impl FnOnce(&mut Vec<ProjectOrigin>),
        default_moved: bool,
    ) {
        let default = default_moved.then(|| self.project.default_folder.clone());
        update_settings("project library", |settings| {
            recent(&mut settings.recent_projects);
            if let Some(folder) = default {
                settings.last_project_folder = folder;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// Two categories of two projects each: rows 0 and 3 are categories.
    fn two_categories() -> Vec<BrowserRow> {
        let category = |category| BrowserRow {
            item: BrowserItem::Category(category),
            depth: 0,
        };
        let project = |name: &str| BrowserRow {
            item: BrowserItem::Project {
                folder: None,
                name: name.to_string(),
            },
            depth: 1,
        };
        vec![
            category(BrowserCategory::Recent),
            project("a"),
            project("b"),
            category(BrowserCategory::Projects),
            project("c"),
            project("d"),
        ]
    }

    #[test]
    fn a_gap_sits_above_every_category_but_the_first() {
        let h = BROWSER_ROW_H;
        let gap = BROWSER_CATEGORY_GAP;
        assert_eq!(
            browser_row_tops(&two_categories()),
            vec![
                0.0,
                h,
                2.0 * h,
                3.0 * h + gap,
                4.0 * h + gap,
                5.0 * h + gap,
                6.0 * h + gap
            ]
        );
        assert_eq!(browser_row_tops(&[]), vec![0.0]);
    }

    #[test]
    fn row_at_inverts_row_rect() {
        let origin = pos2(0.0, 0.0);
        let tops = browser_row_tops(&two_categories());
        for scroll in [0.0, 13.0, 2.0 * BROWSER_ROW_H] {
            for (idx, &top) in tops[..tops.len() - 1].iter().enumerate() {
                let rect = browser_row_rect(origin, 200.0, top, scroll);
                for y in [rect.min.y, rect.center().y, rect.max.y - 0.01] {
                    if y >= BROWSER_LIST_PAD_Y {
                        assert_eq!(
                            browser_row_at(&tops, y, scroll),
                            Some(idx),
                            "y {y} scroll {scroll}"
                        );
                    }
                }
            }
        }
        assert_eq!(browser_row_at(&tops, BROWSER_LIST_PAD_Y - 0.5, 0.0), None);
    }

    #[test]
    fn the_gap_above_a_category_is_no_row() {
        let tops = browser_row_tops(&two_categories());
        let gap_y = BROWSER_LIST_PAD_Y + 3.0 * BROWSER_ROW_H + BROWSER_CATEGORY_GAP * 0.5;
        assert_eq!(browser_row_at(&tops, gap_y, 0.0), None);
        // Past the last row: an index the tree doesn't have.
        let below = BROWSER_LIST_PAD_Y + tops[6] + 1.0;
        assert_eq!(browser_row_at(&tops, below, 0.0), Some(6));
    }

    #[test]
    fn text_clears_the_icon_column_on_every_row_but_a_category() {
        let row = |item, depth| BrowserRow { item, depth };
        let category = row(BrowserItem::Category(BrowserCategory::Clips), 0);
        assert_eq!(browser_text_x(&category), browser_icon_x(0));
        assert_eq!(
            browser_text_x(&row(BrowserItem::Clip("riff".to_owned()), 1)),
            browser_icon_x(1) + BROWSER_ICON_W
        );
    }

    /// `folders` (name, projects), the loose projects `root` and `clips`.
    fn disk(folders: &[(&str, &[&str])], root: &[&str], clips: &[&str]) -> DiskListing {
        DiskListing {
            folders: folders
                .iter()
                .map(|(name, projects)| (name.to_string(), names(projects)))
                .collect(),
            root: names(root),
            templates: Vec::new(),
            clips: names(clips),
            recent: Vec::new(),
        }
    }

    /// Two folders — `a` with two projects, empty `b` — a loose project at
    /// the root, one template and one clip.
    fn tree() -> BrowserTree {
        let mut tree = BrowserTree::default();
        tree.collapsed.remove(&BrowserCategory::Clips);
        tree.reload(DiskListing {
            templates: names(&["Band"]),
            ..disk(
                &[("a", &["a2", "a1"]), ("b", &[])],
                &["loose"],
                &["a1_T1_B1"],
            )
        });
        tree
    }

    fn templates() -> BrowserItem {
        BrowserItem::Category(BrowserCategory::Templates)
    }

    fn template(name: &str) -> BrowserItem {
        BrowserItem::Template(name.into())
    }

    fn clips() -> BrowserItem {
        BrowserItem::Category(BrowserCategory::Clips)
    }

    fn clip(name: &str) -> BrowserItem {
        BrowserItem::Clip(name.into())
    }

    fn folder(name: &str) -> BrowserItem {
        BrowserItem::Folder(name.into())
    }

    fn project(folder: Option<&str>, name: &str) -> BrowserItem {
        BrowserItem::Project {
            folder: folder.map(str::to_owned),
            name: name.into(),
        }
    }

    fn items(tree: &BrowserTree) -> Vec<BrowserItem> {
        tree.rows().iter().map(|row| row.item.clone()).collect()
    }

    fn projects() -> BrowserItem {
        BrowserItem::Category(BrowserCategory::Projects)
    }

    fn recents() -> BrowserItem {
        BrowserItem::Category(BrowserCategory::Recent)
    }

    fn recent(folder: Option<&str>, name: &str) -> BrowserItem {
        BrowserItem::Recent {
            folder: folder.map(str::to_owned),
            name: name.into(),
        }
    }

    /// [`tree`] with `a1` (in `a`) and `loose` (at the root) recent.
    fn tree_with_recent() -> BrowserTree {
        let mut tree = BrowserTree::default();
        tree.reload(DiskListing {
            recent: vec![
                ProjectOrigin::new(Some("a"), "a1"),
                ProjectOrigin::new(None, "loose"),
            ],
            ..disk(&[("a", &["a2", "a1"]), ("b", &[])], &["loose"], &[])
        });
        tree
    }

    fn plugins() -> BrowserItem {
        BrowserItem::Category(BrowserCategory::Plugins)
    }

    fn plugin(name: &str, format: &'static str) -> BrowserPlugin {
        BrowserPlugin {
            name: name.into(),
            format,
            bundle_path: PathBuf::from(format!("/{name}.{format}")),
            plugin_id: name.into(),
            vendor: String::new(),
        }
    }

    /// `name` in `format`, made by `vendor`, spelled as given.
    fn made_by(vendor: &str, name: &str, format: &'static str) -> BrowserPlugin {
        BrowserPlugin {
            vendor: vendor.into(),
            ..plugin(name, format)
        }
    }

    fn vendor(name: &str) -> BrowserItem {
        BrowserItem::PluginVendor(name.into())
    }

    /// The rows after the Plugins category's, with their depths.
    fn plugin_rows(tree: &BrowserTree) -> Vec<(BrowserItem, u8)> {
        tree.rows()
            .iter()
            .skip_while(|row| row.item != plugins())
            .skip(1)
            .map(|row| (row.item.clone(), row.depth))
            .collect()
    }

    fn failed(name: &str) -> BrowserFailedPlugin {
        BrowserFailedPlugin {
            name: name.into(),
            format: "VST3",
            failure: ScanFailure::threw("bundleEntry threw std::runtime_error"),
            bundle_path: PathBuf::from(format!("/{name}.vst3")),
        }
    }

    /// `tree()` with the Plugins category listing `plugins`, expanded.
    fn tree_with_plugins(plugins: Vec<BrowserPlugin>) -> BrowserTree {
        tree_with_failures(plugins, Vec::new())
    }

    /// `tree()` with the Plugins category listing `plugins` and `failures`,
    /// expanded.
    fn tree_with_failures(
        plugins: Vec<BrowserPlugin>,
        failures: Vec<BrowserFailedPlugin>,
    ) -> BrowserTree {
        let mut tree = tree();
        tree.set_plugins(Some(PluginListing::new(plugins, failures)));
        tree.set_item_expanded(&BrowserItem::Category(BrowserCategory::Plugins), true);
        tree
    }

    #[test]
    fn collapsed_folders_list_alone_then_the_loose_projects_the_templates_and_the_clips() {
        assert_eq!(
            items(&tree()),
            vec![
                recents(),
                projects(),
                folder("a"),
                folder("b"),
                project(None, "loose"),
                templates(),
                template("Band"),
                clips(),
                clip("a1_T1_B1"),
            ]
        );
    }

    #[test]
    fn the_clips_category_shows_when_empty_and_left_steps_out_to_it() {
        let mut empty = BrowserTree::default();
        empty.reload(disk(&[], &[], &[]));
        assert_eq!(
            items(&empty),
            vec![recents(), projects(), templates(), clips()]
        );

        let mut tree = tree();
        tree.select(clip("a1_T1_B1"));
        tree.collapse();
        assert_eq!(tree.selected(), Some(&clips()));
        tree.collapse();
        assert!(!items(&tree).contains(&clip("a1_T1_B1")));
    }

    /// Clips and Plugins, the long lists, start collapsed; the rest start expanded.
    #[test]
    fn the_clips_and_plugins_categories_start_collapsed() {
        let mut tree = BrowserTree::default();
        tree.set_plugins(Some(PluginListing::new(
            vec![plugin("Diva", "CLAP")],
            Vec::new(),
        )));
        assert_eq!(items(&tree).last(), Some(&plugins()));
        assert!(!tree.is_category_expanded(BrowserCategory::Plugins));
        assert!(!tree.is_category_expanded(BrowserCategory::Clips));
        assert!(tree.is_category_expanded(BrowserCategory::Projects));
    }

    #[test]
    fn without_a_plugin_host_there_is_no_plugins_category() {
        assert!(!items(&tree()).contains(&plugins()));
    }

    #[test]
    fn plugins_list_in_catalog_order() {
        let tree = tree_with_plugins(vec![
            plugin("Analog", "VST3"),
            plugin("Diva", "CLAP"),
            plugin("diva", "VST3"),
        ]);
        let rows = tree.rows();
        let plugin_rows: Vec<_> = rows
            .iter()
            .skip_while(|row| row.item != plugins())
            .collect();
        assert_eq!(
            plugin_rows
                .iter()
                .map(|row| row.item.clone())
                .collect::<Vec<_>>(),
            vec![
                plugins(),
                BrowserItem::Plugin(plugin("Analog", "VST3")),
                BrowserItem::Plugin(plugin("Diva", "CLAP")),
                BrowserItem::Plugin(plugin("diva", "VST3")),
            ]
        );
        assert_eq!(plugin_rows[0].depth, 0);
        assert!(plugin_rows[1..].iter().all(|row| row.depth == 1));
    }

    /// The plugins, then the failed ones, and nothing after them: a running
    /// scan shows on the Plugins row, not as a row.
    #[test]
    fn failures_follow_the_plugins() {
        let tree = tree_with_failures(
            vec![plugin("Diva", "CLAP")],
            vec![failed("FM8"), failed("zebra")],
        );
        assert_eq!(
            items(&tree)
                .into_iter()
                .skip_while(|item| *item != plugins())
                .skip(1)
                .collect::<Vec<_>>(),
            vec![
                BrowserItem::Plugin(plugin("Diva", "CLAP")),
                BrowserItem::FailedPlugin(failed("FM8")),
                BrowserItem::FailedPlugin(failed("zebra")),
            ]
        );
    }

    /// Every vendor a folder, even of one plugin, sorted by name ignoring
    /// case; one folder for each vendor however its formats case it, named
    /// by the first spelling; the plugins naming none loose after the
    /// folders, the failures last; every folder collapsed
    /// (`docs/archive/690-plugin-vendor-folders.md` decisions 1–5).
    #[test]
    fn plugins_group_into_collapsed_vendor_folders() {
        let tree = tree_with_failures(
            vec![
                made_by("u-he", "Diva", "CLAP"),
                plugin("Loose", "CLAP"),
                made_by("Arturia", "Pigments", "AU"),
                made_by("U-HE", "Diva", "VST3"),
                plugin("Blank", "VST3"),
                made_by("arturia", "Pigments", "VST3"),
                made_by("Native Instruments", "Massive", "VST3"),
            ],
            vec![failed("FM8")],
        );
        assert_eq!(
            plugin_rows(&tree),
            vec![
                (vendor("Arturia"), 1),
                (vendor("Native Instruments"), 1),
                (vendor("u-he"), 1),
                (BrowserItem::Plugin(plugin("Loose", "CLAP")), 1),
                (BrowserItem::Plugin(plugin("Blank", "VST3")), 1),
                (BrowserItem::FailedPlugin(failed("FM8")), 1),
            ]
        );
    }

    /// An open folder lists its plugins at depth 2, in catalog order, each
    /// carrying its folder's spelling, so Left steps out to the folder.
    #[test]
    fn an_open_vendor_folder_lists_its_plugins_in_catalog_order() {
        let mut tree = tree_with_plugins(vec![
            made_by("u-he", "Diva", "CLAP"),
            made_by("u-he", "Zebra", "CLAP"),
            made_by("U-he", "Diva", "VST3"),
            plugin("Loose", "CLAP"),
        ]);
        tree.select(vendor("u-he"));
        tree.expand();
        assert_eq!(
            plugin_rows(&tree),
            vec![
                (vendor("u-he"), 1),
                (BrowserItem::Plugin(made_by("u-he", "Diva", "CLAP")), 2),
                (BrowserItem::Plugin(made_by("u-he", "Zebra", "CLAP")), 2),
                (BrowserItem::Plugin(made_by("u-he", "Diva", "VST3")), 2),
                (BrowserItem::Plugin(plugin("Loose", "CLAP")), 1),
            ]
        );
    }

    /// Right opens a vendor folder then steps in; Left steps out to it, then
    /// closes it; Enter toggles it. A loose plugin's Left goes to Plugins.
    #[test]
    fn keys_open_close_and_step_out_of_a_vendor_folder() {
        let diva = BrowserItem::Plugin(made_by("u-he", "Diva", "CLAP"));
        let mut tree = tree_with_plugins(vec![
            made_by("u-he", "Diva", "CLAP"),
            plugin("Loose", "CLAP"),
        ]);
        tree.select(vendor("u-he"));
        assert_eq!(tree.item_expanded(&vendor("u-he")), Some(false));
        tree.expand();
        assert_eq!(tree.item_expanded(&vendor("u-he")), Some(true));
        tree.expand();
        assert_eq!(tree.selected(), Some(&diva));
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::LoadPlugin(made_by("u-he", "Diva", "CLAP")))
        );

        tree.collapse();
        assert_eq!(tree.selected(), Some(&vendor("u-he")));
        tree.collapse();
        assert!(!items(&tree).contains(&diva));
        tree.collapse();
        assert_eq!(tree.selected(), Some(&plugins()));

        tree.select(vendor("u-he"));
        assert_eq!(tree.activate(), None);
        assert!(items(&tree).contains(&diva));
        assert_eq!(tree.activate(), None);
        assert!(!items(&tree).contains(&diva));

        tree.select(BrowserItem::Plugin(plugin("Loose", "CLAP")));
        tree.collapse();
        assert_eq!(tree.selected(), Some(&plugins()));
    }

    /// A vendor folder is no project folder: it can't be renamed, deleted,
    /// dragged or pasted into, carries no tag, and a project folder of the
    /// same name opens apart from it.
    #[test]
    fn a_vendor_folder_is_not_a_project_folder() {
        let item = vendor("a");
        assert_eq!(item.renamable_name(), None);
        assert!(!item.is_draggable());
        assert_eq!(item.paste_folder(), None);
        assert_eq!(item.tag(), None);
        assert_eq!(item.renamed("b".into()), None);

        // `tree()` has a project folder `a` too.
        let mut tree = tree_with_plugins(vec![made_by("a", "Synth", "CLAP")]);
        tree.select(item);
        tree.arm_delete();
        assert!(tree.delete_armed.is_none());
        tree.expand();
        assert_eq!(tree.item_expanded(&vendor("a")), Some(true));
        assert_eq!(tree.item_expanded(&folder("a")), Some(false));
    }

    /// A folder's expansion survives a re-list, one without its plugins
    /// included, and a change of spelling.
    #[test]
    fn a_vendor_folder_stays_open_across_a_relist() {
        let mut tree = tree_with_plugins(vec![made_by("u-he", "Diva", "CLAP")]);
        tree.select(vendor("u-he"));
        tree.expand();
        tree.set_plugins(Some(PluginListing::default()));
        assert_eq!(plugin_rows(&tree), Vec::new());
        tree.set_plugins(Some(PluginListing::new(
            vec![made_by("U-HE", "Diva", "CLAP")],
            Vec::new(),
        )));
        assert_eq!(
            plugin_rows(&tree),
            vec![
                (vendor("U-HE"), 1),
                (BrowserItem::Plugin(made_by("U-HE", "Diva", "CLAP")), 2),
            ]
        );
    }

    /// Two quick clicks on a triangle toggle twice (each press), not three
    /// times: the double-click after the second press doesn't toggle again.
    /// A double-click on the rest of the row toggles once.
    #[test]
    fn a_quick_second_click_on_a_triangle_toggles_once() {
        let toggles = |presses: &[(bool, bool)]| {
            presses
                .iter()
                .filter(|(double, on)| click_toggles(*double, *on))
                .count()
        };
        // Press, press, then the double-click that follows the second press.
        assert_eq!(toggles(&[(false, true), (false, true), (true, true)]), 2);
        assert_eq!(toggles(&[(false, false), (false, false), (true, false)]), 1);
    }

    /// A plugin the scan adds can rename a vendor folder (its first spelling
    /// in catalog order changes); the selected folder, or a plugin selected
    /// in it, stays selected under the new spelling.
    #[test]
    fn the_selection_follows_a_renamed_vendor_folder() {
        let mut tree = tree_with_plugins(vec![made_by("u-he", "Diva", "CLAP")]);
        tree.select(vendor("u-he"));
        tree.expand();
        let renamed = |tree: &mut BrowserTree| {
            tree.set_plugins(Some(PluginListing::new(
                // Arturia's folder moves u-he's down a row, so the row at
                // the old index is another one.
                vec![
                    made_by("Arturia", "Pigments", "AU"),
                    made_by("U-HE", "Bazille", "VST3"),
                    made_by("u-he", "Diva", "CLAP"),
                ],
                Vec::new(),
            )));
        };
        renamed(&mut tree);
        assert_eq!(tree.selected(), Some(&vendor("U-HE")));

        let mut tree = tree_with_plugins(vec![made_by("u-he", "Diva", "CLAP")]);
        tree.select(vendor("u-he"));
        tree.expand();
        tree.expand();
        renamed(&mut tree);
        assert_eq!(
            tree.selected(),
            Some(&BrowserItem::Plugin(made_by("U-HE", "Diva", "CLAP")))
        );
    }

    /// Plugins' button rescans, beside Projects' and Templates' `+`; the
    /// other categories have none.
    #[test]
    fn the_plugins_row_button_rescans() {
        assert_eq!(
            BrowserCategory::Plugins.button(true),
            Some(CategoryButton::Rescan)
        );
        // None while a scan runs, or without a plugin host.
        assert_eq!(BrowserCategory::Plugins.button(false), None);
        assert_eq!(
            BrowserCategory::Projects.button(false),
            Some(CategoryButton::NewFolder)
        );
        assert_eq!(BrowserCategory::Clips.button(true), None);
        assert_eq!(BrowserCategory::Recent.button(true), None);
    }

    #[test]
    fn a_failed_plugin_is_inert_and_says_why_in_the_footer() {
        let mut tree = tree_with_failures(Vec::new(), vec![failed("FM8")]);
        tree.select(BrowserItem::FailedPlugin(failed("FM8")));
        assert_eq!(tree.activate(), None);
        tree.arm_delete();
        assert!(
            tree.delete_armed.is_none(),
            "a failed plugin is never deleted"
        );
        assert_eq!(
            tree.selected_footer_line().as_deref(),
            Some("FM8 ran into an error while loading. The log has the details.")
        );
        // Plain words, never the detail: the log has that.
        let mut unloadable = failed("FM8");
        unloadable.failure = ScanFailure::would_not_load("dlopen failed\n  tried: /a/b");
        assert_eq!(
            unloadable.footer_line(),
            "FM8 could not be loaded. The log has the details."
        );
        assert_eq!(
            BrowserItem::FailedPlugin(failed("FM8")).tag().as_deref(),
            Some("VST3 · failed")
        );

        // Left steps out to the category, which has no footer line.
        tree.collapse();
        assert_eq!(tree.selected(), Some(&plugins()));
        assert_eq!(tree.selected_footer_line(), None);
    }

    #[test]
    fn only_clips_and_plugins_drag_out_of_the_panel() {
        assert!(BrowserItem::Clip("riff".to_owned()).is_draggable());
        assert!(BrowserItem::Plugin(plugin("Diva", "CLAP")).is_draggable());
        assert!(!BrowserItem::FailedPlugin(failed("FM8")).is_draggable());
    }

    /// Regression: a double-click's second press stayed held through a slow
    /// plugin load, and the pointer's move meanwhile dragged the plugin onto
    /// a second track.
    #[test]
    fn a_double_click_leaves_no_drag_held() {
        let diva = BrowserItem::Plugin(plugin("Diva", "CLAP"));
        let press = BrowserPress::on_row(&diva, (-10.0, 20.0), false);
        assert!(press.is_some_and(|press| press.item == diva && !press.dragging));
        for item in [diva, BrowserItem::Clip("riff".to_owned())] {
            assert!(BrowserPress::on_row(&item, (-10.0, 20.0), true).is_none());
        }
        assert!(BrowserPress::on_row(&plugins(), (-10.0, 20.0), false).is_none());
    }

    #[test]
    fn enter_on_a_plugin_loads_it() {
        let mut tree = tree_with_plugins(vec![plugin("Diva", "CLAP")]);
        tree.select(BrowserItem::Plugin(plugin("Diva", "CLAP")));
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::LoadPlugin(plugin("Diva", "CLAP")))
        );
        tree.select(BrowserItem::Plugin(plugin("Diva", "CLAP")));
        tree.arm_delete();
        assert!(tree.delete_armed.is_none(), "plugins are never deleted");
    }

    #[test]
    fn a_category_collapses_and_left_steps_out_to_it() {
        let mut tree = tree_with_plugins(vec![plugin("Diva", "CLAP")]);
        tree.select(BrowserItem::Plugin(plugin("Diva", "CLAP")));
        tree.collapse();
        assert_eq!(tree.selected(), Some(&plugins()));
        tree.collapse();
        assert_eq!(items(&tree).last(), Some(&plugins()));

        // Enter toggles a category; Right re-expands then steps in.
        assert_eq!(tree.activate(), None);
        assert!(tree.is_category_expanded(BrowserCategory::Plugins));
        tree.collapse();
        tree.expand();
        tree.expand();
        assert_eq!(
            tree.selected(),
            Some(&BrowserItem::Plugin(plugin("Diva", "CLAP")))
        );

        // A collapsed folder steps out to Projects; collapsing Projects hides
        // every folder.
        tree.select(folder("a"));
        tree.collapse();
        assert_eq!(tree.selected(), Some(&projects()));
        tree.collapse();
        assert!(!items(&tree).contains(&folder("a")));
    }

    #[test]
    fn a_growing_catalog_keeps_the_selection() {
        let mut tree = tree_with_plugins(vec![plugin("Diva", "CLAP")]);
        tree.select(BrowserItem::Plugin(plugin("Diva", "CLAP")));
        tree.set_plugins(Some(PluginListing::new(
            vec![plugin("Diva", "CLAP"), plugin("Analog", "VST3")],
            Vec::new(),
        )));
        assert_eq!(
            tree.selected(),
            Some(&BrowserItem::Plugin(plugin("Diva", "CLAP")))
        );
    }

    #[test]
    fn an_expanded_folder_lists_its_projects_indented() {
        let mut tree = tree();
        tree.select(folder("a"));
        tree.expand();
        let rows = tree.rows();
        assert_eq!(
            rows.iter().map(|r| r.item.clone()).collect::<Vec<_>>(),
            vec![
                recents(),
                projects(),
                folder("a"),
                project(Some("a"), "a2"),
                project(Some("a"), "a1"),
                folder("b"),
                project(None, "loose"),
                templates(),
                template("Band"),
                clips(),
                clip("a1_T1_B1"),
            ]
        );
        assert_eq!(rows[0].depth, 0);
        assert_eq!(rows[2].depth, 1);
        assert_eq!(rows[3].depth, 2);
        assert_eq!(rows[6].depth, 1);
        assert_eq!(rows[7].depth, 0);
        assert_eq!(rows[8].depth, 1);
        assert_eq!(rows[9].depth, 0);
        assert_eq!(rows[10].depth, 1);
    }

    /// Enter on a template opens it — as a new project, which the caller
    /// asks for — a second Enter after Delete deletes it, and Left steps out
    /// to its category.
    #[test]
    fn enter_opens_a_template_a_second_enter_deletes_it_and_left_steps_out() {
        let mut tree = tree();
        tree.select(template("Band"));
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::OpenTemplate("Band".to_owned()))
        );
        tree.arm_delete();
        assert_eq!(
            tree.delete_prompt().as_deref(),
            Some("Delete Band? Enter deletes, Esc cancels")
        );
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::Delete(template("Band")))
        );
        assert!(tree.delete_armed.is_none(), "the delete disarms itself");
        tree.collapse();
        assert_eq!(tree.selected(), Some(&templates()));
        tree.collapse();
        assert!(!items(&tree).contains(&template("Band")));
    }

    #[test]
    fn right_expands_then_steps_in_and_left_steps_out_then_collapses() {
        let mut tree = tree();
        tree.select(folder("a"));
        tree.expand();
        assert!(tree.is_expanded("a"));
        assert_eq!(tree.selected(), Some(&folder("a")));
        tree.expand();
        assert_eq!(tree.selected(), Some(&project(Some("a"), "a2")));
        tree.collapse();
        assert_eq!(tree.selected(), Some(&folder("a")));
        tree.collapse();
        assert!(!tree.is_expanded("a"));
    }

    #[test]
    fn selection_moves_clamped_and_starts_at_the_top() {
        let mut tree = tree();
        tree.move_selection(1);
        assert_eq!(tree.selected(), Some(&recents()));
        tree.move_selection(10);
        assert_eq!(tree.selected(), Some(&clip("a1_T1_B1")));
        tree.move_selection(-10);
        assert_eq!(tree.selected(), Some(&recents()));
    }

    #[test]
    fn enter_opens_a_project_and_toggles_a_folder() {
        let mut tree = tree();
        tree.select(project(None, "loose"));
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::OpenProject {
                folder: None,
                name: "loose".into()
            })
        );
        tree.select(folder("b"));
        assert_eq!(tree.activate(), None);
        assert!(tree.is_expanded("b"));
        assert_eq!(tree.activate(), None);
        assert!(!tree.is_expanded("b"));
    }

    #[test]
    fn enter_imports_a_clip_and_a_second_enter_deletes_it() {
        let mut tree = tree();
        tree.select(clip("a1_T1_B1"));
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::ImportClip("a1_T1_B1".into()))
        );
        tree.arm_delete();
        assert_eq!(
            tree.delete_prompt().as_deref(),
            Some("Delete a1_T1_B1? Enter deletes, Esc cancels")
        );
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::Delete(clip("a1_T1_B1")))
        );
        assert!(tree.delete_armed.is_none(), "the delete disarms itself");
    }

    #[test]
    fn delete_needs_a_second_enter_and_moving_cancels_it() {
        let mut tree = tree();
        tree.select(project(None, "loose"));
        tree.arm_delete();
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::Delete(project(None, "loose")))
        );

        tree.arm_delete();
        tree.move_selection(-1);
        assert!(tree.delete_armed.is_none());

        tree.select(folder("a"));
        tree.arm_delete();
        assert_eq!(tree.activate(), Some(BrowserAction::Delete(folder("a"))));

        tree.select(projects());
        tree.arm_delete();
        assert!(tree.delete_armed.is_none(), "a category is never deleted");
    }

    /// A folder's prompt says how many projects go with it.
    #[test]
    fn a_folders_delete_prompt_counts_its_projects() {
        let mut tree = BrowserTree::default();
        tree.reload(disk(
            &[("two", &["x", "y"]), ("one", &["x"]), ("none", &[])],
            &["loose"],
            &[],
        ));
        let prompt = |tree: &mut BrowserTree, item| {
            tree.select(item);
            assert_eq!(tree.delete_prompt(), None, "not armed yet");
            tree.arm_delete();
            tree.delete_prompt()
        };
        assert_eq!(
            prompt(&mut tree, folder("two")).as_deref(),
            Some("Delete two and its 2 projects? Enter deletes, Esc cancels")
        );
        assert_eq!(
            prompt(&mut tree, folder("one")).as_deref(),
            Some("Delete one and its project? Enter deletes, Esc cancels")
        );
        assert_eq!(
            prompt(&mut tree, folder("none")).as_deref(),
            Some("Delete none? Enter deletes, Esc cancels")
        );
        assert_eq!(
            prompt(&mut tree, project(None, "loose")).as_deref(),
            Some("Delete loose? Enter deletes, Esc cancels")
        );
    }

    /// The new folder's row comes first under Projects — expanding a
    /// collapsed category — without taking the selection, and goes again.
    #[test]
    fn the_new_folder_row_comes_first_under_projects_and_goes_again() {
        let mut tree = tree();
        tree.select(project(None, "loose"));
        tree.collapse();
        tree.collapse();
        assert_eq!(
            items(&tree),
            vec![
                recents(),
                projects(),
                templates(),
                template("Band"),
                clips(),
                clip("a1_T1_B1")
            ]
        );

        tree.set_new_folder(true);
        assert_eq!(
            items(&tree)[1..4],
            [projects(), BrowserItem::NewFolder, folder("a")]
        );
        assert_eq!(tree.rows()[2].depth, 1);
        assert_eq!(tree.selected(), Some(&projects()));
        assert_eq!(BrowserItem::NewFolder.parent(), Some(projects()));
        assert_eq!(BrowserItem::NewFolder.renamable_name(), None);

        tree.set_new_folder(false);
        assert!(!items(&tree).contains(&BrowserItem::NewFolder));
        assert_eq!(tree.selected(), Some(&projects()));
    }

    #[test]
    fn a_renamed_folder_stays_expanded() {
        let mut tree = tree();
        tree.select(folder("a"));
        tree.expand();
        tree.carry_folder_expansion("a", "z");
        tree.reload(disk(&[("b", &[]), ("z", &["a1"])], &[], &[]));
        assert!(tree.is_expanded("z"));
        assert!(items(&tree).contains(&project(Some("z"), "a1")));
        // Collapsed, it stays collapsed.
        tree.carry_folder_expansion("b", "c");
        assert!(!tree.is_expanded("c"));
    }

    #[test]
    fn reload_keeps_expansion_and_hands_a_deleted_selection_to_the_next_row() {
        let mut tree = tree();
        tree.select(folder("a"));
        tree.expand();
        tree.select(project(Some("a"), "a2"));
        tree.reload(disk(&[("a", &["a1"]), ("b", &[])], &["loose"], &[]));
        assert!(tree.is_expanded("a"));
        assert_eq!(tree.selected(), Some(&project(Some("a"), "a1")));
    }

    #[test]
    fn reload_forgets_a_vanished_folders_expansion() {
        let mut tree = tree();
        tree.select(folder("b"));
        tree.expand();
        tree.reload(disk(&[("a", &[])], &[], &[]));
        assert!(!tree.is_expanded("b"));
        // `b` was the last row under Projects still listed: the selection
        // goes up to `a`, never down into Templates.
        assert_eq!(tree.selected(), Some(&folder("a")));
    }

    /// A deleted row hands the selection to its next sibling, else the
    /// previous one, else its parent: never into the next category or
    /// folder.
    #[test]
    fn a_deleted_selection_stays_in_its_group() {
        // The last project in a folder: the one above it, not the next folder.
        let mut t = tree();
        t.select(folder("a"));
        t.expand();
        t.select(project(Some("a"), "a1"));
        t.reload(disk(&[("a", &["a2"]), ("b", &[])], &["loose"], &[]));
        assert_eq!(t.selected(), Some(&project(Some("a"), "a2")));

        // A folder's only project: the folder.
        let mut t = tree();
        t.select(folder("a"));
        t.expand();
        t.select(project(Some("a"), "a2"));
        t.reload(disk(&[("a", &[]), ("b", &[])], &["loose"], &[]));
        assert_eq!(t.selected(), Some(&folder("a")));

        // The last row under Projects: the one above it, not Templates.
        let mut t = tree();
        t.select(project(None, "loose"));
        t.reload(disk(&[("a", &["a2", "a1"]), ("b", &[])], &[], &[]));
        assert_eq!(t.selected(), Some(&folder("b")));

        // A category's only row: the category.
        let mut t = tree();
        t.select(BrowserItem::Clip("a1_T1_B1".into()));
        t.reload(DiskListing {
            templates: names(&["Band"]),
            ..disk(&[("a", &["a2", "a1"]), ("b", &[])], &["loose"], &[])
        });
        assert_eq!(
            t.selected(),
            Some(&BrowserItem::Category(BrowserCategory::Clips))
        );
    }

    #[test]
    fn initial_selection_is_the_open_project_in_its_expanded_folder() {
        let mut tree = tree();
        tree.select_initial(Some(&ProjectOrigin::new(Some("a"), "a1")), Some("a"));
        assert!(tree.is_expanded("a"));
        assert_eq!(tree.selected(), Some(&project(Some("a"), "a1")));
    }

    #[test]
    fn initial_selection_falls_back_to_the_folder_then_the_top() {
        let mut stale = tree();
        stale.select_initial(Some(&ProjectOrigin::new(Some("b"), "gone")), Some("b"));
        assert_eq!(stale.selected(), Some(&folder("b")));
        assert!(!stale.is_expanded("b"));

        let mut fresh = tree();
        fresh.select_initial(None, None);
        assert_eq!(fresh.selected(), Some(&recents()));

        // Only the first show picks; later shows keep the user's selection.
        fresh.select(folder("b"));
        fresh.select_initial(None, Some("a"));
        assert_eq!(fresh.selected(), Some(&folder("b")));
    }

    /// An untitled project (as at launch) leaves the default folder
    /// collapsed, selected but not opened.
    #[test]
    fn initial_selection_without_an_open_project_keeps_the_folder_collapsed() {
        let mut tree = tree();
        tree.select_initial(None, Some("a"));
        assert!(!tree.is_expanded("a"));
        assert_eq!(tree.selected(), Some(&folder("a")));
    }

    /// Recent comes first and starts expanded, its rows at depth 1.
    #[test]
    fn recent_is_first_and_expanded() {
        let tree = tree_with_recent();
        assert!(tree.is_category_expanded(BrowserCategory::Recent));
        assert_eq!(
            items(&tree)[..4],
            [
                recents(),
                recent(Some("a"), "a1"),
                recent(None, "loose"),
                projects()
            ]
        );
        assert_eq!(tree.rows()[1].depth, 1);
    }

    /// A project listed under Recent and under its folder is two rows:
    /// selecting one never selects the other; a recent row opens and
    /// renames the project.
    #[test]
    fn a_recent_row_is_its_own_row() {
        let mut tree = tree_with_recent();
        tree.select(folder("a"));
        tree.expand();
        let both = [recent(Some("a"), "a1"), project(Some("a"), "a1")];
        for (row, other) in [(&both[0], &both[1]), (&both[1], &both[0])] {
            tree.select(row.clone());
            assert_eq!(tree.selected_index(), tree.index_of(row));
            assert_ne!(tree.index_of(row), tree.index_of(other));
        }

        tree.select(recent(Some("a"), "a1"));
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::OpenProject {
                folder: Some("a".into()),
                name: "a1".into()
            })
        );
        assert_eq!(
            recent(Some("a"), "a1").renamable_name(),
            Some("a1"),
            "renamed as the project row"
        );
        assert_eq!(
            recent(Some("a"), "a1").renamed("b1".into()),
            Some(recent(Some("a"), "b1"))
        );
    }

    /// Delete on a recent row takes it off the list at once, arming
    /// nothing, so the Enter after it opens the project; elsewhere it arms
    /// the delete.
    #[test]
    fn delete_on_a_recent_row_removes_it_from_the_list() {
        let mut tree = tree_with_recent();
        tree.select(recent(Some("a"), "a1"));
        assert_eq!(
            tree.delete_key(),
            Some(BrowserAction::RemoveRecent(ProjectOrigin::new(
                Some("a"),
                "a1"
            )))
        );
        assert!(tree.delete_armed.is_none());
        tree.arm_delete();
        assert!(tree.delete_armed.is_none(), "never armed by the delete key");
        assert_eq!(tree.delete_prompt(), None);
        assert_eq!(
            tree.activate(),
            Some(BrowserAction::OpenProject {
                folder: Some("a".into()),
                name: "a1".into()
            })
        );

        tree.select(project(None, "loose"));
        assert_eq!(tree.delete_key(), None);
        assert!(tree.delete_armed.is_some());

        // Removed, the selection hands over to the next recent row.
        tree.select(recent(Some("a"), "a1"));
        tree.reload(DiskListing {
            recent: vec![ProjectOrigin::new(None, "loose")],
            ..disk(&[("a", &["a2", "a1"]), ("b", &[])], &["loose"], &[])
        });
        assert_eq!(tree.selected(), Some(&recent(None, "loose")));
    }

    /// Left on a recent row goes to the Recent category, not its folder.
    #[test]
    fn left_on_a_recent_row_steps_out_to_recent() {
        let mut tree = tree_with_recent();
        tree.select(recent(Some("a"), "a1"));
        tree.collapse();
        assert_eq!(tree.selected(), Some(&recents()));
        tree.collapse();
        assert!(!items(&tree).contains(&recent(Some("a"), "a1")));
    }

    /// An untitled project selects the newest recent row; an open one its
    /// recent row, leaving its folder collapsed.
    #[test]
    fn initial_selection_prefers_the_recent_rows() {
        let mut untitled = tree_with_recent();
        untitled.select_initial(None, Some("b"));
        assert_eq!(untitled.selected(), Some(&recent(Some("a"), "a1")));
        assert!(!untitled.is_expanded("b"));

        let mut open = tree_with_recent();
        open.select_initial(Some(&ProjectOrigin::new(None, "loose")), None);
        assert_eq!(open.selected(), Some(&recent(None, "loose")));

        let mut in_folder = tree_with_recent();
        in_folder.select_initial(Some(&ProjectOrigin::new(Some("a"), "a1")), Some("a"));
        assert_eq!(in_folder.selected(), Some(&recent(Some("a"), "a1")));
        assert!(!in_folder.is_expanded("a"));

        // Open but not recent: its row under its folder, expanded.
        let mut older = tree_with_recent();
        older.select_initial(Some(&ProjectOrigin::new(Some("a"), "a2")), Some("a"));
        assert_eq!(older.selected(), Some(&project(Some("a"), "a2")));
        assert!(older.is_expanded("a"));
    }

    /// With nothing recent, the first show falls back as before.
    #[test]
    fn initial_selection_with_no_recent_projects_falls_back() {
        let mut untitled = tree();
        untitled.select_initial(None, Some("a"));
        assert_eq!(untitled.selected(), Some(&folder("a")));
        let mut open = tree();
        open.select_initial(Some(&ProjectOrigin::new(Some("a"), "a1")), Some("a"));
        assert_eq!(open.selected(), Some(&project(Some("a"), "a1")));
    }

    #[test]
    fn only_projects_templates_clips_and_folders_are_renamed() {
        assert_eq!(template("Band").renamable_name(), Some("Band"));
        assert_eq!(
            template("Band").renamed("Duo".into()),
            Some(template("Duo"))
        );
        assert_eq!(clip("riff").renamable_name(), Some("riff"));
        assert_eq!(clip("riff").renamed("lick".into()), Some(clip("lick")));
        assert_eq!(
            project(None, "loose").renamed("tight".into()),
            Some(project(None, "tight"))
        );
        assert_eq!(folder("a").renamable_name(), Some("a"));
        assert_eq!(folder("a").renamed("z".into()), Some(folder("z")));
        // The new folder's row has no name yet, and becomes the folder.
        assert_eq!(BrowserItem::NewFolder.renamable_name(), None);
        assert_eq!(
            BrowserItem::NewFolder.renamed("z".into()),
            Some(folder("z"))
        );
        for item in [
            recents(),
            projects(),
            templates(),
            clips(),
            BrowserItem::Plugin(plugin("Diva", "CLAP")),
        ] {
            assert_eq!(item.renamable_name(), None);
            assert_eq!(item.renamed("x".into()), None);
        }
    }

    #[test]
    fn browser_scroll_moves_only_as_far_as_needed() {
        let h = BROWSER_ROW_H;
        // Already wholly visible: stays put.
        assert_eq!(browser_scroll_to_show(0.0, 3.0 * h, 10.0 * h), 0.0);
        // Below: its bottom lands on the list's bottom.
        assert_eq!(browser_scroll_to_show(0.0, 12.0 * h, 10.0 * h), 3.0 * h);
        // Above: its top lands on the list's top.
        assert_eq!(browser_scroll_to_show(5.0 * h, 2.0 * h, 10.0 * h), 2.0 * h);
        // Part-scrolled off the top: brought fully in.
        assert_eq!(browser_scroll_to_show(2.5 * h, 2.0 * h, 10.0 * h), 2.0 * h);
        // Part-cut at the bottom (list not a whole number of rows tall).
        assert_eq!(browser_scroll_to_show(0.0, 9.0 * h, 9.5 * h), 0.5 * h);
        // A list shorter than a row shows the row's top.
        assert_eq!(browser_scroll_to_show(0.0, 4.0 * h, h * 0.5), 4.0 * h);
    }

    #[test]
    fn a_category_button_sits_inside_the_right_end_of_its_row() {
        let row = browser_row_rect(pos2(0.0, 0.0), 240.0, 0.0, 0.0);
        let button = category_button_rect(row);
        assert!(row.contains_rect(button));
        assert_eq!(button.max.x, row.max.x - CATEGORY_BUTTON_RIGHT_X);
        assert_eq!(button.center().y, row.center().y);
        // Clear of the label, which starts at the row's left.
        assert!(button.min.x > row.min.x + row.width() * 0.5);
    }

    #[test]
    fn the_panel_width_is_whole_points_within_its_range() {
        assert_eq!(clamp_browser_width(300.4), 300.0);
        assert_eq!(clamp_browser_width(10.0), BROWSER_W_MIN);
        assert_eq!(clamp_browser_width(5000.0), BROWSER_W_MAX);
        assert_eq!(clamp_browser_width(f32::NAN), BROWSER_W_DEFAULT);
    }

    /// A paste lands in the selected folder, or the selected project's —
    /// under its folder or under Recent — and at the root from the Projects
    /// category or a loose project. Nowhere else: no other category, nor a
    /// template, clip or plugin row.
    #[test]
    fn a_paste_lands_in_the_selected_folder_or_the_selected_projects() {
        assert_eq!(folder("a").paste_folder(), Some(Some("a")));
        assert_eq!(project(Some("a"), "a1").paste_folder(), Some(Some("a")));
        assert_eq!(recent(Some("a"), "a1").paste_folder(), Some(Some("a")));
        assert_eq!(project(None, "loose").paste_folder(), Some(None));
        assert_eq!(recent(None, "loose").paste_folder(), Some(None));
        assert_eq!(projects().paste_folder(), Some(None));
        for item in [
            recents(),
            templates(),
            template("Band"),
            clips(),
            clip("a1_T1_B1"),
            BrowserItem::Category(BrowserCategory::Plugins),
            BrowserItem::NewFolder,
        ] {
            assert_eq!(item.paste_folder(), None, "{item:?}");
        }
    }

    /// A pasted project is selected under its folder, which opens to show
    /// it — the Projects category too, when it was collapsed.
    #[test]
    fn revealing_a_pasted_project_expands_its_folder() {
        let mut tree = tree();
        tree.set_item_expanded(&projects(), false);
        tree.reveal_project(&ProjectOrigin::new(Some("a"), "a1"));
        assert_eq!(tree.selected(), Some(&project(Some("a"), "a1")));
        assert!(items(&tree).contains(&project(Some("a"), "a1")));
        tree.reveal_project(&ProjectOrigin::new(None, "loose"));
        assert_eq!(tree.selected(), Some(&project(None, "loose")));
    }

    /// The footer names where a paste went and, when its name was taken
    /// there, the name it took; a duplicate in its own folder needs only the
    /// name, and a move into its own folder went nowhere.
    #[test]
    fn a_paste_says_where_it_went_and_what_it_was_named() {
        let riff = ProjectOrigin::new(Some("Jams"), "riff");
        let says = |moved, folder, name| pasted_message(moved, &riff, folder, name);
        assert_eq!(says(false, Some("Ideas"), "riff"), "Copied riff to Ideas");
        assert_eq!(says(false, None, "riff"), "Copied riff to Projects");
        assert_eq!(says(false, Some("Jams"), "riff_2"), "Copied riff as riff_2");
        assert_eq!(
            says(false, Some("Ideas"), "riff_2"),
            "Copied riff to Ideas as riff_2"
        );
        assert_eq!(says(true, Some("Ideas"), "riff"), "Moved riff to Ideas");
        assert_eq!(
            says(true, None, "riff_2"),
            "Moved riff to Projects as riff_2"
        );
        assert_eq!(says(true, Some("Jams"), "riff"), "riff is already in Jams");
        let loose = ProjectOrigin::new(None, "loose");
        assert_eq!(
            pasted_message(true, &loose, None, "loose"),
            "loose is already in Projects"
        );
    }

    /// A cut project's rows are its row under its folder and under Recent,
    /// and no other project's, even one of its name elsewhere.
    #[test]
    fn a_cut_dims_the_projects_rows_wherever_they_are_listed() {
        let mut panel = BrowserPanel::default();
        let riff = ProjectOrigin::new(Some("a"), "a1");
        panel.clipboard = Some(BrowserClipboard {
            project: riff.clone(),
            cut: false,
        });
        assert!(
            !panel.is_cut(&project(Some("a"), "a1")),
            "a copy dims nothing"
        );
        panel.clipboard = Some(BrowserClipboard {
            project: riff,
            cut: true,
        });
        assert!(panel.is_cut(&project(Some("a"), "a1")));
        assert!(panel.is_cut(&recent(Some("a"), "a1")));
        assert!(!panel.is_cut(&project(None, "a1")));
        assert!(!panel.is_cut(&project(Some("a"), "a2")));
        assert!(!panel.is_cut(&folder("a")));
    }

    #[test]
    fn scroll_moves_only_as_far_as_needed() {
        assert_eq!(scroll_to_show(0, 3, 10), 0);
        assert_eq!(scroll_to_show(0, 12, 10), 3);
        assert_eq!(scroll_to_show(5, 2, 10), 2);
        assert_eq!(scroll_to_show(5, 14, 10), 5);
    }

    #[test]
    fn footer_and_its_toggle_stay_put_whether_the_panel_shows_or_not() {
        let window = Rect::from_min_max(pos2(0.0, 0.0), pos2(1200.0, 800.0));
        for browser_w in [0.0, BROWSER_W_DEFAULT, BROWSER_W_MAX] {
            let mut canvas = window;
            canvas.max.x -= browser_w;
            let footer = footer_rect(canvas, 760.0, browser_w);
            // Drawn shifted right by the panel's width: the window's edges.
            let shift = vec2(browser_w, 0.0);
            let on_screen = footer.translate(shift);
            assert_eq!((on_screen.min.x, on_screen.max.x), (0.0, 1200.0));
            assert_eq!((footer.min.y, footer.max.y), (760.0, 800.0));
            // The toggle at its left edge, centred on the whole band.
            let toggle = browser_toggle_rect(footer).translate(shift);
            assert_eq!(toggle.min.x, BROWSER_TOGGLE_INSET_X);
            assert_eq!(toggle.center().y, 780.0);
            assert_eq!(toggle.size(), vec2(theme::STATUS_H, theme::STATUS_H));
        }
    }
}
