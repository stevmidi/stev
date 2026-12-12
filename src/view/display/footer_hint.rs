//! The footer's shortcut hint: while the pointer is on a control that has a
//! key of its own, the footer names the key — `New project folder —
//! Cmd+Shift+N`. The clickable controls are one list ([`HoveredControl`]):
//! it gives the pointing hand, and each control whose press does what a key
//! does gives its hint. A command's hint follows its rebinding (the live
//! [`Keymap`]); an unbound command has none. While a ⌘-drag sets velocity,
//! the same line reads the velocity instead (`Velocity 96`, or a group's
//! range). Drawn by `draw_status_bar`, under a passing message. See
//! `030-ui-design.md` § Header & Footer.

use crate::core::keymap::{Action, Chord, Keymap};
use crate::models::clip::min_max;

use super::Display;
use super::browser::CategoryButton;
use super::event_shape::EventShape;
use super::output_menu::OutputMenuHit;
use super::rendering::GutterControl;
use super::settings::keyboard_tab::{KEYBOARD_TAB_ROW, chords_label};

/// A clickable control under the pointer: what shows the pointing hand,
/// bar the track header's S/M buttons (their own hover state).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum HoveredControl {
    /// An item of the open output menu, which hangs over the rest.
    OutputMenu(OutputMenuHit),
    /// The arranger's add-track row.
    AddTrack,
    /// The header's `?` chip.
    HelpChip,
    /// The header's piano chip.
    KeyboardChip,
    /// The footer's panel toggle.
    BrowserToggle,
    /// A browser category row's button (`BrowserCategory::button`): a `+`,
    /// whose hint is its command's key, or Plugins' refresh, which has none
    /// and says what it does.
    CategoryButton(CategoryButton),
    /// A gutter label that would switch to another choice: the piano roll's
    /// lane (its key cycles them) or the performance lane's key length (no
    /// key). No hint.
    LaneSwitch,
    /// The performance lane's gutter `Q`, with launch quantize on or off:
    /// its hint says what a press does now, since `Q` alone doesn't.
    LaunchQuantize(bool),
}

/// The footer's line for the Plugins row's refresh button.
const RESCAN_HINT: &str = "Rescan plugins";

/// The footer's line for the lane's `Q`, with launch quantize on.
const LAUNCH_QUANTIZE_ON_HINT: &str = "Launch quantize on: a lane press waits for the next beat";

/// The footer's line for the lane's `Q`, with launch quantize off.
const LAUNCH_QUANTIZE_OFF_HINT: &str = "Launch quantize off: a lane press jumps at once";

impl HoveredControl {
    /// The control's footer hint under `keymap`: its key, when its press
    /// does what a key does and that key is bound.
    fn hint(self, keymap: &Keymap) -> Option<String> {
        let action = match self {
            HoveredControl::OutputMenu(OutputMenuHit::Rename) => Action::RenameTrack,
            HoveredControl::OutputMenu(_) => return None,
            HoveredControl::AddTrack => Action::AddTrack,
            HoveredControl::HelpChip => {
                let (keys, label) = KEYBOARD_TAB_ROW;
                return Some(hint_text(label, keys));
            }
            HoveredControl::KeyboardChip => Action::ToggleComputerKeyboard,
            HoveredControl::BrowserToggle => Action::ToggleBrowser,
            HoveredControl::CategoryButton(CategoryButton::Plus(action)) => action,
            HoveredControl::CategoryButton(CategoryButton::Rescan) => {
                return Some(RESCAN_HINT.to_owned());
            }
            HoveredControl::LaneSwitch => return None,
            HoveredControl::LaunchQuantize(on) => {
                let hint = if on {
                    LAUNCH_QUANTIZE_ON_HINT
                } else {
                    LAUNCH_QUANTIZE_OFF_HINT
                };
                return Some(hint.to_owned());
            }
        };
        command_hint(action.info().label, keymap.chords(action))
    }
}

impl Display {
    /// The clickable control under the pointer, if any: none while a modal
    /// has the pointer (`canvas_pointer`).
    pub(super) fn hovered_control(&mut self) -> Option<HoveredControl> {
        if let Some(item) = self.hovered_output_menu_item() {
            Some(HoveredControl::OutputMenu(item))
        } else if self.is_pointer_on_add_track_row() {
            Some(HoveredControl::AddTrack)
        } else if self.is_pointer_on_help_chip() {
            Some(HoveredControl::HelpChip)
        } else if self.is_pointer_on_keyboard_chip() {
            Some(HoveredControl::KeyboardChip)
        } else if self.is_pointer_on_browser_toggle() {
            Some(HoveredControl::BrowserToggle)
        } else if self.is_pointer_on_clip_lane_switch() {
            Some(HoveredControl::LaneSwitch)
        } else if let Some(control) = self.gutter_switch_under_pointer() {
            Some(match control {
                GutterControl::KeyLength(_) => HoveredControl::LaneSwitch,
                GutterControl::LaunchQuantize => {
                    HoveredControl::LaunchQuantize(self.performance_lane_launch_quantize())
                }
            })
        } else {
            self.browser_category_button_under_pointer()
                .and_then(|category| self.browser_category_button_kind(category))
                .map(HoveredControl::CategoryButton)
        }
    }

    /// The footer's hint line: the velocity a held ⌘-drag is setting, else
    /// the knob panel's line (an armed knob's prompt, the parameter under the
    /// pointer — `Display::knob_footer_hint`), else the hint for the control
    /// under the pointer, if it has one, else, in the shown browser, the
    /// selected row's line (a failed plugin's reason).
    pub(super) fn footer_hint(&mut self) -> Option<String> {
        if let Some(drag) = &self.gesture.velocity_drag {
            // One pass over the shapes against the sorted targets: a lookup
            // per target would scan the shapes once each, every frame.
            return velocity_readout(
                self.render
                    .event_shapes
                    .iter()
                    .filter(|shape| {
                        drag.target_event_ids
                            .binary_search(&shape.event_id())
                            .is_ok()
                    })
                    .map(EventShape::velocity),
            );
        }
        if let Some(hint) = self.knob_footer_hint() {
            return Some(hint);
        }
        if let Some(hint) = self
            .hovered_control()
            .and_then(|control| control.hint(&self.keymap))
        {
            return Some(hint);
        }
        // In the shown browser, why the selected failed plugin's scan failed
        // (`docs/660-plugin-rescan.md` decision 7).
        self.browser
            .visible
            .then(|| self.browser.tree.selected_footer_line())
            .flatten()
    }
}

/// The velocity drag's readout for its notes' current `velocities`: the one
/// value when they all agree, else the group's range. `None` for no notes.
fn velocity_readout(velocities: impl IntoIterator<Item = u8>) -> Option<String> {
    let (low, high) = min_max(velocities)?;
    Some(if low == high {
        format!("Velocity {low}")
    } else {
        format!("Velocity {low}–{high}")
    })
}

/// A command's hint: its `label` and its `chords`, or `None` while it is
/// unbound.
fn command_hint(label: &str, chords: &[Chord]) -> Option<String> {
    (!chords.is_empty()).then(|| hint_text(label, &chords_label(chords)))
}

/// A hint's line: what the control does, then its keys.
fn hint_text(label: &str, keys: &str) -> String {
    format!("{label} — {keys}")
}

#[cfg(test)]
mod tests {
    use egui::Key;

    use super::{
        CategoryButton, HoveredControl, LAUNCH_QUANTIZE_OFF_HINT, LAUNCH_QUANTIZE_ON_HINT,
        command_hint, hint_text, velocity_readout,
    };
    use crate::core::input_event::KeyModifiers;
    use crate::core::keymap::{Action, Chord, Keymap};
    use crate::view::display::output_menu::OutputMenuHit;

    /// The lane's `Q` says what a press does with launch quantize as it is.
    #[test]
    fn the_q_hint_follows_launch_quantize() {
        let keymap = Keymap::default();
        assert_eq!(
            HoveredControl::LaunchQuantize(true)
                .hint(&keymap)
                .as_deref(),
            Some(LAUNCH_QUANTIZE_ON_HINT)
        );
        assert_eq!(
            HoveredControl::LaunchQuantize(false)
                .hint(&keymap)
                .as_deref(),
            Some(LAUNCH_QUANTIZE_OFF_HINT)
        );
        assert!(LAUNCH_QUANTIZE_OFF_HINT.contains("at once"));
        assert!(LAUNCH_QUANTIZE_ON_HINT.contains("waits"));
    }

    #[test]
    fn a_hint_names_the_command_then_its_keys() {
        assert_eq!(
            hint_text("Keyboard shortcuts", "?"),
            "Keyboard shortcuts — ?"
        );
    }

    #[test]
    fn the_readout_shows_one_notes_velocity() {
        assert_eq!(velocity_readout([96]).as_deref(), Some("Velocity 96"));
    }

    #[test]
    fn the_readout_shows_a_groups_range() {
        assert_eq!(
            velocity_readout([110, 64, 80]).as_deref(),
            Some("Velocity 64–110")
        );
    }

    /// A group dragged into a clamp reads as the one value it now shares.
    #[test]
    fn a_group_at_a_clamp_reads_as_one_value() {
        assert_eq!(
            velocity_readout([127, 127]).as_deref(),
            Some("Velocity 127")
        );
        assert_eq!(velocity_readout([1, 1, 1]).as_deref(), Some("Velocity 1"));
    }

    #[test]
    fn no_notes_give_no_readout() {
        assert_eq!(velocity_readout([]), None);
    }

    #[test]
    fn an_unbound_command_has_no_hint() {
        assert_eq!(command_hint("New project folder", &[]), None);
    }

    #[test]
    fn a_command_hint_lists_every_chord() {
        let plain = |key| Chord::from_press(key, KeyModifiers::default());
        let chords = [plain(Key::Backslash), plain(Key::Slash)];
        assert_eq!(
            command_hint("Commit", &chords).as_deref(),
            Some("Commit — \\  /")
        );
    }

    /// Only a control whose press does what a key does has a hint.
    #[test]
    fn only_controls_with_a_key_twin_hint() {
        let keymap = Keymap::default();
        assert_eq!(
            HoveredControl::HelpChip.hint(&keymap).as_deref(),
            Some("Keyboard shortcuts — ?")
        );
        assert!(
            HoveredControl::CategoryButton(CategoryButton::Plus(Action::NewProjectFolder))
                .hint(&keymap)
                .is_some()
        );
        // Plugins' refresh has no key, and says what it does.
        assert_eq!(
            HoveredControl::CategoryButton(CategoryButton::Rescan)
                .hint(&keymap)
                .as_deref(),
            Some("Rescan plugins")
        );
        assert!(
            HoveredControl::OutputMenu(OutputMenuHit::Rename)
                .hint(&keymap)
                .is_some()
        );
        assert_eq!(
            HoveredControl::OutputMenu(OutputMenuHit::DeleteTrack).hint(&keymap),
            None
        );
    }
}
