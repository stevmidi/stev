//! `handle_input_event` — the `match` over every
//! [`InputEvent`] the view forwards, and
//! the per-binding `handle_*` helpers it calls.
//!
//! The commands arrive resolved, as `InputEvent::Action` (`core/keymap.rs`);
//! the keys that are not commands (arrows, Esc, Enter, Tab) as `KeyPressed`.
//! Arms branch on `view_state` + [`ClipContext`] here; a few match a
//! purpose-built variant the view pre-resolved (see `input_event.rs`).
//! Keyboard is the primary surface — `010-keybindings.md` catalogues the
//! bindings, `020-views-and-state.md` the transitions.

use egui::Key;

use crate::core::sequencer::{PassStep, TempoGesture};
use crate::core::{
    input_event::{InputEvent, KeyModifiers, is_pane_focus_key},
    keymap::Action,
    settings::{clamp_midi_out_offset_ms, update_settings},
};
use crate::models::clip::ClipEdge;

use super::*;

/// Which clip-family context a key press lands in — used to pick the right
/// behaviour for a shared binding. The two `Clip*` contexts are one view
/// (`ViewState::Clip`) split by whether any notes are selected
/// (`SharedAtomics::has_event_selection`): the arrows, `Delete`, `M` and `⌘+D`
/// act on the selection when there is one, and move the cursor (or do
/// nothing) when there isn't. `Q` is the exception: it quantizes the whole
/// clip when nothing is selected.
enum ClipContext {
    /// The arrangement timeline.
    Arranger,
    /// A clip's piano roll with nothing selected: navigation.
    Clip,
    /// A clip's piano roll with notes selected: editing them.
    ClipWithSelection,
}

impl EventHandlers {
    // --- Event handlers ---
    /// Dispatches every `InputEvent` the view forwards. Most arms match an
    /// `Action`, a fixed `KeyPressed` or a mouse variant directly and branch
    /// on `view_state`/`clip_context` here; a handful of arms instead match a purpose-built
    /// variant (e.g. `SetRegionToTimeSelectionOrToggleLoop`,
    /// `RemoveClipsInSelection`) that `Display::forward_input_event`
    /// pre-resolved because the operand — a view-local time selection or drag
    /// anchor — isn't available here. That's the only reason a key gets
    /// intercepted upstream instead of arriving raw; see the doc comment on
    /// `forward_input_event` before adding a new binding.
    pub(crate) fn handle_input_event(&self, event: &InputEvent) {
        match event {
            InputEvent::KeyPressed {
                key: Key::ArrowLeft,
                modifiers,
            } => self.handle_left_right_keys(-1, modifiers),

            InputEvent::KeyPressed {
                key: Key::ArrowRight,
                modifiers,
            } => self.handle_left_right_keys(1, modifiers),

            InputEvent::KeyPressed {
                key: Key::ArrowUp,
                modifiers,
            } => self.handle_prev_next_keys(-1, modifiers),

            InputEvent::KeyPressed {
                key: Key::ArrowDown,
                modifiers,
            } => self.handle_prev_next_keys(1, modifiers),

            // Stretch the whole clip a bar longer/shorter, retiming its notes
            // to fill the new length (`RetimeClipEdit::rescale_selected`) —
            // Logic's Option-drag time-stretch. A whole-clip op, so the event
            // selection is irrelevant.
            InputEvent::Action(Action::StretchClipLonger) => {
                self.send_sequencer(SequencerCommand::RescaleSelectedClipTempo(1));
            }
            InputEvent::Action(Action::StretchClipShorter) => {
                self.send_sequencer(SequencerCommand::RescaleSelectedClipTempo(-1));
            }

            // Cubase-style transport "Stop", paired with `PlayFromCursor`'s
            // "Start" below.
            InputEvent::Action(Action::Stop) => self.send_transport(TransportCommand::Stop),

            // Cubase-style transport "Start" — an unconditional restart,
            // running or not. In the clip view it starts from the clip cursor
            // (the arranger cursor stays put). In `Arranger` it is the play /
            // stop toggle. One global action whose meaning follows the pane,
            // so the clip view's arm must come first: a global action and a
            // scoped one can't share a default chord (`docs/archive/320`).
            InputEvent::Action(Action::PlayFromCursor)
                if matches!(
                    self.clip_context(),
                    ClipContext::Clip | ClipContext::ClipWithSelection
                ) =>
            {
                self.send_sequencer(SequencerCommand::PlayFromClipCursor);
            }

            InputEvent::Action(Action::TogglePlayback | Action::PlayFromCursor) => {
                self.send_transport(TransportCommand::TogglePlayback);
            }

            InputEvent::Commit { frame } => {
                self.send_sequencer(SequencerCommand::Commit { frame: *frame });
            }
            InputEvent::Action(Action::EarlierPass) => {
                self.send_sequencer(SequencerCommand::StepPass(PassStep::Earlier));
            }
            InputEvent::Action(Action::LaterPass) => {
                self.send_sequencer(SequencerCommand::StepPass(PassStep::Later));
            }

            InputEvent::Action(Action::MuteNotes) => self.handle_mute(),

            // Crop the open clip to its window, whatever is selected; the
            // arranger's `⌘J` (`Merge`) goes through `Display`, for the
            // marquee.
            InputEvent::Action(Action::CropClip) => {
                self.send_sequencer(SequencerCommand::CropClip);
            }

            // Select every note in the open clip (the workflow publishes the
            // selection, so the arrows then edit). The arranger's
            // `SelectAllClips` is view-local, consumed in
            // `Display::forward_input_event`.
            InputEvent::Action(Action::SelectAllNotes) => {
                self.send_sequencer(SequencerCommand::SelectAllEvents);
            }

            // `⌘⌥1`–`⌘⌥9` set a marker at the arranger cursor, `1`–`9` recall
            // it, from either pane (`archive/600-markers.md` decisions 3 and 4).
            InputEvent::Action(Action::SetMarker(number)) => {
                self.send_sequencer(SequencerCommand::SetMarker { number: *number });
            }
            // `S` starts a tempo section at the cursor's bar
            // (`archive/740-tempo-sections.md` decision 2).
            InputEvent::Action(Action::AddTempoSection) => {
                self.send_sequencer(SequencerCommand::AddTempoSection);
            }
            InputEvent::Action(Action::RecallMarker(number)) => {
                self.send_transport(TransportCommand::RecallMarker { number: *number });
            }

            InputEvent::Action(Action::Undo) => self.send_sequencer(SequencerCommand::Undo),
            InputEvent::Action(Action::Redo) => self.send_sequencer(SequencerCommand::Redo),

            // ⌘+V pastes the clip clipboard at the cursor in the Arranger
            // and the note clipboard at the clip cursor in the clip view.
            // Arrives as `InputEvent::Paste` — egui-winit turns the paste chord
            // into `egui::Event::Paste` and swallows the raw `V` key.
            // (Shift+⌘+C likewise arrives as `InputEvent::Copy { shift: true }`,
            // resolved in `Display::forward_input_event` against the view-local
            // time selection before it reaches here.)
            // ⇧ makes it Paste Time: the same paste, inserting the copied
            // length at the cursor instead of overwriting.
            InputEvent::Paste { shift: false, .. } if self.view_state() == ViewState::Arranger => {
                self.send_sequencer(SequencerCommand::PasteClips);
            }
            InputEvent::Paste { shift: true, .. } if self.view_state() == ViewState::Arranger => {
                self.send_sequencer(SequencerCommand::PasteTime);
            }
            InputEvent::Paste { .. } if self.view_state() == ViewState::Clip => {
                self.send_sequencer(SequencerCommand::PasteNotes);
            }

            // Plain ⌘+C / ⌘+X in the clip view copy / cut the
            // selected notes. The Arranger resolves both (and the Shift forms)
            // in `Display::forward_input_event`; the clip view's Shift forms
            // fall through here and do nothing.
            InputEvent::Copy { shift: false } if self.view_state() == ViewState::Clip => {
                self.send_sequencer(SequencerCommand::CopyNotes);
            }
            InputEvent::Cut { shift: false } if self.view_state() == ViewState::Clip => {
                self.send_sequencer(SequencerCommand::CutNotes);
            }

            // ⌘+D in the clip view duplicates the selected notes, the
            // note twin of the Arranger's Duplicate Clips; the view resolves
            // its duplicate span into the event. Bare `D` is spare.
            InputEvent::DuplicateNotes { span }
                if matches!(self.clip_context(), ClipContext::ClipWithSelection) =>
            {
                self.send_sequencer(SequencerCommand::DuplicateSelectedEvents { span: *span });
            }

            // Shift+Tab, and plain Tab with the clip panel hidden or
            // maximized: a docked plain Tab is a pure focus move the view
            // takes (`Display::forward_input_event`) and never reaches here.
            InputEvent::KeyPressed {
                key: Key::Tab,
                modifiers,
            } if modifiers.shift || is_pane_focus_key(Key::Tab, *modifiers) => {
                self.handle_shift_tab();
            }

            // `[`/`]` move the start/end edge of a clip to the cursor
            // (`220-capture-without-pending-view.md`): an arrangement trim in
            // the arranger, a start/end marker in the clip view. Layouts
            // that type the brackets with ⌥ or ⇧ (Nordic, German) reach them
            // too: the keymap drops those modifiers (`Chord::from_press`).
            InputEvent::Action(Action::ClipStartToCursor) => {
                self.send_sequencer(SequencerCommand::SetClipEdgeToCursor(ClipEdge::Start));
            }
            InputEvent::Action(Action::ClipEndToCursor) => {
                self.send_sequencer(SequencerCommand::SetClipEdgeToCursor(ClipEdge::End));
            }

            // Bare `Enter` fits the tempo to a clip trimmed off whole bars, in
            // the arranger and the clip view (`FitTempo`). The overlays (settings modal, dialogs, text fields) consume it upstream,
            // and `Shift+Enter` stays unbound.
            InputEvent::KeyPressed {
                key: Key::Enter,
                modifiers,
            } if !modifiers.shift && !modifiers.command && !modifiers.alt => {
                self.send_sequencer(SequencerCommand::FitTempo);
            }

            InputEvent::Action(Action::DeleteNotes) => self.handle_delete(),

            InputEvent::KeyPressed {
                key: Key::Escape,
                modifiers: _,
            } => self.handle_escape(),

            InputEvent::ConfirmFilename { filename, folder } => {
                self.send_sequencer(SequencerCommand::SaveProject {
                    filename: filename.clone(),
                    folder: folder.clone(),
                });
            }

            InputEvent::SaveTemplate { name } => {
                self.send_sequencer(SequencerCommand::SaveTemplate { name: name.clone() });
            }

            InputEvent::MarqueeChanged(marquee) => {
                self.send_sequencer(SequencerCommand::SetMarquee(*marquee));
            }

            InputEvent::ModalChanged(open) => {
                self.send_sequencer(SequencerCommand::SetModalOpen(*open));
            }

            InputEvent::ExportClip { time_bounds, name } => {
                self.send_sequencer(SequencerCommand::ExportClip {
                    time_bounds: *time_bounds,
                    name: name.clone(),
                });
            }

            InputEvent::ExportAudio { time_bounds, name } => {
                self.send_sequencer(SequencerCommand::ExportAudio {
                    time_bounds: *time_bounds,
                    name: name.clone(),
                });
            }

            InputEvent::ImportMidiClip { clip, name, target } => {
                self.send_sequencer(SequencerCommand::ImportMidiClip {
                    clip: clip.clone(),
                    name: name.clone(),
                    target: *target,
                });
            }

            InputEvent::ProjectAction {
                action,
                discard_changes,
            } => {
                self.send_sequencer(SequencerCommand::ProjectAction {
                    action: action.clone(),
                    discard_changes: *discard_changes,
                });
            }

            InputEvent::ApplyStagedProject => {
                self.send_sequencer(SequencerCommand::ApplyStagedProject);
            }

            InputEvent::AnswerRecovery { restore } => {
                self.send_sequencer(SequencerCommand::AnswerRecovery { restore: *restore });
            }

            InputEvent::LibraryChanged(change) => {
                self.send_sequencer(SequencerCommand::LibraryChanged(change.clone()));
            }

            InputEvent::SetTrackOutput { track, output } => {
                self.send_sequencer(SequencerCommand::SetTrackOutput {
                    track: *track,
                    output: output.clone(),
                });
            }

            InputEvent::CaptureTrackInstrumentState { slot, state } => {
                self.send_sequencer(SequencerCommand::SetTrackInstrumentState {
                    slot: *slot,
                    state: state.clone(),
                });
            }

            InputEvent::AddTrack { track_idx } => {
                self.send_sequencer(SequencerCommand::AddTrack {
                    track_idx: *track_idx,
                });
            }

            InputEvent::RemoveTrack { track_idx } => {
                self.send_sequencer(SequencerCommand::RemoveTrack {
                    track_idx: *track_idx,
                });
            }

            InputEvent::MoveTrack { from, to } => {
                self.send_sequencer(SequencerCommand::MoveTrack {
                    from: *from,
                    to: *to,
                });
            }

            InputEvent::ChangeMarker { number, change } => {
                self.send_sequencer(SequencerCommand::ChangeMarker {
                    number: *number,
                    change: change.clone(),
                });
            }
            InputEvent::ChangeTempoSection { tick, change } => {
                self.send_sequencer(SequencerCommand::ChangeTempoSection {
                    tick: *tick,
                    change: *change,
                });
            }
            InputEvent::RenameTrack { track_idx, name } => {
                self.send_sequencer(SequencerCommand::RenameTrack {
                    track_idx: *track_idx,
                    name: name.clone(),
                });
            }

            InputEvent::SetKnobParam {
                track_idx,
                knob,
                param,
            } => {
                self.send_sequencer(SequencerCommand::SetKnobParam {
                    track_idx: *track_idx,
                    knob: *knob,
                    param: *param,
                });
            }

            InputEvent::HoldKnob {
                track_idx,
                knob,
                start,
                tick,
            } => {
                self.send_sequencer(SequencerCommand::HoldKnob {
                    track_idx: *track_idx,
                    knob: *knob,
                    start: *start,
                    tick: *tick,
                });
            }

            InputEvent::ReleaseKnob {
                track_idx,
                knob,
                tick,
            } => {
                self.send_sequencer(SequencerCommand::ReleaseKnob {
                    track_idx: *track_idx,
                    knob: *knob,
                    tick: *tick,
                });
            }

            InputEvent::SetKnobValue {
                track_idx,
                knob,
                value,
                tick,
            } => {
                self.send_sequencer(SequencerCommand::SetKnobValue {
                    track_idx: *track_idx,
                    knob: *knob,
                    value: *value,
                    tick: *tick,
                });
            }

            InputEvent::PluginStateChanged { track_idx } => {
                self.send_sequencer(SequencerCommand::PluginStateChanged {
                    track_idx: *track_idx,
                });
            }

            InputEvent::ConfirmMidiPorts { in_port, out_port } => {
                update_settings("MIDI ports", |settings| {
                    settings.midi_in_port = (!in_port.is_empty()).then(|| in_port.clone());
                    settings.midi_out_port = (!out_port.is_empty()).then(|| out_port.clone());
                });
            }

            InputEvent::SetMidiOutOffset { out_offset_ms } => {
                let offset = clamp_midi_out_offset_ms(*out_offset_ms);
                // Publish before persisting: the `"midiout"` thread reads this
                // per message, so the new offset applies to the very next note
                // whether or not the write to disk succeeds.
                self.midi_out_offset_ms.store(offset, Ordering::Relaxed);
                update_settings("MIDI output offset", |settings| {
                    settings.midi_out_offset_ms = offset;
                });
            }

            InputEvent::SetKeybedSize { size } => {
                self.send_sequencer(SequencerCommand::SetKeybedSize(*size));
                update_settings("keybed size", |settings| {
                    settings.keybed_keys = size.keys();
                });
            }

            InputEvent::SaveAgentBridge { enabled } => {
                update_settings("AI agents setting", |settings| {
                    settings.agent_bridge = *enabled;
                });
            }

            InputEvent::SaveAudioPrefs { prefs } => {
                update_settings("audio settings", |settings| settings.set_audio_prefs(prefs));
            }

            InputEvent::SaveTheme { theme_index } => {
                update_settings("theme", |settings| settings.theme_index = *theme_index);
            }

            InputEvent::Action(Action::ToggleMetronome) => {
                self.send_transport(TransportCommand::ToggleMetronomeMute);
            }

            InputEvent::Action(Action::TapTempo) => self.send_sequencer(SequencerCommand::TapTempo),

            InputEvent::FocusPane { pane } => {
                self.send_sequencer(SequencerCommand::FocusPane(*pane));
            }

            // Routed by the pane the click landed in, not by `view_state()`:
            // a click in the unfocused pane sends `FocusPane` just before
            // this, and the focus may not have reached the sequencer yet.
            InputEvent::MouseClickedTicks {
                pane,
                tick_x,
                event_id,
                track_idx,
                performance_lane_hit,
            } => match pane {
                Pane::Arranger => match track_idx {
                    Some(track_idx) if !*performance_lane_hit => {
                        self.send_sequencer(SequencerCommand::PlaceCursorOnTrack {
                            track_idx: *track_idx,
                            tick: *tick_x,
                        });
                    }
                    _ => {
                        self.select_arranger_row(*track_idx, *performance_lane_hit);
                        self.place_cursor(Pane::Arranger, *tick_x);
                    }
                },
                Pane::Clip => {
                    self.place_cursor(Pane::Clip, *tick_x);
                    self.send_sequencer(SequencerCommand::SelectClipEvent(*event_id));
                }
            },

            InputEvent::SelectTrack { track_idx } => {
                self.send_sequencer(SequencerCommand::SelectTrackAt(*track_idx));
            }

            InputEvent::TrackHeaderClicked {
                track_idx,
                performance_lane_hit,
            } => self.select_arranger_row(*track_idx, *performance_lane_hit),

            // Sole dispatch site for ⌘+L (the view binds the key so it can
            // resolve the time selection it owns). A time selection arrives
            // pre-resolved and goes straight to the transport, which moves the
            // region to it (re-enabling looping) or — if the region already sits
            // there — toggles looping. With no selection the press is a bare
            // loop toggle: the region band stays put so the next press re-arms
            // it in place. The selected clip is deliberately *not* an operand
            // here — the arranger nearly always has one selected, so a clip
            // fallback would swallow the toggle.
            InputEvent::SetRegionToTimeSelectionOrToggleLoop { time_bounds } => match time_bounds {
                Some((start, end)) => {
                    self.send_transport(TransportCommand::SetRegionOrToggleLoop {
                        start: *start,
                        end: *end,
                    });
                }
                None => self.send_transport(TransportCommand::ToggleLoop),
            },

            // Sole dispatch site for Delete/Backspace in the Arranger — same
            // reasoning as ⌘+L: the view resolves the time selection it owns
            // and passes it down. Marquee-only, like `MuteClipsInSelection`:
            // the view never sends this without a real time selection.
            InputEvent::RemoveClipsInSelection { rect } => {
                self.send_sequencer(SequencerCommand::RemoveClips { rect: *rect });
            }
            InputEvent::InsertEmptyClip { time_bounds } => {
                self.send_sequencer(SequencerCommand::InsertEmptyClip {
                    time_bounds: *time_bounds,
                });
            }
            InputEvent::SplitClipsInTimeSelectionOrClip { time_bounds } => {
                self.send_sequencer(SequencerCommand::SplitClips {
                    time_bounds: *time_bounds,
                });
            }
            InputEvent::MuteClipsInSelection { rect } => {
                self.send_sequencer(SequencerCommand::MuteClipsInRange { rect: *rect });
            }
            InputEvent::TransposeClipsInSelection { rect, semitones } => {
                self.send_sequencer(SequencerCommand::TransposeClips {
                    rect: *rect,
                    semitones: *semitones,
                });
            }
            InputEvent::QuantizeEvents { span } => {
                self.send_sequencer(SequencerCommand::QuantizeEvents { span: *span });
            }
            InputEvent::QuantizeRange { time_bounds } => {
                self.send_sequencer(SequencerCommand::QuantizeRange {
                    time_bounds: *time_bounds,
                });
            }
            InputEvent::InsertSilenceInSelection { start, end } => {
                self.send_sequencer(SequencerCommand::InsertSilenceInRange {
                    start: *start,
                    end: *end,
                });
            }
            InputEvent::DeleteTimeInSelection { start, end } => {
                self.send_sequencer(SequencerCommand::DeleteTimeInRange {
                    start: *start,
                    end: *end,
                });
            }
            InputEvent::DuplicateTimeInSelection { start, end } => {
                self.send_sequencer(SequencerCommand::DuplicateTimeInRange {
                    start: *start,
                    end: *end,
                });
            }
            InputEvent::DuplicateClipsInSelection { rect } => {
                self.send_sequencer(SequencerCommand::DuplicateClips { rect: *rect });
            }
            InputEvent::MergeClipsInSelectionOrCrop { time_bounds } => {
                self.send_sequencer(SequencerCommand::MergeClips {
                    time_bounds: *time_bounds,
                });
            }
            InputEvent::CopyClipsInSelection { start, end } => {
                self.send_sequencer(SequencerCommand::CopyClips {
                    start: *start,
                    end: *end,
                });
            }
            InputEvent::CutClipsInSelection { start, end } => {
                self.send_sequencer(SequencerCommand::CutClips {
                    start: *start,
                    end: *end,
                });
            }
            InputEvent::CopyClipsInSelectionScoped { rect } => {
                self.send_sequencer(SequencerCommand::CopyClipsScoped { rect: *rect });
            }
            InputEvent::CutClipsInSelectionScoped { rect } => {
                self.send_sequencer(SequencerCommand::CutClipsScoped { rect: *rect });
            }

            InputEvent::SelectEventsInRect {
                tick_min,
                tick_max,
                note_min,
                note_max,
            } => {
                self.send_sequencer(SequencerCommand::SelectEventsInRect {
                    tick_min: *tick_min,
                    tick_max: *tick_max,
                    note_min: *note_min,
                    note_max: *note_max,
                });
            }

            InputEvent::DragEventsVelocity {
                event_ids,
                nudge,
                drag_id,
            } => {
                self.send_sequencer(SequencerCommand::DragEventsVelocity {
                    event_ids: event_ids.clone(),
                    nudge: *nudge,
                    drag_id: *drag_id,
                });
            }

            InputEvent::ClearEventSelection => {
                self.send_sequencer(SequencerCommand::ClearEventSelection);
            }

            InputEvent::ClearAutomationSpan {
                track_idx,
                param,
                start,
                end,
            } => {
                self.send_sequencer(SequencerCommand::ClearAutomationSpan {
                    track_idx: *track_idx,
                    param: *param,
                    start: *start,
                    end: *end,
                });
            }

            InputEvent::ClearControllerSpan {
                controller,
                start,
                end,
            } => {
                self.send_sequencer(SequencerCommand::ClearControllerSpan {
                    controller: *controller,
                    start: *start,
                    end: *end,
                });
            }
            InputEvent::InsertNote {
                tick,
                length,
                pitch,
                velocity,
            } => {
                self.send_sequencer(SequencerCommand::InsertNote {
                    tick: *tick,
                    length: *length,
                    pitch: *pitch,
                    velocity: *velocity,
                });
            }

            InputEvent::DragNotes {
                event_ids,
                drag,
                copy,
                drag_id,
            } => {
                self.send_sequencer(SequencerCommand::DragNotes {
                    event_ids: event_ids.clone(),
                    drag: *drag,
                    copy: *copy,
                    drag_id: *drag_id,
                });
            }

            InputEvent::PreviewNote { note, velocity } => {
                self.send_sequencer(SequencerCommand::PreviewNote {
                    note: *note,
                    velocity: *velocity,
                });
            }

            InputEvent::ResizeSelectedClipRegionEnd {
                target_tick,
                drag_id,
                tied,
            } => {
                self.send_sequencer(SequencerCommand::ResizeSelectedClipRegionEnd {
                    target_tick: *target_tick,
                    drag_id: *drag_id,
                    tied: tied.clone(),
                });
            }

            InputEvent::ResizeSelectedClipRegionStart {
                target_tick,
                drag_id,
                tied,
            } => {
                self.send_sequencer(SequencerCommand::ResizeSelectedClipRegionStart {
                    target_tick: *target_tick,
                    drag_id: *drag_id,
                    tied: tied.clone(),
                });
            }

            InputEvent::SetClipWindowEdge { edge, tick } => {
                self.send_sequencer(SequencerCommand::SetClipWindowEdge {
                    edge: *edge,
                    tick: *tick,
                });
            }

            InputEvent::NudgeNotes {
                step_ticks,
                length,
                onto_grid,
            } => {
                self.send_sequencer(SequencerCommand::NudgeSelectedEvents {
                    step_ticks: *step_ticks,
                    length: *length,
                    onto_grid: *onto_grid,
                });
            }

            InputEvent::MoveCursorByGrid { step_ticks } => match self.view_state() {
                ViewState::Arranger => {
                    self.send_transport(TransportCommand::MoveCursor { ticks: *step_ticks });
                }
                // The view-resolved step goes straight to the grid nudge.
                ViewState::Clip => {
                    self.send_sequencer(SequencerCommand::NudgeClipCursorByGrid {
                        step_ticks: *step_ticks,
                    });
                }
            },

            // The arranger's pre-resolved gestures below are not re-gated on
            // `view_state()`: the view only produces them from the arranger
            // (a press in the arranger pane, or a key with the arranger
            // focused). A press in the arranger while the docked clip view has
            // the keyboard sends `FocusPane` first, and the focus may not have
            // reached the sequencer when these arrive — a focus check here
            // dropped the clip-header press (`SelectClipSpan`), so `⌘L` found
            // no marquee. See `archive/210-docked-clip-panel.md`.
            //
            // `⌥←`/`⌥→` clip-edge jump and timeline clicks — the same commands
            // a lane click sends, minus the track select (arranger) or the
            // note selection (clip view).
            InputEvent::SetCursorTick { pane, tick } => self.place_cursor(*pane, *tick),

            // An arranger ruler click: play from there, the cursor untouched.
            InputEvent::PlayFromTick { tick } => {
                self.send_transport(TransportCommand::PlayFromTick { tick: *tick });
            }

            // A loop band drag's step: both bounds in one command.
            InputEvent::SetLoopRegion { start, end } => {
                self.send_transport(TransportCommand::SetRegion {
                    start: Some(*start),
                    end: Some(*end),
                });
            }

            InputEvent::SelectClipSpan { track_idx, clip_id } => {
                self.send_sequencer(SequencerCommand::SelectClipSpan {
                    track_idx: *track_idx,
                    clip_id: *clip_id,
                });
            }

            InputEvent::MoveClip {
                track_idx,
                clip_id,
                to_track_idx,
                to_start_tick,
            } => {
                self.send_sequencer(SequencerCommand::MoveClip {
                    track_idx: *track_idx,
                    clip_id: *clip_id,
                    to_track_idx: *to_track_idx,
                    to_start_tick: *to_start_tick,
                });
            }

            InputEvent::MoveRange {
                rect,
                delta_ticks,
                delta_tracks,
            } => {
                self.send_sequencer(SequencerCommand::MoveRange {
                    rect: *rect,
                    delta_ticks: *delta_ticks,
                    delta_tracks: *delta_tracks,
                });
            }

            InputEvent::CopyRange {
                rect,
                delta_ticks,
                delta_tracks,
            } => {
                self.send_sequencer(SequencerCommand::CopyRange {
                    rect: *rect,
                    delta_ticks: *delta_ticks,
                    delta_tracks: *delta_tracks,
                });
            }

            InputEvent::SetTrackVolume {
                track_idx,
                volume_db,
            } => {
                self.send_sequencer(SequencerCommand::SetTrackVolume {
                    track_idx: *track_idx,
                    volume_db: *volume_db,
                });
            }

            InputEvent::SetTempo { tempo_us, drag_id } => {
                self.send_sequencer(SequencerCommand::SetTempo {
                    tempo_us: *tempo_us,
                    gesture: drag_id.map(TempoGesture::Drag),
                });
            }

            InputEvent::SetMeter { meter } => {
                self.send_sequencer(SequencerCommand::SetMeter { meter: *meter });
            }

            InputEvent::SetPerformanceLaneKeyLength(length) => {
                self.send_sequencer(SequencerCommand::SetPerformanceLaneKeyLength(*length));
            }

            InputEvent::TogglePerformanceLaneLaunchQuantize => {
                self.send_sequencer(SequencerCommand::TogglePerformanceLaneLaunchQuantize);
            }

            InputEvent::SetTrackPan { track_idx, pan } => {
                self.send_sequencer(SequencerCommand::SetTrackPan {
                    track_idx: *track_idx,
                    pan: *pan,
                });
            }

            InputEvent::ToggleTrackMute { track_idx } => {
                self.send_sequencer(SequencerCommand::ToggleTrackMute {
                    track_idx: *track_idx,
                });
            }

            InputEvent::ToggleTrackSolo { track_idx } => {
                self.send_sequencer(SequencerCommand::ToggleTrackSolo {
                    track_idx: *track_idx,
                });
            }
            _ => {}
        }
    }

    // --- Input routing ---
    /// Selects the arranger row a click landed on: the performance lane, or
    /// track `track_idx`. A header click, and the selection half of a click
    /// on the performance lane.
    fn select_arranger_row(&self, track_idx: Option<usize>, performance_lane_hit: bool) {
        if performance_lane_hit {
            self.send_sequencer(SequencerCommand::SelectPerformanceLane);
        } else if let Some(idx) = track_idx {
            self.send_sequencer(SequencerCommand::SelectTrackAt(idx));
        }
    }

    /// Places `pane`'s cursor at `tick` — the arranger's transport cursor
    /// (re-syncing the lead clip) or the lead clip's own cursor. All of a
    /// `SetCursorTick`, and the cursor half of a click on no track's lane.
    fn place_cursor(&self, pane: Pane, tick: i32) {
        match pane {
            Pane::Arranger => {
                self.send_transport(TransportCommand::SetCursorAndSelectClip { tick });
            }
            Pane::Clip => self.send_sequencer(SequencerCommand::CommitClipClickByTicks(tick)),
        }
    }

    /// `Left`/`Right` (+ Shift/Cmd): transport cursor, clip cursor, or event
    /// nudge, per view.
    fn handle_left_right_keys(&self, direction: i32, modifiers: &KeyModifiers) {
        match self.clip_context() {
            // No Arranger ←/→ ever arrives here: `Display::forward_input_event`
            // consumes every chord — plain steps the cursor by the zoom-adaptive
            // snap grid (`MoveCursorByGrid`, resolved view-side), ⇧ drags the
            // time selection, ⌥ jumps to clip edges, ⌘ nudges the marquee.
            ClipContext::Arranger => {}
            // ⌘ and ⌥ with nothing selected: unbound (⌥←/→ kept free for a
            // future jump between note edges, the arranger's ⌥ clip-edge
            // jump).
            ClipContext::Clip if modifiers.command || modifiers.alt => {}
            ClipContext::Clip => self.handle_clip_cursor_movement(direction, modifiers),
            // The note keys follow the clip view's grid and snap switch,
            // both view-local, so the view resolves every one of them
            // (`InputEvent::NudgeNotes`); ⌥ is unbound.
            ClipContext::ClipWithSelection => {}
        }
    }

    /// `Up`/`Down` (+ Shift): track cycle in the Arranger, cursor-to-start/end or transpose in a clip.
    fn handle_prev_next_keys(&self, direction: i32, modifiers: &KeyModifiers) {
        match self.clip_context() {
            // ⇧↑/↓ and ⌥↑/↓ never arrive here in the Arranger:
            // `Display::forward_input_event` consumes the first to drag the
            // view-local time selection's track span, the second to
            // transpose the marquee's clips. With ⌥ held the track step stays
            // off regardless (`archive/500-marquee-transpose.md` decision 1).
            ClipContext::Arranger if modifiers.alt => {}
            ClipContext::Arranger if direction < 0 => {
                self.send_sequencer(SequencerCommand::SelectPrevTrack);
            }
            ClipContext::Arranger => {
                self.send_sequencer(SequencerCommand::SelectNextTrack);
            }
            ClipContext::Clip if modifiers.shift && direction < 0 => {
                self.send_sequencer(SequencerCommand::MoveClipCursorToStart);
            }
            ClipContext::Clip if modifiers.shift && direction > 0 => {
                self.send_sequencer(SequencerCommand::MoveClipCursorToEnd);
            }
            // Pitch: Up increases, Down decreases (`direction` is -1 for Up,
            // +1 for Down, so it's negated here) — a semitone normally, an
            // octave with Shift.
            ClipContext::ClipWithSelection => {
                let semitones = if modifiers.shift { 12 } else { 1 };
                self.send_sequencer(SequencerCommand::TransposeSelectedEvents(
                    -direction * semitones,
                ));
            }
            _ => {}
        }
    }

    // --- Clip cursor ---
    /// Steps the clip cursor one grid line — the 16th here, since the view
    /// pre-resolves plain `←`/`→` to its zoom-adaptive snap
    /// (`MoveCursorByGrid`) — or a raw 16th with Shift.
    fn handle_clip_cursor_movement(&self, direction: i32, modifiers: &KeyModifiers) {
        let ticks = direction * sixteenth_straight_ticks();
        let cmd = if modifiers.shift {
            SequencerCommand::NudgeClipCursor(ticks)
        } else {
            SequencerCommand::NudgeClipCursorByGrid { step_ticks: ticks }
        };
        self.send_sequencer(cmd);
    }

    // --- Navigation ---
    /// `Shift+Tab` (and plain `Tab` with the clip panel hidden or
    /// maximized): toggles between the arranger and the clip view. Enters
    /// the selected clip from `Arranger` (`EnterClip`, moved off bare
    /// `Enter`); from `Clip` it exits to `Arranger` (`ExitClip`; edits there
    /// are already committed). Moved off
    /// `Shift+Enter`, which is now unbound everywhere — the Ableton-style
    /// chord is what a keyboard user reaches for.
    fn handle_shift_tab(&self) {
        match self.clip_context() {
            ClipContext::Arranger => self.send_sequencer(SequencerCommand::EnterClip),
            ClipContext::Clip | ClipContext::ClipWithSelection => {
                self.send_sequencer(SequencerCommand::ExitClip);
            }
        }
    }

    /// `DeleteNotes`: delete the selected notes (a no-op with none
    /// selected). The arranger's delete is view-resolved.
    fn handle_delete(&self) {
        if matches!(self.clip_context(), ClipContext::ClipWithSelection) {
            self.send_sequencer(SequencerCommand::DeleteSelectedEvents);
        }
    }

    /// `M`: toggles mute on the selected events in `Clip`
    /// (`MuteSelectedEventsEdit`) and nothing anywhere else. The Arranger
    /// never reaches here — its `M` is marquee-only and resolved upstream in
    /// `Display::forward_input_event` (`MuteClipsInSelection`), so a bare
    /// `M` with no marquee is consumed there. The old whole-clip toggle
    /// (`MuteSelectedClipsEdit`) is gone: a clip is only ever muted through a
    /// tick range.
    fn handle_mute(&self) {
        if matches!(self.clip_context(), ClipContext::ClipWithSelection) {
            self.send_sequencer(SequencerCommand::MuteSelectedEvents);
        }
    }

    /// ESC cancels a running audio export; otherwise it deselects every
    /// selected event in `Clip` (a no-op with nothing selected; `Shift+Tab`
    /// remains the way back to `Arranger`), and in `Arranger` drops the
    /// performance lane's run (`110` § Dropping the run).
    fn handle_escape(&self) {
        if self.is_exporting_audio() {
            self.send_sequencer(SequencerCommand::CancelAudioExport);
            return;
        }
        match self.clip_context() {
            ClipContext::Clip | ClipContext::ClipWithSelection => {
                self.send_sequencer(SequencerCommand::ClearEventSelection);
            }
            ClipContext::Arranger => {
                self.send_sequencer(SequencerCommand::DropPerformanceRun);
            }
        }
    }

    // --- Utility ---
    /// The [`ClipContext`] the current view's bindings run in: the view,
    /// with `Clip` split by the event-selection mirror.
    fn clip_context(&self) -> ClipContext {
        match self.view_state() {
            ViewState::Arranger => ClipContext::Arranger,
            ViewState::Clip if self.has_event_selection() => ClipContext::ClipWithSelection,
            ViewState::Clip => ClipContext::Clip,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::core::event_handlers::test_harness::harness;
    use crate::core::input_event::{CaptureFrame, InputEvent, TimeSelectionRect};
    use crate::core::sequencer::SequencerCommand;
    use crate::core::transport::TransportCommand;
    use crate::core::view_state::{Pane, ViewState};

    /// `⇧⌘V` is Paste Time in the arranger and `⌘V` the plain paste; the
    /// clip view ignores the ⇧ and pastes notes either way.
    #[test]
    fn the_shifted_paste_is_paste_time_in_the_arranger_only() {
        let h = harness();
        let paste = |shift| InputEvent::Paste { shift, alt: false };
        h.handlers.set_view_state(ViewState::Arranger);
        h.handlers.handle_input_event(&paste(false));
        h.handlers.handle_input_event(&paste(true));
        assert!(matches!(
            h.sequencer_commands.try_recv(),
            Ok(SequencerCommand::PasteClips)
        ));
        assert!(matches!(
            h.sequencer_commands.try_recv(),
            Ok(SequencerCommand::PasteTime)
        ));

        h.handlers.set_view_state(ViewState::Clip);
        h.handlers.handle_input_event(&paste(true));
        assert!(matches!(
            h.sequencer_commands.try_recv(),
            Ok(SequencerCommand::PasteNotes)
        ));
    }

    #[test]
    fn the_commit_carries_the_marquee() {
        let h = harness();
        let marquee = TimeSelectionRect {
            start: 0,
            end: 960,
            track_start: 0,
            track_end: 0,
        };
        let frame = Some(CaptureFrame::Marquee(marquee));
        h.handlers.handle_input_event(&InputEvent::Commit { frame });
        assert!(matches!(
            h.sequencer_commands.try_recv(),
            Ok(SequencerCommand::Commit { frame: f }) if f == frame
        ));
    }

    /// A lane click is one command, the cursor and the track together: as
    /// two, the clip view could open the clip around the old cursor.
    #[test]
    fn a_lane_click_places_the_cursor_and_the_track_together() {
        let h = harness();
        h.handlers
            .handle_input_event(&InputEvent::MouseClickedTicks {
                pane: Pane::Arranger,
                tick_x: 960,
                event_id: None,
                track_idx: Some(1),
                performance_lane_hit: false,
            });
        assert!(matches!(
            h.sequencer_commands.try_recv(),
            Ok(SequencerCommand::PlaceCursorOnTrack {
                track_idx: 1,
                tick: 960
            })
        ));
        assert!(h.sequencer_commands.is_empty());
        assert!(h.transport_commands.is_empty());
    }

    /// The note arrows' view-resolved press reaches the sequencer as it
    /// was sent: the step, position or length, onto the grid or not.
    #[test]
    fn the_note_arrows_nudge_as_the_view_resolved_them() {
        let h = harness();
        for (step_ticks, length, onto_grid) in [(-120, false, true), (10, true, false)] {
            h.handlers.handle_input_event(&InputEvent::NudgeNotes {
                step_ticks,
                length,
                onto_grid,
            });
            assert!(matches!(
                h.sequencer_commands.try_recv(),
                Ok(SequencerCommand::NudgeSelectedEvents {
                    step_ticks: s,
                    length: l,
                    onto_grid: g,
                }) if (s, l, g) == (step_ticks, length, onto_grid)
            ));
        }
    }

    /// A knob click's deselect reaches the sequencer as Esc's does.
    #[test]
    fn clearing_the_event_selection_clears_it() {
        let h = harness();
        h.handlers
            .handle_input_event(&InputEvent::ClearEventSelection);
        assert!(matches!(
            h.sequencer_commands.try_recv(),
            Ok(SequencerCommand::ClearEventSelection)
        ));
    }

    /// A ruler click plays from its tick and leaves the cursor alone: no
    /// `SetCursorAndSelectClip`, so the marquee survives the audition.
    #[test]
    fn a_ruler_click_plays_without_moving_the_cursor() {
        let h = harness();
        h.handlers
            .handle_input_event(&InputEvent::PlayFromTick { tick: 1920 });
        assert!(matches!(
            h.transport_commands.try_recv(),
            Ok(TransportCommand::PlayFromTick { tick: 1920 })
        ));
        assert!(h.transport_commands.try_recv().is_err());
    }

    /// A loop band drag's step sets both bounds in one `SetRegion`.
    #[test]
    fn a_loop_band_drag_step_sets_both_bounds() {
        let h = harness();
        h.handlers.handle_input_event(&InputEvent::SetLoopRegion {
            start: 1920,
            end: 5760,
        });
        assert!(matches!(
            h.transport_commands.try_recv(),
            Ok(TransportCommand::SetRegion {
                start: Some(1920),
                end: Some(5760)
            })
        ));
        assert!(h.transport_commands.try_recv().is_err());
    }
}
