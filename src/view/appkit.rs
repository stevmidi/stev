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
//! project chords (`PROJECT_CHORDS`), and the project commands New Project
//! Folder, Save as Template…, Export Clip as MIDI and Export Audio; then a
//! View menu with the browser and the clip panel's size. Its items are
//! matched by AppKit from whichever window is key, a plugin editor's too,
//! and each hands its chord to `Display` as the key itself
//! ([`AppMenuRequest::Key`]), so it travels the input chain as a key typed
//! in the main window. A command's key equivalent follows the keymap
//! ([`sync_menu_shortcuts`], every frame); a plain key is never one, and a
//! command clicked with none runs as itself ([`AppMenuRequest::Action`]). A
//! Window menu follows, with Plugin Editor on the fixed `⌘P`
//! (`PLUGIN_EDITOR`), which closes the plugin editor in front or hands `⌘P`
//! on the same way, and a Help menu last, with Keyboard Shortcuts and the
//! system's search field. See `650-menu-bar.md` and `700-menu-expansion.md`.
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

use crate::core::keymap::{Action, Chord, Keymap, NEW_PROJECT, PLUGIN_EDITOR, SAVE, SAVE_AS};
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
    /// (main thread) The File and View menus' command items, in the order
    /// built; an item's tag is its index here ([`command_item_chosen`]).
    static COMMAND_ITEMS: RefCell<Vec<CommandItem>> = RefCell::default();
}

/// What an app-menu item asked for, taken by `Display` each frame
/// ([`take_app_menu_request`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppMenuRequest {
    /// A menu item's key equivalent, which the menu matches before egui (or
    /// a plugin editor) sees the key: handed on as the key itself. Settings…'s
    /// `⌘,` when pressed, and the File and View items however chosen while
    /// they show a chord.
    Key(Chord),
    /// About Stev: Settings on the About tab.
    About,
    /// Check for Updates…: the About tab, and a check started.
    CheckForUpdates,
    /// Settings… clicked: Settings on the tab last used.
    Settings,
    /// Help → Keyboard Shortcuts: Settings on the Keyboard tab.
    KeyboardShortcuts,
    /// A command item clicked with no chord to hand on: the command run as
    /// itself, unless something has the keyboard.
    Action(Action),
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
/// Updates… and Settings… under it, then adds the File, View, Window and
/// Help menus.
/// Call once, from eframe's app-creation closure: winit has built its menu
/// and set its delegate by then. Skips any part that is missing.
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
        warn!("app menu: no app delegate, so no About items, File, View, Window or Help menu");
        return;
    };
    let delegate: &AnyObject = delegate.as_ref();
    if let Some(app_menu) = items.firstObject().and_then(|item| item.submenu()) {
        add_about_items(delegate, &app_menu, mtm);
    }
    add_file_and_view_menus(delegate, &menu, mtm);
    add_window_menu(delegate, &menu, mtm);
    add_help_menu(&app, delegate, &menu, mtm);
    // One window: no Show Tab Bar in the View menu.
    NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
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

/// A [`new_item`] whose key equivalent is `chord` ([`key_equivalent`]),
/// or none when the chord can't be one.
fn chord_item(
    delegate: &AnyObject,
    title: &str,
    action: Sel,
    chord: Chord,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    let item = new_item(delegate, title, action, "", mtm);
    set_shortcut(&item, Some(chord));
    item
}

/// Gives `item` the key equivalent `chord` ([`key_equivalent`]), or takes
/// its key equivalent away for `None` or a chord that can't be one.
fn set_shortcut(item: &NSMenuItem, chord: Option<Chord>) {
    let (key, mask) = chord
        .and_then(key_equivalent)
        .unwrap_or((String::new(), NSEventModifierFlags::empty()));
    item.setKeyEquivalent(&NSString::from_str(&key));
    item.setKeyEquivalentModifierMask(mask);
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

/// One item of the File or View menu.
#[derive(Debug, Clone, Copy)]
enum MenuEntry {
    /// A fixed chord (`PROJECT_CHORDS`): its title and the chord it hands
    /// on, also its key equivalent.
    Fixed(&'static str, Chord),
    /// A rebindable command: its title and action. Its key equivalent
    /// follows the keymap ([`sync_menu_shortcuts`]).
    Command(&'static str, Action),
    /// A separator line.
    Separator,
}

/// The File menu's items, in order. A fixed item's tag is its index here,
/// which [`fixed_item_chosen`] reads back. See `700-menu-expansion.md`.
const FILE_ITEMS: [MenuEntry; 9] = [
    MenuEntry::Fixed("New", NEW_PROJECT),
    MenuEntry::Command("New Project Folder", Action::NewProjectFolder),
    MenuEntry::Separator,
    MenuEntry::Fixed("Save", SAVE),
    MenuEntry::Fixed("Save As…", SAVE_AS),
    MenuEntry::Command("Save as Template…", Action::SaveAsTemplate),
    MenuEntry::Separator,
    MenuEntry::Command("Export Clip as MIDI", Action::ExportClip),
    MenuEntry::Command("Export Audio", Action::ExportAudio),
];

/// The View menu's items, in order: the two layout commands. Static titles
/// naming both states, so no view state is mirrored into the menu.
const VIEW_ITEMS: [MenuEntry; 2] = [
    MenuEntry::Command("Show or Hide Browser", Action::ToggleBrowser),
    MenuEntry::Command("Dock or Maximize Clip Panel", Action::ToggleClipPanelSize),
];

/// A command's menu item ([`MenuEntry::Command`]), with the chord its key
/// equivalent shows, kept to compare with the keymap.
struct CommandItem {
    /// The command the item runs.
    action: Action,
    /// The item.
    item: Retained<NSMenuItem>,
    /// The chord its key equivalent is, if it has one ([`menu_shortcut`]).
    shortcut: Option<Chord>,
}

/// `key` as a menu item's key equivalent: the character the key types
/// without ⇧ (a letter lowercase, as an uppercase one would add ⇧ of its
/// own), or the function key's. `None` for a key a US layout types only
/// with ⇧ (`+`, `?`), whose key equivalent would ask for a ⇧ the chord
/// doesn't hold, and for keys a menu can't show.
fn key_character(key: Key) -> Option<String> {
    let named = match key {
        Key::Space => " ",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Backtick => "`",
        // NSBackspaceCharacter: the Mac's delete key.
        Key::Backspace => "\u{8}",
        // NSDeleteFunctionKey: forward delete.
        Key::Delete => "\u{f728}",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_owned());
    }
    let name = key.name();
    if name.len() == 1 && name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Some(name.to_lowercase());
    }
    // F1–F20: NSF1FunctionKey onwards.
    let number: u32 = name.strip_prefix('F')?.parse().ok()?;
    (1..=20)
        .contains(&number)
        .then(|| char::from_u32(0xF704 + number - 1))
        .flatten()
        .map(String::from)
}

/// `chord` as a menu item's key equivalent: its key's character
/// ([`key_character`]) and the modifier mask; `None` when the key has no
/// character a menu can show.
fn key_equivalent(chord: Chord) -> Option<(String, NSEventModifierFlags)> {
    let key = key_character(chord.key)?;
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
    Some((key, mask))
}

/// The chord a command's menu item shows of `chords` (the action's in the
/// keymap): the first held with ⌘ or ⌃ that a menu can show. A plain key
/// never: as a key equivalent AppKit would match it before a plugin editor
/// or a text field sees it (`700-menu-expansion.md` decision 4).
fn menu_shortcut(chords: &[Chord]) -> Option<Chord> {
    chords
        .iter()
        .copied()
        .find(|&chord| (chord.command || chord.ctrl) && key_equivalent(chord).is_some())
}

/// Sets each command item's key equivalent to its action's chord in
/// `keymap` ([`menu_shortcut`]), touching only the items whose chord
/// changed. `Display` calls it every frame, so a rebind, a reset or the
/// settings load reaches the menu with no flag at the rebind sites.
pub(crate) fn sync_menu_shortcuts(keymap: &Keymap) {
    COMMAND_ITEMS.with(|items| {
        for command in items.borrow_mut().iter_mut() {
            let shortcut = menu_shortcut(keymap.chords(command.action));
            if shortcut != command.shortcut {
                command.shortcut = shortcut;
                set_shortcut(&command.item, shortcut);
            }
        }
    });
}

/// A submenu titled `title` holding `entries`: a fixed item with its
/// chord, tagged with its index ([`fixed_item_chosen`]); a command item with
/// no key equivalent until [`sync_menu_shortcuts`], tagged with its index
/// in [`COMMAND_ITEMS`] ([`command_item_chosen`]).
fn entries_menu(
    delegate: &AnyObject,
    title: &str,
    entries: &[MenuEntry],
    mtm: MainThreadMarker,
) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title));
    for (tag, entry) in (0..).zip(entries) {
        let item = match *entry {
            MenuEntry::Separator => NSMenuItem::separatorItem(mtm),
            MenuEntry::Fixed(title, chord) => {
                let item = chord_item(delegate, title, sel!(stevFixedItem:), chord, mtm);
                item.setTag(tag);
                item
            }
            MenuEntry::Command(title, action) => {
                let item = new_item(delegate, title, sel!(stevCommandItem:), "", mtm);
                COMMAND_ITEMS.with(|items| {
                    let mut items = items.borrow_mut();
                    item.setTag(isize::try_from(items.len()).unwrap_or(isize::MAX));
                    items.push(CommandItem {
                        action,
                        item: item.clone(),
                        shortcut: None,
                    });
                });
                item
            }
        };
        menu.addItem(&item);
    }
    menu
}

/// Adds the File menu after the app menu and the View menu after it
/// ([`FILE_ITEMS`], [`VIEW_ITEMS`]). Never greyed out: each item hands its
/// chord on as a key ([`AppMenuRequest::Key`]), and the input chain decides
/// whether it acts, as it does for the key typed; a command with no chord
/// to hand on is run as itself ([`AppMenuRequest::Action`]).
fn add_file_and_view_menus(delegate: &AnyObject, menu_bar: &NSMenu, mtm: MainThreadMarker) {
    add_action_method(delegate, sel!(stevFixedItem:), fixed_item_chosen);
    add_action_method(delegate, sel!(stevCommandItem:), command_item_chosen);
    let at = 1.min(menu_bar.numberOfItems());
    let file_menu = entries_menu(delegate, "File", &FILE_ITEMS, mtm);
    add_submenu(menu_bar, &file_menu, at, mtm);
    let view_menu = entries_menu(delegate, "View", &VIEW_ITEMS, mtm);
    add_submenu(menu_bar, &view_menu, at + 1, mtm);
}

/// Adds the Window menu at the end of the menu bar, with its one item,
/// Plugin Editor, on [`PLUGIN_EDITOR`] (`⌘P`). Never greyed out, like the
/// File items.
fn add_window_menu(delegate: &AnyObject, menu_bar: &NSMenu, mtm: MainThreadMarker) {
    add_action_method(delegate, sel!(stevPluginEditor:), plugin_editor_chosen);
    let window_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Window"));
    window_menu.addItem(&chord_item(
        delegate,
        "Plugin Editor",
        sel!(stevPluginEditor:),
        PLUGIN_EDITOR,
        mtm,
    ));
    add_submenu(menu_bar, &window_menu, menu_bar.numberOfItems(), mtm);
}

/// Adds the Help menu after the Window menu, with Keyboard Shortcuts (no
/// key equivalent: `?` is a plain key), and makes it the app's Help menu,
/// which gives it the system's search field over every menu item.
fn add_help_menu(
    app: &NSApplication,
    delegate: &AnyObject,
    menu_bar: &NSMenu,
    mtm: MainThreadMarker,
) {
    add_action_method(delegate, sel!(stevKeyboardShortcuts:), keyboard_shortcuts);
    let help_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Help"));
    help_menu.addItem(&new_item(
        delegate,
        "Keyboard Shortcuts",
        sel!(stevKeyboardShortcuts:),
        "",
        mtm,
    ));
    add_submenu(menu_bar, &help_menu, menu_bar.numberOfItems(), mtm);
    app.setHelpMenu(Some(&help_menu));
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

/// A fixed item's action ([`MenuEntry::Fixed`]): hands on the chord of the
/// item that sent it, found by its tag in [`FILE_ITEMS`]. A held key's
/// repeats are dropped.
extern "C-unwind" fn fixed_item_chosen(_this: &AnyObject, _cmd: Sel, sender: Option<&AnyObject>) {
    if chosen_by_key() == Some(Press::Repeat) {
        return;
    }
    let chord = menu_tag(sender)
        .and_then(|tag| FILE_ITEMS.get(tag))
        .and_then(|entry| match *entry {
            MenuEntry::Fixed(_, chord) => Some(chord),
            _ => None,
        });
    if let Some(chord) = chord {
        send_app_menu_request(AppMenuRequest::Key(chord));
    }
}

/// A command item's action ([`MenuEntry::Command`]): hands on the chord its
/// key equivalent shows, chosen by that key or clicked, so the input chain
/// decides as for the key typed; clicked with no chord shown (the command
/// unbound, or only on a plain key), runs the command itself
/// (`700-menu-expansion.md` decisions 5 and 6). A held key's repeats are
/// dropped.
extern "C-unwind" fn command_item_chosen(_this: &AnyObject, _cmd: Sel, sender: Option<&AnyObject>) {
    if chosen_by_key() == Some(Press::Repeat) {
        return;
    }
    let Some(tag) = menu_tag(sender) else {
        return;
    };
    let chosen = COMMAND_ITEMS.with(|items| {
        items
            .borrow()
            .get(tag)
            .map(|command| (command.action, command.shortcut))
    });
    match chosen {
        Some((_, Some(chord))) => send_app_menu_request(AppMenuRequest::Key(chord)),
        Some((action, None)) => send_app_menu_request(AppMenuRequest::Action(action)),
        None => {}
    }
}

/// The tag of the menu item `sender`, as an index.
fn menu_tag(sender: Option<&AnyObject>) -> Option<usize> {
    let item = sender?.downcast_ref::<NSMenuItem>()?;
    usize::try_from(item.tag()).ok()
}

/// Keyboard Shortcuts' action ([`add_help_menu`]).
extern "C-unwind" fn keyboard_shortcuts(_this: &AnyObject, _cmd: Sel, _sender: Option<&AnyObject>) {
    send_app_menu_request(AppMenuRequest::KeyboardShortcuts);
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
    use egui::Key;
    use objc2_app_kit::NSEventModifierFlags;

    use super::{FILE_ITEMS, MenuEntry, key_character, key_equivalent, menu_shortcut};
    use crate::core::keymap::{Action, Chord, Keymap};

    /// The fixed File items' key equivalents are their chords: a lowercase
    /// key, so ⇧ comes only from the mask.
    #[test]
    fn fixed_items_key_equivalents_are_their_chords() {
        let equivalents: Vec<_> = FILE_ITEMS
            .iter()
            .filter_map(|entry| match *entry {
                MenuEntry::Fixed(_, chord) => key_equivalent(chord),
                _ => None,
            })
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
    }

    /// A command item shows its action's default chord, with the mask.
    #[test]
    fn command_items_show_their_default_chords() {
        let keymap = Keymap::default();
        let shown = |action| menu_shortcut(keymap.chords(action)).and_then(key_equivalent);
        let cmd = NSEventModifierFlags::Command;
        assert_eq!(
            shown(Action::ExportAudio),
            Some(("r".to_owned(), cmd | NSEventModifierFlags::Shift))
        );
        assert_eq!(
            shown(Action::ToggleBrowser),
            Some(("b".to_owned(), cmd | NSEventModifierFlags::Option))
        );
    }

    /// A plain key is never a menu shortcut, and the first chord held with
    /// ⌘ or ⌃ is shown in its place; no chord shows none.
    #[test]
    fn menu_shortcut_skips_plain_keys() {
        let plain = Chord::plain(Key::E);
        let cmd = Chord::cmd(Key::E);
        assert_eq!(menu_shortcut(&[plain]), None);
        assert_eq!(menu_shortcut(&[plain, cmd]), Some(cmd));
        assert_eq!(menu_shortcut(&[]), None);
    }

    /// Keys a menu can show map to their unshifted character; the
    /// function keys to AppKit's; a key typed only with ⇧ to none.
    #[test]
    fn key_characters() {
        assert_eq!(key_character(Key::A).as_deref(), Some("a"));
        assert_eq!(key_character(Key::Num7).as_deref(), Some("7"));
        assert_eq!(key_character(Key::Comma).as_deref(), Some(","));
        assert_eq!(key_character(Key::Backspace).as_deref(), Some("\u{8}"));
        assert_eq!(key_character(Key::F1).as_deref(), Some("\u{f704}"));
        assert_eq!(key_character(Key::F20).as_deref(), Some("\u{f717}"));
        assert_eq!(key_character(Key::Plus), None);
        assert_eq!(key_character(Key::ArrowUp), None);
    }
}
