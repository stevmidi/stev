//! `EventHandlers` workflows for the arrangement's markers
//! (`archive/600-markers.md`): the view's mirror of them (`UiEvent::MarkersChanged`)
//! and a marker's recall. Setting one is an edit (`SetMarkerEdit`, recorded
//! in `handle_sequencer_command`); the time edits that carry them re-send
//! the mirror from their `handle_edit_result` arms.

use crate::models::tempo_map::TempoMap;

use super::*;

impl EventHandlers {
    /// Sends `Display` the markers as they now are: after every edit that
    /// can change them and a project load. Nine entries at most.
    pub(crate) fn emit_markers(&self, sequencer: &Sequencer) {
        self.ui_event_tx
            .send(UiEvent::MarkersChanged {
                markers: sequencer.markers().clone(),
            })
            .ok();
        self.request_repaint();
    }

    /// Sends `Display` the tempo map when it differs from `shown`, the one
    /// last sent, and keeps it there: from the `"sequencer"` thread's loop,
    /// so whatever changed the map (`S`, a fit, a time edit, an undo, a
    /// load), the section flags follow (`archive/740-tempo-sections.md`).
    pub(crate) fn sync_tempo_map(&self, sequencer: &Sequencer, shown: &mut TempoMap) {
        if sequencer.tempo_map() == shown {
            return;
        }
        *shown = sequencer.tempo_map().clone();
        self.emit_tempo_map(sequencer);
    }

    /// Sends `Display` the tempo map as it now is.
    fn emit_tempo_map(&self, sequencer: &Sequencer) {
        self.ui_event_tx
            .send(UiEvent::TempoMapChanged {
                map: sequencer.tempo_map().clone(),
            })
            .ok();
        self.request_repaint();
    }

    /// Answers a marker strip change (`cmd`) that made no edit: the mirror
    /// was behind, or a take session or an audio export holds the edits. The
    /// view made the change in its mirror already (`Display::change_marker`,
    /// `Display::change_section`) and counts on one answer to each, so it
    /// gets the markers or the tempo map as they are and the two agree.
    /// Nothing for any other command.
    pub(super) fn answer_unmade_strip_change(&self, cmd: &SequencerCommand, sequencer: &Sequencer) {
        match cmd {
            SequencerCommand::ChangeMarker { .. } => self.emit_markers(sequencer),
            SequencerCommand::ChangeTempoSection { .. } => self.emit_tempo_map(sequencer),
            _ => {}
        }
    }

    /// `1`–`9`, or a click on a flag: recalls marker `number`
    /// (`archive/600-markers.md` decision 4). Stopped, the arranger cursor moves to
    /// it, as any cursor move: the lane's hand and the lead clip follow, and
    /// the view follows the cursor. Running, playback jumps to it as a lane
    /// press does (`archive/610-launch-quantize.md` decision 8): at once on a beat,
    /// else on the next one (`land_due_jump`), so the marker sounds from its
    /// start and the beat never breaks; the cursor stays. The loop is
    /// not consulted: a jump past its end plays on (`Transport::tick` wraps
    /// only from inside the region, decision 5). An unset marker moves
    /// nothing and says so.
    pub(super) fn recall_marker_workflow(
        &self,
        number: u8,
        transport: &mut Transport,
        sequencer: &mut Sequencer,
    ) {
        let Some(tick) = sequencer.markers().get(number).map(|marker| marker.tick) else {
            self.send_status_ui_event(format!("No marker {number}"));
            return;
        };
        if transport.is_running() {
            let (meter, playback_tick) = (sequencer.meter(), sequencer.playback_tick());
            if sequencer
                .performance_lane_mut()
                .jump_now(meter, playback_tick, tick, false)
            {
                transport.jump_and_chase(tick);
            }
        } else {
            self.set_cursor_workflow(tick, transport, sequencer);
        }
        self.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    use undo::Record;

    use crate::core::event_handlers::test_harness::{
        Harness, harness, muted_metronome, run_command, statuses, transport, transport_with_events,
    };
    use crate::core::sequencer::test_support::set_sections;
    use crate::core::sequencer::{SequencerCommand, UndoStep};
    use crate::core::time::Meter;
    use crate::core::transport::{Transport, TransportCommand};
    use crate::models::markers::MarkerChange;
    use crate::models::tempo_map::SectionChange;
    use crate::view::display::UiEvent;

    /// Runs `RecallMarker { number }` through the handlers.
    fn recall(h: &mut Harness, transport: &mut Transport, number: u8) {
        h.handlers.handle_transport_command(
            &TransportCommand::RecallMarker { number },
            transport,
            &mut h.sequencer,
            &muted_metronome(),
        );
    }

    /// Stopped, a recall moves the cursor to the marker and leaves playback
    /// parked there with it.
    #[test]
    fn a_recall_while_stopped_moves_the_cursor() {
        let mut h = harness();
        let mut transport = transport(&h);
        let mut record: Record<UndoStep> = Record::new();
        h.sequencer.set_cursor_tick(3840);
        run_command(
            &mut h,
            &mut record,
            SequencerCommand::SetMarker { number: 2 },
        );
        h.sequencer.set_cursor_tick(0);

        recall(&mut h, &mut transport, 2);
        assert_eq!(h.sequencer.cursor_tick(), 3840);
        assert!(!transport.is_running());
    }

    /// Running, a recall off a beat waits for the next one, which plays the
    /// marker from its start (`archive/610-launch-quantize.md` decision 8); on a
    /// beat it jumps at once. The cursor stays where it was.
    #[test]
    fn a_recall_while_running_jumps_playback_on_the_beat() {
        let mut h = harness();
        let mut transport = transport(&h);
        h.sequencer.markers_mut().set(1, 7680);
        h.sequencer.set_cursor_tick(960);
        transport.start();
        let beat = Meter::FOUR_FOUR.beat_ticks();
        let playback = |h: &Harness| h.playback_tick.load(Ordering::Relaxed);
        // 10 ticks past beat 2.
        h.playback_tick.store(beat + 10, Ordering::Relaxed);

        recall(&mut h, &mut transport, 1);
        assert_eq!(playback(&h), beat + 10, "waits for the beat");
        for _ in 0..=beat - 10 {
            h.handlers
                .play_tick(Instant::now(), &mut h.sequencer, &mut transport);
        }
        assert_eq!(playback(&h), 7680 + 1, "the beat played the marker");
        assert_eq!(h.sequencer.cursor_tick(), 960);
        assert!(transport.is_running());

        h.playback_tick.store(3 * beat, Ordering::Relaxed);
        recall(&mut h, &mut transport, 1);
        assert_eq!(playback(&h), 7680, "on a beat: at once");
    }

    /// Regression (code review 2026-11-28): a marker off a beat (set at a
    /// cursor a 16th past one) landed on a beat, shifting the beat by its
    /// offset. It waits until playback is as far into a beat, so the click
    /// keeps its place and the marker plays from its exact tick.
    #[test]
    fn a_marker_off_a_beat_lands_as_far_into_a_beat() {
        let mut h = harness();
        let mut transport = transport(&h);
        h.sequencer.markers_mut().set(1, 7680 + 240);
        transport.start();
        let beat = Meter::FOUR_FOUR.beat_ticks();
        let playback = |h: &Harness| h.playback_tick.load(Ordering::Relaxed);
        h.playback_tick.store(beat + 10, Ordering::Relaxed);

        recall(&mut h, &mut transport, 1);
        for _ in 0..230 {
            h.handlers
                .play_tick(Instant::now(), &mut h.sequencer, &mut transport);
        }
        assert_eq!(playback(&h), beat + 240, "about to play a 16th past beat 2");
        h.handlers
            .play_tick(Instant::now(), &mut h.sequencer, &mut transport);
        assert_eq!(playback(&h), 7680 + 240 + 1, "that tick played the marker");
    }

    #[test]
    fn recalling_an_unset_marker_moves_nothing_and_says_so() {
        let mut h = harness();
        let mut transport = transport(&h);
        h.sequencer.set_cursor_tick(480);

        recall(&mut h, &mut transport, 4);
        assert_eq!(h.sequencer.cursor_tick(), 480);
        assert_eq!(statuses(&h), vec!["No marker 4".to_owned()]);
    }

    /// `⌘n` sets marker `n` at the cursor as one undo step, and the undo
    /// takes it away again.
    #[test]
    fn setting_a_marker_is_undoable() {
        let mut h = harness();
        let mut record: Record<UndoStep> = Record::new();
        h.sequencer.set_cursor_tick(1920);

        run_command(
            &mut h,
            &mut record,
            SequencerCommand::SetMarker { number: 3 },
        );
        assert_eq!(h.sequencer.markers().get(3).map(|m| m.tick), Some(1920));
        run_command(&mut h, &mut record, SequencerCommand::Undo);
        assert!(h.sequencer.markers().is_empty());
        run_command(&mut h, &mut record, SequencerCommand::Redo);
        assert_eq!(h.sequencer.markers().get(3).map(|m| m.tick), Some(1920));
    }

    /// A strip change the view already made in its mirror, which makes no
    /// edit here (the mirror was behind), still sends the list back, so the
    /// view's copy can't be left wrong; one that edits sends it too.
    #[test]
    fn a_strip_change_always_sends_the_markers_back() {
        let mut h = harness();
        let mut record: Record<UndoStep> = Record::new();
        h.sequencer.markers_mut().set(1, 960);
        for (change, steps) in [(MarkerChange::Move(960), 0), (MarkerChange::Move(1920), 1)] {
            run_command(
                &mut h,
                &mut record,
                SequencerCommand::ChangeMarker { number: 1, change },
            );
            assert_eq!(record.len(), steps);
            let sent: Vec<_> = h
                .ui_events
                .try_iter()
                .filter_map(|event| match event {
                    UiEvent::MarkersChanged { markers } => Some(markers.placed()),
                    _ => None,
                })
                .collect();
            assert_eq!(sent.last(), Some(&h.sequencer.markers().placed()));
        }
    }

    /// A section change the view made in its mirror gets exactly one map
    /// back: from `sync_tempo_map` when it edits, else at once.
    #[test]
    fn a_section_change_gets_one_map_back() {
        let mut h = harness();
        let mut record: Record<UndoStep> = Record::new();
        let bar = Meter::FOUR_FOUR.bar_ticks();
        set_sections(&mut h.sequencer, &[(4 * bar, 600_000)]);
        let mut shown = h.sequencer.tempo_map().clone();
        for (change, steps) in [
            (SectionChange::Move(4 * bar), 0),
            (SectionChange::Move(6 * bar), 1),
        ] {
            run_command(
                &mut h,
                &mut record,
                SequencerCommand::ChangeTempoSection {
                    tick: 4 * bar,
                    change,
                },
            );
            h.handlers.sync_tempo_map(&h.sequencer, &mut shown);
            assert_eq!(record.len(), steps);
            let sent: Vec<_> = h
                .ui_events
                .try_iter()
                .filter_map(|event| match event {
                    UiEvent::TempoMapChanged { map } => Some(map),
                    _ => None,
                })
                .collect();
            assert_eq!(sent, [h.sequencer.tempo_map().clone()]);
        }
    }

    /// A recall in the middle of a running take is a jump like a lane
    /// press: the take survives it, and the `/` after it still lands the
    /// notes as one clip, one undo step.
    #[test]
    fn a_recall_mid_take_leaves_the_take_to_commit() {
        let mut h = harness();
        let (mut transport, events) = transport_with_events(&h);
        let bar = Meter::FOUR_FOUR.bar_ticks();
        h.region.0.store(0, Ordering::Relaxed);
        h.region.1.store(bar * 2, Ordering::Relaxed);
        h.sequencer.markers_mut().set(1, bar);
        transport.start();
        for i in 0..4 {
            let t = 300 + i * 960;
            h.sequencer.handle_midi_input(&[0x90, 60, 100], t);
            h.sequencer.handle_midi_input(&[0x80, 60, 0], t + 480);
        }
        h.playback_tick.store(3900, Ordering::Relaxed);

        recall(&mut h, &mut transport, 1);
        for event in events.try_iter() {
            h.handlers
                .handle_transport_event(&event, &mut h.sequencer, &transport);
        }
        let mut record: Record<UndoStep> = Record::new();
        run_command(
            &mut h,
            &mut record,
            SequencerCommand::Commit { frame: None },
        );

        assert_eq!(record.len(), 1);
        let clips = h.sequencer.tracks()[0].clips();
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].events().len(), 8, "four notes, on and off");
    }
}
