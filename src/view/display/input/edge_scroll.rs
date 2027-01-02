//! The drag auto-scroll (`archive/720-drag-autoscroll.md`): a drag held in a zone
//! just inside an edge of the arranger or the clip view, or past the edge,
//! scrolls the view that way each frame — in time for every drag that
//! places something in time, across tracks or pitches too for the moves
//! and the arranger marquee, across tracks alone for a track header — and re-applies the drag at the pointer held
//! to the visible content, so what is dragged travels with the edge. The
//! scroll belongs to the user's gesture and stays where it ended.

use egui::Pos2;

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

/// How far outward a drag pressed in an edge zone must be pushed before it
/// scrolls past that edge, in points. A handle at the content's right edge
/// can be grabbed up to `CLIP_EDGE_HIT_PX` outside it, so a press alone may
/// be past the edge. Kept small: full screen, such a press has only the rest
/// of `RIGHT_PADDING_X` to push into.
const EDGE_SCROLL_PUSH: f32 = 2.0;

/// The range a held drag's pointer has covered on one axis, which
/// decides where the auto-scroll starts (`720` decision 6): a zone the press
/// landed in scrolls nothing until the pointer has left it once, so grabbing
/// something by the edge of the view doesn't set it moving. Until then only
/// a push outward, past the edge, counts.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AxisArming {
    /// The highest position so far: the furthest from the left or top edge.
    max_seen: f32,
    /// The lowest position so far: the furthest from the right or bottom edge.
    min_seen: f32,
}

impl AxisArming {
    /// The arming of a drag first seen at `pos`.
    fn pressed_at(pos: f32) -> Self {
        Self {
            max_seen: pos,
            min_seen: pos,
        }
    }

    /// The arming after seeing the pointer at `pos`.
    fn seen_at(self, pos: f32) -> Self {
        Self {
            max_seen: self.max_seen.max(pos),
            min_seen: self.min_seen.min(pos),
        }
    }

    /// The positions outside which the band `(lo, hi)` scrolls: a zone's
    /// inner line once the pointer has been out of the zone, for the rest of
    /// the drag; before that the edge, or `EDGE_SCROLL_PUSH` outward of the
    /// innermost point so far where that is further out.
    fn scroll_lines(self, (lo, hi): (f32, f32)) -> (f32, f32) {
        let zone = zone_width(hi - lo);
        let start = if self.max_seen >= lo + zone {
            lo + zone
        } else {
            lo.min(self.max_seen - EDGE_SCROLL_PUSH)
        };
        let end = if self.min_seen <= hi - zone {
            hi - zone
        } else {
            hi.max(self.min_seen + EDGE_SCROLL_PUSH)
        };
        (start, end)
    }
}

/// The edge zones of the drag now held, both axes: `Some` from the first
/// frame of a drag the auto-scroll serves to the frame after it ends
/// (`GestureState::edge_arming`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::view::display) struct EdgeArming {
    /// The left and right zones.
    x: AxisArming,
    /// The top and bottom zones.
    y: AxisArming,
}

impl EdgeArming {
    /// The arming of a drag first seen at `(x, y)`.
    fn pressed_at(x: f32, y: f32) -> Self {
        Self {
            x: AxisArming::pressed_at(x),
            y: AxisArming::pressed_at(y),
        }
    }

    /// The arming after seeing the pointer at `(x, y)`.
    fn seen_at(self, x: f32, y: f32) -> Self {
        Self {
            x: self.x.seen_at(x),
            y: self.y.seen_at(y),
        }
    }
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
    /// A track header, moving the track.
    TrackMove,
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
            | ScrollingDrag::AutomationSpan
            | ScrollingDrag::TrackMove => Pane::Arranger,
            ScrollingDrag::NoteMove
            | ScrollingDrag::NoteResize
            | ScrollingDrag::WindowEdge
            | ScrollingDrag::WheelSpan => Pane::Clip,
        }
    }

    /// Whether it scrolls in time: every drag but a track header's, whose
    /// pointer is beside the timeline, past its left edge.
    fn scrolls_in_time(self) -> bool {
        self != ScrollingDrag::TrackMove
    }

    /// Whether it scrolls across the tracks or the pitches.
    fn scrolls_vertically(self) -> bool {
        match self {
            ScrollingDrag::ClipMove
            | ScrollingDrag::Marquee
            | ScrollingDrag::NoteMove
            | ScrollingDrag::TrackMove => true,
            ScrollingDrag::ClipEdge
            | ScrollingDrag::LoopBand
            | ScrollingDrag::Marker
            | ScrollingDrag::NoteResize
            | ScrollingDrag::WindowEdge
            | ScrollingDrag::WheelSpan
            | ScrollingDrag::AutomationSpan => false,
        }
    }

    /// Whether it scrolls the clip view past its scroll range (`720`
    /// decision 9): a note can go anywhere in time, while a wheel span
    /// stays within the clip's reach, which the range already covers, and
    /// all a held window band handle can reach is part of it
    /// (`clip_scroll_span`).
    fn passes_clip_range(self) -> bool {
        match self {
            ScrollingDrag::NoteMove | ScrollingDrag::NoteResize => true,
            ScrollingDrag::ClipMove
            | ScrollingDrag::Marquee
            | ScrollingDrag::ClipEdge
            | ScrollingDrag::LoopBand
            | ScrollingDrag::Marker
            | ScrollingDrag::WindowEdge
            | ScrollingDrag::WheelSpan
            | ScrollingDrag::AutomationSpan
            | ScrollingDrag::TrackMove => false,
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
        if let Some(drag) = gesture.track_drag {
            return Some((ScrollingDrag::TrackMove, drag.dragging));
        }
        None
    }

    /// One frame of `drag`'s auto-scroll in its pane, with the pointer at
    /// `(x, y)`: notes where the pointer has been, then, once the
    /// drag has latched, scrolls each axis it serves and re-applies it at
    /// the pointer held to the content (`720` decision 8). Returns whether
    /// the view moved.
    fn edge_scroll(&mut self, drag: ScrollingDrag, latched: bool, dt: f32, x: f32, y: f32) -> bool {
        let x_band = (self.content_origin_x(), self.content_right_x());
        let y_band = drag
            .scrolls_vertically()
            .then(|| self.vertical_scroll_band(drag.pane()))
            .filter(|(top, bottom)| bottom - top >= 1.0);

        let arming = self
            .gesture
            .edge_arming
            .map_or_else(|| EdgeArming::pressed_at(x, y), |seen| seen.seen_at(x, y));
        self.gesture.edge_arming = Some(arming);
        if !latched {
            return false;
        }

        let delta_x = if drag.scrolls_in_time() {
            edge_scroll_velocity(x, x_band, arming.x) * dt
        } else {
            0.0
        };
        let delta_y = y_band.map_or(0.0, |band| edge_scroll_velocity(y, band, arming.y) * dt);
        let moved_x = delta_x != 0.0 && self.scroll_time_by(drag, delta_x);
        let moved_y = delta_y != 0.0 && self.scroll_vertically_by(drag.pane(), delta_y);
        if !(moved_x || moved_y) {
            return false;
        }
        let edge_x = if drag.scrolls_in_time() {
            x.clamp(x_band.0, x_band.1 - 1.0)
        } else {
            x
        };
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
    /// the start): a note drag's past the clip view's scroll range if need be,
    /// as a note can go anywhere in time. The view stays there after it
    /// (`clip_scroll_bounds`). Returns whether the view moved.
    fn scroll_time_by(&mut self, drag: ScrollingDrag, delta: f32) -> bool {
        match drag.pane() {
            Pane::Arranger => {
                let before = self.render.arranger_scroll_x;
                self.scroll_arranger_by(delta);
                self.render.arranger_scroll_x != before
            }
            Pane::Clip => {
                let before = self.render.clip_scroll_x;
                if drag.passes_clip_range() {
                    self.render.clip_scroll_x -= delta;
                } else {
                    self.scroll_clip_by(delta);
                }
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
            ScrollingDrag::TrackMove => self.extend_track_drag(x, y),
        }
    }
}

/// The zone's width on a band `len` points long: `EDGE_SCROLL_ZONE`, or half
/// the band where it is too short for two zones.
fn zone_width(len: f32) -> f32 {
    EDGE_SCROLL_ZONE.min(len / 2.0).max(0.0)
}

/// How fast the view auto-scrolls with the pointer `depth` points into the
/// zone (from its inner line) or past an unarmed zone's line, in points per
/// second: a crawl on entering, faster the deeper in, capped.
fn edge_scroll_speed(depth: f32) -> f32 {
    (EDGE_SCROLL_MIN_SPEED + depth * EDGE_SCROLL_GAIN).min(EDGE_SCROLL_MAX_SPEED)
}

/// The auto-scroll's signed speed on one axis, in points per second, with
/// the pointer at `pos` on `band`: positive toward the start (left or top,
/// the sign of a wheel delta toward bar 1, track 1 or the top pitch),
/// negative toward the end, `0` between the lines
/// (`AxisArming::scroll_lines`).
fn edge_scroll_velocity(pos: f32, band: (f32, f32), arming: AxisArming) -> f32 {
    let (start_line, end_line) = arming.scroll_lines(band);
    if pos < start_line {
        edge_scroll_speed(start_line - pos)
    } else if pos > end_line {
        -edge_scroll_speed(pos - end_line)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AxisArming, EDGE_SCROLL_GAIN, EDGE_SCROLL_MAX_SPEED, EDGE_SCROLL_MIN_SPEED,
        EDGE_SCROLL_PUSH, EDGE_SCROLL_ZONE, ScrollingDrag, edge_scroll_speed, edge_scroll_velocity,
        zone_width,
    };
    use crate::core::view_state::Pane;
    use crate::view::display::Display;

    const BAND: (f32, f32) = (100.0, 1100.0);
    const ARMED: AxisArming = AxisArming {
        max_seen: 600.0,
        min_seen: 600.0,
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
        let right = AxisArming::pressed_at(BAND.1 - 5.0);
        assert_eq!(edge_scroll_velocity(BAND.1 - 1.0, BAND, right), 0.0);
        assert_eq!(edge_scroll_velocity(BAND.1, BAND, right), 0.0);
        assert_eq!(
            edge_scroll_velocity(BAND.1 + 10.0, BAND, right),
            -edge_scroll_speed(10.0)
        );
        let left = AxisArming::pressed_at(BAND.0 + 5.0);
        assert_eq!(
            edge_scroll_velocity(BAND.0 - 10.0, BAND, left),
            edge_scroll_speed(10.0)
        );
    }

    #[test]
    fn a_press_past_the_edge_scrolls_only_once_pushed_outward() {
        // A window handle at the right edge, grabbed from just outside it:
        // held still, or jittering, nothing scrolls.
        let press = BAND.1 + 4.0;
        let arming = AxisArming::pressed_at(press);
        assert_eq!(edge_scroll_velocity(press, BAND, arming), 0.0);
        assert_eq!(edge_scroll_velocity(press + 1.0, BAND, arming), 0.0);
        assert!(edge_scroll_velocity(press + EDGE_SCROLL_PUSH + 0.5, BAND, arming) < 0.0);
        // Moved inward first, the push counts from there.
        let inward = arming.seen_at(BAND.1 + 1.0);
        assert_eq!(edge_scroll_velocity(BAND.1 + 1.0, BAND, inward), 0.0);
        assert!(edge_scroll_velocity(press, BAND, inward) < 0.0);
        // The left edge mirrors it.
        let press = BAND.0 - 4.0;
        let arming = AxisArming::pressed_at(press);
        assert_eq!(edge_scroll_velocity(press, BAND, arming), 0.0);
        assert!(edge_scroll_velocity(press - EDGE_SCROLL_PUSH - 0.5, BAND, arming) > 0.0);
    }

    #[test]
    fn the_outermost_handle_press_has_room_to_push() {
        // Full screen the pointer stops at the display's edge.
        const {
            assert!(Display::CLIP_EDGE_HIT_PX + EDGE_SCROLL_PUSH < Display::RIGHT_PADDING_X);
        }
    }

    #[test]
    fn a_press_in_a_zone_arms_it_only_once_the_pointer_leaves() {
        // Pressed in the right zone: the left one is armed, the right not.
        let at_press = AxisArming::pressed_at(BAND.1 - 5.0);
        let left_line = BAND.0 + EDGE_SCROLL_ZONE;
        assert_eq!(at_press.scroll_lines(BAND), (left_line, BAND.1));
        // Still in it, or past the edge: still not.
        let past = at_press.seen_at(BAND.1 + 30.0);
        assert_eq!(past.scroll_lines(BAND), (left_line, BAND.1));
        // Out of it once: armed for the rest of the drag, back in it too.
        let back = past.seen_at(600.0).seen_at(BAND.1 - 5.0);
        assert_eq!(
            back.scroll_lines(BAND),
            (left_line, BAND.1 - EDGE_SCROLL_ZONE)
        );
    }

    #[test]
    fn zones_narrow_on_a_short_band_without_overlapping() {
        assert_eq!(zone_width(1000.0), EDGE_SCROLL_ZONE);
        assert_eq!(zone_width(30.0), 15.0);
        let band = (0.0, 30.0);
        let armed = AxisArming::pressed_at(15.0);
        assert_eq!(edge_scroll_velocity(15.0, band, armed), 0.0);
        assert!(edge_scroll_velocity(14.0, band, armed) > 0.0);
        assert!(edge_scroll_velocity(16.0, band, armed) < 0.0);
    }

    #[test]
    fn drags_scroll_in_time_and_the_moves_vertically_and_a_track_only_so() {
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
            (ScrollingDrag::TrackMove, Pane::Arranger, true),
        ];
        for (drag, pane, vertical) in drags {
            assert_eq!(drag.pane(), pane, "{drag:?}");
            assert_eq!(drag.scrolls_vertically(), vertical, "{drag:?}");
            let in_time = drag != ScrollingDrag::TrackMove;
            assert_eq!(drag.scrolls_in_time(), in_time, "{drag:?}");
        }
        assert!(ScrollingDrag::NoteMove.passes_clip_range());
        assert!(ScrollingDrag::NoteResize.passes_clip_range());
        assert!(!ScrollingDrag::WindowEdge.passes_clip_range());
    }
}
