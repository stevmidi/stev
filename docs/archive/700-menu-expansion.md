# More Menu Items

**Status: agreed, built and hand-tested 2026-12-14. One phase. Issue: #64.** The File menu (`650`) gains the project commands people reach for by mouse: New Project Folder, Save as Template…, Export Clip as MIDI and Export Audio. A View menu is added, with the browser and the clip panel's size, and a Help menu, with Keyboard Shortcuts. The rest of the Keyboard tab stays out of the menu bar, and this doc says why, so the question doesn't come back each time a command is added. This settles `650` § Open questions.

## Why

- **The rare commands are the ones people forget.** Nobody needs a menu to find Space or `/`. Save as Template (`⌥⌘S`), Export Clip as MIDI (`⇧⌘E`) and Export Audio (`⇧⌘R`) are used once a session or less, so their chords are hard to remember. A menu shows them, with their keys beside them.
- **The Help menu's search.** macOS puts a search field at the top of the app's Help menu, and that field finds any menu item by name. With these items in the menu, typing "export" finds Export Audio and shows where it is.
- **The layout commands are ⌘ chords that work everywhere.** Show or Hide Browser (`⌥⌘B`) and Dock or Maximize Clip Panel (`⌥⌘E`) mean the same in every pane, so they fit a menu without any of the problems below.
- **A second way into the Keyboard tab.** Today the way in is `?` (or Settings → Keyboard). Help → Keyboard Shortcuts is where a Mac user looks first.

## What stays out, and why

The Keyboard tab has 63 rebindable commands and the hand-listed `FIXED` rows. Most of them are a poor fit for a menu, for reasons that come from AppKit rather than taste:

1. **A plain key can't be a menu shortcut.** AppKit matches the menu's shortcuts before a plugin editor sees the key (the reason `⌘P` moved into the Window menu, `650`). So a plain-key shortcut (Space, `M`, `Q`, `T`, `K`, `/`, `[`, `]`, `,`, `.`, the digits, `+`/`-`, `Z`/`X`, `W`) would take that key from every plugin editor: Vital's computer-keyboard piano, and any text field in a plugin. Without a shortcut the item would only repeat the key, and would hide it.
2. **Many commands depend on the pane.** `⌘A`, `⌘D`, `M` and Delete mean one thing in the arranger and another in the clip view. A menu item has one title and one shortcut. Items are never greyed out (`650` decision 3), so "Duplicate Clips" clicked with the clip view focused would do nothing, or duplicate notes.
3. **No Edit menu** (`650` decision 6 stands): as shortcuts, `⌘Z`, `⌘C` and `⌘V` would be taken from a plugin's own text fields, where they are needed most.
4. **No Transport menu**: every transport command is a plain key (1).
5. **No markers**: eighteen items for what the marker strip already shows as flags.
6. **No zoom in the View menu**: `+`, `-`, `Z` and `X` are plain keys (1).

## Decisions

1. **The File menu becomes:** New (`⌘N`), New Project Folder (`⇧⌘N`); a separator; Save (`⌘S`), Save As… (`⇧⌘S`), Save as Template… (`⌥⌘S`); a separator; Export Clip as MIDI (`⇧⌘E`), Export Audio (`⇧⌘R`). The ellipsis follows the Mac rule: it marks an item that asks for something before it acts (Save as Template opens its name field; the exports write their files at once).
2. **A View menu, between File and Window** (Show or Hide Automation, `⌥⌘A`, joined it with `730` phase 3) (the Mac order: File, Edit, View, Window, Help), with Show or Hide Browser (`⌥⌘B`) and Dock or Maximize Clip Panel (`⌥⌘E`). The titles are static and name both states: a Show/Hide title that flips would mirror view state into the menu, which `650` decision 3 avoids. If AppKit adds its own Enter Full Screen item to a menu titled View, it stays: it acts on the main window, as the green button does.
3. **The six new items are commands, not fixed chords.** The menus' table holds either a fixed chord (the three project items, as now) or an `Action` (`NewProjectFolder`, `SaveAsTemplate`, `ExportClip`, `ExportAudio`, `ToggleBrowser`, `ToggleClipPanelSize`). The actions stay rebindable and stay in the keymap. A command item's shortcut is the action's first chord in the live keymap, set again whenever it changes. Each frame `Display` calls `appkit::sync_menu_shortcuts`, which compares the chord each item shows with the keymap (six lookups) and sets only the items that differ. No dirty flag at the rebind sites: a reset, a "Reset all", a conflict taking a chord away and the settings load are all caught the same way.
4. **A shortcut without ⌘ or ⌃ is not shown.** The item shows the first of the action's chords held with ⌘ or ⌃ that a menu can show. A rebind may put Export Audio on a plain key. As a key equivalent it would take that key from plugin editors and text fields (§ What stays out, 1), so the item then shows no shortcut, and the key reaches Stev the usual way. An unbound action shows none either.
5. **An item does what its key does** (`650` decision 2, kept). Chosen by its key, or clicked while the action has a chord, the item hands that chord on as a key (`AppMenuRequest::Key`), and the input chain decides as for a typed key: dialogs and fields first, then the keymap. A held chord fires once (`chosen_by_key`, as for the fixed items).
6. **Clicked with no chord to hand on** (the action unbound, or only on a plain key that a click shouldn't type into a focused field), the item sends `AppMenuRequest::Action(action)`. `Display` runs it as `InputEvent::Action` only while the keyboard isn't taken (`keyboard_taken`, the rule a clicked Settings… follows), and does nothing otherwise.
7. **Never greyed out** (`650` decision 3): Export Clip as MIDI with nothing to export says so in the status line, as the key does.
8. **A Help menu, last in the menu bar, with Keyboard Shortcuts** and no shortcut (`?` is a plain key, § What stays out, 1). It opens Settings on the Keyboard tab (`AppMenuRequest::KeyboardShortcuts`), under the same `keyboard_taken` rule. The menu is registered with `NSApplication::setHelpMenu`, which gives it the system search field.
9. **The Keyboard tab doesn't change.** The six commands keep their rows; the menu adds no rows and refuses no chords.

## Building

One branch, one phase:

1. **The File and View items** (decisions 1–7): `FILE_ITEMS` becomes a table per menu whose entries are fixed chords or commands, with `sync_menu_shortcuts` and `AppMenuRequest::Action` in `appkit.rs`.
2. **The Help menu** (decision 8).
3. **Tests**: the pure part, an action's chords to the shortcut the menu shows (decision 4: first chord, none for a plain key or for none), in `appkit.rs`'s or `keymap.rs`'s `mod tests`.
4. **The hand test**:
   - Each new item clicked, and by its key, from the main window and with a plugin editor focused (Serum 2, Vital CLAP): it acts once.
   - Export Audio rebound to `⌥⌘X`: the menu shows `⌥⌘X` at once, and `⇧⌘R` does nothing. Rebound to plain `E`: no shortcut shown, `E` exports from the main window and types `e` in a plugin's text field. Unbound: no shortcut shown, a click still exports. Reset: `⇧⌘R` again.
   - With the track rename field open, `⌥⌘S` and a click on Save as Template… leave the field and its text as the key does today.
   - View's two items toggle the browser and the clip panel's size, clicked and by key. If AppKit adds Enter Full Screen, it works; Show Tab Bar doesn't show (tabbing is turned off, § Changes while building).
   - Help → Keyboard Shortcuts opens the Keyboard tab; the Help search field finds "Export Audio".
5. **Docs and changelog**: `650` (the File menu's items, § Open questions pointing here), `010` (the project commands and the two layout commands: a menu item each), `appkit.rs`'s module doc and `wire_app_menu`'s doc, `CHANGELOG.md` under `Added`: more File menu items, a View menu and a Help menu.

## Changes while building

- **The compare lives in `appkit.rs`.** Each File and View item keeps the chord it shows (`MenuItem`, in a thread-local beside the menu, which one action method reads for every item, fixed or command), and `sync_menu_shortcuts(&Keymap)` sets an item only when its chord differs. `Display` calls it once a frame, right after the frame's input is handled, and keeps no copy, so a rebind reaches the menu in the frame that made it (found in review: called before the input, the menu waited for the next repaint, and kept matching the old chord while the app sat idle).
- **The first chord a menu can show, not the first chord.** An action with a plain key first and a ⌘ chord after shows the ⌘ one. A key the US layout types only with ⇧ (`+`, `?`) shows none either: its key equivalent would ask for a ⇧ the chord doesn't hold (`key_character`). The function keys show as AppKit's (`NSF1FunctionKey` onwards), Delete and forward delete as theirs.
- **Window tabbing is turned off up front** (`NSWindow::setAllowsAutomaticWindowTabbing(false)` in `wire_app_menu`), rather than after seeing Show Tab Bar in the hand test: Stev has one window, and winit leaves tabbing on.
- **A clicked command with no chord rides the frame's input.** `AppMenuRequest::Action` stores the action on `Display` (`menu_action`), and `handle_input_events` appends it as `InputEvent::Action` after the plugin editors' keys, so it goes through the same chain as a resolved key.

## Not taken

- **Stev Website in Help**: the About tab already links stevmidi.com.
