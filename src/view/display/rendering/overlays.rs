//! Painting the always-on overlays: the header (the display well with tempo, meter, position and
//! clock time; the DSP meter and the OVR/XRUN counts; the computer keyboard's chip, the `?` chip
//! into Settings' Keyboard tab), the footer's passing message, the dim in-lane cursor line,
//! and the playhead. See
//! `030-ui-design.md`.

use std::time::Instant;

use egui::text::LayoutJob;
use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rangef, Rect, Stroke, StrokeKind,
    TextFormat, pos2, vec2,
};

use crate::core::audio::AudioLoad;
use crate::core::time::{Meter, format_bpm, sixteenth_straight_ticks, ticks_to_millis_f64};
use crate::view::display::browser::browser_toggle_rect;
use crate::view::display::fields::header_chip::HeaderChipRects;
use crate::view::display::grid::snap_label;
use crate::view::display::status_message::export_progress_text;

use super::*;

/// Deadline utilisation at which the header's DSP readout switches from the
/// neutral `fg_dim` tone to `accent`. Below this there is comfortable headroom;
/// above it a single late block is close enough to matter, and the user should
/// see it before it becomes an audible dropout at 100%.
const DSP_LOAD_WARN: f32 = 0.70;

/// Height of the header's display well, and of the diagnostics' row beside it.
const HEADER_WELL_H: f32 = 34.0;
/// Corner radius of the display well.
const HEADER_WELL_RADIUS: u8 = 6;
/// Corner radius of the keyboard and `?` chips.
const HEADER_CHIP_RADIUS: u8 = 5;
/// Space either side of a well cell's caption and value.
const WELL_CELL_PAD_X: f32 = 14.0;
/// Space either side of a diagnostics cell's caption and value.
const DIAG_CELL_PAD_X: f32 = 9.0;
/// Space kept between the well and the diagnostics when a narrow window
/// pushes the well left of centre.
const WELL_DIAG_GAP: f32 = 16.0;
/// How far a caption's line box overlaps its value's: the font's line
/// height leaves room above the digits and below the caption, and without
/// the overlap the two read as separate lines rather than one cell.
const CAPTION_VALUE_OVERLAP: f32 = 3.5;
/// Extra space between a caption's letters: tracked caps, so a 9pt word
/// reads as a tag rather than shrunken text.
const CAPTION_LETTER_SPACING: f32 = 0.8;
/// A caption's opacity over `fg_dim`: a step quieter than the values.
const CAPTION_ALPHA: f32 = 0.8;
/// Inset of a cell divider from the well's top and bottom.
const DIVIDER_INSET_Y: f32 = 8.0;
/// A cell divider's opacity over `separator`.
const DIVIDER_ALPHA: f32 = 0.6;
/// Opacity over `fg` of the line under a control's value under the pointer.
const CONTROL_HOVER_ALPHA: f32 = 0.35;
/// Width of the DSP meter's bar.
const DSP_BAR_W: f32 = 44.0;
/// Height of the DSP meter's bar.
const DSP_BAR_H: f32 = 4.0;
/// Gap between the DSP meter's bar and its percentage.
const DSP_BAR_GAP: f32 = 7.0;
/// Width of the DSP meter's peak tick.
const DSP_PEAK_W: f32 = 2.0;

/// Which header control a well cell is, for the pointer and its field.
#[derive(Clone, Copy)]
enum HeaderControl {
    /// The BPM cell (`fields/tempo_field.rs`).
    Tempo,
    /// The meter cell (`fields/meter_field.rs`).
    Meter,
}

/// A header readout: its caption, its value in its paint colour, and a
/// template of its widest everyday value. Each cell is sized to its template
/// rather than to the value it shows: a cell sized to its value grew and
/// shrank as the digits changed, which moved the cells beside it. A value
/// wider than its template (a four-digit bar) still widens its cell.
struct Readout {
    /// The tracked-caps caption over the value: `BPM`, `POSITION`, `DSP`.
    caption: &'static str,
    /// The caption's colour.
    caption_color: Color32,
    /// The value as shown.
    value: String,
    /// The value's paint colour.
    color: Color32,
    /// The widest everyday value, which sets the value's slot.
    template: &'static str,
    /// Room kept before the value on its line: the DSP meter's bar, else 0.
    lead: f32,
    /// Whether the value is struck through: the grid's with snap off.
    struck: bool,
}

/// A readout laid out for painting: the galleys and the cell's width.
struct ReadoutCell {
    /// The caption, laid out in its colour.
    caption: Arc<Galley>,
    /// The value, laid out in its colour.
    value: Arc<Galley>,
    /// Room kept before the value on its line.
    lead: f32,
    /// The colour of a line struck through the value, if it is struck.
    strike: Option<Color32>,
    /// The whole cell, padding and all, in whole points.
    width: f32,
}

/// Where a painted cell went: the whole cell, and its value.
struct PaintedCell {
    /// The whole cell, the row's full height.
    cell: Rect,
    /// The value's galley, after the cell's lead.
    value: Rect,
    /// The caption's baseline: where its letters end.
    caption_baseline: f32,
}

/// The two lines every header cell's text sits on, the well's and the
/// diagnostics' alike: the captions' top and the values' baseline. Set by
/// the well, whose larger values the pair is centred around
/// (`stacked_tops`); the diagnostics' smaller values share the baseline.
#[derive(Clone, Copy)]
struct RowLines {
    /// Where every caption's line box starts.
    caption_top: f32,
    /// Where every value's digits stand.
    value_baseline: f32,
}

/// The diagnostics laid out, not yet painted: their cells, and what the
/// DSP meter in the first one draws.
struct Diagnostics {
    /// `DSP`, `OVR`, `XRUN`.
    cells: [ReadoutCell; 3],
    /// The average load, the meter's fill.
    average: f32,
    /// The decaying peak load, the meter's tick.
    peak: f32,
    /// Whether the peak has crossed `DSP_LOAD_WARN`.
    dsp_alert: bool,
}

impl Diagnostics {
    /// The row's width.
    fn width(&self) -> f32 {
        self.cells.iter().map(|cell| cell.width).sum()
    }
}

impl Display {
    /// Height of the keyboard and `?` chips.
    const HEADER_CHIP_H: f32 = 28.0;
    /// Gap between the `?` chip and the header's right edge.
    const HELP_CHIP_INSET: f32 = 12.0;
    /// Gap between the keyboard chip and the `?` chip right of it, and
    /// between the keyboard chip and the diagnostics.
    const HEADER_CHIP_GAP: f32 = 8.0;
    /// Size of the `?` chip's glyph.
    const HELP_GLYPH_SIZE: f32 = 18.0;
    /// Width of the keyboard chip's piano icon.
    const PIANO_ICON_W: f32 = 16.0;
    /// Height of the keyboard chip's piano icon.
    const PIANO_ICON_H: f32 = 12.0;

    /// The header readouts' value font — the BPM and meter fields' too, so
    /// the text doesn't jump when one opens.
    pub(super) fn header_value_font() -> FontId {
        FontId::proportional(theme::FONT_SIZE_HEADER_VALUE)
    }

    /// Paints the header: the display well (tempo, meter, position, clock
    /// time) centred, the diagnostics (DSP, OVR, XRUN) at the right beside
    /// the keyboard and `?` chips, and notes where the BPM and meter cells
    /// went (`fields/tempo_field.rs`, `fields/meter_field.rs`).
    pub(super) fn draw_header(&mut self, painter: &Painter, rect: Rect) {
        let h = theme::HEADER_H;
        let sw = rect.width();

        // Panel background
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(sw, h)),
            CornerRadius::ZERO,
            theme::bg_panel(),
        );

        // Bottom edge — `grid_seam_color()` groove tone, matching the
        // timeline-strip and lane seams so the horizontal dividers all read as
        // one recessed system rather than this one line being brighter.
        painter.hline(
            rect.min.x..=(rect.min.x + sw),
            rect.min.y + h,
            Stroke::new(1.0_f32, grid_seam_color()),
        );

        let top = rect.min.y + (h - HEADER_WELL_H) * 0.5;
        let (controls, cells) = self.well_cells(painter);
        let diagnostics = self
            .audio_load
            .as_deref()
            .map(|load| Self::diagnostic_cells(painter, load));
        let well_w = cells.iter().map(|cell| cell.width).sum();
        let right = Self::keyboard_chip_rect(rect).min.x - Self::HEADER_CHIP_GAP;
        // The window's mid-x, under its title: the window runs from the
        // browser's left edge to the canvas's right edge.
        let window_centre = (rect.min.x - self.browser_width() + rect.max.x) * 0.5;
        let layout = header_row_layout(
            rect.x_range(),
            window_centre,
            well_w,
            diagnostics.as_ref().map(Diagnostics::width),
            right,
        );
        let lines = row_lines(top, &cells[0]);
        if let (Some(diagnostics), Some(left)) = (diagnostics, layout.diagnostics_left) {
            Self::paint_diagnostics(painter, diagnostics, left, top, lines);
        }
        self.paint_display_well(painter, controls, cells, layout.well_left, top, lines);

        // The `?` chip at the right edge, apart from the readouts: the way
        // into Settings' Keyboard tab, coloured as the keyboard chip beside
        // it — accent while that tab is up, `fg` under the pointer otherwise.
        let help_chip = Self::help_chip_rect(rect);
        painter.rect_filled(
            help_chip,
            CornerRadius::same(HEADER_CHIP_RADIUS),
            chip_fill(),
        );
        painter.text(
            help_chip.center(),
            Align2::CENTER_CENTER,
            "?",
            FontId::proportional(Self::HELP_GLYPH_SIZE),
            toggle_icon_color(self.keyboard_tab_showing(), self.is_pointer_on_help_chip()),
        );

        self.draw_keyboard_chip(painter, rect);
    }

    /// The display well's readouts laid out, each with the header control it
    /// is, if any: BPM and the meter are controls (`fields/tempo_field.rs`,
    /// `fields/meter_field.rs`).
    fn well_cells(&self, painter: &Painter) -> ([Option<HeaderControl>; 5], [ReadoutCell; 5]) {
        let tick = self.playback_tick();
        let (bar, beat, sixteenth) = song_position(tick, self.meter());
        let caption_color = theme::fg_dim().gamma_multiply(CAPTION_ALPHA);
        let readout = |caption, value, color, template| Readout {
            caption,
            caption_color,
            value,
            color,
            template,
            lead: 0.0,
            struck: false,
        };
        let readouts = [
            (
                Some(HeaderControl::Tempo),
                readout("BPM", format_bpm(self.tempo_us()), theme::fg(), "000.00"),
            ),
            (
                Some(HeaderControl::Meter),
                readout("METER", self.meter().to_string(), theme::fg(), "16/8"),
            ),
            (None, self.grid_readout(caption_color)),
            (
                None,
                // Accent: the "accent = position in time" convention.
                readout(
                    "POSITION",
                    format!("{bar:03}:{beat:02}:{sixteenth:02}"),
                    theme::accent(),
                    "000:00:00",
                ),
            ),
            (
                None,
                readout(
                    "TIME",
                    clock_time(tick, self.tempo_us()),
                    theme::fg(),
                    "00:00:000",
                ),
            ),
        ];
        let value_font = Self::header_value_font();
        let controls = readouts.each_ref().map(|(control, _)| *control);
        let cells = readouts
            .map(|(_, readout)| Self::readout_cell(painter, readout, &value_font, WELL_CELL_PAD_X));
        (controls, cells)
    }

    /// The well's `GRID` cell (`archive/710-grid-density-and-snap.md` decision 15):
    /// the snap value of the pane with the keyboard (`snap_label`), where
    /// `⌘1`–`⌘4` act and every press lands (a press in the other pane moves
    /// the keyboard there first). The value the zoom and density chose, as
    /// Ableton's adaptive readout shows. Struck through and dimmed while
    /// that pane's pointer gestures don't snap (`pointer_snaps`: `⌘4`, or
    /// `⌘` mid-drag), so snap off is never invisible state. Drawn with no
    /// pane override, so the active pane is the focused one.
    fn grid_readout(&self, caption_color: Color32) -> Readout {
        /// How much of `fg` the value keeps with snap off.
        const OFF_STRENGTH: f32 = 0.45;
        let snapping = self.pointer_snaps();
        Readout {
            caption: "GRID",
            caption_color,
            value: snap_label(self.grid_tiers().snap_ticks, self.meter().bar_ticks()),
            color: if snapping {
                theme::fg()
            } else {
                theme::fg().gamma_multiply(OFF_STRENGTH)
            },
            // The finest rung (the piano roll's floor): every fraction fits;
            // whole bars, zoomed far out, widen the cell a little.
            template: "1/256",
            lead: 0.0,
            struck: !snapping,
        }
    }

    /// The display well from `left`: one recessed rounded panel holding the
    /// musical readouts, each a cell with a small tracked caption over its
    /// value, thin dividers between. Notes where the control cells went, and
    /// underlines a control's value under the pointer while no button is
    /// held — a drag crossing the header, the tempo drag included, owns the
    /// pointer.
    fn paint_display_well(
        &mut self,
        painter: &Painter,
        controls: [Option<HeaderControl>; 5],
        cells: [ReadoutCell; 5],
        left: f32,
        top: f32,
        lines: RowLines,
    ) {
        let well_w = cells.iter().map(|cell| cell.width).sum();
        painter.rect_filled(
            Rect::from_min_size(pos2(left, top), vec2(well_w, HEADER_WELL_H)),
            CornerRadius::same(HEADER_WELL_RADIUS),
            control_fill(),
        );

        let painted = Self::paint_cell_row(painter, left, top, lines, cells, WELL_CELL_PAD_X);
        let pointer = self.canvas_pointer().filter(|_| {
            !self.pointer_held_drag() && !painter.ctx().input(|i| i.pointer.any_down())
        });
        let font_size = theme::FONT_SIZE_HEADER_VALUE;
        for (control, painted) in controls.into_iter().zip(painted) {
            let (editing, rects) = match control {
                Some(HeaderControl::Tempo) => {
                    (self.tempo_chip.editing(), &mut self.tempo_chip.rects)
                }
                Some(HeaderControl::Meter) => {
                    (self.meter_chip.editing(), &mut self.meter_chip.rects)
                }
                None => continue,
            };
            *rects = Some(HeaderChipRects::new(
                painted.cell,
                painted.value,
                painted.caption_baseline,
                font_size,
            ));
            if !editing && pointer.is_some_and(|p| painted.cell.contains(p)) {
                painter.hline(
                    painted.value.x_range(),
                    painted.value.max.y - 1.0,
                    Stroke::new(1.0, theme::fg().gamma_multiply(CONTROL_HOVER_ALPHA)),
                );
            }
        }
    }

    /// The diagnostics laid out: `DSP` as a meter, `OVR` and `XRUN` as
    /// counts, each a caption over its value in `fg_dim`, all of a cell in
    /// `accent` once it means something is wrong.
    ///
    /// `DSP` is the share of each audio block's real-time deadline the
    /// render consumed, not process CPU percent: the audio callback is a
    /// one-thread deadline (5.33 ms at 256 frames / 48 kHz), so this is the
    /// number that predicts a dropout. The bar fills to the average, the
    /// steady figure to read and compare against, which the number beside it
    /// spells out; a tick marks the decaying peak, which is what actually
    /// goes audible, since one late block is already a glitch. The alert
    /// keys off the peak, and the tick shows why. Absent, with the rest of
    /// the diagnostics, when no output device was found and the app is
    /// running silent.
    ///
    /// `OVR` counts blocks that actually missed the deadline — audible
    /// glitches, not near misses. Latched rather than decayed: an overrun is
    /// one block out of ~187 a second, so nobody is looking at the meter
    /// when it happens. Reset on each transport start (`Display::ui`), so it
    /// reads "this take". `XRUN` is the backend's own overload count
    /// (CoreAudio's `kAudioDeviceProcessorOverload`, via cpal
    /// `ErrorKind::Xrun`), same rules. Read the pair together: `OVR` without
    /// `XRUN` was absorbed by the device's safety offset and never went
    /// audible; `XRUN` without `OVR` is a glitch from *outside* the render
    /// (IO thread pre-empted, device contention). See `AudioLoad::xruns`.
    ///
    /// Always shown, including at `0`. Hiding them until they fire was tried
    /// and is worse: a diagnostic nobody has ever seen work is
    /// indistinguishable from a broken one.
    fn diagnostic_cells(painter: &Painter, load: &AudioLoad) -> Diagnostics {
        let font = FontId::proportional(theme::FONT_SIZE_HEADER_DIAG);
        let (average, peak) = (load.average(), load.peak());
        let (overruns, xruns) = (load.overruns(), load.xruns());
        let dsp_alert = peak >= DSP_LOAD_WARN;
        let alert_color = |alert: bool, quiet: Color32| if alert { theme::accent() } else { quiet };
        let readout = |caption, value, alert, template, lead| Readout {
            caption,
            caption_color: alert_color(alert, theme::fg_dim().gamma_multiply(CAPTION_ALPHA)),
            value,
            color: alert_color(alert, theme::fg_dim()),
            template,
            lead,
            struck: false,
        };
        let readouts = [
            readout(
                "DSP",
                format!("{:.0}%", average * 100.0),
                dsp_alert,
                "100%",
                DSP_BAR_W + DSP_BAR_GAP,
            ),
            readout("OVR", overruns.to_string(), overruns > 0, "00", 0.0),
            readout("XRUN", xruns.to_string(), xruns > 0, "00", 0.0),
        ];
        Diagnostics {
            cells: readouts
                .map(|readout| Self::readout_cell(painter, readout, &font, DIAG_CELL_PAD_X)),
            average,
            peak,
            dsp_alert,
        }
    }

    /// Paints `diagnostics` from `left` on the bare panel, the DSP meter in
    /// its cell's lead, centred on the percentage's line.
    fn paint_diagnostics(
        painter: &Painter,
        diagnostics: Diagnostics,
        left: f32,
        top: f32,
        lines: RowLines,
    ) {
        let Diagnostics {
            cells,
            average,
            peak,
            dsp_alert,
        } = diagnostics;
        let alert_color = |quiet: Color32| if dsp_alert { theme::accent() } else { quiet };
        let painted = Self::paint_cell_row(painter, left, top, lines, cells, DIAG_CELL_PAD_X);
        let dsp = &painted[0];
        let track = Rect::from_center_size(
            pos2(
                dsp.value.min.x - DSP_BAR_GAP - DSP_BAR_W * 0.5,
                dsp.value.center().y,
            ),
            vec2(DSP_BAR_W, DSP_BAR_H),
        );
        let radius = CornerRadius::same((DSP_BAR_H * 0.5) as u8);
        let (fill, peak_tick) = dsp_bar_parts(track, average, peak);
        painter.rect_filled(track, radius, control_fill());
        painter.rect_filled(fill, radius, alert_color(theme::fg_dim()));
        painter.rect_filled(peak_tick, CornerRadius::ZERO, alert_color(theme::fg()));
    }

    /// Lays out `readout` for a cell with `pad_x` either side: its caption
    /// and its value in `font`, and the cell's width — whole points, so the
    /// dividers land on whole pixels.
    fn readout_cell(painter: &Painter, readout: Readout, font: &FontId, pad_x: f32) -> ReadoutCell {
        let caption = Self::caption_galley(painter, readout.caption, readout.caption_color);
        let template_w = painter
            .layout_no_wrap(readout.template.to_owned(), font.clone(), readout.color)
            .size()
            .x;
        let value = painter.layout_no_wrap(readout.value, font.clone(), readout.color);
        let line_w = readout.lead + value.size().x.max(template_w);
        let width = (2.0 * pad_x + line_w.max(caption.size().x)).round();
        ReadoutCell {
            caption,
            value,
            lead: readout.lead,
            strike: readout.struck.then_some(readout.color),
            width,
        }
    }

    /// A caption: tracked caps in the caption font.
    fn caption_galley(painter: &Painter, text: &str, color: Color32) -> Arc<Galley> {
        let format = TextFormat {
            font_id: FontId::proportional(theme::FONT_SIZE_HEADER_CAPTION),
            color,
            extra_letter_spacing: CAPTION_LETTER_SPACING,
            ..TextFormat::default()
        };
        painter.layout_job(LayoutJob::single_section(text.to_owned(), format))
    }

    /// Paints `cells` side by side from `left`, `HEADER_WELL_H` tall from
    /// `top`, each its caption over its value on `lines`, `pad_x` in (the
    /// value after its lead), a thin divider between each two. Returns where
    /// each cell and its value went.
    fn paint_cell_row<const N: usize>(
        painter: &Painter,
        left: f32,
        top: f32,
        lines: RowLines,
        cells: [ReadoutCell; N],
        pad_x: f32,
    ) -> [PaintedCell; N] {
        let mut x = left;
        cells.map(|cell| {
            let rect = Rect::from_min_size(pos2(x, top), vec2(cell.width, HEADER_WELL_H));
            if x > left {
                Self::paint_cell_divider(painter, rect);
            }
            x += cell.width;
            let value_top = lines.value_baseline - baseline(&cell.value);
            let text_x = rect.min.x + pad_x;
            let value = Rect::from_min_size(pos2(text_x + cell.lead, value_top), cell.value.size());
            let caption_baseline = lines.caption_top + baseline(&cell.caption);
            // The galleys carry their own colours.
            painter.galley(
                pos2(text_x, lines.caption_top),
                cell.caption,
                Color32::PLACEHOLDER,
            );
            if let Some(color) = cell.strike {
                let y = painter.round_to_pixel_center(value.center().y);
                painter.hline(value.x_range(), y, Stroke::new(1.0, color));
            }
            painter.galley(value.min, cell.value, Color32::PLACEHOLDER);
            PaintedCell {
                cell: rect,
                value,
                caption_baseline,
            }
        })
    }

    /// A thin divider at `cell_rect`'s left edge, inset from its top and
    /// bottom, on a pixel centre.
    fn paint_cell_divider(painter: &Painter, cell_rect: Rect) {
        painter.vline(
            painter.round_to_pixel_center(cell_rect.min.x),
            cell_rect.shrink2(vec2(0.0, DIVIDER_INSET_Y)).y_range(),
            Stroke::new(1.0, theme::separator().gamma_multiply(DIVIDER_ALPHA)),
        );
    }

    /// The computer keyboard's chip, left of the `?` chip: a piano icon,
    /// `fg_dim` while off (`fg` under the pointer), accent while on — accent
    /// being the colour of whatever has the keyboard, so the hover stays
    /// neutral, as the footer's panel toggle's does.
    fn draw_keyboard_chip(&self, painter: &Painter, rect: Rect) {
        let chip = Self::keyboard_chip_rect(rect);
        painter.rect_filled(chip, CornerRadius::same(HEADER_CHIP_RADIUS), chip_fill());
        let color = toggle_icon_color(
            self.computer_keyboard.enabled(),
            self.is_pointer_on_keyboard_chip(),
        );
        Self::paint_piano_icon(painter, chip.center(), color);
    }

    /// A small piano — four white keys in an outline, two black keys — the
    /// keyboard chip's icon, centred on `center`, drawn like the footer's
    /// panel toggle: its stroke and radius, on whole pixels.
    fn paint_piano_icon(painter: &Painter, center: Pos2, color: Color32) {
        // Whole points, so the inside stroke lands on whole pixels.
        let size = vec2(Self::PIANO_ICON_W, Self::PIANO_ICON_H);
        let icon = Rect::from_min_size((center - size * 0.5).round(), size);
        painter.rect_stroke(
            icon,
            CornerRadius::same(TOGGLE_ICON_RADIUS),
            Stroke::new(TOGGLE_ICON_STROKE, color),
            StrokeKind::Inside,
        );
        let white_w = icon.width() / 4.0;
        let ppp = painter.pixels_per_point();
        for divider in 1..4 {
            // `seam_y` snaps an x as well as a y.
            let x = seam_y(icon.min.x + white_w * divider as f32, 1.0, ppp);
            painter.vline(x, icon.y_range(), Stroke::new(1.0, color));
        }
        // C♯ and D♯, over the first two dividers.
        for divider in 1..3 {
            let x = icon.min.x + white_w * divider as f32;
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(x - 1.75, icon.min.y),
                    pos2(x + 1.75, icon.min.y + icon.height() * 0.6),
                ),
                CornerRadius::ZERO,
                color,
            );
        }
    }

    /// Where the header's `?` chip sits in the canvas `rect`: a
    /// `HEADER_CHIP_H` square at the header's right edge. Pure geometry.
    fn help_chip_rect(rect: Rect) -> Rect {
        let size = Self::HEADER_CHIP_H;
        Rect::from_min_size(
            pos2(
                rect.max.x - Self::HELP_CHIP_INSET - size,
                rect.min.y + (theme::HEADER_H - size) * 0.5,
            ),
            vec2(size, size),
        )
    }

    /// Where the header's keyboard chip sits in the canvas `rect`: the `?`
    /// chip's square, `HEADER_CHIP_GAP` to its left. Pure geometry.
    fn keyboard_chip_rect(rect: Rect) -> Rect {
        Self::help_chip_rect(rect)
            .translate(vec2(-(Self::HEADER_CHIP_H + Self::HEADER_CHIP_GAP), 0.0))
    }

    /// Whether canvas point `(x, y)` is on the header's keyboard chip.
    pub(in crate::view::display) fn is_on_keyboard_chip(&self, x: f32, y: f32) -> bool {
        Self::keyboard_chip_rect(self.render.canvas_rect).contains(pos2(x, y))
    }

    /// Whether the pointer is on the keyboard chip — its hover highlight and
    /// pointing hand.
    pub(in crate::view::display) fn is_pointer_on_keyboard_chip(&self) -> bool {
        self.hover_pointer()
            .is_some_and(|p| self.is_on_keyboard_chip(p.x, p.y))
    }

    /// Whether canvas point `(x, y)` is on the header's `?` chip.
    pub(in crate::view::display) fn is_on_help_chip(&self, x: f32, y: f32) -> bool {
        Self::help_chip_rect(self.render.canvas_rect).contains(pos2(x, y))
    }

    /// Whether the pointer is on the header's `?` chip — its hover
    /// highlight and pointing hand.
    pub(in crate::view::display) fn is_pointer_on_help_chip(&self) -> bool {
        self.hover_pointer()
            .is_some_and(|p| self.is_on_help_chip(p.x, p.y))
    }

    /// The hover cursor tick, if it was measured in the active pane.
    fn pane_hover_cursor_tick(&self) -> Option<i32> {
        self.gesture
            .hover_cursor
            .filter(|&(_, pane)| pane == self.active_pane())
            .map(|(tick, _)| tick)
    }

    /// Paints the dim vertical cursor line at the pointer's snapped tick,
    /// only while the pointer is over this pane (`hover_cursor`). It
    /// reflects the pointer and nothing else — the committed cursor is the
    /// timeline's play triangle — so with the pointer elsewhere there is no
    /// line. `y` is the surface's span: the pane's
    /// ([`pane_lines_y`](Self::pane_lines_y)), or the automation lane's.
    pub(super) fn draw_cursor_line(&self, painter: &Painter, y: Rangef) {
        let Some(tick) = self.pane_hover_cursor_tick() else {
            return;
        };
        self.draw_lane_vline(
            painter,
            y,
            tick,
            Stroke::new(CURSOR_LINE_W, cursor_line_color()),
        );
    }

    /// Paints the playhead line across `y`, as the cursor line, while the
    /// transport is running.
    pub(super) fn draw_playhead(&self, painter: &Painter, y: Rangef) {
        if !self.render_running() {
            return;
        }
        let Some(playback) = self.render_playback_tick() else {
            return;
        };
        self.draw_lane_vline(
            painter,
            y,
            playback,
            Stroke::new(1.0_f32, theme::playhead()),
        );
    }

    /// The active pane's cursor line and playhead, down its lanes
    /// ([`pane_lines_y`](Self::pane_lines_y)).
    pub(super) fn draw_pane_lines(&self, painter: &Painter, rect: Rect) {
        let y = self.pane_lines_y(rect, painter.pixels_per_point());
        self.draw_cursor_line(painter, y);
        self.draw_playhead(painter, y);
    }

    /// Where the active pane's cursor line and playhead run: down the lanes
    /// from the header's baseline (`time_marker_base`), so they hang from
    /// the cursor triangle's foot, to the pane's bottom.
    fn pane_lines_y(&self, rect: Rect, ppp: f32) -> Rangef {
        Rangef::new(
            self.time_marker_base(rect, ppp),
            rect.min.y + self.track_area_bottom(),
        )
    }

    /// Strokes a line across `y` at `tick` (at the frame's render scroll);
    /// skipped when its screen-x has scrolled into the left gutter or off
    /// the right edge.
    fn draw_lane_vline(&self, painter: &Painter, y: Rangef, tick: i32, stroke: Stroke) {
        let x = (tick as f32 * self.pixels_per_tick() + self.content_origin_x()
            - self.render_scroll_x())
        .round();
        if !self.content_x_on_screen(x) {
            return;
        }
        painter.vline(x, y, stroke);
    }

    /// Paints a bold, neutral-toned accent across the **selected track's row
    /// only** — or, while an active marquee spans more than one track, across
    /// every row `time_selection.track_start..=track_end` covers, so the
    /// accent visually "expands" with the drag — marking the **playback start
    /// position**: the committed cursor tick (`render_cursor_tick()`), the
    /// same tick the timeline's "play" triangle marks (`draw_time_selection`,
    /// `timeline.rs`) — not the live, moving playback position `draw_playhead`
    /// above tracks. It therefore does not move during playback; it only
    /// moves when the cursor itself does (arrow keys, paging, clicks), exactly
    /// like that triangle. Coloured with `theme::fg_dim()` (dimmed while the
    /// clip pane has the keyboard, see below) — a neutral tone
    /// rather than the track colour, so the cursor reads as one unified
    /// marker regardless of which track(s) it spans (see `030-ui-design.md`).
    /// This is what lets a purely vertical marquee drag (same tick, several
    /// tracks) read as "these tracks, at this instant" — the multi-track
    /// operand `⌘+E` (Split) then acts on.
    ///
    /// Hidden once the marquee gains real tick width
    /// (`time_selection.has_tick_range()`): the marquee's own tint already
    /// marks the selected span at that point, and the cursor accent sitting
    /// at one edge of it reads as a stray leftover rather than useful
    /// information. A purely vertical drag (tracks only, no tick width) keeps
    /// it visible — that's the "these tracks, at this instant" case above,
    /// which has no tint of its own to carry the meaning. Esc
    /// (`clear_time_selection`), a fresh click (`begin_time_selection`) and
    /// re-anchoring the selected track/cursor outside of a drag
    /// (`sync_time_selection_to_cursor`) all drop `time_selection`, which
    /// restores it.
    ///
    /// Arranger-only: skipped in the clip pane,
    /// where `arranger_layout()`'s
    /// per-track rows aren't meaningful. Always drawn regardless of transport
    /// state, matching the timeline triangle it mirrors — no running check.
    ///
    /// Drawn in the unfocused tone (`unfocused_tone`) while the
    /// clip pane has the keyboard: `Space` still plays from here, so it stays
    /// visible, but dimmed so it can't be mistaken for the clip pane's own
    /// cursor, which the arrow keys move.
    ///
    /// With the performance lane selected the accent sits on the lane row
    /// (`archive/450-performance-lane-selection.md` decision 6); on the track rows
    /// it is clipped to the lane viewport.
    pub(super) fn draw_selected_track_cursor(&self, painter: &Painter, rect: Rect) {
        if self.active_pane() == Pane::Clip {
            return;
        }

        if self
            .gesture
            .time_selection
            .is_some_and(|sel| sel.has_tick_range())
        {
            return;
        }

        let layout = self.arranger_layout();
        let track_span = self
            .gesture
            .time_selection
            .map(|sel| (sel.track_start, sel.track_end))
            .or(self
                .selected_track_idx
                .map(|track_idx| (track_idx, track_idx)));
        let (painter, row_top, row_bottom) = match track_span {
            Some((track_lo, track_hi)) => {
                let tracks_top = rect.min.y + layout.tracks_top();
                let (row_top, _) = track_row_y_range(tracks_top, layout.lane_h, track_lo);
                let (_, row_bottom) = track_row_y_range(tracks_top, layout.lane_h, track_hi);
                (layout.lanes_painter(painter, rect), row_top, row_bottom)
            }
            None => {
                let row_top = rect.min.y + layout.performance_lane_top;
                (
                    painter.clone(),
                    row_top,
                    row_top + layout.performance_lane_h,
                )
            }
        };

        let x = self.tick_to_screen_x(self.render_cursor_tick());
        if !self.content_x_on_screen(x) {
            return;
        }

        painter.vline(
            x,
            (row_top + SELECTED_TRACK_CURSOR_MARGIN_Y)
                ..=(row_bottom - SELECTED_TRACK_CURSOR_MARGIN_Y),
            Stroke::new(SELECTED_TRACK_CURSOR_W, self.arranger_cursor_color()),
        );
    }

    /// The arranger cursor's colour: `fg_dim`, toned down while the
    /// arranger doesn't have the keyboard.
    pub(super) fn arranger_cursor_color(&self) -> Color32 {
        if self.focused_pane() == Pane::Arranger {
            theme::fg_dim()
        } else {
            unfocused_tone(theme::fg_dim(), theme::bg())
        }
    }

    /// The footer band: a framed bottom edge across the whole window, under
    /// the browser panel too, holding the passing message, an armed
    /// browser delete's question, or else `hint`,
    /// the hovered control's key or the selected failed plugin's reason
    /// (`footer_hint.rs`). It is painted on the
    /// canvas's layer but reaches left of the canvas by the panel's width
    /// (`footer_rect`), so it doesn't move when the panel shows or hides.
    pub(super) fn draw_status_bar(&self, painter: &Painter, hint: Option<&str>) {
        let rect = self.footer_rect();
        // Set, not `with_clip_rect`: that intersects with the canvas's clip,
        // which stops at canvas x = 0, short of the band's left part.
        let mut painter = painter.clone();
        painter.set_clip_rect(rect);
        // The status bar and the inset below it, one panel fill.
        painter.rect_filled(rect, CornerRadius::ZERO, theme::bg_panel());

        // Top edge — `grid_seam_color()` groove tone, matching the header and
        // timeline dividers so every horizontal edge in the view reads as one
        // recessed system rather than this line being brighter.
        painter.hline(
            rect.x_range(),
            rect.min.y,
            Stroke::new(1.0_f32, grid_seam_color()),
        );

        let toggle = browser_toggle_rect(rect);
        self.draw_browser_toggle(&painter, toggle);

        // One line, left-aligned past the toggle and on its centre line:
        // the passing message (`UiEvent::Status`), dim, fading out once its
        // time is up — unless an armed browser delete's question is newer
        // (`StatusMessage::outranks`), which shows in `fg` like the other
        // standing lines until it is answered. Otherwise the hovered
        // control's key, dim, while the pointer stays on it, or, in the
        // shown browser, why the selected failed plugin's scan failed
        // (`footer_hint`). Otherwise a
        // running audio export's progress, or an open take session's name,
        // for as long as it is open: the one place the mode shows beyond the
        // take itself.
        let asked_at = self.browser.tree.delete_armed;
        let status = self.render.status.as_ref().and_then(|status| {
            let opacity = status.opacity(Instant::now())?;
            status.outranks(asked_at).then_some((status, opacity))
        });
        let line = if let Some((status, opacity)) = status {
            Some((status.text.clone(), theme::fg_dim().gamma_multiply(opacity)))
        } else if let Some(prompt) = self.browser.tree.delete_prompt() {
            Some((prompt, theme::fg()))
        } else if let Some(hint) = hint {
            Some((hint.to_owned(), theme::fg_dim()))
        } else if self.is_exporting_audio() {
            let progress = &self.audio_export;
            let text = export_progress_text(
                progress.written_ms.load(Ordering::Relaxed),
                progress.total_ms.load(Ordering::Relaxed),
            );
            Some((text, theme::fg()))
        } else {
            self.take_session
                .is_some()
                .then(|| (Self::TAKE_SESSION_TEXT.to_owned(), theme::fg()))
        };
        if let Some((text, color)) = line {
            painter.text(
                pos2(toggle.max.x + Self::STATUS_TEXT_GAP_X, rect.center().y),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(theme::FONT_SIZE_LABEL),
                color,
            );
        }
    }

    /// The footer's name for an open take session.
    const TAKE_SESSION_TEXT: &str = "Framing take: Enter inserts, Esc cancels";

    /// The footer message's gap from the panel toggle.
    const STATUS_TEXT_GAP_X: f32 = 4.0;
}

/// Colour and stroke width of the in-lane cursor line(s) drawn by
/// `draw_cursor_line` (`draw_lane_vline`): a dimmed, neutral `fg` tone
/// (~0.45 brightness — luminance, not alpha, so it can't bloom over bright
/// clip headers) drawn 0.75px wide. It stays this quiet because the committed
/// / playback position is carried by the timeline's own play triangle, which
/// is where the emphasis goes.
fn cursor_line_color() -> Color32 {
    let [r, g, b, _] = theme::fg().to_array();
    Color32::from_rgb(
        (r as f32 * 0.45) as u8,
        (g as f32 * 0.45) as u8,
        (b as f32 * 0.45) as u8,
    )
}

/// Width of the cursor line, in points.
const CURSOR_LINE_W: f32 = 0.75;

/// Screen `[y_top, y_bottom)` of one track's lane, given the arranger
/// layout's `tracks_top` (already offset to screen space) and `lane_h` —
/// mirrors the `lane_y = clip_area_top + track_idx as f32 * lane_h` maths
/// `draw_arranger_backgrounds` computes inline.
fn track_row_y_range(tracks_top: f32, lane_h: f32, track_idx: usize) -> (f32, f32) {
    let y_top = tracks_top + track_idx as f32 * lane_h;
    (y_top, y_top + lane_h)
}

/// Stroke width of the selected-track row cursor accent — bolder than the
/// full-grid playhead's 1px since it only spans a single row.
const SELECTED_TRACK_CURSOR_W: f32 = 2.0;

/// How far the unfocused row cursor accent is blended from `fg_dim` toward
/// the canvas: far enough to read as inactive at a glance, not so far that it
/// vanishes against the lane.
const UNFOCUSED_CURSOR_BLEND: f32 = 0.6;

/// `fg` blended toward the canvas `bg` by `UNFOCUSED_CURSOR_BLEND` — the
/// inactive-selection look of the selected-track row cursor accent while the
/// clip pane has the keyboard. Brightness, not alpha, so it can't bloom over
/// bright clip headers.
fn unfocused_tone(fg: Color32, bg: Color32) -> Color32 {
    fg.lerp_to_gamma(bg, UNFOCUSED_CURSOR_BLEND)
}

/// Vertical margin, top and bottom, between the row cursor accent and its
/// lane's separator seams. Without it the line's own stroke width let it
/// visually bleed past `track_row_y_range`'s exact lane bounds into the
/// neighbouring row; this keeps it clearly inside the lane, matching
/// `CLIP_V_INSET`'s inset-from-lane-bounds precedent.
const SELECTED_TRACK_CURSOR_MARGIN_Y: f32 = 2.0;

/// The header's `POSITION` readout for `tick`, one-based: bar, counted beat
/// within it (an eighth in x/8), and the 16th within that beat.
fn song_position(tick: i32, meter: Meter) -> (i32, i32, i32) {
    let in_bar = tick % meter.bar_ticks();
    let bar = meter.ticks_to_bars(tick) + 1;
    let beat = in_bar / meter.beat_ticks() + 1;
    let sixteenth = (in_bar % meter.beat_ticks()) / sixteenth_straight_ticks() + 1;
    (bar, beat, sixteenth)
}

/// The header's `TIME` readout for `tick` at `tempo_us` (µs per quarter):
/// the wall-clock time from tick 0 as `mm:ss:SSS`. The minutes keep counting
/// past an hour rather than rolling into an hours field. A tick before 0 reads
/// as `00:00:000`.
fn clock_time(tick: i32, tempo_us: i32) -> String {
    let millis = ticks_to_millis_f64(tempo_us, tick.max(0)) as u64;
    let (minutes, seconds, millis) = (millis / 60_000, millis / 1000 % 60, millis % 1000);
    format!("{minutes:02}:{seconds:02}:{millis:03}")
}

/// Where the header's two groups go along `header`.
#[derive(Debug, PartialEq)]
struct HeaderRowLayout {
    /// The display well's left edge.
    well_left: f32,
    /// The diagnostics' left edge, or `None` when they are left out.
    diagnostics_left: Option<f32>,
}

/// Lays out the header row: the display well of width `well_w` centred on
/// `centre` (the window's mid-x, which may lie outside `header`), the
/// diagnostics of width `diagnostics_w` (`None` without an audio device)
/// right-aligned to `right` (the keyboard chip's left edge, less a gap).
/// The well moves left of centre to stay `WELL_DIAG_GAP` clear of the
/// diagnostics, never past the `?` chip's inset from the header's left edge;
/// when even that leaves no room, the diagnostics are left out rather than
/// drawn under the well. Pure geometry.
fn header_row_layout(
    header: Rangef,
    centre: f32,
    well_w: f32,
    diagnostics_w: Option<f32>,
    right: f32,
) -> HeaderRowLayout {
    let min_left = header.min + Display::HELP_CHIP_INSET;
    let place = |right_limit: f32| {
        (centre - well_w * 0.5)
            .min(right_limit - well_w)
            .max(min_left)
            .round()
    };
    match diagnostics_w {
        Some(w) if right - w - WELL_DIAG_GAP - well_w >= min_left => HeaderRowLayout {
            well_left: place(right - w - WELL_DIAG_GAP),
            diagnostics_left: Some(right - w),
        },
        _ => HeaderRowLayout {
            well_left: place(right),
            diagnostics_left: None,
        },
    }
}

/// The header row's text lines, from the well's `cell` in a well from
/// `top`: its caption and value stacked and centred in the well. Any well
/// cell will do: they share the caption and value fonts.
fn row_lines(top: f32, cell: &ReadoutCell) -> RowLines {
    let (caption_top, value_top) = stacked_tops(
        Rangef::new(top, top + HEADER_WELL_H),
        cell.caption.size().y,
        cell.value.size().y,
    );
    RowLines {
        caption_top,
        value_baseline: value_top + baseline(&cell.value),
    }
}

/// `galley`'s first line's baseline, from its top: where a caption's letters
/// end (caps, so nothing hangs below it).
fn baseline(galley: &Galley) -> f32 {
    galley.rows.first().map_or(galley.size().y, |row| {
        row.pos.y + row.row.glyphs.first().map_or(0.0, |glyph| glyph.pos.y)
    })
}

/// Where a caption of height `caption_h` and its value of height `value_h`
/// go, stacked and centred as one block in `cell`'s height, their line boxes
/// overlapping by `CAPTION_VALUE_OVERLAP`: the caption's top and the value's.
/// Pure geometry.
fn stacked_tops(cell: Rangef, caption_h: f32, value_h: f32) -> (f32, f32) {
    let block_h = caption_h + value_h - CAPTION_VALUE_OVERLAP;
    let caption_top = (cell.min + (cell.span() - block_h) * 0.5).round();
    (caption_top, caption_top + caption_h - CAPTION_VALUE_OVERLAP)
}

/// The DSP meter's fill and peak tick in its `track`: the fill to the
/// `average` load, the tick centred on the `peak`, both clamped to the track
/// (a load past 100% fills it, and the tick never pokes out of either end).
/// Pure geometry.
fn dsp_bar_parts(track: Rect, average: f32, peak: f32) -> (Rect, Rect) {
    let x_at = |load: f32| track.min.x + track.width() * load.clamp(0.0, 1.0);
    let fill = Rect::from_min_max(track.min, pos2(x_at(average), track.max.y));
    let tick_left = (x_at(peak) - DSP_PEAK_W * 0.5).clamp(track.min.x, track.max.x - DSP_PEAK_W);
    let tick = Rect::from_min_size(
        pos2(tick_left, track.min.y),
        vec2(DSP_PEAK_W, track.height()),
    );
    (fill, tick)
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Rangef, Rect, pos2, vec2};

    use super::{
        CAPTION_VALUE_OVERLAP, DSP_PEAK_W, HeaderRowLayout, WELL_DIAG_GAP, clock_time,
        dsp_bar_parts, header_row_layout, song_position, stacked_tops, track_row_y_range,
        unfocused_tone,
    };
    use crate::core::time::{Meter, PPQN, bpm_to_tempo_us};

    #[test]
    fn the_well_is_centred_when_there_is_room() {
        let layout = header_row_layout(Rangef::new(0.0, 1200.0), 600.0, 400.0, Some(150.0), 1100.0);
        assert_eq!(
            layout,
            HeaderRowLayout {
                well_left: 400.0,
                diagnostics_left: Some(950.0),
            }
        );
    }

    #[test]
    fn the_diagnostics_push_the_well_left_of_centre() {
        // Centred it would end at 700, past 750 - 100 - WELL_DIAG_GAP.
        let layout = header_row_layout(Rangef::new(0.0, 1000.0), 500.0, 400.0, Some(100.0), 750.0);
        assert_eq!(layout.well_left, 750.0 - 100.0 - WELL_DIAG_GAP - 400.0);
        assert_eq!(layout.diagnostics_left, Some(650.0));
    }

    #[test]
    fn the_diagnostics_are_left_out_rather_than_overlapped() {
        // 12 + 400 + 16 + 200 > 500: no room for both.
        let layout = header_row_layout(Rangef::new(0.0, 600.0), 300.0, 400.0, Some(200.0), 500.0);
        assert_eq!(layout.diagnostics_left, None);
        assert_eq!(layout.well_left, 100.0);
    }

    #[test]
    fn without_diagnostics_the_well_only_keeps_clear_of_the_chips() {
        let layout = header_row_layout(Rangef::new(0.0, 600.0), 300.0, 400.0, None, 450.0);
        assert_eq!(layout.well_left, 50.0);
        assert_eq!(layout.diagnostics_left, None);
    }

    #[test]
    fn the_well_never_starts_past_the_left_inset() {
        let layout = header_row_layout(Rangef::new(100.0, 500.0), 300.0, 400.0, None, 300.0);
        assert_eq!(layout.well_left, 112.0);
    }

    /// With the browser shown the header starts right of it, and the well
    /// centres on the window under its title, not on the header.
    #[test]
    fn the_well_centres_on_the_window_not_the_header() {
        // A 1200-wide window with a 200 browser: the header is 200..1200.
        let layout = header_row_layout(Rangef::new(200.0, 1200.0), 600.0, 400.0, None, 1100.0);
        assert_eq!(layout.well_left, 400.0);
    }

    #[test]
    fn caption_and_value_stack_centred_in_the_cell() {
        let (caption_top, value_top) = stacked_tops(Rangef::new(10.0, 44.0), 12.0, 21.0);
        assert_eq!(value_top, caption_top + 12.0 - CAPTION_VALUE_OVERLAP);
        let block_bottom = value_top + 21.0;
        // Equal room above and below, to the rounding of the top.
        assert!(((caption_top - 10.0) - (44.0 - block_bottom)).abs() <= 1.0);
    }

    #[test]
    fn the_dsp_bar_fills_to_the_average_and_ticks_at_the_peak() {
        let track = Rect::from_min_size(pos2(100.0, 20.0), vec2(40.0, 4.0));
        let (fill, tick) = dsp_bar_parts(track, 0.25, 0.5);
        assert_eq!(
            fill,
            Rect::from_min_max(pos2(100.0, 20.0), pos2(110.0, 24.0))
        );
        assert_eq!(tick.center().x, 120.0);
        assert_eq!(tick.width(), DSP_PEAK_W);
        assert_eq!(tick.y_range(), track.y_range());
    }

    #[test]
    fn the_dsp_bar_stays_inside_its_track() {
        let track = Rect::from_min_size(pos2(100.0, 20.0), vec2(40.0, 4.0));
        let (fill, tick) = dsp_bar_parts(track, 1.7, 1.7);
        assert_eq!(fill, track);
        assert_eq!(tick.max.x, track.max.x);
        let (fill, tick) = dsp_bar_parts(track, 0.0, 0.0);
        assert_eq!(fill.width(), 0.0);
        assert_eq!(tick.min.x, track.min.x);
    }

    #[test]
    fn clock_time_formats_minutes_seconds_and_millis() {
        // 120 BPM: a quarter is 500 ms.
        let tempo = bpm_to_tempo_us(120);
        assert_eq!(clock_time(0, tempo), "00:00:000");
        assert_eq!(clock_time(PPQN / 4, tempo), "00:00:125");
        assert_eq!(clock_time(3 * PPQN, tempo), "00:01:500");
        assert_eq!(clock_time(150 * PPQN, tempo), "01:15:000");
        // Minutes keep counting past an hour.
        assert_eq!(clock_time(250 * PPQN, bpm_to_tempo_us(2)), "125:00:000");
    }

    #[test]
    fn clock_time_reads_zero_before_tick_zero() {
        assert_eq!(clock_time(-PPQN, bpm_to_tempo_us(120)), "00:00:000");
    }

    #[test]
    fn song_position_counts_bars_beats_and_sixteenths() {
        assert_eq!(song_position(0, Meter::FOUR_FOUR), (1, 1, 1));
        let tick = 4 * PPQN + 2 * PPQN + 3 * PPQN / 4;
        assert_eq!(song_position(tick, Meter::FOUR_FOUR), (2, 3, 4));
    }

    #[test]
    fn song_position_counts_the_meters_beats() {
        // 3/4: bar 2 starts on quarter 3.
        let three_four = Meter::new(3, 4).unwrap();
        assert_eq!(song_position(3 * PPQN, three_four), (2, 1, 1));
        // 6/8: beats are eighths, two 16ths each; quarter 2 is beat 3.
        let six_eight = Meter::new(6, 8).unwrap();
        assert_eq!(song_position(PPQN, six_eight), (1, 3, 1));
        assert_eq!(song_position(PPQN + PPQN / 4, six_eight), (1, 3, 2));
        assert_eq!(song_position(3 * PPQN + PPQN / 2, six_eight), (2, 2, 1));
    }

    #[test]
    fn track_row_y_range_is_the_lane_slice_at_its_track_index() {
        assert_eq!(track_row_y_range(100.0, 40.0, 0), (100.0, 140.0));
        assert_eq!(track_row_y_range(100.0, 40.0, 3), (220.0, 260.0));
    }

    #[test]
    fn track_row_y_range_rows_are_contiguous_and_non_overlapping() {
        let (lane_h, tracks_top) = (37.5, 88.0);
        for track_idx in 0..7 {
            let (_, bottom) = track_row_y_range(tracks_top, lane_h, track_idx);
            let (next_top, _) = track_row_y_range(tracks_top, lane_h, track_idx + 1);
            assert_eq!(bottom, next_top);
        }
    }

    #[test]
    fn unfocused_tone_lies_between_bg_and_fg() {
        let (fg, bg) = (
            Color32::from_rgb(200, 180, 160),
            Color32::from_rgb(20, 20, 20),
        );
        let dimmed = unfocused_tone(fg, bg);
        for ((d, f), b) in dimmed.to_array()[..3]
            .iter()
            .zip(&fg.to_array()[..3])
            .zip(&bg.to_array()[..3])
        {
            assert!(d < f && d > b, "{dimmed:?} not between {bg:?} and {fg:?}");
        }
    }
}
