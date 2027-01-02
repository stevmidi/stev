# Instrument Plugin Host

`src/core/plugin_host/` is the host for **instrument** plugins: one
plugin per sequencer track, chosen from the browser panel's Plugins category, each with its own
editor window. The AppKit glue is in `window.rs`, `editor_keys.rs`,
`vst3/module.rs` and `vst3/child.rs`.

## Format-agnostic core, one submodule per format

The module is split so that **nothing above the format submodule names a plugin
format**. The core owns the audio path, the scheduler, the transport, the
catalog, the editor window and its key forwarding; a format supplies two traits and
one `load` function.

| Trait | Thread | Implemented by |
|---|---|---|
| `voice::InstrumentVoice` (`Send`) | audio callback / `WorkerPool` worker | `clap::ClapVoice`, `au::AuVoice`, `vst3::Vst3Voice` |
| `editor::InstrumentEditor` (`!Send`) | eframe main thread | `clap::ClapEditor`, `au::AuEditor`, `vst3::Vst3Editor` |

`InstrumentVoice` is `queue_midi` / `render_block` / `sample` / `clear_events`
plus `mix()` / `mix_mut()`, which expose the `VoiceMix` the mixer owns on every
voice: the `sleeping` idle flag, the per-block `rendered` flag, and the
`gain_l` / `gain_r` ramp endpoints. `InstrumentEditor` is `show` / `close` /
`toggle` / `teardown_gui` / `save_state` / `deactivate` / `pump`.

`catalog::PluginFormat` is the discriminant. It is read in exactly **one**
place — `load_instrument` in `mod.rs`, which dispatches to that format's `load`
and gets back a `LoadedInstrument` (the boxed voice + boxed editor pair).
Everything downstream works through the traits. A bundle format's label names
its install roots, and `BUNDLE_FORMATS` pairs CLAP and VST3 with their bundle
extensions, which is all the shared catalog walk needs; AU is not one, being
listed from the system's registry (§ Audio Units).

`clap/`, `au/` and `vst3/` are fully hosted, listed in that order (`680`
decision 11); see `180-vst3-host.md` for what VST3 does differently and
§ Audio Units for AU. No format required a change to the mixer, and the VST3
and AU editors reuse `window.rs` and `editor_keys.rs` — everything in this
file's layer has held across all three formats.

**Design note - one mixer, not one per format.** A second `AudioSource` per
format was considered and rejected: it would duplicate the pending-event
scheduler, the gain ramp, mute/solo and the transport translation, run two
`WorkerPool` fan-outs per block (worse load balancing), and leave two arrays
keyed by the same track index free to disagree about who owns a track.

**Slots, not positions.** Every per-track index on this side — the mixer's
voices and gain caches, the `TrackMixAtomics` it reads, `InstrumentNotes`, the
`track` on every `ClipInstrumentEvent` / live-thru event / `PluginHostCommand`,
`live_instrument_target`, `Display`'s `track_instruments` and the reclaim ack —
is the track's **engine slot** (`Track::slot`), which it keeps for its whole
life however tracks above it are added or removed. So a track add / remove
moves nothing in the mixer; see § Track add / remove. `Display`'s plugin
methods take a track's position and look the slot up in its `tracks` mirror
(`TrackLane::slot`).

## What it does

- **No own `cpal` stream.** `start_plugin_host` (called from `main`) builds an
  **empty** `InstrumentMixer` and hands it to the running `"audio-engine"`
  (`src/core/audio/`) as a second `AudioSource` via `EngineHandle::add_source`.
  The engine's one output stream sums `MetronomeSource` + `InstrumentMixer` over one
  shared `AudioClock`; `InstrumentMixer::render_into` is called once per engine
  sub-block (`frames` ≤ the engine's `MAX_FRAMES`, a valid single process
  block for every hosted format — no internal split). `start_plugin_host` also spawns a `"plugin-host"` thread, but
  it does **only** off-audio-thread voice reclamation (see shutdown below), not
  audio.
- **`"plugin-catalog-scan"` thread** (`PluginAudioHandle::start_catalog_scan(CatalogScan)`,
  through `Display::start_plugin_catalog_scan`: from `main` with `Launch` once
  the window exists, and by the browser's Plugins refresh button with
  `Rescan`): runs `catalog::scan_catalog` —
  every format's scan, merged, loading every installed bundle's dylib just to
  read its metadata — and sends the `PluginCatalog` back on a
  `crossbeam_channel`. `Display::pump_instrument_editors` polls it every frame
  and keeps the latest in `Display::plugin_catalog`, so the browser never
  blocks the eframe main thread on this scan; the thread wakes the UI
  (`UiWake`) after each message and when it ends. See Channels below.
- **Buffer size** is the audio engine's concern now (`src/core/audio/engine.rs`):
  it requests `DESIRED_BUFFER_FRAMES` (256) as `cpal::BufferSize::Fixed`, clamped
  by `pick_buffer_size` to the device's range and probe-tested with
  `probe_buffer_size_supported` (a throwaway no-op stream), falling back to the
  device default if rejected. `RenderCtx::schedule_delay` is the clip-event
  scheduling delay: one buffer of the running stream (256 frames as asked for).
- **Sample rate** is the running stream's (`StreamStatus`, shared from the
  engine): `prepare_instrument` reads it once, activates the plugin at it, and
  sends it with the voice, as half of its `Activation` (the rate and the
  `ProcessMode`, real time or offline: `PluginHostCommand::Insert::activation`;
  the mode is § Audio export's). When an
  outside change restarts the engine at another rate (`archive/480-audio-settings.md`),
  the mixer holds every voice activated at the old rate silent
  (`InstrumentMixer::voice_activations`) while the UI has it back and reactivates
  it in place: `Display::return_stale_voices` sends
  `PluginHostCommand::Return`, the mixer stops the voice
  (`InstrumentVoice::stop_processing`) and hands it back through the reclaim
  thread (`VoiceBack::Returned`). Each joins an audio restart
  (`InstrumentHost::restart`, `view/display/audio_restart.rs`), which
  reactivates one per frame (`Display::restart_next_instrument`, running
  `PluginAudioHandle::reactivate` → `InstrumentEditor::reactivate`) under the
  "Restarting audio" panel, holds each `ReadyVoice`, and puts them all back
  in one frame once every one is ready (`finish_restart`,
  `PluginAudioHandle::insert_ready`). A plugin that won't reactivate is
  loaded again from its live state with `prepare_instrument`, and its voice
  waits with the rest (`Display::reload_slot_instrument`; `480` § Things to
  check). A restart
  also drops the events queued for the old stream and sends every voice the
  note reset (`AudioSource::restarted`).
- **Per-track plugins.** From the browser panel's **Plugins** category (Enter
  on the selected track, or a drag onto any track — `Display::put_plugin_on_track`,
  `020` § Views) the user puts a plugin on a track, setting its output to
  `Instrument`; the output menu on the track header (`020` § Track Header
  Output Chip & Menu) removes it again or picks a MIDI channel instead. `InstrumentHost::track_instruments`
  keeps each track's editor together with the catalog entry it came from (`TrackInstrument`), so the browser can
  skip a pick the track already has and name the plugin it replaces. Replacing or removing a plugin is
  undoable (`050` § Track output): the plugin that goes keeps its live state in `parked_states` (keyed by
  track id and plugin), and an undo reloads it from there. `Display::load_slot_instrument`
  runs the format's `load` on the main thread (the `!Send` plugin instance stays with
  the UI as an `InstrumentEditor`), builds the matching `InstrumentVoice` from
  the `Send` processor, and sends `PluginHostCommand::Insert { track, voice }`
  to the mixer. `load_instrument` picks the format from the catalog entry; the
  `Display` side never names one.
- **`InstrumentMixer`** (`mixer.rs`) owns `[Option<Box<dyn InstrumentVoice>>; MAX_TRACKS]` — sized to the track capacity, not the live count, so adding a track never reallocates on the audio thread.
  Each callback it drains `cmd_rx` (insert / remove), `clip_midi_rx` and
  `live_midi_rx` (`(track, bytes)` → `voices[track]`), then runs **two passes**
  over the voices:
  1. a **render pass** — each loaded, non-sleeping voice's `process()` into its
     own `out_bufs` (one `[channel]` group per output port the plugin declares;
     the mixer later reads only port 0), recording on the voice whether the
     block produced usable audio (`VoiceMix::rendered`: false for a sleeping
     voice, never called into, and for a plugin whose `process()` failed).
     Every iteration touches only
     its own voice and reads nothing another voice writes, so it runs through
     `RenderCtx::pool` (`WorkerPool::for_each`) — spread across the engine's
     worker threads *and* the callback thread, sized from the **awake** voice
     count so one busy voice runs inline and never pays to wake anyone.
     `process()` on a worker thread is legal CLAP: `[audio-thread]` forbids
     concurrent calls on one *instance*, not a different thread per instance.
     See `170-multicore-scheduling.md`.
  2. a **summing pass** — the per-track gain ramp accumulated into the shared
     mix, in track order. It also **meters** each slot: the block's peak and
     mean square per channel of the *gained* samples (after fader, pan and
     mute, so the meter matches what is heard), stepped through
     `MeterBallistics` (`plugin_host::meter`: instant-attack peak falling
     `PEAK_FALL_DB_PER_S` 20 dB/s, RMS averaged over 300 ms, a peak hold of
     1.5 s that then falls at the same rate) and published to
     `TrackMixAtomics::audio_level`. An empty slot, a sleeping voice and a
     failed render measure as silence, so their meters fall. A slot's meter
     **starts again from empty** when its voice is inserted or removed
     (`apply_commands`) and when `TrackMixAtomics::meter_resets` moves for it
     (`reset_meter`, from `Sequencer::reset_slot_mix`: a new or loaded
     project, a removed track). Both are needed: the reset clears the old
     project's history at once, and the voice swap, which comes later once a
     load has prepared its plugins, stops the old voices' tails, still
     rendering until then, from riding into the new project. Clearing
     `audio_level` from the sequencer wouldn't do, since the mixer owns the
     ballistics and would overwrite it on its next block. The ballistics run
     here rather than in the UI because the UI draws only every ~33 ms and
     would miss most blocks' peaks. The levels are linear amplitudes, so the
     atomics' all-zero default is silence. Design: `archive/310-audio-meters.md`.

  The split is deliberate. The render pass carries essentially all the cost and
  is embarrassingly parallel (`Instrument` tracks are independent — no buses,
  sends or sidechains), while the summing pass writes one shared accumulator and
  is a couple of multiply-adds per frame per track. Keeping them apart is what
  lets the render pass be handed to worker threads later without touching the
  mix logic. Note that `HostShutdown.in_process` is set around the *whole* of
  `render_into`, so it still means "no `process()` call is in flight" — any
  future worker pool must never let `render_into` return before every voice's
  render has completed. Clip and
  live-keyboard events are treated identically once received — the mixer
  never distinguishes their source, it just has two rings to drain instead of
  one (see Channels below for why they can't share a ring).
- **Per-track volume / pan.** As each voice is summed into the mix, the mixer
  multiplies its stereo output by a per-channel linear gain derived from
  `SharedAtomics.track_mix` (`TrackMixAtomics` — `volume_db` + `pan` as `f32`
  bit patterns, written by the sequencer thread's `SetTrackVolume`/`SetTrackPan`
  handlers). `mix::gains_for` (`core::audio::mix`) turns `(dB, pan)` into
  `(gain_l, gain_r)` — a **balance** law, not equal-power: centre is `(1.0,
  1.0)`, hard-one-side mutes the other. The mixer caches the result per track
  and only re-runs the `powf` when the atomic bits change. Each block ramps
  linearly from the voice's last gain to the new target (`VoiceMix::gain_l` /
  `VoiceMix::gain_r`), so a fader move doesn't zipper; a freshly loaded voice starts at
  `0.0` and fades in over one buffer. A sleeping / failed-to-process voice
  snaps its stored gain to the target (it contributed silence, so there's
  nothing to ramp). The arranger draws the matching bars — see
  `030-ui-design.md` § Arranger Track Header.
- **Per-track mute / solo cut the tail, not just the notes.** `target_gains`
  also reads `track_mix.mute` / `track_mix.solo` (`AtomicBool`s, fresh every
  block — no `powf`, so no caching needed) and, when
  `mix::track_is_audible(muted, soloed, any_solo)` is false, forces that
  track's target gain to `(0.0, 0.0)`. The sequencer already stops a muted
  track's *new* notes in `Sequencer::tick`; zeroing the mixer output on top of
  that is what silences a reverb / delay tail the plugin is still generating
  internally. The existing per-block ramp fades it to zero over one buffer, so
  the mute click-free; un-muting ramps back up (a still-ringing tail resumes,
  which is acceptable). Not undoable, solo not persisted — see
  `020-views-and-state.md` § Track Header Mute / Solo Buttons.
- **Idle voices are skipped.** How a voice decides it is idle is the format's
  business; the shared flag is `VoiceMix::sleeping`. `ClapVoice::render_block`
  checks the `ProcessStatus` a plugin's `process()` call returns; `Sleep` (CLAP's
  "no more processing is required until the next event or variation in audio
  input") sets `VoiceMix::sleeping`, and `InstrumentMixer::render_into` skips
  `render_block` entirely for a sleeping voice on later callbacks — its
  contribution to the mix is correctly zero without ever calling into the
  plugin. `queue_midi` clears `sleeping` on any new event (clip, live, or the
  note-reset burst), waking the voice again. A CLAP plugin can also wake
  itself: `request_process` or `request_flush` (e.g. after a knob turned in its own editor) sets
  a flag on `ClapHostShared`, and the mixer calls
  `InstrumentVoice::wake_on_request` on every voice before the render pass,
  which takes the flag and clears `sleeping`. A knob's move waiting in its
  ring wakes a CLAP voice the same way. VST3 has no such request; its
  `wake_on_request` wakes the voice while UI parameter changes wait in its
  ring (see `180` § The parameter bridge). `request_restart` is still ignored.
  So idle CPU no longer scales with the number of *loaded* synths, only with
  how many are actually doing something.
- **Live-MIDI target.** `Display::set_live_instrument_target` writes the target track's
  slot into `SharedAtomics.live_instrument_target` (`-1` = none) whenever the
  selected track changes to one that has a plugin loaded (or stops being one),
  so playing the keyboard sounds the selected track's instrument — like a
  DAW's record-armed track. `MidiInputForwarder` (a different thread) reads
  that atomic to tag each live-thru event with the right slot before
  pushing it onto its own ring. No `PluginHostCommand` round-trip is involved.
  A held note's note-off is tagged with whichever track its note-on used, not
  the current value of the atomic (`MidiInputForwarder`'s `held_live_targets` /
  `route_held`, which `route_channel` also uses for `held_note_channels` on
  MIDI-OUT) — otherwise switching the armed track mid-hold sends the note-off
  to the new track's plugin and strands the note sounding on the old one.
- **The knob panel drives parameters, not MIDI** (`archive/400-parameter-knobs.md`):
  the knobs reach a plugin through its `InstrumentEditor`, on the main thread,
  never through a ring of Stev's own: `has_parameters` (whether the knobs can
  drive it — VST3 yes, CLAP not until `400` phase 3, whose panel shows a hint),
  `parameter_info` (the name and default, read at load and never saved; VST3
  and AU read them all again when the plugin says its list or titles
  changed, and one again at the start of every turn of it,
  `refresh_parameter`, which the knob panel calls, since a plugin may
  rename a parameter without saying so — Omnisphere names its
  host-automation slots only once a control is given one; CLAP reads names
  once at load and does nothing there),
  `parameter_value` (the value in force, normalized, read each frame the panel
  draws), `set_parameter` (a knob turned in Stev — the sound and the plugin's
  editor follow, and it is never reported back as the user's turn) and
  `take_parameter_gestures` (what the plugin's own editor reported:
  `ParameterGesture::Begin` assigns an armed knob or holds a knob's parameter,
  `Move` of one is a hand turn for the unsaved prompt and a take, and `End`
  lets go). `Display` drains the gestures once a frame from
  `pump_instrument_editors` (`view/display/knob_params.rs`). **A track's recorded
  moves are the exception that does cross a ring**: they play on their sample,
  as clip notes do. `Sequencer::tick` pushes them on the same clip ring
  (`ClipInstrumentEvent::message` is a `VoiceMessage`, `Midi` or `Param`, `Copy`
  so nothing on the ring carries a heap payload), and the mixer hands them to
  `InstrumentVoice::queue_param`. The plugin's editor hears of them separately:
  `tick` leaves the value in `TrackMixAtomics::knob_played`, and once a frame
  `Display::follow_played_knobs` calls `follow_parameter`, which moves what the
  editor shows without telling the processor a second time. So only a frame's
  last value reaches the editor, which is all it could show. A move on a MIDI
  Out track goes nowhere. VST3's side is in `180` § Parameter knobs. CLAP's is
  `clap/params.rs`, and everything goes through `process`: a knob's move
  crosses a ring to the voice and goes in as a parameter value event in the
  plugin's plain value, and the plugin's gestures and value changes come out as
  output events, read off its `try_push` by `ReportFeed` and crossing back on a
  second ring. `flush` is never called: the engine's callback never stops, so
  `request_flush` just wakes the voice. The editor keeps every value
  (`ParamValues`) from those reports, Stev's own moves and a `rescan`, since a
  turn's start has to be known once the turn has moved it. A voice with reports
  to read wakes the UI through `UiWake`, by way of the `"plugin-host"` thread,
  because `request_repaint` takes a lock. See `400` § Phase 3 as built. A hardware controller's CC
  still plays live to the selected track's plugin and MIDI Out and is never
  recorded (`090`).
- **Clip playback → plugin.** `TrackOutput::Instrument(InstrumentRef)` (in
  `models::track`) routes a track's clip events into `Sequencer`'s
  `instrument_midi_tx` ring as a `ClipInstrumentEvent { track, message, when }`
  (rewritten to MIDI channel 0). `message` is a `Midi3` (`[u8; 3]`, from
  `core::midi::message`) — inline, so nothing crossing the ring to the audio
  thread has a heap payload to free there. `Sequencer::tick(at)` tags each with
  `EventTime::At(at)` — the intended `Instant` of the tick that produced it,
  carried from `Clock` (see Sample-accurate scheduling below). `chase_notes()`
  and `release_instrument_notes()` use `EventTime::Immediate` (a seek / stop has
  no meaningful future position — sound it at the next block, but never ahead
  of that track's already-queued `At` events; see the scheduling step below).
  `Sequencer::preview_note` (a press on a note or a note drag's new pitch,
  through `preview_pitch`; the event marquee's newly joined notes, transpose,
  the piano roll's inserted note) pushes its audition
  here too on a plugin track as an `At` pair — note-on `At(now)`, note-off
  `At(now + PITCH_PREVIEW_MS)` — held in the mixer's `pending` until due.
  Never an `Immediate` note-on: it would queue behind the previous preview's
  pending note-off, so a quick marquee sweep or pitch drag heard its auditions
  late and some squeezed to nothing.
- **CLAP transport.** Each processed block gets a `TransportEvent` built from
  `SharedAtomics` (`TransportState` in `mixer.rs`): tempo (exact, from the
  `tempo` µs-per-quarter atomic), playhead (`song_pos_beats` /`bar_number`,
  tick-granular — `playback_tick` only advances once per sequencer tick),
  `IS_PLAYING`, the loop region as `IS_LOOP_ACTIVE` + `loop_*_beats`, the
  playhead and loop bounds in seconds too (`HAS_SECONDS_TIMELINE`,
  `BlockTransport::seconds_at`: from the live tempo, so exact in a project of one tempo section and off by the difference after a section change, `740`), and the
  project's meter (`time_signature_*`, with `bar_number` / `bar_start` in its
  bars; positions stay in quarter notes in every meter). So a plugin's
  tempo-synced arpeggiator / delay / LFO follows the sequencer and start/stop.
  With tempo sections (`archive/740-tempo-sections.md`) the `tempo` atomic holds the
  live section's tempo, so a block takes a change at block granularity: one
  straddling a section marker reports the tempo it began in. Blocks are not
  split at a change.
> All the plugin-host fields on the `Display` side are grouped into one
> `InstrumentHost` struct (`view/display/instrument.rs`), held as
> `Display::instruments`. The methods that
> drive it stay on `Display` (same module) and reach in through
> `self.instruments`. Names like `Display::track_instruments` /
> `Display::plugin_catalog` below are shorthand for
> `self.instruments.track_instruments` / `self.instruments.plugin_catalog`.

- **Editors.** Each `ClapEditor` (behind a `Box<dyn InstrumentEditor>`) holds a `!Send` `PluginInstance` and lives in
  `Display::track_instruments[track]` (a `TrackInstrument`, beside its catalog entry). It is pumped once per frame from
  `Display::logic` (via `pump_instrument_editors` — `logic` rather than `ui` so it
  keeps running while the main window is minimised), which schedules the next repaint
  at the shortest plugin timer cadence across all open editors. `⌘P`, in either
  pane, toggles the selected track's editor window (`InstrumentEditor::toggle`).
  A plugin picked in the browser opens its editor immediately; plugins restored on
  project load come up with **no editor** (the GUI is only ever built on the
  first `show`). The editor window is brought up with `orderFront`
  (not `makeKeyAndOrderFront`) so the main window keeps keyboard focus — see
  the caveat about focus below. The window's title-bar close button (and ⌘W)
  doesn't close it: its delegate, `CloseInterceptor`,
  refuses and records the click, wakes the UI, and `pump` picks it up
  (`PluginWindow::take_closed`) and tears the GUI down with the window
  still on screen, then drops the window — the same order as `⌘P`. Letting
  AppKit close it took the window away at once and left a slow plugin (Kontakt
  takes seconds) tearing down behind nothing, with Stev frozen and no sign
  why. `take_closed` also reports a window gone from screen by any other
  route, so `pump` still reconciles `ClapEditor::visible` with the window and
  `⌘P` reopens it — except while Stev is hidden (⌘H, `NSApplication::isHidden`):
  every window is off screen then, and eframe keeps running `logic` (and so
  `pump`), which would destroy every open editor while the app was away.
- **Closing an editor destroys it.** `InstrumentEditor::close` (`⌘P` on a shown
  editor, the window's title-bar button, or the plugin closing its own floating
  window) runs the same `teardown_gui` as a per-track plugin remove: GUI
  extension `destroy` plus dropping the parent `NSWindow`, leaving `created =
  false` so the next `show` rebuilds from scratch. This is what mainstream hosts
  do, and it is the point of the whole thing: a merely hidden editor keeps the
  plugin's *own* repaint/parameter-poll timers running (JUCE `Timer`s and the
  like, which the host cannot stop), so several hidden editors cost measurable
  idle CPU for UIs nobody is looking at. Only the **view** dies — parameters,
  preset and the audio processor are untouched, so the instrument keeps playing
  and `save_state` is unaffected. The cost is rebuild latency on reopen (tens of
  ms; a few hundred for a heavy UI) and the loss of view-local state such as
  scroll position or which editor tab was open. `teardown_gui` stashes
  `PluginWindow::frame_top_left` in `ClapEditor::window_top_left` and
  `create_embedded` hands it back to `PluginWindow::new`, so a reopened editor
  lands where the user left it instead of re-centering; `PluginWindow::new`
  centers only when there is no remembered position (the first open).
  Each frame `pump(yield_to_main)` also calls
  `PluginWindow::set_level(editor_level(visible, yield_to_main))` (`window.rs`,
  `EditorLevel`): a shown editor window `Float`s at `NSFloatingWindowLevel` —
  above the main window, so adjusting a track fader / transport doesn't send it
  behind — but is `Normal` (`NSNormalWindowLevel`) when Stev is not the
  frontmost app, so it never hovers over unrelated windows, and `Behind` while a
  project dialog is open on the main window (Save As, the unsaved-changes
  prompt — `060`) or the settings modal is up (`⌘,` works from an editor), so
  neither is hidden behind it: `Display` passes `yield_to_main` =
  `Display::main_window_modal` to every editor's pump. Lowering alone
  isn't enough — a window dropped to `NSNormalWindowLevel` keeps its place on
  top of the normal windows (found in testing 2026-10-05) — so `Behind` also
  `orderBack`s a shown window, and the main window is raised and given the
  keyboard the frame *after* the dialog opens, once the pump has lowered the
  editors (`sync_main_window_modal`; this matters for ⌘Q or ⌘, pressed in an
  editor). `set_level` only touches AppKit on a change (`Cell<EditorLevel>`
  guard). `editor_level` reads
  `NSApplication::isActive` — a per-frame poll, deliberately not an
  activation-notification observer (the codebase avoids AppKit observers — see
  the exit-shutdown notes).

## Module layout

### Format-agnostic core

| File | Responsibility |
|---|---|
| `mod.rs` | `start_plugin_host` (build `InstrumentMixer`, `EngineHandle::add_source` it into the audio engine, spawn the `"plugin-host"` thread), `start_plugin_catalog_scan` (spawns the `"plugin-catalog-scan"` thread, reached through `PluginAudioHandle::start_catalog_scan`), `load_instrument` (**the one place a format is chosen** - dispatches on `entry.format`, then `Insert`s the returned voice), `PluginAudioHandle` (`cmd_tx` / `voice_back_rx` / `shutdown` / `activation()` (the rate and mode a plugin is activated for now) / `reactivate` / `insert_ready` / `repaint` - the egui context slot `start_plugin_host` is handed once, so `load_instrument` takes no format-specific arguments - / `ui_wake`), `LoadedInstrument`, `reclaim_voices` (the `"plugin-host"` thread loop: drops removed voices, passes returned ones to the UI as `VoiceBack::Returned`, and makes the UI wakes `UiWake` asks for), `VoiceBack` / `ReturnedVoice` / `ReadyVoice` (a voice held for an audio restart's insert; `PreparedInstrument::into_ready` makes one from a reload). Voices are built for `core::audio::MAX_FRAMES`. |
| `voice.rs` | The `InstrumentVoice` trait, `Activation` / `ProcessMode` (what a voice was activated for: its rate, and real time or offline) and `VoiceMix` - the mixer-owned `sleeping` / `rendered` flags and gain-ramp endpoints every voice carries. Also `note_reset_messages`, the burst `queue_note_reset` queues into every new voice. They live on the voice rather than in a parallel array in the mixer because the render pass is the loop spread across worker threads, where each worker may only touch its own voice. |
| `editor.rs` | The `InstrumentEditor` trait - the `!Send` main-thread half. `close` (= `teardown_gui`) and `toggle` (on `is_open`) are default methods, so a format supplies only `is_open`. `set_title` names the window, open or not: `<plugin> — Track N` by the track's position, which `Display::sync_editor_titles` sends again whenever the tracks change, since the plugin keeps its slot. |
| `buffers.rs` | `AudioIoLayout` (a plugin's declared channels per input/output port or bus; `new` applies the one-stereo-output fallback) and `PortBuffers` - the `[port][channel]` buffer set every voice renders into: silent input feed, capacity-reserved outputs, `prepare_outputs(frames)`, `main_sample` (port-0-only, mono/empty/out-of-range-safe - what the mixer sums) and `main_output_silent`. Each format builds its own FFI view over it. Unit-tested. |
| `mixer.rs` | `InstrumentMixer` (`impl AudioSource` - the audio-callback state: `[Option<Box<dyn InstrumentVoice>>; MAX_TRACKS]`, the `pending` scheduling buffer and per-block dispatch, the render/sum two-pass split, the per-track gain ramp, summed into the engine's `mix`, the audio export's tap fed from the summing pass, and the track meters' `MeterBallistics` per slot and channel), `PluginHostCommand`, `within_block_offset`. `AudioClock` lives in `core::audio`. Unit-tested: the pending sort's note-off/note-on ordering, `within_block_offset` clamping, the partition-point sub-block selection, and (with `test_voice::ConstantVoice`) the meter reading after the fader and balance and falling for a muted or sleeping voice. |
| `meter.rs` | `MeterBallistics` / `BlockDecay`: the track meters' peak, RMS and peak-hold ballistics, stepped once per block per slot and channel by the mixer's summing pass and published as `core::audio::meter::ChannelLevel`s (`archive/310-audio-meters.md`). Unit-tested: instant attack, the 20 dB/s fall at any block size, RMS settling on a sine and a square, the hold's 1.5 s then fall, a higher peak's jump, silence ending at zero. |
| `note_ids.rs` | `NoteIds`, the format-agnostic table pairing each sounding note-on with the id its off repeats, per `NoteSource`. "No note" is `None`: VST3 turns it into `-1`, and CLAP drops the off (§ Native CLAP notes). |
| `test_voice.rs` | `#[cfg(test)]` `ConstantVoice`, a format-free `InstrumentVoice` playing a constant, shared by the mixer's and the export tap's tests. |
| `transport.rs` | `TransportState` (the shared atomics) and `BlockTransport` (the plain `Copy` snapshot taken once per block and handed to every voice, in app-native units - ticks and microseconds-per-quarter - plus `bpm()`, `bar_number()` and `bar_start_beats()` - the bar maths in the project's `Meter`, carried in the snapshot from the `SharedAtomics.meter` atomic, floored for a pre-roll playhead; `bar_start_beats` is in quarter notes). Each format converts it in its own `render_block`; that conversion is a handful of float ops, so doing it per voice rather than once per block costs nothing and keeps every plugin type out of the mixer. Unit-tested. |
| `catalog.rs` | `PluginFormat` (label - which is also its `Audio/Plug-Ins` subdirectory), `BUNDLE_FORMATS` (the formats Stev finds bundles of, CLAP and VST3, with their extensions), `PluginCatalogEntry { format, bundle_path, plugin_id, name, vendor }` (`vendor` empty when the plugin names none; CLAP's descriptor `vendor`, VST3's class or factory vendor, AU's registered `Manufacturer: ` prefix; the browser's Plugins category groups by it, `690`), `ScanFailure { kind, detail }` and `ScanFailureKind` (crashed, hung, threw, would not load: why a bundle's scan failed, shared by the formats, `660`), `FailedPlugin { format, bundle_path, failure }` (a failed bundle as the browser lists it, named by its file stem), `PluginCatalog { entries, failures }` (what a scan found, each list sorted by name ignoring case, then format), `CatalogScan` (`Launch` or `Rescan`), `installed_bundles` (the shared depth-capped bundle walk over the install roots - what each bundle format's scan calls), `scan_catalog` (runs every format's scan and reports the merged catalog **once per format** at launch — VST3 is slow enough that waiting for it would hide the CLAP plugins too — and once at the end for a rescan, so the browser keeps its old list meanwhile; `merge_scans` takes the scans as functions so each only starts after the previous one's delivery), `available_bundles_hint`. Runs on the background `"plugin-catalog-scan"` thread, result held in `Display::plugin_catalog`. Unit-tested. |
| `export.rs` | The audio export's tap (§ Audio export): `ExportTap` (the mixer's half: takes the sequencer's `ExportMark`s and resolves them with `scheduled_frame`, `begin_block` / `tap` (or `tap_silence`) / `end_block` push each exported slot's raw samples and the gained mix, for an offline block only, waiting for room in a ring instead of dropping), `export_span` (the part of a block inside the export), `ExportShared` (the `ended` export id and silent-slots atomics the writer reads, the `begun` id the render sets with its first step, and the `given_up` id either side sets), `tap_missing` (silence for a slot with no voice, reported), `export_tap` (builds the tap and one ring per slot plus the mix, about a second of stereo each, at start-up). Unit-tested with a fake voice. |
| `export_writer.rs` | The `"audio-export"` thread: `start_export_writer`, `ExportWriter::write` (one `WavWriter` per stem plus `Mix.wav`, the engine asked to render the run offline, the rings drained every 5 ms until the mixer has ended that export's id, then `SequencerCommand::AudioExportWritten`), progress into `AudioExportAtomics::written_ms`, `stop_reason` (3 s with nothing from the mixer once the render has begun, 20 s for it to begin, then `ExportShared::give_up`). `ExportRender` is the run as the engine renders it (`audio::OfflineRun`): `advance` sends the `"sequencer"` thread an `ExportStep` and waits for its answer, `is_done` reads the mixer's end. A failed file stops being written but its ring is still drained. It never removes files: a cancelled or stopped run's go in the handler (`event_handlers/audio_export.rs`). Unit-tested: draining across the ring's wrap, a failed write, a written export on disk, an abandoned export's leftovers, `stop_reason`, the render's steps. `offline_tests.rs` (tests only) runs a whole export on one thread, a real `Sequencer` through the engine's offline loop, this mixer and the tap: the length to the sample, Esc. |
| `idle.rs` | `SilenceIdle`, the observed-silence idle rule for a format with no sleep signal (VST3, AU): sleep after `MIN_SILENT_SAMPLES` of digital silence and the plugin's tail, an infinite tail never, a heartbeat every `HEARTBEAT_SAMPLES` while asleep, a per-track stagger (`180` § Rendering a block). Unit-tested. |
| `param_range.rs` | `ParamRange`, a parameter's plain range and whether it is stepped, mapping plain <-> the knobs' normalized 0…1 (CLAP, AU). Unit-tested. |
| `guard.rs` | `Thrown`, where a format's C++ shim writes what a plugin threw, and `Thrown::message` (`"<call> threw <type>: <what>"`). The shims (`vst3/guard.cpp`, `clap/guard.cpp`, `au/guard.cpp`) share `guard.hpp`: the `try` around a call and the description of the throw (§ A plugin that throws). |
| `ui_wake.rs` | `UiWake` - wakes the reactive UI from the audio thread, which can't take `request_repaint`'s lock: a flag and an `unpark` of the `"plugin-host"` thread, which makes the call. Every CLAP host callback wakes the UI through it, since `request_callback`, `request_resize` and `closed` may come from any thread. Unit-tested. |
| `shutdown.rs` | `HostShutdown` - app-exit coordination (`requested` + `in_process`), one instance shared by the mixer and the reclaim thread. Unit-tested. |
| `window.rs` | `FALLBACK_SIZE`, `editor_title`, `EditorLevel` / `editor_level`, `NATIVE_VIEW`; positions as `egui::Pos2` in screen coordinates, sizes in points (AppKit scales the view). `PluginWindow` - a minimal native `NSWindow` parent for an embedded plugin GUI; `show` (`orderFront:`), `is_visible`, `frame_top_left` / a `top_left` argument to `new` (position carried across a close/reopen), `set_title`, `set_content_size` (anchored at the top-left corner), `take_closed` (the title-bar close button, refused by the `CloseInterceptor` delegate so the editor can tear down first, or the window off screen by any other route while Stev is not hidden); an `EditorWindow`, whose `keyDown:` hands on what the plugin didn't use (`editor_keys`). `embed` / `unembed`: a view the host was handed (an AU's), put in as the content view's child at its corner, the window fitted to it and its own resizes followed at once, inside its frame notification (`FrameObserver`, `fit_to_view`); the content view's autoresizing is off, so the window never sizes the view (with it on, NI's editors ran away, growing and shrinking without end). It is closed by `Drop`, not hidden - there is no `hide`. Format-agnostic. |
| `editor_keys.rs` | How keys get from an embedded editor to Stev. The queue, `take_editor_keys`, `install_editor_keys`, `wake_ui`; `forward_unused_key` (from `window.rs`'s `keyDown:`) queues a raw `KeyPressed`, read by `take_editor_keys`. The project chords come through the File menu instead (`view/appkit.rs`, `650`). See the module doc and the caveat below. Format-agnostic. |

### `clap/` - the CLAP format

See also `180-vst3-host.md` for `vst3/`, and § Audio Units for `au/`.

| File | Responsibility |
|---|---|
| `mod.rs` | `scan_catalog()` (a rescan is the same scan: CLAP caches nothing) and `load(handle, track, entry, state) -> LoadedInstrument` - CLAP's two entry points, the only items the core calls. The `UiWake` the host needs comes from `handle.ui_wake`. |
| `discovery.rs` | `scan_catalog()` -> `PluginCatalog` - walks the installed `.clap` bundles (via the shared `catalog::installed_bundles`), loads each bundle's factory, enumerates descriptors. A bundle that won't load or exposes no factory is listed as a failure (`would not load`), and one that throws from its entry or factory as `threw` (§ A plugin that throws), with a warning saying why; nothing is cached across launches, so it is tried again at the next launch or Rescan. Also owns `ENTRY_CACHE` / `cached_entry` - the process-wide `PluginEntry` cache shared with `engine::load` (see below). |
| `engine.rs` | `load(bundle_path, plugin_id, sample_rate, max_frames, wake, state)` - get the bundle's entry via `discovery::cached_entry`, pick the descriptor (display name via `discovery::descriptor_name`, shared with the catalog), instantiate, apply the persisted CLAP `state` blob, query the audio-port layout (`query_audio_io` -> `AudioIoLayout`, before activation) and the parameters (`read_parameters` -> `ParamValues`), activate. Returns `LoadedPlugin { instance, processor, io, params, name }`. No hardcoded plugin consts. |
| `guard.rs` | The entry and plugin factory `clack-host` calls, made through C++ trampolines (`guard.cpp`) that catch a throw: `load_entry` (the bundle's executable found through `CFBundle`, its library opened, a `GuardedEntry` handed to `PluginEntry::load_from`) and `watch` (runs a `clack-host` call and returns the throw the shim kept during it). `clap_abi.hpp` declares the CLAP structs the shim needs; `guard_test.cpp` holds what its tests call, linked into the test build only (§ A plugin that throws). |
| `host.rs` | `StevClapHost` (`HostHandlers`) + `ClapHostShared` / `ClapHostMainThread`; log + gui + timer + state + params + thread-check host extensions (params: `request_flush` wakes the voice, `rescan` marks the values to read again; thread-check: main = AppKit main thread, audio = threads marked by `core::audio::enter_render_thread` — the `cpal` callback and every `WorkerPool` worker); `Timers` helper (unit-tested). |
| `editor.rs` | `ClapEditor` - owns one `!Send` `PluginInstance` and `impl InstrumentEditor`; `create` (lazy, on first show), `show` / `is_open`, per-frame `pump`, `save_state` (CLAP `state.save` for persistence), `teardown_gui` (GUI `destroy` + window drop + remember its position - used by both `close` and a per-track remove), `deactivate` (after the voice-dropped ack), `reactivate` (deactivate and activate again at a new rate, through `ClapVoice::reactivated`), and the knobs' parameter methods over `EditorParams`. |
| `params.rs` | How the knobs reach a plugin's parameters (`400` § Phase 3 as built): `ParamRange` (plain <-> normalized), `ParamValues` (every value in force, reading `ParamReport`s as `ParameterGesture`s), `ReportFeed` (the `OutputEventBuffer` `process` writes to), `bridge` -> `EditorParams` / `VoiceParams`, the two rings' ends. Unit-tested: the mapping, the output-event parsing, the bridge. |
| `voice.rs` | `ClapVoice` - `impl InstrumentVoice`; per-plugin audio state, `new` takes the plugin's `AudioIoLayout` and builds a `PortBuffers` to match (sized with `buffers::channel_total`). `queue_param` and the block's moves and reports go through `VoiceParams`. Also the private `midi_bytes_to_clap_event` (takes a sample offset), `push_note` (a MIDI note -> native events with ids, § Native CLAP notes) and `transport_event` (`BlockTransport` -> CLAP `TransportEvent`). Unit-tested: the event translation (incl. the note-reset burst), the note translation, the transport translation. |

### `au/` - the Audio Unit format

| File | Responsibility |
|---|---|
| `mod.rs` | `scan_catalog()` (the registry's instrument AUs, `aumu`) and `load(handle, track, entry, state, activation)`, through `load_component` (the tests' way in). |
| `component.rs` | `ComponentId` (subtype and manufacturer; `plugin_id` `aumu/<subtype>/<manufacturer>`, a code that isn't four printable characters as `0x…`), `installed()` (AUv3 skipped until `680` phase 2), `find`, the registered name split at `: ` into the vendor and the name shown (`split_name`). |
| `guard.rs` + `guard.cpp` | The main-thread calls through the C++ `try`: instance new and dispose, initialize and uninitialize, property get/set, parameter get/set, `AUParameterListenerNotify`, the Cocoa view factory's `uiViewForAudioUnit:withSize:`; `describe_status` (an `OSStatus` as its four-character code where it is one). |
| `unit.rs` | `AuUnit`, a `Copy` handle on the instance: `activate` (max frames, stereo non-interleaved `f32` out or the unit's own channel count, offline render, a silent input feed, initialize), `deactivate`, the host callbacks, the tail, `save_state` / `restore_state`, `dispose`. |
| `voice.rs` | `AuVoice` — `impl InstrumentVoice`: queued MIDI through `MusicDeviceMIDIEvent` and parameters through `AudioUnitScheduleParameters`, at their sample offsets, then `AudioUnitRender` into the shared `PortBuffers`; `SilenceIdle`. |
| `editor.rs` | `AuEditor` — `impl InstrumentEditor`: the unit's lifetime, the Cocoa view (`kAudioUnitProperty_CocoaUI`'s factory) in a `PluginWindow`, the knobs' parameter methods, and the `AUEventListener` on the main run loop that turns the editor's moves into `ParameterGesture`s. |
| `host_clock.rs` | `HostClock`: each block's `BlockTransport`, published as atomics before the render, and the host callbacks (beat and tempo, musical time, transport state) that read it. |
| `params.rs` | The global-scope writable parameters: names, defaults and `ParamRange`s. |
| `state.rs` | A property list to binary plist bytes and back. |
| `ffi.rs` | What `objc2-audio-toolbox` leaves out: `AUEventListenerCreate`, `AUEventListenerAddEventType`, `AudioUnitScheduleParameters` and their types. |
| `tests.rs` | Apple's `DLSMusicDevice`, which every Mac has: a note sounds, a silent voice sleeps, state round-trips, a bad state leaves the default, an offline reactivation at another rate, a scheduled parameter. |

## Audio Units

Instrument AUs (`aumu`), AUv2 in process (`680-audio-units.md`, phase 1; AUv3
and out of process are its phase 2). What AU does differently from CLAP and
VST3:

- **Listed from the registry, not a bundle walk.** `AudioComponentFindNext`
  runs no plugin code, so AU has no scan child, no cache and no scan failures:
  a broken AU fails when it loads. The refresh button lists them again.
- **No bundle path.** An AU is its component description: `bundle_path` is
  empty and `plugin_id` is `aumu/<subtype>/<manufacturer>`, which is how a
  project names it (format 2, `620`).
- **MIDI as played**, bytes with their sample offsets, as CLAP; no note ids,
  so a live note and a clip note on one pitch are one note to the plugin.
- **Idle from observed silence**, as VST3 (`idle.rs`), with the AU's
  `kAudioUnitProperty_TailTime` (over 60 s counts as infinite).
- **The transport is asked for**: the plugin calls the host callbacks during
  its render, answered from the block's `BlockTransport` (`host_clock.rs`).
- **State is `ClassInfo`**, a property list stored as a binary plist, set just
  after `AudioUnitInitialize` (many AUs rebuild their parameters there).
- **One object is both processor and editor model**: a knob sets the
  parameter on the unit and notifies its other listeners, and following a
  played move only notifies them (the scheduled move already set it); the plugin's own
  editor reports moves and gestures through an `AUEventListener` on the main
  run loop.
- **Reactivation** is `AudioUnitUninitialize`, the new format, rate and offline
  flag, `AudioUnitInitialize`, state kept (`480`'s path).
- **Not yet**: the device workgroup (`680` decision 14, left for later).

## Channels

Every ring the mixer touches on the realtime `cpal` audio callback thread is an
`rtrb` SPSC ring, not a `crossbeam_channel` — a channel's internal segment
allocate/free isn't safe there. That covers the command feed (`cmd_rx`), both
MIDI feeds (`clip_instrument_midi`, `live_instrument_midi`, drained), and the
removed-voice hand-off (`dead_tx`, pushed — see the `PluginAudioHandle` table
below). `rtrb` is *strict* single-producer: a `Producer`/`Consumer` half isn't
`Clone`, unlike a `crossbeam_channel` `Sender`/`Receiver`, so a feed with two
logical producers (clip + live) can't share one ring — it needs two.

Defined in `shared_channels.rs` / created in `setup.rs` (a consumer is
dropped when the plugin host fails to start — a push then fills the ring
once, and fails from then on):

| Channel | Direction | Payload |
|---|---|---|
| `clip_instrument_midi_tx/rx` | `Sequencer` → mixer | `ClipInstrumentEvent { track, message: Midi3, when }` — `when` is `At(Instant)` for a scheduled tick, `Immediate` for a seek / stop note-off |
| `live_instrument_midi_tx/rx` | `MidiInputForwarder` → mixer | `(track_idx, Midi3)` live keyboard, tagged by `SharedAtomics.live_instrument_target`. No timestamp — played at the head of the callback, deliberately un-delayed |
| `export_step_tx/rx` | offline render (`ExportRender`, on the `"audio-engine"` thread) → `"sequencer"` thread | `ExportStep { until, answer }`: play the export run's ticks due before a block's first instant; the answer (`true`, or `false` with no run any more) comes back on the step's own channel before the block is rendered. A `crossbeam_channel`: nothing real-time is on either end (§ Audio export) |

`MidiInputForwarder` wraps its `Producer` in `Arc<Mutex<_>>` — not for the
audio thread's sake (the lock is only ever taken on the MIDI-input thread),
but because `forward_messages_to_named` can run again for a port reconnect
and each call needs to move a fresh handle into a new callback closure, which
a bare non-`Clone` `Producer` can't provide.

Created in `setup_shared_atomics` / `setup.rs`:

| Atomic | Written by | Read by |
|---|---|---|
| `live_instrument_target: Arc<AtomicI32>` | `Display::set_live_instrument_target` | `MidiInputForwarder`'s input callback, to tag live-thru sends |
| `track_mix: Arc<TrackMixAtomics>` (`[AtomicU32; MAX_TRACKS]` × 2 for volume/pan `f32` bits, `[AtomicBool; MAX_TRACKS]` × 2 for mute/solo, `[AtomicU64; MAX_TRACKS]` for the last note-on's time + velocity, `[[LevelAtomics; 2]; MAX_TRACKS]` for the audio meter's peak / RMS / hold per channel as `f32` bits, `[AtomicU32; MAX_TRACKS]` `meter_resets` counts) | `Sequencer::set_track_volume` / `set_track_pan` / `toggle_track_mute` / `toggle_track_solo` (sequencer thread), reset by `new_project` | volume/pan: `InstrumentMixer::render_into` once per block (gain per voice) + `Display::draw_arranger_view` once per frame. mute/solo: `Sequencer::tick` / `chase_notes` (gate note emission, both output routes) + `Display` (draw the S/M buttons). `note_on`: stamped by `Sequencer::tick` / `handle_midi_input`, read by `Display` for a MIDI Out track's meter (`030` § Arranger Track Header). `audio_level`: written once per block by `InstrumentMixer::render_into`'s summing pass, read by `Display` for a plugin track's meter. `meter_resets`: bumped by `reset_meter` (from `reset_slot_mix`, which also clears `note_on`), read once per block by the mixer to empty that slot's meter. |

Created in `main` inside the macOS block, carried by `PluginAudioHandle`:

| Channel | Direction | Payload |
|---|---|---|
| `cmd_tx` → `cmd_rx` | `Display` → mixer | `PluginHostCommand` (Insert / Remove / Return) — an `rtrb` ring (same realtime-consumer reasoning as the MIDI feeds above) |
| `dead_tx` → `dead_rx` | mixer → `"plugin-host"` reclaim thread | `LeavingVoice`: `(track, Option<Box<dyn InstrumentVoice>>, VoiceExit)` — a removed voice dropped off the audio thread, a returned one passed to `Display` (`None` when a `Return` found the slot empty: every `Return` is answered). An `rtrb` ring (`DEAD_VOICE_RING_CAPACITY` = `3 * MAX_TRACKS`, a rate change's Returns on top of a project reload's Removes): the mixer pushes from the audio callback, so it can't be a `crossbeam_channel` whose `send` may allocate. Traffic is only user-driven Insert/Remove and a rate change's Returns, never per-block |
| `voice_back_tx` → `voice_back_rx` | `"plugin-host"` reclaim thread → `Display` | `VoiceBack`, in the order the voices left: `Dropped(track)`, the ack, after which `Display` deactivates + drops the instance; or `Returned(track, voice)`, to reactivate |
| `add_source` ring | `start_plugin_host` → audio engine | `Box<dyn AudioSource>` (the `InstrumentMixer`) — handed to the running engine once, an `rtrb` ring in `core::audio::engine` |

Created by `Display::start_plugin_catalog_scan` (from `main`, and again by `Display::rescan_plugins`):

| Channel | Direction | Payload |
|---|---|---|
| `plugin_catalog_rx` | `"plugin-catalog-scan"` thread → `Display` | `PluginCatalog` — once per format at launch, once for a rescan, each the whole catalog so far; `pump_instrument_editors` keeps the last and drops the receiver when the sender goes |

### Process-wide entry cache

`discovery::ENTRY_CACHE` (a `Mutex<HashMap<PathBuf, PluginEntry>>`, not a
channel) caches every bundle `PluginEntry` this process has loaded, keyed by
bundle path. `PluginEntry` is `Send + Sync + Clone` — only `instantiate()`'s
resulting `PluginInstance` is `!Send` — so both `scan_catalog()` (background
thread) and `engine::load()` (main thread, per plugin pick / per instrument
track on project load) go through `discovery::cached_entry(bundle_path)`
instead of loading the dylib directly. A bundle's dylib-load + CLAP `init()`
therefore happens **at most once per app run**: after the catalog scan has
reached a bundle, picking one of its plugins (or restoring several tracks
that share it) skips straight to `instantiate()`/`activate()`. Never evicted
for the process lifetime — consistent with a plugin installed while the app
runs not being picked up until restart (already true of the catalog itself).
The entry is loaded by `guard::load_entry`, not `PluginEntry::load`, so its
calls are guarded (§ A plugin that throws).

### A plugin that throws

A CLAP plugin is usually C++, and one may let an exception out of a call into
it. Rust cannot catch one: it aborts the app (`180` § A plugin that throws,
#53). For VST3 Stev makes each call from a C++ shim; for CLAP `clack-host`
makes them, so Stev hands it tables whose functions are that shim
(`clap/guard.cpp`, `docs/670-clap-throw-guard.md`):

- **The entry.** `load_entry` opens the bundle's library with `clack-host`'s
  `LibraryEntry` (which reads `clap_entry` and calls nothing) and wraps it in
  a `GuardedEntry`, an `EntryProvider` owning a copy of the entry table whose
  `init` and `get_factory` are trampolines. `init` and `get_factory` are told
  nothing that says which bundle they belong to, so each bundle claims one of
  256 slots, each with its own pair of trampolines holding its originals. With
  none free the bundle loads unguarded, with a warning. `deinit` is the
  plugin's own.
- **The plugin factory.** The slot's `get_factory` returns a wrapped
  `clap_plugin_factory` for the plugin factory id: a table of trampolines
  followed by the original, which each finds through its `this`.
  `get_plugin_count`, `get_plugin_descriptor` and `create_plugin` are guarded.
  Any other factory id gets the plugin's own pointer.

A trampoline that catches returns what the call returns for a failure (false,
or null) and keeps the throw in a thread-local, the first since it was last
read. `guard::watch` clears it, runs the `clack-host` call, and reads it, returning the throw as `Err` in place of the call's result: the
scan lists the bundle as `threw` with the text, and a load fails with it,
e.g. `'…/Thrower.clap': create_plugin threw std::runtime_error: thrower:
create`, whatever `clack-host` made of the failed call. A factory that threw
fails the bundle even if some descriptors came back: the plugin is in no
known state. A library whose `init` threw is left mapped (`GuardedEntry`'s
`drop`), as VST3 leaves such a module. Nothing is remembered: a rescan or a
later load calls it again.

**Not guarded: the plugin's own calls**, `init`, `activate`, `destroy` and
every extension (`state.load` among them). Its `clap_plugin*` is the
instance's identity: a copy of its table would be the pointer `clack-host`
passes to every later call, extensions included, and a plugin that finds its
object from that pointer rather than `plugin_data` would read the copy.
Writing trampolines into the plugin's own (`const`) table is undefined
behaviour. A throw there still closes Stev, until `clack-host` offers a way
(#58, asked upstream in [prokopyl/clack#106](https://github.com/prokopyl/clack/issues/106)).

`fixtures/plugins/thrower/` builds a `Thrower.clap` that throws at the stage
`STEV_THROW_AT` names, for checking this by hand.

## Sample-accurate scheduling

The path from a sequencer tick to a plugin event carries a monotonic
`std::time::Instant` end to end, so a clip note lands at the output sample its
musical position calls for instead of being quantised to the audio-block
boundary.

1. **`Clock`** (`core/clock.rs`) credits musical time from the *real* elapsed
   nanoseconds between timer firings (`Clock::musical_credit_ppqn_us`), not a
   nominal 1 ms — this also removed a ~1.6 % tempo error on Apple Silicon, where
   the old mach timer's period was stretched to ~1.016 ms. Each tick a firing
   produces gets an intended `Instant`, linearly interpolated across the firing's
   elapsed span (`Clock::tick_offset_ns`), and rides `tick_tx` as
   `ClockTick { at, tick }`. A firing's elapsed time is clamped
   (`MAX_ELAPSED_NS`, 100 ms) so a debugger pause can't dump a huge tick burst.
2. **`Sequencer::tick(at)`** stamps each `Instrument` track's clip events with
   `EventTime::At(at)` onto the `rtrb` clip ring.
3. **The audio engine** (`core/audio/engine.rs`) calls `AudioClock::observe`
   once per callback — `Instant::now()` at entry mapped onto the `steady` sample
   counter, anchored on the first callback then nudged by `ALPHA` (0.05) of the
   observed error (hard re-anchor past `RESYNC_SECS`); this absorbs callback
   jitter and tracks device-vs-system clock drift without accumulating error.
   The engine then calls each source's `render_into(mix, frames, first_frame,
   &clock, now)` per sub-block (`frames` ≤ engine `MAX_FRAMES`; in practice one).
4. **`InstrumentMixer::render_into`** (`core/plugin_host/mixer.rs`):
   - Each clip event's `At(at)` becomes `RenderCtx::scheduled_frame(at)` =
     `frame_for(at) + schedule_delay`, never before the block start;
     every live event becomes `first_frame`; an `Immediate` event becomes
     `first_frame` *or the latest `target_frame` its track already has in
     `pending`*, whichever is later (`immediate_target_frame`) — so a stop / seek
     note-off can never overtake a clip note-on sent just before it that is
     still held one buffer ahead (it would strand that note-on). The delay (≈one
     buffer) is what lets an event that arrived slightly late still get a
     positive in-block offset. Events go into `pending` (pre-reserved
     `PENDING_CAPACITY`), sorted `(target_frame, seq)` — the `seq` tie-break
     stops a non-stable sort from putting a note-off before its note-on at one
     frame. Events past this block's end stay in `pending` for a later call.
   - `pending`'s sorted prefix of events due before `first_frame + frames` is
     drained into voices at `within_block_offset`, a `TransportEvent` is built
     (from `TransportState` atomics), the voices render one CLAP block at
     `first_frame`, their output is summed into `mix` **through the per-track
     volume/pan gain, forced to `0.0` for a muted / non-soloed track**
     (`target_gains()` from `track_mix`, ramped across the block — see the
     "Per-track volume / pan" and "Per-track mute / solo" bullets above), then
     `in_events` is cleared.

## Audio export

`⌘+⇧+R` (`010`) exports the arranger's time selection as a stem set for
a DAW: a WAV per audible plugin track plus `Mix.wav`, in a folder of its own
under `Stev/Exports` (`060` § On-disk layout). It is the playback path with
another caller and a tap on this mixer; nothing new renders audio or
schedules events. Built 2026-10-18/19 as a real-time playback run (the phase
plan, with the decisions behind it, is `archive/300-export-to-audio.md`);
since 2026-11-14 an **offline render** in virtual time, with the device
closed (`archive/490-offline-export.md`), the plugins switched to their offline
mode for it (phase 3, § The plugins' offline mode below).

### The plugins' offline mode

A plugin rendered faster than real time while it believes it is live can
get it wrong: a sampler streaming from disk drops the notes whose samples
haven't arrived. So every loaded plugin is told, for the run
(`archive/490-offline-export.md` decision 6):

- **The activation is the rate and the mode.** `Activation { sample_rate,
  mode }` (`voice.rs`) is what a voice was activated for, and
  `PluginAudioHandle::activation` what is wanted now: the stream's rate,
  and `ProcessMode::Offline` from the moment an export is asked for until
  it ends (`AudioExportAtomics::running`), `Realtime` otherwise. The mixer
  renders a voice only in blocks of its own activation
  (`voice_activations` against the stream's rate and `RenderCtx::offline`):
  a voice still told it is live is silent in the export's render, and one
  still told it is offline is silent on the device.
- **The switch is `480`'s reactivation path, whole.**
  `Display::return_stale_voices` asks back every voice whose activation
  isn't the wanted one, and the audio restart reactivates one per frame and
  puts them back together, as for a rate change. The panel is titled
  "Preparing export" while a run is on, "Restarting audio" for the switch
  back after it (`Display::audio_restart`).
- **VST3**: `ProcessSetup::processMode` and every block's
  `ProcessData::processMode` are `kOffline` (`component::process_mode`),
  set through the `setActive(false)` → `setupProcessing` → `setActive(true)`
  of `component::reactivate`. A plugin that refuses the offline setup is
  set up for real time instead and renders the export as it plays, logged;
  its voice carries the mode it was set up in.
- **CLAP**: the `render` extension (`clack-extensions`' `render` feature),
  `PluginRender::set` on the main thread between the deactivate and the
  activate of `ClapVoice::reactivated` (`engine::activate`), and only when
  the mode differs from the one the plugin was last told, so a load or a
  rate change never touches it. A plugin without the extension renders the
  same either way; one that declines keeps its mode and still renders,
  logged, and the voice records the mode it is really in
  (`ClapVoice::mode`), so the switch back tells it nothing.
- **The run waits for it.** Each frame the UI says whether a run's plugins
  are all in the mixer, offline (`Display::publish_plugins_offline` →
  `AudioExportAtomics::plugins_offline`),
  and the writer waits for that before it has the engine render
  (`ExportWriter::wait_for_plugins`). The handler wakes the UI as the
  run starts, so the switch begins on the next frame. Esc ends the wait
  (`AudioExportAtomics::cancelled`, set by `Sequencer::cancel_audio_export`:
  with no render yet there may be no mixer block to carry the closing marks
  to the writer), and so do 30 s of it (`PREPARE_TIMEOUT`): a switch that
  can't happen (no device open, so no voice can be asked back; a voice
  that never went back in; a window that isn't drawing) ends the export
  with "Export stopped: the plugins didn't switch to offline rendering".
  Either way the run was never rendered and its empty files go.
- **A plugin that needs real time refuses the export.** CLAP's
  `has_hard_realtime_requirement`, asked once as the plugin loads
  (`InstrumentEditor::needs_real_time`). The export key is answered in the
  footer, "Can't export: <plugin> needs real time", and nothing is sent
  (`Display::real_time_only_instrument`). Any loaded plugin counts, in the
  export or not: they are all switched.

### The run

- **What's exported.** `Sequencer::audio_export_plan` (`sequencer/audio_export.rs`)
  takes the selection's tick range exactly; the selection's tracks don't
  narrow it. A track gets a stem when its output is a plugin, it's audible
  under mute and solo (`track_audibility`, the mixer's own rule) and an
  unmuted clip of it overlaps the selection; an audible MIDI Out track is
  named in the footer as left out, its audio never reaching the app. It
  refuses with no selection and when nothing would be heard. Stems are the
  voice before its gain, at unity and centred; `Mix.wav` keeps the sketch's
  volume and pan.
- **What you hear is what you get** (2026-10-19, ending the plan at phase 3):
  every file starts on the selection's start and ends on its end, as in
  Ableton's Export Audio/Video. There is no tail detection: room for a reverb
  or delay to ring out is part of the selection, and nothing waits for the
  path to go quiet before the start either, so a tail still ringing from
  playback just before the export can reach the files' first moments. A
  short fixed pause between the stop and the play would be the small fix if
  that bites; measured silence at both ends stays `280` § Later.
- **The workflow** (`event_handlers/audio_export.rs`): plan, make the folder,
  `Sequencer::begin_audio_export` (the run, the loop state to restore, the
  export's id, the instant its time starts at), hand the files to the
  `"audio-export"` thread (`AudioExportJob`), then
  `TransportCommand::StartExport { tick: start }`: looping off, playback
  seeked to the selection's start with its notes chased, the transport
  reading as running, the cursor never moved. The writer's
  `SequencerCommand::AudioExportWritten` ends it: transport stopped (playback
  back at the cursor), loop state restored, the result in the footer. The
  export is a transport run, not an edit: no undo. With the plugin host
  failed to start it refuses ("Audio export needs the plugin host, which
  didn't start").
- **Rendered offline, in virtual time** (`archive/490-offline-export.md`). Nothing
  plays the run in real time. The writer, its files open and the plugins
  offline (below), has the engine
  render it (`AudioControl::render_offline` with an `ExportRender`): the
  `"audio-engine"` thread drops its stream, keeps the mixer and renders
  block after block as fast as the plugins compute
  (`Mixer::render_offline`), in blocks of the buffer the stream ran at, the
  mix thrown away. The engine's clock is anchored once, the run's start at
  the first frame rendered, and never observed. Before each block the
  engine has the `"sequencer"` thread play the ticks due before the block's
  first instant (`ExportStep` → `EventHandlers::step_audio_export`, answered
  before the block is rendered): tick `n` of the run carries `start + n ×
  tick length`, from the tempo in integers (`time::ticks_to_nanos`), and
  goes through the same
  `Transport::tick` and `Sequencer::tick(at)` a clock tick does. With the
  schedule delay at one block, those events land inside the block being
  rendered, as on a device that never runs late. Meanwhile the `"clock"`
  thread's ticks advance nothing (they still reach the recovery timer). When
  the mixer has ended the export the engine opens its stream again through
  the ordinary restart (`RestartCause::Rendered`, no footer line). The
  files are exact to the sample however slow the machine: there is no
  deadline to miss and no device cycle to drop.
- **The run's seek comes first.** `StartExport` is queued, on the
  `"sequencer"` thread, before anything can ask for a step, but `select!`
  takes its ready channels in no order. So the step arm
  (`sequencer_pump.rs`) first handles every transport command waiting and
  then every transport event, the run's seek and any jump queued before it
  included, and only then plays ticks. The clock's ticks and the run's steps
  share one tick path, `EventHandlers::play_tick` (the transport's tick, a
  wrap re-anchored, then the tracks).
- **No sound, and nothing that reads the wall clock.** The device is closed
  for the run. MIDI Out tracks sit it out whole (`Sequencer::tick` doesn't
  advance them and `chase_notes` skips them: the `"midiout"` queue would
  wait out the run's made-up instants in real time), so they send nothing,
  their meters stay down, and nothing is recorded as sounding or moved for
  the stop after the run to release or reset on the wire. The click
  gets no ticks. The DSP meter and the overrun journal record nothing.

### The tap

- **Marks.** `Sequencer::tick(at)` sends `ExportMark::Start { at, slots }` on
  the run's first tick, the selection's start, and `ExportMark::End { at }` a
  selection's length of ticks later, counted in the run's own ticks, on their
  own `rtrb` ring beside the clip feed. The mixer resolves each with
  `scheduled_frame`, exactly as a clip event's `At`, so the selection's first
  tick is sample 0 of every file. After the end mark nothing more is stepped:
  the transport rests on the selection's end while the mixer renders up to it.
- **Stems and mix.** Between the two frames (`export_span` cuts a block at
  either end), the summing pass pushes each exported slot's raw
  `sample(ch, f)` — before its gain, so unity and centred — to that slot's
  ring, and adds the same samples, gained by the block's ramp, to a mix
  scratch pushed to the mix ring. A slot with no voice, or one asleep or
  failed this block, pushes silence, so every file has the same length.
- **The mix leaves out the click.** `Mix.wav` is this mixer's own
  contribution to the engine mix; `MetronomeSource` is a separate
  `AudioSource` and never passes through the tap, so a forgotten `K` can't
  reach it. Both taps come before the engine's ±1.0 clamp, so the files keep
  float levels that were never clipped.
- **Only an offline block is tapped, and the writer is waited for.** The
  rings and the scratch are built once in `start_plugin_host`. The tap cuts
  nothing from a device's block (`RenderCtx::offline`), so it can wait: a
  ring with no room for a block is waited for, a millisecond at a time,
  until the writer has drained it. Nothing is ever dropped. The wait ends
  if the writer is gone or has given the export up.
- **An export id.** Each export's start mark and writer job carry the same
  id (`Sequencer::begin_audio_export`), and the mixer reports an end as the id
  it ended (`ExportShared::has_ended(id)`). A start clears the silent-slot
  flags, so the rendering thread is their only writer. An end that comes
  after the writer gave up on its export can't be read as the next one's, and
  the writer empties the rings before the job after an abandoned one.
- **A plugin that goes missing.** A slot with no voice for a block (never
  loaded, or removed mid-run by a crash or reload) pushes silence
  (`tap_missing`) and is reported, so the footer names its stem.

### While an export runs

The run blocks everything that would make the stems disagree with `Mix.wav`
or the export depend on anything but the arrangement
(`event_handlers/audio_export.rs`):

- **Commands.** `EventHandlers::audio_export_command` stands in front of every
  `SequencerCommand`, as the take session's does: only `EnterClip`,
  `ExitClip`, `FocusPane`, `SetTrackInstrumentState`, `CancelAudioExport` and
  the writer's `AudioExportWritten` go through; the rest answer "Finish or
  cancel the export first". `audio_export_transport_command` does the same
  for `TransportCommand`s, letting through only the run's own `StartExport`
  and `ToggleMetronomeMute` (the click never reaches the files). The run's
  closing `Stop` and `SetLoop` are sent once it has ended.
- **Live input.** `LiveInputRouter::route` has no plugin target while
  `AudioExportAtomics::running` is set, so nothing new reaches a plugin;
  `route_held` still sends a note held into the run its note-off, so it
  doesn't stick. MIDI-thru to the output port and the sequencer's
  capture buffer are untouched.
- **Esc.** `CancelAudioExport` marks the run cancelled and sends its missing
  marks stamped with the run's own time now, the instant of its next tick,
  never the wall clock's (`Sequencer::cancel_audio_export` →
  `close_audio_export`: the end, or with no start yet both), so the mixer
  ends the files within a block or two. Nothing more is stepped. The writer
  finishes them as usual, and its report
  ends the run as a finished one would — transport stopped, loop state back
  — with the handler removing the files and the folder. The cancel never
  crosses to the writer.
- **The mirror.** `AudioExportAtomics` (`running`, `total_ms`, `written_ms`)
  is what the threads besides the `"sequencer"` one see of the run. The
  `Sequencer` sets `running` and `total_ms` in `begin_audio_export` and
  clears `running` in `finish_audio_export`, so the run and its mirror can't
  disagree.
- **Progress and results.** The writer publishes the milliseconds
  written to `AudioExportAtomics::written_ms`; the transport reads as running
  throughout, so the UI's own running repaint shows it, and the footer draws
  `Exporting… 0:42 / 2:10 — Esc cancels` from it and `total_ms`, counting at
  the render's speed. The playhead sweeps the selection at that speed too,
  and the track meters follow the render. The result names the stems that
  came out silent for want of a plugin and the MIDI Out tracks left out;
  there are no overruns, xruns or dropped samples to report.
- **Nothing about the device can end the run.** No stream is open while it
  renders, so a device unplugged or a rate changed meanwhile is met when the
  stream reopens, by the ordinary restart; the files are written at the rate
  the run started at (`StreamStatus::sample_rate`). The Audio tab stays
  locked during an export (`archive/480-audio-settings.md` decision 10): a pick
  there would restart the engine under the run.
- **A run that stops advancing.** The writer gives a run up when the mixer
  has sent nothing for 3 s (`AudioExportOutcome::stopped`, `ExportShared::give_up`,
  which also stops the render pushing and waiting); the handler closes the
  run's marks, removes its files and the folder, and the footer says "Export
  stopped: the render stalled". Those 3 s count from the render's first step
  (`ExportShared::begin`), not from the job: the engine thread may be in the
  middle of a restart when it is asked. A render that hasn't started within
  20 s never will ("… the render never started"). The render itself stops,
  and the engine reopens its stream, when the `"sequencer"` thread has no
  run any more; when a step isn't answered within 2 s it gives the export up
  itself, and the writer stops at once. After a run the `"audio-engine"`
  thread takes its audio-thread mark off again (`leave_render_thread`).

## Per-track teardown ordering

`clack` leaks a `PluginInstance` (safely) if it drops while its
`StoppedPluginAudioProcessor` still holds an `Arc` clone. So removing a track's
plugin is a handshake:

1. `Display::park_track_instrument` (live state kept first) / `remove_slot_instrument` —
   `InstrumentEditor::teardown_gui` (destroy GUI), send
   `PluginHostCommand::Remove { track: slot }`, stash the editor in
   `pending_instance_drop` under the slot.
2. Mixer takes the voice out of its slot → `dead_tx`.
3. The `"plugin-host"` reclaim thread (`reclaim_voices`) drops the `Box<dyn InstrumentVoice>`
   (drops the processor, off the audio thread) → `VoiceBack::Dropped(track)`.
4. `Display::pump_instrument_editors` drains the ack → `InstrumentEditor::deactivate`
   (`instance.try_deactivate`, now that the processor Arc is gone) → the editor
   drops, cleanly destroying the instance.

Between steps 1 and 4 the track is silent (mixer slot empty) but the instance is
still alive and idle — safe.

A plugin removed while its voice is out of the mixer to be reactivated
(`archive/480-audio-settings.md`) sends no `Remove`: there is nothing in the slot to
drop. A voice the audio restart already holds, back or reactivated, is
dropped there and then, and the instance deactivated after it
(`AudioRestart::forget`). One still on its way finishes a
`pending_instance_drop` entry when it comes
(`Display::take_back_voice`: voice dropped, then `deactivate`). Both kinds of
ack come on one channel in the order the mixer let a slot's voices go, which
is the order they were removed or asked back, so each finishes the slot's
earliest entry (`take_pending_drop`).

## Track add / remove

Adding or removing a track (`050-undo-redo.md` § Track add / remove) never
moves a voice: engine state is keyed by slot (above), a removed track frees
its slot, an added one takes the lowest free one.

- **Remove** (`Delete` with the track headers focused, the output menu's `Delete track`, or the undo of an add).
  The sequencer lifts the track and first releases its sounding plugin notes on
  its slot (clearing that slot's `InstrumentNotes`). The handler sends
  `UiEvent::SlotInstrument { slot, track_id, instrument: None }` for every
  removed track; `Display::sync_slot_instrument` → `park_track_instrument`
  does nothing if the slot holds no plugin, else saves the live plugin's state
  (`InstrumentEditor::save_state`) into `InstrumentHost::parked_states` under
  the track id and the plugin (`ParkedKey`) and tears the plugin
  down by the ordinary handshake above. No voice is parked anywhere, and the
  parked state never leaves `Display` (the sequencer's `InstrumentRef.state`
  stays as of the last ⌘S, which re-captures every loaded plugin anyway).
- **Restore** (the undo of a remove, the redo of an add). `restore_track` puts
  the track back in its own slot (or the lowest free one); the handler sends
  `UiEvent::SlotInstrument { slot, track_id, instrument }` (`None` for a
  MIDI-Out track, which changes nothing), and `Display::sync_slot_instrument`
  → `restore_slot_instrument` reloads the plugin into that slot with
  the editor closed — from the parked live state if there is one, else from
  `instrument`'s blob — the project-load path (`load_slot_instrument` with
  `picked: None`). So undo brings the plugin back as it was when the track
  left, not as of the last save. Keyed by slot, it doesn't depend on
  `Display`'s track mirror being up to date. A plugin that is no longer
  installed is logged and the track stays an italic, not-loaded plugin track.
- **A project load** puts every track back in slot = position
  (`Sequencer::new_project`), and `sync_instruments_to_tracks` drops every
  parked state and swaps the staged plugins into their slots
  (`ProjectLoaded`'s `instruments` are `(slot, InstrumentRef)`; § Project
  persistence).

## App-exit shutdown (`shutdown::HostShutdown`)

`eframe::run_native` never returns — AppKit's `terminate:` calls
`exit()` right after `App::on_exit`, and `on_exit` itself runs **nested inside**
AppKit's own `-[NSApplication terminate:]` notification post (winit's
`app_will_terminate` is an observer callback for that same post, on the same
thread). `Display::on_exit`:

1. `handle.shutdown.request_and_wait()` — sets `requested`, unparks the
   `"plugin-host"` reclaim thread, blocks (500 ms cap) until the mixer is not
   inside a `process()` call (`in_process`). Once `requested` is set,
   `InstrumentMixer::render_into` returns at its first line without touching any
   plugin, so after this returns no `process()` can run. This part is required —
   without it the audio callback can call into a plugin the process is about to
   unload. The still-loaded `ClapVoice`s stay in the mixer on the parked engine
   thread and **leak** — dropping them would re-enter the plugin code `exit()`
   is unloading; `exit()` reclaims the memory anyway. (Only voices already
   handed to `dead_rx` by a just-issued Remove get dropped, by the reclaim
   thread's final drain.)
2. Every `ClapEditor` (`track_instruments` and `pending_instance_drop`) gets
   `teardown_gui()` (GUI extension `destroy` + close the host `NSWindow`),
   then is **leaked** (`std::mem::forget`) rather than fully dropped:
   - `teardown_gui()` runs — it's the same call ordinary per-track teardown
     already makes constantly, so it's known-safe, and it's required here:
     leaving an editor's `NSWindow` un-closed at exit left a stale entry in
     AppKit's window list that crashed on a later event
     (`-[NSApplication _indexOfWindow:]` reading a corrupted weak reference
     while routing the next event — no Stev frames in that crash's stack,
     but it lined up with a window left open at quit).
   - The plugin *instance* is still never dropped — explicitly calling CLAP's
     full `destroy()` from this reentrant context crashed for a JUCE-based
     plugin (Surge XT): its `destroy()` tears down JUCE's `Desktop` singleton,
     which calls `-[NSDistributedNotificationCenter removeObserver:...]`,
     reentering CoreFoundation's notification-registrar machinery while it is
     already mid-iteration on the same thread (`CFEqual` segfault on a freed
     page). `clack` already tolerates a leaked, never-destroyed
     `PluginInstance` (see the per-track teardown-ordering note above), and
     `exit()` follows immediately, so there is nothing gained by destroying it
     here.
3. The process ends with **`exit_without_destructors(0)`** (`libc::_exit`)
   after flushing stdout/stderr,
   never returning to AppKit's `exit()` (nor, on a window close, to `main`'s
   `process::exit`, now only a fallback). `exit()` runs every loaded module's
   static destructors, and with the instances leaked those tear down plugin
   runtimes still in use: Native Instruments' Qt-based plugins (Kontakt 8,
   FM8) segfaulted in `QApplication::~QApplication` → `qAccessibleCleanup` on
   every quit. `_exit` skips static destructors and `atexit` handlers
   altogether; the OS reclaims everything the process owns. Anything that must
   reach disk at quit has to be written before this point.

## Main-thread GL context (`view::appkit::MainGlContext`)

Stev's window is drawn with OpenGL (eframe's glow backend), on the main
thread — the same thread every plugin editor runs on. A plugin that renders
its own UI with OpenGL makes *its* context current there and may leave it
current: Native Instruments' Qt Quick editors (Kontakt 8, FM8) do, from
inside our editor pump, while their view is being opened, and on mouse-overs
between frames.

eframe does not recover from that. Before each paint it makes its context
current only if glutin's `Surface::is_current` says it isn't, and on macOS
that only checks that the context is attached to our view, which is always
true, never which context is current on the thread. Egui then paints into
the plugin's context (`GL_INVALID_FRAMEBUFFER_OPERATION`), and the main
window turns black — even with the editor closed — while the app keeps running
underneath — input is handled, ⌘Q's unsaved-changes prompt opens, none of
it visible. The plugin's own window looks fine.

So `main` captures eframe's `NSOpenGLContext` in the app-creation closure
(where it is current), and the **last thing `Display::ui` does** is make it
current again if anything else is. Last, because `ui` itself can call into a
plugin (opening an editor), and nothing between the end of `ui` and eframe's
paint runs plugin code. One `+currentContext` query per frame when nothing
changed.

The root cause is upstream, in glutin's CGL backend (`api/cgl/surface.rs`,
`Surface::is_current`), reported as
[glutin#1766](https://github.com/rust-windowing/glutin/issues/1766). Once that
compares against `+currentContext` and eframe picks it up, this restore can
go. eframe's wgpu (Metal) renderer has no current-context state
at all and would sidestep the whole class of clash — a much bigger change,
worth weighing only if other GL-drawing plugins turn up new ones.

## Project persistence

`TrackOutputData::Instrument { bundle_path, plugin_id, display_name, state }`
(all `#[serde(default)]`; `state` also `skip_serializing_if` empty).
`apply_to_sequencer` maps it back to `TrackOutput::Instrument(InstrumentRef)`; an
empty `bundle_path` (a phase-3 project, or one saved before a plugin was picked)
falls back to `MidiOut { 0 }`.

On project load / new-project the sequencer thread emits `UiEvent::ProjectLoaded`,
whose `instruments` are the `(slot, InstrumentRef)` of every plugin track;
`Display::sync_instruments_to_tracks` tears down every current editor and
swaps in the **editor-less** plugins staging prepared for those slots, in the
same frame as the new clips. A plugin the project wants but that is not
installed, or that fails to load, is reported while staging and leaves the
track silent.

**Opening a project with plugins stages it first**, so the screen goes from
the old project to the new one whole, in one frame, rather than freezing and
then filling in plugin by plugin:

1. The sequencer reads the file (`open_project_workflow`). If
   `ProjectData::instrument_specs` is empty it applies it at once
   (`open_read_project_workflow`). Otherwise it stops the transport, keeps
   the read project (a `StagedProject`) in the `"sequencer"` thread's
   `staged` local, and sends the view `UiEvent::StageProject { name, specs }`.
   The open project, its plugins and every shared atomic stay as they were.
2. `Display::stage_project` queues the specs (`InstrumentRestore`,
   `instrument_restore.rs`) and puts up `Overlay::RestoringInstruments`:
   a panel over the still-drawn old project, titled
   "Opening <project>", naming the plugin loading next, the step ("3 of 8")
   and a progress bar (`rendering/modals/instrument_restore.rs`).
3. `restore_next_instrument`, called from `logic` after the editor pump,
   loads one plugin per frame with `prepare_instrument` — loaded, state
   applied, activated, note resets queued, but **not** sent to the mixer
   (`PreparedInstrument`) — and asks for the next frame. A load blocks the
   main thread (below), so the panel moves on between loads rather than
   animating, which is why it counts steps instead of spinning. The first
   load waits one frame (`ui` asks for it on the frame staging starts), so
   the panel is painted before anything blocks.
4. With the last one ready, the view says so (`InputEvent::ApplyStagedProject`
   → `SequencerCommand::ApplyStagedProject` → `apply_staged_project_workflow`,
   which takes `staged`; no unsaved-changes check: it ran before the read).
   The sequencer applies it and emits `ProjectLoaded`, and
   `sync_instruments_to_tracks` removes the old plugins and `insert`s each
   prepared one into its slot — a `Remove` and an `Insert` per slot in one
   frame, which `CMD_RING_CAPACITY` (4 × `MAX_TRACKS`) has room for. A
   prepared plugin for a slot the applied project doesn't name is
   `discard`ed; a slot with nothing prepared stays silent rather than being
   loaded again with the panel gone.

- **A plugin not in the catalog yet waits for the scan** (`restore_waits_for_scan`):
  while the background scan is still running, the queue holds at that plugin
  (re-checking every `RESTORE_SCAN_POLL`) and the panel says so, so a project
  opened right after launch doesn't lose plugins the scan hasn't reached.
  Once the scan is done a missing plugin is skipped as not installed.
- **Nothing reaches the old project while it waits**: `handle_input_events`
  drops every event while the overlay is up — keys from a plugin window
  included, before the project chords and the other handlers ahead of the
  overlay. So no play, edit, save, new project or plugin pick lands mid-load. Quitting still works: `on_exit` leaks the prepared
  plugins (`ProjectStaging::leak`) like the loaded ones.
- **⌘N and a project without plugins** take the direct path: their
  `ProjectLoaded` finds nothing staged and no plugin to load.

### Plugin state / presets

`InstrumentRef.state` is the plugin's CLAP `state` blob (active preset + knob
positions), persisted base64-encoded in the `.stev` and re-applied on load.
It is an `Arc<[u8]>`, made once on the UI thread when a state is captured and
shared from there rather than copied (`archive/420-large-projects.md` decision 7):

- **Save.** The ⌘S handler calls `Display::capture_instrument_states` *before*
  sending `ConfirmFilename`: for each loaded editor, `ClapEditor::save_state`
  (CLAP `state.save`) → `InputEvent::CaptureTrackInstrumentState { slot, state }`
  → `SequencerCommand::SetTrackInstrumentState` → `Sequencer::set_slot_instrument_state`
  writes it onto the `InstrumentRef` of the track in that slot. All four events queue ahead of
  `ConfirmFilename` → `SaveProject` on the same channel, so `from_sequencer`
  serializes the fresh blob. A plugin with no `state` extension, or a failed
  save, is skipped (the last good blob is kept).
- **For the crash recovery copy** (`archive/410-crash-recovery.md` decisions 6 and 7),
  the same capture, one slot at a time (`Display::capture_slot_instrument_state`),
  runs a second after the plugin last reported a preset
  (`ParameterGesture::ValuesChanged`), ended a knob turn, or closed its editor
  by whatever route (`TrackInstrument::editor_was_open`, compared after each
  `pump`); `Display::capture_soon` holds the deadlines. `set_slot_instrument_state` says whether the blob
  differs, and one that does makes the next recovery check rewrite the copy; it
  never makes the project count as changed. A sound changed with the editor
  still open is not caught.
- **Load.** `sync_instruments_to_tracks` passes `InstrumentRef.state` into
  `load_instrument` → `engine::load` calls CLAP `state.load` **after instantiate,
  before activate** (a fresh instance is expected to receive its preset there).
  A corrupt / partial blob is logged and ignored — the plugin stays at its
  default, project load never fails.
- `StevClapHost` declares the `state` host extension; its `mark_dirty` sets a
  flag `take_parameter_gestures` reports as `ParameterGesture::ValuesChanged`, which the
  unsaved prompt counts (state itself is captured fresh on every save). A
  preset counts through `rescan` too (`060` § Unsaved changes).
- The restore path passes `picked: None` to `load_slot_instrument` so it
  does **not** re-emit `SetTrackOutput` — the sequencer already holds
  the right `TrackOutput` (with its state) from `apply_to_sequencer`, and
  re-announcing would clobber it.
- Presets are written to the project only by a save. A change made in an
  editor after the last save prompts on quit when the plugin reports it: a
  preset, a turned control, or its own dirty flag (`060` § Unsaved changes;
  the blobs themselves are left out, since many plugins write a different one
  for the same preset every time). A plugin that reports nothing doesn't
  prompt.
- **Native CLAP notes (#21).** Each load logs the dialects of every note input.
  If the first one accepts `CLAP`, `ClapVoice` holds a `NoteIds` and sends notes
  as `NoteOnEvent` / `NoteOffEvent` with ids, on port 0; pitch bend, CCs and
  everything else stay MIDI. Otherwise `note_ids` is `None` and notes are raw
  MIDI, as is a plugin without the `note-ports` extension. Measured 2026-11-06:
  Surge XT, Repro-5 and Repro-1 accept `CLAP` and prefer it; Vital and the TAL
  plugins take only MIDI. Ids are optional in CLAP, so a plugin tracking voices
  by key behaves as it does on MIDI. Poly pressure stays MIDI too, so unlike
  VST3 it addresses the key, not the note. Hand-tested the same day: Surge XT keeps a
  clip note and a live key apart in every #20 case. So does Repro-5, with two
  exceptions: it cuts a held key when the transport starts, which it does in
  Ableton too, and a key held through a start inside a clip note of that pitch
  ends with the clip's note (cause not established, and no worse than raw MIDI).
  An off with no note outstanding from its source
  is dropped, never sent with id `-1`: in CLAP that's a wildcard matching every
  note on the key, which would end a held live key. That makes an on and its off
  sharing a `NoteSource` load-bearing here, where VST3 would forgive a mismatch
  with a `-1` off: a mismatch sticks the note.
- **Note-reset on instantiation.** Restored state can carry held-note state
  (u-he Repro's on-screen keyboard came back showing stuck keys over CLAP —
  cosmetic, no audio). `load_instrument` therefore queues All Sound Off + All
  Notes Off + Reset All Controllers + an explicit Note Off for every key into
  every new voice, whatever its format, for its first processed block
  (`InstrumentVoice::queue_note_reset`, `voice::note_reset_messages`), so a
  restored plugin always starts silent. On CLAP it stays raw MIDI even where
  notes are native: the offs are all stray, and a native voice drops those.
  Queued on the main thread before `Insert`, so it is off the audio path. VST3
  only sees the three CCs if its `IMidiMapping` maps them; the per-key Note
  Offs (id −1, VST3's "no id") always arrive, and the 256-event list keeps
  room for the block's own events.

## Known caveats

- **Editor float level follows app activation with a one-frame lag.**
  `set_level` is driven from the per-frame `pump`, so when you switch back to
  Stev the main window can briefly draw over the editor before the next
  frame raises it again. eframe repaints on focus changes so it is normally
  imperceptible; if the app is fully idle (visible editor, plugin requesting no
  timer) the drop-to-normal on switching *away* can also lag a frame. Not worth
  a continuous repaint or an activation observer to close.
- **Keys reach Stev from an embedded editor by two routes** (`editor_keys.rs`),
  because the main window hears nothing once an editor has OS keyboard focus.
  This is what Ableton does, seen from outside: it keeps its menu chords, and
  a key mapped to a command fires from a plugin unless a text field there is
  taking it.
  - **Typed keys go to the plugin first.** What it doesn't use passes up the
    responder chain to `EditorWindow`'s `keyDown:` and on to Stev with its real
    modifiers. A plugin's text field keeps what's typed into it, so every
    binding works from the editor with no list of keys, and no key is lost to
    the plugin. Checked by hand, with a logging probe (2026-11-05): in Serum 2,
    Spire, Omnisphere and FM8 a focused knob passed up `Space`, `0`, `v`, `/`
    and `r`, and a focused text field kept them; the finished keys were then tried in
    Serum 2, Omnisphere and Kontakt 8. Don't test for a text field
    by the first responder instead: Serum 2, Spire and Omnisphere show an
    `NSTextView` there, but FM8's field is its own `NICocoaView` throughout. A
    plugin that swallows keys it doesn't use (forum reports name web-view
    editors) would keep those keys from Stev, the same as any host.
  - **The plugin editor's `⌘P` is the Window menu's**, so it closes an
    editor whatever the plugin does with typed keys: Vital's CLAP build plays
    notes from the computer keyboard and keeps every key, `Space` included
    (its AU and VST3 pass them on). From an editor window the item closes it
    as its title-bar button does (`close_key_editor_window`). See `650`
    § The Window menu.
  - **The project chords are the File menu's.** `⌘S`, `⇧⌘S` and `⌘N`
    (`PROJECT_CHORDS`) are Stev's whatever has focus, as a DAW's menu
    shortcuts are: AppKit matches them as the File menu's key equivalents from
    any key window, and the item hands its chord to `Display` as the key
    (`AppMenuRequest::Key`, `archive/650-menu-bar.md`). AppKit offers a key
    equivalent to the key window's views first (`performKeyEquivalent:`), so
    a plugin that claims every one would keep these from the menu. Checked
    by hand in Serum 2, Spire, Omnisphere, FM8 and Kontakt 8 (2026-12-11),
    a focused text field included: none does. A held chord fires once:
    AppKit matches a key equivalent again on every OS repeat, and the menu's
    action drops those (`view/appkit.rs`, `chosen_by_key`). The File and
    View menus' commands (Save as Template, the exports, the browser and
    clip-panel toggles) are matched the same way while they hold a ⌘ or ⌃
    chord, so they reach Stev from an editor that keeps their keys
    (`archive/700-menu-expansion.md`).

  Either way the key joins the frame's events in
  `Display::handle_input_events`, so dialogs, text fields, overlays and the
  keymap treat it as one typed in the main window. Three exceptions: an OS
  repeat is dropped, the arranger's `⌘←`/`→` is dropped (the marquee nudge ends
  on ⌘'s release, which the main window can't see), and a note key of the
  computer keyboard while it's on is dropped (it plays from the main window
  only, and must not fire the command under it; `Display::drops_editor_key`).
  Does **not** apply to a floating plugin GUI (rare — most plugins don't
  support it): it owns its own native window, not an `EditorWindow`.
- **Clip event latency is a constant one buffer** (`RenderCtx::schedule_delay`,
  one buffer of the running stream: 256 frames ≈ 5.3 ms at 48 kHz with the
  engine's requested `DESIRED_BUFFER_FRAMES`). Clip
  events are placed at their exact output sample within that budget; the delay
  is what buys the mixer room to do so even for an event that arrived up to a
  buffer late. It is a **floor** — an event that arrives later still degrades to
  block offset 0, no worse than the pre-scheduling behavior. **Live keyboard
  events skip the delay entirely** (offset 0, lowest playing latency), so clip
  and live can sit up to ~5.3 ms apart from each other — an accepted tradeoff.
- **Song position is tick-granular.** The `TransportEvent`'s `song_pos_beats`
  and `song_pos_seconds` (and VST3's `projectTimeMusic` and
  `projectTimeSamples`) are derived from `playback_tick`, which only advances
  once per sequencer tick, so a plugin polling the playhead sees it step, not
  glide. `tempo` is exact.
- **Only the main output port feeds the mix.** `engine::load` queries the
  plugin's full audio-port layout (`audio-ports` extension → `AudioIoLayout`)
  and `ClapVoice::new` allocates a buffer set that matches it — every input
  port and every output port. A plugin that declares more than one stereo pair
  (an Access Virus emulation, say, with three output buses and an analog-in
  bus) is still rendered in full, but the mixer's summing pass reads only
  output port 0 through `ClapVoice::sample` — the aux ports are written by
  `process()` and discarded. A mono main port feeds both mix channels; a
  plugin with no `audio-ports` extension is given one stereo output. This is a
  *crash* fix, not a nicety: `process()` with a port the plugin declared but
  the host never supplied dereferences a null channel pointer inside the
  plugin (seen zeroing 256-frame aux-output channels in OsTIrus). It bit on
  the first `process()` call, so a project restoring such a plugin crashed on
  load, no editor involved.
- **The input feed is silent.** `in_bufs` is filled with zeros once at
  `ClapVoice::new` and never written again (channels flagged `is_constant`);
  it exists only so a plugin with an audio input bus is handed real buffers.
  Stev hosts instruments, not audio-FX — nothing routes audio *into* a
  plugin.
- **Embedded editor window follows the plugin's resizes; its edge stays
  fixed.** `HostGuiImpl::request_resize` (`host.rs`) — fired when the plugin
  asks its host parent to change size, by its own resize handle or a zoom
  setting — resizes the window (`PluginWindow::set_content_size`) **before it
  returns** when it is called on the main thread with the editor's window
  open, as VST3's `IPlugFrame::resizeView` does (`180`): a plugin following
  the mouse draws at its new size at once (applied a frame later, Vital's
  CLAP editor flickered over grey, #62). The shared handler can't hold the
  window (it may be dropped on the audio thread, and an `Rc` is the main
  thread's), so the editor attaches a `Weak` of its `Rc<PluginWindow>` to a
  main-thread list, `EDITOR_WINDOWS`, keyed by the shared handler's address
  (`attach_window`, which prunes closed editors' dead entries), which
  `request_resize` looks up. A size the window already has is a no-op
  (`resize_content`), read from the window's frame, never the content view's:
  a plugin may size the view it was given before it asks (Omnisphere's VST3
  zoom), and the window then stayed small and clipped it. Any other request —
  from another thread (the spec allows it), before the window exists, or from inside a resize under
  way (`RESIZING`) — stashes the size (`resize_pending`/`resize_width`/
  `resize_height`, the atomics-plus-`wake_ui`-plus-drain-in-`pump` pattern of
  `gui_closed`) for `ClapEditor::pump` to apply on the next frame; a resize
  on the spot clears a stashed one, so it can't be undone a frame later.
  Floating GUIs are unaffected either way (the plugin owns its own OS window
  and resizes it directly; `pump` discards the request when `self.window` is
  `None`). The other direction, dragging the
  window's edge and forwarding the size to the plugin (`gui.adjust_size` /
  `gui.set_size`, `IPlugView::checkSizeConstraint` / `onSize`), is left out
  by decision (issue #8, closed 2026-11-13): `PluginWindow` has no
  `Resizable` style mask. A plugin that resizes ships its own grip or zoom
  setting, which already arrives through the path above, and a fixed-size
  plugin couldn't follow a drag anyway (Ableton doesn't drag those either).
  Players who need a bigger editor use the plugin's zoom or macOS Zoom.
- **Plugin state is captured only on a save** (and for the crash recovery
  copy, `410`) — the unsaved prompt hears of a change only from the plugin
  (a preset, a turn, its dirty flag; `060` § Unsaved changes), so a plugin
  that changes its sound silently is lost on a quit without ⌘S. The `params`
  extension is still not implemented; `state` alone covers the common synths.
- **Stuck-note safety** — `Sequencer::release_instrument_notes` (transport stop /
  seek) sends an explicit Note Off (channel 0) for exactly the clip-driven notes
  it recorded as sounding — no blanket All Notes Off. The explicit note-offs are
  what clear a Repro-style on-screen keyboard, which ignores CC 123 for its
  display; release tails still ring. Held notes are tracked per track in
  `sequencer/instrument_notes.rs` (`InstrumentNotes`, unit-tested), fed from
  `Sequencer::tick` / `chase_notes`, since the plugin MIDI path never passes
  through the `"midiout"` thread's `NoteLogger`. Unlike the `NoteLogger`, a stop,
  a jump or a loop wrap releases a clip note even when the player holds the same
  pitch: the clip's
  note would have nothing else to end it. Every plugin-bound note is tagged with
  its `NoteSource`, so in a VST3 that keys voices by id the off ends only the
  clip's note and the live key plays on (`180` § gotchas); a plugin keying by
  pitch, and a CLAP on raw MIDI (no ids), ends both, as in a DAW. A CLAP plugin
  gets ids where its first note input accepts the `CLAP` dialect (§ Native CLAP
  notes). A live key of
  another pitch is never touched. Removing, shrinking, or shifting a clip
  while it is playing is a separate path with no transport-stop equivalent to
  fall back on: `DeleteInRangeEdit`, `SplitClipsEdit`,
  `InsertSilenceEdit` and `PasteClipsEdit::undo` all
  call `Track::release_sounding_notes_for_clip` before mutating the clip,
  queuing its open notes' offs through `Track::pending_note_offs` so `tick()`
  still emits them (the clip is gone, shrunk, or moved before it otherwise
  could, and the CLAP route has no `NoteLogger`-equivalent safety net of its
  own). The note would otherwise ring indefinitely: there is no later transport
  stop that would catch it. Notes a plugin generates entirely on its own
  (a free-running arpeggiator not tied to a held note) are not covered; releasing
  the source note stops a normal arp.
- **Loop wrap must not leak the next clip's notes.** A loop wrap re-anchors the
  sequencer *synchronously* from the `"sequencer"` tick pump —
  `Transport::tick` → `TickOutcome::Wrapped` → `EventHandlers::reanchor_playback`
  — before the next `Sequencer::tick`. When the re-anchor was deferred through
  `TransportEvent::PlaybackTickReset` instead, a burst of ticks drained in one
  `select!` wakeup ran `Sequencer::tick` past the region end, so the track
  seeked into the following clip and fired its opening note-on into the plugin.
  `release_instrument_notes` then sent a matching `EventTime::Immediate` note-off,
  but that is dispatched a block *ahead* of the leaked `EventTime::At` note-on
  (which carries the one-buffer schedule delay), so it missed — leaving
  one unmatched note-on per affected wrap. See `010-keybindings.md` § Loop State and
  `150-clock-position-sync.md`. The same overtaking hit any stop, seek or wrap
  landing within one buffer of a clip note-on (rare, timing-dependent stuck
  notes); the mixer now places every `Immediate` event after its track's queued
  events (`immediate_target_frame`), which closes the whole class.
- **The catalog is scanned at launch**, on the background `"plugin-catalog-scan"`
  thread started right after `start_plugin_host`, and held for the session
  (`Display::plugin_catalog`) — a plugin installed while the app runs appears
  after the browser's Rescan (the Plugins row's refresh button, `660`), not before. While a scan runs the
  browser's Plugins row turns its refresh arrow rather than reading as
  complete. Nothing already loaded moves on a rescan: a track holds its plugin
  by bundle path and id, and a CLAP bundle already in `ENTRY_CACHE` keeps its
  old code until a restart and is listed again from that entry.
- **`instantiate()`/`activate()` still run on the main thread, sequentially,
  once per instrument track on every project load** (`restore_next_instrument`,
  one per frame under the restore panel, before the project is applied —
  see § Project persistence).
  This part can't be backgrounded: the CLAP `instantiate()` call produces a
  `!Send` `PluginInstance` that has to be created on the thread that will host
  its editor, which is the main thread by this app's design. What *is* fixed:
  the dylib-load + CLAP `init()` step that used to precede every `instantiate()`
  call is now shared process-wide (`discovery::cached_entry` / `ENTRY_CACHE`,
  see Channels above), so a track's load is only expensive the first time its
  bundle is opened — by a project with several tracks sharing a bundle, or by
  a project opened after the background scan has already warmed the catalog.
  A project with several distinct, never-before-loaded bundles can still show
  a brief main-thread pause while restoring, bounded by the number of *distinct*
  bundles rather than the number of instrument tracks.

## Out of scope

Undo integration for the per-track
volume/pan/mute/solo (mixer-surface controls, deliberately not undoable; solo
also not persisted — see `020-views-and-state.md`), FX inserts/sends beyond that
single gain stage,
latency compensation, a user-resizable plugin window (dragging the window edge and
forwarding that back to the plugin — see Known caveats; the plugin-initiated
direction is handled), docking editors into the main window, the `params`
extension, sub-tick playhead resolution in
the CLAP transport, a time-signature model, non-macOS.

## Verification

Build gate only, no app launch — the full list is the ground rule in
`AGENTS.md`. `cargo test` here covers (`midi_bytes_to_clap_event` +
`within_block_offset` + the `AudioClock` filter + the pending-sort note ordering,
the `Timers` helper, `note_reset_messages`, `pick_buffer_size`, `InstrumentNotes`
(held-note tracking), the `TrackOutputData::Instrument` JSON
round-trip + back-compat, the base64 plugin-state blob round-trip incl. non-UTF-8
bytes, `mix::gains_for` + the fader taper round-trip/monotonicity, the
`Sequencer::set_track_*` clamp/reset, the `TrackData` volume/pan/mute round-trip +
missing-field back-compat, `mix::track_is_audible`, the `Sequencer` mute/solo
wiring, `track_header_rects` geometry, and `Clock`'s
elapsed-time tick crediting + per-tick instant interpolation + stall clamp, and
the clock `Timer`'s deadline maths, `core/timer.rs`).

Manual smoke test (`cargo run --release --package stev --bin stev`):

1. Track 1 selected → browser (⌘⌥B) → Plugins → a plugin → ENTER (or drag it
   onto track 1). Its editor opens; the keyboard plays it; the header's output
   chip shows its name.
2. Track 2 → a different plugin. Selecting track 2 moves the live keyboard
   to its plugin; track 1 keeps its own.
3. Arrange clips on both → transport play → each track drives its own plugin.
4. `⌘P` closes/reopens the selected track's editor; closing the window with its
   title-bar button then `⌘P` reopens it. Drag an editor somewhere, close it,
   reopen — it comes back in the same spot, not re-centered. Idle CPU with a few
   editors closed should sit near the no-editor baseline. With the editor open, click the main window and adjust a track
   fader / pan — the editor stays in front. Switch to another app (a browser) —
   the editor no longer floats over it. Switch back to Stev — it returns to
   the front.
5. Click an instrument track's output chip → `Remove <plugin>` (or a channel
   cell) → its plugin tears down, the chip reads `Ch N`, the footer says so.
6. Save, `⌘N`, reopen → both plugins reload with no editor, clips play, `⌘P`
   shows them.
7. On a plugin editor, dial in a distinctive preset / knob position → `⌘S` →
   `⌘N` → reopen the project → `⌘P`: the editor comes back with that preset, not
   the plugin default.
8. Quit — clean, no segfault.
9. Load a synth on several tracks but leave them silent for a while (no notes,
   transport stopped) — idle CPU should be lower than the same synths actively
   playing (confirms `ProcessStatus::Sleep` is taking effect, not just that the
   feature still works). Then play/arrange again on each — sound resumes
   immediately, confirming `queue_midi` wakes a sleeping voice.
10. Click into an open plugin editor window (so it visibly takes OS keyboard
    focus, e.g. click a knob). Space should start and stop the transport, numpad
    `0` should stop, `/` should commit a take and `⌘P` should close the
    editor, with no click back to the main window needed first and no stray
    mouse movement needed to "unstick" it either. `⌘S` should save and `⌘N` ask
    for a new project. Then click into a text field in the plugin: `/` and Space
    should be typed there and do nothing in Stev. With Caps Lock on, the
    keys should work the same. With a Save As or a rename field open, keys from
    the editor should not act on the project under it. Then repeat with the
    main app window focused: behavior should be identical to before this change.
11. Open the browser immediately after launch, before the background scan is
    likely to have finished (with enough installed bundles that a synchronous
    scan would be noticeably slow) — it should open instantly (no UI freeze)
    with the Plugins row's refresh arrow turning, then the list should
    populate on its own a moment later with no further input.
12. With several bundles installed, picking a plugin in the browser should feel
    fast (the dylib-load + `init()` cost was already paid by the background
    scan). Load the same bundle's plugin (or a second plugin from the same
    bundle) onto another track — also fast. Save a project with 2-3 instrument
    tracks on different bundles, `⌘N`, reopen it — the reload should not be
    noticeably slower than before this change.
13. On a plugin with an embedded editor and its own zoom control (u-he synths
    have one), open the editor and zoom in/out — the host window should
    resize to match the new content size (no clipped or letterboxed content,
    no stale window bounds). A floating-GUI plugin (rare), if you have one,
    should be unaffected either way — it always managed its own window size.
14. **Timing.** Arrange a dense clip (straight 16ths) on an instrument track and
    play — it should feel tight and even, with none of the block-boundary
    clustering the old offset-0 path had. Run the same pattern to an instrument
    track *and* a MIDI-Out track against external gear at once — they should
    stay aligned (constant offset is fine, jitter is not). Play the keyboard
    live on an armed instrument track — latency should feel unchanged (live
    keeps offset 0).
15. **Tempo.** Set a known BPM and check it against an external reference
    (a metronome app, or record the MIDI-Out into a DAW). It should be accurate
    now; it ran ~1.6 % slow on Apple Silicon before. Then confirm loop / seek /
    stop still release and chase plugin notes cleanly (the `Immediate` paths).
16. **Transport.** Load a plugin with a tempo-synced delay or arpeggiator — it
    should lock to the sequencer tempo and follow start/stop, not free-run.
17. **Mute / solo.** Load a synth with a long reverb / delay on 2+ tracks,
    arrange clips, play. Click **M** on one mid-note — it drops to full silence
    at once, tail included, no click, no stuck note; the other tracks are
    untouched. Click **S** on another — only it sounds; un-solo restores the
    rest. A track that is both muted and soloed stays silent. `⌘S` then reopen:
    mutes come back, solos do not. `⌘N`: both clear. Works the same on a plain
    MIDI-Out track except the outboard tail (which the app can't reach).
