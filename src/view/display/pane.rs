//! The panes the lane area is split into: the arranger and the clip view
//! (piano roll), with the knob panel in a column of its own left of the clip
//! view, and the clip panel state that picks the split. Each visible
//! pane owns a rect, and the coordinate helpers on `Display`
//! (`pixels_per_tick`, `content_origin_x`, `track_area_top`, …) answer for
//! the **active** pane — the one being drawn, or hit-tested, or focused (see
//! `Display::active_pane`). Pure layout here, unit-tested; see
//! `archive/210-docked-clip-panel.md`.

use egui::{Pos2, Rect};

pub(crate) use crate::core::view_state::Pane;

/// One flag of the arranger's marker strip, by what it marks.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum StripFlag {
    /// The numbered marker (`archive/600-markers.md`).
    Marker(u8),
    /// The tempo section marker at this tick (`archive/740-tempo-sections.md`).
    Section(i32),
}

/// Which view-local surface has the keyboard, on top of the pane focus
/// (`ViewState`): the focused pane itself, the arranger's track-header
/// column, the clip view's wheel lane, or the browser panel. One owner, so
/// focusing one takes the keyboard from the other. See
/// `020-views-and-state.md` § Views.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum KeyFocus {
    /// The focused pane — the arranger lanes or the clip view.
    #[default]
    Pane,
    /// The arranger's track-header column (a click on a header's empty
    /// area). Only effective in `Arranger`.
    TrackHeaders,
    /// The browser panel. Only while it is visible.
    Browser,
    /// The piano roll's pitch-bend or mod-wheel lane (a press in it), so
    /// `Delete` returns its span to rest rather than deleting notes. Only
    /// effective in the clip view with a wheel lane shown
    /// (`archive/380-wheel-lane.md` decision 14).
    WheelLane,
    /// The knob panel, with the selected knob (a click or right-click on
    /// it), so `Delete` removes that knob's mapping. Only effective while
    /// the panel shows knobs, clip open or not (`archive/400-parameter-knobs.md`
    /// decision 14).
    KnobPanel(usize),
    /// The arranger's marker strip, with the selected flag (a press on it or
    /// on the strip's `MARKERS` label), so `Delete` removes its marker, `⌘R`
    /// names a numbered one and `←`/`→` select its neighbours
    /// (`archive/600-markers.md` decision 7, `archive/740-tempo-sections.md` decision 3).
    /// Only effective in `Arranger` while that marker is there.
    Markers(StripFlag),
    /// The arranger's automation lane (a press in it), so `Delete` removes
    /// the moves in its marked stretch rather than clips. Only effective in
    /// `Arranger` while the lane shows (`archive/730-track-automation.md` decision
    /// 31).
    AutomationLane,
}

/// The clip panel's height: the whole lane area, or a band docked below the
/// arranger. `⌘⌥E` toggles it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum PanelSize {
    /// The clip view fills the lane area — the full-window clip view the app
    /// always had.
    Maximized,
    /// The clip view is a band below the arranger, both visible at once.
    Docked,
}

/// The clip panel: whether it is shown (`Shift+Tab`) and at which size
/// (`⌘⌥E`). View-local layout state, never shared — the sequencer only needs
/// the keyboard focus (`ViewState`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct ClipPanel {
    /// Shown or hidden. Follows `ClipEntered` / `ClipExited`, and `Shift+Tab`
    /// in a docked arranger with the focus. Shown at startup.
    pub(super) visible: bool,
    /// The size it shows at — kept while hidden, so `Shift+Tab` brings it back
    /// the size it was. Docked at startup.
    pub(super) size: PanelSize,
}

impl ClipPanel {
    /// The startup layout: shown and docked below the arranger, with the
    /// arranger keeping the keyboard (the user's default, 2026-09-24).
    pub(super) fn new() -> Self {
        ClipPanel {
            visible: true,
            size: PanelSize::Docked,
        }
    }

    /// The layout this panel state asks for.
    pub(super) fn layout(self) -> PaneLayout {
        match (self.visible, self.size) {
            (false, _) => PaneLayout::ArrangerOnly,
            (true, PanelSize::Maximized) => PaneLayout::ClipOnly,
            (true, PanelSize::Docked) => PaneLayout::Docked,
        }
    }

    /// Whether plain `Tab` only moves the keyboard to the other pane: both
    /// panes are on screen, so nothing needs showing or hiding. Hidden or
    /// maximized, the other pane is off screen and `Tab` does what
    /// `Shift+Tab` does.
    pub(super) fn tab_moves_focus_only(self) -> bool {
        self.layout() == PaneLayout::Docked
    }
}

/// Which panes the lane area shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum PaneLayout {
    /// The arranger fills the lane area.
    ArrangerOnly,
    /// The clip view fills the lane area.
    ClipOnly,
    /// The arranger above, the clip view docked below it.
    Docked,
}

/// Height of the arranger's automation lane (`archive/730-track-automation.md`
/// decision 25), its top seam included. Tuned by eye.
pub(super) const AUTOMATION_LANE_H: f32 = 56.0;

/// The share of the lane area the docked clip view takes.
const DOCKED_CLIP_FRACTION: f32 = 0.4;
/// The gap between the docked panes, where the split line is drawn.
pub(super) const PANE_GAP_Y: f32 = 6.0;

/// The rect of each visible pane, `None` for a hidden one.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct PaneRects {
    /// The arranger's rect, when shown, above its automation lane.
    pub(super) arranger: Option<Rect>,
    /// The automation lane docked under the arranger's tracks, as wide as
    /// the arranger, when both show. It is the arranger's in time, scroll
    /// and zoom ([`pane_at_y`](Self::pane_at_y)), but outside its rect, so
    /// nothing of the tracks reaches into it.
    pub(super) automation: Option<Rect>,
    /// The clip view's rect, when shown.
    pub(super) clip: Option<Rect>,
    /// The knob panel's column, left of the clip view and as tall: shown
    /// whenever the clip view is (`archive/390-knob-panel.md` decision 3). Not a
    /// pane, but a focus of its own, as the track-header column is
    /// (`KeyFocus::KnobPanel`).
    pub(super) knobs: Option<Rect>,
    /// Where the knobs are laid out: the top of [`knobs`](Self::knobs), as
    /// tall as the column is docked. Maximized, the knobs keep their docked
    /// spacing at the top of the taller column rather than spreading down
    /// it.
    pub(super) knob_grid: Option<Rect>,
}

impl PaneRects {
    /// `pane`'s rect, `None` when it is hidden.
    pub(super) fn get(self, pane: Pane) -> Option<Rect> {
        match pane {
            Pane::Arranger => self.arranger,
            Pane::Clip => self.clip,
        }
    }

    /// The visible pane holding `pos`: [`pane_at_y`](Self::pane_at_y), but
    /// `None` over the knob panel's column, which shares the clip view's
    /// height.
    pub(super) fn pane_at(self, pos: Pos2) -> Option<Pane> {
        if self.knobs.is_some_and(|knobs| knobs.contains(pos)) {
            return None;
        }
        self.pane_at_y(pos.y)
    }

    /// The bottom of the arranger's part of the lane area: the automation
    /// lane's while it shows, which belongs to the arranger in time.
    pub(super) fn arranger_bottom(self) -> Option<f32> {
        self.automation.or(self.arranger).map(|rect| rect.max.y)
    }

    /// The visible pane holding screen y `y`. A y in the gap between docked
    /// panes counts as the pane below, one in the automation lane as the
    /// arranger; outside every pane (the header, the
    /// status bar), `None`.
    pub(super) fn pane_at_y(self, y: f32) -> Option<Pane> {
        if let (Some(arranger), Some(bottom)) = (self.arranger, self.arranger_bottom())
            && y >= arranger.min.y
            && y < bottom
        {
            return Some(Pane::Arranger);
        }
        let clip = self.clip?;
        let top = self.arranger_bottom().unwrap_or(clip.min.y);
        (y >= top && y <= clip.max.y).then_some(Pane::Clip)
    }
}

/// Splits `lane_area` into pane rects for `layout`, the knob panel taking
/// the `knob_column_w` left of the clip view — the arranger's track-header
/// reservation, so the panel lines up under the headers — and, with
/// `automation_lane` shown, the automation lane the bottom of the arranger,
/// as long as the arranger keeps the height it gives above it (its strips
/// and a track lane); otherwise none, the toggle left on.
pub(super) fn pane_rects(
    lane_area: Rect,
    layout: PaneLayout,
    knob_column_w: f32,
    automation_lane: Option<f32>,
) -> PaneRects {
    let (arranger, clip_band) = match layout {
        PaneLayout::ArrangerOnly => (Some(lane_area), None),
        PaneLayout::ClipOnly => (None, Some(lane_area)),
        PaneLayout::Docked => {
            let clip_h = docked_clip_h(lane_area);
            let clip_top = lane_area.max.y - clip_h;
            let mut arranger = lane_area;
            arranger.max.y = clip_top - PANE_GAP_Y;
            let mut clip = lane_area;
            clip.min.y = clip_top;
            (Some(arranger), Some(clip))
        }
    };
    // Never at the cost of the tracks: the arranger keeps `keep` above it.
    let automation = arranger
        .zip(automation_lane)
        .filter(|(arranger, keep)| arranger.height() - AUTOMATION_LANE_H >= *keep)
        .map(|(mut lane, _)| {
            lane.min.y = lane.max.y - AUTOMATION_LANE_H;
            lane
        });
    let arranger = arranger.map(|mut arranger| {
        arranger.max.y = automation.map_or(arranger.max.y, |lane| lane.min.y);
        arranger
    });
    let split = clip_band.map(|band| {
        let knobs_right = (band.min.x + knob_column_w).min(band.max.x);
        let mut knobs = band;
        knobs.max.x = knobs_right;
        let mut clip = band;
        clip.min.x = knobs_right;
        (clip, knobs)
    });
    let knobs = split.map(|(_, knobs)| knobs);
    PaneRects {
        arranger,
        automation,
        clip: split.map(|(clip, _)| clip),
        knobs,
        knob_grid: knobs.map(|mut grid| {
            grid.max.y = grid.max.y.min(grid.min.y + docked_clip_h(lane_area));
            grid
        }),
    }
}

/// The docked clip view's height in `lane_area`.
fn docked_clip_h(lane_area: Rect) -> f32 {
    (lane_area.height() * DOCKED_CLIP_FRACTION).round()
}

/// A frozen per-frame value (`RenderState::clip_frame_*`) as `pane` may
/// use it: the snapshots are the clip pane's — taken in its own coordinates,
/// the lead clip's region and cursor in its event ticks — so the arranger
/// never gets one, even while it is drawn in the same frame beside the docked
/// clip view. The region snapshot once leaked into the arranger, which then
/// drew the lead clip's region in place of the loop region.
pub(super) fn clip_pane_frame_value<T>(pane: Pane, snapshot: Option<T>) -> Option<T> {
    snapshot.filter(|_| pane == Pane::Clip)
}

/// Maps the arrangement tick `tick` into a clip's event-tick space — the
/// clip spanning `clip_span` (arrangement ticks, end exclusive) and looping
/// its region `region` (event ticks) across it. `None` when `tick` is outside
/// the span or the region is empty. The view-side twin of
/// `Clip::event_tick_from_arrangement_tick`, for the clip view's playhead.
pub(super) fn clip_event_tick_at(
    tick: i32,
    clip_span: (i32, i32),
    region: (i32, i32),
) -> Option<i32> {
    let (clip_start, clip_end) = clip_span;
    let (region_start, region_end) = region;
    let region_len = region_end - region_start;
    if !(clip_start..clip_end).contains(&tick) || region_len <= 0 {
        return None;
    }
    Some(region_start + (tick - clip_start).rem_euclid(region_len))
}

/// Maps the clip view's span `span` (event ticks, end exclusive) onto the
/// arrangement — the clip spanning `clip_span` (arrangement ticks) and
/// looping its region `region` (event ticks) across it — for `⌘L` in the
/// clip view. The span is cut to the region and placed on its first pass
/// (the capture's punch-in mapping, `Sequencer::capture_framing`), then cut
/// to the clip's end. `None` when nothing of it is heard: outside the
/// region, or a clip shorter than the span's offset into it.
pub(super) fn clip_span_in_arrangement(
    span: (i32, i32),
    clip_span: (i32, i32),
    region: (i32, i32),
) -> Option<(i32, i32)> {
    let (clip_start, clip_end) = clip_span;
    let (region_start, region_end) = region;
    let offset = clip_start - region_start;
    let start = span.0.max(region_start) + offset;
    let end = (span.1.min(region_end) + offset).min(clip_end);
    (start < end).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2};

    use super::{
        AUTOMATION_LANE_H, ClipPanel, PANE_GAP_Y, Pane, PaneLayout, PanelSize, clip_event_tick_at,
        clip_pane_frame_value, clip_span_in_arrangement, pane_rects,
    };

    /// `⌘L` in the clip view: the span lands where its notes are heard,
    /// on the clip's first pass, off-grid ends kept as they are.
    #[test]
    fn clip_span_maps_onto_the_clips_first_pass() {
        // Clip at bar 5 (7680), its window event ticks 960..4800.
        let clip_span = (7680, 7680 + 7680);
        let region = (960, 4800);
        assert_eq!(
            clip_span_in_arrangement((1920, 2900), clip_span, region),
            Some((8640, 9620))
        );
    }

    /// A span reaching outside the window is cut to it; one wholly outside,
    /// or past a clip trimmed shorter than its window, maps to nothing.
    #[test]
    fn clip_span_is_cut_to_the_window_and_the_clip() {
        let region = (960, 4800);
        assert_eq!(
            clip_span_in_arrangement((0, 6000), (7680, 15360), region),
            Some((7680, 11520))
        );
        assert_eq!(
            clip_span_in_arrangement((4800, 6000), (7680, 15360), region),
            None
        );
        // The clip only 960 ticks long: the span's end is cut to it, and a
        // span starting past it maps to nothing.
        assert_eq!(
            clip_span_in_arrangement((960, 3840), (7680, 8640), region),
            Some((7680, 8640))
        );
        assert_eq!(
            clip_span_in_arrangement((1920, 3840), (7680, 8640), region),
            None
        );
    }

    /// Regression: docked, the arranger drew the lead clip's region (its
    /// event-tick snapshot) as the loop region, so `⌘L` seemed to leave the
    /// loop where it was.
    #[test]
    fn only_the_clip_pane_gets_the_frozen_frame_values() {
        let snapshot = Some((0, 3840));
        assert_eq!(clip_pane_frame_value(Pane::Clip, snapshot), snapshot);
        assert_eq!(clip_pane_frame_value(Pane::Arranger, snapshot), None);
        assert_eq!(clip_pane_frame_value::<i32>(Pane::Clip, None), None);
    }

    #[test]
    fn tab_moves_focus_only_while_both_panes_show() {
        let panel = |visible, size| ClipPanel { visible, size };
        assert!(panel(true, PanelSize::Docked).tab_moves_focus_only());
        assert!(!panel(true, PanelSize::Maximized).tab_moves_focus_only());
        assert!(!panel(false, PanelSize::Docked).tab_moves_focus_only());
        assert!(!panel(false, PanelSize::Maximized).tab_moves_focus_only());
    }

    #[test]
    fn docked_splits_the_lane_area_with_the_clip_view_below() {
        let rects = pane_rects(lane_area(), PaneLayout::Docked, KNOBS_W, None);
        let arranger = rects.get(Pane::Arranger).unwrap();
        let clip = rects.get(Pane::Clip).unwrap();
        let knobs = rects.knobs.unwrap();

        assert_eq!(arranger.min, lane_area().min);
        assert_eq!(clip.max, lane_area().max);
        assert_eq!(clip.height(), (lane_area().height() * 0.4).round());
        assert_eq!(clip.min.y - arranger.max.y, PANE_GAP_Y);
        // The knob panel takes the header column's width under the
        // arranger; the clip view moves right by it.
        assert_eq!((arranger.width(), clip.width()), (1300.0, 1300.0 - KNOBS_W));
        assert_eq!((knobs.min.x, knobs.max.x), (0.0, KNOBS_W));
        assert_eq!(knobs.y_range(), clip.y_range());
        assert_eq!(clip.min.x, knobs.max.x);
    }

    #[test]
    fn pane_at_y_picks_the_pane_and_gives_the_gap_to_the_one_below() {
        let rects = pane_rects(lane_area(), PaneLayout::Docked, KNOBS_W, None);
        let arranger = rects.get(Pane::Arranger).unwrap();
        let clip = rects.get(Pane::Clip).unwrap();

        assert_eq!(rects.pane_at_y(arranger.min.y), Some(Pane::Arranger));
        assert_eq!(rects.pane_at_y(arranger.max.y + 1.0), Some(Pane::Clip));
        assert_eq!(rects.pane_at_y(clip.center().y), Some(Pane::Clip));
        assert_eq!(rects.pane_at_y(10.0), None, "the header");
        assert_eq!(rects.pane_at_y(clip.max.y + 5.0), None, "the status bar");

        let single = pane_rects(lane_area(), PaneLayout::ClipOnly, KNOBS_W, None);
        assert_eq!(single.pane_at_y(100.0), Some(Pane::Clip));
        // Beside the clip view, the knob panel's column is no pane.
        assert_eq!(single.pane_at(pos2(KNOBS_W + 1.0, 100.0)), Some(Pane::Clip));
        assert_eq!(single.pane_at(pos2(KNOBS_W - 1.0, 100.0)), None);
        assert_eq!(
            rects.pane_at(pos2(10.0, arranger.min.y)),
            Some(Pane::Arranger)
        );
    }

    #[test]
    fn the_app_starts_with_the_panel_docked() {
        assert_eq!(ClipPanel::new().layout(), PaneLayout::Docked);
    }

    #[test]
    fn the_panel_keeps_its_size_while_hidden() {
        let mut panel = ClipPanel::new();
        panel.size = PanelSize::Maximized;
        assert_eq!(panel.layout(), PaneLayout::ClipOnly);
        panel.visible = false;
        assert_eq!(panel.layout(), PaneLayout::ArrangerOnly);
        panel.visible = true;
        assert_eq!(panel.layout(), PaneLayout::ClipOnly);
        panel.size = PanelSize::Docked;
        assert_eq!(panel.layout(), PaneLayout::Docked);
    }

    #[test]
    fn the_playhead_maps_into_the_clip_only_inside_its_span() {
        // A clip at 1000..3000 whose region is 200..1200 (looped twice).
        let span = (1000, 3000);
        let region = (200, 1200);
        assert_eq!(clip_event_tick_at(1000, span, region), Some(200));
        assert_eq!(clip_event_tick_at(1500, span, region), Some(700));
        // The second pass wraps back onto the region start.
        assert_eq!(clip_event_tick_at(2000, span, region), Some(200));
        assert_eq!(clip_event_tick_at(2999, span, region), Some(1199));
        // Outside the span: no playhead in the clip view.
        assert_eq!(clip_event_tick_at(999, span, region), None);
        assert_eq!(clip_event_tick_at(3000, span, region), None);
        // A degenerate region never divides by zero.
        assert_eq!(clip_event_tick_at(1500, span, (200, 200)), None);
    }

    fn lane_area() -> Rect {
        Rect::from_min_max(pos2(0.0, 46.0), pos2(1300.0, 800.0))
    }

    /// The knob panel's column under the track headers.
    const KNOBS_W: f32 = 168.0;
    /// What the arranger keeps above a shown automation lane in these tests.
    const KEEP: f32 = 100.0;

    #[test]
    fn a_single_pane_takes_the_whole_lane_area_beside_the_knobs() {
        let arranger = pane_rects(lane_area(), PaneLayout::ArrangerOnly, KNOBS_W, None);
        assert_eq!(arranger.get(Pane::Arranger), Some(lane_area()));
        assert_eq!(arranger.get(Pane::Clip), None);
        assert_eq!(arranger.knobs, None, "hidden with the clip view");

        let clip = pane_rects(lane_area(), PaneLayout::ClipOnly, KNOBS_W, None);
        let mut beside = lane_area();
        beside.min.x = KNOBS_W;
        assert_eq!(clip.get(Pane::Clip), Some(beside));
        assert_eq!(clip.get(Pane::Arranger), None);
        assert_eq!(clip.knobs.unwrap().y_range(), lane_area().y_range());
        assert_eq!(clip.knobs.unwrap().width(), KNOBS_W);
    }

    /// Maximized, the knobs keep their docked spacing at the top of the
    /// column instead of spreading down the whole lane area.
    #[test]
    fn the_knob_grid_is_as_tall_as_docked_in_every_layout() {
        let docked = pane_rects(lane_area(), PaneLayout::Docked, KNOBS_W, None);
        assert_eq!(docked.knob_grid, docked.knobs);

        let maximized = pane_rects(lane_area(), PaneLayout::ClipOnly, KNOBS_W, None);
        let grid = maximized.knob_grid.unwrap();
        let knobs = maximized.knobs.unwrap();
        assert_eq!(grid.min, knobs.min);
        assert_eq!(grid.width(), knobs.width());
        assert_eq!(grid.height(), docked.knobs.unwrap().height());

        let arranger = pane_rects(lane_area(), PaneLayout::ArrangerOnly, KNOBS_W, None);
        assert_eq!(arranger.knob_grid, None);
    }

    /// The automation lane takes its height from the bottom of the arranger
    /// and nothing else moves; hidden, the layout is as without it.
    #[test]
    fn the_automation_lane_is_docked_under_the_arrangers_tracks() {
        for layout in [PaneLayout::Docked, PaneLayout::ArrangerOnly] {
            let without = pane_rects(lane_area(), layout, KNOBS_W, None);
            let with = pane_rects(lane_area(), layout, KNOBS_W, Some(KEEP));
            let (full, arranger) = (without.arranger.unwrap(), with.arranger.unwrap());
            let lane = with.automation.unwrap();

            assert_eq!(without.automation, None);
            assert_eq!(lane.height(), AUTOMATION_LANE_H);
            assert_eq!(arranger.union(lane), full);
            assert_eq!(arranger.max.y, lane.min.y);
            assert_eq!((with.clip, with.knobs), (without.clip, without.knobs));

            // In time it is the arranger's: a scroll or a zoom over it.
            assert_eq!(with.pane_at(lane.center()), Some(Pane::Arranger));
        }
        let docked = pane_rects(lane_area(), PaneLayout::Docked, KNOBS_W, Some(KEEP));
        let gap_y = docked.automation.unwrap().max.y + 1.0;
        assert_eq!(docked.pane_at_y(gap_y), Some(Pane::Clip));
    }

    /// Where the arranger hasn't the room to keep its tracks under it, the
    /// lane stays out and the arranger keeps its whole height.
    #[test]
    fn the_automation_lane_never_takes_the_tracks_room() {
        let without = pane_rects(lane_area(), PaneLayout::Docked, KNOBS_W, None);
        let arranger_h = without.arranger.unwrap().height();

        let fits = arranger_h - AUTOMATION_LANE_H;
        let just = pane_rects(lane_area(), PaneLayout::Docked, KNOBS_W, Some(fits));
        assert_eq!(just.arranger.unwrap().height(), fits);

        let short = pane_rects(lane_area(), PaneLayout::Docked, KNOBS_W, Some(fits + 1.0));
        assert_eq!(short.automation, None);
        assert_eq!(short.arranger, without.arranger);
    }

    /// With the clip view maximized there is no arranger to dock it under.
    #[test]
    fn a_maximized_clip_view_hides_the_automation_lane() {
        let rects = pane_rects(lane_area(), PaneLayout::ClipOnly, KNOBS_W, Some(KEEP));
        assert_eq!(rects.automation, None);
    }
}
