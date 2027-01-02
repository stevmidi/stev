//! `EventHandlers` workflows for the track list itself: the view's mirror of
//! it (`UiEvent::TracksChanged`), and adding / removing a track — the
//! refusals, and the fan-out after `AddTrackEdit` / `RemoveTrackEdit` (or
//! the undo of either). A move (`MoveTrackEdit`) only re-sends the mirror
//! with its shift, a rename (`RenameTrackEdit`) and a knob's assignment
//! (`SetKnobParamEdit`) without one. See `050-undo-redo.md` § Track add /
//! remove and § Track move, and `020-views-and-state.md`.

use undo::Record;

use crate::{
    core::{
        config::MAX_TRACKS,
        sequencer::{AddTrackEdit, RemoveTrackEdit, SetKnobParamEdit, UndoStep},
    },
    models::automation::Automation,
    models::knobs::{ParamId, param_taken_message},
    models::track::{InstrumentRef, TrackOutput, TrackShift},
    view::display::{TrackLane, TrackRoute},
};

use super::*;

/// Every track's automation, in order (shared, so cheap).
fn automation_of(sequencer: &Sequencer) -> Vec<Automation> {
    let tracks = sequencer.tracks().iter();
    tracks.map(|track| track.automation().clone()).collect()
}

impl EventHandlers {
    /// Sends `Display` the whole track list — each track's slot, output,
    /// colour, name and knobs' parameters — with the add / remove / move that
    /// just happened, if any (`shift`). When the thread starts, after a
    /// project load / new-project, every output change, every track add /
    /// remove / move, every rename and every knob assignment, and every edit
    /// that left a track's automation other than the view has it
    /// ([`sync_automation`](Self::sync_automation)) — and wakes the view to
    /// show it.
    pub(crate) fn emit_tracks(&self, sequencer: &Sequencer, shift: Option<TrackShift>) {
        let tracks = sequencer
            .tracks()
            .iter()
            .map(|track| TrackLane {
                id: track.id(),
                slot: track.slot(),
                route: match track.output() {
                    TrackOutput::MidiOut { channel } => TrackRoute::MidiOut { channel: *channel },
                    TrackOutput::Instrument(r) => TrackRoute::Instrument {
                        name: r.display_name.clone(),
                    },
                },
                color: track.color_slot(),
                name: track.name().map(str::to_owned),
                knob_params: *track.knobs(),
                automation: track.automation().clone(),
            })
            .collect();
        sequencer
            .shown_automation()
            .replace(automation_of(sequencer));
        self.ui_event_tx
            .send(UiEvent::TracksChanged { tracks, shift })
            .ok();
        // The view may have no input of its own to wake it: a knob is
        // assigned by a turn in the plugin's window, and the frame that sent
        // it is done before this arrives, so its label would stay stale
        // until the pointer next moved over Stev.
        self.request_repaint();
    }

    /// After any edit, undo or redo: sends the track list again when a
    /// track's automation isn't the one `Display` has. Compared rather than
    /// flagged by the edits, since a take, a time edit, a knob edit and an
    /// undo of each all change it.
    pub(super) fn sync_automation(&self, sequencer: &Sequencer) {
        let now = automation_of(sequencer);
        let shown = {
            let shown = sequencer.shown_automation().borrow();
            shown.len() == now.len() && shown.iter().zip(&now).all(|(a, b)| a.is_same(b))
        };
        if !shown {
            self.emit_tracks(sequencer, None);
        }
    }

    /// Tells `Display` which plugin engine slot `slot` (track `track_id`'s)
    /// should hold now — `None` for none (`UiEvent::SlotInstrument`).
    pub(super) fn send_slot_instrument(
        &self,
        slot: usize,
        track_id: Uuid,
        instrument: Option<InstrumentRef>,
    ) {
        self.ui_event_tx
            .send(UiEvent::SlotInstrument {
                slot,
                track_id,
                instrument,
            })
            .ok();
    }

    /// An armed knob's assignment: records a `SetKnobParamEdit` putting knob
    /// `knob` of `track_idx` on `param`. Refused, with a footer message, on a
    /// parameter another knob of the track holds (`archive/400-parameter-knobs.md`
    /// decision 4) — the view checks first and names it, so this is the
    /// guard for a mirror that lagged. Removing a mapping tells the view,
    /// which says in the footer what went (decision 14).
    pub(super) fn set_knob_param_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        track_idx: usize,
        knob: usize,
        param: Option<ParamId>,
    ) {
        let removed = sequencer
            .tracks()
            .get(track_idx)
            .filter(|_| param.is_none())
            .and_then(|track| {
                let from = (*track.knobs().get(knob)?)?;
                Some(UiEvent::KnobMappingRemoved {
                    track_idx,
                    knob,
                    param: from.id,
                    with_moves: track.automation().has_moves(from),
                })
            });
        match SetKnobParamEdit::new(sequencer, track_idx, knob, param) {
            Ok(edit) => {
                self.record_edit(sequencer, undo_record, edit);
                if let Some(removed) = removed {
                    self.ui_event_tx.send(removed).ok();
                }
            }
            Err(other) => self.send_status_ui_event(param_taken_message(None, other)),
        }
    }

    /// ⌘T / the `+` row: records an `AddTrackEdit` at `track_idx` (after the
    /// selected track when `None`). Refused, with a footer message, at
    /// `MAX_TRACKS`.
    pub(super) fn add_track_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        track_idx: Option<usize>,
    ) {
        let edit = AddTrackEdit::new(sequencer, track_idx);
        if edit.is_none() {
            self.send_status_ui_event(format!("{MAX_TRACKS} tracks is the most a project holds"));
            return;
        }
        self.record_edit(sequencer, undo_record, edit);
    }

    /// Delete in track header focus / the output menu's `Delete track`: records a `RemoveTrackEdit` for
    /// `track_idx` (the selected track when `None`). Refused, with a footer
    /// message, on the last remaining track.
    pub(super) fn remove_track_workflow(
        &self,
        sequencer: &mut Sequencer,
        undo_record: &mut Record<UndoStep>,
        track_idx: Option<usize>,
    ) {
        let edit = RemoveTrackEdit::new(sequencer, track_idx);
        if edit.is_none() {
            if sequencer.tracks().len() <= 1 {
                self.send_status_ui_event("A project keeps at least one track".to_owned());
            }
            return;
        }
        self.record_edit(sequencer, undo_record, edit);
    }

    /// A track is in the arrangement at `track_idx` (`EditResult::TrackAdded`):
    /// the view's mirror first (with the shift, so its positional state —
    /// the selection included — follows), then the track's clip shapes (a
    /// restored track has some), its plugin reload into `slot`, and last its
    /// selection.
    pub(super) fn track_added_workflow(
        &self,
        sequencer: &mut Sequencer,
        track_idx: usize,
        track_id: Uuid,
        slot: usize,
        instrument: Option<InstrumentRef>,
    ) {
        self.emit_tracks(sequencer, Some(TrackShift::Inserted(track_idx)));
        let clips: Vec<_> = sequencer.tracks()[track_idx]
            .clips()
            .iter()
            .map(|clip| ClipMetadata::from_clip(track_idx, clip))
            .collect();
        self.send_clips_added_ui_event(&clips);
        self.send_slot_instrument(slot, track_id, instrument);
        self.select_track_workflow(sequencer, track_idx);
    }

    /// The track at `track_idx` left the arrangement
    /// (`EditResult::TrackRemoved`): the view's mirror (with the shift — the
    /// view drops the track's clip shapes and the marquee, and moves its
    /// selection), its plugin in `slot` torn down. If it was the selected
    /// track, the one that took its place is selected (the one above when it
    /// was the last); otherwise the selection stays on its track. The clip
    /// view keeps the keyboard if it had it (an undone add or a redone
    /// remove), on the track taking its place: only the user moves the focus
    /// (`archive/440-undo-view-state.md` decision 6).
    pub(super) fn track_removed_workflow(
        &self,
        sequencer: &mut Sequencer,
        track_idx: usize,
        track_id: Uuid,
        slot: usize,
    ) {
        let was_selected = sequencer.selected_track_id() == Some(track_id);
        self.emit_tracks(sequencer, Some(TrackShift::Removed(track_idx)));
        self.send_slot_instrument(slot, track_id, None);
        if was_selected {
            let select_idx = track_idx.min(sequencer.tracks().len() - 1);
            self.select_track_workflow(sequencer, select_idx);
        }
    }
}

#[cfg(test)]
mod tests {
    use undo::Record;

    use crate::core::config::MAX_TRACKS;
    use crate::core::event_handlers::test_harness::{Harness, harness, run_command};
    use crate::core::sequencer::SequencerCommand;
    use crate::core::sequencer::test_support::stub_instrument;
    use crate::core::view_state::ViewState;
    use crate::models::track::TrackShift;
    use crate::view::display::UiEvent;

    /// Everything the handlers have sent the view so far.
    fn ui_events(h: &Harness) -> Vec<UiEvent> {
        h.ui_events.try_iter().collect()
    }

    /// The footer message among `events`, if any.
    fn status(events: &[UiEvent]) -> Option<&str> {
        events.iter().find_map(|event| match event {
            UiEvent::Status { message } => Some(message.as_str()),
            _ => None,
        })
    }

    /// Where in `events` the first one `pick` matches sits.
    fn position(events: &[UiEvent], pick: impl Fn(&UiEvent) -> bool) -> usize {
        events.iter().position(pick).expect("event sent")
    }

    /// Undoing the add of the selected track from the clip view keeps the
    /// clip view, on the track taking its place: only the user moves the
    /// keyboard (`archive/440-undo-view-state.md` decision 6). It used to leave to
    /// the arranger.
    #[test]
    fn undoing_an_add_from_the_clip_view_keeps_the_clip_view() {
        let mut h = harness();
        let mut record = Record::new();
        run_command(
            &mut h,
            &mut record,
            SequencerCommand::AddTrack { track_idx: None },
        );
        assert_eq!(h.sequencer.selected_track_index(), Some(1));
        run_command(&mut h, &mut record, SequencerCommand::EnterClip);
        ui_events(&h);

        run_command(&mut h, &mut record, SequencerCommand::Undo);

        assert_eq!(h.handlers.view_state(), ViewState::Clip);
        assert_eq!(h.sequencer.selected_track_index(), Some(1));
        let events = ui_events(&h);
        assert!(!events.iter().any(|e| matches!(e, UiEvent::ClipExited)));
    }

    #[test]
    fn add_mirrors_the_tracks_with_the_shift_before_selecting_the_new_track() {
        let mut h = harness();
        let mut record = Record::new();
        run_command(
            &mut h,
            &mut record,
            SequencerCommand::AddTrack { track_idx: None },
        );

        let events = ui_events(&h);
        let mirror = position(
            &events,
            |e| matches!(e, UiEvent::TracksChanged { tracks, shift: Some(TrackShift::Inserted(1)) } if tracks.len() == 5),
        );
        let selected = position(&events, |e| {
            matches!(e, UiEvent::TrackSelected { track_idx: 1 })
        });
        assert!(mirror < selected, "the view's mirror must grow first");
        assert_eq!(h.sequencer.selected_track_index(), Some(1));
        assert_eq!(record.len(), 1);
    }

    #[test]
    fn a_rename_mirrors_the_new_name_without_a_shift_and_undo_takes_it_back() {
        let mut h = harness();
        let mut record = Record::new();
        let rename = || SequencerCommand::RenameTrack {
            track_idx: 2,
            name: Some("Pads".to_owned()),
        };
        run_command(&mut h, &mut record, rename());

        let named = |events: &[UiEvent], name: Option<&str>| {
            events.iter().any(|e| {
                matches!(e, UiEvent::TracksChanged { tracks, shift: None } if tracks[2].name.as_deref() == name)
            })
        };
        assert!(named(&ui_events(&h), Some("Pads")));

        // The same name again (the field doesn't check): nothing sent.
        run_command(&mut h, &mut record, rename());
        assert!(ui_events(&h).is_empty());

        run_command(&mut h, &mut record, SequencerCommand::Undo);
        assert!(named(&ui_events(&h), None));
    }

    #[test]
    fn add_at_the_cap_and_remove_of_the_last_track_are_refused_with_a_message() {
        let mut h = harness();
        let mut record = Record::new();
        h.sequencer.set_track_count(MAX_TRACKS);
        run_command(
            &mut h,
            &mut record,
            SequencerCommand::AddTrack { track_idx: None },
        );
        let events = ui_events(&h);
        assert!(status(&events).is_some());
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, UiEvent::TracksChanged { .. }))
        );

        h.sequencer.set_track_count(1);
        run_command(
            &mut h,
            &mut record,
            SequencerCommand::RemoveTrack { track_idx: None },
        );
        assert!(status(&ui_events(&h)).is_some());
        assert_eq!(h.sequencer.tracks().len(), 1);
        assert!(record.is_empty());
    }

    #[test]
    fn deleting_the_selected_last_track_selects_the_one_above() {
        let mut h = harness();
        let mut record = Record::new();
        let last = h.sequencer.track_id_by_index(3);
        h.sequencer.select_track(last);

        run_command(
            &mut h,
            &mut record,
            SequencerCommand::RemoveTrack { track_idx: None },
        );

        assert_eq!(h.sequencer.selected_track_index(), Some(2));
        assert!(
            ui_events(&h)
                .iter()
                .any(|e| matches!(e, UiEvent::TrackSelected { track_idx: 2 }))
        );
    }

    #[test]
    fn deleting_another_track_keeps_the_selection_on_its_track() {
        let mut h = harness();
        let mut record = Record::new();
        let selected = h.sequencer.track_id_by_index(3);
        h.sequencer.select_track(selected);

        run_command(
            &mut h,
            &mut record,
            SequencerCommand::RemoveTrack { track_idx: Some(1) },
        );

        assert_eq!(h.sequencer.selected_track_id(), selected);
        // It moved up one, which the view follows from the shift alone.
        let events = ui_events(&h);
        assert!(events.iter().any(|e| matches!(
            e,
            UiEvent::TracksChanged {
                shift: Some(TrackShift::Removed(1)),
                ..
            }
        )));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, UiEvent::TrackSelected { .. }))
        );
    }

    /// A move is one undo step that reaches the view as the mirror with its
    /// shift, and nothing more: the selection stays on its track, and no
    /// plugin is touched.
    #[test]
    fn a_move_mirrors_the_tracks_with_the_shift_alone_both_ways() {
        let mut h = harness();
        let mut record = Record::new();
        h.sequencer.set_track_output(0, stub_instrument(vec![7]));
        let moved_id = h.sequencer.track_id_by_index(0);
        h.sequencer.select_track(moved_id);

        let only_shift = |events: &[UiEvent], expected: TrackShift| {
            let mirrored = events.iter().any(
                |e| matches!(e, UiEvent::TracksChanged { shift: Some(shift), .. } if *shift == expected),
            );
            let others = events.iter().any(|e| {
                matches!(
                    e,
                    UiEvent::TrackSelected { .. } | UiEvent::SlotInstrument { .. }
                )
            });
            mirrored && !others
        };

        run_command(
            &mut h,
            &mut record,
            SequencerCommand::MoveTrack { from: 0, to: 2 },
        );
        assert_eq!(h.sequencer.track_id_by_index(2), moved_id);
        assert_eq!(h.sequencer.selected_track_id(), moved_id);
        assert!(only_shift(
            &ui_events(&h),
            TrackShift::Moved { from: 0, to: 2 }
        ));
        assert_eq!(record.len(), 1);

        run_command(&mut h, &mut record, SequencerCommand::Undo);
        assert_eq!(h.sequencer.track_id_by_index(0), moved_id);
        assert!(only_shift(
            &ui_events(&h),
            TrackShift::Moved { from: 2, to: 0 }
        ));
    }

    #[test]
    fn removing_a_plugin_track_tears_its_plugin_down_and_undo_reloads_it() {
        let mut h = harness();
        let mut record = Record::new();
        h.sequencer.set_track_output(2, stub_instrument(vec![7]));
        let removed_id = h.sequencer.track_id_by_index(2).unwrap();
        h.sequencer.select_track(Some(removed_id));

        // Delete in header focus: the selected track.
        run_command(
            &mut h,
            &mut record,
            SequencerCommand::RemoveTrack { track_idx: None },
        );
        let events = ui_events(&h);
        assert!(events.iter().any(|e| matches!(
            e,
            UiEvent::TracksChanged { tracks, shift: Some(TrackShift::Removed(2)) } if tracks.len() == 3
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            UiEvent::SlotInstrument { slot: 2, track_id, instrument: None } if *track_id == removed_id
        )));
        // The track that took its place is selected.
        assert!(
            events
                .iter()
                .any(|e| matches!(e, UiEvent::TrackSelected { track_idx: 2 }))
        );

        run_command(&mut h, &mut record, SequencerCommand::Undo);
        let events = ui_events(&h);
        let mirror = position(&events, |e| {
            matches!(
                e,
                UiEvent::TracksChanged {
                    shift: Some(TrackShift::Inserted(2)),
                    ..
                }
            )
        });
        let reload = position(
            &events,
            |e| matches!(e, UiEvent::SlotInstrument { slot: 2, track_id, instrument: Some(instrument) } if *track_id == removed_id && *instrument.state == [7]),
        );
        assert!(mirror < reload, "the plugin reloads into a mirrored track");
        assert_eq!(h.sequencer.track_id_by_index(2), Some(removed_id));
    }
}
