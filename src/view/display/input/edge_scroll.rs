//! The drag auto-scroll (`archive/720-drag-autoscroll.md`): a drag held in a zone
//! just inside an edge of the arranger or the clip view, or past the edge,
//! scrolls the view that way each frame — in time for every drag that
//! places something in time, across tracks or pitches too for the moves
//! and the arranger marquee — and re-applies the drag at the pointer held
//! to the visible content, so what is dragged travels with the edge. The
//! scroll belongs to the user's gesture and stays where it ended.

use egui::Pos2;

use crate::view::display::state::span_union;

use super::*;

/// Width of the zone inside each edge where a held drag starts scrolling,
/// in points (`720` decision 5). The right edge of a full-screen window is
/// the display's, so the pointer can't go past it: the zone is the only way
/// to scroll that way there.
const EDGE_SCROLL_ZONE: f32 = 24.0;

/// Edge auto-scroll speed on entering the zone, in points per second — a
/// crawl of about five rows a second at full row height.
const EDGE_SCROLL_MIN_SPEED: f32 = 150.0;

/// How much faster the edge auto-scroll goes per point the pointer is into
/// the zone or past the edge, in points per second.
const EDGE_SCROLL_GAIN: f32 = 15.0;

/// The edge auto-scroll's top speed, in points per second.
const EDGE_SCROLL_MAX_SPEED: f32 = 3000.0;

/// Which of a held drag's edge zones may scroll the view, on one axis
/// (`720` decision 6): a zone the press landed in scrolls nothing until the
/// pointer has left it once, so grabbing something by the edge of the view
/// doesn't set it moving. Until then only the part past the edge counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct AxisArming {
    /// The left or top zone.
    start: bool,
    /// The right or bottom zone.
    end: bool,
}

impl AxisArming {
    /// The arming after seeing the pointer at `pos` on the band `(lo, hi)`:
    /// a zone the pointer is outside of is armed for the rest of the drag.
    fn armed_at(self, pos: f32, (lo, hi): (f32, f32)) -> Self {
        let zone = zone_width(hi - lo);
        Self {
            start: self.start || pos >= lo + zone,
            end: self.end || pos <= hi - zone,
        }
    }
}

/// The edge zones of the drag now held, both axes: `Some` from the first
/// frame of a drag the auto-scroll serves to the frame after it ends
/// (`GestureState::edge_arming`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::view::display) struct EdgeArming {
    /// The left and right zones.
    x: AxisArming,
    /// The top and bottom zones.
    y: AxisArming,
}

/// A held drag the auto-scroll serves (`720` decision 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollingDrag {
    /// The arranger's clip band move, a whole clip or a marqueed block.
    ClipMove,
    /// The arranger's mouse marquee.
    Marquee,
    /// An arranger clip edge.
    ClipEdge,
    /// The arranger's loop band, an edge or the body.
    LoopBand,
    /// A flag of the marker strip, a numbered marker's or a section's.
    Marker,
    /// A piano-roll note move.
    NoteMove,
    /// A piano-roll note resize, either end.
    NoteResize,
    /// A handle of the clip view's window band.
    WindowEdge,
    /// A wheel lane's span.
    WheelSpan,
    /// A stretch of the arranger's automation lane.
    AutomationSpan,
}

impl ScrollingDrag {
    /// The pane the drag is in.
    fn pane(self) -> Pane {
        match self {
            ScrollingDrag::ClipMove
            | ScrollingDrag::Marquee
            | ScrollingDrag::ClipEdge
            | ScrollingDrag::LoopBand
            | ScrollingDrag::Marker
            | ScrollingDrag::AutomationSpan => Pane::Arranger,
            ScrollingDrag::NoteMove
            | ScrollingDrag::NoteResize
            | ScrollingDrag::WindowEdge
            | ScrollingDrag::WheelSpan => Pane::Clip,
        }
    }

    /// Whether it scrolls across the tracks or the pitches as well as in
    /// time.
    fn scrolls_vertically(self) -> bool {
        match self {
            ScrollingDrag::ClipMove | ScrollingDrag::Marquee | ScrollingDrag::NoteMove => true,
            ScrollingDrag::ClipEdge
            | ScrollingDrag::LoopBand
            | ScrollingDrag::Marker
            | ScrollingDrag::NoteResize
            | ScrollingDrag::WindowEdge
            | ScrollingDrag::WheelSpan
            | ScrollingDrag::AutomationSpan => false,
        }
    }

    /// Whether the clip view's scroll range widens to follow it (`720`
    /// decision 9): a note can go anywhere in time, while a wheel span
    /// stays within the clip's reach, which the range already covers, and
    /// a held window band handle widens it itself
    /// (`window_edge_scroll_span`).
    fn widens_clip_range(self) -> bool {
        match self {
            ScrollingDrag::NoteMove | ScrollingDrag::NoteResize => true,
            ScrollingDrag::ClipMove
            | ScrollingDrag::Marquee
            | ScrollingDrag::ClipEdge
            | ScrollingDrag::LoopBand
            | ScrollingDrag::Marker
            | ScrollingDrag::WindowEdge
            | ScrollingDrag::WheelSpan
            | ScrollingDrag::AutomationSpan => false,
        }
    }
}

impl Display {
    /// Per-frame drag auto-scroll: while a drag it serves is held with the
    /// pointer in an armed edge zone or past an edge, scrolls its pane that
    /// way (faster the deeper in, `edge_scroll_speed` × `dt`) and re-applies
    /// the drag at the pointer held to the visible content. Returns whether
    /// the view moved, so the frame can ask for the next one while the
    /// pointer holds still. `pointer` is egui's latest pointer position.
    pub(in crate::view::display) fn auto_scroll_drag(
        &mut self,
        dt: f32,
        pointer: Option<Pos2>,
    ) -> bool {
        let Some((drag, latched)) = self.scrolling_drag() else {
            self.gesture.edge_arming = None;
            return false;
        };
        let Some(Pos2 { x, y }) = pointer else {
            return false;
        };
        self.in_pane(drag.pane(), |d| d.edge_scroll(drag, latched, dt, x, y))
    }

    /// The held drag the auto-scroll serves, and whether it is past its
    /// latch (a press not yet a drag scrolls nothing, but arms its zones);
    /// `None` with none held. A keyboard clip move has no pointer and isn't
    /// served.
    fn scrolling_drag(&self) -> Option<(ScrollingDrag, bool)> {
        let gesture = &self.gesture;
        if gesture.time_selection_anchor.is_some() {
            return Some((ScrollingDrag::Marquee, true));
        }
        if let Some(drag) = gesture.clip_move_drag
            && !drag.via_keyboard
        {
            return Some((ScrollingDrag::ClipMove, drag.dragging));
        }
        if gesture.clip_resize_drag.is_some() {
            return Some((ScrollingDrag::ClipEdge, true));
        }
        if let Some(drag) = gesture.region_drag {
            return Some((ScrollingDrag::LoopBand, drag.dragging));
        }
        if let Some(drag) = gesture.marker_drag {
            return Some((ScrollingDrag::Marker, drag.dragging));
        }
        if let Some(drag) = &gesture.note_drag {
            let kind = if drag.is_resize() {
                ScrollingDrag::NoteResize
            } else {
                ScrollingDrag::NoteMove
            };
            return Some((kind, drag.dragging));
        }
        if gesture.window_edge_drag.is_some() {
            return Some((ScrollingDrag::WindowEdge, true));
        }
        if gesture.wheel_span_anchor.is_some() {
            return Some((ScrollingDrag::WheelSpan, true));
        }
        if gesture.automation_anchor().is_some() {
            return Some((ScrollingDrag::AutomationSpan, true));
        }
        None
    }

    /// One frame of `drag`'s auto-scroll in its pane, with the pointer at
    /// `(x, y)`: arms the zones the pointer is outside of, then, once the
    /// drag has latched, scrolls each axis it serves and re-applies it at
    /// the pointer held to the content (`720` decision 8). Returns whether
    /// the view moved.
    fn edge_scroll(&mut self, drag: ScrollingDrag, latched: bool, dt: f32, x: f32, y: f32) -> bool {
        let x_band = (self.content_origin_x(), self.content_right_x());
        let y_band = drag
            .scrolls_vertically()
            .then(|| self.vertical_scroll_band(drag.pane()))
            .filter(|(top, bottom)| bottom - top >= 1.0);

        let mut arming = self.gesture.edge_arming.unwrap_or_default();
        arming.x = arming.x.armed_at(x, x_band);
        if let Some(band) = y_band {
            arming.y = arming.y.armed_at(y, band);
        }
        self.gesture.edge_arming = Some(arming);
        if !latched {
            return false;
        }

        let delta_x = edge_scroll_velocity(x, x_band, arming.x) * dt;
        let delta_y = y_band.map_or(0.0, |band| edge_scroll_velocity(y, band, arming.y) * dt);
        let moved_x = delta_x != 0.0 && self.scroll_time_by(drag, delta_x);
        let moved_y = delta_y != 0.0 && self.scroll_vertically_by(drag.pane(), delta_y);
        if !(moved_x || moved_y) {
            return false;
        }
        let edge_x = x.clamp(x_band.0, x_band.1 - 1.0);
        let edge_y = y_band.map_or(y, |(top, bottom)| y.clamp(top, bottom - 1.0));
        self.extend_scrolled_drag(drag, edge_x, edge_y);
        true
    }

    /// The band the vertical auto-scroll watches in `pane`: the arranger's
    /// lane viewport, or the piano roll's note area.
    fn vertical_scroll_band(&self, pane: Pane) -> (f32, f32) {
        match pane {
            Pane::Arranger => self.arranger_layout().lanes_y_span(),
            Pane::Clip => self.note_area_y_span(),
        }
    }

    /// Scrolls the drag's pane in time by `delta` points (positive toward
    /// the start), widening the clip view's range first for a note drag
    /// (`clip_drag_span`). Returns whether the view moved.
    fn scroll_time_by(&mut self, drag: ScrollingDrag, delta: f32) -> bool {
        match drag.pane() {
            Pane::Arranger => {
                let before = self.render.arranger_scroll_x;
                self.scroll_arranger_by(delta);
                self.render.arranger_scroll_x != before
            }
            Pane::Clip => {
                let ppt = self.pixels_per_tick();
                let (min_scroll_x, max_scroll_x) =
                    self.clip_scroll_bounds(self.region_bounds_snapshot(), ppt);
                let target = self.render.clip_scroll_x - delta;
                // Widened only when the range would stop the scroll, so a
                // drag that stays inside it leaves nothing behind.
                if drag.widens_clip_range() && !(min_scroll_x..=max_scroll_x).contains(&target) {
                    let step_ticks = (delta / ppt).abs().ceil() as i32;
                    self.widen_clip_drag_span(step_ticks * delta.signum() as i32);
                }
                let before = self.render.clip_scroll_x;
                self.scroll_clip_by(delta);
                self.render.clip_scroll_x != before
            }
        }
    }

    /// Scrolls `pane` vertically by `delta` points (positive toward track 1
    /// or the top pitch). Returns whether the view moved.
    fn scroll_vertically_by(&mut self, pane: Pane, delta: f32) -> bool {
        match pane {
            Pane::Arranger => {
                let before = self.arranger_layout().scroll_y;
                self.scroll_arranger_lanes_by(delta);
                self.arranger_layout().scroll_y != before
            }
            Pane::Clip => {
                let before = self.render.clip_centre_row;
                self.scroll_note_area_by(delta);
                self.render.clip_centre_row != before
            }
        }
    }

    /// Re-applies `drag` at `(x, y)`, through the same `extend_*` a pointer
    /// move takes.
    fn extend_scrolled_drag(&mut self, drag: ScrollingDrag, x: f32, y: f32) {
        match drag {
            ScrollingDrag::ClipMove => self.extend_clip_move_drag(x, y),
            ScrollingDrag::Marquee => self.extend_time_selection(x, y),
            ScrollingDrag::ClipEdge => self.extend_clip_resize_drag(x),
            ScrollingDrag::LoopBand => self.extend_region_drag(x, y),
            ScrollingDrag::Marker => self.extend_marker_drag(x, y),
            ScrollingDrag::NoteMove | ScrollingDrag::NoteResize => self.extend_note_drag(x, y),
            ScrollingDrag::WindowEdge => self.extend_window_edge_drag(x),
            ScrollingDrag::WheelSpan => self.extend_wheel_span(x),
            ScrollingDrag::AutomationSpan => self.extend_automation_span(x),
        }
    }
}

/// The zone's width on a band `len` points long: `EDGE_SCROLL_ZONE`, or half
/// the band where it is too short for two zones.
fn zone_width(len: f32) -> f32 {
    EDGE_SCROLL_ZONE.min(len / 2.0).max(0.0)
}

/// How fast the view auto-scrolls with the pointer `depth` points into the
/// zone (from its inner line) or past an unarmed edge, in points per
/// second: a crawl on entering, faster the deeper in, capped.
fn edge_scroll_speed(depth: f32) -> f32 {
    (EDGE_SCROLL_MIN_SPEED + depth * EDGE_SCROLL_GAIN).min(EDGE_SCROLL_MAX_SPEED)
}

/// The auto-scroll's signed speed on one axis, in points per second, with
/// the pointer at `pos` on the band `(lo, hi)`: positive toward the start
/// (left or top, the sign of a wheel delta toward bar 1, track 1 or the top
/// pitch), negative toward the end, `0` between the zones. An armed zone
/// starts at its inner line; an unarmed one only past the edge.
fn edge_scroll_velocity(pos: f32, (lo, hi): (f32, f32), armed: AxisArming) -> f32 {
    let zone = zone_width(hi - lo);
    let start_line = if armed.start { lo + zone } else { lo };
    let end_line = if armed.end { hi - zone } else { hi };
    if pos < start_line {
        edge_scroll_speed(start_line - pos)
    } else if pos > end_line {
        -edge_scroll_speed(pos - end_line)
    } else {
        0.0
    }
}

impl Display {
    /// Takes the clip view as it is into the kept drag span
    /// (`RenderState::clip_drag_span`): `sync_clip_scroll` does, each frame a
    /// note drag is held, so the scroll range never shrinks under the drag.
    /// Clip pane only.
    pub(in crate::view::display) fn hold_clip_view_in_range(&mut self) {
        self.widen_clip_drag_span(0);
    }

    /// Widens the kept drag span to the clip view and `step` ticks past it
    /// (`widened_drag_span`). Clip pane only.
    fn widen_clip_drag_span(&mut self, step: i32) {
        let (view_start, view_end) = self.clip_view_ticks();
        let view = (view_start.floor() as i32, view_end.ceil() as i32);
        self.render.clip_drag_span =
            Some(widened_drag_span(self.render.clip_drag_span, view, step));
    }
}

/// The clip view's drag span (`RenderState::clip_drag_span`) widened so the
/// view `(view_start, view_end)` can scroll `step` ticks (positive toward
/// the start), when the scroll range would stop it: the view and the step
/// taken into `span` (with a `step` of 0, the view alone: a press holding
/// it, `hold_clip_view_in_range`). Before tick 0 too:
/// a note drag reads the pointer unfloored (`screen_x_to_any_tick`), so the
/// left edge carries a note as far as the right one does.
fn widened_drag_span(
    span: Option<(i32, i32)>,
    (view_start, view_end): (i32, i32),
    step: i32,
) -> (i32, i32) {
    let wanted = if step > 0 {
        (view_start - step, view_end)
    } else {
        (view_start, view_end - step)
    };
    span.map_or(wanted, |span| span_union(span, wanted))
}

#[cfg(test)]
mod tests {
    use super::{
        AxisArming, EDGE_SCROLL_GAIN, EDGE_SCROLL_MAX_SPEED, EDGE_SCROLL_MIN_SPEED,
        EDGE_SCROLL_ZONE, ScrollingDrag, edge_scroll_speed, edge_scroll_velocity,
        widened_drag_span, zone_width,
    };
    use crate::core::view_state::Pane;

    const BAND: (f32, f32) = (100.0, 1100.0);
    const ARMED: AxisArming = AxisArming {
        start: true,
        end: true,
    };

    #[test]
    fn edge_scroll_speeds_up_with_depth_and_caps() {
        assert_eq!(edge_scroll_speed(0.0), EDGE_SCROLL_MIN_SPEED);
        assert!(edge_scroll_speed(40.0) > edge_scroll_speed(10.0));
        assert_eq!(edge_scroll_speed(1e6), EDGE_SCROLL_MAX_SPEED);
    }

    #[test]
    fn nothing_scrolls_between_the_zones() {
        assert_eq!(edge_scroll_velocity(600.0, BAND, ARMED), 0.0);
        assert_eq!(
            edge_scroll_velocity(BAND.0 + EDGE_SCROLL_ZONE, BAND, ARMED),
            0.0
        );
        assert_eq!(
            edge_scroll_velocity(BAND.1 - EDGE_SCROLL_ZONE, BAND, ARMED),
            0.0
        );
    }

    #[test]
    fn an_armed_zone_scrolls_from_its_inner_line_toward_its_edge() {
        // Just inside the right zone: a crawl toward the end (negative).
        let entering = edge_scroll_velocity(BAND.1 - EDGE_SCROLL_ZONE + 1.0, BAND, ARMED);
        assert!(entering < 0.0);
        assert!(-entering < EDGE_SCROLL_MIN_SPEED + 2.0 * EDGE_SCROLL_GAIN);
        // At the edge, inside the window: already well past the crawl.
        let at_edge = edge_scroll_velocity(BAND.1, BAND, ARMED);
        assert_eq!(at_edge, -edge_scroll_speed(EDGE_SCROLL_ZONE));
        // Past the edge: faster still.
        assert!(edge_scroll_velocity(BAND.1 + 40.0, BAND, ARMED) < at_edge);
        // The left zone mirrors it, toward the start (positive).
        assert_eq!(edge_scroll_velocity(BAND.0, BAND, ARMED), -at_edge);
    }

    #[test]
    fn an_unarmed_zone_scrolls_only_past_its_edge() {
        let unarmed = AxisArming::default();
        assert_eq!(edge_scroll_velocity(BAND.1 - 5.0, BAND, unarmed), 0.0);
        assert_eq!(edge_scroll_velocity(BAND.1, BAND, unarmed), 0.0);
        assert_eq!(
            edge_scroll_velocity(BAND.1 + 10.0, BAND, unarmed),
            -edge_scroll_speed(10.0)
        );
        assert_eq!(
            edge_scroll_velocity(BAND.0 - 10.0, BAND, unarmed),
            edge_scroll_speed(10.0)
        );
    }

    #[test]
    fn a_press_in_a_zone_arms_it_only_once_the_pointer_leaves() {
        // Pressed in the right zone: the left one is armed, the right not.
        let at_press = AxisArming::default().armed_at(BAND.1 - 5.0, BAND);
        assert_eq!(
            at_press,
            AxisArming {
                start: true,
                end: false
            }
        );
        // Still in it, or past the edge: still not.
        assert_eq!(at_press.armed_at(BAND.1 + 30.0, BAND), at_press);
        // Out of it once: armed for the rest of the drag, back in it too.
        let left_once = at_press.armed_at(600.0, BAND);
        assert_eq!(left_once, ARMED);
        assert_eq!(left_once.armed_at(BAND.1 - 5.0, BAND), ARMED);
    }

    #[test]
    fn zones_narrow_on_a_short_band_without_overlapping() {
        assert_eq!(zone_width(1000.0), EDGE_SCROLL_ZONE);
        assert_eq!(zone_width(30.0), 15.0);
        let band = (0.0, 30.0);
        assert_eq!(edge_scroll_velocity(15.0, band, ARMED), 0.0);
        assert!(edge_scroll_velocity(14.0, band, ARMED) > 0.0);
        assert!(edge_scroll_velocity(16.0, band, ARMED) < 0.0);
    }

    #[test]
    fn the_drag_span_widens_by_the_step_on_the_side_scrolled() {
        let view = (1920, 5760);
        assert_eq!(widened_drag_span(None, view, -100), (1920, 5860));
        assert_eq!(widened_drag_span(None, view, 100), (1820, 5760));
        // Before tick 0 too, as far as the right edge goes the other way.
        assert_eq!(widened_drag_span(None, (50, 4000), 100), (-50, 4000));
        // Kept, and grown, across frames.
        assert_eq!(widened_drag_span(Some((0, 9600)), view, -100), (0, 9600));
        assert_eq!(
            widened_drag_span(Some((3000, 5800)), view, -100),
            (1920, 5860)
        );
    }

    #[test]
    fn a_press_holds_the_view_it_found_in_the_drag_span() {
        // A note drag's press (`hold_clip_view_in_range`): the view joins
        // the span as it is, so the range can't shrink under it.
        let view = (-38_400, -34_560);
        assert_eq!(widened_drag_span(None, view, 0), view);
        assert_eq!(
            widened_drag_span(Some((-36_000, 9600)), view, 0),
            (-38_400, 9600)
        );
    }

    #[test]
    fn every_drag_scrolls_in_time_and_the_moves_vertically_too() {
        let drags = [
            (ScrollingDrag::ClipMove, Pane::Arranger, true),
            (ScrollingDrag::Marquee, Pane::Arranger, true),
            (ScrollingDrag::ClipEdge, Pane::Arranger, false),
            (ScrollingDrag::LoopBand, Pane::Arranger, false),
            (ScrollingDrag::Marker, Pane::Arranger, false),
            (ScrollingDrag::NoteMove, Pane::Clip, true),
            (ScrollingDrag::NoteResize, Pane::Clip, false),
            (ScrollingDrag::WindowEdge, Pane::Clip, false),
            (ScrollingDrag::WheelSpan, Pane::Clip, false),
            (ScrollingDrag::AutomationSpan, Pane::Arranger, false),
        ];
        for (drag, pane, vertical) in drags {
            assert_eq!(drag.pane(), pane, "{drag:?}");
            assert_eq!(drag.scrolls_vertically(), vertical, "{drag:?}");
        }
        assert!(ScrollingDrag::NoteMove.widens_clip_range());
        assert!(ScrollingDrag::NoteResize.widens_clip_range());
        assert!(!ScrollingDrag::WindowEdge.widens_clip_range());
    }
}
