//! The project dialogs, each centred over the canvas and holding the
//! keyboard while open — every key, nothing falls through:
//!
//! - **Save As** (⌘+⇧+S, and ⌘+S on a project never saved): a name
//!   field, the open project's name (or [`UNTITLED`]) selected, and a
//!   "Save in" dropdown for the destination folder (a click, or ↑/↓ or Space
//!   while it has the keyboard, opens its list; Enter or a click picks, Esc
//!   closes it), with a `+` beside it
//!   (or the new-folder chord, ⌘+⇧+N) that turns the box into a field
//!   for a new folder's name (Enter chooses it, Esc goes back; the folder is
//!   made by the save, so a cancelled Save As leaves nothing on disk). Tab
//!   moves the keyboard name → dropdown → `+` (Enter or Space presses it),
//!   or between the name and the new folder's field while that is open. It
//!   starts at the default folder (`ProjectViewState::default_folder`),
//!   whatever the browser shows or has selected. Enter saves under the typed
//!   name there, makes it the open project and its folder the default one;
//!   Esc cancels. Over another project of that name, Enter asks first (the
//!   replace prompt, below).
//! - **Save as template** (⌘+⌥+S, the browser's TEMPLATES `+`): Save
//!   As with `template` set — the same name field, but "Save in" is the
//!   fixed text `Templates`, with no dropdown or `+`, so the name is the
//!   only stop. Enter writes the open project into the templates folder
//!   (`InputEvent::SaveTemplate`) — over one of that name, once the replace
//!   prompt is answered; the open
//!   project keeps its name, its file and its unsaved state
//!   (`archive/340-templates.md`).
//! - **Unsaved changes**: asked for by the sequencer (`UiEvent::UnsavedChanges`)
//!   when ⌘+N, opening a project from the browser or quitting would
//!   throw away changes. ←/→ move the selection between its buttons (Save
//!   to start with) and Enter presses the selected one; Save saves first (as
//!   ⌘+S would — through Save As for a project never saved, the action
//!   waiting on it). `D` (or ⌘+D) goes on without saving and Esc
//!   cancels, whatever is selected; each is also a button.
//!
//! - **Replace**: Save As's Enter on a name another project (or template)
//!   already has. Cancel / Replace, Replace selected, so Enter, Enter still
//!   replaces; ←/→ move the selection. Cancel or Esc goes back to Save As as
//!   it was, Replace saves over the other file.
//!
//! - **Crash recovery**: up from the first frame of a launch that found a
//!   recovery copy ([`offer_recovery`](Display::offer_recovery)). ←/→ move the
//!   selection between Discard and Restore (Restore to start with) and Enter
//!   presses the selected one. It has no Cancel, so Esc does nothing: the
//!   question has to be answered (`archive/410-crash-recovery.md` decision 9). A
//!   file opened from Finder at launch waits behind it: Discard opens it,
//!   and Restore drops it, so the restored project opens with no prompt.
//!
//! Quitting goes through the same check: a window close is held
//! ([`sync_window_close`](Display::sync_window_close)) until the sequencer
//! approves it.
//!
//! This module decides what the keys and buttons do (Save As's are the text
//! fields' [`field_key`]; [`button_key`], unit-tested);
//! `rendering/modals/project_dialog.rs` draws the dialogs and lays out their
//! buttons. See `060-persistence.md` § Unsaved changes.

use std::iter::once;
use std::ops::Range;

use egui::{Context, Key, Pos2, ViewportCommand, pos2};

use crate::core::input_event::{InputEvent, KeyModifiers};
use crate::core::keymap::Action;
use crate::core::project::{
    ProjectAction, ProjectOrigin, UNTITLED, list_project_folders, project_exists,
    project_folder_name_from_input, project_name_from_input, template_exists,
};
use crate::view::appkit::take_open_document;

use super::Display;
use super::Overlay;
use super::browser::scroll_to_show;
use super::fields::{FieldEvent, TextField, field_key};
use super::project_state::ProjectViewState;
use super::settings::{scroll_by, wheel_rows, window_start};

/// The open project dialog.
pub(super) enum ProjectDialog {
    /// The Save As name field.
    SaveAs(SaveAs),
    /// The Save / Don't Save / Cancel prompt before `action` runs.
    Unsaved {
        /// What runs after Save or Don't Save.
        action: ProjectAction,
        /// The button Enter presses, moved with ←/→.
        selected: DialogButton,
    },
    /// The Cancel / Replace prompt over Save As, whose save would replace
    /// the project or template `name`.
    Replace {
        /// The Save As it came from: Cancel goes back to it, Replace saves
        /// it.
        save_as: Box<SaveAs>,
        /// The project or template it would replace.
        name: String,
        /// The button Enter presses, moved with ←/→.
        selected: DialogButton,
    },
    /// A message with an OK button alone (`UiEvent::Notice`): why a
    /// project didn't open, or a crash's changes weren't restored.
    Notice {
        /// The title, after what it is about.
        title: &'static str,
        /// The text.
        message: String,
    },
    /// The Discard / Restore question a crash left.
    Recovery {
        /// The project the recovery copy holds, `None` for one never saved.
        name: Option<String>,
        /// The button Enter presses, moved with ←/→.
        selected: DialogButton,
    },
}

impl ProjectDialog {
    /// The dialog's button row, left to right; Save As has none.
    pub(super) fn buttons(&self) -> &'static [DialogButton] {
        match self {
            ProjectDialog::SaveAs(_) => &[],
            ProjectDialog::Unsaved { .. } => DialogButton::UNSAVED,
            ProjectDialog::Replace { .. } => DialogButton::REPLACE,
            ProjectDialog::Recovery { .. } => DialogButton::RECOVERY,
            ProjectDialog::Notice { .. } => DialogButton::NOTICE,
        }
    }

    /// The button Enter presses, ←/→ move: every dialog's but Save As's,
    /// which has no buttons.
    pub(super) fn selected(&self) -> Option<DialogButton> {
        match self {
            ProjectDialog::SaveAs(_) => None,
            ProjectDialog::Unsaved { selected, .. }
            | ProjectDialog::Replace { selected, .. }
            | ProjectDialog::Recovery { selected, .. } => Some(*selected),
            ProjectDialog::Notice { .. } => Some(DialogButton::Ok),
        }
    }

    /// [`selected`](Self::selected), to move it; a notice's OK has
    /// nowhere to move.
    fn selected_mut(&mut self) -> Option<&mut DialogButton> {
        match self {
            ProjectDialog::SaveAs(_) | ProjectDialog::Notice { .. } => None,
            ProjectDialog::Unsaved { selected, .. }
            | ProjectDialog::Replace { selected, .. }
            | ProjectDialog::Recovery { selected, .. } => Some(selected),
        }
    }

    /// The dialog Cancel goes back to: the Save As under the replace
    /// prompt; `None` (closing) for the rest.
    fn back(self) -> Option<ProjectDialog> {
        match self {
            ProjectDialog::Replace { save_as, .. } => Some(ProjectDialog::SaveAs(*save_as)),
            _ => None,
        }
    }
}

/// Save As's name field and destination folder.
pub(super) struct SaveAs {
    /// The name field — the open project's name (or [`UNTITLED`]) to start
    /// with.
    pub(super) field: TextField,
    /// The folders ↑/↓ step through: the projects root (`None`), then each
    /// project folder. Read from disk when the dialog opens; a new folder
    /// chosen in [`folder_field`](Self::folder_field) is added at the end,
    /// made only when the project is saved into it.
    folders: Vec<Option<String>>,
    /// Which of `folders` the project is saved into.
    folder_idx: usize,
    /// The folder dropdown's highlighted row while its list is open, `None`
    /// while it is closed.
    list: Option<usize>,
    /// The open list's first shown row: it follows the highlight, and a
    /// wheel or two-finger scroll moves it on its own.
    list_scroll: usize,
    /// Scroll travel not yet a whole row, carried to the next scroll.
    list_wheel: f32,
    /// The new folder's name field over the dropdown's box, while it is
    /// open.
    pub(super) folder_field: Option<TextField>,
    /// What has the keyboard: moved by Tab, a press, and the new folder's
    /// field opening (it takes it) and closing (the name gets it back).
    pub(super) focus: SaveAsFocus,
    /// What runs once the save is sent: the action the unsaved-changes
    /// prompt's Save was answered for, on a project never saved. Esc drops it
    /// with the dialog.
    then: Option<ProjectAction>,
    /// Save as template: the name saves into the templates folder, and the
    /// folder controls aren't there — `folders` is never chosen from.
    pub(super) template: bool,
}

/// What has Save As's keyboard — its Tab stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveAsFocus {
    /// The name field.
    Name,
    /// The folder dropdown, which ↑/↓ and Space drive. Not a stop while the
    /// new folder's field covers it.
    Dropdown,
    /// The `+`, which Enter and Space press. Not a stop while the new
    /// folder's field is open.
    NewFolder,
    /// The new folder's field, while it is open.
    Folder,
}

impl SaveAs {
    /// A Save As with `field`, saving into `folders[folder_idx]` and then
    /// asking for `then` — or, as Save as template (`template`), into the
    /// templates folder, `folders` unused. The name has the keyboard.
    fn new(
        field: TextField,
        folders: Vec<Option<String>>,
        folder_idx: usize,
        then: Option<ProjectAction>,
        template: bool,
    ) -> Self {
        SaveAs {
            field,
            folders,
            folder_idx,
            list: None,
            list_scroll: 0,
            list_wheel: 0.0,
            folder_field: None,
            focus: SaveAsFocus::Name,
            then,
            template,
        }
    }

    /// Whether saving under `name` replaces another file: a template of
    /// that name, or a project of that name in the chosen folder — not the
    /// open project, which a save rewrites anyway. Reads the disk.
    fn replaces(&self, name: &str, project: &ProjectViewState) -> bool {
        if self.template {
            template_exists(name)
        } else {
            let folder = self.folder();
            !project.is_open(folder, name) && project_exists(folder, name)
        }
    }

    /// The Tab stops, in order: the name, the dropdown and the `+` — or,
    /// while the new folder's field is open, the name and that field. Save
    /// as template has the name alone.
    fn focus_stops(&self) -> &'static [SaveAsFocus] {
        if self.template {
            &[SaveAsFocus::Name]
        } else if self.folder_field.is_some() {
            &[SaveAsFocus::Name, SaveAsFocus::Folder]
        } else {
            &[
                SaveAsFocus::Name,
                SaveAsFocus::Dropdown,
                SaveAsFocus::NewFolder,
            ]
        }
    }

    /// The folder the project will be saved into, `None` for the projects
    /// root.
    pub(super) fn folder(&self) -> Option<&str> {
        self.folders[self.folder_idx].as_deref()
    }

    /// The dropdown's `idx`th entry as shown.
    pub(super) fn folder_label(&self, idx: usize) -> &str {
        self.folders[idx].as_deref().unwrap_or(ROOT_LABEL)
    }

    /// The chosen entry's index in the dropdown.
    pub(super) fn folder_idx(&self) -> usize {
        self.folder_idx
    }

    /// The open list's highlighted row, `None` while it is closed.
    pub(super) fn list_highlight(&self) -> Option<usize> {
        self.list
    }

    /// The rows the open list shows: at most [`LIST_MAX_ROWS`], from its
    /// scroll.
    pub(super) fn list_window(&self) -> Range<usize> {
        let len = self.folders.len();
        let start = window_start(self.list_scroll, len, LIST_MAX_ROWS);
        start..(start + LIST_MAX_ROWS).min(len)
    }

    /// Highlights `row` of the list, opening it, and scrolls it into view.
    fn highlight(&mut self, row: usize) {
        self.list = Some(row);
        self.list_scroll = scroll_to_show(self.list_scroll, row, LIST_MAX_ROWS);
    }

    /// A press on the dropdown's box: opens the list on the chosen folder,
    /// or closes it.
    fn toggle_list(&mut self) {
        if self.list.take().is_none() {
            self.open_list();
        }
    }

    /// Opens the list on the chosen folder — at the window's foot when it
    /// is past the first [`LIST_MAX_ROWS`].
    fn open_list(&mut self) {
        self.list_scroll = 0;
        self.highlight(self.folder_idx);
    }

    /// ↑/↓: opens a closed list on the chosen folder; on an open one moves
    /// the highlight `step` rows, stopping at either end. Only while the
    /// dropdown has the keyboard.
    fn move_highlight(&mut self, step: isize) {
        if self.focus != SaveAsFocus::Dropdown {
            return;
        }
        let last = self.folders.len() as isize - 1;
        match self.list {
            Some(row) => self.highlight((row as isize + step).clamp(0, last) as usize),
            None => self.open_list(),
        }
    }

    /// A wheel or two-finger scroll of `delta_y` points over the open list,
    /// `row_h` points a row: scrolls it a row per row height of travel,
    /// content following the fingers, leaving the highlight where it is.
    /// Nothing while the list is closed.
    fn scroll_list(&mut self, delta_y: f32, row_h: f32) {
        if self.list.is_none() {
            return;
        }
        let rows = wheel_rows(&mut self.list_wheel, delta_y, row_h);
        self.list_scroll = scroll_by(self.list_scroll, rows, self.folders.len(), LIST_MAX_ROWS);
    }

    /// Chooses the dropdown's `idx`th folder and closes the list.
    fn choose_folder(&mut self, idx: usize) {
        self.folder_idx = idx.min(self.folders.len() - 1);
        self.list = None;
    }

    /// The `+`, or the new-folder chord: closes the list and opens the new
    /// folder's field, empty, with the keyboard — or, already open, gives it
    /// the keyboard.
    fn open_folder_field(&mut self) {
        self.list = None;
        self.folder_field
            .get_or_insert_with(|| TextField::new(String::new()));
        self.focus = SaveAsFocus::Folder;
    }

    /// Closes the new folder's field, choosing nothing; the name gets the
    /// keyboard.
    fn close_folder_field(&mut self) {
        self.folder_field = None;
        self.focus = SaveAsFocus::Name;
    }

    /// Tab (`step` 1) or ⇧Tab (-1): moves the keyboard to the next or
    /// previous of the [`focus_stops`](Self::focus_stops), round from the
    /// last to the first. Closes the list.
    fn switch_focus(&mut self, step: isize) {
        self.list = None;
        let stops = self.focus_stops();
        let idx = stops.iter().position(|&f| f == self.focus).unwrap_or(0) as isize;
        self.focus = stops[(idx + step).rem_euclid(stops.len() as isize) as usize];
    }

    /// Space: opens or closes the list while the dropdown has the keyboard,
    /// presses the `+` while it has it; nothing on a field, which types it.
    fn press(&mut self) {
        match self.focus {
            SaveAsFocus::Dropdown => self.toggle_list(),
            SaveAsFocus::NewFolder => self.open_folder_field(),
            SaveAsFocus::Name | SaveAsFocus::Folder => {}
        }
    }

    /// Closes the new folder's field, choosing the folder typed in it: one
    /// already listed under that name (in any case — the volume may not tell
    /// them apart), else a new entry. A blank name chooses nothing; one that
    /// isn't a folder name ([`project_folder_name_from_input`]) keeps the
    /// field open, its note saying why.
    /// Returns whether the field closed.
    fn commit_folder_field(&mut self) -> bool {
        let Some(field) = &self.folder_field else {
            return true;
        };
        if !field.text.trim().is_empty() {
            let Some(name) = project_folder_name_from_input(&field.text) else {
                return false;
            };
            let key = name.to_lowercase();
            let listed = self
                .folders
                .iter()
                .position(|f| f.as_ref().is_some_and(|f| f.to_lowercase() == key));
            self.folder_idx = listed.unwrap_or_else(|| {
                self.folders.push(Some(name));
                self.folders.len() - 1
            });
        }
        self.close_folder_field();
        true
    }

    /// Whether the new folder's field holds a name Enter would refuse — not
    /// a blank one, which chooses nothing.
    pub(super) fn folder_refused(&self) -> bool {
        self.folder_field.as_ref().is_some_and(|field| {
            !field.text.trim().is_empty() && project_folder_name_from_input(&field.text).is_none()
        })
    }

    /// Enter, while the list is open, the `+` has the keyboard or the new
    /// folder's field is open: picks the highlighted folder, presses the `+`,
    /// or takes the typed folder. Returns whether that was all — else Enter
    /// saves. From the name field, the typed folder is taken and the project
    /// saved into it; a refused folder name stops the save and hands the
    /// folder's field the keyboard.
    fn enter(&mut self) -> bool {
        if let Some(row) = self.list {
            self.choose_folder(row);
        } else if self.focus == SaveAsFocus::NewFolder {
            self.open_folder_field();
        } else if self.folder_field.is_some() {
            // Closing the field hands the name the keyboard: ask first.
            let from_name = self.focus == SaveAsFocus::Name;
            if !self.commit_folder_field() {
                self.focus = SaveAsFocus::Folder;
            } else if from_name {
                return false;
            }
        } else {
            return false;
        }
        true
    }

    /// Save As's own keys: ↑/↓, the new-folder chord (nothing in Save as
    /// template, which has no folders to choose), Tab and Space.
    fn key(&mut self, key: DialogKey) {
        match key {
            DialogKey::Folder(step) => self.move_highlight(step),
            DialogKey::NewFolder if !self.template => self.open_folder_field(),
            DialogKey::SwitchFocus(step) => self.switch_focus(step),
            DialogKey::Press => self.press(),
            _ => {}
        }
    }

    /// A press on `hit` (`None`: elsewhere). While the new folder's field is
    /// open, a press on it or on the name field gives that field the
    /// keyboard, and a press anywhere else takes the typed folder. Else the
    /// dropdown's box opens or closes the list and a row of it chooses that
    /// folder — either giving the dropdown the keyboard — the `+` opens the
    /// new folder's field, the name field gets the keyboard back, and
    /// anywhere else closes the list.
    fn click(&mut self, hit: Option<SaveAsHit>) {
        if self.folder_field.is_some() {
            match hit {
                Some(SaveAsHit::Box) => self.focus = SaveAsFocus::Folder,
                Some(SaveAsHit::Name) => self.focus = SaveAsFocus::Name,
                _ => {
                    self.commit_folder_field();
                }
            }
            return;
        }
        match hit {
            Some(SaveAsHit::Box) => {
                self.focus = SaveAsFocus::Dropdown;
                self.toggle_list();
            }
            Some(SaveAsHit::Row(idx)) => {
                self.focus = SaveAsFocus::Dropdown;
                self.choose_folder(idx);
            }
            Some(SaveAsHit::NewFolder) => self.open_folder_field(),
            Some(SaveAsHit::Name) => {
                self.list = None;
                self.focus = SaveAsFocus::Name;
            }
            None => self.list = None,
        }
    }

    /// Esc, while the new folder's field or the list is open: closes it,
    /// choosing nothing. Returns whether it did — else Esc cancels.
    fn escape(&mut self) -> bool {
        if self.folder_field.is_some() {
            self.close_folder_field();
            true
        } else {
            self.list.take().is_some()
        }
    }
}

/// What a press in Save As lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveAsHit {
    /// The dropdown's box.
    Box,
    /// This entry of the open list.
    Row(usize),
    /// The `+` beside the box.
    NewFolder,
    /// The name field.
    Name,
}

/// How the root of the projects folder reads in the dropdown.
const ROOT_LABEL: &str = "Projects";

/// Most rows the open dropdown list shows at once.
pub(super) const LIST_MAX_ROWS: usize = 8;

/// Save As's keymap: ↑/↓ open the folder list and move through it, the
/// new-folder chord (`new_folder`, the keymap's [`Action::NewProjectFolder`])
/// opens the new folder's field, Tab (⇧Tab) moves the keyboard to the next
/// (previous) stop ([`SaveAs::focus_stops`]), Space presses the dropdown or the `+`,
/// Enter saves (or picks the highlighted folder, presses the `+`, or takes
/// the typed folder), Esc
/// cancels (or closes the list or the field), the rest is typing
/// ([`field_key`]).
fn save_as_key(key: Key, modifiers: KeyModifiers, new_folder: bool) -> DialogKey {
    match key {
        _ if new_folder => DialogKey::NewFolder,
        Key::Tab => DialogKey::SwitchFocus(if modifiers.shift { -1 } else { 1 }),
        Key::Space => DialogKey::Press,
        Key::ArrowUp => DialogKey::Folder(-1),
        Key::ArrowDown => DialogKey::Folder(1),
        _ => field_key(key).into(),
    }
}

/// What a key does while a project dialog is open.
#[derive(Debug, PartialEq)]
enum DialogKey {
    /// Save As: ↑/↓ — opens the folder list, then moves its highlight this
    /// many rows.
    Folder(isize),
    /// Save As: open the new folder's field.
    NewFolder,
    /// Save As: move the keyboard this many Tab stops on.
    SwitchFocus(isize),
    /// Save As: Space — press the dropdown or the `+`, whichever has the
    /// keyboard.
    Press,
    /// Save As: a press at this canvas point, on the folder dropdown or
    /// away from it.
    Click(Pos2),
    /// Save As: a wheel or two-finger scroll of this many points — the open
    /// folder list scrolls.
    Scroll(f32),
    /// Save As: save under the typed name. The prompt: save, then go on.
    /// The recovery question: restore.
    Confirm,
    /// The prompt: go on without saving. The recovery question: discard.
    Discard,
    /// Close the dialog, doing nothing.
    Cancel,
    /// The prompt or the recovery question: select this button.
    Select(DialogButton),
    /// Typing, or a key with no meaning here: nothing else gets it.
    Swallow,
}

impl From<FieldEvent> for DialogKey {
    /// Save As's key, from the text fields' keymap ([`field_key`]): Enter
    /// saves, Esc cancels, the rest is typing.
    fn from(event: FieldEvent) -> Self {
        match event {
            FieldEvent::Commit => DialogKey::Confirm,
            FieldEvent::Cancel => DialogKey::Cancel,
            _ => DialogKey::Swallow,
        }
    }
}

/// A button of the prompt's or the recovery question's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogButton {
    /// The prompt: close it, doing nothing.
    Cancel,
    /// The prompt: go on without saving.
    DontSave,
    /// The prompt: save, then go on.
    Save,
    /// The replace prompt: save over the other file.
    Replace,
    /// The recovery question: delete the copy.
    Discard,
    /// The recovery question: open it.
    Restore,
    /// A notice: close it.
    Ok,
}

impl DialogButton {
    /// The prompt's row, left to right.
    pub(super) const UNSAVED: &[DialogButton] = &[
        DialogButton::Cancel,
        DialogButton::DontSave,
        DialogButton::Save,
    ];

    /// The replace prompt's row, left to right.
    pub(super) const REPLACE: &[DialogButton] = &[DialogButton::Cancel, DialogButton::Replace];

    /// The recovery question's row, left to right.
    pub(super) const RECOVERY: &[DialogButton] = &[DialogButton::Discard, DialogButton::Restore];

    /// A notice's row.
    pub(super) const NOTICE: &[DialogButton] = &[DialogButton::Ok];

    /// The button's label.
    pub(super) fn label(self) -> &'static str {
        match self {
            DialogButton::Cancel => "Cancel",
            DialogButton::DontSave => "Don't Save",
            DialogButton::Save => "Save",
            DialogButton::Replace => "Replace",
            DialogButton::Discard => "Discard",
            DialogButton::Restore => "Restore",
            DialogButton::Ok => "OK",
        }
    }

    /// The button `step` places along `row`, stopping at either end rather
    /// than wrapping (cf. `SettingsTab::stepped`).
    fn stepped(self, row: &[DialogButton], step: isize) -> DialogButton {
        let last = row.len() as isize - 1;
        let idx = row.iter().position(|&b| b == self).unwrap_or(0) as isize;
        row[(idx + step).clamp(0, last) as usize]
    }

    /// What clicking it does — the same as its key.
    fn key(self) -> DialogKey {
        match self {
            // A notice's OK answers nothing: it closes, as a Cancel does.
            DialogButton::Cancel | DialogButton::Ok => DialogKey::Cancel,
            DialogButton::DontSave | DialogButton::Discard => DialogKey::Discard,
            DialogButton::Save | DialogButton::Replace | DialogButton::Restore => {
                DialogKey::Confirm
            }
        }
    }
}

/// The button a click on a prompt presses: the one the mouse went down on,
/// and only if it comes up on that same button. Moving off before letting go
/// takes the click back, as with any desktop button; a press outside every
/// button presses nothing wherever it ends.
fn clicked_button(
    pressed: Option<DialogButton>,
    released: Option<DialogButton>,
) -> Option<DialogButton> {
    pressed.filter(|&button| released == Some(button))
}

/// The keymap of a dialog with the button `row`, `selected` the selected one:
/// ←/→ select the one beside it, Enter presses it, Esc cancels where the row
/// has a Cancel; nothing else does anything.
fn button_key(key: Key, selected: DialogButton, row: &[DialogButton]) -> DialogKey {
    match key {
        Key::ArrowLeft => DialogKey::Select(selected.stepped(row, -1)),
        Key::ArrowRight => DialogKey::Select(selected.stepped(row, 1)),
        Key::Enter => selected.key(),
        // Esc presses the row's closing button, where it has one: the
        // recovery question has none, and has to be answered.
        Key::Escape if row.iter().any(|button| button.key() == DialogKey::Cancel) => {
            DialogKey::Cancel
        }
        _ => DialogKey::Swallow,
    }
}

impl Display {
    /// Asks the sequencer to run `action`, which it does at once unless the
    /// project has unsaved changes (then it asks for the prompt). Ignored
    /// while a project dialog is open. Plugin presets aren't captured first:
    /// the check leaves them out (`project::fingerprint`).
    pub(super) fn request_project_action(&mut self, action: ProjectAction) {
        if self.project_dialog.is_some() {
            return;
        }
        self.input_event_tx
            .send(InputEvent::ProjectAction {
                action,
                discard_changes: false,
            })
            .ok();
    }

    /// Once a frame, after the sequencer's replies: holds a window close —
    /// the close button, or ⌘Q, which macOS routes to it (`appkit.rs`) —
    /// for the unsaved-changes check, and closes the window once quitting
    /// is approved (`UiEvent::QuitApproved`). An open Save As gives way to
    /// the close; an open prompt keeps it held.
    pub(super) fn sync_window_close(&mut self, ctx: &Context) {
        if self.quit_approved {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if matches!(self.project_dialog, Some(ProjectDialog::SaveAs(_))) {
                self.project_dialog = None;
            }
            self.request_project_action(ProjectAction::Quit);
        }
    }

    /// Once a frame: asks to open the `.stev` Finder handed over
    /// (`appkit::take_open_document`), through the unsaved-changes check,
    /// like the browser's Enter. It waits while a project dialog, a field or
    /// the plugin restore has the keyboard; Settings stays up over the
    /// opened project, as for the app menu's items. At launch it waits for
    /// the first frame, and replaces the empty startup project. It waits
    /// behind the recovery question too: Discard lets it through, and Restore
    /// drops it, so it never opens over the restored project
    /// (`archive/410-crash-recovery.md` decision 9).
    pub(super) fn sync_open_document(&mut self) {
        if self.keyboard_taken() && self.overlay != Some(Overlay::Settings) {
            return;
        }
        if let Some(path) = take_open_document() {
            self.request_project_action(ProjectAction::OpenFile { path });
        }
    }

    /// Whether the main window shows something a floating plugin editor
    /// must not cover: a project dialog, or the settings modal (which `⌘,`
    /// opens from an editor too). The editors go behind it while it shows
    /// ([`sync_main_window_modal`](Self::sync_main_window_modal)).
    pub(super) fn main_window_modal(&self) -> bool {
        self.project_dialog.is_some() || self.overlay == Some(Overlay::Settings)
    }

    /// Once a frame: when a project dialog or the settings modal opens
    /// ([`main_window_modal`](Self::main_window_modal)), brings the main
    /// window to the front and gives it the keyboard — it may have been
    /// asked for from a plugin editor (⌘Q, ⌘,) — and wakes the next frame
    /// either way it changes, whose plugin pump lowers the floating editors
    /// under it, or floats them again (`InstrumentEditor::pump`). The raise
    /// waits for that next frame: this frame's pump ran before `ui`, so the
    /// editors still float now, and a window raised under them stays there.
    pub(super) fn sync_main_window_modal(&mut self, ctx: &Context) {
        if std::mem::take(&mut self.raise_main_window) {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        let open = self.main_window_modal();
        if open == self.main_window_modal_shown {
            return;
        }
        self.main_window_modal_shown = open;
        self.raise_main_window = open;
        self.dialog_press = None;
        ctx.request_repaint();
    }

    /// The name Save As and Save as template start with, selected: the open
    /// project's — or [`UNTITLED`] for one never saved.
    fn save_as_name(&self) -> TextField {
        let text = self.project.name().unwrap_or(UNTITLED).to_owned();
        TextField::new(text)
    }

    /// Opens Save as template (⌘+⌥+S, the TEMPLATES row's `+`) with
    /// the open project's name selected.
    pub(super) fn open_save_template(&mut self) {
        let save_as = SaveAs::new(self.save_as_name(), vec![None], 0, None, true);
        self.project_dialog = Some(ProjectDialog::SaveAs(save_as));
    }

    /// Opens Save As with the open project's name — or [`UNTITLED`] for one
    /// never saved — selected, in the default folder; `then` runs after the
    /// save.
    pub(super) fn open_save_as(&mut self, then: Option<ProjectAction>) {
        let default = self.project.default_folder.clone();
        let mut folders: Vec<Option<String>> = once(None)
            .chain(list_project_folders().into_iter().map(Some))
            .collect();
        let folder_idx = folders
            .iter()
            .position(|f| *f == default)
            .unwrap_or_else(|| {
                folders.push(default);
                folders.len() - 1
            });
        let save_as = SaveAs::new(self.save_as_name(), folders, folder_idx, then, false);
        self.project_dialog = Some(ProjectDialog::SaveAs(save_as));
    }

    /// Opens the unsaved-changes prompt before `action` — unless a dialog is
    /// already open, which can't have asked for it. A notice asked for
    /// nothing either, so it gives way: it waits again at the head of the
    /// queue, and the prompt goes up.
    pub(super) fn open_unsaved_prompt(&mut self, action: ProjectAction) {
        if matches!(self.project_dialog, Some(ProjectDialog::Notice { .. }))
            && let Some(notice) = self.project_dialog.take()
        {
            self.pending_notices.push_front(notice);
        }
        if self.project_dialog.is_none() {
            self.project_dialog = Some(ProjectDialog::Unsaved {
                action,
                selected: DialogButton::Save,
            });
        }
    }

    /// Opens the recovery question about the project `name` (`None`: one
    /// never saved). For startup, ahead of the first frame: a file opened
    /// from Finder at launch would replace the startup project on it
    /// (`archive/410-crash-recovery.md` decision 9).
    pub(crate) fn offer_recovery(&mut self, name: Option<String>) {
        self.project_dialog = Some(ProjectDialog::Recovery {
            name,
            selected: DialogButton::Restore,
        });
    }

    /// Saves the project under `name` in `folder`, then asks for `then`.
    /// `name` becomes the open project and `folder` the current one only
    /// once the file is written (`UiEvent::ProjectSaved`): a failed save
    /// leaves them as they were. Each live plugin's preset is captured
    /// first: those events queue ahead of `ConfirmFilename` on the same
    /// channel, so the sequencer applies them before it serializes the
    /// project — and `then` queues after it, so the sequencer runs it now
    /// that nothing is unsaved, or prompts again if the save failed.
    fn save_project_as(
        &mut self,
        name: String,
        folder: Option<String>,
        then: Option<ProjectAction>,
    ) {
        self.capture_instrument_states();
        self.input_event_tx
            .send(InputEvent::ConfirmFilename {
                filename: name,
                folder,
            })
            .ok();
        if let Some(action) = then {
            self.request_project_action(action);
        }
    }

    /// Writes the open project as the template `name`, its live plugins'
    /// presets captured first, as [`save_project_as`](Self::save_project_as)
    /// does. The open project stays as it was.
    fn save_template(&mut self, name: String) {
        self.capture_instrument_states();
        self.input_event_tx
            .send(InputEvent::SaveTemplate { name })
            .ok();
    }

    /// Saves under the open project's name — or opens Save As for a project
    /// never saved — then asks for `then`: ⌘+S (`None`), the prompt's
    /// Save (its action).
    pub(super) fn save_project(&mut self, then: Option<ProjectAction>) {
        match self.project.open().cloned() {
            Some(ProjectOrigin { folder, name }) => self.save_project_as(name, folder, then),
            None => self.open_save_as(then),
        }
    }

    /// While a project dialog is open it gets first look at every event: it
    /// takes every key and the clipboard chords (Save As's text field reads
    /// them on its own), every press and release — a prompt button acts on a
    /// click, down and up on the same button ([`clicked_button`]), so moving
    /// off it before letting go takes the click back — and the rest of the
    /// pointer: moves, the wheel (Save As's open folder list scrolls) and file
    /// drags, so the view under it never reacts. A key drops a button held
    /// down. Returns whether the event was consumed.
    pub(super) fn handle_project_dialog_input_event(&mut self, event: &InputEvent) -> bool {
        let Some(dialog) = &self.project_dialog else {
            return false;
        };
        let key = match (event, dialog) {
            // The text fields' keymap, but no click-away commit: a modal
            // takes every press.
            (&InputEvent::KeyPressed { key, modifiers }, ProjectDialog::SaveAs(_)) => {
                let action = self
                    .keymap
                    .resolve_press(key, modifiers, self.focused_pane());
                save_as_key(key, modifiers, action == Some(Action::NewProjectFolder))
            }
            (&InputEvent::KeyPressed { key, .. }, _) => {
                self.dialog_press = None;
                dialog.selected().map_or(DialogKey::Swallow, |selected| {
                    button_key(key, selected, dialog.buttons())
                })
            }
            (&InputEvent::MouseClicked { x, y, .. }, ProjectDialog::SaveAs(_)) => {
                self.dialog_press = None;
                DialogKey::Click(pos2(x, y))
            }
            (&InputEvent::MouseClicked { x, y, .. }, _) => {
                self.dialog_press = self.dialog_button_at(pos2(x, y));
                DialogKey::Swallow
            }
            // `MouseReleased` carries no position: the pointer's last one is
            // where it came up (the poller's `MouseMoved` went first).
            (InputEvent::MouseReleased, _) => {
                let released = self
                    .modal_pointer()
                    .and_then(|pos| self.dialog_button_at(pos));
                clicked_button(self.dialog_press.take(), released)
                    .map_or(DialogKey::Swallow, DialogButton::key)
            }
            (&InputEvent::TimelineScroll { delta_y, .. }, ProjectDialog::SaveAs(_)) => {
                DialogKey::Scroll(delta_y)
            }
            // The pointer is the dialog's alone, as the keyboard is: nothing
            // under it hovers, drags or scrolls.
            (
                InputEvent::Copy { .. }
                | InputEvent::Cut { .. }
                | InputEvent::Paste { .. }
                | InputEvent::MouseDoubleClicked { .. }
                | InputEvent::MouseMoved { .. }
                | InputEvent::PointerMotion { .. }
                | InputEvent::TimelineScroll { .. }
                | InputEvent::TimelineZoom { .. }
                | InputEvent::FileDragEntered { .. }
                | InputEvent::FileDragLeft
                | InputEvent::FileDropped { .. },
                _,
            ) => DialogKey::Swallow,
            _ => return false,
        };
        match key {
            DialogKey::Confirm => {
                if !self.save_as_mut().is_some_and(SaveAs::enter) {
                    self.confirm_project_dialog();
                }
            }
            DialogKey::Discard => self.discard_project_changes(),
            DialogKey::Cancel => {
                if !self.save_as_mut().is_some_and(SaveAs::escape) {
                    self.project_dialog = self.project_dialog.take().and_then(ProjectDialog::back);
                }
            }
            key @ (DialogKey::Folder(_)
            | DialogKey::NewFolder
            | DialogKey::SwitchFocus(_)
            | DialogKey::Press) => {
                if let Some(save_as) = self.save_as_mut() {
                    save_as.key(key);
                }
            }
            DialogKey::Click(pos) => {
                let hit = self.save_as_hit_at(pos);
                if let Some(save_as) = self.save_as_mut() {
                    save_as.click(hit);
                }
            }
            DialogKey::Scroll(delta_y) => {
                if let Some(save_as) = self.save_as_mut() {
                    save_as.scroll_list(delta_y, Self::DIALOG_LIST_ROW_H);
                }
            }
            DialogKey::Select(button) => {
                if let Some(selected) = self
                    .project_dialog
                    .as_mut()
                    .and_then(ProjectDialog::selected_mut)
                {
                    *selected = button;
                }
            }
            DialogKey::Swallow => {}
        }
        true
    }

    /// The open Save As, if that is the dialog.
    fn save_as_mut(&mut self) -> Option<&mut SaveAs> {
        match &mut self.project_dialog {
            Some(ProjectDialog::SaveAs(save_as)) => Some(save_as),
            _ => None,
        }
    }

    /// Enter, or the prompt's Save. Save As with a name that isn't one
    /// stays open (its hint says why); with one that replaces another
    /// project or template, the replace prompt asks first; else it saves
    /// ([`save_as_confirmed`](Self::save_as_confirmed)). The replace
    /// prompt's Replace saves. The prompt saves and asks for its action again — through
    /// Save As for a project never saved. The recovery question restores. A
    /// notice has nothing to confirm: its OK closes it, as a Cancel.
    fn confirm_project_dialog(&mut self) {
        match self.project_dialog.take() {
            Some(ProjectDialog::SaveAs(save_as)) => {
                let Some(name) = project_name_from_input(&save_as.field.text) else {
                    self.project_dialog = Some(ProjectDialog::SaveAs(save_as));
                    return;
                };
                if save_as.replaces(&name, &self.project) {
                    self.project_dialog = Some(ProjectDialog::Replace {
                        save_as: Box::new(save_as),
                        name,
                        selected: DialogButton::Replace,
                    });
                } else {
                    self.save_as_confirmed(save_as, name);
                }
            }
            Some(ProjectDialog::Replace { save_as, name, .. }) => {
                self.save_as_confirmed(*save_as, name)
            }
            Some(ProjectDialog::Unsaved { action, .. }) => self.save_project(Some(action)),
            Some(ProjectDialog::Recovery { .. }) => {
                // The restored project is what opens: a file Finder asked for
                // at launch is dropped, not opened over it. The overlay is up
                // from now, not only once plugins stage: nothing acts in the
                // gap before the project is in, and its `ProjectLoaded`
                // closes it. It draws nothing until there is a staging.
                take_open_document();
                self.overlay = Some(Overlay::RestoringInstruments);
                self.input_event_tx
                    .send(InputEvent::AnswerRecovery { restore: true })
                    .ok();
            }
            Some(ProjectDialog::Notice { .. }) | None => {}
        }
    }

    /// Save As's save under `name`, any replacing agreed: saves and asks
    /// for the action waiting on it, if any — or, as Save as template,
    /// writes the template.
    fn save_as_confirmed(&mut self, save_as: SaveAs, name: String) {
        if save_as.template {
            self.save_template(name);
        } else {
            let folder = save_as.folder().map(str::to_owned);
            self.save_project_as(name, folder, save_as.then);
        }
    }

    /// The prompt's Don't Save: runs its action, changes and all. The
    /// recovery question's Discard: the copy goes.
    fn discard_project_changes(&mut self) {
        let event = match self.project_dialog.take() {
            Some(ProjectDialog::Unsaved { action, .. }) => InputEvent::ProjectAction {
                action,
                discard_changes: true,
            },
            Some(ProjectDialog::Recovery { .. }) => InputEvent::AnswerRecovery { restore: false },
            _ => return,
        };
        self.input_event_tx.send(event).ok();
    }
}

#[cfg(test)]
mod tests {
    use egui::Key;

    use crate::core::input_event::KeyModifiers;
    use crate::view::display::fields::TextField;

    use super::{
        DialogButton, DialogKey, LIST_MAX_ROWS, ProjectDialog, SaveAs, SaveAsFocus, SaveAsHit,
        button_key, clicked_button, field_key, save_as_key,
    };

    /// The prompt's keymap.
    fn unsaved_key(key: Key, selected: DialogButton) -> DialogKey {
        button_key(key, selected, DialogButton::UNSAVED)
    }

    /// The recovery question's keymap.
    fn recovery_key(key: Key, selected: DialogButton) -> DialogKey {
        button_key(key, selected, DialogButton::RECOVERY)
    }

    /// A notice has one button, OK, selected and going nowhere: Enter and
    /// Esc both close it, and closing leaves no dialog behind.
    #[test]
    fn a_notice_closes_with_enter_or_esc() {
        let notice = ProjectDialog::Notice {
            title: "OPEN",
            message: "Could not open \"Song\"".to_owned(),
        };
        assert_eq!(notice.buttons(), DialogButton::NOTICE);
        assert_eq!(notice.selected(), Some(DialogButton::Ok));
        let key = |key| button_key(key, DialogButton::Ok, DialogButton::NOTICE);
        assert_eq!(key(Key::Enter), DialogKey::Cancel);
        assert_eq!(key(Key::Escape), DialogKey::Cancel);
        assert_eq!(key(Key::ArrowLeft), DialogKey::Select(DialogButton::Ok));
        assert!(notice.back().is_none());
    }

    /// A button acts only when the mouse goes down and comes up on it:
    /// moving off before letting go, onto another button or onto nothing,
    /// takes the click back, and a press outside every button presses
    /// nothing even if it comes up on one (#45).
    #[test]
    fn a_button_acts_on_release_over_the_one_pressed() {
        use DialogButton::{Cancel, DontSave, Save};
        assert_eq!(
            clicked_button(Some(DontSave), Some(DontSave)),
            Some(DontSave)
        );
        assert_eq!(clicked_button(Some(DontSave), None), None);
        assert_eq!(clicked_button(Some(DontSave), Some(Save)), None);
        assert_eq!(clicked_button(Some(Cancel), Some(DontSave)), None);
        assert_eq!(clicked_button(None, Some(Save)), None);
        assert_eq!(clicked_button(None, None), None);
    }

    /// ←/→ pick a side and stay there, Enter presses the selected button,
    /// and Esc is no answer: the question has no Cancel.
    #[test]
    fn the_recovery_question_has_to_be_answered() {
        assert_eq!(
            recovery_key(Key::ArrowLeft, DialogButton::Restore),
            DialogKey::Select(DialogButton::Discard)
        );
        assert_eq!(
            recovery_key(Key::ArrowLeft, DialogButton::Discard),
            DialogKey::Select(DialogButton::Discard)
        );
        assert_eq!(
            recovery_key(Key::ArrowRight, DialogButton::Discard),
            DialogKey::Select(DialogButton::Restore)
        );
        assert_eq!(
            recovery_key(Key::Enter, DialogButton::Restore),
            DialogKey::Confirm
        );
        assert_eq!(
            recovery_key(Key::Enter, DialogButton::Discard),
            DialogKey::Discard
        );
        assert_eq!(
            recovery_key(Key::Escape, DialogButton::Restore),
            DialogKey::Swallow
        );
        assert_eq!(
            recovery_key(Key::D, DialogButton::Restore),
            DialogKey::Swallow
        );
    }

    /// A Save As over the root and folders `a`, `b`, `c`, starting at `idx`.
    fn save_as(idx: usize) -> SaveAs {
        let folders = vec![None, Some("a".into()), Some("b".into()), Some("c".into())];
        SaveAs::new(TextField::new(String::new()), folders, idx, None, false)
    }

    /// A Save As over the root and `len - 1` folders, starting at `idx`.
    fn save_as_over(len: usize, idx: usize) -> SaveAs {
        let mut save_as = save_as(idx);
        save_as.folders = (0..len).map(|i| (i > 0).then(|| format!("f{i}"))).collect();
        save_as
    }

    /// `save_as` with `text` typed in its new folder's field.
    fn typed_folder(mut save_as: SaveAs, text: &str) -> SaveAs {
        save_as.open_folder_field();
        save_as.folder_field.as_mut().unwrap().text = text.to_owned();
        save_as
    }

    /// A new folder's name is chosen as a new entry at the end of the list,
    /// to be made by the save; a listed folder's name, in any case, chooses
    /// that folder rather than adding it again.
    #[test]
    fn a_typed_folder_is_chosen_new_or_listed() {
        let mut new = typed_folder(save_as(0), "  Album ");
        assert!(new.enter());
        assert_eq!(new.folder(), Some("Album"));
        assert_eq!(new.folders.len(), 5);
        assert!(new.folder_field.is_none());

        let mut listed = typed_folder(save_as(0), "B");
        assert!(listed.enter());
        assert_eq!((listed.folder(), listed.folders.len()), (Some("b"), 4));
    }

    /// A blank name closes the field choosing nothing; a name that isn't a
    /// folder name — the clips folder's too — keeps it open; Esc closes it
    /// and keeps the folder that was chosen.
    #[test]
    fn a_blank_or_refused_folder_name_chooses_nothing() {
        let mut blank = typed_folder(save_as(2), "  ");
        assert!(blank.enter());
        assert_eq!((blank.folder(), blank.folders.len()), (Some("b"), 4));
        assert!(blank.folder_field.is_none());

        for refused in ["a/b", "Clips", ".hidden"] {
            let mut save_as = typed_folder(save_as(2), refused);
            assert!(save_as.enter());
            assert!(save_as.folder_field.is_some(), "{refused}");
            assert_eq!(save_as.folder(), Some("b"));
        }

        let mut escaped = typed_folder(save_as(2), "Album");
        assert!(escaped.escape());
        assert_eq!((escaped.folder(), escaped.folders.len()), (Some("b"), 4));
        assert!(!escaped.escape());
    }

    /// While the new folder's field is open, a press on either field gives
    /// it the keyboard and a press elsewhere takes the typed folder; else a
    /// press on the box or a row gives the dropdown the keyboard.
    #[test]
    fn a_press_moves_the_keyboard_or_takes_the_folder() {
        use SaveAsFocus::{Dropdown, Folder, Name};
        let mut save_as = typed_folder(save_as(0), "Album");
        save_as.click(Some(SaveAsHit::Name));
        assert_eq!(save_as.focus, Name);
        save_as.click(Some(SaveAsHit::Box));
        assert_eq!(save_as.focus, Folder);
        save_as.click(None);
        assert_eq!((save_as.folder(), save_as.focus), (Some("Album"), Name));
        save_as.click(Some(SaveAsHit::Row(1)));
        assert_eq!((save_as.folder(), save_as.focus), (Some("a"), Dropdown));
        save_as.click(Some(SaveAsHit::Box));
        assert_eq!(save_as.list_highlight(), Some(1));
        save_as.click(Some(SaveAsHit::Name));
        assert_eq!((save_as.list_highlight(), save_as.focus), (None, Name));
    }

    /// ↑/↓ and Space drive the list only while the dropdown has the
    /// keyboard, and Tab away closes it; Space presses the `+` too.
    #[test]
    fn only_the_dropdown_with_the_keyboard_opens_its_list() {
        let mut save_as = save_as(1);
        save_as.move_highlight(1);
        save_as.press();
        assert_eq!(save_as.list_highlight(), None);
        save_as.switch_focus(1);
        save_as.move_highlight(1);
        assert_eq!(save_as.list_highlight(), Some(1));
        save_as.switch_focus(1);
        assert_eq!(save_as.list_highlight(), None);
        save_as.switch_focus(-1);
        save_as.press();
        assert_eq!(save_as.list_highlight(), Some(1));
        save_as.press();
        assert_eq!(save_as.list_highlight(), None);
        save_as.switch_focus(1);
        save_as.press();
        assert!(save_as.folder_field.is_some());
    }

    /// The field closes the list, and holds the arrows while it is open;
    /// with nothing open, Enter and Esc are the dialog's.
    #[test]
    fn the_folder_field_takes_enter_escape_and_the_arrows() {
        let mut save_as = save_as(1);
        assert!(!save_as.enter());
        save_as.focus = SaveAsFocus::Dropdown;
        save_as.move_highlight(1);
        save_as.open_folder_field();
        assert_eq!(save_as.list_highlight(), None);
        save_as.move_highlight(1);
        assert_eq!(save_as.list_highlight(), None);
        assert!(save_as.escape());
        assert!(!save_as.escape());
    }

    /// Tab goes name → dropdown → `+` and round, ⇧Tab the other way; the
    /// `+`'s Enter opens the new folder's field with the keyboard; while that
    /// is open, Tab moves between it and the name, and closing it gives the
    /// name the keyboard back.
    #[test]
    fn tab_moves_through_the_name_the_dropdown_and_the_plus() {
        use SaveAsFocus::{Dropdown, Folder, Name, NewFolder};
        let mut save_as = save_as(1);
        for focus in [Dropdown, NewFolder, Name] {
            save_as.switch_focus(1);
            assert_eq!(save_as.focus, focus);
        }
        for focus in [NewFolder, Dropdown, Name] {
            save_as.switch_focus(-1);
            assert_eq!(save_as.focus, focus);
        }
        save_as.switch_focus(-1);
        assert!(save_as.enter());
        assert!(save_as.folder_field.is_some());
        assert_eq!(save_as.focus, Folder);
        save_as.switch_focus(1);
        assert_eq!(save_as.focus, Name);
        save_as.switch_focus(1);
        assert_eq!(save_as.focus, Folder);
        save_as.switch_focus(1);
        save_as.open_folder_field();
        assert_eq!(save_as.focus, Folder);
        assert!(save_as.escape());
        assert_eq!(save_as.focus, Name);
    }

    /// Save as template's name is its only stop: Tab stays on it, the
    /// new-folder chord opens nothing, and Enter saves.
    #[test]
    fn save_as_template_has_the_name_alone() {
        let mut template = save_as(0);
        template.template = true;
        template.switch_focus(1);
        assert_eq!(template.focus, SaveAsFocus::Name);
        template.switch_focus(-1);
        assert_eq!(template.focus, SaveAsFocus::Name);
        template.key(DialogKey::NewFolder);
        assert!(template.folder_field.is_none());
        assert!(!template.enter());
    }

    /// Enter from the name field takes the typed folder and goes on to save;
    /// a refused folder name stops it and hands that field the keyboard. From
    /// the folder's field, Enter only takes the folder.
    #[test]
    fn enter_from_the_name_field_takes_the_folder_and_saves() {
        let mut from_name = typed_folder(save_as(0), "Album");
        from_name.switch_focus(1);
        assert!(!from_name.enter());
        assert_eq!(from_name.folder(), Some("Album"));

        let mut refused = typed_folder(save_as(0), "a/b");
        refused.switch_focus(1);
        assert!(refused.enter());
        assert!(refused.folder_field.is_some());
        assert_eq!(refused.focus, SaveAsFocus::Folder);

        let mut from_folder = typed_folder(save_as(0), "Album");
        assert!(from_folder.enter());
        assert_eq!(from_folder.folder(), Some("Album"));
    }

    /// The list opens on the chosen folder, ↑/↓ move the highlight (stopping
    /// at the ends) without choosing, and picking a row closes the list.
    #[test]
    fn the_folder_list_opens_moves_and_picks() {
        let mut save_as = save_as(2);
        save_as.focus = SaveAsFocus::Dropdown;
        assert_eq!(save_as.folder(), Some("b"));
        save_as.move_highlight(1);
        assert_eq!(save_as.list_highlight(), Some(2));
        save_as.move_highlight(5);
        assert_eq!(save_as.list_highlight(), Some(3));
        assert_eq!(save_as.folder(), Some("b"));
        save_as.choose_folder(0);
        assert_eq!((save_as.folder(), save_as.list_highlight()), (None, None));
        assert_eq!(save_as.folder_label(0), "Projects");
        save_as.toggle_list();
        assert_eq!(save_as.list_highlight(), Some(0));
        save_as.toggle_list();
        assert_eq!(save_as.list_highlight(), None);
    }

    /// A long list shows a window of rows that follows the highlight.
    #[test]
    fn the_list_window_follows_the_highlight() {
        let mut few = save_as(2);
        few.focus = SaveAsFocus::Dropdown;
        few.move_highlight(1);
        assert_eq!(few.list_window(), 0..4);

        let mut many = save_as_over(20, 0);
        many.focus = SaveAsFocus::Dropdown;
        many.move_highlight(1);
        assert_eq!(many.list_window(), 0..LIST_MAX_ROWS);
        many.move_highlight(LIST_MAX_ROWS as isize);
        assert_eq!(many.list_window(), 1..LIST_MAX_ROWS + 1);
        // Back up inside the window, it stays put.
        many.move_highlight(-1);
        assert_eq!(many.list_window(), 1..LIST_MAX_ROWS + 1);
        many.move_highlight(100);
        assert_eq!(many.list_window(), 20 - LIST_MAX_ROWS..20);

        // Opening on a folder past the first window shows it at the foot.
        let mut deep = save_as_over(20, 12);
        deep.toggle_list();
        assert_eq!(deep.list_window(), 12 + 1 - LIST_MAX_ROWS..13);
    }

    #[test]
    fn a_scroll_moves_the_open_list_a_row_per_row_height() {
        let row_h = 10.0;
        let mut dialog = save_as_over(20, 0);
        // A closed list doesn't scroll.
        dialog.scroll_list(-50.0, row_h);
        dialog.toggle_list();
        assert_eq!(dialog.list_window(), 0..LIST_MAX_ROWS);
        // Fingers up (a negative delta) bring later rows in; the highlight
        // stays where it was.
        dialog.scroll_list(-25.0, row_h);
        assert_eq!(dialog.list_window(), 2..LIST_MAX_ROWS + 2);
        assert_eq!(dialog.list_highlight(), Some(0));
        // The half row left over carries to the next scroll.
        dialog.scroll_list(-5.0, row_h);
        assert_eq!(dialog.list_window(), 3..LIST_MAX_ROWS + 3);
        // Clamped at both ends.
        dialog.scroll_list(-1000.0, row_h);
        assert_eq!(dialog.list_window(), 20 - LIST_MAX_ROWS..20);
        dialog.scroll_list(1000.0, row_h);
        assert_eq!(dialog.list_window(), 0..LIST_MAX_ROWS);
    }

    /// ↑/↓ drive the folder list, the new-folder chord opens the new
    /// folder's field, Tab and ⇧Tab move the keyboard on and back and Space
    /// presses; the rest of Save As's keys are unchanged.
    #[test]
    fn save_as_arrows_drive_the_folder_list() {
        let none = KeyModifiers::default();
        let shift = KeyModifiers {
            shift: true,
            ..KeyModifiers::default()
        };
        assert_eq!(
            save_as_key(Key::ArrowUp, none, false),
            DialogKey::Folder(-1)
        );
        assert_eq!(
            save_as_key(Key::ArrowDown, none, false),
            DialogKey::Folder(1)
        );
        assert_eq!(save_as_key(Key::Enter, none, false), DialogKey::Confirm);
        assert_eq!(save_as_key(Key::Escape, none, false), DialogKey::Cancel);
        assert_eq!(save_as_key(Key::D, none, false), DialogKey::Swallow);
        assert_eq!(save_as_key(Key::N, none, false), DialogKey::Swallow);
        assert_eq!(save_as_key(Key::N, none, true), DialogKey::NewFolder);
        assert_eq!(
            save_as_key(Key::Tab, none, false),
            DialogKey::SwitchFocus(1)
        );
        assert_eq!(
            save_as_key(Key::Tab, shift, false),
            DialogKey::SwitchFocus(-1)
        );
        assert_eq!(save_as_key(Key::Space, none, false), DialogKey::Press);
    }

    /// Save As reads the text fields' keymap: Enter saves, Esc cancels, and
    /// nothing typed reaches the app.
    #[test]
    fn save_as_saves_on_enter_and_cancels_on_escape() {
        assert_eq!(DialogKey::from(field_key(Key::Enter)), DialogKey::Confirm);
        assert_eq!(DialogKey::from(field_key(Key::Escape)), DialogKey::Cancel);
        for key in [Key::D, Key::Space, Key::Delete] {
            assert_eq!(DialogKey::from(field_key(key)), DialogKey::Swallow);
        }
    }

    /// Enter presses whichever button is selected; Esc doesn't care which.
    #[test]
    fn enter_presses_the_selected_button() {
        for (selected, pressed) in [
            (DialogButton::Cancel, DialogKey::Cancel),
            (DialogButton::DontSave, DialogKey::Discard),
            (DialogButton::Save, DialogKey::Confirm),
        ] {
            assert_eq!(unsaved_key(Key::Enter, selected), pressed);
            assert_eq!(unsaved_key(Key::Escape, selected), DialogKey::Cancel);
        }
    }

    /// ←/→ step through the buttons left to right and stop at either end.
    #[test]
    fn arrows_step_the_selection_without_wrapping() {
        let (cancel, dont_save, save) = (
            DialogButton::Cancel,
            DialogButton::DontSave,
            DialogButton::Save,
        );
        for (key, from, to) in [
            (Key::ArrowLeft, save, dont_save),
            (Key::ArrowLeft, dont_save, cancel),
            (Key::ArrowLeft, cancel, cancel),
            (Key::ArrowRight, cancel, dont_save),
            (Key::ArrowRight, dont_save, save),
            (Key::ArrowRight, save, save),
        ] {
            assert_eq!(unsaved_key(key, from), DialogKey::Select(to));
        }
    }

    /// The replace prompt: Enter replaces with Replace selected (as it
    /// opens), ← moves to Cancel, where Enter goes back, as Esc does.
    #[test]
    fn the_replace_prompt_replaces_or_goes_back() {
        let replace_key = |key, selected| button_key(key, selected, DialogButton::REPLACE);
        let (cancel, replace) = (DialogButton::Cancel, DialogButton::Replace);
        assert_eq!(replace_key(Key::Enter, replace), DialogKey::Confirm);
        assert_eq!(
            replace_key(Key::ArrowLeft, replace),
            DialogKey::Select(cancel)
        );
        assert_eq!(
            replace_key(Key::ArrowRight, cancel),
            DialogKey::Select(replace)
        );
        assert_eq!(replace_key(Key::Enter, cancel), DialogKey::Cancel);
        assert_eq!(replace_key(Key::Escape, replace), DialogKey::Cancel);
        assert_eq!(replace_key(Key::R, replace), DialogKey::Swallow);
    }

    /// A stray key does nothing — above all no key discards the changes,
    /// not even `D`: only Enter on Don't Save, or a click on it, does.
    #[test]
    fn no_other_prompt_key_acts() {
        let save = DialogButton::Save;
        for key in [Key::D, Key::Space, Key::Delete, Key::N, Key::S] {
            assert_eq!(unsaved_key(key, save), DialogKey::Swallow);
        }
    }
}
