//! The arranger's overview strip (`590-arranger-overview.md`): the whole
//! arrangement in miniature above the timeline — every clip in its track
//! colour, one thin line per clip — on the timeline strip's background, with
//! the part on screen under a light translucent pane with a thin outline. No cursor or playhead (they only
//! distracted) and no loop band (the timeline's own is right under it). The
//! geometry is the pure `overview` module's; the drag that moves the view is
//! in `input/gestures.rs`.

use egui::{CornerRadius, Painter, Rect, Stroke, StrokeKind, pos2};

use crate::view::display::overview::{overview_line, overview_row, overview_split};

use super::*;

/// Opacity of a clip's line in the overview. The lines are thin strokes
/// (`overview_line`), so near full colour doesn't turn the strip into a
/// bright band as the filled rows at 0.8 did (2026-11-27).
const CLIP_ALPHA: f32 = 0.9;
/// Opacity of a muted clip's line.
const MUTED_CLIP_ALPHA: f32 = 0.3;
/// How much of its strength a clip's line keeps outside the view box, so
/// the part on screen stands out. Only the lines dim, never the background
/// (shading the whole strip outside the view was dropped 2026-11-29); 1.0
/// turns it off.
const OUTSIDE_DIM: f32 = 0.5;
/// Opacity of the view box's `fg_dim` fill: a light pane over the part on
/// screen, as FL Studio's playlist overview draws it.
const BOX_FILL_ALPHA: f32 = 0.12;
/// Width of the view box's outline: 2 physical pixels on Retina.
const BOX_BORDER_W: f32 = 1.0;
/// Opacity of the view box's `fg_dim` outline.
const BOX_BORDER_ALPHA: f32 = 0.5;
/// Corner radius of the view box: square, as FL's is.
const BOX_RADIUS: u8 = 0;
/// Gap between the strip's top (the pane's focus edge, `focus_edge_y`) and
/// the view box: the box's fill touching the edge read as one shape. The
/// groove's width, so the box sits evenly in the strip.
const BOX_INSET_TOP: f32 = GROOVE_W;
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
    /// pane, back to front: the background, the clips (dimmed outside the
    /// view box), the view box's pane and outline, and the groove to the
    /// timeline strip under it. The track column's corner to its left is the
    /// column's (`draw_arranger_backgrounds` fills it).
    pub(super) fn draw_overview(&self, painter: &Painter, rect: Rect) {
        let top = rect.min.y + self.track_area_top();
        let bottom = top + OVERVIEW_H;
        let left = self.content_origin_x();
        let map = self.overview_map();
        let strip = Rect::from_min_max(pos2(left, top), pos2(rect.max.x, bottom));
        let painter = painter.with_clip_rect(strip.intersect(painter.clip_rect()));
        painter.rect_filled(strip, CornerRadius::ZERO, theme::bg_timeline());

        // The view box's x span, held inside the strip, its edges on whole
        // pixels: the clips split at it, and it is drawn over them.
        let ppp = painter.pixels_per_point();
        let snap = |x: f32| (x * ppp).round() / ppp;
        let (view_start, view_end) = self.arranger_view_ticks();
        let (box_left, box_right) = map.view_box(view_start, view_end);
        let box_x = (snap(box_left), snap(box_right));

        // Clips, one row per track, their edges on whole pixels so rows and
        // neighbouring clips don't smear together, never under a pixel wide.
        // The parts outside the view box are dimmed (`OUTSIDE_DIM`).
        let track_count = self.track_count();
        let rows_top = top + ROWS_INSET_Y;
        let rows_h = OVERVIEW_H - 2.0 * ROWS_INSET_Y;
        for shape in &self.render.clip_shapes {
            let track_idx = shape.track_idx();
            if track_idx >= track_count {
                continue;
            }
            let (row_top, row_bottom) = overview_row(track_idx, track_count, rows_top, rows_h, ppp);
            let (line_top, line_bottom) = overview_line(row_top, row_bottom, ppp);
            let x0 = snap(map.x_of(shape.start_tick() as f32));
            let x1 = snap(map.x_of(shape.end_tick() as f32)).max(x0 + 1.0 / ppp);
            let alpha = if shape.is_muted() {
                MUTED_CLIP_ALPHA
            } else {
                CLIP_ALPHA
            };
            let color = self.track_color(track_idx);
            for (lo, hi, inside) in overview_split((x0, x1), box_x) {
                if lo >= hi {
                    continue;
                }
                let dim = if inside { 1.0 } else { OUTSIDE_DIM };
                painter.rect_filled(
                    Rect::from_min_max(pos2(lo, line_top), pos2(hi, line_bottom)),
                    CornerRadius::ZERO,
                    color.gamma_multiply(alpha * dim),
                );
            }
        }

        // The view box: a light translucent pane with a thin outline, over
        // the clips (FL Studio's playlist overview).
        // Inset from the strip's top, so its fill doesn't run into the
        // pane's focus edge right above it and read as one shape.
        let view_box = Rect::from_min_max(
            pos2(box_x.0, top + BOX_INSET_TOP),
            pos2(box_x.1, bottom - GROOVE_W),
        );
        painter.rect_filled(
            view_box,
            CornerRadius::same(BOX_RADIUS),
            theme::fg_dim().gamma_multiply(BOX_FILL_ALPHA),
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
