//! [`MidiInputForwarder`] — owns the live `midir` input connection and fans
//! each incoming message out to live MIDI-thru and the instrument-plugin tap,
//! its note edges and wheel moves to the sequencer (for capture, or the
//! armed performance lane, which takes the keyboard's previous/next buttons
//! too, `archive/570-lane-octave-buttons.md` § 3), and its
//! note edges to the `NoteLogger`. The fan-out itself is a
//! [`LiveInputRouter`], one per source: the computer keyboard (`Display`'s
//! note keys, routed on the `"computerkeys"` thread) gets one of its own and so
//! reaches everything a port does.
//!
//! Every message is stamped with the `clock_tick` it landed on — where in the
//! arrangement it was played — with a sub-tick interpolation so a note landing
//! between clock firings isn't quantized to the last one — see
//! `precise_input_tick` and `150-clock-position-sync.md`.

use crossbeam_channel::Sender;
use log::info;
use midir::{MidiInput, MidiInputConnection};
use rtrb::Producer;
use std::{
    error::Error,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering},
    },
};

use midir::Ignore;
use midir::os::unix::VirtualInput;

use crate::core::midi::port::VIRTUAL_PORT_NAME;
use crate::core::{
    midi::{
        input_tick::{InputClock, input_tick_at_arrival, precise_input_tick},
        message::{Midi3, is_lane_octave_button, is_recorded, midi3, parse_note, rewrite_channel},
        out_queue::MidiOutMessage,
        port::pickable_port_names,
    },
    note_logger::NoteLoggerCommand,
    shared_atomics::{AudioExportAtomics, LiveNotes},
    time::monotonic_nanos,
};

/// Shared handle to the live-instrument `rtrb` producer — see the field doc on
/// `MidiInputForwarder::instrument_midi_tx` for why it needs `Arc<Mutex<_>>`.
type SharedInstrumentMidiProducer = Arc<Mutex<Producer<(usize, Midi3)>>>;

/// A message on its way to the capture buffer: its bytes and the `clock_tick`
/// it landed on, sub-tick corrected ([`precise_input_tick`]). A `clock_tick`,
/// not a `playback_tick`: the two differ by whole loops
/// (`150-clock-position-sync.md`).
pub(crate) type RecordedMidi = (Vec<u8>, i32);

/// Owns the live `midir` input connection and fans each message out to its
/// several consumers. See the module docs.
pub(crate) struct MidiInputForwarder {
    // Communication channels
    /// Raw bytes + their `clock_tick` to the `"sequencer"` thread — only what
    /// a take records ([`is_recorded`]), and while the performance lane is
    /// armed its octave buttons ([`is_lane_octave_button`]).
    midi_in_tx: Sender<RecordedMidi>,
    /// MIDI-thru to the `"midiout"` thread.
    midi_out_tx: Sender<MidiOutMessage>,
    /// Note-on records to the `NoteLogger`.
    note_logger_command_tx: Sender<NoteLoggerCommand>,
    /// Live-input tap for the hosted instrument plugins, tagged with
    /// `live_instrument_target`. A realtime-safe `rtrb` SPSC ring producer —
    /// wrapped in `Arc<Mutex<_>>` (unlike a `crossbeam_channel::Sender`, an
    /// `rtrb::Producer` isn't `Clone`) purely so each reconnect in
    /// `forward_messages_to_named` can move a fresh handle into its callback
    /// closure. The lock is only ever taken on an input source's thread, or on
    /// `"midiwatcher"` as it closes a port ([`PortRouter`]) — never
    /// on the realtime audio thread that pops the other end.
    instrument_midi_tx: SharedInstrumentMidiProducer,

    // State
    /// The clock, read to stamp each message, a note arriving between clock
    /// firings at a fractional tick. See [`precise_input_tick`] and the
    /// `input_tick` submodule.
    clock: InputClock,
    /// MIDI channel (0–15) of the armed track.
    arm_channel: Arc<AtomicU8>,
    /// True while the arranger performance lane is armed — suppresses the
    /// MIDI-OUT thru-forward so trigger keys stay silent during performance.
    performance_lane_armed: Arc<AtomicBool>,
    /// The instrument track the live keyboard is routed to (`-1` = none),
    /// written by `Display`'s plugin host. Used to tag `instrument_midi_tx`
    /// sends with the right track.
    live_instrument_target: Arc<AtomicI32>,
    /// The running audio export, which keeps the keyboard off the plugins.
    audio_export: Arc<AudioExportAtomics>,
    /// The held-note set the piano roll lights its keys from.
    live_notes: Arc<LiveNotes>,
}

impl MidiInputForwarder {
    /// Wires the forwarder to its output channels and the shared clock /
    /// tempo / arm atomics.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        midi_in_tx: Sender<RecordedMidi>,
        midi_out_tx: Sender<MidiOutMessage>,
        note_logger_command_tx: Sender<NoteLoggerCommand>,
        instrument_midi_tx: Producer<(usize, Midi3)>,
        clock: InputClock,
        arm_channel: Arc<AtomicU8>,
        performance_lane_armed: Arc<AtomicBool>,
        live_instrument_target: Arc<AtomicI32>,
        audio_export: Arc<AudioExportAtomics>,
        live_notes: Arc<LiveNotes>,
    ) -> Self {
        MidiInputForwarder {
            midi_in_tx,
            midi_out_tx,
            note_logger_command_tx,
            instrument_midi_tx: Arc::new(Mutex::new(instrument_midi_tx)),
            clock,
            arm_channel,
            performance_lane_armed,
            live_instrument_target,
            audio_export,
            live_notes,
        }
    }

    /// Names of the available MIDI input ports, minus our own virtual endpoints,
    /// with the virtual port first. For the settings modal.
    pub(crate) fn in_port_names() -> Vec<String> {
        let Ok(midi_in) = MidiInput::new("MIDI Input") else {
            return Vec::new();
        };
        pickable_port_names(
            midi_in
                .ports()
                .iter()
                .filter_map(|p| midi_in.port_name(p).ok()),
        )
    }

    /// A fresh [`LiveInputRouter`] on this forwarder's channels and routing
    /// atomics, holding no notes — one per input source (each port
    /// connection, the computer keyboard).
    pub(crate) fn router(&self) -> LiveInputRouter {
        LiveInputRouter {
            midi_in_tx: self.midi_in_tx.clone(),
            midi_out_tx: self.midi_out_tx.clone(),
            note_logger_command_tx: self.note_logger_command_tx.clone(),
            instrument_midi_tx: self.instrument_midi_tx.clone(),
            arm_channel: self.arm_channel.clone(),
            performance_lane_armed: self.performance_lane_armed.clone(),
            live_instrument_target: self.live_instrument_target.clone(),
            audio_export: self.audio_export.clone(),
            live_notes: self.live_notes.clone(),
            held_note_channels: [None; 128],
            held_live_targets: [None; 128],
        }
    }

    /// The `clock_tick` of a message that arrived at `arrival_ns` on the
    /// [`monotonic_nanos`] timeline — for
    /// a source with no `midir` stamp of its own (the computer keyboard).
    pub(crate) fn tick_at(&self, arrival_ns: u64) -> i32 {
        input_tick_at_arrival(&self.clock, arrival_ns)
    }

    /// Opens the input connection on the named port and starts forwarding —
    /// the reconnect path from the settings modal. Returns the live connection
    /// (dropping it closes the port).
    pub(crate) fn forward_messages_to_named(
        &self,
        port_name: &str,
    ) -> Result<MidiInputConnection<()>, Box<dyn Error>> {
        let mut midi_in = MidiInput::new("MIDI Input").unwrap();
        midi_in.ignore(Ignore::None);

        let mut port = PortRouter {
            router: self.router(),
            clock: self.clock.clone(),
        };

        // Smallest `(callback monotonic time − midir stamp)` seen so far — the
        // running estimate of the fixed offset between midir's per-connection
        // µs epoch and `time::monotonic_nanos`. Converges to the true offset as
        // soon as one message is delivered with near-zero dispatch latency, and
        // then recovers each later message's real arrival time even if a burst
        // is processed late. `i64::MAX` = not yet calibrated.
        let mut min_ts_offset_ns: i64 = i64::MAX;

        let callback = move |midir_ts_us: u64, message: &[u8], _: &mut ()| {
            // Capture timing first, before any of the routing work.
            let tick = precise_input_tick(&port.clock, midir_ts_us, &mut min_ts_offset_ns);
            port.router.route(message, tick);
        };

        if port_name == VIRTUAL_PORT_NAME {
            let conn = midi_in.create_virtual(port_name, callback, ())?;
            info!("Created virtual input port: {}", port_name);
            return Ok(conn);
        }

        let midi_in_ports = midi_in.ports();
        let in_port = midi_in_ports
            .iter()
            .find(|p| midi_in.port_name(p).ok().as_deref() == Some(port_name))
            .ok_or_else(|| format!("error: MIDI input port '{}' not found", port_name))?;

        let midi_in_connection = midi_in.connect(in_port, "midi-in", callback, ())?;
        info!("Connected to input port: {}", port_name);
        Ok(midi_in_connection)
    }
}

/// One live-input source's routing: fans each message out to MIDI-thru, the
/// hosted-instrument tap, the note logger and the sequencer, rewritten onto
/// the armed track's channel. Built by [`MidiInputForwarder::router`], one per
/// source — a port connection's `midir` callback, or the computer keyboard on
/// the `"computerkeys"` thread — since the held-note tables below belong to
/// the source whose note-offs they route.
pub(crate) struct LiveInputRouter {
    /// Recorded messages + their `clock_tick` to the `"sequencer"` thread.
    midi_in_tx: Sender<RecordedMidi>,
    /// MIDI-thru to the `"midiout"` thread.
    midi_out_tx: Sender<MidiOutMessage>,
    /// Note-on records to the `NoteLogger`.
    note_logger_command_tx: Sender<NoteLoggerCommand>,
    /// The hosted-instrument tap — see `MidiInputForwarder::instrument_midi_tx`.
    /// Its lock is taken only on the input source's own thread (the `midir`
    /// callback, the `"computerkeys"` thread) or as a port closes
    /// ([`PortRouter`]), never on the audio or render thread.
    instrument_midi_tx: SharedInstrumentMidiProducer,
    /// MIDI channel (0–15) of the armed track.
    arm_channel: Arc<AtomicU8>,
    /// True while the arranger performance lane is armed.
    performance_lane_armed: Arc<AtomicBool>,
    /// The instrument track the live keyboard is routed to (`-1` = none).
    live_instrument_target: Arc<AtomicI32>,
    /// The running audio export, which keeps the keyboard off the plugins.
    audio_export: Arc<AudioExportAtomics>,
    /// The held-note set the piano roll lights its keys from.
    live_notes: Arc<LiveNotes>,
    /// Channel each currently-held live note was routed out on, indexed by
    /// note number. A note-off must be sent on the same channel its note-on
    /// used, otherwise switching the armed track mid-hold rewrites the
    /// note-off to the new track's channel and strands the note on the old
    /// one. Notes played by clips are unaffected — they never pass through
    /// here.
    held_note_channels: [Option<u8>; 128],
    /// Same idea for the plugin tap: which instrument track each held note's
    /// note-on was tagged for. See [`route_held`].
    held_live_targets: [Option<usize>; 128],
}

/// A port connection's [`LiveInputRouter`]. Dropped with the connection (the
/// device was unplugged, or another port picked), it releases the notes still
/// held: their note-offs will never come, so they would ring on, and count as
/// held at the next stopped `/`, stretching over all played since.
struct PortRouter {
    /// Where the port's messages go.
    router: LiveInputRouter,
    /// The clock that stamps them.
    clock: InputClock,
}

impl Drop for PortRouter {
    fn drop(&mut self) {
        let tick = input_tick_at_arrival(&self.clock, monotonic_nanos());
        self.router.release_held(tick);
    }
}

impl LiveInputRouter {
    /// Routes a note-off at `tick` for every note still held.
    fn release_held(&mut self, tick: i32) {
        for note in 0..128u8 {
            if let Some(channel) = self.held_note_channels[usize::from(note)] {
                self.route(&[0x80 | channel, note, 0], tick);
            }
        }
    }

    /// Routes one live-input `message` that landed at `clock_tick` `tick`.
    pub(crate) fn route(&mut self, message: &[u8], tick: i32) {
        let arm_channel = self.arm_channel.load(Ordering::Relaxed);
        let mut msg = message.to_vec();

        let channel = route_channel(&msg, arm_channel, &mut self.held_note_channels);
        rewrite_channel(&mut msg, channel);

        // Performance-lane triggers drive the transport silently — the
        // keyboard isn't playing an instrument right now, so suppress every
        // audible route (MIDI-OUT thru *and* the hosted instrument tap) while
        // armed. `route_held` / `route_channel` are still fed the message so
        // a note held across arming is tracked and its later note-off is
        // routed correctly.
        let armed = self.performance_lane_armed.load(Ordering::Relaxed);

        // Tap channel-voice messages for the hosted instrument, tagged with
        // whichever track's plugin the live keyboard is currently routed to
        // (a held note's off goes back to the track its on used — see
        // `route_held`). Independent of MIDI-OUT thru, but gated by the
        // performance lane like it.
        //
        // While an audio export runs the keyboard has no plugin to play
        // either: the export is the arrangement alone
        // (`130-plugin-host.md` § Audio export). `route_held` still sends a note held
        // into the run its note-off, so it doesn't stick.
        let live_target = self.live_instrument_target.load(Ordering::Relaxed);
        let live_target =
            (live_target >= 0 && !self.audio_export.is_running()).then_some(live_target as usize);
        if matches!(msg.first().copied().map(|s| s & 0xF0), Some(0x80..=0xE0))
            && let Some(target) = route_held(&msg, live_target, &mut self.held_live_targets)
            && !armed
            && let Ok(mut producer) = self.instrument_midi_tx.lock()
        {
            producer.push((target, midi3(&msg))).ok();
        }

        if !armed {
            self.midi_out_tx.send(MidiOutMessage::now(msg.clone())).ok();
        }

        if let Some((note, on)) = parse_note(&msg) {
            self.live_notes.set(note, on);
            self.note_logger_command_tx
                .send(NoteLoggerCommand::LogInputEvent(midi3(&msg)))
                .ok();
        }

        // Note edges, the two wheels and the sustain pedal go on to the
        // sequencer (capture, `is_recorded`). While the lane is armed, so do
        // its octave buttons, on the same channel so a button and a note
        // straight after arrive in order; the lane's handler takes them, so
        // they never reach the capture buffer (`570` § 3). Unarmed they pass
        // as any CC, to thru and the plugin tap above.
        if is_recorded(&msg) || (armed && is_lane_octave_button(&msg)) {
            self.midi_in_tx.send((msg, tick)).ok();
        }
    }
}

/// Routes a live-input message by the note it belongs to. A note-on (and any
/// non-note message) goes to `current` — the armed track's channel, or the
/// instrument track the live keyboard is tapped for. A note-off is routed back
/// to whatever its matching note-on went to, so switching the armed track while
/// the note is held cannot strand it; an unmatched note-off gets `None`. `held`
/// tracks the destination per held note number and is updated in place.
fn route_held<T: Copy>(msg: &[u8], current: Option<T>, held: &mut [Option<T>; 128]) -> Option<T> {
    match parse_note(msg) {
        Some((note, false)) => held[note].take(),
        Some((note, true)) => {
            held[note] = current;
            current
        }
        None => current,
    }
}

/// The outbound MIDI channel for a live-input message: [`route_held`] on the
/// armed channel, with an unmatched note-off falling back to `arm_channel`.
fn route_channel(msg: &[u8], arm_channel: u8, held: &mut [Option<u8>; 128]) -> u8 {
    route_held(msg, Some(arm_channel), held).unwrap_or(arm_channel)
}

#[cfg(test)]
mod tests {
    use std::iter;

    use crossbeam_channel::{Receiver, unbounded};
    use rtrb::{Consumer, RingBuffer};

    use super::*;

    const NOTE: u8 = 60;

    fn note_on(ch: u8) -> [u8; 3] {
        [0x90 | ch, NOTE, 100]
    }

    fn note_off(ch: u8) -> [u8; 3] {
        [0x80 | ch, NOTE, 0]
    }

    #[test]
    fn note_off_follows_note_on_channel_across_track_switch() {
        let mut held = [None; 128];

        // Note-on while track 1 (channel 0) is armed.
        assert_eq!(route_channel(&note_on(0), 0, &mut held), 0);

        // User switches to track 2 (channel 5) while still holding the note.
        // The note-off must still go out on channel 0.
        assert_eq!(route_channel(&note_off(5), 5, &mut held), 0);

        // Nothing left held.
        assert!(held.iter().all(Option::is_none));
    }

    #[test]
    fn velocity_zero_note_on_is_treated_as_note_off() {
        let mut held = [None; 128];
        route_channel(&note_on(2), 2, &mut held);
        let running_status_off = [0x90 | 7, NOTE, 0];
        assert_eq!(route_channel(&running_status_off, 7, &mut held), 2);
    }

    #[test]
    fn unmatched_note_off_falls_back_to_arm_channel() {
        let mut held = [None; 128];
        assert_eq!(route_channel(&note_off(4), 4, &mut held), 4);
    }

    #[test]
    fn non_note_messages_use_arm_channel() {
        let mut held = [None; 128];
        let cc = [0xB0 | 3, 74, 64];
        assert_eq!(route_channel(&cc, 9, &mut held), 9);
    }

    #[test]
    fn live_target_note_off_follows_note_on_track_across_track_switch() {
        let mut held = [None; 128];

        // Note-on while track 2 (index 1) is armed and hosts a plugin.
        assert_eq!(route_held(&note_on(0), Some(1), &mut held), Some(1));

        // User switches to track 4 (index 3) while still holding the note.
        // The note-off must still go to track 1's plugin, not track 3's.
        assert_eq!(route_held(&note_off(0), Some(3), &mut held), Some(1));

        // Nothing left held.
        assert!(held.iter().all(Option::is_none));
    }

    #[test]
    fn live_target_velocity_zero_note_on_is_treated_as_note_off() {
        let mut held = [None; 128];
        route_held(&note_on(0), Some(2), &mut held);
        let running_status_off = [0x90, NOTE, 0];
        assert_eq!(route_held(&running_status_off, Some(7), &mut held), Some(2));
    }

    #[test]
    fn live_target_unmatched_note_off_is_dropped_not_sent_to_current_target() {
        let mut held = [None; 128];
        assert_eq!(route_held(&note_off(0), Some(4), &mut held), None);
    }

    #[test]
    fn live_target_note_on_while_unarmed_is_not_stranded_by_a_later_arm() {
        let mut held = [None; 128];
        // Held while no instrument track is armed — nothing to send.
        assert_eq!(route_held(&note_on(0), None, &mut held), None);
        // Instrument armed before the key is released — the note-off must
        // still not be sent anywhere, since no plugin ever got the note-on.
        assert_eq!(route_held(&note_off(0), Some(1), &mut held), None);
    }

    #[test]
    fn live_target_non_note_messages_use_current_target() {
        let mut held = [None; 128];
        let cc = [0xB0, 74, 64];
        assert_eq!(route_held(&cc, Some(5), &mut held), Some(5));
        assert_eq!(route_held(&cc, None, &mut held), None);
    }

    /// A router on fresh channels and atomics, the live keyboard routed to
    /// plugin track 2: the router, the sequencer's end and the plugin ring's.
    fn test_router(
        audio_export: Arc<AudioExportAtomics>,
    ) -> (
        LiveInputRouter,
        Receiver<RecordedMidi>,
        Consumer<(usize, Midi3)>,
    ) {
        let (instrument_tx, instrument_rx) = RingBuffer::new(8);
        let (midi_in_tx, midi_in_rx) = unbounded();
        let router = LiveInputRouter {
            midi_in_tx,
            midi_out_tx: unbounded().0,
            note_logger_command_tx: unbounded().0,
            instrument_midi_tx: Arc::new(Mutex::new(instrument_tx)),
            arm_channel: Arc::new(AtomicU8::new(0)),
            performance_lane_armed: Arc::new(AtomicBool::new(false)),
            live_instrument_target: Arc::new(AtomicI32::new(2)),
            audio_export,
            live_notes: Arc::new(LiveNotes::new(Default::default())),
            held_note_channels: [None; 128],
            held_live_targets: [None; 128],
        };
        (router, midi_in_rx, instrument_rx)
    }

    #[test]
    fn an_audio_export_keeps_the_keyboard_off_the_plugins_but_lets_a_held_note_go() {
        let audio_export = Arc::new(AudioExportAtomics::default());
        let (mut router, _, mut instrument_rx) = test_router(audio_export.clone());
        router.route(&note_on(0), 0);
        audio_export.running.store(true, Ordering::Relaxed);
        router.route(&[0x90, NOTE + 1, 100], 0);
        router.route(&[0xE0, 0, 0x50], 0);
        router.route(&note_off(0), 0);

        let sent: Vec<(usize, Midi3)> = iter::from_fn(|| instrument_rx.pop().ok()).collect();
        assert_eq!(sent, [(2, note_on(0)), (2, note_off(0))]);
    }

    /// A port that closes with a key down releases it everywhere its press
    /// went, and nothing that was let go already.
    #[test]
    fn a_closed_port_releases_its_held_notes() {
        let (mut router, midi_in_rx, mut instrument_rx) = test_router(Default::default());
        router.route(&[0x90, NOTE + 1, 100], 0);
        router.route(&[0x80, NOTE + 1, 0], 5);
        router.route(&note_on(0), 10);
        router.release_held(20);
        router.release_held(30);

        assert_eq!(
            midi_in_rx.try_iter().skip(2).collect::<Vec<_>>(),
            [(note_on(0).to_vec(), 10), (note_off(0).to_vec(), 20)]
        );
        let played: Vec<_> = iter::from_fn(|| instrument_rx.pop().ok()).collect();
        assert_eq!(played[3..], [(2, note_off(0))]);
    }

    /// The keyboard's previous/next buttons (CC28/CC29) go to the
    /// sequencer only while the lane is armed, silent there; unarmed they
    /// pass to the plugin as any CC, unrecorded
    /// (`archive/570-lane-octave-buttons.md` § 3).
    #[test]
    fn the_octave_buttons_go_to_the_sequencer_only_while_armed() {
        let (mut router, midi_in_rx, mut instrument_rx) = test_router(Arc::default());
        router.route(&[0xB0, 29, 127], 0);
        assert_eq!(
            midi_in_rx.try_iter().count(),
            0,
            "unarmed: not to the sequencer"
        );
        assert_eq!(
            iter::from_fn(|| instrument_rx.pop().ok()).count(),
            1,
            "unarmed: to the plugin"
        );
        router.performance_lane_armed.store(true, Ordering::Relaxed);
        router.route(&[0xB3, 29, 127], 0);
        router.route(&[0xB3, 29, 0], 0);
        router.route(&[0xB0, 28, 127], 0);
        router.route(&[0xB0, 14, 90], 0);
        let sent: Vec<Vec<u8>> = midi_in_rx.try_iter().map(|(msg, _)| msg).collect();
        assert_eq!(
            sent.len(),
            3,
            "both buttons, press and release, no other CC"
        );
        assert!(sent.iter().all(|msg| matches!(msg[1], 28 | 29)));
        assert_eq!(
            iter::from_fn(|| instrument_rx.pop().ok()).count(),
            0,
            "armed: silent"
        );
    }

    /// A hardware controller's CC plays live into the plugin and is never
    /// recorded.
    #[test]
    fn a_cc_plays_live_and_is_not_recorded() {
        let (mut router, midi_in_rx, mut instrument_rx) = test_router(Arc::default());
        router.route(&[0xB0, 14, 90], 7);
        assert_eq!(midi_in_rx.try_iter().count(), 0);
        assert_eq!(iter::from_fn(|| instrument_rx.pop().ok()).count(), 1);
    }
}
