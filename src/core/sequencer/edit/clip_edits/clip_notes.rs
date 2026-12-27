//! The notes of several clips edited together: the part the marquee's
//! transpose and quantize share. Not an edit of its own.

use std::collections::HashSet;
use std::sync::Arc;

use uuid::Uuid;

use crate::models::clip::Clip;
use crate::models::event::Event;

use super::super::super::Sequencer;
use super::super::EditResult;
use super::metadata_for;

/// The clips an edit changes the notes of, with their events from before.
/// Each clip goes through [`Sequencer::edit_clip_events`], so a note moved
/// while it sounds is released. The clips' event selections, the marquee and
/// the transport are left alone.
pub(super) struct ClipNotesEditState {
    /// `(track, clip)` of every clip, found once at construction; redo
    /// trusts them, the undo stack being linear.
    targets: Vec<(usize, Uuid)>,
    /// Each target's event list before the last `edit_each()`, one per
    /// target in `targets` order (`None` for a clip gone), for `undo()`:
    /// shared with the clip until the edit writes it (`Clip::shared_events`).
    pre_events: Vec<Option<Arc<Vec<Event>>>>,
}

impl ClipNotesEditState {
    /// An edit of `targets`, each a clip and the track it is on.
    pub(super) fn new(targets: Vec<(usize, Uuid)>) -> Self {
        Self {
            targets,
            pre_events: Vec::new(),
        }
    }

    /// Snapshots each clip's events and runs `mutate_clip` on it. Returns
    /// [`EditResult::ClipNotesChanged`].
    pub(super) fn edit_each(
        &mut self,
        sequencer: &mut Sequencer,
        mutate_clip: impl Fn(&mut Clip),
    ) -> EditResult {
        self.pre_events = self
            .targets
            .iter()
            .map(|&(track_idx, id)| {
                sequencer.edit_clip_events(track_idx, id, |clip| {
                    let pre_events = Arc::clone(clip.shared_events());
                    mutate_clip(clip);
                    pre_events
                })
            })
            .collect();
        self.changed(sequencer)
    }

    /// Puts back each clip's events from before. Returns
    /// [`EditResult::ClipNotesChanged`].
    pub(super) fn undo(&mut self, sequencer: &mut Sequencer) -> EditResult {
        let pre_events = std::mem::take(&mut self.pre_events);
        for (&(track_idx, id), events) in self.targets.iter().zip(pre_events) {
            let Some(events) = events else {
                continue;
            };
            sequencer.edit_clip_events(track_idx, id, |clip| {
                clip.restore_shared_events(events);
            });
        }
        self.changed(sequencer)
    }

    /// `ClipNotesChanged` with every clip's metadata now, or `NoOp` with all
    /// of them gone.
    fn changed(&self, sequencer: &Sequencer) -> EditResult {
        let ids: Vec<Uuid> = self.targets.iter().map(|&(_, id)| id).collect();
        let clips = metadata_for(sequencer, &ids, &HashSet::new());
        if clips.is_empty() {
            return EditResult::NoOp;
        }
        EditResult::ClipNotesChanged { clips }
    }
}
