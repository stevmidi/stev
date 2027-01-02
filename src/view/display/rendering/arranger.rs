//! Painting the Arranger: the bar grid, the clip rectangles with their note
//! thumbnails, and the left track-header column (per-track colour swatch, the
//! track's name, S/M buttons and the output chip, volume/pan bars for
//! instrument tracks). The performance-lane row is `performance_lane.rs`,
//! the marker strip above it `markers.rs`.
//! See `030-ui-design.md`.

use egui::emath::GuiRounding;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, Color32, CornerRadius, FontId, Painter, Rangef, Rect, Shape, Stroke, pos2, vec2,
};

use crate::core::audio::mix;

use super::knob_panel::TROUGH_ALPHA;
use super::output_menu::{draw_hover_wash, draw_truncated};
use super::*;
use crate::view::display::fields::track_rename::{TRACK_NAME_FONT_SIZE, track_number_label};

/// Width of the `fg` line at the value end of a volume or pan bar's fill:
/// the knob's pointer (1.5pt), so a bar reads as the knobs do, a quiet grey
/// body with a bright mark where the value is.
const MIX_BAR_POINTER_W: f32 = 1.5;

/// How far a clip thumbnail's notes sit from the track colour towards
/// `theme::fg()`: lifted, so the notes read as the brightest thing on the
/// clip rather than a murky wash of its colour (`030-ui-design.md` § Clip
/// Anatomy). Eye-tuned.
const THUMBNAIL_NOTE_LIFT: f32 = 0.3;

/// Room above and below a clip thumbnail's notes. The track's highest and
/// lowest notes sit at the ends of the note area, so without it they would
/// touch the clip's header and its bottom edge.
const THUMBNAIL_INSET_Y: f32 = 3.0;

/// How far a track's name (or, unnamed, its number) sits from
/// `theme::fg_dim()` towards `theme::fg()`: above the header's control labels
/// so it reads as the track's title, short of full `fg`, which shouted
/// (`030-ui-design.md` § Arranger Track Header). Eye-tuned.
const TRACK_NAME_LIFT: f32 = 0.5;

/// A track name's colour ([`TRACK_NAME_LIFT`]); the automation lane's knob
/// name's too.
pub(super) fn track_name_color() -> Color32 {
    theme::fg_dim().lerp_to_gamma(theme::fg(), TRACK_NAME_LIFT)
}

/// Width of the line between the lanes that marks where a dragged track
/// would go: heavier than the seam it covers.
const TRACK_DROP_LINE_W: f32 = 2.0;

impl Display {
    /// Paints the arranger lane fills, gutter, per-track header chrome and the
    /// groove seams between tracks. Called from `rendering/mod.rs` **before**
    /// `draw_timeline`, the same discipline as `draw_note_lane_backgrounds` in
    /// clip view: the lane fills are opaque, so the vertical bar lines have to
    /// be painted on top of them, not under. Clip bodies are drawn afterward
    /// by `draw_arranger_view`.
    pub(super) fn draw_arranger_backgrounds(&self, painter: &Painter, rect: Rect) {
        let layout = self.arranger_layout();
        let performance_lane_h = layout.performance_lane_h;
        let lane_h = layout.lane_h;

        let labels_right = self.content_origin_x() - Self::TRACK_COLUMN_GRID_GAP_X;
        let content_x = self.content_origin_x();
        let content_w = self.content_w();
        let sw = rect.width();

        // Track-column panel — one continuous fill from the top of the
        // overview strip, through the timeline strip, the marker strip and
        // the reserved performance-lane row, down every track lane. The whole left column
        // then reads as one panel: the timeline's `bg_timeline` fill is
        // confined to the content area (`draw_timeline` starts it at
        // `content_x`, `draw_overview` too), and the corner above the
        // performance lane is column, not a stray patch of ruler colour. The
        // performance-lane / per-track gutter overlays drawn below sit on top
        // of this and land at the same brightness as before.
        let column_top = rect.min.y + self.track_area_top();
        // The lanes always fill the viewport (`arranger_lane_h`), so the
        // column runs to its bottom whatever the scroll.
        let column_h = OVERVIEW_H
            + Self::TIMELINE_H
            + layout.markers_h
            + performance_lane_h
            + layout.viewport_h;
        painter.rect_filled(
            Rect::from_min_size(pos2(rect.min.x, column_top), vec2(labels_right, column_h)),
            CornerRadius::ZERO,
            track_column_fill(),
        );

        // Track-column right edge — same `grid_seam_color()` groove tone as
        // the horizontal lane seams and the bar lines, so the column reads as
        // recessed into the surface on its grid side rather than fenced off
        // with a lighter `separator()` rule. The 8px canvas gap
        // (`TRACK_COLUMN_GRID_GAP_X`) beyond it does most of the separating;
        // this is just the lip. Runs the full height of the column panel,
        // including the strip corner.
        painter.vline(
            labels_right,
            column_top..=(column_top + column_h),
            Stroke::new(1.0_f32, grid_seam_color()),
        );

        self.draw_marker_strip(painter, rect);
        self.draw_performance_lane_row(painter, rect);

        let painter = &layout.lanes_painter(painter, rect);
        for track_idx in 0..layout.track_count {
            let lane_y = rect.min.y + layout.lane_top(track_idx);
            let accent = self.track_color(track_idx);
            let is_selected_track = Some(track_idx) == self.selected_track_idx;

            // One common lane shade for every unselected track — the old
            // even/odd alternation read as distracting zebra banding, and the
            // selected track's accent fill + 4px left marker is enough
            // distinction on its own.
            let lane_fill = lane_grid_fill(is_selected_track, accent);
            let gutter_fill = if is_selected_track {
                accent.gamma_multiply(0.18)
            } else {
                theme::bg_panel().gamma_multiply(0.16)
            };

            // Lane content fill
            painter.rect_filled(
                Rect::from_min_size(pos2(content_x, lane_y), vec2(content_w, lane_h)),
                CornerRadius::ZERO,
                lane_fill,
            );

            // Gutter fill
            painter.rect_filled(
                Rect::from_min_size(pos2(rect.min.x, lane_y), vec2(labels_right, lane_h)),
                CornerRadius::ZERO,
                gutter_fill,
            );

            if is_selected_track {
                // Bold left-edge marker for selected track
                painter.rect_filled(
                    Rect::from_min_size(pos2(rect.min.x, lane_y), vec2(4.0, lane_h)),
                    CornerRadius::ZERO,
                    accent,
                );
            }

            // Laid out once per lane; the name row may show alone on a lane
            // too short for the rest.
            match self.track_header_rects(track_idx) {
                Some(rects) => {
                    self.draw_track_name(painter, track_idx, rects.name);
                    self.draw_track_header_buttons(painter, track_idx, &rects);
                    let (meter_top, meter_bottom) = seam_inset_band(
                        lane_y,
                        lane_y + lane_h,
                        TRACK_HEADER_PAD_Y,
                        painter.pixels_per_point(),
                    );
                    let meter =
                        Rect::from_x_y_ranges(rects.meter.x_range(), meter_top..=meter_bottom);
                    self.draw_track_meter(painter, track_idx, meter);
                    if self.track_has_instrument(track_idx) {
                        self.draw_track_mix_bars(painter, track_idx, &rects);
                    }
                }
                None => {
                    if let Some(row) = self.track_name_rect(track_idx) {
                        self.draw_track_name(painter, track_idx, row);
                    }
                }
            }
        }

        // Lane separator seams — thin, at full groove strength: they outrank
        // the translucent 1px bar lines mostly by strength (see
        // `ARRANGER_LANE_SEAM_W`).
        for track_idx in 1..layout.track_count {
            let sep_y = seam_y(
                rect.min.y + layout.lane_top(track_idx),
                ARRANGER_LANE_SEAM_W,
                painter.pixels_per_point(),
            );
            painter.hline(
                rect.min.x..=(rect.min.x + sw),
                sep_y,
                Stroke::new(ARRANGER_LANE_SEAM_W, grid_seam_color()),
            );
        }

        self.draw_add_track_row(painter, rect, &layout);
    }

    /// The slim `+` row under the last lane (gone at `MAX_TRACKS`): a seam
    /// closing the last lane, then a dim `+` centred in the header column,
    /// washed and brightened under the pointer. A click adds a track at the
    /// end (`handle_mouse_click`). `painter` is the lanes painter.
    fn draw_add_track_row(&self, painter: &Painter, rect: Rect, layout: &ArrangerLayout) {
        if layout.add_row_h <= 0.0 {
            return;
        }
        let sep_y = seam_y(
            rect.min.y + layout.add_row_top(),
            ARRANGER_LANE_SEAM_W,
            painter.pixels_per_point(),
        );
        painter.hline(
            rect.min.x..=rect.max.x,
            sep_y,
            Stroke::new(ARRANGER_LANE_SEAM_W, grid_seam_color()),
        );
        let Some(row) = self.add_track_row_rect() else {
            return;
        };
        let hovered = self.hover_pointer().is_some_and(|p| row.contains(p));
        if hovered {
            draw_hover_wash(painter, row);
        }
        painter.text(
            row.center(),
            Align2::CENTER_CENTER,
            "+",
            FontId::proportional(15.0),
            if hovered {
                theme::fg()
            } else {
                theme::fg_dim()
            },
        );
    }

    /// Opacity of the band-drag ghost — the dragged clip drawn once more at
    /// its would-be drop position, translucent so whatever it hovers over
    /// shows through. The one sanctioned use of alpha on a whole clip body
    /// (`030-ui-design.md` § Clip Anatomy). Tune by eye.
    const CLIP_GHOST_ALPHA: f32 = 0.45;

    /// Renders all visible clip shapes within the content area, then the
    /// band-drag ghost on top of everything. Called from `rendering/mod.rs`
    /// **after** `draw_timeline` so clip bodies sit on top of the grid; the
    /// lane fills / seams / header chrome they sit within are painted earlier
    /// by `draw_arranger_backgrounds`.
    ///
    /// The ghost is the only drag feedback: while a band drag is live the
    /// clip keeps drawing at its real position at full opacity — that *is*
    /// still the data, nothing moves until release — and a translucent copy
    /// follows the pointer at the snapped drop position. Drawn last so it
    /// composites over whatever it hovers. A `.mid` dragged in for import
    /// gets the same ghost, of the clip it will become.
    pub(super) fn draw_arranger_view(&self, painter: &Painter, rect: Rect) {
        let track_count = self.track_count();
        let pitch_spans = self.track_pitch_spans();
        for shape in &self.render.clip_shapes {
            let track_idx = shape.track_idx();
            if track_idx >= track_count {
                continue;
            }

            self.draw_clip_at(
                painter,
                rect,
                shape,
                &pitch_spans,
                shape.start_tick(),
                shape.end_tick(),
                None,
                track_idx,
                1.0,
            );
        }

        if let Some(drag) = self.gesture.clip_move_drag.filter(|drag| drag.dragging) {
            self.draw_clip_move_ghost(painter, rect, &drag, &pitch_spans);
        }
        if let Some(track_idx) = self.gesture.plugin_drag.as_ref().and_then(|d| d.target) {
            self.draw_plugin_drop_target(painter, rect, track_idx);
        }
        if let Some(gap) = self.gesture.track_drag.and_then(|drag| drag.drop_gap()) {
            self.draw_track_drop_line(painter, rect, gap);
        }
        if let Some((ghost, track_idx, tick)) =
            self.gesture.midi_drag.as_ref().and_then(MidiDrag::ghost_at)
        {
            self.draw_clip_at(
                painter,
                rect,
                ghost,
                &pitch_spans,
                tick,
                tick + ghost.end_tick(),
                None,
                track_idx,
                Self::CLIP_GHOST_ALPHA,
            );
        }
    }

    /// The lowest and highest note across each track's clips, by track index:
    /// what its thumbnails are scaled to, so clips on one track compare
    /// (`030-ui-design.md` § Clip Anatomy). Derived each frame from the spans
    /// the shapes keep, so no edit has to refresh it.
    fn track_pitch_spans(&self) -> Vec<Option<(u8, u8)>> {
        let mut spans = vec![None; self.track_count()];
        for shape in &self.render.clip_shapes {
            if let Some(span) = spans.get_mut(shape.track_idx()) {
                *span = join_pitch_spans(*span, shape.pitch_span());
            }
        }
        spans
    }

    /// The track a dragged plugin would land on: an accent wash over its
    /// whole row, header and lane, under the pointer's grabbing hand.
    fn draw_plugin_drop_target(&self, painter: &Painter, rect: Rect, track_idx: usize) {
        let layout = self.arranger_layout();
        let top = rect.min.y + layout.lane_top(track_idx);
        let row = Rect::from_min_max(pos2(rect.min.x, top), pos2(rect.max.x, top + layout.lane_h));
        painter.rect_filled(
            row,
            CornerRadius::ZERO,
            theme::accent().gamma_multiply(0.12),
        );
    }

    /// Where a dragged track would go: an accent line across the whole row,
    /// header and lanes, on the seam at `gap` — held inside the lane
    /// viewport, so the line above the first track or below the last isn't
    /// cut in half.
    fn draw_track_drop_line(&self, painter: &Painter, rect: Rect, gap: usize) {
        let layout = self.arranger_layout();
        let half = TRACK_DROP_LINE_W / 2.0;
        let (top, bottom) = layout.lanes_y_span();
        let y = layout.lane_top(gap).min(bottom - half).max(top + half);
        painter.hline(
            rect.min.x..=rect.max.x,
            seam_y(
                rect.min.y + y,
                TRACK_DROP_LINE_W,
                painter.pixels_per_point(),
            ),
            Stroke::new(TRACK_DROP_LINE_W, theme::accent()),
        );
    }

    /// The band-drag ghost: every clip in the dragged block, translated by
    /// the drag's tick and lane delta at `CLIP_GHOST_ALPHA`. A whole-clip
    /// drag is that one clip; a marquee drag is every clip on the marqueed
    /// lanes overlapping the marquee's ticks, each painted through
    /// `draw_clip_at`'s `window` so only its marqueed piece shows — with
    /// the note thumbnails still lined up to where they sit inside the
    /// clip, exactly as the split-out piece will look once dropped.
    fn draw_clip_move_ghost(
        &self,
        painter: &Painter,
        rect: Rect,
        drag: &ClipMoveDrag,
        pitch_spans: &[Option<(u8, u8)>],
    ) {
        let shift = drag.delta_ticks();
        if drag.kind == ClipMoveKind::Marquee {
            self.draw_marquee_ghost_frame(painter, rect, drag);
        }
        for shape in &self.render.clip_shapes {
            let in_block = match drag.kind {
                ClipMoveKind::Clip(clip_id) => shape.matches(drag.track_start, clip_id),
                ClipMoveKind::Marquee => {
                    (drag.track_start..=drag.track_end).contains(&shape.track_idx())
                        && tick_overlap(
                            shape.start_tick(),
                            shape.end_tick(),
                            drag.start_tick,
                            drag.end_tick,
                        )
                        .is_some()
                }
            };
            if !in_block {
                continue;
            }
            let window = (
                shape.start_tick().max(drag.start_tick) + shift,
                shape.end_tick().min(drag.end_tick) + shift,
            );
            self.draw_clip_at(
                painter,
                rect,
                shape,
                pitch_spans,
                shape.start_tick() + shift,
                shape.end_tick() + shift,
                Some(window),
                (shape.track_idx() as i32 + drag.delta_tracks) as usize,
                Self::CLIP_GHOST_ALPHA,
            );
        }
    }

    /// The marquee drag's *rectangle* at its would-be drop position: the
    /// whole block's bounds — full lane-row height across every lane it
    /// spans — as a light fill in the marquee's own neutral tint, painted
    /// under the ghost clips. The ghost clips alone only show the pieces; a
    /// selection with gaps in it, or one reaching past its clips, would
    /// otherwise lose its shape mid-drag. The source marquee stays tinted
    /// where it is, so both "from" and "to" read at once — the convention
    /// Logic / Bitwig / Live all follow for a dragged selection. Same
    /// `theme::fg_dim()` base as the marquee tint so it reads as *the
    /// selection*, moving. Fill only — an outline on top of it was tried
    /// and read as clutter against the ghost clips' own edges.
    fn draw_marquee_ghost_frame(&self, painter: &Painter, rect: Rect, drag: &ClipMoveDrag) {
        let layout = self.arranger_layout();
        let clip_area_top = rect.min.y + layout.tracks_top();
        let content_x = self.content_origin_x();
        let content_right = self.content_right_x();

        let shift = drag.delta_ticks();
        let x = self
            .tick_to_screen_x(drag.start_tick + shift)
            .max(content_x);
        let end_x = self
            .tick_to_screen_x(drag.end_tick + shift)
            .min(content_right);
        if end_x <= x {
            return;
        }
        let top =
            clip_area_top + (drag.track_start as i32 + drag.delta_tracks) as f32 * layout.lane_h;
        let bottom =
            clip_area_top + (drag.track_end as i32 + drag.delta_tracks + 1) as f32 * layout.lane_h;

        let frame = Rect::from_min_max(pos2(x.round(), top), pos2(end_x.round(), bottom));
        painter.rect_filled(
            frame,
            CornerRadius::ZERO,
            theme::fg_dim().gamma_multiply(0.10),
        );
    }

    /// Paints `shape`'s body at an explicit `[start_tick, end_tick)` × lane —
    /// its own position for the normal pass, the drop position for the
    /// band-drag ghost — at `alpha` (1.0 = opaque). `window` narrows what is
    /// actually painted to that absolute tick sub-span (the band-drag ghost
    /// of a marqueed piece) while the thumbnail math keeps using the full
    /// `[start_tick, end_tick)` extent; `None` paints the whole clip.
    /// `pitch_spans` is `track_pitch_spans`: the thumbnail is scaled to the
    /// lane's track, widened to the clip's own notes for a ghost over a
    /// track it isn't on yet.
    /// Resolves the lane band, the pixel-snapped horizontal extent and the
    /// content-area clipping, then hands off to `draw_clip_body`.
    #[allow(clippy::too_many_arguments)]
    fn draw_clip_at(
        &self,
        painter: &Painter,
        rect: Rect,
        shape: &ClipShape,
        pitch_spans: &[Option<(u8, u8)>],
        start_tick: i32,
        end_tick: i32,
        window: Option<(i32, i32)>,
        track_idx: usize,
        alpha: f32,
    ) {
        let pixels_per_tick = self.pixels_per_tick();
        let layout = self.arranger_layout();
        let clip_area_top = rect.min.y + layout.tracks_top();
        let lane_h = layout.lane_h;

        let content_x = self.content_origin_x();
        let content_right = self.content_right_x();

        let original_width = (end_tick - start_tick) as f32 * pixels_per_tick;
        if original_width <= 0.0 {
            return;
        }
        let lane_y = clip_area_top + track_idx as f32 * lane_h;
        let (clip_y, clip_bottom) = clip_body_band(lane_y, lane_h, painter.pixels_per_point());
        let clip_h = clip_bottom - clip_y;
        let original_x = self.tick_to_x(start_tick);

        let (window_start, window_end) = window.unwrap_or((start_tick, end_tick));
        let window_x = original_x + (window_start - start_tick) as f32 * pixels_per_tick;
        let window_end_x = original_x + (window_end - start_tick) as f32 * pixels_per_tick;

        if window_end_x < content_x || window_x > content_right {
            return;
        }

        // Snap the drawn body edges to whole pixels. A fractional edge gets
        // antialiased across two pixel columns, and one clip's tint/header
        // then bleeds a faint sliver onto the column its right-hand
        // neighbour also occupies — visible on roughly every other clip as
        // `start_tick * pixels_per_tick` beats against the pixel grid. Two
        // clips whose ticks touch now round to the same boundary.
        // `original_x` / `original_width` stay unrounded for the
        // note-thumbnail math.
        let x = window_x.max(content_x).round();
        let end_x = window_end_x.min(content_right).round();
        // An end the viewport cuts off stays square (`clip_corners`).
        let left_edge = window_x >= content_x;
        let right_edge = window_end_x <= content_right;
        // A clip's own right edge gives up its last point (two physical
        // pixels on a Retina display, as the 1pt divider it replaced), so
        // two touching clips keep a 1pt gap of lane between them.
        let width = end_x - x - if right_edge { 1.0 } else { 0.0 };

        if width <= 0.0 {
            return;
        }

        let track_span = pitch_spans.get(track_idx).copied().flatten();
        let pitch_range =
            join_pitch_spans(track_span, shape.pitch_span()).map(thumbnail_pitch_range);
        self.draw_clip_body(
            painter,
            shape,
            pitch_range,
            Rect::from_min_size(pos2(x, clip_y), vec2(width, clip_h)),
            clip_corners(left_edge, right_edge),
            original_x,
            original_width,
            alpha,
        );
    }

    /// Tints the stretches of the active marquee that don't fall under any
    /// clip, on the marqueed track lanes only — the "empty space" half of the
    /// marquee tint `draw_clip_body` paints onto clip bodies (same base tint
    /// level, `theme::fg_dim()` — a neutral tone, not the track colour, so the
    /// marquee reads as one unified selection regardless of which tracks it
    /// spans). Full lane-row height — unlike a clip body's
    /// `clip_body_band` inset — so the selection reads as extending straight
    /// through the gap rather than a phantom card. Called from
    /// `rendering/mod.rs` between `draw_time_selection` and
    /// `draw_arranger_view`, so clip bodies paint over it wherever they
    /// exist. No-op with no active marquee.
    pub(super) fn draw_time_selection_gaps(&self, painter: &Painter, rect: Rect) {
        let Some(sel) = self
            .gesture
            .time_selection
            .filter(|sel| sel.has_tick_range())
        else {
            return;
        };

        let layout = self.arranger_layout();
        let clip_area_top = rect.min.y + layout.tracks_top();
        let lane_h = layout.lane_h;
        let content_x = self.content_origin_x();
        let content_right = self.content_right_x();

        for track_idx in sel.track_start..=sel.track_end {
            let covered: Vec<(i32, i32)> = self
                .render
                .clip_shapes
                .iter()
                .filter(|shape| shape.track_idx() == track_idx)
                .map(|shape| (shape.start_tick(), shape.end_tick()))
                .collect();

            let lane_y = clip_area_top + track_idx as f32 * lane_h;
            let tint = theme::fg_dim().gamma_multiply(0.16);

            for (gap_start, gap_end) in gap_spans(&covered, sel.start, sel.end) {
                let x = self.tick_to_screen_x(gap_start).max(content_x);
                let end_x = self.tick_to_screen_x(gap_end).min(content_right);
                if end_x <= x {
                    continue;
                }
                painter.rect_filled(
                    Rect::from_min_size(pos2(x, lane_y), vec2(end_x - x, lane_h)),
                    CornerRadius::ZERO,
                    tint,
                );
            }
        }
    }

    /// Draws `track_idx`'s name on its header's name row `row`, cut with an
    /// ellipsis to the row — or, while unnamed, its number (its position,
    /// so it follows a remove above it). Both in one tone,
    /// [`TRACK_NAME_LIFT`] above the header's other text, so naming a track
    /// never changes its weight. A thin upright bar of the track's colour
    /// before it ([`name_row_split`]), the column's one mark of which track
    /// is which: full strength, as the clips beside it wear the colour. The
    /// name itself not under an open rename field, which draws over its part
    /// of the row; the swatch stays.
    fn draw_track_name(&self, painter: &Painter, track_idx: usize, row: Rect) {
        let (swatch, row) = name_row_split(row);
        painter.rect_filled(
            swatch.round_to_pixels(painter.pixels_per_point()),
            CornerRadius::same(1),
            self.track_color(track_idx),
        );
        if self.renaming_track() == Some(track_idx) {
            return;
        }
        let label = match &self.tracks[track_idx].name {
            Some(name) => name.clone(),
            None => track_number_label(track_idx),
        };
        let format = TextFormat {
            font_id: FontId::proportional(TRACK_NAME_FONT_SIZE),
            color: track_name_color(),
            ..Default::default()
        };
        draw_truncated(
            painter,
            pos2(row.min.x, row.center().y),
            LayoutJob::single_section(label, format),
            row.width(),
        );
    }

    /// Draws `track_idx`'s meter in the strip `rect` (`track_meter`): a
    /// plugin track's two channel bars side by side, or a MIDI track's one
    /// bar centred.
    fn draw_track_meter(&self, painter: &Painter, track_idx: usize, rect: Rect) {
        match self.track_meter(track_idx, monotonic_nanos()) {
            TrackMeter::Audio(bars) => {
                for (bar, rect) in bars.iter().zip(meter_channel_rects(rect)) {
                    draw_meter_bar(painter, bar, rect, true);
                }
            }
            TrackMeter::Midi(bar) => {
                draw_meter_bar(painter, &bar, meter_centre_rect(rect), false);
            }
        }
    }

    /// Draws `track_idx`'s S (solo) and M (mute) toggle buttons, square. Off,
    /// both wear the mix bars' trough fill (`chip_fill`) edged by a groove
    /// (`draw_chip_groove`) and a dim label; on, `theme::track_solo()` /
    /// `theme::track_mute()` at full opacity with the label knocked out to the
    /// canvas colour. Shown for every track, unlike the instrument-only bars,
    /// and so is the output chip right of them (`draw_output_chip`).
    fn draw_track_header_buttons(
        &self,
        painter: &Painter,
        track_idx: usize,
        rects: &TrackHeaderRects,
    ) {
        for (rect, label, on, on_fill) in [
            (
                rects.solo,
                "S",
                self.track_soloed(track_idx),
                theme::track_solo(),
            ),
            (
                rects.mute,
                "M",
                self.track_muted(track_idx),
                theme::track_mute(),
            ),
        ] {
            draw_toggle_chip(painter, rect, label, on.then_some(on_fill), theme::fg_dim());
        }
        self.draw_output_chip(painter, track_idx, rects.output);
    }

    /// Draws `track_idx`'s two header bars: volume (fills left→right along the
    /// fader taper) above pan (fills from the centre outward), drawn as the
    /// knobs are: the fill in the dial's trough tone (`fg_dim` at
    /// [`TROUGH_ALPHA`]), the same on every track, with a pointer in `fg` at
    /// the value ([`draw_mix_bar_pointer`]; `030-ui-design.md` § Arranger Track
    /// Header). The track's colour stays out of the column: its clips beside
    /// it carry it. Readout is
    /// right-aligned so no text measurement is needed.
    fn draw_track_mix_bars(&self, painter: &Painter, track_idx: usize, bars: &TrackHeaderRects) {
        let volume_db = self.track_volume_db(track_idx);
        let pan = self.track_pan(track_idx);

        // Trough: the header chips' fill (`chip_fill`), the same neutral on a
        // selected track's tinted header.
        let trough = chip_fill();
        let fill = trough.lerp_to_gamma(theme::fg_dim(), TROUGH_ALPHA);
        let font = FontId::proportional(CHIP_FONT_SIZE);

        // --- Volume ---
        painter.rect_filled(bars.volume, CornerRadius::ZERO, trough);
        draw_chip_groove(painter, bars.volume);
        let frac = mix::fader_pos_from_db(volume_db).clamp(0.0, 1.0);
        if frac > 0.0 {
            painter.rect_filled(
                Rect::from_min_size(
                    bars.volume.min,
                    vec2(bars.volume.width() * frac, bars.volume.height()),
                ),
                CornerRadius::ZERO,
                fill,
            );
        }
        draw_mix_bar_pointer(
            painter,
            bars.volume,
            bars.volume.min.x + bars.volume.width() * frac,
        );
        let vol_text = if volume_db <= mix::MIN_DB {
            "-inf".to_string()
        } else {
            format!("{volume_db:.1}")
        };
        painter.text(
            pos2(bars.volume.max.x - 3.0, bars.volume.center().y),
            Align2::RIGHT_CENTER,
            vol_text,
            font.clone(),
            theme::fg(),
        );

        // --- Pan ---
        painter.rect_filled(bars.pan, CornerRadius::ZERO, trough);
        draw_chip_groove(painter, bars.pan);
        let mid_x = bars.pan.center().x;
        let half = bars.pan.width() * 0.5 * pan.abs().min(1.0);
        let pan_x = if pan < 0.0 {
            mid_x - half
        } else {
            mid_x + half
        };
        if pan.abs() > f32::EPSILON {
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(pan_x.min(mid_x), bars.pan.min.y),
                    pos2(pan_x.max(mid_x), bars.pan.max.y),
                ),
                CornerRadius::ZERO,
                fill,
            );
        }
        // Centre tick, always drawn; the pointer covers it at C.
        painter.vline(
            mid_x,
            bars.pan.min.y..=bars.pan.max.y,
            Stroke::new(1.0_f32, theme::separator()),
        );
        draw_mix_bar_pointer(painter, bars.pan, pan_x);
        let amount = (pan * 50.0).round() as i32;
        let pan_text = if amount == 0 {
            "C".to_string()
        } else if amount < 0 {
            format!("{}L", -amount)
        } else {
            format!("{amount}R")
        };
        painter.text(
            pos2(bars.pan.max.x - 3.0, bars.pan.center().y),
            Align2::RIGHT_CENTER,
            pan_text,
            font,
            theme::fg(),
        );
    }

    /// Paints one clip body `body` with rounded `corners`: fill, tint, the
    /// marquee highlight, the header with its accent line, mute dimming and
    /// the note thumbnail, showing the pitches `pitch_range` (`None` with no
    /// notes to draw). `alpha` scales every fill (1.0 for a real clip;
    /// `CLIP_GHOST_ALPHA` for the band-drag ghost, which also skips the
    /// marquee highlight — a ghost is part of no selection).
    #[allow(clippy::too_many_arguments)]
    fn draw_clip_body(
        &self,
        painter: &Painter,
        shape: &ClipShape,
        pitch_range: Option<(f32, f32)>,
        body: Rect,
        corners: CornerRadius,
        original_x: f32,
        original_width: f32,
        alpha: f32,
    ) {
        const MARQUEE_TINT: f32 = 0.32;
        const BODY_TINT: f32 = 0.16;
        let base = self.track_color(shape.track_idx());
        let is_muted = shape.is_muted();
        // The header is a quiet wash with one crisp line of full track
        // colour along its top: the colour signal comes from the line, so the
        // `CLIP_HEADER_H` (20px) strip itself stays calm in a lane packed
        // with clips. A muted clip is dimmer still. Untouched by
        // `time_selection` — the marquee highlight below is the only
        // selection signal a clip ever carries.
        let (header_alpha, accent_alpha) = if is_muted { (0.12, 0.35) } else { (0.28, 1.0) };
        // Notes are the clip's content, so they are its brightest part: the
        // track colour lifted towards the text colour, opaque. Muted, they
        // dim as a muted note does in the piano roll.
        let note_scale = if is_muted { 0.35 } else { 1.0 };

        // Fills the part of the body inside `part`, following its rounded
        // outline (`rounded_body_part`).
        let fill_part = |part: Rect, color: Color32| {
            let points = rounded_body_part(body, corners, part);
            if points.len() >= 3 {
                painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            }
        };

        // Clip body background
        painter.rect_filled(body, corners, theme::bg_panel().gamma_multiply(alpha));
        // Tint: every clip reads the same flat way, tinted with its own
        // track colour like the header strip below — a clip that isn't part
        // of an active marquee must render exactly as if there were no
        // selection at all, full stop. There is deliberately no per-clip
        // "selected" look: the lead clip the model tracks for `Shift+Tab` /
        // `/` gets no visual, because a highlighted clip promises that
        // Delete/Duplicate/Cut act on it and here they never do — only the
        // marquee is read by those. An active, real-tick-width marquee
        // (`TimeSelectionRect::has_tick_range` — a zero-width one has no time
        // range to visualize) paints one highlight on top, scoped tightly to
        // the sub-rect that actually overlaps the marquee's tick range
        // **and** whose track falls inside the marquee's track range.
        // Nothing outside that sub-rect is touched, on this clip or any
        // other: earlier revisions dimmed the *whole* body of every clip in
        // the project as a "second signal", which read as the entire
        // arranger going flat gray the moment any drag started. The
        // highlight uses a neutral `theme::fg_dim()` base rather than the
        // track colour, so a marquee spanning several tracks still reads as
        // one unified selection rather than a patchwork of per-track tints.
        // See `020-views-and-state.md`.
        painter.rect_filled(body, corners, base.gamma_multiply(BODY_TINT * alpha));
        if alpha >= 1.0
            && let Some(sel) = self
                .gesture
                .time_selection
                .filter(|sel| sel.has_tick_range())
        {
            let in_track_range = (sel.track_start..=sel.track_end).contains(&shape.track_idx());
            if in_track_range
                && let Some((ov_start, ov_end)) =
                    tick_overlap(shape.start_tick(), shape.end_tick(), sel.start, sel.end)
            {
                let ov_x = self
                    .tick_to_screen_x(ov_start)
                    .clamp(body.left(), body.right());
                let ov_end_x = self
                    .tick_to_screen_x(ov_end)
                    .clamp(body.left(), body.right());
                if ov_end_x > ov_x {
                    fill_part(
                        body.with_min_x(ov_x).with_max_x(ov_end_x),
                        theme::fg_dim().gamma_multiply(MARQUEE_TINT),
                    );
                }
            }
        }
        // Header strip, and its accent line along the clip's top edge
        fill_part(
            body.with_max_y(body.top() + CLIP_HEADER_H),
            base.gamma_multiply(header_alpha * alpha),
        );
        fill_part(
            body.with_max_y(body.top() + CLIP_ACCENT_LINE_H),
            base.gamma_multiply(accent_alpha * alpha),
        );

        let body_top = body.top() + CLIP_HEADER_H + THUMBNAIL_INSET_Y;
        let body_h = (body.height() - CLIP_HEADER_H - 2.0 * THUMBNAIL_INSET_Y).max(0.0);

        // Draw static and live note thumbnails whenever there is a body to
        // draw them in. No minimum clip width: at 32 bars per viewport a
        // one-beat clip — the natural product of a marqueed-piece move or
        // the sliver a carve leaves behind — is only ~10-14px wide, and a
        // width gate here made exactly those clips render note-less while
        // their siblings two beats wide kept theirs. `draw_thumb` already
        // clamps every bar to the drawn rect with a 1px minimum, so narrow
        // clips degrade to slivers rather than needing a cut-off.
        if body_h > 0.0
            && let Some(pitch_range) = pitch_range
        {
            self.draw_note_thumbnails(
                painter,
                shape,
                pitch_range,
                base.lerp_to_gamma(theme::fg(), THUMBNAIL_NOTE_LIFT)
                    .gamma_multiply(note_scale * alpha),
                body_top,
                body_h,
                original_x,
                original_width,
                body,
            );
        }
    }

    /// Draw the clip's note thumbnails in `note_color`, cut to `body`'s
    /// left and right edges.
    #[allow(clippy::too_many_arguments)]
    fn draw_note_thumbnails(
        &self,
        painter: &Painter,
        shape: &ClipShape,
        pitch_range: (f32, f32),
        note_color: Color32,
        body_top: f32,
        body_h: f32,
        original_x: f32,
        original_width: f32,
        body: Rect,
    ) {
        let note_h = thumbnail_note_h(body_h);
        // Each thumbnail's x_start and x_end are normalised over the clip.
        for &(x_start, x_end, note) in shape.note_thumbnails() {
            let nx_start = original_x + x_start * original_width;
            let nx_end = (original_x + x_end * original_width).max(nx_start + 1.0);
            let draw_x = nx_start.max(body.left());
            let draw_end = nx_end.min(body.right());
            if draw_end <= draw_x {
                continue;
            }

            let pitch_frac = thumbnail_pitch_frac(note, pitch_range);
            let ny = thumbnail_note_y(body_top, body_h, note_h, pitch_frac);
            painter.rect_filled(
                Rect::from_min_size(pos2(draw_x, ny), vec2(draw_end - draw_x, note_h)),
                CornerRadius::ZERO,
                note_color,
            );
        }
    }
}

/// The pointer of a volume or pan bar: a [`MIX_BAR_POINTER_W`] line in `fg`
/// across the bar at `x` ([`mix_bar_pointer_x`]). Drawn at every value, as a
/// knob's pointer is, centre pan included.
fn draw_mix_bar_pointer(painter: &Painter, bar: Rect, x: f32) {
    let (left, right) = mix_bar_pointer_x(bar.x_range(), x, painter.pixels_per_point());
    painter.rect_filled(
        Rect::from_x_y_ranges(left..=right, bar.y_range()),
        CornerRadius::ZERO,
        theme::fg(),
    );
}

/// The left and right edges of a bar's pointer centred on `x`: held inside
/// `bar` so `-inf` and hard left/right still show it whole, and its left edge
/// snapped to a physical pixel (1.5pt is three on Retina, so snapping the
/// centre would leave both edges on half pixels and blur them).
fn mix_bar_pointer_x(bar: Rangef, x: f32, pixels_per_point: f32) -> (f32, f32) {
    let left = (x - MIX_BAR_POINTER_W * 0.5).clamp(bar.min, bar.max - MIX_BAR_POINTER_W);
    let left = (left * pixels_per_point).round() / pixels_per_point;
    (left, left + MIX_BAR_POINTER_W)
}

/// Grid-area background fill for one unselected track lane: `theme::bg()`
/// nudged a few RGB steps *brighter* (luminance, not alpha, so it works the
/// same across every palette) so the darker `grid_seam_color()` grooves
/// stand out against it. The selected lane swaps this for a low accent tint.
/// Used for the track lanes and the performance lane alike.
pub(super) fn lane_grid_fill(is_selected: bool, accent: Color32) -> Color32 {
    if is_selected {
        accent.gamma_multiply(0.12)
    } else {
        shifted_rgb(theme::bg(), 5)
    }
}

/// Draws one meter bar in `rect`, bottom-up: the trough the mix bars use,
/// with, on an audio meter (`zero_db_mark`), a faint 1px mark at 0 dBFS that
/// the bars cover as they pass it, the peak in a dimmer tone, the level (RMS, or a MIDI track's velocity) in
/// `fg_dim` in front of it, then the 1px peak-hold line. Neutral, not the
/// track's colour, so it sits back; the hold line alone turns `track_mute`
/// red while it holds a clip.
fn draw_meter_bar(painter: &Painter, bar: &MeterBar, rect: Rect, zero_db_mark: bool) {
    let trough = chip_fill();
    let bright = theme::fg_dim();
    painter.rect_filled(rect, CornerRadius::same(1), trough);
    // Whole pixels, so a bar doesn't shimmer at fractional heights.
    let top = |height: f32| rect.max.y - (rect.height() * height).round();
    // A 1px line from `y` across the bar.
    let line_at = |y: f32| Rect::from_min_max(pos2(rect.min.x, y), pos2(rect.max.x, y + 1.0));
    if zero_db_mark {
        painter.rect_filled(
            line_at(top(TRACK_METER_ZERO_DB_HEIGHT)),
            CornerRadius::ZERO,
            bright.lerp_to_gamma(trough, 0.75),
        );
    }
    for (height, color) in [
        (bar.peak, bright.lerp_to_gamma(trough, 0.5)),
        (bar.level, bright),
    ] {
        if height > 0.0 {
            let fill = Rect::from_min_max(pos2(rect.min.x, top(height)), rect.max);
            painter.rect_filled(fill, CornerRadius::same(1), color);
        }
    }
    if let Some((height, clipped)) = bar.hold {
        let color = if clipped { theme::track_mute() } else { bright };
        painter.rect_filled(
            line_at(top(height).min(rect.max.y - 1.0)),
            CornerRadius::ZERO,
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_is_centred_on_the_value_with_its_left_edge_on_a_pixel() {
        let bar = Rangef::new(10.0, 110.0);
        let (left, right) = mix_bar_pointer_x(bar, 60.3, 2.0);
        assert_eq!(left * 2.0, (left * 2.0).round());
        assert!((right - left - MIX_BAR_POINTER_W).abs() < 1e-6);
        assert!(((left + right) * 0.5 - 60.3).abs() < 0.5);
    }

    #[test]
    fn the_pointer_stays_inside_the_bar_at_either_end() {
        let bar = Rangef::new(10.0, 110.0);
        assert_eq!(mix_bar_pointer_x(bar, 10.0, 2.0).0, 10.0);
        assert_eq!(mix_bar_pointer_x(bar, 110.0, 2.0).1, 110.0);
    }
}
