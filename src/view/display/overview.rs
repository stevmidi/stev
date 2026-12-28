//! The arranger overview's pure geometry (`archive/590-arranger-overview.md`): the
//! strip's height per pane, the span it maps across its width, the mapping
//! between ticks and strip x, the box around the view, the track rows, and
//! the drag's maths (where the view goes for a pointer, how far a vertical
//! move zooms). `rendering/overview.rs` draws it and `input/gestures.rs`
//! drives the drag; both read it through these, so drawing and hit-testing
//! can't drift.

use super::pointer_state::AxisFilter;
use crate::core::view_state::Pane;

/// Height of the arranger's overview strip, above its timeline strip. 18
/// at first; 24 since 2026-11-27, from the ruler's and the marker strip's
/// slack, so a project of nine tracks gets over 2px a row.
pub(super) const OVERVIEW_H: f32 = 24.0;

/// Pixels of vertical drag on the overview that double the zoom (down) or
/// halve it (up). Tuned by hand.
pub(super) const OVERVIEW_ZOOM_PX_PER_DOUBLING: f32 = 60.0;

/// The view box is never drawn narrower than this, so it can still be seen
/// and grabbed zoomed far in.
pub(super) const OVERVIEW_MIN_BOX_PX: f32 = 6.0;

/// How much of the pane's top the overview takes: `OVERVIEW_H` in the
/// arranger, nothing in the clip view (it has its home framing instead).
pub(super) fn overview_h(pane: Pane) -> f32 {
    match pane {
        Pane::Arranger => OVERVIEW_H,
        Pane::Clip => 0.0,
    }
}

/// The overview's mapping between ticks (fractional, since the view's edges
/// are) and strip x: `0 ..= span_end` across `left ..= left + width`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct OverviewMap {
    /// Strip x of tick 0.
    left: f32,
    /// The strip's width, never under a pixel.
    width: f32,
    /// The tick at the right edge, never under one.
    span_end: f32,
}

impl OverviewMap {
    /// The map of `0 ..= span_end` across the strip from `left` to `right`.
    pub(super) fn new(left: f32, right: f32, span_end: f32) -> Self {
        Self {
            left,
            width: (right - left).max(1.0),
            span_end: span_end.max(1.0),
        }
    }

    /// The tick at the strip's right edge.
    pub(super) fn span_end(&self) -> f32 {
        self.span_end
    }

    /// Strip x of `tick`.
    pub(super) fn x_of(&self, tick: f32) -> f32 {
        self.left + tick / self.span_end * self.width
    }

    /// The tick under strip x `x`, unclamped: a pointer past either end maps
    /// past the span, and the scroll clamp decides what that means.
    pub(super) fn tick_at(&self, x: f32) -> f32 {
        (x - self.left) / self.width * self.span_end
    }

    /// How many ticks `dx` points along the strip cover: a sideways drag
    /// moves the view by this.
    pub(super) fn ticks_for_px(&self, dx: f32) -> f32 {
        dx / self.width * self.span_end
    }

    /// The view box's x span for the view `view_start ..= view_end` (ticks),
    /// widened about its centre to `OVERVIEW_MIN_BOX_PX` when narrower, and
    /// held inside the strip: a view held past the strip's end (the content
    /// under it got shorter, or a drag's preview carried it there) leaves the
    /// box at the end. Drawing and the press's hit test both use it.
    pub(super) fn view_box(&self, view_start: f32, view_end: f32) -> (f32, f32) {
        let (mut left, mut right) = (self.x_of(view_start), self.x_of(view_end));
        if right - left < OVERVIEW_MIN_BOX_PX {
            let centre = (left + right) * 0.5;
            let half = OVERVIEW_MIN_BOX_PX * 0.5;
            (left, right) = (centre - half, centre + half);
        }
        let strip_right = self.left + self.width;
        let left = left.max(self.left).min(strip_right - OVERVIEW_MIN_BOX_PX);
        (left, right.min(strip_right).max(left + OVERVIEW_MIN_BOX_PX))
    }

    /// Whether the view box `(box_left, box_right)` (as `view_box` gives
    /// it, maybe snapped to whole pixels) covers the whole strip, to within
    /// half a point: the whole arrangement is on screen.
    pub(super) fn box_fills_strip(&self, (box_left, box_right): (f32, f32)) -> bool {
        box_left <= self.left + 0.5 && box_right >= self.left + self.width - 0.5
    }
}

/// How many RGB steps the strip's background is lifted under the view box
/// while the pointer is on the strip or dragging it: the box is a lit field
/// of the strip, with no outline or translucent pane (2026-12-02; the
/// header well's 8 steps didn't read at a glance).
const OVERVIEW_BOX_LIFT_ENGAGED: i16 = 18;
/// The same with the pointer elsewhere: the box still reads, the clips
/// inside it stronger than those outside, without being the lightest
/// surface on screen (2026-12-03; 18 at rest stuck out).
const OVERVIEW_BOX_LIFT_REST: i16 = 10;
/// The same at rest when the box fills the strip: the whole arrangement is
/// on screen, the box says nothing, and a full-width lit bar is all that
/// would show.
const OVERVIEW_BOX_LIFT_FILLS: i16 = 3;

/// The view box's lift in RGB steps: `engaged` is the pointer over the
/// strip or a drag on it, `fills` the box covering the whole strip.
pub(super) fn overview_box_lift(engaged: bool, fills: bool) -> i16 {
    if engaged {
        OVERVIEW_BOX_LIFT_ENGAGED
    } else if fills {
        OVERVIEW_BOX_LIFT_FILLS
    } else {
        OVERVIEW_BOX_LIFT_REST
    }
}

/// Most rows the overview splits its strip into. More tracks than this share
/// rows (`overview_track_row`), so a clip's block stays at least ~3pt tall
/// in the strip's 22pt; one row per track left 8 tracks 2pt blocks that
/// read as hairlines, and growing the strip to fit them would grow it with
/// every track (2026-12-02).
pub(super) const OVERVIEW_MAX_ROWS: usize = 6;

/// The row `track_idx` of `track_count` is drawn in, and how many rows the
/// strip is split into: a row per track up to `OVERVIEW_MAX_ROWS`, beyond
/// that the tracks spread evenly over that many, neighbours sharing a row
/// in track order. The arranger right under the strip says which track a
/// clip is on; the strip only shows where the arrangement has material.
pub(super) fn overview_track_row(track_idx: usize, track_count: usize) -> (usize, usize) {
    let rows = track_count.clamp(1, OVERVIEW_MAX_ROWS);
    ((track_idx * rows / track_count.max(1)).min(rows - 1), rows)
}

/// The y span of row `row_idx` when the strip from `top`, `h` tall, is
/// split evenly into `row_count` rows (`overview_track_row`), its edges on
/// whole physical pixels (`ppp` per point) so neighbouring rows never smear
/// into each other through an anti-aliased edge (six rows in 22pt are
/// 7.3px each; some get seven pixels, some eight). Never under a pixel.
pub(super) fn overview_row(
    row_idx: usize,
    row_count: usize,
    top: f32,
    h: f32,
    ppp: f32,
) -> (f32, f32) {
    let row_h = h / row_count.max(1) as f32;
    let snap = |y: f32| (y * ppp).round() / ppp;
    let row_top = snap(top + row_idx as f32 * row_h);
    let row_bottom = snap(top + (row_idx + 1) as f32 * row_h);
    (row_top, row_bottom.max(row_top + 1.0 / ppp))
}

/// Thickest a clip's block in the overview gets, in points: with few tracks
/// the rows are tall, and the blocks stay bars rather than slabs.
pub(super) const OVERVIEW_BLOCK_MAX_H: f32 = 4.0;

/// The y span of a clip's block inside its row (`row_top ..= row_bottom`,
/// on whole physical pixels as `overview_row` gives it): the row less one
/// physical pixel, so neighbouring tracks are told apart by a hairline gap
/// rather than run together, at most `OVERVIEW_BLOCK_MAX_H` (rounded down,
/// so it is never passed), never under a pixel, centred in the row with any
/// odd pixel left below it. Counted in whole physical pixels (`ppp` per
/// point), so a fractional scale can't round it past the cap or off centre.
/// (Until 2026-12-02 the block was half the row, at most 2pt: a hairline
/// that didn't carry the track colours.)
pub(super) fn overview_block_y(row_top: f32, row_bottom: f32, ppp: f32) -> (f32, f32) {
    let row_top_px = (row_top * ppp).round() as i32;
    let row_px = ((row_bottom - row_top) * ppp).round() as i32;
    let max_px = ((OVERVIEW_BLOCK_MAX_H * ppp).floor() as i32).max(1);
    let h_px = (row_px - 1).clamp(1, max_px);
    let top_px = row_top_px + (row_px - h_px).max(0) / 2;
    (top_px as f32 / ppp, (top_px + h_px) as f32 / ppp)
}

/// A clip's block's x span from its ends `x0`, `x1` (screen x, on whole
/// physical pixels at `ppp` per point): at least a pixel wide, and one
/// pixel short of its start when it is two or more wide, so clips that
/// follow each other with no gap are told apart by a seam of the strip's
/// background, as the lanes show each clip's start. Every clip loses that
/// pixel, whether a neighbour ends there or not, so a clip draws the same
/// whatever is around it; a one-pixel clip keeps its pixel (2026-12-02;
/// before, back-to-back clips drew as one long block).
pub(super) fn overview_block_x(x0: f32, x1: f32, ppp: f32) -> (f32, f32) {
    let px = 1.0 / ppp;
    let x1 = x1.max(x0 + px);
    let wide = ((x1 - x0) * ppp).round() as i32 >= 2;
    (if wide { x0 + px } else { x0 }, x1)
}

/// A clip's block `x0 ..= x1` split at the view box `box_left ..= box_right`:
/// the part before it, the part inside it, the part after it, each with
/// whether it is inside. A part the clip doesn't reach is left out.
pub(super) fn overview_split(
    (x0, x1): (f32, f32),
    (box_left, box_right): (f32, f32),
) -> impl Iterator<Item = (f32, f32, bool)> {
    let inside_lo = x0.clamp(box_left, box_right);
    let inside_hi = x1.clamp(box_left, box_right);
    [
        (x0, x1.min(box_left), false),
        (inside_lo, inside_hi, true),
        (x0.max(box_right), x1, false),
    ]
    .into_iter()
    .filter(|&(lo, hi, _)| lo < hi)
}

/// The zoom factor for a vertical drag of `dy` points: down (positive) zooms
/// in, up zooms out, `OVERVIEW_ZOOM_PX_PER_DOUBLING` a doubling.
pub(super) fn overview_zoom_factor(dy: f32) -> f32 {
    (dy / OVERVIEW_ZOOM_PX_PER_DOUBLING).exp2()
}

/// Where across the view (`0.0` its left edge, `1.0` its right) a press at
/// `pointer_tick` grabs it: the pointer's own place inside the box, or the
/// middle for a press outside it, which centres the view on the pointer.
pub(super) fn overview_grab_frac(
    pointer_tick: f32,
    (view_start, view_end): (f32, f32),
    in_box: bool,
) -> f32 {
    if !in_box {
        return 0.5;
    }
    let view_ticks = view_end - view_start;
    if view_ticks <= 0.0 {
        return 0.5;
    }
    ((pointer_tick - view_start) / view_ticks).clamp(0.0, 1.0)
}

/// The view's left tick that keeps `grab_frac` of a `view_ticks`-wide view
/// under `pointer_tick`, before the scroll clamp.
pub(super) fn overview_view_start(pointer_tick: f32, grab_frac: f32, view_ticks: f32) -> f32 {
    pointer_tick - grab_frac * view_ticks
}

/// The view's left tick after a sideways drag of `step` ticks, for a
/// `view_ticks`-wide view at `view_start` on a strip ending at `span_end`,
/// before the scroll limit. A step left starts from the strip's end when the
/// view is held past it: the box is drawn at the end then, and measured from
/// the view itself the drag would move nothing until it was back on the strip.
pub(super) fn overview_panned_start(
    view_start: f32,
    step: f32,
    view_ticks: f32,
    span_end: f32,
) -> f32 {
    if step < 0.0 {
        view_start.min((span_end - view_ticks).max(0.0)) + step
    } else {
        view_start + step
    }
}

/// An overview drag in progress: `Some` from a press on the strip to the
/// release. Moves the arranger's view only (`archive/590-arranger-overview.md`).
/// Holds the (hidden) pointer and runs on raw motion, like the piano roll's
/// legend drag, so it keeps going past the window edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct OverviewDrag {
    /// The tick a vertical move zooms about: where the press grabbed the
    /// view, moved only by the pans the view actually made, so every zoom
    /// step pivots on the same point, also after one held at bar 1 or the
    /// scroll clamp moved the view under it.
    pub(super) anchor_tick: f32,
    /// Passes only the axis the hand leads with (`AxisFilter::one_axis`), so
    /// a pan never zooms and a zoom never pans.
    pub(super) axes: AxisFilter,
    /// The press's y, where the pointer comes back on release.
    pub(super) press_y: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_is_lit_fully_only_while_engaged() {
        assert_eq!(overview_box_lift(true, false), OVERVIEW_BOX_LIFT_ENGAGED);
        assert_eq!(overview_box_lift(true, true), OVERVIEW_BOX_LIFT_ENGAGED);
        assert_eq!(overview_box_lift(false, false), OVERVIEW_BOX_LIFT_REST);
        assert_eq!(overview_box_lift(false, true), OVERVIEW_BOX_LIFT_FILLS);
        const { assert!(OVERVIEW_BOX_LIFT_FILLS < OVERVIEW_BOX_LIFT_REST) };
        const { assert!(OVERVIEW_BOX_LIFT_REST < OVERVIEW_BOX_LIFT_ENGAGED) };
    }

    #[test]
    fn a_box_over_the_whole_span_fills_the_strip() {
        let map = OverviewMap::new(100.0, 1100.0, 10_000.0);
        assert!(map.box_fills_strip((100.4, 1099.6)));
        assert!(!map.box_fills_strip(map.view_box(0.0, 9_000.0)));
        assert!(!map.box_fills_strip(map.view_box(1_000.0, 10_000.0)));
    }

    #[test]
    fn only_the_arranger_has_an_overview() {
        assert_eq!(overview_h(Pane::Arranger), OVERVIEW_H);
        assert_eq!(overview_h(Pane::Clip), 0.0);
    }

    #[test]
    fn a_drag_left_moves_a_view_held_past_the_strips_end_at_once() {
        // On the strip: just the step, either way.
        assert_eq!(overview_panned_start(400.0, -50.0, 100.0, 1000.0), 350.0);
        assert_eq!(overview_panned_start(400.0, 50.0, 100.0, 1000.0), 450.0);
        // Held far past it: from the strip's end, where the box is drawn.
        assert_eq!(overview_panned_start(5000.0, -50.0, 100.0, 1000.0), 850.0);
        // A step right never pulls it back.
        assert_eq!(overview_panned_start(5000.0, 50.0, 100.0, 1000.0), 5050.0);
        // A view wider than the strip: from bar 1.
        assert_eq!(overview_panned_start(300.0, -50.0, 2000.0, 1000.0), -50.0);
    }

    #[test]
    fn box_reaches_both_ends_of_the_strip() {
        let map = OverviewMap::new(0.0, 1000.0, 10_000.0);
        assert_eq!(map.view_box(8000.0, 10_000.0), (800.0, 1000.0));
        assert_eq!(map.view_box(0.0, 2000.0), (0.0, 200.0));
    }

    #[test]
    fn the_full_zoom_out_fills_the_strip() {
        let map = OverviewMap::new(0.0, 1000.0, 10_000.0);
        assert_eq!(map.view_box(0.0, 10_000.0), (0.0, 1000.0));
    }

    #[test]
    fn empty_span_still_maps() {
        let map = OverviewMap::new(0.0, 1000.0, 0.0);
        assert!(map.x_of(5.0).is_finite());
    }

    #[test]
    fn map_round_trips() {
        let map = OverviewMap::new(100.0, 1100.0, 5000.0);
        assert_eq!(map.x_of(0.0), 100.0);
        assert_eq!(map.x_of(5000.0), 1100.0);
        assert_eq!(map.tick_at(600.0), 2500.0);
        for tick in [0.0, 123.0, 2500.0, 4999.0] {
            assert!((map.tick_at(map.x_of(tick)) - tick).abs() < 1e-3);
        }
    }

    #[test]
    fn map_survives_a_degenerate_strip() {
        let map = OverviewMap::new(100.0, 100.0, 0.0);
        assert!(map.x_of(10.0).is_finite());
        assert!(map.tick_at(150.0).is_finite());
    }

    #[test]
    fn a_strip_pixel_covers_its_share_of_the_span() {
        let map = OverviewMap::new(100.0, 1100.0, 5000.0);
        assert_eq!(map.ticks_for_px(10.0), 50.0);
        assert_eq!(map.ticks_for_px(-10.0), -50.0);
    }

    #[test]
    fn view_box_is_the_views_ticks() {
        let map = OverviewMap::new(0.0, 1000.0, 10_000.0);
        assert_eq!(map.view_box(2000.0, 4000.0), (200.0, 400.0));
    }

    #[test]
    fn view_box_stays_inside_the_strip() {
        let map = OverviewMap::new(0.0, 1000.0, 10_000.0);
        assert_eq!(map.view_box(9500.0, 12_000.0), (950.0, 1000.0));
        assert_eq!(map.view_box(20_000.0, 22_000.0), (994.0, 1000.0));
    }

    #[test]
    fn narrow_view_box_is_widened_about_its_centre() {
        let map = OverviewMap::new(0.0, 1000.0, 10_000.0);
        let (left, right) = map.view_box(5000.0, 5010.0);
        assert!((right - left - OVERVIEW_MIN_BOX_PX).abs() < 1e-4);
        assert!(((left + right) * 0.5 - 500.5).abs() < 1e-4);
    }

    #[test]
    fn rows_split_the_strip_evenly() {
        assert_eq!(overview_row(0, 2, 10.0, 18.0, 1.0), (10.0, 19.0));
        assert_eq!(overview_row(1, 2, 10.0, 18.0, 1.0), (19.0, 28.0));
    }

    #[test]
    fn rows_land_on_whole_pixels_and_tile_the_strip() {
        // Nine tracks in 20pt: 2.2pt a row, snapped to pixels at 1x and 2x.
        for ppp in [1.0, 2.0] {
            let mut prev_bottom = 2.0;
            for idx in 0..9 {
                let (top, bottom) = overview_row(idx, 9, 2.0, 20.0, ppp);
                assert_eq!(top * ppp, (top * ppp).round());
                assert_eq!(bottom * ppp, (bottom * ppp).round());
                assert_eq!(top, prev_bottom, "rows neither gap nor overlap");
                prev_bottom = bottom;
            }
            assert_eq!(prev_bottom, 22.0);
        }
    }

    #[test]
    fn rows_are_never_under_a_pixel() {
        let (top, bottom) = overview_row(40, 64, 0.0, 18.0, 1.0);
        assert!(bottom - top >= 1.0);
        let (top, bottom) = overview_row(40, 64, 0.0, 18.0, 2.0);
        assert!(bottom - top >= 0.5);
        assert_eq!(overview_row(0, 0, 0.0, 18.0, 1.0), (0.0, 18.0));
    }

    #[test]
    fn a_block_starts_a_pixel_late_so_neighbours_show_a_seam() {
        // Two clips back to back at 2x: the second's first pixel is left
        // empty, a seam between them.
        let first = overview_block_x(10.0, 20.0, 2.0);
        let second = overview_block_x(20.0, 30.0, 2.0);
        assert_eq!(first, (10.5, 20.0));
        assert_eq!(second, (20.5, 30.0));
        assert!(second.0 > first.1);
        // At 1x the seam is a whole point.
        assert_eq!(overview_block_x(10.0, 20.0, 1.0), (11.0, 20.0));
    }

    #[test]
    fn a_narrow_block_keeps_its_pixel() {
        // Two pixels wide: one is left.
        assert_eq!(overview_block_x(10.0, 11.0, 2.0), (10.5, 11.0));
        // One pixel wide, or narrower and widened to one: never cut.
        assert_eq!(overview_block_x(10.0, 10.5, 2.0), (10.0, 10.5));
        assert_eq!(overview_block_x(10.0, 10.0, 2.0), (10.0, 10.5));
    }

    #[test]
    fn up_to_the_cap_each_track_has_a_row_of_its_own() {
        for count in 1..=OVERVIEW_MAX_ROWS {
            for idx in 0..count {
                assert_eq!(overview_track_row(idx, count), (idx, count));
            }
        }
        // No tracks: one row, so the split never divides by zero.
        assert_eq!(overview_track_row(0, 0), (0, 1));
    }

    #[test]
    fn past_the_cap_neighbours_share_rows_in_order() {
        // Eight tracks over six rows: two pairs share, the rest alone.
        let rows: Vec<usize> = (0..8).map(|idx| overview_track_row(idx, 8).0).collect();
        assert_eq!(rows, vec![0, 0, 1, 2, 3, 3, 4, 5]);
        // Any count: every row used, in order, never past the last.
        for count in OVERVIEW_MAX_ROWS..=64 {
            let rows: Vec<usize> = (0..count)
                .map(|idx| {
                    let (row, row_count) = overview_track_row(idx, count);
                    assert_eq!(row_count, OVERVIEW_MAX_ROWS);
                    row
                })
                .collect();
            assert!(rows.windows(2).all(|pair| pair[1] - pair[0] <= 1));
            assert_eq!((rows[0], rows[count - 1]), (0, OVERVIEW_MAX_ROWS - 1));
        }
    }

    /// The point of the cap: with any number of tracks, a block in the
    /// strip's rows is at least 3pt on Retina.
    #[test]
    fn a_block_is_at_least_three_points_at_any_track_count() {
        for count in 1..=64 {
            for idx in 0..count {
                let (row, rows) = overview_track_row(idx, count);
                let (top, bottom) = overview_row(row, rows, 1.0, 22.0, 2.0);
                let (top, bottom) = overview_block_y(top, bottom, 2.0);
                assert!(bottom - top >= 3.0, "{count} tracks: {}", bottom - top);
            }
        }
    }

    #[test]
    fn a_block_is_its_row_less_a_pixel_on_whole_pixels() {
        // A 4pt row at 2x: 7px, the gap pixel below it.
        assert_eq!(overview_block_y(10.0, 14.0, 2.0), (10.0, 13.5));
        // A 5px row at 2x: 4px.
        assert_eq!(overview_block_y(10.0, 12.5, 2.0), (10.0, 12.0));
        // A 3px row at 1x: 2px.
        assert_eq!(overview_block_y(10.0, 13.0, 1.0), (10.0, 12.0));
    }

    #[test]
    fn a_fractional_scale_never_rounds_past_the_cap() {
        // At 1.1x the 4pt cap is 4.4px: the block gets 4px, not 5.
        let (top, bottom) = overview_block_y(0.0, 16.0, 1.1);
        assert!(bottom - top <= OVERVIEW_BLOCK_MAX_H);
        assert!(((bottom - top) * 1.1 - 4.0).abs() < 1e-4);
    }

    /// Regression: once a pixel outgrew the cap (below 0.5 points a pixel
    /// when it was 2pt), `f32::clamp` panicked on every frame.
    #[test]
    fn a_tiny_scale_draws_a_pixel_block_without_panicking() {
        let (top, bottom) = overview_block_y(0.0, 20.0, 0.2);
        assert!(((bottom - top) * 0.2 - 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_block_is_capped_and_never_under_a_pixel() {
        let (top, bottom) = overview_block_y(0.0, 20.0, 2.0);
        assert_eq!(bottom - top, OVERVIEW_BLOCK_MAX_H);
        let (top, bottom) = overview_block_y(5.0, 5.5, 2.0);
        assert_eq!(bottom - top, 0.5);
        assert_eq!(overview_block_y(5.0, 6.0, 1.0), (5.0, 6.0));
    }

    /// The parts of a split, for comparing.
    fn split(clip: (f32, f32)) -> Vec<(f32, f32, bool)> {
        overview_split(clip, (30.0, 60.0)).collect()
    }

    #[test]
    fn a_clip_across_the_box_splits_at_its_edges() {
        assert_eq!(
            split((10.0, 90.0)),
            vec![(10.0, 30.0, false), (30.0, 60.0, true), (60.0, 90.0, false)]
        );
    }

    #[test]
    fn a_clip_wholly_inside_or_outside_stays_whole() {
        assert_eq!(split((35.0, 50.0)), vec![(35.0, 50.0, true)]);
        assert_eq!(split((0.0, 20.0)), vec![(0.0, 20.0, false)]);
        assert_eq!(split((70.0, 80.0)), vec![(70.0, 80.0, false)]);
    }

    #[test]
    fn a_clip_over_one_edge_splits_in_two() {
        assert_eq!(
            split((20.0, 40.0)),
            vec![(20.0, 30.0, false), (30.0, 40.0, true)]
        );
    }

    #[test]
    fn zoom_factor_doubles_down_and_halves_up() {
        assert_eq!(overview_zoom_factor(0.0), 1.0);
        assert!((overview_zoom_factor(OVERVIEW_ZOOM_PX_PER_DOUBLING) - 2.0).abs() < 1e-6);
        assert!((overview_zoom_factor(-OVERVIEW_ZOOM_PX_PER_DOUBLING) - 0.5).abs() < 1e-6);
        let (down, up) = (overview_zoom_factor(17.0), overview_zoom_factor(-17.0));
        assert!((down * up - 1.0).abs() < 1e-6);
    }

    #[test]
    fn grab_inside_the_box_keeps_the_pointers_place() {
        assert_eq!(overview_grab_frac(1500.0, (1000.0, 3000.0), true), 0.25);
        // Inside a box widened past the view, held to the view's edges.
        assert_eq!(overview_grab_frac(900.0, (1000.0, 1010.0), true), 0.0);
        assert_eq!(overview_grab_frac(1200.0, (1000.0, 1010.0), true), 1.0);
    }

    #[test]
    fn grab_outside_the_box_centres_the_view() {
        assert_eq!(overview_grab_frac(9000.0, (1000.0, 3000.0), false), 0.5);
        assert_eq!(overview_grab_frac(1000.0, (1000.0, 1000.0), true), 0.5);
    }

    #[test]
    fn view_start_keeps_the_grab_under_the_pointer() {
        assert_eq!(overview_view_start(5000.0, 0.25, 2000.0), 4500.0);
        assert_eq!(overview_view_start(5000.0, 0.5, 2000.0), 4000.0);
    }
}
