//! The arranger's undoable quantize (`Q`): the notes starting in a range, on
//! its tracks, each clip on a grid of its own. See `070-quantization.md`.

use crate::core::input_event::TimeSelectionRect;

use super::super::super::Sequencer;
use super::super::EditResult;
use super::clip_notes::ClipNotesEditState;

// ---------------------------------------------------------------------------
// QuantizeRange
// ---------------------------------------------------------------------------

/// The notes that start inside a marquee, on its tracks, quantized clip by
/// clip (`Clip::quantize_played_in`): each clip votes its own grid over its
/// notes in the range, as its swing is its own. Whatever is selected in a
/// clip, and what its window hides, is left alone. The clip at the cursor is
/// quantized as a range over exactly that clip.
pub(crate) struct QuantizeRangeEdit {
    /// The range, in arrangement ticks.
    range: (i32, i32),
    /// The clips with a note starting in it, and their events from before.
    state: ClipNotesEditState,
}

impl QuantizeRangeEdit {
    /// Builds the edit for `rect`. `None` when no note starts in it.
    pub(crate) fn from_rect(sequencer: &Sequencer, rect: TimeSelectionRect) -> Option<Self> {
        let targets: Vec<_> = sequencer
            .clip_ids_in(rect)
            .filter(|&(track_idx, id)| {
                sequencer
                    .clip_on(track_idx, id)
                    .is_some_and(|clip| !clip.note_ons_played_in(rect.start, rect.end).is_empty())
            })
            .collect();
        (!targets.is_empty()).then(|| Self {
            range: (rect.start, rect.end),
            state: ClipNotesEditState::new(targets),
        })
    }

    /// Quantizes each clip's notes in the range.
    pub(in crate::core::sequencer::edit) fn edit(
        &mut self,
        sequencer: &mut Sequencer,
    ) -> EditResult {
        let (start, end) = self.range;
        self.state
            .edit_each(sequencer, |clip| clip.quantize_played_in(start, end))
    }

    /// Puts the notes back where they were.
    pub(in crate::core::sequencer::edit) fn undo(
        &mut self,
        sequencer: &mut Sequencer,
    ) -> EditResult {
        self.state.undo(sequencer)
    }
}

#[cfg(test)]
mod tests {
    use crate::core::sequencer::test_support::{clip_at, rect, test_sequencer};
    use crate::models::clip::Clip;
    use crate::models::event::{Event, EventType};

    use super::*;

    /// `clip_at` with a short note at each of `ticks`, in event ticks.
    fn clip_with_notes(start_tick: i32, length: i32, ticks: &[i32]) -> Clip {
        let mut clip = clip_at(start_tick, length);
        for &tick in ticks {
            clip.add_event(Event::new(tick, 0, vec![0x90, 60, 100]));
            clip.add_event(Event::new(tick + 50, 0, vec![0x80, 60, 0]));
        }
        clip.sort_events_by_tick();
        clip
    }

    /// The event ticks of every note-on on `track_idx`, clip by clip.
    fn starts(sequencer: &Sequencer, track_idx: usize) -> Vec<Vec<i32>> {
        sequencer.tracks()[track_idx]
            .clips()
            .iter()
            .map(|clip| {
                clip.events()
                    .iter()
                    .filter(|event| event.event_type() == Some(EventType::NoteOn))
                    .map(Event::tick)
                    .collect()
            })
            .collect()
    }

    /// Only notes starting inside the marquee move, in every clip it touches
    /// on its tracks, whole or in part; undo and redo take them together.
    #[test]
    fn moves_only_the_notes_starting_in_the_marquee() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[0].add_clip(&clip_with_notes(0, 1920, &[100, 1060]));
        sequencer.tracks_mut()[0].add_clip(&clip_with_notes(1920, 1920, &[100, 1060]));
        sequencer.tracks_mut()[1].add_clip(&clip_with_notes(960, 1920, &[100, 1060]));
        // Outside the marquee's tracks.
        sequencer.tracks_mut()[2].add_clip(&clip_with_notes(960, 1920, &[100]));
        let before: Vec<_> = (0..3).map(|track| starts(&sequencer, track)).collect();

        let mut edit = QuantizeRangeEdit::from_rect(&sequencer, rect(960, 2880, 0, 1)).unwrap();
        for _ in 0..2 {
            let EditResult::ClipNotesChanged { clips } = edit.edit(&mut sequencer) else {
                panic!("expected ClipNotesChanged");
            };
            assert_eq!(clips.len(), 3);
            let first = &starts(&sequencer, 0)[0];
            assert_eq!(first[0], 100, "before the marquee");
            assert_ne!(first[1], 1060);
            let second = &starts(&sequencer, 0)[1];
            assert_ne!(second[0], 100);
            assert_eq!(second[1], 1060, "after the marquee");
            let whole = &starts(&sequencer, 1)[0];
            assert!(whole[0] != 100 && whole[1] != 1060);
            assert_eq!(starts(&sequencer, 2), before[2]);

            edit.undo(&mut sequencer);
            for (track, before) in before.iter().enumerate() {
                assert_eq!(&starts(&sequencer, track), before);
            }
        }
    }

    /// The range is placed through a clip's window, wherever that starts, and
    /// what the window hides stays put.
    #[test]
    fn a_trimmed_clips_hidden_notes_stay_put() {
        let mut sequencer = test_sequencer();
        let mut clip = clip_with_notes(1920, 1920, &[100, 1060, 2020]);
        clip.region_mut().set_region(Some(960), Some(1920));
        sequencer.tracks_mut()[0].add_clip(&clip);

        let mut edit = QuantizeRangeEdit::from_rect(&sequencer, rect(0, 9600, 0, 0)).unwrap();
        edit.edit(&mut sequencer);

        let after = &starts(&sequencer, 0)[0];
        assert_eq!((after[0], after[2]), (100, 2020));
        assert_ne!(after[1], 1060);
    }

    #[test]
    fn is_none_with_no_note_starting_in_the_range() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[0].add_clip(&clip_with_notes(0, 1920, &[100]));
        for empty in [
            rect(960, 1920, 0, 0),
            rect(0, 1920, 1, 1),
            rect(3840, 5760, 0, 0),
        ] {
            assert!(QuantizeRangeEdit::from_rect(&sequencer, empty).is_none());
        }
    }
}
