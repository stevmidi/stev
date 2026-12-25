//! The arrangement's tempo map (`740-tempo-sections.md`): the tempo the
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

use crate::core::time::ticks_to_nanos;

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
        self.changes.iter().any(|change| change.tick == tick)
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

    /// Delete time over `[start, end)`: the section markers inside go, and
    /// every one at or after `end` moves `end - start` earlier. A marker that
    /// lands on another one's tick, or on tick 0, makes way for it.
    pub(crate) fn delete_time(&mut self, start: i32, end: i32) {
        self.changes
            .retain(|change| change.tick < start || change.tick >= end);
        for change in &mut self.changes {
            if change.tick >= end {
                change.tick -= end - start;
            }
        }
        self.changes.retain(|change| change.tick > 0);
        self.changes.dedup_by_key(|change| change.tick);
    }

    /// Duplicate time's copy: the section markers in `[start, end)` placed
    /// again from `to` on, at the same distance from it as from `start`, and
    /// one at `to` when the tempo there isn't the one `start` plays at, so
    /// the copy plays as its source does (decision 10). Call after the room
    /// for the copy was inserted; what follows the copy keeps the tempo it
    /// had, the source's last.
    pub(crate) fn copy_span(&mut self, start: i32, end: i32, to: i32) {
        let opening = TempoChange {
            tick: to,
            tempo_us: self.tempo_at(start),
        };
        let copies: Vec<TempoChange> = (self.tempo_at(to) != opening.tempo_us)
            .then_some(opening)
            .into_iter()
            .chain(
                self.changes
                    .iter()
                    .filter(|change| change.tick >= start && change.tick < end)
                    .map(|change| TempoChange {
                        tick: change.tick - start + to,
                        tempo_us: change.tempo_us,
                    }),
            )
            .collect();
        let saved = self.changes.iter().copied().chain(copies);
        *self = TempoMap::from_saved(self.first, saved.collect::<Vec<_>>());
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
        assert_eq!(map, self::map(&[(4 * BAR, 750_000)]).with_first(T60));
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
        assert_eq!(ticks(&map), [6 * BAR], "the one inside goes");
        map.delete_time(0, 6 * BAR);
        assert!(map.changes().is_empty(), "one reaching tick 0 makes way");
    }

    #[test]
    fn duplicate_time_copies_the_changes_in_the_span() {
        let mut map = map(&[(4 * BAR, T60), (6 * BAR, 750_000)]);
        // Duplicating bars 4–8 after themselves: the room first, then the copy.
        map.insert_time(8 * BAR, 4 * BAR);
        map.copy_span(4 * BAR, 8 * BAR, 8 * BAR);
        assert_eq!(ticks(&map), [4 * BAR, 6 * BAR, 8 * BAR, 10 * BAR]);
        assert_eq!(map.tempo_at(8 * BAR), T60);
        assert_eq!(map.tempo_at(10 * BAR), 750_000);
        assert_eq!(map.tempo_at(12 * BAR), 750_000, "what follows as it was");
    }

    #[test]
    fn a_copy_landing_in_another_tempo_opens_at_its_sources() {
        // Bars 1–2 at 120, the rest at 60 from bar 2: a copy of bar 1 after
        // bar 2 opens at 120 and goes back to 60 after it.
        let mut map = map(&[(BAR, T60)]);
        map.insert_time(2 * BAR, BAR);
        map.copy_span(0, BAR, 2 * BAR);
        assert_eq!(ticks(&map), [BAR, 2 * BAR]);
        assert_eq!(map.tempo_at(2 * BAR), T120);
        assert_eq!(map.tempo_at(3 * BAR), T120, "no marker after it: a gap");
    }

    impl TempoMap {
        fn with_first(mut self, first: i32) -> Self {
            self.first = first;
            self
        }
    }
}
