//! All of `Display`'s painting, split by surface: `arranger.rs` (the clip
//! timeline + track headers), `clip_view.rs` (the piano roll), `wheel_lane.rs`
//! (its lower lane's switch and wheel curves), `piano_keys.rs`
//! (the keyboard gutter), `timeline.rs` (the ruler / region strip),
//! `overlays.rs` (cursor line, playhead), `modals/` (the settings
//! modal, the plugin-restore overlay and the project dialogs), `browser.rs`
//! (the browser side panel), `knob_panel.rs` (the knob panel beside the clip
//! view), `output_menu.rs` (a track header's output chip and its menu),
//! `markers.rs` (the arranger's marker strip), `automation_lane.rs` (the
//! arranger's automation lane). This file owns `render` — the per-frame entry — and the
//! shared layout maths. See `030-ui-design.md`.

mod arranger;
mod automation_lane;
mod browser;
mod clip_view;
mod knob_panel;
mod markers;
mod modals;
mod output_menu;
mod overlays;
mod overview;
mod performance_lane;
mod piano_keys;
mod timeline;
mod wheel_lane;

pub(in crate::view::display) use performance_lane::GutterControl;

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::io::Write;
use std::time::{Duration, Instant};

use egui::{
    Align2, CentralPanel, Color32, CornerRadius, CursorGrab, CursorIcon, FontId, Frame, Painter,
    Pos2, Rect, Shape, Stroke, StrokeKind, ViewportCommand, emath::TSTransform, pos2, vec2,
};

use super::state::scrolled_offset;
use super::*;
use crate::core::agent::remove_socket;
use crate::core::audio::meter::{ChannelLevel, amplitude_db};
use crate::core::config::MAX_TRACKS;
use crate::core::plugin_host::exit_without_destructors;
use crate::core::time::monotonic_nanos;
use crate::models::automation::move_in_force;
use crate::models::clip::{ClipEdge, min_max};
use crate::view::appkit::sync_menu_shortcuts;

use self::arranger::{lane_grid_fill, track_name_color};
use self::wheel_lane::moves_in_lane;

/// `theme::accent()` when `highlighted` (the focused section, the row under
/// the cursor), else `idle`. Shared by the modals and the browser panel.
fn accent_if(highlighted: bool, idle: Color32) -> Color32 {
    if highlighted { theme::accent() } else { idle }
}

/// A toggle control's icon colour — the footer's panel toggle, the header's
/// keyboard and `?` chips: `accent` while `on`, else `fg` under the pointer
/// and `fg_dim` at rest. The hover stays neutral so it can't be mistaken for
/// on.
fn toggle_icon_color(on: bool, hovered: bool) -> Color32 {
    accent_if(
        on,
        if hovered {
            theme::fg()
        } else {
            theme::fg_dim()
        },
    )
}

/// The toggle icons' outline and divider width (the footer's panel toggle,
/// the header's piano): 3px on Retina, like the lane seams.
const TOGGLE_ICON_STROKE: f32 = 1.5;
/// The toggle icons' corner radius.
const TOGGLE_ICON_RADIUS: u8 = 2;

/// How often the UI wakes while the transport is stopped, so the header's
/// DSP meter keeps reading the audio load rather than freezing between input
/// events. See `030-ui-design.md` § Rendering Performance.
const DSP_IDLE_REFRESH: Duration = Duration::from_millis(250);

/// The UI's frame period while anything moves on its own: ~30 fps while the
/// transport runs, and while a track meter falls. See `030-ui-design.md`
/// § Rendering Performance.
const MOVING_FRAME: Duration = Duration::from_millis(33);

/// Thickness of the accent along the top of the docked pane with the
/// keyboard: 2 physical pixels on Retina. 2pt until 2026-12-02, when right
/// above the arranger's overview strip it competed with the strip and
/// crowded the top of the pane.
const FOCUS_EDGE_W: f32 = 1.0;

/// The keyboard-focus edge: along the top of the focused docked pane, right
/// of its column (`draw_pane_split`), or of the track-header column, the knob panel or the
/// browser panel while it has the keyboard (`draw_column_focus_edge`,
/// `draw_browser`); under the selected knob's label; and the rename field's
/// outline.
pub(super) fn focus_edge_stroke() -> Stroke {
    Stroke::new(FOCUS_EDGE_W, theme::accent().gamma_multiply(0.7))
}

/// The y of the focus edge along the top of a pane or column at `top`: the
/// stroke wholly above it, ending on the top. Centred on the top, as it was
/// until 2026-11-29, its lower half covered whatever the pane drew in its
/// first pixels (the overview's view box); in the gap above, it lies in the
/// header gap (`HEADER_TIMELINE_GAP_Y`) or the docked panes' (`PANE_GAP_Y`).
fn focus_edge_y(top: f32) -> f32 {
    top - FOCUS_EDGE_W * 0.5
}

/// A control's edge in a modal — a text field, Save As's dropdown and `+`:
/// the focus edge while it has the keyboard, else the modal outline
/// (`Display::modal_outline`).
pub(super) fn control_edge(focused: bool) -> Stroke {
    if focused {
        focus_edge_stroke()
    } else {
        Stroke::new(1.0, theme::separator())
    }
}

/// Shades `rect` outside the span `inside_x` (screen x, left to right) in
/// the window's darkest background at `alpha`, so what lies outside a window
/// sinks back: the clip view's grid outside the clip window. Either side is
/// skipped when empty.
pub(super) fn shade_outside(painter: &Painter, rect: Rect, inside_x: (f32, f32), alpha: f32) {
    let shade = theme::bg().gamma_multiply(alpha);
    for (left, right) in [(rect.min.x, inside_x.0), (inside_x.1, rect.max.x)] {
        if right > left {
            painter.rect_filled(
                Rect::from_min_max(pos2(left, rect.min.y), pos2(right, rect.max.y)),
                CornerRadius::ZERO,
                shade,
            );
        }
    }
}

/// An arc of radius `r` about `center` from screen angle `from` to `to`
/// (clockwise, screen y pointing down), stroked with `stroke`: a knob's
/// value arc, the browser's refresh arrow.
pub(super) fn arc(center: Pos2, r: f32, from: f32, to: f32, stroke: Stroke) -> Shape {
    let segments = ((to - from) / TAU * ARC_SEGMENTS_PER_TURN).ceil().max(1.0) as usize;
    let points = (0..=segments)
        .map(|i| {
            let angle = from + (to - from) * i as f32 / segments as f32;
            pos2(center.x + r * angle.cos(), center.y + r * angle.sin())
        })
        .collect();
    Shape::line(points, stroke)
}

/// An arc's points per full turn: smooth at the largest knob dial.
const ARC_SEGMENTS_PER_TURN: f32 = 48.0;

/// A `+` of two `half`-long strokes about `centre` — the browser's and Save
/// As's new-folder buttons — on whole points, so the lines land on whole
/// pixels on Retina.
pub(super) fn draw_plus(painter: &Painter, centre: Pos2, half: f32, stroke: Stroke) {
    let c = centre.round();
    painter.line_segment([c - vec2(half, 0.0), c + vec2(half, 0.0)], stroke);
    painter.line_segment([c - vec2(0.0, half), c + vec2(0.0, half)], stroke);
}

/// Vertical geometry of the arranger's marker strip, its reserved
/// performance-lane row and the track lanes below them, computed once and shared by drawing
/// (`draw_arranger_backgrounds` / `draw_arranger_view`) and hit-testing
/// (`track_idx_at`/`performance_lane_hit_at`) so they can never drift apart.
///
/// The lanes sit in a viewport (`lanes_top`, `viewport_h` tall) that
/// scrolls vertically once they no longer fit (`ARRANGER_MIN_LANE_H`);
/// `tracks_top()` has the scroll applied, so it can lie above `lanes_top`.
pub(super) struct ArrangerLayout {
    /// Top y of the marker strip, right under the timeline strip
    /// (`archive/600-markers.md` decision 2).
    pub(super) markers_top: f32,
    /// Height of the marker strip.
    pub(super) markers_h: f32,
    /// Top y of the performance-lane row, right under the marker strip.
    pub(super) performance_lane_top: f32,
    /// Height of the performance-lane row.
    pub(super) performance_lane_h: f32,
    /// Top y of the lane viewport, right under the performance lane.
    pub(super) lanes_top: f32,
    /// Height of the lane viewport, down to the bottom of the arranger.
    pub(super) viewport_h: f32,
    /// How far the lanes are scrolled — `RenderState::arranger_scroll_y`,
    /// clamped to `0.0..=max_scroll_y`.
    pub(super) scroll_y: f32,
    /// Furthest the lanes can scroll (`arranger_max_scroll_y`).
    pub(super) max_scroll_y: f32,
    /// Per-lane height.
    pub(super) lane_h: f32,
    /// How many tracks there are.
    pub(super) track_count: usize,
    /// Height of the `+` row under the last lane (`ADD_TRACK_ROW_H`), `0.0`
    /// at `MAX_TRACKS`, where there is nothing to add.
    pub(super) add_row_h: f32,
}

impl ArrangerLayout {
    /// Top y of the first track lane, scrolled.
    pub(super) fn tracks_top(&self) -> f32 {
        self.lanes_top - self.scroll_y
    }

    /// Top y of `track_idx`'s lane.
    pub(super) fn lane_top(&self, track_idx: usize) -> f32 {
        self.tracks_top() + track_idx as f32 * self.lane_h
    }

    /// Top y of the `+` row, right under the last lane.
    pub(super) fn add_row_top(&self) -> f32 {
        self.lane_top(self.track_count)
    }

    /// The track whose lane holds screen `y`, clamped to the last at the
    /// bottom (float division can round the last lane's y range short by a
    /// hair); `None` above the viewport (the timeline strip, the
    /// performance lane, a lane scrolled up under them).
    pub(super) fn track_at(&self, y: f32) -> Option<usize> {
        if y < self.lanes_top {
            return None;
        }
        let idx = ((y - self.tracks_top()) / self.lane_h) as usize;
        Some(idx.min(self.track_count - 1))
    }

    /// The gap between lanes nearest screen `y`: gap *n* is above track *n*,
    /// the last one below the last track. Where a dragged track would go.
    pub(super) fn gap_at(&self, y: f32) -> usize {
        // A negative float casts to 0.
        let gap = ((y - self.tracks_top()) / self.lane_h).round() as usize;
        gap.min(self.track_count)
    }

    /// [`track_at`](Self::track_at) inside the viewport only: `None` below
    /// it too, where a lane scrolled down runs on under the automation lane
    /// (`archive/730-track-automation.md` decision 31). The bottom is the viewport's,
    /// never the last lane's, so its last pixel row still hits.
    pub(super) fn track_in_viewport_at(&self, y: f32) -> Option<usize> {
        let (_, bottom) = self.lanes_y_span();
        self.track_at(y).filter(|_| y < bottom)
    }

    /// The lane viewport's top and bottom screen y: the band whose edges
    /// the drag auto-scroll watches (`input/edge_scroll.rs`).
    pub(super) fn lanes_y_span(&self) -> (f32, f32) {
        (self.lanes_top, self.lanes_top + self.viewport_h)
    }

    /// `painter` clipped to the lane viewport (offset to `rect`) — the one
    /// painter for everything drawn in the lanes, so a scrolled lane never
    /// paints over the performance lane or the timeline strip.
    pub(super) fn lanes_painter(&self, painter: &Painter, rect: Rect) -> Painter {
        let top = rect.min.y + self.lanes_top;
        let lanes = Rect::from_x_y_ranges(rect.x_range(), top..=(top + self.viewport_h));
        painter.with_clip_rect(lanes.intersect(painter.clip_rect()))
    }
}

/// Shortest an arranger lane gets: the track header's stack — name row,
/// S/M row and bars (71px, `track_header_rects`) — with room around it. Below this the lanes stop
/// shrinking and the arranger scrolls vertically instead.
pub(super) const ARRANGER_MIN_LANE_H: f32 = 80.0;

/// Height of the slim `+` row under the last lane — a click on it adds a
/// track at the end.
pub(super) const ADD_TRACK_ROW_H: f32 = 22.0;

/// Pure core of [`Display::track_snapped_tick_at`]: of the `(tick,
/// screen_x)` grid line and clip edges, the tick of the one nearest
/// `pointer_x`, the earlier tick on a tie. The edges have no reach of their
/// own: a nearest-target rule only ever moves the result the way the pointer
/// moves, where an edge with a reach and the grid behind it made the cursor
/// line jump back and forth past the edge (2026-11-19).
fn nearest_snap_tick(
    pointer_x: f32,
    grid: (i32, f32),
    edges: impl IntoIterator<Item = (i32, f32)>,
) -> i32 {
    let distance = |(tick, x): (i32, f32)| (tick, (pointer_x - x).abs());
    edges
        .into_iter()
        .map(distance)
        .fold(distance(grid), |best, target| {
            let nearer = target.1.total_cmp(&best.1).then(target.0.cmp(&best.0));
            if nearer.is_lt() { target } else { best }
        })
        .0
}

/// Pure core of [`Display::pointer_tick_at`] in the clip view: where a click
/// that snapped to `snapped` puts the clip cursor. Held to `limits`, how far
/// the clip's end can go (`edge_reach`), and past `reach_end`, where the clip
/// or its last kept note ends, to what is on screen (up to `view_end`): the
/// last `grid` line there, or `reach_end` itself. So the room after a clip
/// takes a click only where it shows, and with a clip that fills the width,
/// its end off the grid, a click by the end lands on the end and not on the
/// grid line out of view after it.
fn clip_click_tick(
    snapped: i32,
    grid: i32,
    limits: (i32, i32),
    reach_end: i32,
    view_end: i32,
) -> i32 {
    let tick = if snapped > reach_end && snapped > view_end {
        (snapped - grid).max(reach_end)
    } else {
        snapped
    };
    tick.clamp(limits.0, limits.1)
}

/// The clip edges [`Display::track_snapped_tick_at`] snaps to on
/// `track_idx`, from `(track, clip id, (start, end))` per clip: every
/// clip's start and end there, but the clip a resize drag is moving with
/// its edges as they were at the press, so the dragged edge can go back to
/// where it started and never catches on where it is now.
fn snap_edge_ticks(
    clips: impl Iterator<Item = (usize, Uuid, (i32, i32))>,
    track_idx: usize,
    resize: Option<ClipResizeDrag>,
) -> impl Iterator<Item = i32> {
    let resized = resize.filter(|drag| drag.track_idx == track_idx);
    clips
        .filter(move |&(track, id, _)| {
            track == track_idx && resized.is_none_or(|drag| id != drag.clip_id)
        })
        .map(|(_, _, ticks)| ticks)
        .chain(resized.map(|drag| drag.ticks_at_press))
        .flat_map(|(start, end)| [start, end])
}

/// The `+` row's height with `track_count` tracks: gone at `MAX_TRACKS`.
fn arranger_add_row_h(track_count: usize) -> f32 {
    if track_count < MAX_TRACKS {
        ADD_TRACK_ROW_H
    } else {
        0.0
    }
}

/// Per-lane height for `track_count` lanes in a viewport `viewport_h` tall
/// over an `add_row_h` `+` row: an even share of what the row leaves, never
/// below `ARRANGER_MIN_LANE_H`.
fn arranger_lane_h(viewport_h: f32, track_count: usize, add_row_h: f32) -> f32 {
    ((viewport_h - add_row_h) / track_count.max(1) as f32).max(ARRANGER_MIN_LANE_H)
}

/// Furthest the lanes scroll: the `+` row's bottom (the last lane's, without
/// one) on the viewport's bottom edge; `0.0` when they all fit.
fn arranger_max_scroll_y(viewport_h: f32, lane_h: f32, track_count: usize, add_row_h: f32) -> f32 {
    (lane_h * track_count as f32 + add_row_h - viewport_h).max(0.0)
}

/// The scroll that shows the content span `[top, top + height)` whole (a
/// lane, or the last lane with the `+` row under it), moving `scroll_y` only
/// as far as needed — nothing when it is already in view; its top wins when
/// the span is taller than the viewport.
fn arranger_scroll_y_to_show(scroll_y: f32, viewport_h: f32, top: f32, height: f32) -> f32 {
    let bottom = top + height;
    if top < scroll_y {
        top
    } else if bottom > scroll_y + viewport_h {
        (bottom - viewport_h).min(top)
    } else {
        scroll_y
    }
}

/// Screen rects of one track header's controls: the name row on top, then
/// the **S**/**M** button row, then the volume and pan bars, with the meter
/// beside them all. See
/// `Display::track_header_rects`.
pub(super) struct TrackHeaderRects {
    /// The name row: the track's name, or its number while unnamed. A
    /// double-click on it opens the rename field, drawn over it.
    pub(super) name: Rect,
    /// The **S** button.
    pub(super) solo: Rect,
    /// The **M** button.
    pub(super) mute: Rect,
    /// The output chip right of **M**, to the column's right edge: `Ch 3`
    /// or the plugin's name; a click opens the output menu.
    pub(super) output: Rect,
    /// The volume bar.
    pub(super) volume: Rect,
    /// The pan bar.
    pub(super) pan: Rect,
    /// The meter: a thin strip right of the controls, in the column's right
    /// padding, the lane's height less [`TRACK_HEADER_PAD_Y`] at each end.
    /// Drawn with its ends moved onto whole pixels the same distance from
    /// the lane seams in every lane ([`seam_inset_band`]).
    pub(super) meter: Rect,
}

/// Height of one track-header mix bar.
const TRACK_MIX_BAR_H: f32 = 13.0;
/// Vertical gap between the two track-header mix bars.
const TRACK_MIX_BAR_GAP: f32 = 5.0;

/// Height of a clip's full-opacity accent header strip at the top of its lane.
/// Doubles as the clip edge drag-resize *grab band*: only a press landing
/// within this strip starts an edge resize (`clip_resize_band`), so a press
/// lower down — e.g. right between two touching clips — still places the
/// cursor / starts a time selection instead of being swallowed by the edge
/// hit-test. Drawing (`draw_clip_body`) and the grab band must use this one
/// constant so the visible affordance and the draggable area can never drift.
/// See `030-ui-design.md`.
pub(super) const CLIP_HEADER_H: f32 = 20.0;

/// Lane fill left showing between a lane seam's edge and a clip body, top and
/// bottom — the breathing room that makes a clip read as a card floating in
/// its lane. Eye-tuned against the 1.5pt seam: the old fixed 3px inset left
/// 2.25px of lane on each side of a now-thinner seam (clips 6px apart across
/// a 1.5 groove), which read as too much margin.
const CLIP_SEAM_CLEARANCE: f32 = 1.25;

/// Vertical inset, top and bottom, between a clip body and its lane bounds in
/// the arranger, so clips read as cards floating in the lane with the groove
/// seams visible above and below rather than filling it edge to edge. Derived
/// from the seam: half of it intrudes into each lane (it is centred on the
/// boundary), plus `CLIP_SEAM_CLEARANCE` — so retuning `ARRANGER_LANE_SEAM_W`
/// carries the clip margin along. 2.0 at the current values; drawn as the
/// whole pixels nearest that, measured from the seams ([`clip_body_band`]).
/// Drawing-only (via `clip_body_band`, in `draw_arranger_view`): hit-testing —
/// clip selection and the `clip_resize_band` grab band — stays lane-relative,
/// and this inset is small enough that the drawn header still sits well inside
/// that band.
pub(super) const CLIP_V_INSET: f32 = ARRANGER_LANE_SEAM_W / 2.0 + CLIP_SEAM_CLEARANCE;

/// The pixel-snapped `[top, bottom)` screen-y span of a clip body within its
/// lane in the arranger: `CLIP_V_INSET` in from the lane bounds, in whole
/// physical pixels the same distance from the seams in every lane
/// ([`seam_inset_band`]). `draw_clip_body` goes through this so every clip's
/// edges are crisp and its gap to the seams is the same in every lane — an
/// unrounded inset antialiased the edges, and one rounded to whole points
/// left the gap a pixel off from lane to lane. Pure geometry, unit-tested.
pub(super) fn clip_body_band(lane_y: f32, lane_h: f32, ppp: f32) -> (f32, f32) {
    seam_inset_band(lane_y, lane_y + lane_h, CLIP_V_INSET, ppp)
}

/// Corner radius of an arranger clip body, in points. Small enough to keep
/// the flat card look, enough that a clip reads as an object rather than a
/// grid cell (`030-ui-design.md` § Clip Anatomy).
pub(super) const CLIP_CORNER_R: u8 = 3;

/// Height of the full-colour accent line along the top of a clip's header.
pub(super) const CLIP_ACCENT_LINE_H: f32 = 2.0;

/// The corners of a clip body: [`CLIP_CORNER_R`] at each end that is the
/// clip's own edge, square at an end the viewport cuts off (`left_edge` /
/// `right_edge` false), so a clip scrolled half out of view doesn't look as
/// if it ended at the view's edge. Pure, unit-tested.
pub(super) fn clip_corners(left_edge: bool, right_edge: bool) -> CornerRadius {
    let left = if left_edge { CLIP_CORNER_R } else { 0 };
    let right = if right_edge { CLIP_CORNER_R } else { 0 };
    CornerRadius {
        nw: left,
        sw: left,
        ne: right,
        se: right,
    }
}

/// Segments per corner arc in [`rounded_rect_outline`]: plenty at
/// [`CLIP_CORNER_R`].
const CORNER_ARC_STEPS: usize = 4;

/// The outline of `rect` drawn with `corners`, clockwise on screen, as a
/// convex polygon, each radius clamped to half the rect's shorter side as
/// egui clamps it. Pure, unit-tested.
fn rounded_rect_outline(rect: Rect, corners: CornerRadius) -> Vec<Pos2> {
    let max_r = rect.width().min(rect.height()) / 2.0;
    // Each corner's arc centre (from the corner, inwards) and starting angle,
    // in screen coordinates (y down): top-left, top-right, bottom-right,
    // bottom-left.
    let arcs = [
        (corners.nw, rect.left_top(), 1.0, 1.0, PI),
        (corners.ne, rect.right_top(), -1.0, 1.0, PI + FRAC_PI_2),
        (corners.se, rect.right_bottom(), -1.0, -1.0, 0.0),
        (corners.sw, rect.left_bottom(), 1.0, -1.0, FRAC_PI_2),
    ];
    let mut points = Vec::with_capacity(4 * (CORNER_ARC_STEPS + 1));
    for (r, corner, dx, dy, start) in arcs {
        let r = f32::from(r).min(max_r);
        if r <= 0.0 {
            points.push(corner);
            continue;
        }
        let centre = corner + vec2(dx * r, dy * r);
        for step in 0..=CORNER_ARC_STEPS {
            let t = start + FRAC_PI_2 * step as f32 / CORNER_ARC_STEPS as f32;
            points.push(centre + vec2(r * t.cos(), r * t.sin()));
        }
    }
    points
}

/// The part of the clip body `body`, drawn with `corners`, that lies inside
/// `part`, as a convex polygon: the clip's header, its accent line and the
/// marquee overlay, each following the body's own rounded outline wherever
/// it reaches it. A rect with rounded corners of its own can't: egui clamps
/// a rect's rounding to half its shorter side, so a 2pt accent line or a
/// few-pixel marquee overlay at a clip's end got smaller corners than the
/// body's and showed past its curve. A polygon on the same painter, not the
/// body's shape under a clip rect, since every clip-rect change starts a new
/// mesh (a draw call) in egui's tessellator. Fewer than three points when
/// nothing of the body is inside `part`. Pure, unit-tested.
pub(super) fn rounded_body_part(body: Rect, corners: CornerRadius, part: Rect) -> Vec<Pos2> {
    // Sutherland–Hodgman against each of `part`'s four edges in turn: the
    // outline is convex, so the cut is too.
    let mut points = rounded_rect_outline(body, corners);
    // (vertical edge, its coordinate, keep the side above it)
    let edges = [
        (true, part.left(), true),
        (true, part.right(), false),
        (false, part.top(), true),
        (false, part.bottom(), false),
    ];
    for (vertical, bound, keep_above) in edges {
        let coord = |p: Pos2| if vertical { p.x } else { p.y };
        let inside = |p: Pos2| (coord(p) >= bound) == keep_above || coord(p) == bound;
        let mut cut = Vec::with_capacity(points.len() + 2);
        for (i, &p) in points.iter().enumerate() {
            let prev = points[(i + points.len() - 1) % points.len()];
            if inside(p) != inside(prev) {
                let t = (bound - coord(prev)) / (coord(p) - coord(prev));
                cut.push(prev + (p - prev) * t);
            }
            if inside(p) {
                cut.push(p);
            }
        }
        points = cut;
        if points.is_empty() {
            break;
        }
    }
    points
}
/// Height of a note bar in an arranger clip's thumbnail for a note area
/// `body_h` tall: grows with the lane, from 2px in a short lane to 4px in a
/// tall one, whole points. Pure, unit-tested.
pub(super) fn thumbnail_note_h(body_h: f32) -> f32 {
    (body_h * 0.06).round().clamp(2.0, 4.0)
}

/// Top y of a `note_h`-tall thumbnail note bar at `pitch_frac` (0.0 lowest,
/// 1.0 highest) in a note area `[body_top, body_top + body_h)`: the lowest
/// pitch sits on the area's bottom edge, the highest on its top. Pure,
/// unit-tested.
pub(super) fn thumbnail_note_y(body_top: f32, body_h: f32, note_h: f32, pitch_frac: f32) -> f32 {
    body_top + (1.0 - pitch_frac) * (body_h - note_h).max(0.0)
}

/// The fewest semitones a track's thumbnails span: two octaves, so a line of
/// a few close notes stays a gentle one instead of filling the clip's height.
const THUMBNAIL_MIN_SEMITONES: f32 = 24.0;

/// The step a [`THUMBNAIL_MIN_SEMITONES`] window moves by: an octave, C to C.
const THUMBNAIL_WINDOW_STEP: f32 = 12.0;

/// The smallest span holding both `a` and `b`, each a lowest and highest note.
pub(super) fn join_pitch_spans(a: Option<(u8, u8)>, b: Option<(u8, u8)>) -> Option<(u8, u8)> {
    min_max(a.into_iter().chain(b).flat_map(|(lo, hi)| [lo, hi]))
}

/// The pitches at the bottom and top of a thumbnail's note area for a track
/// whose clips' notes span `lo..=hi`: that span, or for a narrower one than
/// [`THUMBNAIL_MIN_SEMITONES`] a window of that size around it. The window
/// starts on the octave that centres the notes best, moved off it only as far
/// as holding them all takes. Centred exactly, it would follow every edit of
/// the highest or lowest note, shifting notes nobody touched and hiding a
/// transpose of the track's only clip. Pure, unit-tested.
pub(super) fn thumbnail_pitch_range((lo, hi): (u8, u8)) -> (f32, f32) {
    let (lo, hi) = (f32::from(lo), f32::from(hi));
    if hi - lo >= THUMBNAIL_MIN_SEMITONES {
        return (lo, hi);
    }
    let centred = (lo + hi - THUMBNAIL_MIN_SEMITONES) * 0.5;
    let bottom = ((centred / THUMBNAIL_WINDOW_STEP).round() * THUMBNAIL_WINDOW_STEP)
        .clamp(hi - THUMBNAIL_MIN_SEMITONES, lo);
    (bottom, bottom + THUMBNAIL_MIN_SEMITONES)
}

/// `note`'s height in a thumbnail showing the pitches `lo..=hi`
/// ([`thumbnail_pitch_range`], which holds every note drawn with it),
/// `0.0..=1.0` for [`thumbnail_note_y`].
pub(super) fn thumbnail_pitch_frac(note: u8, (lo, hi): (f32, f32)) -> f32 {
    (f32::from(note) - lo) / (hi - lo)
}

/// Width of the arranger's horizontal lane boundaries — the track-to-track
/// seams, the performance lane's bottom edge and the timeline strip's bottom
/// edge (all three kept equal so no row gets a thinner border than its
/// neighbour). Was 2px; read as too coarse once the grid went subtle. 1px
/// was tried next (seams outranking the 1px bar lines by strength alone);
/// 1.5 splits the difference — a touch more weight than the bar lines
/// without the old coarseness. Eye-tuned. Drawn at `seam_y`, which lands any
/// width crisp. The clip views keep 2px lane-boundary seams, matching their
/// 2px octave dividers.
pub(super) const ARRANGER_LANE_SEAM_W: f32 = 1.5;

/// A horizontal seam's y, in points, snapped so a `width`-point line lands on
/// whole physical pixels at `pixels_per_point` instead of anti-aliasing into
/// soft edges (lane edges sit at fractional y — `lane_h` is the track area
/// over the track count). A line an *odd* number of physical pixels wide must
/// be centred on a pixel centre, an even one on a pixel edge: 1.5pt is 3px on
/// a 2× (Retina) display, 1pt is 2px there but 1px at 1×.
pub(super) fn seam_y(y: f32, width: f32, pixels_per_point: f32) -> f32 {
    let physical_width = (width * pixels_per_point).round() as i32;
    let physical_y = y * pixels_per_point;
    let snapped = if physical_width % 2 == 1 {
        physical_y.floor() + 0.5
    } else {
        physical_y.round()
    };
    snapped / pixels_per_point
}

/// The `[top, bottom)` span between two arranger lane boundaries at `top` and
/// `bottom`, measured from the seams drawn on them ([`seam_y`],
/// [`ARRANGER_LANE_SEAM_W`]): `inset` from each boundary, in whole physical
/// pixels and the same number of them in every lane. Rounding the inset
/// boundary to whole points instead ignored where the seam snapped, so with
/// fractional lane heights the gap to the seam came out a pixel or two
/// different from lane to lane. What a track meter and a clip body
/// ([`clip_body_band`]) are drawn in.
pub(super) fn seam_inset_band(top: f32, bottom: f32, inset: f32, ppp: f32) -> (f32, f32) {
    let half_seam = (ARRANGER_LANE_SEAM_W * ppp).round() / 2.0;
    let gap = (inset * ppp - half_seam).round();
    let top_px = (seam_y(top, ARRANGER_LANE_SEAM_W, ppp) * ppp + half_seam).round() + gap;
    let bottom_px = (seam_y(bottom, ARRANGER_LANE_SEAM_W, ppp) * ppp - half_seam).round() - gap;
    (top_px / ppp, bottom_px.max(top_px + 1.0) / ppp)
}

/// The arranger grid's groove tone — shared by the horizontal lane seams
/// (`draw_arranger_backgrounds`) and every in-lane vertical grid line
/// (`draw_timeline`): bar lines at full strength, the finer tiers as the same
/// colour made translucent (`GridTiers::line_strength`). A few RGB steps
/// *darker* than the canvas (a fixed offset, so it behaves the same across
/// every palette): the whole grid then reads as
/// channels cut into the surface rather than lines laid on top — the same
/// trick as the piano-roll E/F seam (`030-ui-design.md`). The lane fills sit
/// a few steps *above* the canvas (`lane_grid_fill`), giving the grooves real
/// contrast to sit in. In the arranger the lane seams outrank the bar lines by
/// strength (seams full, bars `ARRANGER_BAR_LINE_STRENGTH`) and a little
/// width (`ARRANGER_LANE_SEAM_W` vs 1px bars).
pub(super) fn grid_seam_color() -> Color32 {
    shifted_rgb(theme::bg(), -8)
}

/// How far above `bg_panel` the controls' fill sits ([`control_fill`]).
const CONTROL_FILL_SHIFT: i16 = 8;

/// The fill of the readouts set into the header: its display well and the
/// DSP bar. `bg_panel` a few RGB steps *lighter* (brightness, not alpha), so
/// they read as soft fields of the panel; the groove tone they used before
/// (`grid_seam_color`) clamps to near black on the darkest palettes and
/// punched holes in the panel.
pub(super) fn control_fill() -> Color32 {
    shifted_rgb(theme::bg_panel(), CONTROL_FILL_SHIFT)
}

/// How far a [`chip_fill`] goes from `bg_panel` towards `bg`.
const CHIP_FILL_STRENGTH: f32 = 0.40;

/// The chips' fill: the header's keyboard and `?` chips, and in the track
/// headers the S/M buttons, the output chip and the mix-bar and meter
/// troughs. `bg_panel` blended part way to `bg`, a gentle recess in the
/// panels. Opaque, so the controls stay the same neutral on a selected
/// track's tinted header rather than taking its tint and going muddy (a
/// translucent `bg` was tried first). The track-header controls are square
/// and edged by [`draw_chip_groove`]; the header's chips keep their rounded
/// corners and no groove, a group of their own.
pub(super) fn chip_fill() -> Color32 {
    theme::bg_panel().lerp_to_gamma(theme::bg(), CHIP_FILL_STRENGTH)
}

/// Label size of the track-header controls (S/M, the output chip, the mix
/// bars' readouts) and the performance lane's gutter chips.
pub(super) const CHIP_FONT_SIZE: f32 = 11.0;

/// A square on/off chip, as S and M are: lit (`lit_fill` given), filled
/// with it and its label knocked out to `bg`; unlit, a [`chip_fill`]
/// trough edged by a groove ([`draw_chip_groove`]) with its label in
/// `unlit_text`.
pub(super) fn draw_toggle_chip(
    painter: &Painter,
    rect: Rect,
    label: &str,
    lit_fill: Option<Color32>,
    unlit_text: Color32,
) {
    let text_color = match lit_fill {
        Some(fill) => {
            painter.rect_filled(rect, CornerRadius::ZERO, fill);
            theme::bg()
        }
        None => {
            painter.rect_filled(rect, CornerRadius::ZERO, chip_fill());
            draw_chip_groove(painter, rect);
            unlit_text
        }
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(CHIP_FONT_SIZE),
        text_color,
    );
}

/// A 1px groove just inside `rect`, in the lane seams' groove tone
/// ([`grid_seam_color`]): the edge of a track-header control, whose
/// [`chip_fill`] sits close to the column's own tone, so the control reads
/// as sunk into the panel. A hairline *lighter* than the panel was tried and
/// framed every control too sharply. Drawn under a mix bar's coloured fill,
/// so only the empty part of the trough shows it. Square, as the controls
/// are.
pub(super) fn draw_chip_groove(painter: &Painter, rect: Rect) {
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, grid_seam_color()),
        StrokeKind::Inside,
    );
}

/// The left columns' panel tone: the arranger's track headers, the clip
/// view's legend and keys, the knob panel.
pub(super) fn track_column_fill() -> Color32 {
    theme::bg_panel().gamma_multiply(0.8)
}

/// `color` with every RGB channel moved `delta` steps (saturating), opaque —
/// the brightness-not-alpha nudge the grid and lane tones are built from
/// (`030-ui-design.md` § Grid Hierarchy).
pub(super) fn shifted_rgb(color: Color32, delta: i16) -> Color32 {
    let shift = |channel: u8| (channel as i16 + delta).clamp(0, 255) as u8;
    Color32::from_rgb(shift(color.r()), shift(color.g()), shift(color.b()))
}

/// The `[top, bottom)` screen-y span of `lane_top`'s clip edge drag-resize
/// grab band — the top `CLIP_HEADER_H` px of the lane, clamped so a very short
/// lane still leaves clip body below it. Pure geometry, unit-tested.
fn clip_resize_band(lane_top: f32, lane_h: f32) -> (f32, f32) {
    let band_h = CLIP_HEADER_H.min(lane_h * 0.5);
    (lane_top, lane_top + band_h)
}

/// Half-open tick-range intersection: `Some((max(a_start,b_start),
/// min(a_end,b_end)))` when non-empty, `None` otherwise — the same overlap
/// test `Track::find_clip_ids_in` inlines, factored out here for the
/// arranger's tick-range-aware clip tint (`draw_clip_body`) and its
/// selection-gap spans (`gap_spans`). Pure geometry, unit-tested.
pub(super) fn tick_overlap(
    a_start: i32,
    a_end: i32,
    b_start: i32,
    b_end: i32,
) -> Option<(i32, i32)> {
    let start = a_start.max(b_start);
    let end = a_end.min(b_end);
    (end > start).then_some((start, end))
}

/// The uncovered sub-ranges of `[start, end)` after removing every range in
/// `covered` (a track's clip tick-ranges — any order, assumed non-overlapping,
/// true for clips on one track). Used to tint the stretches of an active time
/// selection that don't fall under any clip. Pure geometry, unit-tested.
pub(super) fn gap_spans(covered: &[(i32, i32)], start: i32, end: i32) -> Vec<(i32, i32)> {
    let mut clamped: Vec<(i32, i32)> = covered
        .iter()
        .filter_map(|&(c_start, c_end)| tick_overlap(c_start, c_end, start, end))
        .collect();
    clamped.sort_by_key(|&(s, _)| s);

    let mut gaps = Vec::new();
    let mut cursor = start;
    for (c_start, c_end) in clamped {
        if c_start > cursor {
            gaps.push((cursor, c_start));
        }
        cursor = cursor.max(c_end);
    }
    if cursor < end {
        gaps.push((cursor, end));
    }
    gaps
}

/// S/M button width.
const TRACK_BTN_W: f32 = 30.0;
/// S/M button height.
const TRACK_BTN_H: f32 = 14.0;
/// Gap between the S and M buttons.
const TRACK_BTN_GAP: f32 = 4.0;
/// Gap from the S/M button row down to the volume bar.
const TRACK_BTN_ROW_GAP: f32 = 6.0;
/// Height of the track header's name row.
pub(super) const TRACK_NAME_ROW_H: f32 = 16.0;
/// Gap from the name row down to the S/M button row.
const TRACK_NAME_ROW_GAP: f32 = 4.0;
/// The one padding inside a track header, top and bottom: from the lane's
/// top to the tops of the name's capitals and of the meter, and from the
/// meter's bottom (and, in the shortest lane, the pan bar's) to the lane's
/// bottom.
const TRACK_HEADER_PAD_Y: f32 = 6.0;
/// How far below the name row's top the name's capitals start: the
/// `TRACK_NAME_FONT_SIZE` line (Plex, 15.5pt tall) centred in
/// `TRACK_NAME_ROW_H`, plus the room the font leaves above its capitals.
/// Measured, and pinned by `the_name_cap_inset_matches_the_font`.
const TRACK_NAME_CAP_INSET: f32 = 3.75;
/// Where the name row starts below the lane's top, so its capitals start
/// [`TRACK_HEADER_PAD_Y`] down: the line box rises above the padding, the
/// letters don't.
const TRACK_HEADER_TOP: f32 = TRACK_HEADER_PAD_Y - TRACK_NAME_CAP_INSET;
/// Narrowest header column the controls are laid out in.
const TRACK_HEADER_MIN_W: f32 = 8.0;

/// The top of a band `h` tall at the top of `[lane_top, lane_top + lane_h)`,
/// [`TRACK_HEADER_TOP`] down — `None` when the lane can't hold it with
/// [`TRACK_HEADER_PAD_Y`] to spare below, or `[left, right]` is narrower than
/// `TRACK_HEADER_MIN_W`. The fit test shared by the full header stack and a
/// lone name row. Top-aligned, as in a DAW: a taller lane adds room below the
/// controls, which stay put.
fn header_band_top(lane_top: f32, lane_h: f32, left: f32, right: f32, h: f32) -> Option<f32> {
    (lane_h >= TRACK_HEADER_TOP + h + TRACK_HEADER_PAD_Y && right - left >= TRACK_HEADER_MIN_W)
        .then_some(lane_top + TRACK_HEADER_TOP)
}

/// The full-width name row with its top at `top`.
fn name_row_at(top: f32, left: f32, right: f32) -> Rect {
    Rect::from_min_max(pos2(left, top), pos2(right, top + TRACK_NAME_ROW_H))
}

/// Lays out one track header within a lane: the full-width name row on top,
/// then the S/M button row (left-aligned, fixed width, the output chip
/// filling the rest of the row), then the two full-width bars (volume then
/// pan), the whole stack at the top of `[lane_top, lane_top + lane_h)`
/// ([`header_band_top`]), and the meter right of `right`, the lane's height
/// less [`TRACK_HEADER_PAD_Y`] at each end, so it grows with the lane: in
/// the column's right padding ([`TRACK_HEADER_METER_PAD_X`]), so it
/// narrows nothing. `None` when the lane is too short to hold the stack with a
/// little margin, or the column too narrow — [`track_name_row`] then still
/// places the name on its own. The button row and the bars are always part
/// of the layout — even for a track with no instrument (no bars drawn) — so
/// the rows sit at the same y in every lane. Pure geometry, unit-tested —
/// mirrors the `piano_keys` free-function convention.
fn track_header_rects(
    lane_top: f32,
    lane_h: f32,
    left: f32,
    right: f32,
) -> Option<TrackHeaderRects> {
    let stack_h = TRACK_NAME_ROW_H
        + TRACK_NAME_ROW_GAP
        + TRACK_BTN_H
        + TRACK_BTN_ROW_GAP
        + 2.0 * TRACK_MIX_BAR_H
        + TRACK_MIX_BAR_GAP;
    let name = name_row_at(
        header_band_top(lane_top, lane_h, left, right, stack_h)?,
        left,
        right,
    );
    let top = name.max.y + TRACK_NAME_ROW_GAP;

    let solo = Rect::from_min_max(pos2(left, top), pos2(left + TRACK_BTN_W, top + TRACK_BTN_H));
    let mute_left = left + TRACK_BTN_W + TRACK_BTN_GAP;
    let mute = Rect::from_min_max(
        pos2(mute_left, top),
        pos2(mute_left + TRACK_BTN_W, top + TRACK_BTN_H),
    );
    let output = Rect::from_min_max(
        pos2(mute.max.x + TRACK_BTN_GAP, top),
        pos2(right.max(mute.max.x + TRACK_BTN_GAP), top + TRACK_BTN_H),
    );

    let volume_top = top + TRACK_BTN_H + TRACK_BTN_ROW_GAP;
    let volume = Rect::from_min_max(
        pos2(left, volume_top),
        pos2(right, volume_top + TRACK_MIX_BAR_H),
    );
    let pan_top = volume_top + TRACK_MIX_BAR_H + TRACK_MIX_BAR_GAP;
    let pan = Rect::from_min_max(pos2(left, pan_top), pos2(right, pan_top + TRACK_MIX_BAR_H));
    let meter_left = right + TRACK_METER_GAP;
    let meter = Rect::from_min_max(
        pos2(meter_left, lane_top + TRACK_HEADER_PAD_Y),
        pos2(
            meter_left + TRACK_METER_STRIP_W,
            lane_top + lane_h - TRACK_HEADER_PAD_Y,
        ),
    );

    Some(TrackHeaderRects {
        name,
        solo,
        mute,
        output,
        volume,
        pan,
        meter,
    })
}

/// Where a track header's name row sits: in the full stack
/// ([`track_header_rects`]) when the lane holds it; else alone, at the same
/// top, in a lane too short for the rest — the name is the last of the header to go,
/// being the lane's identity. `None` only when not even the name fits.
fn track_name_row(lane_top: f32, lane_h: f32, left: f32, right: f32) -> Option<Rect> {
    if let Some(rects) = track_header_rects(lane_top, lane_h, left, right) {
        return Some(rects.name);
    }
    header_band_top(lane_top, lane_h, left, right, TRACK_NAME_ROW_H)
        .map(|top| name_row_at(top, left, right))
}

/// Width of the track-colour swatch at the start of a header's name row: a
/// thin upright bar. Thin so it reads as part of the name, never as a
/// smaller copy of the selected track's 4px block at the column's edge (3pt
/// was tried and began to).
const TRACK_NAME_SWATCH_W: f32 = 2.0;
/// Height of the swatch: a little over the name's cap height, so the two
/// read as one line.
const TRACK_NAME_SWATCH_H: f32 = 10.0;
/// Gap from the swatch to the name.
const TRACK_NAME_SWATCH_GAP: f32 = 6.0;

/// Splits a header's name row into the track-colour swatch (a thin upright
/// bar at the row's left, centred on it) and the room for the name right of
/// it — what the name and its rename field are laid out in, so the swatch
/// stays in sight while renaming. A row too narrow for both gives the
/// swatch whatever there is and the name nothing.
pub(super) fn name_row_split(row: Rect) -> (Rect, Rect) {
    let size = vec2(TRACK_NAME_SWATCH_W, TRACK_NAME_SWATCH_H).min(row.size());
    let swatch = Rect::from_center_size(pos2(row.min.x + size.x / 2.0, row.center().y), size);
    let text_left = (swatch.max.x + TRACK_NAME_SWATCH_GAP).min(row.max.x);
    (
        swatch,
        Rect::from_x_y_ranges(text_left..=row.max.x, row.y_range()),
    )
}

/// Width of one channel of a track header's meter.
const TRACK_METER_W: f32 = 4.0;
/// Gap between a track meter's left and right channels.
const TRACK_METER_CHANNEL_GAP: f32 = 1.0;
/// Gap between the header controls' right edge and the meter.
const TRACK_METER_GAP: f32 = 4.0;
/// The meter strip's width: two channels and the gap between them.
const TRACK_METER_STRIP_W: f32 = 2.0 * TRACK_METER_W + TRACK_METER_CHANNEL_GAP;
/// Room between the meter and the track column's right edge.
const TRACK_METER_EDGE_MARGIN: f32 = 4.0;
/// The right-hand counterpart of `Display::TRACK_HEADER_INNER_PAD_X`: the
/// meter sits in it (`track_header_rects`), so the controls keep their width
/// and the meter its margins.
const TRACK_HEADER_METER_PAD_X: f32 =
    TRACK_METER_GAP + TRACK_METER_STRIP_W + TRACK_METER_EDGE_MARGIN;
/// How long a MIDI track's meter takes to fall from full scale to empty.
const TRACK_METER_FALL: Duration = Duration::from_millis(600);
/// The bottom of an audio meter's scale, dBFS: empty at or below it.
const TRACK_METER_FLOOR_DB: f32 = -60.0;
/// The top of an audio meter's scale, dBFS: headroom above 0 dBFS, as in
/// Ableton, so a clip climbs visibly past the 0 dB mark instead of just
/// filling the bar.
const TRACK_METER_CEILING_DB: f32 = 6.0;

/// What one bar of a track meter shows, each height `0.0..=1.0` of the
/// bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct MeterBar {
    /// The dimmer peak bar, behind `level` (`0.0` on a MIDI track).
    pub(super) peak: f32,
    /// The bright bar: the RMS level on a plugin track, the falling velocity
    /// on a MIDI track.
    pub(super) level: f32,
    /// The peak-hold line's height and whether it holds a clip (a peak over
    /// 0 dBFS); `None` when it's below the scale or the track has none.
    pub(super) hold: Option<(f32, bool)>,
}

impl MeterBar {
    /// Whether anything is showing — what keeps frames coming while stopped.
    fn is_lit(&self) -> bool {
        self.peak > 0.0 || self.level > 0.0 || self.hold.is_some()
    }
}

/// What a track's meter shows: a plugin track's audio, a bar per channel, or
/// a MIDI track's velocity, one bar centred in the strip — MIDI has no
/// channels to split, so it doesn't pretend to be stereo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum TrackMeter {
    /// Left and right.
    Audio([MeterBar; 2]),
    /// The falling velocity, as the bar's `level`.
    Midi(MeterBar),
}

impl TrackMeter {
    /// Whether any bar is showing anything.
    fn is_lit(&self) -> bool {
        match self {
            TrackMeter::Audio(bars) => bars.iter().any(MeterBar::is_lit),
            TrackMeter::Midi(bar) => bar.is_lit(),
        }
    }
}

/// The two halves of a track meter's strip: left channel, right channel.
pub(super) fn meter_channel_rects(meter: Rect) -> [Rect; 2] {
    let left = Rect::from_min_max(meter.min, pos2(meter.min.x + TRACK_METER_W, meter.max.y));
    let right = Rect::from_min_max(pos2(meter.max.x - TRACK_METER_W, meter.min.y), meter.max);
    [left, right]
}

/// A MIDI meter's single bar: one channel's width, centred in the strip.
pub(super) fn meter_centre_rect(meter: Rect) -> Rect {
    Rect::from_center_size(meter.center(), vec2(TRACK_METER_W, meter.height()))
}

/// Where a level of `db` dBFS sits on an audio meter, `0.0..=1.0`: linear in
/// dB from [`TRACK_METER_FLOOR_DB`] (and below, silence included) to
/// [`TRACK_METER_CEILING_DB`] (and above).
fn db_to_meter_height(db: f32) -> f32 {
    ((db - TRACK_METER_FLOOR_DB) / (TRACK_METER_CEILING_DB - TRACK_METER_FLOOR_DB)).clamp(0.0, 1.0)
}

/// Where 0 dBFS sits on an audio meter, as [`db_to_meter_height`] puts it:
/// the mark a clip climbs past.
pub(super) const TRACK_METER_ZERO_DB_HEIGHT: f32 =
    -TRACK_METER_FLOOR_DB / (TRACK_METER_CEILING_DB - TRACK_METER_FLOOR_DB);

/// One channel of a plugin track's meter, from its published `level`.
fn audio_meter_bar(level: ChannelLevel) -> MeterBar {
    let height = |amplitude| db_to_meter_height(amplitude_db(amplitude));
    let hold = height(level.hold);
    MeterBar {
        peak: height(level.peak),
        level: height(level.rms),
        hold: (hold > 0.0).then_some((hold, level.hold > 1.0)),
    }
}

/// A MIDI track meter's height, `0.0..=1.0`: the last note-on's velocity, falling
/// at a steady rate, full scale in [`TRACK_METER_FALL`]. `note_on` is the
/// track's last note-on time and velocity (`None` = never); a time ahead of
/// `now_ns` (a clip note due a moment from now) counts as just played.
fn meter_level(note_on: Option<(u64, u8)>, now_ns: u64) -> f32 {
    let Some((at_ns, velocity)) = note_on else {
        return 0.0;
    };
    let age = now_ns.saturating_sub(at_ns) as f32;
    (f32::from(velocity) / 127.0 - age / TRACK_METER_FALL.as_nanos() as f32).max(0.0)
}

impl Display {
    /// What `track_idx`'s meter shows at `now_ns`: a plugin track's audio
    /// level ([`audio_meter_bar`]), else the falling velocity of its last
    /// note-on ([`meter_level`]). An empty MIDI bar for an out-of-range
    /// index.
    pub(super) fn track_meter(&self, track_idx: usize, now_ns: u64) -> TrackMeter {
        let Some(slot) = self.track_slot(track_idx) else {
            return TrackMeter::Midi(MeterBar::default());
        };
        if self.track_has_instrument(track_idx) {
            TrackMeter::Audio(self.track_mix.audio_level(slot).map(audio_meter_bar))
        } else {
            TrackMeter::Midi(MeterBar {
                level: meter_level(self.track_mix.last_note_on(slot), now_ns),
                ..MeterBar::default()
            })
        }
    }

    /// Whether any track's meter is still showing anything at `now_ns`.
    fn any_track_meter_falling(&self, now_ns: u64) -> bool {
        (0..self.track_count()).any(|track_idx| self.track_meter(track_idx, now_ns).is_lit())
    }

    /// The arranger's vertical geometry ([`ArrangerLayout`]) for this frame —
    /// shared by drawing and hit-testing so they can't drift.
    pub(super) fn arranger_layout(&self) -> ArrangerLayout {
        let area_h = self.track_area_h();
        let markers_top = self.timeline_top() + Self::TIMELINE_H;
        let markers_h = Self::MARKER_STRIP_H;
        let performance_lane_top = markers_top + markers_h;
        let performance_lane_h = Self::PERFORMANCE_LANE_H;
        let lanes_top = performance_lane_top + performance_lane_h;
        let viewport_h =
            (area_h - OVERVIEW_H - Self::TIMELINE_H - markers_h - performance_lane_h).max(0.0);
        let track_count = self.track_count();
        let add_row_h = arranger_add_row_h(track_count);
        let lane_h = arranger_lane_h(viewport_h, track_count, add_row_h);
        let max_scroll_y = arranger_max_scroll_y(viewport_h, lane_h, track_count, add_row_h);
        ArrangerLayout {
            markers_top,
            markers_h,
            performance_lane_top,
            performance_lane_h,
            lanes_top,
            viewport_h,
            scroll_y: self.render.arranger_scroll_y.clamp(0.0, max_scroll_y),
            max_scroll_y,
            lane_h,
            track_count,
            add_row_h,
        }
    }

    /// Scrolls the arranger's lanes vertically by a wheel / trackpad delta
    /// (positive = toward track 1, already OS natural-scroll aware), within
    /// `arranger_max_scroll_y`. User-owned: only this and
    /// [`reveal_selected_track`](Self::reveal_selected_track) move it.
    pub(in crate::view::display) fn scroll_arranger_lanes_by(&mut self, delta_y: f32) {
        if !self.is_pane_visible(Pane::Arranger) || delta_y == 0.0 {
            return;
        }
        // A menu hanging off a track header would be left behind.
        self.gesture.output_menu = None;
        let layout = self.arranger_layout();
        self.render.arranger_scroll_y =
            scrolled_offset(layout.scroll_y, delta_y, layout.max_scroll_y);
    }

    /// Scrolls the arranger's lanes just enough to show the selected track
    /// whole — after the selection moved (`UiEvent::TrackSelected`), so
    /// Up/Down never walks the selection out of view. A selection already in
    /// view moves nothing, and so does one made while the arranger is hidden
    /// (no viewport to reveal it in). With no selected track there is
    /// nothing to reveal.
    pub(in crate::view::display) fn reveal_selected_track(&mut self) {
        if let Some(track_idx) = self.selected_track_idx {
            self.reveal_track(track_idx);
        }
    }

    /// Scrolls the arranger's lanes just enough to show `track_idx` whole —
    /// the selected track ([`reveal_selected_track`](Self::reveal_selected_track)),
    /// or the marquee edge `⇧↑`/`⇧↓` just moved. The last track brings the
    /// `+` row under it along, so adding tracks one after another from the
    /// row keeps it under the pointer. A no-op while the arranger is hidden.
    pub(in crate::view::display) fn reveal_track(&mut self, track_idx: usize) {
        if !self.is_pane_visible(Pane::Arranger) {
            return;
        }
        let layout = self.arranger_layout();
        if layout.viewport_h <= 0.0 {
            return;
        }
        let below = if track_idx + 1 == layout.track_count {
            layout.add_row_h
        } else {
            0.0
        };
        self.render.arranger_scroll_y = arranger_scroll_y_to_show(
            layout.scroll_y,
            layout.viewport_h,
            track_idx as f32 * layout.lane_h,
            layout.lane_h + below,
        );
    }

    /// Draws the active pane (see `in_pane`): its lane backgrounds, timeline
    /// strip and content, then the overlays that ride on top of it — the
    /// cursor line, the playhead and (arranger only) the selected-track
    /// cursor. `rect` is the canvas; each helper places itself inside the
    /// pane through the pane-aware geometry (`track_area_top`, …).
    fn draw_pane(&self, painter: &Painter, rect: Rect) {
        let clip_pane = self.active_pane() == Pane::Clip;
        if clip_pane && self.lead_clip_time.is_none() {
            self.draw_empty_clip_pane(painter, rect);
            return;
        }
        // Lane backgrounds go down before the timeline grid so the
        // vertical bar lines composite on top of the (opaque) lane
        // fills rather than being hidden under them.
        // Clip pane only: one note geometry for the whole draw pass.
        let note_geom = clip_pane.then(|| self.note_area_geom());
        match &note_geom {
            Some(geom) => self.draw_note_lane_backgrounds(painter, geom),
            None => self.draw_arranger_backgrounds(painter, rect),
        }
        self.draw_timeline(painter, rect);
        self.draw_region(painter, rect);

        if let Some(geom) = &note_geom {
            self.draw_time_selection(painter, rect);
            self.draw_clip_view(painter, rect, geom);
            self.draw_pane_lines(painter, rect);
            return;
        }

        self.draw_strip_flags(painter, rect);
        // Over the flags: the triangles stand on the same floor.
        self.draw_time_selection(painter, rect);
        self.draw_overview(painter, rect);

        // What is drawn in the track lanes is clipped to their viewport, so
        // a lane scrolled up never paints over the performance lane or the
        // timeline strip.
        let lanes_painter = self.arranger_layout().lanes_painter(painter, rect);
        self.draw_time_selection_gaps(&lanes_painter, rect);
        self.draw_arranger_view(&lanes_painter, rect);
        self.draw_pane_lines(painter, rect);
        self.draw_selected_track_cursor(painter, rect);
    }

    /// The docked clip pane with no clip under the cursor: a quiet note in
    /// place of an empty piano roll.
    fn draw_empty_clip_pane(&self, painter: &Painter, rect: Rect) {
        let pane = self.pane_rect().translate(rect.min.to_vec2());
        painter.rect_filled(
            pane,
            CornerRadius::ZERO,
            theme::bg_panel().gamma_multiply(0.5),
        );
        painter.text(
            pane.center(),
            Align2::CENTER_CENTER,
            "No clip at the cursor",
            FontId::proportional(theme::FONT_SIZE_LABEL),
            theme::fg_dim(),
        );
    }

    /// With the clip view docked: the split line in the gap between the two
    /// panes, and a thin accent along the top of the pane with the keyboard,
    /// right of its column (unless the track headers, the knob panel or the
    /// browser panel have it).
    /// Nothing with one pane showing — it has the whole lane area and the
    /// keyboard both.
    fn draw_pane_split(&self, painter: &Painter, panes: PaneRects, rect: Rect) {
        let (Some(arranger), Some(clip)) = (panes.arranger, panes.clip) else {
            return;
        };
        let offset = rect.min.to_vec2();
        let arranger_bottom = panes.arranger_bottom().unwrap_or(arranger.max.y);
        let split_y = ((arranger_bottom + clip.min.y) * 0.5).round() + offset.y;
        painter.hline(
            arranger.min.x + offset.x..=arranger.max.x + offset.x,
            split_y,
            Stroke::new(1.0, theme::separator()),
        );
        // The header column, the knob panel and the browser panel draw their
        // own edge while they have the keyboard (`draw_column_focus_edge`,
        // `draw_browser`): one edge, on what the keys act on.
        if self.key_owner() != KeyFocus::Pane {
            return;
        }
        // Over what the keys act on only: the clip view right of the knob
        // panel, the arranger's grid right of its track headers. The two
        // columns have edges of their own (`draw_column_focus_edge`), so the
        // four never overlap.
        let (focused, left) = if self.focused_pane() == Pane::Clip {
            (clip, clip.min.x)
        } else {
            (arranger, arranger.min.x + Self::TRACK_COLUMN_W)
        };
        painter.hline(
            left + offset.x..=focused.max.x + offset.x,
            focus_edge_y(focused.min.y) + offset.y,
            focus_edge_stroke(),
        );
    }

    /// The track-header column, the knob panel or the automation lane's
    /// curve with the keyboard: the panes' focus edge across the top of that
    /// surface only, in every layout. Drawn here, over the panes and unclipped, so it has the
    /// pane edge's full width: a pane's clipped painter would cut off the
    /// half above its top.
    fn draw_column_focus_edge(&self, painter: &Painter, panes: PaneRects, rect: Rect) {
        let (column, width) = match self.key_owner() {
            KeyFocus::TrackHeaders => (panes.arranger, Self::TRACK_COLUMN_W),
            KeyFocus::KnobPanel(_) => (panes.knobs, Self::KNOB_COLUMN_W),
            KeyFocus::AutomationLane => {
                let Some(lane) = panes.automation else {
                    return;
                };
                painter.hline(
                    rect.min.x + Self::TRACK_COLUMN_W..=self.content_right_x(),
                    focus_edge_y(lane.min.y) + rect.min.y,
                    focus_edge_stroke(),
                );
                return;
            }
            _ => return,
        };
        let Some(column) = column else {
            return;
        };
        let left = column.min.x + rect.min.x;
        painter.hline(
            left..=(left + width - Self::TRACK_COLUMN_GRID_GAP_X),
            focus_edge_y(column.min.y) + rect.min.y,
            focus_edge_stroke(),
        );
    }

    /// Hit-tests a click in `Clip` against the currently rendered
    /// note events. Uses the same geometry as `draw_clip_view`
    /// (`note_area_geom`) so the clickable area always matches what's drawn
    /// — including that nothing is drawn left of the grid, over the key
    /// column, where scrolled notes pass underneath. The pointer's tick is
    /// unfloored (`screen_x_to_any_tick`): a note dragged before the clip's
    /// event space is still there to click.
    pub(super) fn event_id_at(&self, x: f32, y: f32) -> Option<Uuid> {
        let note = self.note_area_geom().note_row_at(y)?;
        let notes = self.render.event_shapes.iter().map(|shape| {
            (
                shape.event_id(),
                shape.note_number(),
                shape.start_tick(),
                shape.end_tick(),
            )
        });
        note_at_grid_point(
            notes,
            self.content_x_on_screen(x),
            note,
            self.screen_x_to_any_tick(x),
        )
    }

    /// [`event_id_at`](Self::event_id_at) plus which part of the note is
    /// under `x` — its left or right edge zone, or its body
    /// ([`note_part_at`], against the note's drawn x span).
    pub(super) fn note_hit_at(&self, x: f32, y: f32) -> Option<(Uuid, NotePart)> {
        let id = self.event_id_at(x, y)?;
        let shape = self.event_shape(id)?;
        let left = self.tick_to_x(shape.start_tick());
        let width = (shape.end_tick() - shape.start_tick()).max(1) as f32 * self.pixels_per_tick();
        Some((id, note_part_at(x, left, left + width)))
    }

    /// Maps a screen y to the arranger track lane it falls in, using the
    /// shared `arranger_layout()` geometry. Returns `None` above the lane
    /// viewport (e.g. over the timeline header or the performance lane row,
    /// or a lane scrolled up under them); clamps to the last lane at the
    /// bottom edge rather than returning `None` there, since float division
    /// can round the last lane's y range short by a hair.
    pub(super) fn track_idx_at(&self, y: f32) -> Option<usize> {
        self.arranger_layout().track_at(y)
    }

    /// True when `y` falls within the reserved performance lane row, above
    /// track 1 — mirrors `track_idx_at`'s use of the shared geometry.
    pub(super) fn performance_lane_hit_at(&self, y: f32) -> bool {
        let layout = self.arranger_layout();
        y >= layout.performance_lane_top && y < layout.lanes_top
    }

    /// Screen-space distance from an edge within which a clip's left/right
    /// boundary counts as "hovered" for drag-resize purposes.
    pub(in crate::view::display) const CLIP_EDGE_HIT_PX: f32 = 5.0;

    /// Longest frame time the edge auto-scroll credits, in seconds, so the
    /// first frame after an idle stretch can't jump the view.
    const MAX_AUTO_SCROLL_DT: f32 = 0.05;

    /// Hit-tests a screen point against every clip's left/right edge on the
    /// track lane at `y`, using the same `tick_to_screen_x` geometry the
    /// arranger draws with. Arranger only.
    ///
    /// Of the edges within `CLIP_EDGE_HIT_PX`, an edge of the clip under the
    /// pointer wins, then the nearer one (`clip_edge_hit`), as in Ableton:
    /// with two clips touching or a hair apart, the pointer's side of the
    /// seam picks the clip, so both edges stay reachable.
    ///
    /// Only presses within the lane's top `CLIP_HEADER_H`-px grab band
    /// (`clip_resize_band`) count — lower down, an x near a shared clip
    /// boundary must stay free for cursor placement / time selection.
    pub(super) fn clip_edge_at(&self, x: f32, y: f32) -> Option<ClipResizeDrag> {
        let track_idx = self.grab_band_track_at(y)?;
        let clips = self
            .render
            .clip_shapes
            .iter()
            .filter(|shape| shape.track_idx() == track_idx)
            .map(|shape| {
                let start_x = self.tick_to_screen_x(shape.start_tick());
                (shape, start_x, self.tick_to_screen_x(shape.end_tick()))
            });
        clip_edge_hit(x, clips, Self::CLIP_EDGE_HIT_PX).map(|(shape, edge)| ClipResizeDrag {
            ticks_at_press: (shape.start_tick(), shape.end_tick()),
            track_idx,
            clip_id: shape.clip_id(),
            edge,
        })
    }

    /// Screen x → the tick a pointer at `(x, y)` lands on: in the arranger,
    /// [`track_snapped_tick_at`](Self::track_snapped_tick_at) on the track
    /// under the pointer; everywhere else (the clip view, the timeline strip,
    /// the performance lane) the grid line alone. In the clip view it is held
    /// to where a click can put the clip cursor (`clip_click_tick`,
    /// `Sequencer::click_selected_clip_cursor`), so the cursor line never
    /// shows a place a click doesn't reach.
    pub(super) fn pointer_tick_at(&self, x: f32, y: f32) -> i32 {
        if self.active_pane() == Pane::Clip {
            let (_, reach_end) = self.clip_reach_of(self.region_bounds_for_render());
            return clip_click_tick(
                self.snapped_tick_at(x),
                self.pointer_grid_ticks(),
                self.clip_edge_reach(ClipEdge::End),
                reach_end,
                self.screen_x_to_tick(self.content_right_x()),
            );
        }
        let track_idx = (self.active_pane() == Pane::Arranger)
            .then(|| self.track_idx_at(y))
            .flatten();
        match track_idx {
            Some(track_idx) => self.track_snapped_tick_at(x, track_idx),
            None => self.snapped_tick_at(x),
        }
    }

    /// Screen x → whichever is nearer (`nearest_snap_tick`): the grid line
    /// [`snapped_tick_at`](Self::snapped_tick_at) gives, or an edge of a clip
    /// on arranger track `track_idx` (Ableton's snap to object). The clip a
    /// resize drag is moving counts with its edges as they were at the
    /// press (`ClipResizeDrag::ticks_at_press`), as in Ableton: the dragged
    /// edge snaps back to where it started and never catches on where it is
    /// now. Here rather than in the resize alone: the hover line is
    /// re-derived on every move of that drag too (`refresh_hovers`). With
    /// snap off the edges go too, and the pointer's raw tick is taken
    /// (`archive/710-grid-density-and-snap.md` decision 11).
    pub(super) fn track_snapped_tick_at(&self, x: f32, track_idx: usize) -> i32 {
        if !self.pointer_snaps() {
            return self.screen_x_to_tick(x);
        }
        let clips = self.render.clip_shapes.iter().map(|shape| {
            let ticks = (shape.start_tick(), shape.end_tick());
            (shape.track_idx(), shape.clip_id(), ticks)
        });
        let edges = snap_edge_ticks(clips, track_idx, self.gesture.clip_resize_drag)
            .map(|tick| (tick, self.tick_to_screen_x(tick)));
        let grid_tick = self.snapped_tick_at(x);
        nearest_snap_tick(x, (grid_tick, self.tick_to_screen_x(grid_tick)), edges)
    }

    /// The arranger track whose clip grab band (`clip_resize_band`) holds
    /// `y`, shared by `clip_edge_at` and `clip_band_at`. `None` outside the
    /// arranger, off the lanes, or lower down the lane.
    fn grab_band_track_at(&self, y: f32) -> Option<usize> {
        if self.active_pane() != Pane::Arranger {
            return None;
        }
        let track_idx = self.arranger_track_at(y)?;
        let layout = self.arranger_layout();
        let (band_top, band_bottom) = clip_resize_band(layout.lane_top(track_idx), layout.lane_h);
        (band_top..band_bottom).contains(&y).then_some(track_idx)
    }

    /// Hit-tests a screen point against every clip's header band on the
    /// track lane at `y` — the interior of the band, off the edges — for the
    /// clip band press / move drag. Arranger only. Same `clip_resize_band`
    /// gate as `clip_edge_at`, which callers check *first* so an edge grab
    /// keeps priority over the band behind it. The clip currently being
    /// recorded can't be grabbed.
    pub(super) fn clip_band_at(&self, x: f32, y: f32) -> Option<(usize, Uuid)> {
        let track_idx = self.grab_band_track_at(y)?;
        self.render
            .clip_shapes
            .iter()
            .filter(|shape| shape.track_idx() == track_idx)
            .find(|shape| {
                x >= self.tick_to_screen_x(shape.start_tick())
                    && x < self.tick_to_screen_x(shape.end_tick())
            })
            .map(|shape| shape.clip_id())
            .map(|id| (track_idx, id))
    }

    /// Screen rects of `track_idx`'s header controls (S/M/output row, then the volume
    /// and pan bars), or `None` when the lane is too short / narrow to hold
    /// them. Shared by `draw_track_header_buttons` / `draw_track_mix_bars` and
    /// `track_button_at` / `track_mix_bar_at` so drawing and hit-testing can
    /// never drift — the same discipline `arranger_layout()` enforces. Arranger
    /// geometry; the caller decides which controls a given track actually shows
    /// (buttons always, bars only when `track_has_instrument`).
    pub(super) fn track_header_rects(&self, track_idx: usize) -> Option<TrackHeaderRects> {
        let (lane_top, lane_h, left, right) = self.track_header_band(track_idx)?;
        track_header_rects(lane_top, lane_h, left, right)
    }

    /// Screen rect of `track_idx`'s header name row — in the stack, or alone
    /// on a lane too short for the rest ([`track_name_row`]). Shared by its
    /// drawing, the double-click that renames and the rename field.
    pub(super) fn track_name_rect(&self, track_idx: usize) -> Option<Rect> {
        let (lane_top, lane_h, left, right) = self.track_header_band(track_idx)?;
        track_name_row(lane_top, lane_h, left, right)
    }

    /// The part of `track_idx`'s name row the name itself takes, right of
    /// the track-colour swatch ([`name_row_split`]): what the rename field
    /// covers, so the swatch stays in sight.
    pub(super) fn track_name_text_rect(&self, track_idx: usize) -> Option<Rect> {
        self.track_name_rect(track_idx)
            .map(|row| name_row_split(row).1)
    }

    /// `track_idx`'s lane top and height and the header controls' left and
    /// right edges — what the header layouts are laid out in. `None` past the
    /// last track.
    fn track_header_band(&self, track_idx: usize) -> Option<(f32, f32, f32, f32)> {
        let layout = self.arranger_layout();
        if track_idx >= layout.track_count {
            return None;
        }
        let (left, right) = self.track_header_x_span();
        Some((layout.lane_top(track_idx), layout.lane_h, left, right))
    }

    /// The left and right edges of the track header controls, shared by the
    /// tracks' headers and the performance lane's gutter chips above them:
    /// `left` insets from the column's left edge, `right` from its
    /// groove-line right edge (`content_origin_x() -
    /// TRACK_COLUMN_GRID_GAP_X`), by more: the meter sits in that padding.
    pub(super) fn track_header_x_span(&self) -> (f32, f32) {
        let left = self.render.canvas_rect.min.x + Self::TRACK_HEADER_INNER_PAD_X;
        let right =
            self.content_origin_x() - Self::TRACK_COLUMN_GRID_GAP_X - TRACK_HEADER_METER_PAD_X;
        (left, right)
    }

    /// The track whose header name row holds `(x, y)` — what a double-click
    /// renames. Arranger only, and only inside the lane viewport.
    pub(super) fn track_name_at(&self, x: f32, y: f32) -> Option<usize> {
        let track_idx = self.arranger_track_at(y)?;
        self.track_name_rect(track_idx)?
            .contains(pos2(x, y))
            .then_some(track_idx)
    }

    /// The `+` row's header-column part — what a click on adds a track, and
    /// where its `+` is drawn — clipped to the lane viewport. `None` at
    /// `MAX_TRACKS`, outside the arranger, or scrolled out of view.
    pub(super) fn add_track_row_rect(&self) -> Option<Rect> {
        if self.active_pane() != Pane::Arranger {
            return None;
        }
        let layout = self.arranger_layout();
        if layout.add_row_h <= 0.0 {
            return None;
        }
        let top = layout.add_row_top().max(layout.lanes_top);
        let bottom =
            (layout.add_row_top() + layout.add_row_h).min(layout.lanes_top + layout.viewport_h);
        let left = self.render.canvas_rect.min.x;
        let right = self.content_origin_x() - Self::TRACK_COLUMN_GRID_GAP_X;
        (bottom > top).then(|| Rect::from_x_y_ranges(left..=right, top..=bottom))
    }

    /// Whether `(x, y)` is on the `+` row's header-column part.
    pub(super) fn add_track_row_at(&self, x: f32, y: f32) -> bool {
        self.add_track_row_rect()
            .is_some_and(|row| row.contains(pos2(x, y)))
    }

    /// Whether the pointer is on the `+` row — its hover wash and the
    /// pointing hand.
    pub(super) fn is_pointer_on_add_track_row(&mut self) -> bool {
        self.in_pane(Pane::Arranger, |display| {
            display
                .hover_pointer()
                .is_some_and(|p| display.add_track_row_at(p.x, p.y))
        })
    }

    /// Hit-tests a screen point against the volume / pan bars of the
    /// instrument track whose lane holds it. Arranger only. Returns the track
    /// and which bar was hit.
    pub(super) fn track_mix_bar_at(&self, x: f32, y: f32) -> Option<(usize, TrackMixParam)> {
        let (track_idx, rects) = self.track_header_at(y)?;
        if !self.track_has_instrument(track_idx) {
            return None;
        }
        let p = pos2(x, y);
        if rects.volume.contains(p) {
            Some((track_idx, TrackMixParam::Volume))
        } else if rects.pan.contains(p) {
            Some((track_idx, TrackMixParam::Pan))
        } else {
            None
        }
    }

    /// Hit-tests a screen point against the S/M/output button row of the
    /// track whose lane holds it. Unlike the mix bars, these show on **all**
    /// tracks (mute/solo gate MIDI, which works for external-MIDI tracks
    /// too). Arranger only.
    pub(super) fn track_button_at(&self, x: f32, y: f32) -> Option<(usize, TrackButton)> {
        let (track_idx, rects) = self.track_header_at(y)?;
        let p = pos2(x, y);
        if rects.solo.contains(p) {
            Some((track_idx, TrackButton::Solo))
        } else if rects.mute.contains(p) {
            Some((track_idx, TrackButton::Mute))
        } else if rects.output.contains(p) {
            Some((track_idx, TrackButton::Output))
        } else {
            None
        }
    }

    /// The arranger track whose lane holds screen `y`, with its header's
    /// control rects — shared by the header hit-tests. `None` outside the
    /// arranger, off the lane viewport (a lane scrolled up under the
    /// performance lane has no controls there), or on a lane too short for
    /// them.
    fn track_header_at(&self, y: f32) -> Option<(usize, TrackHeaderRects)> {
        let track_idx = self.arranger_track_at(y)?;
        Some((track_idx, self.track_header_rects(track_idx)?))
    }

    /// The arranger track whose lane holds screen `y` — the header
    /// hit-tests' shared rule: arranger only, inside the lane viewport.
    pub(in crate::view::display) fn arranger_track_at(&self, y: f32) -> Option<usize> {
        if self.active_pane() != Pane::Arranger {
            return None;
        }
        self.arranger_layout().track_in_viewport_at(y)
    }

    /// The note row under screen `y`, `None` outside the note area (above
    /// it, or below it in the velocity panel). Unlike
    /// [`note_at_screen_y`](Self::note_at_screen_y) it never clamps — the
    /// piano roll's double-click draws only on a real row.
    pub(super) fn note_row_at_screen_y(&self, y: f32) -> Option<u8> {
        let geom = self.note_area_geom();
        if y < geom.top || y >= geom.top + geom.h {
            return None;
        }
        geom.note_row_at(y)
    }

    /// Screen y → the piano roll's content-space row units, held inside the
    /// note area (`NoteAreaGeom::row_at`).
    pub(super) fn note_area_row_at(&self, y: f32) -> f32 {
        self.note_area_geom().row_at(y)
    }

    /// The note at the piano roll's content-space row `row`, over the whole
    /// keyboard (`piano_keys::note_at_row`) — in view or not.
    pub(super) fn note_at_row(&self, row: f32) -> u8 {
        piano_keys::note_at_row(row)
    }

    /// Whether a drag owns the pointer: the octave-legend zoom drag, the
    /// arranger overview drag, the BPM chip drag or a knob drag. The pointer
    /// is held and hidden (`sync_pointer_grab`), the drag runs on
    /// `PointerMotion`, and no hover follows it — the one test every site of
    /// that rule asks.
    pub(super) fn pointer_held_drag(&self) -> bool {
        self.gesture.key_zoom_drag.is_some()
            || self.gesture.overview_drag.is_some()
            || self.tempo_chip.dragging()
            || self.knob_panel.dragging()
    }

    /// Holds the (hidden) pointer while a [pointer-holding
    /// drag](Self::pointer_held_drag) runs (Ableton / Bitwig) and lets it go,
    /// where it was pressed, on release — or where the drag asked
    /// (`pointer_release_at`) — on the edges only, so the viewport command
    /// goes out once.
    fn sync_pointer_grab(&mut self, ctx: &egui::Context) {
        let dragging = self.pointer_held_drag();
        if dragging == self.gesture.pointer_grabbed {
            // A drag pressed and released within one frame (a tap) never
            // held the pointer, so it never moved and needs no warp: drop the
            // place it asked for, or the next held drag's release would warp
            // there.
            if !dragging {
                self.gesture.pointer_release_at = None;
            }
            return;
        }
        self.gesture.pointer_grabbed = dragging;
        // Locked in place while dragging: the drag runs on raw motion.
        let grab = if dragging {
            CursorGrab::Locked
        } else {
            CursorGrab::None
        };
        ctx.send_viewport_cmd(ViewportCommand::CursorGrab(grab));
        // A drag that moved what it holds puts the pointer back on it rather
        // than where it was pressed (the overview's box).
        if !dragging && let Some(pos) = self.gesture.pointer_release_at.take() {
            self.warp_pointer(ctx, pos);
        }
    }

    /// Moves the pointer to canvas-space `pos`, and drops the next raw
    /// motion, which carries the warp's distance on macOS
    /// (`InputPoller::skip_next_motion`). Every warp goes through here, so
    /// none can forget the skip. Window space: the canvas starts right of
    /// the browser panel.
    /// A warp onto the pointer's own place (within `MIN_WARP_PX`, as after a
    /// click inside the overview's box) is skipped: macOS sends no motion
    /// for it, so the skip would eat a real step of the next drag.
    fn warp_pointer(&mut self, ctx: &egui::Context, pos: Pos2) {
        /// Below this distance a warp is not made.
        const MIN_WARP_PX: f32 = 1.0;
        if self
            .canvas_pointer()
            .is_some_and(|pointer| pointer.distance(pos) < MIN_WARP_PX)
        {
            return;
        }
        let window_pos = pos + vec2(self.browser_width(), 0.0);
        ctx.send_viewport_cmd(ViewportCommand::CursorPosition(window_pos));
        self.input_poller.skip_next_motion();
    }

    /// The note area's top and bottom screen y (`NoteAreaGeom::y_span`).
    pub(super) fn note_area_y_span(&self) -> (f32, f32) {
        self.note_area_geom().y_span()
    }

    /// Maps a screen y to the note row it falls in, clamped to the visible
    /// rows (`row_at` holds `y` inside the note area). Used by the note move
    /// drag, which — unlike `event_id_at`'s click hit-test — must always
    /// resolve to *some* note even when the pointer wanders above the
    /// keyboard or down into the velocity panel.
    pub(super) fn note_at_screen_y(&self, y: f32) -> u8 {
        self.note_at_row(self.note_area_row_at(y))
    }
}

impl eframe::App for Display {
    /// Runs before every [`App::ui`](eframe::App::ui) pass — and, unlike
    /// `ui`, also while the main window is hidden (minimised) whenever a
    /// repaint was requested. Plugin editors are separate OS windows that
    /// stay open and visible when ours is not, so their pump lives here
    /// rather than in `ui`: it services their main-thread callbacks and
    /// timers, completes any pending per-track teardown, and schedules the
    /// follow-up wake at the shortest plugin timer cadence — otherwise the UI
    /// idles until a plugin wakes it via `request_callback`. Everything that
    /// reads egui input stays in `ui`: a hidden window's `Context::input` is
    /// a stale copy of the last shown frame, so polling it from here would
    /// replay old key events. A project load's plugin restore steps here too,
    /// one plugin per frame (`restore_next_instrument`), after the pump has
    /// drained the catalog scan, and so does an audio restart's reactivation
    /// (`restart_next_instrument`). egui's theme is pinned here too,
    /// following a palette change before the frame is drawn
    /// (`theme::pin_egui_theme`).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        theme::pin_egui_theme(ctx);
        self.pump_instrument_editors(ctx);
        self.restore_next_instrument(ctx);
        self.restart_next_instrument(ctx);
    }

    /// Feeds egui what AppKit kept from it. While files from the file
    /// manager hover (or land), the OS's pointer: the windowing layer
    /// reports none during a drag, so the cursor line and the import ghost
    /// would otherwise freeze where the pointer last was
    /// (`input/midi_drag.rs`). And the app menu's requests, its
    /// Settings… `⌘,` among them (`settings/mod.rs`).
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.inject_drag_pointer(ctx, raw_input);
        self.take_app_menu_request(raw_input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The root `Ui` spans the whole window content: the canvas, less the
        // browser panel's width while it shows. Set again before drawing, in
        // case this frame's input showed or hid the panel.
        let window = ui.max_rect();
        self.sync_canvas_rect(window);
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        self.measure_settings_tabs(ctx);

        // Already resolved by `forward_input_event`: a `KeyPressed` here is
        // one the keymap doesn't bind.
        while let Ok(event) = self.input_event_rx.try_recv() {
            self.event_handlers.handle_input_event(&event);
        }

        self.reset_clip_frame_snapshots();
        // ⌥ decides a band drag's release, so it is read before the release
        // is handled, and every frame: a still pointer sends no motion.
        let alt = ctx.input(|i| i.modifiers.alt);
        self.sync_clip_move_copy(alt);
        self.sync_note_drag_copy(alt);
        // ⌘ inverts a held drag's snap, read the same way: a key alone sends
        // no motion, so the drag takes it at its next move.
        self.gesture.command_held = ctx.input(|i| i.modifiers.command);
        self.handle_input_events(ctx);
        // The menus' command shortcuts in step with the keymap, after the
        // input that may have rebound one: the same frame, with no repaint
        // needed for the menu to follow.
        sync_menu_shortcuts(&self.keymap);
        // A drag held in an edge zone keeps scrolling with the pointer
        // still, so it asks for the next frame itself.
        let dt = ctx.input(|i| i.stable_dt).min(Self::MAX_AUTO_SCROLL_DT);
        if self.auto_scroll_drag(dt, self.canvas_pointer()) {
            ctx.request_repaint();
        }
        let was_staging = self.instrument_restore().is_some();
        self.handle_ui_events();
        // A project being opened just queued its plugins: one more frame, for
        // `logic` to load the first after this one has painted the panel.
        // `restore_next_instrument` asks for every frame after that.
        if !was_staging && self.instrument_restore().is_some() {
            ctx.request_repaint();
        }
        self.in_pane(Pane::Clip, Self::settle_window_edge_commit);
        self.sync_window_close(ctx);
        self.sync_open_document();
        self.sync_main_window_modal(ctx);
        self.sync_update_check(ctx);
        self.sync_ai_copy(ctx);
        self.in_pane(Pane::Clip, Self::sync_clip_frame);
        self.in_pane(Pane::Arranger, Self::sync_arranger_scroll);
        self.sync_time_selection_to_cursor();
        self.publish_marquee();
        self.publish_modal();

        if self.gesture.clip_resize_drag.is_some()
            || self.gesture.clip_resize_hover.is_some()
            || self.gesture.window_edge_drag.is_some()
            || self.gesture.window_edge_hover.is_some()
        {
            ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        // A note's edge: the resize arrows on hover and through its drag;
        // the closed hand once a body press becomes a move, the copy cursor
        // while ⌥ is held on it. With ⌘ held anywhere on a note, and
        // through the velocity drag, the vertical arrows: a press there drags
        // the velocity up and down.
        match &self.gesture.note_drag {
            Some(drag) if drag.is_resize() => {
                ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            Some(drag) if drag.dragging && drag.copy => ctx.set_cursor_icon(CursorIcon::Copy),
            Some(drag) if drag.dragging => ctx.set_cursor_icon(CursorIcon::Grabbing),
            Some(_) => {}
            None if self.gesture.velocity_drag.is_some()
                || (self.gesture.note_hover.is_some()
                    && ctx.input(|input| input.modifiers.command)) =>
            {
                ctx.set_cursor_icon(CursorIcon::ResizeVertical);
            }
            None => {
                if matches!(
                    self.gesture.note_hover,
                    Some(NotePart::Start | NotePart::End)
                ) {
                    ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
            }
        }
        // Band hover/drag comes after the edge branch so the edge icon wins
        // where both could apply (they can't — `update_clip_move_hover`
        // defers to the edge hit-test — but the order documents the intent).
        // Closed hand from the press itself, not from the drag threshold: a
        // click on the band that never moves would otherwise flash back to
        // the arrow between press and release. Only for a *mouse* drag: a
        // keyboard nudge (`via_keyboard`) has nothing in hand, so the
        // pointer keeps its ordinary arrow / hover-hand meaning throughout.
        // With ⌥ held once the drag has latched, the copy cursor, so the
        // release's meaning is on screen (a ⌥-click never flashes it).
        if let Some(drag) = self.gesture.clip_move_drag.filter(|d| !d.via_keyboard) {
            ctx.set_cursor_icon(if drag.dragging && drag.copy {
                CursorIcon::Copy
            } else {
                CursorIcon::Grabbing
            });
        } else if self.gesture.clip_move_hover.is_some() {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        // The loop band (`archive/580-loop-band-drag.md`): the resize arrows on an
        // edge, the open hand on the body and the closed one from its press,
        // as the clip band's.
        // (The hover is cleared while a drag is held.)
        let region_held = self.gesture.region_drag.map(|drag| drag.handle);
        match region_held.or(self.gesture.region_hover) {
            Some(RegionHandle::Edge(_)) => ctx.set_cursor_icon(CursorIcon::ResizeHorizontal),
            Some(RegionHandle::Body) if region_held.is_some() => {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            }
            Some(RegionHandle::Body) => ctx.set_cursor_icon(CursorIcon::Grab),
            None => {}
        }
        // A flag of the marker strip dragged past the latch (`archive/600-markers.md` decision
        // 8): the closed hand. A click on it never flashes it.
        if self.gesture.marker_drag.is_some_and(|drag| drag.dragging) {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        }
        // The overview strip (`archive/590-arranger-overview.md`): the open hand
        // over it, the closed one while it is held.
        if self.gesture.overview_drag.is_some() {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        } else if self.gesture.overview_hover {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        // A `.mid` or a plugin dragged from the browser is in hand, from the
        // moment it moves off its row's press point. (Over a drag from the
        // file manager the OS draws its own pointer.)
        if self.gesture.midi_drag.is_some()
            || self.gesture.plugin_drag.is_some()
            || self
                .browser
                .press
                .as_ref()
                .is_some_and(|press| press.dragging)
        {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        }
        // A track header dragged past the latch: the closed hand, as a flag's.
        if self.gesture.track_drag.is_some_and(|drag| drag.dragging) {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        }
        if self.gesture.track_mix_drag.is_some()
            || self.gesture.track_mix_hover.is_some()
            || self.tempo_chip.hover
            || self.is_pointer_on_knob_dial()
        {
            ctx.set_cursor_icon(CursorIcon::ResizeVertical);
        }
        if self.gesture.track_button_hover.is_some() || self.hovered_control().is_some() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if self.is_pointer_on_browser_edge() {
            ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        // The octave legend: the magnifying glass (CSS `zoom-in`) on hover;
        // its drag, like the BPM chip's, hides the pointer and holds it
        // (`sync_pointer_grab`). Hidden through the icon, not
        // `ViewportCommand::CursorVisible`: egui-winit re-shows the pointer
        // whenever the icon changes.
        if self.pointer_held_drag() {
            ctx.set_cursor_icon(CursorIcon::None);
        } else if self.gesture.key_zoom_hover {
            ctx.set_cursor_icon(CursorIcon::ZoomIn);
        }
        // A modal swallows the pointer, so hovers under it are stale: it
        // decides the pointer alone (Save As's fields set egui's text
        // cursor after this).
        if self.modal_up() {
            ctx.set_cursor_icon(if self.is_pointer_on_modal_item() {
                CursorIcon::PointingHand
            } else {
                CursorIcon::Default
            });
        }
        self.sync_pointer_grab(ctx);

        self.sync_canvas_rect(window);
        // The canvas is laid out from x = 0 and drawn shifted right by the
        // browser panel's width; the pointer is shifted back to match
        // (`InputPoller::poll`). The panel draws on a layer of its own.
        ctx.set_transform_layer(
            ui.layer_id(),
            TSTransform::from_translation(vec2(self.browser_width(), 0.0)),
        );
        if self.browser.visible {
            self.draw_browser(&ctx.layer_painter(Self::browser_layer()), window);
            self.show_browser_rename(ui);
        }

        CentralPanel::default()
            .frame(Frame::NONE.fill(theme::bg()))
            .show(ui, |ui| {
                // A handle of its own: the rename field below needs `ui`.
                let painter = &ui.painter().clone();

                let rect = self.render.canvas_rect;
                self.sync_marker_stack();
                self.measure_strip_flags(painter);
                self.draw_header(painter, rect);
                let panes = self.pane_rects();
                for pane in [Pane::Arranger, Pane::Clip] {
                    if let Some(pane_rect) = panes.get(pane) {
                        // Each pane paints only inside its own rect, so the
                        // docked panes can't bleed into each other, and
                        // stops at `content_right_x()`: the `RIGHT_PADDING_X`
                        // to the window edge stays bare canvas, the twin of
                        // the gap left of the grid (`030` § Timeline strip).
                        let mut clip = pane_rect.translate(rect.min.to_vec2());
                        clip.max.x = clip.max.x.min(self.content_right_x());
                        let clipped = painter.with_clip_rect(clip);
                        self.in_pane(pane, |display| display.draw_pane(&clipped, rect));
                    }
                }
                if let Some(lane) = panes.automation {
                    self.in_pane(Pane::Arranger, |display| {
                        display.draw_automation_lane(painter, rect, lane);
                    });
                }
                self.draw_knob_panel(painter, rect);
                self.draw_pane_split(painter, panes, rect);
                self.draw_column_focus_edge(painter, panes, rect);
                let hint = self.footer_hint();
                self.draw_status_bar(painter, hint.as_deref());
                self.show_track_rename(ui);
                self.show_marker_rename(ui);
                self.show_tempo_field(ui, Self::header_value_font());
                self.show_meter_field(ui, Self::header_value_font());
                self.draw_output_menu(painter);

                match self.overlay {
                    Some(Overlay::Settings) => self.draw_settings_view(painter, rect),
                    Some(Overlay::RestoringInstruments) => {
                        self.draw_instrument_restore_view(painter, rect);
                    }
                    None => {}
                }
                // Over any overlay: a rate picked in Settings restarts the
                // audio with Settings still up.
                self.draw_audio_restart_view(painter, rect);
                self.show_keyboard_search(ui);
                self.show_project_dialog(ui, rect);
            });

        // Latch transport running state for the next frame, to detect the
        // start edge (stopped -> running).
        let running = self.running.load(Ordering::Relaxed);
        // A fresh take starts a fresh overrun count. "Did this pass glitch" is
        // the actionable question; "has this session ever glitched" is not, and
        // a count that only ever grows stops meaning anything by mid-session.
        if running
            && !self.render.was_running_last_frame
            && let Some(load) = &self.audio_load
        {
            load.reset_counts();
        }
        self.render.was_running_last_frame = running;

        // ~30 fps while running. Deliberately a fixed timer, not
        // `request_repaint()` at the display refresh rate — that has been
        // tried and it makes the playhead vibrate. See "Rendering
        // Performance" in `030-ui-design.md`.
        //
        // A background-thread trigger (e.g. the performance lane, driven by
        // a physical MIDI key rather than a window input event) can flip
        // `running` true with nothing here to notice — that's handled by an
        // explicit `EventHandlers::request_repaint()` call at the trigger
        // site instead of polling for it here.
        //
        // Stopped, a meter kicked by a live note or by the last notes before
        // the stop falls with nothing else to wake the UI: the same frames.
        if running || self.any_track_meter_falling(monotonic_nanos()) {
            ctx.request_repaint_after(MOVING_FRAME);
        } else if self.audio_load.is_some() {
            // Stopped, the UI only wakes for input, and the header's DSP
            // chip would freeze at whatever it read last — while live-played
            // plugins are still rendering. A slow wake keeps it current;
            // faster adds nothing readable (the average settles in ~¼ s).
            ctx.request_repaint_after(DSP_IDLE_REFRESH);
        }
        // The footer message: one wake when its hold ends, then the fade's
        // frames; dropped once it is gone.
        if let Some(status) = &self.render.status {
            match status.next_repaint(Instant::now()) {
                Some(after) => ctx.request_repaint_after(after),
                None => self.render.status = None,
            }
        }
        // Last, after everything this frame that can call into a plugin (the
        // editor pump in `logic`, an editor opened from a key press here):
        // eframe paints next and would not notice a plugin's GL context
        // left current (`MainGlContext`).
        if let Some(gl) = &self.main_gl_context {
            gl.restore();
        }
    }

    /// This is the last thing the process does: it ends with
    /// [`exit_without_destructors`] rather than returning to AppKit's
    /// `terminate:` (which would call `exit()`) or to `main`. When reached
    /// via `terminate:` — rare now that Dock Quit and logout become a window
    /// close (`view::appkit`), but still possible if the main window is
    /// already gone — the whole call is nested inside
    /// AppKit's own `-[NSApplication terminate:]` notification post (it runs
    /// off winit's `app_will_terminate`, an observer callback for that same
    /// post). Stopping the audio thread here is required — otherwise the
    /// audio callback can call into a plugin the process is about to
    /// unload.
    ///
    /// Full teardown is split in two:
    /// - `teardown_gui()` (GUI extension `destroy` + close our host `NSWindow`)
    ///   is safe and already runs constantly during ordinary per-track
    ///   teardown — leaving it out left a stale, un-closed `NSWindow`
    ///   registered in AppKit's window list at exit, which crashed later
    ///   (`-[NSApplication _indexOfWindow:]` reading a corrupted weak
    ///   reference while routing the next event — no Stev frames in that
    ///   stack, but it lined up with an editor window left open at quit).
    /// - The plugin *instance* itself (the editor's `!Send` half) is leaked,
    ///   not dropped: a JUCE-based plugin's full `destroy()` tears down
    ///   JUCE's `Desktop` singleton, which calls
    ///   `-[NSDistributedNotificationCenter removeObserver:...]` —
    ///   reentering CoreFoundation's notification-registrar machinery while
    ///   it is already mid-iteration on this same thread, which segfaults
    ///   (observed with Surge XT). `clack` already tolerates a leaked,
    ///   never-destroyed `PluginInstance` (see `130-plugin-host.md`).
    ///
    /// Ending without `exit()` matters because `exit()` runs every loaded
    /// module's static destructors, which tear down the leaked instances'
    /// runtimes still in use (Kontakt 8 and FM8 segfaulted on every quit).
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(handle) = &self.instruments.audio {
            handle.shutdown.request_and_wait();
        }
        for slot in &mut self.instruments.track_instruments {
            if let Some(mut loaded) = slot.take() {
                loaded.editor.teardown_gui();
                std::mem::forget(loaded.editor);
            }
        }
        for (_, mut editor) in self.instruments.pending_instance_drop.drain(..) {
            editor.teardown_gui();
            std::mem::forget(editor);
        }
        if let Some(staging) = self.instruments.staging.take() {
            staging.leak();
        }
        // Nothing listens once the process is gone (`360-mcp-server.md`
        // decision 5).
        remove_socket();
        // `_exit` flushes nothing, so anything still buffered goes now.
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        exit_without_destructors(0)
    }
}

impl Display {
    /// Clears the `clip_frame_*` snapshots at the top of a draw call — they
    /// are repopulated by the sync passes, and a stale value must not carry
    /// across frames.
    pub(super) fn reset_clip_frame_snapshots(&mut self) {
        self.render.clip_frame_region_bounds = None;
        self.render.clip_frame_running = None;
        self.render.clip_frame_playback_tick = None;
        self.render.clip_frame_cursor_tick = None;
        self.render.clip_frame_scroll_x = None;
    }
}

/// The note (`(id, note, start, end)` in `notes`) covering grid point
/// `(note, tick)`, or `None` when the pointer is not over the grid
/// (`on_grid` false: the key column, the right padding). A zero-length note
/// still covers its start tick.
fn note_at_grid_point(
    mut notes: impl Iterator<Item = (Uuid, u8, i32, i32)>,
    on_grid: bool,
    note: u8,
    tick: i32,
) -> Option<Uuid> {
    if !on_grid {
        return None;
    }
    notes
        .find(|&(_, n, start, end)| n == note && tick >= start && tick < end.max(start + 1))
        .map(|(id, ..)| id)
}

/// The clip edge a pointer at screen `x` grabs, of `clips` given as
/// `(clip, start_x, end_x)`: any edge within `hit_px`, either side of it. An
/// edge of the clip the pointer is over (`start_x <= x < end_x`) beats one
/// whose clip it is outside, then the nearer edge wins, then the earlier
/// clip. So where two clips touch or stand a few pixels apart, the left
/// clip's end is grabbed from inside it and the right clip's start from
/// inside that one, Ableton's rule; in the gap itself the nearer edge. The
/// reach outside a clip stays, so a lone edge is as easy to catch as before.
fn clip_edge_hit<T: Copy>(
    x: f32,
    clips: impl Iterator<Item = (T, f32, f32)>,
    hit_px: f32,
) -> Option<(T, ClipResizeEdge)> {
    clips
        .flat_map(|(clip, start_x, end_x)| {
            let inside = (start_x..end_x).contains(&x);
            [
                (ClipResizeEdge::Start, start_x),
                (ClipResizeEdge::End, end_x),
            ]
            .map(|(edge, edge_x)| (clip, edge, inside, (x - edge_x).abs(), start_x))
        })
        .filter(|&(.., distance, _)| distance <= hit_px)
        .min_by(
            |&(_, _, a_in, a_dist, a_start), &(_, _, b_in, b_dist, b_start)| {
                b_in.cmp(&a_in)
                    .then(a_dist.total_cmp(&b_dist))
                    .then(a_start.total_cmp(&b_start))
            },
        )
        .map(|(clip, edge, ..)| (clip, edge))
}

/// Widest a note's edge zone gets, in screen pixels — see [`note_part_at`].
const NOTE_EDGE_HIT_PX: f32 = 5.0;

/// Which part of a note drawn from `left` to `right` (screen x) the pointer
/// at `x` is over: an edge within [`NOTE_EDGE_HIT_PX`] inside either end, the
/// body between. A zone is at most a third of the note's width, so a tiny
/// note keeps a body to move it by. Edges win over the body; the zones never
/// reach outside the note, so the empty grid beside it stays the grid.
fn note_part_at(x: f32, left: f32, right: f32) -> NotePart {
    let zone = NOTE_EDGE_HIT_PX.min((right - left) / 3.0);
    if x < left + zone {
        NotePart::Start
    } else if x >= right - zone {
        NotePart::End
    } else {
        NotePart::Body
    }
}

#[cfg(test)]
mod tests {
    use egui::epaint::{Fonts, TextOptions};
    use egui::{Color32, CornerRadius, FontId, Pos2, Rect, pos2};
    use uuid::Uuid;

    use super::{
        ADD_TRACK_ROW_H, ARRANGER_LANE_SEAM_W, ARRANGER_MIN_LANE_H, ArrangerLayout, CLIP_HEADER_H,
        TRACK_BTN_H, TRACK_BTN_W, TRACK_NAME_ROW_H, arranger_add_row_h, arranger_lane_h,
        arranger_max_scroll_y, arranger_scroll_y_to_show, clip_body_band, clip_click_tick,
        clip_resize_band, gap_spans, name_row_split, nearest_snap_tick, seam_inset_band, seam_y,
        snap_edge_ticks, tick_overlap, track_header_rects, track_name_row,
    };
    use super::{
        CLIP_CORNER_R, THUMBNAIL_MIN_SEMITONES, clip_corners, join_pitch_spans, rounded_body_part,
        thumbnail_note_h, thumbnail_note_y, thumbnail_pitch_frac, thumbnail_pitch_range,
    };
    use super::{
        ClipResizeDrag, ClipResizeEdge, NotePart, clip_edge_hit, note_at_grid_point, note_part_at,
    };
    use super::{FOCUS_EDGE_W, focus_edge_y};
    use super::{
        MeterBar, TRACK_METER_CHANNEL_GAP, TRACK_METER_FALL, TRACK_METER_GAP, TRACK_METER_W,
        TRACK_METER_ZERO_DB_HEIGHT, audio_meter_bar, db_to_meter_height, meter_centre_rect,
        meter_channel_rects, meter_level,
    };
    use super::{TRACK_HEADER_PAD_Y, TRACK_NAME_CAP_INSET};
    use crate::core::audio::meter::ChannelLevel;
    use crate::core::config::MAX_TRACKS;
    use crate::view::display::fields::track_rename::TRACK_NAME_FONT_SIZE;
    use crate::view::theme::fonts::font_definitions;

    #[test]
    fn the_focus_edge_ends_on_the_top_of_what_it_marks() {
        let y = focus_edge_y(54.0);
        assert_eq!(y + FOCUS_EDGE_W * 0.5, 54.0);
    }

    /// The physical-pixel span `[top, bottom)` a `width`-point line centred
    /// at `y` covers at `ppp`.
    fn physical_span(y: f32, width: f32, ppp: f32) -> (f32, f32) {
        let half = width * ppp / 2.0;
        (y * ppp - half, y * ppp + half)
    }

    #[test]
    fn seam_lands_on_whole_physical_pixels_at_any_width_and_scale() {
        for ppp in [1.0_f32, 1.5, 2.0, 3.0] {
            for width in [1.0, 1.5, 2.0] {
                // Only widths that are a whole number of physical pixels can
                // be crisp at all (1.5pt at 1× is 1.5px).
                if (width * ppp).fract() != 0.0 {
                    continue;
                }
                for k in 0..40 {
                    let y = 83.0 + k as f32 * 0.137;
                    let (top, bottom) = physical_span(seam_y(y, width, ppp), width, ppp);
                    assert_eq!(top.fract(), 0.0, "ppp {ppp}, width {width}, y {y}");
                    assert_eq!(bottom.fract(), 0.0, "ppp {ppp}, width {width}, y {y}");
                    // And it never moves the seam by more than a pixel.
                    assert!((seam_y(y, width, ppp) - y).abs() * ppp <= 1.0);
                }
            }
        }
    }

    #[test]
    fn seam_inset_band_keeps_the_same_gap_to_the_seams_in_every_lane() {
        for ppp in [1.0_f32, 1.5, 2.0, 3.0] {
            let seam_px = (ARRANGER_LANE_SEAM_W * ppp).round();
            let mut gaps = Vec::new();
            for k in 0..40 {
                // Fractional lane edges, as `lane_h` is the area over the
                // track count.
                let top = 83.0 + k as f32 * 77.137;
                let bottom = top + 77.137;
                let (band_top, band_bottom) = seam_inset_band(top, bottom, 6.0, ppp);
                let seam_top = seam_y(top, ARRANGER_LANE_SEAM_W, ppp) * ppp;
                let seam_bottom = seam_y(bottom, ARRANGER_LANE_SEAM_W, ppp) * ppp;
                let above = band_top * ppp - (seam_top + seam_px / 2.0);
                let below = (seam_bottom - seam_px / 2.0) - band_bottom * ppp;
                assert!((band_top * ppp).fract().abs() < 1e-3, "ppp {ppp}, k {k}");
                assert!((band_bottom * ppp).fract().abs() < 1e-3, "ppp {ppp}, k {k}");
                gaps.push((above.round(), below.round()));
            }
            let (above, below) = gaps[0];
            assert_eq!(above, below, "ppp {ppp}");
            assert!(
                gaps.iter().all(|&g| g == (above, below)),
                "ppp {ppp}: {gaps:?}"
            );
        }
    }

    #[test]
    fn retina_seam_widths_pick_centre_or_edge() {
        // 1.5pt at 2× = 3px (odd): centred on a pixel centre.
        assert_eq!(seam_y(10.3, 1.5, 2.0), 10.25);
        // 1pt at 2× = 2px (even): centred on a pixel edge.
        assert_eq!(seam_y(10.3, 1.0, 2.0), 10.5);
        // 1pt at 1× = 1px (odd): centred on a pixel centre.
        assert_eq!(seam_y(10.3, 1.0, 1.0), 10.5);
    }

    #[test]
    fn clip_body_band_insets_from_the_seams() {
        // 2×: the 3px seam on 200px snaps to 200.5 (its bottom edge 202),
        // the one on 320px to 320.5 (its top edge 319); the 2pt inset less
        // half the seam is 2.5px, rounded to 3.
        assert_eq!(clip_body_band(100.0, 60.0, 2.0), (102.5, 158.0));
    }

    #[test]
    fn clip_body_clears_the_lane_seams() {
        // The seam is centred on the lane boundary, so half of it sits inside
        // the lane; the clip body must start below it (and end above the next
        // one) with lane fill showing in between, at any fractional lane edge.
        let half_seam = ARRANGER_LANE_SEAM_W / 2.0;
        for k in 0..40 {
            let lane_y = 100.0 + k as f32 * 0.173;
            let lane_h = 59.6;
            let (top, bottom) = clip_body_band(lane_y, lane_h, 2.0);
            assert!(
                top - (lane_y + half_seam) >= 0.5,
                "lane_y {lane_y}: top {top}"
            );
            assert!(
                (lane_y + lane_h - half_seam) - bottom >= 0.5,
                "lane_y {lane_y}: bottom {bottom}"
            );
        }
    }

    #[test]
    fn clip_body_band_bounds_are_always_whole_pixels() {
        // Fractional lane top/height (lane_h = viewport_h / track count rarely
        // divides evenly) must still land on integer pixel rows so clips in
        // adjacent lanes read as flush.
        for ppp in [1.0_f32, 2.0] {
            let (top, bottom) = clip_body_band(100.37, 59.6, ppp);
            assert_eq!(top * ppp, (top * ppp).round());
            assert_eq!(bottom * ppp, (bottom * ppp).round());
            assert!(bottom > top);
        }
    }

    #[test]
    fn lanes_share_the_viewport_until_the_minimum_height() {
        assert_eq!(arranger_lane_h(800.0, 4, 0.0), 200.0);
        assert_eq!(arranger_lane_h(800.0, 16, 0.0), ARRANGER_MIN_LANE_H);
        // The `+` row's height comes off the share.
        assert_eq!(arranger_lane_h(822.0, 4, ADD_TRACK_ROW_H), 200.0);
    }

    #[test]
    fn lanes_scroll_only_as_far_as_the_last_lane() {
        assert_eq!(arranger_max_scroll_y(800.0, 200.0, 4, 0.0), 0.0);
        let lane_h = arranger_lane_h(500.0, 16, 0.0);
        assert_eq!(
            arranger_max_scroll_y(500.0, lane_h, 16, 0.0),
            lane_h * 16.0 - 500.0
        );
        // With a `+` row, as far as its bottom.
        let lane_h = arranger_lane_h(500.0, 12, ADD_TRACK_ROW_H);
        assert_eq!(
            arranger_max_scroll_y(500.0, lane_h, 12, ADD_TRACK_ROW_H),
            lane_h * 12.0 + ADD_TRACK_ROW_H - 500.0
        );
    }

    #[test]
    fn lane_viewport_span_is_the_lanes_band() {
        let layout = ArrangerLayout {
            markers_top: 4.0,
            markers_h: 16.0,
            performance_lane_top: 20.0,
            performance_lane_h: 30.0,
            lanes_top: 50.0,
            viewport_h: 400.0,
            scroll_y: 0.0,
            max_scroll_y: 600.0,
            lane_h: 72.0,
            track_count: 14,
            add_row_h: ADD_TRACK_ROW_H,
        };
        assert_eq!(layout.lanes_y_span(), (50.0, 450.0));
    }

    #[test]
    fn a_dragged_track_aims_at_the_nearest_gap_between_lanes() {
        let layout = ArrangerLayout {
            markers_top: 4.0,
            markers_h: 16.0,
            performance_lane_top: 20.0,
            performance_lane_h: 30.0,
            lanes_top: 50.0,
            viewport_h: 400.0,
            scroll_y: 100.0,
            max_scroll_y: 600.0,
            lane_h: 100.0,
            track_count: 4,
            add_row_h: ADD_TRACK_ROW_H,
        };
        // Lanes start at -50, 50, 150 and 250; the last ends at 350.
        assert_eq!(layout.gap_at(-500.0), 0);
        assert_eq!(layout.gap_at(99.0), 1);
        assert_eq!(layout.gap_at(101.0), 2);
        assert_eq!(layout.gap_at(301.0), 4);
        assert_eq!(layout.gap_at(900.0), 4);
    }

    /// The headers' hit test ends at the viewport's bottom, under which the
    /// automation lane sits over lanes scrolled down: its last pixel row
    /// still hits the track there, a y past it none, as `track_at` would.
    #[test]
    fn a_header_hit_stops_at_the_bottom_of_the_viewport() {
        let layout = ArrangerLayout {
            markers_top: 4.0,
            markers_h: 16.0,
            performance_lane_top: 20.0,
            performance_lane_h: 30.0,
            lanes_top: 50.0,
            viewport_h: 400.0,
            scroll_y: 0.0,
            max_scroll_y: 600.0,
            lane_h: 80.0,
            track_count: 12,
            add_row_h: ADD_TRACK_ROW_H,
        };
        assert_eq!(layout.track_in_viewport_at(49.9), None);
        assert_eq!(layout.track_in_viewport_at(50.0), Some(0));
        // Lane 5 runs 370..450, the viewport's last row is 449.x.
        assert_eq!(layout.track_in_viewport_at(449.9), Some(4));
        assert_eq!(layout.track_in_viewport_at(450.0), None);
        assert_eq!(layout.track_at(450.0), Some(5));
    }

    #[test]
    fn the_add_track_row_goes_at_the_track_cap() {
        assert_eq!(arranger_add_row_h(1), ADD_TRACK_ROW_H);
        assert_eq!(arranger_add_row_h(MAX_TRACKS - 1), ADD_TRACK_ROW_H);
        assert_eq!(arranger_add_row_h(MAX_TRACKS), 0.0);
    }

    #[test]
    fn revealing_a_lane_scrolls_only_as_far_as_needed() {
        let (viewport_h, lane_h) = (300.0, 100.0);
        // Lane 1 (100..200) is in view at scroll 0: nothing moves.
        assert_eq!(
            arranger_scroll_y_to_show(0.0, viewport_h, 100.0, lane_h),
            0.0
        );
        // Lane 4 (400..500) is below: its bottom lands on the viewport's bottom.
        assert_eq!(
            arranger_scroll_y_to_show(0.0, viewport_h, 400.0, lane_h),
            200.0
        );
        // With the `+` row under it, the row's bottom does.
        assert_eq!(
            arranger_scroll_y_to_show(0.0, viewport_h, 400.0, lane_h + ADD_TRACK_ROW_H),
            200.0 + ADD_TRACK_ROW_H
        );
        // Lane 0 is above a scrolled view: its top lands on the viewport's top.
        assert_eq!(
            arranger_scroll_y_to_show(250.0, viewport_h, 0.0, lane_h),
            0.0
        );
        // A lane taller than the viewport shows its top.
        assert_eq!(arranger_scroll_y_to_show(0.0, 50.0, 200.0, lane_h), 200.0);
    }

    #[test]
    fn clip_corners_round_only_the_clips_own_ends() {
        let r = CLIP_CORNER_R;
        assert_eq!(clip_corners(true, true), CornerRadius::same(r));
        let cut_right = clip_corners(true, false);
        assert_eq!((cut_right.nw, cut_right.sw), (r, r));
        assert_eq!((cut_right.ne, cut_right.se), (0, 0));
        let cut_left = clip_corners(false, true);
        assert_eq!((cut_left.nw, cut_left.sw), (0, 0));
        assert_eq!((cut_left.ne, cut_left.se), (r, r));
        assert_eq!(clip_corners(false, false), CornerRadius::ZERO);
    }

    /// Whether `p` is inside `body` drawn with every corner `r`, within `eps`.
    fn inside_rounded(body: Rect, r: f32, p: Pos2, eps: f32) -> bool {
        let cx = p.x.clamp(body.left() + r, body.right() - r);
        let cy = p.y.clamp(body.top() + r, body.bottom() - r);
        body.expand(eps).contains(p) && (p - pos2(cx, cy)).length() <= r + eps
    }

    fn assert_inside(points: &[Pos2], body: Rect, part: Rect) {
        let r = f32::from(CLIP_CORNER_R);
        assert!(points.len() >= 3, "{points:?} is not a polygon");
        for &p in points {
            assert!(part.expand(1e-3).contains(p), "{p:?} outside {part:?}");
            assert!(inside_rounded(body, r, p, 1e-3), "{p:?} past the body");
        }
    }

    #[test]
    fn rounded_body_part_of_the_whole_body_is_its_rounded_outline() {
        let body = Rect::from_min_max(pos2(10.0, 20.0), pos2(110.0, 80.0));
        let r = f32::from(CLIP_CORNER_R);
        let points = rounded_body_part(body, clip_corners(true, true), body);
        assert_inside(&points, body, body);
        // The arcs end where the straight edges start.
        for corner in [
            pos2(10.0 + r, 20.0),
            pos2(110.0 - r, 20.0),
            pos2(110.0, 80.0 - r),
            pos2(10.0, 80.0 - r),
        ] {
            assert!(points.iter().any(|p| (*p - corner).length() < 1e-3));
        }
        // Square corners give the rect itself.
        let square = rounded_body_part(body, CornerRadius::ZERO, body);
        assert_eq!(
            square,
            vec![
                body.left_top(),
                body.right_top(),
                body.right_bottom(),
                body.left_bottom()
            ]
        );
    }

    /// Regression: a 2pt accent line drawn as a rect of its own got its
    /// rounding clamped to 1pt and squared off the body's top corners.
    #[test]
    fn rounded_body_part_keeps_a_thin_top_band_inside_the_curve() {
        let body = Rect::from_min_max(pos2(10.0, 20.0), pos2(110.0, 80.0));
        let band = body.with_max_y(22.0);
        let points = rounded_body_part(body, clip_corners(true, true), band);
        assert_inside(&points, body, band);
        // It spans the band's full height, starting on the arc, not at the edge.
        let bottom: Vec<&Pos2> = points
            .iter()
            .filter(|p| (p.y - 22.0).abs() < 1e-3)
            .collect();
        assert!(!bottom.is_empty());
        assert!(bottom.iter().all(|p| p.x > 10.0 && p.x < 110.0));
    }

    /// Regression: a marquee overlay a few points wide at a clip's rounded
    /// end got a smaller radius than the body's and tinted the lane past it.
    #[test]
    fn rounded_body_part_keeps_a_narrow_end_overlay_inside_the_curve() {
        let body = Rect::from_min_max(pos2(10.0, 20.0), pos2(110.0, 80.0));
        let overlay = body.with_min_x(108.0);
        let points = rounded_body_part(body, clip_corners(true, true), overlay);
        assert_inside(&points, body, overlay);
        // A part clear of the body is empty.
        let outside = Rect::from_min_max(pos2(200.0, 20.0), pos2(210.0, 80.0));
        assert!(rounded_body_part(body, clip_corners(true, true), outside).len() < 3);
    }

    #[test]
    fn thumbnail_note_h_grows_with_the_lane_within_bounds() {
        assert_eq!(thumbnail_note_h(0.0), 2.0);
        assert_eq!(thumbnail_note_h(20.0), 2.0);
        assert_eq!(thumbnail_note_h(50.0), 3.0);
        assert_eq!(thumbnail_note_h(200.0), 4.0);
    }

    /// Regression: the bars were placed as if 6px tall but drawn 2px, so the
    /// lowest note floated 4px above the bottom of the note area.
    #[test]
    fn thumbnail_notes_span_the_whole_note_area() {
        let (top, h) = (100.0, 40.0);
        let note_h = thumbnail_note_h(h);
        assert_eq!(thumbnail_note_y(top, h, note_h, 1.0), top);
        assert_eq!(thumbnail_note_y(top, h, note_h, 0.0) + note_h, top + h);
        // A note area shorter than a bar pins every note to its top.
        assert_eq!(thumbnail_note_y(top, 1.0, 2.0, 0.0), top);
    }

    #[test]
    fn thumbnail_range_fits_the_track_but_never_under_two_octaves() {
        // Wider than two octaves: the notes themselves.
        assert_eq!(thumbnail_pitch_range((30, 70)), (30.0, 70.0));
        // Narrower: two octaves from C to C around the notes.
        let range = thumbnail_pitch_range((60, 60));
        assert_eq!(range, (48.0, 72.0));
        assert_eq!(thumbnail_pitch_frac(60, range), 0.5);
        // No C-to-C window holds these: moved just far enough to.
        assert_eq!(thumbnail_pitch_range((59, 75)), (59.0, 83.0));
    }

    /// Every note must land inside the note area, nothing clamps it there.
    #[test]
    fn thumbnail_range_holds_every_note_of_the_track() {
        for lo in 0..=127 {
            for hi in lo..=127 {
                let (bottom, top) = thumbnail_pitch_range((lo, hi));
                assert!(bottom <= f32::from(lo) && f32::from(hi) <= top);
                assert!(top - bottom >= THUMBNAIL_MIN_SEMITONES);
            }
        }
    }

    /// Regression: the window was centred exactly on the notes, so raising a
    /// track's top note lowered all its others, and a transposed only clip
    /// looked the same as before.
    #[test]
    fn a_small_edit_leaves_the_thumbnail_range_alone() {
        let range = thumbnail_pitch_range((60, 64));
        assert_eq!(thumbnail_pitch_range((60, 66)), range);
        assert_eq!(thumbnail_pitch_range((62, 66)), range);
        assert_eq!(thumbnail_pitch_range((58, 62)), range);
    }

    /// Notes below C2 used to be flattened onto the bottom edge.
    #[test]
    fn thumbnail_keeps_the_shape_of_a_low_bass_line() {
        let range = thumbnail_pitch_range((24, 35));
        assert!(thumbnail_pitch_frac(24, range) < thumbnail_pitch_frac(28, range));
        assert!(thumbnail_pitch_frac(28, range) < thumbnail_pitch_frac(35, range));
    }

    #[test]
    fn joined_pitch_spans_hold_both_and_skip_clips_without_notes() {
        assert_eq!(
            join_pitch_spans(Some((40, 50)), Some((45, 70))),
            Some((40, 70))
        );
        assert_eq!(join_pitch_spans(Some((40, 50)), None), Some((40, 50)));
        assert_eq!(join_pitch_spans(None, Some((40, 50))), Some((40, 50)));
        assert_eq!(join_pitch_spans(None, None), None);
    }

    #[test]
    fn clip_body_band_never_collapses_on_a_tiny_lane() {
        let (top, bottom) = clip_body_band(0.0, 4.0, 2.0);
        assert!(bottom >= top + 0.5);
    }

    #[test]
    fn clip_resize_band_is_the_lane_top_strip() {
        let (top, bottom) = clip_resize_band(100.0, 150.0);
        assert_eq!(top, 100.0);
        assert_eq!(bottom, 100.0 + CLIP_HEADER_H);
    }

    #[test]
    fn clip_resize_band_never_exceeds_half_a_short_lane() {
        let (top, bottom) = clip_resize_band(0.0, 10.0);
        assert_eq!(top, 0.0);
        assert_eq!(bottom, 5.0);
    }

    #[test]
    fn controls_fit_and_dont_overlap_in_a_normal_lane() {
        let r = track_header_rects(100.0, 120.0, 12.0, 110.0).expect("should fit");
        // All inside the lane.
        assert!(r.name.min.y >= 100.0);
        assert!(r.pan.max.y <= 220.0);
        // Row order top→bottom: name, solo/mute, then volume, then pan, no
        // overlap.
        assert!(r.name.max.y <= r.solo.min.y);
        assert!(r.solo.max.y <= r.volume.min.y);
        assert!(r.volume.max.y <= r.pan.min.y);
        // S left of M, with the gap between them; the output chip right of
        // M, on the same row, out to the column's right edge.
        assert!(r.solo.max.x < r.mute.min.x);
        assert!(r.mute.max.x < r.output.min.x);
        assert_eq!(r.output.min.y, r.mute.min.y);
        assert_eq!(r.output.height(), TRACK_BTN_H);
        assert_eq!(r.output.max.x, 110.0);
        assert_eq!(r.solo.width(), TRACK_BTN_W);
        assert_eq!(r.mute.width(), TRACK_BTN_W);
        // Buttons left-aligned with the bars.
        assert_eq!(r.solo.min.x, r.volume.min.x);
        // The name row and the bars span the full column.
        assert_eq!((r.name.min.x, r.name.max.x), (12.0, 110.0));
        assert_eq!(r.name.height(), TRACK_NAME_ROW_H);
        assert_eq!(r.volume.min.x, 12.0);
        assert_eq!(r.pan.max.x, 110.0);
        // Top-aligned: the name's capitals and the meter one padding down,
        // the room left over below the stack.
        assert_eq!(
            r.name.min.y + TRACK_NAME_CAP_INSET,
            100.0 + TRACK_HEADER_PAD_Y
        );
        assert_eq!(r.meter.min.y, 100.0 + TRACK_HEADER_PAD_Y);
        assert_eq!(r.meter.max.y, 220.0 - TRACK_HEADER_PAD_Y);
        assert!(220.0 - r.pan.max.y > TRACK_HEADER_PAD_Y);
    }

    #[test]
    fn none_when_lane_too_short_or_column_too_narrow() {
        assert!(track_header_rects(0.0, 20.0, 12.0, 110.0).is_none());
        assert!(track_header_rects(0.0, 120.0, 12.0, 15.0).is_none());
    }

    #[test]
    fn the_whole_stack_fits_the_shortest_lane_with_the_padding_below() {
        let r = track_header_rects(0.0, ARRANGER_MIN_LANE_H, 12.0, 110.0).unwrap();
        assert!(ARRANGER_MIN_LANE_H - r.pan.max.y >= TRACK_HEADER_PAD_Y);
    }

    #[test]
    fn the_name_cap_inset_matches_the_font() {
        let mut fonts = Fonts::new(TextOptions::default(), font_definitions());
        let mut fonts = fonts.with_pixels_per_point(2.0);
        let galley = fonts.layout_no_wrap(
            "H".to_owned(),
            FontId::proportional(TRACK_NAME_FONT_SIZE),
            Color32::WHITE,
        );
        let h = &galley.rows[0].glyphs[0];
        // The line is centred in the row; the capital's ink starts
        // `uv_rect.offset.y` above its baseline.
        let line_top = (TRACK_NAME_ROW_H - galley.size().y) / 2.0;
        let cap_top = line_top + h.pos.y + h.uv_rect.offset.y;
        assert!((cap_top - TRACK_NAME_CAP_INSET).abs() <= 0.5, "{cap_top}");
    }

    #[test]
    fn a_taller_lane_leaves_the_controls_where_they_were() {
        let short = track_header_rects(0.0, ARRANGER_MIN_LANE_H, 12.0, 110.0).unwrap();
        let tall = track_header_rects(0.0, 400.0, 12.0, 110.0).unwrap();
        assert_eq!(short.name, tall.name);
        assert_eq!(short.pan, tall.pan);
        assert!(tall.meter.height() > short.meter.height());
    }

    #[test]
    fn the_name_row_is_the_last_of_the_header_to_go() {
        // In the stack when it fits.
        let stack = track_header_rects(0.0, 120.0, 12.0, 110.0).unwrap();
        assert_eq!(track_name_row(0.0, 120.0, 12.0, 110.0), Some(stack.name));
        // Alone, at the same top, on a lane too short for the rest.
        assert!(track_header_rects(50.0, 30.0, 12.0, 110.0).is_none());
        let alone = track_name_row(50.0, 30.0, 12.0, 110.0).unwrap();
        assert_eq!(alone.height(), TRACK_NAME_ROW_H);
        assert_eq!(alone.min.y, stack.name.min.y + 50.0);
        // Gone only when not even it fits.
        assert!(track_name_row(0.0, 12.0, 12.0, 110.0).is_none());
        assert!(track_name_row(0.0, 120.0, 12.0, 15.0).is_none());
    }

    #[test]
    fn the_swatch_leads_the_name_row_and_the_name_takes_the_rest() {
        let row = track_header_rects(0.0, 120.0, 12.0, 110.0).unwrap().name;
        let (swatch, text) = name_row_split(row);
        // A thin upright bar at the row's left, centred on it, inside it.
        assert!(swatch.height() > swatch.width());
        assert!(row.contains_rect(swatch));
        assert_eq!(swatch.min.x, row.min.x);
        assert_eq!(swatch.center().y, row.center().y);
        // The name right of it, a gap apart, to the row's end, full height.
        assert!(text.min.x > swatch.max.x);
        assert_eq!(text.max.x, row.max.x);
        assert_eq!(text.y_range(), row.y_range());
        // A row too narrow for both: the swatch shrinks, the name gets nothing.
        let narrow = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, TRACK_NAME_ROW_H));
        let (swatch, text) = name_row_split(narrow);
        assert_eq!(swatch.width(), 1.0);
        assert_eq!(text.width(), 0.0);
    }

    #[test]
    fn a_point_in_each_control_is_inside_only_that_control() {
        let r = track_header_rects(0.0, 120.0, 12.0, 110.0).unwrap();
        for (name, rect) in [
            ("name", r.name),
            ("solo", r.solo),
            ("mute", r.mute),
            ("output", r.output),
            ("volume", r.volume),
            ("pan", r.pan),
        ] {
            let c = rect.center();
            let others = [r.name, r.solo, r.mute, r.output, r.volume, r.pan];
            let hits = others.iter().filter(|o| o.contains(c)).count();
            assert_eq!(hits, 1, "{name} centre hits {hits} rects");
        }
    }

    #[test]
    fn tick_overlap_partial_and_full_and_touching() {
        assert_eq!(tick_overlap(0, 100, 50, 150), Some((50, 100)));
        assert_eq!(tick_overlap(0, 100, 20, 80), Some((20, 80)));
        assert_eq!(tick_overlap(0, 100, -50, 200), Some((0, 100)));
        // Half-open: touching at an edge is not an overlap.
        assert_eq!(tick_overlap(0, 100, 100, 200), None);
        assert_eq!(tick_overlap(0, 100, -100, 0), None);
        // Disjoint.
        assert_eq!(tick_overlap(0, 100, 200, 300), None);
    }

    #[test]
    fn gap_spans_no_clips_is_the_whole_selection() {
        assert_eq!(gap_spans(&[], 0, 100), vec![(0, 100)]);
    }

    #[test]
    fn gap_spans_one_clip_fully_covering_the_selection_leaves_no_gap() {
        assert_eq!(gap_spans(&[(0, 200)], 50, 150), Vec::<(i32, i32)>::new());
    }

    #[test]
    fn gap_spans_clips_on_both_edges_leave_the_middle_gap() {
        // Clips [0,40) and [160,200) inside a [0,200) selection leave a
        // [40,160) gap.
        assert_eq!(gap_spans(&[(0, 40), (160, 200)], 0, 200), vec![(40, 160)]);
    }

    #[test]
    fn gap_spans_clip_fully_outside_the_selection_is_ignored() {
        assert_eq!(gap_spans(&[(500, 600)], 0, 100), vec![(0, 100)]);
    }

    #[test]
    fn gap_spans_unsorted_input_is_handled() {
        assert_eq!(gap_spans(&[(160, 200), (0, 40)], 0, 200), vec![(40, 160)]);
    }

    #[test]
    fn note_at_grid_point_hits_the_note_under_the_pointer() {
        let id = Uuid::new_v4();
        let notes = || [(id, 60, 0, 480), (Uuid::new_v4(), 64, 0, 480)].into_iter();
        assert_eq!(note_at_grid_point(notes(), true, 60, 240), Some(id));
        assert_eq!(note_at_grid_point(notes(), true, 60, 480), None);
        assert_eq!(note_at_grid_point(notes(), true, 62, 240), None);
    }

    /// Regression: a click on the key column hit the note scrolled
    /// underneath it.
    #[test]
    fn note_at_grid_point_ignores_a_pointer_off_the_grid() {
        let notes = [(Uuid::new_v4(), 60, 0, 480)].into_iter();
        assert_eq!(note_at_grid_point(notes, false, 60, 240), None);
    }

    /// `clip_edge_hit` over clips given as `(name, start_x, end_x)`.
    fn edge_hit(
        x: f32,
        clips: &[(&'static str, f32, f32)],
    ) -> Option<(&'static str, ClipResizeEdge)> {
        clip_edge_hit(x, clips.iter().copied(), 5.0)
    }

    #[test]
    fn touching_clips_give_each_side_of_the_seam_its_own_edge() {
        let clips = [("a", 0.0, 100.0), ("b", 100.0, 200.0)];
        assert_eq!(edge_hit(97.0, &clips), Some(("a", ClipResizeEdge::End)));
        assert_eq!(edge_hit(99.5, &clips), Some(("a", ClipResizeEdge::End)));
        assert_eq!(edge_hit(100.0, &clips), Some(("b", ClipResizeEdge::Start)));
        assert_eq!(edge_hit(103.0, &clips), Some(("b", ClipResizeEdge::Start)));
    }

    #[test]
    fn a_tiny_gap_leaves_both_edges_reachable() {
        // The regression: a 2px gap, where the left clip's end used to win
        // the whole 12px span both reaches cover.
        let clips = [("a", 0.0, 100.0), ("b", 102.0, 200.0)];
        assert_eq!(edge_hit(98.0, &clips), Some(("a", ClipResizeEdge::End)));
        assert_eq!(edge_hit(100.5, &clips), Some(("a", ClipResizeEdge::End)));
        assert_eq!(edge_hit(101.5, &clips), Some(("b", ClipResizeEdge::Start)));
        assert_eq!(edge_hit(104.0, &clips), Some(("b", ClipResizeEdge::Start)));
        // Dead centre of the gap: the earlier clip.
        assert_eq!(edge_hit(101.0, &clips), Some(("a", ClipResizeEdge::End)));
    }

    #[test]
    fn a_lone_edge_keeps_its_reach_outside_the_clip() {
        let clips = [("a", 100.0, 200.0)];
        assert_eq!(edge_hit(95.0, &clips), Some(("a", ClipResizeEdge::Start)));
        assert_eq!(edge_hit(205.0, &clips), Some(("a", ClipResizeEdge::End)));
        assert_eq!(edge_hit(94.9, &clips), None);
        assert_eq!(edge_hit(150.0, &clips), None);
    }

    #[test]
    fn a_narrow_clip_gives_the_nearer_of_its_edges() {
        let clips = [("a", 100.0, 106.0)];
        assert_eq!(edge_hit(101.0, &clips), Some(("a", ClipResizeEdge::Start)));
        assert_eq!(edge_hit(105.0, &clips), Some(("a", ClipResizeEdge::End)));
    }

    #[test]
    fn note_part_at_tells_the_edges_from_the_body() {
        // A 100px note: 5px edge zones.
        assert_eq!(note_part_at(100.0, 100.0, 200.0), NotePart::Start);
        assert_eq!(note_part_at(104.9, 100.0, 200.0), NotePart::Start);
        assert_eq!(note_part_at(105.0, 100.0, 200.0), NotePart::Body);
        assert_eq!(note_part_at(194.9, 100.0, 200.0), NotePart::Body);
        assert_eq!(note_part_at(195.0, 100.0, 200.0), NotePart::End);
        assert_eq!(note_part_at(199.9, 100.0, 200.0), NotePart::End);
    }

    #[test]
    fn a_tiny_note_keeps_its_middle_third_as_body() {
        // A 9px note: 3px zones, so the middle 3px still move it.
        assert_eq!(note_part_at(102.9, 100.0, 109.0), NotePart::Start);
        assert_eq!(note_part_at(104.5, 100.0, 109.0), NotePart::Body);
        assert_eq!(note_part_at(106.0, 100.0, 109.0), NotePart::End);
    }

    // --- Track meter ---

    #[test]
    fn the_meter_sits_right_of_the_controls_padded_like_them() {
        let rects = track_header_rects(0.0, 200.0, 12.0, 104.0).unwrap();
        assert_eq!(rects.meter.min.x, 104.0 + TRACK_METER_GAP);
        assert_eq!(
            rects.meter.width(),
            2.0 * TRACK_METER_W + TRACK_METER_CHANNEL_GAP
        );
        assert_eq!(
            (rects.meter.min.y, rects.meter.max.y),
            (TRACK_HEADER_PAD_Y, 200.0 - TRACK_HEADER_PAD_Y)
        );
    }

    #[test]
    fn the_meter_splits_into_two_channels_with_a_gap() {
        let rects = track_header_rects(0.0, 200.0, 12.0, 104.0).unwrap();
        let [left, right] = meter_channel_rects(rects.meter);
        assert_eq!(left.min, rects.meter.min);
        assert_eq!(right.max, rects.meter.max);
        assert_eq!(left.width(), TRACK_METER_W);
        assert_eq!(right.width(), TRACK_METER_W);
        assert_eq!(right.min.x - left.max.x, TRACK_METER_CHANNEL_GAP);
        assert_eq!(left.height(), rects.meter.height());
    }

    #[test]
    fn a_midi_meter_is_one_channel_wide_and_centred() {
        let rects = track_header_rects(0.0, 200.0, 12.0, 104.0).unwrap();
        let bar = meter_centre_rect(rects.meter);
        assert_eq!(bar.width(), TRACK_METER_W);
        assert_eq!(bar.center(), rects.meter.center());
        assert_eq!(bar.height(), rects.meter.height());
    }

    #[test]
    fn the_audio_scale_is_linear_in_db_from_minus_60_to_plus_6() {
        assert_eq!(db_to_meter_height(f32::NEG_INFINITY), 0.0);
        assert_eq!(db_to_meter_height(-90.0), 0.0);
        assert_eq!(db_to_meter_height(-60.0), 0.0);
        assert_eq!(db_to_meter_height(-27.0), 0.5);
        assert_eq!(db_to_meter_height(6.0), 1.0);
        assert_eq!(db_to_meter_height(12.0), 1.0);
        // 0 dBFS leaves headroom above it.
        assert!((TRACK_METER_ZERO_DB_HEIGHT - 60.0 / 66.0).abs() < 1e-6);
        assert_eq!(TRACK_METER_ZERO_DB_HEIGHT, db_to_meter_height(0.0));
    }

    #[test]
    fn an_audio_bar_shows_peak_rms_and_a_hold_that_clips_over_0_db() {
        assert_eq!(
            audio_meter_bar(ChannelLevel::default()),
            MeterBar::default()
        );
        let bar = audio_meter_bar(ChannelLevel {
            peak: 1.0,
            rms: 0.001, // −60 dB
            hold: 1.0,
        });
        let zero = TRACK_METER_ZERO_DB_HEIGHT;
        assert_eq!(bar.peak, zero);
        assert_eq!(bar.level, 0.0);
        assert_eq!(bar.hold, Some((zero, false)), "0 dBFS isn't a clip");
        let clipped = audio_meter_bar(ChannelLevel {
            hold: 1.5, // +3.5 dB
            ..ChannelLevel::default()
        });
        let (height, clip) = clipped.hold.unwrap();
        assert!(clip);
        assert!(height > zero && height < 1.0, "in the headroom: {height}");
    }

    #[test]
    fn the_meter_falls_from_the_velocity_at_a_steady_rate() {
        let fall = TRACK_METER_FALL.as_nanos() as u64;
        let on = 5_000_000_000;
        // Never played: empty, even in the app's first moments.
        assert_eq!(meter_level(None, 1), 0.0);
        assert_eq!(meter_level(Some((on, 127)), on), 1.0);
        // A clip note due a moment from now has already kicked it.
        assert_eq!(meter_level(Some((on + 1_000_000, 127)), on), 1.0);
        assert!((meter_level(Some((on, 127)), on + fall / 2) - 0.5).abs() < 1e-6);
        // A softer note starts lower and so empties sooner, at the same rate.
        assert!((meter_level(Some((on, 64)), on) - 64.0 / 127.0).abs() < 1e-6);
        assert_eq!(meter_level(Some((on, 64)), on + fall * 6 / 10), 0.0);
        assert_eq!(meter_level(Some((on, 127)), on + 10 * fall), 0.0);
    }

    /// A click in the clip view goes past the clip's end only onto room that
    /// shows, and no further than the end itself can go.
    #[test]
    fn a_clip_click_goes_past_the_end_only_where_it_shows() {
        // A clip ending at 1400, its end free to go to 5240, a grid of 480.
        let click = |snapped, view_end| clip_click_tick(snapped, 480, (0, 5240), 1400, view_end);
        assert_eq!(click(960, 1400), 960, "inside");
        assert_eq!(click(1440, 1400), 1400, "it fills the width: its end");
        assert_eq!(click(1440, 1399), 1400, "a pixel's rounding short of it");
        assert_eq!(click(1440, 3000), 1440, "room in view after it");
        assert_eq!(click(3360, 3000), 2880, "the last grid line in view");
        assert_eq!(click(5760, 9000), 5240, "as far as the end can go");
        // Zoomed in on its middle, the snap goes out of view as before.
        assert_eq!(click(960, 900), 960);
    }

    #[test]
    fn nearest_snap_tick_takes_the_nearer_of_grid_and_edges() {
        let grid = (1920, 116.0);
        let edges = [(1625, 100.0), (3840, 300.0)];
        assert_eq!(nearest_snap_tick(103.0, grid, edges), 1625);
        assert_eq!(nearest_snap_tick(112.0, grid, edges), 1920);
        assert_eq!(nearest_snap_tick(112.0, grid, []), 1920);
    }

    /// Two touching clips share an x; the earlier tick wins, and the grid
    /// line loses a tie to an earlier edge too.
    #[test]
    fn nearest_snap_tick_prefers_the_earlier_tick_on_a_tie() {
        let grid = (2400, 192.0);
        assert_eq!(
            nearest_snap_tick(100.0, grid, [(1920, 100.0), (960, 100.0)]),
            960
        );
        assert_eq!(nearest_snap_tick(150.0, grid, [(960, 108.0)]), 960);
    }

    /// The flicker found hand-testing: an edge at x = 100 with the grid line
    /// at x = 116 beyond it. With a 5px reach on the edge, x = 90 gave the
    /// grid line and x = 96 the edge, back left; nearest-wins never moves
    /// against the pointer.
    #[test]
    fn nearest_snap_tick_never_moves_back_past_an_edge() {
        let (grid, edge) = ((1920, 116.0), [(1625, 100.0)]);
        let ticks: Vec<i32> = [90.0, 96.0, 110.0]
            .into_iter()
            .map(|x| nearest_snap_tick(x, grid, edge))
            .collect();
        assert_eq!(ticks, [1625, 1625, 1920]);
    }

    /// Two clips on track 0 (a resized one and its neighbour) and one on
    /// track 1.
    fn snap_test_clips(resized: Uuid) -> Vec<(usize, Uuid, (i32, i32))> {
        vec![
            (0, resized, (0, 2400)),
            (0, Uuid::from_u128(2), (3600, 4800)),
            (1, Uuid::from_u128(3), (960, 1920)),
        ]
    }

    #[test]
    fn snap_edge_ticks_are_the_clips_on_the_track() {
        let clips = snap_test_clips(Uuid::from_u128(1));
        let edges: Vec<i32> = snap_edge_ticks(clips.into_iter(), 0, None).collect();
        assert_eq!(edges, [0, 2400, 3600, 4800]);
    }

    /// The regression found hand-testing: an end dragged out from an
    /// off-grid tick (1625) couldn't be dragged back to it. The resized
    /// clip counts with its edges at the press, not where the drag has
    /// put them (2400 here).
    #[test]
    fn snap_edge_ticks_keep_a_resized_clips_edges_at_the_press() {
        let id = Uuid::from_u128(1);
        let drag = ClipResizeDrag {
            track_idx: 0,
            clip_id: id,
            edge: ClipResizeEdge::End,
            ticks_at_press: (0, 1625),
        };
        let on_track = |track| -> Vec<i32> {
            snap_edge_ticks(snap_test_clips(id).into_iter(), track, Some(drag)).collect()
        };
        assert_eq!(on_track(0), [3600, 4800, 0, 1625]);
        assert_eq!(on_track(1), [960, 1920]);
    }
}
