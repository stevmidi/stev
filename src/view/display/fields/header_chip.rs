//! What the header's control cells — BPM (`tempo_field.rs`) and meter
//! (`meter_field.rs`) — share: where a cell was painted, and the inline text
//! field a double-click opens over its value (a [`TextField`]). Each cell
//! keeps its own parse and commit. See `030-ui-design.md` § Header & Footer.

use egui::{FontId, Id, Rect, Ui, pos2};

use super::{CHIP_MARGIN, FieldStyle, TextField, field_rect};

/// The longest text a header field takes — `300.0` or `16 / 8`, and a spare.
const FIELD_MAX_CHARS: usize = 6;

/// Room kept between a cell's caption and the top of the field opened over
/// its value.
const FIELD_CAPTION_GAP: f32 = 1.0;

/// Where a header control cell was painted this frame, for the pointer and
/// its field.
#[derive(Clone, Copy)]
pub(in crate::view::display) struct HeaderChipRects {
    /// The whole cell, caption and value — what a press or a double-click
    /// hits.
    pub(in crate::view::display) chip: Rect,
    /// Where the field goes: over the painted value, the caption above it
    /// left showing, out to the cell's right edge, grown to fit the caret
    /// ([`field_rect`]). What the field is drawn in and what a press is
    /// tested against.
    pub(in crate::view::display) value: Rect,
}

impl HeaderChipRects {
    /// The rects for a cell painted at `chip` with its value's text at
    /// `value`, in `font_size`, under a caption whose letters end at
    /// `caption_baseline`. The field starts [`CHIP_MARGIN`] left of the
    /// value, since its text sits that far in, so the text doesn't move
    /// sideways as the field opens; it is grown to fit the caret
    /// ([`field_rect`]), but its top is held [`FIELD_CAPTION_GAP`] under the
    /// caption, which the field's opaque fill would otherwise cover. Held,
    /// it is shorter than `field_rect` would make it, and the text, centred
    /// in it, sits a little lower than the painted value.
    pub(in crate::view::display) fn new(
        chip: Rect,
        value: Rect,
        caption_baseline: f32,
        font_size: f32,
    ) -> Self {
        let field = Rect::from_min_max(
            pos2(value.min.x - CHIP_MARGIN.leftf(), value.min.y),
            pos2(chip.max.x, value.max.y),
        );
        let mut field = field_rect(field, font_size);
        field.min.y = field.min.y.max(caption_baseline + FIELD_CAPTION_GAP);
        Self { chip, value: field }
    }

    /// Whether `(x, y)` is on the chip.
    pub(in crate::view::display) fn contains(&self, x: f32, y: f32) -> bool {
        self.chip.contains(pos2(x, y))
    }
}

/// Shows `field` over `rects`' value, in the canvas `ui`, in the header's
/// value `font`. Nothing when the chip hasn't been painted yet.
pub(in crate::view::display) fn show_header_field(
    ui: &mut Ui,
    font: FontId,
    rects: Option<HeaderChipRects>,
    field: &mut TextField,
    id: &str,
) {
    let Some(rects) = rects else {
        return;
    };
    let style = FieldStyle::new(font, CHIP_MARGIN).max_chars(FIELD_MAX_CHARS);
    field.show(ui, Id::new(id), rects.value, style, true);
}

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2};

    use super::{FIELD_CAPTION_GAP, HeaderChipRects};

    /// A 34pt cell with a 9pt caption whose letters end at y = 19 and a
    /// 16pt value under it.
    fn rects() -> HeaderChipRects {
        let chip = Rect::from_min_max(pos2(100.0, 7.0), pos2(180.0, 41.0));
        let value = Rect::from_min_max(pos2(114.0, 18.0), pos2(164.0, 39.0));
        HeaderChipRects::new(chip, value, 19.0, 16.0)
    }

    #[test]
    fn the_field_keeps_clear_of_the_caption() {
        assert_eq!(rects().value.min.y, 19.0 + FIELD_CAPTION_GAP);
    }

    #[test]
    fn the_field_runs_from_the_value_to_the_cells_right_edge() {
        let rects = rects();
        assert!(rects.value.min.x < 114.0);
        assert_eq!(rects.value.max.x, 180.0);
        // Its bottom is still past the value's, for the caret.
        assert!(rects.value.max.y > 39.0);
    }
}
