# A Real Menu Bar

**Status: agreed and built 2026-12-11, hand-tested. One phase. Issue: #57.** Stev gets a File menu with New, Save and Save As…, so the project chords (`⌘N`, `⌘S`, `⇧⌘S`) are ordinary menu shortcuts. They then work from any window, a focused plugin editor included, and the local `NSEvent` monitor in `editor_keys` that catches them there today can go. A candidate from `640` § Candidates and `280` § What macOS-only makes possible.

## Why

- **Stev is a Mac app, and Mac apps have a File menu.** Today the menu bar holds only the app menu (About, Check for Updates…, Settings…, Hide, Quit). Save exists only as a key. A File menu shows it can be done, and shows the key beside it.
- **One route for the project chords instead of two.** The main window reads them through egui. An embedded plugin editor takes key focus away from egui, so `editor_keys` installs a local monitor that swallows them while an `EditorWindow` is the key window (`editor_keys.rs`, `130`). A menu shortcut is matched whichever window is key, so both routes become one.
- **Little code saved.** The monitor is about 60 lines (`install`, `handle_key_event`, `project_chord_in_editor`, `MonitorHandle`); the menu adds about as many in `appkit.rs`. The gain is the menu, not the deletion.

## Decisions

1. **One File menu, three items:** New (`⌘N`), a separator, Save (`⌘S`), Save As… (`⇧⌘S`). It goes right after the app menu, built in `wire_app_menu` the way Settings… is: each item targets a method added to winit's app-delegate class (`add_action_method`).
2. **An item does what its key does.** Its action stores `AppMenuRequest::Key` with its chord, and `Display` puts the chord back into egui's input as that key, pressed and released (`take_app_menu_request`), as Settings…'s `⌘,` already was. A click and the key, from any window, then go through the same chain as a key typed in the main window: dialogs and text fields first, then the project chords (`Display::handle_project_input_event`). When Save is allowed doesn't change.
3. **Items are never greyed out.** The chain already ignores a chord where it can't act (a modal dialog up, say); there is no `validateMenuItem:` and no state mirrored into the menu.
4. **Shortcuts are static.** The three chords are fixed (`PROJECT_CHORDS`, never an `Action`), so the menu's shortcuts never follow a rebind. The Keyboard tab's fixed rows stay as they are.
5. **The monitor goes; the responder chain stays.** `forward_unused_key` (typed keys the plugin passes up) is untouched. `PROJECT_CHORDS` stays: the keymap's `is fixed` reason and `handle_project_input_event` still use it.
6. **Nothing else goes in the menu bar** (until the Window menu, below, and `archive/700-menu-expansion.md`, which adds the rebindable project commands, a View menu and a Help menu).
   - **No Edit menu.** Menu shortcuts are matched before egui sees the key (the reason `SettingsKey` exists), so `⌘Z`, `⌘C`, `⌘V` as shortcuts would take them from egui's text fields and from the user's rebinds. Items without shortcuts would only duplicate the keys.
   - **No Open….** Stev's `⌘O` opens the browser (`Action::ShowProjects`, rebindable); there is no file dialog to open.
   - **No rebindable file actions** (Save as Template `⌥⌘S`, Export Clip as MIDI `⇧⌘E`, Export Audio `⇧⌘R`). Their shortcuts follow the keymap, so the menu would have to be rebuilt on every rebind, or show them without a shortcut. Left for later (§ Open questions).

## The risk

When `⌘` is held, AppKit first offers the key to the **key window's views** (`performKeyEquivalent:`), and only to the menu if none of them takes it. The monitor runs before all of that, so today no plugin can swallow `⌘S`. With a menu, a plugin view that answers every key equivalent would eat the chord in its editor. JUCE's view is the likely one.

So the build includes a hand test before the change lands (§ Building).

## Building

One branch, in three steps:

1. **The menu.** the File menu (decisions 1–4) and the monitor removed (5).
2. **The hand test.** By hand, with each editor focused: `⌘S`, `⇧⌘S` and `⌘N` in Serum 2, Spire, Omnisphere, FM8 and Kontakt 8 (the set `130` already checks), and once with a plugin text field focused. In the main window: each chord fires once (not twice, from the menu and egui both), and still does nothing behind a modal dialog; the Save As name field and a rename keep their text. Had a plugin eaten a chord, the monitor would have stayed beside the menu, for editor windows only.
3. **Docs and changelog**, once the test passes:
   - `editor_keys.rs`'s module doc: the second route becomes the File menu, in `appkit.rs`.
   - `appkit.rs`'s module doc and `wire_app_menu`'s doc: the File menu.
   - `130` (the editor keys), `010` (the project chords: a File menu item each), `640` and `280` (the candidate built, moved out of the list).
   - `CHANGELOG.md` under `Added`: a File menu with New, Save and Save As….

## Changes while building

- **`SettingsKey` became `Key(Chord)`.** Settings…'s `⌘,` and the File items share one request, which carries the chord to hand on, instead of a variant per item.
- **One action for every File item.** A table (`FILE_ITEMS` in `appkit.rs`) gives each item its title and chord; the item's key equivalent is derived from the chord, and its tag tells the one action method which chord to hand on, so the menu can't drift from `PROJECT_CHORDS`.
- **A held chord fires once** (found in review). AppKit matches a key equivalent again on every OS repeat, and each became a fresh press; the menu's actions now drop a repeat (`chosen_by_key`), as the monitor and the poller did.
- **`block2` dropped from `Cargo.toml`.** The monitor's handler was the only Objective-C block Stev built; the crate stays in the tree through `objc2-app-kit`.
- **Hand test (2026-12-11): passed.** The three chords worked with each editor focused (Serum 2, Spire, Omnisphere, FM8, Kontakt 8) and with a plugin text field focused, from the main window, and as clicks; `⌘,` still opens Settings from both. Each chord fires once: `⌘,` toggles Settings and takes the same path, so a doubled press would have shown nothing. From an editor, Settings opens behind it, as before: the modal is drawn in the main window, and the editor's window stays in front.

## The Window menu (2026-12-13)

Vital's CLAP editor plays notes from the computer keyboard and keeps every typed key, so the editor toggle `V` never reached Stev from it (its AU and VST3 pass keys on). A menu shortcut is matched before the plugin sees the key, as the project chords are, so the toggle moved into a menu:

- **A Window menu, last in the menu bar, with one item: Plugin Editor `⌘P`** (`PLUGIN_EDITOR` in `keymap.rs`, `add_window_menu` in `appkit.rs`). `⌘P` is Print by macOS convention; Stev prints nothing, and it was chosen over Live's `⌘⌥P` as the shorter chord.
- **From a plugin editor it closes that editor**, the one in front rather than the selected track's: the item asks the key window to close as its title-bar button does (`close_key_editor_window`), so the teardown is the button's. **From any other window it hands `⌘P` on** (`AppMenuRequest::Key`), and `Display` shows or hides the selected track's editor, where `V` did.
- **Fixed, like the project chords (decision 4).** `TogglePluginEditor` left the keymap: `⌘P` is refused for a rebind, a stored `arranger.plugin_editor` is dropped on load as an unknown id, and `V` is free. The Keyboard tab lists `⌘P` among its fixed rows.
- **Never greyed out** (decision 3): with no track selected, or one without a plugin, `⌘P` does nothing, as `V` did.
- A floating CLAP GUI owns its window, which isn't an editor window, so `⌘P` there toggles the selected track's editor.

## Open questions

- **Export and Save as Template in File**, with their shortcuts updated from the keymap on each rebind: built in `archive/700-menu-expansion.md`.
