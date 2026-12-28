//! What the `"sequencer"` thread tells the UI has changed.
//!
//! Sent on `ui_event_rx`, drained by `Display` each frame. The sequencer owns
//! the authoritative model; `Display` keeps a render-side projection of it
//! (clip metadata, the open clip view, selection) and these events are how that
//! projection is kept in step. Payloads are already-rendered snapshots
//! ([`ClipMetadata`], [`ClipView`]) — the UI never reads back into sequencer
//! state. See `020-views-and-state.md`.

use uuid::Uuid;

use crate::{
    core::{
        audio::{AudioDevice, RunningAudio},
        config::DEFAULT_TRACK_COUNT,
        input_event::TimeSelectionRect,
        project::{ProjectAction, ProjectOrigin},
    },
    metadata::clip_metadata::ClipMetadata,
    metadata::clip_view::ClipView,
    models::clip::{EventSpaceRetime, PitchSpan},
    models::markers::Markers,
    models::tempo_map::TempoMap,
    models::track::{InstrumentRef, TrackShift},
    models::{
        automation::Automation,
        knobs::{KnobParams, ParamId, UNASSIGNED_KNOBS},
    },
};

/// A track's output as the track header shows it: [`TrackOutput`] without
/// the plugin's reference details and preset state.
///
/// [`TrackOutput`]: crate::models::track::TrackOutput
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TrackRoute {
    /// External MIDI out on `channel` (0–15).
    MidiOut {
        /// MIDI channel, 0–15.
        channel: u8,
    },
    /// A hosted instrument plugin — loaded or not (a project can name one
    /// that isn't installed).
    Instrument {
        /// The plugin's display name.
        name: String,
    },
}

/// One track as the view mirrors it (`UiEvent::TracksChanged`): where its
/// output goes, the engine slot ([`Track::slot`]) its mix values and plugin
/// live in — what the header reads its faders and the plugin host its editor
/// from — the colour it draws in ([`Track::color_slot`]) and its name
/// ([`Track::name`]).
///
/// [`Track::slot`]: crate::models::track::Track::slot
/// [`Track::color_slot`]: crate::models::track::Track::color_slot
/// [`Track::name`]: crate::models::track::Track::name
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TrackLane {
    /// The track's id — what `Display` keeps a plugin's live state under
    /// when it swaps the plugin out (`InstrumentHost::parked_states`).
    pub(crate) id: Uuid,
    /// The track's engine slot.
    pub(crate) slot: usize,
    /// Where its output goes.
    pub(crate) route: TrackRoute,
    /// Which of the theme's track colours it draws in.
    pub(crate) color: usize,
    /// The user's name for it; `None` while unnamed (the header shows its
    /// number).
    pub(crate) name: Option<String>,
    /// The plugin parameter each of its knobs drives, in reading order —
    /// the knob panel's while it is selected. Their names and values are
    /// read from the plugin.
    pub(crate) knob_params: KnobParams,
    /// Their recorded moves along the track, shared with it.
    pub(crate) automation: Automation,
}

impl TrackLane {
    /// A fresh sequencer's tracks: `DEFAULT_TRACK_COUNT` of them, each in the
    /// slot, on the MIDI channel and in the colour matching its position
    /// (0-based), unnamed. Their ids are nil: the sequencer sends the real
    /// list (`TracksChanged`) as soon as its thread starts.
    pub(crate) fn defaults() -> Vec<TrackLane> {
        (0..DEFAULT_TRACK_COUNT)
            .map(|idx| TrackLane {
                id: Uuid::nil(),
                slot: idx,
                route: TrackRoute::MidiOut { channel: idx as u8 },
                color: idx,
                name: None,
                knob_params: UNASSIGNED_KNOBS,
                automation: Automation::default(),
            })
            .collect()
    }
}

/// One change notification from the sequencer to `Display`. See the module docs.
pub(crate) enum UiEvent {
    /// The selected track changed to `track_idx`.
    TrackSelected {
        /// Target track index; out-of-range is a no-op.
        track_idx: usize,
    },
    /// A new clip exists — add it to the render-side list.
    ClipAdded {
        /// Render-side snapshot of the clip.
        clip: ClipMetadata,
    },
    /// An existing clip's metadata (bounds, thumbnail, mute, …) changed.
    ClipUpdated {
        /// Render-side snapshot of the clip.
        clip: ClipMetadata,
    },
    /// A tempo fit (Enter) or its undo/redo moved `clip_id`'s event-tick
    /// space; follows its `ClipUpdated` and `EventsUpdated`. The open clip
    /// view maps its framing through `retime`, so the notes stay where they
    /// were on screen.
    ClipRetimed {
        /// Id of the retimed clip.
        clip_id: Uuid,
        /// How its event ticks moved.
        retime: EventSpaceRetime,
    },
    /// A knob's mapping went (`SetKnobParamEdit` to none): the footer says
    /// what went (`archive/400-parameter-knobs.md` decision 14).
    KnobMappingRemoved {
        /// The knob's track.
        track_idx: usize,
        /// Which knob.
        knob: usize,
        /// The parameter it drove.
        param: ParamId,
        /// Whether the parameter's recorded moves went with it.
        with_moves: bool,
    },
    /// A clip was deleted.
    ClipRemoved {
        /// Render-side snapshot of the clip.
        clip: ClipMetadata,
    },
    /// A piano-roll view was opened; `clip_view` is its full render snapshot,
    /// `None` with no lead clip (the panel still shows, labelled empty).
    ClipEntered {
        /// Full render snapshot of the open clip view, if any.
        clip_view: Option<ClipView>,
    },
    /// The piano-roll view was closed.
    ClipExited,
    /// A take session opened (`archive/290-framing-a-take.md`): the clip view shows
    /// the take, `clip_view`, and the panel shows if it was hidden; the
    /// window band snaps to its note starts and the footer names the
    /// session until [`TakeFramingEnded`](Self::TakeFramingEnded).
    TakeFramingStarted {
        /// Full render snapshot of the take.
        clip_view: Option<ClipView>,
        /// Where the take's window starts in the arrangement: the insert
        /// point, where it is heard in place. The clip view maps the
        /// playhead into the take from here.
        start_tick: i32,
        /// The room the take's window has: the target clip's window from the
        /// insert point to its end (`Sequencer::take_room`). The band's drag
        /// preview holds the window to it, as the sequencer does.
        room: Option<i32>,
    },
    /// The take session closed, inserted or cancelled: the clip view goes
    /// back to the lead clip, `clip_view`, and the panel back to shown or
    /// hidden as it was when the session opened.
    TakeFramingEnded {
        /// Full render snapshot of the lead clip.
        clip_view: Option<ClipView>,
    },
    /// The lead clip — the clip under the cursor on the selected track, the
    /// one the clip view shows — changed. `None` when no clip sits there. See
    /// `archive/210-docked-clip-panel.md`.
    LeadClipChanged {
        /// Full render snapshot of the new lead clip, if any.
        clip_view: Option<ClipView>,
    },
    /// The user moved the arranger cursor (or clicked where it stands), and
    /// the lead clip's cursor has followed: the clip view centres on it
    /// (`archive/750-clip-view-state.md` decision 9). Sent after the
    /// `LeadClipChanged` of a move onto another clip. Never sent for an edit,
    /// an undo or a redo, wherever they leave the cursor.
    ArrangerCursorMoved,
    /// An event joined the selection.
    EventSelected {
        /// Id of the event that was selected.
        event_id: Uuid,
    },
    /// An event left the selection.
    EventDeselected {
        /// Id of the event that was deselected.
        event_id: Uuid,
    },
    /// The open clip's events changed — re-render the piano roll from
    /// `clip_view`.
    EventsUpdated {
        /// Full render snapshot of the open clip view.
        clip_view: ClipView,
    },
    /// A capture commit (`/`) inserted a take into clip `clip_id` — or a redo
    /// put it back — sent after its `EventsUpdated`
    /// (`EditResult::EventsModified::inserted_take`). If that clip is open and any of the
    /// take's rows is out of view, the piano roll scrolls vertically to show
    /// them, at the row height it has; otherwise nothing moves. Never sent for
    /// any other edit: of those only a crop moves the view (`ClipCropped`,
    /// `220`).
    CaptureInserted {
        /// The clip the take went into.
        clip_id: Uuid,
        /// Where the take's notes lie on the keyboard.
        pitches: PitchSpan,
    },
    /// `⌘J` cropped clip `clip_id` to its window, or an undo or redo of
    /// that; follows its `EventsUpdated` (its `ClipUpdated` when it isn't the
    /// lead clip). The zoom and scroll kept for it go, the row height
    /// stays. If that clip is open, the clip view frames it afresh, as on
    /// opening it but for the row height, so what went leaves no empty
    /// space behind. Its time selections go: the clip's ticks may have moved.
    ClipCropped {
        /// The cropped clip.
        clip_id: Uuid,
    },
    /// A project was read from disk with plugins on its tracks and is not
    /// applied yet: `Display` loads them behind the restore panel, the open
    /// project left as it is, then says so (`InputEvent::ApplyStagedProject`)
    /// for the sequencer to apply it. See `130-plugin-host.md`
    /// § Project persistence.
    StageProject {
        /// The project's name — the panel's title.
        name: String,
        /// `(engine slot, plugin reference)` for every plugin track it will
        /// have.
        specs: Vec<(usize, InstrumentRef)>,
    },
    /// A project finished loading (or a new one was created) — rebuild the
    /// render-side clip list and the hosted plugins.
    ProjectLoaded {
        /// Render-side snapshots of every clip in the project.
        clips: Vec<ClipMetadata>,
        /// `(engine slot, plugin reference)` for every plugin track — what
        /// `Display` swaps in from a staged load.
        instruments: Vec<(usize, InstrumentRef)>,
        /// Where the loaded project is on disk, `None` for a new one never
        /// saved: the sequencer's record of it (`SavedProject`), which the
        /// view's copy (`Display::project`'s `open`) takes, so a later ⌘+S
        /// doesn't overwrite whatever was previously open.
        origin: Option<ProjectOrigin>,
    },
    /// `action` was asked for but the project has unsaved changes: show the
    /// Save / Don't Save / Cancel prompt (`project_dialog.rs`).
    UnsavedChanges {
        /// What runs once the prompt is answered with Save or Don't Save.
        action: ProjectAction,
    },
    /// Quitting was asked for and nothing is left unsaved (or the prompt said
    /// Don't Save): close the window.
    QuitApproved,
    /// The audio engine restarted (`archive/480-audio-settings.md` decision 5) —
    /// and at launch, the first open: what it runs now, for the Audio tab.
    AudioRunning {
        /// The running stream; `None` with no device open.
        running: Option<RunningAudio>,
    },
    /// The output devices changed — and at launch, the first list: the
    /// Audio tab's device list, kept current whether or not it is open.
    AudioDevicesRefreshed {
        /// Every output device.
        devices: Vec<AudioDevice>,
        /// The system default's name, for the System default row.
        default_name: Option<String>,
    },
    /// The available MIDI ports changed — and at startup, the first lists:
    /// the settings modal's port lists, kept current whether or not it is
    /// open.
    MidiPortsRefreshed {
        /// Available MIDI input port names.
        in_ports: Vec<String>,
        /// Available MIDI output port names.
        out_ports: Vec<String>,
    },
    /// The whole track list as the view mirrors it — after a project load /
    /// new-project, every output change and every track add / remove. Drives
    /// the track header's output chip and menu and its fader reads (by slot),
    /// and is how the view learns the track count.
    TracksChanged {
        /// One per track, by position — as many as there are tracks.
        tracks: Vec<TrackLane>,
        /// The add / remove that just happened, so the view moves its
        /// positional state with it (clip shapes, the marquee span); `None`
        /// for a load or an output change.
        shift: Option<TrackShift>,
    },
    /// The plugin a track's engine slot should hold now: after a track
    /// add / remove (and their undos) and after an output change (a
    /// `SetTrackOutputEdit`, its undo or redo). `Display` brings `slot` in
    /// line (`sync_slot_instrument`): nothing to do when it already holds
    /// `instrument` (or nothing, for `None`) — an output change's own edit,
    /// whose plugin `Display` swapped before asking. Otherwise the plugin
    /// there keeps its live state under `track_id` and goes, and
    /// `instrument` (if any) reloads, editor closed, from the live state kept
    /// for it, else from its blob — the project-load path.
    SlotInstrument {
        /// The track's engine slot.
        slot: usize,
        /// The track's id.
        track_id: Uuid,
        /// Its plugin, state blob included — `None` for a MIDI-Out track or
        /// one that left the arrangement.
        instrument: Option<InstrumentRef>,
    },
    /// The arrangement's markers as they now are (`archive/600-markers.md`): after
    /// a marker edit, a time edit that carried them, their undos and a
    /// project load. The view draws the marker strip from them.
    MarkersChanged {
        /// Every marker, in tick order.
        markers: Markers,
    },
    /// The tempo map as it now is (`archive/740-tempo-sections.md`): sent by the
    /// `"sequencer"` thread's loop whenever it differs from the last one
    /// sent, whatever changed it. The view draws the section flags from it.
    TempoMapChanged {
        /// The first tempo and the section markers.
        map: TempoMap,
    },
    /// The arranger performance lane was armed (selected) — mutually
    /// exclusive with `TrackSelected`, which implicitly deselects it.
    PerformanceLaneSelected,
    /// Set the piano roll's duplicate span (`gesture.duplicate_span`) — sent
    /// after a `⌘+D` over one, its undo and redo
    /// (`EditResult::EventsModified::duplicate_span`), so presses chain and
    /// an undo puts the span back.
    DuplicateSpanSet {
        /// Event tick of the span's start.
        start: i32,
        /// Event tick of the span's end.
        end: i32,
    },
    /// Set the Arranger time selection to `rect`, its track span always
    /// named: the sequencer resolves any fallback itself, so its mirror of
    /// the marquee and the view can't disagree (`archive/440-undo-view-state.md`
    /// decision 4). Pushed by both Duplicate workflows so the selection
    /// advances onto the fresh copy and repeated `⌘+D`/`Shift+⌘+D`
    /// chains down the timeline, by the clip band press
    /// (`select_clip_span_workflow`) to marquee exactly one clip's span, and
    /// by an undo or redo putting the marquee back. The handler re-latches
    /// `sync_time_selection_to_cursor`'s watchers, so a cursor/track move
    /// made by the same workflow (the band press moves both) doesn't
    /// collapse the selection a frame later.
    TimeSelectionSet {
        /// The marquee.
        rect: TimeSelectionRect,
    },
    /// Collapse the Arranger time selection back to the track cursor —
    /// pushed by the "Delete Time" workflow once the deleted span is gone,
    /// since the marquee's tick range no longer corresponds to any real
    /// content (see `delete_time_workflow`), and by an undo or redo whose
    /// step had no marquee.
    TimeSelectionCleared,
    /// The project was written to `origin`: it becomes the open project and
    /// its folder the default one. Sent only once the file is written, so a
    /// save that failed leaves a project never saved unnamed — and a later
    /// ⌘+S opens Save As again.
    ProjectSaved {
        /// Where it was saved.
        origin: ProjectOrigin,
    },
    /// A browser move, rename or delete changed the open project's file, and
    /// the sequencer's record of it followed: the view's copy follows too.
    /// The sequencer is the one that knows which file is open, so the view
    /// never follows on its own (#22).
    OpenProjectFile {
        /// Where the open project is now; `None` once its file, or the
        /// folder it was in, was deleted: it goes on untitled.
        origin: Option<ProjectOrigin>,
    },
    /// A project or `.mid` was written into the projects tree (a save, a
    /// clip export): a shown browser panel re-reads it from disk.
    ProjectFilesChanged,
    /// A passing message for the footer — what an action did, or why it did
    /// nothing (the MIDI clip export). Replaces any message still showing.
    Status {
        /// The text to show.
        message: String,
    },
    /// A message too important to pass: a dialog the user closes with OK,
    /// shown once no other project dialog is up. Why a project didn't open,
    /// or a crash's changes weren't restored (`archive/620-stable-project-file.md`).
    Notice {
        /// The dialog's title, after what it is about (`OPEN`, `RECOVERY`).
        title: &'static str,
        /// The text to show.
        message: String,
    },
}
