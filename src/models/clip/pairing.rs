//! Matching `NoteOn`s to their `NoteOff`s.
//!
//! Most clip operations that touch notes need to know which `NoteOff` belongs
//! to which `NoteOn` — to move a note as a unit, compute its length, close a
//! hanging note at a boundary, or chase notes that are sounding at a seek
//! target. [`pair_note_events`](Clip::pair_note_events) does that once with a
//! per-note-number stack (so overlapping same-pitch notes nest correctly) and
//! returns a [`NotePairing`]; the helpers here are built on it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use log::debug;
use uuid::Uuid;

use crate::models::event::{Event, EventType};

use super::Clip;

/// Whether a note from `on_tick` to `off_tick` is in flight at `tick`: started
/// before it and not yet released, so a seek or a clip-start arrival there
/// chases it in ([`Clip::chased_note_ons_at`]). One rule for playback and the
/// clip view, which lights such a note from a window start it is held at
/// ([`heard_span`]).
pub(crate) fn held_at(on_tick: i32, off_tick: i32, tick: i32) -> bool {
    on_tick < tick && off_tick >= tick
}

/// The part of a note from `start_tick` to `end_tick` heard in `window`
/// (half-open), as `(from, to)`: from its own start when that lies in the
/// window, or from the window's start when the note is still held there
/// ([`held_at`]: playback chases it in, `050-undo-redo.md` § Invariants); to
/// its own end, or the window's end, where playback releases it
/// (`Track::tick`). `None` when it never plays. Muting is the caller's:
/// playback drops a muted note's events, a chased `NoteOn` too, in
/// `Sequencer::tick` (`050-undo-redo.md`, `MuteSelectedEventsEdit`). The clip
/// view lights only this part of a note.
pub(crate) fn heard_span(
    start_tick: i32,
    end_tick: i32,
    (start, end): (i32, i32),
) -> Option<(i32, i32)> {
    let from = if (start..end).contains(&start_tick) {
        start_tick
    } else if held_at(start_tick, end_tick, start) && start < end {
        start
    } else {
        return None;
    };
    Some((from, end_tick.min(end)))
}

/// The result of walking a clip's event list and matching note edges.
/// Indices are into `Clip::events` as it stood at the call.
pub(super) struct NotePairing {
    /// `NoteOn` index → its matched `NoteOff` index.
    pub(super) on_to_off: HashMap<usize, usize>,
    /// `NoteOn` indices with no matching `NoteOff` (still sounding at clip end).
    pub(super) open_note_ons: Vec<usize>,
    /// `NoteOff` indices with no preceding `NoteOn` — stray offs to prune.
    pub(super) orphan_note_offs: Vec<usize>,
}

impl NotePairing {
    /// Where the note starting at `on_idx` ends: its paired `NoteOff`'s tick,
    /// else (an open note) the `NoteOn`'s own
    /// [`end_tick`](Event::end_tick). `events` is the list this pairing was
    /// built from.
    pub(super) fn note_end_tick(&self, events: &[Event], on_idx: usize) -> i32 {
        self.on_to_off.get(&on_idx).map_or_else(
            || events[on_idx].end_tick(),
            |&off_idx| events[off_idx].tick(),
        )
    }
}

/// Walks `events` once, matching each `NoteOff` to the most recent unmatched
/// `NoteOn` of the same note number (a per-pitch stack, so overlapping
/// same-pitch notes nest). See [`NotePairing`].
pub(super) fn pair_notes(events: &[Event]) -> NotePairing {
    let mut note_on_stacks: HashMap<u8, Vec<usize>> = HashMap::new();
    let mut on_to_off = HashMap::new();
    let mut orphan_note_offs = Vec::new();

    for (idx, event) in events.iter().enumerate() {
        let Some(note) = event.note_number() else {
            continue;
        };

        match event.event_type() {
            Some(EventType::NoteOn) => {
                note_on_stacks.entry(note).or_default().push(idx);
            }
            Some(EventType::NoteOff) => match note_on_stacks.get_mut(&note).and_then(Vec::pop) {
                Some(on_idx) => {
                    on_to_off.insert(on_idx, idx);
                }
                None => orphan_note_offs.push(idx),
            },
            None => {}
        }
    }

    let open_note_ons = note_on_stacks.into_values().flatten().collect();

    NotePairing {
        on_to_off,
        open_note_ons,
        orphan_note_offs,
    }
}

impl Clip {
    /// [`pair_notes`] over this clip's event list.
    pub(super) fn pair_note_events(&self) -> NotePairing {
        pair_notes(&self.events)
    }

    /// Clones of the `NoteOn`s no `NoteOff` has closed — the notes still held
    /// at the end of a capture buffer — in list order.
    pub(crate) fn open_note_ons(&self) -> Vec<Event> {
        let mut open = self.pair_note_events().open_note_ons;
        open.sort_unstable();
        open.into_iter()
            .map(|idx| self.events[idx].clone())
            .collect()
    }

    /// Whether `note`'s last edge is a `NoteOn`: it is still held at the end
    /// of a capture buffer. Read from the end without pairing the notes, as
    /// it is asked per note-off that comes in.
    pub(crate) fn is_note_open(&self, note: u8) -> bool {
        self.events
            .iter()
            .rev()
            .find(|event| event.is_note_edge() && event.note_number() == Some(note))
            .is_some_and(|last| last.event_type() == Some(EventType::NoteOn))
    }

    /// Index of the `NoteOn` carrying each id in `ids`, in `ids` order; an id
    /// with no `NoteOn` is skipped. One pass over the events, not one per id.
    pub(super) fn note_on_indices(&self, ids: &[Uuid]) -> Vec<usize> {
        let wanted: HashSet<Uuid> = ids.iter().copied().collect();
        let mut index_of: HashMap<Uuid, usize> = HashMap::with_capacity(wanted.len());
        for (idx, event) in self.events.iter().enumerate() {
            if event.event_type() == Some(EventType::NoteOn) && wanted.contains(&event.id()) {
                index_of.entry(event.id()).or_insert(idx);
            }
        }
        ids.iter()
            .filter_map(|id| index_of.get(id).copied())
            .collect()
    }

    /// Recomputes every `NoteOn`'s `length` field from the tick distance to its
    /// paired `NoteOff` (0 for an unpaired note). Call after any edit that
    /// moves note edges.
    /// Writes nothing when every length is already right, so shared events
    /// stay shared (`Clip::events_mut`).
    pub(crate) fn calculate_note_lengths(&mut self) {
        let pairing = self.pair_note_events();
        let length = |events: &[Event], on_idx: usize| {
            pairing
                .on_to_off
                .get(&on_idx)
                .map_or(0, |&off_idx| events[off_idx].tick() - events[on_idx].tick())
        };
        let is_on = |event: &Event| event.event_type() == Some(EventType::NoteOn);
        let stale = self.events.iter().enumerate().any(|(idx, event)| {
            is_on(event) && event.end_tick() - event.tick() != length(&self.events, idx)
        });
        if !stale {
            return;
        }
        let events = self.events_mut();
        for idx in 0..events.len() {
            if is_on(&events[idx]) {
                let length = length(events, idx);
                events[idx].set_length(length);
            }
        }
    }

    /// Every note as `(start, end, pitch)`, sorted, its end from the
    /// `NoteOff` the pairing matches to it, after asserting every note is
    /// paired and each `NoteOn`'s stored length reaches that `NoteOff`: the
    /// piano roll draws the one and playback sends the other.
    #[cfg(test)]
    pub(crate) fn checked_notes(&self) -> Vec<(i32, i32, u8)> {
        let pairing = self.pair_note_events();
        assert!(pairing.orphan_note_offs.is_empty(), "orphan NoteOff");
        assert!(pairing.open_note_ons.is_empty(), "open NoteOn");
        let mut notes: Vec<(i32, i32, u8)> = pairing
            .on_to_off
            .iter()
            .map(|(&on_idx, &off_idx)| {
                let (on, off) = (&self.events[on_idx], &self.events[off_idx]);
                assert_eq!(on.end_tick(), off.tick(), "stored length disagrees");
                (on.tick(), off.tick(), on.note_number().unwrap_or(0))
            })
            .collect();
        notes.sort_unstable();
        notes
    }

    /// Clones what a capture insert takes from `[start_tick, end_tick)`:
    /// every whole note pair whose `NoteOn` falls in it — the `NoteOff` is
    /// included even if it lies outside the range, so a copied slice never
    /// loses a note's tail — and every non-note event (a wheel move) in it.
    /// In list order.
    pub(crate) fn cloned_events_in_range(&self, start_tick: i32, end_tick: i32) -> Vec<Event> {
        let pairing = self.pair_note_events();
        let mut included_indices = BTreeSet::new();

        for (idx, event) in self.events.iter().enumerate() {
            if !(start_tick..end_tick).contains(&event.tick()) {
                continue;
            }

            match event.event_type() {
                Some(EventType::NoteOn) => {
                    included_indices.insert(idx);
                    if let Some(off_idx) = pairing.on_to_off.get(&idx).copied() {
                        included_indices.insert(off_idx);
                    }
                }
                // Offs travel with their on.
                Some(EventType::NoteOff) => {}
                None => {
                    included_indices.insert(idx);
                }
            }
        }

        included_indices
            .into_iter()
            .map(|idx| self.events[idx].clone())
            .collect()
    }

    /// Drops every note whose `NoteOn` falls in `window`, its `NoteOff` with
    /// it, still held or not. A pass of a running take framed on its own
    /// drops the notes just before its end that anticipate the next pass's
    /// downbeat (`archive/540-earlier-pass.md` decision 7).
    pub(crate) fn drop_notes_starting_in(&mut self, window: Range<i32>) {
        let starts_in_window = |event: &Event| {
            event.event_type() == Some(EventType::NoteOn) && window.contains(&event.tick())
        };
        if !self.events.iter().any(starts_in_window) {
            return;
        }
        let pairing = self.pair_note_events();
        let dropped: HashSet<Uuid> = self
            .events
            .iter()
            .enumerate()
            .filter(|(_, event)| starts_in_window(event))
            .flat_map(|(idx, _)| [Some(idx), pairing.on_to_off.get(&idx).copied()])
            .flatten()
            .map(|idx| self.events[idx].id())
            .collect();
        self.retain_events(|event| !dropped.contains(&event.id()));
        self.update_delta_ticks();
    }

    /// Keeps the events whose ticks fall in `[window_start, window_end)` — a
    /// span of exactly one loop — and folds them onto the loop's phase circle:
    /// `tick' = (tick - phase_origin).rem_euclid(loop_len)`. Note pairs travel
    /// together: a paired `NoteOff` is placed by its `NoteOn`'s folded tick plus
    /// the note length, and a note that would run past the loop end (held
    /// across the wrap, or still held) is closed at `loop_len - 1`, as
    /// [`crop`](Self::crop) does. Orphan offs are dropped. Leaves `region` as
    /// `[0, loop_len)`; re-sorted (a later tick can fold to an earlier phase)
    /// and lengths recomputed. Running capture uses this to turn the last
    /// pass of a take into a clip whose out-of-region material the edge drags
    /// can reveal (`100-running-capture.md`).
    pub(crate) fn fold_into_loop(
        &mut self,
        window_start: i32,
        window_end: i32,
        phase_origin: i32,
        loop_len: i32,
    ) {
        if loop_len <= 0 {
            return;
        }

        let fold = |tick: i32| (tick - phase_origin).rem_euclid(loop_len);
        let pairing = self.pair_note_events();
        let window = window_start..window_end;
        self.restore_events(self.windowed_events(&pairing, window, fold, loop_len - 1));
        self.region_mut().set_region(Some(0), Some(loop_len));
        self.calculate_note_lengths();
    }

    /// The events the clip's window plays, muted ones included, moved
    /// `offset` ticks later: what lies in it
    /// ([`windowed_events`](Self::windowed_events)), and the notes held into
    /// it from before, from its start, where playback chases them in
    /// ([`heard_span`]; one let go right on the start has no length and is
    /// left out, and an open one is never chased,
    /// [`chased_note_ons_at`](Self::chased_note_ons_at)). Clones keep their ids; the result is unsorted. The one rule
    /// the merge, the export and the crop (`merge.rs`) carry notes over by.
    pub(super) fn heard_events(&self, offset: i32) -> Vec<Event> {
        let window = (self.region.start(), self.region.end());
        let (start, end) = window;
        let pairing = self.pair_note_events();
        let shift = |tick: i32| tick + offset;
        let mut heard = self.windowed_events(&pairing, start..end, shift, end + offset);

        let before = self.events.iter().take_while(|event| event.tick() < start);
        for (idx, event) in before.enumerate() {
            if event.event_type() != Some(EventType::NoteOn) {
                continue;
            }
            let Some(&off_idx) = pairing.on_to_off.get(&idx) else {
                continue;
            };
            let mut note_off = self.events[off_idx].clone();
            if let Some((from, to)) = heard_span(event.tick(), note_off.tick(), window)
                && from < to
            {
                let mut note_on = event.clone();
                note_on.set_tick(shift(from));
                note_off.set_tick(shift(to));
                heard.extend([note_on, note_off]);
            }
        }
        heard
    }

    /// The events in `window`, retimed by `retime`, note pairs kept together:
    /// a paired `NoteOff` lands at its `NoteOn`'s retimed tick plus the note
    /// length, stopped at `last_tick`; a still-open note closes at
    /// `last_tick`; orphan offs are dropped. `pairing` is this clip's. Clones
    /// keep their ids; the result is unsorted. The one rule
    /// [`fold_into_loop`](Self::fold_into_loop) and
    /// [`heard_events`](Self::heard_events) carry notes out of a window by.
    fn windowed_events(
        &self,
        pairing: &NotePairing,
        window: Range<i32>,
        retime: impl Fn(i32) -> i32,
        last_tick: i32,
    ) -> Vec<Event> {
        let mut kept = Vec::with_capacity(self.events.len());

        for (idx, event) in self.events.iter().enumerate() {
            let tick = event.tick();
            if !window.contains(&tick) {
                continue;
            }

            let mut retimed = event.clone();
            retimed.set_tick(retime(tick));
            match event.event_type() {
                Some(EventType::NoteOn) => {
                    let mut note_off = self.note_off_of(pairing, idx, last_tick);
                    if pairing.on_to_off.contains_key(&idx) {
                        let length = note_off.tick() - tick;
                        note_off.set_tick((retimed.tick() + length).min(last_tick));
                    }
                    kept.extend([retimed, note_off]);
                }
                // Paired offs travel with their on; orphan offs are dropped.
                Some(EventType::NoteOff) => {}
                None => kept.push(retimed),
            }
        }

        kept
    }

    /// A synthetic `NoteOff` at `tick` (same note and channel) for `note_on`.
    pub(super) fn note_off_for(note_on: &Event, tick: i32) -> Event {
        let channel = note_on.midi_channel().unwrap_or(0);
        let note = note_on.note_number().unwrap_or(0);
        Event::new(tick, 0, vec![0x80 | channel, note, 0])
    }

    /// The `NoteOff` ending the note at `on_idx`: a clone of its paired one,
    /// or for a still-open note a synthetic one at `last_tick`, muted like
    /// its `NoteOn`.
    fn note_off_of(&self, pairing: &NotePairing, on_idx: usize, last_tick: i32) -> Event {
        if let Some(&off_idx) = pairing.on_to_off.get(&on_idx) {
            return self.events[off_idx].clone();
        }
        let note_on = &self.events[on_idx];
        let mut note_off = Self::note_off_for(note_on, last_tick);
        note_off.set_muted(note_on.is_muted());
        note_off
    }

    /// Clones the `NoteOff`s for notes that have started but not ended at the
    /// current playback index — the offs a track must emit to silence this clip
    /// cleanly when it is muted or removed mid-playback. A muted note is left
    /// out: it can't be sounding, so muting one that is reads as the note
    /// stopping (`Track::edit_clip_events`), which releases it.
    pub(crate) fn pending_note_offs(&self) -> Vec<Event> {
        // Nothing walked yet, so nothing started: skip the pairing (this runs
        // on the sequencer thread at every clip exit).
        if self.current_event_idx == 0 {
            return Vec::new();
        }
        let pairing = self.pair_note_events();
        pairing
            .on_to_off
            .iter()
            .filter(|&(&on_idx, &off_idx)| {
                on_idx < self.current_event_idx
                    && off_idx >= self.current_event_idx
                    && !self.events[on_idx].is_muted()
            })
            .filter_map(|(_, &off_idx)| self.events.get(off_idx).cloned())
            .collect()
    }

    /// Appends a synthetic `NoteOff` at `tick` (same note and channel) for
    /// every still-open `NoteOn`, then re-sorts. Used when cropping a clip to
    /// guarantee every note closes inside the playable window, and to end the
    /// notes still held when a stopped `/` takes the capture.
    pub(crate) fn close_open_notes_at(&mut self, tick: i32) {
        let pairing = self.pair_note_events();

        if pairing.open_note_ons.is_empty() {
            return;
        }

        for on_idx in pairing.open_note_ons {
            let note_off = Self::note_off_for(&self.events[on_idx], tick);
            self.events_mut().push(note_off);

            debug!("Closing open note idx {} at tick {}", on_idx, tick);
        }

        self.sort_events_by_tick();
    }

    /// Drops every `NoteOff` with no preceding `NoteOn` — cleans up after a
    /// crop / trim that removed the note's start.
    pub(super) fn remove_orphan_note_offs(&mut self) {
        let pairing = self.pair_note_events();
        if pairing.orphan_note_offs.is_empty() {
            return;
        }

        let mut idx = 0usize;
        self.events_mut().retain(|_| {
            let keep = pairing.orphan_note_offs.binary_search(&idx).is_err();
            idx += 1;
            keep
        });
    }

    /// Shifts a `NoteOn` and its paired `NoteOff` by `nudge` ticks together, so
    /// the note keeps its length. Does not re-sort — call
    /// [`sort_events_by_tick`](Self::sort_events_by_tick) after a batch.
    pub(super) fn nudge_note_pair(
        &mut self,
        note_on_idx: usize,
        nudge: i32,
        pairing: &NotePairing,
    ) {
        if nudge == 0 {
            return;
        }

        let events = self.events_mut();
        let note_on_tick = events[note_on_idx].tick();
        events[note_on_idx].set_tick(note_on_tick + nudge);

        if let Some(note_off_idx) = pairing.on_to_off.get(&note_on_idx).copied() {
            let note_off_tick = events[note_off_idx].tick();
            events[note_off_idx].set_tick(note_off_tick + nudge);
        }
    }

    /// Ends the note at `on_idx` at event tick `end`: sets the `NoteOn`'s
    /// length and moves its `NoteOff` (`off_idx`, if it has one). Does not
    /// re-sort.
    pub(super) fn set_note_end(&mut self, on_idx: usize, off_idx: Option<usize>, end: i32) {
        let events = self.events_mut();
        let start = events[on_idx].tick();
        events[on_idx].set_length(end - start);
        if let Some(off_idx) = off_idx {
            events[off_idx].set_tick(end);
        }
    }

    /// Transposes the note at `on_idx` and its paired `NoteOff` by
    /// `semitones`, clamped to MIDI 0–127.
    pub(super) fn transpose_note_pair(
        &mut self,
        on_idx: usize,
        semitones: i32,
        pairing: &NotePairing,
    ) {
        let Some(pitch) = self.events[on_idx].note_number() else {
            return;
        };
        let pitch = (i32::from(pitch) + semitones).clamp(0, 127) as u8;
        let events = self.events_mut();
        events[on_idx].set_note_number(pitch);
        if let Some(off_idx) = pairing.on_to_off.get(&on_idx).copied() {
            events[off_idx].set_note_number(pitch);
        }
    }

    /// Returns cloned NoteOn events that are "in flight" at `playback_tick` —
    /// i.e. NoteOn happened before this tick but the paired NoteOff has not yet fired.
    pub(crate) fn chased_note_ons_at(&self, playback_tick: i32) -> Vec<Event> {
        let target = self.event_tick_from_arrangement_tick(playback_tick);
        // No event before the target, so no note in flight: skip the pairing
        // (this runs on the sequencer thread at every clip-start arrival).
        if self
            .events
            .first()
            .is_none_or(|event| event.tick() >= target)
        {
            return Vec::new();
        }
        let pairing = self.pair_note_events();

        pairing
            .on_to_off
            .iter()
            .filter(|&(&on_idx, &off_idx)| {
                let on_tick = self.events[on_idx].tick();
                let off_tick = self.events[off_idx].tick();
                held_at(on_tick, off_tick, target)
            })
            .filter_map(|(&on_idx, _)| self.events.get(on_idx).cloned())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{heard_span, held_at};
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

    fn clip_with(events: Vec<Event>) -> Clip {
        let mut clip = Clip::new();
        for e in events {
            clip.add_event(e);
        }
        clip
    }

    #[test]
    fn drop_notes_starting_in_takes_the_pairs_and_held_notes_starting_there() {
        let mut clip = clip_with(vec![
            on(0, 60),
            off(500, 60),
            on(100, 62),
            off(150, 62),
            on(120, 64),
            on(300, 65),
        ]);
        clip.drop_notes_starting_in(100..200);
        let left: Vec<(i32, Option<EventType>)> = clip
            .events()
            .iter()
            .map(|e| (e.tick(), e.event_type()))
            .collect();
        assert_eq!(
            left,
            vec![
                (0, Some(EventType::NoteOn)),
                (500, Some(EventType::NoteOff)),
                (300, Some(EventType::NoteOn)),
            ],
            "the note sounding across the window and the one after it stay"
        );
    }

    #[test]
    fn simple_on_off_pair_is_matched() {
        let clip = clip_with(vec![on(0, 60), off(100, 60)]);
        let p = clip.pair_note_events();
        assert_eq!(p.on_to_off.len(), 1);
        assert!(p.open_note_ons.is_empty());
        assert!(p.orphan_note_offs.is_empty());
    }

    #[test]
    fn unpaired_note_on_is_open() {
        let clip = clip_with(vec![on(0, 60)]);
        let p = clip.pair_note_events();
        assert_eq!(p.open_note_ons.len(), 1);
        assert!(p.on_to_off.is_empty());
    }

    #[test]
    fn orphan_note_off_with_no_preceding_on() {
        let clip = clip_with(vec![off(100, 60)]);
        let p = clip.pair_note_events();
        assert_eq!(p.orphan_note_offs.len(), 1);
        assert!(p.on_to_off.is_empty());
    }

    #[test]
    fn overlapping_same_note_uses_stack_most_recent_on_matches_off() {
        // on@0, on@50, off@100: stack matches second on (idx 1) with the off (idx 2).
        let clip = clip_with(vec![on(0, 60), on(50, 60), off(100, 60)]);
        let p = clip.pair_note_events();
        assert_eq!(p.on_to_off.len(), 1);
        assert_eq!(p.open_note_ons.len(), 1); // first on is still unpaired
        assert!(p.on_to_off.contains_key(&1));
        assert_eq!(p.on_to_off[&1], 2);
    }

    #[test]
    fn different_notes_paired_independently() {
        let clip = clip_with(vec![on(0, 60), on(0, 62), off(100, 60), off(100, 62)]);
        let p = clip.pair_note_events();
        assert_eq!(p.on_to_off.len(), 2);
        assert!(p.open_note_ons.is_empty());
    }

    #[test]
    fn calculate_note_lengths_sets_length_from_off_minus_on() {
        let mut clip = clip_with(vec![on(0, 60), off(240, 60)]);
        clip.calculate_note_lengths();
        let note_on = clip
            .events()
            .iter()
            .find(|e| e.event_type() == Some(EventType::NoteOn))
            .unwrap();
        assert_eq!(note_on.end_tick(), 240); // ticks=0, length=240
    }

    #[test]
    fn cloned_events_in_range_keeps_only_surviving_note_pairs() {
        let clip = clip_with(vec![on(0, 60), off(100, 60), on(120, 62), off(220, 62)]);

        let kept = clip.cloned_events_in_range(110, 240);
        let kept_ticks: Vec<_> = kept.iter().map(|event| event.tick()).collect();

        assert_eq!(kept_ticks, vec![120, 220]);
    }

    #[test]
    fn cloned_events_in_range_keeps_open_note_on_without_off() {
        let clip = clip_with(vec![on(0, 60), on(120, 62)]);

        let kept = clip.cloned_events_in_range(100, 240);
        let kept_ticks: Vec<_> = kept.iter().map(|event| event.tick()).collect();

        assert_eq!(kept_ticks, vec![120]);
    }

    #[test]
    fn cloned_events_in_range_carries_the_wheel_moves_inside_it() {
        let bend = |tick| Event::new(tick, 0, vec![0xE0, 0x00, 0x50]);
        let clip = clip_with(vec![
            bend(50),
            on(120, 62),
            bend(150),
            off(260, 62),
            bend(250),
        ]);

        let kept = clip.cloned_events_in_range(100, 240);
        let kept_ticks: Vec<_> = kept.iter().map(|event| event.tick()).collect();

        // The bend before the range and the one after it stay behind; the
        // note's off comes along though it lies past the range.
        assert_eq!(kept_ticks, vec![120, 150, 260]);
    }

    #[test]
    fn close_open_notes_adds_synthetic_note_off_at_given_tick() {
        let mut clip = clip_with(vec![on(0, 60)]);
        clip.close_open_notes_at(480);
        let note_offs: Vec<_> = clip
            .events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOff))
            .collect();
        assert_eq!(note_offs.len(), 1);
        assert_eq!(note_offs[0].tick(), 480);
        assert_eq!(note_offs[0].note_number(), Some(60));
    }

    #[test]
    fn close_open_notes_preserves_midi_channel() {
        let mut clip = clip_with(vec![Event::new(0, 0, vec![0x91, 60, 100])]); // ch 1
        clip.close_open_notes_at(480);
        let note_offs: Vec<_> = clip
            .events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOff))
            .collect();
        assert_eq!(note_offs[0].midi_channel(), Some(1));
    }

    #[test]
    fn close_open_notes_noop_when_all_notes_are_paired() {
        let mut clip = clip_with(vec![on(0, 60), off(100, 60)]);
        clip.close_open_notes_at(480);
        let note_offs: Vec<_> = clip
            .events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOff))
            .collect();
        // Only the original note-off at 100, no synthetic one at 480
        assert_eq!(note_offs.len(), 1);
        assert_eq!(note_offs[0].tick(), 100);
    }

    // --- open_note_ons ---

    /// Only the notes no off has closed come back, in list order — a
    /// re-pressed pitch whose first press was released counts once.
    #[test]
    fn open_note_ons_are_the_unreleased_notes_in_list_order() {
        let clip = clip_with(vec![
            on(0, 64),
            on(10, 60),
            off(20, 60),
            on(30, 67),
            on(40, 60),
        ]);

        let open: Vec<_> = clip
            .open_note_ons()
            .iter()
            .map(|e| (e.tick(), e.note_number().unwrap()))
            .collect();

        assert_eq!(open, vec![(0, 64), (30, 67), (40, 60)]);
    }

    // --- fold_into_loop ---

    /// `(tick, note, is_on)` triples in list order.
    fn note_edges(clip: &Clip) -> Vec<(i32, u8, bool)> {
        clip.events()
            .iter()
            .map(|e| {
                (
                    e.tick(),
                    e.note_number().unwrap(),
                    e.event_type() == Some(EventType::NoteOn),
                )
            })
            .collect()
    }

    /// Only onsets inside `[window_start, window_end)` survive — the same
    /// phase one loop older, sitting exactly at `window_start - 1`, is out.
    #[test]
    fn fold_into_loop_keeps_only_onsets_inside_the_window() {
        let loop_len = 1000;
        let mut clip = clip_with(vec![
            on(100, 60),
            off(200, 60), // one loop older than the last note: excluded
            on(500, 61),
            off(600, 61),
            on(1100, 62),
            off(1200, 62), // the last note-on
        ]);

        clip.fold_into_loop(1100 - loop_len + 1, 1100 + 1, 0, loop_len);

        assert_eq!(
            note_edges(&clip),
            vec![
                (100, 62, true),
                (200, 62, false),
                (500, 61, true),
                (600, 61, false)
            ]
        );
        assert_eq!(clip.region().start(), 0);
        assert_eq!(clip.region().end(), loop_len);
    }

    /// Ticks fold by phase relative to `phase_origin`, and the result is
    /// sorted even though a later tick folds to an earlier phase.
    #[test]
    fn fold_into_loop_folds_by_phase_origin_and_sorts() {
        let loop_len = 1000;
        let mut clip = clip_with(vec![
            on(2900, 60),
            off(2950, 60),
            on(3100, 61),
            off(3150, 61),
        ]);

        // Origin 2000: 2900 → 900, 3100 → 100.
        clip.fold_into_loop(2101, 3101, 2000, loop_len);

        assert_eq!(
            note_edges(&clip),
            vec![
                (100, 61, true),
                (150, 61, false),
                (900, 60, true),
                (950, 60, false)
            ]
        );
    }

    /// A note held across the loop end is closed at `loop_len - 1`, never
    /// left with its off before its on.
    #[test]
    fn fold_into_loop_closes_a_note_straddling_the_loop_end() {
        let loop_len = 1000;
        let mut clip = clip_with(vec![on(900, 60), off(1300, 60)]);

        clip.fold_into_loop(0, 1000, 0, loop_len);

        assert_eq!(note_edges(&clip), vec![(900, 60, true), (999, 60, false)]);
        assert_eq!(clip.events()[0].end_tick(), 999);
    }

    /// A note still held (no off at all) is closed at `loop_len - 1`.
    #[test]
    fn fold_into_loop_closes_a_held_note_at_the_loop_end() {
        let loop_len = 1000;
        let mut clip = clip_with(vec![Event::new(300, 0, vec![0x91, 60, 100])]); // ch 1

        clip.fold_into_loop(0, 1000, 0, loop_len);

        assert_eq!(note_edges(&clip), vec![(300, 60, true), (999, 60, false)]);
        assert_eq!(clip.events()[1].midi_channel(), Some(1));
    }

    /// An off whose on fell outside the window is an orphan and is dropped.
    #[test]
    fn fold_into_loop_drops_orphan_offs() {
        let loop_len = 1000;
        let mut clip = clip_with(vec![on(50, 60), off(1050, 60), on(1200, 61), off(1250, 61)]);

        clip.fold_into_loop(1000, 2000, 0, loop_len);

        assert_eq!(note_edges(&clip), vec![(200, 61, true), (250, 61, false)]);
    }

    /// Non-note events inside the window fold like any tick.
    #[test]
    fn fold_into_loop_folds_non_note_events() {
        let loop_len = 1000;
        let mut clip = clip_with(vec![Event::new(1300, 0, vec![0xB0, 1, 64])]);

        clip.fold_into_loop(1000, 2000, 0, loop_len);

        assert_eq!(clip.events().len(), 1);
        assert_eq!(clip.events()[0].tick(), 300);
    }

    #[test]
    fn note_on_indices_follow_the_id_order_and_skip_unknown_ids() {
        let clip = clip_with(vec![on(0, 60), off(100, 60), on(200, 62), off(300, 62)]);
        let first = clip.events()[0].id();
        let off_id = clip.events()[1].id();
        let second = clip.events()[2].id();

        let indices = clip.note_on_indices(&[second, off_id, Uuid::new_v4(), first]);

        assert_eq!(indices, vec![2, 0]);
    }

    #[test]
    fn a_note_is_held_from_after_its_start_through_its_release() {
        assert!(!held_at(100, 200, 100), "its own start plays it, no chase");
        assert!(held_at(100, 200, 101));
        assert!(held_at(100, 200, 200), "released at the tick: still chased");
        assert!(!held_at(100, 200, 201));
    }

    #[test]
    fn notes_starting_outside_the_half_open_window_are_silent() {
        let window = (960, 1920);
        assert_eq!(heard_span(100, 200, window), None, "before the window");
        assert_eq!(
            heard_span(960, 1000, window),
            Some((960, 1000)),
            "at its start"
        );
        assert_eq!(
            heard_span(1920, 2000, window),
            None,
            "at its end: half-open"
        );
    }

    /// A note played a hair early, still held at the window's start, is
    /// chased in there and so is drawn lit from the start.
    #[test]
    fn a_note_held_across_the_window_start_is_heard_from_it() {
        let window = (960, 1920);
        assert_eq!(heard_span(950, 1100, window), Some((960, 1100)));
        assert_eq!(
            heard_span(900, 960, window),
            Some((960, 960)),
            "released at the start, as chased"
        );
    }

    /// A note still sounding at the window's end is released there, so it is
    /// drawn lit only up to it.
    #[test]
    fn a_note_past_the_window_end_is_heard_up_to_it() {
        let window = (960, 1920);
        assert_eq!(heard_span(1900, 2000, window), Some((1900, 1920)));
        assert_eq!(
            heard_span(0, 3000, window),
            Some((960, 1920)),
            "across the whole window"
        );
    }

    #[test]
    fn chased_note_ons_at_the_first_event_finds_nothing() {
        let mut clip = clip_with(vec![on(0, 60), off(100, 60)]);
        clip.region_mut().set_region(Some(0), Some(960));

        assert!(clip.chased_note_ons_at(clip.start_tick()).is_empty());
    }

    #[test]
    fn pending_note_offs_skip_a_muted_note() {
        let mut clip = Clip::new();
        clip.add_event(Event::new(0, 0, vec![0x90, 60, 100]));
        clip.add_event(Event::new(0, 0, vec![0x90, 64, 100]));
        clip.add_event(Event::new(480, 0, vec![0x80, 60, 0]));
        clip.add_event(Event::new(480, 0, vec![0x80, 64, 0]));
        clip.select_event(Some(clip.events()[0].id()));
        clip.toggle_muted_for_selected_events();
        clip.current_event_idx = 2;

        let offs = clip.pending_note_offs();

        // Only the other note can be sounding.
        assert_eq!(offs.len(), 1);
        assert_ne!(offs[0].note_number(), clip.events()[0].note_number());
    }
}
