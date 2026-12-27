//! The arranger's undoable quantize (`Q`): the notes starting in a range, on
//! its tracks, each clip on a grid of its own. See `070-quantization.md`.

use crate::core::input_event::TimeSelectionRect;

use super::super::super::Sequencer;
use super::super::EditResult;
use super::clip_notes::ClipNotesEditState;

// ---------------------------------------------------------------------------
// QuantizeRange
// ---------------------------------------------------------------------------

/// Why a range has nothing to quantize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuantizeRefusal {
    /// No note starts in it.
    NoNotes,
    /// Notes start in it, and none of them would move.
    OnGrid,
}

/// The notes that start inside a marquee, on its tracks, quantized clip by
/// clip (`Clip::quantize_played_in`): each clip votes its own grid over its
/// notes in the range, as its swing is its own. Whatever is selected in a
/// clip, and what its window hides, is left alone. The clip at the cursor is
/// quantized as a range over exactly that clip.
pub(crate) struct QuantizeRangeEdit {
    /// The range, in arrangement ticks.
    range: (i32, i32),
    /// The clips with a note in it that moves, and their events from before.
    state: ClipNotesEditState,
}

impl QuantizeRangeEdit {
    /// Builds the edit for `rect`, or says why there is nothing to do there.
    pub(crate) fn from_rect(
        sequencer: &Sequencer,
        rect: TimeSelectionRect,
    ) -> Result<Self, QuantizeRefusal> {
        let mut refusal = QuantizeRefusal::NoNotes;
        let targets: Vec<_> = sequencer
            .clip_ids_in(rect)
            .filter(|&(track_idx, id)| {
                sequencer.clip_on(track_idx, id).is_some_and(|clip| {
                    let notes = clip.note_ons_played_in(rect.start, rect.end);
                    if !notes.is_empty() {
                        refusal = QuantizeRefusal::OnGrid;
                    }
                    clip.would_quantize(&notes)
                })
            })
            .collect();
        if targets.is_empty() {
            return Err(refusal);
        }
        Ok(Self {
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
    use crate::core::sequencer::test_support::{
        clip_at, clip_notes, note_off, note_on, rect, test_sequencer,
    };
    use crate::models::clip::Clip;

    use super::*;

    /// `clip_at` with a short note at each of `ticks`, in event ticks.
    fn clip_with_notes(start_tick: i32, length: i32, ticks: &[i32]) -> Clip {
        let mut clip = clip_at(start_tick, length);
        for &tick in ticks {
            clip.add_event(note_on(tick));
            clip.add_event(note_off(tick + 50));
        }
        clip.sort_events_by_tick();
        clip
    }

    /// The event ticks of every note-on on `track_idx`, clip by clip.
    fn starts(sequencer: &Sequencer, track_idx: usize) -> Vec<Vec<i32>> {
        sequencer.tracks()[track_idx]
            .clips()
            .iter()
            .map(|clip| clip_notes(clip).iter().map(|&(tick, ..)| tick).collect())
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
    fn refuses_a_range_with_no_note_starting_in_it() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[0].add_clip(&clip_with_notes(0, 1920, &[100]));
        for empty in [
            rect(960, 1920, 0, 0),
            rect(0, 1920, 1, 1),
            rect(3840, 5760, 0, 0),
        ] {
            let refused = QuantizeRangeEdit::from_rect(&sequencer, empty).err();
            assert_eq!(refused, Some(QuantizeRefusal::NoNotes));
        }
    }

    /// Notes already on the grid are no edit, and a clip of them beside one
    /// that moves is left out of it.
    #[test]
    fn leaves_out_what_is_already_on_the_grid() {
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[0].add_clip(&clip_with_notes(0, 1920, &[0, 960]));
        let marquee = rect(0, 3840, 0, 0);
        let refused = QuantizeRangeEdit::from_rect(&sequencer, marquee).err();
        assert_eq!(refused, Some(QuantizeRefusal::OnGrid));

        sequencer.tracks_mut()[0].add_clip(&clip_with_notes(1920, 1920, &[100]));
        let mut edit = QuantizeRangeEdit::from_rect(&sequencer, marquee).unwrap();
        let EditResult::ClipNotesChanged { clips } = edit.edit(&mut sequencer) else {
            panic!("expected ClipNotesChanged");
        };
        assert_eq!(clips.len(), 1);
    }
}
