//! macOS AppKit glue for the main window: its native content view
//! ([`content_view`], also what the file-drag pointer reads), the app menu
//! ([`wire_app_menu`]), and every way of quitting (⌘Q, Quit from the Dock,
//! logging out) made to close the main window instead of terminating the
//! app, so quitting goes through the unsaved-changes check.
//!
//! winit's default app menu wires Quit to `-[NSApplication terminate:]`,
//! which exits without the window ever seeing a close request — eframe gets
//! no chance to hold it. Pointed at the main window's `performClose:`
//! instead, ⌘Q arrives as the same close request the window's close button
//! sends, which `Display::sync_window_close` holds for the check and lets
//! through once approved; closing the main window quits. Quitting from the
//! Dock, or by logging out, calls `terminate:` itself, which asks the app
//! delegate's `applicationShouldTerminate:` first. winit's delegate has none,
//! so one is added to its class at runtime: it cancels the terminate and
//! closes the main window the same way. See `060-persistence.md` § Unsaved
//! changes.
//!
//! The app menu's About item would open AppKit's stock About panel, which
//! knows nothing of the About tab; it is pointed at the tab instead, and
//! Check for Updates… and Settings… are added under it. Each targets a method
//! added to the delegate's class the same way, which stores an
//! [`AppMenuRequest`] for `Display` to take on the next frame and wakes it —
//! both on the main thread, so a thread-local cell carries it.
//! See `archive/330-macos-app.md` § The About tab.
//!
//! A File menu follows the app menu, with New, Save and Save As… on the fixed
//! project chords (`PROJECT_CHORDS`). Its items are matched by AppKit from
//! whichever window is key, a plugin editor's too, and each hands its chord
//! to `Display` as the key itself ([`AppMenuRequest::Key`]), so it travels
//! the input chain as a key typed in the main window. A Window menu comes
//! last, with Plugin Editor on the fixed `⌘P` (`PLUGIN_EDITOR`): from a
//! plugin editor it closes that editor, here and now, as its close button
//! does; from any other window it hands `⌘P` on the same way, which shows or
//! hides the selected track's editor. Being a menu shortcut, it reaches Stev
//! from a plugin that keeps every typed key (Vital's CLAP). See
//! `650-menu-bar.md`.
//!
//! A `.stev` double-clicked in Finder, or dropped on the Dock icon, arrives
//! as the open-documents Apple Event, which winit doesn't pass on.
//! [`install_open_documents_handler`] catches it, at launch too, and keeps
//! the path for `Display` ([`take_open_document`]). See `archive/330-macos-app.md`
//! § Opening projects from Finder.
//!
//! Also [`MainGlContext`]: eframe's OpenGL context, kept so it can be made
//! current again after plugin code has made its own current.

use std::cell::{Cell, RefCell};
use std::ffi::CStr;
use std::path::PathBuf;

use eframe::CreationContext;
use egui::{Context, Key};
use log::warn;
use objc2::ffi::{class_addMethod, object_getClass};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Imp, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
// Deprecated by Apple in favour of Metal, but it is what eframe's glow
// renderer draws with.
#[allow(deprecated)]
use objc2_app_kit::NSOpenGLContext;
use objc2_app_kit::{
    NSApplication, NSApplicationTerminateReply, NSApplicationWillFinishLaunchingNotification,
    NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSView, NSWindow,
};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSString,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::core::keymap::{Chord, NEW_PROJECT, PLUGIN_EDITOR, SAVE, SAVE_AS};
use crate::core::plugin_host::close_key_editor_window;
use crate::core::project::is_project_file;

/// eframe's content view of the new window, retained, or `None` without an
/// AppKit one.
pub(crate) fn content_view(cc: &CreationContext<'_>) -> Option<Retained<NSView>> {
    let RawWindowHandle::AppKit(handle) = cc.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: a live AppKit view; retaining it keeps it valid for as long as
    // the caller holds it.
    unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
}

thread_local! {
    /// (main thread) The main window, which a cancelled `terminate:` closes
    /// instead ([`should_terminate`]).
    static MAIN_WINDOW: RefCell<Weak<NSWindow>> = RefCell::default();
    /// (main thread) egui's context, woken when a menu item stores a request.
    static REPAINT_CTX: RefCell<Option<Context>> = RefCell::default();
    /// (main thread) The last request a menu item stored. A later one
    /// replaces it: the frame between them acts on the latest.
    static APP_MENU_REQUEST: Cell<Option<AppMenuRequest>> = const { Cell::new(None) };
    /// (main thread) The `.stev` Finder last asked to open, until `Display`
    /// takes it. A later one replaces it.
    static OPEN_DOCUMENT: RefCell<Option<PathBuf>> = RefCell::default();
}

/// What an app-menu item asked for, taken by `Display` each frame
/// ([`take_app_menu_request`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppMenuRequest {
    /// A menu item's key equivalent, which the menu matches before egui (or
    /// a plugin editor) sees the key: handed on as the key itself. Settings…'s
    /// `⌘,` when pressed, and the File menu's items however chosen.
    Key(Chord),
    /// About Stev: Settings on the About tab.
    About,
    /// Check for Updates…: the About tab, and a check started.
    CheckForUpdates,
    /// Settings… clicked: Settings on the tab last used.
    Settings,
}

/// The request an app-menu item stored since the last call, if any.
pub(crate) fn take_app_menu_request() -> Option<AppMenuRequest> {
    APP_MENU_REQUEST.take()
}

/// Stores `request` for the next frame and wakes it.
fn send_app_menu_request(request: AppMenuRequest) {
    APP_MENU_REQUEST.set(Some(request));
    wake_frame();
}

/// Wakes the next frame, once [`wire_app_menu`] has stored egui's context.
/// Before that, the first frame is still to come.
fn wake_frame() {
    REPAINT_CTX.with(|ctx| {
        if let Some(ctx) = &*ctx.borrow() {
            ctx.request_repaint();
        }
    });
}

/// The `.stev` Finder asked to open since the last call, if any. `Display`
/// calls it only when it can act on it, so a path that arrives while a
/// dialog is up waits here.
pub(crate) fn take_open_document() -> Option<PathBuf> {
    OPEN_DOCUMENT.take()
}

/// `kCoreEventClass`.
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
/// `kAEOpenDocuments`.
const OPEN_DOCUMENTS_EVENT: u32 = u32::from_be_bytes(*b"odoc");
/// `keyDirectObject`: the open-documents event's list of files.
const DIRECT_OBJECT_KEYWORD: u32 = u32::from_be_bytes(*b"----");

define_class!(
    /// Receives the open-documents Apple Event. Installed as its handler
    /// once AppKit is about to finish launching
    /// ([`install_open_documents_handler`]).
    // SAFETY: `NSObject` has no subclassing requirements, and this class
    // implements no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "StevOpenDocuments"]
    struct OpenDocuments;

    impl OpenDocuments {
        /// `NSApplicationWillFinishLaunchingNotification`: makes this the
        /// open-documents handler. AppKit installs its own while it
        /// launches, which would replace one installed earlier, and
        /// dispatches a launch-time open after this notification.
        #[unsafe(method(applicationWillFinishLaunching:))]
        fn will_finish_launching(&self, _notification: &NSNotification) {
            let manager = NSAppleEventManager::sharedAppleEventManager();
            // SAFETY: `self` answers the selector with an Apple Event
            // handler's signature (the event, then the reply) and lives for
            // the rest of the run (never released). The event
            // class and ID are `FourCharCode`s, `u32`s.
            unsafe {
                let _: () = msg_send![
                    &manager,
                    setEventHandler: self,
                    andSelector: sel!(handleOpenDocuments:withReplyEvent:),
                    forEventClass: CORE_EVENT_CLASS,
                    andEventID: OPEN_DOCUMENTS_EVENT
                ];
            }
        }

        /// The open-documents event: keeps its first `.stev` for `Display`
        /// and wakes it. Others in the same event are ignored.
        #[unsafe(method(handleOpenDocuments:withReplyEvent:))]
        fn handle_open_documents(
            &self,
            event: &NSAppleEventDescriptor,
            _reply: &NSAppleEventDescriptor,
        ) {
            if let Some(path) = first_project_file(event) {
                OPEN_DOCUMENT.set(Some(path));
                wake_frame();
            }
        }
    }
);

/// The first `.stev` among the open-documents event's files: its direct
/// object, a list of file references (counted from 1), or a lone one.
fn first_project_file(event: &NSAppleEventDescriptor) -> Option<PathBuf> {
    // SAFETY: `paramDescriptorForKeyword:` takes an `AEKeyword` (a `u32`)
    // and returns a descriptor or nil.
    let files: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT_KEYWORD] };
    let files = files?;
    let count = files.numberOfItems();
    let items: Vec<_> = if count == 0 {
        vec![files]
    } else {
        (1..=count)
            .filter_map(|i| files.descriptorAtIndex(i))
            .collect()
    };
    items
        .iter()
        .filter_map(|item| item.fileURLValue()?.to_file_path())
        .find(|path| is_project_file(path))
}

/// Has Finder's opens reach the app ([`OpenDocuments`]): observes AppKit's
/// will-finish-launching notification, which then installs the handler.
/// Call from `main()`, before eframe runs: a double-click that launches Stev
/// delivers its event during the launch, before the window or the app menu
/// exist.
pub(crate) fn install_open_documents_handler() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let this = OpenDocuments::alloc(mtm).set_ivars(());
    // SAFETY: `init` is `NSObject`'s designated initializer.
    let handler: Retained<OpenDocuments> = unsafe { msg_send![super(this), init] };
    let observer: &AnyObject = handler.as_ref();
    // SAFETY: `handler` answers the selector, taking the notification. The
    // centre holds it unretained, and it is never released (below).
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            observer,
            sel!(applicationWillFinishLaunching:),
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
        );
    }
    // Kept for the whole run: neither the notification centre nor the Apple
    // Event manager retains it.
    std::mem::forget(handler);
}

/// Wires the app menu: routes every quit through the new window's
/// `performClose:` — the menu's Quit item (the one sending `terminate:`) is
/// pointed at it, and the app delegate gets an `applicationShouldTerminate:`
/// that cancels a `terminate:` from elsewhere (the Dock, a logout) and closes
/// the window instead — and points About at the About tab, adding Check for
/// Updates… and Settings… under it, then adds the File and Window menus.
/// Call once,
/// from eframe's app-creation
/// closure: winit has built its menu and set its delegate by then. Skips any
/// part that is missing.
pub(crate) fn wire_app_menu(cc: &CreationContext<'_>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(window) = content_view(cc).and_then(|view| view.window()) else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    MAIN_WINDOW.with(|main| *main.borrow_mut() = Weak::from_retained(&window));
    REPAINT_CTX.with(|ctx| *ctx.borrow_mut() = Some(cc.egui_ctx.clone()));
    hold_terminate(&app);
    let Some(menu) = app.mainMenu() else {
        return;
    };
    let items = menu.itemArray();
    let quit_items = items
        .iter()
        .filter_map(|item| item.submenu())
        .flat_map(|submenu| submenu.itemArray().to_vec())
        .filter(|item| item.action() == Some(sel!(terminate:)));
    for item in quit_items {
        // SAFETY: `performClose:` is an `NSWindow` action taking the sender,
        // as a menu item sends it. The target is held weakly; the main window
        // lives as long as the app.
        unsafe {
            item.setTarget(Some(&window));
            item.setAction(Some(sel!(performClose:)));
        }
    }
    let Some(delegate) = app.delegate() else {
        warn!("app menu: no app delegate, so no About items, File or Window menu");
        return;
    };
    let delegate: &AnyObject = delegate.as_ref();
    if let Some(app_menu) = items.firstObject().and_then(|item| item.submenu()) {
        add_about_items(delegate, &app_menu, mtm);
    }
    add_file_menu(delegate, &menu, mtm);
    add_window_menu(delegate, &menu, mtm);
}

/// A new menu item sending `action` to `delegate`, which must answer it
/// ([`add_action_method`]), with the key equivalent `key` (`""` for none;
/// ⌘ is its modifier unless another is set).
fn new_item(
    delegate: &AnyObject,
    title: &str,
    action: Sel,
    key: &str,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    // SAFETY: a fresh item with an action the delegate answers; the target
    // is held weakly, and winit's event loop keeps the delegate for as long
    // as the app runs.
    unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        );
        item.setTarget(Some(delegate));
        item
    }
}

/// Points the app menu's About item at the About tab, and adds Check for
/// Updates… under it, then a separator and Settings… (`⌘,`). Each item
/// targets the app delegate, whose class gains the method it sends
/// ([`add_action_method`]). Nothing changes if there is no About item.
fn add_about_items(delegate: &AnyObject, app_menu: &NSMenu, mtm: MainThreadMarker) {
    let Some(about) = app_menu
        .itemArray()
        .iter()
        .find(|item| item.action() == Some(sel!(orderFrontStandardAboutPanel:)))
    else {
        return;
    };
    add_action_method(delegate, sel!(stevShowAbout:), show_about);
    add_action_method(delegate, sel!(stevCheckForUpdates:), check_for_updates);
    add_action_method(delegate, sel!(stevShowSettings:), show_settings);
    // SAFETY: as for `new_item`'s items.
    unsafe {
        about.setTarget(Some(delegate));
        about.setAction(Some(sel!(stevShowAbout:)));
    }
    let at = app_menu.indexOfItem(&about);
    let item = |title, action, key| new_item(delegate, title, action, key, mtm);
    app_menu.insertItem_atIndex(
        &item("Check for Updates…", sel!(stevCheckForUpdates:), ""),
        at + 1,
    );
    app_menu.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), at + 2);
    app_menu.insertItem_atIndex(&item("Settings…", sel!(stevShowSettings:), ","), at + 3);
}

/// The File menu's items, in order: a title and the chord it hands on, or
/// `None` for a separator. An item's tag is its index here, which
/// [`file_item_chosen`] reads back.
const FILE_ITEMS: [Option<(&str, Chord)>; 4] = [
    Some(("New", NEW_PROJECT)),
    None,
    Some(("Save", SAVE)),
    Some(("Save As…", SAVE_AS)),
];

/// `chord` as a menu item's key equivalent: the key's character, lowercase
/// (an uppercase one would add ⇧ of its own), and the modifier mask.
fn key_equivalent(chord: Chord) -> (String, NSEventModifierFlags) {
    let mut mask = NSEventModifierFlags::empty();
    for (held, flag) in [
        (chord.command, NSEventModifierFlags::Command),
        (chord.shift, NSEventModifierFlags::Shift),
        (chord.alt, NSEventModifierFlags::Option),
        (chord.ctrl, NSEventModifierFlags::Control),
    ] {
        if held {
            mask |= flag;
        }
    }
    (chord.key.name().to_lowercase(), mask)
}

/// Adds the File menu after the app menu ([`FILE_ITEMS`]): New (`⌘N`), a
/// separator, Save (`⌘S`) and Save As… (`⇧⌘S`), the fixed project chords,
/// each item's key equivalent its chord. Never greyed out: each hands its
/// chord on as a key ([`AppMenuRequest::Key`]), and the input chain decides
/// whether it acts, as it does for the key typed.
fn add_file_menu(delegate: &AnyObject, menu_bar: &NSMenu, mtm: MainThreadMarker) {
    add_action_method(delegate, sel!(stevFileItem:), file_item_chosen);
    let file_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("File"));
    for (tag, entry) in (0..).zip(FILE_ITEMS) {
        let Some((title, chord)) = entry else {
            file_menu.addItem(&NSMenuItem::separatorItem(mtm));
            continue;
        };
        let (key, mask) = key_equivalent(chord);
        let item = new_item(delegate, title, sel!(stevFileItem:), &key, mtm);
        item.setKeyEquivalentModifierMask(mask);
        item.setTag(tag);
        file_menu.addItem(&item);
    }
    add_submenu(menu_bar, &file_menu, 1.min(menu_bar.numberOfItems()), mtm);
}

/// Adds the Window menu at the end of the menu bar, with its one item,
/// Plugin Editor, on [`PLUGIN_EDITOR`] (`⌘P`). Never greyed out, like the
/// File items.
fn add_window_menu(delegate: &AnyObject, menu_bar: &NSMenu, mtm: MainThreadMarker) {
    add_action_method(delegate, sel!(stevPluginEditor:), plugin_editor_chosen);
    let window_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Window"));
    let (key, mask) = key_equivalent(PLUGIN_EDITOR);
    let item = new_item(
        delegate,
        "Plugin Editor",
        sel!(stevPluginEditor:),
        &key,
        mtm,
    );
    item.setKeyEquivalentModifierMask(mask);
    window_menu.addItem(&item);
    add_submenu(menu_bar, &window_menu, menu_bar.numberOfItems(), mtm);
}

/// Puts `submenu` in the menu bar at `index`, under its own title.
fn add_submenu(menu_bar: &NSMenu, submenu: &NSMenu, index: isize, mtm: MainThreadMarker) {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&submenu.title());
    item.setSubmenu(Some(submenu));
    menu_bar.insertItem_atIndex(&item, index);
}

/// An action method: `void (id self, SEL _cmd, id sender)`.
type ActionImp = extern "C-unwind" fn(&AnyObject, Sel, Option<&AnyObject>);

/// Adds `imp` to `delegate`'s class (winit's) as the method `sel`, with the
/// Objective-C type encoding `types`; returns whether it was added
/// (`class_addMethod` adds nothing if the class already has the selector).
///
/// # Safety
///
/// `imp` must be a function erased to `Imp` (how the runtime stores every
/// method) whose C signature is the one `types` describes.
unsafe fn add_delegate_method(delegate: &AnyObject, sel: Sel, imp: Imp, types: &CStr) -> bool {
    // SAFETY: the class of a live object; the caller vouches for `imp`.
    unsafe {
        let class = object_getClass(delegate).cast_mut();
        class_addMethod(class, sel, imp, types.as_ptr()).as_bool()
    }
}

/// Adds the menu action `imp` to `delegate`'s class as `sel`
/// ([`add_delegate_method`]).
fn add_action_method(delegate: &AnyObject, sel: Sel, imp: ActionImp) {
    // SAFETY: an `ActionImp` has the C signature `v@:@` describes, the one a
    // menu item sends its action with.
    unsafe {
        add_delegate_method(
            delegate,
            sel,
            std::mem::transmute::<ActionImp, Imp>(imp),
            c"v@:@",
        );
    }
}

/// About Stev's action ([`add_about_items`]).
extern "C-unwind" fn show_about(_this: &AnyObject, _cmd: Sel, _sender: Option<&AnyObject>) {
    send_app_menu_request(AppMenuRequest::About);
}

/// Check for Updates…'s action ([`add_about_items`]).
extern "C-unwind" fn check_for_updates(_this: &AnyObject, _cmd: Sel, _sender: Option<&AnyObject>) {
    send_app_menu_request(AppMenuRequest::CheckForUpdates);
}

/// Settings…'s action ([`add_about_items`]): its `⌘,` when the event that
/// sent it is a key press, a click otherwise.
extern "C-unwind" fn show_settings(_this: &AnyObject, _cmd: Sel, _sender: Option<&AnyObject>) {
    match chosen_by_key() {
        Some(Press::First) => send_app_menu_request(AppMenuRequest::Key(Chord::cmd(Key::Comma))),
        Some(Press::Repeat) => {}
        None => send_app_menu_request(AppMenuRequest::Settings),
    }
}

/// A key press that chose a menu item: the first, or an OS repeat of it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Press {
    /// The key went down.
    First,
    /// The key is held: AppKit matches a key equivalent again on every
    /// repeat, which a menu action drops, as the input poller drops a held
    /// key's repeats in the main window.
    Repeat,
}

/// How the menu item acting now was chosen: by a key press, or `None` for a
/// click (AppKit's current event is then not a key-down).
fn chosen_by_key() -> Option<Press> {
    let event = NSApplication::sharedApplication(MainThreadMarker::new()?).currentEvent()?;
    (event.r#type() == NSEventType::KeyDown).then(|| {
        if event.isARepeat() {
            Press::Repeat
        } else {
            Press::First
        }
    })
}

/// Every File item's action ([`add_file_menu`]): hands on the chord of the
/// item that sent it, found by its tag. A held key's repeats are dropped.
extern "C-unwind" fn file_item_chosen(_this: &AnyObject, _cmd: Sel, sender: Option<&AnyObject>) {
    if chosen_by_key() == Some(Press::Repeat) {
        return;
    }
    let chord = sender
        .and_then(|sender| sender.downcast_ref::<NSMenuItem>())
        .and_then(|item| usize::try_from(item.tag()).ok())
        .and_then(|tag| FILE_ITEMS.get(tag).copied().flatten())
        .map(|(_, chord)| chord);
    if let Some(chord) = chord {
        send_app_menu_request(AppMenuRequest::Key(chord));
    }
}

/// Plugin Editor's action ([`add_window_menu`]): closes the plugin editor
/// that has the keyboard, or, from any other window, hands on `⌘P`, which
/// shows or hides the selected track's editor. A held key's repeats are
/// dropped.
extern "C-unwind" fn plugin_editor_chosen(
    _this: &AnyObject,
    _cmd: Sel,
    _sender: Option<&AnyObject>,
) {
    if chosen_by_key() == Some(Press::Repeat) || close_key_editor_window() {
        return;
    }
    send_app_menu_request(AppMenuRequest::Key(PLUGIN_EDITOR));
}

/// Adds [`should_terminate`] to the app delegate's class (winit's, which has
/// no `applicationShouldTerminate:` of its own), then sets the delegate again
/// so AppKit sees the new method even if it cached what the delegate answers.
fn hold_terminate(app: &NSApplication) {
    let Some(delegate) = app.delegate() else {
        return;
    };
    /// `NSApplicationTerminateReply (id self, SEL _cmd, NSApplication *sender)`.
    type TerminateImp =
        extern "C-unwind" fn(&AnyObject, Sel, Option<&AnyObject>) -> NSApplicationTerminateReply;
    // SAFETY: `should_terminate` has the C signature `Q@:@` describes, the
    // one AppKit calls `applicationShouldTerminate:` with.
    let added = unsafe {
        add_delegate_method(
            delegate.as_ref(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<TerminateImp, Imp>(should_terminate),
            c"Q@:@",
        )
    };
    if added {
        // The delegate is strongly held by winit's event loop (AppKit's
        // reference is weak) and by `delegate` here, so it survives the swap.
        app.setDelegate(None);
        app.setDelegate(Some(&delegate));
    }
}

/// `-applicationShouldTerminate:` for the app delegate ([`hold_terminate`]):
/// a `terminate:` from the Dock or a logout is cancelled and becomes a close
/// of the main window, which the unsaved-changes check holds, so the app ends
/// the way ⌘Q ends it. Lets the terminate through if the window is gone.
extern "C-unwind" fn should_terminate(
    _this: &AnyObject,
    _cmd: Sel,
    _sender: Option<&AnyObject>,
) -> NSApplicationTerminateReply {
    match MAIN_WINDOW.with(|main| main.borrow().load()) {
        Some(window) => {
            window.performClose(None);
            NSApplicationTerminateReply::TerminateCancel
        }
        None => NSApplicationTerminateReply::TerminateNow,
    }
}

/// eframe's own `NSOpenGLContext`, made current again at the end of every
/// frame: plugin code (Qt-based editors such as Kontakt's) leaves its own
/// context current, and eframe never notices. See `130-plugin-host.md`
/// § Main-thread GL context.
pub(crate) struct MainGlContext {
    /// The context, retained.
    #[allow(deprecated)]
    context: Retained<NSOpenGLContext>,
}

#[allow(deprecated)]
impl MainGlContext {
    /// The context current right now, which inside eframe's app-creation
    /// closure is eframe's own. `None` if none is current.
    pub(crate) fn capture_current() -> Option<Self> {
        NSOpenGLContext::currentContext().map(|context| Self { context })
    }

    /// Makes the context current again if something else is. One query when
    /// nothing changed.
    pub(crate) fn restore(&self) {
        let current = NSOpenGLContext::currentContext();
        if current.is_none_or(|c| Retained::as_ptr(&c) != Retained::as_ptr(&self.context)) {
            self.context.makeCurrentContext();
        }
    }
}

#[cfg(test)]
mod tests {
    use objc2_app_kit::NSEventModifierFlags;

    use super::{FILE_ITEMS, key_equivalent};
    use crate::core::keymap::PLUGIN_EDITOR;

    /// The File items' key equivalents are their chords: a lowercase key, so
    /// ⇧ comes only from the mask.
    #[test]
    fn file_items_key_equivalents_are_their_chords() {
        let equivalents: Vec<_> = FILE_ITEMS
            .iter()
            .flatten()
            .map(|&(_, chord)| key_equivalent(chord))
            .collect();
        let cmd = NSEventModifierFlags::Command;
        assert_eq!(
            equivalents,
            [
                ("n".to_owned(), cmd),
                ("s".to_owned(), cmd),
                ("s".to_owned(), cmd | NSEventModifierFlags::Shift),
            ]
        );
        assert_eq!(key_equivalent(PLUGIN_EDITOR), ("p".to_owned(), cmd));
    }
}
