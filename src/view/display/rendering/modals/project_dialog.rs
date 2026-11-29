//! Draws the project dialogs (`project_dialog.rs`): Save As's name field,
//! folder dropdown and new-folder field (Save as template's fixed
//! `Templates` in their place), the unsaved-changes prompt and the recovery
//! question, each a modal frame centred on the canvas. The
//! buttons' layout is shared with their click test
//! ([`dialog_button_at`](Display::dialog_button_at)).

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align2, CornerRadius, FontId, Id, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, pos2,
    vec2,
};

use crate::core::config::PROJECT_NAME_MAX_CHARS;
use crate::core::keymap::Action;
use crate::core::paths::TEMPLATES_DIR_NAME;
use crate::core::project::project_name_from_input;
use crate::view::display::fields::{FieldStyle, MODAL_MARGIN};
use crate::view::display::project_dialog::{
    DialogButton, ProjectDialog, SaveAs, SaveAsFocus, SaveAsHit,
};
use crate::view::display::settings::keyboard_tab::chords_label;

use super::*;

/// Where a project dialog's parts sit on the canvas.
struct DialogLayout {
    /// The whole panel.
    panel: Rect,
    /// The text: Save As's name field, the prompt's question.
    body: Rect,
    /// Save As's label for the destination row (empty on the prompt).
    folder_label: Rect,
    /// The dropdown's box, where the chosen folder shows — and the new
    /// folder's field, while it is open.
    folder_box: Rect,
    /// The `+` at the destination row's right end, beside the box.
    new_folder: Rect,
    /// The line under it: Save As's note, the prompt's key hints.
    note: Rect,
    /// The button places, left to right: the widest row fills them, and a
    /// shorter one takes those on the right.
    buttons: [Rect; 3],
}

impl DialogLayout {
    /// Where the button `row` sits, left to right.
    fn row_rects(&self, row: &[DialogButton]) -> &[Rect] {
        &self.buttons[self.buttons.len() - row.len()..]
    }
}

impl Display {
    /// Panel width.
    const DIALOG_W: f32 = 520.0 * Self::M_SCALE;
    /// Title band height, as the other modals.
    const DIALOG_HEADER_H: f32 = 44.0 * Self::M_SCALE;
    /// Inset of everything from the panel's edges.
    const DIALOG_PAD: f32 = 20.0 * Self::M_SCALE;
    /// The text's height: the name field, or the prompt's question (two
    /// lines at most).
    const DIALOG_BODY_H: f32 = 44.0 * Self::M_SCALE;
    /// A notice's text height: four lines, as a load error can run to three
    /// with the project's name; a longer one is cut short.
    const DIALOG_NOTICE_BODY_H: f32 = 88.0 * Self::M_SCALE;
    /// A line of the text, in font sizes, for how many lines a text area
    /// holds (two in the prompts', four in a notice's).
    const DIALOG_LINE_SPACING: f32 = 1.4;
    /// Height of Save As's destination row.
    const DIALOG_FOLDER_H: f32 = 34.0 * Self::M_SCALE;
    /// Width of the row's "Save in" label.
    const DIALOG_FOLDER_LABEL_W: f32 = 84.0 * Self::M_SCALE;
    /// Gap between the dropdown's box and the `+` beside it.
    const DIALOG_NEW_FOLDER_GAP: f32 = 6.0 * Self::M_SCALE;
    /// Half the length of each stroke of the `+`.
    const DIALOG_PLUS_HALF: f32 = 5.0 * Self::M_SCALE;
    /// Inset of the dropdown's text from its box and rows.
    const DIALOG_BOX_PAD: f32 = 8.0 * Self::M_SCALE;
    /// Height of one entry of the dropdown's list.
    pub(in crate::view::display) const DIALOG_LIST_ROW_H: f32 = 26.0 * Self::M_SCALE;
    /// The note line's height.
    const DIALOG_NOTE_H: f32 = 22.0 * Self::M_SCALE;
    /// A prompt button's size.
    const DIALOG_BUTTON: [f32; 2] = [104.0 * Self::M_SCALE, 28.0 * Self::M_SCALE];
    /// Space between the prompt's buttons.
    const DIALOG_BUTTON_GAP: f32 = 8.0 * Self::M_SCALE;

    /// The dialog's layout in the canvas `rect`, its text `body_h` high: the
    /// prompt has a button row under its question, Save As a folder row and
    /// a note instead.
    fn dialog_layout(rect: Rect, with_buttons: bool, body_h: f32) -> DialogLayout {
        let [button_w, button_h] = Self::DIALOG_BUTTON;
        let buttons_h = if with_buttons {
            button_h + Self::DIALOG_PAD * 0.5
        } else {
            0.0
        };
        let (folder_h, note_h) = if with_buttons {
            (0.0, 0.0)
        } else {
            (Self::DIALOG_FOLDER_H, Self::DIALOG_NOTE_H)
        };
        let panel_h = Self::DIALOG_HEADER_H
            + body_h
            + folder_h
            + note_h
            + buttons_h
            + Self::DIALOG_PAD * 0.75;
        let panel = Rect::from_center_size(rect.center(), vec2(Self::DIALOG_W, panel_h));
        let inner_w = Self::DIALOG_W - 2.0 * Self::DIALOG_PAD;
        let body = Rect::from_min_size(
            pos2(
                panel.min.x + Self::DIALOG_PAD,
                panel.min.y + Self::DIALOG_HEADER_H,
            ),
            vec2(inner_w, body_h),
        );
        let folder_row = Rect::from_min_size(pos2(body.min.x, body.max.y), vec2(inner_w, folder_h));
        let folder_label = Rect::from_min_size(
            folder_row.min,
            vec2(Self::DIALOG_FOLDER_LABEL_W.min(inner_w), folder_h),
        );
        let box_h = (folder_h - 4.0).max(0.0);
        let new_folder = Rect::from_min_max(
            pos2(folder_row.max.x - box_h, folder_row.min.y + 2.0),
            pos2(folder_row.max.x, folder_row.max.y - 2.0),
        );
        let folder_box = Rect::from_min_max(
            pos2(folder_label.max.x, new_folder.min.y),
            pos2(
                new_folder.min.x - Self::DIALOG_NEW_FOLDER_GAP,
                new_folder.max.y,
            ),
        );
        let note = Rect::from_min_size(pos2(body.min.x, folder_row.max.y), vec2(inner_w, note_h));
        let buttons_top = note.max.y + Self::DIALOG_PAD * 0.25;
        let buttons = [2.0, 1.0, 0.0].map(|from_right: f32| {
            let right =
                panel.max.x - Self::DIALOG_PAD - from_right * (button_w + Self::DIALOG_BUTTON_GAP);
            Rect::from_min_size(
                pos2(right - button_w, buttons_top),
                vec2(button_w, button_h),
            )
        });
        DialogLayout {
            panel,
            body,
            folder_label,
            folder_box,
            new_folder,
            note,
            buttons,
        }
    }

    /// The open dropdown list: `rows` entries stacked under the box.
    fn folder_list_rect(folder_box: Rect, rows: usize) -> Rect {
        Rect::from_min_size(
            folder_box.left_bottom(),
            vec2(folder_box.width(), rows as f32 * Self::DIALOG_LIST_ROW_H),
        )
    }

    /// The `slot`th shown row of the list `list`.
    fn folder_list_row(list: Rect, slot: usize) -> Rect {
        Rect::from_min_size(
            pos2(
                list.min.x,
                list.min.y + slot as f32 * Self::DIALOG_LIST_ROW_H,
            ),
            vec2(list.width(), Self::DIALOG_LIST_ROW_H),
        )
    }

    /// What a press at canvas point `pos` lands on in the open Save As: a row
    /// of the open folder list, the dropdown's box (the new folder's field
    /// while it is open), the `+`, or the name field — only the name field
    /// in Save as template.
    pub(in crate::view::display) fn save_as_hit_at(&self, pos: Pos2) -> Option<SaveAsHit> {
        let Some(ProjectDialog::SaveAs(save_as)) = &self.project_dialog else {
            return None;
        };
        let layout = Self::dialog_layout(self.render.canvas_rect, false, Self::DIALOG_BODY_H);
        if save_as.template {
            return layout.body.contains(pos).then_some(SaveAsHit::Name);
        }
        if save_as.list_highlight().is_some() {
            let window = save_as.list_window();
            let list = Self::folder_list_rect(layout.folder_box, window.len());
            if let Some(slot) =
                (0..window.len()).find(|&slot| Self::folder_list_row(list, slot).contains(pos))
            {
                return Some(SaveAsHit::Row(window.start + slot));
            }
        }
        [
            (layout.folder_box, SaveAsHit::Box),
            (layout.new_folder, SaveAsHit::NewFolder),
            (layout.body, SaveAsHit::Name),
        ]
        .into_iter()
        .find_map(|(rect, hit)| rect.contains(pos).then_some(hit))
    }

    /// Whether the pointer is on something in the modal that is up a click
    /// acts on — for the pointing-hand cursor, the modal deciding the
    /// pointer alone. Nothing is, under a plugin progress panel. A project
    /// dialog sits over the settings modal, so it is asked first.
    pub(in crate::view::display) fn is_pointer_on_modal_item(&self) -> bool {
        if self.progress_panel_up() {
            false
        } else if self.project_dialog.is_some() {
            self.is_pointer_on_project_dialog_item()
        } else {
            self.overlay == Some(Overlay::Settings) && self.is_pointer_on_settings_item()
        }
    }

    /// Whether the pointer is on something in the open project dialog a
    /// click acts on — for the pointing-hand cursor: a prompt button, Save
    /// As's dropdown, a row of its list, its `+`. Not a text field, which
    /// keeps egui's text cursor, nor the `+` while the new folder's field
    /// leaves it inert.
    fn is_pointer_on_project_dialog_item(&self) -> bool {
        let Some(pointer) = self.modal_pointer() else {
            return false;
        };
        match &self.project_dialog {
            Some(ProjectDialog::SaveAs(save_as)) => {
                let typing_folder = save_as.folder_field.is_some();
                match self.save_as_hit_at(pointer) {
                    Some(SaveAsHit::Row(_)) => true,
                    Some(SaveAsHit::Box | SaveAsHit::NewFolder) => !typing_folder,
                    Some(SaveAsHit::Name) | None => false,
                }
            }
            Some(_) => self.dialog_button_at(pointer).is_some(),
            None => false,
        }
    }

    /// The open dialog's button under canvas point `pos`, if any.
    pub(in crate::view::display) fn dialog_button_at(&self, pos: Pos2) -> Option<DialogButton> {
        let dialog = self.project_dialog.as_ref()?;
        let row = dialog.buttons();
        let layout = Self::dialog_layout(self.render.canvas_rect, true, Self::body_h(dialog));
        row.iter()
            .zip(layout.row_rects(row))
            .find_map(|(&button, rect)| rect.contains(pos).then_some(button))
    }

    /// Shows the open project dialog, if any, over the canvas `rect`, in
    /// the canvas `ui`.
    pub(in crate::view::display) fn show_project_dialog(&mut self, ui: &mut Ui, rect: Rect) {
        // The button held down looks pressed only while the pointer is on
        // it, so moving off shows the click is taken back.
        let pressed = self.dialog_press.filter(|&button| {
            self.modal_pointer()
                .and_then(|pos| self.dialog_button_at(pos))
                == Some(button)
        });
        let Some(dialog) = &mut self.project_dialog else {
            return;
        };
        let (title, question) = match dialog {
            ProjectDialog::SaveAs(save_as) => {
                let new_folder_keys = chords_label(self.keymap.chords(Action::NewProjectFolder));
                Self::show_save_as(ui, rect, save_as, &new_folder_keys);
                return;
            }
            ProjectDialog::Unsaved { .. } => (
                "UNSAVED CHANGES",
                Self::unsaved_question(self.project.name()),
            ),
            ProjectDialog::Replace { save_as, name, .. } => {
                ("REPLACE", Self::replace_question(save_as, name))
            }
            ProjectDialog::Recovery { name, .. } => {
                ("RECOVERY", Self::recovery_question(name.as_deref()))
            }
            ProjectDialog::Notice { title, message } => (*title, message.clone()),
        };
        Self::draw_button_prompt(ui.painter(), rect, dialog, title, question, pressed);
    }

    /// Save As: the name field, the folder dropdown and its `+` — or, while
    /// it is open, the new folder's field over the box — and a note under
    /// them: why the name (or the new folder's) won't do — a name that
    /// replaces another says nothing here, the replace prompt asks on Enter.
    /// Save as template has its own title, and the fixed text `Templates` in
    /// place of the dropdown and the `+`. Right of the note, the keys of whatever has the
    /// keyboard — or, with the pointer on the `+`, `new_folder_keys`, its
    /// key (none while unbound). The name field's
    /// first frame selects its text; it and the new folder's field hold the
    /// egui focus by turns (`SaveAs::focus`), so typing lands in the one with
    /// the keyboard — neither while the dropdown or the `+` has it.
    fn show_save_as(ui: &mut Ui, rect: Rect, save_as: &mut SaveAs, new_folder_keys: &str) {
        let layout = Self::dialog_layout(rect, false, Self::DIALOG_BODY_H);
        Self::draw_modal_frame(
            ui.painter(),
            rect,
            layout.panel.width(),
            layout.panel.height(),
            if save_as.template {
                "SAVE AS TEMPLATE"
            } else {
                "SAVE AS"
            },
        );

        let field_rect = Rect::from_min_size(
            pos2(
                layout.body.min.x,
                layout.body.center().y - Self::FIELD_H * 0.5,
            ),
            vec2(layout.body.width(), Self::FIELD_H),
        );
        let style = || {
            FieldStyle::new(FontId::proportional(Self::FONT_LIST), MODAL_MARGIN)
                .max_chars(PROJECT_NAME_MAX_CHARS)
        };
        let typing_folder = save_as.folder_field.is_some();
        save_as.field.show(
            ui,
            Id::new("project-save-as"),
            field_rect,
            style(),
            save_as.focus == SaveAsFocus::Name,
        );
        if let Some(folder_field) = &mut save_as.folder_field {
            folder_field.show(
                ui,
                Id::new("project-save-as-folder"),
                layout.folder_box,
                style().hint("New folder"),
                save_as.focus == SaveAsFocus::Folder,
            );
        }
        let hover = ui.input(|i| i.pointer.hover_pos());

        let note = if save_as.folder_refused() {
            "Not a valid folder name".to_owned()
        } else if project_name_from_input(&save_as.field.text).is_none() {
            "Not a valid file name".to_owned()
        } else {
            String::new()
        };
        let painter = ui.painter();
        let hint_font = FontId::proportional(Self::FONT_HINT);
        painter.text(
            layout.note.left_center(),
            Align2::LEFT_CENTER,
            note,
            hint_font.clone(),
            theme::fg_dim(),
        );
        painter.text(
            layout.folder_label.left_center(),
            Align2::LEFT_CENTER,
            "Save in",
            hint_font.clone(),
            theme::fg_dim(),
        );
        if save_as.template {
            painter.text(
                layout.folder_box.left_center(),
                Align2::LEFT_CENTER,
                TEMPLATES_DIR_NAME,
                FontId::proportional(Self::FONT_LIST),
                theme::fg_dim(),
            );
        } else {
            if !typing_folder {
                Self::draw_folder_dropdown(painter, layout.folder_box, save_as, hover);
            }
            Self::draw_save_as_plus(painter, layout.new_folder, save_as, hover);
        }
        let on_plus = !save_as.template
            && !typing_folder
            && hover.is_some_and(|p| layout.new_folder.contains(p));
        let focus_keys = match save_as.focus {
            _ if save_as.template => "Enter save template · Esc cancel",
            SaveAsFocus::Folder => "Enter choose · Esc back",
            SaveAsFocus::Dropdown if save_as.list_highlight().is_some() => {
                "Enter choose · Esc close"
            }
            SaveAsFocus::Dropdown => "↑↓ folder · Enter save · Esc cancel",
            SaveAsFocus::NewFolder => "Enter new folder · Esc cancel",
            SaveAsFocus::Name => "Enter save · Esc cancel",
        };
        let keys = if on_plus && !new_folder_keys.is_empty() {
            format!("{new_folder_keys} new folder")
        } else {
            focus_keys.to_owned()
        };
        painter.text(
            layout.note.right_center(),
            Align2::RIGHT_CENTER,
            keys,
            hint_font,
            theme::fg_dim(),
        );
    }

    /// The `+` beside the dropdown, framed like its box: `fg_dim`, `fg` on
    /// a hover wash under `hover`, accent with the keyboard — dim and inert
    /// while the new folder's field is open.
    fn draw_save_as_plus(painter: &Painter, button: Rect, save_as: &SaveAs, hover: Option<Pos2>) {
        let live = save_as.folder_field.is_none();
        let focused = save_as.focus == SaveAsFocus::NewFolder;
        Self::draw_control_box(painter, button, focused);
        let hovered = live && hover.is_some_and(|p| button.contains(p));
        if hovered {
            draw_hover_wash(painter, button.shrink(1.0));
        }
        let color = if focused {
            theme::accent()
        } else if hovered {
            theme::fg()
        } else if live {
            theme::fg_dim()
        } else {
            theme::fg_dim().gamma_multiply(0.4)
        };
        draw_plus(
            painter,
            button.center(),
            Self::DIALOG_PLUS_HALF,
            Stroke::new(1.5, color),
        );
    }

    /// A Save As control's box — the dropdown's, the `+`'s: a `bg` fill in
    /// [`control_edge`].
    fn draw_control_box(painter: &Painter, rect: Rect, focused: bool) {
        let radius = CornerRadius::same(3);
        painter.rect_filled(rect, radius, theme::bg());
        painter.rect_stroke(rect, radius, control_edge(focused), StrokeKind::Inside);
    }

    /// The folder dropdown: the box with the chosen folder and a triangle —
    /// in the text fields' focus edge while it has the keyboard —
    /// and under it, while open, the list: the highlighted row in the accent
    /// colour, the row under `hover` washed, the chosen folder's name bright.
    fn draw_folder_dropdown(
        painter: &Painter,
        folder_box: Rect,
        save_as: &SaveAs,
        hover: Option<Pos2>,
    ) {
        let font = FontId::proportional(Self::FONT_LIST);
        let radius = CornerRadius::same(3);
        let outline = Self::modal_outline();
        let label = |text: &str, color: Color32| {
            LayoutJob::single_section(
                text.to_owned(),
                TextFormat {
                    font_id: font.clone(),
                    color,
                    ..Default::default()
                },
            )
        };
        Self::draw_control_box(painter, folder_box, save_as.focus == SaveAsFocus::Dropdown);
        draw_truncated(
            painter,
            pos2(
                folder_box.min.x + Self::DIALOG_BOX_PAD,
                folder_box.center().y,
            ),
            label(save_as.folder_label(save_as.folder_idx()), theme::fg()),
            folder_box.width() - 3.0 * Self::DIALOG_BOX_PAD - Self::FONT_LIST,
        );
        let tip = pos2(
            folder_box.max.x - Self::DIALOG_BOX_PAD - 5.0,
            folder_box.center().y + 2.5,
        );
        painter.add(Shape::convex_polygon(
            vec![tip + vec2(-5.0, -5.0), tip + vec2(5.0, -5.0), tip],
            theme::fg_dim(),
            Stroke::NONE,
        ));

        let Some(highlight) = save_as.list_highlight() else {
            return;
        };
        let window = save_as.list_window();
        let list = Self::folder_list_rect(folder_box, window.len());
        painter.rect_filled(list, radius, theme::bg_panel());
        painter.rect_stroke(list, radius, outline, StrokeKind::Outside);
        for (slot, idx) in window.enumerate() {
            let row = Self::folder_list_row(list, slot);
            let color = if idx == highlight {
                painter.rect_filled(row.shrink(1.0), radius, theme::accent());
                theme::bg()
            } else {
                if hover.is_some_and(|p| row.contains(p)) {
                    draw_hover_wash(painter, row.shrink(1.0));
                }
                if idx == save_as.folder_idx() {
                    theme::fg()
                } else {
                    theme::fg_dim()
                }
            };
            draw_truncated(
                painter,
                pos2(row.min.x + Self::DIALOG_BOX_PAD, row.center().y),
                label(save_as.folder_label(idx), color),
                row.width() - 2.0 * Self::DIALOG_BOX_PAD,
            );
        }
    }

    /// The text height of `dialog`: a notice's is taller.
    fn body_h(dialog: &ProjectDialog) -> f32 {
        match dialog {
            ProjectDialog::Notice { .. } => Self::DIALOG_NOTICE_BODY_H,
            _ => Self::DIALOG_BODY_H,
        }
    }

    /// `dialog` as a prompt: the `title`, the `question`, and its button row,
    /// the selected one (Enter's) in the accent colour. Nothing for a dialog
    /// with no buttons.
    fn draw_button_prompt(
        painter: &Painter,
        rect: Rect,
        dialog: &ProjectDialog,
        title: &str,
        question: String,
        pressed: Option<DialogButton>,
    ) {
        let Some(selected) = dialog.selected() else {
            return;
        };
        let row = dialog.buttons();
        let layout = Self::dialog_layout(rect, true, Self::body_h(dialog));
        Self::draw_modal_frame(
            painter,
            rect,
            layout.panel.width(),
            layout.panel.height(),
            title,
        );
        Self::draw_dialog_question(painter, &layout, question);
        Self::draw_dialog_buttons(painter, &layout, row, selected, pressed);
    }

    /// The unsaved-changes prompt's question; `name` is the open project's,
    /// `None` for one never saved.
    fn unsaved_question(name: Option<&str>) -> String {
        match name {
            Some(name) => format!("Save changes to \"{name}\" before closing?"),
            None => "Save this new project before closing?".to_owned(),
        }
    }

    /// The replace prompt's question over `save_as`: which file of `name`
    /// it would replace, and where.
    fn replace_question(save_as: &SaveAs, name: &str) -> String {
        if save_as.template {
            format!("The template \"{name}\" already exists.\nDo you want to replace it?")
        } else {
            let folder = save_as.folder_label(save_as.folder_idx());
            format!("\"{name}\" already exists in {folder}.\nDo you want to replace it?")
        }
    }

    /// The recovery question: what happened, and what to do about it;
    /// `name` is the copy's project, `None` for one never saved.
    fn recovery_question(name: Option<&str>) -> String {
        match name {
            Some(name) => format!("Stev didn't close properly.\nRestore the project \"{name}\"?"),
            None => "Stev didn't close properly.\nRestore your unsaved new project?".to_owned(),
        }
    }

    /// The button `row`, the `selected` one (Enter's) in the accent colour,
    /// the `pressed` one (held down with the pointer on it) filled darker.
    fn draw_dialog_buttons(
        painter: &Painter,
        layout: &DialogLayout,
        row: &[DialogButton],
        selected: DialogButton,
        pressed: Option<DialogButton>,
    ) {
        for (&button, &rect) in row.iter().zip(layout.row_rects(row)) {
            let is_selected = button == selected;
            if pressed == Some(button) {
                painter.rect_filled(
                    rect,
                    CornerRadius::same(3),
                    theme::fg_dim().gamma_multiply(0.2),
                );
            }
            let color = accent_if(is_selected, theme::fg());
            Self::draw_modal_button(painter, rect, button.label(), is_selected, color);
        }
    }

    /// A dialog's `text`, wrapped and centred down the body.
    fn draw_dialog_question(painter: &Painter, layout: &DialogLayout, text: String) {
        let font = FontId::proportional(Self::FONT_LIST);
        // As many lines as the text area holds, the last cut with an
        // ellipsis: a long name or error never spills over the title or
        // the buttons.
        let rows = (layout.body.height() / (Self::FONT_LIST * Self::DIALOG_LINE_SPACING)) as usize;
        let mut job = LayoutJob::single_section(text, TextFormat::simple(font, theme::fg()));
        job.wrap = TextWrapping {
            max_rows: rows.max(1),
            ..TextWrapping::wrap_at_width(layout.body.width())
        };
        let galley = painter.layout_job(job);
        let text_pos = pos2(
            layout.body.min.x,
            layout.body.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, theme::fg());
    }
}
