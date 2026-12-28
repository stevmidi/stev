//! Baking clips into what they play — the model half of Merge Clips
//! (`⌘+J`, `PasteClipsEdit::merging`), of the clip view's crop (`⌘+J` there,
//! `CropClipEdit`) and of the MIDI clip export (`⌘+⇧+E`). Only what plays is
//! carried over, so the merged clip sounds exactly like the clips it
//! replaces, and an exported file like the clip.

use std::collections::HashMap;
use std::sync::Arc;

use uuid::Uuid;

use crate::core::midi::message::Controller;
use crate::core::time::Meter;
use crate::models::controllers::ControllerValues;
use crate::models::event::Event;

use super::{Clip, ClipBounds, ClipContent};

/// The ids of one bake's events: a single random v4 base, then a counter
/// from it. A fresh random id per event is a random-number call each, which
/// took most of a whole-project merge (issue #24); from a random base the
/// counter's ids are as unlikely to collide as v4 ids are.
struct FreshIds {
    /// The id the next [`take`](Self::take) returns, as its bits.
    next: u128,
}

impl FreshIds {
    /// A new sequence from a random base.
    fn new() -> Self {
        Self {
            next: Uuid::new_v4().as_u128(),
        }
    }

    /// The next id in the sequence.
    fn take(&mut self) -> Uuid {
        let id = Uuid::from_u128(self.next);
        self.next = self.next.wrapping_add(1);
        id
    }
}

/// What [`Clip::merged`] built.
pub(crate) struct MergedClip {
    /// The merged clip: the window asked for, at `start_tick` 0, fresh event ids.
    pub(crate) clip: Clip,
    /// Whether every source event came over unaltered — none hidden outside
    /// a window, no note shortened or closed, none muted by a muted clip. A
    /// lossless bake of one clip that already spans the range changes
    /// nothing, so the edit skips it.
    pub(crate) lossless: bool,
}

/// What [`Clip::cropped`] built.
pub(crate) struct CroppedClip {
    /// What the crop leaves of the clip.
    pub(crate) content: ClipContent,
    /// Whether the window hid something, which is gone.
    pub(crate) drops_hidden: bool,
}

impl Clip {
    /// Where the window of a clip at arrangement tick `start_tick` starts in
    /// event space for the clip's bar lines to be the arranger's, with no
    /// bars before it: 0 for a clip on a bar line, a beat in for one starting
    /// on beat 2. What a merge and a crop leave a clip on, so the clip view's
    /// grid and `Q`'s (`070-quantization.md`) are the arranger's.
    pub(crate) fn lined_up_start(start_tick: i32, meter: Meter) -> i32 {
        start_tick.rem_euclid(meter.bar_ticks())
    }

    /// Whether this clip's bar lines are the arranger's: its window starts as
    /// far into a bar in event space as the clip does in the arrangement.
    pub(crate) fn is_lined_up(&self, meter: Meter) -> bool {
        (self.region.start() - self.start_tick).rem_euclid(meter.bar_ticks()) == 0
    }

    /// Bakes `pieces` into one clip with the window `(start, end)`, in event
    /// ticks. Each piece's window is
    /// laid down at the piece's `start_tick` (relative to the merged window's
    /// start), so gaps between pieces become silence. Per piece, only what
    /// plays survives ([`heard_events`](Self::heard_events)): a note whose
    /// `NoteOn` lies in the window, or held into it from before, its end
    /// stopped at the window end (playback releases it there today, so a
    /// merge never lets it ring on; an open note ends there too); other
    /// events inside the window as they are, plus the wheel moves playback
    /// makes at the window's edges ([`wheel_edges`](Self::wheel_edges)).
    /// Hidden material outside a window is dropped. Every event of a muted
    /// piece comes over muted, so nothing new sounds and nothing is lost.
    /// The swing is the earliest piece's, measured again if its beats moved
    /// ([`carry_swing`](Self::carry_swing)).
    pub(crate) fn merged(pieces: &[&Clip], (start, end): (i32, i32)) -> MergedClip {
        let mut clip = Clip::new();
        clip.region_mut().set_region(Some(start), Some(end));
        clip.set_cursor_tick(start);

        let mut lossless = true;
        let mut ids = FreshIds::new();
        for piece in pieces {
            lossless &= piece.bake_into(clip.events_mut(), start, &mut ids);
        }
        clip.sort_events_by_tick();
        if let Some(first) = pieces.iter().min_by_key(|piece| piece.start_tick()) {
            let shift = start + first.start_tick() - first.region.start();
            clip.carry_swing(first.swing_pct(), shift);
        }
        clip.calculate_note_lengths();
        MergedClip { clip, lossless }
    }

    /// What a MIDI clip export writes: the events this clip plays, timed from
    /// its window start (the file starts where the clip does). The
    /// [`merged`](Self::merged) rules — only what is inside the window, notes
    /// stopped at the window end, the wheel moves at its edges, hidden
    /// material dropped — minus muted events. The clip's own mute is ignored:
    /// exporting a clip is asking for its content. Sorted, offs first on a
    /// shared tick.
    pub(crate) fn exported_events(&self) -> Vec<Event> {
        Arc::unwrap_or_clone(self.sounding_from(0).events)
    }

    /// What this clip sounds, in arrangement ticks: the
    /// [`exported_events`](Self::exported_events) where the window plays,
    /// each `NoteOn`'s length paired. Muted notes are gone; the clip's own
    /// mute is the caller's to apply. What the agent bridge's reads walk
    /// (`core/agent`).
    pub(crate) fn played_events(&self) -> Vec<Event> {
        let mut played = self.sounding_from(self.start_tick);
        played.calculate_note_lengths();
        Arc::unwrap_or_clone(played.events)
    }

    /// The [`exported_events`](Self::exported_events) rules with the window
    /// start laid at `origin`, as a scratch clip holding them sorted.
    fn sounding_from(&self, origin: i32) -> Clip {
        let (window_start, window_end) = (self.region.start(), self.region.end());
        let end = origin + window_end - window_start;
        let kept = self.heard_events(origin - window_start);
        let mut sounding = Clip::new();
        let mut events = self.wheel_edges(&kept, origin, end);
        events.extend(kept.into_iter().filter(|event| !event.is_muted()));
        sounding.restore_events(events);
        sounding
    }

    /// Appends what this clip plays to `out` (see [`merged`](Self::merged)),
    /// retimed so the window start lands `start_tick` after `origin`, with
    /// fresh ids from `ids`. Returns whether every event came over unaltered: same
    /// events, same ticks, none muted by the clip.
    fn bake_into(&self, out: &mut Vec<Event>, origin: i32, ids: &mut FreshIds) -> bool {
        let (window_start, window_end) = (self.region.start(), self.region.end());
        let offset = origin + self.start_tick - window_start;
        let kept = self.heard_events(offset);
        let edges = self.wheel_edges(&kept, window_start + offset, window_end + offset);
        let lossless = !self.muted && edges.is_empty() && self.hides_nothing(&kept, offset);

        // Edge moves first: one at the window start goes ahead of the
        // window's own events on that tick, as playback sends its chase.
        out.extend(edges.into_iter().chain(kept).map(|event| {
            let muted = event.is_muted() || self.muted;
            let mut copy = event.copy_with_id(event.tick(), ids.take());
            copy.set_muted(muted);
            copy
        }));
        lossless
    }

    /// Whether `heard`, this clip's [`heard_events`](Self::heard_events) at
    /// `offset`, is every event it has, unaltered: none hidden, no note
    /// shortened, moved to the window's start or closed (a closed note's
    /// synthetic off has a fresh id, so it never matches).
    fn hides_nothing(&self, heard: &[Event], offset: i32) -> bool {
        let source: HashMap<Uuid, i32> = self
            .events
            .iter()
            .map(|event| (event.id(), event.tick() + offset))
            .collect();
        heard.len() == self.events.len()
            && heard
                .iter()
                .all(|event| source.get(&event.id()) == Some(&event.tick()))
    }

    /// The controller moves playback makes around this clip's window that
    /// no event in it holds, so a bake sounds as the clip did: at
    /// `start_tick` the value of a controller held from hidden material
    /// before the window (the track's arrival chase, `Track::tick`) — a wheel
    /// or the pedal off its rest, anything else moved there — and at
    /// `end_tick` the rest of a wheel or the pedal the window leaves off it
    /// (the chase when playback moves on, `Track::seek`); a CC with no rest
    /// stays where it is. `kept` is the window's events
    /// ([`heard_events`](Self::heard_events)); muted ones never sound, so
    /// they move nothing.
    fn wheel_edges(&self, kept: &[Event], start_tick: i32, end_tick: i32) -> Vec<Event> {
        let held = self.controllers_at(self.start_tick);
        let mut edges = Self::wheels_held_in(&held, start_tick);

        let mut at_end = held;
        for event in kept {
            at_end.apply(event);
        }
        edges.extend(Controller::RESTING.into_iter().filter_map(|resting| {
            let rest = resting.rest()?;
            (at_end.get(resting) != Some(rest))
                .then(|| Event::new(end_tick, 0, resting.message(rest)))
        }));
        edges
    }

    /// The start half of [`wheel_edges`](Self::wheel_edges): each controller
    /// off its rest in `held`, the values held into the window from before
    /// it, as a move at `tick`.
    fn wheels_held_in(held: &ControllerValues, tick: i32) -> Vec<Event> {
        held.moved()
            .filter(|&(controller, value)| controller.rest() != Some(value))
            .map(|(controller, value)| Event::controller_move_at(tick, controller, value, 0))
            .collect()
    }

    /// This clip cropped to its window, its bar lines the arranger's
    /// ([`lined_up_start`](Self::lined_up_start)): events, window and cursor
    /// move by the same amount, so it plays as it did, and ids and mutes are
    /// kept. Notes and wheel moves outside go. A note held into the window
    /// from before it starts at the window's start, where playback chases it
    /// in (`heard_span`), and a wheel held in is written there; a note running
    /// past the end stops at it. The rest a wheel left moved goes back to is
    /// playback's at the clip's end, as before, so nothing is written for it.
    /// The swing is measured again if the beats moved
    /// ([`carry_swing`](Self::carry_swing)).
    /// `None` when the window hides nothing and the bars already line up.
    pub(crate) fn cropped(&self, meter: Meter) -> Option<CroppedClip> {
        let start = Self::lined_up_start(self.start_tick, meter);
        let shift = start - self.region.start();
        let wheels = Self::wheels_held_in(&self.controllers_at(self.start_tick), start);
        let heard = self.heard_events(shift);
        let drops_hidden = !wheels.is_empty() || !self.hides_nothing(&heard, shift);
        if !drops_hidden && self.is_lined_up(meter) {
            return None;
        }

        let mut cropped = Clip::new();
        cropped.restore_events(wheels.into_iter().chain(heard).collect());
        cropped.calculate_note_lengths();
        cropped.carry_swing(self.swing_pct, shift);
        Some(CroppedClip {
            content: ClipContent {
                bounds: ClipBounds {
                    start_tick: self.start_tick,
                    region_start: start,
                    region_end: self.region.end() + shift,
                },
                events: cropped.events,
                // One before the window may have no tick left to move to.
                cursor_tick: (self.cursor_tick() + shift).max(0),
                swing_pct: cropped.swing_pct,
            },
            drops_hidden,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::core::time::Meter;
    use crate::models::{
        clip::Clip,
        event::{Event, EventType},
    };

    fn on(tick: i32, note: u8) -> Event {
        Event::new(tick, 0, vec![0x90, note, 100])
    }

    fn off(tick: i32, note: u8) -> Event {
        Event::new(tick, 0, vec![0x80, note, 0])
    }

    /// A clip at `start_tick` with window `[region_start, region_end)` holding
    /// the notes `(on, off, pitch)`.
    fn piece(start_tick: i32, region: (i32, i32), notes: &[(i32, i32, u8)]) -> Clip {
        let mut clip = Clip::new();
        clip.set_start_tick(start_tick);
        clip.region_mut().set_region(Some(region.0), Some(region.1));
        for &(start, end, pitch) in notes {
            clip.add_event(on(start, pitch));
            clip.add_event(off(end, pitch));
        }
        clip.sort_events_by_tick();
        clip.calculate_note_lengths();
        clip
    }

    /// `(start, length, pitch, muted)` of every note.
    fn notes(clip: &Clip) -> Vec<(i32, i32, u8, bool)> {
        clip.events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .map(|e| {
                (
                    e.tick(),
                    e.end_tick() - e.tick(),
                    e.note_number().unwrap(),
                    e.is_muted(),
                )
            })
            .collect()
    }

    #[test]
    fn lays_each_window_at_its_piece_start_with_gaps_as_silence() {
        let a = piece(0, (0, 480), &[(0, 240, 60)]);
        // Window starts at 960 in event space; placed at 960 in the merge.
        let b = piece(960, (960, 1440), &[(1000, 1100, 62)]);

        let merged = Clip::merged(&[&a, &b], (0, 1920));

        assert_eq!(merged.clip.start_tick(), 0);
        assert_eq!(
            (merged.clip.region().start(), merged.clip.region().end()),
            (0, 1920)
        );
        assert_eq!(
            notes(&merged.clip),
            vec![(0, 240, 60, false), (1000, 100, 62, false)]
        );
        assert!(merged.lossless);
    }

    #[test]
    fn retimes_a_window_that_starts_inside_event_space() {
        // A split-off right half: window [480, 960) sits at 0 in the merge.
        let right = piece(0, (480, 960), &[(600, 700, 60)]);
        let merged = Clip::merged(&[&right], (0, 480));
        assert_eq!(notes(&merged.clip), vec![(120, 100, 60, false)]);
    }

    #[test]
    fn drops_hidden_material_and_stops_notes_at_the_window_end() {
        let clip = piece(
            0,
            (240, 720),
            &[
                (0, 100, 59),   // before the window — hidden
                (200, 400, 60), // held into the window — chased in at its start
                (300, 400, 61), // inside
                (600, 900, 62), // runs past the end — cut at 720 today
                (800, 900, 63), // after the window — hidden
            ],
        );

        let merged = Clip::merged(&[&clip], (0, 480));

        assert_eq!(
            notes(&merged.clip),
            vec![
                (0, 160, 60, false),
                (60, 100, 61, false),
                (360, 120, 62, false)
            ]
        );
        assert!(!merged.lossless);
    }

    #[test]
    fn notes_of_a_muted_piece_come_over_muted() {
        let mut muted = piece(0, (0, 480), &[(0, 100, 60)]);
        muted.set_muted(true);
        let loud = piece(480, (0, 480), &[(0, 100, 62)]);

        let merged = Clip::merged(&[&muted, &loud], (0, 960));

        assert!(!merged.clip.is_muted());
        assert_eq!(
            notes(&merged.clip),
            vec![(0, 100, 60, true), (480, 100, 62, false)]
        );
        assert!(!merged.lossless, "muting notes changes the clip");
    }

    #[test]
    fn the_wheels_of_a_muted_piece_come_over_muted() {
        let mut muted = piece(0, (0, 480), &[(0, 100, 60)]);
        muted.add_event(Event::new(50, 0, vec![0xE0, 0x00, 0x60]));
        muted.add_event(Event::new(90, 0, vec![0xE0, 0x00, 0x40]));
        muted.sort_events_by_tick();
        muted.set_muted(true);

        let merged = Clip::merged(&[&muted], (0, 480));

        assert!(merged.clip.events().iter().all(Event::is_muted));
    }

    /// `(tick, message)` of every wheel event in `events`.
    fn wheel_moves(events: &[Event]) -> Vec<(i32, Vec<u8>)> {
        events
            .iter()
            .filter(|e| e.event_type().is_none())
            .map(|e| (e.tick(), e.midi_message().to_vec()))
            .collect()
    }

    /// Playback chases a bend held from before a window and resets it where
    /// the clip ends; the merge writes both down, so the merged clip — one
    /// clip, no boundary in between — sounds the same.
    #[test]
    fn a_merge_keeps_the_wheel_moves_playback_makes_at_a_windows_edges() {
        // Bent up before the window (hidden), never back: playback sends the
        // bend on arriving at 240 and centres it at the clip's end.
        let mut bent = piece(0, (240, 720), &[(300, 400, 61)]);
        bent.add_event(Event::new(100, 0, vec![0xE0, 0x00, 0x60]));
        bent.sort_events_by_tick();
        // The next clip starts with its mod wheel up and leaves it there.
        let mut modded = piece(480, (0, 480), &[(0, 100, 62)]);
        modded.add_event(Event::new(0, 0, vec![0xB0, 0x01, 90]));
        modded.sort_events_by_tick();

        let merged = Clip::merged(&[&bent, &modded], (0, 960));

        assert_eq!(
            wheel_moves(merged.clip.events()),
            vec![
                (0, vec![0xE0, 0x00, 0x60]),
                (480, vec![0xE0, 0x00, 0x40]),
                (480, vec![0xB0, 0x01, 90]),
                (960, vec![0xB0, 0x01, 0]),
            ]
        );
        assert!(!merged.lossless);
    }

    #[test]
    fn a_clip_that_leaves_its_wheels_at_rest_merges_losslessly() {
        let mut clip = piece(0, (0, 480), &[(0, 100, 60)]);
        clip.add_event(Event::new(50, 0, vec![0xE0, 0x00, 0x60]));
        clip.add_event(Event::new(90, 0, vec![0xE0, 0x00, 0x40]));
        clip.sort_events_by_tick();

        let merged = Clip::merged(&[&clip], (0, 480));

        assert_eq!(wheel_moves(merged.clip.events()).len(), 2);
        assert!(merged.lossless);
    }

    /// A note held across a split stops at the split and playback strikes it
    /// again in the right half (`Track::tick`'s chase), so the merge writes
    /// both parts rather than healing it — it sounds as before.
    #[test]
    fn a_note_cut_by_a_split_stays_cut() {
        let left = piece(0, (0, 480), &[(400, 600, 60)]);
        let right = piece(480, (480, 960), &[(400, 600, 60)]);

        let merged = Clip::merged(&[&left, &right], (0, 960));

        assert_eq!(
            notes(&merged.clip),
            [(400, 80, 60, false), (480, 120, 60, false)]
        );
    }

    /// A same-pitch note ending exactly where the next piece's starts pairs
    /// with its own off, not the next note's.
    #[test]
    fn same_pitch_notes_meeting_at_a_seam_keep_their_lengths() {
        let a = piece(0, (0, 480), &[(240, 480, 60)]);
        let b = piece(480, (0, 480), &[(0, 240, 60)]);

        let merged = Clip::merged(&[&a, &b], (0, 960));

        assert_eq!(
            notes(&merged.clip),
            vec![(240, 240, 60, false), (480, 240, 60, false)]
        );
    }

    #[test]
    fn takes_the_earliest_pieces_swing_and_fresh_event_ids() {
        let mut late = piece(480, (0, 480), &[(0, 100, 62)]);
        late.set_swing_pct(70);
        let mut early = piece(0, (0, 480), &[(0, 100, 60)]);
        early.set_swing_pct(58);

        let merged = Clip::merged(&[&late, &early], (0, 960));

        assert_eq!(merged.clip.swing_pct(), 58);
        let source_ids: Vec<_> = early.events().iter().map(Event::id).collect();
        assert!(
            merged
                .clip
                .events()
                .iter()
                .all(|e| !source_ids.contains(&e.id()))
        );
    }

    #[test]
    fn a_bake_gives_every_event_its_own_id() {
        let notes: Vec<(i32, i32, u8)> = (0..500).map(|i| (i * 24, i * 24 + 10, 60)).collect();
        let first = piece(0, (0, 12_000), &notes);
        let second = piece(12_000, (0, 12_000), &notes);

        let merged = Clip::merged(&[&first, &second], (0, 24_000));

        let mut ids: Vec<_> = merged.clip.events().iter().map(Event::id).collect();
        assert_eq!(ids.len(), 2_000);
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 2_000);
    }

    /// `(tick, status, note)` of every exported event.
    fn exported(clip: &Clip) -> Vec<(i32, u8, u8)> {
        clip.exported_events()
            .iter()
            .map(|e| (e.tick(), e.midi_message()[0], e.midi_message()[1]))
            .collect()
    }

    #[test]
    fn export_times_events_from_the_window_start_and_drops_hidden_material() {
        let clip = piece(
            960,
            (240, 720),
            &[
                (0, 100, 59),   // before the window — hidden
                (300, 400, 61), // inside
                (600, 900, 62), // runs past the end — stopped at it
                (800, 900, 63), // after the window — hidden
            ],
        );

        assert_eq!(
            exported(&clip),
            vec![
                (60, 0x90, 61),
                (160, 0x80, 61),
                (360, 0x90, 62),
                (480, 0x80, 62)
            ]
        );
    }

    #[test]
    fn export_skips_muted_notes_but_not_a_muted_clip() {
        let mut clip = piece(0, (0, 960), &[(0, 100, 60), (480, 580, 62)]);
        clip.set_muted(true);
        let muted_on = clip.events()[0].id();
        clip.select_event(Some(muted_on));
        clip.toggle_muted_for_selected_events();

        assert_eq!(exported(&clip), vec![(480, 0x90, 62), (580, 0x80, 62)]);
    }

    #[test]
    fn export_writes_a_held_bend_at_the_start_and_centres_it_at_the_end() {
        let mut clip = piece(0, (240, 720), &[(300, 400, 61)]);
        clip.add_event(Event::new(100, 0, vec![0xE0, 0x00, 0x60]));
        clip.sort_events_by_tick();

        assert_eq!(
            wheel_moves(&clip.exported_events()),
            vec![(0, vec![0xE0, 0x00, 0x60]), (480, vec![0xE0, 0x00, 0x40])]
        );
    }

    #[test]
    fn export_puts_a_note_off_ahead_of_a_same_tick_note_on() {
        let clip = piece(0, (0, 960), &[(0, 480, 60), (480, 960, 60)]);
        assert_eq!(
            exported(&clip),
            vec![
                (0, 0x90, 60),
                (480, 0x80, 60),
                (480, 0x90, 60),
                (960, 0x80, 60)
            ]
        );
    }

    #[test]
    fn played_events_sit_where_the_window_plays_with_paired_lengths() {
        // Window 240..720 at bar 2: the note at event tick 300 sounds at
        // 3840 + 60, the one past the window end is hidden, and a note
        // held over the end stops there.
        let clip = piece(
            3840,
            (240, 720),
            &[(300, 400, 61), (600, 900, 63), (800, 900, 65)],
        );
        let notes: Vec<_> = clip
            .played_events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .map(|e| (e.tick(), e.end_tick() - e.tick(), e.note_number().unwrap()))
            .collect();
        assert_eq!(notes, vec![(3900, 100, 61), (4200, 120, 63)]);
    }

    /// The right half of a clip split in the middle of a note plays the rest
    /// of it, so a merge and an export keep it, from the half's start.
    #[test]
    fn a_note_held_into_the_window_is_merged_and_exported() {
        let right = piece(480, (480, 960), &[(400, 700, 60), (100, 480, 62)]);
        let merged = Clip::merged(&[&right], (0, 960));
        assert_eq!(notes(&merged.clip), [(480, 220, 60, false)]);
        assert!(!merged.lossless);
        assert_eq!(exported(&right), [(0, 0x90, 60), (220, 0x80, 60)]);
    }

    /// Playback chases in only a note with a `NoteOff`
    /// (`Clip::chased_note_ons_at`), so an open one from before the window
    /// is silent in it, and no bake may make it sound.
    #[test]
    fn an_open_note_from_before_the_window_stays_silent() {
        let mut clip = piece(480, (480, 960), &[(600, 700, 62)]);
        clip.add_event(on(400, 60));
        clip.sort_events_by_tick();
        assert!(clip.chased_note_ons_at(480).is_empty());

        let merged = Clip::merged(&[&clip], (0, 960));
        assert_eq!(notes(&merged.clip), [(600, 100, 62, false)]);
        assert_eq!(exported(&clip), [(120, 0x90, 62), (220, 0x80, 62)]);
        let cropped = cropped(&clip).expect("the open note is hidden");
        assert_eq!(notes(&cropped), [(600, 100, 62, false)]);
    }

    /// `clip` cropped, on its own atomics; `None` when there is nothing to
    /// crop.
    fn cropped(clip: &Clip) -> Option<Clip> {
        let mut cropped = Clip::new();
        cropped.set_content(&clip.cropped(Meter::FOUR_FOUR)?.content);
        Some(cropped)
    }

    /// The crop drops what the window hides, keeps every id and moves what is
    /// left to bar 1, the clip sounding where it did; a second one finds
    /// nothing to do.
    #[test]
    fn a_crop_drops_what_the_window_hides_and_starts_at_bar_1() {
        let clip = piece(
            3840,
            (240, 720),
            &[(0, 100, 60), (300, 400, 61), (600, 900, 63), (800, 900, 65)],
        );
        let cropped = cropped(&clip).unwrap();
        assert_eq!(
            notes(&cropped),
            [(60, 100, 61, false), (360, 120, 63, false)]
        );
        assert_eq!((cropped.region().start(), cropped.region().end()), (0, 480));
        assert_eq!(cropped.start_tick(), clip.start_tick());
        assert_eq!(exported(&cropped), exported(&clip));
        let id_at = |clip: &Clip, tick| {
            let mut events = clip.events().iter();
            events.find(|e| e.tick() == tick).map(Event::id)
        };
        assert_eq!(id_at(&cropped, 60), id_at(&clip, 300));
        assert!(cropped.cropped(Meter::FOUR_FOUR).is_none());
    }

    /// Playback chases in a note held over the window's start, so the crop
    /// keeps it from there; one let go on the start goes.
    #[test]
    fn a_crop_keeps_a_note_held_into_the_window() {
        let clip = piece(0, (240, 720), &[(100, 400, 60), (100, 240, 62)]);
        let cropped = cropped(&clip).unwrap();
        assert_eq!(notes(&cropped), [(0, 160, 60, false)]);

        let over_both = piece(0, (240, 720), &[(100, 900, 60)]);
        let events = over_both.cropped(Meter::FOUR_FOUR).unwrap().content.events;
        let ticks: Vec<i32> = events.iter().map(Event::tick).collect();
        assert_eq!(ticks, [0, 480]);
    }

    /// A bend held in from before the window is written at its start; its
    /// return to rest at the end is still playback's, so nothing lands
    /// outside the window. Mutes stay.
    #[test]
    fn a_crop_writes_a_held_bend_and_keeps_mutes() {
        let mut clip = piece(0, (240, 720), &[(300, 400, 61)]);
        clip.add_event(Event::new(100, 0, vec![0xE0, 0x00, 0x60]));
        clip.sort_events_by_tick();
        let on = clip.events().iter().find(|e| e.tick() == 300).unwrap().id();
        clip.select_event(Some(on));
        clip.toggle_muted_for_selected_events();

        let cropped = cropped(&clip).unwrap();
        assert_eq!(wheel_moves(cropped.events()), [(0, vec![0xE0, 0x00, 0x60])]);
        assert_eq!(notes(&cropped), [(60, 100, 61, true)]);
        assert!(cropped.cropped(Meter::FOUR_FOUR).is_none());
    }

    #[test]
    fn a_crop_of_a_clip_with_nothing_hidden_is_none() {
        let clip = piece(0, (0, 480), &[(0, 100, 60), (300, 480, 61)]);
        assert!(clip.cropped(Meter::FOUR_FOUR).is_none());
        // Whole bars into its event space, its bar lines are the arranger's.
        let later = piece(3840, (7680, 11520), &[(7700, 7800, 60)]);
        assert!(later.cropped(Meter::FOUR_FOUR).is_none());
    }

    /// Swung 16ths off the event-space beats read as straight there; once the
    /// bars line up the swing is measured again, by a merge too. A shift of
    /// whole beats keeps the clip's own.
    #[test]
    fn a_crop_off_the_beat_measures_the_swing_again() {
        let swung = |origin: i32| {
            let notes: Vec<_> = [0, 320, 480, 800]
                .map(|tick| (origin + tick, origin + tick + 60, 60))
                .to_vec();
            piece(0, (origin, origin + 960), &notes)
        };
        let off_beat = swung(130);
        assert_eq!(off_beat.swing_pct(), 50);
        assert_eq!(cropped(&off_beat).unwrap().swing_pct(), 67);
        let merged = Clip::merged(&[&off_beat], (0, 960));
        assert_eq!(merged.clip.swing_pct(), 67);

        let mut on_beat = swung(960);
        on_beat.set_swing_pct(58);
        assert_eq!(cropped(&on_beat).unwrap().swing_pct(), 58);
    }

    /// A pickup keeps its beat: a clip on beat 4 starts on beat 4 of bar 1,
    /// in the project's meter.
    #[test]
    fn a_crop_keeps_a_pickup_on_its_beat() {
        let clip = piece(3840 + 2880, (100, 5000), &[(100, 400, 60)]);
        assert_eq!(notes(&cropped(&clip).unwrap()), [(2880, 300, 60, false)]);
        // Tick 6720 is a beat into bar 3 of 3/4 (2880 ticks a bar).
        let three_four = Meter::new(3, 4).unwrap();
        let crop = clip.cropped(three_four).unwrap();
        assert_eq!(crop.content.bounds.region_start, 960);
        assert!(!crop.drops_hidden, "only moved");
    }
}
