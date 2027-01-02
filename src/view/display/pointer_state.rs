//! The view-local pointer-interaction state types — hover targets, in-progress
//! drag payloads, and the "which part of a widget" enums — the values behind
//! `Display`'s hover / drag gesture fields.
//!
//! Each drag payload doubles as its gesture's "active" flag: a drag is in
//! progress exactly while its field is `Some`. They live here rather than in
//! `input/gestures.rs` (which constructs and extends them) because `rendering/`
//! hit-tests *produce* them — `clip_edge_at`, `track_mix_bar_at`,
//! `track_button_at` — and `mod.rs` stores them. None of this state is ever
//! seen by the sequencer or undone; see `020-views-and-state.md`.

use uuid::Uuid;

use super::browser::BrowserPlugin;
use super::clip_shape::ClipShape;
use super::pane::StripFlag;
use crate::{
    core::input_event::{InputEvent, TimeSelectionRect},
    core::time::{min_clip_length_ticks, snap_to_grid},
    models::clip::{Clip, ClipEdge, NoteBounds, NoteDrag, window_with_edge_at},
};

/// A `.mid` being dragged over the window — from the file manager or out of
/// the browser panel — on its way to an arranger lane (the MIDI clip
/// import, `060-persistence.md` § MIDI clip import). The file is read when
/// the drag starts, so the ghost can show the clip it will become; see
/// `Display::begin_midi_drag`.
pub(super) struct MidiDrag {
    /// The file's name (stem), for the footer.
    pub(super) name: String,
    /// The clip the file became, or why it couldn't (said on the drop).
    pub(super) loaded: Result<LoadedMidi, String>,
    /// `(track index, start tick)` the clip would land on: the arranger lane
    /// under the pointer, at the cursor line's snapped tick. `None` while the
    /// pointer is anywhere else — a drop there imports nothing.
    pub(super) target: Option<(usize, i32)>,
}

/// An instrument plugin dragged out of the browser panel on its way to a
/// track; see `Display::begin_plugin_drag`.
pub(super) struct PluginDrag {
    /// The plugin the drop puts on the track.
    pub(super) plugin: BrowserPlugin,
    /// The track under the pointer (its lane or its header), highlighted
    /// while the drag is over it. `None` anywhere else — a drop there does
    /// nothing.
    pub(super) target: Option<usize>,
}

/// A readable `.mid`, as [`MidiDrag::loaded`] holds it.
pub(super) struct LoadedMidi {
    /// The clip, as `Clip::imported` built it (window from tick 0).
    pub(super) clip: Clip,
    /// Its arranger shape — bounds from tick 0, note thumbnails — drawn as
    /// the ghost at [`MidiDrag::target`].
    pub(super) ghost: ClipShape,
}

/// State of an in-progress ⌘+drag velocity gesture — see
/// `Display::begin_velocity_drag`/`extend_velocity_drag`.
pub(super) struct VelocityDrag {
    /// Screen-space y of the press that started the drag.
    pub(super) anchor_y: f32,
    /// Identifies this gesture to the sequencer's undo coalescing.
    pub(super) drag_id: u64,
    /// Events the drag applies to: the whole selection if the pressed note
    /// was part of it, otherwise just that single note. Sorted, so the
    /// footer's readout finds them by binary search.
    pub(super) target_event_ids: Vec<Uuid>,
    /// Total nudge already sent for this drag, so each `MouseMoved` only
    /// sends the incremental delta since the last one.
    pub(super) last_total_nudge: i32,
}

/// Press point of an event marquee drag — see `Display::begin_event_marquee`.
/// Screen space for the drag threshold, and content space — the tick and the
/// note row — for the box, so the anchor stays on its notes when the user
/// scrolls the view under a held drag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct MarqueeAnchor {
    /// Screen-space x of the press.
    pub(super) x: f32,
    /// Screen-space y of the press.
    pub(super) y: f32,
    /// Raw (unsnapped) tick of the press.
    pub(super) tick: i32,
    /// Note row of the press in row units (see `NoteAreaGeom::row_at`).
    pub(super) row: f32,
    /// The `(tick_min, tick_max, note_min, note_max)` hit-test last sent to
    /// the sequencer, so an update that wouldn't change it — a pointer move
    /// within the same rows and ticks — sends nothing.
    pub(super) last_sent: Option<(i32, i32, u8, u8)>,
}

/// Which part of a piano-roll note the pointer is over — see
/// `Display::note_hit_at`. Decides what a press on the note drags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotePart {
    /// The left edge zone: resizes the start, keeping the end.
    Start,
    /// Between the edge zones: moves the note.
    Body,
    /// The right edge zone: resizes the end, keeping the start.
    End,
}

/// In-progress piano-roll note move / resize drag — see
/// `Display::begin_note_drag`/`extend_note_drag`/`finish_note_drag`. `Some`
/// while the primary button is held after a plain press landed on a note.
/// Applied live: each change sends `InputEvent::DragNotes` with the whole
/// drag from the press, and the dragged notes are drawn where
/// [`NoteDrag::dragged_spans`] puts their `origin` spans, ahead of the model's
/// round-trip; Esc sends the drag back to nothing. See
/// `020-views-and-state.md`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct NoteMouseDrag {
    /// The note pressed — the one the drag is measured from and auditioned.
    pub(super) pressed_id: Uuid,
    /// The notes dragged — the whole selection if the pressed note was in
    /// it, else just the pressed note (the velocity drag's target rule) —
    /// each with its `(start, end, pitch)` at the press. The drag is measured
    /// from these, not from the shapes, which follow the model as each step
    /// lands.
    pub(super) origin: Vec<(Uuid, NoteBounds)>,
    /// Identifies the gesture, so its steps merge into one undo step.
    pub(super) drag_id: u64,
    /// The pressed note's velocity, for the pitch audition and the last-used
    /// velocity.
    pub(super) pressed_velocity: u8,
    /// Raw (unsnapped) tick of the press — the drag's time delta is measured
    /// from it, in whole grid steps.
    pub(super) press_tick: i32,
    /// The note row of the press — the move's pitch delta is measured from
    /// it.
    pub(super) press_note: u8,
    /// Screen-space x of the press, for the drag threshold.
    pub(super) press_x: f32,
    /// Screen-space y of the press, for the drag threshold.
    pub(super) press_y: f32,
    /// `Some(snapped press tick)` when the press landed on a note already in
    /// the selection: nothing was sent then (so the selection can move as a
    /// group), and a release that never became a drag sends the plain click
    /// it held back — select that note alone, cursor to the tick.
    pub(super) deferred_click_tick: Option<i32>,
    /// Latched once the pointer has moved `DRAG_THRESHOLD_PX` off the press
    /// point — before that a press is just a click.
    pub(super) dragging: bool,
    /// The drag so far, unclamped — its kind is the part pressed (the body
    /// moves, an edge resizes); [`NoteDrag::dragged_spans`] places the notes.
    pub(super) drag: NoteDrag,
    /// The pressed note's pitch last auditioned, so a move sounds each new
    /// pitch once.
    pub(super) auditioned_pitch: u8,
    /// ⌥ is held on a move right now, so each step leaves copies of the
    /// notes where they were (`archive/460-copy-drag.md` § Phase 2). Read live each
    /// frame ([`set_copy`](Self::set_copy)), never latched at press. Always
    /// false for a resize.
    pub(super) copy: bool,
}

impl NoteMouseDrag {
    /// The dragged notes' ids.
    pub(super) fn target_ids(&self) -> Vec<Uuid> {
        self.origin.iter().map(|&(id, _)| id).collect()
    }

    /// Whether an edge was pressed — a resize, not a move.
    pub(super) fn is_resize(&self) -> bool {
        !matches!(self.drag, NoteDrag::Move { .. })
    }

    /// The step this drag sends: its whole drag so far, copying or not.
    pub(super) fn step(&self) -> InputEvent {
        self.step_with(self.drag)
    }

    /// [`step`](Self::step) with `drag` in place of the drag so far — Esc's
    /// step back home.
    pub(super) fn step_with(&self, drag: NoteDrag) -> InputEvent {
        InputEvent::DragNotes {
            event_ids: self.target_ids(),
            drag,
            copy: self.copy,
            drag_id: self.drag_id,
        }
    }

    /// Takes ⌥'s state (`alt`) for this frame; a resize never copies.
    /// Returns whether the change needs a step of its own: ⌥ went down or
    /// up on a move that is live and away from its press, so the notes
    /// already there gain or lose their copies with the pointer still.
    pub(super) fn set_copy(&mut self, alt: bool) -> bool {
        let copy = alt && !self.is_resize();
        let changed = copy != self.copy;
        self.copy = copy;
        changed && self.dragging && !self.drag.is_noop()
    }
}

/// Which edge of a clip a resize gesture targets — see `Display::clip_edge_at`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ClipResizeEdge {
    /// Left edge (moves `start_tick` + `region.start`, phase-locked).
    Start,
    /// Right edge (moves `region.end` / the clip length).
    End,
}

/// Identifies the clip and edge a resize hover/drag targets. Doubles as both
/// the hover-highlight target and the active-drag state — see
/// `Display::clip_edge_at`,
/// `begin_clip_resize_drag`/`extend_clip_resize_drag`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ClipResizeDrag {
    /// Track the clip is on.
    pub(super) track_idx: usize,
    /// The clip's id.
    pub(super) clip_id: Uuid,
    /// Which edge.
    pub(super) edge: ClipResizeEdge,
    /// The clip's start and end ticks when the edge was hit: during the
    /// drag they stay snap targets (`Display::track_snapped_tick_at`), so the
    /// edge can be dragged back to where it started, off the grid too.
    pub(super) ticks_at_press: (i32, i32),
}

/// The clips an edge drag moves with the grabbed one (`(track, clip)` pairs,
/// the grabbed clip first): over a marquee that holds the grabbed clip, every
/// clip on its tracks that overlaps its ticks and has its edge on exactly the
/// grabbed edge's tick, as Ableton does — fixed at the press, so a clip the
/// edge later passes over is never picked up. Empty when no marquee (with a
/// tick range) holds the grabbed clip: the press then selects it and the drag
/// moves it alone. `clips` is every clip as `(track, id, (start, end))`.
pub(super) fn tied_clips(
    clips: impl Iterator<Item = (usize, Uuid, (i32, i32))>,
    marquee: Option<TimeSelectionRect>,
    grabbed: ClipResizeDrag,
) -> Vec<(usize, Uuid)> {
    let Some(rect) = marquee.filter(TimeSelectionRect::has_tick_range) else {
        return Vec::new();
    };
    let edge_of = |(start, end): (i32, i32)| match grabbed.edge {
        ClipResizeEdge::Start => start,
        ClipResizeEdge::End => end,
    };
    let grabbed_tick = edge_of(grabbed.ticks_at_press);
    let in_marquee =
        |track_idx: usize, (start, end): (i32, i32)| rect.covers_clip(track_idx, start, end);
    if !in_marquee(grabbed.track_idx, grabbed.ticks_at_press) {
        return Vec::new();
    }
    let followers = clips.filter(|&(track_idx, clip_id, ticks)| {
        clip_id != grabbed.clip_id && in_marquee(track_idx, ticks) && edge_of(ticks) == grabbed_tick
    });
    [(grabbed.track_idx, grabbed.clip_id)]
        .into_iter()
        .chain(followers.map(|(track_idx, clip_id, _)| (track_idx, clip_id)))
        .collect()
}

/// In-progress drag of a handle of the clip view's window band — see
/// `Display::window_edge_at`, `begin_window_edge_drag` /
/// `extend_window_edge_drag` / `finish_window_edge_drag`,
/// `archive/290-framing-a-take.md` § Phase 1. View-local until the release: the band
/// previews the window (`Display::window_drag_preview`) and one edit is sent
/// when the button comes up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WindowEdgeDrag {
    /// The window edge the pressed handle moves.
    pub(super) edge: ClipEdge,
    /// How far the handle can go, in event ticks: the lead clip's reach at
    /// the press, and for the end up to a bar past it (`edge_reach`).
    pub(super) reach: (i32, i32),
    /// The lead clip's arrangement room before the next clip on its track at
    /// the press (`None` with none after it) — what the sequencer clamps the
    /// window to, so the preview lands where the release will.
    pub(super) room: Option<i32>,
    /// The handle's grid-snapped event tick, `None` until the pointer moves.
    pub(super) target: Option<i32>,
}

/// A released window band drag on its way to the sequencer: the clip view
/// keeps drawing `after` while the clip's committed window is still `before`,
/// so the band doesn't flick back to the old window for the frames the edit
/// takes to come back. Dropped as soon as the committed window is anything
/// else — the edit landed (or was clamped, or something else moved it) —
/// see `Display::settle_window_edge_commit`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WindowEdgeCommit {
    /// The committed window at the release.
    pub(super) before: (i32, i32),
    /// The window the release commits — the drag's last preview.
    pub(super) after: (i32, i32),
}

/// The part of the arranger's loop band a press grabs
/// (`Display::region_handle_at`, `archive/580-loop-band-drag.md`): an edge line, which
/// moves that loop bound, or the body between them, which moves the loop
/// whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegionHandle {
    /// The edge line on that loop bound.
    Edge(ClipEdge),
    /// The band between the bounds.
    Body,
}

/// A press held on a marker's flag in the arranger's marker strip — see
/// `Display::begin_marker_drag` / `extend_marker_drag` /
/// `finish_marker_drag`, `archive/600-markers.md` decision 8. A preview: the strip
/// draws the marker at [`target`](Self::target) while the button is held,
/// and the release commits it as one undo step. Released without passing
/// the drag latch, it is a click: a numbered marker's recall, a section
/// marker's selection alone (`archive/740-tempo-sections.md` decision 3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct MarkerDrag {
    /// The flag held.
    pub(super) flag: StripFlag,
    /// The press point, for the drag latch.
    pub(super) origin: (f32, f32),
    /// The marker's tick at the press.
    pub(super) from: i32,
    /// The press's tick less the marker's: the flag stays under the hand
    /// instead of jumping its tick to the pointer.
    grab_offset: i32,
    /// Latched once the pointer has left the press point by
    /// `DRAG_THRESHOLD_PX`.
    pub(super) dragging: bool,
    /// The first and last ticks the drag can take it to: from 0 for a
    /// numbered marker, a section marker's bar lines between its neighbours
    /// (`TempoMap::move_room`).
    room: (i32, i32),
    /// Where the marker would land now: `from` until the drag latches.
    pub(super) target: i32,
}

impl MarkerDrag {
    /// A press at `origin` (pointer tick `press_tick`, unsnapped) on
    /// `flag`, at tick `from`, to be dragged within `room`.
    pub(super) fn new(
        flag: StripFlag,
        origin: (f32, f32),
        from: i32,
        press_tick: i32,
        room: (i32, i32),
    ) -> Self {
        Self {
            flag,
            origin,
            from,
            room,
            grab_offset: press_tick - from,
            dragging: false,
            target: from,
        }
    }

    /// Follows a pointer at unsnapped tick `pointer_tick`: once
    /// `past_threshold` has latched the drag, the target is the marker's
    /// grabbed place snapped to `grid` and held to the room.
    pub(super) fn extend(&mut self, pointer_tick: i32, grid: i32, past_threshold: bool) {
        self.dragging |= past_threshold;
        if self.dragging {
            self.target =
                snap_to_grid(pointer_tick - self.grab_offset, grid).clamp(self.room.0, self.room.1);
        }
    }

    /// Where the release moves the marker: `None` for a click, or a drag
    /// that came back where it started.
    pub(super) fn drop_tick(&self) -> Option<i32> {
        (self.dragging && self.target != self.from).then_some(self.target)
    }
}

/// In-progress drag of the arranger's loop band — see
/// `Display::region_handle_at`, `begin_region_drag` / `extend_region_drag` /
/// `finish_region_drag`, `archive/580-loop-band-drag.md`. Live, not a preview: each
/// grid step the drag lands on is sent as it happens, and the band reads the
/// region back from the transport, so the drag holds no copy of it to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RegionDrag {
    /// What the press grabbed.
    pub(super) handle: RegionHandle,
    /// The press point: a body press released without leaving it is a click,
    /// the strip's scrub from here.
    pub(super) origin: (f32, f32),
    /// The loop region `(start, end)` at the press, in ticks: an edge is held
    /// against the other bound as it was, a body drag keeps its length.
    region: (i32, i32),
    /// The press's tick less the region's start: a body drag keeps the band
    /// under the hand instead of jumping its start to the pointer.
    grab_offset: i32,
    /// Latched once the pointer has left the press point by
    /// `DRAG_THRESHOLD_PX` — from the press for an edge, which has no
    /// threshold (`580` point 3).
    pub(super) dragging: bool,
    /// The bounds last sent, the press's region before the first: a step is
    /// sent only when it changes them.
    sent: (i32, i32),
}

impl RegionDrag {
    /// A press on `handle` at `origin` (pointer tick `press_tick`, unsnapped)
    /// with the loop region at `region`.
    pub(super) fn new(
        handle: RegionHandle,
        origin: (f32, f32),
        region: (i32, i32),
        press_tick: i32,
    ) -> Self {
        Self {
            handle,
            origin,
            region,
            grab_offset: press_tick - region.0,
            dragging: handle != RegionHandle::Body,
            sent: region,
        }
    }

    /// The region a pointer at unsnapped tick `pointer_tick` drags to,
    /// snapped to `grid`, or `None` when there is nothing to send: still a
    /// click (`past_threshold` latches the drag), or the same bounds as the
    /// last step.
    pub(super) fn extend(
        &mut self,
        pointer_tick: i32,
        grid: i32,
        past_threshold: bool,
    ) -> Option<(i32, i32)> {
        self.dragging |= past_threshold;
        if !self.dragging {
            return None;
        }
        let target = match self.handle {
            // The clip view's marker rule with no room: the start held to
            // `[0, end - beat]`, the end to `[start + beat, ∞)`, so an edge
            // stops against the other instead of crossing it or collapsing
            // the loop (`580` point 5).
            RegionHandle::Edge(edge) => window_with_edge_at(
                edge,
                snap_to_grid(pointer_tick, grid),
                self.region,
                None,
                min_clip_length_ticks(),
            )
            .unwrap_or(self.region),
            RegionHandle::Body => {
                region_body_target(pointer_tick - self.grab_offset, self.region, grid)
            }
        };
        (target != self.sent).then(|| {
            self.sent = target;
            target
        })
    }
}

/// The loop region a body drag putting its start at unsnapped `start_tick`
/// sets: the start snapped to `grid` and held at 0, the length of
/// `(start, end)` kept (`580` point 3: the left wall stops the loop, it never
/// shortens it).
pub(super) fn region_body_target(
    start_tick: i32,
    (start, end): (i32, i32),
    grid: i32,
) -> (i32, i32) {
    let new_start = snap_to_grid(start_tick, grid).max(0);
    (new_start, new_start + (end - start))
}

/// What an arranger band drag moves — decided at press time by
/// `Display::begin_clip_move_drag`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ClipMoveKind {
    /// One whole clip, by id: the press landed outside any marquee.
    Clip(Uuid),
    /// Everything inside the marquee the press landed in — the marqueed
    /// tick range of every clip it overlaps on the marqueed tracks.
    Marquee,
}

/// In-progress arranger clip band drag — see `Display::clip_band_at`,
/// `begin_clip_move_drag`/`extend_clip_move_drag`, and its keyboard sibling
/// `nudge_clip_move_drag`. `Some` while the primary button is held after a
/// press landed on a clip's header band (off its edges), *or* while `⌘+←`/`→`
/// have armed a marquee nudge — either way doubling as the drag-active flag.
/// Purely a ghost preview: nothing here reaches the sequencer until
/// `MouseReleased` (mouse drag) or `MoveModifierReleased` (keyboard nudge) sends one
/// `InputEvent::MoveClip` / `MoveRange`, or `CopyRange` with ⌥ held at a
/// mouse release — see `020-views-and-state.md`.
///
/// The dragged block is a tick span × an inclusive track range: the clip's
/// own bounds on its one track for a `Clip` drag, the marquee's rect for a
/// `Marquee` drag. Both move by one grid-snapped tick delta and one lane
/// delta.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ClipMoveDrag {
    /// What is being moved.
    pub(super) kind: ClipMoveKind,
    /// True when `⌘+←`/`→` armed this drag instead of a mouse press —
    /// the commit trigger is `MoveModifierReleased` rather than `MouseReleased`, and
    /// `press_x`/`press_y`/`last_x`/`last_y`/`grab_offset_ticks` are unused
    /// placeholders (there is no pointer driving the gesture).
    pub(super) via_keyboard: bool,
    /// The clip whose band the mouse actually pressed on, `None` for a
    /// keyboard-armed nudge (there is no press to name one). Used only by
    /// `finish_clip_move_drag`: a `Marquee` drag that never became a real
    /// drag (a plain click inside the marquee) reselects this clip and
    /// re-marquees its span, exactly as a click outside the marquee already
    /// does at press time — see `020-views-and-state.md`.
    pub(super) pressed_clip_id: Option<Uuid>,
    /// Start tick of the dragged block at press time, for the ghost and the
    /// release-time no-op check.
    pub(super) start_tick: i32,
    /// End tick of the dragged block at press time.
    pub(super) end_tick: i32,
    /// First lane of the dragged block.
    pub(super) track_start: usize,
    /// Last lane of the dragged block (inclusive).
    pub(super) track_end: usize,
    /// Lane the press landed on — the anchor the lane delta is measured
    /// from, so the block stays under the hand vertically too.
    pub(super) press_track_idx: usize,
    /// Raw (unsnapped) press tick minus `start_tick`, so the block stays
    /// under the hand instead of jumping its start to the pointer.
    pub(super) grab_offset_ticks: i32,
    /// Latched once the pointer has moved `DRAG_THRESHOLD_PX` off
    /// the press point — before that a press is just a band click.
    pub(super) dragging: bool,
    /// ⌥ is held right now, so a release copies the block instead of
    /// moving it (`archive/460-copy-drag.md` decision 1). Read live each frame
    /// (`Display::sync_clip_move_copy`), never latched at press: the key can
    /// go down or up mid-drag and the release does what it says then.
    /// Always false for a keyboard nudge.
    pub(super) copy: bool,
    /// Live ghost position: the grid-snapped start tick of the block under
    /// the pointer.
    pub(super) target_start_tick: i32,
    /// Live ghost position: lanes moved, clamped so the whole block stays on
    /// the lanes (`clamped_track_delta`).
    pub(super) delta_tracks: i32,
    /// Screen-space x of the press, for the drag threshold.
    pub(super) press_x: f32,
    /// Screen-space y of the press, for the drag threshold.
    pub(super) press_y: f32,
    /// Last pointer x seen while held, so the release — which carries no
    /// coordinates — can re-run the band hover test where the button went up.
    pub(super) last_x: f32,
    /// Last pointer y seen while held — see `last_x`.
    pub(super) last_y: f32,
}

impl ClipMoveDrag {
    /// True once the ghost sits somewhere other than the block's own position
    /// — the only case a release should commit a move.
    pub(super) fn has_moved(&self) -> bool {
        self.delta_ticks() != 0 || self.delta_tracks != 0
    }

    /// Ticks the ghost sits from the block's own start.
    pub(super) fn delta_ticks(&self) -> i32 {
        self.target_start_tick - self.start_tick
    }
}

/// Which of a track header's two bars a hover/drag targets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum TrackMixParam {
    /// The volume bar.
    Volume,
    /// The pan bar.
    Pan,
}

/// Which of a track header's buttons a hover/click targets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum TrackButton {
    /// The solo button.
    Solo,
    /// The mute button.
    Mute,
    /// The output chip, which opens the output menu.
    Output,
}

/// A press held on a track header's empty area, the name row included — see
/// `Display::begin_track_drag` / `extend_track_drag` / `finish_track_drag`.
/// A preview: a line marks where the track would go, and the release commits
/// the move as one undo step. Released without passing the drag latch it is a
/// click, which did its work at the press.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TrackDrag {
    /// The track held.
    pub(super) track_idx: usize,
    /// The press point, for the drag latch.
    pub(super) origin: (f32, f32),
    /// Latched once the pointer has left the press point by
    /// `DRAG_THRESHOLD_PX`.
    pub(super) dragging: bool,
    /// The gap between lanes nearest the pointer (`ArrangerLayout::gap_at`):
    /// gap *n* is above track *n*, the last one below the last track.
    gap: usize,
}

impl TrackDrag {
    /// A press at `origin` on the header of `track_idx`.
    pub(super) fn new(track_idx: usize, origin: (f32, f32)) -> Self {
        Self {
            track_idx,
            origin,
            dragging: false,
            gap: track_idx,
        }
    }

    /// Follows the pointer to `gap`, once `past_threshold` has latched the
    /// drag.
    pub(super) fn extend(&mut self, gap: usize, past_threshold: bool) {
        self.dragging |= past_threshold;
        if self.dragging {
            self.gap = gap;
        }
    }

    /// The gap the track would drop into: `None` for a click, and for the
    /// two gaps beside the track, which leave it where it is.
    pub(super) fn drop_gap(&self) -> Option<usize> {
        let beside = self.gap == self.track_idx || self.gap == self.track_idx + 1;
        (self.dragging && !beside).then_some(self.gap)
    }

    /// The position the release moves the track to, `None` for no move. A
    /// gap below the track is one position less once the track is lifted.
    pub(super) fn drop_position(&self) -> Option<usize> {
        self.drop_gap()
            .map(|gap| gap - usize::from(gap > self.track_idx))
    }
}

/// In-progress vertical drag on an arranger track-header volume/pan bar.
/// `Some` only while the primary button is held after a press landed on a
/// bar — doubles as the drag-active flag, like the other drag states. Not
/// undoable — see `020-views-and-state.md`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TrackMixDrag {
    /// Track being adjusted.
    pub(super) track_idx: usize,
    /// Which bar.
    pub(super) param: TrackMixParam,
    /// Screen-space y of the press.
    pub(super) anchor_y: f32,
    /// The parameter's value at press time — a fader position (`0.0..=1.0`)
    /// for `Volume`, the raw pan (`-1.0..=1.0`) for `Pan`. The drag recomputes
    /// an absolute value from this each move rather than accumulating deltas.
    pub(super) anchor_value: f32,
    /// Last value sent to the sequencer, so an unchanged move sends nothing.
    pub(super) last_sent: f32,
}

/// In-progress drag on the piano roll's octave-legend column: a
/// horizontal drag zooms the rows, a vertical one scrolls, the grabbed row
/// moving with the (hidden) pointer — see `Display::extend_key_zoom_drag`.
/// `Some` only while the primary button is held — doubles as the drag-active
/// flag. View state only, never undone. Clip pane only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct KeyZoomDrag {
    /// Drops the drift of a one-axis hand movement, so a vertical scroll
    /// doesn't zoom and a zoom doesn't scroll.
    pub(super) axes: AxisFilter,
    /// Content row under the press (`NoteAreaGeom::row_at`), which each
    /// motion moves by its `dy`.
    pub(super) anchor_row: f32,
}

/// Separates a drag's two axes the way a hand means them (the octave-legend
/// zoom drag, `KeyZoomDrag`): from a smoothed recent speed per axis, the
/// dominant axis always passes and the other only when it is more than
/// [`MINOR_AXIS_RATIO`](Self::MINOR_AXIS_RATIO) of it — a deliberate
/// diagonal. The drift of a hand moving along one axis is dropped. Smoothed
/// (rather than judged per motion event, whose raw deltas are a pixel or two
/// and noisy) so one jittery frame can't hand the drag to the other axis.
/// With no history yet, the first [`START_PX`](Self::START_PX) of motion are
/// held back and judged as one, so a drag doesn't open with drift.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct AxisFilter {
    /// Smoothed recent horizontal speed, points per motion event.
    x: f32,
    /// Smoothed recent vertical speed, points per motion event.
    y: f32,
    /// Motion held back until it reaches `START_PX`; `None` once released.
    pending: Option<(f32, f32)>,
    /// Only ever the dominant axis, never both (`one_axis`).
    one_axis: bool,
}

impl AxisFilter {
    /// Share of the smoothed speed carried over to the next motion event.
    const DECAY: f32 = 0.8;
    /// How large the minor axis must be against the dominant one to count:
    /// below it (~27° off the axis) it is drift.
    const MINOR_AXIS_RATIO: f32 = 0.5;
    /// Motion, in points (summed over both axes), held back at the start of
    /// a drag to seed the speeds with a real direction.
    const START_PX: f32 = 6.0;

    /// A filter for a drag that is just beginning.
    pub(super) fn new() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            pending: Some((0.0, 0.0)),
            one_axis: false,
        }
    }

    /// A filter that passes only the dominant axis, never a diagonal: the
    /// arranger overview's drag, where a pan leaking into a zoom (or the
    /// reverse) shifts the whole view (`archive/590-arranger-overview.md`). Turning
    /// to the other axis still hands over, once its speed leads.
    pub(super) fn one_axis() -> Self {
        Self {
            one_axis: true,
            ..Self::new()
        }
    }

    /// Feeds one motion `(dx, dy)` and returns it with a drifting axis
    /// zeroed — `(0, 0)` while the opening motion is still held back, then
    /// all of it at once.
    pub(super) fn filter(&mut self, dx: f32, dy: f32) -> (f32, f32) {
        if let Some((px, py)) = self.pending {
            let (dx, dy) = (px + dx, py + dy);
            if dx.abs() + dy.abs() < Self::START_PX {
                self.pending = Some((dx, dy));
                return (0.0, 0.0);
            }
            self.pending = None;
            (self.x, self.y) = (dx.abs(), dy.abs());
            return self.keep_dominant(dx, dy);
        }
        self.x = self.x * Self::DECAY + dx.abs() * (1.0 - Self::DECAY);
        self.y = self.y * Self::DECAY + dy.abs() * (1.0 - Self::DECAY);
        self.keep_dominant(dx, dy)
    }

    /// `(dx, dy)` with an axis zeroed when the smoothed speeds call it drift.
    fn keep_dominant(&self, dx: f32, dy: f32) -> (f32, f32) {
        if self.one_axis {
            return if self.x >= self.y {
                (dx, 0.0)
            } else {
                (0.0, dy)
            };
        }
        let keep_x = self.x > self.y * Self::MINOR_AXIS_RATIO;
        let keep_y = self.y > self.x * Self::MINOR_AXIS_RATIO;
        (if keep_x { dx } else { 0.0 }, if keep_y { dy } else { 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uid(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn grab(track_idx: usize, n: u128, edge: ClipResizeEdge, ticks: (i32, i32)) -> ClipResizeDrag {
        ClipResizeDrag {
            track_idx,
            clip_id: uid(n),
            edge,
            ticks_at_press: ticks,
        }
    }

    /// Clips ending at 2400 on tracks 0, 1 and 3, one ending at 2401 on
    /// track 2, one starting at 0 on track 4.
    fn clips() -> Vec<(usize, Uuid, (i32, i32))> {
        vec![
            (0, uid(1), (0, 2400)),
            (1, uid(2), (480, 2400)),
            (2, uid(3), (0, 2401)),
            (3, uid(4), (0, 2400)),
            (4, uid(5), (0, 1200)),
        ]
    }

    fn marquee(tracks: (usize, usize), ticks: (i32, i32)) -> Option<TimeSelectionRect> {
        Some(TimeSelectionRect {
            start: ticks.0,
            end: ticks.1,
            track_start: tracks.0,
            track_end: tracks.1,
        })
    }

    /// Exact ties on the marqueed tracks follow; a near miss and a clip
    /// outside the track span do not.
    #[test]
    fn tied_clips_are_the_exact_ties_inside_the_marquee() {
        let grabbed = grab(0, 1, ClipResizeEdge::End, (0, 2400));
        let tied = tied_clips(clips().into_iter(), marquee((0, 2), (0, 4800)), grabbed);
        assert_eq!(tied, [(0, uid(1)), (1, uid(2))]);
    }

    #[test]
    fn tied_clips_match_the_grabbed_edge_only() {
        let grabbed = grab(0, 1, ClipResizeEdge::Start, (0, 2400));
        let tied = tied_clips(clips().into_iter(), marquee((0, 4), (0, 4800)), grabbed);
        assert_eq!(tied, [(0, uid(1)), (2, uid(3)), (3, uid(4)), (4, uid(5))]);
    }

    /// No marquee, a marquee without a tick range, or one that doesn't hold
    /// the grabbed clip: nothing is tied.
    #[test]
    fn tied_clips_need_a_marquee_holding_the_grabbed_clip() {
        let grabbed = grab(0, 1, ClipResizeEdge::End, (0, 2400));
        let alone: [(usize, Uuid); 0] = [];
        assert_eq!(tied_clips(clips().into_iter(), None, grabbed), alone);
        let vertical = marquee((0, 3), (1200, 1200));
        assert_eq!(tied_clips(clips().into_iter(), vertical, grabbed), alone);
        let other_tracks = marquee((1, 3), (0, 4800));
        assert_eq!(
            tied_clips(clips().into_iter(), other_tracks, grabbed),
            alone
        );
        let later = marquee((0, 3), (2400, 4800));
        assert_eq!(tied_clips(clips().into_iter(), later, grabbed), alone);
    }

    /// Feeds `moves` and returns the summed output.
    fn run(filter: &mut AxisFilter, moves: &[(f32, f32)]) -> (f32, f32) {
        moves.iter().fold((0.0, 0.0), |(sx, sy), &(dx, dy)| {
            let (fx, fy) = filter.filter(dx, dy);
            (sx + fx, sy + fy)
        })
    }

    #[test]
    fn sloppy_vertical_movement_drops_the_horizontal_drift() {
        let mut filter = AxisFilter::new();
        let moves: Vec<_> = (0..40)
            .map(|i| (if i % 3 == 0 { 2.0 } else { 0.5 }, 4.0))
            .collect();
        let (sx, sy) = run(&mut filter, &moves);
        assert_eq!(sx, 0.0);
        assert_eq!(sy, 160.0);
    }

    #[test]
    fn sloppy_horizontal_movement_drops_the_vertical_drift() {
        let mut filter = AxisFilter::new();
        let moves: Vec<_> = (0..40)
            .map(|i| (-4.0, if i % 2 == 0 { 1.0 } else { -1.0 }))
            .collect();
        let (sx, sy) = run(&mut filter, &moves);
        assert_eq!(sx, -160.0);
        assert_eq!(sy, 0.0);
    }

    #[test]
    fn the_opening_motion_is_held_back_then_released_whole() {
        let mut filter = AxisFilter::new();
        assert_eq!(filter.filter(0.5, 2.0), (0.0, 0.0));
        assert_eq!(filter.filter(0.5, 2.0), (0.0, 0.0));
        // Past `START_PX`: the held-back vertical motion arrives, its drift
        // doesn't.
        assert_eq!(filter.filter(0.5, 2.0), (0.0, 6.0));
    }

    #[test]
    fn a_diagonal_keeps_both_axes() {
        let mut filter = AxisFilter::new();
        let (sx, sy) = run(&mut filter, &[(3.0, 3.0); 20]);
        assert_eq!((sx, sy), (60.0, 60.0));
        // Nothing is lost to the opening hold-back.
    }

    #[test]
    fn one_axis_drops_a_diagonal_to_its_leading_axis() {
        let mut filter = AxisFilter::one_axis();
        let (sx, sy) = run(&mut filter, &[(2.0, 3.0); 20]);
        assert_eq!((sx, sy), (0.0, 60.0));
    }

    #[test]
    fn one_axis_still_hands_over_on_a_turn() {
        let mut filter = AxisFilter::one_axis();
        run(&mut filter, &[(0.0, 4.0); 20]);
        let (sx, _) = run(&mut filter, &[(4.0, 0.0); 20]);
        assert!(sx > 0.0);
        assert_eq!(filter.filter(4.0, 1.0), (4.0, 0.0));
    }

    #[test]
    fn one_jittery_event_does_not_switch_axes() {
        let mut filter = AxisFilter::new();
        run(&mut filter, &[(0.0, 4.0); 20]);
        // A single sideways twitch mid-scroll stays drift.
        assert_eq!(filter.filter(6.0, 0.0), (0.0, 0.0));
    }

    #[test]
    fn turning_from_one_axis_to_the_other_hands_over() {
        let mut filter = AxisFilter::new();
        run(&mut filter, &[(0.0, 4.0); 20]);
        let (sx, _) = run(&mut filter, &[(4.0, 0.0); 20]);
        assert!(sx > 0.0);
        // Settled on the new axis: everything passes.
        assert_eq!(filter.filter(4.0, 0.0), (4.0, 0.0));
    }

    /// A note drag of `drag` from a press on one note, latched or not.
    fn note_drag(drag: NoteDrag, dragging: bool) -> NoteMouseDrag {
        let id = Uuid::new_v4();
        NoteMouseDrag {
            pressed_id: id,
            origin: vec![(id, (0, 240, 60))],
            drag_id: 1,
            pressed_velocity: 100,
            press_tick: 0,
            press_note: 60,
            press_x: 0.0,
            press_y: 0.0,
            deferred_click_tick: None,
            dragging,
            drag,
            auditioned_pitch: 60,
            copy: false,
        }
    }

    const MOVED: NoteDrag = NoteDrag::Move {
        delta_ticks: 240,
        delta_pitch: 0,
    };

    /// ⌥ going down and up on a live move away from its press each send a
    /// step, and the step carries the copy; holding it sends nothing more.
    #[test]
    fn alt_changing_on_a_live_move_sends_a_step() {
        let mut drag = note_drag(MOVED, true);
        assert!(drag.set_copy(true));
        assert!(matches!(
            drag.step(),
            InputEvent::DragNotes { copy: true, .. }
        ));
        assert!(!drag.set_copy(true));
        assert!(drag.set_copy(false));
        assert!(matches!(
            drag.step(),
            InputEvent::DragNotes { copy: false, .. }
        ));
    }

    /// Before the drag latches, or back at its press, ⌥ is only noted: the
    /// next move's step carries it.
    #[test]
    fn alt_before_the_drag_moves_sends_no_step_but_is_kept() {
        let mut press = note_drag(MOVED, false);
        assert!(!press.set_copy(true));
        assert!(press.copy);
        let mut home = note_drag(MOVED.with_deltas(0, 0), true);
        assert!(!home.set_copy(true));
        assert!(home.copy);
    }

    #[test]
    fn a_resize_never_copies() {
        let mut drag = note_drag(NoteDrag::ResizeEnd { delta_ticks: 240 }, true);
        assert!(!drag.set_copy(true));
        assert!(!drag.copy);
    }

    const BEAT: i32 = min_clip_length_ticks();
    const BAR: i32 = 4 * BEAT;

    /// Where an edge drag of a loop at `region` lands with the pointer at
    /// `tick`, on a one-tick grid.
    fn edge_drag(edge: ClipEdge, region: (i32, i32), tick: i32) -> (i32, i32) {
        let mut drag = RegionDrag::new(RegionHandle::Edge(edge), (0.0, 0.0), region, 0);
        drag.extend(tick, 1, false).unwrap_or(region)
    }

    #[test]
    fn a_start_edge_stops_at_zero_and_a_beat_before_the_end() {
        let start = |tick| edge_drag(ClipEdge::Start, (BAR, 3 * BAR), tick);
        assert_eq!(start(2 * BAR), (2 * BAR, 3 * BAR));
        assert_eq!(start(-BAR), (0, 3 * BAR));
        // Dragged past the end, it still stops a beat before it.
        assert_eq!(start(5 * BAR), (3 * BAR - BEAT, 3 * BAR));
    }

    #[test]
    fn an_end_edge_stops_a_beat_after_the_start() {
        let end = |tick| edge_drag(ClipEdge::End, (BAR, 3 * BAR), tick);
        assert_eq!(end(5 * BAR), (BAR, 5 * BAR));
        // Dragged past the start, it still stops a beat after it.
        assert_eq!(end(0), (BAR, BAR + BEAT));
    }

    #[test]
    fn a_body_drag_keeps_the_length_and_stops_at_zero() {
        let region = (BAR, 3 * BAR);
        assert_eq!(region_body_target(2 * BAR, region, BAR), (2 * BAR, 4 * BAR));
        // Snapped to the grid.
        assert_eq!(
            region_body_target(2 * BAR + 100, region, BAR),
            (2 * BAR, 4 * BAR)
        );
        // The left wall stops the whole loop, length kept.
        assert_eq!(region_body_target(-3 * BAR, region, BAR), (0, 2 * BAR));
    }

    #[test]
    fn a_body_drag_keeps_the_grab_offset() {
        // Pressed a beat into a loop at bar 2, then moved a bar right.
        let mut drag = RegionDrag::new(RegionHandle::Body, (0.0, 0.0), (BAR, 3 * BAR), BAR + BEAT);
        assert_eq!(
            drag.extend(2 * BAR + BEAT, BAR, true),
            Some((2 * BAR, 4 * BAR))
        );
    }

    #[test]
    fn a_body_press_sends_nothing_until_past_the_threshold() {
        let mut drag = RegionDrag::new(RegionHandle::Body, (0.0, 0.0), (BAR, 3 * BAR), BAR);
        assert_eq!(drag.extend(2 * BAR, BAR, false), None);
        assert!(!drag.dragging, "still a click: the release scrubs");
        assert_eq!(drag.extend(2 * BAR, BAR, true), Some((2 * BAR, 4 * BAR)));
        // Latched: back inside the threshold still drags.
        assert_eq!(drag.extend(BAR, BAR, false), Some((BAR, 3 * BAR)));
    }

    #[test]
    fn an_edge_press_drags_at_once_and_sends_only_changes() {
        let mut drag = RegionDrag::new(
            RegionHandle::Edge(ClipEdge::End),
            (0.0, 0.0),
            (0, 2 * BAR),
            2 * BAR,
        );
        assert!(drag.dragging);
        // Within the grid step the end already sits on: nothing to send.
        assert_eq!(drag.extend(2 * BAR + 100, BAR, false), None);
        assert_eq!(drag.extend(3 * BAR - 100, BAR, false), Some((0, 3 * BAR)));
        assert_eq!(drag.extend(3 * BAR + 100, BAR, false), None);
    }

    /// A marker press that never passes the latch is a click: no drop.
    #[test]
    fn a_dragged_track_drops_into_the_gap_under_the_pointer() {
        let drop = |gap| {
            let mut drag = TrackDrag::new(2, (0.0, 0.0));
            drag.extend(gap, true);
            (drag.drop_gap(), drag.drop_position())
        };
        assert_eq!(drop(0), (Some(0), Some(0)));
        assert_eq!(drop(1), (Some(1), Some(1)));
        // The gaps on either side of the track leave it where it is.
        assert_eq!(drop(2), (None, None));
        assert_eq!(drop(3), (None, None));
        // Below it, lifting the track out moves every gap up one.
        assert_eq!(drop(4), (Some(4), Some(3)));
        assert_eq!(drop(5), (Some(5), Some(4)));
    }

    #[test]
    fn a_header_press_moves_nothing_until_past_the_threshold() {
        let mut drag = TrackDrag::new(2, (0.0, 0.0));
        drag.extend(0, false);
        assert_eq!(drag.drop_position(), None);
        drag.extend(0, true);
        // Latched for good, back near the press point too.
        drag.extend(1, false);
        assert_eq!(drag.drop_position(), Some(1));
    }

    #[test]
    fn a_marker_press_without_a_drag_drops_nothing() {
        let mut drag = MarkerDrag::new(StripFlag::Marker(2), (0.0, 0.0), 1920, 1925, (0, i32::MAX));
        drag.extend(4000, 240, false);
        assert_eq!(drag.target, 1920);
        assert_eq!(drag.drop_tick(), None);
    }

    /// Past the latch the flag follows the hand, keeping where it was
    /// grabbed, snapped to the grid and held at 0.
    #[test]
    fn a_marker_drag_snaps_keeps_its_grab_and_stops_at_zero() {
        let mut drag = MarkerDrag::new(StripFlag::Marker(2), (0.0, 0.0), 1920, 2000, (0, i32::MAX));
        drag.extend(2000 + 970, 480, true);
        assert_eq!(drag.drop_tick(), Some(2880));
        // Latched: a move back inside the threshold still drags.
        drag.extend(2000 - 5000, 480, false);
        assert_eq!(drag.drop_tick(), Some(0));
        drag.extend(2000, 480, false);
        assert_eq!(drag.drop_tick(), None, "back where it started");
    }

    /// A section flag steps from bar line to bar line and stops at the ends
    /// of its room (`archive/740-tempo-sections.md` decision 3).
    #[test]
    fn a_section_drag_stays_in_its_room() {
        let from = 4 * BAR;
        let mut drag = MarkerDrag::new(
            StripFlag::Section(from),
            (0.0, 0.0),
            from,
            from + 100,
            (2 * BAR, 7 * BAR),
        );
        drag.extend(from + 100 + BAR / 3, BAR, true);
        assert_eq!(drag.drop_tick(), None, "nearer its own bar");
        drag.extend(from + 2 * BAR, BAR, true);
        assert_eq!(drag.drop_tick(), Some(6 * BAR));
        drag.extend(20 * BAR, BAR, true);
        assert_eq!(drag.drop_tick(), Some(7 * BAR));
        drag.extend(0, BAR, true);
        assert_eq!(drag.drop_tick(), Some(2 * BAR));
    }
}
