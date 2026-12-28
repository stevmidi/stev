//! What the clip view remembers of each clip while Stev runs: the zoom, row
//! height and vertical scroll the user set, kept when the clip is left and
//! put back when it is opened again (`750-clip-view-state.md`). Never saved.

use std::collections::HashMap;

use uuid::Uuid;

/// What the user changed of a clip's view: `None` where it is still at home.
/// The horizontal scroll isn't kept, as the clip's cursor decides it.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub(super) struct KeptClipView {
    /// `RenderState::clip_px_per_beat`.
    pub(super) px_per_beat: Option<f32>,
    /// `RenderState::clip_row_h`.
    pub(super) row_h: Option<f32>,
    /// `RenderState::clip_centre_row`.
    pub(super) centre_row: Option<f32>,
}

/// The kept views by clip id, and which clip the view on screen belongs to.
#[derive(Default)]
pub(super) struct KeptClipViews {
    /// The views of the clips that aren't open. A clip deleted since keeps
    /// its entry, so an undo brings its view back with it.
    views: HashMap<Uuid, KeptClipView>,
    /// The clip whose view the clip view's fields hold: `None` with the clip
    /// view hidden, no clip open, or a take session's take on screen, so
    /// none of those is ever kept as some clip's view.
    open: Option<Uuid>,
}

impl KeptClipViews {
    /// `clip_id` is opened (`None` = nothing whose view is worth keeping):
    /// what was kept of it, its own again from here on.
    pub(super) fn open(&mut self, clip_id: Option<Uuid>) -> KeptClipView {
        self.open = clip_id;
        clip_id
            .and_then(|id| self.views.remove(&id))
            .unwrap_or_default()
    }

    /// The clip whose view is on screen, if any.
    pub(super) fn open_clip(&self) -> Option<Uuid> {
        self.open
    }

    /// The open clip, if any, is left with its view at `view`.
    pub(super) fn leave(&mut self, view: KeptClipView) {
        if let Some(clip_id) = self.open.take()
            && view != KeptClipView::default()
        {
            self.views.insert(clip_id, view);
        }
    }

    /// A crop frames `clip_id` afresh: forgets its zoom and scroll, but not
    /// its row height, which only the user changes.
    pub(super) fn crop(&mut self, clip_id: Uuid) {
        if let Some(view) = self.views.get_mut(&clip_id) {
            *view = KeptClipView {
                row_h: view.row_h,
                ..KeptClipView::default()
            };
        }
    }

    /// A retime of `clip_id` made every span `scale` times longer: its kept
    /// zoom shows the same notes across the same width.
    pub(super) fn retime(&mut self, clip_id: Uuid, scale: f64) {
        if let Some(px_per_beat) = self
            .views
            .get_mut(&clip_id)
            .and_then(|view| view.px_per_beat.as_mut())
        {
            *px_per_beat /= scale as f32;
        }
    }

    /// Forgets everything: another project.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{KeptClipView, KeptClipViews};

    const ZOOMED: KeptClipView = KeptClipView {
        px_per_beat: Some(200.0),
        row_h: None,
        centre_row: Some(60.0),
    };

    #[test]
    fn a_clip_gets_its_own_view_back() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut kept = KeptClipViews::default();
        assert_eq!(kept.open(Some(a)), KeptClipView::default());
        kept.leave(ZOOMED);
        assert_eq!(kept.open(Some(b)), KeptClipView::default());
        kept.leave(KeptClipView::default());
        assert_eq!(kept.open(Some(a)), ZOOMED);
    }

    #[test]
    fn a_view_taken_home_is_forgotten() {
        let a = Uuid::new_v4();
        let mut kept = KeptClipViews::default();
        kept.open(Some(a));
        kept.leave(ZOOMED);
        kept.open(Some(a));
        kept.leave(KeptClipView::default());
        assert_eq!(kept.open(Some(a)), KeptClipView::default());
    }

    /// Hiding the clip view resets its fields; the lead clip changing while
    /// it is hidden must not keep those as the old lead's view.
    #[test]
    fn a_lead_change_while_hidden_keeps_the_view() {
        let a = Uuid::new_v4();
        let mut kept = KeptClipViews::default();
        kept.open(Some(a));
        kept.leave(ZOOMED); // Hidden.
        kept.leave(KeptClipView::default()); // Another lead,
        kept.open(None);
        kept.leave(KeptClipView::default()); // and back.
        kept.open(None);
        kept.leave(KeptClipView::default()); // Shown again.
        assert_eq!(kept.open(Some(a)), ZOOMED);
    }

    #[test]
    fn a_crop_keeps_the_row_height_and_another_project_nothing() {
        let a = Uuid::new_v4();
        let mut kept = KeptClipViews::default();
        kept.open(Some(a));
        kept.leave(KeptClipView {
            row_h: Some(20.0),
            ..ZOOMED
        });
        kept.crop(a);
        assert_eq!(
            kept.open(Some(a)),
            KeptClipView {
                row_h: Some(20.0),
                ..KeptClipView::default()
            }
        );
        kept.leave(ZOOMED);
        kept.clear();
        assert_eq!(kept.open(Some(a)), KeptClipView::default());
    }

    #[test]
    fn a_retime_maps_the_kept_zoom_only() {
        let a = Uuid::new_v4();
        let mut kept = KeptClipViews::default();
        kept.open(Some(a));
        kept.leave(ZOOMED);
        kept.retime(a, 2.0);
        assert_eq!(
            kept.open(Some(a)),
            KeptClipView {
                px_per_beat: Some(100.0),
                ..ZOOMED
            }
        );
    }
}
