# Arranger Performance Lane

A reserved row in the arranger, above track 1, that arms the physical MIDI keyboard
for jump triggering (a bar, half a bar or a beat a key) instead of normal note
capture. Played live; `/` renders what was played into ordinary clips at the
arranger cursor (`archive/520-performance-capture.md`). Saved: the key length and
launch quantize, nothing else. Key files:
`src/models/performance_lane.rs`, `src/core/sequencer/performance_lane.rs`,
`src/core/event_handlers/performance_lane_handler.rs`,
`src/view/display/rendering/arranger.rs`.

## Scope

- **Played live, kept as material** — a note pressed on the physical keyboard
  jumps the transport to that note's key and plays from there; releasing it
  leaves playback running (deliberately — a release doesn't stop the
  transport, so a performer flowing between bars gets no awkward pause; they
  stop playback themselves when done). **The scope changed deliberately on
  2026-11-18, revised 2026-11-19** (`archive/520-performance-capture.md` § A
  deliberate change): an earlier iteration recorded its triggers as lane data
  shown on the timeline, and that was removed on purpose; what came back is
  different, a capture that leaves ordinary clips on the tracks and nothing on
  the lane. No trigger is drawn on the lane or saved: the lane keeps its
  **run** (the presses since playback started, in memory), and `/` renders it
  from the arrangement and inserts the result at the arranger cursor, one
  undoable edit. `ProjectData` (`060`) carries two performance-lane fields,
  the key length (`performance_lane_key_length`) and launch quantize
  (`performance_lane_launch_quantize`). Don't add trigger data,
  stored performances or per-trigger drawing to the lane (a first design kept
  performances on eight pads, with a piano roll and a replay; it was removed
  because a stored path drifts with the arrangement, `520` § Why the pads
  went).
- `PerformanceLane` (`models/performance_lane.rs`) holds the **run**
  (`520` decision 2): the presses since the one that started the transport
  (or since the last `/`), each stamped with the run's own clock, the ticks
  playback has advanced since its first press (`PerformanceLane::advance`,
  called from `play_tick` before the transport moves). Monophonic, the latest
  press wins; two on one tick keep the last. Playback anywhere but where the
  presses left it (a ruler click, a marker recall, `Space` from the cursor)
  ends the run there, as leaving the lane does, and both keep it for `/`
  (§ Arming / selection, the kept take).
  `/` takes it (`take_run` → a `Take`: a stretch per press from where it jumped,
  lasting until the next press, the last until the capture), the stretches
  of the arrangement it played (`520` decision 1). Each press keeps its
  jump target, so a key length or meter changed in the middle of a run
  renders what was heard. The keys run on along the timeline from bar 1,
  key 0 a C (`key_pitch_class`), with no names and no octave of their own:
  which note plays a key depends on where the hand is. A press,
  running or stopped, jumps by **the player's hand** (`Hand`,
  `archive/570-lane-octave-buttons.md`): the notes the keyboard sends at its home
  octave (`KeybedSize::home_low`: 36–84 on a 49-key keybed, 48–72 on 25;
  the keyboard's own octave is assumed at home) laid unbroken along the
  timeline from a C, note `n` on key `n + shift`. **Placed by whole octaves
  around the arranger cursor** (`Hand::around`): the octave putting its middle
  key nearest the cursor, so the cursor is always within half an octave of
  it; a tie at half an octave the octave ahead; never before bar 1 (a
  placement whose lowest key would fall before it takes the octave up). **The
  keyboard's previous/next buttons** (CC28/CC29, `config::LANE_OCTAVE_DOWN_CC`
  / `LANE_OCTAVE_UP_CC`; the MicroLab's `⇧` + octave) move it an octave down
  or up from where it is (`Hand::moved`; down refused at bar 1), until the
  next placement. The sequencer owns it (`Sequencer::place_performance_lane_hand`,
  `move_performance_lane_hand`) and publishes it in
  `SharedAtomics::performance_lane_hand` (one `AtomicU32`), which the press
  handler and the view read. It is placed at every cursor move
  (`Sequencer::set_cursor_tick`, and the transport handler's `MoveCursor` /
  `SetCursorAndSelectClip`, a click on the cursor's own spot too), a meter,
  key length or keybed size change (`SequencerCommand::SetKeybedSize`), and
  when the lane is selected; the playhead never moves it, so a performance
  keeps its mapping while the cursor stays put. Not saved. A note outside
  the home notes jumps too (`Hand::key_index`, past the lit hand's edge), a
  key before bar 1 doing nothing. Running, the jump waits for the next beat
  (`610`). `key_tick(meter, length,
  key)` is where a key jumps, one **key length** (`KeyLength`) per key: a
  bar, half a bar or a beat (`KeyLength::ticks`: `bar_ticks`, half of it,
  `beat_ticks`, the counted beat, a quarter in x/4, an eighth in x/8), so
  every jump lands on a beat in every meter. Half a bar is offered only where
  the meter's numerator is even (the arranger grid's half-bar rule);
  `KeyLength::in_meter` plays a stored half bar as a beat in an odd meter, and
  the stored choice is kept, so 4/4 → 3/4 → 4/4 is at a half bar again. A beat
  a key in 4/4: key 1 = bar 1 beat 2, key 4 = bar 2, key 12 (an octave) =
  bar 4; a bar a key: key 1 = bar 2, key 12 = bar 13.
  The length is picked from the gutter (§ Rendering), owned by the
  sequencer (`Sequencer::set_performance_lane_key_length`, from
  `SequencerCommand::SetPerformanceLaneKeyLength`), mirrored to the view
  through `SharedAtomics::performance_lane_key_length`, saved with the project
  (a project saved before it opens at a beat, as do new projects and
  templates), counted as unsaved by the fingerprint and **not an undo step**.
  A change applies from the next key pressed: a held key keeps its jump.
  One key per bar until 2026-11-18, then briefly half a bar for every meter,
  then a beat (`510` § Changes while building), then the choice (`510`
  § Step 1b).

## Arming / selection

- `SequencerCommand::SelectPerformanceLane` (sent by clicking the reserved row
  — `Display::performance_lane_hit_at`, part of the same `ArrangerLayout`
  geometry `track_idx_at` uses) arms it via `select_performance_lane_workflow`.
  The arranger has **one selected row**, a track or the lane
  (`archive/450-performance-lane-selection.md`): arming drops the lead clip, the
  track selection and the marquee (`clear_clip_selection_workflow`,
  `Sequencer::select_track(None)`, `clear_marquee_workflow`), and selecting a
  track disarms the lane (`switch_track_workflow`). Armed implies no selected
  track, in the sequencer and in the view (`Display::selected_track_idx` is
  an `Option`, `None` from `UiEvent::PerformanceLaneSelected`, and the view
  derives "the lane is selected" from it). In the sequencer the reverse
  doesn't hold (a load has no selected track for a moment), so its flag is
  stored, not derived.
- **While the lane is selected, a command aimed at the selected track does
  nothing**: no lead clip (the clip view shows "No clip at the cursor"), no
  clip capture (`/` renders the lane's run instead, § MIDI routing), no knob, no `⌘P`, no rename, no plugin from the browser with Enter;
  no marquee, so `⇧`-arrows, a `⇧`-click and `⌘A` start none, and `⌥←`/`⌥→`
  have no track's clip edges (or bar-line fallback) to jump to; a marquee-scoped `⌘V` pastes nothing
  (`ClipClipboard::target_track`), while an all-track one pastes as ever.
  `↓` selects the first track and `↑` the last
  (`cycle_selected_track_workflow`); the lane itself is reached only by a
  click. The cursor still moves with `←`/`→`, and its accent sits on the lane
  row (`draw_selected_track_cursor`). A press on a track row selects that
  track first, and so leaves the lane.
- **Leaving the lane keeps the performance** (built 2026-11-29): a slip
  off the lane, a click on a track row to place the cursor, is easy, and
  used to lose the run, as playback moved elsewhere did (a ruler click, a
  marker recall). Disarming (`set_performance_lane_armed(false)` →
  `PerformanceLane::leave`) and playback moving elsewhere
  (`PerformanceLane::advance`) end the run where it is and keep it as a
  `Take` (`PerformanceLane::kept`); what plays after it is no part of it,
  and the loop wrapping again doesn't touch it. The footer says so
  (`performance_kept_status`: `Kept 6 bars of the performance: select the
  lane and commit to insert it`, or `commit to insert it` still on the lane;
  nothing with no run). Back on the lane, `/`
  inserts it at the cursor as it is then (`take_run` falls back to it), so
  the insertion point can be placed anywhere first. It is replaced only by
  the next run (its first press, as it lands; a press waiting for the beat
  doesn't yet), used up by `/`, and dropped by a new project
  (`PerformanceLane::clear`); a ruler click or `Space` from the cursor
  leaves a kept take alone (with a run going, it ends and keeps the run
  instead). Like the run it renders from the arrangement as it is at
  the `/`. Nothing lights on the lane for it (the lane stays inert unarmed).
- **Dropping the run** (built 2026-12-02): `Esc` with the lane selected
  (`SequencerCommand::DropPerformanceRun` → `drop_performance_run_workflow`
  → `PerformanceLane::drop_run`) throws away the run and the kept take and
  leaves playback as it is, so the next press starts a new run and `/`
  keeps only what follows it: a long take whose start isn't wanted, without
  stopping. A jump or stop waiting for the beat is left to land (the jump
  is the next run's first press). The footer names what went (`Dropped 12
  bars of the performance: the next key starts a new one`), nothing with
  nothing to drop; not an undo step. Off the lane `Esc` is the arranger's
  marquee clear and leaves a kept take alone. The lane has no marquee, so
  `Display`'s arranger `Esc` arm lets it through (`performance_lane_selected`).
- **An undo or redo that puts a track back leaves the lane**: the restore
  selects the step's track the ordinary way, which disarms. Arming is never
  restored: a step recorded while armed has no track in its snapshot and
  leaves the selection as it is (`restore_view_workflow`,
  `050-undo-redo.md` § Invariants).
- **No loop wrap while the lane is selected** (`520` decision 5): `Transport`
  holds the same `performance_lane_armed` atomic and `Transport::tick` never
  wraps at the loop end while it is set, so `Space`, a ruler click and every
  press play straight past it, and a run's render agrees with what was
  heard. Select a track and it wraps again at the next
  loop end, if playback is inside the region. The loop itself (`loop_enabled`,
  the region) is untouched, nothing is saved or undoable, and the arranger
  draws the region dimmed as with looping off (`Display::is_loop_enabled`
  reads both). Until 2026-11-18 a press suspended the wrap and its release
  resumed it, so a key let go before the loop end let playback wrap.
- `performance_lane_armed: Arc<AtomicBool>` (`SharedAtomics`) is read by
  `MidiInputForwarder` on its own thread to suppress **every audible route**
  while armed — both the MIDI-OUT thru-forward and the hosted CLAP instrument
  tap (`instrument_midi_tx`). The physical keyboard drives the transport
  silently; it must not sound a note on a MIDI-OUT track *or* on an instrument
  track. The routing bookkeeping (`route_channel` / `route_held`, which
  track a note held across an arm/disarm) still runs — only the send/push is
  gated. The sequencer still records the release of a note the capture buffer
  holds open (`Sequencer::record_release_while_armed`, `090`).

## MIDI routing

- `EventHandlers::handle_performance_lane_midi_input` is the chokepoint,
  called directly from the sequencer thread's `midi_in_rx` arm
  (`threads/sequencer_pump.rs`) instead of `Sequencer::handle_midi_input`, because
  it needs `&mut Transport`, which `Sequencer` doesn't own.
- **NoteOn**: jumps to its key's start (`key_tick`, at the length the
  sequencer holds) and joins the run (`PerformanceLane::press`, a new run when
  it starts the transport). Stopped, or running with playback's next tick on
  a beat (`is_on_beat`), it jumps at once: `jump_and_chase(target_tick)`,
  starting the transport if stopped. **Launch quantize**
  (`archive/610-launch-quantize.md`): running off a beat, the press waits
  (`PerformanceLane::jump_now` says whether to jump now or wait), and the tick pump lands it when
  playback is about to play the next beat (`play_tick` → `land_due_jump`,
  synchronously, as a loop wrap re-anchors, through `Transport::land_jump`
  and `reanchor_playback` plus the note chase): that tick plays the key's
  start. So a key always starts from the same place, the key's start sounds
  on a beat of the grid playback was on, and the metronome, counting from
  the tick played, stays steady through presses. The press joins the run as
  it lands, so the take's first key starts at 0, the cursor, and a capture's
  bar lines stay on the grid. The latest press wins (a release cancels
  nothing); `Space`, a start from elsewhere (`begin_running_take`:
  `cancel_waiting`), disarming and a new project (`clear`) drop a waiting
  press; a cursor move, the key length and the octave buttons don't (its
  target was set at the press). Nothing shows a press waiting: the held key
  already lights. A marker recall while running waits the same way, through
  the same waiting jump (`jump_now` with no press), landing when playback is as far into a beat as the marker (`in_beat_phase`), so an off-beat marker keeps the beat too, joining no run (`600` decision 4).
  **Launch quantize can be turned off** (`610` § Turning it off), with the
  gutter's `Q` (§ Rendering): a press while running then jumps at once
  wherever playback is, as the press that starts the transport does, and
  drops a jump left waiting (a marker recall's, which still waits); the
  run records it where it jumped, so a take keeps the presses' own timing.
  The stop on the beat below is unchanged. Owned by the sequencer
  (`Sequencer::set_performance_lane_launch_quantize`, from
  `SequencerCommand::TogglePerformanceLaneLaunchQuantize`, flipped on the sequencer so two quick clicks can't both read the same state), mirrored to the
  view through `SharedAtomics::performance_lane_launch_quantize`, saved with
  the project as the key length is (on for an older project, a new one and
  a template), counted as unsaved and not an undo step.
  Before `610` a press while running was a phase jump (`archive/550-phase-jumps.md`):
  the key plus the press's offset from the nearest beat, so the same key
  started early or late by the press's timing.
- **`Space` during a performance stops on the next beat**
  (`archive/550-phase-jumps.md` § The stop on the beat), with a run going (no
  key pressed: at once): off a beat `PerformanceLane::stop_now` leaves the
  stop waiting, and `play_tick` stops the transport once playback's next tick
  is a beat (`take_due_stop`), so a run stopped with `Space` is whole beats.
  A second `Space` stops at once; a press cancels the wait, and a start
  (`begin_running_take`) drops one left over. A press waiting for the beat is
  dropped by the stop.
- **The octave buttons** (`message::lane_octave`, CC28/CC29 on any channel):
  a press (any value above 0) moves the hand an octave
  (`Sequencer::move_performance_lane_hand`) and wakes the UI, since a CC isn't
  a window event, so the lit hand moves before any note; the release (0)
  does nothing. `LiveInputRouter::route` sends them on `midi_in_tx` only while
  armed (`is_lane_octave_button`), on the same channel as the notes so a
  button and a note straight after arrive in order; unarmed they pass to thru
  and the plugin tap as any CC (an Arturia plugin still gets them). Neither
  reaches the capture buffer: armed the lane handler takes them, and the
  sequencer pump drops one arriving after the lane was left
  (`archive/570-lane-octave-buttons.md` § 3).
- **NoteOff**: does nothing. Deliberately not `transport.stop()`: the
  transport keeps playing past the release, so the performer stops it
  themselves (Play/spacebar) when the performance is over; and no loop wrap
  waits on it (§ Arming).
- **`/`** (`SequencerCommand::Commit`, while armed): `capture_performance_workflow`
  instead of a clip capture: the run rendered (`Sequencer::render_performance`)
  and inserted at the arranger cursor (`DuplicateTimeEdit::capturing`, Paste
  Time's edit, which copies no knob automation and moves what is later on along,
  `archive/730-track-automation.md` decision 20, and places tempo section markers so the run
  keeps the tempos it was heard at, `archive/740-tempo-sections.md` decision 15), one undo step, nothing selected, the clipboard untouched; the
  footer names it (`Captured 6 bars at bar 13`) or says there was nothing to
  keep (`520` decision 1).

## Rendering

- The row is reserved layout, not a track: `Display::arranger_layout()`
  (`rendering/mod.rs`) is the single source of geometry shared by drawing
  (`rendering/performance_lane.rs`) and hit-testing, so they can't drift apart.
  Height is `Display::PERFORMANCE_LANE_H`.
- **The row draws the keyboard that drives it**
  (`archive/510-performance-lane-keyboard.md`). The whole row is drawn with the
  arranger's backgrounds (`draw_performance_lane_row`,
  `rendering/performance_lane.rs`): the gutter (the accent tint and 4px marker
  while armed, and the key-length and `Q` chips), the lane fill and the keys.
  The gutter's tint is the lane fill's 0.12 (`SELECTED_LANE_TINT`), not the
  0.18 of a selected track's header: its lit chips are the accent too, and on
  the stronger wash they read as a brighter patch of it rather than as
  switches (2026-12-03).
- **The gutter's key-length chip**: `Bar`, `½` and `Beat` as the segments of
  one chip from the track names' inset (`TRACK_HEADER_INNER_PAD_X`), clear of
  the marker, drawn as the track header's S/M buttons are
  (`draw_gutter_controls`, 2026-12-02; plain text labels coloured as the piano
  roll's `VEL`/`PB`/`MW` switch until then, which read bare above the
  headers' chips): a `chip_fill` trough edged by a groove, `TRACK_BTN_H`
  tall and centred in the row, a groove seam between segments, labels at the
  S/M size. With the `Q` it spans the header controls' width
  (`track_header_band`, the volume bar's): the chip from the left edge to an
  S/M gap before the `Q`, its segments sharing it equally on whole pixels
  (squeezed into the S+M width first, which read cramped). The length that plays is filled with the accent, its label
  knocked out to `bg` (as a lit S or M); an unlit segment's label is `fg`
  under the pointer and `fg_dim` otherwise, with the pointing hand on one
  that would switch (`HoveredControl::LaneSwitch`, no footer hint). Drawn through `draw_toggle_chip`, the S/M buttons' helper, the `Q` and a lit segment whole, an unlit segment as its label on the shared trough, the span from `track_header_x_span`, as the tracks' headers take it. In an odd
  meter `½` isn't drawn (the other two share the chip) and `Beat` is lit
  when `½` is the stored choice. One pure layout of the gutter's controls
  (`gutter_controls`, a `GutterControl` each, the `Q` included, each cell
  its segment's width and the row's height, so a click above or below the
  drawn chip still counts) serves the drawing and the hit test
  (`Display::gutter_control_at`). A click on a segment picks that length and
  does nothing else: it doesn't arm or disarm the lane, select anything or move
  the focus (checked first in `handle_mouse_click`'s header-column branch); a
  click anywhere else on the row arms as before. No key and no keymap action. `draw_timeline` starts the
  arranger's in-lane grid lines under the row (`ArrangerLayout::lanes_top`), so
  no bar or beat line crosses the lane; the key edges, every beat, are the lines
  there. Each key (white or black by `key_pitch_class`, key 0 a C; unnamed
  since `570`, as its note depends on the hand) spans its key length, from `key_tick` to the next,
  in a thin strip along the lane's bottom edge (`KEY_STRIP_H`, 8pt), in the
  piano roll's `piano_key_white`/`piano_key_black`, drawn as a keyboard: the
  white runs unbroken along the strip, each black key is a block hanging
  `BLACK_KEY_DEPTH` (0.6) of the way down from its top, and a 1px groove under
  it, at its middle, is where the white keys either side meet
  (`black_key_parts`). Drawn flat, white and black alternating at 5pt, the
  black keys vanished into the dark lane and the strip read as a dashed line
  (changed 2026-11-20). From `tick_to_screen_x` in
  the project meter, so it follows zoom, scroll, the meter and the key length
  (redrawn at the new width as soon as it changes); the keys repeat for as long
  as the timeline runs (`visible_keys`, none before bar 1), B7 meeting the next
  C-2 with the B/C seam. Filling the whole row with the keys was tried first and read
  as heavy slabs, whatever the tones: the piano roll's colours work in a narrow
  band, as in its key column. Seams at E/F (1px) and B/C (2px) in the strip, as
  on the piano roll (`row_seam_w`). The plain lane above the strip carries the
  names in `fg_dim`: the C's only, one an octave, at every key length
  (Cubase-style, C-2 over bar 1), each clipped to its key. Every key was named
  at a beat a key once it was wide enough, until 2026-11-23: too busy. Only the visible keys are drawn (`visible_keys`). The
  strip is drawn armed or not, unarmed blended opaquely
  `UNARMED_KEY_STRENGTH` of the way from the lane fill; the lane fill
  is the usual one (the accent tint while armed). While armed every key the live
  keyboard holds (`LiveNotes`, which wakes the UI on each edge) lights its piece
  of the strip (a black key's hanging block only) in `theme::accent()`, with a wash (`HELD_KEY_WASH`) over its span
  above: what the hands hold, not just the key the transport jumped to. A
  held key lights once, on its key in the hand around the cursor
  (`Hand::note_on`, the home notes only), where its press landed unless the
  cursor or the buttons have moved the hand since (every copy on screen lit until `560` phase 2). Unarmed, held keys light nothing
  in the lane.
- **The gutter's `Q`**: launch quantize (`610` § Turning it off), a chip of
  its own an S/M button wide at the right edge, ending where the output chip
  below does, so it doesn't move when `½` goes in an odd meter. Filled with the accent while on, its label knocked out to
  `bg`; off, a groove-edged trough with its label `fg` under the pointer and
  `fg_dim` otherwise, with the pointing hand and a footer hint
  saying what a press does now (`HoveredControl::LaunchQuantize`). A click
  turns it on or off (`InputEvent::TogglePerformanceLaneLaunchQuantize`) and,
  as a key-length segment, does nothing else.
- **The lit hand** (`archive/570-lane-octave-buttons.md` § 4): the keys the
  player's hand is on get a fainter wash over their span above the strip
  (`KEYBED_WINDOW_WASH`, under a held key's), armed only, as held keys are:
  the keys `SharedAtomics::performance_lane_hand` puts the home notes on, the
  same `Hand` a press uses, so lit is where presses go. One unbroken stretch,
  moving whole on a cursor move that changes its octave and at once on an
  octave button. The keybed size is picked in Settings → MIDI
  (`SettingsData::keybed_keys`, `060`), set on the sequencer at launch
  (`Sequencer::set_keybed_size`) and by the tab.
- **Otherwise barebones**: no per-trigger visualization, no "Bar N" label, no
  committed-trigger history. The playhead (drawn elsewhere, unconditionally
  whenever `running`, over the keys) is the only feedback for an active
  trigger. An earlier version rendered a growing span + bar label per
  trigger; it was removed as unnecessary UI complexity once the playhead was
  made reliably visible (see next section) — don't re-add it without a
  specific reason. The keys are such a reason: they show the mapping, which
  nothing else shows, and they are static (zoom, scroll, the meter, the key
  length, the cursor and the keyboard's octave change them, playing never does), where the removed visuals repeated what the
  playhead already says.

## Waking the UI from a background-thread trigger

- This app is reactive, not continuously repainting: `Display::ui()`
  only runs again when a native window input event arrives or a previous
  frame scheduled `ctx.request_repaint_after(...)`. The self-sustaining
  ~30fps playhead loop (`rendering/mod.rs`) only perpetuates itself while
  `running` is true — normal transport starts (Play button, spacebar) are
  themselves window input events, so they get an initial frame for free.
- A performance-lane trigger is **not** a window event — it's read by
  `midir` on a background thread and never touches the OS event queue for
  the window. Without an explicit nudge, `running` would flip true in the
  background with nothing to notice and repaint.
- Fix: `EventHandlers` holds `repaint_ctx: Arc<OnceLock<egui::Context>>`,
  filled in once from `main.rs`'s `eframe::run_native` closure
  (`cc.egui_ctx.clone()`) after startup — `EventHandlers` is constructed and
  moved into the sequencer thread before that closure runs, hence the
  `OnceLock` rather than a plain field. `handle_performance_lane_midi_input`
  calls `self.request_repaint()` right after `transport.start()` on NoteOn
  (NoteOff no longer stops the transport, so no repaint nudge is needed
  there — the playhead loop is already self-sustaining). This is the general
  pattern for waking the UI from any future background-
  thread-originated state change — prefer it over polling (e.g. a
  `request_repaint_after` gated on some "might get triggered soon" flag),
  which was tried here first and rejected as wasted cycles while idle.
