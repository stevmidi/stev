//! `Display`'s clip / event shape lists — the render models reconciled against
//! `UiEvent`s (add / update / remove; select for events). The shapes are
//! [`ClipShape`] /
//! [`EventShape`].

use crate::view::display::kept_clip_views::KeptClipView;

use super::*;

impl Display {
    // --- State mutators/loaders ---
    /// Adds (or replaces) the clip's shape.
    pub(super) fn add_clip_shape(&mut self, clip: ClipMetadata) {
        self.remove_clip_shape(clip.track_idx, clip.clip_id);
        self.render.clip_shapes.push(ClipShape::from_metadata(clip));
    }

    /// Removes the shape for `(track_idx, clip_id)`, if present.
    pub(super) fn remove_clip_shape(&mut self, track_idx: usize, clip_id: Uuid) {
        if let Some(shape_idx) = self
            .render
            .clip_shapes
            .iter()
            .position(|shape| shape.matches(track_idx, clip_id))
        {
            self.render.clip_shapes.remove(shape_idx);
        }
    }

    /// Updates the clip's shape bounds / mute / thumbnail in place.
    pub(super) fn update_clip_shape(&mut self, clip: ClipMetadata) {
        if let Some(shape) = self
            .render
            .clip_shapes
            .iter_mut()
            .find(|shape| shape.matches(clip.track_idx, clip.clip_id))
        {
            shape.update_ticks(clip.start_tick, clip.end_tick);
            shape.set_muted(clip.muted);
            shape.update_note_thumbnails(clip.note_thumbnails);
        }
    }

    /// Replaces the lead clip's render data — the event shapes (reusing the
    /// list's allocation), the controller moves and the extent — from a fresh
    /// snapshot.
    pub(super) fn set_lead_clip_shapes(
        &mut self,
        events: Vec<EventMetadata>,
        controllers: ControllerMoves,
        extent: (i32, i32),
    ) {
        self.render.event_shapes.clear();
        self.render
            .event_shapes
            .extend(events.into_iter().map(EventShape::from_metadata));
        self.render.controller_moves = controllers;
        self.render.lead_clip_extent = extent;
    }

    /// Drops the lead clip's render data: no clip is shown.
    pub(super) fn clear_lead_clip_shapes(&mut self) {
        self.render.event_shapes.clear();
        self.render.controller_moves = ControllerMoves::default();
        self.render.lead_clip_extent = (0, 0);
    }

    /// Makes `clip_view` the lead clip the clip view shows (`ClipEntered`,
    /// `LeadClipChanged`): its timing, its event shapes (none with no clip —
    /// the pane then reads "No clip at the cursor") and its framing: home,
    /// then what was kept of its view when it was last left
    /// (`archive/750-clip-view-state.md`). With the clip view hidden, or for a take
    /// session's take, home alone: what is kept waits until the clip shows.
    pub(super) fn show_lead_clip(&mut self, clip_view: Option<ClipView>) {
        self.leave_clip_framing();
        let framed_clip = clip_view
            .as_ref()
            .map(|clip_view| clip_view.clip_id)
            .filter(|_| self.is_pane_visible(Pane::Clip) && self.take_session.is_none());
        self.lead_clip_time = clip_view.as_ref().map(ClipTimeAtomics::of);
        match clip_view {
            Some(clip_view) => self.set_lead_clip_shapes(
                clip_view.events,
                clip_view.controller_moves,
                clip_view.extent,
            ),
            None => self.clear_lead_clip_shapes(),
        }
        self.frame_clip_afresh();
        let kept = self.render.kept_clip_views.open(framed_clip);
        // A take goes into the clip that was on screen, so it is shown at
        // that clip's row height.
        if self.take_session.is_none() {
            self.render.clip_row_h = kept.row_h;
        }
        if framed_clip.is_some() {
            self.in_pane(Pane::Clip, |d| d.apply_kept_clip_view(kept));
        }
    }

    /// Keeps the open clip's zoom, row height and vertical scroll before the
    /// clip view shows something else or hides.
    fn leave_clip_framing(&mut self) {
        self.render.kept_clip_views.leave(KeptClipView {
            px_per_beat: self.render.clip_px_per_beat,
            row_h: self.render.clip_row_h,
            centre_row: self.render.clip_centre_row,
        });
    }

    /// Hides the clip panel, the open clip's view kept first: hidden, the
    /// view's fields belong to no clip.
    pub(in crate::view::display) fn hide_clip_panel(&mut self) {
        self.leave_clip_framing();
        self.render.clip_row_h = None;
        self.render.clip_panel.visible = false;
    }

    /// Puts the clip view at the home framing of the lead clip as it is now,
    /// dropping the user's zoom and scroll but not the row height: on opening a
    /// clip, after a crop (`UiEvent::ClipCropped`) and on `X` with no `Z` to step back from
    /// (`zoom_clip_back`). The event shapes must already be
    /// rebuilt.
    pub(super) fn frame_clip_afresh(&mut self) {
        self.reset_clip_zoom();
        self.in_pane(Pane::Clip, Self::frame_clip_home);
    }

    /// Sets the selected flag on the event's shape, if present.
    pub(super) fn set_event_shape_selected(&mut self, event_id: Uuid, selected: bool) {
        if let Some(shape) = self
            .render
            .event_shapes
            .iter_mut()
            .find(|shape| shape.matches(event_id))
        {
            shape.set_selected(selected);
        }
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use crate::{metadata::clip_metadata::ClipMetadata, view::display::clip_shape::ClipShape};

    fn metadata(muted: bool) -> ClipMetadata {
        ClipMetadata {
            track_idx: 0,
            clip_id: Uuid::new_v4(),
            start_tick: 0,
            end_tick: 960,
            note_thumbnails: Vec::new(),
            muted,
        }
    }

    #[test]
    fn shape_built_from_loaded_metadata_carries_the_muted_flag() {
        // Regression: a project reload rebuilds every clip shape via
        // `add_clip_shape`, which used to always start `is_muted: false`
        // regardless of the persisted value, so muted clips lost their
        // dimmed appearance until something else touched the shape.
        assert!(ClipShape::from_metadata(metadata(true)).is_muted());
        assert!(!ClipShape::from_metadata(metadata(false)).is_muted());
    }

    /// The track's thumbnail scale is derived from these spans, so a note
    /// edit must move them with the thumbnail.
    #[test]
    fn pitch_span_follows_the_thumbnail() {
        let mut shape = ClipShape::from_metadata(ClipMetadata {
            note_thumbnails: vec![(0.0, 0.5, 60), (0.5, 1.0, 48)],
            ..metadata(false)
        });
        assert_eq!(shape.pitch_span(), Some((48, 60)));
        shape.update_note_thumbnails(vec![(0.0, 0.5, 72)]);
        assert_eq!(shape.pitch_span(), Some((72, 72)));
        shape.update_note_thumbnails(Vec::new());
        assert_eq!(shape.pitch_span(), None);
    }
}
