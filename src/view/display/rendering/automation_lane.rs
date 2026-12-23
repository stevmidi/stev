//! Painting the arranger's automation lane (`730-track-automation.md`
//! decisions 25–31): the strip docked under the tracks that shows one
//! knob's recorded moves along the arrangement. Its header, in the
//! track-header column, names the knob and the track with the value in force
//! at the playhead; the curve beside it is drawn as the clip view's knob
//! lane draws it (`draw_lane_curve`), on the arranger's grid, scroll and
//! zoom. With nothing to draw it says why.

use egui::emath::GuiRounding;
use egui::text::LayoutJob;
use egui::{Align2, CornerRadius, FontId, Painter, Rangef, Rect, Stroke, pos2};

use super::output_menu::draw_truncated;
use super::*;
use crate::models::automation::AutomationMove;
use crate::view::display::clip_lane::LaneCurve;
use crate::view::display::fields::track_rename::{TRACK_NAME_FONT_SIZE, track_number_label};
use crate::view::display::knob_panel::LABEL_FONT_SIZE;

/// The lane with no track selected (the performance lane is).
const NO_TRACK_HINT: &str = "No track selected";
/// The lane on a knob that drives nothing.
const UNASSIGNED_HINT: &str = "Nothing assigned to this knob";
/// The lane on a knob whose parameter has no recorded moves.
const NO_MOVES_HINT: &str = "No automation for this knob yet";

/// Height of each of the header's two text rows.
const HEADER_ROW_H: f32 = 17.0;
/// Room between the header's name and the value at its right.
const VALUE_GAP: f32 = 8.0;

impl Display {
    /// Draws the automation lane into `lane`, canvas space, with `rect` the
    /// canvas. `painter` is unclipped. Arranger pane only (`in_pane`).
    pub(super) fn draw_automation_lane(&self, painter: &Painter, rect: Rect, lane: Rect) {
        let lane = lane.translate(rect.min.to_vec2());
        let painter = &painter.with_clip_rect(Rect::from_min_max(
            lane.min,
            pos2(lane.max.x.min(self.content_right_x()), lane.max.y),
        ));
        let column_right = self.content_origin_x() - Self::TRACK_COLUMN_GRID_GAP_X;
        let column = Rect::from_x_y_ranges(lane.min.x..=column_right, lane.y_range());
        let content = Rect::from_x_y_ranges(
            self.content_origin_x()..=self.content_right_x(),
            lane.y_range(),
        );
        painter.rect_filled(column, CornerRadius::ZERO, track_column_fill());
        painter.rect_filled(
            content,
            CornerRadius::ZERO,
            lane_grid_fill(false, theme::accent()),
        );
        painter.vline(
            column_right,
            lane.y_range(),
            Stroke::new(1.0_f32, grid_seam_color()),
        );
        self.draw_automation_lane_grid(painter, lane.y_range());

        // The track area's bottom seam: the lane stays apart from a lane
        // scrolled under it.
        let top_seam_y = lane.min.y + ARRANGER_LANE_SEAM_W * 0.5;
        painter.hline(
            lane.x_range(),
            seam_y(top_seam_y, ARRANGER_LANE_SEAM_W, painter.pixels_per_point()),
            Stroke::new(ARRANGER_LANE_SEAM_W, grid_seam_color()),
        );

        let curve = self.automation_lane_curve();
        let moves = curve.map_or(&[][..], |(track_idx, param)| {
            self.tracks[track_idx].automation.moves(param)
        });
        self.draw_automation_lane_header(painter, column, moves);

        if let Some((start, end)) = self.automation_span() {
            self.draw_lane_span(painter, content, start, end);
        }
        match (self.automation_lane_hint(), curve) {
            (Some(hint), _) => {
                painter.text(
                    content.center(),
                    Align2::CENTER_CENTER,
                    hint,
                    FontId::proportional(LABEL_FONT_SIZE),
                    theme::fg_dim(),
                );
            }
            (None, Some((_, param))) => {
                let (first, last) = self.lane_ticks(content);
                let shown = moves_in_lane(moves, 0, first as i32, last as i32);
                self.draw_lane_curve(
                    painter,
                    content,
                    LaneCurve::Param(param),
                    &shown,
                    [f32::NEG_INFINITY, f32::INFINITY],
                );
            }
            (None, None) => {}
        }
        self.draw_cursor_line(painter, lane.y_range());
        self.draw_playhead(painter, lane.y_range());
    }

    /// Why the lane has no curve to draw (`730` decision 29), or `None` when
    /// it has one. Moves show with their plugin missing too, so the curve is
    /// asked for first.
    fn automation_lane_hint(&self) -> Option<&'static str> {
        let Some(track_idx) = self.knobs_track() else {
            return Some(NO_TRACK_HINT);
        };
        let knob = self.render.automation_knob;
        if self.knob_is_automated(knob) {
            return None;
        }
        self.knob_panel_hint(track_idx)
            .or(Some(if self.knob_plugin_param(knob).is_some() {
                NO_MOVES_HINT
            } else {
                UNASSIGNED_HINT
            }))
    }

    /// The arranger's grid lines across the lane (`y`), as the track lanes
    /// have them.
    fn draw_automation_lane_grid(&self, painter: &Painter, y: Rangef) {
        let tiers = self.grid_tiers();
        for (tick, x) in self.visible_grid_lines(tiers) {
            let strength = tiers.line_strength(tiers.role_at(tick), true);
            let color = grid_seam_color().gamma_multiply(strength);
            painter.vline(x, y, Stroke::new(1.0_f32, color));
        }
    }

    /// The lane's header in `column`: the knob's name after the track's
    /// colour bar, the track's name under it, and at the right the value in
    /// force of `moves` at the playhead, which stands on the cursor while
    /// stopped.
    fn draw_automation_lane_header(
        &self,
        painter: &Painter,
        column: Rect,
        moves: &[AutomationMove],
    ) {
        let Some(track_idx) = self.knobs_track() else {
            return;
        };
        let (left, right) = self.track_header_x_span();
        let row = |top: f32| Rect::from_x_y_ranges(left..=right, top..=top + HEADER_ROW_H);
        let (swatch, name) = name_row_split(row(column.center().y - HEADER_ROW_H));
        let (_, track) = name_row_split(row(column.center().y));

        painter.rect_filled(
            swatch.round_to_pixels(painter.pixels_per_point()),
            CornerRadius::same(1),
            self.track_color(track_idx),
        );
        let value = move_in_force(moves, self.playback_tick()).map(|(_, value)| value);
        let value_w = value.map_or(0.0, |value| {
            let shown = painter.text(
                pos2(right, name.center().y),
                Align2::RIGHT_CENTER,
                percent_label(value),
                FontId::proportional(LABEL_FONT_SIZE),
                theme::fg_dim(),
            );
            shown.width() + VALUE_GAP
        });

        let knob = self.render.automation_knob;
        let knob_name = match self.knob_name(knob) {
            Some(name) => name.to_owned(),
            None => format!("Knob {}", knob + 1),
        };
        draw_truncated(
            painter,
            pos2(name.min.x, name.center().y),
            LayoutJob::simple_singleline(
                knob_name,
                FontId::proportional(TRACK_NAME_FONT_SIZE),
                track_name_color(),
            ),
            (name.width() - value_w).max(0.0),
        );
        let track_name = match &self.tracks[track_idx].name {
            Some(name) => name.clone(),
            None => format!("Track {}", track_number_label(track_idx)),
        };
        draw_truncated(
            painter,
            pos2(track.min.x, track.center().y),
            LayoutJob::simple_singleline(
                track_name,
                FontId::proportional(LABEL_FONT_SIZE),
                theme::fg_dim(),
            ),
            track.width(),
        );
    }
}

/// A normalized value as the header shows it: whole percent of the
/// parameter's range.
fn percent_label(value: f64) -> String {
    format!("{:.0}%", value * 100.0)
}

#[cfg(test)]
mod tests {
    use super::percent_label;

    #[test]
    fn a_value_reads_as_whole_percent() {
        assert_eq!(percent_label(0.0), "0%");
        assert_eq!(percent_label(0.634), "63%");
        assert_eq!(percent_label(1.0), "100%");
    }
}
