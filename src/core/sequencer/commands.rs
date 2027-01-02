//! The [`SequencerCommand`] enum — the `"sequencer"` thread's inbound command
//! vocabulary. Handled in `event_handlers/sequencer_handler.rs`; see that file
//! and `050-undo-redo.md`.

use std::sync::Arc;

use crossbeam_channel::Sender;
use uuid::Uuid;

use crate::core::agent::{AgentReply, AgentRequest};
use crate::core::input_event::{CaptureFrame, TimeSelectionRect};
use crate::core::midi::message::Controller;
use crate::core::project::{LibraryChange, ProjectAction, SaveOutcome};
use crate::core::sequencer::{AudioExportOutcome, PassStep, TempoGesture};
use crate::core::time::Meter;
use crate::core::view_state::Pane;
use crate::models::clip::{Clip, ClipEdge, NoteDrag};
use crate::models::knobs::{ParamId, PluginParam};
use crate::models::markers::MarkerChange;
use crate::models::performance_lane::{KeyLength, KeybedSize};
use crate::models::tempo_map::SectionChange;
use crate::models::track::TrackOutput;

/// Everything the `"sequencer"` thread can be asked to do, other than the
/// transport-only subset ([`TransportCommand`](crate::core::transport::TransportCommand)).
///
/// One stream, one `select!` arm: `handle_sequencer_command` in
/// `event_handlers/sequencer_handler.rs` matches every variant. Variants that
/// mutate persisted data go through the undo system — they build a
/// [`SequencerEdit`](crate::core::sequencer::SequencerEdit) and record it (see
/// `050-undo-redo.md`); the rest call a `Sequencer` method / workflow helper
/// directly. The doc on each variant notes which, and anything a reader would
/// otherwise get wrong; a bare name with an obvious effect gets a short line.
///
/// Senders are stateless (`080-conventions.md`): the operand resolution
/// (range vs. selected clip, running vs. stopped) lives in the handler, not the
/// caller.
pub(crate) enum SequencerCommand {
    // --- Clip lifecycle ---
    /// Enter the selected clip's piano roll (`Arranger` → `Clip`).
    EnterClip,
    /// Leave the clip view (`Clip` → `Arranger`).
    ExitClip,
    /// Give the keyboard to `pane` — a click in the unfocused one of the two
    /// docked panes. Only the focus (`ViewState` `Arranger` ⇄ `Clip`) moves;
    /// nothing is shown or hidden. See `archive/210-docked-clip-panel.md`.
    FocusPane(Pane),
    /// The capture action (the `/` key): commit what was just played to a new clip,
    /// or insert it into the lead clip — the last pass while running, the
    /// detected phrase while stopped. See `sequencer_handler.rs` and
    /// `220-capture-without-pending-view.md`. An arranger marquee with a tick
    /// range frames a new clip instead of the loop, and it or the clip view's
    /// span punches in a running insert (`archive/470-marquee-capture.md`,
    /// [`Sequencer::capture_framing`](super::Sequencer::capture_framing)).
    Commit {
        /// The focused pane's time selection, if any.
        frame: Option<CaptureFrame>,
    },
    /// `,`/`.`: step the clip the last running `/` made to the pass before
    /// or after the one it shows, amending that commit's undo step
    /// (`archive/540-earlier-pass.md`). Refused with a footer line unless that
    /// commit is the newest undo step.
    StepPass(PassStep),
    /// Place the clip cursor at an absolute tick — the clip-view equivalent of
    /// a timeline click. Held to where the clip's end can go, a bar past it
    /// (`Sequencer::click_selected_clip_cursor`).
    CommitClipClickByTicks(i32),

    // --- Clip operations ---
    /// Inserts empty clips (`PasteClipsEdit::empty_clips`, one undo step):
    /// over the marquee's tick range on every track it spans when
    /// `time_bounds` has one, otherwise one bar from the cursor on the
    /// selected track. A no-op when any of them would overlap a clip (all or
    /// nothing, as in Ableton). Backs `⇧⌘+M` in the Arranger.
    InsertEmptyClip {
        /// The marquee selection, or `None` for one bar at the cursor.
        time_bounds: Option<TimeSelectionRect>,
    },
    /// Removes clips: an Ableton-style carve-out of the marquee's tick range
    /// across the marqueed tracks — every clip overlapping the range is
    /// trimmed or split so only the parts outside it survive
    /// (`DeleteInRangeEdit::from_track_span`), no rippling, a gap is left.
    /// Marquee-only, like `DuplicateClips`: there is no selected-clip
    /// fallback, the view never sends `Delete`/`Backspace` without a time
    /// selection. Backs `Delete`/`Backspace` in the Arranger.
    RemoveClips {
        /// The marquee selection.
        rect: TimeSelectionRect,
    },
    /// Splits clips at the current cursor tick (`SplitClipsEdit`). `Some(rect)`
    /// splits every clip on the marqueed tracks that overlaps the marquee's
    /// tick range and actually contains the cursor; `None` splits just the
    /// selected clip, no-op if nothing is selected or the cursor isn't
    /// strictly inside it — the one remaining range-or-selected-clip
    /// binding. Backs `⌘+E`.
    SplitClips {
        /// The marquee selection, or `None` to fall back to the selected clip.
        time_bounds: Option<TimeSelectionRect>,
    },
    /// Ableton/Bitwig-style "Insert Silence": inserts `end - start` ticks of
    /// empty time at `start`, across all tracks. Every clip starting at or
    /// after `start` moves right by that amount; any clip straddling
    /// `start` is split there first (`InsertSilenceEdit` reuses
    /// `SplitClipsEdit` for this) so its right-hand half moves along with
    /// everything else. No-ops if nothing needs to move.
    InsertSilenceInRange {
        /// Start tick of the range.
        start: i32,
        /// End tick of the range.
        end: i32,
    },
    /// The exact opposite of `InsertSilenceInRange` — "Delete Time": carves
    /// `[start, end)` out of every track non-rippling (`DeleteInRangeEdit`,
    /// reused verbatim), then shifts every clip at or after `end` left by
    /// `end - start` to close the gap it left behind (`DeleteTimeEdit`).
    /// No-ops if there is nothing to carve or shift.
    DeleteTimeInRange {
        /// Start tick of the range.
        start: i32,
        /// End tick of the range.
        end: i32,
    },
    /// Ableton-style "Duplicate Time" — the **Shift+⌘+D** global form:
    /// inserts `end - start` ticks of empty time at `end` — pushing every
    /// clip at or after `end` right on every track, splitting any straddler
    /// (`InsertSilenceEdit`) — then drops a copy of the `[start, end)` slice
    /// of every overlapping clip on every track into the freed span
    /// (`PasteClipsEdit`). Nothing is carved/destroyed — the gap is pre-cleared.
    /// The Arranger time selection then advances to `[end, 2*end - start)` so
    /// repeated presses chain down the timeline. No-ops if the range overlaps no
    /// clip on any track.
    DuplicateTimeInRange {
        /// Start tick of the range.
        start: i32,
        /// End tick of the range.
        end: i32,
    },
    /// Plain **⌘+D** — "Duplicate Clips" (`DuplicateClipsEdit`, a
    /// `PasteClipsEdit` anchored at the marquee's `end`): pastes the
    /// `[start, end)` slice of every overlapping clip on the marqueed tracks
    /// at `original + width`, carving out whatever already sits in the
    /// destination span on those tracks (the copy wins). Nothing is shifted
    /// and tracks outside the marquee are untouched — contrast
    /// `DuplicateTimeInRange`. The marquee then advances onto the copy so
    /// repeated presses chain. Marquee-only: no selected-clip fallback.
    /// No-ops if the marquee overlaps no clip.
    DuplicateClips {
        /// The marquee selection driving the track/tick span duplicated.
        rect: TimeSelectionRect,
    },
    /// **⌘+J** — "Merge Clips" (`PasteClipsEdit::merging`, Ableton's
    /// Consolidate): bakes the marquee into one clip per marqueed track,
    /// spanning exactly its tick range, carving what it replaces.
    /// No-ops if the marquee overlaps no clip or the merge would change
    /// nothing. With no marquee spanning time, it crops the lead clip in place, as
    /// [`CropClip`](Self::CropClip), and with one over exactly one clip, that clip.
    MergeClips {
        /// The marquee selection, if any.
        time_bounds: Option<TimeSelectionRect>,
    },
    /// Copies the portion of every clip on every track intersecting the time
    /// selection into the session clipboard (see `sequencer/clipboard.rs`).
    /// Bypasses the marquee's track range — always every track
    /// (`Shift+⌘+C`). Marquee-only, like `RemoveClips`: there is no
    /// selected-clip fallback, the view never sends this without a time
    /// selection. Not undoable — copying is not a data mutation.
    CopyClips {
        /// Grid-snapped, normalized time selection start tick (inclusive).
        start: i32,
        /// Grid-snapped, normalized time selection end tick (exclusive).
        end: i32,
    },
    /// Cut: copies the time selection into the session clipboard exactly like
    /// `CopyClips` with `Some` bounds, then carves `[start, end)` out across
    /// all tracks (`DeleteInRangeEdit`). Bypasses the marquee's track range,
    /// like `CopyClips` (`Shift+⌘+X`). Marquee-only, like `RemoveClips`:
    /// there is no selected-clip fallback, the view never sends this without
    /// a time selection. The clipboard fill is not undoable; the deletion is.
    CutClips {
        /// Grid-snapped, normalized time selection start tick (inclusive).
        start: i32,
        /// Grid-snapped, normalized time selection end tick (exclusive).
        end: i32,
    },
    /// Plain `⌘+C`: copies the tick-range intersection of every clip on
    /// the marqueed tracks into the session clipboard (see
    /// `sequencer/clipboard.rs::copy_clips_scoped_to_clipboard`). Distinct
    /// from `CopyClips` (`Shift+⌘+C`), which always spans every track
    /// regardless of the marquee. Marquee-only, like `RemoveClips`: no
    /// selected-clip fallback. Not undoable.
    CopyClipsScoped {
        /// The marquee selection.
        rect: TimeSelectionRect,
    },
    /// Plain `⌘+X`: copies exactly like `CopyClipsScoped`, then carves
    /// the marquee rectangle out of the marqueed tracks
    /// (`DeleteInRangeEdit::from_track_span`, the exact edit `RemoveClips`
    /// uses). Distinct from `CutClips` (`Shift+⌘+X`), which always
    /// carves across every track. Marquee-only, like `RemoveClips`: no
    /// selected-clip fallback. The clipboard fill is not undoable; the
    /// deletion is.
    CutClipsScoped {
        /// The marquee selection.
        rect: TimeSelectionRect,
    },
    /// Pastes the clipboard at the cursor tick (`PasteClipsEdit`). Each piece
    /// goes back on its absolute source track. Existing clips under a pasted
    /// clip are carved out Ableton-style, exactly like `RemoveClips`.
    PasteClips,
    /// `⇧⌘V`, Paste Time: `PasteClips` inserting instead of overwriting
    /// (`DuplicateTimeEdit::pasting`). Everything at or after the cursor
    /// moves right by the clipboard's span on every track first, then the
    /// paste lands in the gap.
    PasteTime,
    /// Stretches the selected clip one bar longer (`direction > 0`) or shorter,
    /// retiming its notes to fill the new length — and, when it is the only
    /// clip, the global tempo with it (`RetimeClipEdit::rescale_selected`, undoable).
    /// Bound to `⌥=`/`⌥-` in `Clip`.
    RescaleSelectedClipTempo(i32),
    /// `M` in the Arranger: splits every clip on the marqueed tracks that
    /// overlaps the marquee's tick range at its edges and flips the mute flag
    /// on every piece that ends up fully inside the range
    /// (`MuteInRangeEdit::from_track_span`) — mute all if any is unmuted,
    /// otherwise unmute all. Marquee-only, like `RemoveClips`: no
    /// selected-clip fallback. Undoable.
    MuteClipsInRange {
        /// The marquee selection.
        rect: TimeSelectionRect,
    },
    /// `⌥↑`/`⌥↓` in the Arranger (`⇧` for an octave): moves every note in
    /// the clips the marquee covers whole, on its tracks, by `semitones`
    /// (`TransposeClipsEdit::from_marquee`, undoable). Refused with a footer
    /// line when the marquee cuts through a clip, covers no clip with
    /// notes, or a note would leave MIDI's range
    /// (`archive/500-marquee-transpose.md`).
    TransposeClips {
        /// The marquee selection.
        rect: TimeSelectionRect,
        /// Signed: `±1` or `±12`.
        semitones: i32,
    },

    // --- Clip cursor and region ---
    /// Move the selected clip's cursor by a signed tick amount.
    NudgeClipCursor(i32),
    /// Move the selected clip's cursor to the next/previous grid boundary.
    /// In `Clip` the view resolves the grid — the zoom-adaptive snap,
    /// `Display::cursor_grid_ticks`, the mouse's grid while it snaps — the
    /// arranger's `MoveCursorByGrid` pattern; the input handler's own step
    /// is a 16th.
    NudgeClipCursorByGrid {
        /// Signed step: `±` one grid unit, in ticks.
        step_ticks: i32,
    },
    /// Jump the selected clip's cursor to its region start.
    MoveClipCursorToStart,
    /// Jump the selected clip's cursor to its region end.
    MoveClipCursorToEnd,
    /// The clip view's `⌥Space`: restart playback from the lead clip's
    /// cursor, in the pass under the arranger cursor, leaving the arranger
    /// cursor where it is. A no-op with no lead clip.
    PlayFromClipCursor,
    // --- Event editing ---
    /// `←`/`→` (`⇧` for `length`) on the selected notes, as the view
    /// resolved it (`InputEvent::NudgeNotes`): `onto_grid`, the earliest
    /// note's start to the next grid line of `step_ticks`, the rest moving
    /// with it (`Clip::time_nudge`), or each note's end to its own
    /// (`Clip::length_nudge`); else moved by `step_ticks`, the fine nudge.
    /// `NudgeNotesEdit`, undoable, a press of a run.
    NudgeSelectedEvents {
        /// Signed step, in ticks.
        step_ticks: i32,
        /// The ends, not the starts.
        length: bool,
        /// Onto the grid lines of `step_ticks`, rather than by it.
        onto_grid: bool,
    },
    /// Transpose the selected events by a signed number of semitones
    /// (`NudgeNotesEdit`, undoable, a press of a run); previews the resulting
    /// pitch.
    TransposeSelectedEvents(i32),
    /// Delete every selected event (`DeleteSelectedEventsEdit`, undoable).
    DeleteSelectedEvents,
    /// Duplicate the selected notes as a paste (`InsertNotesEdit::duplicating_selection`,
    /// undoable): one `span` length later, or flush after the selection with
    /// none.
    DuplicateSelectedEvents {
        /// The piano roll's duplicate span `(start, end)` in event ticks;
        /// `None` lays the copies flush after the selection.
        span: Option<(i32, i32)>,
    },
    /// `⌘+C` in the clip view: copies the selected notes into the note
    /// clipboard (see `sequencer/clipboard.rs`). A no-op with nothing
    /// selected. Not undoable — copying is not a data mutation.
    CopyNotes,
    /// `⌘+X` in the clip view: `CopyNotes`, then deletes the selected
    /// notes (`DeleteSelectedEventsEdit`, undoable).
    CutNotes,
    /// `⌘+V` in the clip view: pastes the note clipboard into the lead
    /// clip with its earliest note at the clip cursor (`InsertNotesEdit`,
    /// undoable).
    PasteNotes,
    /// Toggles mute on every selected event (its `NoteOn` and paired
    /// `NoteOff` together): mute all if any is unmuted, otherwise unmute all
    /// — same toggle rule as `MuteClipsInRange`, scoped to events instead of
    /// whole clips (`MuteSelectedEventsEdit`, undoable). Bound to `M` in
    /// `Clip` with notes selected; the only other `M` binding is the
    /// Arranger's marquee mute.
    MuteSelectedEvents,
    /// Quantize the selected events; with none selected, the notes starting
    /// in `span`; without one either, the whole clip window
    /// (`QuantizeEventsEdit`, undoable — see `070-quantization.md`). With no
    /// note there, or none that would move, a footer line says so and nothing
    /// is recorded. Bound to `Q` in `Clip`.
    QuantizeEvents {
        /// The piano roll's time selection `(start, end)`, if any.
        span: Option<(i32, i32)>,
    },
    /// Quantize the notes starting in the marquee, on its tracks, or with no
    /// marquee spanning time every note in the lead clip's window, whatever
    /// is selected in a clip (`QuantizeRangeEdit`, undoable). With no such
    /// note, or none that would move, a footer line says so and nothing is
    /// recorded. Bound to `Q` in the Arranger.
    QuantizeRange {
        /// The marquee selection, if any.
        time_bounds: Option<TimeSelectionRect>,
    },
    /// Crop the lead clip to its window (`CropClipEdit`, undoable), nothing
    /// recorded when the window hides nothing and starts on a bar line of the
    /// clip's own grid. Bound to `⌘J` in `Clip`; the Arranger's `⌘J` is
    /// [`MergeClips`](Self::MergeClips).
    CropClip,
    /// `Delete` in a wheel's lane: clears `controller` over the event-tick
    /// span `start..end` of the lead clip, back to rest
    /// (`ClearControllerSpanEdit`, undoable — see `archive/380-wheel-lane.md`
    /// decision 18). Nothing is recorded when the span would change nothing.
    ClearControllerSpan {
        /// The controller the lane shows.
        controller: Controller,
        /// The span's start, event ticks.
        start: i32,
        /// The span's end (exclusive), event ticks.
        end: i32,
    },
    /// `Delete` in a knob's lane: removes `param`'s moves on the track
    /// `track_idx` in `start..end`, so the value before them holds
    /// (`ClearAutomationSpanEdit`, undoable — `archive/730-track-automation.md`
    /// decision 21). Nothing is recorded when there are none.
    ClearAutomationSpan {
        /// The track.
        track_idx: usize,
        /// The parameter the lane shows.
        param: PluginParam,
        /// The span's start, arrangement ticks.
        start: i32,
        /// The span's end (exclusive), arrangement ticks.
        end: i32,
    },
    /// Click-to-select in `Clip`: `Some(id)` replaces the whole
    /// selection with that one event; `None` (empty-grid click) deselects
    /// everything. Selecting sounds nothing: the view auditions a pressed
    /// note at the press (`InputEvent::PreviewNote`).
    SelectClipEvent(Option<Uuid>),
    /// Marquee (rubber-band) select: replaces the selection with every
    /// `NoteOn` event overlapping the given tick/note rectangle. Sent
    /// continuously while a drag is in progress (see `Display::forward_input_event`).
    SelectEventsInRect {
        /// Low tick bound of the selection rectangle.
        tick_min: i32,
        /// High tick bound of the selection rectangle.
        tick_max: i32,
        /// Low note-number bound of the selection rectangle.
        note_min: u8,
        /// High note-number bound of the selection rectangle.
        note_max: u8,
    },
    /// Select every `NoteOn` event in the current clip.
    SelectAllEvents,
    /// Drop the whole event selection, and publish the empty selection
    /// (`SharedAtomics::has_event_selection`).
    ClearEventSelection,
    /// ⌘+drag velocity gesture: nudges the velocity of exactly
    /// `event_ids` (not necessarily the current selection — see
    /// `Display::begin_velocity_drag`) by a relative amount. Sent
    /// continuously while the drag is in progress; `drag_id` lets the undo
    /// stack coalesce every nudge from one drag into a single step.
    DragEventsVelocity {
        /// The events the gesture targets — not necessarily the current selection.
        event_ids: Vec<Uuid>,
        /// Signed relative amount.
        nudge: i32,
        /// Identifies the drag so the undo stack coalesces its nudges into one step.
        drag_id: u64,
    },
    /// Double-click on empty piano-roll grid: one note into the lead clip at
    /// event tick `tick` and `pitch` (`InsertNotesEdit`, undoable). It becomes
    /// the selection and is auditioned. The view resolves the snapped tick and
    /// the last-used `length`/`velocity`; the model clamps them into the clip.
    InsertNote {
        /// Event tick of the note's start, grid-snapped by the view.
        tick: i32,
        /// Note length in ticks.
        length: i32,
        /// Note number.
        pitch: i32,
        /// Note velocity.
        velocity: i32,
    },
    /// A note move / resize drag in the piano roll, applied live: sent on
    /// each pointer move that changes it, `drag` being the whole drag from
    /// the press (`DragNotesEdit`, undoable, `drag_id`'s steps merge into
    /// one step). Targets exactly `event_ids`; never changes the selection.
    DragNotes {
        /// The dragged notes' `NoteOn` ids.
        event_ids: Vec<Uuid>,
        /// The whole drag so far, from the press.
        drag: NoteDrag,
        /// ⌥ is held on a move: copies of the notes stay where they were
        /// (`archive/460-copy-drag.md` § Phase 2).
        copy: bool,
        /// Identifies the gesture so its steps merge into one undo step.
        drag_id: u64,
    },
    /// Audition `note` at `velocity` on the selected track
    /// (`Sequencer::preview_pitch`) — a note move drag's pitch change, before
    /// anything is committed.
    PreviewNote {
        /// Note number.
        note: u8,
        /// Note velocity.
        velocity: u8,
    },

    // --- Track ---
    /// Select the next track, wrapping.
    SelectNextTrack,
    /// Select the previous track, wrapping.
    SelectPrevTrack,
    /// Mouse-driven track selection: selects the track at `idx` directly,
    /// e.g. a click on an arranger lane. No-ops on an out-of-range index.
    SelectTrackAt(usize),
    /// A click in an arranger lane: the cursor to `tick`, then the track and
    /// the clip under the cursor selected. One command, so the clip view
    /// never opens the clip around the cursor's old place.
    PlaceCursorOnTrack {
        /// The clicked lane's track. Out of range, only the cursor moves.
        track_idx: usize,
        /// Absolute tick, snapped by the view.
        tick: i32,
    },
    /// Set a track's output routing (a MIDI channel or a hosted instrument
    /// plugin — see [`TrackOutput`]). Sent from the track header's output
    /// menu and the browser panel's Plugins category. Answered with
    /// `UiEvent::TrackOutputsChanged`.
    SetTrackOutput {
        /// Target track index.
        track: usize,
        /// The new routing.
        output: TrackOutput,
    },
    /// Sets a track's mixer volume (dB) or stereo balance (`-1.0`..=`1.0`).
    /// Direct mutation of the shared [`TrackMixAtomics`](crate::core::shared_atomics::TrackMixAtomics)
    /// — not undoable, like region length. Sent continuously while the arranger
    /// track-header bar is dragged. Out-of-range indices no-op.
    SetTrackVolume {
        /// Target track index; out-of-range is a no-op.
        track_idx: usize,
        /// New volume in dB.
        volume_db: f32,
    },
    /// Companion to [`SetTrackVolume`](Self::SetTrackVolume) for stereo
    /// balance; same not-undoable, drag-continuous story.
    SetTrackPan {
        /// Target track index; out-of-range is a no-op.
        track_idx: usize,
        /// New stereo balance in `[-1.0, 1.0]`.
        pan: f32,
    },
    /// Flips a track's mute / solo. Direct mutation of the shared
    /// [`TrackMixAtomics`](crate::core::shared_atomics::TrackMixAtomics) — not
    /// undoable, like volume/pan and metronome mute. On a change that silences a
    /// track mid-playback the sequencer also releases its sounding notes.
    /// Out-of-range indices no-op.
    ToggleTrackMute {
        /// Target track index; out-of-range is a no-op.
        track_idx: usize,
    },
    /// Solo counterpart of [`ToggleTrackMute`](Self::ToggleTrackMute).
    ToggleTrackSolo {
        /// Target track index; out-of-range is a no-op.
        track_idx: usize,
    },
    /// Stores a fresh plugin-state blob on the instrument of the track in
    /// engine slot `slot` so the next project save persists it. No-op if no
    /// track holds the slot or it is not routed to an instrument. A blob that
    /// differs rewrites the crash recovery copy (`archive/410-crash-recovery.md`
    /// decision 7). See `130-plugin-host.md`.
    SetTrackInstrumentState {
        /// The track's engine slot (`Track::slot`).
        slot: usize,
        /// Opaque plugin-state blob.
        state: Arc<[u8]>,
    },
    /// Adds an empty MIDI track at `track_idx` (after the selected one when
    /// `None`) as one undo step (`AddTrackEdit`). Refused at `MAX_TRACKS`,
    /// with a footer message.
    AddTrack {
        /// Where the track goes; `None` = after the selected track.
        track_idx: Option<usize>,
    },
    /// Removes `track_idx` (the selected track when `None`) as one undo step
    /// (`RemoveTrackEdit`). Refused on the last remaining track, with a
    /// footer message.
    RemoveTrack {
        /// The track to remove; `None` = the selected track.
        track_idx: Option<usize>,
    },
    /// A track header dropped at another place: move the track at `from` to
    /// position `to` as one undo step (`MoveTrackEdit`).
    MoveTrack {
        /// The track's position.
        from: usize,
        /// Where it goes.
        to: usize,
    },
    /// Names `track_idx` `name` as one undo step (`RenameTrackEdit`); `None`
    /// goes back to the track's number. Nothing when the name is unchanged.
    RenameTrack {
        /// The track to rename.
        track_idx: usize,
        /// Its new name, already through `track_name_from_input`.
        name: Option<String>,
    },
    /// Knob `knob` of `track_idx` drives plugin parameter `param` instead
    /// (none for `None`), as one undo step (`SetKnobParamEdit`). Refused on
    /// a parameter another knob of the track holds — the view checks first,
    /// naming the parameter in the footer.
    SetKnobParam {
        /// The knob's track.
        track_idx: usize,
        /// Which knob, `0..KNOB_COUNT`.
        knob: usize,
        /// The parameter it is to drive.
        param: Option<ParamId>,
    },
    /// The hand took hold of knob `knob` of `track_idx`: playback lets go of
    /// its parameter until [`ReleaseKnob`](Self::ReleaseKnob)
    /// (`archive/400-parameter-knobs.md` decision 6), and while running a ride
    /// begins from where it stood (`archive/730-track-automation.md` decision 11).
    HoldKnob {
        /// The knob's track.
        track_idx: usize,
        /// Which knob, `0..KNOB_COUNT`.
        knob: usize,
        /// Where the knob stood, normalized, if known.
        start: Option<f64>,
        /// The `clock_tick` the turn began on.
        tick: i32,
    },
    /// The hand let go of knob `knob` of `track_idx`.
    ReleaseKnob {
        /// The knob's track.
        track_idx: usize,
        /// Which knob, `0..KNOB_COUNT`.
        knob: usize,
        /// The `clock_tick` it let go on.
        tick: i32,
    },
    /// The hand turned knob `knob` of `track_idx` to `value` — a drag in the
    /// knob panel, or the parameter's control in the plugin's editor; the
    /// view has set the parameter already. Not undoable, like volume and
    /// pan, but a change for the unsaved prompt (`archive/400-parameter-knobs.md`
    /// decision 9), and in a turn while running, a move for the ride.
    SetKnobValue {
        /// The knob's track.
        track_idx: usize,
        /// Which knob, `0..KNOB_COUNT`.
        knob: usize,
        /// The parameter's normalized value, `0.0..=1.0`.
        value: f64,
        /// The `clock_tick` it landed on.
        tick: i32,
    },

    /// The plugin on `track_idx` changed its state (a preset, its dirty
    /// flag, a turn in its editor of a parameter no knob holds): a change
    /// for the unsaved prompt (`060-persistence.md` § Unsaved changes).
    PluginStateChanged {
        /// The plugin's track.
        track_idx: usize,
    },

    // --- Arranger performance lane ---
    /// Arms the physical MIDI keyboard for bar-jump triggering instead of
    /// normal note capture — mirrors `SelectTrackAt`, but there's only one
    /// lane so it takes no index.
    SelectPerformanceLane,
    /// `Esc` on the armed lane: drop its run (`110-performance-lane.md`
    /// § Dropping the run). Nothing unarmed.
    DropPerformanceRun,

    // --- Region ---
    /// Mouse drag-resize of a clip's right edge to an absolute target tick.
    /// Sent continuously while the drag is in progress — see
    /// `Display::extend_clip_resize_drag`. Each is a `ResizeClipEdit`; one
    /// drag's share `drag_id` and merge into one undo step.
    ResizeSelectedClipRegionEnd {
        /// Grid-snapped absolute tick the edge is dragged to.
        target_tick: i32,
        /// The drag gesture.
        drag_id: u64,
        /// The clips whose edge moves with the grabbed one — `(track, clip)`
        /// pairs, fixed at the press (`Display::tied_clips`); empty to move
        /// only the selected clip.
        tied: Vec<(usize, Uuid)>,
    },
    /// Mouse drag-resize of a clip's left edge to an absolute target tick.
    ResizeSelectedClipRegionStart {
        /// Grid-snapped absolute tick the edge is dragged to.
        target_tick: i32,
        /// The drag gesture.
        drag_id: u64,
        /// The clips whose edge moves with the grabbed one — `(track, clip)`
        /// pairs, fixed at the press (`Display::tied_clips`); empty to move
        /// only the selected clip.
        tied: Vec<(usize, Uuid)>,
    },
    /// The clip view's window band drag, released: move the lead clip's
    /// window `edge` to `tick`, in event ticks
    /// (`Sequencer::selected_clip_marker_at`), as one `ResizeClipEdit`.
    /// `archive/290-framing-a-take.md` § Phase 1.
    SetClipWindowEdge {
        /// The edge the band handle moved.
        edge: ClipEdge,
        /// Grid-snapped event tick the handle was released at.
        tick: i32,
    },
    /// Enter in the arranger or the clip view: fit the tempo to the
    /// section's only clip, or give the lead clip of several a section of its
    /// own at the fitted tempo (`RetimeClipEdit::fit_tempo`,
    /// `archive/740-tempo-sections.md` decision 13); a no-op on whole bars.
    FitTempo,
    /// `[`/`]`: move a clip edge to the cursor, undoably (`ResizeClipEdit`).
    /// In the arranger an arrangement trim at the arranger cursor, on the
    /// clip it is inside or the nearest one on that side
    /// (`Sequencer::arranger_edge_clip_id`); in the clip view a start/end
    /// marker on the lead clip at the clip cursor
    /// (`Sequencer::selected_clip_marker_at`).
    SetClipEdgeToCursor(ClipEdge),
    /// Arranger clip band press: select the clip, put the cursor on its start
    /// and marquee its span (`select_clip_span_workflow`). Not undoable —
    /// selection only. See `020-views-and-state.md` § "Clip Band Press & Move
    /// Drag".
    SelectClipSpan {
        /// Track the clip is on.
        track_idx: usize,
        /// The clip's id.
        clip_id: Uuid,
    },
    /// Arranger clip band drag release: move the clip to `to_track_idx` /
    /// `to_start_tick`, carving out what it lands on (`MoveClipEdit`,
    /// undoable). Sole caller is the arranger band drag; carries explicit ids
    /// so it never depends on the press's asynchronous selection having
    /// landed.
    MoveClip {
        /// Track the clip is on now.
        track_idx: usize,
        /// The clip's id.
        clip_id: Uuid,
        /// Track it is dropped on.
        to_track_idx: usize,
        /// Grid-snapped start tick it is dropped at.
        to_start_tick: i32,
    },
    /// Arranger marquee band drag release: move everything inside `rect` by
    /// `delta_ticks` / `delta_tracks`, splitting the pieces out of their
    /// clips first and carving out what they land on (`MoveRangeEdit`,
    /// undoable). The marquee travels with the content.
    MoveRange {
        /// The marquee the drag started in, frozen at press time.
        rect: TimeSelectionRect,
        /// Grid-snapped tick shift.
        delta_ticks: i32,
        /// Lane shift.
        delta_tracks: i32,
    },
    /// Arranger band drag released with ⌥ held: copy everything inside
    /// `rect` to `delta_ticks` / `delta_tracks` away, leaving the source,
    /// carving out what the copy lands on (`PasteClipsEdit::copying`, undoable,
    /// `archive/460-copy-drag.md`). A whole-clip drag sends the clip's own span and
    /// track as the rect. The selection follows the copy.
    CopyRange {
        /// The grabbed block, frozen at press time.
        rect: TimeSelectionRect,
        /// Grid-snapped tick shift.
        delta_ticks: i32,
        /// Lane shift.
        delta_tracks: i32,
    },

    // --- Project ---
    /// Run `action` — a new project, a load, quitting — unless
    /// `discard_changes` is false and the project changed since it was last
    /// saved or loaded: then ask the view to prompt
    /// (`UiEvent::UnsavedChanges`). See `060-persistence.md` § Unsaved
    /// changes.
    ProjectAction {
        /// What to do.
        action: ProjectAction,
        /// Skip the check: the prompt's "Don't Save".
        discard_changes: bool,
    },
    /// Apply the staged project: the view has loaded its plugins
    /// (`InputEvent::ApplyStagedProject`).
    ApplyStagedProject,
    /// The launch dialog's answer (`InputEvent::AnswerRecovery`): stage the
    /// crash recovery copy, or delete it. See `archive/410-crash-recovery.md`.
    AnswerRecovery {
        /// Restore, not Discard.
        restore: bool,
    },
    /// The browser changed the project library on disk: if it touched the
    /// open project, `SavedProject`'s origin follows (moved, or gone so the
    /// project goes on untitled, counted as changed) and the view hears
    /// where it is (`UiEvent::OpenProjectFile`). See `060-persistence.md`.
    LibraryChanged(LibraryChange),
    /// Hand the current project to the `"storage"` thread to be written to
    /// `folder/filename.stev`; its outcome comes back as
    /// [`ProjectWritten`](Self::ProjectWritten). See `archive/420-large-projects.md`.
    SaveProject {
        /// Project file name, without extension.
        filename: String,
        /// `None` means the root fallback — no project folder selected yet.
        folder: Option<String>,
    },
    /// Hand the current project to the `"storage"` thread to be written as
    /// the template `name` in the templates folder
    /// (`ProjectData::into_template`), replacing one of that name. The open
    /// project keeps its name, its file and its unsaved state. See
    /// `archive/340-templates.md`.
    SaveTemplate {
        /// Template file name, without extension.
        name: String,
    },
    /// From the `"storage"` thread: how a save or a template went. Says so in
    /// the footer; a project saved counts as saved as it was when handed
    /// over, and the project actions held behind the save then run
    /// (`archive/420-large-projects.md` decisions 5 and 6). Goes ahead of every hold,
    /// as it is done on disk already.
    ProjectWritten(SaveOutcome),
    /// Write the lead clip to a `.mid` in `folder`, named after the project
    /// (`Sequencer::export_lead_clip`, `storage::save_clip_export`). Says how
    /// it went in the footer (`UiEvent::Status`), refusals included.
    ExportClip {
        /// The arranger marquee; `None` in the clip view or without one.
        time_bounds: Option<TimeSelectionRect>,
        /// What the file name starts with (`InputEvent::ExportClip`).
        name: String,
    },
    /// Export the arrangement over `time_bounds` as WAV stems plus a mix
    /// (`130-plugin-host.md` § Audio export): plan it, hand the files to the
    /// `"audio-export"` thread and play the selection through the plugin
    /// host. Not an edit. Says in the footer that it started, or why not.
    ExportAudio {
        /// The arranger marquee; `None` in the clip view or without one.
        time_bounds: Option<TimeSelectionRect>,
        /// What the folder name starts with (`InputEvent::ExportAudio`).
        name: String,
    },
    /// Esc during an audio export: the files end now and are removed; the
    /// writer's report then ends the run. A no-op with none running.
    CancelAudioExport,
    /// From the `"audio-export"` thread: the export's files are finished, or
    /// removed. Ends the run (the transport stopped, the loop state put
    /// back) and says how it went in the footer.
    AudioExportWritten(AudioExportOutcome),
    /// Put an imported `.mid`'s clip on a track (`PasteClipsEdit::importing`,
    /// `InputEvent::ImportMidiClip`), one undoable step. Says how it went in
    /// the footer (`UiEvent::Status`).
    ImportMidiClip {
        /// The clip, built from the file.
        clip: Box<Clip>,
        /// The file's name (stem), for the footer.
        name: String,
        /// `(track index, start tick)`, or `None` for the selected track at
        /// the cursor.
        target: Option<(usize, i32)>,
    },

    // --- Undo / redo ---
    /// Undo the last recorded [`SequencerEdit`](crate::core::sequencer::SequencerEdit)
    /// and apply its [`EditResult`](crate::core::sequencer::EditResult). See
    /// `050-undo-redo.md`.
    Undo,
    /// Redo the last undone edit.
    Redo,

    // --- Tempo ---
    /// Register one tap on the tempo-tap button; once enough taps have landed
    /// their spacing sets the project tempo (`time::TapTempo`, last 8 taps),
    /// a burst of taps one undo step (`SetTempoEdit`).
    TapTempo,
    /// The header's BPM field or chip drag: set the project tempo, one undo
    /// step per typed value or per drag (`SetTempoEdit`).
    SetTempo {
        /// The new tempo, µs per quarter (clamped to the app's range).
        tempo_us: i32,
        /// The drag this step belongs to; `None` for a typed value.
        gesture: Option<TempoGesture>,
    },
    /// The header's meter field: set the project's time signature, one undo
    /// step per typed value (`SetMeterEdit`).
    SetMeter {
        /// The new meter.
        meter: Meter,
    },
    /// `⌘⌥1`–`⌘⌥9`: set marker `number` at the arranger cursor, moving it
    /// there if it is set elsewhere (`SetMarkerEdit`, undoable;
    /// `archive/600-markers.md` decision 3). Nothing when it is there already.
    SetMarker {
        /// The marker's slot, `1..=MAX_MARKER`.
        number: u8,
    },
    /// `S`: a tempo section marker on the bar at or before the arranger
    /// cursor, at the tempo in effect there (`SetTempoMapEdit`, undoable;
    /// `archive/740-tempo-sections.md` decision 2). Nothing where one already is.
    AddTempoSection,
    /// The marker strip: a drag's drop or a `Delete` on the tempo section
    /// marker at `tick` (`SetTempoMapEdit`, undoable; `archive/740-tempo-sections.md`
    /// decisions 3 and 9). Nothing when it changes nothing.
    ChangeTempoSection {
        /// Where the section starts.
        tick: i32,
        /// What to do to its marker.
        change: SectionChange,
    },
    /// The marker strip: a drag's drop, a rename or a `Delete` on marker
    /// `number` (`SetMarkerEdit`, undoable; `archive/600-markers.md` decisions 7
    /// and 8). Nothing when it changes nothing.
    ChangeMarker {
        /// The marker's slot.
        number: u8,
        /// What to do to it.
        change: MarkerChange,
    },
    /// The performance lane's gutter: how far each lane key jumps, from the
    /// next key pressed. Saved with the project, not an undo step
    /// (`archive/510-performance-lane-keyboard.md` § Step 1b).
    SetPerformanceLaneKeyLength(KeyLength),
    /// The performance lane's gutter `Q`: flips whether a press while
    /// running waits for the next beat (on) or jumps at once (off), from the
    /// next press. A toggle, flipped here, so two quick clicks never both
    /// read the same state in the view. Saved with the project, not an undo
    /// step (`archive/610-launch-quantize.md` § Turning it off).
    TogglePerformanceLaneLaunchQuantize,
    /// The settings modal picked the keyboard's size: the lane's hand is
    /// placed afresh for it (`archive/570-lane-octave-buttons.md` § 2). Settings,
    /// not the project: the view saves it.
    SetKeybedSize(KeybedSize),

    // --- Agent bridge ---
    /// The view's marquee changed: mirror it for the agent bridge's reads
    /// (`Sequencer::marquee`). Not an edit; nothing else reads it.
    SetMarquee(Option<TimeSelectionRect>),
    /// A modal overlay or project dialog opened or closed in the view:
    /// mirror it, so the agent bridge refuses writes meanwhile
    /// (`Sequencer::is_modal_open`). Not an edit.
    SetModalOpen(bool),
    /// A tool call from the `"agent-bridge"` thread (`core::agent`),
    /// answered on `reply`. The reads change nothing and run whatever else
    /// holds the edit (a take session, an audio export, a modal); a write
    /// then says why it can't run, and otherwise is one undo step.
    Agent {
        /// The call.
        request: AgentRequest,
        /// Where the answer goes; the bridge waits on it.
        reply: Sender<AgentReply>,
    },
}
