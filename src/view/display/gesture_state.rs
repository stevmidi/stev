//! The view-local selection- and pointer-gesture state — the arranger time
//! selection, the event marquee, the ⌘ velocity drag, the piano roll's
//! note move / resize drag, the clip-edge, clip-band (move) and track-header
//! drags, the clip view's window band drag, the piano roll's key-column zoom drag, a `.mid` dragged in for
//! import, a plugin dragged onto a track, and their hover
//! counterparts, plus the in-lane cursor-line hover override.
//!
//! Grouped out of [`Display`](super::Display) as `Display::gesture`; every
//! method that drives it (`begin_*` / `extend_*` / `clear_*`, the hit-tests)
//! stays on `Display` and reaches in through `self.gesture`. The payload types
//! themselves live in [`pointer_state`](super::pointer_state) — this struct
//! holds fields *of* those types. See `020-views-and-state.md`.

use egui::Pos2;
use uuid::Uuid;

use crate::core::{input_event::TimeSelectionRect, keymap::Action, view_state::Pane};
use crate::models::clip::ClipEdge;

use super::input::{AutomationMark, EdgeArming};
use super::overview::OverviewDrag;
use super::pane::StripFlag;
use super::pointer_state::{
    ClipMoveDrag, ClipResizeDrag, KeyZoomDrag, MarkerDrag, MarqueeAnchor, MidiDrag, NoteMouseDrag,
    NotePart, PluginDrag, RegionDrag, RegionHandle, TrackButton, TrackDrag, TrackMixDrag,
    TrackMixParam, VelocityDrag, WindowEdgeCommit, WindowEdgeDrag,
};

/// The selection / gesture state, grouped out of [`Display`](super::Display).
/// Each drag payload is `Some` only while its gesture is live, so it doubles as
/// the drag-active flag; the hover fields track what is under the pointer with
/// no button held. All of it is scoped to a single view visit and never seen by
/// the sequencer, but for the marquee's mirror (`published_marquee`).
#[derive(Default)]
pub(super) struct GestureState {
    /// Where the in-lane cursor line (`draw_cursor_line`) is drawn: the
    /// pointer's snapped tick, and the pane it was measured in — the tick
    /// means nothing in the other one, so only that pane draws it. `Some`
    /// only while the pointer is over a pane (lanes or timeline strip); `None`
    /// draws no line. See `020-views-and-state.md`.
    pub(super) hover_cursor: Option<(i32, Pane)>,
    /// The pane the primary button went down in, `Some` until it is released:
    /// a drag stays with the pane it started in, wherever the pointer
    /// wanders.
    pub(super) press_pane: Option<Pane>,
    /// Whether `⌘` is held, taken once a frame before the input is handled
    /// (`Display::ui`): while a gesture that snaps is live
    /// ([`snapping_drag`](Self::snapping_drag)) it inverts the pane's snap
    /// (`archive/710-grid-density-and-snap.md` decision 13). Read from the frame,
    /// since pressing or releasing it sends no event.
    pub(super) command_held: bool,
    /// A `.mid` dragged in from the file manager or the browser panel, `Some`
    /// from the drag's start to its drop or cancel. See [`MidiDrag`].
    pub(super) midi_drag: Option<MidiDrag>,
    /// A Plugins row dragged out of the browser panel, `Some` from the drag's
    /// start to its drop or cancel. See [`PluginDrag`].
    pub(super) plugin_drag: Option<PluginDrag>,
    /// Arranger time selection — a normalized tick range × track range
    /// marquee.
    ///
    /// `Some` only while a real range is selected — never a collapsed pair. The
    /// collapsed state is not stored at all: it *is* the cursor, so it is derived
    /// in `draw_time_selection` and tracks every cursor move for free.
    pub(super) time_selection: Option<TimeSelectionRect>,
    /// `(tick, track)` the current time selection drag was anchored at — the
    /// track resolved via `track_idx_at` (none for a press on the
    /// performance-lane row). `Some` while the primary mouse button is
    /// held, so it doubles as the drag-active flag.
    pub(super) time_selection_anchor: Option<(i32, usize)>,
    /// The anchor of a marquee drag just released, until the cursor and
    /// track selection its press asked for have landed: both round-trip
    /// through other threads, and one landing after a quick release is the
    /// drag's own move, not a reason to collapse its marquee
    /// (`sync_time_selection_to_cursor`).
    pub(super) time_selection_settling: Option<(i32, usize)>,
    /// The marquee as last sent to the sequencer for the agent bridge
    /// ([`publish_marquee`](super::Display::publish_marquee)), so it is sent
    /// once per change.
    pub(super) published_marquee: Option<TimeSelectionRect>,
    /// Cursor tick observed last frame, used only to detect that the cursor moved
    /// so the time selection can collapse. `None` until the first observation.
    pub(super) last_cursor_tick: Option<i32>,
    /// Selected track observed last frame (`None` for none, the performance
    /// lane selected), used only to detect that it changed so the time
    /// selection can collapse.
    pub(super) last_selected_track_idx: Option<usize>,
    /// Anchor of an in-progress event marquee-select drag. `Some` only while
    /// the primary button is held in `Clip` — like `time_selection_anchor`,
    /// doubles as the drag-active flag.
    pub(super) event_marquee_anchor: Option<MarqueeAnchor>,
    /// Normalized `(tick_min, tick_max, row_min, row_max)` marquee rectangle,
    /// for rendering only — `Clip::event_selection` (reached via
    /// `SequencerCommand::SelectEventsInRect`) is the source of truth for
    /// which events are actually selected. The rows are content-space row
    /// units (`NoteAreaGeom::row_at`), not snapped to note rows, so the box
    /// tracks the pointer smoothly instead of jumping a whole row height at a
    /// time, and stays on its notes when the view scrolls under it. `Some` only
    /// once the pointer has moved past `DRAG_THRESHOLD_PX` from the anchor —
    /// the drag latch, which guards against a plain click's sub-pixel
    /// `MouseMoved` jitter clobbering its own `SelectClipEvent` selection
    /// with a spurious rectangle update.
    pub(super) event_marquee_rect: Option<(i32, i32, f32, f32)>,
    /// The time span of a piano-roll marquee, `(start, end)` in event ticks
    /// snapped to the visible grid — Ableton's clip-view time selection.
    /// `⌘+D` duplicates the selected notes one span length later, so
    /// what sat at its start lands on its end (the end marker); the edit
    /// then moves the span on to cover the copy and the clip cursor to its
    /// start (`UiEvent::DuplicateSpanSet`), and an undo puts both back, so
    /// presses chain. `Some` from the marquee drag's start, following the
    /// box, through its release to the next press in the piano roll, `Esc`,
    /// or leaving the clip; with none, `⌘+D` copies flush after the
    /// selection. Never empty.
    pub(super) duplicate_span: Option<(i32, i32)>,
    /// The wheel lane's span, `(start, end)` in event ticks snapped like the
    /// cursor — what `Delete` returns to rest (`archive/380-wheel-lane.md` decision
    /// 16). Marked by a drag in a controller lane or `⌘A` there; dropped with
    /// the lane's keyboard focus, on a lead-clip change or a switch of
    /// wheel, by `Esc`, and by the `Delete` that uses it. Never empty. View
    /// state, like the time selection: never saved, and separate from the
    /// note selection.
    pub(super) wheel_span: Option<(i32, i32)>,
    /// The tick a press in a wheel lane landed on, `Some` while the button
    /// is held — the span drag's anchor and drag-active flag.
    pub(super) wheel_span_anchor: Option<i32>,
    /// The stretch marked in the arranger's automation lane, or a press
    /// there about to mark one. See [`AutomationMark`].
    pub(super) automation_mark: Option<AutomationMark>,
    /// In-progress ⌘+drag velocity gesture. `Some` only while the
    /// primary button is held after a ⌘-modified press landed on a
    /// note — like the other drag anchors above, doubles as the drag-active
    /// flag. Unlike the marquee/time-selection anchors, this one also
    /// carries the resolved target and a running total so each `MouseMoved`
    /// can diff against it.
    pub(super) velocity_drag: Option<VelocityDrag>,
    /// In-progress piano-roll note move / resize drag. `Some` only while the
    /// primary button is held after a plain press landed on a note — doubles
    /// as the drag-active flag. Applied live: each change sends a
    /// `DragNotes` step. Clip pane only.
    pub(super) note_drag: Option<NoteMouseDrag>,
    /// Hover-only counterpart of `note_drag`: the part of the note under the
    /// pointer with no button held, driving the resize cursor on an edge,
    /// or, with ⌘ held, the velocity cursor anywhere on the note.
    /// Clip pane only.
    pub(super) note_hover: Option<NotePart>,
    /// In-progress key-column zoom / scroll drag. `Some` only while the
    /// primary button is held after a press landed on the piano roll's
    /// octave-legend column — doubles as the drag-active flag. Clip pane only.
    pub(super) key_zoom_drag: Option<KeyZoomDrag>,
    /// Hover-only counterpart of `key_zoom_drag`: the pointer is over the octave
    /// legend with no button held, driving its cursor icon. Clip pane only.
    pub(super) key_zoom_hover: bool,
    /// Whether the pointer is currently held for the zoom drag — the grab
    /// last sent to the window, so `sync_pointer_grab` acts only on an edge.
    pub(super) pointer_grabbed: bool,
    /// Where (canvas space) to put the pointer when a held drag lets it go,
    /// instead of where it was pressed: the overview drag's grab on the
    /// moved box (`archive/590-arranger-overview.md`). Taken by `sync_pointer_grab`.
    pub(super) pointer_release_at: Option<Pos2>,
    /// `(length, velocity)` of the last note created or resized — what the
    /// next double-click draws. `None` until set: a beat at the default
    /// velocity. View-local, not persisted, and kept across view visits.
    pub(super) last_note: Option<(i32, i32)>,
    /// Monotonically increasing id handed out to each new velocity, note,
    /// clip edge or BPM chip drag, so the sequencer's undo coalescing can tell two separate
    /// gestures on the same target apart. Never reset.
    pub(super) next_drag_id: u64,
    /// In-progress clip edge drag-resize. `Some` only while the primary
    /// button is held after a press landed on a clip's edge — like the other
    /// drag anchors above, doubles as the drag-active flag. Undoable as one
    /// step per drag (`clip_resize_drag_id`) — see `020-views-and-state.md`.
    pub(super) clip_resize_drag: Option<ClipResizeDrag>,
    /// The id every `ResizeSelectedClipRegion*` of the current edge drag
    /// carries, drawn from `next_drag_id` when the drag begins.
    pub(super) clip_resize_drag_id: u64,
    /// The clips whose edge moves with the grabbed one in the current edge
    /// drag, fixed at the press (`tied_clips`): `(track, clip)` pairs, the
    /// grabbed clip first. Just the grabbed clip when no marquee holds it.
    pub(super) clip_resize_tied: Vec<(usize, Uuid)>,
    /// Hover-only counterpart of `clip_resize_drag`: which edge (if any) is
    /// under the pointer right now, with no button held. Drives the resize
    /// cursor icon and the edge grip glyph; cleared whenever a real drag
    /// starts. Arranger only.
    pub(super) clip_resize_hover: Option<ClipResizeDrag>,
    /// In-progress drag of a handle of the clip view's window band. `Some`
    /// only while the primary button is held after a press landed on one
    /// (`window_edge_at`). Clip pane only — `archive/290-framing-a-take.md`.
    pub(super) window_edge_drag: Option<WindowEdgeDrag>,
    /// A released window band drag the sequencer hasn't applied yet; the
    /// clip view draws its window meanwhile. Clip pane only.
    pub(super) window_edge_commit: Option<WindowEdgeCommit>,
    /// Hover-only counterpart of `window_edge_drag`: which window band
    /// handle (if any) is under the pointer with no button held, for the
    /// resize cursor icon. Clip pane only.
    pub(super) window_edge_hover: Option<ClipEdge>,
    /// In-progress drag of the arranger's loop band. `Some` only while the
    /// primary button is held after a press landed on it
    /// (`region_handle_at`). Arranger only — `archive/580-loop-band-drag.md`.
    pub(super) region_drag: Option<RegionDrag>,
    /// Hover-only counterpart of `region_drag`: which part of the loop band
    /// is under the pointer with no button held, for the cursor icon.
    pub(super) region_hover: Option<RegionHandle>,
    /// A press on a marker's or a section marker's flag, held: a drag that
    /// moves it once past the drag latch, else a click, which recalls a
    /// numbered marker on release. `Some` from the press to the release or
    /// `Esc` — `archive/600-markers.md` decisions 6 and 8, `archive/740-tempo-sections.md`
    /// decision 3.
    pub(super) marker_drag: Option<MarkerDrag>,
    /// In-progress drag on the arranger's overview strip: scrolls and zooms
    /// the view, never the cursor. `Some` from the press to the release —
    /// `archive/590-arranger-overview.md`.
    pub(super) overview_drag: Option<OverviewDrag>,
    /// The edge zones of the held drag the auto-scroll serves: which may
    /// scroll the view yet (`archive/720-drag-autoscroll.md` decision 6). `Some`
    /// from the drag's first frame to the frame after it ends
    /// (`Display::auto_scroll_drag`).
    pub(super) edge_arming: Option<EdgeArming>,
    /// Whether the pointer is over the overview's content with no button
    /// held, for the open hand.
    pub(super) overview_hover: bool,
    /// In-progress clip band drag (move). `Some` only while the primary
    /// button is held after a press landed on a clip's header band off its
    /// edges — doubles as the drag-active flag. View-local ghost only; the
    /// single `MoveClip` edit is sent on release. Arranger only — see
    /// `020-views-and-state.md`.
    pub(super) clip_move_drag: Option<ClipMoveDrag>,
    /// Hover-only counterpart of `clip_move_drag`: `(track_idx, clip_id)` of
    /// the clip whose band is under the pointer with no button held, driving
    /// the `Grab` cursor icon. An edge hit (`clip_resize_hover`) takes
    /// priority. Arranger only.
    pub(super) clip_move_hover: Option<(usize, Uuid)>,
    /// A press held on a track header's empty area: past the latch, a drag
    /// that moves the track. `Some` from the press to the release or `Esc`.
    pub(super) track_drag: Option<TrackDrag>,
    /// In-progress arranger track-header volume/pan bar drag. `Some` only while
    /// the primary button is held — doubles as the drag-active flag, like the
    /// other drag states above.
    pub(super) track_mix_drag: Option<TrackMixDrag>,
    /// Hover-only counterpart: which track's which bar is under the pointer
    /// right now, driving the `ResizeVertical` cursor icon. Arranger only.
    pub(super) track_mix_hover: Option<(usize, TrackMixParam)>,
    /// Which track's S/M button is under the pointer right now, driving the
    /// `PointingHand` cursor icon. Arranger only.
    pub(super) track_button_hover: Option<(usize, TrackButton)>,
    /// The track whose output menu is open (`output_menu.rs`), `None` when
    /// it is closed. Opened by a click on the track's output chip; closed by
    /// the next click or key.
    pub(super) output_menu: Option<usize>,
}

impl GestureState {
    /// A fresh drag id from [`next_drag_id`](Self::next_drag_id), for a drag
    /// that is beginning.
    pub(super) fn take_drag_id(&mut self) -> u64 {
        let drag_id = self.next_drag_id;
        self.next_drag_id += 1;
        drag_id
    }

    /// Whether the mouse holds notes: a press on a note, dragged yet or not
    /// (a move or resize, `note_drag`, latched at the press), or the
    /// velocity drag. The arrow keys are ignored while it does, as in
    /// Ableton: a key nudging the notes under a live drag changed the model
    /// beneath the drag's press-time origin, so the velocity bars moved and
    /// the note stayed put.
    pub(super) fn holds_notes(&self) -> bool {
        self.note_drag.is_some() || self.velocity_drag.is_some()
    }

    /// The window a released window band drag is committing, until the
    /// sequencer has applied it.
    pub(super) fn committing_window(&self) -> Option<(i32, i32)> {
        self.window_edge_commit.map(|commit| commit.after)
    }

    /// Whether `action` does nothing for now: `⌘J` and undo/redo while the
    /// mouse holds notes, the window band or the piano roll's marquee. A crop,
    /// or taking one back, moves the clip's event ticks and frames the clip
    /// view afresh, while the drag goes on from ticks taken at its press.
    pub(super) fn blocks_action(&self, action: Action) -> bool {
        let holds_clip_ticks = self.holds_notes()
            || self.window_edge_drag.is_some()
            || self.event_marquee_anchor.is_some();
        holds_clip_ticks
            && matches!(
                action,
                Action::CropClip | Action::Merge | Action::Undo | Action::Redo
            )
    }

    /// Drops whatever a held button or key was doing in the panes, committing
    /// nothing more: its release is going elsewhere. What a drag has already
    /// selected or changed stays, as do the hovers.
    pub(super) fn drop_held(&mut self) {
        self.press_pane = None;
        self.midi_drag = None;
        self.plugin_drag = None;
        self.time_selection_anchor = None;
        self.event_marquee_anchor = None;
        self.event_marquee_rect = None;
        self.wheel_span_anchor = None;
        if let Some(mark) = &mut self.automation_mark {
            mark.anchor = None;
        }
        self.velocity_drag = None;
        self.note_drag = None;
        self.key_zoom_drag = None;
        self.clip_resize_drag = None;
        self.window_edge_drag = None;
        self.region_drag = None;
        self.marker_drag = None;
        self.overview_drag = None;
        self.clip_move_drag = None;
        self.track_drag = None;
        self.track_mix_drag = None;
    }

    /// The tick an automation-lane press landed on while its button is held
    /// (`AutomationMark::anchor`): `Some` exactly while a stretch is being
    /// dragged.
    pub(super) fn automation_anchor(&self) -> Option<i32> {
        self.automation_mark?.anchor
    }

    /// Whether a pointer drag that lands on the grid is live, the drags
    /// `⌘` takes off the grid (`archive/710-grid-density-and-snap.md` decisions 11
    /// and 13): the marquees, a wheel-lane or automation span, a note, clip, window-edge,
    /// loop-band or numbered-marker drag. Not a section marker's, which
    /// lands on bar lines whatever the snap, nor the velocity drag, which `⌘` starts
    /// and which snaps nothing, nor a `⌘`-click on a mix bar or the
    /// keyboard's clip move (`⌘←`/`→`), which steps by the grid.
    pub(super) fn snapping_drag(&self) -> bool {
        self.time_selection_anchor.is_some()
            || self.event_marquee_anchor.is_some()
            || self.wheel_span_anchor.is_some()
            || self.automation_anchor().is_some()
            || self.note_drag.is_some()
            || self.clip_resize_drag.is_some()
            || self.window_edge_drag.is_some()
            || self.region_drag.is_some()
            || self
                .marker_drag
                .is_some_and(|drag| matches!(drag.flag, StripFlag::Marker(_)))
            || self.clip_move_drag.is_some_and(|drag| !drag.via_keyboard)
    }
}

#[cfg(test)]
mod tests {
    use super::GestureState;
    use crate::core::keymap::Action;
    use crate::models::clip::ClipEdge;
    use crate::view::display::pane::Pane;
    use crate::view::display::pointer_state::{
        MarqueeAnchor, TrackDrag, VelocityDrag, WindowEdgeDrag,
    };

    /// A modal takes the release, so a header held when it opened must not
    /// move its track at a later, unrelated one.
    #[test]
    fn a_dropped_hold_has_nothing_left_to_release() {
        let mut drag = TrackDrag::new(0, (0.0, 0.0));
        drag.extend(3, true);
        let mut gesture = GestureState {
            press_pane: Some(Pane::Arranger),
            time_selection_anchor: Some((0, 0)),
            track_drag: Some(drag),
            ..GestureState::default()
        };
        gesture.drop_held();
        assert_eq!(gesture.track_drag, None);
        assert_eq!(gesture.press_pane, None);
        assert!(!gesture.snapping_drag());
    }

    #[test]
    fn no_drag_is_not_a_snapping_drag() {
        assert!(!GestureState::default().snapping_drag());
    }

    #[test]
    fn the_velocity_drag_holds_notes_and_a_marquee_does_not() {
        let velocity = GestureState {
            velocity_drag: Some(VelocityDrag {
                anchor_y: 0.0,
                drag_id: 0,
                target_event_ids: Vec::new(),
                last_total_nudge: 0,
            }),
            ..GestureState::default()
        };
        let marquee = GestureState {
            time_selection_anchor: Some((0, 0)),
            ..GestureState::default()
        };
        assert!(velocity.holds_notes());
        assert!(!marquee.holds_notes());
        assert!(!GestureState::default().holds_notes());

        for action in [Action::CropClip, Action::Undo, Action::Redo] {
            assert!(velocity.blocks_action(action));
            assert!(!marquee.blocks_action(action));
        }
        assert!(!velocity.blocks_action(Action::TogglePlayback));
    }

    /// The window band and the piano roll's marquee hold event ticks from the
    /// press, which a crop or an undo of one would move under them.
    #[test]
    fn a_drag_holding_clip_ticks_blocks_the_crop_and_undo() {
        let window_edge = GestureState {
            window_edge_drag: Some(WindowEdgeDrag {
                edge: ClipEdge::End,
                reach: (0, 3840),
                room: None,
                target: None,
            }),
            ..GestureState::default()
        };
        let marquee = GestureState {
            event_marquee_anchor: Some(MarqueeAnchor {
                x: 0.0,
                y: 0.0,
                tick: 0,
                row: 0.0,
                last_sent: None,
            }),
            ..GestureState::default()
        };
        for gesture in [window_edge, marquee] {
            for action in [Action::CropClip, Action::Merge, Action::Undo, Action::Redo] {
                assert!(gesture.blocks_action(action));
            }
            assert!(!gesture.blocks_action(Action::TogglePlayback));
        }
    }

    #[test]
    fn the_velocity_drag_never_counts_as_snapping() {
        let gesture = GestureState {
            velocity_drag: Some(VelocityDrag {
                anchor_y: 0.0,
                drag_id: 0,
                target_event_ids: Vec::new(),
                last_total_nudge: 0,
            }),
            ..GestureState::default()
        };
        assert!(!gesture.snapping_drag());
    }

    #[test]
    fn a_marquee_or_span_drag_snaps() {
        let marquee = GestureState {
            time_selection_anchor: Some((0, 0)),
            ..GestureState::default()
        };
        let span = GestureState {
            wheel_span_anchor: Some(0),
            ..GestureState::default()
        };
        assert!(marquee.snapping_drag());
        assert!(span.snapping_drag());
    }
}
