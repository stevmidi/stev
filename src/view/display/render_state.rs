//! The per-frame render state — the drawable canvas rect, the clip/event shape
//! lists reconciled against `UiEvent`s, the arranger horizontal scroll and its
//! cursor-follow tracking, and the frozen per-frame snapshots that keep a
//! clip-view draw pass internally coherent.
//!
//! Grouped out of [`Display`](super::Display) as `Display::render`; every method
//! that drives it (the shape reconcilers, `sync_arranger_scroll`, the
//! `render_*` frozen-value accessors) stays on `Display` and reaches in through
//! `self.render`. See `030-ui-design.md`.

use std::mem::take;

use egui::Rect;

use super::clip_lane::ClipLane;
use super::clip_shape::ClipShape;
use super::event_shape::EventShape;
use super::grid::PaneGrid;
use super::kept_clip_views::KeptClipViews;
use super::pane::{ClipPanel, Pane};
use super::status_message::StatusMessage;
use crate::metadata::clip_view::ControllerMoves;
use crate::models::clip::PitchSpan;

/// The render state, grouped out of [`Display`](super::Display). `canvas_rect`
/// and the shape lists are rebuilt each frame / on `UiEvent`s; `arranger_scroll_x`
/// and the `arranger_follow_*` pair drive cursor-follow paging; the
/// `clip_frame_*` fields freeze a coherent snapshot for one draw pass.
pub(super) struct RenderState {
    /// The full drawable rect this frame.
    pub(super) canvas_rect: Rect,
    /// Arranger clip rectangles, reconciled against `UiEvent`s.
    pub(super) clip_shapes: Vec<ClipShape>,
    /// Piano-roll note bars, reconciled against `UiEvent`s.
    pub(super) event_shapes: Vec<EventShape>,
    /// The lead clip's controller moves, for the controller lanes — replaced with the
    /// event shapes, from the same snapshot.
    pub(super) controller_moves: ControllerMoves,
    /// The lead clip's whole extent in event ticks, from the same snapshot:
    /// what `⌘A` marks in a controller lane (`archive/380-wheel-lane.md` decision 17).
    pub(super) lead_clip_extent: (i32, i32),
    /// The lane the piano roll shows under its notes. View state: not saved,
    /// kept when the lead clip changes, switched only by the gutter labels,
    /// the knob labels and `Action::CycleClipLane` (`archive/380-wheel-lane.md`,
    /// `archive/390-knob-panel.md` decision 11).
    pub(super) clip_lane: ClipLane,
    /// Arranger horizontal scroll offset, in pixels. Written only by the
    /// arranger's scroll code (`sync_arranger_scroll`, `scroll_arranger_by`,
    /// the arranger zoom) — see `archive/210-docked-clip-panel.md`.
    pub(super) arranger_scroll_x: f32,
    /// The furthest tick a drag's preview reached in the arranger
    /// (`drag_preview_end`), kept past the release so the scroll clamp
    /// doesn't pull the view back before the drop lands, or off a marker
    /// dropped past the content (`archive/720-drag-autoscroll.md` decision 11).
    /// Dropped once the content alone holds the view again
    /// (`sync_arranger_scroll`, `kept_drag_end`). `None` with nothing kept.
    pub(super) arranger_drag_end: Option<i32>,
    /// Arranger vertical scroll offset of the track lanes, in pixels (`0.0` =
    /// track 1 at the top). Only moves once the lanes stop fitting
    /// (`ARRANGER_MIN_LANE_H`); written by the wheel
    /// (`scroll_arranger_lanes_by`) and by a track selection walking out of
    /// view (`reveal_selected_track`), clamped again by `arranger_layout` on
    /// every read so a resize or a shorter project can't strand it.
    pub(super) arranger_scroll_y: f32,
    /// The clip view's horizontal scroll offset, in pixels. Written only by the clip view's scroll
    /// code, as `arranger_scroll_x` is by the arranger's.
    pub(super) clip_scroll_x: f32,
    /// The pane the coordinate helpers answer for while set — a draw pass or
    /// hit-test scoped by `Display::in_pane`. `None` means the focused pane
    /// (`Display::active_pane`).
    pub(super) pane_override: Option<Pane>,
    /// The clip panel: shown or hidden, maximized or docked. See
    /// `archive/210-docked-clip-panel.md`.
    pub(super) clip_panel: ClipPanel,
    /// Whether the arranger's automation lane shows. Hidden at launch, never
    /// saved, changed only by `Action::ToggleAutomationLane`
    /// (`archive/730-track-automation.md` decision 28).
    pub(super) automation_lane: bool,
    /// The knob (`0..KNOB_COUNT`) whose automation the lane shows: the one
    /// last selected in the knob panel, kept once the panel gives the
    /// keyboard back. By position, so it follows the selected track.
    pub(super) automation_knob: usize,
    /// Arranger horizontal zoom, in pixels per beat. `None` until the first
    /// arranger frame latches the default (`BARS_IN_VIEWPORT` across the
    /// content width); fixed under window resize from then on. View-local
    /// like `arranger_scroll_x`, kept across project loads and clip visits;
    /// back to `None` for a new project, so it starts at the launch zoom. See
    /// `archive/190-arranger-zoom.md`.
    pub(super) arranger_px_per_beat: Option<f32>,
    /// Arranger framings `Z` (zoom to fit) replaced, newest last, for `X` to
    /// step back through. Cleared on project load. See `ZoomHistory`.
    pub(super) arranger_zoom_history: ZoomHistory,
    /// `Clip` horizontal zoom, in pixels per beat. Unlike
    /// `arranger_px_per_beat`, `None` is a real, lasting state — **home**:
    /// the home framing (`clip_home_span`) fills the content width
    /// (`clip_home_px_per_beat`). The home framing is frozen when the clip
    /// is opened, so an edit that changes the clip's length never re-fits
    /// the view. `Some` once the user zooms in, and
    /// back to `None` when a zoom lands on that scale again; zooming out goes
    /// on past it to all the clip holds (`clip_whole_px_per_beat`). Kept per
    /// clip when one is left (`kept_clip_views`). See
    /// `archive/200-clip-view-zoom.md`.
    pub(super) clip_px_per_beat: Option<f32>,
    /// The clip views' counterpart of `arranger_zoom_history`: the framings
    /// clip-view `Z` replaced, for `X`. Cleared with the zoom itself
    /// (`reset_clip_zoom`: clip entry/exit, project load, zooming out to fit)
    /// and by any manual zoom.
    pub(super) clip_zoom_history: ZoomHistory,
    /// The arranger's grid density (`⌘1`/`⌘2`) and snap (`⌘4`). View-local
    /// and never saved: `Narrow` with snap on at each launch, kept across
    /// project loads (`archive/710-grid-density-and-snap.md` decisions 5, 7 and 14).
    pub(super) arranger_grid: PaneGrid,
    /// The clip view's grid choices, as `arranger_grid`.
    pub(super) clip_grid: PaneGrid,
    /// The clip view's home framing, in event ticks: the lead clip's window
    /// and a bar each side (`opening_span`) when it was opened
    /// or last cropped (`frame_clip_home`), held through edits so editing edges never moves
    /// the view — only the shading changes. `None` outside a clip view.
    /// `220-capture-without-pending-view.md`.
    pub(super) clip_home_span: Option<(i32, i32)>,
    /// The lead clip's whole reach (window, notes kept outside it, headroom)
    /// taken with the home framing and held as long: what the view can
    /// always zoom out to and scroll over, whatever an edit removes.
    pub(super) clip_home_reach: Option<(i32, i32)>,
    /// How far a note drag's auto-scroll has carried the clip view, in event
    /// ticks (`archive/720-drag-autoscroll.md` decision 9): a note can go anywhere in
    /// time, so the scroll range (`clip_scroll_span`) widens to let the view
    /// follow it, and stays wide after the release, so the view stays where
    /// the drag left it. `None` until a drag scrolls; dropped with the home
    /// framing.
    pub(super) clip_drag_span: Option<(i32, i32)>,
    /// The clip view's vertical home framing: where the lead clip's notes
    /// lay when it was opened or last cropped (`latch_clip_home_notes`), so
    /// no other edit moves the view. `None` outside a clip view.
    pub(super) clip_home_notes: Option<PitchSpan>,
    /// The piano roll's vertical scroll: the view's centre in row units
    /// (`NoteAreaGeom::framed`), so the centre pitch holds when a resize
    /// changes the row height. `None` at home — on
    /// `clip_home_notes`. Written by the user's scroll and key-column drag,
    /// and by a capture landing out of view (`scroll_to_take`).
    pub(super) clip_centre_row: Option<f32>,
    /// The piano roll's row height set by the user: the key-column zoom drag,
    /// or `X` fitting the notes (`zoom_clip_back`). `None` = the default
    /// (`DEFAULT_ROW_H`). Never set as a side effect; kept through pane-size
    /// changes (held to the zoom's range), captures and crops.
    pub(super) clip_row_h: Option<f32>,
    /// The zoom, row height and vertical scroll of the clips that aren't
    /// open, for when they are again (`archive/750-clip-view-state.md`).
    pub(super) kept_clip_views: KeptClipViews,
    /// The clip view's scale last frame, in pixels per tick, so a scale
    /// change the user didn't make (a window resize at the home framing)
    /// keeps the same tick at the left edge (`sync_clip_scroll`).
    pub(super) clip_last_ppt: Option<f32>,
    /// Region bounds captured for this frame's clip-pane render.
    pub(super) clip_frame_region_bounds: Option<(i32, i32)>,
    /// Transport running flag captured for this frame's clip-pane render,
    /// read just before `clip_frame_playback_tick`. The transport moves
    /// the playhead before it sets `running`, so this order keeps the pair
    /// consistent; reading `running` live later in the frame drew the
    /// stopped position for a frame when playback started in between.
    pub(super) clip_frame_running: Option<bool>,
    /// Playback tick captured for this frame's clip-pane render.
    pub(super) clip_frame_playback_tick: Option<i32>,
    /// Cursor tick captured for this frame's clip-pane render.
    pub(super) clip_frame_cursor_tick: Option<i32>,
    /// Scroll offset captured for this frame's clip-pane render.
    pub(super) clip_frame_scroll_x: Option<f32>,
    /// Set by a trackpad/wheel horizontal scroll in the arranger; suspends
    /// `sync_arranger_scroll`'s cursor-follow paging so the view holds where
    /// the user scrolled it, until the transport cursor next moves. Reset on
    /// leaving the arranger. See `030-ui-design.md`.
    pub(super) arranger_follow_suspended: bool,
    /// Cursor tick `sync_arranger_scroll` observed last frame, used to detect a
    /// cursor move and re-enable follow. `None` while outside the arranger.
    pub(super) arranger_follow_last_cursor_tick: Option<i32>,
    /// Transport running state last frame, to detect the first playing frame.
    pub(super) was_running_last_frame: bool,
    /// The footer's passing message (`UiEvent::Status`), until it has faded.
    pub(super) status: Option<StatusMessage>,
}

impl RenderState {
    /// An empty render state: no canvas yet (`Rect::NOTHING`, *not*
    /// `Rect::default()` — the zero rect would be a valid draw target), no
    /// shapes, no scroll.
    pub(super) fn new() -> Self {
        RenderState {
            canvas_rect: Rect::NOTHING,
            clip_shapes: Vec::new(),
            event_shapes: Vec::new(),
            controller_moves: ControllerMoves::default(),
            lead_clip_extent: (0, 0),
            clip_lane: ClipLane::default(),
            arranger_scroll_x: 0.,
            arranger_drag_end: None,
            arranger_scroll_y: 0.,
            clip_scroll_x: 0.,
            pane_override: None,
            clip_panel: ClipPanel::new(),
            automation_lane: false,
            automation_knob: 0,
            arranger_px_per_beat: None,
            arranger_zoom_history: ZoomHistory::default(),
            clip_px_per_beat: None,
            clip_zoom_history: ZoomHistory::default(),
            arranger_grid: PaneGrid::default(),
            clip_grid: PaneGrid::default(),
            clip_home_span: None,
            clip_home_reach: None,
            clip_drag_span: None,
            clip_home_notes: None,
            clip_centre_row: None,
            clip_row_h: None,
            kept_clip_views: KeptClipViews::default(),
            clip_last_ppt: None,
            clip_frame_region_bounds: None,
            clip_frame_running: None,
            clip_frame_playback_tick: None,
            clip_frame_cursor_tick: None,
            clip_frame_scroll_x: None,
            arranger_follow_suspended: false,
            arranger_follow_last_cursor_tick: None,
            was_running_last_frame: false,
            status: None,
        }
    }

    /// Takes everything the clip view is framed by, for
    /// [`restore_clip_framing`](Self::restore_clip_framing) to put back.
    /// The caller frames what is shown meanwhile.
    pub(super) fn take_clip_framing(&mut self) -> ClipFraming {
        ClipFraming {
            px_per_beat: self.clip_px_per_beat,
            scroll_x: self.clip_scroll_x,
            last_ppt: self.clip_last_ppt,
            home_span: self.clip_home_span,
            home_reach: self.clip_home_reach,
            drag_span: self.clip_drag_span,
            home_notes: self.clip_home_notes,
            centre_row: self.clip_centre_row,
            row_h: self.clip_row_h,
            zoom_history: take(&mut self.clip_zoom_history),
        }
    }

    /// Puts back a framing [`take_clip_framing`](Self::take_clip_framing)
    /// took, home and `Z` history included.
    pub(super) fn restore_clip_framing(&mut self, framing: ClipFraming) {
        // Destructured, so a field added to `ClipFraming` can't be missed here.
        let ClipFraming {
            px_per_beat,
            scroll_x,
            last_ppt,
            home_span,
            home_reach,
            drag_span,
            home_notes,
            centre_row,
            row_h,
            zoom_history,
        } = framing;
        self.clip_px_per_beat = px_per_beat;
        self.clip_scroll_x = scroll_x;
        self.clip_last_ppt = last_ppt;
        self.clip_home_span = home_span;
        self.clip_home_reach = home_reach;
        self.clip_drag_span = drag_span;
        self.clip_home_notes = home_notes;
        self.clip_centre_row = centre_row;
        self.clip_row_h = row_h;
        self.clip_zoom_history = zoom_history;
    }
}

/// The clip view exactly as it stands, set aside while a take session shows
/// its take in the clip's place (`archive/750-clip-view-state.md` decision 15). Each
/// field is its `RenderState::clip_*` namesake.
pub(super) struct ClipFraming {
    /// The zoom, `None` at home.
    px_per_beat: Option<f32>,
    /// The horizontal scroll.
    scroll_x: f32,
    /// The scale the scroll was set at, so a window resized meanwhile still
    /// keeps the same tick at the left edge.
    last_ppt: Option<f32>,
    /// The home framing.
    home_span: Option<(i32, i32)>,
    /// What the view can zoom out to.
    home_reach: Option<(i32, i32)>,
    /// How far a note drag widened the scroll range.
    drag_span: Option<(i32, i32)>,
    /// The vertical home framing.
    home_notes: Option<PitchSpan>,
    /// The vertical scroll.
    centre_row: Option<f32>,
    /// The row height.
    row_h: Option<f32>,
    /// The framings `X` steps back through.
    zoom_history: ZoomHistory,
}

/// One framing of the arranger or a clip view: scale and horizontal scroll
/// together, so stepping back restores exactly what was on screen.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Framing {
    /// The view's scale at the time, in pixels per beat
    /// (`arranger_px_per_beat`, or `clip_px_per_beat` — the fit scale when
    /// that was `None`).
    pub(super) px_per_beat: f32,
    /// The view's scroll offset at the time (`RenderState::arranger_scroll_x`
    /// or `clip_scroll_x`).
    pub(super) scroll_x: f32,
}

/// The framings `Z` (zoom to fit) replaced, for `X` to step back through —
/// Ableton's zoom-back. A stack, newest last, bounded at
/// [`ZoomHistory::CAPACITY`] (the oldest entry drops) so a long session of
/// `Z` presses can't grow it without end. Only `Z` pushes: `+`/`-`, wheel and
/// pinch are continuous adjustments you undo the same way you made them.
#[derive(Default)]
pub(super) struct ZoomHistory {
    /// Saved framings, oldest first.
    framings: Vec<Framing>,
}

impl ZoomHistory {
    /// How many framings `X` can step back through.
    pub(super) const CAPACITY: usize = 16;

    /// Remembers `framing`, dropping the oldest one when full.
    pub(super) fn push(&mut self, framing: Framing) {
        if self.framings.len() == Self::CAPACITY {
            self.framings.remove(0);
        }
        self.framings.push(framing);
    }

    /// The most recently saved framing, removed; `None` when empty.
    pub(super) fn pop(&mut self) -> Option<Framing> {
        self.framings.pop()
    }

    /// Rewrites every saved framing with `f` (a clip retime, which moves
    /// the ticks they point at).
    pub(super) fn map(&mut self, mut f: impl FnMut(Framing) -> Framing) {
        for framing in &mut self.framings {
            *framing = f(*framing);
        }
    }

    /// Forgets every saved framing.
    pub(super) fn clear(&mut self) {
        self.framings.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{Framing, RenderState, ZoomHistory};

    fn framing(px_per_beat: f32) -> Framing {
        Framing {
            px_per_beat,
            scroll_x: px_per_beat * 10.0,
        }
    }

    /// Regression: back from a stopped take, the clip opened centred on its
    /// cursor instead of where it was scrolled to.
    #[test]
    fn a_framing_set_aside_comes_back_whole() {
        let mut render = RenderState::new();
        render.clip_px_per_beat = Some(200.0);
        render.clip_scroll_x = 1234.0;
        render.clip_last_ppt = Some(0.2);
        render.clip_home_span = Some((0, 3840));
        render.clip_centre_row = Some(60.0);
        render.clip_zoom_history.push(framing(1.0));
        let set_aside = render.take_clip_framing();

        // The take's own framing.
        render.clip_px_per_beat = None;
        render.clip_scroll_x = 0.0;
        render.clip_last_ppt = Some(0.05);
        render.clip_home_span = Some((9600, 11520));
        render.clip_centre_row = None;
        render.restore_clip_framing(set_aside);

        assert_eq!(render.clip_px_per_beat, Some(200.0));
        assert_eq!(render.clip_scroll_x, 1234.0);
        assert_eq!(render.clip_last_ppt, Some(0.2));
        assert_eq!(render.clip_home_span, Some((0, 3840)));
        assert_eq!(render.clip_centre_row, Some(60.0));
        assert_eq!(render.clip_zoom_history.pop(), Some(framing(1.0)));
    }

    #[test]
    fn steps_back_newest_first() {
        let mut history = ZoomHistory::default();
        history.push(framing(1.0));
        history.push(framing(2.0));
        assert_eq!(history.pop(), Some(framing(2.0)));
        assert_eq!(history.pop(), Some(framing(1.0)));
        assert_eq!(history.pop(), None);
    }

    #[test]
    fn a_full_history_drops_the_oldest() {
        let mut history = ZoomHistory::default();
        for i in 0..=ZoomHistory::CAPACITY {
            history.push(framing(i as f32));
        }
        let mut popped = Vec::new();
        while let Some(f) = history.pop() {
            popped.push(f.px_per_beat);
        }
        assert_eq!(popped.len(), ZoomHistory::CAPACITY);
        // Newest survives, the very first push (0.0) is gone.
        assert_eq!(popped.first(), Some(&(ZoomHistory::CAPACITY as f32)));
        assert_eq!(popped.last(), Some(&1.0));
    }

    #[test]
    fn clear_forgets_everything() {
        let mut history = ZoomHistory::default();
        history.push(framing(1.0));
        history.clear();
        assert_eq!(history.pop(), None);
    }
}
