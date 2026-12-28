//! The arranger's overview strip (`archive/590-arranger-overview.md`): the whole
//! arrangement in miniature above the timeline — every clip a block in its
//! track colour, blended into the strip — with the part on screen told by
//! tone, not an outline: the strip's background lifted under it and its
//! clips stronger. No cursor or playhead (they only distracted) and no loop
//! band (the timeline's own is right under it). The geometry is the pure
//! `overview` module's; the drag that moves the view is in
//! `input/gestures.rs`.

use egui::{Color32, CornerRadius, Painter, Rect, Stroke, pos2};

use crate::view::display::overview::{
    overview_block_x, overview_block_y, overview_box_lift, overview_row, overview_split,
    overview_track_row,
};

use super::*;

/// How far a clip's block goes from the strip's background towards its
/// track colour inside the view box: opaque, so the blocks read as the
/// lanes' clips in miniature rather than bright strokes.
const CLIP_STRENGTH: f32 = 0.7;
/// The same outside the view box, so the part on screen stands out.
const OUTSIDE_CLIP_STRENGTH: f32 = 0.25;
/// A muted clip's strength, inside and outside the view box.
const MUTED_CLIP_STRENGTH: f32 = 0.2;
/// Gap between the strip's top (the pane's focus edge, `focus_edge_y`) and
/// the view box: the box touching the edge read as one shape. The
/// groove's width, so the box sits evenly in the strip.
const BOX_INSET_TOP: f32 = GROOVE_W;
/// Width of the groove between the overview and the timeline strip.
const GROOVE_W: f32 = 1.0;
/// Gap above and below the clip rows, inside the strip: the box's inset and
/// the groove's width, so the rows fill the lit field (2pt until
/// 2026-12-02, when the blocks needed the room).
const ROWS_INSET_Y: f32 = GROOVE_W;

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
    /// pane, back to front: the background, the view box's lifted field,
    /// the clips (weaker outside the box), and the groove to the timeline
    /// strip under it. The track column's corner to its left is the
    /// column's (`draw_arranger_backgrounds` fills it).
    pub(super) fn draw_overview(&self, painter: &Painter, rect: Rect) {
        let top = rect.min.y + self.track_area_top();
        let bottom = top + OVERVIEW_H;
        let left = self.content_origin_x();
        let map = self.overview_map();
        let strip = Rect::from_min_max(pos2(left, top), pos2(rect.max.x, bottom));
        let painter = painter.with_clip_rect(strip.intersect(painter.clip_rect()));
        let strip_bg = theme::bg_timeline();
        painter.rect_filled(strip, CornerRadius::ZERO, strip_bg);

        // The view box's x span, held inside the strip, its edges on whole
        // pixels: the clips split at it. Inset from the strip's top, so it
        // doesn't run into the pane's focus edge right above it. Lit fully
        // only while the pointer is on the strip or dragging it, and barely
        // when it fills the strip (`overview_box_lift`).
        let ppp = painter.pixels_per_point();
        let snap = |x: f32| (x * ppp).round() / ppp;
        let (view_start, view_end) = self.arranger_view_ticks();
        let (box_left, box_right) = map.view_box(view_start, view_end);
        let box_x = (snap(box_left), snap(box_right));
        let engaged = self.gesture.overview_hover || self.gesture.overview_drag.is_some();
        let lift = overview_box_lift(engaged, map.box_fills_strip((box_left, box_right)));
        let box_bg = shifted_rgb(strip_bg, lift);
        painter.rect_filled(
            Rect::from_min_max(
                pos2(box_x.0, top + BOX_INSET_TOP),
                pos2(box_x.1, bottom - GROOVE_W),
            ),
            CornerRadius::ZERO,
            box_bg,
        );

        // Clips: a row per track (neighbours sharing one past
        // `OVERVIEW_MAX_ROWS`), each a block on whole pixels so rows and
        // neighbouring clips don't smear together, never under a pixel
        // wide and a pixel short of its start, so back-to-back clips show a
        // seam (`overview_block_x`). Opaque, blended from the background
        // under each part. A track's block span and colour are worked out
        // once, not per clip.
        let track_count = self.track_count();
        let rows_top = top + ROWS_INSET_Y;
        let rows_h = OVERVIEW_H - 2.0 * ROWS_INSET_Y;
        let tracks: Vec<(f32, f32, Color32)> = (0..track_count)
            .map(|track_idx| {
                let (row, row_count) = overview_track_row(track_idx, track_count);
                let (row_top, row_bottom) = overview_row(row, row_count, rows_top, rows_h, ppp);
                let (block_top, block_bottom) = overview_block_y(row_top, row_bottom, ppp);
                (block_top, block_bottom, self.track_color(track_idx))
            })
            .collect();
        for shape in &self.render.clip_shapes {
            let Some(&(block_top, block_bottom, color)) = tracks.get(shape.track_idx()) else {
                continue;
            };
            let (x0, x1) = overview_block_x(
                snap(map.x_of(shape.start_tick() as f32)),
                snap(map.x_of(shape.end_tick() as f32)),
                ppp,
            );
            for (lo, hi, inside) in overview_split((x0, x1), box_x) {
                let bg = if inside { box_bg } else { strip_bg };
                painter.rect_filled(
                    Rect::from_min_max(pos2(lo, block_top), pos2(hi, block_bottom)),
                    CornerRadius::ZERO,
                    bg.lerp_to_gamma(color, clip_strength(shape.is_muted(), inside)),
                );
            }
        }

        // The groove between the overview and the timeline strip.
        painter.hline(
            left..=strip.max.x,
            bottom - GROOVE_W * 0.5,
            Stroke::new(GROOVE_W, grid_seam_color()),
        );
    }
}

/// How far a clip block goes from the background under it towards its
/// track colour: `MUTED_CLIP_STRENGTH` when muted, else `CLIP_STRENGTH`
/// inside the view box and `OUTSIDE_CLIP_STRENGTH` outside it.
fn clip_strength(muted: bool, inside: bool) -> f32 {
    if muted {
        MUTED_CLIP_STRENGTH
    } else if inside {
        CLIP_STRENGTH
    } else {
        OUTSIDE_CLIP_STRENGTH
    }
}
