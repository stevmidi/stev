//! Fixtures shared by the sequencer's unit tests.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU16, AtomicU32, Ordering},
};
use std::time::Instant;

use crossbeam_channel::{Receiver, unbounded};
use rtrb::{Consumer, RingBuffer};

use crate::core::{
    config,
    input_event::TimeSelectionRect,
    midi::out_queue::MidiOutMessage,
    shared_atomics::{AudioExportAtomics, TrackMixAtomics},
    time::Meter,
};
use crate::models::{
    clip::Clip,
    event::{Event, EventType},
    performance_lane::{Hand, KeyLength},
    tempo_map::{TempoChange, TempoMap},
    track::{InstrumentRef, Track, TrackOutput},
};

use super::ExportMark;
use super::{ClipInstrumentEvent, Sequencer};

/// A stopped sequencer with its default tracks and the default tempo (region
/// `[0, 0)`), plus both output ends so a test can read what playback sent: the
/// MIDI-out receiver and the consumer end of the plugin MIDI ring.
pub(super) fn sequencer_with_outputs(
    loop_enabled: bool,
) -> (
    Sequencer,
    Receiver<MidiOutMessage>,
    Consumer<ClipInstrumentEvent>,
) {
    let (midi_out_tx, midi_out_rx) = unbounded();
    let (plugin_midi_tx, plugin_midi_rx) = RingBuffer::new(1024);

    let sequencer = Sequencer::new(
        midi_out_tx,
        plugin_midi_tx,
        RingBuffer::new(8).0,
        Arc::new(AtomicI32::new(0)),
        Arc::new(AtomicI32::new(0)),
        Arc::new(AtomicI32::new(0)),
        Arc::new(AtomicI32::new(0)),
        Arc::new(AtomicBool::new(loop_enabled)),
        Arc::new(AtomicBool::new(false)), // running
        Arc::new(AtomicI32::new(config::TEMPO_US_DEFAULT)),
        Arc::new(AtomicU16::new(Meter::FOUR_FOUR.to_bits())),
        Arc::new(AtomicU8::new(0)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicU8::new(KeyLength::default().to_bits())),
        Arc::new(AtomicBool::new(true)), // launch quantize
        Arc::new(AtomicU32::new(Hand::default().to_bits())),
        Arc::new(TrackMixAtomics::new()),
        Arc::new(AudioExportAtomics::default()),
    );
    (sequencer, midi_out_rx, plugin_midi_rx)
}

/// [`sequencer_with_outputs`] with the loop on over the default-length region
/// `[0, REGION_LENGTH_DEFAULT)` and the tempo at `tempo_us`.
pub(super) fn sequencer_at_tempo(
    tempo_us: i32,
) -> (
    Sequencer,
    Receiver<MidiOutMessage>,
    Consumer<ClipInstrumentEvent>,
) {
    let (mut sequencer, midi_out_rx, plugin_midi_rx) = sequencer_with_outputs(true);
    sequencer.set_tempo(tempo_us);
    sequencer
        .region_end
        .store(config::REGION_LENGTH_DEFAULT, Ordering::Relaxed);
    (sequencer, midi_out_rx, plugin_midi_rx)
}

/// [`sequencer_with_outputs`] without the MIDI-out receiver.
pub(super) fn sequencer_with(loop_enabled: bool) -> (Sequencer, Consumer<ClipInstrumentEvent>) {
    let (sequencer, _midi_out_rx, plugin_midi_rx) = sequencer_with_outputs(loop_enabled);
    (sequencer, plugin_midi_rx)
}

/// Every MIDI message playback has pushed to the plugin ring so far — the
/// consumer end [`sequencer_with`] hands back.
pub(super) fn drain(rx: &mut Consumer<ClipInstrumentEvent>) -> Vec<[u8; 3]> {
    std::iter::from_fn(|| rx.pop().ok())
        .filter_map(|e| e.message.midi())
        .collect()
}

/// A stopped sequencer and the far ends of both feeds the plugin host's
/// mixer reads from it: the clip events and the audio export's marks.
pub(crate) fn sequencer_with_mixer_feeds() -> (
    Sequencer,
    Consumer<ClipInstrumentEvent>,
    Consumer<ExportMark>,
) {
    let (mut sequencer, clip_events) = sequencer_with(false);
    let (marks_tx, marks) = RingBuffer::new(4);
    sequencer.export_mark_tx = marks_tx;
    (sequencer, clip_events, marks)
}

/// Plays every tick of `sequencer`'s audio export due before `until`, as the
/// `"sequencer"` thread's step arm does but for the transport, and returns
/// how many that was.
pub(crate) fn step_audio_export(sequencer: &mut Sequencer, until: Instant) -> usize {
    let mut played = 0;
    while let Some(at) = sequencer.next_audio_export_tick(until) {
        sequencer.tick(at);
        played += 1;
    }
    played
}

/// [`sequencer_with`] with the loop enabled, without the ring.
pub(crate) fn test_sequencer() -> Sequencer {
    sequencer_with(true).0
}

/// The tracks' colour slots, in order.
pub(crate) fn track_colors(sequencer: &Sequencer) -> Vec<usize> {
    sequencer.tracks().iter().map(Track::color_slot).collect()
}

/// Puts tempo section markers `(tick, tempo_us)` on `sequencer`, its first
/// tempo kept (`archive/740-tempo-sections.md`).
pub(crate) fn set_sections(sequencer: &mut Sequencer, sections: &[(i32, i32)]) {
    let first = sequencer.tempo_map().first();
    sequencer.set_tempo_map(TempoMap::from_saved(
        first,
        sections
            .iter()
            .map(|&(tick, tempo_us)| TempoChange { tick, tempo_us }),
    ));
}

/// `sequencer`'s tempo section markers, as `(tick, tempo_us)`.
pub(crate) fn sections(sequencer: &Sequencer) -> Vec<(i32, i32)> {
    let changes = sequencer.tempo_map().changes().iter();
    changes
        .map(|change| (change.tick, change.tempo_us))
        .collect()
}

/// An empty clip spanning `[start_tick, start_tick + length)`.
pub(crate) fn clip_at(start_tick: i32, length: i32) -> Clip {
    let mut clip = Clip::new();
    clip.set_start_tick(start_tick);
    clip.region_mut().set_region(Some(0), Some(length));
    clip
}

/// A clip with a note every 500 ticks, so a piece's region window can be
/// checked to still frame exactly its own material, its full event list
/// kept.
pub(crate) fn clip_with_marker_notes(start_tick: i32, length: i32) -> Clip {
    let mut clip = clip_at(start_tick, length);
    for offset in (0..length).step_by(500) {
        clip.add_event(Event::new(offset, 0, vec![0x90, 60, 100]));
    }
    clip
}

/// `(start, end)` of every clip on a track, in order.
pub(crate) fn spans(sequencer: &Sequencer, track_idx: usize) -> Vec<(i32, i32)> {
    sequencer.tracks()[track_idx]
        .clips()
        .iter()
        .map(|c| (c.start_tick(), c.end_tick()))
        .collect()
}

/// An arranger marquee over ticks `[start, end)` × tracks
/// `track_start..=track_end`.
pub(crate) fn rect(
    start: i32,
    end: i32,
    track_start: usize,
    track_end: usize,
) -> TimeSelectionRect {
    TimeSelectionRect {
        start,
        end,
        track_start,
        track_end,
    }
}

/// A stub plugin output with `state` as its state blob.
pub(crate) fn stub_instrument(state: Vec<u8>) -> TrackOutput {
    TrackOutput::Instrument(InstrumentRef {
        bundle_path: "/x.clap".into(),
        plugin_id: "id".into(),
        display_name: "Synth".into(),
        state: state.into(),
    })
}

/// Routes track 0 to a stub instrument, so its clip events go to the plugin
/// ring rather than MIDI out.
pub(super) fn instrument_track_0(sequencer: &mut Sequencer) {
    sequencer.tracks_mut()[0].set_output(stub_instrument(Vec::new()));
}

/// A key's edge at `tick`: `status` `0x90` presses `pitch`, `0x80` releases
/// it. Length unpaired.
pub(crate) fn key(tick: i32, status: u8, pitch: u8) -> Event {
    Event::new(tick, 0, vec![status, pitch, 100])
}

/// A middle-C `NoteOn` (velocity 100) at `tick`, length unpaired.
pub(crate) fn note_on(tick: i32) -> Event {
    Event::new(tick, 0, vec![0x90, 60, 100])
}

/// The middle-C `NoteOff` matching [`note_on`], at `tick`.
pub(crate) fn note_off(tick: i32) -> Event {
    Event::new(tick, 0, vec![0x80, 60, 0])
}

/// A pitch-bend move at `tick`, `msb` its upper seven bits.
pub(crate) fn bend_at(tick: i32, msb: u8) -> Event {
    Event::new(tick, 0, vec![0xE0, 0x00, msb])
}

/// A mod-wheel move to `value` at `tick`.
pub(crate) fn mod_at(tick: i32, value: u8) -> Event {
    Event::new(tick, 0, vec![0xB0, 0x01, value])
}

/// A knob's move: Control Change `cc` to `value` at `tick`.
pub(crate) fn cc_at(tick: i32, cc: u8, value: u8) -> Event {
    Event::new(tick, 0, vec![0xB0, cc, value])
}

/// Everything sent to MIDI Out on `rx` since the last call, as bytes.
pub(crate) fn midi_out_bytes(rx: &Receiver<MidiOutMessage>) -> Vec<Vec<u8>> {
    rx.try_iter().map(|message| message.bytes).collect()
}

/// The wheel moves among `events` as `(tick, message)`.
pub(crate) fn wheel_moves(events: &[Event]) -> Vec<(i32, Vec<u8>)> {
    events
        .iter()
        .filter(|event| !event.is_note_edge())
        .map(|event| (event.tick(), event.midi_message().to_vec()))
        .collect()
}

/// `ticks` sequencer ticks from wherever playback is, collecting the
/// note numbers of the NoteOns that reached the instrument.
pub(super) fn tick_and_collect(
    seq: &mut Sequencer,
    rx: &mut Consumer<ClipInstrumentEvent>,
    ticks: i32,
) -> Vec<u8> {
    tick_and_collect_messages(seq, rx, ticks)
        .into_iter()
        .filter_map(|(status, note)| (status == 0x90).then_some(note))
        .collect()
}

/// Every note message `(status high nibble, note)` the next `ticks` ticks
/// send, a velocity-0 `NoteOn` counted as a `NoteOff`.
pub(super) fn tick_and_collect_messages(
    seq: &mut Sequencer,
    rx: &mut Consumer<ClipInstrumentEvent>,
    ticks: i32,
) -> Vec<(u8, u8)> {
    let at = Instant::now();
    let mut messages = Vec::new();
    for _ in 0..ticks {
        seq.tick(at);
        while let Ok(ev) = rx.pop() {
            let Some(message) = ev.message.midi() else {
                continue;
            };
            let status = match message[0] & 0xf0 {
                0x90 if message[2] == 0 => 0x80,
                status @ (0x80 | 0x90) => status,
                _ => continue,
            };
            messages.push((status, message[1]));
        }
    }
    messages
}

/// `(tick, note, length)` of each of `clip`'s notes, in order.
pub(crate) fn clip_notes(clip: &Clip) -> Vec<(i32, u8, i32)> {
    clip.events()
        .iter()
        .filter(|event| event.event_type() == Some(EventType::NoteOn))
        .map(|event| {
            let note = event.note_number().unwrap_or(0);
            (event.tick(), note, event.end_tick() - event.tick())
        })
        .collect()
}

/// Rides knob `knob` of the track at `track_idx` while the transport runs:
/// held at `start`, turned through `moves` as playback reaches each
/// arrangement tick, let go on the tick after the last. `clock` is how far
/// the capture clock is ahead of the arrangement: whole loops, once one has
/// wrapped.
pub(crate) fn ride_knob(
    sequencer: &mut Sequencer,
    (track_idx, knob): (usize, usize),
    start: f64,
    moves: &[(i32, f64)],
    clock: i32,
) {
    let at = |sequencer: &mut Sequencer, tick: i32| {
        sequencer.playback_tick.store(tick, Ordering::Relaxed);
        sequencer.ride.played(tick);
        tick + clock
    };
    let first = at(sequencer, moves[0].0);
    sequencer.hold_knob(track_idx, knob, Some(start), first);
    for &(tick, value) in moves {
        let tick = at(sequencer, tick);
        sequencer.turn_knob(track_idx, knob, value, tick);
    }
    let last = at(sequencer, moves[moves.len() - 1].0 + 1);
    sequencer.release_knob(track_idx, knob, last);
}

/// Playback reaches the loop's end and wraps to its start, as the transport
/// moves it.
pub(crate) fn wrap_loop(sequencer: &mut Sequencer) {
    let (start, end) = (sequencer.region_start(), sequencer.region_end());
    sequencer.ride.played(end - 1);
    sequencer.playback_tick.store(start, Ordering::Relaxed);
    sequencer.mark_ride_jump(start);
}
