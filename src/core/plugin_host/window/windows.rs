//! The editor window on Windows: a top-level Win32 window of Stev's own,
//! owned by eframe's, whose client area is the `HWND` the plugin's view is
//! attached to as a child (`630-windows-vst3-host.md` decisions 16–18). The
//! policy it carries out is in the parent module.
//!
//! - **Its messages need no loop of our own.** The window is created on the
//!   eframe main thread, and winit's message loop dispatches every window of
//!   that thread, so [`window_proc`] runs from it. Except what that loop holds
//!   back: Windows hands out `WM_PAINT` and `WM_TIMER` only when nothing else
//!   waits, and `WM_TIMER` after every paint, so while the main window keeps
//!   repainting (a knob being turned wakes it each move) the plugin's timers
//!   and paints wait, and its animated graphics fall seconds behind.
//!   [`run_held_back_messages`] runs them once a frame.
//! - **Above the main window by ownership.** Windows keeps an owned window
//!   above its owner, and hides and shows it with the owner on minimise and
//!   restore, so [`EditorLevel::Float`] and [`EditorLevel::Normal`] are the
//!   same thing here. [`EditorLevel::Behind`] drops the ownership while the
//!   main window shows a dialog, and puts it back after.
//! - **Sizes are physical pixels.** Windows leaves scaling to the plugin: it
//!   is told the monitor's scale ([`plugin_scale`], then
//!   [`PluginWindow::take_scale_change`] when the window moves to a monitor
//!   with another scale) and speaks pixels from then on, so the window takes
//!   its content size as pixels too.
//! - **Positions are the frame's top-left in screen pixels**, the coordinates
//!   Windows gives a per-monitor DPI aware process. They are only ever handed
//!   back to [`PluginWindow::new`], which puts them back on a monitor if the
//!   one they were on has gone.
//!
//! Must be created and used on the main thread: the owner is eframe's window,
//! and a window's messages go to the thread that created it.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::iter::once;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use eframe::CreationContext;
use egui::{Pos2, pos2};
use log::warn;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_WINDOW, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow, RDW_NOCHILDREN, RDW_UPDATENOW, RedrawWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EnumChildWindows, GWLP_HWNDPARENT, GWLP_USERDATA, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_TOP, IDC_ARROW, IsWindow, LoadCursorW, MSG,
    PM_NOREMOVE, PM_REMOVE, PeekMessageW, RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    USER_DEFAULT_SCREEN_DPI, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DPICHANGED, WM_TIMER,
    WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN, WS_OVERLAPPED, WS_SYSMENU,
};
use windows_sys::core::BOOL;

use super::EditorLevel;
use crate::core::plugin_host::editor_keys;

/// The editor window's style: a title bar with a close button, no resizable
/// frame (issue #8's decision) and no minimise button (an owned window goes
/// with its owner). `WS_CLIPCHILDREN` keeps the frame from painting over the
/// plugin's view.
const STYLE: WINDOW_STYLE = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
/// No extended style: an owned window has no taskbar button of its own.
const EX_STYLE: WINDOW_EX_STYLE = 0;
/// The most timers [`run_held_back_messages`] runs in one go, each once: a
/// bound on the thread's timers, not on how often one runs.
const MAX_TIMERS: usize = 64;

thread_local! {
    /// (main thread) eframe's window, which every editor window is owned by.
    /// Null until [`attach_editor_owner`] runs.
    static OWNER: Cell<HWND> = const { Cell::new(null_mut()) };
    /// (main thread) The live editor windows, for [`run_held_back_messages`]
    /// to flush: added by [`PluginWindow::new`], removed by its drop.
    static EDITORS: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

/// Records eframe's window as the owner of the editor windows to come. Call
/// once, from the `eframe::run_native` creation closure.
pub(crate) fn attach_editor_owner(cc: &CreationContext<'_>) {
    match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => OWNER.set(handle.hwnd.get() as HWND),
        _ => warn!("plugin host: no Win32 main window, so editors will not stay above it"),
    }
}

/// Whether Stev is the foreground application: the foreground window belongs
/// to this process.
pub(super) fn app_active() -> bool {
    let mut pid = 0;
    // SAFETY: plain Win32 queries; a null foreground window gives pid 0.
    unsafe {
        let foreground = GetForegroundWindow();
        !foreground.is_null()
            && GetWindowThreadProcessId(foreground, &mut pid) != 0
            && pid == GetCurrentProcessId()
    }
}

/// (main thread, once a frame) Runs what Windows holds back from the editors
/// while the main window keeps repainting (module docs): the thread's due
/// timers, then the paints pending in each editor window and the plugin's
/// view inside it. Each due timer runs once. Both are what winit's loop would
/// dispatch once the main
/// window let it, only sooner; a timer of a window not a plugin's runs early
/// too, which is harmless. Only the main thread's own windows are painted: a
/// child window a plugin made on a thread of its own paints from that
/// thread's loop, and forcing it would make every frame wait on that thread.
/// Nothing to do while no editor is open.
///
/// It runs inside eframe's frame, and `PeekMessageW` also delivers the
/// messages other threads have sent to any window of this thread, eframe's
/// included. winit allows for that, as it must for a plugin that runs a loop
/// of its own when called: its window procedure, entered while its handler
/// runs, queues the event for after the handler returns, and a paint is put
/// off and asked for again. winit sets no timers, so the `WM_TIMER`s run here
/// are never its own.
pub(crate) fn run_held_back_messages() {
    if EDITORS.with_borrow(Vec::is_empty) {
        return;
    }
    let mut msg = MSG::default();
    // Each timer once: a plugin whose draw takes about as long as its
    // timer's interval (Serum 2's, ~14 ms while notes play) is due again by
    // the time it returns, and would otherwise be run back-to-back until
    // `MAX_TIMERS`, holding the frame for 100 ms or more.
    let mut ran: Vec<(HWND, WPARAM)> = Vec::new();
    for _ in 0..MAX_TIMERS {
        // SAFETY: the main thread, whose messages these are; `msg` is written
        // by `PeekMessageW` before it is dispatched.
        unsafe {
            if PeekMessageW(&mut msg, null_mut(), WM_TIMER, WM_TIMER, PM_NOREMOVE) == 0
                || ran.contains(&(msg.hwnd, msg.wParam))
            {
                break;
            }
            ran.push((msg.hwnd, msg.wParam));
            // The same message: a thread timer's window filter is -1 (only
            // messages with no window), else its own window.
            let window = if msg.hwnd.is_null() {
                -1isize as HWND
            } else {
                msg.hwnd
            };
            PeekMessageW(&mut msg, window, WM_TIMER, WM_TIMER, PM_REMOVE);
            DispatchMessageW(&msg);
        }
    }
    // A copy: a plugin's paint may call back into the host, which must find
    // the list free.
    for editor in EDITORS.with_borrow(Vec::clone) {
        let mut windows = vec![editor];
        // SAFETY: a live editor window (it leaves the list before it is
        // destroyed), whose descendants are collected into `windows`, which
        // outlives the call.
        unsafe {
            EnumChildWindows(
                editor,
                Some(collect_window),
                &mut windows as *mut _ as LPARAM,
            )
        };
        // SAFETY: a plain query.
        let thread = unsafe { GetCurrentThreadId() };
        for hwnd in windows {
            // SAFETY: windows of this thread, painted now if they have a
            // pending update region; `GetWindowThreadProcessId` takes any
            // handle.
            unsafe {
                if GetWindowThreadProcessId(hwnd, null_mut()) == thread {
                    RedrawWindow(hwnd, null(), null_mut(), RDW_UPDATENOW | RDW_NOCHILDREN);
                }
            }
        }
    }
}

/// `EnumChildWindows`' callback: adds `hwnd` to the `Vec<HWND>` behind
/// `windows`, and goes on.
unsafe extern "system" fn collect_window(hwnd: HWND, windows: LPARAM) -> BOOL {
    // SAFETY: `windows` is the `&mut Vec<HWND>` `run_held_back_messages`
    // passed, alive for the enumeration.
    unsafe { (*(windows as *mut Vec<HWND>)).push(hwnd) };
    1
}

/// The scale to tell a plugin before its view is attached: that of the
/// monitor the editor will open on, the one under `top_left` or else the main
/// window's.
pub(in crate::core::plugin_host) fn plugin_scale(top_left: Option<Pos2>) -> Option<f64> {
    Some(scale_for_dpi(monitor_dpi(target_monitor(top_left))))
}

/// The per-window state [`window_proc`] writes and the [`PluginWindow`]
/// reads, boxed so its address is stable for `GWLP_USERDATA`.
struct WindowState {
    /// The close button (or Alt+F4) was used since the last
    /// [`PluginWindow::take_closed`].
    close_requested: Cell<bool>,
    /// The window's new DPI, if it changed since the last
    /// [`PluginWindow::take_scale_change`].
    pending_dpi: Cell<Option<u32>>,
}

/// The editor window's procedure. The close button only records a request:
/// the editor's `pump` tears the plugin's view down while the window is still
/// on screen, then drops the window, which destroys it (as on macOS, so a
/// slow plugin doesn't tear down behind an invisible window). A DPI change is
/// recorded for the pump too, which tells the plugin. The window takes the
/// rectangle Windows suggests with it at once: scaled for the new DPI and
/// placed so the window stays on the monitor that caused the change. Growing
/// or shrinking from its top-left corner instead could move its bulk back
/// across the edge to the other monitor, and back again with the next change.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` is either null (before `new` sets it, after
    // `drop` clears it) or the `WindowState` the `PluginWindow` owns, which
    // outlives the window.
    let state = unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState).as_ref() };
    if let Some(state) = state {
        match msg {
            WM_CLOSE => {
                state.close_requested.set(true);
                // The click arrived in a window eframe never hears about, so
                // nothing else would run the pump that acts on it.
                editor_keys::wake_ui();
                return 0;
            }
            WM_DPICHANGED => {
                // The new DPI is in the low word (x and y are always equal).
                state.pending_dpi.set(Some(u32::from(wparam as u16)));
                // SAFETY: `lparam` points at the suggested rectangle for the
                // length of the message; our own live window.
                unsafe {
                    let r = &*(lparam as *const RECT);
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                editor_keys::wake_ui();
                return 0;
            }
            _ => {}
        }
    }
    // SAFETY: the message as it came in.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Owns a native window for the plugin's embedded editor view.
pub(in crate::core::plugin_host) struct PluginWindow {
    /// The window the plugin's view is a child of.
    hwnd: HWND,
    /// eframe's window, the owner, or null without one.
    owner: HWND,
    /// What [`window_proc`] records; `hwnd`'s `GWLP_USERDATA` points here.
    state: Box<WindowState>,
    /// Last level applied by [`set_level`](Self::set_level), so the per-frame
    /// pump only calls into Win32 when it changes.
    level: Cell<EditorLevel>,
    /// No position was given: centre the window over the main one when it is
    /// first shown, at whatever size the plugin has settled on by then.
    centre_on_show: Cell<bool>,
}

impl PluginWindow {
    /// Creates a hidden window with a `width × height` client area in
    /// pixels. Call [`show`](Self::show) once the plugin's view is attached.
    ///
    /// `top_left` reopens the window where the user last left it (from
    /// [`frame_top_left`](Self::frame_top_left) before the previous teardown),
    /// moved onto a monitor if it is no longer on one; `None` centres it over
    /// the main window when shown.
    pub(in crate::core::plugin_host) fn new(
        title: &str,
        width: f64,
        height: f64,
        top_left: Option<Pos2>,
    ) -> Option<Self> {
        let class = window_class()?;
        let owner = OWNER.get();
        let monitor = target_monitor(top_left);
        let (frame_w, frame_h) = frame_size(width, height, monitor_dpi(monitor));
        let work = work_area(monitor);
        let (x, y) = match top_left {
            Some(p) => place_in(&work, (p.x as i32, p.y as i32), (frame_w, frame_h)),
            None => (work.left, work.top),
        };
        let title: Vec<u16> = title.encode_utf16().chain(once(0)).collect();

        // SAFETY: a registered class, a NUL-terminated title, and an owner
        // that is eframe's live window or null. A non-child window given a
        // parent is owned by it, not contained in it.
        let hwnd = unsafe {
            CreateWindowExW(
                EX_STYLE,
                class.as_ptr(),
                title.as_ptr(),
                STYLE,
                x,
                y,
                frame_w,
                frame_h,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        if hwnd.is_null() {
            warn!("plugin host: CreateWindowExW failed for an editor window");
            return None;
        }

        // SAFETY: `hwnd` is the window just made.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let state = Box::new(WindowState {
            close_requested: Cell::new(false),
            // The plugin was told the scale of the monitor this was meant to
            // open on; if Windows put it elsewhere, the pump tells it again.
            pending_dpi: Cell::new((dpi != monitor_dpi(monitor)).then_some(dpi)),
        });
        // SAFETY: the box outlives the window: `drop` clears the pointer and
        // destroys the window before the box goes.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &*state as *const WindowState as isize) };
        EDITORS.with_borrow_mut(|editors| editors.push(hwnd));

        Some(Self {
            hwnd,
            owner,
            state,
            level: Cell::new(EditorLevel::Normal),
            centre_on_show: Cell::new(top_left.is_none()),
        })
    }

    /// The frame's top-left corner in screen pixels, stashed by the editor
    /// before a teardown so the next open lands in the same spot.
    pub(in crate::core::plugin_host) fn frame_top_left(&self) -> Pos2 {
        let rect = self.frame_rect();
        pos2(rect.left as f32, rect.top as f32)
    }

    /// The `HWND` the plugin's view is attached to. Valid until this
    /// `PluginWindow` drops.
    pub(in crate::core::plugin_host) fn content_view_ptr(&self) -> Option<*mut c_void> {
        Some(self.hwnd)
    }

    /// Resizes the client area to `width × height` pixels, the plugin's size.
    /// The frame's top-left corner stays put, so a zooming editor grows
    /// downward from where the user put it.
    pub(in crate::core::plugin_host) fn set_content_size(&self, width: f64, height: f64) {
        // SAFETY: our own live window. Windows updates its DPI before it sends
        // `WM_DPICHANGED`, so this is the DPI the plugin was last told.
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        let (frame_w, frame_h) = frame_size(width, height, dpi);
        // SAFETY: our own live window.
        unsafe {
            SetWindowPos(
                self.hwnd,
                null_mut(),
                0,
                0,
                frame_w,
                frame_h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }

    /// Puts the window at `level` (see [`EditorLevel`]). Cheap to call every
    /// frame — only touches Win32 when the level changes. `Behind` drops the
    /// ownership, without which the window couldn't go below the main one,
    /// and slots it just under the main window; leaving `Behind` owns it
    /// again and brings it back on top.
    pub(in crate::core::plugin_host) fn set_level(&self, level: EditorLevel) {
        let was = self.level.replace(level);
        if self.owner.is_null() || (was == EditorLevel::Behind) == (level == EditorLevel::Behind) {
            return;
        }
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        // SAFETY: our own live window, and the owner, eframe's live window.
        unsafe {
            if level == EditorLevel::Behind {
                SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, 0);
                SetWindowPos(self.hwnd, self.owner, 0, 0, 0, 0, flags);
            } else {
                SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, self.owner as isize);
                SetWindowPos(self.hwnd, HWND_TOP, 0, 0, 0, 0, flags);
            }
        }
    }

    /// Shows the window and brings it to the front **without taking keyboard
    /// focus** — the main window keeps it, so the `v` toggle keeps working.
    /// The first show of a window opened without a position centres it over
    /// the main window.
    pub(in crate::core::plugin_host) fn show(&self) {
        let ((x, y), flags) = if self.centre_on_show.replace(false) {
            let frame = self.frame_rect();
            let size = (frame.right - frame.left, frame.bottom - frame.top);
            // SAFETY: our own live window.
            let monitor = unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) };
            let work = work_area(monitor);
            let over = if self.owner.is_null() {
                work
            } else {
                window_rect(self.owner).unwrap_or(work)
            };
            let at = place_in(&work, centred_on(&over, size), size);
            (at, SWP_NOSIZE | SWP_NOACTIVATE)
        } else {
            ((0, 0), SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOMOVE)
        };
        // SAFETY: our own live window.
        unsafe {
            SetWindowPos(self.hwnd, HWND_TOP, x, y, 0, 0, flags);
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    /// Whether the user has closed the editor since the last call, so its GUI
    /// should be torn down: the close button was used (the window is still on
    /// screen then, and goes when the caller drops this), or the window is
    /// gone. Its visibility doesn't count, unlike on macOS: an owned window is
    /// hidden whenever the main window is minimised.
    pub(in crate::core::plugin_host) fn take_closed(&self) -> bool {
        // SAFETY: `IsWindow` takes any handle.
        self.state.close_requested.replace(false) || unsafe { IsWindow(self.hwnd) } == 0
    }

    /// The scale to tell the plugin, if the window has moved to a monitor
    /// with another one since the last call.
    pub(in crate::core::plugin_host) fn take_scale_change(&self) -> Option<f64> {
        self.state.pending_dpi.take().map(scale_for_dpi)
    }

    /// The window's frame in screen pixels.
    fn frame_rect(&self) -> RECT {
        window_rect(self.hwnd).unwrap_or_default()
    }
}

impl Drop for PluginWindow {
    fn drop(&mut self) {
        EDITORS.with_borrow_mut(|editors| editors.retain(|&hwnd| hwnd != self.hwnd));
        // SAFETY: our own window. The pointer is cleared first, so the
        // messages `DestroyWindow` sends find no state that is about to go.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
        }
    }
}

/// The editor window class's NUL-terminated name, registered on first use;
/// `None` if registering failed.
fn window_class() -> Option<&'static [u16]> {
    static CLASS: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    CLASS
        .get_or_init(|| {
            let name: Vec<u16> = "StevPluginEditor".encode_utf16().chain(once(0)).collect();
            // SAFETY: a fully initialised class description whose name
            // outlives the process (it is kept in `CLASS`).
            let atom = unsafe {
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(window_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: GetModuleHandleW(null()),
                    hIcon: null_mut(),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    // The system's `COLOR_WINDOW + 1` convention for a stock
                    // colour brush: what shows before the plugin first paints.
                    hbrBackground: (COLOR_WINDOW + 1) as usize as *mut c_void,
                    lpszMenuName: null(),
                    lpszClassName: name.as_ptr(),
                    hIconSm: null_mut(),
                };
                RegisterClassExW(&class)
            };
            if atom == 0 {
                warn!("plugin host: could not register the editor window class");
                return None;
            }
            Some(name)
        })
        .as_deref()
}

/// The monitor an editor opens on: the one nearest `top_left`, else the main
/// window's, else the nearest to the screen's origin (the primary).
fn target_monitor(top_left: Option<Pos2>) -> HMONITOR {
    // SAFETY: plain Win32 queries; `MONITOR_DEFAULTTONEAREST` always returns
    // a monitor, and a null window gives the primary's.
    unsafe {
        match top_left {
            Some(p) => MonitorFromPoint(
                POINT {
                    x: p.x as i32,
                    y: p.y as i32,
                },
                MONITOR_DEFAULTTONEAREST,
            ),
            None => MonitorFromWindow(OWNER.get(), MONITOR_DEFAULTTONEAREST),
        }
    }
}

/// `monitor`'s effective DPI, or the unscaled 96 if Windows won't say.
fn monitor_dpi(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (0, 0);
    // SAFETY: a monitor handle from `MonitorFrom*`, and two local outputs.
    let ok = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } >= 0;
    if ok && x > 0 {
        x
    } else {
        USER_DEFAULT_SCREEN_DPI
    }
}

/// `monitor`'s work area (the screen less the taskbar), in screen pixels.
fn work_area(monitor: HMONITOR) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a monitor handle and a local `MONITORINFO` with `cbSize` set.
    unsafe { GetMonitorInfoW(monitor, &mut info) };
    info.rcWork
}

/// `hwnd`'s frame in screen pixels, if it is a window.
fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: any handle; a dead one fails and is reported as `None`.
    (unsafe { GetWindowRect(hwnd, &mut rect) } != 0).then_some(rect)
}

/// The frame size that gives a `width × height` client area at `dpi`.
fn frame_size(width: f64, height: f64, dpi: u32) -> (i32, i32) {
    let mut rect = RECT {
        right: width.round() as i32,
        bottom: height.round() as i32,
        ..Default::default()
    };
    // SAFETY: a local rect, adjusted in place.
    unsafe { AdjustWindowRectExForDpi(&mut rect, STYLE, 0, EX_STYLE, dpi) };
    (rect.right - rect.left, rect.bottom - rect.top)
}

/// The content scale a plugin is told for `dpi`: 1.0 at 96 DPI (100 %).
fn scale_for_dpi(dpi: u32) -> f64 {
    f64::from(dpi) / f64::from(USER_DEFAULT_SCREEN_DPI)
}

/// The top-left that centres a frame of `size` on `over`.
fn centred_on(over: &RECT, (width, height): (i32, i32)) -> (i32, i32) {
    (
        over.left + (over.right - over.left - width) / 2,
        over.top + (over.bottom - over.top - height) / 2,
    )
}

/// `wanted` moved as little as it takes to put a frame of `size` inside
/// `work`. A frame larger than `work` keeps its top-left corner (the title
/// bar) on it.
fn place_in(work: &RECT, (x, y): (i32, i32), (width, height): (i32, i32)) -> (i32, i32) {
    (
        x.min(work.right - width).max(work.left),
        y.min(work.bottom - height).max(work.top),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn the_scale_is_the_dpi_over_96() {
        assert_eq!(scale_for_dpi(96), 1.0);
        assert_eq!(scale_for_dpi(144), 1.5);
        assert_eq!(scale_for_dpi(192), 2.0);
    }

    #[test]
    fn a_frame_on_the_work_area_stays_where_it_is() {
        let work = rect(0, 0, 1920, 1040);
        assert_eq!(place_in(&work, (100, 200), (800, 600)), (100, 200));
    }

    #[test]
    fn a_frame_off_a_gone_monitor_comes_back_onto_this_one() {
        // Remembered on a second monitor to the right that is unplugged now.
        let work = rect(0, 0, 1920, 1040);
        assert_eq!(place_in(&work, (2500, 300), (800, 600)), (1120, 300));
        assert_eq!(place_in(&work, (-900, -50), (800, 600)), (0, 0));
    }

    #[test]
    fn a_frame_too_big_for_the_work_area_keeps_its_title_bar_on_it() {
        let work = rect(0, 0, 1280, 680);
        assert_eq!(place_in(&work, (300, 300), (1600, 900)), (0, 0));
    }

    #[test]
    fn a_monitor_left_of_the_primary_has_negative_coordinates() {
        let work = rect(-1920, 0, 0, 1040);
        assert_eq!(place_in(&work, (-1000, 100), (800, 600)), (-1000, 100));
    }

    #[test]
    fn centring_puts_the_frame_in_the_middle_of_the_main_window() {
        let main = rect(100, 100, 1100, 900);
        assert_eq!(centred_on(&main, (600, 400)), (300, 300));
    }
}
