//! The timing projects: small MIDI Out-only projects in
//! `fixtures/timing/`, made to listen to Stev's MIDI Out timing by ear on a
//! machine being measured (`260-porting.md` § What's left to measure). Plugin
//! tracks would be silent off macOS, so every track is MIDI Out, and nothing
//! in them is anyone's music or preset.
//!
//! Rewrite them with `cargo test write_timing_projects -- --ignored`, then
//! commit the files; a test checks that each committed one still opens.

use std::fs;
use std::path::{Path, PathBuf};

use crate::core::sequencer::Sequencer;
use crate::core::sequencer::test_support::{clip_at, test_sequencer};
use crate::core::time::PPQN;
use crate::models::event::Event;
use crate::models::track::{Track, TrackOutput};

use super::dto::ProjectData;
use super::format::parse_project;
use super::storage::write_project_in;

/// 120 BPM, in µs per quarter note.
const TEMPO_US: i32 = 500_000;
/// One 4/4 bar.
const BAR: i32 = 4 * PPQN;
/// Every project's length and loop region: four bars.
const LENGTH: i32 = 4 * BAR;
/// A 16th note.
const SIXTEENTH: i32 = PPQN / 4;
/// A 32nd note.
const THIRTY_SECOND: i32 = PPQN / 8;
/// General MIDI's drum channel (10, counted from 0).
const DRUMS: u8 = 9;
/// General MIDI drum notes.
const KICK: u8 = 36;
const SNARE: u8 = 38;
const CLOSED_HAT: u8 = 42;

/// The folder the projects are written to and read from.
fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/timing")
}

/// A note-on at `tick` and its note-off `length` later.
fn note(tick: i32, length: i32, pitch: u8, velocity: u8) -> [Event; 2] {
    [
        Event::new(tick, 0, vec![0x90, pitch, velocity]),
        Event::new(tick + length, 0, vec![0x80, pitch, 0]),
    ]
}

/// Makes track `index` one named `name` on MIDI `channel`, with one clip
/// over the whole [`LENGTH`] holding `notes`.
fn fill_track(
    sequencer: &mut Sequencer,
    index: usize,
    name: &str,
    channel: u8,
    notes: Vec<[Event; 2]>,
) {
    let track = &mut sequencer.tracks_mut()[index];
    track.set_name(Some(name.to_string()));
    track.set_output(TrackOutput::MidiOut { channel });
    let mut clip = clip_at(0, LENGTH);
    let mut events: Vec<Event> = notes.into_iter().flatten().collect();
    events.sort_by_key(Event::tick);
    clip.restore_events(events);
    clip.calculate_note_lengths();
    track.add_clip(&clip);
}

/// An empty project of `tracks` tracks at 120 BPM in 4/4, looping its four
/// bars.
fn empty_project(tracks: usize) -> Sequencer {
    let mut sequencer = test_sequencer();
    sequencer.set_track_count(tracks);
    sequencer.set_tempo(TEMPO_US);
    sequencer.set_global_region(0, LENGTH);
    sequencer
}

/// Every step of `step` ticks across the project, as `(index, tick)`.
fn steps(step: i32) -> impl Iterator<Item = (i32, i32)> {
    (0..LENGTH / step).map(move |index| (index, index * step))
}

/// Steady 16ths on a closed hat, a kick on every beat and a snare on 2 and
/// 4, on the drum channel: a flam against the click (`K`), or an uneven hat,
/// is easy to hear.
fn steady_sixteenths() -> Sequencer {
    let mut sequencer = empty_project(3);
    let hats = steps(SIXTEENTH)
        .map(|(i, tick)| {
            note(
                tick,
                SIXTEENTH / 2,
                CLOSED_HAT,
                if i % 4 == 0 { 110 } else { 70 },
            )
        })
        .collect();
    let kicks = steps(PPQN)
        .map(|(_, tick)| note(tick, SIXTEENTH, KICK, 110))
        .collect();
    let snares = steps(PPQN)
        .filter(|(beat, _)| beat % 2 == 1)
        .map(|(_, tick)| note(tick, SIXTEENTH, SNARE, 100))
        .collect();
    fill_track(&mut sequencer, 0, "Hats", DRUMS, hats);
    fill_track(&mut sequencer, 1, "Kick", DRUMS, kicks);
    fill_track(&mut sequencer, 2, "Snare", DRUMS, snares);
    sequencer
}

/// Four-note chords every half bar under a 32nd-note arpeggio, so a late
/// burst (the chord) shows as a stumble in the run (the arpeggio).
fn chords_and_arpeggio() -> Sequencer {
    let mut sequencer = empty_project(2);
    // C major, A minor, F major, G major: one per bar, struck twice.
    let progression: [[u8; 4]; 4] = [
        [48, 55, 60, 64],
        [45, 52, 57, 60],
        [41, 53, 57, 60],
        [43, 50, 55, 59],
    ];
    let half_bar = BAR / 2;
    let chords = steps(half_bar)
        .flat_map(|(i, tick)| {
            let chord = progression[(i / 2) as usize % progression.len()];
            chord.map(|pitch| note(tick, half_bar - SIXTEENTH, pitch, 85))
        })
        .collect();
    let arpeggio = steps(THIRTY_SECOND)
        .map(|(i, tick)| {
            let chord = progression[(tick / BAR) as usize % progression.len()];
            let pitch = chord[i as usize % 4] + 12;
            note(
                tick,
                THIRTY_SECOND / 2,
                pitch,
                if i % 8 == 0 { 105 } else { 75 },
            )
        })
        .collect();
    fill_track(&mut sequencer, 0, "Chords", 0, chords);
    fill_track(&mut sequencer, 1, "Arpeggio", 1, arpeggio);
    sequencer
}

/// Eight tracks on channels 1–8, each a 16th line of its own, every one
/// sounding on the same ticks: the densest bursts through `"midiout"`.
fn eight_tracks() -> Sequencer {
    let mut sequencer = empty_project(8);
    // A C minor pentatonic run, each track a different octave and phase.
    let scale = [0u8, 3, 5, 7, 10];
    for track in 0..8u8 {
        let base = 36 + 12 * (track % 4);
        let notes = steps(SIXTEENTH)
            .map(|(i, tick)| {
                let degree = (i as usize + usize::from(track) * 2) % scale.len();
                note(tick, SIXTEENTH / 2, base + scale[degree], 60 + 6 * track)
            })
            .collect();
        let name = format!("Line {}", track + 1);
        fill_track(&mut sequencer, usize::from(track), &name, track, notes);
    }
    sequencer
}

/// The projects, by file name.
fn projects() -> [(&'static str, Sequencer); 3] {
    [
        ("1 Steady 16ths", steady_sixteenths()),
        ("2 Chords and arpeggio", chords_and_arpeggio()),
        ("3 Eight tracks", eight_tracks()),
    ]
}

/// Writes the projects into `fixtures/timing/`. See the module docs.
#[test]
#[ignore = "rewrites the committed timing projects: run it by hand"]
fn write_timing_projects() {
    for (name, sequencer) in projects() {
        write_project_in(&folder(), &ProjectData::from_sequencer(&sequencer), name).unwrap();
    }
}

/// Every committed timing project opens, as it was written: the same
/// tracks, each on MIDI Out, with the same notes.
#[test]
fn every_timing_project_opens() {
    for (name, expected) in projects() {
        let path = folder().join(format!("{name}.stev"));
        let json = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let data = parse_project(&json).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut loaded = test_sequencer();
        data.apply_to_sequencer(&mut loaded);
        assert_eq!(loaded.tracks().len(), expected.tracks().len(), "{name}");
        for (track, want) in loaded.tracks().iter().zip(expected.tracks()) {
            assert!(
                matches!(track.output(), TrackOutput::MidiOut { .. }),
                "{name}: every track is MIDI Out"
            );
            let notes = |t: &Track| t.clips()[0].events().len();
            assert_eq!(notes(track), notes(want), "{name}");
        }
    }
}
