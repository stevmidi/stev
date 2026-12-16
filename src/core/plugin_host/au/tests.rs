//! The AU host against a real plugin: Apple's `DLSMusicDevice`, a General
//! MIDI synth every Mac has, the CI runner included
//! (`680-audio-units.md` § Phase 1). Loaded, played, saved and restored,
//! reactivated, and torn down in the order the host uses.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::core::plugin_host::editor::InstrumentEditor;
use crate::core::plugin_host::transport::TransportState;
use crate::core::plugin_host::voice::{Activation, InstrumentVoice, ProcessMode};
use crate::core::sequencer::NoteSource;

use super::component::ComponentId;
use super::editor::AuEditor;
use super::load_component;
use super::voice::AuVoice;

/// Frames per block, as a small device buffer.
const FRAMES: usize = 512;

/// Apple's DLS synth.
fn dls() -> ComponentId {
    ComponentId {
        subtype: u32::from_be_bytes(*b"dls "),
        manufacturer: u32::from_be_bytes(*b"appl"),
    }
}

/// Holds the other tests here off the synth until the returned guard drops.
/// The app makes and disposes units on the main thread only; instances made
/// side by side on the test harness's threads segfaulted on the CI runner.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static SYNTH: Mutex<()> = Mutex::new(());
    // A failed test must not fail the rest with it.
    SYNTH.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The DLS synth loaded for `activation`, with `state`.
fn load(activation: Activation, state: Option<&[u8]>) -> (AuVoice, AuEditor) {
    load_component(
        dls(),
        "DLSMusicDevice",
        0,
        state,
        activation,
        Arc::new(OnceLock::new()),
    )
    .expect("DLSMusicDevice loads")
}

/// Tears a plugin down as the host does: the voice first, then the unit.
fn unload(voice: AuVoice, mut editor: AuEditor) {
    drop(voice);
    editor.deactivate();
}

/// Renders `blocks` blocks the way the mixer does and returns the loudest
/// sample of the main output.
fn render(voice: &mut AuVoice, blocks: usize, start: &mut u64) -> f32 {
    let transport = TransportState::for_test(500_000, 0).snapshot();
    let mut peak = 0.0f32;
    for _ in 0..blocks {
        voice.wake_on_request(FRAMES);
        if !voice.mix().sleeping {
            assert!(
                voice.render_block(FRAMES, *start, &transport),
                "a render failed"
            );
            for frame in 0..FRAMES {
                for channel in 0..2 {
                    peak = peak.max(voice.sample(channel, frame).abs());
                }
            }
        }
        voice.clear_events();
        *start += FRAMES as u64;
    }
    peak
}

/// Plays middle C for about a fifth of a second and returns the loudest
/// sample.
fn play_a_note(voice: &mut AuVoice) -> f32 {
    let mut start = 0;
    voice.queue_midi([0x90, 60, 110], NoteSource::Clip, 0);
    render(voice, 20, &mut start)
}

#[test]
fn a_note_sounds() {
    let _synth = one_at_a_time();
    let (mut voice, editor) = load(Activation::realtime(48_000.0), None);
    let peak = play_a_note(&mut voice);
    assert!(peak > 0.001, "silent: peak {peak}");
    unload(voice, editor);
}

#[test]
fn a_silent_voice_falls_asleep() {
    let _synth = one_at_a_time();
    let (mut voice, editor) = load(Activation::realtime(48_000.0), None);
    let mut start = 0;
    // About two seconds of nothing played: past the floor and the synth's tail.
    render(&mut voice, 200, &mut start);
    assert!(voice.mix().sleeping, "an idle AU should sleep");
    voice.queue_midi([0x90, 60, 100], NoteSource::Clip, 0);
    assert!(!voice.mix().sleeping, "a note wakes it");
    unload(voice, editor);
}

#[test]
fn the_state_saves_and_restores_a_parameter() {
    let _synth = one_at_a_time();
    let (voice, mut editor) = load(Activation::realtime(48_000.0), None);
    let id = *editor_parameter_ids(&editor)
        .first()
        .expect("DLS has parameters");
    editor.set_parameter(id, 0.25);
    let moved = editor.parameter_value(id).unwrap();
    let state = editor.save_state().expect("a state");
    assert!(state.starts_with(b"bplist00"), "a binary property list");
    unload(voice, editor);

    let (voice, editor) = load(Activation::realtime(48_000.0), Some(&state));
    let restored = editor.parameter_value(id).unwrap();
    assert!((restored - moved).abs() < 1e-3, "{restored} != {moved}");
    unload(voice, editor);
}

#[test]
fn following_a_played_move_leaves_the_sound_alone() {
    let _synth = one_at_a_time();
    // The scheduled move already set it on its sample; the UI's follow,
    // a frame late, must not put an older value over it.
    let (voice, mut editor) = load(Activation::realtime(48_000.0), None);
    let id = *editor_parameter_ids(&editor).first().unwrap();
    editor.set_parameter(id, 0.25);
    let set = editor.parameter_value(id).unwrap();
    editor.follow_parameter(id, 0.9);
    assert_eq!(editor.parameter_value(id), Some(set));
    unload(voice, editor);
}

#[test]
fn a_state_that_isnt_one_leaves_the_plugin_at_its_default() {
    let _synth = one_at_a_time();
    let (mut voice, editor) = load(Activation::realtime(48_000.0), Some(b"not a plist"));
    assert!(play_a_note(&mut voice) > 0.001);
    unload(voice, editor);
}

#[test]
fn a_reactivation_renders_at_the_new_rate_and_mode() {
    let _synth = one_at_a_time();
    let (voice, mut editor) = load(Activation::realtime(48_000.0), None);
    let offline = Activation {
        sample_rate: 44_100.0,
        mode: ProcessMode::Offline,
    };
    let voice = editor
        .reactivate(Box::new(voice), offline)
        .expect("reactivates");
    let mut voice = voice
        .into_any()
        .downcast::<AuVoice>()
        .map_err(|_| "not an AU voice")
        .unwrap();
    assert!(play_a_note(&mut voice) > 0.001);
    unload(*voice, editor);
}

#[test]
fn a_parameter_is_scheduled_without_failing_the_render() {
    let _synth = one_at_a_time();
    let (mut voice, editor) = load(Activation::realtime(48_000.0), None);
    let id = *editor_parameter_ids(&editor).first().unwrap();
    voice.queue_param(id, 0.5, 100);
    voice.queue_midi([0x90, 64, 100], NoteSource::Clip, 0);
    let mut start = 0;
    assert!(render(&mut voice, 4, &mut start) > 0.0);
    unload(voice, editor);
}

#[test]
fn every_parameter_has_a_name_and_a_default_in_range() {
    let _synth = one_at_a_time();
    let (voice, editor) = load(Activation::realtime(48_000.0), None);
    for id in editor_parameter_ids(&editor) {
        let info = editor.parameter_info(id).unwrap();
        assert!(!info.name.is_empty(), "parameter {id} has no name");
        assert!((0.0..=1.0).contains(&info.default_value), "{}", info.name);
    }
    unload(voice, editor);
}

#[test]
fn reading_the_parameters_again_keeps_every_one_and_its_value() {
    let _synth = one_at_a_time();
    let (voice, mut editor) = load(Activation::realtime(48_000.0), None);
    let ids = editor_parameter_ids(&editor);
    assert!(!ids.is_empty());
    let names = |editor: &AuEditor| -> Vec<String> {
        ids.iter()
            .map(|&id| editor.parameter_info(id).unwrap().name.clone())
            .collect()
    };
    let before = names(&editor);
    let value = editor.parameter_value(ids[0]);
    editor.reread_parameters();
    assert_eq!(editor_parameter_ids(&editor), ids);
    assert_eq!(names(&editor), before);
    assert_eq!(editor.parameter_value(ids[0]), value);
    unload(voice, editor);
}

/// The IDs of `editor`'s parameters, in order.
fn editor_parameter_ids(editor: &AuEditor) -> Vec<u32> {
    let mut ids: Vec<u32> = (0..64)
        .filter(|id| editor.parameter_info(*id).is_some())
        .collect();
    ids.sort();
    ids
}
