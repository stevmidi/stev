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
    /// track, with their track's index (decision 6).
    pub(crate) fn clips_in_section(&self, tick: i32) -> impl Iterator<Item = (usize, &Clip)> {
        let map = self.tempo_map();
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
        let mut clips = self.clips_in_section(tick);
        let only = clips.next()?;
        clips.next().is_none().then_some(only)
    }

    /// Whether the section holding `tick` has no clip.
    pub(crate) fn is_section_empty(&self, tick: i32) -> bool {
        self.clips_in_section(tick).next().is_none()
    }

    /// The tempo map a stopped take starting at `start` leaves: the take
    /// starts a tempo section of its own, so it is its section's only clip
    /// and gets everything a project's first clip does (`740-tempo-sections.md`
    /// decision 13). A section marker goes on the bar line at or before
    /// `start` (none on bar 1), at the tempo already there; if a clip in the
    /// old section starts after the take, a second marker on the bar line at
    /// or before that clip keeps the old tempo for it. Neither changes what
    /// is heard until the take's tempo is set.
    ///
    /// `None` when there is nothing to place, the take already being the
    /// only clip of its section, and when the take can't have a section of
    /// its own: another clip starts in its bar, at or before `start`, or the
    /// next one starts in the same bar.
    pub(crate) fn take_section_map(&self, start: i32) -> Option<TempoMap> {
        if self.is_section_empty(start) {
            return None;
        }
        let meter = self.meter();
        let bar = meter.bar_line_at_or_before(start).max(0);
        let others: Vec<i32> = self
            .clips_in_section(start)
            .map(|(_, clip)| clip.start_tick())
            .collect();
        if others.iter().any(|&other| other >= bar && other <= start) {
            return None;
        }
        let restore = others
            .iter()
            .filter(|&&other| other > start)
            .min()
            .map(|&next| meter.bar_line_at_or_before(next));
        if restore.is_some_and(|restore| restore <= bar) {
            return None;
        }
        let mut map = self.tempo_map().clone();
        if let Some(restore) = restore {
            map.add_change(restore);
        }
        map.add_change(bar);
        Some(map)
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
    use crate::core::sequencer::test_support::{clip_at, test_sequencer};
    use crate::core::time::Meter;
    use crate::models::tempo_map::{TempoChange, TempoMap};

    const BAR: i32 = Meter::FOUR_FOUR.bar_ticks();

    #[test]
    fn a_section_counts_the_clips_starting_in_it_on_every_track() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[0].add_clip(&clip_at(0, BAR));
        sequencer.tracks_mut()[1].add_clip(&clip_at(2 * BAR, BAR));
        let late = clip_at(4 * BAR, BAR);
        sequencer.tracks_mut()[0].add_clip(&late);

        assert_eq!(sequencer.clips_in_section(0).count(), 3, "one section");
        assert!(sequencer.section_sole_clip(0).is_none());

        sequencer.set_tempo_map(TempoMap::from_saved(
            500_000,
            [TempoChange {
                tick: 4 * BAR,
                tempo_us: 600_000,
            }],
        ));
        assert_eq!(sequencer.clips_in_section(BAR).count(), 2);
        let (track, only) = sequencer.section_sole_clip(5 * BAR).unwrap();
        assert_eq!((track, only.id()), (0, late.id()));
        assert!(sequencer.is_alone_in_its_section(&late));
        assert!(!sequencer.is_section_empty(4 * BAR));
    }

    /// `(tick, tempo_us)` of each section marker in `map`.
    fn placed(map: &TempoMap) -> Vec<(i32, i32)> {
        map.changes()
            .iter()
            .map(|change| (change.tick, change.tempo_us))
            .collect()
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
        assert_eq!(placed(&after), [(4 * BAR, tempo)]);
        assert_eq!(after.tempo_at(5 * BAR), tempo, "nothing heard yet");

        sequencer.tracks_mut()[1].add_clip(&clip_at(10 * BAR + 100, BAR));
        let after = sequencer.take_section_map(4 * BAR + 50).unwrap();
        assert_eq!(placed(&after), [(4 * BAR, tempo), (10 * BAR, tempo)]);

        assert_eq!(sequencer.take_section_map(10 * BAR + 200), None, "its bar");
        sequencer.tracks_mut()[2].add_clip(&clip_at(4 * BAR, BAR));
        assert_eq!(sequencer.take_section_map(4 * BAR + 50), None, "its bar");
    }
}
