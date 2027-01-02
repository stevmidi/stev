//! The track drag: a track header dragged by its empty area (the name row
//! included) to another place among the tracks. A line between the lanes
//! marks where it would go; the release moves it there as one undo step
//! (`MoveTrackEdit`), `Esc` drops the drag. See `020-views-and-state.md`
//! § Track Header Drag.

use super::gestures::past_drag_threshold;
use super::*;
use crate::view::display::pointer_state::TrackDrag;

impl Display {
    /// Holds the header of `track_idx`, pressed at `(x, y)`, for a drag.
    pub(super) fn begin_track_drag(&mut self, track_idx: usize, x: f32, y: f32) {
        self.gesture.track_drag = Some(TrackDrag::new(track_idx, (x, y)));
    }

    /// Follows a held header to the pointer at `(x, y)`: past the latch, it
    /// aims at the gap between lanes nearest the pointer.
    pub(super) fn extend_track_drag(&mut self, x: f32, y: f32) {
        if self.gesture.track_drag.is_none() {
            return;
        }
        let gap = self.arranger_layout().gap_at(y);
        if let Some(drag) = &mut self.gesture.track_drag {
            let past = past_drag_threshold(drag.origin, (x, y), Self::DRAG_THRESHOLD_PX);
            drag.extend(gap, past);
        }
    }

    /// The release: moves the track to where the line was, if anywhere new.
    pub(super) fn finish_track_drag(&mut self) {
        if let Some(drag) = self.gesture.track_drag.take()
            && let Some(to) = drag.drop_position()
        {
            self.input_event_tx
                .send(InputEvent::MoveTrack {
                    from: drag.track_idx,
                    to,
                })
                .ok();
        }
    }

    /// `Esc` while a header is held drops the drag and nothing else: the
    /// keyboard stays with the headers. Returns whether it consumed `event`.
    pub(super) fn handle_track_drag_key(&mut self, event: &InputEvent) -> bool {
        matches!(
            event,
            InputEvent::KeyPressed {
                key: Key::Escape,
                ..
            }
        ) && self.gesture.track_drag.take().is_some()
    }
}
