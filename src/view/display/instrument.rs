//! The instrument plugin host — the `Display`-side glue: per-track plugin
//! load / teardown, editor visibility (`⌘P`), and the per-frame editor pump.
//!
//! All the `Display`-side plugin state is grouped into [`InstrumentHost`], held
//! as `Display::instruments`. The `!Send` plugin instances live behind the
//! boxed [`InstrumentEditor`]s in `self.instruments.track_instruments` and
//! never leave this (the eframe main) thread. That array, like the mixer's
//! voices, is indexed by engine slot (`TrackLane::slot`), so adding or
//! removing a track moves no plugin; the methods here take a track's
//! position and look its slot up in the `tracks` mirror. The matching audio-thread voices
//! run in the shared audio engine's mixer; `Display` talks to it through
//! [`PluginAudioHandle`].
//!
//! Nothing here names a plugin format: `load_instrument` picks the format from
//! the catalog entry and hands back a boxed editor.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, TryRecvError};
use log::{error, info, warn};

use crate::core::config::MAX_TRACKS;
use uuid::Uuid;

use crate::core::input_event::InputEvent;
use crate::core::plugin_host::catalog::{
    CatalogScan, FailedPlugin, PluginCatalog, PluginCatalogEntry,
};
use crate::core::plugin_host::{
    Activation, InstrumentEditor, PluginAudioHandle, PluginHostCommand, PreparedInstrument,
    ProcessMode, ReadyVoice, ReturnedVoice, VoiceBack, editor_title, load_instrument,
    prepare_instrument,
};
use crate::models::track::{InstrumentRef, TrackOutput};

use super::Display;
use super::audio_restart::{AudioRestart, STALLED_AFTER};
use super::browser::BrowserPlugin;
use super::instrument_restore::InstrumentRestore;
use super::modal_focus::Overlay;
use super::status_message::StatusMessage;

/// How often a project load waiting on the plugin catalog scan looks again
/// (`restore_next_instrument`).
const RESTORE_SCAN_POLL: Duration = Duration::from_millis(100);

/// How long a plugin has to be quiet before its state is captured for the
/// crash recovery copy (`archive/410-crash-recovery.md` decision 6): a plugin that
/// reports new values on every move in its editor, not only on a preset,
/// is captured once it settles, not every frame.
const CAPTURE_QUIET: Duration = Duration::from_secs(1);

/// The instrument host state, grouped out of [`Display`] — the running
/// audio-thread handle, the per-track `!Send` editor instances, the
/// pending-teardown queue and the background plugin-catalog scan. `Display`
/// holds exactly one of these; every method that drives it stays on `Display`
/// (in this module) and reaches in through `self.instruments`.
pub(super) struct InstrumentHost {
    /// Handle to the running plugin host. `Some` once `main` has started it via
    /// [`Display::attach_instrument_audio`]. Used to load plugins and
    /// coordinate shutdown.
    pub(super) audio: Option<PluginAudioHandle>,
    /// Mirrors `SharedAtomics.live_instrument_target` — written whenever the
    /// selected/plugin-loaded track changes, read by `MidiInputForwarder` (a
    /// different thread) to tag live-thru MIDI for the mixer. Set once from
    /// `attach_instrument_audio`; a fresh, unshared placeholder until then (never
    /// written to in that state, since every writer is gated on `audio`
    /// being loaded).
    pub(super) live_instrument_target: Arc<AtomicI32>,
    /// The plugin of each track that currently hosts one, by engine slot.
    /// Each editor holds a `!Send` plugin handle, so this must never leave
    /// the eframe main thread. Pumped once per frame from `update`.
    pub(super) track_instruments: [Option<TrackInstrument>; MAX_TRACKS],
    /// The live state of each plugin swapped out of a track — the track left
    /// the arrangement, or its output changed — by track and plugin: what an
    /// undo or redo bringing that plugin back reloads it from
    /// (`restore_slot_instrument`). Session-only; cleared on project load.
    pub(super) parked_states: HashMap<ParkedKey, Vec<u8>>,
    /// Editors whose plugin was removed, by the slot it was in, awaiting the
    /// mixer's voice-dropped ack before the instance can be deactivated and
    /// dropped — or, for one removed while its voice was out to be
    /// reactivated, the voice itself (`take_back_voice`). Each slot's
    /// entries are finished first in, first out (`take_pending_drop`).
    pub(super) pending_instance_drop: Vec<(usize, Box<dyn InstrumentEditor>)>,
    /// Catalog of installed instrument plugins, and of the bundles whose
    /// scan failed, for the browser's Plugins category; `None` until the
    /// background scan (`plugin_catalog_rx`) delivers it, and for good if
    /// the plugin host never started.
    pub(super) plugin_catalog: Option<PluginCatalog>,
    /// Receives the catalog from the background `"plugin-catalog-scan"` thread
    /// — at launch once per plugin format, each message carrying the whole
    /// catalog so far (VST3 discovery is slow enough that waiting for it
    /// would hide the CLAP plugins too); after a Rescan once, at the end.
    /// Polled every frame in `pump_instrument_editors` and
    /// dropped once the channel disconnects, which is what marks the scan
    /// complete. `Some` therefore also means "still scanning". `None` if
    /// no scan was started, e.g. `start_plugin_host` failed.
    pub(super) plugin_catalog_rx: Option<Receiver<PluginCatalog>>,
    /// A project being opened whose plugins are loading, one per frame
    /// (`restore_next_instrument`), under the `RestoringInstruments` overlay.
    /// `None` when no load is staging. See [`ProjectStaging`].
    pub(super) staging: Option<ProjectStaging>,
    /// Plugins whose state is to be captured for the crash recovery copy, by
    /// slot, each with when: [`CAPTURE_QUIET`] after the last reason to.
    pending_captures: Vec<(usize, Instant)>,
    /// The plugins an audio restart is reactivating at the stream's new
    /// rate, or an audio export is switching to their offline mode and
    /// back, one per frame (`restart_next_instrument`), under the
    /// "Restarting audio" or "Preparing export" panel. `None` when no
    /// restart is under way.
    pub(super) restart: Option<PluginRestart>,
}

/// An audio restart's plugins: the voices the mixer hands back (`None` from
/// a slot it had no voice in), and the voices ready to go back in.
pub(super) type PluginRestart = AudioRestart<Option<ReturnedVoice>, ReadyVoice>;

/// What a parked plugin state is kept under: the track's id, then the
/// plugin's bundle path and id.
pub(super) type ParkedKey = (Uuid, PathBuf, String);

/// The [`ParkedKey`] of the plugin `plugin_id` in the bundle at
/// `bundle_path`, on track `track_id`.
fn parked_key(track_id: Uuid, bundle_path: &Path, plugin_id: &str) -> ParkedKey {
    (track_id, bundle_path.to_owned(), plugin_id.to_owned())
}

/// A project load's plugins, prepared before the project replaces the open
/// one (`Display::stage_project`). Once the queue is done the sequencer has
/// been told to apply the project, and its `ProjectLoaded` swaps them in.
pub(super) struct ProjectStaging {
    /// The project's name — the panel's title.
    name: String,
    /// The plugins still to prepare, and the count.
    restore: InstrumentRestore,
    /// The plugins prepared so far.
    prepared: Vec<StagedInstrument>,
}

/// One plugin of a [`ProjectStaging`], loaded but not yet in the mixer.
struct StagedInstrument {
    /// The engine slot it goes into.
    slot: usize,
    /// The catalog entry it was loaded from.
    entry: PluginCatalogEntry,
    /// The plugin itself.
    prepared: PreparedInstrument,
}

impl ProjectStaging {
    /// Drops every prepared plugin (`PreparedInstrument::discard`).
    fn discard(self) {
        for staged in self.prepared {
            staged.prepared.discard();
        }
    }

    /// Leaks every prepared plugin — app exit, where dropping one races its
    /// bundle's static destructors (`Display::on_exit`).
    pub(super) fn leak(self) {
        for staged in self.prepared {
            std::mem::forget(staged.prepared);
        }
    }
}

/// A track's loaded plugin: its editor and the catalog entry it came from.
pub(super) struct TrackInstrument {
    /// The plugin instance's `Display`-side half. Boxed because the concrete
    /// type depends on the plugin's format.
    pub(super) editor: Box<dyn InstrumentEditor>,
    /// What it was loaded from — what the browser compares a pick against,
    /// and names when it replaces it.
    pub(super) entry: PluginCatalogEntry,
    /// Whether its editor was open at the end of the last frame, so the
    /// frame it closes, by whatever route, captures its state
    /// (`archive/410-crash-recovery.md` decision 6).
    editor_was_open: bool,
    /// What its voice in the mixer was activated for: the rate and the
    /// mode. Once another is wanted (the stream runs at another rate, an
    /// audio export starts or ends), the voice is asked back
    /// (`return_stale_voices`), and this is `None` until the audio restart
    /// it joins puts it back (`finish_restart`).
    activation: Option<Activation>,
}

impl InstrumentHost {
    /// An idle host: no audio handle, no editors, empty catalog.
    pub(super) fn new() -> Self {
        InstrumentHost {
            audio: None,
            live_instrument_target: Arc::new(AtomicI32::new(-1)),
            track_instruments: std::array::from_fn(|_| None),
            parked_states: HashMap::new(),
            pending_instance_drop: Vec::new(),
            plugin_catalog: None,
            plugin_catalog_rx: None,
            staging: None,
            pending_captures: Vec::new(),
            restart: None,
        }
    }
}

impl Display {
    /// Per-frame: finish any pending per-track teardown, then pump every editor and schedule the next repaint
    /// at the shortest plugin timer cadence.
    pub(super) fn pump_instrument_editors(&mut self, ctx: &egui::Context) {
        // Drain the background catalog scan. Each message carries the whole
        // catalog so far, so keep the last one and hold the receiver until
        // the scan thread drops its sender — a disconnected channel is what
        // marks the scan complete.
        if let Some(rx) = &self.instruments.plugin_catalog_rx {
            let mut disconnected = false;
            let mut changed = false;
            loop {
                match rx.try_recv() {
                    Ok(catalog) => {
                        self.instruments.plugin_catalog = Some(catalog);
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                self.instruments.plugin_catalog_rx = None;
            }
            // The browser's Plugins category lists the catalog as it grows.
            if changed {
                self.sync_browser_plugins();
            }
        }

        // The voices that left the mixer, in the order they left: a removed
        // one dropped, so its instance can go, or one handed back to be
        // reactivated. Then any voice at a rate the stream no longer runs at
        // is asked back.
        let backs: Vec<VoiceBack> = self
            .instruments
            .audio
            .as_ref()
            .map(|handle| handle.voice_back_rx.try_iter().collect())
            .unwrap_or_default();
        for back in backs {
            match back {
                VoiceBack::Dropped(slot) => {
                    if let Some(mut editor) = self.take_pending_drop(slot) {
                        editor.deactivate();
                        // `editor` drops here: GUI already torn down,
                        // instance is now the sole owner → clean destroy.
                    }
                }
                VoiceBack::Returned(slot, voice) => self.take_back_voice(slot, voice),
            }
        }
        self.return_stale_voices();
        self.publish_plugins_offline();

        // What the editors turned: an armed knob's assignment, a knob's
        // parameter turned by hand; and what they are to show of playback
        // (`knob_params.rs`).
        self.handle_parameter_gestures();
        self.follow_played_knobs();

        // What the main window asks of the user must not sit behind a
        // floating editor.
        let yield_to_main = self.main_window_modal();
        let mut next: Option<Duration> = None;
        let mut closed = Vec::new();
        for (slot, loaded) in self.instruments.track_instruments.iter_mut().enumerate() {
            let Some(loaded) = loaded else {
                continue;
            };
            if let Some(interval) = loaded.editor.pump(yield_to_main) {
                next = Some(next.map_or(interval, |n| n.min(interval)));
            }
            let open = loaded.editor.is_open();
            if loaded.editor_was_open && !open {
                closed.push(slot);
            }
            loaded.editor_was_open = open;
        }
        if let Some(interval) = next {
            ctx.request_repaint_after(interval);
        }
        // A sound changed in an editor reaches the recovery copy when the
        // editor closes.
        for slot in closed {
            self.capture_soon(slot);
        }
        self.capture_quiet_plugins(ctx);
    }

    /// The installed instrument plugins, as scanned by the background
    /// `"plugin-catalog-scan"` thread — empty until it delivers
    /// (`pump_instrument_editors` polls it every frame). Whether the scan is
    /// still running is [`plugin_catalog_scanning`](Self::plugin_catalog_scanning).
    pub(super) fn plugin_catalog(&self) -> &[PluginCatalogEntry] {
        self.instruments
            .plugin_catalog
            .as_ref()
            .map_or(&[], |catalog| &catalog.entries)
    }

    /// The bundles whose scan failed, with why — empty until the scan
    /// delivers (`docs/archive/660-plugin-rescan.md`).
    pub(super) fn plugin_scan_failures(&self) -> &[FailedPlugin] {
        self.instruments
            .plugin_catalog
            .as_ref()
            .map_or(&[], |catalog| &catalog.failures)
    }

    /// Whether a rescan can start: a scan has delivered (so the plugin host
    /// is running) and none is running now. The Plugins row's refresh
    /// button shows only then.
    pub(super) fn plugin_rescan_available(&self) -> bool {
        self.instruments.plugin_catalog.is_some() && !self.plugin_catalog_scanning()
    }

    /// The Plugins row's refresh button: scans every plugin again on a fresh
    /// `"plugin-catalog-scan"` thread, trying the failures again and picking
    /// up what was installed since (and VST3 plugins updated since). The
    /// browser keeps the old list, the Plugins row's arrow turning, until the
    /// new one arrives in one piece (`docs/archive/660-plugin-rescan.md` decisions 8
    /// to 10).
    pub(super) fn rescan_plugins(&mut self) {
        if !self.plugin_rescan_available() {
            return;
        }
        self.start_plugin_catalog_scan(CatalogScan::Rescan);
    }

    /// Where the plugin `plugin_id` in the bundle at `bundle_path` sits in
    /// the catalog, if it is installed.
    fn catalog_index_of(&self, bundle_path: &Path, plugin_id: &str) -> Option<usize> {
        self.plugin_catalog()
            .iter()
            .position(|e| e.is(bundle_path, plugin_id))
    }

    /// The plugin loaded for the track at `track_idx`, if any.
    pub(super) fn track_instrument(&self, track_idx: usize) -> Option<&TrackInstrument> {
        self.slot_instrument(self.track_slot(track_idx)?)
    }

    /// The plugin loaded for the track at `track_idx`, if any, to change.
    pub(super) fn track_instrument_mut(
        &mut self,
        track_idx: usize,
    ) -> Option<&mut TrackInstrument> {
        let slot = self.track_slot(track_idx)?;
        self.instruments.track_instruments.get_mut(slot)?.as_mut()
    }

    /// The plugin loaded in engine slot `slot`, if any.
    fn slot_instrument(&self, slot: usize) -> Option<&TrackInstrument> {
        self.instruments.track_instruments.get(slot)?.as_ref()
    }

    /// Whether the background catalog scan is still running. The catalog is
    /// delivered per format, so it can be non-empty and still growing; the
    /// browser's Plugins row turns its refresh arrow while this is true so a
    /// plugin that hasn't been found *yet* doesn't read as not installed.
    pub(super) fn plugin_catalog_scanning(&self) -> bool {
        self.instruments.plugin_catalog_rx.is_some()
    }

    /// Loads `catalog_index`'s plugin into engine slot `slot`, applying
    /// `state` (the persisted preset blob; empty on a pick) before
    /// activation. Any plugin already in the slot is torn down first.
    ///
    /// `picked` — a browser pick, naming the track's position — opens the
    /// editor now and sends `SetTrackOutput` to route that track's output to
    /// the plugin. A restore (project load, an undo bringing a plugin track
    /// back) passes `None`: no editor until the user presses `⌘P`, and no
    /// announce, since the sequencer already holds the right `TrackOutput`
    /// (with its state) and re-announcing would clobber it.
    pub(super) fn load_slot_instrument(
        &mut self,
        slot: usize,
        catalog_index: usize,
        state: &[u8],
        picked: Option<usize>,
    ) {
        let Some(entry) = self.plugin_catalog().get(catalog_index).cloned() else {
            return;
        };
        if self.instruments.audio.is_none() || slot >= self.instruments.track_instruments.len() {
            return;
        }

        self.remove_slot_instrument(slot);

        let loaded = {
            let handle = self.instruments.audio.as_mut().expect("checked above");
            load_instrument(handle, slot, &entry, Some(state))
        };
        match loaded {
            Ok((mut editor, activation)) => {
                if let Some(track_idx) = picked {
                    editor.set_title(self.slot_editor_title(slot, &entry.name));
                    editor.show();
                    let instrument = InstrumentRef {
                        bundle_path: entry.bundle_path.clone(),
                        plugin_id: entry.plugin_id.clone(),
                        display_name: entry.name.clone(),
                        state: Arc::default(),
                    };
                    self.input_event_tx
                        .send(InputEvent::SetTrackOutput {
                            track: track_idx,
                            output: TrackOutput::Instrument(instrument),
                        })
                        .ok();
                }
                self.install_editor(slot, editor, entry, Some(activation));
                self.sync_live_instrument_target();
            }
            Err(e) => {
                error!("plugin host: failed to load '{}': {e}", entry.name);
            }
        }
    }

    /// Puts `plugin`, picked in the browser's Plugins category (Enter on
    /// the selected track, or a drop), on `track_idx`: loads it and opens its
    /// editor, replacing any other plugin, whose live state is parked for an
    /// undo to bring back. A no-op when the track already has it.
    pub(super) fn put_plugin_on_track(&mut self, track_idx: usize, plugin: &BrowserPlugin) {
        let (bundle_path, plugin_id) = (&plugin.bundle_path, plugin.plugin_id.as_str());
        let current = self.track_instrument(track_idx).map(|loaded| &loaded.entry);
        if current.is_some_and(|entry| entry.is(bundle_path, plugin_id)) {
            return;
        }
        let replaced = current.map(|entry| entry.name.clone());
        let (Some(idx), Some(lane)) = (
            self.catalog_index_of(bundle_path, plugin_id),
            self.tracks.get(track_idx),
        ) else {
            return;
        };
        let (slot, track_id) = (lane.slot, lane.id);
        self.park_track_instrument(slot, track_id);
        self.load_slot_instrument(slot, idx, &[], Some(track_idx));
        let track = track_idx + 1;
        let loaded = self.track_instrument(track_idx).is_some();
        let message = match (replaced, loaded) {
            (_, false) => format!("Could not load {} on track {track}", plugin.name),
            (Some(old), true) => format!("Replaced {old} with {} on track {track}", plugin.name),
            (None, true) => return,
        };
        self.render.status = Some(StatusMessage::new(message));
    }

    /// Captures every loaded plugin's current preset and hands it to the
    /// sequencer, so the imminent project save persists it. Called from the
    /// ⌘S handler just before `ConfirmFilename`; the events queue ahead of the
    /// save on the same channel.
    pub(super) fn capture_instrument_states(&mut self) {
        for slot in 0..self.instruments.track_instruments.len() {
            self.capture_slot_instrument_state(slot);
        }
    }

    /// Captures the current preset of the plugin in `slot` and hands it to
    /// the sequencer: for a save, and for the crash recovery copy
    /// ([`capture_soon`](Self::capture_soon)). Skips a plugin with no `state` extension or a failed
    /// save: better to keep the last good blob than overwrite it with nothing.
    fn capture_slot_instrument_state(&mut self, slot: usize) {
        if let Some(state) = self.save_slot_instrument_state(slot) {
            // Made shared once, here: from the event on, every holder shares
            // it (`archive/420-large-projects.md` decision 7).
            let state = Arc::from(state);
            self.input_event_tx
                .send(InputEvent::CaptureTrackInstrumentState { slot, state })
                .ok();
        }
    }

    /// Captures the state of the plugin in `slot` for the crash recovery copy
    /// once it has been quiet for [`CAPTURE_QUIET`]: after a preset, the end
    /// of a knob turn, or its editor closing (`archive/410-crash-recovery.md`
    /// decision 6). Another reason before then puts it off again.
    pub(super) fn capture_soon(&mut self, slot: usize) {
        let due = Instant::now() + CAPTURE_QUIET;
        let pending = &mut self.instruments.pending_captures;
        match pending.iter_mut().find(|(s, _)| *s == slot) {
            Some(entry) => entry.1 = due,
            None => pending.push((slot, due)),
        }
    }

    /// Per frame: captures the plugins [`capture_soon`](Self::capture_soon)
    /// asked for whose time has come, and wakes the UI for the next.
    fn capture_quiet_plugins(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let (due, waiting): (Vec<_>, Vec<_>) = self
            .instruments
            .pending_captures
            .drain(..)
            .partition(|(_, at)| *at <= now);
        self.instruments.pending_captures = waiting;
        for (slot, _) in due {
            self.capture_slot_instrument_state(slot);
        }
        if let Some(next) = self
            .instruments
            .pending_captures
            .iter()
            .map(|(_, at)| *at)
            .min()
        {
            ctx.request_repaint_after(next - now);
        }
    }

    /// The live state of the plugin in `slot`, `None` with no plugin there, no
    /// `state` extension or a failed save.
    fn save_slot_instrument_state(&mut self, slot: usize) -> Option<Vec<u8>> {
        let TrackInstrument { editor, .. } =
            self.instruments.track_instruments.get_mut(slot)?.as_mut()?;
        editor.save_state()
    }

    /// Removes the plugin in `slot`: tears down its GUI, tells the mixer to
    /// drop the voice, and stashes the editor until the voice-dropped ack
    /// arrives. A voice out to be reactivated isn't in the mixer to drop:
    /// one an audio restart holds is dropped here, and the instance after
    /// it; one still on its way has the editor wait for it instead
    /// (`take_back_voice`).
    fn remove_slot_instrument(&mut self, slot: usize) {
        let held = self
            .instruments
            .restart
            .as_mut()
            .and_then(|restart| restart.forget(slot));
        let Some(TrackInstrument {
            mut editor,
            activation,
            ..
        }) = self
            .instruments
            .track_instruments
            .get_mut(slot)
            .and_then(Option::take)
        else {
            return;
        };
        editor.teardown_gui();
        // The voice goes first, then the instance, as for any removal.
        if let Some(voice) = held {
            drop(voice);
            editor.deactivate();
            self.sync_live_instrument_target();
            return;
        }
        if let Some(handle) = &mut self.instruments.audio
            && activation.is_some()
        {
            handle
                .cmd_tx
                .push(PluginHostCommand::Remove { track: slot })
                .ok();
        }
        self.instruments.pending_instance_drop.push((slot, editor));
        self.sync_live_instrument_target();
    }

    /// The plugin in `slot` leaves its track — the track left the
    /// arrangement or its output changed:
    /// if there is one, keeps its live state under `track_id` and the plugin
    /// (so an undo or redo reloads it as it was, not as of the last save) and
    /// tears it down.
    pub(super) fn park_track_instrument(&mut self, slot: usize, track_id: Uuid) {
        let key = self
            .slot_instrument(slot)
            .map(|loaded| parked_key(track_id, &loaded.entry.bundle_path, &loaded.entry.plugin_id));
        if let (Some(key), Some(state)) = (key, self.save_slot_instrument_state(slot)) {
            self.instruments.parked_states.insert(key, state);
        }
        self.remove_slot_instrument(slot);
    }

    /// Brings the plugin in `slot` in line with `want`
    /// (`UiEvent::SlotInstrument`: a track added or removed, an output
    /// changed, or the undo or redo of either). Nothing to do when it already
    /// is — an output change's own edit, whose plugin was swapped before it
    /// was asked for. Otherwise the plugin there is parked and `want`
    /// reloads, editor closed (`restore_slot_instrument`).
    pub(super) fn sync_slot_instrument(
        &mut self,
        slot: usize,
        track_id: Uuid,
        want: Option<&InstrumentRef>,
    ) {
        let current = self.slot_instrument(slot).map(|loaded| &loaded.entry);
        let in_line = match (current, want) {
            (Some(entry), Some(want)) => entry.is(&want.bundle_path, &want.plugin_id),
            (None, None) => true,
            _ => false,
        };
        if in_line {
            return;
        }
        self.park_track_instrument(slot, track_id);
        if let Some(want) = want {
            self.restore_slot_instrument(slot, track_id, want);
        }
    }

    /// Reloads `want` into engine slot `slot`, editor closed — a plugin
    /// coming back to its track (`sync_slot_instrument`) — preferring the
    /// live state parked for `track_id` and `want` over `want`'s blob.
    fn restore_slot_instrument(&mut self, slot: usize, track_id: Uuid, want: &InstrumentRef) {
        let key = parked_key(track_id, &want.bundle_path, &want.plugin_id);
        let parked = self.instruments.parked_states.remove(&key);
        let state = parked.as_deref().unwrap_or(&want.state);
        self.load_installed(
            slot,
            &want.bundle_path,
            &want.plugin_id,
            &want.display_name,
            state,
        );
    }

    /// Loads the plugin `plugin_id` in the bundle at `bundle_path` into
    /// engine slot `slot` from `state`, editor closed, if it is installed.
    /// `name` names it in the log when it isn't.
    fn load_installed(
        &mut self,
        slot: usize,
        bundle_path: &Path,
        plugin_id: &str,
        name: &str,
        state: &[u8],
    ) {
        match self.catalog_index_of(bundle_path, plugin_id) {
            Some(idx) => self.load_slot_instrument(slot, idx, state, None),
            None => warn!("plugin host: '{name}' is not installed"),
        }
    }

    /// Opens or closes the selected track's plugin editor (`⌘P`). Closing
    /// destroys the plugin's GUI rather than hiding it — see
    /// [`InstrumentEditor::close`].
    pub(super) fn toggle_instrument_editor(&mut self, track_idx: usize) {
        if let Some(loaded) = self.track_instrument_mut(track_idx) {
            loaded.editor.toggle();
        }
    }

    /// Points the live keyboard MIDI feed at the plugin in engine slot
    /// `slot` (or `None`) by writing `live_instrument_target`, which
    /// `MidiInputForwarder` (a different thread) reads to tag each live-thru
    /// event before sending it to the mixer on `instrument_midi_tx`.
    pub(super) fn set_live_instrument_target(&self, slot: Option<usize>) {
        let value = slot.map_or(-1, |s| s as i32);
        self.instruments
            .live_instrument_target
            .store(value, Ordering::Relaxed);
    }

    /// Re-points the live target when the selected track changes.
    pub(super) fn sync_live_instrument_target(&self) {
        let target = self.selected_track_idx.and_then(|track_idx| {
            self.track_instrument(track_idx)
                .and(self.track_slot(track_idx))
        });
        self.set_live_instrument_target(target);
    }

    /// Rebuilds the loaded editors for a freshly loaded/created project: every
    /// current editor is torn down and every parked state dropped, then each
    /// plugin a staged load prepared (`stage_project`) is swapped into its
    /// slot, in the same frame as the old ones go. `specs` is the project's
    /// plugin tracks: a slot it names that has nothing prepared stays silent —
    /// its plugin wasn't installed or failed to load, which staging already
    /// reported.
    pub(super) fn sync_instruments_to_tracks(&mut self, specs: &[(usize, InstrumentRef)]) {
        for slot in 0..self.instruments.track_instruments.len() {
            self.remove_slot_instrument(slot);
        }
        self.instruments.parked_states.clear();
        let Some(mut staging) = self.instruments.staging.take() else {
            return;
        };
        for staged in std::mem::take(&mut staging.prepared) {
            if specs.iter().any(|(slot, _)| *slot == staged.slot) {
                self.install_staged_instrument(staged);
            } else {
                staged.prepared.discard();
            }
        }
        self.sync_live_instrument_target();
    }

    /// Puts a loaded plugin's `editor`, from `entry`, into engine slot
    /// `slot`. Whatever its editor reported while it loaded — a plugin may
    /// answer its own state restore with `performEdit`s, a `rescan` or a
    /// `restartComponent` — is dropped first: it is no hand turn and no
    /// preset, and counted as one it would make a project just opened ask to
    /// be saved (`archive/400-parameter-knobs.md` decision 9).
    /// `activation` is what its voice in the mixer was activated for,
    /// `None` while an audio restart holds the voice.
    fn install_editor(
        &mut self,
        slot: usize,
        mut editor: Box<dyn InstrumentEditor>,
        entry: PluginCatalogEntry,
        activation: Option<Activation>,
    ) {
        editor.take_parameter_gestures();
        editor.set_title(self.slot_editor_title(slot, &entry.name));
        self.instruments.track_instruments[slot] = Some(TrackInstrument {
            editor,
            entry,
            editor_was_open: false,
            activation,
        });
    }

    /// The editor window title of plugin `name` in engine slot `slot`, with
    /// the number of the track that has the slot now.
    fn slot_editor_title(&self, slot: usize, name: &str) -> String {
        editor_title(
            name,
            self.tracks.iter().position(|track| track.slot == slot),
        )
    }

    /// Retitles every plugin's editor window after the tracks changed: a
    /// plugin keeps its slot while its track's number changes.
    pub(super) fn sync_editor_titles(&mut self) {
        for slot in 0..self.instruments.track_instruments.len() {
            let Some(name) = self.slot_instrument(slot).map(|loaded| &loaded.entry.name) else {
                continue;
            };
            let title = self.slot_editor_title(slot, name);
            if let Some(loaded) = &mut self.instruments.track_instruments[slot] {
                loaded.editor.set_title(title);
            }
        }
    }

    /// The editor of the earliest plugin removed from `slot` that still
    /// waits for its voice, to finish its teardown. The mixer lets a slot's
    /// voices go in the order they were removed (or asked back), so the next
    /// voice to come back for a slot, dropped or returned, is always its
    /// earliest entry's.
    fn take_pending_drop(&mut self, slot: usize) -> Option<Box<dyn InstrumentEditor>> {
        let pending = &mut self.instruments.pending_instance_drop;
        let pos = pending.iter().position(|(s, _)| *s == slot)?;
        Some(pending.remove(pos).1)
    }

    /// Per frame: asks the mixer for the voice of every plugin activated for
    /// something else than is wanted now (`PluginAudioHandle::activation`),
    /// to reactivate it, and adds it to the audio restart, starting one if
    /// none is under way: the stream runs at another rate
    /// (`archive/480-audio-settings.md` decision 8), or an audio export has started
    /// and wants the plugins offline, or has ended and wants them back
    /// (`archive/490-offline-export.md` decision 6). Its track is silent meanwhile,
    /// as the mixer holds such a voice silent anyway.
    fn return_stale_voices(&mut self) {
        let InstrumentHost {
            audio: Some(handle),
            track_instruments,
            restart,
            ..
        } = &mut self.instruments
        else {
            return;
        };
        let wanted = handle.activation();
        for (slot, loaded) in track_instruments.iter_mut().enumerate() {
            let Some(loaded) = loaded else {
                continue;
            };
            if loaded.activation.is_none_or(|at| at == wanted) {
                continue;
            }
            let asked = handle
                .cmd_tx
                .push(PluginHostCommand::Return { track: slot })
                .is_ok();
            if asked {
                loaded.activation = None;
                restart
                    .get_or_insert_with(AudioRestart::new)
                    .ask(slot, Instant::now());
            }
        }
    }

    /// Per frame, after [`return_stale_voices`](Self::return_stale_voices):
    /// tells the `"audio-export"` thread whether a run's plugins are all in
    /// their offline mode, which it waits for before the run is rendered
    /// (`archive/490-offline-export.md` decision 6). They are once every plugin
    /// still loaded is in the mixer, offline: none out to be switched, none
    /// waiting to go back in.
    fn publish_plugins_offline(&self) {
        let InstrumentHost {
            audio: Some(handle),
            track_instruments,
            restart,
            ..
        } = &self.instruments
        else {
            return;
        };
        let wanted = handle.activation();
        let offline = wanted.mode == ProcessMode::Offline
            && restart.is_none()
            && track_instruments
                .iter()
                .flatten()
                .all(|loaded| loaded.activation == Some(wanted));
        handle.set_plugins_offline(offline);
    }

    /// The mixer handed back `slot`'s voice, to be reactivated: it joins
    /// the audio restart, which reactivates one per frame
    /// (`restart_next_instrument`). A plugin removed from the slot while its
    /// voice was out (`remove_slot_instrument`) is the earliest waiting for
    /// it (`take_pending_drop`), and the voice finishes its teardown
    /// instead, going first, as a voice always does before its instance.
    fn take_back_voice(&mut self, slot: usize, voice: Option<ReturnedVoice>) {
        if let Some(mut editor) = self.take_pending_drop(slot) {
            drop(voice);
            editor.deactivate();
            return;
        }
        let Some(Some(loaded)) = self.instruments.track_instruments.get(slot) else {
            warn!("plugin host: a voice came back for slot {slot}, with no plugin waiting for it");
            return;
        };
        if loaded.activation.is_some() {
            warn!(
                "plugin host: a voice came back for '{}', which wasn't waiting for one",
                loaded.entry.name
            );
            return;
        }
        self.instruments
            .restart
            .get_or_insert_with(AudioRestart::new)
            .arrive(slot, voice, Instant::now());
    }

    /// Per frame, from `logic`: reactivates the audio restart's next plugin
    /// for what is wanted now, editor, state and all, and holds its voice; a
    /// plugin that won't reactivate, or whose voice the mixer didn't have,
    /// is loaded again from its state (`reload_slot_instrument`). Once
    /// every plugin is ready they all go back in together
    /// (`finish_restart`). Asks for the frame that paints the panel's next
    /// step; a voice still on its way wakes the UI when it comes, and one
    /// that doesn't come wakes it after [`STALLED_AFTER`], to let the app go
    /// (`AudioRestart::holds_app`).
    pub(super) fn restart_next_instrument(&mut self, ctx: &egui::Context) {
        let Some(restart) = &mut self.instruments.restart else {
            return;
        };
        if restart.is_done() {
            self.finish_restart();
            return;
        }
        let Some((slot, voice)) = restart.pop_arrived() else {
            ctx.request_repaint_after(STALLED_AFTER);
            return;
        };
        let ready = self.reactivate_slot_instrument(slot, voice);
        let Some(restart) = &mut self.instruments.restart else {
            return;
        };
        if let Some(ready) = ready {
            restart.ready(slot, ready);
        }
        // The last one finishes in this frame, not the next.
        if restart.is_done() {
            self.finish_restart();
        } else {
            ctx.request_repaint();
        }
    }

    /// Reactivates the plugin in `slot` with the `voice` the mixer handed
    /// back, or, when there is none or the plugin won't reactivate, loads it
    /// again (`reload_slot_instrument`). Returns the voice to put back in,
    /// `None` if its track is left silent.
    fn reactivate_slot_instrument(
        &mut self,
        slot: usize,
        voice: Option<ReturnedVoice>,
    ) -> Option<ReadyVoice> {
        let (Some(handle), Some(Some(loaded))) = (
            self.instruments.audio.as_ref(),
            self.instruments.track_instruments.get_mut(slot),
        ) else {
            return None;
        };
        // The mixer had no voice in the slot (or lost it): what's left of
        // the plugin is its instance, so load it again.
        let Some(voice) = voice else {
            warn!(
                "plugin host: no voice came back for '{}'; loading it again",
                loaded.entry.name
            );
            return self.reload_slot_instrument(slot);
        };
        match handle.reactivate(voice, &mut *loaded.editor) {
            Ok(ready) => {
                let Activation { sample_rate, mode } = handle.activation();
                info!(
                    "plugin host: reactivated '{}' at {sample_rate} Hz, {mode:?}",
                    loaded.entry.name
                );
                Some(ready)
            }
            Err(e) => {
                warn!(
                    "plugin host: '{}' wouldn't reactivate ({e}); loading it again",
                    loaded.entry.name
                );
                self.reload_slot_instrument(slot)
            }
        }
    }

    /// Ends the audio restart: puts every voice it holds back in the mixer,
    /// in one frame, so the tracks come back together
    /// (`archive/480-audio-settings.md` decision 8). A voice activated for what is
    /// no longer wanted (the stream has left its rate since, the export has
    /// ended) goes in all the same, and is asked back for the next restart
    /// (`return_stale_voices`).
    fn finish_restart(&mut self) {
        let Some(restart) = self.instruments.restart.take() else {
            return;
        };
        let InstrumentHost {
            audio: Some(handle),
            track_instruments,
            ..
        } = &mut self.instruments
        else {
            return;
        };
        for (slot, ready) in restart.into_ready() {
            let Some(Some(loaded)) = track_instruments.get_mut(slot) else {
                continue;
            };
            match handle.insert_ready(slot, ready) {
                Ok(activation) => loaded.activation = Some(activation),
                Err(e) => error!(
                    "plugin host: couldn't put '{}' back: {e}",
                    loaded.entry.name
                ),
            }
        }
    }

    /// Loads the plugin in `slot` again from its live state, for what is
    /// wanted now, and returns its voice for the audio restart to put
    /// back in: the fallback for one that wouldn't reactivate in place
    /// (`archive/480-audio-settings.md` decision 8). Its voice is already out of the
    /// mixer. Its editor reopens if it was open. A plugin whose state can't
    /// be saved isn't loaded, rather than coming back at its default sound,
    /// and one that won't load either: its track is silent, and the footer
    /// says so.
    fn reload_slot_instrument(&mut self, slot: usize) -> Option<ReadyVoice> {
        let TrackInstrument {
            mut editor,
            entry,
            editor_was_open,
            ..
        } = self
            .instruments
            .track_instruments
            .get_mut(slot)
            .and_then(Option::take)?;
        let state = editor.save_state();
        editor.teardown_gui();
        editor.deactivate();
        drop(editor);
        if state.is_none() {
            warn!(
                "plugin host: '{}' couldn't save its state; not loading it again",
                entry.name
            );
        }
        let Some((entry, prepared)) = state.and_then(|state| {
            self.prepare_installed(
                slot,
                &entry.bundle_path,
                &entry.plugin_id,
                &entry.name,
                &state,
            )
        }) else {
            self.render.status = Some(StatusMessage::new(format!(
                "{} could not restart and is silent",
                entry.name
            )));
            self.sync_live_instrument_target();
            return None;
        };
        let (mut editor, ready) = prepared.into_ready();
        if editor_was_open {
            editor.set_title(self.slot_editor_title(slot, &entry.name));
            editor.show();
        }
        self.install_editor(slot, editor, entry, None);
        Some(ready)
    }

    /// Loads the plugin `plugin_id` in the bundle at `bundle_path` for
    /// `slot` from `state` without putting it in the mixer, if it is
    /// installed, with its catalog entry: a staged project's plugin, or one
    /// an audio restart loads again. `name` names it in the log when it
    /// isn't.
    fn prepare_installed(
        &mut self,
        slot: usize,
        bundle_path: &Path,
        plugin_id: &str,
        name: &str,
        state: &[u8],
    ) -> Option<(PluginCatalogEntry, PreparedInstrument)> {
        let Some(entry) = self
            .catalog_index_of(bundle_path, plugin_id)
            .and_then(|idx| self.plugin_catalog().get(idx).cloned())
        else {
            warn!("plugin host: '{name}' is not installed");
            return None;
        };
        let handle = self.instruments.audio.as_mut()?;
        match prepare_instrument(handle, slot, &entry, Some(state)) {
            Ok(prepared) => Some((entry, prepared)),
            Err(e) => {
                error!("plugin host: failed to load '{}': {e}", entry.name);
                None
            }
        }
    }

    /// Whether an audio restart holds the app now: its panel up, input
    /// dropped (`AudioRestart::holds_app`).
    pub(super) fn audio_restart_holds_app(&self) -> bool {
        self.instruments
            .restart
            .as_ref()
            .is_some_and(|restart| restart.holds_app(Instant::now()))
    }

    /// The audio restart holding the app, if one is, for the panel: its
    /// title, the plugin it names, the step ("3 of 8") and how much is
    /// done. While an audio export is on, the restart is the one switching
    /// its plugins to their offline mode, and the panel says so
    /// (`archive/490-offline-export.md` decision 6); the one switching them back,
    /// after it, is an audio restart like any other.
    pub(super) fn audio_restart(&self) -> Option<(&'static str, &str, (usize, usize), f32)> {
        if !self.audio_restart_holds_app() {
            return None;
        }
        let restart = self.instruments.restart.as_ref()?;
        let name = restart
            .next_slot()
            .and_then(|slot| self.slot_instrument(slot))
            .map_or("plugins", |loaded| loaded.entry.name.as_str());
        let title = if self.is_exporting_audio() {
            "Preparing export"
        } else {
            "Restarting audio"
        };
        Some((title, name, restart.step(), restart.fraction()))
    }

    /// The loaded plugin that can only render in real time, if there is
    /// one, by name: an audio export, which renders offline, is refused
    /// for it (`archive/490-offline-export.md` decision 7).
    pub(super) fn real_time_only_instrument(&self) -> Option<&str> {
        self.instruments
            .track_instruments
            .iter()
            .flatten()
            .find(|loaded| loaded.editor.needs_real_time())
            .map(|loaded| loaded.entry.name.as_str())
    }

    /// Puts a staged plugin into its slot: its voice to the mixer, its editor
    /// (closed) to the track.
    fn install_staged_instrument(&mut self, staged: StagedInstrument) {
        let StagedInstrument {
            slot,
            entry,
            prepared,
        } = staged;
        let Some(handle) = self.instruments.audio.as_mut() else {
            prepared.discard();
            return;
        };
        match prepared.insert(handle) {
            Ok((editor, activation)) => {
                self.install_editor(slot, editor, entry, Some(activation));
            }
            Err(e) => error!("plugin host: failed to load '{}': {e}", entry.name),
        }
    }

    /// A project read from disk with plugins on its tracks
    /// (`UiEvent::StageProject`): queues `specs` for `restore_next_instrument`
    /// to prepare, one per frame, under the `RestoringInstruments` overlay.
    /// The open project and its plugins stay as they are until the last one
    /// is ready and the sequencer applies the project.
    pub(super) fn stage_project(&mut self, name: String, specs: Vec<(usize, InstrumentRef)>) {
        // Only a project with plugins is staged; an empty queue would never
        // send `ApplyStagedProject`.
        debug_assert!(!specs.is_empty());
        if let Some(old) = self.instruments.staging.take() {
            old.discard();
        }
        self.instruments.staging = Some(ProjectStaging {
            name,
            restore: InstrumentRestore::new(specs),
            prepared: Vec::new(),
        });
        self.overlay = Some(Overlay::RestoringInstruments);
    }

    /// Per-frame, from `logic`: prepares the next plugin of a staged project
    /// and asks for the frame that paints the panel's next step. A plugin
    /// missing from the catalog while the background scan is still running
    /// waits for it, rather than reading as not installed. Once the last is
    /// ready it tells the sequencer to apply the project
    /// (`InputEvent::ApplyStagedProject`); its `ProjectLoaded` swaps the
    /// plugins in (`sync_instruments_to_tracks`).
    pub(super) fn restore_next_instrument(&mut self, ctx: &egui::Context) {
        if self
            .instruments
            .staging
            .as_ref()
            .is_none_or(|staging| staging.restore.is_done())
        {
            return;
        }
        if self.restore_waits_for_scan() {
            ctx.request_repaint_after(RESTORE_SCAN_POLL);
            return;
        }
        let next = self
            .instruments
            .staging
            .as_mut()
            .and_then(|staging| staging.restore.pop());
        if let Some((slot, want)) = next {
            self.prepare_staged_instrument(slot, &want);
        }
        if self
            .instruments
            .staging
            .as_ref()
            .is_some_and(|staging| staging.restore.is_done())
        {
            self.input_event_tx
                .send(InputEvent::ApplyStagedProject)
                .ok();
        }
        ctx.request_repaint();
    }

    /// Loads `want` for `slot` without putting it in the mixer, and keeps it
    /// with the staging. A plugin that isn't installed or fails to load is
    /// left out: the track stays silent, as with any load.
    fn prepare_staged_instrument(&mut self, slot: usize, want: &InstrumentRef) {
        let prepared = self.prepare_installed(
            slot,
            &want.bundle_path,
            &want.plugin_id,
            &want.display_name,
            &want.state,
        );
        if let (Some((entry, prepared)), Some(staging)) = (prepared, &mut self.instruments.staging)
        {
            staging.prepared.push(StagedInstrument {
                slot,
                entry,
                prepared,
            });
        }
    }

    /// The staged project's plugin restore, while one is loading — what the
    /// panel draws — and the project's name.
    pub(super) fn instrument_restore(&self) -> Option<(&InstrumentRestore, &str)> {
        self.instruments
            .staging
            .as_ref()
            .map(|staging| (&staging.restore, staging.name.as_str()))
    }

    /// Whether the restore's next plugin isn't in the catalog yet while the
    /// background scan is still running — the restore waits for it.
    pub(super) fn restore_waits_for_scan(&self) -> bool {
        self.instrument_restore()
            .and_then(|(restore, _)| restore.next())
            .is_some_and(|(_, want)| {
                self.catalog_index_of(&want.bundle_path, &want.plugin_id)
                    .is_none()
                    && self.plugin_catalog_scanning()
            })
    }
}
