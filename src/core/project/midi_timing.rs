//! Measures how evenly Stev's MIDI Out arrived in another program: an ignored
//! test that reads a `.mid` recorded there (a DAW on a second computer, fed
//! through a MIDI interface, `fixtures/timing/README.md`) and reports how far
//! each note of a steady pulse landed from a steady grid. That covers the
//! whole app as users run it, with the cable, USB and the recording
//! computer's input, which the timing probe can't (`260-porting.md`).
//!
//! Run with `STEV_MIDI_FILE=<path> cargo test --release midi_timing -- --ignored --nocapture`.
//! `STEV_MIDI_NOTE` picks the note measured: by default 42, the closed hat of
//! `1 Steady 16ths`, a note every 16th. A DAW exports every track of its
//! project; the one holding the note is measured, and when several do,
//! `STEV_MIDI_TRACK` (from 1) picks one.
//!
//! The recording program runs on its own clock and tempo, so nothing is read
//! against its bar grid. The grid is fitted to the notes themselves: a
//! straight line through each note's time against its step number, which
//! also takes in the two machines' clocks running at slightly different
//! rates. A missed note skips a step rather than shifting the rest. One
//! continuous take is needed: a stop and a start moves the pulse's phase.

use std::env;
use std::fs;

use crate::core::timing_probe::{ONE_MS_NANOS, header, row, summarize};

use super::smf::{SmfError, read_track, tracks};

/// The file variable.
const FILE_VAR: &str = "STEV_MIDI_FILE";
/// The note variable.
const NOTE_VAR: &str = "STEV_MIDI_NOTE";
/// The track variable: which of the file's tracks to read, from 1.
const TRACK_VAR: &str = "STEV_MIDI_TRACK";
/// The closed hat, a 16th pulse in `fixtures/timing/1 Steady 16ths.stev`.
const DEFAULT_NOTE: u8 = 42;
/// A file's tempo before its first tempo change: 120 BPM, by the SMF spec.
const DEFAULT_TEMPO_US: u32 = 500_000;

/// The note-ons of one note, read with the file's tempo map.
struct NoteOns {
    /// When each sounded, in nanoseconds from the file's start, ascending,
    /// per track in file order. A DAW's export holds every track of the
    /// project, most of them without the note.
    tracks: Vec<Vec<f64>>,
    /// How long one file tick lasts at the first tempo, in nanoseconds: the
    /// finest step the recording program could write a time in.
    tick_ns: f64,
}

/// Every note-on of `note` in the SMF `bytes`, timed by its tempo map (read
/// from every track, wherever the DAW put it).
fn note_ons(bytes: &[u8], note: u8) -> Result<NoteOns, SmfError> {
    let (division, chunks) = tracks(bytes)?;
    let mut tempos = Vec::new();
    let mut ticks = Vec::new();
    for chunk in chunks {
        let mut track = Vec::new();
        read_track(
            chunk,
            |tick, message| {
                if message[0] & 0xF0 == 0x90 && message[1] == note {
                    track.push(tick);
                }
            },
            |tick, us| tempos.push((tick, us)),
        )?;
        ticks.push(track);
    }
    tempos.sort_by_key(|&(tick, _)| tick);
    let ns_per_tick = |us: u32| f64::from(us) * 1000.0 / f64::from(division);
    let to_ns = |tick: u32| {
        let (mut ns, mut from, mut us) = (0.0, 0, DEFAULT_TEMPO_US);
        for &(at, next) in tempos.iter().take_while(|&&(at, _)| at <= tick) {
            ns += f64::from(at - from) * ns_per_tick(us);
            (from, us) = (at, next);
        }
        ns + f64::from(tick - from) * ns_per_tick(us)
    };
    let tracks = ticks
        .into_iter()
        .map(|track| {
            let mut times: Vec<f64> = track.into_iter().map(to_ns).collect();
            times.sort_by(f64::total_cmp);
            times
        })
        .collect();
    let first_tempo = tempos
        .first()
        .filter(|&&(at, _)| at == 0)
        .map_or(DEFAULT_TEMPO_US, |&(_, us)| us);
    Ok(NoteOns {
        tracks,
        tick_ns: ns_per_tick(first_tempo),
    })
}

/// The index of the track to measure in `tracks` (each one's note-on
/// times): `wanted` (counted from 1) when given, else the only track holding
/// the note. Otherwise why not, naming each track that holds it.
fn pick_track(tracks: &[Vec<f64>], wanted: Option<usize>) -> Result<usize, String> {
    let holding: Vec<(usize, usize)> = tracks
        .iter()
        .enumerate()
        .filter(|(_, times)| !times.is_empty())
        .map(|(index, times)| (index, times.len()))
        .collect();
    match (wanted, holding.as_slice()) {
        (Some(number), _) if (1..=tracks.len()).contains(&number) => Ok(number - 1),
        (Some(number), _) => Err(format!(
            "track {number} asked for, the file has {}",
            tracks.len()
        )),
        (None, []) => Err("no track holds the note".to_string()),
        (None, [(index, _)]) => Ok(*index),
        (None, many) => {
            let list: Vec<String> = many
                .iter()
                .map(|(index, count)| format!("track {} ({count})", index + 1))
                .collect();
            Err(format!(
                "more than one track holds the note: {}; set {TRACK_VAR} to one",
                list.join(", ")
            ))
        }
    }
}

/// The steady grid fitted to `times` (ascending, at least three).
struct Grid {
    /// Its step, in nanoseconds.
    step: f64,
    /// Each time's distance from the grid, in nanoseconds: positive is late.
    errors: Vec<i64>,
}

/// Fits a steady grid to `times`: each one's step number counted at the
/// median gap (so a missed note skips a step), then a least-squares line
/// through `(step number, time)`. `None` with fewer than three times.
fn fit_grid(times: &[f64]) -> Option<Grid> {
    if times.len() < 3 {
        return None;
    }
    let mut gaps: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    let median_gap = gaps[gaps.len() / 2];
    let steps: Vec<f64> = times
        .iter()
        .map(|&t| ((t - times[0]) / median_gap).round())
        .collect();
    let n = times.len() as f64;
    let mean_step = steps.iter().sum::<f64>() / n;
    let mean_time = times.iter().sum::<f64>() / n;
    let (covariance, variance) = steps
        .iter()
        .zip(times)
        .fold((0.0, 0.0), |(c, v), (&s, &t)| {
            let ds = s - mean_step;
            (c + ds * (t - mean_time), v + ds * ds)
        });
    let step = covariance / variance;
    let origin = mean_time - step * mean_step;
    let errors = steps
        .iter()
        .zip(times)
        .map(|(&s, &t)| (t - (origin + step * s)).round() as i64)
        .collect();
    Some(Grid { step, errors })
}

/// Dev tool, not a test: see the module docs.
#[test]
#[ignore = "dev tool: run in release with --ignored --nocapture"]
fn midi_timing() {
    let path = env::var(FILE_VAR).unwrap_or_else(|_| panic!("set {FILE_VAR} to a .mid file"));
    let note = env::var(NOTE_VAR)
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(DEFAULT_NOTE);
    let wanted = env::var(TRACK_VAR).ok().and_then(|n| n.parse().ok());
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let ons = note_ons(&bytes, note).unwrap_or_else(|e| panic!("{path}: {e}"));
    let track =
        pick_track(&ons.tracks, wanted).unwrap_or_else(|e| panic!("{path}, note {note}: {e}"));
    let times = &ons.tracks[track];
    let Some(grid) = fit_grid(times) else {
        panic!(
            "{path}: track {} has {} note-ons of note {note}, need three or more",
            track + 1,
            times.len()
        );
    };
    let mut early_or_late: Vec<i64> = grid.errors.iter().map(|e| e.abs()).collect();
    let mut gap_errors: Vec<i64> = grid
        .errors
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .collect();

    // `println!`, not the log: the report on stdout is the whole point.
    println!();
    println!(
        "midi timing: {path}, track {} of {}, note {note}, step {:.3} ms, file resolution {:.1} µs",
        track + 1,
        ons.tracks.len(),
        grid.step / 1e6,
        ons.tick_ns / 1e3,
    );
    println!("{}", header());
    println!(
        "{}",
        row(
            "off the grid",
            summarize(&mut early_or_late, ONE_MS_NANOS),
            None
        )
    );
    println!(
        "{}",
        row("gap error", summarize(&mut gap_errors, ONE_MS_NANOS), None)
    );
    println!("(how far each note landed from the fitted grid, either way; and how far");
    println!(" each gap between notes was from the step: the jitter a listener hears)");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16th at 120 BPM, in nanoseconds.
    const SIXTEENTH_NS: f64 = 125_000_000.0;

    /// An SMF of `division` ticks per beat with one track of `body`.
    fn smf(division: u16, body: &[u8]) -> Vec<u8> {
        let mut file = b"MThd".to_vec();
        file.extend_from_slice(&6_u32.to_be_bytes());
        file.extend_from_slice(&[0, 0, 0, 1]);
        file.extend_from_slice(&division.to_be_bytes());
        file.extend_from_slice(b"MTrk");
        file.extend_from_slice(&(body.len() as u32).to_be_bytes());
        file.extend_from_slice(body);
        file
    }

    #[test]
    fn note_ons_follow_the_tempo_map_and_skip_other_notes() {
        // 96 per beat. A hat at 0, a kick at 48, a hat at 96; then the tempo
        // doubles to 250 000 µs and a hat 96 ticks later lands 250 ms on.
        let body = [
            0x00, 0x99, 42, 100, 0x30, 0x99, 36, 100, 0x30, 0x99, 42, 100, 0x00, 0xFF, 0x51, 0x03,
            0x03, 0xD0, 0x90, 0x60, 0x99, 42, 100, 0x00, 0xFF, 0x2F, 0x00,
        ];
        let ons = note_ons(&smf(96, &body), 42).unwrap();
        assert_eq!(ons.tracks, vec![vec![0.0, 500e6, 750e6]]);
        assert!((ons.tick_ns - 500e6 / 96.0).abs() < 1e-6);
    }

    #[test]
    fn the_only_track_holding_the_note_is_picked() {
        let tracks = [vec![], vec![0.0, 1.0, 2.0], vec![]];
        assert_eq!(pick_track(&tracks, None), Ok(1));
    }

    #[test]
    fn several_tracks_holding_the_note_are_named_not_guessed() {
        let tracks = [vec![0.0; 400], vec![], vec![0.0; 12]];
        let error = pick_track(&tracks, None).unwrap_err();
        assert!(error.contains("track 1 (400), track 3 (12)"), "{error}");
        assert_eq!(pick_track(&tracks, Some(3)), Ok(2));
    }

    #[test]
    fn a_missing_track_or_note_is_refused() {
        let tracks = [vec![], vec![]];
        assert!(pick_track(&tracks, None).is_err());
        assert!(pick_track(&tracks, Some(3)).is_err());
        assert!(pick_track(&tracks, Some(0)).is_err());
    }

    #[test]
    fn a_steady_pulse_is_on_the_grid() {
        let times: Vec<f64> = (0..100)
            .map(|i| 3e6 + f64::from(i) * SIXTEENTH_NS)
            .collect();
        let grid = fit_grid(&times).unwrap();
        assert!((grid.step - SIXTEENTH_NS).abs() < 1e-3);
        assert!(grid.errors.iter().all(|&e| e == 0));
    }

    #[test]
    fn a_late_note_stands_out_and_a_missed_one_shifts_nothing() {
        let mut times: Vec<f64> = (0..100).map(|i| f64::from(i) * SIXTEENTH_NS).collect();
        times[40] += 2e6;
        times.remove(70);
        let grid = fit_grid(&times).unwrap();
        let worst = grid
            .errors
            .iter()
            .enumerate()
            .max_by_key(|(_, e)| e.abs())
            .unwrap();
        assert_eq!(worst.0, 40);
        assert!((1_900_000..=2_000_000).contains(worst.1));
        assert!(grid.errors.iter().skip(60).all(|e| e.abs() < 100_000));
    }

    #[test]
    fn a_slightly_fast_clock_is_taken_into_the_step() {
        // The recording machine's clock runs 50 ppm fast.
        let step = SIXTEENTH_NS * 1.000_05;
        let times: Vec<f64> = (0..1000).map(|i| f64::from(i) * step).collect();
        let grid = fit_grid(&times).unwrap();
        assert!((grid.step - step).abs() < 1e-3);
        assert!(grid.errors.iter().all(|e| e.abs() <= 1));
    }

    #[test]
    fn fewer_than_three_notes_fit_nothing() {
        assert!(fit_grid(&[0.0, SIXTEENTH_NS]).is_none());
    }
}
