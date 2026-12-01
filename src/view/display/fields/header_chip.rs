//! What the header's control cells — BPM (`tempo_field.rs`) and meter
//! (`meter_field.rs`) — share: where a cell was painted, and the inline text
//! field a double-click opens over its value (a [`TextField`]). Each chip
//! keeps its own parse and commit. See `030-ui-design.md` § Header & Footer.

use egui::{FontId, Id, Rect, Ui, pos2};

use super::{CHIP_MARGIN, FieldStyle, TextField, field_rect};

/// The longest text a header field takes — `300.0` or `16 / 8`, and a spare.
const FIELD_MAX_CHARS: usize = 6;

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
    /// `value`, in `font_size`: the field starts [`CHIP_MARGIN`] left of the
    /// value, since its text sits that far in, so the text doesn't move as
    /// the field opens.
    pub(in crate::view::display) fn new(chip: Rect, value: Rect, font_size: f32) -> Self {
        let field = Rect::from_min_max(
            pos2(value.min.x - CHIP_MARGIN.leftf(), value.min.y),
            pos2(chip.max.x, value.max.y),
        );
        Self {
            chip,
            value: field_rect(field, font_size),
        }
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
