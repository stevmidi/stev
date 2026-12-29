//! [`Display`] — the `eframe::App`. The whole render-side of the app.
//!
//! It holds a projection of the sequencer's state (clip metadata, the open
//! clip view, selection, mixer readers), the view-local state the sequencer
//! never sees (the modal cursors, the drag gestures, the arranger scroll), and
//! the `Arc<AtomicX>` readers for the transport. Each frame it drains
//! `ui_event_rx`, polls input via [`InputPoller`], forwards resolved
//! [`InputEvent`]s to `EventHandlers`, and paints. The submodules are the
//! concern split:
//!
//! - `input/` — the per-frame input dispatch, the drag state machines
//!   (`gestures.rs`), the modal keymaps (`modal.rs`), the knob panel's and
//!   controller lanes' focus, the `.mid` and plugin drags.
//! - `rendering/` — everything painted: arranger, piano roll, timeline,
//!   overlays, the modals.
//! - `state/` — reconciling the shape lists against `UiEvent`s, scroll, the
//!   `UiEvent` drain.
//! - `instrument.rs` — the per-track plugin editor host reached
//!   through `self.instruments`; `instrument_restore.rs` the queue a project
//!   load restores its plugins from, one per frame; `audio_restart.rs` the
//!   plugins an audio restart reactivates at a new rate, one per frame.
//! - `pane.rs` — the arranger / clip-view panes the lane area splits into;
//!   the coordinate helpers below answer for the *active* one
//!   (`active_pane`, `in_pane`). See `archive/210-docked-clip-panel.md`.
//! - `grid.rs` — the zoom-adaptive timeline grid (`GridTiers`): one pure rule
//!   for the grid lines, ruler labels, snap and cursor-follow paging.
//! - `clip_shape.rs` / `event_shape.rs` — the render models of one arranger
//!   clip rectangle and one piano-roll note bar, kept in step with the
//!   sequencer by `state/shapes.rs`.
//! - `pointer_state.rs` / `modal_focus.rs` — the small view-local state types
//!   the three subtrees above share: the pointer hover/drag/hit-test payloads
//!   and the modal focus enums. Kept here, not under a renderer, because input,
//!   rendering and the `UiEvent` drain all touch them.
//! - `project_state.rs` / `gesture_state.rs` / `render_state.rs` —
//!   concern-groups of `Display`'s fields folded into one sub-struct each
//!   (`Display::project`, `Display::gesture`, `Display::render`), the same shape as `instrument.rs`'s `InstrumentHost`: the driving
//!   methods stay on `Display` and reach in through the matching `self.<group>`.
//! - `status_message.rs` — the footer's passing message (`StatusMessage`).
//! - `computer_keys.rs` — driving the computer keyboard (the letter keys
//!   played as a piano, `view::computer_keyboard`): its toggle and the notes
//!   it sends.
//! - `clip_lane.rs` — which lane the piano roll shows under its notes
//!   (`ClipLane`: velocity, pitch bend, the mod wheel or the sustain pedal).
//! - `output_menu.rs` — the track header's output menu (MIDI channel /
//!   remove the plugin), opened from a track's output chip; drawn by
//!   `rendering/output_menu.rs`.
//! - `browser.rs` — the browser side panel (`BrowserPanel`, the `BrowserTree`
//!   model) and its keyboard / pointer handling; drawn by
//!   `rendering/browser.rs`.
//! - `settings/` — the settings modal (`SettingsModal`): opening it, its tab
//!   chords and scroll in `mod.rs`, one file per tab's state (`midi_tab.rs`,
//!   `keyboard_tab.rs`, `ai_tab.rs`, `about_tab.rs`); drawn by
//!   `rendering/modals/settings.rs`.
//! - `fields/` — the app's text fields: the shared `TextField` in `mod.rs`,
//!   then one file per field (the header's BPM and meter chips and what they
//!   share, the track and browser renames).
//! - `project_dialog.rs` — the project dialogs (Save As, the unsaved-changes
//!   prompt and the rest), each holding the keyboard while open.
//! - `knob_panel.rs` / `knob_params.rs` — the knob panel beside the clip
//!   view and its link to the selected track's plugin parameters.
//! - `footer_hint.rs` — the footer's shortcut hint for the control under the
//!   pointer.
//! - `ui_event.rs` — `UiEvent`, what the `"sequencer"` thread tells the UI
//!   has changed.
//!
//! See `020-views-and-state.md` for the state model and `030-ui-design.md` for
//! the layout.

mod audio_restart;
mod browser;
mod clip_lane;
mod clip_shape;
mod computer_keys;
mod event_shape;
mod fields;
mod footer_hint;
mod gesture_state;
mod grid;
mod input;
mod instrument;
mod instrument_restore;
mod kept_clip_views;
mod knob_panel;
mod knob_params;
mod modal_focus;
mod output_menu;
mod overview;
mod pane;
mod pointer_state;
mod project_dialog;
mod project_state;
mod render_state;
mod rendering;
mod settings;
mod state;
mod status_message;
mod ui_event;

use self::browser::{BrowserItem, BrowserPanel, BrowserPlugin, clamp_browser_width, footer_rect};
use self::clip_lane::{ClipLane, LaneCurve};
use self::clip_shape::ClipShape;
use self::event_shape::EventShape;
use self::fields::marker_rename::MarkerRename;
use self::fields::meter_field::MeterChip;
use self::fields::tempo_field::TempoChip;
use self::fields::track_rename::TrackRename;
use self::gesture_state::GestureState;
use self::grid::{GridDensity, GridSurface, GridTiers, PaneGrid, grid_tiers};
use self::input::DragPointer;
use self::instrument::InstrumentHost;
use self::knob_panel::KnobPanel;
use self::output_menu::OutputMenuHit;
use self::overview::{OVERVIEW_H, OverviewMap, overview_h};
use self::pane::{
    KeyFocus, Pane, PaneRects, PanelSize, StripFlag, clip_event_tick_at, clip_pane_frame_value,
    clip_span_in_arrangement, pane_rects,
};
use self::project_dialog::{DialogButton, ProjectDialog};
use self::project_state::ProjectViewState;
use self::render_state::{ClipFraming, RenderState};
use self::rendering::{ARRANGER_LANE_SEAM_W, ARRANGER_MIN_LANE_H};
use self::settings::SettingsModal;
use self::settings::midi_tab::MidiTab;
use self::status_message::StatusMessage;
pub(crate) use modal_focus::{
    AudioSettingsFocus, MidiSettingsFocus, Overlay, PortSide, SettingsTab,
};
use pointer_state::{
    AxisFilter, ClipMoveDrag, ClipMoveKind, ClipResizeDrag, ClipResizeEdge, KeyZoomDrag,
    LoadedMidi, MarkerDrag, MarqueeAnchor, MidiDrag, NoteMouseDrag, NotePart, PluginDrag,
    RegionDrag, RegionHandle, TrackButton, TrackMixDrag, TrackMixParam, VelocityDrag,
    WindowEdgeCommit, WindowEdgeDrag, tied_clips,
};
pub(crate) use ui_event::{TrackLane, TrackRoute, UiEvent};

use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU16, AtomicU32, Ordering},
};

use crossbeam_channel::{Receiver, Sender};
use egui::{Color32, Rect, pos2};
use uuid::Uuid;

use crate::core::audio::{AudioLoad, AudioPrefs, EngineHandle};
use crate::core::config::TEMPO_US_DEFAULT;
use crate::core::keymap::{Action, Keymap};
use crate::core::midi::input_tick::InputClock;
use crate::core::midi::message::Midi3;
use crate::core::plugin_host::PluginAudioHandle;
use crate::core::plugin_host::catalog::CatalogScan;
use crate::core::time::{Meter, pixels_to_ticks, px_per_beat_to_ppt, snap_to_grid};
use crate::models::clip::clip_window_with_edge_at;
use crate::models::markers::{MAX_MARKER, Markers};
use crate::models::performance_lane::{Hand, KeyLength};
use crate::models::tempo_map::TempoMap;
use crate::view::appkit::MainGlContext;
use crate::{
    core::{
        event_handlers::EventHandlers,
        input_event::{InputEvent, TimeSelectionRect},
        shared_atomics::{AudioExportAtomics, LiveNotes, TrackMixAtomics},
        view_state::ViewState,
    },
    metadata::{
        clip_metadata::{ClipMetadata, note_thumbnails_from_spans},
        clip_view::{ClipView, ControllerMoves, EventMetadata},
    },
    view::{computer_keyboard::ComputerKeyboard, input_poller::InputPoller, theme},
};

/// One clip's position atomics, shared with the clip (event-tick space) —
/// see `Display::lead_clip_time`.
struct ClipTimeAtomics {
    /// The clip's id — finds its arrangement span in `render.clip_shapes`.
    clip_id: Uuid,
    /// The clip's cursor, mirroring the transport cursor.
    cursor_tick: Arc<AtomicI32>,
    /// The clip's region start.
    region_start: Arc<AtomicI32>,
    /// The clip's region end.
    region_end: Arc<AtomicI32>,
}

impl ClipTimeAtomics {
    /// Shares `clip_view`'s position atomics.
    fn of(clip_view: &ClipView) -> Self {
        ClipTimeAtomics {
            clip_id: clip_view.clip_id,
            cursor_tick: clip_view.cursor_tick.clone(),
            region_start: clip_view.region_start.clone(),
            region_end: clip_view.region_end.clone(),
        }
    }
}

/// An open take session as the view keeps it (`UiEvent::TakeFramingStarted`,
/// `archive/290-framing-a-take.md`): where the take is heard, and what to put back
/// when it ends.
struct TakeSessionView {
    /// Where the take's window starts in the arrangement — the insert point,
    /// where it is heard. The take has no clip shape to read it from.
    start_tick: i32,
    /// The room the take's window has (`UiEvent::TakeFramingStarted`): the
    /// take has no neighbour on the track to read it from.
    room: Option<i32>,
    /// Whether the clip panel showed before the session opened it.
    panel_was_visible: bool,
    /// The clip the view was on and how it stood, put back exactly when the
    /// session ends on that clip (`archive/750-clip-view-state.md` decision 15).
    /// `None` if the panel was hidden.
    framing_before: Option<(Uuid, ClipFraming)>,
}

/// The `eframe::App` — the whole render side. See the module docs.
pub(crate) struct Display {
    // --- State ---
    /// Shared tempo (µs per quarter), for the header readout.
    tempo: Arc<AtomicI32>,
    /// The project's time signature, packed by [`Meter::to_bits`]. Read
    /// through [`meter`](Self::meter).
    meter: Arc<AtomicU16>,
    /// How far each performance-lane key jumps, packed by
    /// [`KeyLength::to_bits`]. Read through
    /// [`performance_lane_key_length`](Self::performance_lane_key_length).
    performance_lane_key_length: Arc<AtomicU8>,
    /// Whether a lane press while running waits for the next beat, written
    /// by the sequencer. Read through
    /// [`performance_lane_launch_quantize`](Self::performance_lane_launch_quantize).
    performance_lane_launch_quantize: Arc<AtomicBool>,
    /// The player's hand on the performance lane, packed by
    /// [`Hand::to_bits`], written by the sequencer. Read through
    /// [`performance_lane_hand`](Self::performance_lane_hand).
    performance_lane_hand: Arc<AtomicU32>,
    /// Shared "transport running" flag.
    running: Arc<AtomicBool>,
    /// Shared transport playback position, ticks. The clip pane maps it into
    /// the lead clip (`lead_clip_playback_tick`).
    playback_tick: Arc<AtomicI32>,
    /// Shared transport edit-cursor position, ticks (`cursor_tick_atomic`).
    cursor_tick: Arc<AtomicI32>,
    /// Shared loop-region start (`region_start_atomic`).
    region_start: Arc<AtomicI32>,
    /// Shared loop-region end (`region_end_atomic`).
    region_end: Arc<AtomicI32>,
    /// The lead clip's own position atomics, in its event-tick space — what
    /// the clip pane reads in place of the transport's. Taken from the last
    /// `ClipView` received (`ClipEntered`, `EventsUpdated`,
    /// `LeadClipChanged`); `None` with no lead clip, when the clip pane falls
    /// back to the transport's. See `archive/210-docked-clip-panel.md`.
    lead_clip_time: Option<ClipTimeAtomics>,
    /// The open take session, `None` with none: the clip view shows the
    /// take and the footer names it.
    take_session: Option<TakeSessionView>,
    /// Shared "loop enabled" flag.
    loop_enabled: Arc<AtomicBool>,
    /// Shared active-view discriminant.
    view_state: Arc<AtomicU8>,
    /// Whether the open clip has selected events — see
    /// `SharedAtomics::has_event_selection`. Read to route the plain arrows
    /// in `Clip` (cursor step vs. note nudge).
    has_event_selection: Arc<AtomicBool>,
    /// Per-track volume / stereo balance, shared lock-free with the sequencer
    /// and CLAP mixer. Read once per frame to draw the arranger track header
    /// bars; never written here (the sequencer owns the writes — see
    /// `SequencerCommand::SetTrackVolume`).
    track_mix: Arc<TrackMixAtomics>,
    /// The running audio export: the footer's progress, and Esc cancelling
    /// it rather than the marquee. See `SharedAtomics::audio_export`.
    audio_export: Arc<AudioExportAtomics>,
    /// The notes the live keyboard holds, lit on the piano roll's keys and
    /// the armed performance lane's. See `SharedAtomics::live_notes`.
    live_notes: Arc<LiveNotes>,
    /// Audio-callback deadline utilisation, shared with the audio engine and
    /// read once per frame for the header's DSP readout. `None` when no output
    /// device was available and the app is running silent. See
    /// [`AudioLoad`].
    audio_load: Option<Arc<AudioLoad>>,

    // --- Project view state ---
    /// The ambient current project folder and name. See
    /// [`ProjectViewState`].
    project: ProjectViewState,
    /// The browser side panel — shown, focused, its Projects tree. See
    /// [`BrowserPanel`].
    browser: BrowserPanel,
    /// The window's native view, read for the pointer during a file drag
    /// from the file manager (`input/midi_drag.rs`); `None` until
    /// [`attach_drag_pointer`](Self::attach_drag_pointer), or if the window
    /// has no AppKit view.
    drag_pointer: Option<DragPointer>,

    // --- Arranger selected track ---
    /// The arranger's selected track. Not project state despite the
    /// original grouping — it is read broadly (rendering, input, the CLAP
    /// host), so it stays flat on `Display`. `None` while the performance
    /// lane is the selected row (`archive/450-performance-lane-selection.md`): no
    /// reader falls back to a track then.
    selected_track_idx: Option<usize>,
    /// Which view-local surface has the keyboard: the focused pane, the
    /// track-header column or the browser panel. See [`KeyFocus`] and
    /// `020-views-and-state.md` § Views (Track header focus).
    key_focus: KeyFocus,
    /// The open track rename field, if any — it has the keyboard while open.
    /// See `fields/track_rename.rs`.
    track_rename: Option<TrackRename>,
    /// The header's BPM chip as a control: its drag and its field (which has
    /// the keyboard while open). See `fields/tempo_field.rs`.
    tempo_chip: TempoChip,
    /// The header's meter chip as a control: its field (which has the
    /// keyboard while open). See `fields/meter_field.rs`.
    meter_chip: MeterChip,
    /// The knob panel beside the clip view: its drag, wheel turn and CC
    /// field (which has the keyboard while open). See `knob_panel.rs`.
    knob_panel: KnobPanel,
    /// The open Save As field or unsaved-changes prompt, if any — it has the
    /// keyboard while open. See `project_dialog.rs`.
    project_dialog: Option<ProjectDialog>,
    /// Notices ([`UiEvent::Notice`]) waiting for the open dialog to close,
    /// oldest first: one never replaces a dialog the user is in.
    pending_notices: VecDeque<ProjectDialog>,
    /// The prompt button the mouse went down on, if it is still down: the
    /// release acts only over this same button (`clicked_button`, #45), and
    /// the button looks pressed while the pointer is on it.
    dialog_press: Option<DialogButton>,
    /// Whether a project dialog or the settings modal was up last frame, so
    /// its opening and closing are seen once (`sync_main_window_modal`).
    main_window_modal_shown: bool,
    /// Raise the main window next frame, once the editors have been lowered
    /// under the dialog or modal that just opened (`sync_main_window_modal`).
    raise_main_window: bool,
    /// Set once quitting has been approved (nothing unsaved, or the prompt
    /// said Don't Save): the window's next close request goes through
    /// instead of being held for the check. See `project_dialog.rs`.
    quit_approved: bool,
    /// Whether the last frame's input ran in the clip view, so the header
    /// focus drops on the frame the arranger loses the keyboard (an edge, not
    /// a level: a header click from the clip pane is in `Clip` until its
    /// `FocusPane` lands).
    input_was_clip_view: bool,

    // --- Tracks ---
    /// Each track's engine slot and output, mirrored from the sequencer
    /// (`UiEvent::TracksChanged`) for the track header — its output chip and
    /// menu (`output_menu.rs`), and the slot its faders and plugin live in.
    /// One per track, so its length is the view's track count
    /// ([`track_count`](Self::track_count)).
    tracks: Vec<TrackLane>,
    /// The arrangement's markers, mirrored from the sequencer
    /// (`UiEvent::MarkersChanged`), for the marker strip (`archive/600-markers.md`).
    markers: Markers,
    /// The tempo map, mirrored from the sequencer (`UiEvent::TempoMapChanged`),
    /// for the section flags in the marker strip (`archive/740-tempo-sections.md`).
    tempo_map: TempoMap,
    /// Each section marker's label width on its flag (`93.00`), in the
    /// map's order: `marker_label_w`'s twin.
    section_label_w: Vec<f32>,
    /// Each marker's label width on its flag (`2 Chorus`), by number less
    /// one, measured as the strip is drawn (`measure_strip_flags`) and read
    /// by its hit test, which has no fonts at hand.
    marker_label_w: [f32; MAX_MARKER as usize],
    /// The open marker rename field, if any (`archive/600-markers.md` decision 7).
    marker_rename: Option<MarkerRename>,
    /// The markers raised by a selection, in the order they were, the last
    /// on top: the flags' stacking where they overlap, kept after the strip
    /// gives the keyboard back (`sync_marker_stack`). View state, not saved.
    marker_stack: Vec<u8>,
    /// The flags the strip's `Delete` removed while it has had the
    /// keyboard, kept through undo and redo: the only ones an undo bringing
    /// one back selects
    /// (`follow_marker_selection`, `follow_section_selection`), so a new one
    /// from `⌘n` or `S` leaves the selection.
    /// Cleared once the strip loses the keyboard.
    flags_deleted: Vec<StripFlag>,
    /// The strip's changes (`change_marker`) the sequencer hasn't answered
    /// yet: its lists for them are older than the mirror, which holds them
    /// already (`answer_kind`).
    markers_in_flight: usize,
    /// `markers_in_flight`'s twin for the strip's section changes
    /// (`change_section`) and the tempo maps that answer them.
    sections_in_flight: usize,

    // --- Modal overlay state ---
    /// The modal overlay that is up, if any — the one switch every "does an
    /// overlay own the input?" check reads.
    overlay: Option<Overlay>,
    /// Whether a modal (an overlay or a project dialog) was up as last sent
    /// to the sequencer for the agent bridge
    /// ([`publish_modal`](Self::publish_modal)), so it is sent once per change.
    published_modal: bool,
    /// The settings modal: its tab, the MIDI tab's port lists, the theme
    /// list's scroll, the Keyboard tab's search. See [`SettingsModal`].
    settings: SettingsModal,

    // --- Selection / gesture state ---
    /// The view-local selection and pointer-gesture state — the arranger time
    /// selection, the event marquee, the velocity / clip-edge / track-header
    /// drags and their hover counterparts, and the in-lane cursor-line hover
    /// override. See [`GestureState`].
    gesture: GestureState,

    // --- Input ---
    /// Polls egui's native input each frame into `InputEvent`s.
    input_poller: InputPoller,
    /// The command keymap a key press is resolved through
    /// (`input/mod.rs`'s `resolve_action`).
    keymap: Keymap,
    /// A File or View command clicked with no chord to hand on
    /// (`AppMenuRequest::Action`), run with the frame's input events.
    menu_action: Option<Action>,
    /// The computer keyboard — the letter keys played as a piano while it is
    /// on. See `computer_keys.rs`.
    computer_keyboard: ComputerKeyboard,
    /// The computer keyboard's notes, each with the
    /// `monotonic_nanos` the frame read it at, to the `"computerkeys"`
    /// thread, which routes them as a MIDI port's input.
    computer_keys_tx: Sender<(Midi3, u64)>,
    /// Stamps a hand turn of a knob with the `clock_tick` it landed on.
    input_clock: InputClock,

    // --- Instrument plugin host ---
    /// All plugin-host state — audio-thread handle, per-track editors, pending
    /// teardown queue, plugin catalog + its background scan, repaint context.
    /// See [`InstrumentHost`]. The methods that drive it live in the
    /// `instrument` submodule as `impl Display` and reach in through
    /// `self.instruments`.
    instruments: InstrumentHost,
    /// eframe's GL context, restored every frame; see [`MainGlContext`].
    main_gl_context: Option<MainGlContext>,

    // --- Communication ---
    /// The stateless bridge to the `"sequencer"` thread.
    event_handlers: Arc<EventHandlers>,
    /// Input events from everything but the keyboard's own poll.
    input_event_rx: Receiver<InputEvent>,
    /// Producer end of [`input_event_rx`](Self::input_event_rx).
    input_event_tx: Sender<InputEvent>,
    /// Change notifications from the sequencer.
    ui_event_rx: Receiver<UiEvent>,

    // --- Rendering state ---
    /// Per-frame render state — the canvas rect, the reconciled clip/event
    /// shape lists, arranger scroll + cursor-follow, and the clip pane's
    /// frozen per-frame snapshots. See [`RenderState`].
    render: RenderState,
}

impl Display {
    // --- Associated constants ---
    /// Left content padding, pixels.
    const PADDING_X: f32 = 8.0;
    /// Width of the arranger's left track-header column, holding the per-track
    /// volume and pan bars (instrument tracks only — see `030-ui-design.md`).
    /// Widening this is the single knob for the header: every content x
    /// (cursor, playhead, ruler, region, clips) routes through
    /// `content_origin_x()`.
    const TRACK_HEADER_W: f32 = 160.0;
    /// Padding between the track column's left edge and the header controls
    /// (S/M row, volume/pan bars) inside it (`track_header_band`); the right
    /// side's is `rendering`'s `TRACK_HEADER_METER_PAD_X`. `TRACK_HEADER_W` was widened to
    /// keep the bars a comfortable width once both sides are padded.
    const TRACK_HEADER_INNER_PAD_X: f32 = 12.0;
    /// Margin carved out of the right edge of the `TRACK_HEADER_W` reservation:
    /// the track-column fill, its separator line and the header controls all
    /// stop this far short of `content_origin_x()`, leaving a strip of bare
    /// canvas between the track column and the first bar so the grid isn't
    /// flush against the column. `content_origin_x()` itself is unchanged, so
    /// nothing in the grid moves.
    const TRACK_COLUMN_GRID_GAP_X: f32 = 8.0;
    /// The arranger's track-header column, its gap to the grid included:
    /// where the arranger's grid starts (`content_origin_x`).
    const TRACK_COLUMN_W: f32 = Self::PADDING_X + Self::TRACK_HEADER_W;
    /// The column the knob panel takes left of the clip view: the arranger's
    /// track-header column, so the panel lines up under the headers
    /// and the clip view's keys start where the arranger's grid does
    /// (`archive/390-knob-panel.md` decision 3). The panel's fill stops
    /// `TRACK_COLUMN_GRID_GAP_X` short of it, as the header column's does.
    const KNOB_COLUMN_W: f32 = Self::TRACK_COLUMN_W;
    /// Right content padding, pixels.
    const RIGHT_PADDING_X: f32 = 8.0;
    /// Width of the octave-legend column and, separately, the piano-key
    /// column in the clip view (the two are equal
    /// width, so the full keyboard margin is `2 * PIANO_MARGIN_W`).
    const PIANO_MARGIN_W: f32 = 44.0;
    /// Vertical gap between the header and the panes: the
    /// arranger's lane seam, so it reads as the gap between two track
    /// headers (4pt until 2026-11-29).
    const HEADER_TIMELINE_GAP_Y: f32 = ARRANGER_LANE_SEAM_W;
    /// Gap below the lane area, above the status bar.
    const VIEW_BOTTOM_MARGIN_Y: f32 = 8.0;
    /// Height of the dedicated timeline/region strip above the clip lanes:
    /// the region band (`REGION_BAND_H`, 10px) and the 12px bar numbers
    /// riding on it, with a few points above the digits. Every time marker
    /// (the cursor triangle, the range arrows) is bottom-anchored in the
    /// band, so nothing needs the top; 30 kept an empty top band for range
    /// markers that had moved down, and 26 gave the 4px to the overview
    /// (2026-11-27).
    const TIMELINE_H: f32 = 26.0;
    /// Height of the reserved arranger performance lane row, drawn between
    /// the marker strip and track 1.
    const PERFORMANCE_LANE_H: f32 = 24.0;
    /// Height of the arranger's marker strip, right under the timeline strip
    /// (`archive/600-markers.md` decision 2). 20 while a seam closed it off from the
    /// ruler above too; 18 once that went (2026-11-27). Tune by eye.
    const MARKER_STRIP_H: f32 = 18.0;
    /// What the arranger keeps above a shown automation lane: its strips
    /// (the overview, the timeline, the markers, the performance lane) and
    /// one track lane at its shortest. Short of it the lane isn't shown
    /// (`pane_rects`).
    const ARRANGER_ROOM_OVER_AUTOMATION: f32 = OVERVIEW_H
        + Self::TIMELINE_H
        + Self::MARKER_STRIP_H
        + Self::PERFORMANCE_LANE_H
        + ARRANGER_MIN_LANE_H;

    // --- Constructor ---
    #[allow(clippy::too_many_arguments)]
    /// Builds the app with its channel ends and shared-atomic readers; all view-local state starts empty. Parameter order: channels, then flat values, then atomics.
    pub(crate) fn new(
        event_handlers: Arc<EventHandlers>,
        input_event_rx: Receiver<InputEvent>,
        input_event_tx: Sender<InputEvent>,
        ui_event_rx: Receiver<UiEvent>,
        midi_in_reconnect_tx: Sender<String>,
        midi_out_reconnect_tx: Sender<String>,
        computer_keys_tx: Sender<(Midi3, u64)>,
        midi_in_current_port: Option<String>,
        midi_out_current_port: Option<String>,
        last_project_folder: Option<String>,
        midi_out_offset_ms: i32,
        browser_width: f32,
        keymap: Keymap,
        input_clock: InputClock,
        tempo: Arc<AtomicI32>,
        meter: Arc<AtomicU16>,
        performance_lane_key_length: Arc<AtomicU8>,
        performance_lane_launch_quantize: Arc<AtomicBool>,
        performance_lane_hand: Arc<AtomicU32>,
        running: Arc<AtomicBool>,
        playback_tick: Arc<AtomicI32>,
        cursor_tick: Arc<AtomicI32>,
        region_start: Arc<AtomicI32>,
        region_end: Arc<AtomicI32>,
        loop_enabled: Arc<AtomicBool>,
        view_state: Arc<AtomicU8>,
        has_event_selection: Arc<AtomicBool>,
        track_mix: Arc<TrackMixAtomics>,
        audio_export: Arc<AudioExportAtomics>,
        live_notes: Arc<LiveNotes>,
    ) -> Self {
        // The size the sequencer was given at launch, before the view exists.
        let keybed_size = Hand::from_bits(performance_lane_hand.load(Ordering::Relaxed)).size();
        Display {
            tempo,
            meter,
            performance_lane_key_length,
            performance_lane_launch_quantize,
            performance_lane_hand,
            running,
            playback_tick,
            cursor_tick,
            region_start,
            region_end,
            lead_clip_time: None,
            take_session: None,
            loop_enabled,
            view_state,
            has_event_selection,
            track_mix,
            audio_export,
            live_notes,
            audio_load: None,
            project: ProjectViewState::new(last_project_folder),
            browser: BrowserPanel {
                width: clamp_browser_width(browser_width),
                ..BrowserPanel::default()
            },
            drag_pointer: None,
            selected_track_idx: Some(0),
            key_focus: KeyFocus::Pane,
            track_rename: None,
            tempo_chip: TempoChip::default(),
            meter_chip: MeterChip::default(),
            knob_panel: KnobPanel::default(),
            project_dialog: None,
            pending_notices: VecDeque::new(),
            dialog_press: None,
            main_window_modal_shown: false,
            raise_main_window: false,
            quit_approved: false,
            input_was_clip_view: false,
            overlay: None,
            published_modal: false,
            settings: SettingsModal::new(MidiTab::new(
                midi_in_reconnect_tx,
                midi_out_reconnect_tx,
                midi_in_current_port,
                midi_out_current_port,
                midi_out_offset_ms,
                keybed_size,
            )),
            tracks: TrackLane::defaults(),
            markers: Markers::default(),
            tempo_map: TempoMap::new(TEMPO_US_DEFAULT),
            section_label_w: Vec::new(),
            marker_label_w: [0.0; MAX_MARKER as usize],
            marker_rename: None,
            marker_stack: Vec::new(),
            flags_deleted: Vec::new(),
            markers_in_flight: 0,
            sections_in_flight: 0,
            gesture: GestureState::default(),
            input_poller: InputPoller::new(),
            keymap,
            menu_action: None,
            computer_keyboard: ComputerKeyboard::default(),
            computer_keys_tx,
            input_clock,
            instruments: InstrumentHost::new(),
            main_gl_context: None,
            event_handlers,
            input_event_rx,
            input_event_tx,
            ui_event_rx,
            render: RenderState::new(),
        }
    }

    /// Hands over the running plugin-host audio thread. Called once from `main`
    /// on the eframe main thread. Plugins are loaded per-track later, from the
    /// browser panel.
    pub(crate) fn attach_instrument_audio(
        &mut self,
        handle: PluginAudioHandle,
        live_instrument_target: Arc<AtomicI32>,
    ) {
        self.instruments.audio = Some(handle);
        self.instruments.live_instrument_target = live_instrument_target;
    }

    /// Hands over the audio engine's load meter, so the header can show how
    /// much of each audio block's deadline the render is using, and its
    /// control line and live measurements with the choice it started with
    /// (`prefs`), for the settings modal's Audio tab. Called once from
    /// `main` when the engine started.
    pub(crate) fn attach_audio_engine(&mut self, engine: &EngineHandle, prefs: AudioPrefs) {
        self.audio_load = Some(engine.load.clone());
        self.settings
            .audio
            .attach(engine.control.clone(), engine.status.clone(), prefs);
    }

    /// Hands over the `"agent-bridge"` thread's control channel and the
    /// saved *Allow AI agents* setting, which the settings modal's AI tab
    /// shows and flips. Called once from `main`.
    pub(crate) fn attach_agent_bridge(&mut self, tx: Sender<bool>, enabled: bool) {
        self.settings.ai.attach(tx, enabled);
    }

    /// Starts a background plugin-catalog scan and keeps its receiving end;
    /// nothing without a plugin host (`attach_instrument_audio`). Called
    /// once from `main` with [`CatalogScan::Launch`], and by the browser's
    /// Plugins refresh button with [`CatalogScan::Rescan`]
    /// (`rescan_plugins`).
    pub(crate) fn start_plugin_catalog_scan(&mut self, scan: CatalogScan) {
        if let Some(handle) = &self.instruments.audio {
            self.instruments.plugin_catalog_rx = Some(handle.start_catalog_scan(scan));
        }
    }

    /// Keeps eframe's GL context (current while eframe's app-creation
    /// closure runs) to restore each frame. Called once from `main`.
    pub(crate) fn attach_main_gl_context(&mut self) {
        self.main_gl_context = MainGlContext::capture_current();
    }

    // --- Core state accessors / mutators ---
    /// The active view.
    fn view_state(&self) -> ViewState {
        ViewState::from_u8(self.view_state.load(Ordering::Relaxed))
    }

    /// Whether the open clip has selected events (the sequencer-published
    /// mirror).
    fn has_event_selection(&self) -> bool {
        self.has_event_selection.load(Ordering::Relaxed)
    }

    /// Whether an audio export is running.
    fn is_exporting_audio(&self) -> bool {
        self.audio_export.is_running()
    }

    /// Whether playback loops at the region end: looping is on and the
    /// performance lane isn't selected, where playback never wraps
    /// (`archive/520-performance-capture.md` decision 5).
    fn is_loop_enabled(&self) -> bool {
        self.loop_enabled.load(Ordering::Relaxed) && !self.performance_lane_selected()
    }

    /// Reads region bounds as a consistent pair.
    ///
    /// `region_start` and `region_end` are stored in separate atomics and can
    /// be updated independently. Reading them once each can produce a transient
    /// mixed pair for one frame. Re-read until both values are stable.
    fn region_bounds_snapshot(&self) -> (i32, i32) {
        loop {
            let start_1 = self.region_start_atomic().load(Ordering::Relaxed);
            let end_1 = self.region_end_atomic().load(Ordering::Relaxed);
            let start_2 = self.region_start_atomic().load(Ordering::Relaxed);
            let end_2 = self.region_end_atomic().load(Ordering::Relaxed);

            if start_1 == start_2 && end_1 == end_2 {
                return (start_1, end_1);
            }
        }
    }

    /// This frame's region bounds for the active pane — the clip pane's
    /// frozen snapshot if one was taken (`clip_pane_frame_value`), else a live
    /// snapshot.
    fn region_bounds_for_render(&self) -> (i32, i32) {
        clip_pane_frame_value(self.active_pane(), self.render.clip_frame_region_bounds)
            .unwrap_or_else(|| self.region_bounds_snapshot())
    }

    /// The lead clip's position atomics when the clip pane is active and
    /// there is a lead clip; `None` means "use the transport's".
    fn pane_clip_time(&self) -> Option<&ClipTimeAtomics> {
        match self.active_pane() {
            Pane::Clip => self.lead_clip_time.as_ref(),
            Pane::Arranger => None,
        }
    }

    /// The active pane's cursor: the lead clip's in the clip pane, the
    /// transport's in the arranger.
    fn cursor_tick_atomic(&self) -> &AtomicI32 {
        self.pane_clip_time()
            .map_or(&self.cursor_tick, |time| &time.cursor_tick)
    }

    /// The active pane's region start: the lead clip's region in the clip
    /// pane, the loop region in the arranger.
    fn region_start_atomic(&self) -> &AtomicI32 {
        self.pane_clip_time()
            .map_or(&self.region_start, |time| &time.region_start)
    }

    /// The active pane's region end (see `region_start_atomic`).
    fn region_end_atomic(&self) -> &AtomicI32 {
        self.pane_clip_time()
            .map_or(&self.region_end, |time| &time.region_end)
    }

    /// Closes the modal overlay that is up, if any.
    pub(super) fn close_overlay(&mut self) {
        self.overlay = None;
    }

    /// The pane with the keyboard: the clip view in the clip view, the
    /// arranger in the arranger (the settings modal, an overlay, changes
    /// neither).
    fn focused_pane(&self) -> Pane {
        if self.view_state().is_clip_view() {
            Pane::Clip
        } else {
            Pane::Arranger
        }
    }

    /// The surface the keys act on — `key_focus`, with a header focus left
    /// over from before the clip view took the keyboard, or a wheel-lane or
    /// knob-panel focus from before the arranger did or the lane switched
    /// away, read as the pane. The one owner the focus edge marks (`focus_edge_stroke`).
    fn key_owner(&self) -> KeyFocus {
        match self.key_focus {
            KeyFocus::TrackHeaders if self.view_state() != ViewState::Arranger => KeyFocus::Pane,
            KeyFocus::WheelLane
                if !self.view_state().is_clip_view()
                    || self.shown_clip_lane() == ClipLane::Velocity =>
            {
                KeyFocus::Pane
            }
            KeyFocus::KnobPanel(_) if self.knob_rects().is_none() => KeyFocus::Pane,
            KeyFocus::AutomationLane
                if self.view_state() != ViewState::Arranger
                    || self.pane_rects().automation.is_none() =>
            {
                KeyFocus::Pane
            }
            KeyFocus::Markers(flag)
                if self.view_state() != ViewState::Arranger || !self.has_flag(flag) =>
            {
                KeyFocus::Pane
            }
            focus => focus,
        }
    }

    /// The selected knob, while the knob panel has the keyboard: the one
    /// last clicked or right-clicked, its knobs still shown.
    fn selected_knob(&self) -> Option<usize> {
        match self.key_owner() {
            KeyFocus::KnobPanel(knob) => Some(knob),
            _ => None,
        }
    }

    /// The selected flag, while the marker strip has the keyboard: the one
    /// last pressed or stepped to, still there.
    fn selected_flag(&self) -> Option<StripFlag> {
        match self.key_owner() {
            KeyFocus::Markers(flag) => Some(flag),
            _ => None,
        }
    }

    /// Whether the track-header column has the keyboard: focused by a click,
    /// with the arranger the focused pane.
    fn track_headers_have_keyboard(&self) -> bool {
        self.key_owner() == KeyFocus::TrackHeaders
    }

    /// Moves the keyboard to `pane` (`FocusPane`), as a click in it or a
    /// docked plain Tab does. Focusing the clip pane drops the arranger's
    /// time selection, as entering the clip view does.
    fn focus_pane(&mut self, pane: Pane) {
        self.input_event_tx
            .send(InputEvent::FocusPane { pane })
            .ok();
        if pane == Pane::Clip {
            self.clear_time_selection();
        }
    }

    /// The pane the coordinate helpers answer for: the one an `in_pane`
    /// scope set, else the focused one.
    fn active_pane(&self) -> Pane {
        self.render
            .pane_override
            .unwrap_or_else(|| self.focused_pane())
    }

    /// `⌘⌥E`: flips the clip panel between maximized and docked. Hidden, it
    /// only changes the size the panel will show at.
    fn toggle_clip_panel_size(&mut self) {
        let panel = &mut self.render.clip_panel;
        panel.size = match panel.size {
            PanelSize::Maximized => PanelSize::Docked,
            PanelSize::Docked => PanelSize::Maximized,
        };
    }

    /// Runs `f` with `pane` as the active pane, restoring the previous one
    /// after — a draw pass or hit-test scoped to one pane.
    fn in_pane<R>(&mut self, pane: Pane, f: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.render.pane_override.replace(pane);
        let result = f(self);
        self.render.pane_override = previous;
        result
    }

    /// Each visible pane's rect this frame, per the clip panel's layout.
    fn pane_rects(&self) -> PaneRects {
        pane_rects(
            self.lane_area_rect(),
            self.render.clip_panel.layout(),
            Self::KNOB_COLUMN_W,
            self.render
                .automation_lane
                .then_some(Self::ARRANGER_ROOM_OVER_AUTOMATION),
        )
    }

    /// Whether `pane` is on screen.
    fn is_pane_visible(&self, pane: Pane) -> bool {
        self.pane_rects().get(pane).is_some()
    }

    /// The visible pane under the pointer at `(x, y)`, `None` over the
    /// header, the status bar or the knob panel, or outside the window.
    fn pane_at(&self, x: f32, y: f32) -> Option<Pane> {
        if !self.render.canvas_rect.contains(pos2(x, y)) {
            return None;
        }
        self.pane_rects().pane_at(pos2(x, y))
    }

    /// The lane area both panes share: below the header, above the status
    /// bar, the full canvas width. Relative to the canvas origin, like every
    /// y the renderers add `rect.min.y` to.
    fn lane_area_rect(&self) -> Rect {
        Rect::from_min_max(
            pos2(
                self.render.canvas_rect.min.x,
                theme::HEADER_H + Self::HEADER_TIMELINE_GAP_Y,
            ),
            pos2(self.render.canvas_rect.max.x, self.footer_top()),
        )
    }

    /// The top of the footer band: the status bar and the inset below it.
    /// The browser panel stops here too.
    fn footer_top(&self) -> f32 {
        self.render.canvas_rect.max.y - theme::STATUS_H - Self::VIEW_BOTTOM_MARGIN_Y
    }

    /// The footer band this frame, in canvas space (see [`footer_rect`]).
    fn footer_rect(&self) -> Rect {
        footer_rect(
            self.render.canvas_rect,
            self.footer_top(),
            self.browser_width(),
        )
    }

    /// The active pane's rect. Falls back to the whole lane area for a
    /// hidden pane, so a stray hit-test there still gets sane geometry.
    fn pane_rect(&self) -> Rect {
        self.pane_rects()
            .get(self.active_pane())
            .unwrap_or_else(|| self.lane_area_rect())
    }

    /// The active pane's horizontal scroll offset.
    fn scroll_x(&self) -> f32 {
        match self.active_pane() {
            Pane::Arranger => self.render.arranger_scroll_x,
            Pane::Clip => self.render.clip_scroll_x,
        }
    }

    /// Scroll offset to render with (frozen for the clip pane's draw pass).
    fn render_scroll_x(&self) -> f32 {
        clip_pane_frame_value(self.active_pane(), self.render.clip_frame_scroll_x)
            .unwrap_or_else(|| self.scroll_x())
    }

    /// Cursor tick to render with (frozen for the clip pane's draw pass).
    fn render_cursor_tick(&self) -> i32 {
        clip_pane_frame_value(self.active_pane(), self.render.clip_frame_cursor_tick)
            .unwrap_or_else(|| self.cursor_tick_atomic().load(Ordering::Relaxed))
    }

    /// The active pane's playback position: the transport's in the arranger,
    /// and in the clip view the transport playhead mapped into the lead clip (`lead_clip_playback_tick`) — `None` while it is outside
    /// the clip, or there is no lead clip.
    fn pane_playback_tick(&self) -> Option<i32> {
        match self.active_pane() {
            Pane::Arranger => Some(self.playback_tick()),
            Pane::Clip => self.lead_clip_playback_tick(),
        }
    }

    /// The transport playhead in the lead clip's event-tick space, `None`
    /// while it is outside the clip's arrangement span. The clip view no
    /// longer loops the transport on its clip, so the clip's own playback
    /// counter stalls whenever playback runs elsewhere — see
    /// `archive/210-docked-clip-panel.md`.
    fn lead_clip_playback_tick(&self) -> Option<i32> {
        let (span, window) = self.lead_clip_placement()?;
        clip_event_tick_at(self.playback_tick(), span, window)
    }

    /// The clip view's span on the arrangement, for `⌘L` (`clip_span_in_arrangement`).
    fn lead_clip_span_in_arrangement(&self, span: (i32, i32)) -> Option<(i32, i32)> {
        let (clip_span, window) = self.lead_clip_placement()?;
        clip_span_in_arrangement(span, clip_span, window)
    }

    /// What to add to one of the lead clip's event ticks for the arrangement
    /// tick it sounds at.
    fn lead_clip_offset(&self) -> Option<i32> {
        let (span, window) = self.lead_clip_placement()?;
        Some(span.0 - window.0)
    }

    /// Where the lead clip plays, `(span, window)`: its arrangement span
    /// (end exclusive) and its window in event ticks. A take session's take
    /// is off the arrangement: its span is where it is heard in place, from
    /// the insert point for as long as its window.
    fn lead_clip_placement(&self) -> Option<((i32, i32), (i32, i32))> {
        let lead = self.lead_clip_time.as_ref()?;
        let window = (
            lead.region_start.load(Ordering::Relaxed),
            lead.region_end.load(Ordering::Relaxed),
        );
        let span = match &self.take_session {
            Some(session) => (session.start_tick, session.start_tick + window.1 - window.0),
            None => self
                .render
                .clip_shapes
                .iter()
                .find(|shape| shape.clip_id() == lead.clip_id)
                .map(|shape| (shape.start_tick(), shape.end_tick()))?,
        };
        Some((span, window))
    }

    /// Whether the transport is running, as this frame renders it: the clip
    /// pane's per-frame snapshot, taken with its playhead
    /// (`clip_frame_running`), else the live flag.
    fn render_running(&self) -> bool {
        clip_pane_frame_value(self.active_pane(), self.render.clip_frame_running)
            .unwrap_or_else(|| self.running.load(Ordering::Relaxed))
    }

    /// Playback tick to render with (frozen for the clip pane's draw pass), `None` where
    /// the active pane has no playhead to show (see `pane_playback_tick`).
    fn render_playback_tick(&self) -> Option<i32> {
        clip_pane_frame_value(self.active_pane(), self.render.clip_frame_playback_tick)
            .or_else(|| self.pane_playback_tick())
    }

    /// Horizontal scale for the active pane.
    fn pixels_per_tick(&self) -> f32 {
        px_per_beat_to_ppt(match self.active_pane() {
            Pane::Clip => self.clip_px_per_beat(),
            Pane::Arranger => self.arranger_px_per_beat(),
        })
    }

    /// Reciprocal of [`pixels_per_tick`](Self::pixels_per_tick).
    fn ticks_per_pixel(&self) -> f32 {
        1.0 / self.pixels_per_tick()
    }

    /// Screen x → absolute tick, snapped by the caller, never before tick 0:
    /// bar 1 in the arranger, the start of the clip's event space in the
    /// clip view.
    fn screen_x_to_tick(&self, screen_x: f32) -> i32 {
        self.screen_x_to_any_tick(screen_x).max(0)
    }

    /// [`screen_x_to_tick`](Self::screen_x_to_tick) without the floor at
    /// tick 0: the piano roll's note drag, which puts a note anywhere in
    /// time, before the clip's event space too, as the arrow keys do
    /// (`archive/720-drag-autoscroll.md`, changes while building).
    fn screen_x_to_any_tick(&self, screen_x: f32) -> i32 {
        let timeline_px = screen_x + self.scroll_x() - self.content_origin_x();
        pixels_to_ticks(timeline_px, self.ticks_per_pixel())
    }

    /// Screen x → absolute tick snapped to the pointer grid
    /// (`pointer_grid_ticks`): the raw tick with snap off.
    fn snapped_tick_at(&self, screen_x: f32) -> i32 {
        snap_to_grid(self.screen_x_to_tick(screen_x), self.pointer_grid_ticks())
    }

    /// Inverse of `screen_x_to_tick`: maps an absolute tick to its rounded screen
    /// x. Uses `scroll_x()` rather than `render_scroll_x()` so the two
    /// conversions stay exact inverses of each other in every view.
    fn tick_to_screen_x(&self, tick: i32) -> f32 {
        self.tick_to_x(tick).round()
    }

    /// [`tick_to_screen_x`](Self::tick_to_screen_x) unrounded — for a body
    /// whose far edge is measured from it (clip and note bodies, thumbnails).
    fn tick_to_x(&self, tick: i32) -> f32 {
        tick as f32 * self.pixels_per_tick() + self.content_origin_x() - self.scroll_x()
    }

    /// Drops the time selection along with any drag in progress. The selection is
    /// scoped to a single arranger visit, so leaving the view discards it.
    fn clear_time_selection(&mut self) {
        self.gesture.time_selection = None;
        self.gesture.time_selection_anchor = None;
        self.gesture.time_selection_settling = None;
    }

    /// Drops the clip view's time selections, the piano roll's and the lower
    /// lane's: they are in the lead clip's event ticks.
    fn clear_clip_time_spans(&mut self) {
        self.gesture.duplicate_span = None;
        self.clear_wheel_span();
    }

    /// Drops the hover cursor line and every view-local gesture — selection,
    /// marquee, drags and their hovers. On every clip entry and exit and on
    /// project load.
    fn clear_gestures(&mut self) {
        self.gesture.hover_cursor = None;
        self.clear_time_selection();
        self.clear_event_marquee();
        self.clear_clip_time_spans();
        self.gesture.automation_mark = None;
        self.clear_note_drag();
        self.clear_clip_resize();
        self.clear_window_edge_drag();
        self.clear_region_drag();
        self.gesture.marker_drag = None;
        self.gesture.overview_drag = None;
        self.gesture.overview_hover = false;
        self.clear_clip_move_drag();
        self.clear_track_mix_drag();
    }

    /// Re-arms the arranger's cursor-follow paging, so it pages to the
    /// cursor on the next arranger frame.
    fn rearm_arranger_follow(&mut self) {
        self.render.arranger_follow_suspended = false;
        self.render.arranger_follow_last_cursor_tick = None;
    }

    /// The shape of `(track_idx, clip_id)`, if present.
    fn clip_shape(&self, track_idx: usize, clip_id: Uuid) -> Option<&ClipShape> {
        self.render
            .clip_shapes
            .iter()
            .find(|shape| shape.matches(track_idx, clip_id))
    }

    /// The piano-roll shape of note `event_id`, if present.
    fn event_shape(&self, event_id: Uuid) -> Option<&EventShape> {
        self.render
            .event_shapes
            .iter()
            .find(|shape| shape.matches(event_id))
    }

    /// What a drag pressed on note `pressed_id` acts on — Ableton's rule,
    /// shared by the velocity and note move / resize drags: the whole
    /// selection when the pressed note is in it, else the pressed note alone
    /// (the real selection untouched). Returns whether the pressed note was
    /// selected, and the targets.
    fn drag_targets(&self, pressed_id: Uuid) -> (bool, Vec<Uuid>) {
        if self
            .event_shape(pressed_id)
            .is_some_and(|shape| shape.is_selected())
        {
            let selected = self
                .render
                .event_shapes
                .iter()
                .filter(|shape| shape.is_selected())
                .map(|shape| shape.event_id())
                .collect();
            (true, selected)
        } else {
            (false, vec![pressed_id])
        }
    }

    /// Drops any in-progress note move / resize drag and its hover state.
    fn clear_note_drag(&mut self) {
        self.gesture.note_drag = None;
        self.gesture.note_hover = None;
    }

    /// Drops any in-progress clip edge resize drag and its hover state. Like
    /// `clear_time_selection`, scoped to a single arranger visit.
    fn clear_clip_resize(&mut self) {
        self.gesture.clip_resize_drag = None;
        self.gesture.clip_resize_hover = None;
    }

    /// Drops any in-progress window band handle drag, uncommitted, its hover
    /// state, and a released one's held preview.
    fn clear_window_edge_drag(&mut self) {
        self.gesture.window_edge_drag = None;
        self.gesture.window_edge_commit = None;
        self.gesture.window_edge_hover = None;
    }

    /// Drops any in-progress loop band drag and its hover state. The bounds
    /// a drag already sent stay: they are the loop now.
    fn clear_region_drag(&mut self) {
        self.gesture.region_drag = None;
        self.gesture.region_hover = None;
    }

    /// Drops a released window band drag's held preview once the clip's
    /// committed window is no longer the one it was released over: the edit
    /// has landed (or anything else moved the window), so the committed
    /// window is what to draw. Run each frame after the UI events, in the
    /// clip pane.
    fn settle_window_edge_commit(&mut self) {
        if self
            .gesture
            .window_edge_commit
            .is_some_and(|commit| commit.before != self.region_bounds_for_render())
        {
            self.gesture.window_edge_commit = None;
        }
    }

    /// Drops any in-progress clip band (move) drag and its hover state
    /// without committing anything — the ghost simply vanishes. Like
    /// `clear_clip_resize`, scoped to a single arranger visit; also the Esc
    /// cancel.
    fn clear_clip_move_drag(&mut self) {
        self.gesture.clip_move_drag = None;
        self.gesture.clip_move_hover = None;
    }

    /// Drops any in-progress track-header volume/pan drag and its hover state,
    /// plus the S/M button hover. Like `clear_clip_resize`, scoped to a single
    /// arranger visit.
    fn clear_track_mix_drag(&mut self) {
        self.gesture.track_mix_drag = None;
        self.gesture.track_mix_hover = None;
        self.gesture.track_button_hover = None;
    }

    /// The engine slot of the track at `track_idx` (`TrackLane::slot`) —
    /// where its mix values and plugin live. `None` out of range.
    fn track_slot(&self, track_idx: usize) -> Option<usize> {
        self.tracks.get(track_idx).map(|lane| lane.slot)
    }

    /// The accent colour of the track at `track_idx` — its own colour slot
    /// (`TrackLane::color`), so it stays with the track when one above it is
    /// added or removed. The position's colour out of range.
    fn track_color(&self, track_idx: usize) -> Color32 {
        theme::track_color(
            self.tracks
                .get(track_idx)
                .map_or(track_idx, |lane| lane.color),
        )
    }

    /// The selected track's accent colour; the theme accent with none.
    fn selected_track_color(&self) -> Color32 {
        self.selected_track_idx
            .map_or_else(theme::accent, |track_idx| self.track_color(track_idx))
    }

    /// The accent colour of the lead clip's track — the clip view's notes.
    /// The lead clip is always on the selected track.
    fn lead_clip_color(&self) -> Color32 {
        self.selected_track_color()
    }

    /// Whether the performance lane is the arranger's selected row. The
    /// view has no selected track only then: every other selection change
    /// arrives as a track (`UiEvent::TrackSelected`).
    fn performance_lane_selected(&self) -> bool {
        self.selected_track_idx.is_none()
    }

    /// The lead clip's arrangement room before the next clip on its track,
    /// from the clip shapes; `None` with no lead clip or nothing after it.
    /// In a take session, the take's room, which the session brought along.
    /// The window band's preview clamps to it as the sequencer does
    /// (`clip_window_with_edge_at`), so it must stay the same rule as
    /// `Track::next_clip_start_after`: the nearest clip starting after the
    /// lead clip's start on its track.
    fn lead_clip_room(&self) -> Option<i32> {
        if let Some(session) = &self.take_session {
            return session.room;
        }
        let lead_id = self.lead_clip_time.as_ref()?.clip_id;
        let lead = self
            .render
            .clip_shapes
            .iter()
            .find(|shape| shape.clip_id() == lead_id)?;
        self.render
            .clip_shapes
            .iter()
            .filter(|shape| {
                shape.track_idx() == lead.track_idx() && shape.start_tick() > lead.start_tick()
            })
            .map(|shape| shape.start_tick() - lead.start_tick())
            .min()
    }

    /// The window a live window band drag would commit if released now —
    /// the sequencer's own rule (`clip_window_with_edge_at`) over the room
    /// frozen at the press, its edges a tick apart in a take session. `None`
    /// with no drag or before the pointer moved.
    fn window_drag_preview(&self) -> Option<(i32, i32)> {
        let drag = self.gesture.window_edge_drag?;
        let window = self.region_bounds_for_render();
        let framing_take = self.take_session.is_some();
        clip_window_with_edge_at(
            framing_take,
            drag.edge,
            drag.target?,
            window,
            drag.room,
            drag.reach.1,
        )
    }

    /// The lead clip's window as the clip view draws it: a live window band
    /// drag's preview, then a released one's until the sequencer applies it
    /// (`WindowEdgeCommit`), otherwise the clip's window. Drawing only — the
    /// playhead and everything else that maps time keep the committed
    /// window (`region_bounds_for_render`), which is what plays.
    fn clip_window_for_render(&self) -> (i32, i32) {
        self.window_drag_preview()
            .or_else(|| self.gesture.window_edge_commit.map(|commit| commit.after))
            .unwrap_or_else(|| self.region_bounds_for_render())
    }

    /// Reads `track_idx`'s mute flag from its slot's shared atomics.
    fn track_muted(&self, track_idx: usize) -> bool {
        self.track_slot(track_idx)
            .is_some_and(|slot| self.track_mix.muted(slot))
    }

    /// Reads `track_idx`'s solo flag from its slot's shared atomics.
    fn track_soloed(&self, track_idx: usize) -> bool {
        self.track_slot(track_idx)
            .is_some_and(|slot| self.track_mix.soloed(slot))
    }

    /// Reads `track_idx`'s mixer volume (dB) from its slot's shared atomics.
    /// `0.0` (unity) for an out-of-range index or an untouched track.
    fn track_volume_db(&self, track_idx: usize) -> f32 {
        self.track_slot(track_idx)
            .map_or(0.0, |slot| self.track_mix.volume_db(slot))
    }

    /// Reads `track_idx`'s stereo balance (`-1.0`..=`1.0`, `0.0` = centre).
    fn track_pan(&self, track_idx: usize) -> f32 {
        self.track_slot(track_idx)
            .map_or(0.0, |slot| self.track_mix.pan(slot))
    }

    /// How many tracks the project has — one lane per track in the mirror
    /// (`UiEvent::TracksChanged`), so it is never zero.
    fn track_count(&self) -> usize {
        self.tracks.len()
    }

    /// True when `track_idx` currently hosts a plugin instrument, so its header
    /// shows volume/pan bars.
    fn track_has_instrument(&self, track_idx: usize) -> bool {
        self.track_instrument(track_idx).is_some()
    }

    /// Drops the event marquee box along with any drag in progress. Unlike
    /// `clear_time_selection`, this never touches the actual event
    /// selection — that lives in `Clip::event_selection` and is meant to
    /// persist after the drag ends; this only clears the view-local
    /// rendering/drag state so no stale box survives a view change.
    fn clear_event_marquee(&mut self) {
        self.gesture.event_marquee_anchor = None;
        self.gesture.event_marquee_rect = None;
    }

    /// The grid visible in the active pane: zoom-adaptive everywhere
    /// (`grid_tiers` at the pane's scale and grid density, in the project's
    /// meter) — the arranger's surface in the arranger (never finer than a
    /// 16th), the piano roll's in the clip view (down to a 256th zoomed in;
    /// see `GridSurface`). Drives the grid lines, ruler labels, snap and
    /// cursor-follow paging alike — see `grid.rs`.
    fn grid_tiers(&self) -> GridTiers {
        self.grid_tiers_at(self.pane_grid(self.active_pane()).density)
    }

    /// [`grid_tiers`](Self::grid_tiers) at `density` in place of the
    /// active pane's own (its subdivision kept).
    fn grid_tiers_at(&self, density: GridDensity) -> GridTiers {
        let pane = self.active_pane();
        let surface = match pane {
            Pane::Clip => GridSurface::PianoRoll,
            Pane::Arranger => GridSurface::Arranger,
        };
        grid_tiers(
            self.pixels_per_tick(),
            surface,
            density,
            self.pane_grid(pane).subdivision,
            self.meter(),
        )
    }

    /// `pane`'s grid choices (`archive/710-grid-density-and-snap.md` decision 5).
    fn pane_grid(&self, pane: Pane) -> PaneGrid {
        match pane {
            Pane::Clip => self.render.clip_grid,
            Pane::Arranger => self.render.arranger_grid,
        }
    }

    /// `pane`'s grid choices, to change: the grid keys change the focused
    /// pane's, as the zoom keys do.
    fn pane_grid_mut(&mut self, pane: Pane) -> &mut PaneGrid {
        match pane {
            Pane::Clip => &mut self.render.clip_grid,
            Pane::Arranger => &mut self.render.arranger_grid,
        }
    }

    /// `⌘1` (`step` +1, narrower) / `⌘2` (−1): steps the grid density of
    /// the pane with the keyboard to the nearest level that changes its grid
    /// at the zoom now (`GridDensity::visible_step`); with none that way the
    /// key does nothing (`archive/710-grid-density-and-snap.md` decision 6 and
    /// § Changes while building).
    fn step_grid_density(&mut self, step: isize) {
        let pane = self.focused_pane();
        let density = self.in_pane(pane, |display| {
            let current = display.pane_grid(pane).density;
            current.visible_step(step, |level| display.grid_tiers_at(level).snap_ticks)
        });
        self.pane_grid_mut(pane).density = density;
    }

    /// `⌘3`: turns the triplet grid on or off in the pane with the keyboard
    /// (`archive/710-grid-density-and-snap.md` decisions 8–10). Below the beat
    /// only, so at the beat or coarser nothing changes.
    fn toggle_triplet_grid(&mut self) {
        let grid = self.pane_grid_mut(self.focused_pane());
        grid.subdivision = grid.subdivision.toggled();
    }

    /// `⌘4`: turns snap off or on in the pane with the keyboard
    /// (`archive/710-grid-density-and-snap.md` decision 11).
    fn toggle_snap(&mut self) {
        let grid = self.pane_grid_mut(self.focused_pane());
        grid.snap = !grid.snap;
    }

    /// Whether a timeline pane is on screen for the view-only keys (the
    /// zoom, zoom to fit / back, the grid keys): the arranger view, or the
    /// clip panel shown.
    fn timeline_pane_shown(&self) -> bool {
        self.view_state() == ViewState::Arranger || self.is_pane_visible(Pane::Clip)
    }

    /// The grid's finest visible tier in the active pane
    /// (`GridTiers::snap_ticks`), which follows the zoom. The keyboard's
    /// plain Left/Right step walks it (`MoveCursorByGrid` →
    /// `TransportCommand::MoveCursor` in the arranger,
    /// `SequencerCommand::NudgeClipCursorByGrid` in `Clip`), as do the other
    /// arrow-key nudges, snap on or off: a key has no position to take a raw
    /// tick from (`archive/710-grid-density-and-snap.md` decision 12). Pointer
    /// gestures go through [`pointer_grid_ticks`](Self::pointer_grid_ticks).
    fn cursor_grid_ticks(&self) -> i32 {
        self.grid_tiers().snap_ticks
    }

    /// Whether a pointer gesture in the active pane lands on the grid: the
    /// pane's snap (`⌘4`), inverted while `⌘` is held during a drag that
    /// snaps in this pane (`GestureState::snapping_drag`,
    /// `archive/710-grid-density-and-snap.md` decisions 11 and 13). The press
    /// itself snaps: `⌘` takes over from the drag on, and a `⌘`-press on a
    /// note, the velocity drag, leaves snap alone. The header's `GRID` cell
    /// shows it for the focused pane, which a press makes the pane being
    /// dragged in, so it flips with `⌘` mid-drag.
    fn pointer_snaps(&self) -> bool {
        let pane = self.active_pane();
        let command_in_drag = self.gesture.command_held
            && self.gesture.press_pane == Some(pane)
            && self.gesture.snapping_drag();
        self.snaps_in(pane, command_in_drag)
    }

    /// The snap rule the pointer and the note keys share: `pane`'s switch
    /// (`⌘4`), inverted, either way round, by `inverted` — `⌘` held during
    /// a drag that snaps, or with a note key (`archive/710-grid-density-and-snap.md`
    /// decision 13 and § Changes while building).
    fn snaps_in(&self, pane: Pane, inverted: bool) -> bool {
        self.pane_grid(pane).snap != inverted
    }

    /// Grid resolution (in ticks) that every mouse gesture snaps to —
    /// cursor-line hover, click placement, time-selection drag edges,
    /// clip moves and edges, automation stretches, note moves and resizes, the window band, the
    /// loop band, marker drags, wheel-lane and duplicate spans: the
    /// visible grid ([`cursor_grid_ticks`](Self::cursor_grid_ticks)) while
    /// [`pointer_snaps`](Self::pointer_snaps), else a single tick, so
    /// `snap_to_grid` leaves the raw tick under the pointer (the note keys
    /// take `FINE_NUDGE_TICKS` instead). In the arranger
    /// a nearer clip edge wins over the grid while snapping
    /// (`pointer_tick_at`).
    fn pointer_grid_ticks(&self) -> i32 {
        if self.pointer_snaps() {
            self.cursor_grid_ticks()
        } else {
            1
        }
    }

    /// The project's time signature.
    fn meter(&self) -> Meter {
        Meter::from_bits(self.meter.load(Ordering::Relaxed))
    }

    /// How far each performance-lane key jumps, as chosen (a half bar in an
    /// odd meter too: `KeyLength::in_meter` gives what plays).
    fn performance_lane_key_length(&self) -> KeyLength {
        KeyLength::from_bits(self.performance_lane_key_length.load(Ordering::Relaxed))
    }

    /// Whether a lane press while running waits for the next beat
    /// (`archive/610-launch-quantize.md`), as the sequencer stored it.
    fn performance_lane_launch_quantize(&self) -> bool {
        self.performance_lane_launch_quantize
            .load(Ordering::Relaxed)
    }

    /// The player's hand on the performance lane, as the sequencer placed it.
    fn performance_lane_hand(&self) -> Hand {
        Hand::from_bits(self.performance_lane_hand.load(Ordering::Relaxed))
    }

    /// The current transport playback tick.
    fn playback_tick(&self) -> i32 {
        self.playback_tick.load(Ordering::Relaxed)
    }

    // --- Layout helpers ---
    /// Top y of the active pane (its timeline strip's top edge).
    fn track_area_top(&self) -> f32 {
        self.pane_rect().min.y
    }

    /// Top y of the active pane's timeline strip: the pane's top, under the
    /// overview strip in the arranger (`overview_h`). Every y measured from
    /// the timeline goes through this, so the two panes can't drift.
    fn timeline_top(&self) -> f32 {
        self.track_area_top() + overview_h(self.active_pane())
    }

    /// Bottom y of the active pane.
    fn track_area_bottom(&self) -> f32 {
        self.pane_rect().max.y
    }

    /// Height of the active pane.
    fn track_area_h(&self) -> f32 {
        self.track_area_bottom() - self.track_area_top()
    }

    /// Left x where timeline content starts (after the track header / piano
    /// gutter of the active pane).
    fn content_origin_x(&self) -> f32 {
        match self.active_pane() {
            // From the clip pane's own left edge, right of the knob panel's
            // column (`pane_rects`).
            Pane::Clip => {
                let pane_left = self
                    .pane_rects()
                    .clip
                    .map_or(0.0, |clip| clip.min.x - self.render.canvas_rect.min.x);
                pane_left + Self::PIANO_MARGIN_W * 2.0
            }
            Pane::Arranger => Self::TRACK_COLUMN_W,
        }
    }

    /// Right x where timeline content ends.
    fn content_right_x(&self) -> f32 {
        self.render.canvas_rect.max.x - Self::RIGHT_PADDING_X
    }
    /// Width of the timeline content area.
    fn content_w(&self) -> f32 {
        (self.content_right_x() - self.content_origin_x()).max(1.0)
    }

    /// True when screen-x `x` lies within the content area — between the left
    /// track-header / piano gutter and the right padding. Full-height overlay
    /// lines (the cursor line, the playhead) are skipped when it's false, so a
    /// scrolled-away tick doesn't paint a stray line into the gutter.
    fn content_x_on_screen(&self, x: f32) -> bool {
        is_within_content(x, self.content_origin_x(), self.content_right_x())
    }
}

/// Whether screen-x `x` lies between the content edges `left` and `right`,
/// give or take the half point `tick_to_screen_x` can round by: a clip opens
/// with its end on the right edge, which may sit on a half point, and the
/// end's handle must not round itself off screen.
fn is_within_content(x: f32, left: f32, right: f32) -> bool {
    (left - 0.5..=right + 0.5).contains(&x)
}

#[cfg(test)]
mod tests {
    use super::is_within_content;

    /// A clip opened across the width has its end on the right edge; on a
    /// half-point pane the end rounds past it and must still count as shown.
    #[test]
    fn an_edge_rounded_past_the_content_is_on_screen() {
        let (left, right) = (60.0_f32, 1100.5_f32);
        assert!(right.round() > right, "the rounding this guards against");
        assert!(is_within_content(right.round(), left, right));
        assert!(is_within_content(left, left, right));
        assert!(!is_within_content(right + 1.0, left, right));
        assert!(!is_within_content(left - 1.0, left, right));
    }
}
