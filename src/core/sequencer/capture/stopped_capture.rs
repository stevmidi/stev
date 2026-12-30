//! The stopped `/`: framing the capture buffer by phrase detection as a new
//! clip ([`build_stopped_capture_clip`](Sequencer::build_stopped_capture_clip),
//! pure, placed by `CommitClipEdit`). With a lead clip the stopped `/` opens a
//! take session instead (`take_framing.rs`), which frames the same capture
//! source. Phrase-start detection — where the last phrase starts — is in
//! `phrase_start.rs`. See `220-capture-without-pending-view.md`,
//! `archive/290-framing-a-take.md` and `040-phrase-detection.md`.

use std::sync::Arc;

use crate::{
    core::{
        config,
        sequencer::Sequencer,
        time::{self, Meter},
    },
    models::{
        clip::Clip,
        event::{Event, EventType},
    },
};

#[cfg(debug_assertions)]
use super::capture_fixture::CaptureFixture;

impl Sequencer {
    /// The stopped `/` with no lead clip (`220-capture-without-pending-view.md`):
    /// a new clip framed by phrase detection and placed at the cursor on the
    /// selected track, with swing detection. A later clip is rounded to the
    /// nearest whole bars; the project's first clip keeps its exact window
    /// and leaves the tempo alone — Enter fits the tempo to it
    /// (`RetimeClipEdit`). It is **not cropped**: the capture source (the
    /// last `CAPTURE_BUFFER_BARS`) stays in the clip as material outside its
    /// window, rebased so the window starts on a bar line in event space.
    /// Pure. `None` on a buffer without a note, no selected track, or no room
    /// at the cursor.
    ///
    /// Returned with its track's index.
    ///
    /// `marquee` is the arranger marquee's tick span `[start, end)`, when it
    /// frames the capture (`archive/470-marquee-capture.md` decision 4): a length
    /// and a place only. Detection still finds the start, over the
    /// marquee's length back from the last note-on instead of the loop's;
    /// the window is then exactly the marquee's length — no tail, floor or
    /// rounding — and the clip goes at the marquee's start. `None` too when
    /// it would overlap a clip there.
    pub(crate) fn build_stopped_capture_clip(
        &self,
        marquee: Option<(i32, i32)>,
    ) -> Option<(usize, Clip)> {
        if !self.capture_clip.has_notes() {
            return None;
        }
        let track_idx = self.selected_track_index()?;
        let mut clip = match marquee {
            Some((start, end)) => self.build_marquee_phrase_clip(start, end - start),
            None => {
                let mut clip = self.build_detected_phrase_clip();
                let (start, end) = self.fitted_phrase_window(&clip);
                clip.region_mut().set_region(Some(start), Some(end));
                clip
            }
        };

        // Put the window start on a bar line in event space, so the clip's
        // grid (quantize, swing, the clip view) is the phrase's.
        clip.align_window_start_to_bar(self.meter());
        clip.nudge_cursor_to_region_start();

        clip.sort_events_by_tick();
        clip.calculate_note_lengths();
        clip.set_swing_pct(self.phrase_swing_pct(&clip));

        self.tracks
            .get(track_idx)?
            .fits(&clip)
            .then_some((track_idx, clip))
    }

    /// Debug builds: dumps the capture a stopped `/` is about to frame as a
    /// [`CaptureFixture`], when `STEV_CAPTURE_DIR` asks for it
    /// (`capture_fixture.rs`). Call before the commit consumes the buffer.
    #[cfg(debug_assertions)]
    pub(crate) fn write_stopped_capture_fixture(&self) {
        let capture = self.phrase_source(&self.capture_source());
        if !capture.has_notes() {
            return;
        }

        let meter = self.meter();
        let tempo_us = self.take_tempo_us();
        let detected_start = Self::detected_phrase_start(&capture, meter, tempo_us);
        CaptureFixture::from_capture(&capture, tempo_us, meter, detected_start)
            .write_if_requested();
    }

    /// The take a stopped `/` keeps: the capture buffer sorted, notes still
    /// held closed at the phrase's end, note lengths calculated, trimmed to
    /// the last [`CAPTURE_BUFFER_BARS`](config::CAPTURE_BUFFER_BARS). A fresh clip —
    /// its own region and cursor, never the capture buffer's shared ones —
    /// so the builders can frame it in place.
    pub(in crate::core::sequencer) fn capture_source(&self) -> Clip {
        let mut capture = Clip::new();
        capture.restore_events(self.capture_clip.events().to_vec());
        // A note still held sounds on to the end of the phrase. Closed here,
        // before anything reads the take, so it has a length everywhere.
        let phrase_end = Self::phrase_end_with_tail(capture.events());
        capture.close_open_notes_at(phrase_end - 1);
        // Pairs the note lengths, over the trimmed buffer only.
        Self::trim_to_last_bars(&mut capture, config::CAPTURE_BUFFER_BARS, self.meter());
        capture
    }

    /// The end of `capture` that detection reads: its last
    /// [`PHRASE_SOURCE_BARS`](config::PHRASE_SOURCE_BARS), at the same ticks.
    /// `capture` is sorted.
    fn phrase_source(&self, capture: &Clip) -> Clip {
        let mut source = Clip::new();
        source.restore_shared_events(Arc::clone(capture.shared_events()));
        Self::trim_to_last_bars(&mut source, config::PHRASE_SOURCE_BARS, self.meter());
        source
    }

    /// The [`detected_phrase_start`](Self::detected_phrase_start) of `capture`
    /// (a [`capture_source`](Self::capture_source)), read from its
    /// [`phrase_source`](Self::phrase_source) alone.
    pub(in crate::core::sequencer) fn detect_phrase(&self, capture: &Clip) -> i32 {
        let source = self.phrase_source(capture);
        Self::detected_phrase_start(&source, self.meter(), self.take_tempo_us())
    }

    /// The tempo the take in the capture buffer was stamped at, by its latest
    /// note-on: the live tempo may have changed since, with the cursor moved to
    /// another tempo section or the BPM set. The live one with no note played.
    fn take_tempo_us(&self) -> i32 {
        self.capture_tempo_us.unwrap_or_else(|| self.tempo_us())
    }

    /// The swing of `clip`'s [`phrase_source`](Self::phrase_source): what was
    /// played minutes before the phrase has no say in its feel.
    fn phrase_swing_pct(&self, clip: &Clip) -> u8 {
        let mut source = self.phrase_source(clip);
        source.detect_and_store_swing();
        source.swing_pct()
    }

    /// The detected phrase as a clip: every event of the capture source in
    /// absolute tick space, the window from the detected phrase start to the
    /// last note edge plus two beats (at least a bar), placed at the cursor.
    pub(in crate::core::sequencer) fn build_detected_phrase_clip(&self) -> Clip {
        let capture = self.capture_source();
        let meter = self.meter();
        let region_start_tick = self.detect_phrase(&capture);
        // From the buffer, not `capture`, whose held notes already end there.
        let region_end_tick = Self::clamp_phrase_end_to_min_window(
            region_start_tick,
            Self::phrase_end_with_tail(self.capture_clip.events()),
            meter,
        );

        let mut clip = Self::framed(capture, region_start_tick, region_end_tick);
        clip.set_start_tick(self.cursor_tick());
        clip
    }

    /// The detected phrase window as a new clip keeps it, with no marquee:
    /// a section's first clip (the project's, with no section markers,
    /// `archive/740-tempo-sections.md` decision 5) keeps its exact detected window —
    /// its tempo changes only when Enter fits it (`RetimeClipEdit`), and the
    /// length it ends up with *is* the tempo, so rounding it here would throw
    /// away what the user sets by ear. Every later clip is nearest whole bars
    /// from the detected start. Neither goes past the next clip or the next
    /// section marker: floored to the bars that fit there, or the bare gap
    /// when not even one bar does before the next clip. A section marker less
    /// than a bar away (a captured performance's can be off the bar lines,
    /// `740` decision 15) is no end: the take is a later clip, rounded, and
    /// plays on across it.
    ///
    /// When the room cuts it to whole bars, the start moves up by the fewest
    /// whole bars that bring the last note edge into the window, so the notes
    /// played last stay in it and the clip's bar lines stay where the
    /// phrase's were (2026-12-03: it used to keep the start and drop the end
    /// of the take). A gap under a bar keeps the detected start: a window
    /// that short can't reach the end and keep the bar lines both.
    fn fitted_phrase_window(&self, clip: &Clip) -> (i32, i32) {
        let bar = self.meter().bar_ticks();
        let start = clip.region().start();
        let raw = clip.region_length();
        let section_end = self.tempo_map().section_end(clip.start_tick());
        let cramped = section_end.is_some_and(|end| end - clip.start_tick() < bar);
        let section_end = section_end.filter(|_| !cramped);
        let rounded = if !cramped && self.is_section_empty(clip.start_tick()) {
            raw
        } else {
            time::snap_to_grid(raw, bar).max(bar)
        };
        let fitted = self.fit_length_to_room(clip.start_tick(), rounded, section_end);
        if fitted == rounded {
            return (start, start + fitted);
        }
        let shift = Self::shift_to_keep_the_end(self.capture_clip.events(), start, fitted, bar);
        (start + shift, start + shift + fitted)
    }

    /// How far a window over `events` starting at `start` and cut to
    /// `length` moves up to keep the take's end: the fewest whole bars of
    /// `bar` ticks that bring the last note edge into it, so the bar lines
    /// stay the phrase's — but never past the last note-on, since a window
    /// holds notes by their start: a take ending in a long note keeps that
    /// note, cut at the window's end, rather than losing it. `events` are
    /// the buffer's, as played: a note still held has no note-off there, and
    /// the tail [`capture_source`](Self::capture_source) gives it is not
    /// worth a bar of the phrase. `0` for a
    /// window under a bar, which can't reach the end and keep the bar lines
    /// both, so it keeps the detected start. The stopped `/`'s new clip and a
    /// take session's opening window share it.
    pub(in crate::core::sequencer) fn shift_to_keep_the_end(
        events: &[Event],
        start: i32,
        length: i32,
        bar: i32,
    ) -> i32 {
        if length < bar {
            return 0;
        }
        let last_on = Self::max_event_tick(events, EventType::NoteOn);
        let last_edge = Self::last_note_edge_tick(events).unwrap_or(0);
        let past_the_window = (last_edge - start - length).max(0);
        let to_last_edge = (past_the_window + bar - 1) / bar * bar;
        let to_last_on = (last_on - start).max(0) / bar * bar;
        to_last_edge.min(to_last_on)
    }

    /// The phrase a marquee of `length` ticks frames, placed at `start_tick`
    /// (`archive/470-marquee-capture.md` decision 4): the detected start,
    /// the end exactly `length` after it. Like [`build_detected_phrase_clip`](Self::build_detected_phrase_clip),
    /// every event of the capture source stays in the clip.
    fn build_marquee_phrase_clip(&self, start_tick: i32, length: i32) -> Clip {
        let capture = self.capture_source();
        let region_start_tick = self.detect_phrase(&capture);
        let mut clip = Self::framed(capture, region_start_tick, region_start_tick + length);
        clip.set_start_tick(start_tick);
        clip
    }

    /// `capture` (a [`capture_source`](Self::capture_source))
    /// with its window set to `[start, end)`.
    pub(in crate::core::sequencer) fn framed(mut capture: Clip, start: i32, end: i32) -> Clip {
        capture.region_mut().set_region(Some(start), Some(end));
        capture
    }

    /// Drops all but the most recent `bars` of a take (sorted) and calculates
    /// the survivors' note lengths, keeping a note held across the cutoff
    /// ([`Clip::trim_history`]). The take ends at its last note edge's tick:
    /// no note ends later than its own note-off, so the cutoff needs no
    /// lengths paired first, and a wheel moved after the last note (a bend
    /// easing back) doesn't move it.
    fn trim_to_last_bars(capture: &mut Clip, bars: i32, meter: Meter) {
        let Some(capture_end_tick) = Self::last_note_edge_tick(capture.events()) else {
            return;
        };

        let cutoff_tick = (capture_end_tick - meter.bars_to_ticks(bars)).max(0);
        capture.trim_history(cutoff_tick);
    }
}

#[cfg(test)]
mod tests {
    use std::{ops::Range, sync::atomic::Ordering};

    use rtrb::Consumer;
    use undo::Record;
    use uuid::Uuid;

    use super::*;
    use crate::{
        core::{
            config,
            input_event::CaptureFrame,
            sequencer::{
                ClipInstrumentEvent, CommitClipEdit, ResizeClipEdit, RetimeClipEdit, SequencerEdit,
                capture::MarqueeRefusal,
                test_support::{
                    clip_at, instrument_track_0, key, note_off, note_on, rect, sections,
                    sequencer_with, set_sections, tick_and_collect, tick_and_collect_messages,
                },
            },
        },
        models::{
            clip::ClipEdge,
            event::{Event, EventType},
        },
    };

    /// Minimal sequencer: track 0 selected, region `[0, 2 bars]`, default tempo.
    fn make_seq() -> Sequencer {
        make_seq_with_rx().0
    }

    fn add_clip(seq: &mut Sequencer, start_tick: i32, region_len: i32) {
        seq.selected_track_mut()
            .unwrap()
            .add_clip(&clip_at(start_tick, region_len));
    }

    /// Records `bars`-and-a-bit worth of loose material into the capture buffer.
    fn fill_capture_roughly(seq: &mut Sequencer, span_ticks: i32) {
        let step = span_ticks / 6;
        for i in 0..6 {
            let t = 500 + i * step;
            seq.capture_clip.add_event(note_on(t));
            seq.capture_clip.add_event(note_off(t + step / 2));
        }
    }

    /// Plays a clip across its whole span (a little into the next loop) and
    /// returns every NoteOn number that reached the instrument bus.
    fn play_and_collect_note_ons(
        seq: &mut Sequencer,
        rx: &mut Consumer<ClipInstrumentEvent>,
        clip_start: i32,
        clip_len: i32,
    ) -> Vec<u8> {
        seq.reset_to_tick(clip_start);
        tick_and_collect(seq, rx, clip_len + 64)
    }

    fn make_seq_with_rx() -> (Sequencer, Consumer<ClipInstrumentEvent>) {
        let (mut seq, plugin_rx) = sequencer_with(true);
        seq.set_global_region(0, Meter::FOUR_FOUR.bars_to_ticks(2));
        let track_id = seq.track_id_by_index(0).unwrap();
        seq.select_track(Some(track_id));
        (seq, plugin_rx)
    }

    fn bpm(seq: &Sequencer) -> f32 {
        time::tempo_us_to_bpm(seq.tempo_us())
    }

    // --- Stopped `/` commit (220-capture-without-pending-view.md) ---

    /// NoteOn ticks inside a clip's window, relative to the window start.
    fn window_note_ons(clip: &Clip) -> Vec<i32> {
        let start = clip.region().start();
        clip.events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .map(|e| e.tick())
            .filter(|&t| clip.is_in_window(t))
            .map(|t| t - start)
            .collect()
    }

    /// Records the stopped `/` on `record` and selects the clip it placed at
    /// the cursor.
    fn commit_stopped(seq: &mut Sequencer, record: &mut Record<SequencerEdit>) {
        let edit = CommitClipEdit::from_stopped_capture(seq, None).expect("a clip to commit");
        record.edit(seq, SequencerEdit::CommitClip(edit));
        let cursor = seq.cursor_tick();
        let id = seq
            .selected_track()
            .unwrap()
            .clips()
            .iter()
            .find(|c| c.start_tick() == cursor)
            .expect("the committed clip at the cursor")
            .id();
        seq.select_clip(Some(id));
    }

    /// Records Enter's tempo fit to the project's only clip on `record`.
    fn fit_tempo(seq: &mut Sequencer, record: &mut Record<SequencerEdit>) {
        let fit = RetimeClipEdit::fit_tempo(seq)
            .unwrap()
            .expect("a clip to fit");
        record.edit(seq, SequencerEdit::RetimeClip(fit));
    }

    /// A bend easing back after the last note-off — however long after —
    /// neither stretches the take nor trims its notes out of the capture
    /// buffer (which is measured back from the last note edge).
    #[test]
    fn a_wheel_moved_after_the_last_note_does_not_move_the_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 40, bar);
        fill_capture_roughly(&mut seq, bar * 3 / 2);
        seq.cursor_tick.store(0, Ordering::Relaxed);
        let (_, plain) = seq.build_stopped_capture_clip(None).unwrap();

        let last = seq.capture_clip.events().last().unwrap().tick();
        let late = last + Meter::FOUR_FOUR.bars_to_ticks(config::CAPTURE_BUFFER_BARS) + bar;
        seq.capture_clip
            .add_event(Event::new(late, 0, vec![0xE0, 0x00, 0x40]));
        let (_, with_bend) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(with_bend.region_length(), plain.region_length());
        assert_eq!(window_note_ons(&with_bend), window_note_ons(&plain));
    }

    /// Captures a three-note chord pressed at tick 500 and released at
    /// `chord_off` (`None`: still held at the `/`), then one note over
    /// `note`, and returns the first clip the stopped `/` makes of it.
    fn commit_held_chord(chord_off: Option<i32>, note: (i32, i32)) -> Clip {
        let mut seq = make_seq();
        let chord = [(500, 48), (510, 52), (520, 55)];
        let mut events: Vec<Event> = chord.map(|(tick, pitch)| key(tick, 0x90, pitch)).into();
        events.push(key(note.0, 0x90, 72));
        events.push(key(note.1, 0x80, 72));
        if let Some(off) = chord_off {
            events.extend(chord.map(|(_, pitch)| key(off, 0x80, pitch)));
        }
        events.sort_by_key(Event::tick);
        for event in events {
            seq.capture_clip.add_event(event);
        }
        seq.cursor_tick.store(0, Ordering::Relaxed);
        seq.build_stopped_capture_clip(None).unwrap().1
    }

    /// A chord held for longer than the detection window, or than the
    /// capture buffer itself, is part of the take: a note added over it, or
    /// after it, doesn't leave the clip with that note alone.
    #[test]
    fn a_long_held_chord_is_kept_with_the_note_added_to_it() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        for bars in [3, 5, 7, 9, 20, 150] {
            let on = bar * bars;
            let note = (on, on + bar / 2);
            let last = [0, 10, 20, on - 500];
            for chord_off in [Some(on + bar), Some(on - bar / 4), Some(on - bar / 2), None] {
                let clip = commit_held_chord(chord_off, note);
                assert_eq!(window_note_ons(&clip), last, "{bars} bars, {chord_off:?}");
            }
        }
    }

    /// The same when the added note is itself longer than the detection
    /// window, so that the chord may be over before the window starts: the
    /// take that showed the bug (2026-12-28) ended in a note of 4.3 bars.
    #[test]
    fn a_long_held_chord_is_kept_with_a_long_note_added_to_it() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        for bars in [3, 5, 9, 20, 150] {
            let on = bar * bars;
            let note = (on, on + bar * 43 / 10);
            let last = [0, 10, 20, on - 500];
            for chord_off in [
                Some(note.1 + bar),
                Some(note.1),
                Some(on + bar),
                Some(on + 100),
                Some(on - bar / 4),
                None,
            ] {
                let clip = commit_held_chord(chord_off, note);
                assert_eq!(window_note_ons(&clip), last, "{bars} bars, {chord_off:?}");
            }

            // Two beats of rest before a long note start a phrase, so the
            // window opens on the note, but `[` still finds the chord.
            let clip = commit_held_chord(Some(on - bar / 2), note);
            assert_eq!(window_note_ons(&clip), vec![0], "{bars} bars");
            assert_eq!(clip.checked_notes().len(), 4, "{bars} bars");
        }
    }

    /// Notes still held at the `/` last to the end of the clip, the chord and
    /// a last note alike, and the clip is as long as if they had just been
    /// released: two beats past the last thing played.
    #[test]
    fn notes_still_held_last_to_the_end_of_the_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        // A chord held under a short note.
        let clip = commit_held_chord(None, (bar * 2, bar * 2 + 480));
        assert_eq!(clip.region_length(), bar * 2 + 480 - 500 + bar / 2);
        let end = clip.region().end() - 1;
        let ends: Vec<i32> = clip.checked_notes().iter().map(|note| note.1).collect();
        assert_eq!(ends[..3], [end; 3]);

        // A phrase whose last note is held, pressed long after the last release.
        let mut seq = make_seq();
        for event in [
            key(500, 0x90, 60),
            key(900, 0x80, 60),
            key(1400, 0x90, 62),
            key(1800, 0x80, 62),
            key(500 + bar * 3 / 2, 0x90, 64),
        ] {
            seq.capture_clip.add_event(event);
        }
        seq.cursor_tick.store(0, Ordering::Relaxed);
        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();
        assert_eq!(*window_note_ons(&clip).last().unwrap(), bar * 3 / 2);
        assert_eq!(clip.region_length(), bar * 2);
        let last = *clip.checked_notes().last().unwrap();
        assert_eq!((last.1, last.2), (clip.region().end() - 1, 64));
    }

    /// Everything played in the last `CAPTURE_BUFFER_BARS` stays in the clip
    /// for `[` to reach, and only what is older goes; the clip still opens on
    /// the last phrase.
    #[test]
    fn a_stopped_commit_keeps_the_last_128_bars() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        for start in [0, bar * 20, bar * 80] {
            quarters(&mut seq, start, 4);
        }
        quarters(&mut seq, bar * 140, 4);
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(clip.checked_notes().len(), 12, "all but bar 1's");
        assert_eq!(window_note_ons(&clip), vec![0, 960, 1920, 2880]);
    }

    /// What the clip keeps beyond `PHRASE_SOURCE_BARS` decides neither where
    /// it opens nor its swing: unbroken legato, straight for forty bars and
    /// swung at the end, gives what its last bars alone give.
    #[test]
    fn older_material_moves_neither_the_start_nor_the_swing() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let sixteenths = |seq: &mut Sequencer, bars: Range<i32>, late: i32| {
            for i in bars.start * 16..bars.end * 16 {
                let at = |i: i32| i * 240 + if i % 2 == 1 { late } else { 0 };
                seq.capture_clip.add_event(note_on(at(i)));
                seq.capture_clip.add_event(note_off(at(i + 1)));
            }
        };
        let mut recent = make_seq();
        sixteenths(&mut recent, 40..50, 80);
        let mut long = make_seq();
        sixteenths(&mut long, 0..40, 0);
        sixteenths(&mut long, 40..50, 80);

        let (_, recent) = recent.build_stopped_capture_clip(None).unwrap();
        let (_, long) = long.build_stopped_capture_clip(None).unwrap();

        assert!(long.events().len() > recent.events().len());
        assert_eq!(long.region_length(), recent.region_length());
        assert!(long.region_length() <= bar * 9);
        assert_eq!((long.swing_pct(), recent.swing_pct()), (67, 67));
    }

    /// The stopped `/`'s window for a later clip, pinned to what an unedited
    /// pending-phrase confirm produced before the pending view was retired
    /// (checked equal while both existed): two whole bars from the first
    /// note, the tempo untouched.
    #[test]
    fn stopped_commit_window_is_the_retired_confirms() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 20, bar);
        fill_capture_roughly(&mut seq, bar * 3 / 2);
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(clip.start_tick(), 0);
        assert_eq!(clip.region_length(), bar * 2);
        assert_eq!(window_note_ons(&clip), vec![0, 960, 1920, 2880, 3840, 4800]);
        assert_eq!(seq.tempo_us(), config::TEMPO_US_DEFAULT);
    }

    /// In 3/4 a later clip is whole 3/4 bars with its window on a 3/4 bar
    /// line, and Enter fits the first clip to whole 3/4 bars.
    #[test]
    fn stopped_commit_and_enter_count_bars_in_the_meter() {
        let three_four = Meter::new(3, 4).unwrap();
        let bar = three_four.bar_ticks();

        let mut seq = make_seq();
        seq.set_meter(three_four);
        add_clip(&mut seq, bar * 20, bar);
        fill_capture_roughly(&mut seq, bar * 3 / 2);
        seq.cursor_tick.store(0, Ordering::Relaxed);
        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();
        assert_eq!(clip.region_length(), bar * 2);
        assert_eq!(clip.region().start() % bar, 0);

        let mut seq = make_seq();
        seq.set_meter(three_four);
        seq.region_end.store(bar * 8, Ordering::Relaxed);
        fill_capture_roughly(&mut seq, bar * 5 / 2);
        seq.cursor_tick.store(0, Ordering::Relaxed);
        let mut record: Record<SequencerEdit> = Record::new();
        commit_stopped(&mut seq, &mut record);
        fit_tempo(&mut seq, &mut record);
        let fitted = seq.selected_clip().unwrap();
        assert_eq!(fitted.region_length() % bar, 0, "whole 3/4 bars");
        assert_eq!(fitted.region().start() % bar, 0, "on a 3/4 bar line");
    }

    /// The project's first clip keeps the exact detected window and leaves
    /// the tempo alone; Enter's fit then lands on the tempo, length and notes
    /// the retired confirm produced (pinned, checked equal while both
    /// existed).
    #[test]
    fn stopped_first_clip_is_exact_and_enter_fits_it() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        seq.region_end.store(bar * 8, Ordering::Relaxed);
        fill_capture_roughly(&mut seq, bar * 5 / 2);
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let mut record: Record<SequencerEdit> = Record::new();
        commit_stopped(&mut seq, &mut record);
        assert_eq!(seq.tempo_us(), config::TEMPO_US_DEFAULT, "tempo untouched");
        assert_ne!(
            seq.selected_clip().unwrap().region_length() % bar,
            0,
            "the exact window, not rounded"
        );

        fit_tempo(&mut seq, &mut record);
        let fitted = seq.selected_clip().unwrap();

        // 96.7166… BPM unrounded; the fit lands on the hundredth (issue #33).
        assert_eq!(seq.tempo_us(), 620_347);
        assert_eq!(fitted.region_length(), bar * 3);
        assert_eq!(
            window_note_ons(fitted),
            vec![0, 1719, 3438, 5157, 6876, 8595]
        );
    }

    /// Enter fits the first clip to the nearest whole bar of what was
    /// *played* — not to the loop region, which here is far larger.
    #[test]
    fn enter_fits_the_first_clip_to_played_bars_not_the_loop() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        seq.region_end.store(bar * 8, Ordering::Relaxed); // 8-bar loop
        let start_tempo = seq.tempo_us();
        fill_capture_roughly(&mut seq, bar * 5 / 2); // ~2.5 bars of material
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let mut record: Record<SequencerEdit> = Record::new();
        commit_stopped(&mut seq, &mut record);
        fit_tempo(&mut seq, &mut record);

        let clip = seq.selected_clip().unwrap();
        assert_eq!(clip.region_length() % bar, 0, "clip must be whole bars");
        assert!(
            clip.region_length() <= bar * 4,
            "phrase must not stretch to fill the 8-bar loop, got {} ticks",
            clip.region_length()
        );
        assert_ne!(seq.tempo_us(), start_tempo, "tempo should have been fitted");
    }

    /// End-to-end: fitting the first phrase against a fast project tempo
    /// still lands the project tempo in a plausible band.
    #[test]
    fn enter_keeps_a_first_clip_tempo_in_band_from_a_fast_project() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        seq.set_tempo(time::bpm_to_tempo_us(175)); // 175 BPM project
        fill_capture_roughly(&mut seq, bar * 3 / 2);
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let mut record: Record<SequencerEdit> = Record::new();
        commit_stopped(&mut seq, &mut record);
        fit_tempo(&mut seq, &mut record);

        let b = bpm(&seq);
        assert!(
            b > 50.0 && b < 140.0,
            "fitted first clip tempo out of band: {b}"
        );
    }

    /// A single ~1-bar phrase recorded a few passes into a big loop: the
    /// detected window holds its notes.
    #[test]
    fn stopped_commit_window_covers_the_phrase_with_a_large_loop() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        seq.region_start.store(0, Ordering::Relaxed);
        seq.region_end.store(bar * 16, Ordering::Relaxed);
        let base = bar * 40;
        for beat in 0..4 {
            let t = base + beat * (bar / 4);
            seq.capture_clip.add_event(note_on(t));
            seq.capture_clip.add_event(note_off(t + bar / 8));
        }
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(
            window_note_ons(&clip).len(),
            4,
            "every phrase note in the window"
        );
    }

    /// Regression: recording live against a loop *larger* than the phrase,
    /// with earlier loop passes still in the capture buffer — the committed
    /// clip must play its notes into the instrument bus.
    #[test]
    fn stopped_commit_from_a_long_session_plays_its_notes() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut seq, mut rx) = make_seq_with_rx();
        instrument_track_0(&mut seq);

        // 4-bar loop, capture stamped several passes in (high absolute ticks),
        // holding ~3 passes of a 1-bar phrase — like a real looping session.
        seq.region_start.store(bar, Ordering::Relaxed);
        seq.region_end.store(bar * 5, Ordering::Relaxed);
        for pass in 0..3 {
            let base = bar * 4 * 6 + pass * bar; // deep into the take
            for beat in 0..4 {
                let t = base + beat * (bar / 4);
                seq.capture_clip.add_event(note_on(t));
                seq.capture_clip.add_event(note_off(t + bar / 8));
            }
        }
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        commit_stopped(&mut seq, &mut Record::new());
        let (start, len) = {
            let clip = seq.selected_clip().unwrap();
            (clip.start_tick(), clip.region_length())
        };

        let notes = play_and_collect_note_ons(&mut seq, &mut rx, start, len);
        assert!(
            !notes.is_empty(),
            "the committed clip must play; got silence"
        );
    }

    /// The whole capture source stays in the clip, the window starts on a bar
    /// line in event space, and the cursor sits on it.
    #[test]
    fn stopped_commit_keeps_the_capture_outside_the_window() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 20, bar);
        // An early phrase, a two-bar silence, then the phrase detection keeps.
        seq.capture_clip.add_event(note_on(100));
        seq.capture_clip.add_event(note_off(400));
        for i in 0..4 {
            let t = bar * 3 + 300 + i * 960;
            seq.capture_clip.add_event(note_on(t));
            seq.capture_clip.add_event(note_off(t + 480));
        }
        let captured = seq.capture_clip.events().len();
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(clip.events().len(), captured, "nothing is cropped away");
        assert_eq!(
            clip.region().start() % bar,
            0,
            "window starts on a bar line"
        );
        assert_eq!(clip.region_length() % bar, 0, "whole bars");
        assert_eq!(clip.cursor_tick(), clip.region().start());
        assert!(
            clip.events()
                .iter()
                .any(|e| e.tick() < clip.region().start()),
            "the early phrase is kept before the window"
        );
    }

    /// Rounding to whole bars never runs into the next clip: it floors to the
    /// bars that fit instead.
    #[test]
    fn stopped_commit_floors_to_the_bars_before_the_next_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar, bar); // one bar of room at the cursor
        fill_capture_roughly(&mut seq, bar * 5 / 2);
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(clip.region_length(), bar);
        assert!(seq.selected_track().unwrap().fits(&clip));
    }

    /// A four-bar phrase, a note each beat from bar 4, its last note 72.
    fn capture_four_bar_phrase(seq: &mut Sequencer) {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        for i in 0..16 {
            let t = bar * 4 + i * 960;
            let pitch = if i == 15 { 72 } else { 60 };
            seq.capture_clip
                .add_event(Event::new(t, 0, vec![0x90, pitch, 100]));
            seq.capture_clip
                .add_event(Event::new(t + 480, 0, vec![0x80, pitch, 0]));
        }
    }

    /// The note-ons inside `clip`'s window.
    fn pitches_in_window(clip: &Clip) -> Vec<u8> {
        clip.events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .filter(|e| clip.is_in_window(e.tick()))
            .filter_map(Event::note_number)
            .collect()
    }

    /// A phrase cut by the room before the next clip keeps its end: the notes
    /// played last are in the window, the first ones left before it, and the
    /// start moves by whole bars, so the grid stays the phrase's
    /// (2026-12-03: the window kept the start and the last notes fell out).
    #[test]
    fn a_phrase_cut_by_the_room_keeps_its_end() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 2, bar); // two bars of room at the cursor
        capture_four_bar_phrase(&mut seq);
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(clip.region_length(), bar * 2);
        let in_window = pitches_in_window(&clip);
        assert_eq!(in_window.len(), 8, "the last two bars");
        assert_eq!(in_window.last(), Some(&72), "the last note is in");
        assert!(
            clip.events()
                .iter()
                .any(|e| e.tick() < clip.region().start()),
            "the first bars are kept before the window"
        );
    }

    /// A phrase ending in a note held past the room keeps that note: the
    /// start never moves past the last note-on, since the window holds notes
    /// by their start (found in review 2026-12-03).
    #[test]
    fn a_phrase_ending_in_a_held_note_keeps_it() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 2, bar); // two bars of room at the cursor
        seq.capture_clip
            .add_event(Event::new(bar * 4, 0, vec![0x90, 60, 100]));
        seq.capture_clip
            .add_event(Event::new(bar * 7, 0, vec![0x80, 60, 0]));
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(clip.region_length(), bar * 2);
        assert_eq!(pitches_in_window(&clip), vec![60]);
    }

    /// A gap under a bar can't reach the end of the phrase and keep its bar
    /// lines both: the window keeps the detected start, so the clip's grid
    /// stays the phrase's.
    #[test]
    fn a_gap_under_a_bar_keeps_the_detected_start() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 7 / 10, bar);
        capture_four_bar_phrase(&mut seq);
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();

        assert_eq!(clip.region_length(), bar * 7 / 10);
        let first_on = clip
            .events()
            .iter()
            .find(|e| e.event_type() == Some(EventType::NoteOn))
            .map(Event::tick);
        assert_eq!(
            first_on,
            Some(clip.region().start()),
            "the phrase's first beat"
        );
        assert_eq!(pitches_in_window(&clip).len(), 3);
    }

    /// Recorded as a `CommitClipEdit`: the first edit places the clip and
    /// clears the buffer, undo lifts it, redo restores the same id and window.
    #[test]
    fn stopped_commit_is_undoable() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 20, bar);
        fill_capture_roughly(&mut seq, bar * 3 / 2);
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let mut record: Record<SequencerEdit> = Record::new();
        let edit = CommitClipEdit::from_stopped_capture(&seq, None).unwrap();
        record.edit(&mut seq, SequencerEdit::CommitClip(edit));

        let (id, len) = {
            let clip = seq.selected_track().unwrap().clips().first().unwrap();
            assert_eq!(clip.start_tick(), 0);
            (clip.id(), clip.region_length())
        };
        assert!(seq.capture_clip.events().is_empty(), "buffer consumed");

        record.undo(&mut seq);
        assert!(seq.selected_track().unwrap().get_clip_by_id(id).is_none());

        record.redo(&mut seq);
        let restored = seq.selected_track().unwrap().get_clip_by_id(id).unwrap();
        assert_eq!(restored.region_length(), len);
    }

    /// The notes kept outside the window stay silent: playing the committed
    /// clip sounds only the phrase detection framed.
    #[test]
    fn stopped_commit_plays_only_its_window() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut seq, mut rx) = make_seq_with_rx();
        instrument_track_0(&mut seq);
        // An early note 50, two bars of silence, then a phrase of note 60.
        seq.capture_clip
            .add_event(Event::new(100, 0, vec![0x90, 50, 100]));
        seq.capture_clip
            .add_event(Event::new(400, 0, vec![0x80, 50, 0]));
        for i in 0..4 {
            let t = bar * 3 + 300 + i * 960;
            seq.capture_clip.add_event(note_on(t));
            seq.capture_clip.add_event(note_off(t + 480));
        }
        seq.cursor_tick.store(0, Ordering::Relaxed);

        let edit = CommitClipEdit::from_stopped_capture(&seq, None).unwrap();
        let mut record: Record<SequencerEdit> = Record::new();
        record.edit(&mut seq, SequencerEdit::CommitClip(edit));
        let (start, len) = {
            let clip = seq.selected_track().unwrap().clips().first().unwrap();
            assert!(clip.events().iter().any(|e| e.note_number() == Some(50)));
            (clip.start_tick(), clip.region_length())
        };

        let notes = play_and_collect_note_ons(&mut seq, &mut rx, start, len);
        assert!(notes.contains(&60), "the phrase plays; got {notes:?}");
        assert!(
            !notes.contains(&50),
            "the kept early note must not; got {notes:?}"
        );
    }

    /// A playing one-bar clip at bar 1 holding note 60 over the first eighth
    /// and note 62 over the eighth from the half bar, the playhead walked
    /// `ticks` into it, the clip selected. Returns the clip's id.
    fn playing_two_note_clip(
        seq: &mut Sequencer,
        rx: &mut Consumer<ClipInstrumentEvent>,
        ticks: i32,
    ) -> Uuid {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        instrument_track_0(seq);
        let mut clip = Clip::new();
        clip.region_mut().set_region(Some(0), Some(bar));
        clip.add_event(Event::new(0, 0, vec![0x90, 60, 100]));
        clip.add_event(Event::new(bar / 8, 0, vec![0x80, 60, 0]));
        clip.add_event(Event::new(bar / 2, 0, vec![0x90, 62, 100]));
        clip.add_event(Event::new(bar / 2 + bar / 8, 0, vec![0x80, 62, 0]));
        clip.calculate_note_lengths();
        let clip_id = clip.id();
        seq.tracks_mut()[0].add_clip(&clip);
        seq.select_clip(Some(clip_id));
        seq.running.store(true, Ordering::Relaxed);
        seq.reset_to_tick(0);
        tick_and_collect_messages(seq, rx, ticks);
        clip_id
    }

    /// `[` in the clip view at `event_tick`, recorded as the edit does it.
    fn move_start(seq: &mut Sequencer, clip_id: Uuid, event_tick: i32) {
        let after = seq
            .selected_clip_marker_at(ClipEdge::Start, event_tick)
            .unwrap()
            .bounds;
        let edit = ResizeClipEdit::for_clip(seq, clip_id, after, None).unwrap();
        let mut record: Record<SequencerEdit> = Record::new();
        record.edit(seq, SequencerEdit::ResizeClip(edit));
    }

    /// Moving the start while playing (`220`, "Playback during edits") is
    /// heard at once: the playhead stays where it is and the clip plays its
    /// new window from the matching point — not the old window walked on
    /// until the next wrap, which played the rest of the pass out of phase
    /// (found 2026-10-12).
    #[test]
    fn a_start_moved_while_playing_is_heard_at_once() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut seq, mut rx) = make_seq_with_rx();
        let clip_id = playing_two_note_clip(&mut seq, &mut rx, bar / 4);

        // The window now starts a quarter bar later, so the playhead's
        // quarter bar into the clip is the half bar of the take: note 62.
        move_start(&mut seq, clip_id, bar / 4);
        assert_eq!(
            tick_and_collect_messages(&mut seq, &mut rx, 8),
            vec![(0x90, 62)],
            "the new window from the playhead"
        );
        // ...and it ends where the new window does, an eighth later.
        assert_eq!(
            tick_and_collect_messages(&mut seq, &mut rx, bar / 8),
            vec![(0x80, 62)]
        );
    }

    /// A note sounding when the start moves is released if the new point
    /// has it silent, and a note sounding at the new point is chased in.
    #[test]
    fn a_start_moved_while_playing_releases_and_chases_notes() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut seq, mut rx) = make_seq_with_rx();
        // A sixteenth in: note 60 is sounding.
        let clip_id = playing_two_note_clip(&mut seq, &mut rx, bar / 16);

        // The window now starts on note 62, so the playhead's sixteenth into
        // the clip is a sixteenth into that note.
        move_start(&mut seq, clip_id, bar / 2);
        let messages = tick_and_collect_messages(&mut seq, &mut rx, 4);
        assert!(messages.contains(&(0x80, 60)), "60 released: {messages:?}");
        assert!(messages.contains(&(0x90, 62)), "62 chased in: {messages:?}");

        // 62 ends where the walk meets its own note-off, not twice.
        let rest = tick_and_collect_messages(&mut seq, &mut rx, bar / 8);
        assert_eq!(rest, vec![(0x80, 62)]);
    }

    // --- The marquee frames the capture (`archive/470-marquee-capture.md`) ---

    /// `count` quarter notes from `start`, each an eighth long.
    fn quarters(seq: &mut Sequencer, start: i32, count: i32) {
        for i in 0..count {
            let t = start + i * time::PPQN;
            seq.capture_clip.add_event(note_on(t));
            seq.capture_clip.add_event(note_off(t + time::PPQN / 2));
        }
    }

    /// A stopped marquee gives the length and the place: a later clip is
    /// exactly the marquee — no tail, floor or whole-bar rounding — at its
    /// start, detection still finds where the phrase starts, and the whole
    /// source stays in the clip.
    #[test]
    fn a_stopped_marquee_is_exactly_its_length_at_its_start() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 20, bar);
        seq.capture_clip.add_event(note_on(100));
        seq.capture_clip.add_event(note_off(400));
        quarters(&mut seq, bar * 3 + 300, 4);
        let captured = seq.capture_clip.events().len();
        let length = bar * 3 / 2;

        let (_, clip) = seq
            .build_stopped_capture_clip(Some((bar * 8, bar * 8 + length)))
            .unwrap();

        assert_eq!(clip.start_tick(), bar * 8);
        assert_eq!(clip.region_length(), length);
        assert_eq!(clip.events().len(), captured, "nothing is cropped away");
        let detected = seq.detect_phrase(&seq.capture_source());
        assert_eq!(window_note_ons(&clip)[0], bar * 3 + 300 - detected);
    }

    /// A marquee shorter than the phrase cuts into it; the rest stays as
    /// material past the window.
    #[test]
    fn a_stopped_marquee_shorter_than_the_phrase_cuts_into_it() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        quarters(&mut seq, bar, 8);

        let (_, clip) = seq.build_stopped_capture_clip(Some((0, bar))).unwrap();

        assert_eq!(clip.region_length(), bar);
        assert_eq!(window_note_ons(&clip).len(), 4);
        assert!(
            clip.events()
                .iter()
                .any(|e| e.tick() >= clip.region().end()),
            "the phrase's second bar is kept past the window"
        );
    }

    /// A marquee longer than the take starts where the take does, and keeps
    /// the marquee's length.
    #[test]
    fn a_stopped_marquee_longer_than_the_take_starts_at_its_first_note() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        quarters(&mut seq, bar * 2 + 300, 4);

        let (_, clip) = seq
            .build_stopped_capture_clip(Some((bar, bar * 9)))
            .unwrap();

        assert_eq!(clip.region_length(), bar * 8);
        assert_eq!(window_note_ons(&clip)[0], 0);
        assert_eq!(window_note_ons(&clip).len(), 4);
    }

    /// A stopped marquee over a clip is refused, never shortened.
    #[test]
    fn a_stopped_marquee_over_a_clip_commits_nothing() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, bar * 2, bar);
        quarters(&mut seq, 300, 4);

        assert!(
            seq.build_stopped_capture_clip(Some((bar, bar * 3)))
                .is_none()
        );
        let marquee = CaptureFrame::Marquee(rect(bar, bar * 3, 0, 0));
        assert_eq!(
            seq.capture_framing(Some(marquee)),
            Err(MarqueeRefusal::OverlapsClip)
        );
    }

    // --- Tempo sections (archive/740-tempo-sections.md) ---

    /// A section's first take keeps its exact window, as a project's first
    /// clip does, and Enter fits that section's tempo alone (decision 5).
    #[test]
    fn a_take_into_an_empty_section_is_exact_and_enter_fits_only_it() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, 0, bar * 2);
        set_sections(&mut seq, &[(bar * 8, config::TEMPO_US_DEFAULT)]);
        fill_capture_roughly(&mut seq, bar * 5 / 2);
        seq.cursor_tick.store(bar * 8, Ordering::Relaxed);

        let mut record: Record<SequencerEdit> = Record::new();
        commit_stopped(&mut seq, &mut record);
        assert_ne!(
            seq.selected_clip().unwrap().region_length() % bar,
            0,
            "the exact window, not rounded"
        );

        fit_tempo(&mut seq, &mut record);
        assert_eq!(seq.tempo_map().first(), config::TEMPO_US_DEFAULT);
        assert_eq!(
            sections(&seq),
            [(bar * 8, 620_347)],
            "as a first clip's fit"
        );
        assert_eq!(seq.tempo_us(), 620_347, "the cursor's section is live");

        record.undo(&mut seq);
        assert_eq!(sections(&seq), [(bar * 8, config::TEMPO_US_DEFAULT)]);
    }

    /// Regression (code review 2026-12-30): the take is timed at the tempo it
    /// was played at, so moving the cursor to a faster section before `/`
    /// doesn't make its last phrase too short to be one.
    #[test]
    fn a_take_is_timed_at_the_tempo_it_was_played_at() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        set_sections(&mut seq, &[(bar * 8, time::bpm_to_tempo_us(140))]);
        let played_at = seq.tempo_us();

        // Sixteenths, a pause that stands out, then 14 more: 2.2 s at 90 BPM.
        let phrase_start = 16 * 240 + 400;
        for i in 0..30 {
            let tick = if i < 16 {
                i * 240
            } else {
                phrase_start + (i - 16) * 240
            };
            seq.handle_midi_input(&[0x90, 60, 100], tick);
            seq.handle_midi_input(&[0x80, 60, 0], tick + 180);
        }
        assert_eq!(seq.detect_phrase(&seq.capture_source()), phrase_start);

        seq.set_cursor_tick(bar * 8);
        seq.publish_tempo();
        assert_ne!(seq.tempo_us(), played_at, "the faster section is live");
        assert_eq!(seq.detect_phrase(&seq.capture_source()), phrase_start);

        seq.reset_capture();
        assert_eq!(seq.take_tempo_us(), seq.tempo_us(), "gone with the buffer");
    }

    /// A stopped take into a section that already has a clip is rounded to
    /// whole bars, as any later clip is, and never runs past the next
    /// section marker (decision 7).
    #[test]
    fn a_take_stops_at_the_next_section_marker() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, 0, bar);
        set_sections(&mut seq, &[(bar * 3, 600_000)]);
        fill_capture_roughly(&mut seq, bar * 5 / 2);
        seq.cursor_tick.store(bar * 2, Ordering::Relaxed);

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();
        assert_eq!(clip.region_length(), bar, "floored to the bar before it");
    }

    /// Regression (code review 2026-12-26): a captured performance's marker
    /// a beat into the take's bar cut the take to that beat. Less than a bar
    /// away it is no end, whether the take shares its section or not.
    #[test]
    fn a_section_marker_under_a_bar_away_does_not_cut_a_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        for other in [bar * 4, 0] {
            let mut seq = make_seq();
            seq.tracks_mut()[1].add_clip(&clip_at(other, bar * 2));
            set_sections(
                &mut seq,
                &[(bar * 4, 500_000), (bar * 4 + bar / 4, 600_000)],
            );
            fill_capture_roughly(&mut seq, bar * 5 / 2);
            seq.cursor_tick.store(bar * 4, Ordering::Relaxed);

            let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();
            assert!(clip.region_length() >= bar * 2, "the whole take");
            assert_eq!(clip.region_length() % bar, 0, "in whole bars");
        }
    }

    /// A stopped take into a section with other clips is whole bars and
    /// places no marker; trimmed off them, Enter gives it a section of its
    /// own at the fitted tempo, in one undo step (decision 13).
    #[test]
    fn a_later_take_gets_its_section_from_enter_not_the_commit() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_seq();
        add_clip(&mut seq, 0, bar * 2);
        seq.tracks_mut()[1].add_clip(&clip_at(bar * 12, bar * 2));
        fill_capture_roughly(&mut seq, bar * 5 / 2);
        seq.cursor_tick.store(bar * 4, Ordering::Relaxed);

        let mut record: Record<SequencerEdit> = Record::new();
        commit_stopped(&mut seq, &mut record);
        assert!(sections(&seq).is_empty(), "the take extends the song");
        let clip = seq.selected_clip().unwrap();
        assert_eq!(clip.region_length() % bar, 0);
        assert!(
            RetimeClipEdit::fit_tempo(&seq).unwrap().is_none(),
            "nothing to fit"
        );

        let mut trimmed = clip.bounds();
        let id = clip.id();
        trimmed.region_end = trimmed.region_start + bar * 9 / 4;
        let trim = ResizeClipEdit::for_clip(&seq, id, trimmed, None).unwrap();
        record.edit(&mut seq, SequencerEdit::ResizeClip(trim));
        fit_tempo(&mut seq, &mut record);
        let fitted = seq.tempo_at(bar * 4);
        assert_ne!(fitted, config::TEMPO_US_DEFAULT);
        assert_eq!(
            sections(&seq),
            [(bar * 4, fitted), (bar * 12, config::TEMPO_US_DEFAULT)]
        );
        assert_eq!(seq.tempo_map().first(), config::TEMPO_US_DEFAULT);
        assert_eq!(seq.selected_clip().unwrap().region_length(), bar * 2);

        record.undo(&mut seq);
        assert!(sections(&seq).is_empty());
        assert_eq!(seq.selected_clip().unwrap().bounds(), trimmed);
        record.redo(&mut seq);
        assert_eq!(
            sections(&seq),
            [(bar * 4, fitted), (bar * 12, config::TEMPO_US_DEFAULT)]
        );
    }
}
