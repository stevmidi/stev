//! The editor window on Windows: not built yet. Phase 2 of
//! `630-windows-vst3-host.md` makes it a top-level Win32 window owned by
//! eframe's (decisions 16–18). Until then [`PluginWindow::new`] logs and
//! returns `None`, so `v` opens no editor and the plugin keeps playing.

use std::convert::Infallible;
use std::ffi::c_void;

use egui::Pos2;
use log::info;

use super::EditorLevel;

/// Whether Stev is the frontmost application. Nothing asks before an editor
/// window exists, and none does yet.
pub(super) fn app_active() -> bool {
    false
}

/// The editor window, which can't exist yet: the type is uninhabited, so every
/// method below is unreachable by construction.
pub(in crate::core::plugin_host) struct PluginWindow(Infallible);

impl PluginWindow {
    /// Logs that editors aren't there yet on Windows, and makes no window.
    pub(in crate::core::plugin_host) fn new(
        title: &str,
        _width: f64,
        _height: f64,
        _top_left: Option<Pos2>,
    ) -> Option<Self> {
        info!(
            "plugin host: no editor for {title} yet, editors on Windows come with docs/630 phase 2"
        );
        None
    }

    /// The window's top-left corner.
    pub(in crate::core::plugin_host) fn frame_top_left(&self) -> Pos2 {
        match self.0 {}
    }

    /// The parent the plugin's view would be attached to.
    pub(in crate::core::plugin_host) fn content_view_ptr(&self) -> Option<*mut c_void> {
        match self.0 {}
    }

    /// Resizes the content area.
    pub(in crate::core::plugin_host) fn set_content_size(&self, _width: f64, _height: f64) {
        match self.0 {}
    }

    /// Puts the window at `level`.
    pub(in crate::core::plugin_host) fn set_level(&self, _level: EditorLevel) {
        match self.0 {}
    }

    /// Brings the window to the front.
    pub(in crate::core::plugin_host) fn show(&self) {
        match self.0 {}
    }

    /// Whether the user has closed the editor since the last call.
    pub(in crate::core::plugin_host) fn take_closed(&self) -> bool {
        match self.0 {}
    }
}
