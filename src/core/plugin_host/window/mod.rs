//! A minimal native window to host an **embedded** plugin editor, whatever the
//! format, and the window policy the formats share.
//!
//! Most plugins (u-he, JUCE-based, ...) only support embedded GUIs, not floating
//! ones, so the host has to provide a parent view. `PluginWindow` is the
//! smallest thing that works: a plain titled window whose content view is
//! handed to the plugin (CLAP `gui.set_parent`, VST3 `IPlugView::attached`).
//! Plugin-initiated resizes (e.g. zooming the editor) are forwarded here via
//! `set_content_size` when the plugin asks for one — from the CLAP editor's
//! `pump` after `request_resize`, from inside VST3's `IPlugFrame::resizeView`.
//! The other direction is left out by decision (issue #8): the window has no
//! resizable frame, so its edge can't be dragged. A plugin that resizes offers
//! its own grip or zoom setting, which comes through the path above, and a
//! fixed-size one couldn't follow a drag anyway.
//!
//! The window floats above the main app window (`PluginWindow::set_level`,
//! driven from each editor's `pump` through [`editor_level`]) while Stev
//! is the active application, so adjusting the main window doesn't bury the
//! editor; it drops back to a normal level when the user switches to another
//! app, and behind the main window while that shows a dialog the user must
//! answer, so the dialog isn't hidden behind it.
//!
//! The window is destroyed together with the plugin's view when the editor is
//! closed (see [`InstrumentEditor::close`](super::editor::InstrumentEditor::close)), so its
//! on-screen position is not preserved by the window itself: the editor
//! remembers `PluginWindow::frame_top_left` before tearing it down and hands
//! it back to `PluginWindow::new` on the next open. Positions cross this API
//! as [`Pos2`](egui::Pos2), in the OS's own screen coordinates, so the
//! formats' editors carry no OS type (`630-windows-vst3-host.md` decision 4).
//! Sizes cross it in the plugin APIs' own units, which VST3 and CLAP share on
//! each OS: points on macOS, where AppKit scales the view, and physical pixels
//! on Windows, where the plugin is told the monitor's scale ([`plugin_scale`],
//! then `PluginWindow::take_scale_change`) and scales itself. So the editors
//! convert nothing; a scale of `None` means the OS does the scaling.
//!
//! The window itself is per-OS: `macos` (an `NSWindow` whose level is raised
//! and lowered) and `windows` (a Win32 window owned by eframe's, which
//! Windows keeps above it).

use std::ffi::CStr;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos::app_active;
#[cfg(target_os = "macos")]
pub(crate) use macos::run_held_back_messages;
#[cfg(target_os = "macos")]
pub(super) use macos::{EditorWindow, PluginWindow, plugin_scale};
#[cfg(target_os = "windows")]
use windows::app_active;
#[cfg(target_os = "windows")]
pub(super) use windows::{PluginWindow, plugin_scale};
#[cfg(target_os = "windows")]
pub(crate) use windows::{attach_editor_owner, run_held_back_messages};

/// The kind of native view a plugin's editor is parented into, by the name
/// the plugin APIs give it: VST3's platform type (`kPlatformTypeNSView`,
/// `kPlatformTypeHWND`) is literally this string.
pub(super) const NATIVE_VIEW: &CStr = if cfg!(target_os = "macos") {
    c"NSView"
} else {
    c"HWND"
};

/// Editor content size for a plugin that does not report one — the same for
/// every format, so an unreporting plugin opens the same size whichever it is.
pub(super) const FALLBACK_SIZE: (f64, f64) = (900.0, 600.0);

/// Editor window title: `"<plugin> — Track N"`, one-based.
pub(super) fn editor_title(plugin_name: &str, track: usize) -> String {
    format!("{plugin_name} — Track {}", track + 1)
}

/// Where an editor window sits against the main window — set each frame by
/// the editor's `pump` ([`editor_level`]), applied by
/// `PluginWindow::set_level`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorLevel {
    /// Above every normal window: shown while the user works in Stev, so
    /// adjusting the main window doesn't bury it.
    Float,
    /// An ordinary window: Stev isn't the frontmost app, so it doesn't hover
    /// over unrelated windows — or it isn't shown.
    Normal,
    /// An ordinary window sent to the back: the main window shows a dialog
    /// the user must answer (the unsaved-changes prompt, Save As), which the
    /// editor would otherwise cover.
    Behind,
}

/// The level for an editor window — `shown` (a hidden CLAP editor never
/// floats), and `yield_to_main` while the main window shows a dialog.
/// Floating needs Stev to be the frontmost (active) application.
pub(super) fn editor_level(shown: bool, yield_to_main: bool) -> EditorLevel {
    if yield_to_main {
        EditorLevel::Behind
    } else if shown && app_active() {
        EditorLevel::Float
    } else {
        EditorLevel::Normal
    }
}
