//! Phrase-start detection — where the last phrase of the musician's take
//! starts.
//!
//! The stopped `/` opens the clip or insert it frames there
//! ([`detected_phrase_start`](Sequencer::detected_phrase_start)). A phrase
//! starts after a pause that stands out from the take's own small gaps, with
//! enough played after it to be a phrase; the latest such pause in the last
//! [`PHRASE_DETECTION_WINDOW_BARS`] wins. Only pauses count: while stopped
//! the player follows no bar lines, so where a note falls against Stev's says
//! nothing about the phrase. See `040-phrase-detection.md`.
//!
//! The thresholds are small named `fn`s rather than consts so they can be
//! expressed in musical units (`beats_to_ticks`, …).

use crate::{
    core::{
        config::PHRASE_DETECTION_WINDOW_BARS,
        sequencer::Sequencer,
        time::{self, Meter},
    },
    models::{
        clip::Clip,
        event::{Event, EventType},
    },
};

impl Sequencer {
    /// Where the last phrase of `capture` (sorted, lengths calculated,
    /// trimmed to the buffer) starts: after the latest pause that opens a
    /// phrase, or with no such pause at the first note of the analysis
    /// window. 0 for a capture without a note. `tempo_us` is the tempo the
    /// take was stamped at. The one place the stopped `/` picks the start,
    /// and what the capture fixtures record.
    pub(in crate::core::sequencer) fn detected_phrase_start(
        capture: &Clip,
        meter: Meter,
        tempo_us: i32,
    ) -> i32 {
        let notes = Self::note_on_events_in_window(capture, meter);
        Self::start_after_latest_pause(&notes, tempo_us)
            .or_else(|| Self::window_opening_tick(capture, &notes, meter))
            .unwrap_or(0)
    }

    /// The onset after the latest pause in `notes` that opens a phrase. A
    /// pause that stands out needs [`phrase_min_millis`](Self::phrase_min_millis)
    /// played after it, up to the last onset; a clear silence only a beat, so
    /// a short lick after one stands alone. A last note played to mark the
    /// end has nothing after it, and never opens a phrase.
    fn start_after_latest_pause(notes: &[Event], tempo_us: i32) -> Option<i32> {
        let last_on = notes.last()?.tick();
        let prominent_silence = Self::prominent_silence_ticks(Self::median_silence_ticks(notes)?);

        notes
            .windows(2)
            .rev()
            .find(|pair| {
                let silence = Self::silence_ticks_between(&pair[0], &pair[1]);
                let played_after = last_on - pair[1].tick();
                (silence >= prominent_silence
                    && time::ticks_to_millis_f64(tempo_us, played_after)
                        >= Self::phrase_min_millis())
                    || (silence >= Self::clear_silence_ticks()
                        && played_after >= time::beats_to_ticks(1.0))
            })
            .map(|pair| pair[1].tick())
    }

    /// Where a take with no pause to start after opens: at the first of
    /// `notes`, the window's, or earlier when the window cuts into what that
    /// note belongs to. `None` without notes.
    fn window_opening_tick(clip: &Clip, notes: &[Event], meter: Meter) -> Option<i32> {
        let first = notes.first()?;
        let window_start = Self::phrase_window_start_tick(clip, meter);
        Some(if first.tick() < window_start {
            Self::held_phrase_start(clip, notes)
        } else {
            Self::backtrack_phrase_start(clip, first.tick(), window_start)
        })
    }

    /// The clip's `NoteOn` events, sorted by tick and deduplicated to one per
    /// tick (a chord counts once). One followed by another while an earlier
    /// note still sounds has its length reach that note's end: a short note
    /// over a held chord is followed by no silence. Otherwise it keeps its
    /// own, since the small gaps between chords are the baseline a longer
    /// silence is measured against.
    fn all_note_on_events(clip: &Clip) -> Vec<Event> {
        let mut notes: Vec<Event> = clip
            .events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .cloned()
            .collect();
        notes.sort_unstable_by_key(|event| event.tick());

        let mut events: Vec<Event> = Vec::with_capacity(notes.len());
        let mut sounding_until = i32::MIN;
        for note in notes {
            let end_tick = note.end_tick();
            if events.last().is_none_or(|last| last.tick() != note.tick()) {
                if let Some(last) = events.last_mut()
                    && sounding_until >= note.tick()
                {
                    last.set_length(sounding_until - last.tick());
                }
                events.push(note);
            }
            sounding_until = sounding_until.max(end_tick);
        }
        events
    }

    /// End of the phrase-analysis window: the latest `NoteOn` end tick in the clip.
    fn phrase_window_end_tick(clip: &Clip) -> i32 {
        clip.events()
            .iter()
            .filter(|event| event.event_type() == Some(EventType::NoteOn))
            .map(Event::end_tick)
            .max()
            .unwrap_or(0)
    }

    /// Start of the phrase-analysis window: `PHRASE_DETECTION_WINDOW_BARS` before the window end, floored at 0.
    fn phrase_window_start_tick(clip: &Clip, meter: Meter) -> i32 {
        let window_ticks = meter.bars_to_ticks(PHRASE_DETECTION_WINDOW_BARS);
        (Self::phrase_window_end_tick(clip) - window_ticks).max(0)
    }

    /// The `NoteOn` events inside the phrase-analysis window, anchored to the
    /// capture-buffer end so a held final note can't drag older material in.
    /// The window reaches back to the start of a note held well into it (a
    /// beat or more): a long chord is what is being played there, though it
    /// was pressed before. A shorter tail is the end of what came before.
    fn note_on_events_in_window(clip: &Clip, meter: Meter) -> Vec<Event> {
        // Anchor the analysis window to the actual capture-buffer end so a held
        // final note does not drag older phrase material back in.
        let window_start = Self::phrase_window_start_tick(clip, meter);
        let held_until = window_start + time::beats_to_ticks(1.0);
        let first_tick = Self::earliest_start_sounding_at(clip, held_until, window_start);

        Self::all_note_on_events(clip)
            .into_iter()
            .filter(|event| event.tick() >= first_tick)
            .collect()
    }

    /// The start of the earliest note that lasts to `tick` or later, or `from`
    /// when none starts before it. Over every note, not one per tick: any
    /// note of a chord can be the long one.
    fn earliest_start_sounding_at(clip: &Clip, tick: i32, from: i32) -> i32 {
        clip.events()
            .iter()
            .filter(|event| event.event_type() == Some(EventType::NoteOn))
            .filter(|note| note.end_tick() >= tick)
            .map(Event::tick)
            .fold(from, i32::min)
    }

    /// Gap between two consecutive notes, measured end-of-`previous` to onset-of-`next` (never negative).
    fn silence_ticks_between(previous: &Event, next: &Event) -> i32 {
        (next.tick() - previous.end_tick()).max(0)
    }

    /// Walks earlier `NoteOn`s back to a clear silence, so a window edge
    /// landing right on a note reports the start of what that note belongs
    /// to. With silence between the edge and the first note, that note opens
    /// the take, and nothing older is pulled back in.
    fn backtrack_phrase_start(clip: &Clip, first_tick_in_window: i32, window_start: i32) -> i32 {
        if first_tick_in_window > window_start {
            return first_tick_in_window;
        }

        let all_note_on_events = Self::all_note_on_events(clip);

        let Some(first_idx) = all_note_on_events
            .iter()
            .position(|event| event.tick() == first_tick_in_window)
        else {
            return first_tick_in_window;
        };

        let mut start = first_tick_in_window;
        for idx in (1..=first_idx).rev() {
            let current = &all_note_on_events[idx];
            let previous = &all_note_on_events[idx - 1];
            if Self::silence_ticks_between(previous, current) >= Self::clear_silence_ticks() {
                break;
            }
            start = previous.tick();
        }

        start
    }

    /// Where the take opens when a note held into the window opened
    /// it (`notes` are the window's, that note first). At the held
    /// note, with what was played over it: it says nothing about older
    /// chords, and walking on from it as
    /// [`backtrack_phrase_start`](Self::backtrack_phrase_start) does would open
    /// a take of slow chords bars too early. Only when nothing was played
    /// after it, one note as long as the window, does the chord before it
    /// belong to it too, with all that sounded into that chord's last note,
    /// unless a clear silence parts them.
    fn held_phrase_start(clip: &Clip, notes: &[Event]) -> i32 {
        let held = &notes[0];
        if notes.len() > 1 {
            return held.tick();
        }
        let earlier = Self::all_note_on_events(clip);
        let Some(previous) = earlier.iter().rev().find(|note| note.tick() < held.tick()) else {
            return held.tick();
        };
        if Self::silence_ticks_between(previous, held) >= Self::clear_silence_ticks() {
            return held.tick();
        }
        Self::earliest_start_sounding_at(clip, previous.tick(), previous.tick())
    }

    /// Silence long enough to part two phrases however the take is played.
    fn clear_silence_ticks() -> i32 {
        time::beats_to_ticks(1.5)
    }

    /// How much must be played after a pause that only stands out, for it to
    /// open a phrase rather than sit inside one. In milliseconds, not beats:
    /// while stopped the tempo is what the last clip left behind, and says
    /// nothing about how fast this take was played.
    fn phrase_min_millis() -> f64 {
        2000.0
    }

    /// Median gap between consecutive notes in `events`, or `None` if there are fewer than two.
    fn median_silence_ticks(events: &[Event]) -> Option<i32> {
        let mut silences: Vec<i32> = events
            .windows(2)
            .map(|window| Self::silence_ticks_between(&window[0], &window[1]))
            .filter(|&s| s > 0)
            .collect();
        if silences.is_empty() {
            return None;
        }

        silences.sort_unstable();
        Some(silences[silences.len() / 2])
    }

    /// Silence that stands out from the take's own gaps: 2.5 times their
    /// median, and never under a sixteenth, or a breath in a nearly legato
    /// line would count.
    fn prominent_silence_ticks(median_silence_ticks: i32) -> i32 {
        ((median_silence_ticks * 5 + 1) / 2).max(time::beats_to_ticks(0.25))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        config::TEMPO_US_DEFAULT,
        sequencer::test_support::{key, note_off, note_on},
    };

    fn clip_with_note_pairs(pairs: &[(i32, i32)]) -> Clip {
        let mut clip = Clip::new();
        for &(start, end) in pairs {
            clip.add_event(note_on(start));
            clip.add_event(note_off(end));
        }
        clip.sort_events_by_tick();
        clip.calculate_note_lengths();
        clip
    }

    const BAR: i32 = 3840;
    const BEAT: i32 = time::PPQN;

    /// `count` notes from `start`, `step` apart, each leaving a silence of
    /// `rest` before the next.
    fn line(start: i32, count: i32, step: i32, rest: i32) -> Vec<(i32, i32)> {
        (0..count)
            .map(|i| (start + i * step, start + (i + 1) * step - rest))
            .collect()
    }

    /// At 90 BPM, where the two seconds a phrase needs are three beats.
    fn start_of(pairs: &[&[(i32, i32)]]) -> i32 {
        start_at_tempo(pairs, TEMPO_US_DEFAULT)
    }

    fn start_at_tempo(pairs: &[&[(i32, i32)]], tempo_us: i32) -> i32 {
        let clip = clip_with_note_pairs(&pairs.concat());
        Sequencer::detected_phrase_start(&clip, Meter::FOUR_FOUR, tempo_us)
    }

    #[test]
    fn no_notes_start_at_zero() {
        assert_eq!(start_of(&[]), 0);
    }

    #[test]
    fn even_playing_starts_at_its_first_note() {
        assert_eq!(start_of(&[&line(100, 10, 240, 60)]), 100);
    }

    /// A pause under a beat, off every beat line, opens the phrase: it
    /// stands out from the take's own gaps, and bar lines don't count.
    #[test]
    fn a_short_pause_that_stands_out_opens_the_phrase() {
        let before = line(37, 16, 240, 60);
        let phrase = line(37 + 16 * 240 + 400, 14, 240, 60);
        assert_eq!(start_of(&[&before, &phrase]), phrase[0].0);
    }

    /// The take moved in time starts at the same note: where its notes fall
    /// against bar lines the player couldn't hear changes nothing.
    #[test]
    fn the_start_moves_with_the_take() {
        let before = line(0, 16, 240, 60);
        let phrase = line(16 * 240 + 400, 14, 240, 60);
        for shift in (0..BAR).step_by(120) {
            let moved: Vec<(i32, i32)> = before
                .iter()
                .chain(&phrase)
                .map(|&(start, end)| (start + shift, end + shift))
                .collect();
            assert_eq!(start_of(&[&moved]), phrase[0].0 + shift, "shift {shift}");
        }
    }

    /// Of two pauses that each open a phrase, the later one wins.
    #[test]
    fn the_latest_phrase_wins() {
        let first = line(0, 14, 240, 60);
        let second = line(14 * 240 + 500, 14, 240, 60);
        let third = line(second[13].1 + 500, 14, 240, 60);
        assert_eq!(start_of(&[&first, &second, &third]), third[0].0);
    }

    /// A pause that only stands out, with under two seconds after it, sits
    /// inside the phrase.
    #[test]
    fn a_pause_near_the_end_stays_inside_the_phrase() {
        let phrase = line(0, 14, 240, 60);
        let tail = line(14 * 240 + 400, 10, 240, 60);
        assert_eq!(tail[9].0 - tail[0].0, BEAT * 9 / 4);
        assert_eq!(start_of(&[&phrase, &tail]), 0);
    }

    /// What follows a pause is timed in seconds: the same playing starts at
    /// the same note whatever tempo the last clip left the project in.
    #[test]
    fn the_projects_tempo_does_not_move_the_start() {
        // 12 notes a quarter of a second apart, a pause, then 11 more.
        let played = |bpm: i32| {
            let tempo_us = time::bpm_to_tempo_us(bpm);
            let ticks = |millis: i32| millis * BEAT / (tempo_us / 1000);
            let notes = |start: i32, count: i32| -> Vec<(i32, i32)> {
                (0..count)
                    .map(|i| {
                        let on = start + i * 250;
                        (ticks(on), ticks(on + 190))
                    })
                    .collect()
            };
            let before = notes(0, 12);
            let phrase = notes(12 * 250 + 500, 11);
            let start = start_at_tempo(&[&before, &phrase], tempo_us);
            (start, phrase[0].0)
        };
        for bpm in [50, 60, 90, 120] {
            let (start, phrase) = played(bpm);
            assert_eq!(start, phrase, "{bpm} BPM");
        }
    }

    /// A short lick after a clear silence is a phrase of its own.
    #[test]
    fn a_short_lick_after_a_clear_silence_stands_alone() {
        let before = line(0, 14, 240, 60);
        let lick = line(14 * 240 + Sequencer::clear_silence_ticks(), 6, 240, 60);
        assert_eq!(start_of(&[&before, &lick]), lick[0].0);
    }

    /// A last note played to mark the end, or two quick ones, never open
    /// the take, however long the silence before them.
    #[test]
    fn a_trailing_marker_is_no_phrase() {
        let phrase = line(0, 14, 240, 60);
        for count in [1, 2] {
            let marker = line(14 * 240 + BAR, count, 240, 60);
            assert_eq!(start_of(&[&phrase, &marker]), 0, "{count} notes");
        }
    }

    /// In a nearly legato line the few gaps are tiny, and one a little less
    /// tiny is a breath, not a pause.
    #[test]
    fn a_breath_in_a_legato_line_is_no_pause() {
        let before = line(0, 12, 240, 20);
        let after = line(12 * 240 + 100, 16, 240, 20);
        assert_eq!(start_of(&[&before, &after]), 0);
    }

    /// Notes played into each other leave no silence, and don't drag the
    /// take's usual gap down to nothing.
    #[test]
    fn overlapping_notes_leave_the_usual_gap_alone() {
        let legato = line(0, 10, 240, -20);
        let spaced = line(10 * 240, 8, 480, 300);
        assert_eq!(start_of(&[&legato, &spaced]), 0);
    }

    /// A long note is not a pause: silence runs from its end.
    #[test]
    fn silence_runs_from_the_notes_end() {
        let held = [(0, 2 * BEAT)];
        let after = line(2 * BEAT + 60, 16, 240, 60);
        assert_eq!(start_of(&[&held, &after]), 0);
    }

    /// Only the last four bars are read, back from the end of the last note:
    /// a tail reaching just into them brings nothing older along.
    #[test]
    fn a_held_last_note_measures_the_window_from_its_end() {
        let marker = (BAR * 5, BAR * 5 + BEAT);
        let clip = clip_with_note_pairs(&[
            (3_900, 4_020),
            (4_140, 4_860),
            (4_920, 5_040),
            (5_160, 5_280),
            (5_400, 5_520),
            marker,
        ]);
        assert_eq!(
            Sequencer::phrase_window_start_tick(&clip, Meter::FOUR_FOUR),
            4_800
        );
        assert_eq!(
            Sequencer::detected_phrase_start(&clip, Meter::FOUR_FOUR, TEMPO_US_DEFAULT),
            4_920
        );
    }

    /// The window is four bars of the project's meter.
    #[test]
    fn the_window_follows_the_meter() {
        let clip = clip_with_note_pairs(&line(0, 80, 240, 60));
        let three_four = Meter::new(3, 4).unwrap();
        let end = 80 * 240 - 60;
        assert_eq!(
            Sequencer::phrase_window_start_tick(&clip, three_four),
            end - three_four.bar_ticks() * 4
        );
    }

    /// A slow take, a chord a bar with no rest: the one held across the
    /// window's edge opens the clip, not the first of them all.
    #[test]
    fn a_chord_held_over_the_window_edge_brings_no_older_ones() {
        let mut chords: Vec<(i32, i32)> = (0..7)
            .map(|i| (i * BAR + 100, (i + 1) * BAR + 50))
            .collect();
        assert_eq!(start_of(&[&chords]), BAR * 3 + 100);

        // Released later, the last chord moves the edge into the fourth.
        chords[6].1 += BEAT;
        assert_eq!(start_of(&[&chords]), BAR * 3 + 100);
    }

    /// Short notes far apart over a held one: the held note fills the gaps
    /// between them, so they are no silence.
    #[test]
    fn a_note_held_under_a_gap_is_not_silence() {
        let held = [(0, BAR * 3)];
        let over = [
            (BAR, BAR + 200),
            (BAR * 2, BAR * 2 + 200),
            (BAR * 2 + BEAT * 3, BAR * 2 + BEAT * 3 + 200),
        ];
        assert_eq!(start_of(&[&held, &over]), 0);
    }

    /// Of two notes pressed on the same tick, the one held on fills the gap,
    /// whichever comes first in the buffer.
    #[test]
    fn the_longest_of_a_chord_on_one_tick_fills_a_gap() {
        for (short, long) in [(60, 64), (64, 60)] {
            let mut clip = Clip::new();
            clip.restore_events(vec![
                key(0, 0x90, 60),
                key(0, 0x90, 64),
                key(200, 0x80, short),
                key(BAR * 2, 0x90, 72),
                key(BAR * 2 + 200, 0x80, 72),
                key(BAR * 2 + BEAT * 2, 0x90, 74),
                key(BAR * 2 + BEAT * 2 + 200, 0x80, 74),
                key(BAR * 3, 0x80, long),
            ]);
            clip.calculate_note_lengths();
            let start = Sequencer::detected_phrase_start(&clip, Meter::FOUR_FOUR, TEMPO_US_DEFAULT);
            assert_eq!(start, 0, "{long} held");
        }
    }

    /// And the one held into the detection window brings the chord into it.
    #[test]
    fn the_longest_of_a_chord_on_one_tick_reaches_the_window() {
        for (short, long) in [(60, 64), (64, 60)] {
            let mut clip = Clip::new();
            clip.restore_events(vec![
                key(0, 0x90, 60),
                key(0, 0x90, 64),
                key(200, 0x80, short),
                key(BAR * 5, 0x80, long),
                key(BAR * 5 + 480, 0x90, 72),
                key(BAR * 6, 0x80, 72),
            ]);
            clip.calculate_note_lengths();
            let start = Sequencer::detected_phrase_start(&clip, Meter::FOUR_FOUR, TEMPO_US_DEFAULT);
            assert_eq!(start, 0, "{long} held");
        }
    }
}
