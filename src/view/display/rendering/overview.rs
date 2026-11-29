//! The arranger's overview strip (`590-arranger-overview.md`): the whole
//! arrangement in miniature above the timeline — every clip in its track
//! colour — on the timeline strip's background, with the part on screen
//! outlined by a light grey rounded rectangle. No cursor or playhead (they only
//! distracted) and no loop band (the timeline's own is right under it). The
//! geometry is the pure `overview` module's; the drag that moves the view is
//! in `input/gestures.rs`.

use egui::{CornerRadius, Painter, Rect, Stroke, StrokeKind, pos2};

use crate::view::display::overview::overview_row;

use super::*;

/// Opacity of a clip's fill in the overview: the lanes' clip header strength
/// (`draw_clip_body`), so the miniature reads as the arranger from afar and
/// no louder (0.8 until 2026-11-27, when a full project turned the strip into
/// the brightest band on the screen).
const CLIP_ALPHA: f32 = 0.45;
/// Opacity of a muted clip's fill, the lanes' muted header strength.
const MUTED_CLIP_ALPHA: f32 = 0.2;
/// Width of the view box's outline: 4 physical pixels on Retina, so both
/// edges land crisp (1.25 left a blurred half pixel).
const BOX_BORDER_W: f32 = 2.0;
/// Opacity of the view box's `fg_dim` outline: full strength was easy to
/// find but dominated the strip; translucent, the clips under it show
/// through and it blends in.
const BOX_BORDER_ALPHA: f32 = 0.65;
/// Corner radius of the view box: a control you grab, rounded as the
/// controls are (the header chips 2, modals 3), where the clips and lanes are square.
const BOX_RADIUS: u8 = 3;
/// Width of the groove between the overview and the timeline strip.
const GROOVE_W: f32 = 1.0;
/// Gap above and below the clip rows, inside the strip.
const ROWS_INSET_Y: f32 = 2.0;

impl Display {
    /// The overview's tick ↔ x mapping for this frame: across the content
    /// area, over the fully zoomed-out view (`arranger_zoom_out_view_ticks`),
    /// as Ableton's: the strip doesn't rescale while the view zooms, only
    /// the box does, and at full zoom-out the box fills it. It changes only
    /// with the arrangement's length (and the window's width). Arranger pane
    /// only.
    pub(in crate::view::display) fn overview_map(&self) -> OverviewMap {
        OverviewMap::new(
            self.content_origin_x(),
            self.content_right_x(),
            self.arranger_zoom_out_view_ticks(),
        )
    }

    /// Paints the overview strip into the top `OVERVIEW_H` of the arranger
    /// pane, back to front: the background, the clips, the view box's
    /// outline, and the groove to the timeline strip under it. The track column's corner to its left is the column's
    /// (`draw_arranger_backgrounds` fills it).
    pub(super) fn draw_overview(&self, painter: &Painter, rect: Rect) {
        let top = rect.min.y + self.track_area_top();
        let bottom = top + OVERVIEW_H;
        let left = self.content_origin_x();
        let map = self.overview_map();
        let strip = Rect::from_min_max(pos2(left, top), pos2(rect.max.x, bottom));
        let painter = painter.with_clip_rect(strip.intersect(painter.clip_rect()));
        painter.rect_filled(strip, CornerRadius::ZERO, theme::bg_timeline());

        // Clips, one row per track, their edges on whole pixels so rows and
        // neighbouring clips don't smear together, never under a pixel wide.
        let ppp = painter.pixels_per_point();
        let snap = |x: f32| (x * ppp).round() / ppp;
        let track_count = self.track_count();
        let rows_top = top + ROWS_INSET_Y;
        let rows_h = OVERVIEW_H - 2.0 * ROWS_INSET_Y;
        for shape in &self.render.clip_shapes {
            let track_idx = shape.track_idx();
            if track_idx >= track_count {
                continue;
            }
            let (row_top, row_bottom) = overview_row(track_idx, track_count, rows_top, rows_h, ppp);
            let x0 = snap(map.x_of(shape.start_tick() as f32));
            let x1 = snap(map.x_of(shape.end_tick() as f32)).max(x0 + 1.0 / ppp);
            let alpha = if shape.is_muted() {
                MUTED_CLIP_ALPHA
            } else {
                CLIP_ALPHA
            };
            painter.rect_filled(
                Rect::from_min_max(pos2(x0, row_top), pos2(x1, row_bottom)),
                CornerRadius::ZERO,
                self.track_color(track_idx).gamma_multiply(alpha),
            );
        }

        // The view box: an outline only, nothing inside or outside it
        // changes colour. A light grey (`fg_dim`, at `BOX_BORDER_ALPHA`):
        // the darker greys were too soft to find at a glance (2026-11-29).
        // Held inside the strip.
        let (view_start, view_end) = self.arranger_view_ticks();
        let (box_left, box_right) = map.view_box(view_start, view_end);
        let view_box = Rect::from_min_max(
            pos2(box_left.round(), top),
            pos2(box_right.round(), bottom - GROOVE_W),
        );
        painter.rect_stroke(
            view_box,
            CornerRadius::same(BOX_RADIUS),
            Stroke::new(
                BOX_BORDER_W,
                theme::fg_dim().gamma_multiply(BOX_BORDER_ALPHA),
            ),
            StrokeKind::Inside,
        );

        // The groove between the overview and the timeline strip.
        painter.hline(
            left..=strip.max.x,
            bottom - GROOVE_W * 0.5,
            Stroke::new(GROOVE_W, grid_seam_color()),
        );
    }
}
