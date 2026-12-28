//! The [`Sequencer`] struct itself — construction and the bulk of the plain
//! accessors / mutators. The per-tick playback pump and the note-release paths
//! are in `playback.rs`.
//!
//! `Sequencer` owns the tracks (up to `MAX_TRACKS`), the capture buffer, the
//! three selections, the performance lane and the clip clipboard. It holds
//! `Arc<AtomicX>` handles into `SharedAtomics` for the values the rest of the
//! app reads, but deliberately *not* `clock_tick` — every position it needs
//! arrives stamped on the input message. The concern-specific methods live in the sibling files; see the parent
//! module docs.

use std::cell::RefCell;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU16, AtomicU32, Ordering},
};
use std::time::Instant;

use crossbeam_channel::Sender;
use rtrb::Producer;

use super::audio_export::{AudioExportRun, ExportMark};
use super::capture::Ride;
use super::capture::take_framing::TakeFraming;
use super::clipboard::ClipClipboard;
use super::instrument_event::ClipInstrumentEvent;
use super::instrument_notes::InstrumentNotes;
use crate::core::midi::{
    message::{Controller, Midi3},
    out_queue::MidiOutMessage,
};
use crate::core::project::FingerprintCache;
use crate::{
    core::{
        config,
        input_event::TimeSelectionRect,
        shared_atomics::{AudioExportAtomics, TrackMixAtomics},
        time::Meter,
        transport::place_cursor,
    },
    models::selection::Selection,
    models::{
        automation::Automation,
        clip::{Clip, CopiedNote},
        knobs::{UNASSIGNED_KNOBS, knob_holding},
        markers::Markers,
        performance_lane::{KeyLength, PerformanceLane},
        tempo_map::TempoMap,
        track::{Track, TrackOutput},
    },
};

/// The model the `"sequencer"` thread owns. See the module docs.
pub(crate) struct Sequencer {
    // --- Communication ---
    /// Outbound MIDI to the `"midiout"` thread — clip playback for
    /// `MidiOut` tracks, chased notes, releases.
    pub(super) midi_out_tx: Sender<MidiOutMessage>,
    /// `ClipInstrumentEvent`s (`track`, a `Midi3`, and `when`) for
    /// `TrackOutput::Instrument` tracks' clip events, demuxed to the per-track
    /// plugin by the audio-engine callback. Live-thru is a
    /// separate `rtrb` ring, tagged by `MidiInputForwarder` instead — `rtrb` is
    /// strict single-producer, unlike a `crossbeam_channel::Sender`, so the two
    /// feeds can't share one.
    /// If the plugin host didn't start the consumer is dropped, so pushes here
    /// fill the ring once and fail from then on. See `130-plugin-host.md`.
    pub(super) instrument_midi_tx: Producer<ClipInstrumentEvent>,
    /// The audio export's start and end marks to the plugin host's mixer
    /// (`audio_export.rs`), on their own `rtrb` ring beside the clip feed.
    /// If the plugin host didn't start the consumer is dropped, as for
    /// `instrument_midi_tx`.
    pub(super) export_mark_tx: Producer<ExportMark>,
    /// Which notes each instrument track's plugin currently has sounding, so
    /// [`release_instrument_notes`](Self::release_instrument_notes) can release
    /// exactly those. Fed from `tick` / `chase_notes`.
    pub(super) instrument_notes: InstrumentNotes,

    // --- Selection state ---
    /// The selected track (a `Selection` for its moving-lead semantics, though
    /// track selection is single).
    pub(super) track_selection: Selection,
    /// The selected clip(s) on the selected track.
    pub(super) clip_selection: Selection,
    /// MIDI channel (0–15) of the armed track.
    pub(super) arm_channel: Arc<AtomicU8>,

    // --- Tracks and clips ---
    /// The arrangement tracks, `1..=MAX_TRACKS` of them, each in its own
    /// engine slot ([`Track::slot`]).
    pub(super) tracks: Vec<Track>,
    /// Per-track volume / stereo balance, shared lock-free with the CLAP mixer
    /// (audio thread) and the arranger track header. Written by
    /// [`set_track_volume`](Self::set_track_volume) /
    /// [`set_track_pan`](Self::set_track_pan) (see `sequencer/mix.rs`); the
    /// atomics are the source of truth, not mirrored onto `Track`.
    pub(super) track_mix: Arc<TrackMixAtomics>,

    /// Session-only clip copy/paste buffer (see `clipboard.rs`). Not persisted,
    /// not part of the undo record. Cleared on new/load project.
    pub(super) clip_clipboard: Option<ClipClipboard>,
    /// Session-only note copy/paste buffer for the clip view (see
    /// `clipboard.rs`), separate from `clip_clipboard`. Empty when nothing
    /// is copied. Not persisted, not part of the undo record. Cleared on
    /// new/load project.
    pub(super) note_clipboard: Vec<CopiedNote>,

    // --- Region and playback state ---
    /// Playback position, shared with the transport / UI.
    pub(super) playback_tick: Arc<AtomicI32>,
    /// Edit cursor, shared with the transport / UI.
    pub(super) cursor_tick: Arc<AtomicI32>,
    /// Loop-region start, shared.
    pub(super) region_start: Arc<AtomicI32>,
    /// Loop-region end, shared.
    pub(super) region_end: Arc<AtomicI32>,
    /// Mirror of `SharedAtomics.loop_enabled` — the sequencer reads it when
    /// sizing a running-capture commit (a looping take is cropped to the loop
    /// region, a non-looping one to the played content).
    pub(super) loop_enabled: Arc<AtomicBool>,
    /// Tempo in µs per quarter note, shared.
    pub(super) tempo: Arc<AtomicI32>,
    /// The project's time signature, shared (packed by [`Meter::to_bits`]).
    pub(super) meter: Arc<AtomicU16>,
    /// Whether the transport is running, shared.
    pub(super) running: Arc<AtomicBool>,
    /// A retime moved `playback_tick` onto a new tempo's beat grid since the
    /// tick pump last asked ([`Sequencer::take_playback_retimed`]).
    pub(super) playback_retimed: bool,

    // --- Recording state ---
    /// The rolling buffer every incoming note is fed into, ready to be
    /// committed (`capture/mod.rs`).
    pub(super) capture_clip: Clip,
    /// The knob moves of the same take, which land on the track
    /// (`archive/730-track-automation.md`).
    pub(super) ride: Ride,
    /// The start tick of a running take whose carried events — what was
    /// held into it (`begin_running_take`) — are still in cursor ticks,
    /// waiting for the take's first input while running to move them into
    /// the clock's numbering (`place_held_notes`). `None` once placed, with
    /// nothing carried, and cleared with the buffer.
    pub(super) capture_held_start: Option<i32>,
    /// Playback ticks since the running take began (`begin_running_take`),
    /// counted by [`Sequencer::tick`]: how far before its first input the
    /// clock stood at the start, which places what was held into it.
    pub(super) ticks_into_take: i32,
    /// Per wheel and the sustain pedal (by [`Controller::resting_index`]),
    /// the player's last move while it is off its rest (`None` at rest), for
    /// a take to start from (`begin_running_take`). Where the wheels and the
    /// pedal physically are, so the buffer's resets leave them alone.
    pub(super) live_resting: [Option<Midi3>; Controller::RESTING.len()],
    /// `clock_tick − playback_tick` when the latest message was captured
    /// while running — how far the capture clock's numbering sits from the
    /// cursor's. The clock only ever matches playback's *phase*, so this is
    /// whole loop lengths (plus a few ticks of input latency); a commit
    /// shifts its anchor by it (`capture_clock_shift`). `None` until input
    /// arrives while running, and cleared with the buffer.
    pub(super) capture_clock_offset: Option<i32>,
    /// When the latest note-on reached the capture buffer, for the agent's
    /// `get_capture`; cleared with the buffer.
    pub(super) capture_last_note_at: Option<Instant>,
    /// The open take session, if any (`take_framing.rs`): while it is open
    /// the lead clip the clip view shows is the take.
    pub(super) take_framing: Option<TakeFraming>,
    /// What the last [`fingerprint`](crate::core::project::fingerprint)
    /// hashed, for the next to reuse (`archive/420-large-projects.md` decision 8).
    fingerprint_cache: FingerprintCache,
    /// Every track's automation, in order, as the view was last sent it
    /// (`EventHandlers::sync_automation`).
    shown_automation: RefCell<Vec<Automation>>,
    /// The audio export in progress, if any (`audio_export.rs`).
    pub(super) audio_export: Option<AudioExportRun>,
    /// How many audio exports have begun: the last one's id.
    pub(super) audio_exports_begun: u32,
    /// The running export's mirror for the other threads, kept by
    /// `begin_audio_export` / `finish_audio_export`.
    pub(super) audio_export_atomics: Arc<AudioExportAtomics>,

    // --- Arranger performance lane ---
    /// The run the lane's presses make while it is armed, which `/` renders
    /// at the cursor (`archive/520-performance-capture.md` decisions 1 and 2). Not
    /// saved.
    pub(super) performance_lane: PerformanceLane,
    /// True while the performance lane (not a regular track) is selected,
    /// which arms the physical MIDI keyboard for bar-jump triggering
    /// instead of normal note capture. Mutually exclusive with track
    /// selection. Shared with `MidiInputForwarder` (a different thread)
    /// so it can suppress the MIDI-OUT thru-forward while armed.
    pub(super) performance_lane_armed: Arc<AtomicBool>,
    /// How far each lane key jumps (`KeyLength::to_bits`), shared with the
    /// view (`SharedAtomics::performance_lane_key_length`). Saved with the
    /// project; not an undo step (`archive/510-performance-lane-keyboard.md` § Step 1b).
    pub(super) performance_lane_key_length: Arc<AtomicU8>,
    /// Whether a lane press while running waits for the next beat (launch
    /// quantize) or jumps at once, shared with the view
    /// (`SharedAtomics::performance_lane_launch_quantize`). Saved with the
    /// project; not an undo step (`archive/610-launch-quantize.md` § Turning it off).
    pub(super) performance_lane_launch_quantize: Arc<AtomicBool>,
    /// The player's hand on the lane (`Hand::to_bits`), shared with the view
    /// (`SharedAtomics::performance_lane_hand`): placed around the cursor
    /// at every cursor move, a meter, key length or keybed size change and
    /// the lane's selection, moved an octave by the keyboard's buttons.
    /// Written only here; not saved (`archive/570-lane-octave-buttons.md` § 4).
    pub(super) performance_lane_hand: Arc<AtomicU32>,

    // --- Markers ---
    /// The arrangement's numbered markers (`archive/600-markers.md`): saved with the
    /// project, changed only by undoable edits (`SetMarkerEdit`, the time
    /// edits), mirrored to the view (`UiEvent::MarkersChanged`).
    pub(super) markers: Markers,

    // --- Tempo sections ---
    /// The tempo map (`archive/740-tempo-sections.md`): the project tempo and the
    /// section markers that change it. Saved with the project, changed only
    /// by undoable edits. The `tempo` atomic is the live tempo read from it
    /// ([`publish_tempo`](Self::publish_tempo)).
    pub(super) tempo_map: TempoMap,

    // --- Agent bridge ---
    /// The view's arranger marquee, mirrored here on every change
    /// (`SequencerCommand::SetMarquee`): what the agent bridge's reads
    /// default to (`360-mcp-server.md` decision 19). Never acted on by
    /// anything else — every edit still takes its range from its command.
    pub(super) marquee: Option<TimeSelectionRect>,
    /// Whether a modal overlay or project dialog is up in the view, mirrored
    /// on every change (`SequencerCommand::SetModalOpen`): the agent bridge
    /// refuses a write while one is (`360-mcp-server.md` decision 13).
    pub(super) modal_open: bool,
}

impl Sequencer {
    // --- Constructor ---
    /// Builds the sequencer, wiring it to the shared atomics / channels and
    /// creating `DEFAULT_TRACK_COUNT` tracks each pre-routed to its own MIDI channel.
    /// Parameter order follows the field grouping (channels, then the atomics)
    /// — see `080-conventions.md`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        midi_out_tx: Sender<MidiOutMessage>,
        instrument_midi_tx: Producer<ClipInstrumentEvent>,
        export_mark_tx: Producer<ExportMark>,
        playback_tick: Arc<AtomicI32>,
        cursor_tick: Arc<AtomicI32>,
        region_start: Arc<AtomicI32>,
        region_end: Arc<AtomicI32>,
        loop_enabled: Arc<AtomicBool>,
        running: Arc<AtomicBool>,
        tempo: Arc<AtomicI32>,
        meter: Arc<AtomicU16>,
        arm_channel: Arc<AtomicU8>,
        performance_lane_armed: Arc<AtomicBool>,
        performance_lane_key_length: Arc<AtomicU8>,
        performance_lane_launch_quantize: Arc<AtomicBool>,
        performance_lane_hand: Arc<AtomicU32>,
        track_mix: Arc<TrackMixAtomics>,
        audio_export_atomics: Arc<AudioExportAtomics>,
    ) -> Self {
        let tempo_map = TempoMap::new(tempo.load(Ordering::Relaxed));
        Sequencer {
            midi_out_tx,
            instrument_midi_tx,
            export_mark_tx,
            instrument_notes: InstrumentNotes::new(),
            track_selection: Selection::new(),
            clip_selection: Selection::new(),
            arm_channel,
            tracks: (0..config::DEFAULT_TRACK_COUNT)
                .map(default_track)
                .collect(),
            track_mix,
            clip_clipboard: None,
            note_clipboard: Vec::new(),
            playback_tick,
            cursor_tick,
            region_start,
            region_end,
            loop_enabled,
            tempo,
            meter,
            running,
            playback_retimed: false,
            capture_clip: Clip::new(),
            ride: Ride::default(),
            capture_held_start: None,
            ticks_into_take: 0,
            live_resting: [None; Controller::RESTING.len()],
            capture_clock_offset: None,
            capture_last_note_at: None,
            take_framing: None,
            fingerprint_cache: FingerprintCache::default(),
            shown_automation: RefCell::default(),
            audio_export: None,
            audio_exports_begun: 0,
            audio_export_atomics,
            performance_lane: PerformanceLane::new(),
            performance_lane_armed,
            performance_lane_key_length,
            performance_lane_launch_quantize,
            performance_lane_hand,
            markers: Markers::default(),
            tempo_map,
            marquee: None,
            modal_open: false,
        }
    }

    // --- Core state accessors/mutators ---
    /// Whether the transport is playing.
    pub(crate) fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// The view's marquee as last mirrored (see the field).
    pub(crate) fn marquee(&self) -> Option<TimeSelectionRect> {
        self.marquee
    }

    /// Mirrors the view's marquee.
    pub(crate) fn set_marquee(&mut self, marquee: Option<TimeSelectionRect>) {
        self.marquee = marquee;
    }

    /// The arrangement's markers.
    pub(crate) fn markers(&self) -> &Markers {
        &self.markers
    }

    /// The arrangement's markers, for the edits that change them (the marker
    /// edits, the time edits that carry them) and a project load.
    pub(crate) fn markers_mut(&mut self) -> &mut Markers {
        &mut self.markers
    }

    /// Whether the view has a modal up, as last mirrored (see the field).
    pub(crate) fn is_modal_open(&self) -> bool {
        self.modal_open
    }

    /// Mirrors whether the view has a modal up.
    pub(crate) fn set_modal_open(&mut self, open: bool) {
        self.modal_open = open;
    }

    /// Current cursor position, in ticks.
    pub(crate) fn cursor_tick(&self) -> i32 {
        self.cursor_tick.load(Ordering::Relaxed)
    }

    /// Places the cursor ([`place_cursor`], as `Transport::set_cursor_tick`
    /// does), for the sequencer-side workflows that position it themselves
    /// (the band-press `select_clip_span_workflow`, the marquee, undo).
    pub(crate) fn set_cursor_tick(&mut self, tick: i32) {
        place_cursor(&self.cursor_tick, &self.running, &self.playback_tick, tick);
        self.place_performance_lane_hand();
    }

    /// Current playback position, in ticks.
    pub(crate) fn playback_tick(&self) -> i32 {
        self.playback_tick.load(Ordering::Relaxed)
    }

    /// Whether a retime moved playback with its notes since the last call
    /// (`Sequencer::retime_clip_events`), clearing it — for the tick pump to
    /// tell the metronome (`Metronome::playback_retimed`).
    pub(crate) fn take_playback_retimed(&mut self) -> bool {
        std::mem::take(&mut self.playback_retimed)
    }

    /// Sets the live section's tempo, in µs per quarter note: the section at
    /// the cursor while stopped, under the playhead while running
    /// (`archive/740-tempo-sections.md` decision 8). With no section markers, the
    /// project tempo. For tests: the app sets it through `SetTempoEdit`.
    #[cfg(test)]
    pub(crate) fn set_tempo(&mut self, value: i32) {
        let section = self.live_section_start();
        self.set_section_tempo(section, value);
    }

    /// Sets the tempo of the section starting at `section_start` (0 for the
    /// first), and publishes the live tempo.
    pub(crate) fn set_section_tempo(&mut self, section_start: i32, value: i32) {
        self.tempo_map.set_section_tempo(section_start, value);
        self.publish_tempo();
    }

    /// The tempo map.
    pub(crate) fn tempo_map(&self) -> &TempoMap {
        &self.tempo_map
    }

    /// Replaces the tempo map (a load, an edit putting one back), and
    /// publishes the live tempo.
    pub(crate) fn set_tempo_map(&mut self, map: TempoMap) {
        self.tempo_map = map;
        self.publish_tempo();
    }

    /// Runs `edit` on the tempo map (the time edits carrying it), publishes
    /// the live tempo, and returns the map as it was, for the undo; `None`
    /// when `edit` changed nothing.
    pub(crate) fn edit_tempo_map(&mut self, edit: impl FnOnce(&mut TempoMap)) -> Option<TempoMap> {
        let before = self.tempo_map.clone();
        edit(&mut self.tempo_map);
        self.publish_tempo();
        (self.tempo_map != before).then_some(before)
    }

    /// The tick the live tempo is read at: the playhead while running, the
    /// cursor while stopped (`archive/740-tempo-sections.md` decision 8).
    pub(crate) fn live_tick(&self) -> i32 {
        if self.is_running() {
            self.playback_tick()
        } else {
            self.cursor_tick()
        }
    }

    /// Where the live section starts (see [`live_tick`](Self::live_tick)).
    pub(crate) fn live_section_start(&self) -> i32 {
        self.tempo_map.section_start(self.live_tick())
    }

    /// The tempo at `tick`, µs per quarter note.
    pub(crate) fn tempo_at(&self, tick: i32) -> i32 {
        self.tempo_map.tempo_at(tick)
    }

    /// Stores the live section's tempo in the shared `tempo` atomic, which
    /// the clock, the plugins' transport and the MIDI input read: called
    /// after every tick played and every command, so playback takes a
    /// section's tempo from the tick it enters it on, and the stopped click
    /// pulses at the cursor's section.
    /// Returns whether it changed, so the caller can repaint the BPM chip.
    pub(crate) fn publish_tempo(&self) -> bool {
        let tempo = self.tempo_map.tempo_at(self.live_tick());
        let changed = self.tempo.load(Ordering::Relaxed) != tempo;
        if changed {
            self.tempo.store(tempo, Ordering::Relaxed);
        }
        changed
    }

    /// Sets the project's time signature. Moves nothing: notes, clips and
    /// the loop region keep their ticks (`archive/270-time-signature.md`).
    /// The lane's hand is placed afresh, as the cursor's key moved.
    pub(crate) fn set_meter(&self, meter: Meter) {
        self.meter.store(meter.to_bits(), Ordering::Relaxed);
        self.place_performance_lane_hand();
    }

    /// Sets how far each performance-lane key jumps. Kept as chosen, a half
    /// bar in an odd meter too (`KeyLength::in_meter` decides what plays).
    /// The lane's hand is placed afresh, as the cursor's key moved.
    pub(crate) fn set_performance_lane_key_length(&self, length: KeyLength) {
        self.performance_lane_key_length
            .store(length.to_bits(), Ordering::Relaxed);
        self.place_performance_lane_hand();
    }

    /// How far each performance-lane key jumps, as chosen.
    pub(crate) fn performance_lane_key_length(&self) -> KeyLength {
        KeyLength::from_bits(self.performance_lane_key_length.load(Ordering::Relaxed))
    }

    /// Turns the lane's launch quantize on (a press while running waits for
    /// the next beat) or off (it jumps at once). A press already waiting
    /// still lands: it was made under the old choice
    /// (`archive/610-launch-quantize.md` § Turning it off).
    pub(crate) fn set_performance_lane_launch_quantize(&self, on: bool) {
        self.performance_lane_launch_quantize
            .store(on, Ordering::Relaxed);
    }

    /// Whether a lane press while running waits for the next beat.
    pub(crate) fn performance_lane_launch_quantize(&self) -> bool {
        self.performance_lane_launch_quantize
            .load(Ordering::Relaxed)
    }

    /// Sets both loop-region bounds directly (no normalization / clock realign
    /// — the transport owns that path).
    pub(crate) fn set_global_region(&mut self, start: i32, end: i32) {
        self.region_start.store(start, Ordering::Relaxed);
        self.region_end.store(end, Ordering::Relaxed);
    }

    // --- Clip and track management ---
    /// Empties the running capture buffer, the knob moves beside it too. A
    /// knob still held while running is in the next take from where it
    /// stands.
    pub(crate) fn reset_capture(&mut self) {
        self.capture_clip = Clip::new();
        self.capture_held_start = None;
        self.capture_clock_offset = None;
        self.capture_last_note_at = None;
        let tracks = &self.tracks;
        self.ride.retain_held(|track_id, param| {
            tracks.iter().any(|track| {
                track.id() == track_id
                    && knob_holding(track.knobs(), param)
                        .is_some_and(|knob| track.is_knob_held(knob))
            })
        });
        if self.is_running() {
            self.ride.restart(self.playback_tick());
        } else {
            self.ride.clear();
        }
    }

    // --- Project accessors ---
    /// The live tempo in µs per quarter note: the section at the cursor while
    /// stopped, under the playhead while running
    /// ([`publish_tempo`](Self::publish_tempo)). Only the tests and the debug
    /// build's capture fixtures read it here.
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn tempo_us(&self) -> i32 {
        self.tempo.load(Ordering::Relaxed)
    }

    /// The project's time signature.
    pub(crate) fn meter(&self) -> Meter {
        Meter::from_bits(self.meter.load(Ordering::Relaxed))
    }

    /// Loop-region start tick.
    pub(crate) fn region_start(&self) -> i32 {
        self.region_start.load(Ordering::Relaxed)
    }

    /// Loop-region end tick.
    pub(crate) fn region_end(&self) -> i32 {
        self.region_end.load(Ordering::Relaxed)
    }

    /// Whether playback loops at the region end.
    pub(crate) fn is_loop_enabled(&self) -> bool {
        self.loop_enabled.load(Ordering::Relaxed)
    }

    /// Whether playback is actually wrapping — the loop is on *and*
    /// `playback_tick` is inside the region and the performance lane isn't
    /// armed (`archive/520-performance-capture.md` decision 5), the same condition
    /// `Transport::tick` wraps on. A start after the region end runs linearly
    /// with the loop flag still set; running capture sizes and windows such a
    /// take as linear (`100-running-capture.md`).
    pub(crate) fn playback_is_looping(&self) -> bool {
        self.is_loop_enabled()
            && !self.is_performance_lane_armed()
            && (self.region_start()..self.region_end()).contains(&self.playback_tick())
    }

    /// The loop region's length, floored to [`config::REGION_LENGTH_DEFAULT`].
    /// The default phrase-window size: the stopped `/`'s detection window.
    pub(crate) fn loop_reference_length(&self) -> i32 {
        (self.region_end() - self.region_start()).max(config::REGION_LENGTH_DEFAULT)
    }

    /// Shifts the loop region by `delta` ticks (both edges). Used by
    /// `DuplicateTimeEdit` so a loop that sat within or after the duplicated
    /// span slides along with the inserted time and keeps its relative position.
    /// The two atomics are stored separately and can momentarily tear; readers
    /// (`Display::region_bounds_snapshot`) already retry, and this runs on an
    /// edit action, not a hot path.
    pub(crate) fn shift_region(&self, delta: i32) {
        self.region_start.fetch_add(delta, Ordering::Relaxed);
        self.region_end.fetch_add(delta, Ordering::Relaxed);
    }

    /// What the last project fingerprint hashed (`FingerprintCache`).
    pub(crate) fn fingerprint_cache(&self) -> &FingerprintCache {
        &self.fingerprint_cache
    }

    /// Every track's automation as the view was last sent it.
    pub(crate) fn shown_automation(&self) -> &RefCell<Vec<Automation>> {
        &self.shown_automation
    }

    /// The arrangement tracks.
    pub(crate) fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Mutable access to the arrangement tracks.
    pub(crate) fn tracks_mut(&mut self) -> &mut [Track] {
        &mut self.tracks
    }

    /// The engine slot of the track at `track_idx`, `None` out of range.
    pub(super) fn slot_of(&self, track_idx: usize) -> Option<usize> {
        self.tracks.get(track_idx).map(Track::slot)
    }

    /// The lowest engine slot no track holds — always `Some` below
    /// `MAX_TRACKS` tracks.
    pub(super) fn free_slot(&self) -> Option<usize> {
        (0..config::MAX_TRACKS).find(|&slot| self.tracks.iter().all(|t| t.slot() != slot))
    }

    // --- Project mutators ---
    /// Sets how many tracks the project has, clamped to `1..=MAX_TRACKS`:
    /// drops tracks off the end, or appends empty MIDI-Out tracks each on
    /// the channel matching its index. For a project load, after
    /// [`new_project`](Self::new_project) (which puts every track back in the
    /// slot matching its position, so this one's appends get theirs too) — it
    /// doesn't release a dropped track's sounding notes.
    pub(crate) fn set_track_count(&mut self, count: usize) {
        let count = count.clamp(1, config::MAX_TRACKS);
        self.tracks.truncate(count);
        while self.tracks.len() < count {
            let idx = self.tracks.len();
            let mut track = default_track(idx);
            track.set_slot(self.free_slot().unwrap_or(idx));
            self.tracks.push(track);
        }
    }

    /// Wipes the session back to an empty project: clears every track, the
    /// capture buffer, selections, the clipboard and the
    /// performance lane; resets position, region, tempo, meter and the mixer to
    /// defaults. See `060-persistence.md`.
    pub(crate) fn new_project(&mut self) {
        // Back to slot = position: the loaded project's plugins are all
        // reloaded and its mix values all written afresh, so no engine state
        // has to stay where it was. Colours go back to position and names
        // to the number too; a load then sets each track's saved ones.
        for (idx, track) in self.tracks.iter_mut().enumerate() {
            track.clear();
            track.set_slot(idx);
            track.set_color_slot(idx);
            track.set_name(None);
            track.set_knobs(UNASSIGNED_KNOBS);
        }
        self.instrument_notes.clear();
        self.reset_capture();
        self.track_selection = Selection::new();
        self.clip_selection = Selection::new();
        self.playback_tick.store(0, Ordering::Relaxed);
        self.cursor_tick.store(0, Ordering::Relaxed);
        self.region_start.store(0, Ordering::Relaxed);
        self.region_end
            .store(config::REGION_LENGTH_DEFAULT, Ordering::Relaxed);
        self.set_tempo_map(TempoMap::new(config::TEMPO_US_DEFAULT));
        self.set_meter(Meter::FOUR_FOUR);
        self.set_performance_lane_key_length(KeyLength::default());
        self.set_performance_lane_launch_quantize(true);
        self.set_performance_lane_armed(false);
        self.performance_lane.clear();
        self.markers = Markers::default();
        self.clip_clipboard = None;
        self.note_clipboard.clear();
        self.reset_track_mix();
    }
}

/// A fresh empty track for position `idx`, in the slot and colour of the
/// same number: MIDI out on the channel matching its index (track 1 on
/// channel 1).
fn default_track(idx: usize) -> Track {
    Track::new(TrackOutput::MidiOut { channel: idx as u8 }, idx, idx)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use crate::core::config;
    use crate::core::sequencer::test_support::sequencer_at_tempo;
    use crate::core::time::Meter;

    #[test]
    fn a_stopped_cursor_placed_by_the_sequencer_parks_playback_there() {
        // The marquee and undo place the cursor through the sequencer: the
        // same parking as the transport's clicks and arrows.
        let mut sequencer = sequencer_at_tempo(config::TEMPO_US_DEFAULT).0;
        sequencer.playback_tick.store(3840, Ordering::Relaxed);

        sequencer.set_cursor_tick(960);
        assert_eq!(sequencer.playback_tick(), 960);

        sequencer.running.store(true, Ordering::Relaxed);
        sequencer.set_cursor_tick(1920);
        assert_eq!(
            sequencer.playback_tick(),
            960,
            "running, playback is left alone"
        );
    }

    #[test]
    fn new_project_resets_tempo_to_default() {
        let mut sequencer = sequencer_at_tempo(config::TEMPO_US_DEFAULT / 2).0;

        sequencer.new_project();

        assert_eq!(sequencer.tempo_us(), config::TEMPO_US_DEFAULT);
    }

    #[test]
    fn a_fresh_sequencer_has_the_default_track_count() {
        let sequencer = sequencer_at_tempo(config::TEMPO_US_DEFAULT).0;

        assert_eq!(sequencer.tracks().len(), config::DEFAULT_TRACK_COUNT);
    }

    #[test]
    fn set_track_count_grows_with_midi_tracks_on_their_own_channels() {
        let mut sequencer = sequencer_at_tempo(config::TEMPO_US_DEFAULT).0;

        sequencer.set_track_count(6);

        let channels: Vec<u8> = sequencer
            .tracks()
            .iter()
            .map(|t| t.midi_channel())
            .collect();
        assert_eq!(channels, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn set_track_count_shrinks_and_clamps_to_one_through_max() {
        let mut sequencer = sequencer_at_tempo(config::TEMPO_US_DEFAULT).0;

        sequencer.set_track_count(2);
        assert_eq!(sequencer.tracks().len(), 2);

        sequencer.set_track_count(0);
        assert_eq!(sequencer.tracks().len(), 1);

        sequencer.set_track_count(config::MAX_TRACKS + 5);
        assert_eq!(sequencer.tracks().len(), config::MAX_TRACKS);
    }

    #[test]
    fn loop_reference_length_tracks_the_loop_region_with_a_default_floor() {
        let mut seq = sequencer_at_tempo(config::TEMPO_US_DEFAULT).0;
        let bar = Meter::FOUR_FOUR.bar_ticks();

        // Fresh sequencer: region is the default window.
        assert_eq!(seq.loop_reference_length(), config::REGION_LENGTH_DEFAULT);

        // A wider loop is reflected directly.
        seq.set_global_region(bar, bar * 5);
        assert_eq!(seq.loop_reference_length(), bar * 4);

        // A degenerate zero-width region floors to the default.
        seq.set_global_region(bar * 2, bar * 2);
        assert_eq!(seq.loop_reference_length(), config::REGION_LENGTH_DEFAULT);
    }

    /// Looping means the loop flag *and* playback inside the region — the
    /// transport's own wrap condition. Playback parked outside the region
    /// (a start after its end) runs linearly with the flag still set.
    #[test]
    fn playback_is_looping_requires_the_flag_and_playback_inside_the_region() {
        let mut seq = sequencer_at_tempo(config::TEMPO_US_DEFAULT).0;
        let bar = Meter::FOUR_FOUR.bar_ticks();
        seq.set_global_region(bar * 2, bar * 4);
        seq.loop_enabled.store(true, Ordering::Relaxed);

        seq.playback_tick.store(bar * 2, Ordering::Relaxed);
        assert!(seq.playback_is_looping(), "region start is inside");
        seq.playback_tick.store(bar * 4 - 1, Ordering::Relaxed);
        assert!(
            seq.playback_is_looping(),
            "last tick before the end is inside"
        );

        seq.playback_tick.store(bar * 4, Ordering::Relaxed);
        assert!(!seq.playback_is_looping(), "region end is half-open");
        seq.playback_tick.store(bar * 2 - 1, Ordering::Relaxed);
        assert!(!seq.playback_is_looping(), "before the region never wraps");

        seq.playback_tick.store(bar * 3, Ordering::Relaxed);
        seq.loop_enabled.store(false, Ordering::Relaxed);
        assert!(!seq.playback_is_looping(), "flag off never wraps");
    }

    /// The armed performance lane never wraps (`archive/520-performance-capture.md`
    /// decision 5), so playback isn't looping there, the flag on or not.
    #[test]
    fn playback_is_not_looping_while_the_performance_lane_is_armed() {
        let mut seq = sequencer_at_tempo(config::TEMPO_US_DEFAULT).0;
        let bar = Meter::FOUR_FOUR.bar_ticks();
        seq.set_global_region(0, bar * 4);
        seq.loop_enabled.store(true, Ordering::Relaxed);
        seq.playback_tick.store(bar, Ordering::Relaxed);
        assert!(seq.playback_is_looping());

        seq.set_performance_lane_armed(true);
        assert!(!seq.playback_is_looping());
        seq.set_performance_lane_armed(false);
        assert!(
            seq.playback_is_looping(),
            "a track selected: it loops again"
        );
    }
}
