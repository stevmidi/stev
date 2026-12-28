# A Stable Project File

**Status: drafted, agreed and built 2026-11-29. One phase. Issue: #50.** Every `.stev` gets a format number. A Stev refuses a file in a newer format than it reads and says why in a dialog (decision 12), so it never opens half a project. A file in an older format goes through a chain of migration steps before it is parsed. A set of frozen fixture files in the tests makes sure that a change to the DTOs can't quietly break old projects. This has to be in place before 1.0, which is when Stev commits to the `.stev` format. Read `060` (persistence, the DTOs and their `#[serde(default)]` rule) first.

## Background

Until now, Stev has changed its file format by rewriting old projects or by giving each new field a neutral default. Examples are tempo in hundredths (#33, "no compat code"), the `start_ticks` → `start_tick` rename (2026-09-05, the files migrated by hand) and the CC knobs that load unassigned (**Breaking**, v0.14). That works while the author is the only user. Before anyone else keeps real work in `.stev` files, three gaps need closing (from the notes, 2026-11-25):

1. **A newer file in an older Stev loads half of it.** `ProjectData` doesn't deny unknown fields, so 0.17 opens a project saved by 0.18, quietly drops its markers, and the next ⌘S deletes them from the file. Nothing tells the user. This can happen today.
2. **Nothing checks the format against real files.** The `dto.rs` tests build their projects in code, so a DTO change moves the tests and the files together and nothing fails. `fixtures/` holds only capture JSONs.
3. **There is no policy** for which changes keep old files loading and which need a migration.

Old files in a newer Stev mostly work already: every field added since launch is `#[serde(default)]` (`060`). What's missing is the other direction, plus a guard for both.

## Decisions

1. **`ProjectData.format: u32`, the first key in the file.** It is a format number of its own, not the app version: most releases don't change the format, and a format number is easy to compare. The current one is `PROJECT_FORMAT` in `dto.rs`, which starts at `1`. A file with no `format` key, meaning every `.stev` saved before this change, reads as format 1. Adding the field doesn't need a bump: an older Stev ignores the key and loses nothing. `format` stays an integer under that key in every future format, so every Stev can read it; `saved_by` is read as a string or as absent, whatever else a later format makes of it.
2. **The format goes up with any change an older Stev would lose or misread**, not only with breaking ones (agreed 2026-11-29). That covers:
    - a new field that carries data (the markers: an older Stev would drop them);
    - a new variant of a saved enum (a third `TrackOutputData`, a fourth `KeyLengthData`), which an older Stev fails to parse or turns into its default;
    - a wider range for a saved value (a meter `Meter::new` rejects today, such as 5/16, which an older Stev loads as 4/4 without saying so);
    - a rename, a removal, or a change of meaning (decision 7).

    It does not go up for changes that leave the written JSON alone (a refactor, a new rule on load such as `Markers::from_saved`, which an older Stev doesn't need), or for a field written only by a development build. If in doubt, bump: the only cost is that the file then needs that version of Stev or a later one.
3. **A newer format is refused, whole, before the project is parsed.** The format is read first through a small header struct (the `format` and `saved_by` keys only, every other key skipped with `IgnoredAny`), so a newer file's message is about its version, never a serde error about some field. A newer file is never partly loaded. The refusal is a typed error (`ProjectLoadError::Newer`), shown as every failed open is (`Could not open "<name>": …`, `event_handlers/project.rs`), in a dialog since decision 12, in `fg`, never in an alarm colour:
    > Could not open "Song": it was saved by Stev 0.21.0, newer than this one (0.19.0). Update Stev to open it.

    Without a `saved_by`, it says "saved by a newer Stev". The open project stays as it is.
4. **`ProjectData.saved_by: Option<String>`, the version of Stev that wrote the file** (`CARGO_PKG_VERSION`). It is for messages and bug reports only and never decides anything: a file opens or is refused by its `format` alone. `#[serde(default)]`, and absent in files saved before this change. It isn't sequencer state, so the unsaved-changes fingerprint doesn't hash it.
5. **One reader for every path.** `parse_project(json) -> Result<ProjectData, ProjectLoadError>` does the check, the migrations and the parse. `read_project` (`storage.rs`) calls it, so a `.stev` from the browser, a template, a file opened from Finder and a staged project all go through it. The recovery copy has the project inside it (`RecoveryCopy.project`), so `read_recovery_copy` checks `project.format` the same way before it parses the copy.
6. **A recovery copy in a newer format is moved aside, never deleted** (2026-11-29). This can only happen after a crash followed by a downgrade to an older Stev. `archive/410` decision 15 deletes a copy that won't load at the next clean quit. Leaving the copy in place wouldn't save it either: the recovery writer replaces `recovery.json` as soon as the older Stev has unsaved changes of its own, and the refusal would repeat at every launch until then. So at launch, a newer copy is renamed to `recovery-<saved_by>.json` (or `recovery-newer.json` without a `saved_by`) next to `settings.json`. That's a plain file rename and needs no parse. It never replaces another file: an earlier kept copy of that name stays, and the new one takes `recovery-0.21.0_2.json`, `_3`, … (changed after code review 2026-11-29: replacing lost the first copy when a newer Stev crashed twice with an older one opened between). A dialog says it once (decision 12), in place of decision 15's message:
    > Unsaved changes from Stev 0.21.0 kept in recovery-0.21.0.json. To get them back, rename it to recovery.json and open Stev 0.21.0 or later.

    Nothing reads the renamed file. A newer Stev doesn't look for it, so the message says how to get the work back: rename it to `recovery.json` by hand. That is enough for a case only a tester going back to an old build should ever hit (it's how apps commonly treat a file they can't read: kept, not deleted). Decision 15 still applies to a copy that fails for any other reason.
7. **A migration is a step on the JSON, before the typed parse.** `migrate(value: serde_json::Value, from: u32) -> Result<Value, ProjectLoadError>` runs the steps from the file's format up to `PROJECT_FORMAT` in order, and each step is a small pure function (`format_1_to_2`, …). The rule for a change:
    - **A new field with a neutral default** (decision 2's first three cases): bump the format, no step. `#[serde(default)]` already reads the older file right.
    - **A rename, a removal or a change of meaning**: bump the format and add a step that rewrites the older JSON into the new shape. The tempo rounding and the `start_tick` rename would each have been a step. With steps, no Stev ever has to rewrite the user's files on disk.
    - **Steps are never deleted.** A file from any format since 1 still opens.
    - **A step that would have to throw data away** (as the CC knobs did) is still allowed, but it is **Breaking** in the changelog, and after 1.0 it needs a major version (§ After 1.0).
8. **The common path costs one extra scan, no extra memory.** A file already in the current format is parsed straight from the string, as today. Only an older format goes through a `Value`, which briefly holds a second copy of the file, plugin state included (`archive/420`'s 50 MB case). The header scan allocates nothing.
9. **A save always writes the current format**, whatever format the file was opened in. Stev doesn't try to write the lowest format that could hold the project: that would be a second set of rules to get wrong. Opening an older file doesn't mark it unsaved (the migrated project is the loaded state), so nothing asks. The file on disk keeps its old format until the user saves.
10. **Unknown fields stay ignored.** With the format check in place, an unknown key can only come from a development build (the first `520` design's `performance_pads`, `060`) or a hand edit, and ignoring it is still the kind thing to do. `deny_unknown_fields` would turn those into failed opens and still give a worse message than decision 3 does for a newer file.
11. **The settings file stays out of scope.** `settings.json` has its own `#[serde(default)]` story (`060`), and losing a setting costs much less than losing a project. The same approach can come later if it's ever needed.
12. **Why a project didn't open, or a crash's changes weren't restored, is said in a dialog, not the footer** (after hand-testing 2026-11-29: the footer's message passes too fast for something the user has to read and act on). A notice (`ProjectDialog::Notice`) has a title (`OPEN` or `RECOVERY`), the message and one button, OK, closed with Enter, Esc or a click. It covers every failed open (a newer file, a broken one, one that's gone: `EventHandlers::open_failed`) and both recovery messages (a copy kept for a newer Stev, one that won't restore). Passing messages, a failed save's included, stay in the footer. The sequencer sends `UiEvent::Notice`; the view queues notices and shows the oldest once no project dialog is up, so a notice never replaces a dialog the user is in (Save As, the unsaved-changes prompt, the recovery question).

## The fixtures

Real `.stev` files, frozen in the repo, guard the format:

```
fixtures/projects/
  format-1/
    before-format.stev   # as Stev 0.18.0 writes it: no `format`, no `saved_by`
    minimal.stev         # ⌘N, one note, saved
    everything.stev      # every field set away from its default
```

- **`everything.stev`** uses every DTO field with a value that isn't its default: a plugin track (CLAP) and a VST3 track with a state blob, a MIDI Out track on channel 10, names, colours, volume and pan, a muted track, knobs, a 7/8 meter, a half-bar key length, markers with and without names, a loop, clips with swing and mute, muted events, pitch bend, the mod wheel, sustain and a parameter move.
- **Plugin state in a fixture is made-up bytes**, never a real plugin's blob. A real preset may not be ours to redistribute (`080` § Licensing), and the loader treats the blob as opaque anyway.
- **A folder is frozen once its format ships.** Its files are never edited or regenerated after that, because they are what users have on disk. A bump adds a new `format-N/` folder, and the older ones stay as they are.
- `before-format.stev` is written once by 0.18.0's code, before the build adds `format` (the branch's first commit, § Phases), so it is what every user's file looks like today.

## Tests

In `dto.rs` and `storage.rs` `mod tests`:

- **The format is pinned.** `full_project()` builds an every-field `ProjectData` with struct literals only, never `..Default::default()`, so a new DTO field won't compile until it is given a value. Its `saved_by` is the version that froze the fixture (e.g. `"0.19.0"`), a value like any other in the literal, so the frozen file records which Stev wrote it. The test serialises it and compares it with `format-{PROJECT_FORMAT}/everything.stev` as JSON values. When it fails, the message says what to do: *"The saved format changed. If an older Stev would lose or misread this (`docs/archive/620` decision 2), bump `PROJECT_FORMAT` and add `fixtures/projects/format-N/`; never edit a shipped fixture."*
- **Every fixture loads.** Each file in every `format-N/` goes through `parse_project` and `apply_to_sequencer` without an error, and a few checks per file see that what it holds arrived (the marker count, the meter, a track's output and its state bytes).
- **The current fixture survives the sequencer.** `everything.stev` is loaded, applied to a `Sequencer`, read back with `from_sequencer` and compared with the file. `from_sequencer` writes the running build's version, which changes with every release, so the test copies the fixture's `saved_by` onto the result before comparing. That is the only value it treats that way (a redaction, as snapshot tests commonly do). That catches a field that `apply_to_sequencer` and `from_sequencer` don't treat the same way, which a DTO-only round trip misses.
- **Every format has its fixtures.** For each `n` in `1..=PROJECT_FORMAT`, `format-n/` exists and holds an `everything.stev`. Bumping the number without freezing a file fails.
- **A newer file is refused before it is parsed.** A file at `PROJECT_FORMAT + 1` with a body that isn't a valid project gives `ProjectLoadError::Newer` (naming its `saved_by` when there is one), not a parse error. A recovery copy at a newer format is refused the same way, and is moved aside (decision 6): after the launch path runs, `recovery-<saved_by>.json` holds the copy's bytes unchanged, `recovery.json` is gone, and the notice names the kept file. Without a `saved_by` it becomes `recovery-newer.json`.
- **No `format` reads as 1.** `before-format.stev` loads, and its migration path is the same as a `format: 1` file's.
- **Each migration step** gets a unit test of its own, with the JSON before and after. There are none until the first step is written.

## What changes

- `dto.rs`: `format` and `saved_by` on `ProjectData` (written by `from_sequencer` and `ProjectData::default()`), `PROJECT_FORMAT`, the header struct, `ProjectLoadError`, `parse_project`, `migrate` (no steps yet).
- `storage.rs`: `read_project` calls `parse_project`. `recovery.rs`: `read_recovery_copy` checks the copy's format, and a function that moves a newer copy aside (decision 6).
- `event_handlers/project.rs`: `open_failed`, which every failed open goes through, sends the `OPEN` notice (decision 12); the error's `Display` is its text. `main.rs` shows `read_recovery_copy`'s error in the `RECOVERY` notice, so a newer copy kept aside gets decision 6's message in place of `Could not restore your unsaved changes`.
- `fingerprint.rs`: `saved_by` and `format` aren't hashed. `the_direct_hash_sees_every_change_the_json_does` needs to know they are left out on purpose.
- `fixtures/projects/format-1/`: the three files.

## Docs in the same change

- **`060`**: a new first bullet, § The format version (decisions 1–10 as built). It replaces the top bullet's "migrate the files on disk" advice for a rename with "add a migration step", and adds the bump rule to the `#[serde(default)]` advice: an added field is safe for old files but still bumps the format.
- **`CHANGELOG.md`**: the preamble's **Breaking** definition says that a format bump isn't breaking (old files still open), but that each one is listed under **Changed** as *"Projects saved by this version need Stev x.y or later."* The build's own entry, under **Added**: Stev refuses a project saved by a newer version instead of opening part of it.
- **`AGENTS.md`**: the ground rule *Docs stay in sync* adds, for persistence DTOs: "and bump `PROJECT_FORMAT` when an older Stev would lose it (`620`)". The pinned test enforces it anyway, but the rule should be visible before the test fails.
- **`080` § Changelog and Versions**: one line pointing here for what a format bump means for the version.

## After 1.0

At 1.0 Stev commits to the format. With migration steps, an older file almost always still opens, so "Breaking" for a project file shrinks to one case: a step that has to throw saved data away because the feature behind it is gone. That needs a major version. A format bump on its own is a minor version, like any new feature. Refusing to open a newer file is how forward compatibility works, not a break.

## As built

- Everything lives in `src/core/project/format.rs`: `PROJECT_FORMAT`, `SAVED_BY`, `FormatHeader`, `ProjectLoadError`, `parse_project` and the tests. `parse_project` and the recovery copy share one reader, `parse_checked`, which takes the project's place in the file as a JSON pointer (`""` for a `.stev`, `"/project"` for the copy). The migration steps run through `migrate_with`, and a step can't fail yet (decision 7's `Result` comes with the first step that needs it).
- The recovery side (`CopyHeader`, `RecoveryReadError`, `kept_copy_name`) is in `recovery.rs`. `read_recovery_copy` moves a newer copy aside itself and returns `RecoveryReadError::Kept`, whose text `main.rs` shows in the `RECOVERY` notice in place of its own message. The kept name's version has to pass the project-name rule (`project_name_from_input`), so a hand-edited version can't name a path, or the copy is kept as `recovery-newer.json`. The name is the first free one (`first_free_name`) and the move refuses to replace a file (`rename_no_replace`), both from `storage.rs`; if the move fails, the copy stays as `recovery.json` and the notice says so and tells the user to quit and move it, or their next change replaces it (`RecoveryReadError::NotKept`, after code review 2026-11-29).
- `MIGRATIONS` is a list of `(from format, step)` pairs rather than one step per format, so a bump that only adds fields has no entry (decision 7). `the_migrations_are_in_order` keeps the list ordered and in range, and `a_migration_runs_the_steps_from_the_files_format` tests the chain with made-up steps. A migrated project is given the current `format`.
- A `format` of 0 (a hand edit) reads as format 1.
- The notices (decision 12) wait while anything has the keyboard (`keyboard_taken`: a project dialog, a rename or chip being typed in, an overlay), so one never cuts into an edit; an unsaved-changes prompt asked for while a notice is up puts the notice back at the head of the queue and goes up in its place, as the notice asked for nothing (after code review 2026-11-29). A message longer than the text area holds is cut with an ellipsis on its last line (`DIALOG_LINE_SPACING`).
- The notices (decision 12): `ProjectDialog::Notice { title, message }` with `DialogButton::Ok` alone (`DialogButton::NOTICE`). OK is a closing button, as Cancel is (`DialogKey::Cancel`), so Enter, a click and Esc all close it: Esc presses whichever button of a row closes it, and the recovery question, with none, still has to be answered; its text area is four lines high (`DIALOG_NOTICE_BODY_H`) to the prompts' two. `UiEvent::Notice` is sent by `EventHandlers::send_notice_ui_event`, from `open_failed` and from `main.rs`'s recovery read, and `Display::pending_notices` holds them until no project dialog is up (`handle_ui_events`). Guarded by `a_newer_file_is_refused_in_a_notice` (`sequencer_handler.rs`) and `a_notice_closes_with_enter_or_esc` (`project_dialog.rs`).
- The fixtures were frozen with `saved_by` `"0.19.0"`, the release they will ship in (`FROZEN_BY`).
- **Format 2** (2026-12-12, `680`): an AU instrument track, an empty `bundle_path` with an `aumu/…` `plugin_id`. No migration step (a format-1 file holds no AU). `format-2/everything.stev` is the format-1 project plus an AU track, frozen with `saved_by` `"0.22.0"`; `check_loaded` takes the fixture's format, so the `format-1` files are still checked as four tracks.
- **Format 3** (2026-12-20, `730`): a knob's recorded moves on the track instead of in its clips. The first migration step, `automation_to_tracks` (`migrations.rs`). `format-3/everything.stev` is frozen with `saved_by` `"0.24.0"`; `format-2/clip-automation.stev`, made for the step, holds moves in a trimmed clip, a muted one and one after a gap, checked against where they sounded.

## Phases

One phase, small enough to build and review in one go, in two commits on its branch:

1. **The fixtures and their tests, with today's code.** `before-format.stev`, `minimal.stev` and `everything.stev` written by 0.18.0's code, plus the load and sequencer-round-trip tests. Nothing behaves differently yet.
2. **The format.** `format`, `saved_by`, `parse_project`, the refusal, the empty migration chain, the pinned test, and the docs. `minimal.stev` and `everything.stev` are re-saved once with the two new keys (before the format ships, so not yet frozen). `before-format.stev` stays as the first commit wrote it.

What a user sees, to test by hand: a project saved by this build opens in this build. The same file with its `format` edited up by one is refused with the message in an `OPEN` dialog closed with OK, and the open project is untouched. A `recovery.json` with its project's `format` edited up by one, put in place before launch, is renamed aside with a `RECOVERY` dialog saying so. A project from 0.18 opens as before.
