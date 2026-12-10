//! How keys get from a hosted plugin's **embedded** editor window to Stev.
//!
//! Once the user clicks into an embedded plugin editor, AppKit gives that
//! window key focus and the eframe window stops receiving keyboard events
//! entirely, so `egui`'s input polling (`InputPoller`) can't see them. Two
//! routes bring them back, the same split a DAW has:
//!
//! - **The plugin goes first for typed keys.** AppKit hands a key to the
//!   plugin's view, and what the plugin doesn't use passes up the responder
//!   chain to the editor window, whose `keyDown:` lands in
//!   `forward_unused_key` (`window::EditorWindow`). A plugin's text field
//!   keeps what is typed into it and the host never sees it, so the host needs
//!   no list of keys and no knowledge of the plugin's focused control. Checked
//!   by hand in Serum 2, Spire, Omnisphere, FM8 and Kontakt 8 (`130-plugin-host.md`).
//! - **The project chords don't wait for the plugin.** `⌘S`, `⇧⌘S` and `⌘N`
//!   are Stev's whatever has focus, as a DAW's menu shortcuts are. Stev has no
//!   File menu, so a local `NSEvent` monitor takes them before AppKit routes
//!   them (`handle_key_event`), and only while the key window is an
//!   `EditorWindow` — never the main window, which reads them through egui
//!   as usual.
//!
//! Either way the key is queued here as a raw `KeyPressed` with its real
//! modifiers, and `Display::handle_input_events` adds [`take_editor_keys`] to
//! the frame's events, so a key from an editor goes through the same chain as
//! one typed in the main window: dialogs and text fields first, then the
//! project chords, the overlays and the keymap.
//!
//! **Only covers embedded editors.** A floating CLAP GUI (rare — see
//! `130-plugin-host.md`; most plugins don't support it) owns its own native
//! window, not an `EditorWindow`, so neither route reaches it.
//!
//! The queue, and waking the UI for it, are shared; the two routes are per-OS
//! (`macos`, and `windows`, which has none until phase 3 of
//! `630-windows-vst3-host.md` probes what Windows plugins pass up).

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use egui::Key;

use crate::core::input_event::{InputEvent, KeyModifiers};

#[cfg(target_os = "macos")]
pub(super) use macos::forward_unused_key;
#[cfg(target_os = "macos")]
use macos::install;
#[cfg(target_os = "windows")]
use windows::install;

thread_local! {
    /// Key presses from editor windows, waiting for [`take_editor_keys`].
    static EDITOR_KEYS: RefCell<Vec<InputEvent>> = const { RefCell::new(Vec::new()) };
    /// Wakes the eframe render loop after a key is queued — see the note in
    /// [`queue_key`] on why this is required, not optional.
    static REPAINT_CTX: RefCell<Option<Arc<OnceLock<egui::Context>>>> =
        const { RefCell::new(None) };
}

/// Queues a key press for the next frame's input events.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn queue_key(key: Key, modifiers: KeyModifiers) {
    EDITOR_KEYS.with(|keys| {
        keys.borrow_mut()
            .push(InputEvent::KeyPressed { key, modifiers });
    });
    // Queueing only stores the key: it's read on `Display`'s next frame, which
    // eframe only runs in response to a window or repaint event. Unlike a
    // normal keypress (which arrives *as* such an event), ours came from
    // outside eframe's own input pipeline, so nothing wakes it: with the app
    // idle, the key would sit untouched until something else, a stray mouse
    // move over the main window, say, happened to trigger a frame.
    wake_ui();
}

/// The key presses queued since the last call, for the frame's input events.
/// Main thread only, like the queue.
pub(crate) fn take_editor_keys() -> Vec<InputEvent> {
    EDITOR_KEYS.with(|keys| std::mem::take(&mut *keys.borrow_mut()))
}

/// Installs the routes. Call once, from the `eframe::run_native` creation
/// closure (after the platform's application object is up) — never before.
pub(crate) fn install_editor_keys(repaint_ctx: Arc<OnceLock<egui::Context>>) {
    REPAINT_CTX.with(|ctx| *ctx.borrow_mut() = Some(repaint_ctx));
    install();
}

/// Requests a frame from the eframe render loop, for work queued from outside
/// its own input pipeline — an intercepted key here, a close-button click on
/// an editor window. A no-op until [`install_editor_keys`] runs.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn wake_ui() {
    REPAINT_CTX.with(|ctx| {
        if let Some(ctx) = ctx.borrow().as_ref().and_then(|c| c.get()) {
            ctx.request_repaint();
        }
    });
}
