//! The scan child's process setup on macOS: out of the Dock.
//!
//! Inside `Stev.app` the child carries the bundle's identity, so a plugin that
//! brings up AppKit while it is scanned would make it a regular app with a
//! second Stev icon. The child sets itself to `Prohibited` before scanning, and
//! the parent sets [`QT_FOREGROUND_TRANSFORM_OFF`], since Qt makes its process a
//! regular app at startup whatever the policy already is.

use std::process::Command;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

/// The environment variable that stops Qt from making its process a regular,
/// Dock-icon app when a Qt-based plugin (Kontakt 8) starts its
/// `QApplication` during a scan. Set on every scan child.
const QT_FOREGROUND_TRANSFORM_OFF: &str = "QT_MAC_DISABLE_FOREGROUND_APPLICATION_TRANSFORM";

/// Makes this scan child a `Prohibited` app, with no Dock icon and no menu
/// bar, before a plugin can touch AppKit. Inside `Stev.app` the default would
/// be a regular app, so a plugin that creates `NSApplication` during
/// `bundleEntry` would flash a second Stev icon in the Dock.
pub(super) fn prepare_scan_child() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm)
            .setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
    }
}

/// The parent's half: keeps Qt from giving the child a Dock icon.
pub(super) fn configure_scan_command(command: &mut Command) {
    command.env(QT_FOREGROUND_TRANSFORM_OFF, "1");
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::scan_command;
    use super::*;

    #[test]
    fn a_scan_child_keeps_qt_from_giving_it_a_dock_icon() {
        // Without it, Kontakt 8's scan flashed a second Stev icon in the Dock
        // inside `Stev.app`: Qt makes its process a regular app at startup.
        let command = scan_command(
            Path::new("/Applications/Stev.app/Contents/MacOS/Stev"),
            Path::new("/Library/Audio/Plug-Ins/VST3/Kontakt 8.vst3"),
            Path::new("/tmp/out.json"),
        );
        let set = command
            .get_envs()
            .any(|(key, value)| key == QT_FOREGROUND_TRANSFORM_OFF && value.is_some());
        assert!(set);
    }
}
