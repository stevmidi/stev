# Changelog

What changes between Stev's versions, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/) as it applies before 1.0: a release
with a new feature (anything under **Added**) or a breaking change bumps the
minor version (0.1 → 0.2); a release of fixes only bumps the patch version
(0.1.0 → 0.1.1).

**Breaking** means one of:

- **A project file stops loading the same way**: a `.stev` saved by an earlier
  version no longer opens, or opens with something lost or changed. New fields
  that older files simply don't have are not breaking; renamed or removed
  fields are (`docs/060-persistence.md`). A new project format isn't breaking
  either, as older files still open, but each one is listed under **Changed**
  as "Projects saved by this version need Stev x.y or later"
  (`docs/archive/620-stable-project-file.md`).
- **A change a fork has to deal with**: a large rename or module move, or a new
  ground rule in `AGENTS.md`.

Breaking entries are marked **Breaking** and say what to do about them.

## [Unreleased]

### Added

- Drag a track header up or down to move the track. A line shows where it will
  go, `Esc` cancels, and one undo puts it back.

### Fixed

- Pasting a copy of every track (`⇧⌘C`) puts the clips back on their own tracks
  after tracks were moved, added or removed since the copy.
- A plugin window's title shows its track's current number after tracks were
  moved, added or removed.
- A drag held while Settings or a dialog opens ends there. It could carry on with
  the button up, and land at the next click.

## [0.25.2] - 2026-12-30

### Changed

- `⌘J` always starts a clip at bar 1 in the clip view, wherever the clip sits in
  the arranger. In 0.25.1 it lined the clip's bars up with the arranger's, so a
  clip moved off a bar line got an empty stretch in front of it. The clip's
  grid is now its own again. Press `⌘J` on such a clip to remove the gap.
- The clip view ends where the clip does. It used to go on for an empty bar,
  which took half the view of a one-bar clip. Now a clip opens across the whole
  width, and scrolling or zooming out shows only the clip and any notes kept
  outside it. The arrow keys stop at the clip's end too. To make a clip longer,
  drag its end in the clip view's ruler, or use its edge or `]` in the arranger.
  After a clip was made shorter, the grey room beside it can also be clicked,
  up to a bar past the end, and `]` moves the end there.
- The clip view stays still while you tune a clip's end. Making a clip longer
  and then shorter again used to snap the view back to the clip. Now the empty
  room stays until you scroll or zoom away from it, or press `X`. Zooming out
  eases it away.
- Moving one edge of a clip in the clip view never moves the other. An edge
  taken past the other one, or past the room before the next clip, now stops
  there; it used to shift the clip's whole window, so the clip played other
  notes. This goes for `[`, `]` and the handles in the ruler. When framing a
  take after a stopped `/`, the start still goes wherever you put it, and the
  end follows if the take would be too long.
- A stopped `/` finds the start of your last phrase more often. It now looks
  only for a pause that is long for the way you play, with about two seconds or
  more played after it, or a short lick after a long rest. It used to weigh in
  how close the notes fell to a bar line, which is chance while stopped, so the
  same playing could be framed in different ways, and a short phrase could come
  out four bars long.

### Fixed

- `]` in the arranger with the cursor on a clip's left edge now lengthens the
  clip before it up to the cursor, closing the gap. It used to cut the clip
  starting there down to one beat.
- Pressing a clip's end handle at the right edge of the view no longer starts
  lengthening the clip while the mouse is held still. The view now scrolls only
  once you drag outward. The same goes for the other drags that scroll at an
  edge.

## [0.25.1] - 2026-12-29

### Changed

- Clips in the arranger show the shape of their notes more clearly: the notes
  are spread over the clip's height to fit the range of the track's clips,
  where every clip used to show the same five octaves. Low bass lines no longer
  flatten along the bottom.
- A clip keeps its zoom and vertical scroll while Stev is running: look at
  another clip, or hide the clip view, and it comes back as you left it. A
  zoomed-in clip opens centred on the cursor. Back from a stopped `/`, the clip
  is exactly where you left it.
- The clip view no longer changes its vertical zoom by itself. Opening a clip,
  capturing into it, cropping it or resizing the panel used to fit the rows to
  its notes; now it scrolls to them and keeps the zoom. `X` with no `Z` to step
  back from still fits them.
- Moving the cursor in the arranger centres a zoomed-in clip view on it, so the
  place you point at is always on screen. A clip you haven't zoomed stays put.
- `X` in the clip view goes back to the whole clip when there is no `Z` to step
  back from.
- The arranger stops scrolling 8 bars after the end of the song, and the
  overview ends there too. You could scroll until the whole view was empty, and
  the overview's empty part grew with the song. Put the cursor in those 8 bars,
  or drag a clip or a marker there, and the arranger goes on from it. The view is never
  pulled back by itself, even when you delete the last clip.
- `⌘J` lines a clip's bars up with the arranger's, whether it crops one clip
  or merges several: a clip on a bar line starts at bar 1 in the clip view, and
  one starting on beat 4 starts on beat 4. A start set off the grid no longer
  leaves the bar lines, and `Q`, off the music. Nothing moves in time.
- The clip view opens on the clip's window with a bar on each side, instead of
  on everything kept outside the window too. Zooming out still shows all of it.

### Fixed

- `/` while stopped keeps a long held chord. A chord pressed more than four
  bars before the end of the take could be left outside the clip's window, and
  one pressed more than eight bars before it was lost.
- `/` while stopped gives notes you are still holding a length, to the end of
  the clip. They had none, so they hardly showed, and a last note still held
  could be left outside the clip's window.
- `/` while stopped keeps the last 128 bars of what you played, not 8: the clip
  still opens on the last phrase, and `[` or its left edge reaches the rest.
- Unplugging a MIDI keyboard, or picking another input, with a key down releases
  the note instead of leaving it sounding.

## [0.25.0] - 2026-12-28

### Added

- Tempo sections: a project can change tempo along the timeline. `S` starts a
  section on the bar at the arranger cursor, shown as a BPM flag in the marker
  strip; it plays at its own tempo until the next one. Everything a project's
  only clip does, a section's only clip now does: a take played stopped into
  an empty section keeps its exact length, the loop follows it, and Enter fits
  that section's tempo to it, leaving the others alone. The BPM chip and tap
  tempo (`T`) set the tempo of the cursor's section while stopped and of the
  playhead's while playing. Inserting, deleting and duplicating time carry the
  sections along; templates drop them (`docs/archive/740-tempo-sections.md`).
- Enter gives a take a tempo of its own in a project that already has clips:
  trim its end with `]` and press Enter, and the clip becomes a tempo section
  at the tempo it was played at, the clips around it keeping theirs. One undo
  takes the tempo and the section back.
- A take played stopped is always looped, not just a project's first clip, and
  the loop follows a clip's edges whenever it lies exactly on that clip.
- Tempo sections can be edited in the marker strip: click a BPM flag to select
  it, drag it to another bar, or press `Delete` to join its section to the one
  before. `←`/`→` step through the BPM flags and the numbered markers alike.
- A performance captured from the performance lane with `/` keeps the tempos it
  was heard at, wherever it is inserted: BPM flags are placed where the tempo
  changes, and clips that follow keep theirs.
- An AI agent connected over MCP sees each tempo section's tempo, and is told
  which section it changed when it sets one.
- `⌘J` in the clip view crops the clip to its window: the notes outside it go,
  the view zooms to what is left, and the clip sounds as it did. Undo brings
  them back.
- `⌘J` in the arranger with no marquee does the same to the clip at the cursor.
- `Q` in the arranger quantizes the clip at the cursor, so a take just captured
  can be quantized without going to the clip view first. With a marquee it
  quantizes the notes that start in it, in every clip it touches.
- `Q` in the clip view, with no notes selected, quantizes the notes that start
  in the time selection: sweep over an empty row to quantize that stretch,
  whatever the pitches. With no time selection it still takes the whole clip.

### Changed

- Undo and redo do nothing while the mouse holds a note, as the arrow keys
  already did. `Esc` still cancels the drag.
- Projects saved by this version need Stev 0.25 or later.

### Fixed

- `Q` over notes that are already on the grid no longer adds an undo step that
  changes nothing; the footer says so instead.
- Merging clips (`⌘J` in the arranger) and exporting a clip as MIDI lost a note
  held into a clip from before its start, such as the rest of a note split in
  two, though it plays. Both keep it now, from the clip's start.

## [0.24.0] - 2026-12-23

### Added

- Track automation: the knob turns `/` captures while playing now live on the
  track, along the timeline, instead of inside a clip. A ride needs no clip:
  turn a knob over the arrangement, press `/`, and it lands where you heard
  it, replacing only what you held the knob through. Duplicating, moving or
  deleting a clip no longer touches it, while inserting and deleting time
  carries it along. The knob holds each value until the next move, wherever
  playback starts. Pitch bend, the mod wheel and the sustain pedal stay in the
  clip (`docs/archive/730-track-automation.md`).
- The automation lane: `⌥⌘A` (or View → Show or Hide Automation) shows a
  strip under the arranger's tracks with the selected track's automation for
  the knob last clicked in the knob panel, along the whole arrangement. Drag
  in it to mark a stretch and press `Delete` to remove the moves there;
  `⌘A` marks all of it.

### Changed

- **Breaking**: knob moves recorded in clips move to the track when an older
  project is opened, where they were heard, so it sounds the same from the
  top. Moves that weren't heard are dropped: those in a muted clip, outside a
  clip's edges, or of a parameter no knob holds. Unmute a clip in the older
  version first if you want to keep its moves.
- Projects saved by this version need Stev 0.24 or later.
- Knob turns are captured only by pressing `/` while playing. A `/` while
  stopped, after a take played stopped or after `Space`, keeps the notes,
  pitch bend, mod wheel and pedal, but no longer the knob turns.
- `Delete` in a knob's lane removes the moves in the stretch and writes
  nothing in their place: the value before them holds until the next move.
- The dot beside a knob's label means the track has recorded moves for that
  knob, anywhere along it, not only in the open clip.

### Fixed

- Double-clicking a plugin in the browser could also put it on a second track,
  replacing the plugin there: with one slow to load (Omnisphere), moving the
  pointer over the tracks meanwhile counted as dragging it onto them.

## [0.23.0] - 2026-12-18

### Added

- Autoscroll while dragging: hold a drag near the left or right edge of the
  arranger or the clip view and the view scrolls that way, so a clip, a
  marquee, a clip edge, the loop band, a marker, a note or a note's end can
  be carried past what is on screen without letting go. The clip and note
  moves and the arranger marquee scroll up and down the same way. The scroll
  starts a little inside each edge, so it works with the window full screen,
  and gets faster toward the edge (`docs/archive/720-drag-autoscroll.md`). The note
  marquee still doesn't scroll.

- Grid density: `⌘1` narrows and `⌘2` widens the adaptive grid of the pane
  with the keyboard, across Ableton's five levels (Widest … Narrowest). Each
  pane starts at Narrow; the clip view's default is one step wider than
  before, so a 2-bar clip at home snaps to 32nds rather than 64ths
  (`docs/archive/710-grid-density-and-snap.md`). A press skips the levels that look
  the same at the current zoom, so every press changes the grid or does
  nothing.
- Snap off: `⌘4` turns snap off or on in the pane with the keyboard, so clicks
  and drags land on the tick under the pointer (the arrow keys still step by
  the grid). Holding `⌘` during a drag inverts it for that drag, as in
  Ableton; `⌘` held on a note at the press is still the velocity drag. Snap
  starts on at each launch.
- Triplet grid: `⌘3` turns triplets on or off in the pane with the keyboard,
  so the grid below the beat is in thirds of the beat (`1/8T`, `1/16T` …)
  for drawing and moving notes and clips onto triplet positions. Beats and
  bars stay where they are. Off at each launch.
- A `GRID` readout in the header shows the snap value (`1/16`, `1 Bar` …) of the
  pane with the keyboard, struck through while snap is off.

### Changed

- `←`/`→` on selected notes in the clip view step them along the visible grid
  (the `GRID` value) instead of a fixed 64th: the first note's start lands on
  the next grid line and the rest keep their timing to it. `⇧←`/`→` step each
  note's end to its next grid line. With snap off (`⌘4`) the same keys are the
  fine 10-tick nudge, off the grid; `⌘` inverts snap for them as for a drag,
  so `⌘←`/`→` is the fine nudge with snap on and the grid step with it off
  (`⌘⇧←`/`→` likewise for the length). A mouse drag still keeps a played
  offset.
- Setting a marker moves to `⌘⌥1`–`⌘⌥9` (plain `1`–`9` still recall). A marker
  you rebound yourself keeps your chord.

### Fixed

- A drag no longer lights up what it passes over: carrying a note or a clip
  across the knobs, the gutter's controls, the header's chips or the browser
  leaves them unlit, with no pointing hand or hint, until the release.
- The arrow keys no longer act on notes held by the mouse: during a note drag
  or the velocity drag, from the press on, they do nothing, as in Ableton.
  They used to move the velocity bars while the note stayed put.
- A press on a note that is already selected sounds it at once, as a press on
  any other note does. It used to sound only on release.

## [0.22.1] - 2026-12-16

### Changed

- The track header's volume and pan bars are drawn as the knobs are: a grey
  fill, the same on every track, with a light pointer at the value, instead
  of a fill in the track's colour. A thin bar in the track's colour
  leads its name instead, so the header still tells the tracks apart.

### Fixed

- A plugin editor that sizes its own view when zoomed (Omnisphere's VST3)
  grows its window with it again, instead of being cut off at the old size.
  Broken in 0.22.0.
- A knob assigned to a VST3 or AU parameter the plugin renamed after loading
  shows its current name. Omnisphere names a control's host-automation slot
  only once Enable Host Automation is chosen on it, and the knob showed the
  slot's old name (`Spec 8`, or a bare number on the AU).

## [0.22.0] - 2026-12-14

### Added

- More of Stev in the menu bar. The File menu adds New Project Folder, Save
  as Template…, Export Clip as MIDI and Export Audio; a new View menu shows
  or hides the browser and docks or maximizes the clip panel; a Help menu
  opens Settings → Keyboard and has macOS's search over every menu item.
  Each item shows its current shortcut, following a rebind, and works from
  a focused plugin editor too.
- Audio Unit instruments (AUv2) on tracks, beside CLAP and VST3: listed in
  the browser's Plugins category as `AU`, played with every MIDI message as
  recorded (pitch bend, the mod wheel and the sustain pedal included), saved
  with the project, exported, their editors opened with `⌘P` and their
  parameters on the knobs. Apple's own instruments (the DLS synth) are listed
  too. A plugin sold in several formats is listed once per format, CLAP, AU,
  then VST3. AUv3 instruments are not hosted yet.

### Changed

- Deleting a row in the browser selects the next row in the same folder or
  category, or the one above it when it was the last, or the folder or
  category itself when it was the only one. It used to select the next
  category's header after deleting the last row.
- With the clip panel maximized, the knobs keep their docked spacing at the
  top of their column instead of spreading down the whole window.
- The plugin editor opens and closes with `⌘P`, also Plugin Editor in a new
  Window menu, in place of `V`. From inside an editor it closes that
  editor, even in a plugin that keeps every typed key (Vital's CLAP editor
  kept `V`). `⌘P` can't be rebound; a rebinding of the old `V` command is
  dropped.
- Each release's zip comes with signed build provenance from GitHub, so
  `gh attestation verify <zip> --repo stevmidi/stev` checks that it was built
  from this repository by its release workflow (README § Download).
- The browser's Plugins category lists plugins in one folder per vendor
  (Arturia, u-he, …), each opening to that vendor's plugins, a plugin's CLAP,
  AU and VST3 builds side by side when each names its vendor the same way.
  Plugins that name no vendor follow the folders. The first launch after updating scans every VST3 plugin again, a
  one-time wait of some seconds.
- Projects saved by this version need Stev 0.22 or later. An older Stev
  refuses them, saying which version saved them.

### Fixed

- A CLAP plugin's editor resized by its own handle (Vital's) follows the
  drag smoothly, as its AU and VST3 do; it flickered, and some frames showed
  grey where the window lagged behind the plugin.
- Two quick clicks on a folder's disclosure triangle in the browser open and
  close it, as two slow ones do; the second was lost.
- Changing the sample rate in Settings → Audio no longer loses the buffer
  size's highlight on a device that picks its own buffer during the change
  (a Scarlett 4i4 does): the size it runs at is lit, and the cursor stays.

## [0.21.0] - 2026-12-12

### Added

- A File menu with New, Save and Save As…, so the project chords show in
  the menu bar and can be clicked. `⌘N`, `⌘S` and `⇧⌘S` still work from a
  focused plugin editor, now as the menu's shortcuts.
- The browser's Plugins category lists the plugins whose scan failed, dim,
  marked failed, and selecting one says what happened in the footer (the
  log has the details). A refresh button on the Plugins row tries them
  again and picks up plugins installed since launch, and VST3 plugins
  updated since, without a restart (an updated CLAP plugin still needs
  one); the old list stays until it is done.

### Changed

- While plugins are scanned, the refresh arrow on the browser's Plugins row
  turns, where a "Scanning…" row used to end the plugin list.
- With the transport stopped, moving the cursor (a click, the arrows, a
  marquee, a marker) moves the header's POSITION and TIME and the playhead
  with it, so they show where the next `Space` plays from. A stop still
  leaves them where playback stopped until the cursor moves.
- The VST3 plugin list is rebuilt once on the first launch after updating, a
  cold scan like a first install: the scan cache now notices a plugin
  updated in place, keyed on the plugin's own file rather than its folder,
  and keeps why a plugin's scan failed.
- The log says why a plugin's scan failed (it crashed, hung, threw, or would
  not load) and, at each launch, why a VST3 plugin is skipped. A VST3 plugin
  that throws while it is scanned is now remembered as failed, where it was
  taken for an effect and skipped with nothing logged. A scan that failed for
  Stev's own reasons (say, a full disk) no longer marks the plugin as failed:
  it is tried again at the next launch.

### Removed

- Stev no longer builds on Linux or Windows: it is a macOS app, on Apple
  Silicon and Intel (`docs/archive/640-macos-only.md`). Both built from source only
  and were never supported; a fork is welcome to take Stev there, from the tag
  `cross-platform-final`.

### Fixed

- Settings opened with `⌘,` from a plugin editor no longer appears behind
  it: the editors step back while Settings is open, as they do for Save As.
- A VST3 plugin that throws a C++ exception from its module entry, its
  factory, creating or initialising it, setting it up for processing,
  activating it, restoring a saved preset, or terminating it no longer
  closes Stev (#53). A load that throws fails, and its track says it could
  not load. The log names the exception, and the app keeps running. FM8 did
  this when a folder it wanted was missing. The plugin's other calls are not
  yet covered (`docs/180-vst3-host.md` § A plugin that throws).
- A CLAP plugin that throws a C++ exception while its bundle loads, while
  listing its plugins, or while creating one no longer closes Stev (#58).
  The scan lists it as failed, or its track says it could not load, and the
  log names the exception. A throw from the plugin's own `init` or
  `activate` still does, since `clack-host` makes those calls
  (`docs/670-clap-throw-guard.md`).
- A single-component VST3 plugin is terminated once when it is removed, not
  twice.
- A VST3 plugin that fails to load partway, after it was initialised, is
  now disconnected and terminated before it is released, as a removed one
  is. Before, it was released still initialised, which a plugin that frees
  threads, files or a licence session in `terminate` could leak or crash
  on (#59).
- Plugins are told where the playhead is in time as well as in beats: VST3
  instruments get it in samples and CLAP instruments in seconds. Before, a plugin that reads either saw the
  playhead stuck at the start.

## [0.20.1] - 2026-12-04

### Changed

- The Keyboard tab is regrouped: Transport, Capture, Project, Edit, View,
  Arranger, Track, Clip and Markers for the commands, with the fixed keys
  split by context (arranger and clip navigation, take framing, arranger and
  clip mouse). Several labels are clearer, and the "not while playing notes"
  note is gone.
- `⌥←`/`⌥→` and `⇧⌥←`/`⇧⌥→` in the arranger step to the next bar line when
  there is no clip edge that way (past the last clip, before the first, on an
  empty track) instead of doing nothing. Before the first clip, `⌥←` now walks
  back a bar at a time instead of jumping to bar 1.
- With a marquee in the arranger, `←` puts the cursor on its start and `→` on
  its end, and `⌥←`/`⌥→` jump from that edge, whichever end the marquee was
  made from. They used to step from the cursor, often landing inside the
  marquee.

## [0.20.0] - 2026-12-03

### Added

- `Esc` on the performance lane drops the run so far and playback carries on:
  the next key starts a new one, so `/` keeps only what you play after it.

### Changed

- The arranger's cursor triangle, range arrows and marker flags all stand
  on the bottom of the ruler, just above the performance lane, instead of
  hanging in the middle of it. The cursor line and the playhead start there
  too.
- The clip view's window band is drawn in the same neutral tone as the
  arranger's loop band instead of the clip's colour, a take session's too.
- The selected performance lane's header is tinted more faintly, so its lit
  `Bar`/`½`/`Beat` and `Q` buttons stand out from it.
- The arranger overview's view box is quieter: lit fully only while the
  pointer is on the strip or dragging it, and barely when the whole
  arrangement is on screen.
- A clip captured with the stopped `/` into a gap too short for the whole
  phrase keeps the end of what you played instead of the beginning, so the
  last notes are in it.
- In the clip view, `[` and `]` (and the band's handles) always put the edge
  where you send it: past the other edge, or past the room before the next
  clip, the whole window moves there instead of stopping. A later stretch of
  a clip held short by the next clip is framed with one key. A take
  session's window moves the same way.
- A take session's window is never longer than what can land in the clip:
  a take longer than the clip has room for after its cursor opens with its
  end kept, and moving its edges keeps it that long at most, so the take no
  longer plays on in silence past the clip's end.

### Fixed

- In the clip view, a note that starts just before the clip's window and is
  still held at its start (played a hair early) is drawn lit from the start,
  with its velocity bar lit, since it plays from there. It used to be drawn
  dimmed as if it were silent. Likewise, the part of a note past the window's
  end, which is never heard, is now drawn dimmed.
- In the clip view, dragging a note with the mouse takes it past the window's
  edges and back, as the arrow keys do. The drag used to stop a note's start
  at either edge, and a resize stopped at them too.
- `⌘/Ctrl+D` on notes near the clip's end keeps every copy, drawn dimmed past
  the end as a ⌥-drag copy is, instead of dropping the ones that start past
  it and cutting the rest short there.
- `⌘/Ctrl+D` and `⇧⌘/Ctrl+D` in the arranger select the copy: the cursor
  moves to its start and the clip panel shows it, as after an ⌥-drag copy.
  The cursor used to stay on the original, and the clip panel said "No clip
  at the cursor".
- A note moved with the arrow keys through another note of the same pitch no
  longer takes that note's end with it. The piano roll kept drawing both notes
  as they were, but one of them played on, and merging the clip showed it
  stretched. Passing through a note now leaves it as it is. Stopping on its
  pitch shortens it, or replaces it when both start together, as a mouse drag
  does, and it comes back if you move on; once you select something else, the
  change stays. A press past the top or bottom of the pitch range, or below
  a tick's length, now does nothing, so the first press back moves the note.
  A project already affected keeps the stretched note.

## [0.19.0] - 2026-12-02

### Added

- The About tab shows Stev's logo, the robin, beside the name and version.

- A project saved by a newer version of Stev no longer opens in part, losing
  what this version doesn't know on the next save. Stev now says which version
  saved it and asks you to update. Unsaved changes a newer Stev left after a
  crash are kept as `recovery-<version>.json` beside the settings, never
  deleted or replaced, with how to get them back.

- Launch quantize on the performance lane can be turned off with the `Q` in
  the lane's gutter: a press while playing then jumps to its key at once
  instead of waiting for the next beat. `Space` still stops on the beat, and
  a marker recall still waits for it. Saved with the project; on by default.

### Changed

- The performance lane's `Bar` / `½` / `Beat` and `Q` are drawn as buttons
  like a track's S and M, spanning the width of the track headers' controls
  below, instead of plain text.
- The header's display sits centred under the window's title with the browser
  shown, the small readouts on the right share its captions' line, and the
  piano roll's `C` labels line up with the `VEL` / `PB` / `MW` / `SUS` labels
  under them.
- A track's name in its header is drawn a step softer than bright white, and
  an unnamed track's number in the same tone, so naming a track no longer
  makes it stand out.
- The header's readouts sit in one recessed display: BPM, meter, position and time
  each a small caption over its value, with thin dividers between. DSP load is now
  a small meter (the bar fills to the average, a tick marks the peak) beside the
  OVR and XRUN counts, all quieter, at the right next to the keyboard and `?`
  chips. Hovering over BPM or the meter underlines its value.
- The arranger overview draws its clips as solid blocks in their track colours
  instead of thin lines, and shows the part on screen as a lighter field
  rather than an outlined box. Clips that follow each other with no gap show
  a seam between them. With more than six tracks, neighbouring tracks share a
  row so the blocks stay readable.
- The accent line that marks which pane or panel has the keyboard is thinner,
  so it no longer competes with the arranger overview right under it.
- The header's display is a soft shade a little lighter than the header
  instead of near black, and the track headers' buttons, output chip, volume
  and pan bars and meters take the keyboard and `?` chips' gentler fill. The
  buttons, output chip and bars are square and edged with a dark groove,
  with a little more room between them.
- The arranger overview draws each clip as a thin line in its track colour
  and marks the part on screen with a light translucent box, the clips
  outside it dimmed, instead of shading everything outside it.
- The gap under the header is narrower (the gap between two track headers),
  and the accent line showing which pane has the keyboard sits just above
  the pane instead of half over its top edge.
- The arranger overview no longer draws the cursor or the playhead; the
  lanes right under it show both.
- Arranger clips have a fresher look: rounded corners, a quieter header with
  a thin line of the track colour along its top, and brighter, slightly
  thicker notes. The lowest notes now reach the bottom of the clip instead of
  floating a few pixels above it.

- Leaving the performance lane, or clicking the ruler or recalling a marker
  while performing, no longer loses what you played on it. Clicking a track
  (to put the cursor where the performance should go, say), the ruler or a
  marker keeps the performance as it was at that moment, and the footer says
  so. With the lane selected,
  press `/` to insert it at the cursor. It's kept until you play the next
  performance or start a new project.

- When a project can't be opened, or a crash's unsaved changes can't be
  restored, Stev says why in a dialog you close with OK, instead of a footer
  message that passes before you can read it.

## [0.18.0] - 2026-11-28

### Added

- Markers: up to nine numbered places in the song. `⌘1`–`⌘9` sets marker 1–9 at the arranger cursor (or moves it there), and `1`–`9` takes you back: stopped, the cursor moves to the marker; playing, playback jumps there on the beat, like a performance-lane key, and the cursor stays put. The markers show as numbered flags in a strip under the arranger's ruler, joined to it as one header with the bar and beat lines running through, and a click on one goes there too. A click in the strip away from the flags plays from there, as a click on the ruler does, so the two are one place to click. They are saved with the project, undoable, and move with Insert, Delete and Duplicate Time (a marker inside deleted time goes with it). Templates don't keep them.
- Markers can be edited in their strip: drag a flag to move the marker (on the grid), double-click it or press `⌘R` to name it (`2 Chorus`), and with a flag clicked, `Delete` removes it and `←`/`→` step to the next one. A click on a flag still goes there.
- An overview strip at the top of the arranger shows the whole song in miniature: every clip in its track's colour and the playhead, with a box around the part on screen. Drag the box sideways to scroll, drag up or down to zoom in or out, or click elsewhere on the strip to jump the view there. It only moves the view, never the cursor.
- The loop in the arranger can be dragged. Grab either end of the loop band at the bottom of the ruler to move that end, or grab the band in the middle to move the whole loop, keeping its length. It snaps to the grid, you hear the new loop as you drag, and it doesn't turn looping on or off. A click on the band without dragging still plays from there.
- The performance lane lights the keys your hand is on. Set your keyboard's size (25, 37, 49, 61 or 88 keys) in Settings → MIDI, and while the lane is armed the stretch of the lane your keyboard covers is tinted, and every key you press lands inside it. Leave your keyboard at its home octave: the tinted hand sits around the arranger cursor, within half an octave of its middle, and moves when you move the cursor. A key you hold lights once, in your hand's stretch, instead of on every copy of it on screen.
- With the performance lane selected, your keyboard's previous/next buttons (CC28 and CC29, `⇧` + octave down/up on an Arturia MicroLab) move your hand an octave down or up along the lane at once, before you play a note. The next cursor move puts it back around the cursor. With the lane not selected the buttons pass on to your plugin as before, and they are never recorded.

### Changed

- A performance-lane key pressed while playing now waits for the next beat and then starts from the key's start, so the same key always starts from the same place. Before, it jumped at once and started a little before or after the key, depending on how early or late you pressed. The beat still never breaks, the metronome stays steady and a captured performance stays on the grid. Recalling a marker while playing (`1`–`9`) waits for the beat the same way and starts exactly on the marker. A key pressed on the beat, or one that starts playback, still jumps at once.
- In the ruler, each numbered bar's line now runs up beside its number, so the number sits right against its bar line instead of floating beside a short tick. Bars left without a number when zoomed out keep the short tick.
- A new project (`⌘N`, or one from a template) starts at the zoom Stev opens with, instead of keeping the zoom of the project before it. Opening a saved project still keeps your zoom.
- The arranger and the clip view now leave a narrow strip of bare background at their right edge, matching the gap left of the arranger's grid: the ruler, the overview, the lanes and the lines between them all stop where the grid stops, rather than running on past it to the window edge.
- The buttons of the unsaved-changes prompt, the replace prompt and the crash-recovery question now act when you let go of the mouse, not when you press it. Move off the button before letting go and nothing happens, so a slip on **Don't Save** no longer throws away your changes. The button looks pressed while you hold it.
- When a running `/` with a marquee is refused because the marquee isn't inside the loop, the footer now names both: where the marquee is and where the loop is, so a leftover marquee, or one a little past the loop's edge, shows up at once.
- The performance lane reaches the whole song. Its keys used to stop at bar 18 at a beat a key (bar 68 at a bar); now they run on along the timeline, and your keyboard's keys sit around the arranger cursor, so a click in the lane puts your hand there. Only moving the cursor moves it; playing never does.
- The performance lane's keys are no longer named. Which note plays a key now depends on where your hand is, so a fixed name would often be wrong; the black keys show where the C's are, as on your keyboard.
- A press on the performance lane keeps the beat. While playing, a key now jumps to its bar or beat plus however far your press was from the nearest beat: press a little late and you cut in a little way into the bar, press a little early and the bar starts right on the beat you were aiming for. Before, each press restarted the beat wherever it fell, so the metronome jumped with every press and a captured performance drifted off the grid. Now the click stays steady to play against, and a capture's bar lines line up with the arrangement's. The press that starts playback still starts its key exactly.
- `Space` during a performance on the performance lane stops on the next beat instead of where you press it, so a performance you stop and then capture with `/` is whole beats long. Press `Space` again to stop at once.
- Knobs with no parameter assigned are drawn dimmer in the knob panel, so the ones that drive a parameter stand out. Pointing at, selecting or arming an empty knob shows it in full.
- The browser leaves a little space above each category (Recent, Projects, Templates, Clips, Plugins), so the groups are easier to tell apart.
- Quieter colours in two places: the piano keys' white keys are a mid-grey instead of near-white, so the notes stand out more than the keyboard beside them, and a track header's volume and pan bars are a softer shade of the track's colour, so the header column no longer competes with the clips.
- The performance lane's keys look like a keyboard: a slightly taller strip with the white keys unbroken and the black keys hanging from the top, where before the black keys disappeared into the lane and the strip read as a dashed line.

### Fixed

- Where two clips touch or sit a few pixels apart in the arranger, both edges can be dragged: the side of the seam the pointer is on picks the clip, as in Ableton. Before, the left clip's end always won.
- Turning a knob assigned to a parameter of some CLAP plugins (TAL's, and others built with JUCE's CLAP wrapper), or playing a clip that moves one, no longer crashes Stev. Stev now sends the parameter's handle the plugin asked for with every move.

## [0.17.0] - 2026-11-20

### Added

- `⌘L` works in the clip view: drag a span in the piano roll and press `⌘L` to loop just that stretch of the clip in the arranger, wherever the clip sits. The loop keeps the span's ends as you drew them, even off the arranger's grid. With no span `⌘L` turns looping on or off, as in the arranger. The loop stays where you put it when you go back to the arranger or open another clip.
- Step a running take back to an earlier pass. After `/` while looping, press `,` and the clip it just made holds the pass you played before instead, `,` again the one before that, and `.` steps forward again, so a great pass followed by a fumbled one isn't lost. The clip changes in place while the transport keeps running, and the footer says which pass it shows ("Pass 2 back of 5"). Passes you only listened through are skipped. It works for a take played into the selected clip too: each step puts the clip back as it was and lays the other pass in, so passes never pile up. It works until you make another edit; one ⌘Z still takes the whole take away.
- The piano roll's lower lane shows the sustain pedal: click `SUS` below `MW` left of the lane, or press `W`, which now cycles `VEL`, `PB`, `MW`, `SUS`. A press and a lift draw as steps, half-pedalling as played. A dot beside `SUS` means the clip has pedal data. Drag a span and press Delete to lift the pedal there, or ⌘A then Delete to clear it from the clip.
- The sustain pedal is recorded. Pedal while you play and `/` keeps it in the take, laid into the clip like the mod wheel: from your first press to the end of the window, replacing what the clip had there. Ride the pedal alone over a looping clip and `/` adds pedalling to a take you played dry. A pedal held down when you start the transport is kept. Values are kept as played, so a continuous pedal's half-pedalling survives.

- Drag a clip's edge with a marquee over several tracks and every clip in the marquee whose edge is at exactly the same place moves with it, as in Ableton: the ends (or starts) stay level, the drag stops where the tightest clip runs out of room, and it is one undo step. The marquee stays through the press and follows the edge you drag when its edge is on it. Without a marquee, or when the clip you grab isn't inside it, only that clip moves, as before.

- Keep what you play on the performance lane. Put the arranger cursor where the material should go, select the lane and play on it, then press `/`: what you just heard lands at the cursor as ordinary clips, each stretch you jumped to copied from the tracks it played on and laid end to end, and everything after the cursor moves along to make room. It takes the presses since you started playing (or since the last `/`); `⌘Z` takes it out again and closes the gap. The clips are plain clips: trim, split, move, transpose or repeat them as any other. The footer says how much landed and where, or that nothing played.

- `⇧⌘V` in the arranger is Paste Time: the same paste as `⌘V`, but it makes room instead of overwriting. Everything from the cursor on moves right by the length you copied, on every track, and the paste lands in the gap. It works after either copy, `⌘C` or `⇧⌘C`, and keeps the copy's empty bars, so what follows stays in place in the bar. A loop at or after the cursor moves along with it. One undo step.
- Choose how far each performance-lane key jumps: a bar, half a bar or a beat. Click `Bar`, `½` or `Beat` in the lane's gutter; the key strip redraws at the new width at once, and the next key you press jumps by it. Half a bar is offered only in meters where it lands on a beat (4/4, 6/8, not 3/4 or 7/8). The choice is saved with the project; a new project starts at a bar, and a project saved before the choice existed opens at a beat.
- The arranger's performance lane shows the keyboard that drives it: a thin strip of white and black keys along its bottom edge, each key lined up with where it jumps, from C3 at bar 1. The C's are named, and at a beat a key every key once you zoom in far enough; at a bar or half a bar a key only the C's, one name an octave. The strip is dimmer while the lane isn't armed; armed, a key you hold lights up.
- `⌥↑`/`⌥↓` in the arranger transpose every note in the clips a marquee covers whole, a semitone at a time, across all its tracks at once; `⇧⌥↑`/`⇧⌥↓` move them an octave. One undo step per press, and the marquee stays, so you press, listen in the loop and press again until an idea sits in key with the others. A marquee that cuts through a clip is refused, and so is a press that would take a note out of MIDI's range (nothing is clamped). The footer says what happened.

### Changed

- Tempos are shown and set to the hundredth of a BPM, as in a DAW: the BPM chip always shows two decimals (`117.35`) and takes them typed. Enter's tempo fit, `⌥=`/`⌥-` and tap tempo land on a hundredth, so the tempo shown is the tempo played. An audio export's folder name carries that tempo (`Sketch 117.35bpm 4-4 bar 1`), so stems line up with a DAW set to it for the whole song; before, the fit's tempo was shown rounded to a tenth and the stems drifted against the DAW's grid. The chip's drag still steps a whole BPM, or a tenth with `⇧`. The agent bridge's `set_tempo` takes hundredths too.

- Clips with sustain pedal data (imported or pasted, and now recorded ones) let go of the pedal on a stop, at the end of a clip, on a jump and at every loop wrap, so notes no longer ring on into the next pass. A seek into a pedalled stretch presses the pedal there. A project that holds CC64 may sound different: notes that used to ring past a stop or a wrap now end. A pedal you hold yourself is left alone. The agent bridge's `replace_clip_notes` with `clear_wheels` now clears the pedal too.

- In the arranger clip edges are snap targets beside the grid lines, as in Ableton: the pointer lands on whichever is nearer, an edge of a clip on the track under it or a grid line. The cursor line, a click, a marquee drag and `⇧`-click land exactly on an edge that is off the grid, so a gap of any length between clips can be selected and deleted with the mouse; dragging a clip's edge snaps to the edges of the clips beside it on the same track, and back to where it started.
- Delete Time now takes `⌘⌫`, the Mac's delete key with ⌘, as well as `⌘` with forward delete (fn+delete on a laptop), which was its only key before. Every delete in Stev now works with either delete key. The Keyboard tab names the keys as the Mac's keyboard does: `Delete` for the delete key, `Fwd Delete` for forward delete. If you bound `⌘⌫` to a command of your own, that binding stays and Delete Time keeps only `⌘` with forward delete: a key you bound now always beats a default a new version adds.
- While the performance lane is selected, playback never wraps at the loop end: `Space`, a ruler click and the lane's keys all play straight past it, and the loop shows dimmed. Select a track and it loops again. Before, a key let go before the loop end let playback wrap to the loop start.
- Each key on the performance lane now jumps a beat instead of a bar, the beat of the project's meter: in 4/4, C3 is bar 1, C♯3 bar 1 beat 2, E3 bar 2, C4 bar 4. The keyboard reaches 68 beats from C3 (17 bars of 4/4) instead of 68 bars.
- A click on the arranger's ruler now starts playback from that point and leaves the cursor and the marquee where they are, as Ableton's scrub area does. Audition a marqueed section from a bar or two before it, transpose, click again, without marqueeing it again. A click in the lanes still places the cursor.
- `⌥↑`/`⌥↓` no longer step the selected track in the arranger (they did as a side effect, the ⌥ ignored); plain `↑`/`↓` still do.

### Fixed

- A take captured into a clip no longer mangles a note it overlaps at the same pitch. Before, a captured note that started inside an earlier note was cut to a sliver and the earlier note stretched to the captured release; now the captured note keeps the length you played and the earlier one is trimmed where the captured note starts, as when you place notes in the piano roll (issue #35).
- Enter's tempo fit and `⌥=`/`⌥-` on a project's only clip no longer set a tempo outside 20–300 BPM, the range the BPM chip sets. A press that would is refused, the clip and the tempo stay as they were, and the footer says what tempo it would have set. Before, a few `⌥=` presses on a short clip could take the project past 300 BPM, and the chip snapped it back at the first touch (issue #42).

## [0.16.1] - 2026-11-15

### Changed

- The audio export (`⌘⇧R`) renders offline instead of playing the selection in real time. The files are the selection to the sample on any machine: before, a project too heavy to play cleanly came out a little short, its later bars off a DAW's grid. A project with headroom now exports faster than real time; one that overruns in playback takes longer than real time but comes out right. There is no sound while it runs (the audio device is closed for the export and reopens after), and MIDI Out tracks stay silent too. The result no longer mentions overruns, xruns or dropped samples: there are none to have. Plugins are switched to their offline mode for the export and back after it (VST3's offline process mode, CLAP's `render` extension), one at a time under a "Preparing export" panel, so a sample-streaming plugin waits for its samples instead of dropping notes; some plugins also render at a higher quality offline. A CLAP plugin that says it can only run in real time refuses the export, named in the footer.

## [0.16.0] - 2026-11-14

### Added

- With a marquee in the arranger, `/` captures into it instead of the loop. Playing over an 8-bar loop, marquee bars 3–4 and `/` commits what you played there as a 2-bar clip at bar 3; stopped, the clip is exactly the marquee's length at its start, the phrase start still found for you. Nothing you played is cut: the rest of the take stays in the clip for `[`/`]` or an edge drag to bring back. The footer says what was captured ("Captured bars 3–4 (marquee)"), and the marquee stays so you can capture into it again. `/` with a marquee outside the loop, or over a clip, does nothing and says why.
- Playing into a selected clip, `/` with a marquee punches in: only what you played inside the marquee lands, where you played it, a note held past its end cut there, the wheels you rode handing back to the clip's own at its end. The footer says what went in ("Inserted bars 3–4 (marquee)"); a marquee that misses the clip does nothing and says why. A marquee in the clip view's piano roll punches in the same way, the footer counting that view's bars. Stopped, `/` into a selected clip still opens the take session and ignores the marquee.
- Hold ⌥ while dragging a clip by its header, or a marquee selection, to drop a copy and leave the original where it was, as in Finder, Logic and Ableton. The pointer shows the copy cursor while ⌥ is held, and you can press or let go of ⌥ during the drag: the release decides. The copy overwrites what it lands on, stays selected so it can be ⌥-dragged again, and undoes in one step.
- The same in the clip view: hold ⌥ while dragging notes and a copy stays where they were. The copy appears and goes as you press and let go of ⌥, the dragged notes stay selected so they can be ⌥-dragged again, and undo takes it all out in one step.

- Settings has an Audio tab, the first tab and the one Settings opens on. Pick the output device (System default, which follows macOS, or a device of your own), the sample rate and the buffer size, and see what is running and its output latency, which is the number to dial the MIDI Out offset in by. A pick applies at once, after a short drop-out, and is kept for the next launch. Picking a rate sets the device to it, as a DAW does; until you pick one Stev runs at the device's rate and leaves it alone. A chosen device that isn't plugged in shows as not connected, Stev plays through the system default meanwhile, and switches back to it when it returns. A chosen device that won't open says so in the footer, and Stev plays through the system default. The tab is read-only while an audio export runs.
- Copy, cut and paste projects in the browser. Select a project and press ⌘C or ⌘X, then select a folder (or a project in it) and press ⌘V: a copy is copied there, a cut is moved. ⌥⌘V moves a copied project too, as in Finder. A name that's taken gets `_2`, so ⌘C then ⌘V in the same folder duplicates a project. Nothing moves until you paste: the cut project shows dimmed, and Esc cancels. A moved project stays in Recent, and if it's the open one, ⌘S saves it in its new folder and Save As starts there. Only projects copy and move, not folders, templates or clips.

### Changed

- **Breaking** for forks: the settings modal and its tabs moved into `src/view/display/settings/` (`settings_modal.rs` is now `settings/mod.rs`), and the text fields into `src/view/display/fields/` (`text_field.rs` is now `fields/mod.rs`, beside the BPM and meter chips and the track and browser renames). A fork that changed those files rebases its changes onto the new paths; nothing in the app behaves differently.
- **Breaking** for forks: the capture code moved into `src/core/sequencer/capture/` (`capture.rs` is now `capture/mod.rs`, beside `stopped_capture.rs`, `take_framing.rs`, `capture_fixture.rs`, and `window.rs` and `phrase_tokens.rs` from `region/`); `region/` is flattened (`region/mod.rs` is now `sequencer/region.rs`, `region/tempo.rs` is now `sequencer/tempo.rs`); and `src/shapes/clip_shape.rs` and `event_shape.rs` moved into `src/view/display/`. A fork that changed those files rebases its changes onto the new paths; nothing in the app behaves differently.
- Undo and redo never move the keyboard. Undoing the commit of the clip open in the clip view, or the add of the selected track from it, keeps the clip view (on no clip, or on the track taking its place) instead of going back to the arranger. A project that fails to open leaves the keyboard where it was too.

- ⇧⌘M (Insert an empty clip) with a marquee over several tracks puts an empty clip on each of them, as the other marquee commands act on every track in the marquee, and undoes in one step. As in Ableton, it does nothing if any of the clips would overlap a clip already there. Without a marquee it still puts one bar at the cursor on the selected track.

- Selecting the performance lane deselects the track. While the lane is selected there is no selected track, no clip in the clip view and no marquee, so the keys that act on the selected track (Delete on a marquee, a paste of clips copied from a marquee, `v`, the knobs, ⌥←/→) do nothing instead of acting on the track you left. ↓ goes to the first track and ↑ to the last. An undo that puts a track's selection back leaves the lane.

### Fixed

- A capture into a clip no longer mangles a note that overlaps one of the same pitch already there. A captured note starting while an earlier note of its pitch was still held cut short almost at once, and the earlier note stretched to the captured note's release. Now the earlier note ends where the captured one starts and the captured note keeps the length you played, as when you paste a note over another in the piano roll (#35).
- Fewer audio dropouts with several plugin tracks playing. A block could wait milliseconds for a helper thread to wake even after all its tracks were rendered, so it ran past its deadline with every track light. It no longer waits for a thread that hasn't started, and the overrun journal's lines now say how long a block waited for the others (`barrier`).
- Stev follows the audio output when it changes under it. Plugging in headphones or connecting AirPods (when macOS makes them the default), unplugging the interface Stev was playing through, or changing the device's sample rate in Audio MIDI Setup now moves Stev onto the device as it is now, after a short drop-out, and the footer says what happened ("Scarlett 2i2 disconnected; using MacBook Pro Speakers"). Once you've picked a sample rate in the Audio tab, a rate changed elsewhere is set back to yours, and the footer says so. The transport keeps running. Before, Stev kept the device and rate it started with for the whole session. After a rate change the plugins carry on at the new rate, keeping their sound and their open editors: a "Restarting audio" panel counts them through, and their tracks come back together. A plugin that can't is loaded again with its sound; if that fails too, its track stays silent and the footer says so. With no audio output at launch, Stev now starts silent and picks one up when it appears.
- Quitting asks to save when you changed a plugin's sound in its own window since the last save, by turning any control or by changing something the plugin flags as unsaved. Before, only a preset load or a control with a knob on it asked, and the change was lost on quit. A plugin that tells Stev nothing still can't be caught. The crash-recovery copy picks up these changes too, also with the editor still open.
- Undo puts back what you were looking at before the edit, and redo what you were looking at after it: the selected track, the clip in the clip view, the cursor and the marquee, even after you've moved on to another clip, track or bar. This covers every clip and note edit, an agent's writes included. Before, a delete's clips came back in the arranger while the clip view stayed empty or on the other clip; Delete Time, Duplicate Time, Duplicate Clips and a marquee move put the marquee back away from its cursor; the all-track cut (⇧⌘X) and Insert Silence put it back on the wrong tracks; and a redo picked its selection from wherever the cursor had gone, so a split's redo could select the wrong piece. Undoing a tempo, meter, track name, output or knob change leaves the view as it is, as in Ableton.

## [0.15.0] - 2026-11-08

### Added

- Crash recovery: if Stev crashes or is force-quit with unsaved changes, the next launch offers to restore them, with at most about 5 seconds lost. The project keeps its name, and the file on disk stays untouched until you save. A plugin's sound comes back as of its last preset load, knob turn or editor close; a change made with the editor still open is lost.

### Changed

- Save As and Save as template ask before replacing another project or template of the same name, with a Cancel / Replace prompt (titled REPLACE, Replace selected, so Enter, Enter replaces; Cancel or Esc goes back to the name). Before, a single Enter replaced it, with only a note under the field to warn.
- Deleting the open project, or the folder it's in, from the browser leaves it open as an untitled project with unsaved changes. ⌘S then asks where to save it, instead of quietly putting the deleted file or folder back.
- Save As always starts in the folder of the project you last opened or saved, or in Projects when that folder has been deleted, whether the browser is open or not. It no longer starts in the folder selected in the browser.
- Big projects stay on time while you work: the check for unsaved changes, the background crash-recovery copy and edits across many clips no longer copy or re-read every clip, so they don't make notes or the click late.
- Saving no longer holds up playback: the project is written in the background, so a big project's ⌘S doesn't make notes or the click late. Saving then quitting or opening another project waits for the save to finish first.
- Double-clicking the project that's already open in Finder, with unsaved changes, leaves it as it is instead of asking to save before reopening it from disk.
- Keys work from a plugin editor the way they do in a DAW: the plugin gets a key first, and what it doesn't use comes to Stev, so `/` captures and every other command works without clicking back. `⌘S`, `⇧⌘S` and `⌘N` always go to Stev. A plugin's text field keeps what's typed into it, now including Space, `0` and `v`.
- On a VST3 track, a live key and a clip note of the same pitch now double up where the plugin allows it, as in a DAW: neither cuts the other.
- CLAP plugins that accept native note events (Surge XT, Repro-5 and Repro-1 among them) now get them, with note ids, so clip and live notes of the same pitch can stay apart there too. Plugins that only take MIDI, such as Vital and the TAL synths, are unchanged.
- A transport stop, a jump or a loop wrap always ends the clip's sounding notes on plugin tracks, even a pitch you are holding on the keyboard. Your own note plays on if the plugin keeps the two apart, and ends with the clip's if not. Other live notes are untouched, as before.
- Linux and Windows support is off the roadmap. They still build in CI, and a port from someone who will use and maintain it is welcome (`CONTRIBUTING.md`, `docs/archive/260-porting.md`).

### Fixed

- Merge Clips (`⌘/Ctrl+J`) is much faster on large projects: merging a whole 100,000-event project took about 140 ms, and now takes about 26 ms. A take of 2,500 events merges in under a millisecond.
- Selecting a note while the clip plays that pitch no longer leaves notes stuck in VST3 plugins. Serum 2 held such a note until the transport stopped, and Kontakt 8 until muted in its own window.
- Muting a clip with the arranger marquee while it plays releases its sounding notes. They used to hang until the loop wrapped or the transport stopped.
- Muting a note with `M` in the clip view while it sounds releases it. It used to hang until the loop wrapped or the transport stopped.
- A CLAP plugin calling back to Stev from its audio thread can no longer make the audio wait on the UI, which could have caused a dropout.
- A crash, force-quit or full disk during a save can no longer damage the project: the new version is written beside it and only replaces it once it is complete. Templates too.

## [0.14.0] - 2026-11-05

### Added

- The knobs record. Turn a knob beside the clip view, or the same control in the plugin's own window, press `/`, and the movement lands in the clip like a wheel's: over the stretch you touched, with notes or on its own over a playing loop. It plays back to the plugin on its sample, the plugin's window and the knob follow, and turning the knob by hand during playback takes over until you let go. Each knob's lane draws what it recorded. Giving a knob another parameter takes its recorded moves along; removing a mapping or swapping the plugin deletes them, and Undo brings them back. A `.mid` export leaves them out.
- A knob on a stepped parameter, such as a switch or a mode selector, turns in the plugin's steps, so a take and its lane hold what you heard rather than the values in between.

### Changed

- The unsaved-changes prompt now reads `Save changes to "<project>" before closing?`.
- Loading a preset in a plugin's own window now counts as an unsaved change, so quitting asks whether to save it. It depends on the plugin telling Stev that its values changed.
- **Breaking**: the eight knobs beside the clip view now drive a parameter of the selected track's plugin instead of sending a MIDI CC. To pick one, right-click a knob (or tap it with two fingers) and turn the control you want in the plugin's own window; the label then shows the parameter's name (hover it for the full name). `Esc` stops assigning. Click a knob to select it, then press `Delete` to remove its mapping; Undo takes either back. Clearing what a knob recorded is the lane's: `⌘A`, then `Delete`. A knob shows where its parameter stands, also when you turn it in the plugin or load a preset there, and ⌘-click puts it back to the parameter's default. This works with VST3 and CLAP plugins; a MIDI Out track's panel says it has no plugin. Swapping a track's plugin clears its knobs (Undo brings them back). The CC knobs are gone: a project saved with them opens with its knobs unassigned, and the CC moves already recorded in its clips keep playing as plain MIDI, with no lane. A plugin that learned those CCs, as Serum 2 can, still follows them; to drive a parameter from a knob again, assign the knob.
- The pitch-bend, mod-wheel and knob lanes draw a recorded ride as a DAW draws automation, a straight line from move to move, rather than a staircase of small steps; a value held and then jumped still draws as a step. Only the drawing changed: playback sends exactly what was recorded.

## [0.13.0] - 2026-10-31

### Added

- Eight knobs beside the clip view send a MIDI CC each to the selected track's instrument or MIDI Out: drag one or scroll on it to turn it (⇧ for fine steps), ⌘-click it to turn it back to 0. Each track picks its own CC numbers, CC 14–21 to start with (Spire's macros listen on 14–17): double-click a knob's `CC` label to type another. A track keeps where its knobs were left, and sends them to its instrument when the project opens.
- Turning a knob is captured with `/` like the mod wheel: with notes, or alone over a playing loop into the lead clip, it replaces that knob's data over the stretch you touched, and the clip plays the knob where it stood before you turned it until the turn. Playback moves the knobs with their CCs, a knob you're dragging wins over the clip until you let go, and a stop leaves a knob's CC where it is.
- Each knob's CC has a lane in the piano roll: with a clip open, click a knob or its `CC` label to show it, or press `W`, which now cycles through the eight knobs after `MW`. A dot beside a label means the clip has data for that CC. Drag a span and press Delete to clear it (the value before the span holds across it), or ⌘A then Delete to clear the CC from the clip. Clicking a knob selects it, and Delete then clears that knob from the clip.

### Changed

- `V` shows and hides the selected track's plugin from the clip view and the knobs too, not only from the arranger.
- A running `/` into a clip is an overdub: everything in the last pass lands where you heard it, wherever the clip's cursor is. Before, anything played earlier in the loop than the clip's cursor was dropped.

### Fixed

- A click in the pitch-bend, mod-wheel or a knob's lane now moves the clip's cursor, as a click in the notes does, so `⌥Space` plays from there. It also drops the note selection, as clicking a knob does.
- After framing a take with `]` and fitting the tempo with Enter, the clip's cursor could be left just inside the clip's end instead of on it, so `⌥Space` played the last few ticks of the clip instead of from its start.

## [0.12.0] - 2026-10-30

### Added

- A `TIME` chip in the header, right of `POS`, shows the song position as clock time (`mm:ss:SSS`) at the project tempo.
- A pitch bend held when the transport starts is kept in the take, as a held mod wheel already was.
- Ride the mod wheel or pitch bend over a playing loop and `/` keeps it in the lead clip, with no notes played: the movement replaces that wheel's data over the span you touched.
- The piano roll's lower lane can show the clip's pitch bend or mod wheel instead of the velocities: click `VEL`, `PB` or `MW` left of it, or press `W` to cycle. A dot beside `PB` or `MW` means the clip has data for that wheel.
- In the pitch-bend and mod-wheel lanes, drag a span and press Delete to return it to rest, or press ⌘A then Delete to clear the wheel. Esc drops the span, then hands the keyboard back to the notes.
- A ⌘-drag on notes shows the velocity it is setting in the footer, or the range for a group, and holding ⌘ over a note turns the pointer into up-and-down arrows.

### Changed

- A take into a clip now replaces the clip's pitch-bend and mod-wheel data over the span you played, instead of mixing the two: each wheel you moved takes over from your first move to the end of the take, then hands back to the clip's old curve. A wheel you didn't touch is left as it was. A take session's bends run past the last note, so an ease-back played after it lands.

## [0.11.0] - 2026-10-29

### Added

- The piano roll's keys light up while you hold a note on a MIDI keyboard or the computer keys.
- A marquee in the piano roll leaves its time span marked, and `⌘D` then duplicates the selected notes one span length later, as Ableton does with a time selection: what sat at the span's start lands on its end, and pressing again lays the next copy after that. The clip cursor moves to each copy's span, so `⌥Space` plays from there. A click in the piano roll or `Esc` drops the span, and `⌘D` then copies right after the selection as before.
- A take can start on a chord you were already holding when you pressed play:
  `/` keeps the held notes on the start position, rolled as you pressed them
  (at most a quarter apart), held as long as you held them. A mod wheel off its
  rest carries in the same way.

### Changed

- The browser's Clips category starts collapsed at launch.
- The arranger's track headers are wider (129 → 160px), so plugin names in the
  output chip and longer track names fit before they are cut off.

### Fixed

- With the track headers focused, `⌘A` then Delete deleted the selected track
  instead of the clips `⌘A` had selected. A command that acts on the lanes
  (`⌘A`, ⌘Z, `/`, Split, …) now takes the keyboard back to them, as it already
  did from the browser.
- `/` while playing into a clip started with `⌥Space` could insert nothing:
  it kept the take from the arranger cursor, which `⌥Space` leaves behind, so
  notes played before it were dropped. It now keeps the take from the clip
  cursor, where `⌥Space` starts.

## [0.10.0] - 2026-10-29

### Added

- The browser's new RECENT category, first in the list, shows the ten
  projects opened or saved most recently from every folder. At launch it is
  selected, so ⌘O then Enter reopens the latest work. Its rows open and
  rename as project rows do, and Backspace takes a project off the list
  without touching the file.
- Experimental: an AI client such as Claude Desktop or Claude Code can now
  read and edit the open project through MCP: run
  `Stev.app/Contents/MacOS/stev --mcp` as its server and turn on Allow AI
  agents in Settings → AI, a tab of its own that says what the feature is
  and shows the command that adds Stev to Claude Code, copied with a click.
  It reads what
  you point at with the marquee (the tempo, the harmony bar by bar, the
  notes) and what you just played before you commit it, checks notes it
  means to write against the harmony, and can write new clips, replace a
  clip's notes and set the tempo.
  Stev snaps what it writes to the grid with the clip's swing and a little
  humanisation, never writes over a clip unless asked, and leaves the
  selection alone; each change is one undo step, named in the footer. Off by
  default; the connection is a socket only your user account can open. What
  it reads goes to your AI client's provider.

### Changed

- The browser no longer opens the current folder the first time it is shown
  with an untitled project, as at launch: every folder starts collapsed. A
  folder holding the open project still opens to show it.
- The browser's PLUGINS category starts collapsed; Right, Enter or a click
  opens it.

## [0.9.0] - 2026-10-28

### Added

- Clips can be deleted in the browser: Backspace on a clip, then Enter.
- Templates can be renamed (⌘R) and deleted (Backspace, then Enter) in the
  browser, as projects are. A deleted template goes to the Trash.
- Project templates: the browser's new TEMPLATES category lists the `.stev`
  files in `~/Documents/Stev/Templates/`, and Enter or a double-click opens
  one as a new, untitled project with no clips, as does double-clicking one in
  Finder. The template file itself is never changed.
- Save as template (⌘⌥S, or the `+` on the hovered TEMPLATES row) saves the
  open project's tracks, plugins, presets, names, colours and mix as a
  template, without its clips. The open project stays as it was.

### Changed

- Opening a project or template from the browser gives the keyboard to the
  arranger (⌘O goes back to the browser), and `/`, `[`, `]`, ⌘Z and the zoom
  keys pressed in the browser take the keyboard too. An Enter meant for the
  tempo fit after a capture no longer reopens the selected template.
- Deleting a project or clip in the browser moves it to the Trash on macOS,
  as deleting a folder already did, so it can be restored from Finder.
- New tracks start with the volume at −12 dB instead of 0 dB, in a new
  project and when a track is added, so four loud plugin presets no longer
  sum past full scale. ⌘-clicking a track's volume bar resets it to −12 dB
  too. Projects saved earlier open at the volumes they were saved with.

## [0.8.2] - 2026-10-28

### Fixed

- Hiding Stev (⌘H) no longer closes the open plugin editors. Every editor
  was destroyed while the app was hidden, so none came back with it, and a
  plugin that minds its GUI being torn down off screen could crash Stev.
- A take whose first note or chord comes a hair before the loop wraps now
  commits as the new pass, with that note on bar 1. It used to bring the
  whole previous pass along with the early note placed on top, cut a chord
  rolled across the wrap in two, and shorten an early note held into bar 1.

## [0.8.1] - 2026-10-27

### Changed

- The unsaved-changes prompt is shorter: it asks "Save the changes to
  <name>?" without saying what comes next, and drops its key hints. `D` and
  ⌘D no longer mean Don't Save; choose it with ←/→ and Enter, or click it.

### Fixed

- A command for the arranger or the clip view pressed while the browser has
  the keyboard (⌘A, ⌘D, ...) now moves the keyboard to that pane. ⌘A used to
  select every clip but leave the keyboard in the browser, so the Delete
  after it offered to delete the selected file instead of the clips. Space
  and the other global keys still leave the keyboard in the browser; ⌘O
  brings it back.
- Framing a take after a stopped `/` into a clip, the start can be moved up to
  the first note of a phrase shorter than a beat. It used to stop a beat
  before the end, so earlier notes came along or the phrase landed late by
  the gap before its first note.
- Saving while framing a take now works: the project is saved without the
  take, which stays open. It used to be refused with only a footer line,
  after Save As had already closed, so the file was missing until the next
  ⌘S.
- A Save As that fails no longer names the project: the next ⌘S opens Save
  As again instead of saving quietly under the name that failed.
- Save As and the unsaved-changes prompt keep the mouse to themselves, as
  Settings does: moving, scrolling or dragging over them no longer reaches
  the arranger or clip view underneath.
- Save As's folder list scrolls with the trackpad or mouse wheel.

### Removed

- Live recording on `R`. Capture covers it: everything you play is kept, and
  `/` commits it (while playing, the last pass from the cursor). `R` is now
  unbound, and a rebinding of it in `settings.json` is dropped.

## [0.8.0] - 2026-10-26

### Added

- Pointing at a control that has a shortcut shows the shortcut in the footer:
  the browser panel toggle, the browser's new-folder `+`, the header's piano
  and `?` chips, the arranger's add-track row and the output menu's Rename.
  In Save As, pointing at the `+` shows its shortcut in the dialog. A
  rebound shortcut shows as rebound.

### Changed

- Deleting a project or folder in the browser asks in the footer, where the
  whole question shows however narrow the panel is, in the footer's plain
  colour rather than red; the row keeps its name.
- ⌘O pressed again while the browser panel has the keyboard hides the panel.

## [0.7.0] - 2026-10-26

### Added

- Project folders can be made, renamed and deleted in the browser. ⌘⇧N (or the
  `+` that shows on the Projects row under the pointer) opens a name field for
  a new folder; nothing is made until Enter, and Esc makes nothing. ⌘R renames
  a folder as it renames a project. Backspace, then Enter, deletes a folder
  with its projects, moving it to the Trash; the prompt says how many projects
  go with it. Deleting the folder of the open project leaves the project open,
  and ⌘S saves it back, as after deleting the open project itself.
- Save As can save into a new folder: the `+` beside "Save in" (or ⌘⇧N) turns
  the box into a field for the folder's name; Enter chooses it, Esc goes back,
  and Tab moves between it and the project name. Without the field, Tab goes
  name → "Save in" → `+` (⇧Tab back); ↑/↓ and Space work the dropdown only
  while it has the keyboard, and Enter or Space presses the `+`.
  The folder is made when the project is saved, so cancelling Save As leaves
  nothing behind.

### Changed

- The settings modal's tabs are evenly spaced: each tab is as wide as its
  label, with the same gap before the next.
- The Keyboard tab's search field drops its accent edge while the list has the
  keyboard, so the edge always marks where typing goes.
- Save As now has a "Save in" dropdown to choose the folder the project goes
  in. It starts at the folder selected in the browser (or the one holding the
  selected project) while the browser is shown, else the open project's folder.
  Enter on a browser folder now only expands or collapses it; it no longer
  silently changes where new projects are saved.
- The browser's selected row is now plainly visible: a stronger accent fill
  while the browser has the keyboard, a grey fill otherwise. The open project
  and its folder are marked with a dot just before the project's icon or the
  folder's arrow instead of a bar at the panel's edge, which looked like the
  selection.

## [0.6.0] - 2026-10-25

### Added

- A downloadable macOS app: each release from this one on carries
  `Stev-x.y.z-macos-universal.zip` (and its SHA-256), built by CI from the
  release's tag. It is unsigned, so the first launch needs System Settings →
  Privacy & Security → **Open Anyway**; the README's Download section has the
  steps. It is universal, but only tested on Intel so far.
- An **About** tab in Settings: the version, the licence, links to
  stevmidi.com and the repository, and the VST Compatible logo. On macOS it
  has **Check for updates**, which asks GitHub for the latest release when
  pressed (never on its own).
- The macOS app menu's **About Stev** opens the About tab, and it gains
  **Check for Updates…** and **Settings…** (`⌘,`).
- On macOS, double-clicking a `.stev` project in Finder, or dropping one on
  Stev's Dock icon, opens it (asking first if the open project has unsaved
  changes). A project from outside `Documents/Stev/Projects` is copied into
  it first; the original is left alone.
- A log file, `stev.log` in `~/Library/Logs/stev/`, with the previous run
  kept as `stev.1.log`. It records what a bug report needs, such as a plugin
  that won't load or a MIDI port that won't connect, and any crash. Settings
  → About → **Show log in Finder** shows it.

### Changed

- **Breaking** for forks: the `dprintln!` macro is gone. Stev logs through
  the `log` crate's macros (`debug!` for what `dprintln!` printed), and the
  `AGENTS.md` ground rule says so; `docs/080-conventions.md` § Logging has
  the levels.

### Fixed

- The Dock shows Stev's own icon while the app runs, not egui's default
  icon.
- Scanning VST3 plugins no longer flashes a second Stev icon in the Dock
  when a plugin (such as Kontakt 8) starts its own user interface toolkit
  while it is scanned.
- The clip view's ruler numbers bar 1 from the clip's window start, with the
  material before it counting down from 0. A captured clip showed bar
  numbers in the hundreds or thousands the longer a session ran.
- Enter's tempo fit while playing keeps playback in phase: the playhead moves
  with the retimed notes, so the clip plays on seamlessly instead of jumping
  to another point of the take until the next loop wrap. The same goes for
  `⌥=`/`⌥-` on a project's only clip, and for undoing or redoing either.
- The metronome no longer double-clicks when a tempo fit while playing
  switches it to the new tempo's beats.

## [0.5.0] - 2026-10-21

### Added

- **Rebind the commands in Settings → Keyboard (`?`).** Select a command
  and press Enter, or click its keys, then press the new key: it becomes
  the command's only key. A key another command has asks for a second
  press, and that command is left unbound (shown in red) until it gets a
  new one. Backspace unbinds the selected command, `⌘Backspace` puts its
  default keys back, and Reset all at the foot of the tab puts back every
  one. A dot marks a command off its defaults. Keys that can't be commands
  are refused with the reason in the footer: the clipboard, the system's
  `⌘Q` / `⌘H` / `⌘M`, `⌘,` and `?`, save and new project, and the arrows,
  Tab, Enter and Esc. Changes are saved at once in `settings.json`, only
  the ones you made, so a later version's new defaults still reach every
  command you never touched. A row whose key the computer keyboard plays
  while it is on says so. The search field and the list take turns at the
  keyboard: ↓, Enter or Tab moves into the list, and ↑ on the first row,
  ⇧Tab or a click on the field moves back; nothing is typed into the
  search while the list has it.

### Changed

- **`⇧Tab` steps back through the rows of Settings → MIDI**; it used to
  step forward, like `Tab`.
- **Commands go through one keymap** (`src/core/keymap.rs`), the groundwork
  for rebinding them in Settings (`docs/archive/320-keyboard-shortcuts.md`). The
  default keys are unchanged, but a key now needs its exact modifiers: a
  stray one that used to be ignored is a different chord, so `⌘\`, `⇧Space`
  or `⌘⌫` (carve) no longer do anything. Layouts that type `\`, `/`, `[`,
  `]` or `+` with Shift, ⌥ or AltGr still reach them. While a plugin window
  has the keyboard, `.` now reaches the plugin; it was reserved for a Stop it
  hasn't been bound to for a long time.
- **The track header has a little more room at the top and bottom**, so the
  track name no longer sits against the lane's top edge. The shortest lane
  grows from 72 to 76 points to keep the whole header in it. Each track
  meter now sits the same distance from its lane's top and bottom edges in
  every lane, and so does each clip; both used to vary by a pixel or two
  from track to track.
- **Text fields leave room around the blinking caret.** The track rename
  field (`⌘R`) and the header's BPM and meter fields were barely taller
  than their text, so the caret ran their full height or past it; they now
  grow a little past the row or chip they open over, with the text where
  it was.

### Removed

- **The `?` help overlay is gone; `?` opens Settings → Keyboard instead.**
  The new tab lists every command with its keys, then the keys that aren't
  commands (the arrows, Enter and Esc, the clipboard, the mouse, the
  browser, the computer keyboard), with a search field that filters as you
  type ("loop", or "cmd+l"). The header's `?` chip opens it too.
- **`⇧F5` / `⇧F6` no longer step the colour theme.** Pick it in Settings →
  Appearance (`⌘,`).

### Fixed

- **Pressing ⌘, ⇧, ⌥ or ⌃ on its own no longer counts as a key press.** It
  closed a track's output menu, for one.
- **Keys typed with Shift no longer stop responding.** Letting go of Shift
  before the key itself (`?` typed as `⇧/`, `+` as `⇧=`, a Nordic `/` as
  `⇧7`) made the next few presses of it do nothing.
- **Text fields centre their text and caret**, and a field's hint (the
  track number in an unnamed track's rename field) is drawn in the field's
  own font, so an empty field's caret sits where a typed one does. Save As's
  name field is taller, so its caret no longer touches the field's edges.

## [0.4.0] - 2026-10-20

### Added

- **Export to audio (macOS).** `⌘⇧R` exports the arranger's time selection
  as WAV files: one per audible plugin track, at unity gain and centred, plus
  `Mix.wav`, all 32-bit float at the device rate and all the same length, in
  a new folder inside `Stev/Exports` named with the project, tempo, meter and
  start bar. The selection plays through once in real time; leave room in it
  for any tail you want. The click is never in the export. While it runs the
  footer shows how far it has got, `Esc` cancels it and removes its folder,
  and everything else waits ("Finish or cancel the export first"); the
  keyboard plays no plugin. The result warns when samples were dropped, the
  one glitch that damages the files, and notes any overrun or xrun in what
  you heard (the files take the samples before the device, so those don't
  reach them). An export whose audio device
  changes or goes away stops and says so.
- **Track meters.** A thin stereo meter runs down the right of each track
  header. On a plugin track (macOS) it shows the track's audio after its
  fader, pan and mute: the peak in a dim bar, the RMS level in a brighter one
  in front of it, and a peak-hold line that turns red when the track goes
  over 0 dBFS; the scale runs to +6 dB, with 0 dBFS marked a little below
  the top. On a MIDI Out track a single centred bar jumps to the velocity
  of each note the track sends, from a clip or from the keyboard on the
  selected track, and falls back; a muted or non-soloed track, or a muted note, leaves it empty.
  The meter grows with the lane, and the track header is 5 pixels wider to
  make room. The header's controls now sit at the top of the lane instead of
  centred, with the same small margin above the name and at both ends of the
  meter.

## [0.3.1] - 2026-10-14

### Changed

- **Changing a track's output can be undone.** Putting a plugin on a track,
  replacing one, removing one from the output menu and picking a MIDI channel
  are each one undo step. Undoing a replacement brings the old plugin back
  with its preset as it was, not as of the last save. A note sounding when
  the output changes is released on the output it leaves, so nothing hangs.
- **One clock timer on every platform.** The clock thread now waits for
  absolute deadlines with plain `Instant`s everywhere, replacing the
  macOS-only `mach_absolute_time` loop and the drifting sleep loop Linux and
  Windows used. Same timing on macOS; Linux and Windows should tick more
  steadily (unmeasured).

### Fixed

- **Quitting from the Dock or by logging out asks about unsaved changes.**
  Before, only ⌘Q and the window's close button did; the Dock's Quit and a
  logout, restart or shutdown quit at once and lost unsaved changes. A
  logout, restart or shutdown is now cancelled while Stev asks, even when
  nothing is unsaved, so you log out again once Stev has quit
  (`docs/060-persistence.md` § Unsaved changes).
- **MIDI Out notes leave on time.** Clip notes bound for external gear used
  to go out up to ~1.3 ms late, at random, even on an idle Mac. The output
  thread now times the last 2 ms before each note itself, so they're now
  within about 10 µs (`docs/160-midi-out-offset.md`).
- **Timing holds up on a busy machine.** The clock and MIDI Out threads now
  ask for real-time priority (macOS's time-constraint policy; best effort on
  Linux and Windows, unmeasured there). With every core of an Intel Mac busy,
  clock firings went from up to ~7 ms apart to within ~20 µs of 1 ms, and
  MIDI Out notes from up to ~4.5 ms late to under 20 µs.
- **Plugin rendering threads join the audio device's workgroup on macOS.**
  The threads that render plugins alongside the audio callback now tell macOS
  they share its deadline, which on Apple Silicon should keep them off the
  slower efficiency cores (untested there; neutral on Intel). The overrun
  journal's session line (`~/Library/Logs/stev/audio-overruns.log`) now says
  how many of them joined.

## [0.3.0] - 2026-10-13

### Added

- **Frame a take before it goes into a clip.** With the transport stopped,
  `\` (or `/`) into an existing clip no longer drops the detected phrase in
  at once: the clip view opens the take, and you choose which notes go in by
  moving its start and end like any clip's, with `[`/`]` or the band in the
  timeline strip. Notes come along whole by where they start (one played just
  ahead of the start too), and keep their timing against the grid. The clip
  you're inserting into already holds the chosen notes at its cursor, so you
  can loop the section and hear the take in place while you choose. Enter
  inserts it as one undo step; Esc (or ⌘Z, or leaving the clip view) cancels
  and keeps the take, so `\` opens it again. Other edits wait until you
  finish, and the footer says a take is open.
- **Drag a clip's start and end in the clip view.** The timeline strip above
  the piano roll shows the clip's window as a band in the clip's colour; drag
  either end of it to move the start or the end, snapped to the visible grid.
  The start works like `[`, the end like `]`. The band shows where the edge
  will land while you drag, and the change is made when you let go, as one
  undo step; Esc cancels the drag. While the project has one clip the loop
  follows.
- **Play notes on the computer keyboard.** ⌘K (Ctrl+K on Windows and Linux),
  or the piano chip at the right of the header, turns the letter keys into a
  piano for a machine with no MIDI keyboard: `A` `S` `D` `F` `G` `H` `J` `K`
  `L` are the white keys from C3, `W` `E` `T` `Y` `U` `O` `P` the black keys
  between them, `Z`/`X` move an octave down/up and `C`/`V` the velocity.
  The notes go wherever a MIDI keyboard's would — thru to MIDI Out and the
  armed track's plugin, the stopped `/` capture, live recording and the
  performance lane. While it is on, those keys play notes rather than their
  usual bindings (`K` no longer toggles the metronome, `T` no longer taps the
  tempo, `Z`/`X` no longer zoom); every chord with ⌘/Ctrl and every other key
  still works. The header chip lights up while it is on.
- **Icons in the browser.** Each row shows what it is at a glance: a folder
  (open while expanded), a project, a MIDI clip or a plugin.
- **Hover highlight in the browser.** The row under the pointer gets a faint
  background as the pointer moves through the list.
- **A button that shows and hides the browser.** A sidebar icon at the left
  end of the footer does what ⌘⌥B does. It stays in the same place whether
  the browser is open or not, and fills in while it is open.
- **Arrow keys in the unsaved-changes prompt.** ← and → move between Cancel,
  Don't Save and Save, and Enter presses the selected button (Save to start
  with).
- **Progress while a project opens.** Opening a project with plugins on its
  tracks shows a panel naming the plugin it is loading, how many are left
  ("3 of 8") and a progress bar, instead of a frozen window. The open project
  stays on screen, untouched, until the new one replaces it whole once every
  plugin is in. Input waits until then. A plugin the background scan hasn't
  found yet is waited for rather than skipped as not installed.
- **Tab moves the keyboard between the arranger and the clip view.** With
  the clip panel docked, Tab hands the keyboard to the other pane and leaves
  the layout alone, like a click in it. With the panel hidden or maximized it
  does what Shift+Tab does, since the other pane isn't on screen. With the
  browser panel focused, Tab hands the keyboard back to the pane you were in.
- **A Clips folder.** Exported clips (⌘⇧E) now go to one `Clips` folder
  beside the project folders, and the browser lists them under a CLIPS
  category of their own instead of mixed in with each folder's projects.
  `.mid` files exported before this stay where they are and no longer show
  in the browser. Move them into `Clips` to get them back.
- **The browser panel can be made wider.** Drag its right edge. The width is
  remembered between sessions.
- **The browser shows when it has the keyboard.** The accent edge that marks
  the focused pane now moves to the top of the browser panel while it has
  the keyboard, so only one edge is ever lit.

### Changed

- **The stopped `\` into a clip inserts the whole last phrase.** It used to
  insert at most the phrase's last bar, and closed the last note a tick early.
  Now `\` then Enter inserts every note of the detected phrase, each one
  whole; a note that runs past the clip's end is still cut there.
- **`]` in the clip view ends the clip exactly at the cursor.** With more than
  one clip in the project it used to round up to the next bar line; now it
  works like `[`, whatever the number of clips, and still stops at the next
  clip.
- **A new interface font, IBM Plex Sans.** It replaces egui's Ubuntu Light,
  which read too thin, across the whole app, and is drawn the way macOS draws
  text, so it looks as it does in Zed. Its licence is in
  `THIRD-PARTY-NOTICES.md`. The header's values are smaller, and the
  browser's text is a point larger, on taller rows.
- **More room in the browser.** The BROWSER heading is gone, so the list
  starts at the top of the window.
- **The footer runs under the browser panel.** The status bar now spans the
  whole window width and the browser panel stops above it, so the footer and
  its messages stay put when the panel shows or hides.

### Fixed

- **Moving a clip's start while it plays is heard at once.** It used to play
  the rest of that pass from the old point of the take, cut short, until the
  loop came round. The clip now switches to its new start straight away,
  without moving the playhead.
- **A clip's start can go back to the bar it began on.** After moving a clip's
  start past the silence before its first note, in the clip view, it couldn't
  be moved back to that bar line other than by undoing: the cursor and the
  start stopped at the first note. They now reach the bar line at or before
  the first note.
- **Text keeps its weight when macOS is in light mode.** Stev followed the
  system appearance for how it draws text, so in light mode its dark themes
  drew all text noticeably thinner. It now follows Stev's own theme, as do
  the text fields' cursor and selection colours and the window's title bar,
  which stays dark.
- **The browser scrolls smoothly.** Trackpad and wheel scrolling over the
  browser moves the list by the exact amount, like the arranger and clip view,
  instead of jumping a whole row at a time and dropping slow two-finger
  scrolls.

## [0.2.0] - 2026-10-10

### Added

- **Time signature.** A `METER` chip beside the BPM chip in the header:
  double-click it and type a meter (`3/4`, `6/8`, `7/8` …, 1–16 beats over 4
  or 8), Enter to set it. One meter per project, undoable. The bar lines, the
  grid, the ruler, the position readout, the click (every counted beat,
  strong on the downbeat), capture's whole-bar windows, the plugin transport
  and exported MIDI files all follow it. Changing it moves no notes, clips or
  loop region, so they may stop sitting on bar lines. The tempo stays quarter
  notes per minute in every meter.
- Project files gain a `meter` field. Files without one open in 4/4; Stev
  0.1.0 opens a newer file with it and ignores it, playing it in 4/4.
- **Rename files in the browser.** ⌘R on a project or `.mid` row opens a
  name field over it: Enter renames the file, Esc cancels. A name that is
  already taken is refused. Renaming the open project makes ⌘S save under
  the new name.

### Fixed

- **The browser shows what you just saved.** A save, Save As or clip export
  while the browser panel is open now re-reads it, so the new project or
  `.mid` appears without hiding and reopening the panel.
- **The DSP chip keeps updating while stopped.** It used to freeze until
  the mouse or a key moved; it now refreshes four times a second, so the load
  from plugins played live stays visible.
- **The header chips no longer shift about.** The BPM, meter, position
  and DSP chips each keep a fixed width as their numbers change, so the row
  stays put instead of moving with every tick of the position readout.
- **Omnisphere's first note could come out distorted.** After the first
  Omnisphere load in a session, the first key played came with a short
  high-pitched burst over the sound. A silent VST3 instrument is now still
  called about ten times a second at 48 kHz, so work it does in the background keeps
  moving instead of piling up for the next note.
- **Closing a plugin editor with its close button hid it before the plugin
  had finished.** A plugin that takes a while to close its interface, such as
  Kontakt, left Stev frozen for seconds with no window and no sign why. The
  window now stays up, with the busy cursor, until the plugin is done, as it
  already did when closing with `v`.
- **A VST3 editor showed only part of its interface when it opened.**
  Kontakt with a wide instrument such as Lunaris 2 stayed cut off until the
  mouse reached the window's right edge, and resizing the editor made its
  scrolling jitter. Stev now tells the plugin its new size immediately, as
  VST3 requires.
- **The click's downbeat drifted on a loop that isn't whole bars.** With a
  2½-bar loop the strong click landed off the bar line on every other pass,
  and starting playback could put the click off the beat. The click now
  counts from the playhead while playing.
- **The main window went black with a Native Instruments plugin loaded.**
  Kontakt 8, FM8 and other plugins whose editors draw with OpenGL left their
  own drawing context active, and Stev kept painting into it: the window
  flickered or went black and seemed frozen (⌘Q's save prompt opened unseen).
  Stev now takes its drawing context back every frame.
- **Quitting with a Native Instruments plugin loaded crashed.** With Kontakt 8
  or FM8 on a track, every quit ended in a segfault inside the plugin's own
  Qt shutdown code. Stev now exits without running loaded plugins' static
  teardown code.

## [0.1.0] - 2026-10-09

The first public release. Stev is a capture-first MIDI sequencer for macOS:
play freely, and keep what you just played.

### Added

- **Capture without a record button.** Stev keeps listening to the MIDI input.
  `\` (or `/`) turns what you just played into a clip, from the arranger or
  the clip view: stopped, it finds the phrase you played; running, it keeps the
  last loop pass. With the cursor on a clip, the capture goes into that clip. `[` and `]` move a clip's edges,
  and `Enter` fits the tempo to the project's first clip.
- **Live recording** onto a track with `R`, alongside capture.
- **An arranger** with up to 16 tracks: add, remove and rename tracks, a colour
  per track, volume, pan, mute and solo, a loop region, zoom, and a marquee for
  range edits: split, delete, delete time, insert silence, duplicate, move,
  merge clips, and mute a range.
- **A clip panel** docked under the arranger, with a piano roll: select,
  move, resize, transpose, nudge, mute, delete, copy, cut, paste and duplicate
  notes, change velocity (⌘-drag), and quantize with swing detection.
- **Pitch bend and mod wheel** recorded with the notes.
- **Undo and redo** for every edit, capture included.
- **Instrument plugins on macOS**: a CLAP or VST® 3 instrument per track,
  with its editor and its state saved in the project.
- **MIDI Out** to a DAW or hardware, a channel per track, with an output offset
  to line external gear up with the plugins and the click, and a virtual
  `Virtual: Stev` port on macOS and Linux.
- **A browser panel** for projects, `.mid` files and plugins.
- **MIDI files, one clip at a time**: export a clip to a `.mid`, and import a
  `.mid` as a clip by dragging it in from the browser or the file manager.
- **Projects** saved as `.stev` files in `~/Documents/Stev`, with names and a
  prompt before losing unsaved changes.
- **Tempo** typed, dragged or tapped (`T`), and a built-in metronome (`K`)
  that also clicks while the transport is stopped.
- **A performance lane** above the tracks that turns the MIDI keyboard into
  bar-jump triggers while playing live.
- **Settings** (`⌘,`) for MIDI ports and appearance, and a keyboard help
  overlay (`?`).

### Platforms

Developed and tested on macOS. Linux and Windows build and pass the tests in
CI but are untested, and have MIDI Out only: no plugin host
(`docs/archive/260-porting.md`).

---

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/vst/VST_Compatible_Logo_Steinberg_negative.svg">
  <img src="docs/images/vst/VST_Compatible_Logo_Steinberg.svg" alt="VST Compatible" width="116">
</picture>

VST is a registered trademark of Steinberg Media Technologies GmbH.
