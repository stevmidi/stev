//! The settings modal (`⌘+,`), an overlay over the view: opening and
//! closing it, its tab chords, the theme list's scroll window, its mouse,
//! and applying a theme. Each tab's own state is a submodule beside this one:
//! the Audio tab's `audio_tab.rs`, the MIDI tab's `midi_tab.rs`, the Keyboard tab's `keyboard_tab.rs`, the AI
//! tab's `ai_tab.rs`, the About tab's `about_tab.rs`. The keys inside a tab
//! are `input/modal.rs`; drawing and the click hit-test share one layout in
//! `rendering/modals/settings.rs`. See `020-views-and-state.md` and
//! `030-ui-design.md` § Settings modal.

pub(super) mod about_tab;
pub(super) mod ai_tab;
pub(super) mod audio_tab;
pub(super) mod keyboard_tab;
pub(super) mod midi_tab;

use egui::{Event, Modifiers, RawInput};
use egui::{Key, pos2};

use crate::core::config;
use crate::core::input_event::{InputEvent, KeyModifiers};
use crate::core::keymap::Chord;
use crate::core::settings::clamp_midi_out_offset_ms;
use crate::models::performance_lane::KeybedSize;
use crate::view::appkit::{AppMenuRequest, take_app_menu_request};
use crate::view::theme;

use self::about_tab::{AboutLink, AboutTab};
use self::ai_tab::AiTab;
use self::audio_tab::{AudioChoice, AudioTab};
use self::keyboard_tab::{KeyboardTab, TabClick};
use self::midi_tab::MidiTab;
use super::browser::scroll_to_show;
use super::{AudioSettingsFocus, Display, MidiSettingsFocus, Overlay, PortSide, SettingsTab};

/// Theme rows the Appearance tab shows at once; the rest scroll.
pub(super) const THEME_ROWS: usize = 14;

/// The settings modal's view-local state. Session-only: it opens on the tab
/// last used, Audio after launch. Whether it is up is `Display::overlay`.
pub(super) struct SettingsModal {
    /// The tab showing.
    pub(super) tab: SettingsTab,
    /// The Audio tab — the device list, the rates and buffer sizes, the
    /// choice, the focus and cursors, and the engine's reports.
    pub(super) audio: AudioTab,
    /// The MIDI tab — port lists, the row selections and focus,
    /// connected-port badges, the output-offset mirror, and the reconnect
    /// channel ends.
    pub(super) midi: MidiTab,
    /// First visible row of the theme list.
    pub(super) theme_scroll: usize,
    /// Wheel travel over the theme list or the Keyboard tab's list not yet
    /// turned into whole rows, in points.
    pub(super) wheel: f32,
    /// The Keyboard tab's search, selection and scroll.
    pub(super) keys: KeyboardTab,
    /// The AI tab's switch and server command.
    pub(super) ai: AiTab,
    /// The About tab's update check and logo.
    pub(super) about: AboutTab,
    /// Each tab label's width, in [`SettingsTab::ALL`] order, measured at
    /// the start of every frame so the strip's layout spaces the labels
    /// evenly for both drawing and the click hit-test.
    pub(super) tab_label_w: [f32; SettingsTab::ALL.len()],
}

impl SettingsModal {
    /// The modal as the app starts: on the Audio tab, holding `midi`, every
    /// list at its top.
    pub(super) fn new(midi: MidiTab) -> Self {
        SettingsModal {
            tab: SettingsTab::default(),
            audio: AudioTab::default(),
            midi,
            theme_scroll: 0,
            wheel: 0.0,
            keys: KeyboardTab::default(),
            ai: AiTab::default(),
            about: AboutTab::default(),
            tab_label_w: [0.0; SettingsTab::ALL.len()],
        }
    }
}

/// What a click in the settings modal lands on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum SettingsHit {
    /// A tab in the strip.
    Tab(SettingsTab),
    /// An Audio section — its header or an empty slot: focuses it.
    AudioSection(AudioSettingsFocus),
    /// An Audio device row, rate or buffer size: chooses it.
    Audio(AudioChoice),
    /// A MIDI section — its header, the offset row, or the empty and ghost
    /// slots of a port list: focuses that row.
    Section(MidiSettingsFocus),
    /// A keybed size in the MIDI tab: picks it.
    Keybed(KeybedSize),
    /// The AI tab's *Allow AI agents* switch: flips it.
    AgentBridge,
    /// The AI tab's Claude Code command: copies it.
    CopyCommand,
    /// A port in the `side` list, by index into it.
    Port(PortSide, usize),
    /// A theme, by index.
    Theme(usize),
    /// A row of the Keyboard tab, counted among the rows the search
    /// matches; `keys` when on its chords (a click there records).
    Shortcut {
        /// The row, counted among the rows the search matches.
        row: usize,
        /// Whether the press is on the row's chords half.
        keys: bool,
    },
    /// The Keyboard tab's search field.
    Search,
    /// The Keyboard tab's Reset all.
    ResetAll,
    /// A link on the About tab, or the AI tab's setup link.
    Link(AboutLink),
    /// The About tab's Check for updates.
    CheckForUpdates,
    /// Anywhere else inside the panel.
    Panel,
}

/// `⌘+,` — opens the settings modal, or closes it when it is up.
pub(super) fn is_settings_chord(key: Key, modifiers: KeyModifiers) -> bool {
    key == Key::Comma && modifiers.command && !modifiers.shift && !modifiers.alt
}

/// The tab step a key press asks for: `⌘⇧]` or `Ctrl+Tab` the next tab,
/// `⌘⇧[` or `Ctrl+⇧Tab` the previous one. The brackets match their shifted
/// forms too, which a layout may report with ⇧ held.
pub(super) fn settings_tab_step(key: Key, modifiers: KeyModifiers) -> Option<isize> {
    let bracket_chord = modifiers.command && modifiers.shift && !modifiers.alt;
    match key {
        Key::Tab if modifiers.ctrl && !modifiers.alt => Some(if modifiers.shift { -1 } else { 1 }),
        Key::CloseBracket | Key::CloseCurlyBracket if bracket_chord => Some(1),
        Key::OpenBracket | Key::OpenCurlyBracket if bracket_chord => Some(-1),
        _ => None,
    }
}

/// Whole rows a wheel or two-finger scroll of `delta_y` points moves a list
/// of `row_h`-point rows, down when positive: content follows the fingers,
/// so a positive delta (scrolling up) brings earlier rows into view. The
/// travel short of a row stays in `carry` for the next scroll.
pub(super) fn wheel_rows(carry: &mut f32, delta_y: f32, row_h: f32) -> isize {
    *carry += delta_y;
    let rows = (*carry / row_h).trunc();
    *carry -= rows * row_h;
    -(rows as isize)
}

/// `scroll` moved by `rows` (down when positive), kept inside a `len`-row
/// list shown `visible` rows at a time.
pub(super) fn scroll_by(scroll: usize, rows: isize, len: usize, visible: usize) -> usize {
    window_start(scroll.saturating_add_signed(rows), len, visible)
}

/// The first row a `visible`-row window scrolled to `scroll` shows of a
/// `len`-row list: `scroll`, pulled back so the window never shows empty
/// rows past the end.
pub(super) fn window_start(scroll: usize, len: usize, visible: usize) -> usize {
    scroll.min(len.saturating_sub(visible))
}

impl Display {
    /// Opens the settings modal over the view on the tab last used:
    /// the Audio focus back on the device list with every cursor on what
    /// runs, the MIDI focus back on IN PORT, each port list's cursor on its
    /// connected port, the theme list scrolled to the active theme, the
    /// Keyboard tab's search empty, the AI tab's command no longer marked
    /// copied. The port and device lists are already current — the
    /// `"midiwatcher"` and the `"audio-engine"` keep them so.
    pub(super) fn open_settings(&mut self) {
        self.overlay = Some(Overlay::Settings);
        self.settings.audio.focus = AudioSettingsFocus::Device;
        self.settings.audio.select_current();
        self.settings.keys = KeyboardTab::default();
        self.settings.ai.copied = false;
        self.settings.midi.focus = MidiSettingsFocus::InPort;
        self.settings.midi.input.select_current();
        self.settings.midi.output.select_current();
        self.settings.theme_scroll = scroll_to_show(
            self.settings.theme_scroll,
            theme::active_theme_index(),
            THEME_ROWS,
        );
    }

    /// Opens Settings on `tab`, or switches to it when Settings is already
    /// up: `?` and the header's `?` chip (the Keyboard tab), and the app
    /// menu's items.
    pub(super) fn open_settings_on(&mut self, tab: SettingsTab) {
        if self.overlay != Some(Overlay::Settings) {
            self.open_settings();
        }
        self.settings.tab = tab;
    }

    /// `App::raw_input_hook`, ahead of the frame's input: acts on the app
    /// menu's About Stev, Check for Updates… and Settings…, the File and View
    /// menus' items and Help's Keyboard Shortcuts (`view/appkit.rs`). About
    /// opens Settings on the About tab; Check for Updates does too and asks
    /// for a check; a click on Settings… opens it on the tab last used, and
    /// Keyboard Shortcuts on the Keyboard tab. A key equivalent AppKit
    /// matched before egui saw it (Settings…'s `⌘,`, and every File or View
    /// item showing a chord, clicked or pressed, from any window) goes back
    /// into egui's input as that key, pressed and released, so it travels
    /// the input chain as it would without the menu. A command item clicked
    /// with no chord to hand on is run as itself with the frame's input
    /// ([`menu_action`](Self::menu_action)). While a project dialog, a field
    /// or a non-settings overlay has the keyboard (`keyboard_taken`), a
    /// clicked Settings item or command does nothing — the menu can't end
    /// those (`archive/700-menu-expansion.md` decision 6).
    pub(super) fn take_app_menu_request(&mut self, raw_input: &mut RawInput) {
        let Some(request) = take_app_menu_request() else {
            return;
        };
        let tab = match request {
            AppMenuRequest::Key(chord) => {
                raw_input.events.extend(chord_key_events(chord));
                return;
            }
            AppMenuRequest::Action(action) => {
                // No Settings exception here: a field or dialog may not
                // consume an `InputEvent::Action`, so the gate is this one.
                if !self.keyboard_taken() {
                    self.menu_action = Some(action);
                }
                return;
            }
            _ if self.keyboard_taken() && self.overlay != Some(Overlay::Settings) => return,
            AppMenuRequest::About | AppMenuRequest::CheckForUpdates => SettingsTab::About,
            AppMenuRequest::Settings => self.settings.tab,
            AppMenuRequest::KeyboardShortcuts => SettingsTab::Keyboard,
        };
        self.open_settings_on(tab);
        if request == AppMenuRequest::CheckForUpdates {
            self.settings.about.request_check();
        }
    }

    /// Makes theme `idx` the active one and, when that changes it, has the
    /// sequencer save it as the theme the app starts with — the theme on
    /// screen is always the saved one. The list scrolls to show it.
    pub(super) fn apply_theme(&mut self, idx: usize) {
        let before = theme::active_theme_index();
        theme::set_active_theme(idx);
        let idx = theme::active_theme_index();
        self.settings.theme_scroll = scroll_to_show(self.settings.theme_scroll, idx, THEME_ROWS);
        if idx != before {
            self.input_event_tx
                .send(InputEvent::SaveTheme { theme_index: idx })
                .ok();
        }
    }

    /// Steps the theme by `direction` along the list, wrapping, and applies
    /// it ([`apply_theme`](Self::apply_theme)).
    pub(super) fn step_theme(&mut self, direction: isize) {
        let count = theme::theme_count() as isize;
        let idx = (theme::active_theme_index() as isize + direction).rem_euclid(count);
        self.apply_theme(idx as usize);
    }

    /// Nudges the MIDI-output offset by `steps` of
    /// `config::MIDI_OUT_OFFSET_STEP_MS`, then has the sequencer apply and
    /// save it.
    pub(super) fn nudge_midi_out_offset(&mut self, steps: i32) {
        self.settings.midi.out_offset_ms = clamp_midi_out_offset_ms(
            self.settings.midi.out_offset_ms + steps * config::MIDI_OUT_OFFSET_STEP_MS,
        );
        self.input_event_tx
            .send(InputEvent::SetMidiOutOffset {
                out_offset_ms: self.settings.midi.out_offset_ms,
            })
            .ok();
    }

    /// Makes `size` the keyboard's size: the tab shows it at once, and the
    /// sequencer places the performance lane's hand for it and saves it
    /// (`archive/570-lane-octave-buttons.md` § 2). Nothing when it is the size
    /// already.
    pub(super) fn set_keybed_size(&mut self, size: KeybedSize) {
        if size == self.settings.midi.keybed_size {
            return;
        }
        self.settings.midi.keybed_size = size;
        self.input_event_tx
            .send(InputEvent::SetKeybedSize { size })
            .ok();
    }

    /// Chooses `choice` in the Audio tab, applied at once: the engine
    /// restarts on it and the sequencer saves it (`archive/480-audio-settings.md`
    /// decision 2). Nothing when it is what was already chosen. Only
    /// reached while the tab can be used: during an audio export its clicks
    /// and keys are refused (decision 10).
    pub(super) fn choose_audio(&mut self, choice: AudioChoice) {
        let Some(prefs) = self.settings.audio.choose(choice) else {
            return;
        };
        self.settings.audio.apply(&prefs);
        self.input_event_tx
            .send(InputEvent::SaveAudioPrefs { prefs })
            .ok();
    }

    /// Flips *Allow AI agents*: the `"agent-bridge"` thread opens or closes
    /// its socket at once, and the handler saves the setting. See
    /// `360-mcp-server.md`.
    pub(super) fn toggle_agent_bridge(&mut self) {
        let on = self.settings.ai.toggle();
        self.input_event_tx
            .send(InputEvent::SaveAgentBridge { enabled: on })
            .ok();
    }

    /// Connects the port under the focused list's cursor and has the
    /// sequencer save both connected ports (Enter, or a double-click on a
    /// port). Nothing on the offset row, whose nudges already apply.
    pub(super) fn connect_focused_port(&mut self) {
        let Some(side) = self.settings.midi.focus.port_side() else {
            return;
        };
        self.settings.midi.list_mut(side).connect();
        self.input_event_tx
            .send(InputEvent::ConfirmMidiPorts {
                in_port: self.settings.midi.input.current_name(),
                out_port: self.settings.midi.output.current_name(),
            })
            .ok();
    }

    /// A press in the settings modal: a tab shows it, a section focuses its
    /// row, a port is focused with its cursor there, a theme is applied, a
    /// shortcut row is selected (and records on its chords), Reset all arms
    /// or confirms, a link opens in the browser, Check for updates starts a
    /// check, and a press outside the panel closes the modal. `double`
    /// (the second press of a double-click) then acts as Enter on a port.
    /// Any press ends a shortcut's recording (`KeyboardTab::click`, which
    /// takes the Keyboard tab's own hits).
    pub(super) fn click_settings(&mut self, x: f32, y: f32, double: bool) {
        let hit = self.settings_hit_at(pos2(x, y));
        let click = match hit {
            Some(SettingsHit::Shortcut { row, keys }) => TabClick::Row { row, keys },
            Some(SettingsHit::Search) => TabClick::Search,
            Some(SettingsHit::ResetAll) => TabClick::ResetAll,
            _ => TabClick::Elsewhere,
        };
        let result = self.settings.keys.click(click, &mut self.keymap);
        if self.apply_tab_key(result) {
            return;
        }
        let Some(hit) = hit else {
            if !double {
                self.close_overlay();
            }
            return;
        };
        match hit {
            SettingsHit::Tab(tab) => self.settings.tab = tab,
            SettingsHit::AudioSection(focus) => self.settings.audio.focus = focus,
            SettingsHit::Audio(choice) => self.choose_audio(choice),
            SettingsHit::Section(focus) => self.settings.midi.focus = focus,
            SettingsHit::Keybed(size) => {
                self.settings.midi.focus = MidiSettingsFocus::Keybed;
                self.set_keybed_size(size);
            }
            SettingsHit::AgentBridge => self.toggle_agent_bridge(),
            SettingsHit::CopyCommand => self.settings.ai.request_copy(),
            SettingsHit::Port(side, idx) => {
                self.settings.midi.focus = side.focus();
                self.settings.midi.list_mut(side).select(idx);
                if double {
                    self.connect_focused_port();
                }
            }
            SettingsHit::Theme(idx) => self.apply_theme(idx),
            SettingsHit::Link(link) => self.open_about_link(link),
            SettingsHit::CheckForUpdates => self.settings.about.request_check(),
            // The Keyboard tab's own, taken above.
            SettingsHit::Shortcut { .. }
            | SettingsHit::Search
            | SettingsHit::ResetAll
            | SettingsHit::Panel => {}
        }
    }

    /// A wheel or trackpad scroll in the settings modal: scrolls the theme
    /// list or the Keyboard tab's list a row per row height of travel. The
    /// Audio and MIDI tabs' lists follow their cursors only; the AI and
    /// About tabs don't scroll.
    pub(super) fn scroll_settings(&mut self, delta_y: f32) {
        if matches!(
            self.settings.tab,
            SettingsTab::Audio | SettingsTab::Midi | SettingsTab::Ai | SettingsTab::About
        ) {
            return;
        }
        let rows = wheel_rows(&mut self.settings.wheel, delta_y, Self::SETTINGS_ROW_H);
        if rows == 0 {
            return;
        }
        match self.settings.tab {
            SettingsTab::Audio | SettingsTab::Midi | SettingsTab::Ai | SettingsTab::About => {}
            SettingsTab::Appearance => {
                self.settings.theme_scroll = scroll_by(
                    self.settings.theme_scroll,
                    rows,
                    theme::theme_count(),
                    THEME_ROWS,
                );
            }
            SettingsTab::Keyboard => {
                let visible = self.keyboard_visible_lines();
                self.settings.keys.scroll(rows, visible, &self.keymap);
            }
        }
    }
}

/// A menu item's key equivalent as the key events egui would have had
/// without the menu: `chord`'s key pressed, then released.
fn chord_key_events(chord: Chord) -> [Event; 2] {
    let modifiers = Modifiers {
        alt: chord.alt,
        ctrl: chord.ctrl,
        shift: chord.shift,
        mac_cmd: chord.command,
        command: chord.command,
    };
    [true, false].map(|pressed| Event::Key {
        key: chord.key,
        physical_key: Some(chord.key),
        pressed,
        repeat: false,
        modifiers,
    })
}

#[cfg(test)]
mod tests {
    use egui::{Event, Key};

    use super::{
        chord_key_events, is_settings_chord, scroll_by, settings_tab_step, wheel_rows, window_start,
    };
    use crate::core::input_event::KeyModifiers;
    use crate::core::keymap::{Chord, PLUGIN_EDITOR, PROJECT_CHORDS};

    /// Each File menu item's chord comes back as itself: a press, then a
    /// release, with its modifiers, so the input chain reads the key the menu
    /// took.
    #[test]
    fn a_menu_chord_is_pressed_then_released_as_itself() {
        for chord in PROJECT_CHORDS
            .into_iter()
            .chain([Chord::cmd(Key::Comma), PLUGIN_EDITOR])
        {
            let events = chord_key_events(chord);
            let mut pressed = Vec::new();
            for event in &events {
                let Event::Key {
                    key,
                    physical_key,
                    pressed: down,
                    repeat,
                    modifiers,
                } = event
                else {
                    panic!("not a key event: {event:?}");
                };
                assert_eq!(*physical_key, Some(*key));
                assert!(!repeat);
                let mods = KeyModifiers {
                    shift: modifiers.shift,
                    command: modifiers.mac_cmd,
                    alt: modifiers.alt,
                    ctrl: modifiers.ctrl,
                };
                assert_eq!(Chord::from_press(*key, mods), chord);
                pressed.push(*down);
            }
            assert_eq!(pressed, [true, false]);
        }
    }

    /// Modifier state from its four flags.
    fn mods(command: bool, ctrl: bool, shift: bool, alt: bool) -> KeyModifiers {
        KeyModifiers {
            shift,
            command,
            ctrl,
            alt,
        }
    }

    #[test]
    fn only_a_bare_command_comma_is_the_settings_chord() {
        assert!(is_settings_chord(
            Key::Comma,
            mods(true, false, false, false)
        ));
        assert!(!is_settings_chord(
            Key::Comma,
            mods(false, false, false, false)
        ));
        assert!(!is_settings_chord(
            Key::Comma,
            mods(true, false, true, false)
        ));
        assert!(!is_settings_chord(
            Key::Comma,
            mods(true, false, false, true)
        ));
        assert!(!is_settings_chord(
            Key::Period,
            mods(true, false, false, false)
        ));
    }

    #[test]
    fn ctrl_tab_steps_the_tab_either_way() {
        assert_eq!(
            settings_tab_step(Key::Tab, mods(false, true, false, false)),
            Some(1)
        );
        assert_eq!(
            settings_tab_step(Key::Tab, mods(false, true, true, false)),
            Some(-1)
        );
        assert_eq!(
            settings_tab_step(Key::Tab, mods(false, false, false, false)),
            None
        );
    }

    #[test]
    fn command_shift_brackets_step_the_tab_in_either_form() {
        let chord = mods(true, false, true, false);
        assert_eq!(settings_tab_step(Key::CloseBracket, chord), Some(1));
        assert_eq!(settings_tab_step(Key::CloseCurlyBracket, chord), Some(1));
        assert_eq!(settings_tab_step(Key::OpenBracket, chord), Some(-1));
        assert_eq!(settings_tab_step(Key::OpenCurlyBracket, chord), Some(-1));
        let no_shift = mods(true, false, false, false);
        assert_eq!(settings_tab_step(Key::CloseBracket, no_shift), None);
    }

    #[test]
    fn a_wheel_moves_whole_rows_against_the_delta_and_carries_the_rest() {
        let mut carry = 0.0;
        assert_eq!(wheel_rows(&mut carry, -25.0, 10.0), 2);
        assert_eq!(carry, -5.0);
        assert_eq!(wheel_rows(&mut carry, -4.0, 10.0), 0);
        assert_eq!(wheel_rows(&mut carry, 30.0, 10.0), -2);
        assert_eq!(carry, 1.0);
    }

    #[test]
    fn a_wheel_scroll_stays_inside_the_list() {
        assert_eq!(scroll_by(0, -3, 30, 14), 0);
        assert_eq!(scroll_by(10, 3, 30, 14), 13);
        assert_eq!(scroll_by(10, 100, 30, 14), 16);
        // A list that fits never scrolls.
        assert_eq!(scroll_by(0, 5, 10, 14), 0);
    }

    #[test]
    fn a_window_never_runs_past_the_end_of_the_list() {
        assert_eq!(window_start(3, 10, 4), 3);
        assert_eq!(window_start(6, 8, 4), 4);
        assert_eq!(window_start(2, 3, 4), 0);
    }
}
