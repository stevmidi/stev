//! Out-of-process bundle scanning: the child-process mode, and the parent side
//! that drives it.
//!
//! ## Why the scan cannot run in our process
//!
//! A VST3 `bundleEntry` is not a metadata read — it starts the plugin's real
//! runtime, and some of those runtimes demand the **main thread**. Kontakt 8's
//! constructs a full Qt `QApplication`, whose Cocoa platform integration calls
//! HIToolbox's Text Services Manager, which asserts it is on the main queue and
//! traps with `SIGILL` when it is not:
//!
//! ```text
//! scan → ModuleStartup::startup() → ni::qt::Module::Module
//!      → QApplicationPrivate::init → QCocoaIntegration → QCocoaInputContext
//!      → TSMGetInputSourcePropertyWithSetter
//!      → islGetInputSourceListWithAdditions → dispatch_assert_queue → SIGILL
//! ```
//!
//! Our own main thread is not available: it belongs to winit/egui, a scan takes
//! the better part of a minute, and handing it to a second GUI toolkit's event
//! dispatcher is the conflict every serious host scans out-of-process to avoid.
//!
//! ## The design
//!
//! The parent re-invokes **its own binary** with [`SCAN_FLAG`], one child per
//! bundle. The child scans that one bundle on *its* main thread — which is
//! free — writes the result as JSON to a file the parent names, and exits.
//! One child per bundle rather than one for the whole batch because it makes a
//! plugin that crashes or hangs cost exactly itself: the parent records the
//! failure and moves on with the rest of the catalog intact. A bundle that
//! would not load, or threw while loading, is a result too: the child writes
//! the reason (`ScanResult::error`). Only a crash or a hang leaves no result,
//! and the parent names those from how the child ended
//! ([`failure_without_result`]).
//!
//! Results go to a **file**, not stdout, because plugins print to stdout and
//! stderr as they initialise and would otherwise corrupt the payload.
//!
//! The process setup around that protocol keeps the child out of the Dock.
//! Inside `Stev.app` the child carries the bundle's identity, so a plugin that
//! brings up AppKit while it is scanned would make it a regular app with a
//! second Stev icon. The child sets itself to `Prohibited` before scanning,
//! and the parent sets [`QT_FOREGROUND_TRANSFORM_OFF`], since Qt makes its
//! process a regular app at startup whatever the policy already is.
//!
//! The child ends with [`exit_without_destructors`], never a normal return: a
//! normal exit runs the loaded plugin's static destructors, which is its own
//! reliable way to abort (see `180-vst3-host.md`). The child has nothing worth
//! flushing beyond the result file, which it closes first.
//!
//! See `docs/180-vst3-host.md`.

use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use serde::{Deserialize, Serialize};

use crate::core::plugin_host::catalog::{ScanFailure, ScanFailureKind};
use crate::core::plugin_host::exit_without_destructors;

use super::cache::CachedClass;
use super::discovery::classes_in_bundle;

/// The argument that puts a freshly-launched Stev into scan-child mode.
/// Checked before anything else in `main`.
pub(crate) const SCAN_FLAG: &str = "--scan-vst3-bundle";

/// How long a single bundle gets before the parent gives up on it and records
/// a failure. Generous: the heaviest sampler libraries take several seconds to
/// initialise, and a false timeout costs the user that plugin until they
/// reinstall it. A hung child is killed.
const SCAN_TIMEOUT: Duration = Duration::from_secs(30);

/// What a scan child writes out.
#[derive(Serialize, Deserialize, Default)]
struct ScanResult {
    /// The instrument classes found. Empty is a valid, cacheable answer — the
    /// bundle is an effect.
    classes: Vec<CachedClass>,
    /// Why the bundle would not load, or what it threw while loading. `None`
    /// for a bundle that loaded, whatever classes it has.
    #[serde(default)]
    error: Option<ScanFailure>,
}

impl ScanResult {
    /// The result of scanning a bundle: its classes, or why it failed.
    fn of(scan: Result<Vec<CachedClass>, ScanFailure>) -> Self {
        match scan {
            Ok(classes) => Self {
                classes,
                error: None,
            },
            Err(failure) => Self {
                classes: Vec::new(),
                error: Some(failure),
            },
        }
    }

    /// What the parent makes of it: the classes, or the failure to cache.
    fn into_scan(self) -> Result<Vec<CachedClass>, ScanFailure> {
        match self.error {
            Some(failure) => Err(failure),
            None => Ok(self.classes),
        }
    }
}

/// If this process was launched as a scan child, do the scan and never return.
/// Call first thing in `main`, before any app setup: the child must not open
/// audio devices, MIDI ports or a window.
///
/// Returns normally — having done nothing — when the flag is absent.
pub(crate) fn run_if_scan_child() {
    let args: Vec<String> = std::env::args().collect();
    let Some(flag_at) = args.iter().position(|a| a == SCAN_FLAG) else {
        return;
    };
    let (Some(bundle), Some(out_path)) = (args.get(flag_at + 1), args.get(flag_at + 2)) else {
        // Malformed invocation: fail rather than fall through into the app,
        // which would open a second window and a second audio device.
        exit_without_destructors(2);
    };

    prepare_scan_child();
    // This is the whole point of the child: `main` runs on the main thread, so
    // a plugin that requires it during `bundleEntry` gets it.
    let result = ScanResult::of(classes_in_bundle(Path::new(bundle)));

    // A child installs no logger (its stderr is discarded anyway, and it must
    // never rotate the app's log), so the result file carries the reason a
    // bundle would not load, and otherwise its exit status is what it
    // reports: the parent logs either (`scan_bundle_out_of_process`).
    let written = serde_json::to_string(&result)
        .ok()
        .and_then(|text| std::fs::write(out_path, text).ok());
    exit_without_destructors(if written.is_some() { 0 } else { 1 });
}

/// Scans one bundle in a child process. `Ok(classes)` on a clean scan (an empty
/// vector meaning "no instruments here"), `Err` with the reason if the bundle
/// would not load or threw, or the child crashed or timed out — which the
/// caller caches as a failure so it is not retried on every launch.
pub(super) fn scan_bundle_out_of_process(bundle: &Path) -> Result<Vec<CachedClass>, ScanFailure> {
    let exe = std::env::current_exe().map_err(|e| {
        ScanFailure::new(
            ScanFailureKind::WouldNotLoad,
            format!("no path to our own binary: {e}"),
        )
    })?;
    let out_path = result_path(bundle);
    // A stale file from a previous run must not be mistaken for this run's
    // result if the child dies before writing.
    let _ = std::fs::remove_file(&out_path);

    let mut child = scan_command(&exe, bundle, &out_path).spawn().map_err(|e| {
        ScanFailure::new(
            ScanFailureKind::WouldNotLoad,
            format!("could not spawn a scan child: {e}"),
        )
    })?;

    let ending = wait_with_timeout(&mut child, SCAN_TIMEOUT).map_err(|e| {
        ScanFailure::new(
            ScanFailureKind::WouldNotLoad,
            format!("could not wait for the scan child: {e}"),
        )
    })?;
    let result = std::fs::read_to_string(&out_path)
        .ok()
        .and_then(|text| serde_json::from_str::<ScanResult>(&text).ok());
    let _ = std::fs::remove_file(&out_path);

    match result {
        // A result file means the scan itself completed, whatever the plugin
        // got up to on its way out afterwards.
        Some(result) => result.into_scan(),
        None => Err(failure_without_result(ending)),
    }
}

/// How a scan child ended.
#[derive(Debug)]
enum Ending {
    /// It exited, or a signal killed it.
    Exited(ExitStatus),
    /// It was still running at the timeout and was killed.
    TimedOut(Duration),
}

/// Why a scan failed when its child left no result: a signal is the plugin
/// crashing it ([`ScanFailureKind::Crashed`]), the timeout is it hanging
/// ([`Hung`](ScanFailureKind::Hung)), and any other exit is a child that
/// could not write its result.
fn failure_without_result(ending: Ending) -> ScanFailure {
    match ending {
        Ending::TimedOut(timeout) => ScanFailure::new(
            ScanFailureKind::Hung,
            format!("the scan child was killed after {}s", timeout.as_secs()),
        ),
        Ending::Exited(status) if status.signal().is_some() => ScanFailure::new(
            ScanFailureKind::Crashed,
            format!("the scan child crashed ({status})"),
        ),
        Ending::Exited(status) => ScanFailure::new(
            ScanFailureKind::WouldNotLoad,
            format!("the scan child ended without a result ({status})"),
        ),
    }
}

/// The command that runs `exe` as a scan child of `bundle`, writing to
/// `out_path`.
fn scan_command(exe: &Path, bundle: &Path, out_path: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .arg(SCAN_FLAG)
        .arg(bundle)
        .arg(out_path)
        // Plugins are chatty during initialisation and none of it is ours to
        // relay; the real payload goes to `out_path`.
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .stdin(Stdio::null());
    configure_scan_command(&mut command);
    command
}

/// Waits for `child`, killing it if it outlives `timeout`. Returns how it
/// ended, for the failure when it left no result.
fn wait_with_timeout(child: &mut Child, timeout: Duration) -> std::io::Result<Ending> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Ending::Exited(status));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Ending::TimedOut(timeout));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Where a child writes its result. Includes our own process id so two
/// Stev instances scanning at once cannot read each other's files.
fn result_path(bundle: &Path) -> PathBuf {
    let stem: String = bundle
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    std::env::temp_dir().join(format!("stev-vst3-scan-{}-{stem}.json", std::process::id()))
}

/// The environment variable that stops Qt from making its process a regular,
/// Dock-icon app when a Qt-based plugin (Kontakt 8) starts its
/// `QApplication` during a scan. Set on every scan child.
const QT_FOREGROUND_TRANSFORM_OFF: &str = "QT_MAC_DISABLE_FOREGROUND_APPLICATION_TRANSFORM";

/// Makes this scan child a `Prohibited` app, with no Dock icon and no menu
/// bar, before a plugin can touch AppKit. Inside `Stev.app` the default would
/// be a regular app, so a plugin that creates `NSApplication` during
/// `bundleEntry` would flash a second Stev icon in the Dock.
fn prepare_scan_child() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm)
            .setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
    }
}

/// The parent's half: keeps Qt from giving the child a Dock icon.
fn configure_scan_command(command: &mut Command) {
    command.env(QT_FOREGROUND_TRANSFORM_OFF, "1");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_paths_are_per_process_and_per_bundle() {
        let a = result_path(Path::new("/Library/Audio/Plug-Ins/VST3/Kontakt 8.vst3"));
        let b = result_path(Path::new("/Library/Audio/Plug-Ins/VST3/Serum2.vst3"));
        assert_ne!(a, b);
        let pid = std::process::id().to_string();
        assert!(a.to_string_lossy().contains(&pid));
        // Spaces and punctuation from the bundle name must not reach the path.
        assert!(
            a.file_name()
                .unwrap()
                .to_string_lossy()
                .contains("Kontakt8")
        );
    }

    #[test]
    fn a_bundle_with_no_usable_name_still_yields_a_path() {
        let path = result_path(Path::new("/"));
        assert!(path.to_string_lossy().contains("stev-vst3-scan-"));
    }

    #[test]
    fn an_empty_class_list_round_trips_as_a_valid_result() {
        // "This bundle is an effect" must survive as a cacheable answer, not
        // decay into a parse failure.
        let text = serde_json::to_string(&ScanResult::default()).unwrap();
        let back: ScanResult = serde_json::from_str(&text).unwrap();
        assert_eq!(back.into_scan(), Ok(Vec::new()));
    }

    /// A throw used to come back as an empty class list and be cached as an
    /// effect, with nothing logged (#54).
    #[test]
    fn a_load_error_reaches_the_parent_as_a_failure() {
        let failure = ScanFailure::new(
            ScanFailureKind::Threw,
            "bundleEntry threw std::runtime_error: thrower: entry",
        );
        let text = serde_json::to_string(&ScanResult::of(Err(failure.clone()))).unwrap();
        let back: ScanResult = serde_json::from_str(&text).unwrap();
        assert_eq!(back.into_scan(), Err(failure));
    }

    /// A raw wait status, as `waitpid` reports it: a signal in the low bits,
    /// an exit code in the next byte.
    fn status(raw: i32) -> ExitStatus {
        ExitStatus::from_raw(raw)
    }

    #[test]
    fn a_child_killed_by_a_signal_crashed() {
        let failure = failure_without_result(Ending::Exited(status(11)));
        assert_eq!(failure.kind, ScanFailureKind::Crashed);
        assert!(failure.detail.contains("SIGSEGV"), "{}", failure.detail);
        // An abort, e.g. `Rust cannot catch foreign exceptions`, too.
        let abort = failure_without_result(Ending::Exited(status(6)));
        assert_eq!(abort.kind, ScanFailureKind::Crashed);
    }

    #[test]
    fn a_child_killed_at_the_timeout_hung() {
        let failure = failure_without_result(Ending::TimedOut(SCAN_TIMEOUT));
        assert_eq!(failure.kind, ScanFailureKind::Hung);
        assert!(failure.detail.contains("30s"), "{}", failure.detail);
    }

    #[test]
    fn a_child_that_exited_without_a_result_would_not_load() {
        let failure = failure_without_result(Ending::Exited(status(1 << 8)));
        assert_eq!(failure.kind, ScanFailureKind::WouldNotLoad);
        assert!(failure.detail.contains('1'), "{}", failure.detail);
    }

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
