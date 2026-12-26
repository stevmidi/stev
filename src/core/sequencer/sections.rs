//! Tempo sections on the `Sequencer` (`740-tempo-sections.md`): which clips
//! a section holds, and its only clip, the section's tempo reference. Every
//! rule that `220-capture-without-pending-view.md` gave the project's only
//! clip reads a section's only clip through here: the stopped `/`'s exact
//! window, the loop on the clip, Enter's fit and `⌥=`/`⌥-`. With no section
//! markers the project is one section, so these are the old rules exactly.

use crate::models::clip::Clip;
use crate::models::tempo_map::TempoMap;

use super::Sequencer;

impl Sequencer {
    /// The clips whose start lies in the section holding `tick`, on every
    /// track, with their track's index (decision 6), with the sections of
    /// `map`: the sequencer's own, or one being planned.
    pub(crate) fn clips_in_section(
        &self,
        map: &TempoMap,
        tick: i32,
    ) -> impl Iterator<Item = (usize, &Clip)> {
        let start = map.section_start(tick);
        let end = map.section_end(tick);
        self.tracks()
            .iter()
            .enumerate()
            .flat_map(|(idx, track)| track.clips().iter().map(move |clip| (idx, clip)))
            .filter(move |(_, clip)| {
                clip.start_tick() >= start && end.is_none_or(|end| clip.start_tick() < end)
            })
    }

    /// The only clip of the section holding `tick`, with its track's index;
    /// `None` with none or more than one.
    pub(crate) fn section_sole_clip(&self, tick: i32) -> Option<(usize, &Clip)> {
        self.sole_clip_in(self.tempo_map(), tick)
    }

    /// [`section_sole_clip`](Self::section_sole_clip) with `map`'s sections.
    fn sole_clip_in(&self, map: &TempoMap, tick: i32) -> Option<(usize, &Clip)> {
        let mut clips = self.clips_in_section(map, tick);
        let only = clips.next()?;
        clips.next().is_none().then_some(only)
    }

    /// Whether the section of `map` holding `tick` has no clip.
    pub(crate) fn is_section_empty(&self, map: &TempoMap, tick: i32) -> bool {
        self.clips_in_section(map, tick).next().is_none()
    }

    /// The tempo map a stopped take starting at `start` leaves, `None` when
    /// it is the one there is: the take's own section placed
    /// ([`place_take_section`](Self::place_take_section)), and the finished
    /// ones around it folded
    /// ([`fold_finished_sections`](Self::fold_finished_sections)). Nothing
    /// sounds different for either (`740-tempo-sections.md` decisions 13 and
    /// 14).
    pub(crate) fn take_section_map(&self, start: i32) -> Option<TempoMap> {
        let mut map = self.tempo_map().clone();
        self.place_take_section(&mut map, start);
        self.fold_finished_sections(&mut map, start);
        (map != *self.tempo_map()).then_some(map)
    }

    /// Starts a tempo section in `map` for a stopped take at `start`, so the
    /// take is its section's only clip and gets everything a project's first
    /// clip does (decision 13). A section marker goes on the bar line at or
    /// before `start` (none on bar 1), at the tempo already there; if a clip
    /// in the old section starts after the take, a second marker on the bar
    /// line at or before that clip keeps the old tempo for it. Neither
    /// changes what is heard until the take's tempo is set.
    ///
    /// Places nothing when the take is already the only clip of its section,
    /// nor when it can't have a section of its own: another clip on any
    /// track plays between its bar line and `start` (one running on past the
    /// marker would play across two tempos once the take is fitted), a
    /// section marker does (a captured performance's can be off the bar
    /// lines, decision 15), or less than a bar would be left before the next
    /// clip's bar or the next section marker.
    fn place_take_section(&self, map: &mut TempoMap, start: i32) {
        if self.is_section_empty(map, start) {
            return;
        }
        let meter = self.meter();
        let bar = meter.bar_line_at_or_before(start).max(0);
        let shared = map.section_start(start) > bar
            || self
                .tracks()
                .iter()
                .flat_map(|track| track.clips())
                .any(|clip| clip.start_tick() <= start && clip.end_tick() > bar);
        if shared {
            return;
        }
        let restore = self
            .clips_in_section(map, start)
            .map(|(_, clip)| clip.start_tick())
            .filter(|&other| other > start)
            .min()
            .map(|next| meter.bar_line_at_or_before(next));
        let end = restore.or(map.section_end(start));
        if end.is_some_and(|end| end - start < meter.bar_ticks()) {
            return;
        }
        if let Some(restore) = restore {
            map.add_change(restore);
        }
        map.add_change(bar);
    }

    /// Folds each finished section of `map` that repeats the tempo before it
    /// into the section before (decision 14): its only clip is whole bars
    /// (`Clip::is_whole_bars`), so Enter has nothing left to fit and the
    /// section has done its job. Kept: a section whose neighbour before has
    /// an only clip still to be fitted, which would stop being an only clip,
    /// and the markers at both ends of the section holding `take`, where the
    /// take about to land is shaped.
    fn fold_finished_sections(&self, map: &mut TempoMap, take: i32) {
        let meter = self.meter();
        let own = (map.section_start(take), map.section_end(take));
        for change in map.changes().to_vec() {
            let before = change.tick - 1;
            if change.tick == own.0
                || Some(change.tick) == own.1
                || map.tempo_at(before) != change.tempo_us
            {
                continue;
            }
            let finished = self
                .sole_clip_in(map, change.tick)
                .is_some_and(|(_, clip)| clip.is_whole_bars(meter));
            let unfitted_before = self
                .sole_clip_in(map, before)
                .is_some_and(|(_, clip)| !clip.is_whole_bars(meter));
            if finished && !unfitted_before {
                map.remove_change(change.tick);
            }
        }
    }

    /// Whether `clip` is the only clip of its section: the section's tempo
    /// reference.
    pub(crate) fn is_alone_in_its_section(&self, clip: &Clip) -> bool {
        self.section_sole_clip(clip.start_tick())
            .is_some_and(|(_, only)| only.id() == clip.id())
    }
}

#[cfg(test)]
mod tests {
    use crate::core::sequencer::test_support::{
        clip_at, sections_of, set_sections, test_sequencer,
    };
    use crate::core::time::Meter;

    const BAR: i32 = Meter::FOUR_FOUR.bar_ticks();

    #[test]
    fn a_section_counts_the_clips_starting_in_it_on_every_track() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[0].add_clip(&clip_at(0, BAR));
        sequencer.tracks_mut()[1].add_clip(&clip_at(2 * BAR, BAR));
        let late = clip_at(4 * BAR, BAR);
        sequencer.tracks_mut()[0].add_clip(&late);

        assert_eq!(
            sequencer.clips_in_section(sequencer.tempo_map(), 0).count(),
            3,
            "one section"
        );
        assert!(sequencer.section_sole_clip(0).is_none());

        set_sections(&mut sequencer, &[(4 * BAR, 600_000)]);
        assert_eq!(
            sequencer
                .clips_in_section(sequencer.tempo_map(), BAR)
                .count(),
            2
        );
        let (track, only) = sequencer.section_sole_clip(5 * BAR).unwrap();
        assert_eq!((track, only.id()), (0, late.id()));
        assert!(sequencer.is_alone_in_its_section(&late));
        assert!(!sequencer.is_section_empty(sequencer.tempo_map(), 4 * BAR));
    }

    /// A take after every other clip gets one marker on its bar; between
    /// clips, a second on the next clip's bar keeps that clip's tempo; in an
    /// empty section, or sharing its bar, none (decision 13).
    #[test]
    fn a_stopped_take_starts_a_section_of_its_own() {
        let mut sequencer = test_sequencer();
        assert_eq!(sequencer.take_section_map(4 * BAR), None, "the first clip");

        sequencer.tracks_mut()[0].add_clip(&clip_at(0, 2 * BAR));
        let tempo = sequencer.tempo_map().first();
        let after = sequencer.take_section_map(4 * BAR).unwrap();
        assert_eq!(sections_of(&after), [(4 * BAR, tempo)]);
        assert_eq!(after.tempo_at(5 * BAR), tempo, "nothing heard yet");

        sequencer.tracks_mut()[1].add_clip(&clip_at(10 * BAR + 100, BAR));
        let after = sequencer.take_section_map(4 * BAR + 50).unwrap();
        assert_eq!(sections_of(&after), [(4 * BAR, tempo), (10 * BAR, tempo)]);

        assert_eq!(sequencer.take_section_map(10 * BAR + 200), None, "its bar");
        sequencer.tracks_mut()[2].add_clip(&clip_at(4 * BAR, BAR));
        assert_eq!(sequencer.take_section_map(4 * BAR + 50), None, "its bar");
    }

    /// A clip on another track that runs over the take's bar line shares its
    /// section: a marker there would leave that clip playing across two
    /// tempos once the take is fitted. One ending on the bar line doesn't.
    #[test]
    fn a_stopped_take_under_a_running_clip_starts_no_section() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[1].add_clip(&clip_at(2 * BAR, 5 * BAR));
        assert_eq!(sequencer.take_section_map(4 * BAR), None);
        assert_eq!(sequencer.take_section_map(6 * BAR + 50), None);
        assert!(sequencer.take_section_map(7 * BAR).is_some());
    }

    /// Regression (code review 2026-12-26): a section marker off the bar
    /// lines, between the take's bar line and the take, got a flag on that
    /// bar line which left the take in the section it was in. One less than
    /// a bar after the take leaves no room for a section either.
    #[test]
    fn a_stopped_take_by_a_marker_off_the_bar_lines_starts_no_section() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[0].add_clip(&clip_at(0, BAR));
        sequencer.tracks_mut()[0].add_clip(&clip_at(8 * BAR, BAR));
        set_sections(&mut sequencer, &[(4 * BAR + BAR / 4, 600_000)]);
        assert_eq!(sequencer.take_section_map(4 * BAR + BAR / 2), None);
        assert_eq!(sequencer.take_section_map(4 * BAR), None);
        assert!(sequencer.take_section_map(5 * BAR).is_some());
        assert!(sequencer.take_section_map(3 * BAR).is_some());
    }

    /// A run of whole-bar takes at one tempo ends up as one section, but
    /// for the newest take's (decision 14).
    #[test]
    fn finished_sections_at_the_same_tempo_fold_into_the_one_before() {
        let mut sequencer = test_sequencer();
        let tempo = sequencer.tempo_map().first();
        for start in [0, 4 * BAR, 8 * BAR] {
            sequencer.tracks_mut()[0].add_clip(&clip_at(start, 2 * BAR));
        }
        set_sections(&mut sequencer, &[(4 * BAR, tempo), (8 * BAR, tempo)]);
        let after = sequencer.take_section_map(12 * BAR).unwrap();
        assert_eq!(sections_of(&after), [(12 * BAR, tempo)]);
    }

    /// Another tempo, a take still to be fitted and an empty section each
    /// keep their marker, and so does a finished section after an unfitted
    /// only clip, which has to stay one.
    #[test]
    fn a_section_still_needed_is_not_folded() {
        let mut sequencer = test_sequencer();
        let tempo = sequencer.tempo_map().first();
        for (start, length) in [
            (0, 2 * BAR),
            (4 * BAR, 2 * BAR + 100),
            (8 * BAR, 2 * BAR),
            (12 * BAR, 2 * BAR),
        ] {
            sequencer.tracks_mut()[0].add_clip(&clip_at(start, length));
        }
        let kept = [
            (4 * BAR, tempo),
            (8 * BAR, tempo),
            (12 * BAR, tempo + 1000),
            (16 * BAR, tempo + 1000),
        ];
        set_sections(&mut sequencer, &kept);
        // The take lands in the empty section already there.
        assert_eq!(sequencer.take_section_map(20 * BAR), None);
        // Past an empty section it isn't in, which stays too.
        set_sections(&mut sequencer, &[(16 * BAR, tempo), (20 * BAR, tempo)]);
        assert_eq!(sequencer.take_section_map(20 * BAR), None);
    }

    /// The markers around the take stay, so it is still alone between them,
    /// and a take that shares its section doesn't become exact by a fold.
    #[test]
    fn a_fold_leaves_the_takes_own_section_alone() {
        let mut sequencer = test_sequencer();
        let tempo = sequencer.tempo_map().first();
        for start in [0, 2 * BAR, 8 * BAR] {
            sequencer.tracks_mut()[0].add_clip(&clip_at(start, 2 * BAR));
        }
        set_sections(&mut sequencer, &[(2 * BAR, tempo)]);
        let after = sequencer.take_section_map(5 * BAR).unwrap();
        assert_eq!(sections_of(&after), [(5 * BAR, tempo), (8 * BAR, tempo)]);
        assert!(sequencer.is_section_empty(&after, 5 * BAR));

        set_sections(&mut sequencer, &[(2 * BAR, tempo), (8 * BAR, tempo)]);
        let shared = sequencer.take_section_map(9 * BAR);
        assert_eq!(
            shared.as_ref().map(sections_of),
            Some(vec![(8 * BAR, tempo)])
        );
        assert!(!sequencer.is_section_empty(&shared.unwrap(), 9 * BAR));
    }
}
