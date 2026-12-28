//! Painting the arranger's performance-lane row (`110-performance-lane.md`):
//! the gutter and its selection accent, and in the content area the keyboard
//! that drives the lane, lined up with where its keys jump
//! (`archive/510-performance-lane-keyboard.md`), running on along the timeline
//! from bar 1 (`archive/560-performance-lane-reach.md`). Key `k` is a white or black
//! key by its pitch class (`key_pitch_class`, key 0 a C) and spans one key
//! length (a bar, half a bar or a beat, `KeyLength`) from `key_tick(k)`,
//! picked from the `Bar` / `½` / `Beat` chip in the gutter
//! (§ Step 1b): a thin strip along the lane's bottom edge carries each
//! key, drawn as a keyboard (an unbroken white strip, each black key a block
//! hanging from its top), unnamed: which note plays a key depends on where
//! the hand is (`archive/570-lane-octave-buttons.md` § 4). A key the
//! live keyboard holds lights while the lane is armed, on the key its press
//! landed on. While armed, the keys the player's hand is on (the
//! sequencer's `Hand`) are washed where its presses land: one unbroken
//! stretch placed by octave around the arranger cursor, moved an octave by
//! the keyboard's previous/next buttons (`archive/570-lane-octave-buttons.md`).
//! Static otherwise: it changes with zoom, scroll, the meter, the cursor
//! and those buttons, never with playing (the playhead is the trigger's
//! feedback).

use std::ops::Range;

use egui::{Align2, CornerRadius, FontId, Painter, Pos2, Rect, Stroke, pos2, vec2};

use super::arranger::lane_grid_fill;
use super::piano_keys::{is_black_key, row_seam_w};
use super::*;
use crate::core::time::Meter;
use crate::models::performance_lane::{KeyLength, key_pitch_class, key_tick};

/// Height of the key strip along the lane's bottom edge. Narrow, as the
/// piano roll's key column is: the piano roll's near-white and near-black
/// read well in a narrow band and stark filling the whole row (tried first).
const KEY_STRIP_H: f32 = 8.0;

/// How far down the strip a black key hangs, as a share of `KEY_STRIP_H`; the
/// white strip runs unbroken beneath it. Drawn flat, white and black
/// alternating, the black keys vanished into the dark lane and the strip
/// read as a dashed line.
const BLACK_KEY_DEPTH: f32 = 0.6;

/// Strength of the key strip while the lane is unarmed, so the row doesn't
/// compete with the tracks under it; armed, it is drawn at full strength.
/// Tune by eye in every palette.
const UNARMED_KEY_STRENGTH: f32 = 0.5;

/// Strength of the accent wash over a held key's span above the strip, whose
/// own piece of the strip lights in the full accent. Tune by eye.
const HELD_KEY_WASH: f32 = 0.25;

/// Strength of the accent wash over the keys the player's hand is on,
/// above the strip: under a held key's, so a held key still
/// stands out inside it. Tune by eye.
const KEYBED_WINDOW_WASH: f32 = 0.1;

/// Strength of the accent tint over the gutter while the lane is selected:
/// the lane fill's own (`lane_grid_fill`), under a selected track header's
/// 0.18 so the lit chips stand out from it. Tune by eye in every palette.
const SELECTED_LANE_TINT: f32 = 0.12;

/// A control in the lane's gutter: a key-length chip's segment (`Bar`,
/// `½`, `Beat`), which picks how far a key jumps, or the `Q`, which turns launch
/// quantize on or off (`archive/610-launch-quantize.md` § Turning it off). A click
/// on one does that and nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::view::display) enum GutterControl {
    /// A segment of the key-length chip.
    KeyLength(KeyLength),
    /// The launch-quantize `Q`.
    LaunchQuantize,
}

impl GutterControl {
    /// Its text.
    fn label(self) -> &'static str {
        match self {
            GutterControl::KeyLength(KeyLength::Bar) => "Bar",
            GutterControl::KeyLength(KeyLength::HalfBar) => "½",
            GutterControl::KeyLength(KeyLength::Beat) => "Beat",
            GutterControl::LaunchQuantize => "Q",
        }
    }
}

impl Display {
    /// Draws the performance-lane row (above track 1), from
    /// `draw_arranger_backgrounds`: the gutter (an accent tint and the 4px
    /// left marker while armed), then the content area's lane fill and the
    /// keys (module doc), and the row's bottom seam. `draw_timeline` stops
    /// its in-lane grid lines short of the row: the key edges are the beat
    /// lines here. Not a track: its geometry comes from
    /// `Display::arranger_layout()`, the same source
    /// `track_idx_at`/`performance_lane_hit_at` use for hit-testing.
    pub(super) fn draw_performance_lane_row(&self, painter: &Painter, rect: Rect) {
        let layout = self.arranger_layout();
        let lane_top = rect.min.y + layout.performance_lane_top;
        let lane_h = layout.performance_lane_h;
        let lane_bottom = lane_top + lane_h;
        let armed = self.performance_lane_selected();
        let accent = theme::accent();

        let column_right = self.content_origin_x() - Self::TRACK_COLUMN_GRID_GAP_X;
        // Selected, the lane's own tint rather than the 0.18 a selected
        // track's header takes: the lit chips are the accent too, and on the
        // stronger wash they read as a brighter patch of it, not as switches.
        let gutter_fill = if armed {
            accent.gamma_multiply(SELECTED_LANE_TINT)
        } else {
            theme::bg_panel().gamma_multiply(0.16)
        };
        painter.rect_filled(
            Rect::from_min_size(
                pos2(rect.min.x, lane_top),
                vec2(column_right - rect.min.x, lane_h),
            ),
            CornerRadius::ZERO,
            gutter_fill,
        );
        if armed {
            painter.rect_filled(
                Rect::from_min_size(pos2(rect.min.x, lane_top), vec2(4.0, lane_h)),
                CornerRadius::ZERO,
                accent,
            );
        }
        self.draw_gutter_controls(painter);

        let content = Rect::from_x_y_ranges(
            self.content_origin_x()..=self.content_right_x(),
            lane_top..=lane_bottom,
        );
        let p = painter.with_clip_rect(content);
        p.rect_filled(content, CornerRadius::ZERO, lane_grid_fill(armed, accent));

        // The strip sits on the bottom seam's top edge, not under it.
        let bottom_seam_y = seam_y(
            lane_bottom,
            ARRANGER_LANE_SEAM_W,
            painter.pixels_per_point(),
        );
        let strip_bottom = bottom_seam_y - ARRANGER_LANE_SEAM_W / 2.0;
        let strip_top = strip_bottom - KEY_STRIP_H;

        let meter = self.meter();
        let length = self.performance_lane_key_length();
        let ppt = self.pixels_per_tick();
        let key_ticks = key_tick(meter, length, 1);
        let keys = visible_keys(self.render_scroll_x(), self.content_w(), ppt, key_ticks);
        // Opaque, so a black key drawn over the white strip shows its own
        // tone rather than a blend of the two.
        let lane_fill = lane_grid_fill(armed, accent);
        let (white, black) = if armed {
            (theme::piano_key_white(), theme::piano_key_black())
        } else {
            (
                lane_fill.lerp_to_gamma(theme::piano_key_white(), UNARMED_KEY_STRENGTH),
                lane_fill.lerp_to_gamma(theme::piano_key_black(), UNARMED_KEY_STRENGTH),
            )
        };
        let hand = self.performance_lane_hand();

        for key_index in keys {
            let left = self.tick_to_screen_x(key_tick(meter, length, key_index));
            let right = self.tick_to_screen_x(key_tick(meter, length, key_index + 1));
            let above = Rect::from_x_y_ranges(left..=right, lane_top..=strip_top);
            let key = Rect::from_x_y_ranges(left..=right, strip_top..=strip_bottom);
            // The note of the hand whose press lands on this key, while
            // armed: lit held, washed otherwise.
            let note_here = hand.note_on(key_index).filter(|_| armed);
            let lit = note_here.is_some_and(|n| self.live_notes.is_held(n));
            let wash = if lit {
                Some(HELD_KEY_WASH)
            } else if note_here.is_some() {
                Some(KEYBED_WINDOW_WASH)
            } else {
                None
            };
            if let Some(strength) = wash {
                p.rect_filled(above, CornerRadius::ZERO, accent.gamma_multiply(strength));
            }
            if is_black_key(key_pitch_class(key_index)) {
                // White beneath, the black key hanging from the top, and the
                // seam where the two white keys either side meet under it.
                let (hanging, under) = black_key_parts(key);
                p.rect_filled(key, CornerRadius::ZERO, white);
                p.rect_filled(
                    hanging,
                    CornerRadius::ZERO,
                    if lit { accent } else { black },
                );
                p.vline(
                    under.min.x,
                    under.y_range(),
                    Stroke::new(1.0_f32, grid_seam_color()),
                );
            } else {
                p.rect_filled(key, CornerRadius::ZERO, if lit { accent } else { white });
            }

            if let Some(seam_w) = key_seam_w(key_index) {
                p.vline(
                    left,
                    strip_top..=strip_bottom,
                    Stroke::new(seam_w, grid_seam_color()),
                );
            }
        }

        // Seam below the row, matching the track-lane separators.
        painter.hline(
            rect.x_range(),
            bottom_seam_y,
            Stroke::new(ARRANGER_LANE_SEAM_W, grid_seam_color()),
        );
    }

    /// The gutter's controls this frame, each with the cell a click on it
    /// takes: shared by the drawing, the hover and the click, as
    /// `arranger_layout` is for the row.
    fn gutter_controls(&self) -> Vec<(GutterControl, Rect)> {
        let layout = self.arranger_layout();
        let (left, right) = self.track_header_x_span();
        let row = Rect::from_x_y_ranges(
            left..=right,
            layout.performance_lane_top..=layout.performance_lane_top + layout.performance_lane_h,
        );
        gutter_controls(self.meter(), row)
    }

    /// The gutter control holding `(x, y)`, if any. Arranger only.
    pub(in crate::view::display) fn gutter_control_at(
        &self,
        x: f32,
        y: f32,
    ) -> Option<GutterControl> {
        gutter_control_in(&self.gutter_controls(), pos2(x, y))
    }

    /// Whether `control` is lit: the key length that plays in the meter (in
    /// an odd meter `Beat` when `½` is the stored choice), or the `Q` while
    /// launch quantize is on.
    fn is_lit(&self, control: GutterControl) -> bool {
        match control {
            GutterControl::KeyLength(length) => {
                length == self.performance_lane_key_length().in_meter(self.meter())
            }
            GutterControl::LaunchQuantize => self.performance_lane_launch_quantize(),
        }
    }

    /// The gutter control under the pointer that a click would change: a
    /// key length that isn't the one playing, or the `Q`. Its pointing hand
    /// and, for the `Q`, its footer hint.
    pub(in crate::view::display) fn gutter_switch_under_pointer(
        &mut self,
    ) -> Option<GutterControl> {
        self.in_pane(Pane::Arranger, |display| {
            display
                .hover_pointer()
                .and_then(|p| display.gutter_control_at(p.x, p.y))
        })
        .filter(|&control| control == GutterControl::LaunchQuantize || !self.is_lit(control))
    }

    /// Draws the gutter's controls as the track header's chips
    /// (`draw_toggle_chip`), `TRACK_BTN_H` tall and centred in the row: the
    /// key lengths one trough edged by a groove, a groove seam between its
    /// segments, the `Q` a chip of its own. A lit control (`is_lit`) is
    /// filled `accent` with its label knocked out to `bg`, as a lit S or M
    /// is; an unlit one's label is `fg` under the pointer, `fg_dim`
    /// otherwise (`toggle_icon_color`).
    fn draw_gutter_controls(&self, painter: &Painter) {
        let controls = self.gutter_controls();
        let hovered = self
            .hover_pointer()
            .and_then(|p| gutter_control_in(&controls, p));
        let chip =
            |cell: Rect| Rect::from_center_size(cell.center(), vec2(cell.width(), TRACK_BTN_H));
        let draw = |control: GutterControl, rect: Rect| {
            draw_toggle_chip(
                painter,
                rect,
                control.label(),
                self.is_lit(control).then(theme::accent),
                toggle_icon_color(false, hovered == Some(control)),
            );
        };
        // `gutter_controls` puts the `Q` last.
        let Some((&(q, q_cell), lengths)) = controls.split_last() else {
            return;
        };

        if let (Some(&(_, first)), Some(&(_, last))) = (lengths.first(), lengths.last()) {
            let whole = chip(first.union(last));
            painter.rect_filled(whole, CornerRadius::ZERO, chip_fill());
            draw_chip_groove(painter, whole);
            for &(control, cell) in lengths {
                let rect = chip(cell);
                if cell.left() > first.left() {
                    painter.vline(
                        rect.left() + 0.5,
                        rect.y_range(),
                        Stroke::new(1.0_f32, grid_seam_color()),
                    );
                }
                // An unlit segment is its label on the shared trough.
                if self.is_lit(control) {
                    draw(control, rect);
                } else {
                    painter.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        control.label(),
                        FontId::proportional(CHIP_FONT_SIZE),
                        toggle_icon_color(false, hovered == Some(control)),
                    );
                }
            }
        }
        draw(q, chip(q_cell));
    }
}

/// The gutter's controls laid out across `row`, the track header controls'
/// span (`track_header_band`), each cell `row`'s height (a click anywhere in
/// it counts; the chip drawn in it is shorter, `draw_gutter_controls`): the
/// `Q` an S/M button wide at the right edge, under the output chip's end, so
/// it never moves; left of it, past an S/M gap, the key-length chip from the
/// left edge, its segments `Bar`, `½` where `meter` offers half a bar
/// (`KeyLength::is_offered`) and `Beat` sharing its width equally, on whole
/// pixels.
fn gutter_controls(meter: Meter, row: Rect) -> Vec<(GutterControl, Rect)> {
    let q_right = row.right().round();
    let q_left = q_right - TRACK_BTN_W;
    let chip_left = row.left().round();
    let chip_w = q_left - TRACK_BTN_GAP - chip_left;
    let offered = || {
        KeyLength::ALL
            .into_iter()
            .filter(|length| length.is_offered(meter))
    };
    let count = offered().count() as f32;
    let edge = |i: usize| chip_left + (chip_w * i as f32 / count).round();
    let mut controls: Vec<(GutterControl, Rect)> = Vec::with_capacity(KeyLength::ALL.len() + 1);
    controls.extend(offered().enumerate().map(|(i, length)| {
        (
            GutterControl::KeyLength(length),
            Rect::from_x_y_ranges(edge(i)..=edge(i + 1), row.y_range()),
        )
    }));
    controls.push((
        GutterControl::LaunchQuantize,
        Rect::from_x_y_ranges(q_left..=q_right, row.y_range()),
    ));
    controls
}

/// The control whose cell of `controls` holds `pos`. A cell's right edge
/// belongs to the next one.
fn gutter_control_in(controls: &[(GutterControl, Rect)], pos: Pos2) -> Option<GutterControl> {
    controls
        .iter()
        .find(|&&(_, cell)| cell_holds(cell, pos))
        .map(|&(control, _)| control)
}

/// Whether `cell` holds `pos`, its right and bottom edges left out, so
/// cells side by side never both hold a point.
fn cell_holds(cell: Rect, pos: Pos2) -> bool {
    (cell.left()..cell.right()).contains(&pos.x) && (cell.top()..cell.bottom()).contains(&pos.y)
}

/// The keys (0-based, end exclusive) at least partly inside a content area
/// `content_w` wide scrolled `scroll_x` at `pixels_per_tick`, `key_ticks` to
/// a key: from the key at the left edge to the one at the right, none
/// before bar 1. The keys repeat for as long as the timeline runs
/// (`archive/560-performance-lane-reach.md`).
fn visible_keys(scroll_x: f32, content_w: f32, pixels_per_tick: f32, key_ticks: i32) -> Range<i32> {
    let key_w = pixels_per_tick * key_ticks as f32;
    // A degenerate zoom (zero or not finite) shows no keys, rather than a
    // range from a NaN or infinite division.
    if !key_w.is_finite() || key_w <= 0.0 {
        return 0..0;
    }
    let first = (scroll_x / key_w).floor() as i32;
    let end = ((scroll_x + content_w) / key_w).ceil() as i32;
    first.max(0)..end.max(0)
}

/// The seam at the left edge of key `key_index`, as the piano roll draws it
/// between the same two keys (`row_seam_w`): 2px where B meets C, 1px where
/// E meets F, the only neighbours with no black key between them; `None` at
/// every other boundary, which the colour change already shows, and at the
/// first key, with none before it. Across a cycle's wrap, B7 meets C-2.
fn key_seam_w(key_index: i32) -> Option<f32> {
    if key_index <= 0 {
        return None;
    }
    row_seam_w(key_pitch_class(key_index - 1))
}

/// A black key's two parts in its slice `key` of the strip: the block hanging
/// `BLACK_KEY_DEPTH` of the way down from its top, and the zero-width span
/// below it, at the slice's middle, where the white keys either side meet.
fn black_key_parts(key: Rect) -> (Rect, Rect) {
    let hang_bottom = key.top() + key.height() * BLACK_KEY_DEPTH;
    let hanging = Rect::from_x_y_ranges(key.x_range(), key.top()..=hang_bottom);
    let mid_x = key.center().x.round();
    let under = Rect::from_x_y_ranges(mid_x..=mid_x, hang_bottom..=key.bottom());
    (hanging, under)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_keys_follow_scroll_and_zoom() {
        let key_ticks = key_tick(Meter::FOUR_FOUR, KeyLength::Beat, 1);
        // 100 px to a key, a beat: 400 to a bar.
        let ppt = 100.0 / key_ticks as f32;
        assert_eq!(visible_keys(0.0, 400.0, ppt, key_ticks), 0..4);
        // Half a key in: key 0 is half on screen, key 4 half in at the right.
        assert_eq!(visible_keys(50.0, 400.0, ppt, key_ticks), 0..5);
        assert_eq!(visible_keys(1000.0, 250.0, ppt, key_ticks), 10..13);
    }

    #[test]
    fn visible_keys_run_on_past_the_first_cycle() {
        let key_ticks = key_tick(Meter::FOUR_FOUR, KeyLength::Beat, 1);
        // Zoomed far out: a pixel a key, 1000 keys' room on screen.
        let ppt = 1.0 / key_ticks as f32;
        assert_eq!(visible_keys(0.0, 1000.0, ppt, key_ticks), 0..1000);
        // Scrolled far along: the keys there.
        let ppt = 100.0 / key_ticks as f32;
        assert_eq!(visible_keys(30_000.0, 400.0, ppt, key_ticks), 300..304);
        // Scrolled before bar 1: none there.
        assert_eq!(visible_keys(-400.0, 300.0, ppt, key_ticks), 0..0);
    }

    #[test]
    fn a_degenerate_zoom_shows_no_keys() {
        let key_ticks = key_tick(Meter::FOUR_FOUR, KeyLength::Beat, 1);
        assert!(visible_keys(0.0, 400.0, 0.0, key_ticks).is_empty());
        assert!(visible_keys(0.0, 400.0, f32::NAN, key_ticks).is_empty());
        assert!(visible_keys(0.0, 400.0, f32::INFINITY, key_ticks).is_empty());
    }

    #[test]
    fn a_key_is_one_beat_of_the_project_meter() {
        let waltz = Meter::new(3, 4).expect("3/4 is a valid meter");
        let seven_eight = Meter::new(7, 8).expect("7/8 is a valid meter");
        for meter in [waltz, seven_eight] {
            let key_ticks = key_tick(meter, KeyLength::Beat, 1);
            assert_eq!(key_ticks, meter.beat_ticks());
            // 100 px to a beat of this meter: four keys in 400 px.
            let ppt = 100.0 / meter.beat_ticks() as f32;
            assert_eq!(visible_keys(0.0, 400.0, ppt, key_ticks), 0..4);
        }
    }

    #[test]
    fn a_key_is_one_bar_or_half_a_bar_when_chosen() {
        let meter = Meter::FOUR_FOUR;
        let bar = key_tick(meter, KeyLength::Bar, 1);
        assert_eq!(bar, meter.bar_ticks());
        // 100 px to a bar: four bar keys in 400 px, from bar 3 scrolled 200.
        let ppt = 100.0 / bar as f32;
        assert_eq!(visible_keys(200.0, 400.0, ppt, bar), 2..6);
        let half = key_tick(meter, KeyLength::HalfBar, 1);
        assert_eq!(visible_keys(0.0, 400.0, ppt, half), 0..8);
        // Zoomed far out, a bar a key runs on as far as the screen does.
        let ppt = 1.0 / bar as f32;
        assert_eq!(visible_keys(0.0, 1000.0, ppt, bar), 0..1000);
    }

    /// The gutter row the layout tests lay out in: from x 12 to 135, as
    /// the track header controls' span, 24 high.
    fn gutter_row() -> Rect {
        Rect::from_min_size(pos2(12.0, 100.0), vec2(123.0, 24.0))
    }

    /// The gutter's key-length cells in `meter`, the `Q` left out.
    fn key_length_cells(meter: Meter) -> Vec<(KeyLength, Rect)> {
        gutter_controls(meter, gutter_row())
            .into_iter()
            .filter_map(|(control, cell)| match control {
                GutterControl::KeyLength(length) => Some((length, cell)),
                GutterControl::LaunchQuantize => None,
            })
            .collect()
    }

    /// The `Q`'s cell in `meter`.
    fn q_cell(meter: Meter) -> Rect {
        let controls = gutter_controls(meter, gutter_row());
        let (control, cell) = *controls.last().unwrap();
        assert_eq!(control, GutterControl::LaunchQuantize, "the Q comes last");
        cell
    }

    #[test]
    fn the_gutter_shows_bar_half_and_beat_in_an_even_meter() {
        for meter in [Meter::FOUR_FOUR, Meter::new(6, 8).unwrap()] {
            let cells = key_length_cells(meter);
            let lengths: Vec<KeyLength> = cells.iter().map(|&(length, _)| length).collect();
            assert_eq!(lengths, KeyLength::ALL);
            // Side by side from the row's left edge, each the row's height.
            assert_eq!(cells[0].1.left(), 12.0);
            for pair in cells.windows(2) {
                assert_eq!(pair[0].1.right(), pair[1].1.left());
            }
            assert!(
                cells
                    .iter()
                    .all(|(_, cell)| cell.y_range() == gutter_row().y_range())
            );
        }
    }

    #[test]
    fn the_gutter_drops_the_half_bar_in_an_odd_meter() {
        for meter in [Meter::new(3, 4).unwrap(), Meter::new(7, 8).unwrap()] {
            let cells = key_length_cells(meter);
            let lengths: Vec<KeyLength> = cells.iter().map(|&(length, _)| length).collect();
            assert_eq!(lengths, [KeyLength::Bar, KeyLength::Beat]);
            assert_eq!(cells[0].1.right(), cells[1].1.left(), "no gap where ½ was");
        }
    }

    #[test]
    fn a_click_on_a_chip_finds_its_control() {
        let controls = gutter_controls(Meter::FOUR_FOUR, gutter_row());
        let at = |x, y| gutter_control_in(&controls, pos2(x, y));
        let (bar, half, beat, q) = (controls[0].1, controls[1].1, controls[2].1, controls[3].1);
        let length = |length| Some(GutterControl::KeyLength(length));
        assert_eq!(at(bar.left(), 112.0), length(KeyLength::Bar));
        assert_eq!(at(half.center().x, 101.0), length(KeyLength::HalfBar));
        assert_eq!(
            at(bar.right(), 112.0),
            length(KeyLength::HalfBar),
            "an edge is the next cell's"
        );
        assert_eq!(at(beat.right() - 0.5, 123.5), length(KeyLength::Beat));
        assert_eq!(at(beat.right(), 112.0), None, "the gap before the Q");
        assert_eq!(at(q.left(), 112.0), Some(GutterControl::LaunchQuantize));
        assert_eq!(at(q.right(), 112.0), None, "past the Q: arms the lane");
        assert_eq!(at(11.0, 112.0), None, "left of the chips, over the marker");
        assert_eq!(at(half.center().x, 99.0), None, "above the row");
        assert_eq!(at(half.center().x, 124.0), None, "below the row");
    }

    #[test]
    fn the_chips_span_the_track_header_controls() {
        // In both meters, so the `Q` stays put when `½` goes.
        for meter in [Meter::FOUR_FOUR, Meter::new(7, 8).unwrap()] {
            let cells = key_length_cells(meter);
            let q = q_cell(meter);
            // The Q a button wide at the right edge, the key lengths from
            // the left edge to an S/M gap before it, in equal whole-pixel
            // segments.
            assert_eq!(q.right(), 135.0);
            assert_eq!(q.width(), TRACK_BTN_W);
            assert_eq!(cells.last().unwrap().1.right(), q.left() - TRACK_BTN_GAP);
            for (_, cell) in &cells {
                assert_eq!(cell.right().fract(), 0.0);
                assert!((cell.width() - cells[0].1.width()).abs() <= 1.0);
            }
        }
    }

    #[test]
    fn seams_sit_only_where_two_white_keys_meet() {
        // From C-2: key 4 is E, key 5 F, key 11 B, key 12 C-1.
        assert_eq!(key_seam_w(5), Some(1.0), "E/F");
        assert_eq!(key_seam_w(12), Some(2.0), "B/C");
        assert_eq!(key_seam_w(0), None, "no key before the first");
        for key_index in [1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 13] {
            assert_eq!(key_seam_w(key_index), None, "key index {key_index}");
        }
        assert_eq!(key_seam_w(120), Some(2.0), "B/C far along");
        assert_eq!(key_seam_w(125), Some(1.0), "E/F far along");
    }

    #[test]
    fn a_black_key_hangs_from_the_top_over_an_unbroken_white_strip() {
        let key = Rect::from_x_y_ranges(100.0..=120.0, 10.0..=20.0);
        let (hanging, under) = black_key_parts(key);
        assert_eq!(hanging.x_range(), key.x_range(), "the slice's full width");
        assert_eq!(hanging.top(), key.top());
        assert_eq!(hanging.bottom(), 10.0 + 10.0 * BLACK_KEY_DEPTH);
        assert!(hanging.bottom() < key.bottom(), "white shows below it");
        assert_eq!(under.top(), hanging.bottom());
        assert_eq!(under.bottom(), key.bottom());
        assert_eq!(under.min.x, 110.0, "the white keys meet at its middle");
        assert_eq!(under.width(), 0.0);
    }
}
