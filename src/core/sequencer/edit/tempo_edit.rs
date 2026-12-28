//! [`SetTempoEdit`]: a section's tempo as one undo step — typed into the
//! header's BPM field, dragged on its chip, or tapped (`T`). The section is
//! the live one: at the cursor while stopped, under the playhead while
//! running (`archive/740-tempo-sections.md` decision 8); with no section markers,
//! the project tempo. A drag or a tap burst sends a step per change; the
//! steps of one gesture merge into a single undo step
//! (`SequencerEdit::merge`). [`SetTempoMapEdit`]: a section marker placed,
//! moved or removed.

use crate::core::time::{clamp_tempo_us, round_tempo_us};
use crate::models::tempo_map::{SectionChange, TempoMap};

use super::{EditResult, Sequencer};

/// Which gesture a tempo step belongs to: consecutive steps of the same
/// gesture merge into one undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TempoGesture {
    /// A drag on the header's BPM chip, by the view's drag id.
    Drag(u64),
    /// A run of `T` taps, by its burst number (`TapTempo`).
    Taps(u64),
}

/// Sets one section's tempo.
pub(crate) struct SetTempoEdit {
    /// Where the section starts (0 for the first).
    section: i32,
    /// The tempo before, µs per quarter.
    before: i32,
    /// The tempo after, µs per quarter.
    after: i32,
    /// The gesture this step belongs to; `None` (a typed value) never merges.
    gesture: Option<TempoGesture>,
}

impl SetTempoEdit {
    /// Sets the tempo to `tempo_us`, clamped to the app's range and rounded
    /// to a hundredth of a BPM (`round_tempo_us`). `None` when that is the
    /// tempo already — no undo step for a change that changes nothing.
    pub(crate) fn new(
        sequencer: &Sequencer,
        tempo_us: i32,
        gesture: Option<TempoGesture>,
    ) -> Option<Self> {
        let section = sequencer.live_section_start();
        let before = sequencer.tempo_at(section);
        let after = round_tempo_us(clamp_tempo_us(tempo_us));
        (before != after).then_some(SetTempoEdit {
            section,
            before,
            after,
            gesture,
        })
    }

    /// Sets the new tempo.
    pub(crate) fn edit(&mut self, sequencer: &mut Sequencer) -> EditResult {
        sequencer.set_section_tempo(self.section, self.after);
        EditResult::TempoChanged
    }

    /// Puts the old one back.
    pub(crate) fn undo(&mut self, sequencer: &mut Sequencer) -> EditResult {
        sequencer.set_section_tempo(self.section, self.before);
        EditResult::TempoChanged
    }

    /// Whether `other` is a later step of this edit's gesture, on the same
    /// section.
    pub(crate) fn same_gesture(&self, other: &Self) -> bool {
        self.gesture.is_some() && self.gesture == other.gesture && self.section == other.section
    }

    /// Takes in `later`, a step of the same gesture. Steps are absolute, so
    /// the merged edit ends on `later`'s tempo.
    pub(crate) fn absorb(&mut self, later: &Self) {
        self.after = later.after;
    }

    /// Whether `later` puts the tempo back where this edit found it — the
    /// gesture then leaves no undo step.
    pub(crate) fn is_reverted_by(&self, later: &Self) -> bool {
        later.after == self.before
    }
}

/// Replaces the tempo map: a section marker placed (`S`,
/// `archive/740-tempo-sections.md` decision 2), or moved or removed in the marker
/// strip (decisions 3 and 9). The whole map before and after, as
/// `SetMarkerEdit` keeps the markers.
pub(crate) struct SetTempoMapEdit {
    /// The map before.
    before: TempoMap,
    /// The map after.
    after: TempoMap,
}

impl SetTempoMapEdit {
    /// `S`: a section marker on the bar line at or before the arranger
    /// cursor, at the tempo already in effect there, so nothing sounds
    /// different (decision 2). `None` on bar 1, which the first section
    /// owns, and where one already is, there or between the bar line and the
    /// cursor (a captured performance's can be, decision 15: one before it
    /// wouldn't touch the cursor's section): no undo step for it.
    pub(crate) fn at_cursor(sequencer: &Sequencer) -> Option<Self> {
        let cursor = sequencer.cursor_tick();
        let tick = sequencer.meter().bar_line_at_or_before(cursor);
        if sequencer.tempo_map().section_start(cursor) > tick {
            return None;
        }
        Self::changing(sequencer, |map| {
            map.add_change(tick);
        })
    }

    /// `change` to the section marker at `tick`, from the marker strip: a
    /// drag's drop or a `Delete`. `None` when that changes nothing (dropped
    /// where it was, no marker there, no room for the move).
    pub(crate) fn changed(sequencer: &Sequencer, tick: i32, change: SectionChange) -> Option<Self> {
        Self::changing(sequencer, |map| map.change(tick, change))
    }

    /// The edit `apply` makes to the map, `None` when it makes none.
    fn changing(sequencer: &Sequencer, apply: impl FnOnce(&mut TempoMap)) -> Option<Self> {
        let before = sequencer.tempo_map().clone();
        let mut after = before.clone();
        apply(&mut after);
        (before != after).then_some(SetTempoMapEdit { before, after })
    }

    /// Puts the new map in.
    pub(crate) fn edit(&mut self, sequencer: &mut Sequencer) -> EditResult {
        sequencer.set_tempo_map(self.after.clone());
        EditResult::TempoChanged
    }

    /// Puts the old one back.
    pub(crate) fn undo(&mut self, sequencer: &mut Sequencer) -> EditResult {
        sequencer.set_tempo_map(self.before.clone());
        EditResult::TempoChanged
    }
}

#[cfg(test)]
mod tests {
    use undo::Record;

    use crate::core::sequencer::test_support::{sections, set_sections, test_sequencer};
    use crate::core::sequencer::{Sequencer, SequencerEdit};
    use crate::core::time::{
        TEMPO_BPM_MAX, bpm_hundredths_to_tempo_us, bpm_to_tempo_us, tempo_us_to_bpm_hundredths,
    };

    use std::sync::atomic::Ordering;

    use crate::core::time::Meter;
    use crate::models::tempo_map::SectionChange;

    use super::{SetTempoEdit, SetTempoMapEdit, TempoGesture};

    /// Records a tempo step to `tempo_us` in `gesture`, if it changes anything.
    fn set(
        record: &mut Record<SequencerEdit>,
        sequencer: &mut Sequencer,
        tempo_us: i32,
        gesture: Option<TempoGesture>,
    ) {
        if let Some(edit) = SetTempoEdit::new(sequencer, tempo_us, gesture) {
            record.edit(sequencer, edit.into());
        }
    }

    #[test]
    fn typed_tempo_is_one_undo_step() {
        let mut sequencer = test_sequencer();
        let start = sequencer.tempo_us();
        let mut record = Record::new();

        set(&mut record, &mut sequencer, 400_000, None);
        assert_eq!(sequencer.tempo_us(), 400_000);
        record.undo(&mut sequencer);
        assert_eq!(sequencer.tempo_us(), start);
        record.redo(&mut sequencer);
        assert_eq!(sequencer.tempo_us(), 400_000);
    }

    #[test]
    fn unchanged_tempo_makes_no_step() {
        let sequencer = test_sequencer();
        assert!(SetTempoEdit::new(&sequencer, sequencer.tempo_us(), None).is_none());
    }

    #[test]
    fn tempo_is_clamped_to_the_app_range() {
        let mut sequencer = test_sequencer();
        let mut record = Record::new();
        set(&mut record, &mut sequencer, 1, None);
        assert_eq!(sequencer.tempo_us(), bpm_to_tempo_us(TEMPO_BPM_MAX));
    }

    /// A tapped tempo (any µs) lands on a hundredth of a BPM (issue #33).
    #[test]
    fn tempo_is_rounded_to_a_hundredth() {
        let mut sequencer = test_sequencer();
        let mut record = Record::new();
        set(&mut record, &mut sequencer, 511_308, None);
        let hundredths = tempo_us_to_bpm_hundredths(sequencer.tempo_us());
        assert_eq!(hundredths, 11_735);
        assert_eq!(sequencer.tempo_us(), bpm_hundredths_to_tempo_us(hundredths));
    }

    #[test]
    fn a_drag_is_one_undo_step() {
        let mut sequencer = test_sequencer();
        let start = sequencer.tempo_us();
        let mut record = Record::new();

        // 125, 150 and 160 BPM: exact hundredths, so they land as sent.
        for tempo_us in [480_000, 400_000, 375_000] {
            set(
                &mut record,
                &mut sequencer,
                tempo_us,
                Some(TempoGesture::Drag(3)),
            );
        }
        assert_eq!(record.len(), 1);
        record.undo(&mut sequencer);
        assert_eq!(sequencer.tempo_us(), start);
        record.redo(&mut sequencer);
        assert_eq!(sequencer.tempo_us(), 375_000);
    }

    /// A drag back to where it started (or Esc) leaves no undo step.
    #[test]
    fn a_drag_back_to_its_start_leaves_no_step() {
        let mut sequencer = test_sequencer();
        let start = sequencer.tempo_us();
        let mut record = Record::new();

        set(
            &mut record,
            &mut sequencer,
            490_000,
            Some(TempoGesture::Drag(1)),
        );
        set(
            &mut record,
            &mut sequencer,
            start,
            Some(TempoGesture::Drag(1)),
        );
        assert_eq!(record.len(), 0);
        assert_eq!(sequencer.tempo_us(), start);
    }

    #[test]
    fn separate_gestures_and_typed_values_do_not_merge() {
        let mut sequencer = test_sequencer();
        let mut record = Record::new();

        set(
            &mut record,
            &mut sequencer,
            490_000,
            Some(TempoGesture::Drag(1)),
        );
        set(
            &mut record,
            &mut sequencer,
            480_000,
            Some(TempoGesture::Drag(2)),
        );
        set(
            &mut record,
            &mut sequencer,
            470_000,
            Some(TempoGesture::Taps(1)),
        );
        set(
            &mut record,
            &mut sequencer,
            460_000,
            Some(TempoGesture::Taps(2)),
        );
        set(&mut record, &mut sequencer, 450_000, None);
        set(&mut record, &mut sequencer, 440_000, None);
        assert_eq!(record.len(), 6);
    }

    /// A drag id and a tap burst number never mistake each other.
    #[test]
    fn a_drag_and_a_tap_burst_with_the_same_number_do_not_merge() {
        let mut sequencer = test_sequencer();
        let mut record = Record::new();

        set(
            &mut record,
            &mut sequencer,
            490_000,
            Some(TempoGesture::Drag(0)),
        );
        set(
            &mut record,
            &mut sequencer,
            480_000,
            Some(TempoGesture::Taps(0)),
        );
        assert_eq!(record.len(), 2);
    }

    /// The bars of the test sequencer's 4/4.
    const BAR: i32 = Meter::FOUR_FOUR.bar_ticks();

    /// The test sequencer with a section from bar 5 at 100 BPM.
    fn with_a_section() -> Sequencer {
        let mut sequencer = test_sequencer();
        sequencer.set_tempo(500_000);
        set_sections(&mut sequencer, &[(4 * BAR, 600_000)]);
        sequencer
    }

    /// Stopped, the tempo set is the cursor's section's; running, the
    /// playhead's (`archive/740-tempo-sections.md` decision 8). The live tempo
    /// follows the same tick.
    #[test]
    fn a_tempo_is_set_on_the_live_section() {
        let mut sequencer = with_a_section();
        let mut record = Record::new();

        sequencer.cursor_tick.store(5 * BAR, Ordering::Relaxed);
        sequencer.publish_tempo();
        assert_eq!(sequencer.tempo_us(), 600_000, "the cursor's section");
        set(&mut record, &mut sequencer, 400_000, None);
        assert_eq!(sequencer.tempo_at(5 * BAR), 400_000);
        assert_eq!(sequencer.tempo_map().first(), 500_000);

        sequencer.running.store(true, Ordering::Relaxed);
        sequencer.playback_tick.store(BAR, Ordering::Relaxed);
        sequencer.publish_tempo();
        assert_eq!(sequencer.tempo_us(), 500_000, "the playhead's section");
        set(&mut record, &mut sequencer, 375_000, None);
        assert_eq!(sequencer.tempo_map().first(), 375_000);
        assert_eq!(sequencer.tempo_at(5 * BAR), 400_000);

        // An undo puts back the section it set, wherever the playhead is.
        sequencer.playback_tick.store(5 * BAR, Ordering::Relaxed);
        record.undo(&mut sequencer);
        assert_eq!(sequencer.tempo_map().first(), 500_000);
        assert_eq!(sequencer.tempo_at(5 * BAR), 400_000);
    }

    /// A drag that crosses into another section is two undo steps, one per
    /// section.
    #[test]
    fn a_gesture_merges_only_within_one_section() {
        let mut sequencer = with_a_section();
        let mut record = Record::new();
        let gesture = Some(TempoGesture::Drag(7));
        set(&mut record, &mut sequencer, 480_000, gesture);
        sequencer.cursor_tick.store(5 * BAR, Ordering::Relaxed);
        set(&mut record, &mut sequencer, 400_000, gesture);
        assert_eq!(record.len(), 2);
    }

    /// `S` places a section marker on the bar at or before the cursor, at
    /// the tempo there, one undo step; never on bar 1, nor twice
    /// (decision 2).
    #[test]
    fn s_starts_a_section_on_the_cursors_bar() {
        let mut sequencer = with_a_section();
        let mut record: Record<SequencerEdit> = Record::new();
        sequencer
            .cursor_tick
            .store(6 * BAR + 100, Ordering::Relaxed);

        let edit = SetTempoMapEdit::at_cursor(&sequencer).unwrap();
        record.edit(&mut sequencer, edit.into());
        assert_eq!(
            sections(&sequencer),
            [(4 * BAR, 600_000), (6 * BAR, 600_000)]
        );
        assert!(
            SetTempoMapEdit::at_cursor(&sequencer).is_none(),
            "one there"
        );

        record.undo(&mut sequencer);
        assert_eq!(sequencer.tempo_map().changes().len(), 1);

        sequencer.cursor_tick.store(BAR / 2, Ordering::Relaxed);
        assert!(
            SetTempoMapEdit::at_cursor(&sequencer).is_none(),
            "bar 1 is the first section's"
        );
    }

    /// Regression (code review 2026-12-26): with a marker off the bar lines
    /// before the cursor in its bar, `S` placed a second one before it.
    #[test]
    fn s_after_a_marker_in_the_cursors_bar_does_nothing() {
        let mut sequencer = with_a_section();
        set_sections(&mut sequencer, &[(6 * BAR + 960, 600_000)]);
        sequencer
            .cursor_tick
            .store(6 * BAR + 1920, Ordering::Relaxed);
        assert!(SetTempoMapEdit::at_cursor(&sequencer).is_none());
        sequencer
            .cursor_tick
            .store(6 * BAR + 100, Ordering::Relaxed);
        assert!(
            SetTempoMapEdit::at_cursor(&sequencer).is_some(),
            "before it, S starts the cursor's section"
        );
    }

    /// The strip's drag and `Delete` are one undo step each; a removed
    /// section plays at the tempo before it (decision 9).
    #[test]
    fn a_section_moved_or_removed_undoes_back() {
        let mut sequencer = with_a_section();
        let start = sections(&sequencer);
        for (change, after) in [
            (SectionChange::Move(6 * BAR), vec![(6 * BAR, 600_000)]),
            (SectionChange::Remove, vec![]),
        ] {
            let mut record: Record<SequencerEdit> = Record::new();
            let edit = SetTempoMapEdit::changed(&sequencer, 4 * BAR, change).unwrap();
            record.edit(&mut sequencer, edit.into());
            assert_eq!(sections(&sequencer), after);
            assert_eq!(sequencer.tempo_at(5 * BAR), 500_000);
            record.undo(&mut sequencer);
            assert_eq!(sections(&sequencer), start);
        }
        let same = SectionChange::Move(4 * BAR);
        assert!(SetTempoMapEdit::changed(&sequencer, 4 * BAR, same).is_none());
        assert!(SetTempoMapEdit::changed(&sequencer, BAR, SectionChange::Remove).is_none());
    }
}
