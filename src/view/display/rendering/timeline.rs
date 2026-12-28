//! Painting the timeline strip above the lanes: the bar-number ruler, the
//! loop-region band (the clip view's window band in its place there) with
//! both bands' handle hit-tests, and the arranger time-selection markers. The `REGION_BAND_H`
//! constant is shared with the piano roll. See `030-ui-design.md`.

use egui::{Align2, Color32, CornerRadius, FontId, Painter, Rect, Shape, Stroke, pos2, vec2};

use crate::models::clip::ClipEdge;
use crate::view::display::grid::GridRole;
use crate::view::display::pointer_state::RegionHandle;

use super::markers::ink_span;
use super::*;

/// Height of the region band along the bottom of the timeline strip. Also the
/// baseline offset for the bar-number labels — they sit directly on top of the
/// band, so the two share this constant and can't drift into each other.
pub(super) const REGION_BAND_H: f32 = 10.0;

impl Display {
    /// The lines of `tiers`' finest tier on screen in the active pane, left
    /// to right: each one's tick and screen x.
    pub(super) fn visible_grid_lines(&self, tiers: GridTiers) -> impl Iterator<Item = (i32, f32)> {
        let scroll_x = self.render_scroll_x();
        let content_x = self.content_origin_x();
        let ppt = self.pixels_per_tick();
        let step_ticks = tiers.snap_ticks;
        let (first, count) = timeline_step_span(
            scroll_x,
            content_x,
            self.content_w(),
            ppt * step_ticks as f32,
        );
        let on_screen = content_x - 1.0..=self.content_right_x() + 1.0;
        (first..first + count)
            .map(move |i| {
                let x = grid_line_x(i, step_ticks, ppt, content_x, scroll_x);
                (i * step_ticks, x)
            })
            .filter(move |(_, x)| on_screen.contains(x))
    }

    /// Paints the bar-number ruler into `rect`.
    pub(super) fn draw_timeline(&self, painter: &Painter, rect: Rect) {
        /// Ruler bar-tick width, and the arranger's in-lane bar-line width.
        const BAR_STROKE_W: f32 = 1.0;
        let sw = rect.width();
        let area_top = rect.min.y + self.timeline_top();
        let area_bottom = rect.min.y + self.track_area_bottom();
        let strip_bottom = area_top + Self::TIMELINE_H;
        let content_x = self.content_origin_x();
        // Walk the finest visible tier; each line is styled by the coarsest
        // tier it sits on (`GridTiers::role_at`). See `grid.rs`.
        let tiers = self.grid_tiers();

        // The strip background covers the content area only — the corner to
        // the left of `content_x` belongs to the left-gutter panel in both
        // views: the arranger's track column (`draw_arranger_backgrounds`) or
        // the piano roll's legend + key columns (`draw_note_lane_backgrounds`),
        // each filled up from the strip top so the column reads as one panel
        // top to bottom. Both fills run before `draw_timeline`, so the strip
        // just stops short and lets the panel own the corner.
        let strip_left = content_x;
        painter.rect_filled(
            Rect::from_min_size(
                pos2(strip_left, area_top),
                vec2(rect.min.x + sw - strip_left, Self::TIMELINE_H),
            ),
            CornerRadius::ZERO,
            theme::bg_timeline(),
        );

        // Bar color: slightly brighter than grid_major
        let bar_color = shifted_rgb(theme::grid_major(), 26);

        // In-lane vertical grid strategy (see `030-ui-design.md` § Grid
        // Hierarchy). Lines are styled by **role** — the tier they sit on
        // (`GridTiers::role_at`) — never by rung or view, so a bar line looks
        // like a bar line at every zoom. The tiers themselves come from
        // `grid_tiers`, adaptive in every view (bar / beat / 8th / 16th
        // zooming in, every 2, 4, 8 … bars zooming out) — the piano roll's
        // surface in the clip views shows its sub-beats sooner
        // (`GridSurface`). The settings modal, drawn over either, changes
        // neither.
        //
        // Every tier is the *same* groove — `grid_seam_color()`, a few steps
        // darker than the canvas — at a falling opacity
        // (`GridTiers::line_strength`: bar 1.0 — 0.8 in the arranger, where
        // it crosses the full-strength lane seams and would otherwise tile the
        // view into a chessboard — beat 0.5, finest 0.28). One
        // hue, one polarity: the old beat / 16th tones were derived from
        // `grid_major` and sat *lighter* than the lane while bars sat darker,
        // so the eye read two competing grids, and in the near-black themes
        // the 16ths came out the brightest lines on screen. Translucency also
        // lets a line blend with whatever it crosses — the selected-track
        // accent tint, the piano roll's key rows. The ruler ticks hanging off
        // the strip are graduated by height rather than colour: in the clip
        // view a separate surface in the crisp `bar_color` / `grid_major`, in
        // the arranger the groove of the line they lead into.
        let groove = grid_seam_color();
        let crosses_track_seams = self.active_pane() == Pane::Arranger;
        // The spans each in-lane line covers. In the arranger, the marker
        // strip under the ruler, so the flags sit on the grid and the ruler's
        // ticks run on into it (`draw_marker_strip`), and the lanes from
        // under the performance lane, whose keys mark the beats there
        // (`draw_performance_lane_row`); in the clip view, everything under
        // the strip.
        let arranger_spans;
        let clip_spans;
        let line_spans: &[(f32, f32)] = if crosses_track_seams {
            arranger_spans = [
                self.marker_strip_span(rect),
                (rect.min.y + self.arranger_layout().lanes_top, area_bottom),
            ];
            &arranger_spans
        } else {
            clip_spans = [(strip_bottom, area_bottom)];
            &clip_spans
        };
        let line_color =
            |role: GridRole| groove.gamma_multiply(tiers.line_strength(role, crosses_track_seams));
        // The piano roll's grid usually has three vertical tiers
        // (bar/beat/16th) under its bars, so its bar line carries more weight
        // than the arranger's: 2px there, 1px in the arranger. Same groove
        // tone, width scaled to the job.
        let in_lane_bar_w = if self.active_pane() == Pane::Clip {
            2.0
        } else {
            BAR_STROKE_W
        };

        let tl_font = FontId::proportional(theme::FONT_SIZE_TL);
        // A numbered bar's tick runs up beside its number to the top of the
        // digits, so the line and its number read as one mark (`|12`); a bar
        // left unnumbered zoomed out keeps the band-high tick, so a long
        // tick means "this bar has a number". The labels sit on the band's
        // top edge (`LEFT_BOTTOM`), so one digit's ink places them all.
        let label_baseline = strip_bottom - REGION_BAND_H;
        let digit = painter.layout_no_wrap("1".to_owned(), tl_font.clone(), theme::fg_dim());
        let labelled_tick_top = labelled_tick_top(
            label_baseline,
            digit.size().y,
            ink_span(&digit).0,
            painter.pixels_per_point(),
        );
        let ticks_per_bar = self.meter().bar_ticks();
        // Where the ruler counts bar 1 from: the arrangement's start in the
        // arranger, the lead clip's window start in the clip view, so a clip
        // reads 1… however far into the free-running capture clock its event
        // space sits. The committed window (or the one a released band drag
        // is committing), not a live drag's preview: the numbers are the
        // frame the handle is dragged against.
        let label_origin = if self.active_pane() == Pane::Clip {
            self.gesture
                .window_edge_commit
                .map_or_else(|| self.region_bounds_for_render(), |commit| commit.after)
                .0
        } else {
            0
        };

        for (tick, x) in self.visible_grid_lines(tiers) {
            // Each line: the in-lane line down into the clip area, then its
            // ruler tick hanging off the strip. The bar tick spans the full
            // region band (`REGION_BAND_H`) so its top meets the bar-number
            // baseline, reading as one graduation-and-label unit; the beat
            // tick is half that; the snap tick shortest of the three, but a
            // real graduation, not a near-dot — `grid_major` like the beat
            // tick, height carrying the hierarchy. Beat lines are the bar
            // groove at beat strength (or the snap strength when nothing
            // finer sits under them).
            let role = tiers.role_at(tick);
            let (lane_w, tick_h, tick_color) = match role {
                GridRole::Bar => (in_lane_bar_w, REGION_BAND_H, bar_color),
                GridRole::Beat => (1.0_f32, REGION_BAND_H * 0.5, theme::grid_major()),
                GridRole::Snap => (1.0_f32, REGION_BAND_H * 0.35, theme::grid_major()),
            };
            let line = Stroke::new(lane_w, line_color(role));
            for &(top, bottom) in line_spans {
                painter.vline(x, top..=bottom, line);
            }
            let bar_num = (role == GridRole::Bar && tiers.is_labelled(tick))
                .then(|| ruler_bar_number(tick, label_origin, ticks_per_bar));
            // The ruler is a readout, not the snap grid: fine snap lines keep
            // their in-lane groove but only every `ruler_ticks` gets a tick.
            // In the arranger the tick is the in-lane line's own groove: the
            // marker strip under the ruler has no seam between them and
            // carries the lines on, so a tick in the ruler's crisp colour
            // changed tone where it met its line. The clip view's ruler sits
            // on its seam, a readout of its own, and keeps it.
            if tiers.has_ruler_tick(tick) {
                let tick_stroke = if crosses_track_seams {
                    line
                } else {
                    Stroke::new(BAR_STROKE_W, tick_color)
                };
                let tick_top = if bar_num.is_some() {
                    labelled_tick_top
                } else {
                    strip_bottom - tick_h
                };
                painter.vline(x, tick_top..=strip_bottom, tick_stroke);
            }

            // Bar number label — baseline sits on the region band's top edge
            // (shared `REGION_BAND_H`) so the two never overlap. Thinned to
            // `label_ticks` so numbers never collide zoomed out.
            if let Some(bar_num) = bar_num {
                painter.text(
                    pos2(x + 3.0, label_baseline),
                    Align2::LEFT_BOTTOM,
                    bar_num,
                    tl_font.clone(),
                    theme::fg_dim(),
                );
            }
        }

        // Seam between the timeline strip and the piano roll below it in the
        // clip view — `grid_seam_color()` groove tone like every other
        // horizontal divider, 2px, matching its octave dividers. None in the
        // arranger: the marker strip under the ruler is the same
        // `bg_timeline`, so the two read as one header block, and the
        // marker strip's own seam closes it off from the performance lane.
        if !crosses_track_seams {
            painter.hline(
                rect.min.x..=(rect.min.x + sw),
                strip_bottom,
                Stroke::new(2.0_f32, grid_seam_color()),
            );
        }
    }

    /// Paints the band along the bottom of the timeline strip: the loop
    /// region in the arranger, the lead clip's window in the clip view.
    ///
    /// The loop band earns its place in the arranger (the loop region is
    /// edited there), but in `Clip` the region just spans the clip being
    /// edited, so the band would stretch the whole ruler and say nothing.
    /// There the **window band** takes its place: the loop band exactly, in
    /// the same neutral tone (the clip view never shows the loop, so the two
    /// can't be mistaken for each other; a take session's window looks the
    /// same), its edge lines the handles `window_edge_at` grabs
    /// (`archive/290-framing-a-take.md` § Phase 1), showing a handle drag's
    /// preview (`clip_window_for_render`). Modal states (`Project` etc.)
    /// layer over the arranger and keep its band.
    pub(super) fn draw_region(&self, painter: &Painter, rect: Rect) {
        let (span, dim) = if self.active_pane() == Pane::Clip {
            (self.clip_window_for_render(), 1.0)
        } else {
            (self.region_bounds_for_render(), self.loop_dim())
        };
        let color = theme::region();
        self.draw_strip_band(
            painter,
            rect,
            span,
            color.gamma_multiply(Self::STRIP_BAND_FILL_ALPHA * dim),
            color.gamma_multiply(Self::STRIP_BAND_EDGE_ALPHA * dim),
        );
    }

    /// How much the loop region is dimmed: fully shown while it loops, faded
    /// when looping is off or the performance lane is selected, where the
    /// region still marks the playback bounds but no longer wraps playback.
    fn loop_dim(&self) -> f32 {
        if self.is_loop_enabled() { 1.0 } else { 0.4 }
    }

    /// Opacity of a strip band's body (`draw_strip_band`).
    const STRIP_BAND_FILL_ALPHA: f32 = 0.26;
    /// Opacity of a strip band's edge lines (`draw_strip_band`).
    const STRIP_BAND_EDGE_ALPHA: f32 = 0.6;

    /// Paints a `REGION_BAND_H` band over the tick span `(start, end)` along
    /// the bottom of the active pane's timeline strip: a translucent `fill`
    /// and a 1px `edge` line at each bound — the loop region in the arranger,
    /// the clip's window in the clip view.
    fn draw_strip_band(
        &self,
        painter: &Painter,
        rect: Rect,
        (start, end): (i32, i32),
        fill: Color32,
        edge: Color32,
    ) {
        let area_top = rect.min.y + self.timeline_top();
        let ry = area_top + Self::TIMELINE_H; // strip bottom — sits on the groove seam
        let band_top = ry - REGION_BAND_H;
        let content_x = self.content_origin_x();
        let content_right = self.content_right_x();

        // Map each bound through the exact round-to-pixel the ruler's bar ticks
        // (`draw_timeline`) and the playhead use, so a bound sitting on a bar
        // lands *on* that bar tick. The earlier right edge was `start_x +
        // round(width)`: two independent roundings that disagree with
        // `round(absolute position)` by 1px whenever both fractional parts sit
        // near .5 — on those bars the edge line drifted a pixel off the bar tick
        // bleeding through the translucent band, doubling it into a blurred
        // "gutter". `region_bound_x` mirrors `tick_to_screen_x` exactly.
        let start_x = self.tick_to_screen_x(start);
        let end_x = self.tick_to_screen_x(end).max(start_x + 1.0);

        // Scrolled fully past the span (either side): nothing to paint. The
        // band is otherwise clamped to the content area so it never bleeds into
        // the track-header gutter.
        let Some((rx, right)) = region_band_span(start_x, end_x, content_x, content_right) else {
            return;
        };

        // Body — shallow translucent band, flush down to the strip-bottom
        // groove.
        painter.rect_filled(
            Rect::from_min_size(pos2(rx, band_top), vec2(right - rx, REGION_BAND_H)),
            CornerRadius::ZERO,
            fill,
        );

        // Edges — a single crisp 1px vertical line at each bound, one alpha.
        // No top or bottom line: the fill marks the span, the strip-bottom
        // groove closes it underneath, and the bounds are what matter. Each
        // edge draws only where that bound is actually on-screen.
        let edge = Stroke::new(1.0_f32, edge);
        if self.content_x_on_screen(start_x) {
            painter.vline(start_x, band_top..=ry, edge);
        }
        if self.content_x_on_screen(end_x) {
            painter.vline(end_x, band_top..=ry, edge);
        }
    }

    /// The window band handle a press at `(x, y)` grabs: in the clip view's
    /// timeline strip, within `CLIP_EDGE_HIT_PX` of an on-screen edge of the
    /// lead clip's window (`band_edge_hit`). `None` anywhere else, with no
    /// lead clip, and in the arranger.
    pub(in crate::view::display) fn window_edge_at(&self, x: f32, y: f32) -> Option<ClipEdge> {
        if self.active_pane() != Pane::Clip
            || self.lead_clip_time.is_none()
            || !self.is_mouse_on_timeline_strip(x, y)
        {
            return None;
        }
        let (start, end) = self.region_bounds_for_render();
        let on_screen = |tick: i32| {
            let edge_x = self.tick_to_screen_x(tick);
            self.content_x_on_screen(edge_x).then_some(edge_x)
        };
        band_edge_hit(x, on_screen(start), on_screen(end), Self::CLIP_EDGE_HIT_PX)
    }

    /// The loop band handle a press at `(x, y)` grabs
    /// (`archive/580-loop-band-drag.md` point 1): in the arranger, inside the band's
    /// own `REGION_BAND_H` at the bottom of the timeline strip (above it are
    /// the bar numbers, whose press stays the scrub), an on-screen edge
    /// within `CLIP_EDGE_HIT_PX`, else the body between the bounds
    /// (`region_handle_hit`). `None` anywhere else, and in the clip view.
    pub(in crate::view::display) fn region_handle_at(
        &self,
        x: f32,
        y: f32,
    ) -> Option<RegionHandle> {
        if self.active_pane() != Pane::Arranger
            || !self.is_mouse_on_timeline_strip(x, y)
            || !self.content_x_on_screen(x)
            || !is_in_strip_band(y, self.timeline_top() + Self::TIMELINE_H)
        {
            return None;
        }
        let (start, end) = self.region_bounds_for_render();
        let span = (self.tick_to_screen_x(start), self.tick_to_screen_x(end));
        let on_screen = |edge_x: f32| self.content_x_on_screen(edge_x).then_some(edge_x);
        region_handle_hit(
            x,
            span,
            (on_screen(span.0), on_screen(span.1)),
            Self::CLIP_EDGE_HIT_PX,
        )
    }

    /// The header's baseline on screen: where the cursor triangle and range
    /// arrows stand (`draw_time_selection`) and the cursor line and the
    /// playhead start (`pane_lines_y`), so each line hangs from the
    /// triangle's foot. In the arranger the marker strip's floor, where the
    /// flags stand too; in the clip view, which has no marker strip, the
    /// timeline strip's bottom.
    pub(super) fn time_marker_base(&self, rect: Rect, ppp: f32) -> f32 {
        match self.active_pane() {
            Pane::Arranger => self.marker_strip_floor(rect, ppp),
            Pane::Clip => rect.min.y + self.timeline_top() + Self::TIMELINE_H,
        }
    }

    /// Draws the time-position markers in the timeline strip.
    ///
    /// With no range selected this marks the cursor with a single right-pointing
    /// "play" triangle (straight edge on the cursor tick, opening rightward) —
    /// derived from the cursor rather than stored, so it follows every cursor
    /// move (arrow keys, paging, clicks) without any syncing. The cursor is
    /// where playback starts, so this collapsed marker is drawn in the clip
    /// pane as well, matching the arranger. A range — the arranger's
    /// `time_selection`, or in the clip pane the duplicate span a piano-roll
    /// marquee leaves (`gesture.duplicate_span`; the clip pane ignores
    /// `time_selection`, which stays alive under a docked panel while the
    /// arranger has the focus) — reads as two arrows
    /// pointing inward from its bounds, with each arrow's flat vertical edge
    /// sitting exactly on its snapped boundary tick. Both states
    /// are bottom-anchored on `time_marker_base`: in the arranger the marker
    /// strip's floor, the bottom of the ruler, where the marker flags stand
    /// too (drawn after them, so a triangle shows over a flag); in the clip
    /// view, which has no marker strip, the timeline strip's bottom. The
    /// cursor line and the playhead start there too. Their vertical edges span the full `REGION_BAND_H` — exactly
    /// the bar tick's and loop-region band's height — so every marker in
    /// the strip reads at the same scale regardless of which state is
    /// showing.
    pub(super) fn draw_time_selection(&self, painter: &Painter, rect: Rect) {
        /// Height of the marker triangles — the region band's height, shared
        /// with the bar ticks and loop-region band so every timeline marker
        /// reads at the same scale.
        const MARKER_H: f32 = REGION_BAND_H;
        /// Horizontal reach of a marker triangle from its boundary tick.
        const MARKER_W: f32 = 7.0;

        let content_x = self.content_origin_x();
        let content_right = self.content_right_x();
        let base = self.time_marker_base(rect, painter.pixels_per_point());
        let top = base - MARKER_H;
        let mid_y = base - MARKER_H * 0.5;
        let accent = theme::accent();
        // One marker: its flat vertical edge on `edge_x`, its tip at `tip_x`.
        let marker = |edge_x: f32, tip_x: f32| {
            painter.add(Shape::convex_polygon(
                vec![pos2(edge_x, top), pos2(edge_x, base), pos2(tip_x, mid_y)],
                accent,
                Stroke::NONE,
            ));
        };

        // Collapsed: a right-pointing "play" triangle marking the cursor. Its
        // straight vertical edge sits on the cursor tick and the glyph opens
        // rightward, the direction playback runs from here. A zero-tick-width
        // selection (a purely vertical marquee drag's point-in-time track
        // selection) has no range to draw a rail/arrows for, so it takes this
        // same collapsed branch — see `TimeSelectionRect::has_tick_range`.
        let range = match self.active_pane() {
            Pane::Arranger => self
                .gesture
                .time_selection
                .filter(TimeSelectionRect::has_tick_range)
                .map(|sel| (sel.start, sel.end)),
            Pane::Clip => self.gesture.duplicate_span,
        };
        let Some((selection_start, selection_end)) = range else {
            let cursor_x = self.tick_to_screen_x(self.render_cursor_tick());
            if self.content_x_on_screen(cursor_x) {
                marker(cursor_x, cursor_x + MARKER_W);
            }
            return;
        };

        let start_x = self.tick_to_screen_x(selection_start);
        let end_x = self.tick_to_screen_x(selection_end);
        if end_x < content_x || start_x > content_right {
            return;
        }

        // Narrow ranges shrink the arrows so they meet rather than cross
        let reach = MARKER_W.min((end_x - start_x) * 0.5);

        // Start arrow, pointing right into the range
        if self.content_x_on_screen(start_x) {
            marker(start_x, start_x + reach);
        }

        // End arrow, pointing left into the range
        if self.content_x_on_screen(end_x) {
            marker(end_x, end_x - reach);
        }
    }
}

/// The half-open step range `[first, first + count)` the timeline grid loop must
/// walk so every gridline landing in `[content_x, content_x + content_w]` is
/// drawn. Step `i` sits at screen `x = pixels_per_step * i + content_x -
/// scroll_x`, so `content_x` shifts the whole grid right by `content_x /
/// pixels_per_step` steps: the count has to span `content_w + content_x`, not
/// just `content_w`, or the last ~`content_x` px go undrawn (a dead band once
/// the track header widened `content_x` from a 10px gutter to `TRACK_HEADER_W`).
fn timeline_step_span(
    scroll_x: f32,
    content_x: f32,
    content_w: f32,
    pixels_per_step: f32,
) -> (i32, i32) {
    let first = ((scroll_x - content_x) / pixels_per_step).floor() as i32;
    let count = ((content_w + content_x) / pixels_per_step).ceil() as i32 + 2;
    (first, count)
}

/// The top of a numbered bar's ruler tick: the top of the digits' ink, for a
/// label `galley_h` tall standing on `baseline` with its ink starting
/// `ink_top` below the galley's top, floored to a whole physical pixel (`ppp`
/// per point) so the tick is crisp and reaches the digits rather than
/// stopping a fraction short of them.
fn labelled_tick_top(baseline: f32, galley_h: f32, ink_top: f32, ppp: f32) -> f32 {
    ((baseline - galley_h + ink_top) * ppp).floor() / ppp
}

/// The ruler's number for the bar line at `tick`: bar 1 is the bar holding
/// `origin` (its bar line at or before it), so a window starting between bar
/// lines numbers the bar it starts in as 1. Bars before it count down from
/// 0, on before tick 0 too, where a note dragged before the clip's event
/// space can sit (`archive/720-drag-autoscroll.md`); the arranger never shows a
/// tick before 0.
fn ruler_bar_number(tick: i32, origin: i32, bar_ticks: i32) -> i32 {
    tick.div_euclid(bar_ticks) - origin.div_euclid(bar_ticks) + 1
}

/// Screen-x of a region bound at `tick`, rounded to the pixel grid with the
/// same formula as the ruler's bar ticks (`draw_timeline`), the playhead and
/// `Display::tick_to_screen_x`. Keeping every time-anchored line on one rounding
/// is what lets a region bound sit exactly on its bar tick instead of ~1px
/// beside it — see `draw_region`.
fn region_bound_x(tick: i32, ppt: f32, content_origin_x: f32, scroll_x: f32) -> f32 {
    (tick as f32 * ppt + content_origin_x - scroll_x).round()
}

/// Screen x of grid line `step`, `ticks_per_step` apart — deliberately
/// [`region_bound_x`] of its absolute tick rather than `pixels_per_step *
/// step`. The two agree at the default arranger scale but round to different
/// pixels at arbitrary zooms (e.g. 3.3 px/beat), which would put a region
/// bound 1px off its own bar tick; one formula keeps them welded at any scale.
fn grid_line_x(step: i32, ticks_per_step: i32, ppt: f32, content_x: f32, scroll_x: f32) -> f32 {
    region_bound_x(step * ticks_per_step, ppt, content_x, scroll_x)
}

/// Which edge handle of a strip band (the clip view's window band, the
/// arranger's loop band) a press at screen `x` grabs, given the band's start
/// and end edge x (`None` while scrolled off screen): the edge within
/// `hit_px`, or the nearer one when both are — the end on a tie, so a band
/// squeezed to a few pixels can still be pulled open.
fn band_edge_hit(
    x: f32,
    start_x: Option<f32>,
    end_x: Option<f32>,
    hit_px: f32,
) -> Option<ClipEdge> {
    let distance = |edge_x: Option<f32>| {
        edge_x
            .map(|edge_x| (x - edge_x).abs())
            .filter(|&distance| distance <= hit_px)
    };
    match (distance(start_x), distance(end_x)) {
        (Some(start), Some(end)) if start < end => Some(ClipEdge::Start),
        (_, Some(_)) => Some(ClipEdge::End),
        (Some(_), None) => Some(ClipEdge::Start),
        (None, None) => None,
    }
}

/// Which loop band handle a press at screen `x` grabs, given the region's
/// bound x `span` and its on-screen `edges` (`None` while scrolled off): an
/// edge within `hit_px` (`band_edge_hit`), which wins over the body, else
/// the body when `x` is between the bounds — so a band narrower than twice
/// the reach is all edges.
fn region_handle_hit(
    x: f32,
    (start_x, end_x): (f32, f32),
    (start_edge, end_edge): (Option<f32>, Option<f32>),
    hit_px: f32,
) -> Option<RegionHandle> {
    band_edge_hit(x, start_edge, end_edge, hit_px)
        .map(RegionHandle::Edge)
        .or_else(|| (start_x < x && x < end_x).then_some(RegionHandle::Body))
}

/// Whether screen `y` is in the `REGION_BAND_H` band along the bottom of a
/// timeline strip ending at `strip_bottom`.
fn is_in_strip_band(y: f32, strip_bottom: f32) -> bool {
    (strip_bottom - REGION_BAND_H..=strip_bottom).contains(&y)
}

/// Screen-x `[x0, x1]` the region band should paint, clamped to the content
/// area `[content_x, content_right]`, or `None` when the region is scrolled
/// entirely out of view. Keeps a scrolled-away region from bleeding its band
/// and edge lines into the track-header gutter (the handles are gated
/// separately on their own edge being on-screen).
fn region_band_span(
    start_x: f32,
    end_x: f32,
    content_x: f32,
    content_right: f32,
) -> Option<(f32, f32)> {
    if end_x < content_x || start_x > content_right {
        return None;
    }
    let x0 = start_x.max(content_x);
    let x1 = end_x.min(content_right).max(x0 + 1.0);
    Some((x0, x1))
}

#[cfg(test)]
mod tests {
    use super::{
        band_edge_hit, grid_line_x, is_in_strip_band, labelled_tick_top, region_band_span,
        region_bound_x, region_handle_hit, ruler_bar_number, timeline_step_span,
    };
    use crate::core::time::{self, Meter};
    use crate::models::clip::ClipEdge;
    use crate::view::display::pointer_state::RegionHandle;

    const CONTENT_X: f32 = 118.0;

    /// Pixels-per-tick at arranger zoom (~32 bars across the content width).
    fn arranger_ppt() -> f32 {
        (1274.0 / 128.0) / Meter::FOUR_FOUR.bar_ticks() as f32
    }

    /// The rounded screen-x of the ruler's bar tick for a 0-based `bar`, via
    /// the same `grid_line_x` call `draw_timeline`'s grid loop makes.
    fn bar_tick_x(bar: i32, ppt: f32, scroll_x: f32) -> f32 {
        let step = bar * 4;
        grid_line_x(step, time::beats_to_ticks(1.0), ppt, CONTENT_X, scroll_x)
    }

    /// The grid loop's *old* formula (`pixels_per_step * step`), kept to
    /// prove the zoom-sweep regression test below isn't vacuous.
    fn old_bar_tick_x(bar: i32, ppt: f32, scroll_x: f32) -> f32 {
        let pixels_per_step = ppt * time::beats_to_ticks(1.0) as f32;
        let step = bar * 4;
        (pixels_per_step * step as f32 + CONTENT_X - scroll_x).round()
    }

    #[test]
    fn region_bound_sits_exactly_on_its_bar_tick_at_every_scroll() {
        let ppt = arranger_ppt();
        let ticks_per_bar = Meter::FOUR_FOUR.bar_ticks();
        // Bars 5, 10, 13, 18 (0-based 4, 9, 12, 17) were the reported blurry
        // ones; sweep sub-pixel scroll offsets so the fractional parts land all
        // over [0, 1).
        for bar in [1, 2, 4, 5, 9, 12, 17, 24, 31] {
            for k in 0..20 {
                let scroll_x = k as f32 * 0.37;
                let bound = region_bound_x(bar * ticks_per_bar, ppt, CONTENT_X, scroll_x);
                let tick = bar_tick_x(bar, ppt, scroll_x);
                assert_eq!(
                    bound, tick,
                    "bar {bar}, scroll {scroll_x}: region bound {bound} vs bar tick {tick}"
                );
            }
        }
    }

    #[test]
    fn region_bound_sits_exactly_on_its_bar_tick_at_every_zoom() {
        // The arranger zoom only changes the `ppt` fed to the one formula, so
        // the bound and the ruler tick must agree at any scale, not just the
        // default — sweep the zoom range (px per beat) with sub-pixel scrolls.
        let ticks_per_bar = Meter::FOUR_FOUR.bar_ticks();
        let mut old_formula_drifted = false;
        for px_per_beat in [0.5, 0.8, 3.3, 9.953_125, 12.44, 47.1, 160.0] {
            let ppt = time::px_per_beat_to_ppt(px_per_beat);
            for bar in [1, 2, 5, 13, 31, 97] {
                for k in 0..20 {
                    let scroll_x = k as f32 * 0.37;
                    let bound = region_bound_x(bar * ticks_per_bar, ppt, CONTENT_X, scroll_x);
                    assert_eq!(
                        bound,
                        bar_tick_x(bar, ppt, scroll_x),
                        "px/beat {px_per_beat}, bar {bar}, scroll {scroll_x}"
                    );
                    old_formula_drifted |= bound != old_bar_tick_x(bar, ppt, scroll_x);
                }
            }
        }
        // 3.3 px/beat, bar 31, scroll 3.7 is one known case.
        assert!(
            old_formula_drifted,
            "old grid formula never drifted — test is vacuous"
        );
    }

    #[test]
    fn split_rounding_drifts_off_the_bar_tick_where_the_fix_does_not() {
        // The old right-edge formula was `start_x + round(width)`: two roundings
        // that disagree with `round(absolute)` by 1px on some bar/scroll combos.
        // Prove it actually drifts (or this regression test is vacuous) and that
        // `region_bound_x` never does.
        let ppt = arranger_ppt();
        let ticks_per_bar = Meter::FOUR_FOUR.bar_ticks();
        let mut saw_divergence = false;
        for bar in 1..40 {
            for k in 0..50 {
                let scroll_x = k as f32 * 0.31;
                let start_x = region_bound_x(0, ppt, CONTENT_X, scroll_x);
                let old_end = start_x + ((bar * ticks_per_bar) as f32 * ppt).round();
                let tick = bar_tick_x(bar, ppt, scroll_x);
                if old_end != tick {
                    saw_divergence = true;
                }
                assert_eq!(
                    region_bound_x(bar * ticks_per_bar, ppt, CONTENT_X, scroll_x),
                    tick
                );
            }
        }
        assert!(
            saw_divergence,
            "old split rounding never drifted — test is vacuous"
        );
    }

    #[test]
    fn region_band_clamps_to_the_content_area() {
        // Start scrolled off the left edge: band starts at content_x, no start handle.
        assert_eq!(
            region_band_span(50.0, 400.0, 118.0, 1000.0),
            Some((118.0, 400.0))
        );
        // End scrolled off the right edge: band ends at content_right.
        assert_eq!(
            region_band_span(200.0, 1200.0, 118.0, 1000.0),
            Some((200.0, 1000.0))
        );
        // Fully visible: unchanged.
        assert_eq!(
            region_band_span(200.0, 400.0, 118.0, 1000.0),
            Some((200.0, 400.0))
        );
    }

    #[test]
    fn region_band_hidden_when_scrolled_past() {
        assert_eq!(region_band_span(-500.0, -10.0, 118.0, 1000.0), None);
        assert_eq!(region_band_span(1100.0, 1400.0, 118.0, 1000.0), None);
    }

    /// For every step in the returned range, does its line fall left of the
    /// content area, and does the range reach past the right edge?
    fn covers_right_edge(scroll_x: f32, content_x: f32, content_w: f32, pps: f32) -> bool {
        let (first, count) = timeline_step_span(scroll_x, content_x, content_w, pps);
        let x = |i: i32| pps * i as f32 + content_x - scroll_x;
        let content_right = content_x + content_w;
        // The last step walked must sit at or past the right edge...
        x(first + count - 1) >= content_right
            // ...and the first step walked must sit at or left of the left edge,
            // so no visible line before it is skipped.
            && x(first) <= content_x
    }

    #[test]
    fn range_reaches_the_right_edge_for_a_wide_left_gutter() {
        // TRACK_HEADER_W-sized gutter, arranger zoom (~32 bars across ~1300px).
        assert!(covers_right_edge(0.0, 118.0, 1274.0, 1274.0 / 128.0));
    }

    #[test]
    fn range_reaches_the_right_edge_for_the_old_thin_gutter() {
        assert!(covers_right_edge(0.0, 10.0, 1382.0, 1382.0 / 128.0));
    }

    #[test]
    fn range_reaches_the_right_edge_when_scrolled() {
        let pps = 1274.0 / 128.0;
        assert!(covers_right_edge(37.0 * pps, 118.0, 1274.0, pps));
        assert!(covers_right_edge(1000.5, 118.0, 1274.0, pps));
    }

    #[test]
    fn a_press_near_a_window_edge_grabs_its_handle() {
        let hit = |x| band_edge_hit(x, Some(200.0), Some(400.0), 5.0);
        assert_eq!(hit(196.0), Some(ClipEdge::Start));
        assert_eq!(hit(205.0), Some(ClipEdge::Start));
        assert_eq!(hit(398.0), Some(ClipEdge::End));
        assert_eq!(hit(405.0), Some(ClipEdge::End));
        assert_eq!(hit(194.0), None);
        assert_eq!(hit(300.0), None);
        assert_eq!(hit(406.0), None);
    }

    #[test]
    fn a_narrow_window_grabs_the_nearer_handle_and_the_end_on_a_tie() {
        let hit = |x| band_edge_hit(x, Some(200.0), Some(204.0), 5.0);
        assert_eq!(hit(199.0), Some(ClipEdge::Start));
        assert_eq!(hit(201.0), Some(ClipEdge::Start));
        assert_eq!(hit(202.0), Some(ClipEdge::End));
        assert_eq!(hit(207.0), Some(ClipEdge::End));
    }

    #[test]
    fn an_edge_scrolled_off_screen_has_no_handle() {
        assert_eq!(
            band_edge_hit(200.0, None, Some(202.0), 5.0),
            Some(ClipEdge::End)
        );
        assert_eq!(
            band_edge_hit(202.0, Some(200.0), None, 5.0),
            Some(ClipEdge::Start)
        );
        assert_eq!(band_edge_hit(200.0, None, None, 5.0), None);
    }

    #[test]
    fn a_loop_band_press_grabs_an_edge_else_the_body() {
        let edges = (Some(200.0), Some(400.0));
        let hit = |x| region_handle_hit(x, (200.0, 400.0), edges, 5.0);
        assert_eq!(hit(203.0), Some(RegionHandle::Edge(ClipEdge::Start)));
        assert_eq!(hit(398.0), Some(RegionHandle::Edge(ClipEdge::End)));
        assert_eq!(hit(300.0), Some(RegionHandle::Body));
        assert_eq!(hit(194.0), None);
        assert_eq!(hit(406.0), None);
    }

    #[test]
    fn a_narrow_loop_band_is_all_edges() {
        let hit = |x| region_handle_hit(x, (200.0, 206.0), (Some(200.0), Some(206.0)), 5.0);
        for x in [201.0, 202.0, 203.0, 204.0, 205.0] {
            assert!(matches!(hit(x), Some(RegionHandle::Edge(_))), "x = {x}");
        }
    }

    #[test]
    fn a_loop_band_scrolled_past_both_edges_is_all_body() {
        let hit = |x| region_handle_hit(x, (-500.0, 2000.0), (None, None), 5.0);
        assert_eq!(hit(300.0), Some(RegionHandle::Body));
        assert_eq!(hit(2100.0), None);
    }

    #[test]
    fn only_the_band_at_the_strip_bottom_is_the_loop_band() {
        // A 30px strip ending at 130: the bar numbers above, the band below.
        assert!(is_in_strip_band(125.0, 130.0));
        assert!(is_in_strip_band(120.0, 130.0));
        assert!(!is_in_strip_band(110.0, 130.0), "the bar numbers");
        assert!(!is_in_strip_band(131.0, 130.0), "the lanes");
    }

    #[test]
    fn the_arranger_ruler_counts_from_tick_zero() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        assert_eq!(ruler_bar_number(0, 0, bar), 1);
        assert_eq!(ruler_bar_number(3 * bar, 0, bar), 4);
    }

    #[test]
    fn a_clip_ruler_counts_bar_one_from_its_window_start() {
        // A fresh capture ~19 minutes into a session: window on bar line 431.
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let start = 431 * bar;
        assert_eq!(ruler_bar_number(start, start, bar), 1);
        assert_eq!(ruler_bar_number(start + bar, start, bar), 2);
        // The captured material before the window counts down from 0.
        assert_eq!(ruler_bar_number(start - bar, start, bar), 0);
        assert_eq!(ruler_bar_number(start - 7 * bar, start, bar), -6);
        // On before the event space's tick 0, where a dragged note can sit.
        assert_eq!(ruler_bar_number(-bar, start, bar), -431);
        assert_eq!(ruler_bar_number(-bar, 0, bar), 0);
        assert_eq!(ruler_bar_number(-3 * bar, 0, bar), -2);
    }

    #[test]
    fn a_window_starting_between_bar_lines_numbers_its_own_bar_one() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let start = 5 * bar + 3 * time::PPQN;
        assert_eq!(ruler_bar_number(5 * bar, start, bar), 1);
        assert_eq!(ruler_bar_number(6 * bar, start, bar), 2);
        assert_eq!(ruler_bar_number(4 * bar, start, bar), 0);
    }

    #[test]
    fn a_clip_ruler_follows_the_meters_bar_lines() {
        let bar = Meter::new(3, 4).unwrap().bar_ticks();
        let start = 10 * bar;
        assert_eq!(ruler_bar_number(12 * bar, start, bar), 3);
        assert_eq!(ruler_bar_number(start + bar - 1, start, bar), 1);
    }

    #[test]
    fn labelled_tick_reaches_the_digit_top_on_a_whole_pixel() {
        // A 16pt galley on a baseline at 30 with its ink 5.3pt below the top:
        // the ink starts at 19.3, so the tick starts at or above it.
        assert_eq!(labelled_tick_top(30.0, 16.0, 5.3, 1.0), 19.0);
        assert_eq!(labelled_tick_top(30.0, 16.0, 5.3, 2.0), 19.0);
        assert_eq!(labelled_tick_top(30.0, 16.0, 5.6, 2.0), 19.5);
        // Already on a pixel: unchanged.
        assert_eq!(labelled_tick_top(30.0, 16.0, 5.0, 1.0), 19.0);
    }
}
