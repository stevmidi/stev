//! The scan child's process setup on Windows (`630` decision 14): no console
//! window per bundle, no crash dialog, and a COM apartment for the plugin.

use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::null;

use windows_sys::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};
use windows_sys::Win32::System::Ole::OleInitialize;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Before any plugin is loaded: a plugin that crashes takes only this child,
/// with no "Stev has stopped working" dialog for the user to dismiss, and the
/// thread is the single-threaded COM apartment plugins assume (`630`
/// decision 10).
pub(super) fn prepare_scan_child() {
    // SAFETY: plain process-wide settings, made before any plugin code runs.
    // `OleInitialize` takes a reserved null; a failure is left for the load
    // path's apartment check to report.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        OleInitialize(null());
    }
}

/// The parent's half: Stev is a console-subsystem binary today, so without
/// this every scanned bundle would flash a console window.
pub(super) fn configure_scan_command(command: &mut Command) {
    command.creation_flags(CREATE_NO_WINDOW);
}
