## Recording MIDI input

Every note, wheel move and sustain-pedal move played on the armed track goes into the capture
buffer, whatever the transport is doing; `/` commits from it (`100`, `220`,
`archive/290`). There is no record mode: live recording on `R` was removed, since
capture covers it. Key files: `src/core/midi/input.rs`,
`src/core/midi/input_tick.rs`, `src/core/sequencer/capture/mod.rs`.

### What a take records

- **Note edges, two wheels — pitch bend and the mod wheel (CC1) — and the sustain pedal
  (CC64).** A `LiveInputRouter` forwards a message to the sequencer only when
  `message::is_recorded` says so: a note edge or a move of a controller with a rest
  (`parse_note`, `parse_resting`), from a port or the computer keyboard alike (which has no
  pedal). The pedal is recorded as sent, 0–127, with no threshold at 64, so a continuous
  pedal's half-pedalling is kept (`archive/530-sustain-capture.md` decision 1). Everything else on the
  input — the sostenuto and soft pedals, a hardware controller's other CCs, aftertouch,
  program change — is played live (thru and the plugin tap) and never recorded. While the
  performance lane is armed its octave buttons (CC28/CC29) go to the sequencer too, for the
  lane's handler, never the capture buffer (`archive/570-lane-octave-buttons.md` § 3). The one thing
  the buffer takes while armed is the release of a note it holds open
  (`Sequencer::record_release_while_armed`): a key pressed on a track and let go on the lane.
  A port that closes (unplugged, or another picked) releases its held notes, everywhere
  their presses went (`PortRouter`). The `NoteLogger` still gets
  only note edges. The capture buffer behind `/` stores a controller move like a note, at
  its own tick; the clip thumbnail ignores it. One type names what is recorded besides
  notes: `Controller` (`core/midi/message.rs`), pitch bend or a CC by number; only the two wheels and the pedal have a rest (`Controller::rest`,
  listed in `Controller::RESTING`): bend centred, the mod wheel and the pedal at 0.
- **A knob's parameter, turned by hand**, kept beside the buffer rather than in it
  (`archive/730-track-automation.md`): it lands on the track, not in a clip. A turn is
  not MIDI, so it doesn't come through the router: `Display` sends `HoldKnob` at the
  turn's start, `SetKnobValue` per move and `ReleaseKnob` at its end, whether the turn is
  a drag on Stev's knob or the control in the plugin's editor (`knob_panel.rs`,
  `knob_params.rs`), each stamped with the `clock_tick` it happened at (`InputClock`,
  `core/midi/input_tick.rs`: a plugin's editor stamps a move as it reports it, and the
  frame handles it later, so the stamp can lie before the clock's last step).
  `Sequencer::hold_knob`, `turn_knob` and `release_knob` put it in the `Ride`
  (`sequencer/capture/ride.rs`), which is restarted and emptied with the buffer: one grip
  per turn, from the hold to the release, with the value the knob stood at and the moves.
  Grips are stamped in take ticks, which never wrap, and the ride notes where playback was
  heard at every loop wrap and jump (`mark_ride_jump`), so a move lands exactly where it was
  heard. Only a held knob's moves are recorded: a move with no turn around it is a preset
  the plugin loaded. Turns while stopped are not: they have no place on the timeline (`730`
  decision 17), though a knob still held when a take starts is part of it. A commit takes
  the selected track's turns of parameters its knobs still hold (`Sequencer::taken_ride`).
- **Played back like any clip event, and kept honest at every discontinuity** — a
  controller has no release, so `Track`'s `ControllerTracker` chases the value in force on
  every seek, and a stop resets the wheels and lifts the pedal, after the notes are
  released; a knob's parameter belongs to the track and stays where it was (`050-undo-redo.md`
  § Invariants). The pedal has one rule of its own: a jump or a loop wrap lifts it at once,
  so the notes the jump releases stop ringing, and the chase presses it again where
  playback lands down (`archive/530-sustain-capture.md` decision 4). A clip's other CCs (imported,
  pasted) play as they come and are never chased.
- **Shown in the piano roll's controller lanes** (`archive/380-wheel-lane.md`, `archive/390-knob-panel.md`):
  the lane under the notes switches to pitch bend, the mod wheel, the pedal or a knob's parameter and draws
  the lead clip's moves, or the track's under the clip for a knob, as a line (move to move as a DAW draws it, a held value and its jump stepped). The one edit there clears
  a span (a wheel back to rest, a knob's moves removed from the track), or with `⌘A` the whole
  curve (`Clip::clear_controller_span`, `ClearAutomationSpanEdit`); nothing draws values (`280` § Not planned). No lighter hint
  on the clip (a badge or a strip, decided 2026-10-14) and nothing in the arranger
  thumbnails; note edits, quantize and transpose leave it where it was recorded
  (`020` § Event Selection, `070`).

- **Starting the transport empties the buffer, except what is held into the take**: the
  notes still down and each wheel when off its rest land on the start tick, the notes
  spread as they were pressed (`100` § Notes held into a take). A knob has no rest to be
  off, so where it stands is never carried in.
- **A take into a clip replaces that clip's controller data over the span played**
  (`archive/370-wheel-capture.md`, `Clip::land_take`): its notes are added (same-pitch overlaps
  trimmed as the piano roll trims them, `Clip::insert_notes`), but for each controller
  the take moved the clip's own moves of it go from the
  take's first move to the end of the take's window, the take's come in, and the old
  curve's value at the window end is written back. A
  controller the take didn't move is left alone; a wheel off its rest where the take's
  window starts counts as a move there (`Clip::carry_resting_onto`), for new clips too.
- **A take's knob turns land on the track where they were heard**
  (`archive/730-track-automation.md` decisions 8–14, `TakenRide::land`), in the same undo step as its
  notes: each grip replaces what the track had from the hold to the release and nothing more,
  nothing is written back after it, and a parameter's first ride also writes the value from
  before it at tick 0.
- **Ride a wheel alone over a playing loop and `/` keeps it in the lead
  clip**: running, a take of wheel moves with no notes lands in the lead clip by the
  same rule, framed by the loop pass holding its last move. It needs a lead clip and the
  transport running: stopped, or without a lead clip, a take still needs notes to commit
  (`100` § Invariants). **Turn a knob alone and `/` keeps it on the track**, lead clip or not
  (`LandRideEdit`, `730` decision 9), also only while running.

### Tick handling

- **Every message carries the `clock_tick` it landed on**, its arrangement
  *position*: `midi_in_tx` carries `RecordedMidi`, `(Vec<u8>, i32)`, and
  `Sequencer::handle_midi_input` feeds it to the capture buffer. A
  seek repositions `clock_tick` (`150-clock-position-sync.md`), which is what
  running capture's window math needs.
- **The tick is sub‑tick corrected at the port**: `MidiInputForwarder`'s
  callback doesn't just read the raw counter (which only steps on the ~1 ms
  `"clock"` firing, so a note between firings would record up to ~2 ticks early). It
  interpolates — `precise_input_tick` / `input_tick_at_arrival` /
  `interpolate_input_tick` in `src/core/midi/input_tick.rs` — using
  `SharedAtomics.clock_tick_instant_nanos` (the `time::monotonic_nanos` the
  counter last advanced, published by `Clock`) and the tempo, mapping the
  `midir` packet timestamp onto that timeline via a self‑calibrating min‑offset
  so a burst processed late still keeps its spacing. The correction is capped
  (`MAX_INPUT_INTERP_NANOS`). The computer keyboard's notes take the same path
  from the frame's stamp (`MidiInputForwarder::tick_at`).
