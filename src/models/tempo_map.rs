//! The arrangement's tempo map (`archive/740-tempo-sections.md`): the tempo the
//! project starts at and the section markers that change it along the
//! timeline. A [`TempoChange`] holds its tempo from its tick on, until the
//! next one; the stretch from one to the next is a *section*, the first one
//! starting at tick 0 at [`TempoMap::first`]. A map without changes is one
//! section, which is what a project was before sections.
//!
//! Arrangement data: saved with the project, changed only through undoable
//! edits (`SetTempoEdit`, `SetTempoMapEdit`, the clip retimes and the time
//! edits). Everything else is in ticks, so a change moves nothing: it says
//! how fast playback goes through the ticks after it (decision 4).

use std::iter;

use crate::core::time::{Meter, ticks_to_nanos};

/// A change to one section marker from the marker strip
/// (`archive/740-tempo-sections.md` decisions 3 and 9), applied by
/// [`TempoMap::change`]: what the strip's drag and `Delete` send, each one
/// undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SectionChange {
    /// Move it to this tick (a drag), its tempo kept.
    Move(i32),
    /// Remove it: its section becomes part of the one before.
    Remove,
}

/// One section marker: from `tick` on, the tempo is `tempo_us`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TempoChange {
    /// Where the section starts, in arrangement ticks, `> 0`.
    pub(crate) tick: i32,
    /// Its tempo, µs per quarter note.
    pub(crate) tempo_us: i32,
}

/// The first tempo and the section markers after it, in tick order, at most
/// one per tick and none at or before tick 0 (the first section owns it).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TempoMap {
    /// The first section's tempo, µs per quarter note: the project tempo.
    first: i32,
    /// The section markers, sorted by tick, every tick `> 0`.
    changes: Vec<TempoChange>,
}

impl TempoMap {
    /// One section at `first`.
    pub(crate) fn new(first: i32) -> Self {
        TempoMap {
            first,
            changes: Vec::new(),
        }
    }

    /// The map a project saved: its first tempo and its changes, held to the
    /// rules. A change at or before tick 0 is dropped, and of two on the same
    /// tick the later one wins.
    pub(crate) fn from_saved(first: i32, changes: impl IntoIterator<Item = TempoChange>) -> Self {
        let mut map = TempoMap::new(first);
        for change in changes {
            if change.tick > 0 {
                map.changes.retain(|other| other.tick != change.tick);
                let at = map
                    .changes
                    .partition_point(|other| other.tick < change.tick);
                map.changes.insert(at, change);
            }
        }
        map
    }

    /// The first section's tempo.
    pub(crate) fn first(&self) -> i32 {
        self.first
    }

    /// The section markers, in tick order.
    pub(crate) fn changes(&self) -> &[TempoChange] {
        &self.changes
    }

    /// The tempo at `tick`: the last section marker at or before it, else the
    /// first tempo (before tick 0 too).
    pub(crate) fn tempo_at(&self, tick: i32) -> i32 {
        let at = self.changes.partition_point(|change| change.tick <= tick);
        at.checked_sub(1)
            .map_or(self.first, |index| self.changes[index].tempo_us)
    }

    /// Where the section holding `tick` starts: its marker's tick, else 0.
    pub(crate) fn section_start(&self, tick: i32) -> i32 {
        let at = self.changes.partition_point(|change| change.tick <= tick);
        at.checked_sub(1)
            .map_or(0, |index| self.changes[index].tick)
    }

    /// Where the section holding `tick` ends: the next section marker's tick,
    /// `None` in the last section.
    pub(crate) fn section_end(&self, tick: i32) -> Option<i32> {
        self.changes
            .iter()
            .find(|change| change.tick > tick)
            .map(|change| change.tick)
    }

    /// Whether any section marker sits at or after `tick`: one an insert of
    /// time there would move.
    pub(crate) fn any_at_or_after(&self, tick: i32) -> bool {
        self.changes.iter().any(|change| change.tick >= tick)
    }

    /// Whether a section marker sits at `tick`.
    pub(crate) fn has_change_at(&self, tick: i32) -> bool {
        self.position(tick).is_some()
    }

    /// Sets the tempo of the section starting at `section_start` (0 for the
    /// first). Nothing when no section starts there.
    pub(crate) fn set_section_tempo(&mut self, section_start: i32, tempo_us: i32) {
        if section_start <= 0 {
            self.first = tempo_us;
        } else if let Some(change) = self
            .changes
            .iter_mut()
            .find(|change| change.tick == section_start)
        {
            change.tempo_us = tempo_us;
        }
    }

    /// Places a section marker at `tick`, at the tempo already in effect
    /// there, so nothing sounds different (decision 2). Returns whether it
    /// was placed: never at or before tick 0, nor where one already is.
    pub(crate) fn add_change(&mut self, tick: i32) -> bool {
        if tick <= 0 || self.has_change_at(tick) {
            return false;
        }
        let tempo_us = self.tempo_at(tick);
        let at = self.changes.partition_point(|change| change.tick < tick);
        self.changes.insert(at, TempoChange { tick, tempo_us });
        true
    }

    /// Removes the section marker at `tick`, if one is there: its section
    /// becomes part of the one before.
    pub(crate) fn remove_change(&mut self, tick: i32) {
        self.changes.retain(|change| change.tick != tick);
    }

    /// Applies `change` to the section marker at `tick`. Nothing when none is
    /// there, nor for a move that would reach the marker before it, the one
    /// after it or tick 0: a drag never takes one past another
    /// ([`move_room`](Self::move_room)).
    pub(crate) fn change(&mut self, tick: i32, change: SectionChange) {
        let Some(at) = self.position(tick) else {
            return;
        };
        match change {
            SectionChange::Move(to) => {
                let (before, after) = self.neighbours(at);
                if to > before && after.is_none_or(|after| to < after) {
                    self.changes[at].tick = to;
                }
            }
            SectionChange::Remove => self.remove_change(tick),
        }
    }

    /// The first and last bar lines the section marker at `tick` can be
    /// dragged to: a bar line after the section marker before it (or bar 1)
    /// and before the next one (decision 3), without end in the last
    /// section. Just `tick` when no bar line lies between them. `None` when
    /// none is there.
    pub(crate) fn move_room(&self, tick: i32, meter: Meter) -> Option<(i32, i32)> {
        let (before, after) = self.neighbours(self.position(tick)?);
        let first = meter.next_bar_boundary_after(before);
        let last = after.map_or(i32::MAX, |after| meter.bar_line_at_or_before(after - 1));
        Some(if first <= last {
            (first, last)
        } else {
            (tick, tick)
        })
    }

    /// The section marker to select once the one at `tick` is removed: the
    /// one before it, else the one after, as for the numbered markers
    /// (`Markers::selected_after_removing`). `None` when it is the only one.
    pub(crate) fn selected_after_removing(&self, tick: i32) -> Option<i32> {
        let at = self.position(tick)?;
        self.changes
            .get(at.checked_sub(1).unwrap_or(1))
            .map(|change| change.tick)
    }

    /// The place in `changes` of the section marker at `tick`.
    pub(crate) fn position(&self, tick: i32) -> Option<usize> {
        self.changes.iter().position(|change| change.tick == tick)
    }

    /// The ticks of the section markers before (tick 0, the first section's
    /// start, with none) and after the one at place `at`.
    fn neighbours(&self, at: usize) -> (i32, Option<i32>) {
        let before = at
            .checked_sub(1)
            .map_or(0, |before| self.changes[before].tick);
        (before, self.changes.get(at + 1).map(|change| change.tick))
    }

    /// Wall-clock nanoseconds from tick `from` to tick `to` (`from <= to`,
    /// else 0), each stretch at its section's tempo. Before tick 0 runs at
    /// the first tempo.
    pub(crate) fn nanos_between(&self, from: i32, to: i32) -> u64 {
        if to <= from {
            return 0;
        }
        let mut nanos = 0;
        let mut at = from;
        let mut tempo = self.tempo_at(from);
        for change in self
            .changes
            .iter()
            .filter(|change| change.tick > from && change.tick < to)
        {
            nanos += ticks_to_nanos(tempo, (change.tick - at) as u64);
            at = change.tick;
            tempo = change.tempo_us;
        }
        nanos + ticks_to_nanos(tempo, (to - at) as u64)
    }

    /// Insert time: every section marker at or after `at` moves `amount`
    /// later, as the clips there do (decision 10). `delete_time(at, at +
    /// amount)` undoes it exactly.
    pub(crate) fn insert_time(&mut self, at: i32, amount: i32) {
        for change in &mut self.changes {
            if change.tick >= at {
                change.tick += amount;
            }
        }
    }

    /// Delete time over `[start, end)`: every section marker at or after
    /// `end` moves `end - start` earlier, and those inside go, but for the
    /// last one when its section runs on past `end`: it moves to the cut. One
    /// that lands on tick 0 becomes the first section, its tempo the first
    /// tempo. So what follows the cut always plays as it did.
    pub(crate) fn delete_time(&mut self, start: i32, end: i32) {
        // The section playing at `end` starts there now, if it started inside.
        if let Some(cut) = self.changes.iter_mut().rfind(|change| change.tick <= end)
            && cut.tick >= start
        {
            cut.tick = end;
        }
        self.changes
            .retain(|change| change.tick < start || change.tick >= end);
        for change in &mut self.changes {
            if change.tick >= end {
                change.tick -= end - start;
            }
        }
        if let Some(opening) = self.changes.iter().rfind(|change| change.tick <= 0) {
            self.first = opening.tempo_us;
        }
        self.changes.retain(|change| change.tick > 0);
    }

    /// Duplicate time's copy: the section markers in `[start, end)` placed
    /// again from `end` on, at the same distance from it as from `start`, and
    /// one at `end` when the tempo there isn't the one `start` plays at, so
    /// the copy plays as its source does (decision 10). Call after the room
    /// for the copy was inserted at `end`; what follows the copy keeps the
    /// tempo it had, the source's last.
    pub(crate) fn copy_span(&mut self, start: i32, end: i32) {
        let opening = TempoChange {
            tick: end,
            tempo_us: self.tempo_at(start),
        };
        let copies: Vec<TempoChange> = (self.tempo_at(end) != opening.tempo_us)
            .then_some(opening)
            .into_iter()
            .chain(
                self.changes
                    .iter()
                    .filter(|change| change.tick >= start && change.tick < end)
                    .map(|change| TempoChange {
                        tick: change.tick - start + end,
                        tempo_us: change.tempo_us,
                    }),
            )
            .collect();
        *self = TempoMap::from_saved(self.first, self.changes.iter().copied().chain(copies));
    }

    /// The tempos heard playing `[start, end)`: the one at `start`, then each
    /// section marker's inside, as `(ticks from start, tempo)`.
    pub(crate) fn tempos_heard(&self, start: i32, end: i32) -> impl Iterator<Item = (i32, i32)> {
        iter::once((0, self.tempo_at(start))).chain(
            self.changes
                .iter()
                .filter(move |change| change.tick > start && change.tick < end)
                .map(move |change| (change.tick - start, change.tempo_us)),
        )
    }

    /// A performance capture's tempos: the room of `len` ticks at `at` plays
    /// at `heard` (`(ticks from at, tempo)`, in order from 0), with a section
    /// marker only where the tempo changes, on a bar line or not (decision
    /// 15). With `give_back` what follows the room keeps its tempo, else the
    /// last one heard carries on to the next section marker. A room at tick 0,
    /// which holds no marker, sets the first tempo. Call after the room was
    /// inserted, so no marker is inside it.
    pub(crate) fn fill_room(&mut self, at: i32, len: i32, heard: &[(i32, i32)], give_back: bool) {
        let after = give_back.then(|| (len, self.tempo_at(at + len)));
        let mut tempo = self.tempo_at(at);
        let mut placed = Vec::new();
        for &(offset, tempo_us) in heard.iter().chain(&after) {
            if tempo_us == tempo {
                continue;
            }
            tempo = tempo_us;
            let tick = at + offset;
            if tick <= 0 {
                self.first = tempo_us;
            } else {
                placed.push(TempoChange { tick, tempo_us });
            }
        }
        *self = TempoMap::from_saved(self.first, self.changes.iter().copied().chain(placed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::time::PPQN;

    const BAR: i32 = PPQN * 4;
    const T120: i32 = 500_000;
    const T60: i32 = 1_000_000;

    fn map(changes: &[(i32, i32)]) -> TempoMap {
        TempoMap::from_saved(
            T120,
            changes
                .iter()
                .map(|&(tick, tempo_us)| TempoChange { tick, tempo_us }),
        )
    }

    fn ticks(map: &TempoMap) -> Vec<i32> {
        map.changes().iter().map(|change| change.tick).collect()
    }

    #[test]
    fn one_section_has_its_tempo_everywhere() {
        let map = TempoMap::new(T120);
        assert!(map.changes().is_empty());
        assert_eq!(map.tempo_at(-100), T120);
        assert_eq!(map.tempo_at(100 * BAR), T120);
        assert_eq!(map.section_start(5 * BAR), 0);
        assert_eq!(map.section_end(5 * BAR), None);
    }

    #[test]
    fn a_change_holds_from_its_tick_until_the_next() {
        let map = map(&[(4 * BAR, T60), (8 * BAR, 750_000)]);
        assert_eq!(map.tempo_at(4 * BAR - 1), T120);
        assert_eq!(map.tempo_at(4 * BAR), T60);
        assert_eq!(map.tempo_at(8 * BAR - 1), T60);
        assert_eq!(map.tempo_at(8 * BAR), 750_000);
        assert_eq!(map.section_start(6 * BAR), 4 * BAR);
        assert_eq!(map.section_end(6 * BAR), Some(8 * BAR));
        assert_eq!(map.section_start(4 * BAR - 1), 0);
        assert_eq!(map.section_end(4 * BAR - 1), Some(4 * BAR));
    }

    #[test]
    fn saved_changes_are_held_to_the_rules() {
        let map = map(&[(8 * BAR, T60), (0, T60), (4 * BAR, T60), (4 * BAR, 750_000)]);
        assert_eq!(ticks(&map), [4 * BAR, 8 * BAR]);
        assert_eq!(map.tempo_at(4 * BAR), 750_000, "the later one wins");
    }

    #[test]
    fn adding_a_change_keeps_the_tempo_there() {
        let mut map = map(&[(4 * BAR, T60)]);
        assert!(map.add_change(8 * BAR));
        assert_eq!(map.tempo_at(8 * BAR), T60);
        assert!(map.add_change(2 * BAR));
        assert_eq!(map.tempo_at(2 * BAR), T120);
        assert!(!map.add_change(4 * BAR), "one there already");
        assert!(!map.add_change(0), "the first section owns tick 0");
        assert_eq!(ticks(&map), [2 * BAR, 4 * BAR, 8 * BAR]);
        map.remove_change(4 * BAR);
        assert_eq!(ticks(&map), [2 * BAR, 8 * BAR]);
        assert_eq!(map.tempo_at(4 * BAR), T120, "part of the one before");
    }

    /// A drag keeps the marker's tempo and never takes it onto or past
    /// another one, or bar 1 (decision 3).
    #[test]
    fn a_move_stays_between_its_neighbours() {
        let three = [(4 * BAR, T60), (8 * BAR, 750_000), (12 * BAR, T60)];
        let mut moved = map(&three);
        moved.change(8 * BAR, SectionChange::Move(6 * BAR));
        assert_eq!(
            moved,
            map(&[(4 * BAR, T60), (6 * BAR, 750_000), (12 * BAR, T60)])
        );
        for to in [4 * BAR, 3 * BAR, 12 * BAR, 20 * BAR] {
            let mut held = map(&three);
            held.change(8 * BAR, SectionChange::Move(to));
            assert_eq!(held, map(&three), "to {to}");
        }
        let mut first = map(&three);
        first.change(4 * BAR, SectionChange::Move(0));
        first.change(5 * BAR, SectionChange::Move(6 * BAR));
        first.change(5 * BAR, SectionChange::Remove);
        assert_eq!(first, map(&three), "bar 1, and no marker there");
        first.change(4 * BAR, SectionChange::Remove);
        assert_eq!(first.tempo_at(4 * BAR), T120, "part of the one before");
    }

    #[test]
    fn the_room_to_move_is_the_bar_lines_between_the_neighbours() {
        let meter = Meter::FOUR_FOUR;
        let map = map(&[(4 * BAR, T60), (8 * BAR + 100, T60), (9 * BAR, T60)]);
        assert_eq!(map.move_room(4 * BAR, meter), Some((BAR, 8 * BAR)));
        // Off the bar lines since a meter change, with none between its
        // neighbours but the one before it.
        assert_eq!(
            map.move_room(8 * BAR + 100, meter),
            Some((5 * BAR, 8 * BAR))
        );
        assert_eq!(map.move_room(9 * BAR, meter), Some((9 * BAR, i32::MAX)));
        assert_eq!(map.move_room(BAR, meter), None);
        let tight = TempoMap::from_saved(
            T120,
            [BAR, BAR + 100, BAR + 200].map(|tick| TempoChange {
                tick,
                tempo_us: T60,
            }),
        );
        assert_eq!(
            tight.move_room(BAR + 100, meter),
            Some((BAR + 100, BAR + 100)),
            "no bar line between"
        );
    }

    #[test]
    fn removing_selects_the_one_before_else_after() {
        let map = map(&[(4 * BAR, T60), (8 * BAR, T60)]);
        assert_eq!(map.selected_after_removing(8 * BAR), Some(4 * BAR));
        assert_eq!(map.selected_after_removing(4 * BAR), Some(8 * BAR));
        assert_eq!(map.selected_after_removing(BAR), None);
    }

    #[test]
    fn setting_a_section_tempo_sets_only_that_section() {
        let mut map = map(&[(4 * BAR, T60)]);
        map.set_section_tempo(4 * BAR, 750_000);
        assert_eq!(map.tempo_at(5 * BAR), 750_000);
        assert_eq!(map.first(), T120);
        map.set_section_tempo(0, T60);
        assert_eq!(map.first(), T60);
        map.set_section_tempo(2 * BAR, 1);
        assert_eq!(map.first(), T60, "no section starts there");
        assert_eq!(ticks(&map), [4 * BAR]);
        assert_eq!(map.tempo_at(4 * BAR), 750_000);
    }

    #[test]
    fn time_runs_at_each_sections_tempo() {
        let map = map(&[(BAR, T60)]);
        // A bar at 120 BPM is 2 s, one at 60 BPM 4 s.
        assert_eq!(map.nanos_between(0, BAR), 2_000_000_000);
        assert_eq!(map.nanos_between(BAR, 2 * BAR), 4_000_000_000);
        assert_eq!(map.nanos_between(0, 2 * BAR), 6_000_000_000);
        assert_eq!(map.nanos_between(BAR / 2, BAR + BAR / 2), 3_000_000_000);
        assert_eq!(map.nanos_between(2 * BAR, BAR), 0);
    }

    #[test]
    fn time_edits_carry_the_changes() {
        let mut map = map(&[(4 * BAR, T60), (8 * BAR, 750_000)]);
        map.insert_time(4 * BAR, 2 * BAR);
        assert_eq!(ticks(&map), [6 * BAR, 10 * BAR]);
        map.delete_time(4 * BAR, 6 * BAR);
        assert_eq!(ticks(&map), [4 * BAR, 8 * BAR], "an insert undone");
        map.delete_time(3 * BAR, 5 * BAR);
        assert_eq!(
            ticks(&map),
            [3 * BAR, 6 * BAR],
            "the one inside, at the cut"
        );
        assert_eq!(map.tempo_at(3 * BAR), T60);
        map.delete_time(0, 6 * BAR);
        assert!(map.changes().is_empty(), "the first section has no marker");
        assert_eq!(
            map.first(),
            750_000,
            "one reaching tick 0 opens the project"
        );
    }

    /// What follows a cut keeps its tempo; a section deleted whole goes.
    #[test]
    fn a_cut_keeps_only_the_section_running_on_past_it() {
        let three = [(4 * BAR, T60), (6 * BAR, 750_000), (8 * BAR, 600_000)];

        let mut cut = map(&three);
        cut.delete_time(3 * BAR, 7 * BAR);
        assert_eq!(cut, map(&[(3 * BAR, 750_000), (4 * BAR, 600_000)]));

        let mut whole = map(&three);
        whole.delete_time(4 * BAR, 8 * BAR);
        assert_eq!(whole, map(&[(4 * BAR, 600_000)]));

        let mut from_the_start = map(&three);
        from_the_start.delete_time(0, 7 * BAR);
        assert_eq!(from_the_start.first(), 750_000);
        assert_eq!(ticks(&from_the_start), [BAR]);
    }

    #[test]
    fn duplicate_time_copies_the_changes_in_the_span() {
        let mut map = map(&[(4 * BAR, T60), (6 * BAR, 750_000)]);
        // Duplicating bars 4–8 after themselves: the room first, then the copy.
        map.insert_time(8 * BAR, 4 * BAR);
        map.copy_span(4 * BAR, 8 * BAR);
        assert_eq!(ticks(&map), [4 * BAR, 6 * BAR, 8 * BAR, 10 * BAR]);
        assert_eq!(map.tempo_at(8 * BAR), T60);
        assert_eq!(map.tempo_at(10 * BAR), 750_000);
        assert_eq!(map.tempo_at(12 * BAR), 750_000, "what follows as it was");
    }

    #[test]
    fn a_copy_landing_in_another_tempo_opens_at_its_sources() {
        // Bar 1 at 120, the rest at 60: a copy of bars 1–2 opens at 120 and
        // goes back to 60 a bar in, as they do.
        let mut map = map(&[(BAR, T60)]);
        map.insert_time(2 * BAR, 2 * BAR);
        map.copy_span(0, 2 * BAR);
        assert_eq!(ticks(&map), [BAR, 2 * BAR, 3 * BAR]);
        assert_eq!(map.tempo_at(2 * BAR), T120);
        assert_eq!(map.tempo_at(4 * BAR), T60, "what follows as it was");
    }

    #[test]
    fn the_tempos_heard_start_with_the_one_in_effect() {
        let map = map(&[(4 * BAR, T60), (8 * BAR, 750_000)]);
        let heard = |start, end| map.tempos_heard(start, end).collect::<Vec<_>>();
        assert_eq!(heard(BAR, 4 * BAR), [(0, T120)], "the end is not heard");
        assert_eq!(heard(4 * BAR, 5 * BAR), [(0, T60)]);
        assert_eq!(
            heard(3 * BAR, 9 * BAR),
            [(0, T120), (BAR, T60), (5 * BAR, 750_000)]
        );
    }

    #[test]
    fn a_filled_room_changes_tempo_only_where_heard_and_gives_it_back() {
        let mut map = map(&[]);
        map.fill_room(
            4 * BAR,
            2 * BAR,
            &[(0, T120), (PPQN, T60), (2 * PPQN, T60), (BAR, 750_000)],
            true,
        );
        assert_eq!(ticks(&map), [4 * BAR + PPQN, 5 * BAR, 6 * BAR]);
        assert_eq!(map.tempo_at(5 * BAR), 750_000);
        assert_eq!(map.tempo_at(6 * BAR), T120, "what follows as it was");
    }

    #[test]
    fn a_filled_room_not_given_back_plays_on_to_the_next_marker() {
        let mut map = map(&[(8 * BAR, 750_000)]);
        map.fill_room(4 * BAR, 2 * BAR, &[(0, T60)], false);
        assert_eq!(ticks(&map), [4 * BAR, 8 * BAR]);
        assert_eq!(map.tempo_at(7 * BAR), T60);
        assert_eq!(map.tempo_at(8 * BAR), 750_000);
    }

    #[test]
    fn a_filled_room_at_the_tempo_there_places_nothing() {
        let mut map = map(&[(8 * BAR, T60)]);
        let before = map.clone();
        map.fill_room(4 * BAR, 2 * BAR, &[(0, T120)], true);
        assert_eq!(map, before);
    }

    #[test]
    fn a_room_filled_at_a_section_marker_leaves_the_moved_marker() {
        let mut map = map(&[(4 * BAR, T60)]);
        map.insert_time(4 * BAR, BAR);
        map.fill_room(4 * BAR, BAR, &[(0, 750_000)], true);
        assert_eq!(ticks(&map), [4 * BAR, 5 * BAR]);
        assert_eq!(map.tempo_at(5 * BAR), T60);
    }

    #[test]
    fn a_room_filled_at_bar_one_sets_the_first_tempo() {
        let mut map = map(&[]);
        map.fill_room(0, BAR, &[(0, T60)], true);
        assert_eq!(map.first(), T60);
        assert_eq!(ticks(&map), [BAR]);
        assert_eq!(map.tempo_at(BAR), T120, "what follows as it was");
    }
}
