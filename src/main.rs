//! Wiring entrypoint: `setup_*` each subsystem, spawn every named thread (see
//! `000-architecture.md`), hand `eframe` the [`Display`](crate::view::display)
//! app. `native_options()` owns the window config.

#[cfg(unix)]
use std::env;
use std::sync::{Arc, OnceLock, atomic::Ordering};

use eframe::NativeOptions;
use egui::{Context, IconData, ViewportBuilder};
#[cfg(plugin_host)]
use log::error;
use log::warn;

#[cfg(unix)]
use crate::core::agent::{MCP_FLAG, run_mcp_server};
#[cfg(unix)]
use crate::core::threads::start_agent_bridge_thread;
use crate::core::{
    event_handlers::{RecoveryKeeper, Storage},
    keymap::Keymap,
    logging,
    project::{read_recovery_copy, recovery_path, take_recovery_lock},
    settings::{clamp_midi_out_offset_ms, load_settings},
    setup::{
        setup_clock, setup_display, setup_event_handlers, setup_metronome,
        setup_midi_input_forwarder, setup_sequencer, setup_shared_atomics, setup_shared_channels,
        setup_transport,
    },
    threads::{
        start_audio_engine, start_clock_thread, start_computer_keys_thread,
        start_midi_output_thread, start_midi_watcher_thread, start_sequencer_thread,
        start_storage_thread,
    },
};

#[cfg(target_os = "macos")]
use crate::core::midi::port::anchor_coremidi_to_main_thread;
#[cfg(target_os = "windows")]
use crate::core::plugin_host::attach_editor_owner;
#[cfg(plugin_host)]
use crate::core::plugin_host::{
    install_editor_keys, run_if_scan_child, start_plugin_catalog_scan, start_plugin_host,
};
#[cfg(target_os = "windows")]
use crate::core::thread_priority::request_fine_timer;

use crate::models::performance_lane::KeybedSize;
#[cfg(target_os = "macos")]
use crate::view::appkit::{install_open_documents_handler, wire_app_menu};
use crate::view::theme;
use crate::view::theme::fonts::font_definitions;

/// Pure data — `Clip`, `Event`, `Track`, `Region`, `PerformanceLane`,
/// `Selection`, `ControllerTracker`, `Knob`, `Markers`. No I/O.
mod models {
    pub mod clip;
    pub mod controllers;
    pub mod event;
    pub mod knobs;
    pub mod markers;
    pub mod performance_lane;
    pub mod pitch;
    pub mod region;
    pub mod selection;
    pub mod track;
}
/// Render-side clip snapshots, built by the engine and shipped in `UiEvent`s.
mod metadata {
    pub mod clip_metadata;
    pub mod clip_view;
}
/// The engine: threading, sequencer, transport, clock, audio, MIDI,
/// persistence, event routing.
mod core {
    pub mod agent;
    pub mod audio;
    pub mod clock;
    pub mod config;
    pub mod event_handlers;
    pub mod input_event;
    pub mod keymap;
    pub mod logging;
    pub mod metronome;
    pub mod midi;
    pub mod note_logger;
    pub mod paths;
    #[cfg(plugin_host)]
    pub mod plugin_host;
    pub mod project;
    pub mod sequencer;
    pub mod settings;
    pub mod setup;
    pub mod shared_atomics;
    pub mod shared_channels;
    pub mod thread_priority;
    pub mod threads;
    pub mod time;
    pub mod timer;
    #[cfg(test)]
    pub mod timing_probe;
    pub mod transport;
    pub mod update_check;
    pub mod view_state;
    pub mod xorshift;
}
/// The UI: the `Display` eframe app, input polling, the computer keyboard,
/// the colour theme, and (macOS) the AppKit glue for the main window.
mod view {
    #[cfg(target_os = "macos")]
    pub mod appkit;
    pub mod computer_keyboard;
    pub mod display;
    pub mod input_poller;
    pub mod theme;
}

/// Resizable desktop window, `2560×1440` default inner size, vsync-paced render
/// loop (`glow_options.vsync` — eframe's default, left as is). No fullscreen /
/// platform lock — see `030-ui-design.md`.
///
/// The empty icon tells eframe to leave the app icon alone. Without one it sets
/// egui's own at runtime, which replaces `Stev.icns` in the Dock.
fn native_options() -> NativeOptions {
    NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([2560.0, 1440.0]) // sensible desktop default
            .with_title("Stev")
            .with_icon(IconData::default()),
        ..Default::default()
    }
}

fn main() {
    // Must come first. Stev re-invokes its own binary to scan VST3 plugin
    // bundles out of process (some plugins' `bundleEntry` demands a main thread
    // of its own — see `180-vst3-host.md`), and this is where such a child
    // recognises itself, does its one job and exits. It returns immediately,
    // having done nothing, on an ordinary launch; putting anything before it
    // would have every scan child open an audio device, MIDI ports and a
    // window of its own.
    #[cfg(plugin_host)]
    run_if_scan_child();

    // `stev --mcp`, launched by an AI client: the MCP server, which only
    // talks to the running app over its socket, so it starts nothing — no
    // log, no window (`360-mcp-server.md`).
    #[cfg(unix)]
    if env::args().nth(1).as_deref() == Some(MCP_FLAG) {
        run_mcp_server();
        return;
    }

    // Before anything else can log or panic (`080-conventions.md` § Logging).
    logging::init();

    // Before the timing threads start: Windows' default 15.6 ms timer tick
    // would make `"midiout"` many milliseconds late (`260-porting.md`).
    #[cfg(target_os = "windows")]
    request_fine_timer();

    // Before any MIDI thread starts, or hot-plugged devices never show up —
    // see `anchor_coremidi_to_main_thread`. Held until `main` returns.
    #[cfg(target_os = "macos")]
    let _coremidi_anchor = anchor_coremidi_to_main_thread();

    // Before eframe runs: a `.stev` double-clicked in Finder that launches
    // Stev is handed over during the launch (`view::appkit`).
    #[cfg(target_os = "macos")]
    install_open_documents_handler();

    // Filled in once `eframe::run_native` hands over the real context below —
    // lets background threads wake the reactive UI (see `EventHandlers::request_repaint`).
    let repaint_ctx: Arc<OnceLock<Context>> = Arc::new(OnceLock::new());
    let shared_atomics = setup_shared_atomics(repaint_ctx.clone());
    let shared_channels = setup_shared_channels();
    let settings = load_settings();
    theme::set_active_theme(settings.theme_index);

    let midi_input_forwarder = Arc::new(setup_midi_input_forwarder(
        shared_channels.midi_in_tx,
        shared_channels.midi_out_tx.clone(),
        shared_channels.note_logger_command_tx.clone(),
        shared_channels.live_instrument_midi_tx,
        &shared_atomics,
    ));
    // Publish the persisted MIDI-output offset before the `"midiout"` thread
    // starts reading it. See `160-midi-out-offset.md`.
    let midi_out_offset_ms = clamp_midi_out_offset_ms(settings.midi_out_offset_ms);
    shared_atomics
        .midi_out_offset_ms
        .store(midi_out_offset_ms, Ordering::Relaxed);

    let clock = setup_clock(shared_channels.clock_command_rx, &shared_atomics);

    let transport = setup_transport(
        shared_channels.transport_event_tx,
        shared_channels.clock_command_tx.clone(),
        &shared_atomics,
    );

    let metronome = setup_metronome(shared_channels.metronome_click_tx, &shared_atomics);

    let sequencer = setup_sequencer(
        shared_channels.midi_out_tx.clone(),
        shared_channels.clip_instrument_midi_tx,
        shared_channels.export_mark_tx,
        &shared_atomics,
    );
    // The keybed size from settings, before the lane can be selected
    // (`570-lane-octave-buttons.md` § 1).
    sequencer.set_keybed_size(KeybedSize::from_keys(settings.keybed_keys));

    let event_handlers = Arc::new(setup_event_handlers(
        shared_channels.ui_event_tx.clone(),
        shared_channels.transport_command_tx.clone(),
        shared_channels.sequencer_command_tx.clone(),
        shared_channels.note_logger_command_tx.clone(),
        shared_channels.audio_export_job_tx,
        &shared_atomics,
        repaint_ctx.clone(),
    ));

    let mut display = setup_display(
        event_handlers.clone(),
        shared_channels.input_event_rx,
        shared_channels.input_event_tx.clone(),
        shared_channels.ui_event_rx,
        &shared_atomics,
        shared_channels.midi_in_reconnect_tx.clone(),
        shared_channels.midi_out_reconnect_tx.clone(),
        shared_channels.computer_keys_tx.clone(),
        settings.midi_in_port.clone(),
        settings.midi_out_port.clone(),
        settings.last_project_folder.clone(),
        midi_out_offset_ms,
        settings.browser_width,
        Keymap::from_overrides(&settings.keymap),
    );

    // The unified audio engine: one cpal output stream, seeded with the
    // built-in metronome click. On macOS the plugin host mixer is added below as a
    // second source.
    let audio_prefs = settings.audio_prefs();
    #[cfg_attr(not(plugin_host), allow(unused_mut))]
    let mut audio_engine = start_audio_engine(
        shared_channels.metronome_click_rx,
        audio_prefs.clone(),
        shared_channels.ui_event_tx.clone(),
        repaint_ctx.clone(),
    );
    display.attach_audio_engine(&audio_engine, audio_prefs);
    display.attach_agent_bridge(shared_channels.agent_bridge_tx, settings.agent_bridge);

    // macOS instrument plugin host: hand the mixer to the running engine. Plugins
    // are loaded per-track later, from the browser panel (see
    // `Display::load_slot_instrument`). Any failure disables the whole feature
    // and drops the MIDI receivers so sends fail fast.
    #[cfg(plugin_host)]
    let mut plugin_host_started = false;
    #[cfg(plugin_host)]
    match start_plugin_host(
        &mut audio_engine,
        shared_channels.clip_instrument_midi_rx,
        shared_channels.live_instrument_midi_rx,
        shared_channels.export_mark_rx,
        shared_channels.audio_export_job_rx,
        shared_channels.export_step_tx,
        shared_channels.sequencer_command_tx.clone(),
        &shared_atomics,
        repaint_ctx.clone(),
    ) {
        Ok(handle) => {
            display.attach_instrument_audio(handle, shared_atomics.live_instrument_target.clone());
            // The catalog scan is deliberately *not* started here — see
            // the eframe creation closure below.
            plugin_host_started = true;
        }
        Err(e) => error!("plugin host disabled: {e}"),
    }
    // No plugin host off macOS — drop the consumers so the taps fail fast
    // (fill the ring, then every push fails) instead of running forever
    // unread.
    #[cfg(not(plugin_host))]
    {
        drop(shared_channels.clip_instrument_midi_rx);
        drop(shared_channels.live_instrument_midi_rx);
        drop(shared_channels.export_mark_rx);
        drop(shared_channels.audio_export_job_rx);
        drop(shared_channels.export_step_tx);
    }

    start_clock_thread(clock, shared_channels.tick_tx);

    start_midi_output_thread(
        shared_channels.midi_out_rx,
        shared_channels.midi_out_tx,
        shared_channels.note_logger_command_rx,
        shared_channels.midi_out_connection_rx,
        shared_atomics.midi_out_offset_ms.clone(),
    );

    // Here on the app's own startup path, so a `stev --mcp` never takes the
    // lock (`archive/410-crash-recovery.md` decision 16). Without it this instance
    // keeps no copy, but still saves through the `"storage"` thread.
    let write_failed = shared_atomics.recovery_write_failed.clone();
    let lock = take_recovery_lock();
    // With the lock held, a copy here means a crash. The offer has to be up by
    // the first frame (`archive/410-crash-recovery.md` decision 9); a copy that won't
    // load stays for the next clean quit to delete (decision 15), but for one
    // a newer Stev wrote, which is kept under another name
    // (`620-stable-project-file.md` decision 6).
    let offer = lock.as_ref().and_then(|_| {
        read_recovery_copy(&recovery_path()).unwrap_or_else(|e| {
            warn!("Could not read the recovery copy: {e}");
            event_handlers.send_notice_ui_event("RECOVERY", e.to_string());
            None
        })
    });
    if let Some(copy) = &offer {
        display.offer_recovery(copy.name().map(str::to_owned));
    }
    let storage_jobs = shared_channels.storage_job_tx;
    let copy_jobs = lock.as_ref().map(|_| storage_jobs.clone());
    let worker = start_storage_thread(
        lock,
        recovery_path(),
        shared_channels.storage_job_rx,
        write_failed.clone(),
        shared_channels.sequencer_command_tx.clone(),
    );
    let recovery = RecoveryKeeper::new(copy_jobs, write_failed, offer);
    let storage = Storage::new(storage_jobs, Some(worker));

    start_sequencer_thread(
        sequencer,
        transport,
        metronome,
        event_handlers.clone(),
        shared_channels.tick_rx,
        shared_channels.midi_in_rx,
        shared_channels.transport_event_rx,
        shared_channels.sequencer_command_rx,
        shared_channels.transport_command_rx,
        shared_channels.export_step_rx,
        recovery,
        storage,
    );

    // The app's end of the MCP server; it holds the socket only while
    // *Allow AI agents* is on (`360-mcp-server.md`).
    #[cfg(unix)]
    start_agent_bridge_thread(
        settings.agent_bridge,
        shared_channels.agent_bridge_rx,
        shared_channels.sequencer_command_tx.clone(),
    );
    #[cfg(not(unix))]
    drop(shared_channels.agent_bridge_rx);

    start_computer_keys_thread(
        midi_input_forwarder.clone(),
        shared_channels.computer_keys_rx,
    );

    start_midi_watcher_thread(
        settings.midi_in_port,
        settings.midi_out_port,
        midi_input_forwarder,
        shared_channels.midi_in_reconnect_rx,
        shared_channels.midi_out_reconnect_rx,
        shared_channels.midi_out_connection_tx,
        shared_channels.ui_event_tx,
        repaint_ctx.clone(),
    );

    eframe::run_native(
        "Stev",
        native_options(),
        Box::new(move |cc| {
            let mut display = display;
            repaint_ctx.set(cc.egui_ctx.clone()).ok();
            cc.egui_ctx.set_fonts(font_definitions());
            // Before the first frame, whose fonts begin with the theme's text curve.
            theme::pin_egui_theme(&cc.egui_ctx);
            display.attach_drag_pointer(cc);
            // eframe's GL context is current here; kept so each frame can
            // take it back from plugin code that switched to its own
            // (`view::appkit::MainGlContext`).
            #[cfg(target_os = "macos")]
            display.attach_main_gl_context();
            // Must run after AppKit/NSApplication is up, which this creation
            // closure guarantees — installing it any earlier is unsafe. See
            // `core::plugin_host::editor_keys`.
            #[cfg(plugin_host)]
            install_editor_keys(repaint_ctx.clone());
            // Plugin editor windows are owned by eframe's, which keeps them
            // above it (`core::plugin_host::window`).
            #[cfg(target_os = "windows")]
            attach_editor_owner(cc);
            // ⌘Q closes the window rather than terminating, so quitting goes
            // through the unsaved-changes check, and About opens the About
            // tab (`view::appkit`).
            #[cfg(target_os = "macos")]
            wire_app_menu(cc);
            // The plugin catalog scan starts here, for the same reason, and it
            // is not optional: a VST3 `bundleEntry` starts the plugin's real
            // runtime, and plenty of those touch AppKit (`NSApplication`,
            // class registration, `NSBundle`) from whatever thread called
            // them. Spawning the scan before `run_native` therefore races
            // winit's own `NSApplication` creation on the main thread, and the
            // app hangs on launch with no window and no crash. A CLAP `init()`
            // is a light entry-point registration and never provoked this,
            // which is why the scan used to start earlier. See
            // `180-vst3-host.md`.
            #[cfg(plugin_host)]
            if plugin_host_started {
                display.attach_plugin_catalog_rx(start_plugin_catalog_scan());
            }
            Ok(Box::new(display))
        }),
    )
    .unwrap();
    // Fallback only: `App::on_exit` normally ends the process itself. Dropping
    // `main`'s locals would drop the plugin voices left to leak on purpose.
    #[cfg(plugin_host)]
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_leaves_the_bundles_app_icon_alone() {
        // eframe sets egui's own icon at runtime unless the icon is empty,
        // which replaced `Stev.icns` in the Dock.
        let icon = native_options().viewport.icon;
        assert_eq!(icon.as_deref(), Some(&IconData::default()));
    }
}
