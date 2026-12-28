//! `handle_ui_events` — drains `ui_event_rx` each frame and applies every
//! `UiEvent` to `Display`'s projection: the shape lists, the open clip view,
//! the modal contents, the selection. See `020-views-and-state.md`.

use std::collections::HashSet;

use crate::models::track::TrackShift;

use super::*;

impl Display {
    /// Applies every pending `UiEvent` from the sequencer, then shows the
    /// oldest waiting notice once nothing has the keyboard: no project
    /// dialog, no rename or chip being typed in, no overlay. A notice never
    /// cuts into what the user is doing.
    pub(in crate::view::display) fn handle_ui_events(&mut self) {
        self.drain_ui_events();
        if !self.keyboard_taken() {
            self.project_dialog = self.pending_notices.pop_front();
        }
    }

    /// Applies every pending `UiEvent` from the sequencer.
    fn drain_ui_events(&mut self) {
        while let Ok(event) = self.ui_event_rx.try_recv() {
            match event {
                UiEvent::TrackSelected { track_idx } => {
                    self.selected_track_idx = Some(track_idx);
                    self.in_pane(Pane::Arranger, Self::reveal_selected_track);
                    self.sync_live_instrument_target();
                }
                UiEvent::Status { message } => {
                    self.render.status = Some(StatusMessage::new(message));
                }
                UiEvent::Notice { title, message } => {
                    self.pending_notices
                        .push_back(ProjectDialog::Notice { title, message });
                }
                UiEvent::MarkersChanged { markers } => self.follow_markers(markers),
                UiEvent::TempoMapChanged { map } => self.follow_sections(map),
                // The lane is the selected row, so no track is: the change
                // collapses the marquee like any other track change
                // (`sync_time_selection_to_cursor`).
                UiEvent::PerformanceLaneSelected => {
                    self.selected_track_idx = None;
                }
                UiEvent::TimeSelectionSet { rect } => {
                    self.gesture.time_selection = Some(rect);
                    // Re-latch the collapse watchers: the workflow that sent
                    // this may also have moved the cursor / selected track
                    // (the band press does both), and those already hold
                    // their final values here — `TrackSelected` precedes this
                    // event on the same channel and the cursor atomic was
                    // stored before either was sent. Without this,
                    // `sync_time_selection_to_cursor` (which runs right after
                    // the UI events) would read that move as "cursor moved"
                    // and wipe the selection it was just handed.
                    self.gesture.last_cursor_tick = Some(self.cursor_tick.load(Ordering::Relaxed));
                    self.gesture.last_selected_track_idx = self.selected_track_idx;
                }
                UiEvent::DuplicateSpanSet { start, end } => {
                    self.gesture.duplicate_span = Some((start, end));
                }
                UiEvent::TimeSelectionCleared => {
                    self.clear_time_selection();
                }
                UiEvent::ClipAdded { clip } => {
                    self.add_clip_shape(clip);
                }
                UiEvent::ClipUpdated { clip } => {
                    self.update_clip_shape(clip);
                }
                UiEvent::CaptureInserted { clip_id, pitches } => {
                    self.scroll_to_take(clip_id, pitches);
                }
                UiEvent::ClipCropped { clip_id } => {
                    self.render.kept_clip_views.crop(clip_id);
                    let is_lead = self
                        .lead_clip_time
                        .as_ref()
                        .is_some_and(|lead| lead.clip_id == clip_id);
                    if is_lead {
                        // The crop may have moved the clip's ticks under them.
                        self.clear_clip_time_spans();
                    }
                    if self.is_open_clip(clip_id) {
                        // The row height is the user's: only they change it.
                        let row_h = self.render.clip_row_h;
                        self.frame_clip_afresh();
                        self.render.clip_row_h = row_h;
                    }
                }
                UiEvent::ClipRetimed { clip_id, retime } => {
                    self.follow_clip_retime(clip_id, retime);
                }
                UiEvent::ClipEntered { clip_view } => {
                    // Shown first: the home framing measures the pane.
                    self.render.clip_panel.visible = true;
                    self.show_lead_clip(clip_view);
                    self.clear_gestures();
                }
                UiEvent::TakeFramingStarted {
                    clip_view,
                    start_tick,
                    room,
                } => {
                    let framing_before = self
                        .render
                        .kept_clip_views
                        .open_clip()
                        .map(|clip_id| (clip_id, self.render.take_clip_framing()));
                    self.take_session = Some(TakeSessionView {
                        start_tick,
                        room,
                        panel_was_visible: self.render.clip_panel.visible,
                        framing_before,
                    });
                    self.render.clip_panel.visible = true;
                    // The take goes into the clip on screen, so it is shown
                    // at that clip's row height.
                    let row_h = self
                        .render
                        .clip_row_h
                        .filter(|_| self.render.kept_clip_views.open_clip().is_some());
                    self.show_lead_clip(clip_view);
                    self.render.clip_row_h = row_h;
                    self.clear_gestures();
                }
                UiEvent::TakeFramingEnded { clip_view } => {
                    let (panel_was_visible, framing_before) =
                        self.take_session.take().map_or((true, None), |session| {
                            (session.panel_was_visible, session.framing_before)
                        });
                    // Shown while the lead clip is framed, which measures
                    // the pane, then as it was before the session.
                    self.render.clip_panel.visible = true;
                    self.show_lead_clip(clip_view);
                    // The take was a detour from this clip: its view comes
                    // back as it was, the horizontal scroll included.
                    if let Some((clip_id, framing)) = framing_before
                        && self.is_open_clip(clip_id)
                    {
                        self.render.restore_clip_framing(framing);
                    }
                    if !panel_was_visible {
                        self.hide_clip_panel();
                    }
                    self.clear_gestures();
                }
                UiEvent::ClipExited => {
                    self.hide_clip_panel();
                    self.clear_lead_clip_shapes();
                    // The arranger keeps its own scroll; follow re-arms, so
                    // it pages to the cursor if the clip view moved it off
                    // screen.
                    self.render.clip_scroll_x = 0.;
                    self.rearm_arranger_follow();
                    self.reset_clip_zoom();
                    self.clear_gestures();
                }
                UiEvent::ClipRemoved { clip } => {
                    self.remove_clip_shape(clip.track_idx, clip.clip_id);
                }
                UiEvent::KnobMappingRemoved {
                    track_idx,
                    knob,
                    param,
                    with_moves,
                } => {
                    self.show_knob_mapping_removed(track_idx, knob, param, with_moves);
                }
                UiEvent::EventSelected { event_id } => {
                    self.set_event_shape_selected(event_id, true);
                }
                UiEvent::EventDeselected { event_id } => {
                    self.set_event_shape_selected(event_id, false);
                }
                UiEvent::LeadClipChanged { clip_view } => {
                    self.show_lead_clip(clip_view);
                    self.clear_event_marquee();
                    self.clear_clip_time_spans();
                }
                UiEvent::ArrangerCursorMoved => self.follow_arranger_cursor(),
                UiEvent::EventsUpdated { clip_view } => {
                    self.lead_clip_time = Some(ClipTimeAtomics::of(&clip_view));
                    // Refresh arranger thumbnail before events are consumed.
                    let region_start = clip_view.region_start.load(Ordering::Relaxed);
                    let region_end = clip_view.region_end.load(Ordering::Relaxed);
                    let thumbnails =
                        thumbnails_from_event_metadata(&clip_view.events, region_start, region_end);
                    if let Some(shape) = self
                        .render
                        .clip_shapes
                        .iter_mut()
                        .find(|s| s.clip_id() == clip_view.clip_id)
                    {
                        shape.update_note_thumbnails(thumbnails);
                    }
                    self.set_lead_clip_shapes(
                        clip_view.events,
                        clip_view.controller_moves,
                        clip_view.extent,
                    );
                    // No re-fit or scroll here: every note edit and every
                    // `[`/`]` lands here, and the view stays exactly where it
                    // is — only the shading changes.
                    // Gated on the selection mirror, as the old `ClipEdit`
                    // view gated it, so a highlight is never shown that the
                    // keys wouldn't act on. (A capture commit used to select
                    // a note without publishing it; commits no longer touch
                    // the selection at all.)
                    if self.view_state().is_clip_view() && self.has_event_selection() {
                        let selected: HashSet<Uuid> =
                            clip_view.selected_event_ids.into_iter().collect();
                        for shape in &mut self.render.event_shapes {
                            if selected.contains(&shape.event_id()) {
                                shape.set_selected(true);
                            }
                        }
                    }
                }
                UiEvent::ProjectLoaded {
                    clips,
                    instruments,
                    origin,
                } => {
                    self.sync_instruments_to_tracks(&instruments);
                    // A new or loaded project is a fresh start: it lands in
                    // the arranger with no modal overlay up, and with the
                    // keyboard — opened from the browser, the next key is
                    // meant for the project (⌘O goes back for the next).
                    self.close_overlay();
                    self.leave_browser();
                    // A loaded project is adopted (its folder the default,
                    // first in Recent); a new one is untitled, and Save As
                    // starts it in the default folder.
                    let origin_known = origin.is_some();
                    match origin {
                        Some(origin) => {
                            self.adopt_project(origin);
                            if self.browser.visible {
                                self.reload_browser();
                            }
                        }
                        None => {
                            self.project.follow_file(None);
                        }
                    }
                    self.render.clip_shapes.clear();
                    self.clear_lead_clip_shapes();
                    self.reset_arranger_view(origin_known);
                    self.render.clip_scroll_x = 0.;
                    self.rearm_arranger_follow();
                    self.reset_clip_zoom();
                    self.render.kept_clip_views.clear();
                    self.lead_clip_time = None;
                    self.clear_gestures();
                    for clip in clips {
                        self.add_clip_shape(clip);
                    }
                }
                UiEvent::UnsavedChanges { action } => self.open_unsaved_prompt(action),
                UiEvent::QuitApproved => self.quit_approved = true,
                UiEvent::ProjectSaved { origin } => self.adopt_project(origin),
                UiEvent::OpenProjectFile { origin } => self.follow_open_file(origin),
                UiEvent::ProjectFilesChanged => {
                    if self.browser.visible {
                        self.reload_browser();
                    }
                }
                UiEvent::AudioRunning { running } => self.settings.audio.set_running(running),
                UiEvent::AudioDevicesRefreshed {
                    devices,
                    default_name,
                } => self.settings.audio.set_devices(devices, default_name),
                UiEvent::MidiPortsRefreshed {
                    in_ports,
                    out_ports,
                } => {
                    self.settings.midi.input.set_ports(in_ports);
                    self.settings.midi.output.set_ports(out_ports);
                }
                UiEvent::TracksChanged { tracks, shift } => {
                    self.tracks = tracks;
                    if let Some(shift) = shift {
                        self.follow_track_shift(shift);
                    }
                    // The selected track's slot may be new (a load).
                    self.sync_live_instrument_target();
                }
                UiEvent::SlotInstrument {
                    slot,
                    track_id,
                    instrument,
                } => {
                    self.sync_slot_instrument(slot, track_id, instrument.as_ref());
                }
                UiEvent::StageProject { name, specs } => {
                    self.stage_project(name, specs);
                }
            }
        }
    }
}

impl Display {
    /// A track was added or removed (`UiEvent::TracksChanged`'s `shift`):
    /// moves every positional track index the view holds with it — the clip
    /// shapes (a removed track's go), the selected track and the marquee's
    /// track span on an add (a remove clears the marquee, with every other
    /// gesture). The selection lands where the sequencer puts it — the added
    /// track; after a remove the same track, or the one that took the removed
    /// selected track's place, or still none with the performance lane
    /// selected — and the collapse watcher is re-latched to it,
    /// so the edit's own selection move never reads as the user's (an add
    /// keeps the marquee). Any drag in flight, the output menu and an open
    /// rename field are dropped either way: they name a track by position. Engine-side state
    /// (faders, plugins) is keyed by slot and needs nothing.
    fn follow_track_shift(&mut self, shift: TrackShift) {
        self.render.clip_shapes.retain_mut(|shape| {
            let moved = shift.apply(shape.track_idx());
            if let Some(track_idx) = moved {
                shape.set_track_idx(track_idx);
            }
            moved.is_some()
        });
        self.gesture.output_menu = None;
        self.close_track_rename();
        let time_selection = self.gesture.time_selection;
        self.clear_gestures();
        self.selected_track_idx = match shift {
            TrackShift::Inserted(at) => {
                self.gesture.time_selection = time_selection.and_then(|mut rect| {
                    (rect.track_start, rect.track_end) =
                        shift.apply_span((rect.track_start, rect.track_end))?;
                    Some(rect)
                });
                Some(at)
            }
            TrackShift::Removed(at) => self.selected_track_idx.map(|track_idx| {
                shift
                    .apply(track_idx)
                    .unwrap_or_else(|| at.min(self.track_count() - 1))
            }),
        };
        self.gesture.last_selected_track_idx = self.selected_track_idx;
    }
}

/// Compute note thumbnail (x_start_frac, x_end_frac, pitch_frac) triples from
/// arranger-side event metadata. Used to refresh arranger clip shapes when
/// events change without a full clip rebuild. Delegates the actual overlap
/// filter/clamp math to `note_thumbnails_from_spans` (`clip_metadata.rs`) —
/// `events` is the piano roll's own unfiltered snapshot (every `NoteOn` on the
/// clip, including a sibling split half's, by design — see `ClipView::from_clip`),
/// so drawing it straight through without that filter is exactly the stale
/// bug that function's doc warns about.
fn thumbnails_from_event_metadata(
    events: &[EventMetadata],
    region_start: i32,
    region_end: i32,
) -> Vec<(f32, f32, f32)> {
    note_thumbnails_from_spans(
        events
            .iter()
            .filter(|e| !e.muted)
            .map(|e| (e.start_tick, e.end_tick, e.note_number)),
        region_start,
        region_end,
    )
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{EventMetadata, thumbnails_from_event_metadata};

    fn note(start_tick: i32, end_tick: i32, note_number: u8) -> EventMetadata {
        EventMetadata {
            id: Uuid::new_v4(),
            start_tick,
            end_tick,
            note_number,
            velocity: 100,
            muted: false,
        }
    }

    /// Regression: the piano-roll snapshot handed to `EventsUpdated`
    /// (`ClipView::from_clip`) includes every `NoteOn` on the clip
    /// unfiltered — including a chord that belongs entirely to the other
    /// half of a split, sitting before this clip's own region start. It must
    /// not draw as a cluster of near-zero-width notes clamped to the left
    /// edge (the bug `note_thumbnails_from_spans` exists to prevent).
    #[test]
    fn thumbnails_from_event_metadata_excludes_a_sibling_splits_chord_before_region_start() {
        let events = vec![
            note(0, 100, 60),   // sibling half, no overlap into [500, 1000)
            note(10, 110, 64),  // sibling half, no overlap
            note(600, 700, 67), // belongs to this region
        ];

        let thumbnails = thumbnails_from_event_metadata(&events, 500, 1000);

        assert_eq!(thumbnails.len(), 1);
        assert_eq!(thumbnails[0].0, (600 - 500) as f32 / 500.0);
    }

    #[test]
    fn thumbnails_from_event_metadata_excludes_muted_notes() {
        let mut muted = note(600, 700, 67);
        muted.muted = true;
        let events = vec![note(500, 600, 60), muted];

        let thumbnails = thumbnails_from_event_metadata(&events, 500, 1000);

        assert_eq!(thumbnails.len(), 1);
    }
}
