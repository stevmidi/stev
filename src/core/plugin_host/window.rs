//! A minimal native window to host an **embedded** plugin editor, whatever the
//! format, and the window policy the formats share.
//!
//! Most plugins (u-he, JUCE-based, ...) only support embedded GUIs, not floating
//! ones, so the host has to provide a parent view. `PluginWindow` is the
//! smallest thing that works: a plain titled window whose content view is
//! handed to the plugin (CLAP `gui.set_parent`, VST3 `IPlugView::attached`),
//! or which takes a view the plugin made (an AU's, [`PluginWindow::embed`]).
//! It must be built and used on the main thread (`NSWindow` is
//! `MainThreadOnly`): [`PluginWindow::new`] returns `None` off it.
//! Plugin-initiated resizes (e.g. zooming the editor) are forwarded here via
//! `set_content_size` when the plugin asks for one — from inside CLAP's
//! `request_resize` or VST3's `IPlugFrame::resizeView` (`130` § the embedded
//! editor window).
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
//! as [`Pos2`], in screen coordinates, so the formats' editors
//! carry no AppKit type. Sizes cross it in points, which VST3 and CLAP share:
//! AppKit scales the view, so the editors convert nothing.

use core::ffi::c_void;
use std::cell::{Cell, RefCell};
use std::ffi::CStr;

use egui::{Pos2, pos2};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSEvent, NSFloatingWindowLevel, NSNormalWindowLevel, NSView,
    NSViewFrameDidChangeNotification, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize, NSString};

use crate::core::plugin_host::editor_keys;

/// The kind of native view a plugin's editor is parented into, by the name
/// the plugin APIs give it: VST3's platform type (`kPlatformTypeNSView`) is
/// literally this string.
pub(super) const NATIVE_VIEW: &CStr = c"NSView";

/// Editor content size for a plugin that does not report one — the same for
/// every format, so an unreporting plugin opens the same size whichever it is.
pub(super) const FALLBACK_SIZE: (f64, f64) = (900.0, 600.0);

/// Editor window title: `"<plugin> — Track N"`, one-based, for the plugin of
/// the track at position `track_idx`; the plugin's name alone without one.
pub(crate) fn editor_title(plugin_name: &str, track_idx: Option<usize>) -> String {
    match track_idx {
        Some(idx) => format!("{plugin_name} — Track {}", idx + 1),
        None => plugin_name.to_owned(),
    }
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
    /// the user must answer (the unsaved-changes prompt, Save As) or the
    /// settings modal, which the editor would otherwise cover.
    Behind,
}

/// The level for an editor window — `shown` (a hidden CLAP editor never
/// floats), and `yield_to_main` while the main window shows a dialog or
/// the settings modal.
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

/// Whether Stev is hidden (⌘H): its windows are all off screen then, though
/// none of them was closed.
fn app_hidden(mtm: MainThreadMarker) -> bool {
    NSApplication::sharedApplication(mtm).isHidden()
}

/// Whether Stev is the frontmost (active) application; `false` off the main
/// thread (never expected — the editor pump is main-thread only).
fn app_active() -> bool {
    MainThreadMarker::new().is_some_and(|mtm| NSApplication::sharedApplication(mtm).isActive())
}

define_class!(
    /// The editor window's delegate, there only to turn the title-bar close
    /// button (and ⌘W) into a request: it records the click and answers "not
    /// yet", and the editor's `pump` tears the plugin's GUI down while the
    /// window is still on screen, then drops it.
    ///
    /// Letting AppKit close the window outright took it off screen at once and
    /// left a slow plugin (Kontakt takes seconds) tearing down behind an
    /// invisible window, with Stev frozen and no sign why. This way the click
    /// behaves like `⌘P`: the window stays up, with the busy cursor, until the
    /// plugin is done.
    // SAFETY: `NSObject` has no subclassing requirements, and this class
    // implements no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "StevPluginWindowCloseInterceptor"]
    #[ivars = Cell<bool>]
    struct CloseInterceptor;

    unsafe impl NSObjectProtocol for CloseInterceptor {}

    unsafe impl NSWindowDelegate for CloseInterceptor {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            self.ivars().set(true);
            // The click arrived in the editor window, which eframe never
            // hears about, so nothing else would run the pump that acts on it.
            editor_keys::wake_ui();
            false
        }
    }
);

impl CloseInterceptor {
    /// A fresh delegate with no close requested.
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(false));
        // SAFETY: `init` is `NSObject`'s designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// The window and the embedded view a [`FrameObserver`] keeps together,
/// weakly: the window owns them both.
struct FrameIvars {
    /// The editor window.
    window: Weak<NSWindow>,
    /// The plugin's view in it.
    view: Weak<NSView>,
}

define_class!(
    /// Fits the window to an embedded view whenever the view changes its own
    /// size (an AU editor's zoom or resize handle), at once, inside the
    /// view's notification: while the plugin tracks the mouse, no UI frame
    /// runs to do it later.
    // SAFETY: `NSObject` has no subclassing requirements, and this class
    // implements no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = FrameIvars]
    #[name = "StevPluginViewFrameObserver"]
    struct FrameObserver;

    unsafe impl NSObjectProtocol for FrameObserver {}

    impl FrameObserver {
        /// `NSViewFrameDidChangeNotification` for the embedded view.
        #[unsafe(method(frameChanged:))]
        fn frame_changed(&self, _note: &NSNotification) {
            let ivars = self.ivars();
            if let (Some(window), Some(view)) = (ivars.window.load(), ivars.view.load()) {
                fit_to_view(&window, &view);
            }
        }
    }
);

impl FrameObserver {
    /// An observer fitting `window` to `view`.
    fn new(window: &NSWindow, view: &NSView) -> Retained<Self> {
        let this = Self::alloc(window.mtm()).set_ivars(FrameIvars {
            window: Weak::from(window),
            view: Weak::from(view),
        });
        // SAFETY: `init` is `NSObject`'s designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// `window`'s top-left corner, in screen coordinates as AppKit reads them.
fn top_left_of(window: &NSWindow) -> NSPoint {
    let frame = window.frame();
    NSPoint::new(frame.origin.x, frame.origin.y + frame.size.height)
}

/// Sizes `window`'s content to `size`, its top-left corner held (see
/// [`PluginWindow::set_content_size`]). A no-op when it is that size
/// already, as a plugin following the mouse often asks for.
///
/// The size compared is the window's, read from its frame, never the content
/// view's: a plugin may size the view it was parented into before it asks
/// (Omnisphere's VST3 zoom), and the window, still at the old size, then
/// clipped the zoomed editor.
fn resize_content(window: &NSWindow, size: NSSize) {
    if window.contentRectForFrameRect(window.frame()).size == size {
        return;
    }
    let top_left = top_left_of(window);
    window.setContentSize(size);
    window.setFrameTopLeftPoint(top_left);
}

/// Sizes `window`'s content to `view`, its top-left corner held, and puts
/// the view at the content's corner: the view the plugin sized is the size
/// of the window, never the other way round. A no-op when they already
/// match, which ends the notification the view's own move posts.
fn fit_to_view(window: &NSWindow, view: &NSView) {
    let frame = view.frame();
    resize_content(window, frame.size);
    if frame.origin != NSPoint::new(0.0, 0.0) {
        view.setFrameOrigin(NSPoint::new(0.0, 0.0));
    }
}

/// A view the plugin made, embedded in the window, and the observer of its
/// size.
struct Embedded {
    /// The plugin's view.
    view: Retained<NSView>,
    /// Registered for the view's frame changes until the view is taken out.
    observer: Retained<FrameObserver>,
}

define_class!(
    /// The editor window: a plain `NSWindow` that is also the end of the
    /// responder chain for the plugin's views, so a key the plugin didn't use
    /// goes to Stev instead of the system beep (`editor_keys`).
    // SAFETY: `NSWindow` has no subclassing requirements beyond those
    // `PluginWindow::new` meets (`setReleasedWhenClosed(false)`), and this
    // class implements no `Drop`.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "StevPluginEditorWindow"]
    pub(in crate::core::plugin_host) struct EditorWindow;

    impl EditorWindow {
        /// Hands on a key no view in the window consumed.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !editor_keys::forward_unused_key(event) {
                // SAFETY: `NSResponder`'s `keyDown:`, with the event we were
                // given.
                unsafe { msg_send![super(self), keyDown: event] }
            }
        }
    }
);

/// Owns a native window for the plugin's embedded editor view.
pub(in crate::core::plugin_host) struct PluginWindow {
    /// The native window the plugin view is parented into.
    window: Retained<NSWindow>,
    /// The window's delegate. `NSWindow` holds its delegate weakly, so this is
    /// what keeps it alive.
    close_interceptor: Retained<CloseInterceptor>,
    /// Last level applied by [`set_level`](Self::set_level), so the per-frame
    /// pump only calls into AppKit when it actually changes.
    level: Cell<EditorLevel>,
    /// The plugin's own view, when it made one rather than drawing into
    /// ours ([`embed`](Self::embed)).
    embedded: RefCell<Option<Embedded>>,
}

impl PluginWindow {
    /// Creates a hidden, titled window with a `width × height` content area.
    /// Call [`show`](Self::show) after `gui.set_parent` + `gui.show`.
    ///
    /// `top_left` reopens the window where the user last left it (from
    /// [`frame_top_left`](Self::frame_top_left) before the previous teardown);
    /// `None` — the first open of a plugin — centers it.
    pub(in crate::core::plugin_host) fn new(
        title: &str,
        width: f64,
        height: f64,
        top_left: Option<Pos2>,
    ) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;

        let content_rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable;

        // SAFETY: standard NSWindow designated initializer, valid args, on the
        // main thread (proven by `mtm`).
        let window: Retained<EditorWindow> = unsafe {
            msg_send![
                super(EditorWindow::alloc(mtm).set_ivars(())),
                initWithContentRect: content_rect,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        };
        let window = Retained::into_super(window);

        window.setTitle(&NSString::from_str(title));
        match top_left {
            Some(origin) => {
                window.setFrameTopLeftPoint(NSPoint::new(f64::from(origin.x), f64::from(origin.y)))
            }
            None => window.center(),
        }
        // The plugin owns the view lifecycle via `gui.destroy`; keep the Rust
        // `Retained` as the sole owner of the window itself.
        unsafe { window.setReleasedWhenClosed(false) };
        let close_interceptor = CloseInterceptor::new(mtm);
        window.setDelegate(Some(ProtocolObject::from_ref(&*close_interceptor)));

        Some(Self {
            window,
            close_interceptor,
            level: Cell::new(EditorLevel::Normal),
            embedded: RefCell::new(None),
        })
    }

    /// Puts `view`, which the plugin made, in the window's content view and
    /// sizes the window to it. From then on the window follows the view's
    /// own size changes at once ([`FrameObserver`]); the view is never sized
    /// by the window.
    pub(in crate::core::plugin_host) fn embed(&self, view: Retained<NSView>) {
        let Some(content) = self.window.contentView() else {
            return;
        };
        // The window never resizes the plugin's view: with the content
        // view's autoresizing, fitting the window to a view that grew would
        // grow the view again, and so on without end (NI's editors).
        content.setAutoresizesSubviews(false);
        content.addSubview(&view);
        fit_to_view(&self.window, &view);
        view.setPostsFrameChangedNotifications(true);
        let observer = FrameObserver::new(&self.window, &view);
        // SAFETY: the observer answers `frameChanged:`, taking the
        // notification; it is removed before it or the view goes (`unembed`).
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &observer,
                sel!(frameChanged:),
                Some(NSViewFrameDidChangeNotification),
                Some(&view),
            );
        }
        *self.embedded.borrow_mut() = Some(Embedded { view, observer });
    }

    /// Takes the embedded view out of the window and stops watching it. The
    /// editor calls it before the plugin lets go of the view; dropping the
    /// window does it too.
    pub(in crate::core::plugin_host) fn unembed(&self) {
        if let Some(Embedded { view, observer }) = self.embedded.borrow_mut().take() {
            // SAFETY: the observer registered in `embed`.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(&observer) };
            view.removeFromSuperview();
        }
    }

    /// The window's top-left corner in screen coordinates, stashed by the
    /// editor before a teardown so the next open lands in the same spot.
    /// Top-left rather than the frame's (bottom-left) origin because the plugin
    /// may come back at a different size, and it is the title bar the user
    /// positioned.
    pub(in crate::core::plugin_host) fn frame_top_left(&self) -> Pos2 {
        let top_left = top_left_of(&self.window);
        pos2(top_left.x as f32, top_left.y as f32)
    }

    /// Raw `NSView*` of the window's content view, to parent the plugin's view
    /// into (CLAP `gui.set_parent`, VST3 `IPlugView::attached`). The window keeps
    /// the view alive; the pointer is valid until this `PluginWindow` drops.
    pub(in crate::core::plugin_host) fn content_view_ptr(&self) -> Option<*mut c_void> {
        let view = self.window.contentView()?;
        Some(Retained::as_ptr(&view) as *mut c_void)
    }

    /// Resizes the content area to match the plugin's requested size. Called
    /// once right after parenting (the plugin's initial size) and again
    /// whenever the plugin later asks for a resize (e.g. on zoom).
    ///
    /// The window's top-left corner is held fixed across the resize, so a
    /// zooming editor grows downward from where the user put it instead of
    /// walking up the screen — and so restoring a remembered position before
    /// the plugin's post-parent size arrives stays exact.
    pub(in crate::core::plugin_host) fn set_content_size(&self, width: f64, height: f64) {
        resize_content(&self.window, NSSize::new(width, height));
    }

    /// Renames the window.
    pub(in crate::core::plugin_host) fn set_title(&self, title: &str) {
        self.window.setTitle(&NSString::from_str(title));
    }

    /// Puts the window at `level` (see [`EditorLevel`]). Cheap to call every
    /// frame — only touches AppKit when the level changes. [`Behind`] lowers
    /// the window and sends it to the back too: lowering alone leaves it on
    /// top of the normal-level windows, the main window included (and floating
    /// again brings it back above them).
    ///
    /// [`Behind`]: EditorLevel::Behind
    pub(in crate::core::plugin_host) fn set_level(&self, level: EditorLevel) {
        if self.level.replace(level) == level {
            return;
        }
        self.window.setLevel(match level {
            EditorLevel::Float => NSFloatingWindowLevel,
            EditorLevel::Normal | EditorLevel::Behind => NSNormalWindowLevel,
        });
        // `orderBack` would also order in a hidden window, so only a shown one.
        if level == EditorLevel::Behind && self.window.isVisible() {
            self.window.orderBack(None);
        }
    }

    /// Brings the window to the front **without taking keyboard focus** — the
    /// main app window keeps key focus. The user clicks the plugin window
    /// when they want to interact with it.
    pub(in crate::core::plugin_host) fn show(&self) {
        self.window.orderFront(None);
    }

    /// Whether the window is currently on screen. The title-bar close button
    /// doesn't take it off — see [`take_closed`](Self::take_closed).
    pub(in crate::core::plugin_host) fn is_visible(&self) -> bool {
        self.window.isVisible()
    }

    /// Whether the user has closed the editor since the last call, so its GUI
    /// should be torn down: the title-bar close button was clicked — the
    /// window is then still on screen, and the caller tears the plugin's GUI
    /// down before dropping this, which closes it (see [`CloseInterceptor`])
    /// — or the window left the screen by some other route. Hiding Stev (⌘H)
    /// takes every window off screen too, so while the app is hidden only the
    /// close button counts: `logic` keeps running then, and would otherwise
    /// destroy every open editor behind the user's back.
    pub(in crate::core::plugin_host) fn take_closed(&self) -> bool {
        self.close_interceptor.ivars().replace(false)
            || (!self.is_visible() && !app_hidden(self.window.mtm()))
    }
}

/// Asks the plugin editor window that has the keyboard to close, as its
/// close button does (the editor's `pump` then tears it down), and returns
/// whether there was one. `false` when another window is key — the main
/// window, or a floating CLAP GUI's own — and off the main thread.
pub(crate) fn close_key_editor_window() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(window) = NSApplication::sharedApplication(mtm).keyWindow() else {
        return false;
    };
    if !window.isKindOfClass(EditorWindow::class()) {
        return false;
    }
    window.performClose(None);
    true
}

impl Drop for PluginWindow {
    fn drop(&mut self) {
        self.unembed();
        self.window.setDelegate(None);
        self.window.close();
    }
}

#[cfg(test)]
mod tests {
    use super::editor_title;

    #[test]
    fn an_editor_is_titled_by_its_tracks_place() {
        assert_eq!(editor_title("Vital", Some(2)), "Vital — Track 3");
        assert_eq!(editor_title("Vital", None), "Vital");
    }
}
