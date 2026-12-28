//! Painting the arranger's marker strip (`archive/600-markers.md` decision 2): a
//! band of its own right under the timeline strip, in the ruler's
//! `bg_timeline` with no seam between them, closed off underneath by the
//! lanes' groove seam, with a quiet `Marker` label in the track column
//! beside it. Each marker is a small flag at its tick, its left edge on the
//! tick as the cursor triangle's is, showing its number and its name if it
//! has one (`2 Chorus`), standing on the strip's floor beside the cursor
//! triangle (`marker_strip_floor`); the marker selected while the strip has the
//! keyboard is drawn in `accent`, and one held in a drag where it would
//! land. A tempo section marker (`archive/740-tempo-sections.md` decision 3) is a pole
//! on its bar line and its tempo beside it (`93.00`), unfilled and under the
//! numbered flags, so it reads apart from them and covers none; selected, it
//! is filled and on top as they are. The lanes' grid lines run through the strip under the flags;
//! nothing of the strip is drawn down through the lanes. The flag hit test
//! the strip's presses go through is here too, beside the geometry it
//! shares with the drawing.

use egui::{CornerRadius, FontId, Galley, Painter, Rect, Stroke, pos2};

use crate::core::time::format_bpm;
use crate::models::markers::{MAX_MARKER, Markers};

use super::*;

/// The narrowest a flag gets: one showing a single digit.
const FLAG_W: f32 = 14.0;
/// Room either side of a flag's label, between the pole and the flag's
/// right edge.
const LABEL_PAD_X: f32 = 3.0;
/// Room above and below a flag's label: between the ink of its number and
/// the flag's top and bottom edges (`flag_span`).
const LABEL_PAD_Y: f32 = 2.0;
/// Width of the flag's pole: the line on the marker's tick.
const POLE_W: f32 = 1.0;
/// How far a flag's fill goes from the strip's `bg_timeline` toward
/// `fg_dim`, so the flags read without outshouting the ruler. Opaque, so a
/// flag on top hides the label under it. Tune by eye in every palette.
const FLAG_FILL_STRENGTH: f32 = 0.3;
/// How far the selected flag's fill goes toward `accent`.
const SELECTED_FILL_STRENGTH: f32 = 0.45;

/// One flag as drawn and hit-tested: what it marks, its left edge on screen
/// (the marker's tick) and its width.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Flag {
    /// What it marks.
    id: StripFlag,
    /// Left edge, on the marker's tick.
    left: f32,
    /// Width: [`flag_w`] or [`section_flag_w`] of its label.
    width: f32,
}

/// What a marker's flag shows: its number, and its name after it.
fn flag_label(number: u8, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{number} {name}"),
        None => number.to_string(),
    }
}

/// A flag's width for a label `label_w` wide: the pole and the label with
/// its room, never narrower than [`FLAG_W`].
fn flag_w(label_w: f32) -> f32 {
    section_flag_w(label_w).max(FLAG_W)
}

/// A section flag's width for a tempo `label_w` wide: the pole and the label
/// with its room.
fn section_flag_w(label_w: f32) -> f32 {
    POLE_W + label_w + 2.0 * LABEL_PAD_X
}

impl Display {
    /// Measures each marker's label (`flag_label`) and each section's tempo
    /// in the strip's font for the hit test, which has no fonts at hand
    /// (`marker_label_w`, `section_label_w`). Once a
    /// frame, before the strip is drawn; egui caches the layouts.
    pub(in crate::view::display) fn measure_strip_flags(&mut self, painter: &Painter) {
        let font = FontId::proportional(theme::FONT_SIZE_TL);
        let mut widths = [0.0; MAX_MARKER as usize];
        for marker in self.markers.as_slice() {
            let label = flag_label(marker.number, marker.name.as_deref());
            let galley = painter.layout_no_wrap(label, font.clone(), theme::fg());
            widths[usize::from(marker.number - 1)] = galley.size().x;
        }
        self.marker_label_w = widths;
        self.section_label_w = self
            .tempo_map
            .changes()
            .iter()
            .map(|change| {
                painter
                    .layout_no_wrap(format_bpm(change.tempo_us), font.clone(), theme::fg())
                    .size()
                    .x
            })
            .collect();
    }

    /// Draws the marker strip's background, from `draw_arranger_backgrounds`
    /// (the strip's slot in `arranger_layout`):
    /// the strip's fill over the content area, and the groove
    /// seam closing it off from the performance lane. No seam above it: it
    /// runs on from the timeline strip in the same `bg_timeline`, and
    /// `draw_timeline` draws the lanes' grid lines through it. The flags go
    /// over those lines (`draw_strip_flags`).
    pub(super) fn draw_marker_strip(&self, painter: &Painter, rect: Rect) {
        let (top, bottom) = self.marker_strip_span(rect);
        let strip = Rect::from_x_y_ranges(self.content_origin_x()..=rect.max.x, top..=bottom);

        painter.rect_filled(strip, CornerRadius::ZERO, theme::bg_timeline());

        painter.hline(
            rect.min.x..=rect.max.x,
            seam_y(bottom, ARRANGER_LANE_SEAM_W, painter.pixels_per_point()),
            Stroke::new(ARRANGER_LANE_SEAM_W, grid_seam_color()),
        );
    }

    /// The marker strip's top and bottom on screen.
    pub(super) fn marker_strip_span(&self, rect: Rect) -> (f32, f32) {
        let layout = self.arranger_layout();
        let top = rect.min.y + layout.markers_top;
        (top, top + layout.markers_h)
    }

    /// The marker strip's floor on screen: its seam's top edge, in whole
    /// pixels. The flags stand on it, and so do the arranger's cursor
    /// triangle and range arrows (`draw_time_selection`), so the header's
    /// markers all share one baseline at the bottom of the ruler.
    pub(super) fn marker_strip_floor(&self, rect: Rect, ppp: f32) -> f32 {
        let (top, bottom) = self.marker_strip_span(rect);
        seam_inset_band(top, bottom, ARRANGER_LANE_SEAM_W / 2.0, ppp).1
    }

    /// Draws the marker strip's flags, from `draw_pane` after `draw_timeline`
    /// so they sit over the grid lines it draws through the strip.
    pub(super) fn draw_strip_flags(&self, painter: &Painter, rect: Rect) {
        let (top, bottom) = self.marker_strip_span(rect);
        let font = FontId::proportional(theme::FONT_SIZE_TL);
        let ppp = painter.pixels_per_point();
        // Every label starts with a digit, so one digit's ink sets every
        // flag's height: the ink and `LABEL_PAD_Y` above and below it, in
        // whole pixels, standing on its own seam's top edge.
        let ink = ink_span(&painter.layout_no_wrap("1".to_owned(), font.clone(), theme::fg()));
        let (flag_top, flag_bottom) =
            flag_span(self.marker_strip_floor(rect, ppp), ink.1 - ink.0, ppp);
        let label_y = flag_top + (LABEL_PAD_Y * ppp).round() / ppp - ink.0;
        let content = Rect::from_x_y_ranges(
            self.content_origin_x()..=self.content_right_x(),
            top..=bottom,
        );
        let flags = painter.with_clip_rect(content.intersect(painter.clip_rect()));
        let markers = self.shown_markers();
        let selected = self.selected_flag();
        for flag in self.strip_flags(&markers) {
            let accented = selected == Some(flag.id);
            let (label, from_pole) = match flag.id {
                StripFlag::Marker(number) => {
                    let name = markers
                        .get(number)
                        .and_then(|marker| marker.name.as_deref());
                    (flag_label(number, name), name.is_some())
                }
                StripFlag::Section(tick) => (format_bpm(self.tempo_map.tempo_at(tick)), true),
            };
            let (fill, pole, text) = if accented {
                (
                    Some(
                        theme::bg_timeline().lerp_to_gamma(theme::accent(), SELECTED_FILL_STRENGTH),
                    ),
                    theme::accent(),
                    theme::fg(),
                )
            } else if matches!(flag.id, StripFlag::Section(_)) {
                (None, theme::fg_dim(), theme::fg_dim())
            } else {
                (
                    Some(theme::bg_timeline().lerp_to_gamma(theme::fg_dim(), FLAG_FILL_STRENGTH)),
                    theme::fg_dim(),
                    theme::fg(),
                )
            };
            let shape = Rect::from_min_max(
                pos2(flag.left, flag_top),
                pos2(flag.left + flag.width, flag_bottom),
            );
            if let Some(fill) = fill {
                flags.rect_filled(shape, CornerRadius::ZERO, fill);
            }
            flags.vline(
                flag.left + POLE_W * 0.5,
                flag_top..=flag_bottom,
                Stroke::new(POLE_W, pole),
            );
            // One digit centres in the narrowest flag; a name or a
            // tempo reads from the pole. Placed by the ink of its number, not the line box,
            // which puts the digits half a point low at 1x.
            let label = flags.layout_no_wrap(label, font.clone(), text);
            let x = if from_pole {
                flag.left + POLE_W + LABEL_PAD_X
            } else {
                flag.left + POLE_W + (flag.width - POLE_W - label.size().x) * 0.5
            };
            flags.galley(pos2(x, label_y), label, text);
        }
    }

    /// The strip's flags on screen, in drawing order: the section markers'
    /// (one held in a drag where it would land), then `markers`' by tick, so a
    /// later flag covers an earlier one it overlaps, then those raised by a
    /// selection over them in the order they were (`stack`, from
    /// `marker_stack`), then the selected one (the one dragged too) over
    /// them all (`raise`, so a press is on top before the next frame stacks
    /// it). Those scrolled wholly out of the content area are left out.
    fn strip_flags(&self, markers: &Markers) -> Vec<Flag> {
        let (left, right) = (self.content_origin_x(), self.content_right_x());
        let dragged = self.gesture.marker_drag;
        let sections = self
            .tempo_map
            .changes()
            .iter()
            .enumerate()
            .map(|(index, change)| {
                let id = StripFlag::Section(change.tick);
                let tick = dragged
                    .filter(|drag| drag.flag == id)
                    .map_or(change.tick, |drag| drag.target);
                // A map newer than the last measuring has no width yet for a
                // frame.
                let label_w = self.section_label_w.get(index).copied().unwrap_or(0.0);
                Flag {
                    id,
                    left: self.tick_to_screen_x(tick),
                    width: section_flag_w(label_w),
                }
            });
        let numbered = markers.as_slice().iter().map(|marker| Flag {
            id: StripFlag::Marker(marker.number),
            left: self.tick_to_screen_x(marker.tick),
            width: flag_w(self.marker_label_w[usize::from(marker.number - 1)]),
        });
        let flags = sections
            .chain(numbered)
            .filter(|flag| flag.left + flag.width > left && flag.left < right)
            .collect();
        raise(stack(flags, &self.marker_stack), self.selected_flag())
    }

    /// Once a frame, before the strip is drawn: puts the selected marker on
    /// top of `marker_stack`, however it was selected (a press, a drag,
    /// `←`/`→`, an undo), and drops the markers gone. So a flag raised by a
    /// selection stays on top of the ones it overlaps after the strip gives
    /// the keyboard back, rather than falling back under a later one. A
    /// section marker is on top only while selected: it goes back under the
    /// numbered flags.
    /// The strip's deleted flags (`flags_deleted`) are dropped here too once no flag is selected: the strip has given the
    /// keyboard back.
    pub(in crate::view::display) fn sync_marker_stack(&mut self) {
        match self.selected_flag() {
            Some(StripFlag::Marker(number)) => put_on_top(&mut self.marker_stack, number),
            Some(StripFlag::Section(_)) => {}
            None => self.flags_deleted.clear(),
        }
        let markers = &self.markers;
        self.marker_stack
            .retain(|&number| markers.get(number).is_some());
    }

    /// The flag that holds `(x, y)`, if any: the one drawn on top where two
    /// overlap (`flag_at`). Arranger only.
    pub(in crate::view::display) fn strip_flag_at(&self, x: f32, y: f32) -> Option<StripFlag> {
        if !self.is_mouse_on_marker_strip(x, y) || !self.content_x_on_screen(x) {
            return None;
        }
        flag_at(&self.strip_flags(&self.shown_markers()), x)
    }

    /// Marker `number`'s flag on screen, the strip's full height: where its
    /// rename field goes. `None` when it isn't set or is scrolled away.
    pub(in crate::view::display) fn marker_flag_rect(&self, number: u8) -> Option<Rect> {
        let layout = self.arranger_layout();
        let flag = self
            .strip_flags(&self.markers)
            .into_iter()
            .find(|flag| flag.id == StripFlag::Marker(number))?;
        Some(Rect::from_min_max(
            pos2(flag.left, layout.markers_top),
            pos2(
                flag.left + flag.width,
                layout.markers_top + layout.markers_h,
            ),
        ))
    }
}

/// Where the ink of `galley`'s first glyph starts and ends, below the
/// galley's top: a marker label's number, and the ruler's bar number (whose
/// tick runs up to its top, `draw_timeline`). The whole galley when it has no
/// glyph.
pub(super) fn ink_span(galley: &Galley) -> (f32, f32) {
    galley
        .rows
        .first()
        .and_then(|row| {
            let glyph = row.glyphs.first()?;
            let top = row.pos.y + glyph.pos.y + glyph.uv_rect.offset.y;
            Some((top, top + glyph.uv_rect.size.y))
        })
        .unwrap_or((0.0, galley.size().y))
}

/// A flag's `(top, bottom)` around ink `ink_h` tall: `LABEL_PAD_Y` above and
/// below it, each in whole pixels, so the label has exactly as much room
/// above as below, standing on `bottom` (the top edge of the strip's seam,
/// snapped to a whole pixel), so the flag rests on the groove rather than
/// floating in the strip.
fn flag_span(bottom: f32, ink_h: f32, ppp: f32) -> (f32, f32) {
    let pad = (LABEL_PAD_Y * ppp).round();
    let height = (ink_h * ppp).round() + 2.0 * pad;
    let bottom = (bottom * ppp).round();
    ((bottom - height) / ppp, bottom / ppp)
}

/// `order` with `number` moved (or added) to its end: on top.
fn put_on_top(order: &mut Vec<u8>, number: u8) {
    if order.last() != Some(&number) {
        order.retain(|&raised| raised != number);
        order.push(number);
    }
}

/// `flags` (in tick order) with those in `order` moved to the end in that
/// order, the last in it drawn last and so on top; the rest keep their
/// order under them.
fn stack(mut flags: Vec<Flag>, order: &[u8]) -> Vec<Flag> {
    flags.sort_by_key(|flag| {
        order
            .iter()
            .position(|&number| flag.id == StripFlag::Marker(number))
    });
    flags
}

/// `flags` with `selected` moved to the end, drawn last and so on
/// top: the selected flag, the dragged one, wins where flags overlap, as
/// the eye and the hit test both read it. Otherwise unchanged.
fn raise(mut flags: Vec<Flag>, selected: Option<StripFlag>) -> Vec<Flag> {
    if let Some(at) = flags.iter().position(|flag| Some(flag.id) == selected) {
        let flag = flags.remove(at);
        flags.push(flag);
    }
    flags
}

/// The flag in `flags` (in drawing order) whose span holds
/// `x`, the last drawn winning where two overlap, as the eye sees it. A
/// flag's right edge is outside it.
fn flag_at(flags: &[Flag], x: f32) -> Option<StripFlag> {
    flags
        .iter()
        .rev()
        .find(|flag| (flag.left..flag.left + flag.width).contains(&x))
        .map(|flag| flag.id)
}

#[cfg(test)]
mod tests {
    use egui::Color32;
    use egui::epaint::{Fonts, TextOptions};

    use crate::view::theme::fonts::font_definitions;

    use super::StripFlag::{Marker, Section};
    use super::*;

    /// Flags `(number, left edge)`, each [`FLAG_W`] wide.
    fn flags(list: &[(u8, f32)]) -> Vec<Flag> {
        list.iter()
            .map(|&(number, left)| Flag {
                id: Marker(number),
                left,
                width: FLAG_W,
            })
            .collect()
    }

    #[test]
    fn a_press_on_a_flag_finds_its_number() {
        let flags = flags(&[(1, 100.0), (4, 300.0)]);
        assert_eq!(flag_at(&flags, 100.0), Some(Marker(1)));
        assert_eq!(flag_at(&flags, 100.0 + FLAG_W - 0.5), Some(Marker(1)));
        assert_eq!(flag_at(&flags, 305.0), Some(Marker(4)));
    }

    #[test]
    fn a_press_beside_every_flag_finds_none() {
        let flags = flags(&[(1, 100.0), (4, 300.0)]);
        assert_eq!(flag_at(&flags, 99.5), None);
        assert_eq!(flag_at(&flags, 100.0 + FLAG_W), None);
        assert_eq!(flag_at(&flags, 200.0), None);
        assert_eq!(flag_at(&[], 200.0), None);
    }

    /// Two flags close enough to overlap: the later one, drawn on top, takes
    /// the press where they overlap, and the earlier one keeps the part of
    /// it still showing.
    #[test]
    fn of_two_overlapping_flags_the_one_on_top_wins() {
        let flags = flags(&[(2, 100.0), (7, 106.0)]);
        assert_eq!(flag_at(&flags, 108.0), Some(Marker(7)));
        assert_eq!(flag_at(&flags, 103.0), Some(Marker(2)));
    }

    /// The selected flag goes on top of one it overlaps, wherever its tick
    /// is, and takes the press there.
    #[test]
    fn the_selected_flag_is_raised_over_the_others() {
        let flags = flags(&[(2, 100.0), (1, 106.0), (5, 300.0)]);
        let raised = raise(flags.clone(), Some(Marker(2)));
        let order: Vec<StripFlag> = raised.iter().map(|flag| flag.id).collect();
        assert_eq!(order, [1, 5, 2].map(Marker));
        assert_eq!(flag_at(&raised, 108.0), Some(Marker(2)));
        assert_eq!(raise(flags.clone(), None), flags);
        assert_eq!(raise(flags.clone(), Some(Marker(9))), flags);
    }

    /// A flag raised once stays over the flags it overlaps with nothing
    /// selected; the last raised is on top, the rest keep tick order.
    #[test]
    fn raised_flags_stay_on_top_in_the_order_raised() {
        let flags = flags(&[(2, 100.0), (5, 106.0), (7, 112.0), (9, 300.0)]);
        let mut order = Vec::new();
        put_on_top(&mut order, 7);
        put_on_top(&mut order, 2);
        put_on_top(&mut order, 7);
        assert_eq!(order, vec![2, 7]);
        let stacked = stack(flags, &order);
        let numbers: Vec<StripFlag> = stacked.iter().map(|flag| flag.id).collect();
        assert_eq!(numbers, [5, 9, 2, 7].map(Marker));
        assert_eq!(flag_at(&stacked, 108.0), Some(Marker(2)), "2 over 5");
        assert_eq!(flag_at(&stacked, 113.0), Some(Marker(7)));
    }

    /// A numbered marker on a section's bar covers the start of its flag and
    /// takes the press there, raised or not; the section selected is on top.
    #[test]
    fn a_section_flag_is_under_the_numbered_ones_until_selected() {
        let section = Flag {
            id: Section(3840),
            left: 100.0,
            width: section_flag_w(30.0),
        };
        let mut both = vec![section];
        both.extend(flags(&[(1, 100.0)]));
        for order in [&[][..], &[1]] {
            let stacked = stack(both.clone(), order);
            assert_eq!(flag_at(&stacked, 105.0), Some(Marker(1)));
            assert_eq!(flag_at(&stacked, 100.0 + FLAG_W), Some(Section(3840)));
        }
        let raised = raise(both, Some(Section(3840)));
        assert_eq!(flag_at(&raised, 105.0), Some(Section(3840)));
    }

    /// A named flag is as wide as its label, so its whole name takes the
    /// press; a bare number keeps the narrowest flag.
    #[test]
    fn a_named_flag_is_as_wide_as_its_label() {
        assert_eq!(flag_w(7.0), FLAG_W);
        let named = flag_w(60.0);
        assert_eq!(named, POLE_W + 60.0 + 2.0 * LABEL_PAD_X);
        let flags = [Flag {
            id: Marker(2),
            left: 100.0,
            width: named,
        }];
        assert_eq!(flag_at(&flags, 160.0), Some(Marker(2)));
    }

    /// The ink is where the number's quad is drawn, at 1x and at 2x.
    #[test]
    fn the_ink_is_the_numbers_quad() {
        for ppp in [1.0, 2.0] {
            let mut fonts = Fonts::new(TextOptions::default(), font_definitions());
            let mut fonts = fonts.with_pixels_per_point(ppp);
            let galley = fonts.layout_no_wrap(
                "2 Chorus".to_owned(),
                FontId::proportional(theme::FONT_SIZE_TL),
                Color32::WHITE,
            );
            let row = &galley.rows[0];
            let first = row.glyphs[0].first_vertex as usize;
            let quad = &row.visuals.mesh.vertices[first..first + 4];
            let top = quad.iter().map(|v| v.pos.y).fold(f32::MAX, f32::min);
            let bottom = quad.iter().map(|v| v.pos.y).fold(f32::MIN, f32::max);
            assert_eq!(ink_span(&galley), (top, bottom), "at {ppp}x");
        }
    }

    /// 9px of digits at 1x: the flag is the ink and 2px either side,
    /// standing on the seam's top edge.
    #[test]
    fn a_flag_stands_on_the_seam() {
        let (top, bottom) = flag_span(30.0, 9.0, 1.0);
        assert_eq!((top, bottom), (17.0, 30.0));
        assert_eq!(bottom - top - 9.0, 2.0 * LABEL_PAD_Y);
        // At 2x the seam's edge snaps to a whole pixel, and so does the top.
        let (top, bottom) = flag_span(30.3, 9.0, 2.0);
        assert_eq!(bottom, 30.5);
        assert_eq!((top * 2.0).fract(), 0.0);
        assert_eq!(bottom - top, 13.0);
    }

    #[test]
    fn a_label_is_the_number_then_the_name() {
        assert_eq!(flag_label(2, Some("Chorus")), "2 Chorus");
        assert_eq!(flag_label(9, None), "9");
    }
}
