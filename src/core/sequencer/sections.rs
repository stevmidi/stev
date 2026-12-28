//! Tempo sections on the `Sequencer` (`archive/740-tempo-sections.md`): which clips
//! a section holds, and its only clip, the section's tempo reference. Every
//! rule that `220-capture-without-pending-view.md` gave the project's only
//! clip reads a section's only clip through here: the stopped `/`'s exact
//! window, the loop on the clip, Enter's fit and `⌥=`/`⌥-`. With no section
//! markers the project is one section, so these are the old rules exactly.

use crate::models::clip::Clip;
use crate::models::tempo_map::TempoMap;

use super::Sequencer;

/// The section Enter gives a clip that shares one
/// ([`Sequencer::own_section`]).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OwnSection {
    /// The bar line it starts on.
    pub(crate) start: i32,
    /// The bar line it ends on, when another clip follows in the section it
    /// is taken from.
    pub(crate) next: Option<i32>,
    /// The tempo map with its markers placed, every tempo as it was.
    pub(crate) map: TempoMap,
}

impl Sequencer {
    /// The clips whose start lies in the section holding `tick`, on every
    /// track, with their track's index (decision 6).
    pub(crate) fn clips_in_section(&self, tick: i32) -> impl Iterator<Item = (usize, &Clip)> {
        let start = self.tempo_map().section_start(tick);
        let end = self.tempo_map().section_end(tick);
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

    /// The section markers that give `clip`, which shares its section, one of
    /// its own, placed on a copy of the tempo map, for Enter to fit (`archive/740-tempo-sections.md` decision 13): one
    /// on the bar line at or before its start (none on bar 1, nor where the
    /// section starts there already), and one on the bar line at or before
    /// the next clip to start in the section, on any track, which keeps the
    /// old tempo for it. Neither changes what is heard until the tempo is
    /// set.
    ///
    /// `None` when another clip on any track plays between that first bar
    /// line and the clip's start (one running on past the marker would play
    /// across two tempos), or a section marker lies there (a captured
    /// performance's can be off the bar lines, decision 15).
    pub(crate) fn own_section(&self, clip: &Clip) -> Option<OwnSection> {
        let meter = self.meter();
        let start = clip.start_tick();
        let bar = meter.bar_line_at_or_before(start).max(0);
        let shared = self.tempo_map().section_start(start) > bar
            || self
                .tracks()
                .iter()
                .flat_map(|track| track.clips())
                .any(|other| {
                    other.id() != clip.id() && other.start_tick() <= start && other.end_tick() > bar
                });
        if shared {
            return None;
        }
        let next = self
            .clips_in_section(start)
            .map(|(_, other)| other.start_tick())
            .filter(|&other| other > start)
            .min()
            .map(|next| meter.bar_line_at_or_before(next));
        let mut map = self.tempo_map().clone();
        map.add_change(bar);
        if let Some(next) = next {
            map.add_change(next);
        }
        Some(OwnSection {
            start: bar,
            next,
            map,
        })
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
    use crate::core::sequencer::Sequencer;
    use crate::core::sequencer::test_support::{clip_at, set_sections, test_sequencer};
    use crate::core::time::Meter;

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

        set_sections(&mut sequencer, &[(4 * BAR, 600_000)]);
        assert_eq!(sequencer.clips_in_section(BAR).count(), 2);
        let (track, only) = sequencer.section_sole_clip(5 * BAR).unwrap();
        assert_eq!((track, only.id()), (0, late.id()));
        assert!(sequencer.is_alone_in_its_section(&late));
        assert!(!sequencer.is_section_empty(4 * BAR));
    }

    /// The section markers there would be with one for a clip of a bar at
    /// `start` on track 0.
    fn markers_for(sequencer: &mut Sequencer, start: i32) -> Option<Vec<i32>> {
        let clip = clip_at(start, BAR);
        assert!(sequencer.tracks_mut()[0].add_clip(&clip));
        let own = sequencer.own_section(&clip);
        sequencer.tracks_mut()[0].remove_clip_by_id(clip.id());
        own.map(|own| own.map.changes().iter().map(|change| change.tick).collect())
    }

    /// A clip after every other one gets one marker on its bar; between
    /// clips, a second on the next clip's bar keeps that clip's tempo; on
    /// bar 1 only that one; sharing its bar, none (decision 13).
    #[test]
    fn a_clips_own_section_runs_from_its_bar_to_the_next_clips() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[1].add_clip(&clip_at(2 * BAR, BAR));
        assert_eq!(markers_for(&mut sequencer, 4 * BAR), Some(vec![4 * BAR]));
        assert_eq!(markers_for(&mut sequencer, 0), Some(vec![2 * BAR]));

        sequencer.tracks_mut()[1].add_clip(&clip_at(10 * BAR + 100, BAR));
        assert_eq!(
            markers_for(&mut sequencer, 4 * BAR + 50),
            Some(vec![4 * BAR, 10 * BAR])
        );
        assert_eq!(markers_for(&mut sequencer, 10 * BAR + 200), None);
        set_sections(&mut sequencer, &[(4 * BAR, 600_000)]);
        assert_eq!(
            markers_for(&mut sequencer, 4 * BAR),
            Some(vec![4 * BAR, 10 * BAR])
        );
    }

    /// A clip on another track that runs over the bar line shares it: a
    /// marker there would leave that clip playing across two tempos. One
    /// ending on the bar line doesn't.
    #[test]
    fn a_clip_under_a_running_one_gets_no_section() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[1].add_clip(&clip_at(2 * BAR, 5 * BAR));
        assert_eq!(markers_for(&mut sequencer, 4 * BAR), None);
        assert_eq!(markers_for(&mut sequencer, 6 * BAR + 50), None);
        assert!(markers_for(&mut sequencer, 7 * BAR).is_some());
    }

    /// Regression (code review 2026-12-26): a section marker off the bar
    /// lines, between the clip's bar line and the clip, got a flag on that
    /// bar line which left the clip in the section it was in.
    #[test]
    fn a_clip_after_a_marker_off_the_bar_lines_gets_no_section() {
        let mut sequencer = test_sequencer();
        set_sections(&mut sequencer, &[(4 * BAR + BAR / 4, 600_000)]);
        assert_eq!(markers_for(&mut sequencer, 4 * BAR + BAR / 2), None);
        assert!(markers_for(&mut sequencer, 5 * BAR).is_some());
    }
}
