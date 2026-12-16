//! Instantiating and activating one VST3 plugin: the COM dance from a class UID
//! to a processor ready to be handed a block.
//!
//! VST3 splits a plugin in two — an `IComponent`/`IAudioProcessor` that makes
//! sound and an `IEditController` that owns the UI and the parameter model —
//! and expects the host to create both, initialise both, and wire them to each
//! other. CLAP has no equivalent: `clack-host` hands back one instance already
//! split into a `!Send` handle and a `Send` processor. Here that split is ours
//! to make and ours to keep, which is the main reason this module exists.
//!
//! Runs entirely on the **eframe main thread**, which is not incidental: some
//! plugins' module initialisation demands it (see `180-vst3-host.md`), and the
//! `!Send` half must be created where it will live.

use std::collections::HashMap;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use log::{error, warn};
use vst3::Steinberg::Vst::{
    IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentTrait, IConnectionPoint,
    IConnectionPointTrait, IEditController, IEditControllerTrait, IHostApplication, IMidiMapping,
    ParamID, ParameterInfo, ProcessSetup, SpeakerArrangement,
};
use vst3::Steinberg::{IPluginFactory, TUID, int32, kResultOk};
use vst3::{ComPtr, Interface};

use crate::core::plugin_host::buffers::AudioIoLayout;
use crate::core::plugin_host::editor::ParameterInfo as KnobParameter;
use crate::core::plugin_host::voice::{Activation, ProcessMode};

use super::discovery::uid_from_hex;
use super::enums::{AUDIO, EVENT, INPUT, OFFLINE, OUTPUT, REALTIME, SAMPLE_32};
use super::events::MidiMap;
use super::guard;
use super::host::{ComponentHandler, HostObjects};
use super::module::cached_module;
use super::params::{ParamReceiver, bridge};
use super::state;
use super::voice::check_bus_capacity;

/// One instantiated, activated plugin, split into the halves that live on
/// different threads.
pub(super) struct LoadedPlugin {
    /// The `!Send` half: the component and its edit controller, plus the host
    /// objects they hold pointers to. Stays on the main thread.
    pub(super) main: MainThreadHalf,
    /// The `Send` half: the audio processor the voice calls `process` on.
    ///
    /// Note that `ComPtr` is unconditionally `Send` in these bindings, so the
    /// compiler will *not* stop this being used from the wrong thread — the
    /// split is upheld by construction (only this field leaves the main thread)
    /// rather than by the type system, which is why the two halves are separate
    /// structs and [`MainThreadHalf`] is explicitly `!Send`.
    pub(super) processor: ComPtr<IAudioProcessor>,
    /// The plugin's declared audio bus layout.
    pub(super) io: AudioIoLayout,
    /// The audio-thread end of the UI→processor parameter bridge. Only a
    /// dual-component plugin ever has anything to carry — see
    /// [`params`](super::params).
    pub(super) params: ParamReceiver,
    /// Which parameter each MIDI controller drives, queried once here because
    /// it needs the controller, which does not leave the main thread.
    pub(super) midi_map: MidiMap,
    /// How many samples of output the plugin may still produce after its last
    /// input — `getTailSamples`. `u32::MAX` (`kInfiniteTail`) means "assume it
    /// never stops". The voice needs it to know when idling is safe; see
    /// [`voice`](super::voice).
    pub(super) tail_samples: u32,
    /// What the processor was set up for ([`activate`]).
    pub(super) setup: Activation,
}

/// Everything about a loaded plugin that may only be touched on the eframe main
/// thread.
pub(super) struct MainThreadHalf {
    /// The plugin component. Deactivated and terminated on teardown.
    pub(super) component: ComPtr<IComponent>,
    /// The edit controller, when the plugin has one that could be obtained.
    /// `None` costs only the editor UI; the plugin still makes sound.
    pub(super) controller: Option<ComPtr<IEditController>>,
    /// Whether [`controller`](Self::controller) is the **same object** as
    /// [`component`](Self::component) — i.e. the plugin is single-component.
    ///
    /// This is not a curiosity: it changes what state handling is correct. On
    /// the same object, `IEditController::setState` *is* `IComponent::setState`,
    /// so treating the two halves independently applies the plugin's state
    /// twice. See [`super::state`].
    pub(super) controller_is_component: bool,
    /// The host objects handed to the plugin. Kept alive here because the
    /// plugin holds raw pointers to them for as long as it is initialised;
    /// the editor reaches the component handler through them to set a
    /// parameter.
    pub(super) host: HostObjects,
    /// Makes this half `!Send`, so it cannot accidentally be moved to the audio
    /// thread with the processor. VST3 gives no such guarantee itself.
    _not_send: PhantomData<*const ()>,
}

/// Instantiates `plugin_id` from `bundle_path`, wires it up and activates it.
/// `repaint` goes to its component handler, the UI wake for what the
/// plugin's editor turns.
///
/// Runs on the eframe main thread. Any failure is returned as `Err` and leaves
/// nothing loaded.
pub(super) fn load(
    bundle_path: &Path,
    plugin_id: &str,
    activation: Activation,
    max_frames: u32,
    saved_state: Option<&[u8]>,
    repaint: Arc<OnceLock<egui::Context>>,
) -> Result<LoadedPlugin, String> {
    let cid = uid_from_hex(plugin_id)
        .ok_or_else(|| format!("vst3: '{plugin_id}' is not a valid class id"))?;
    // The module must outlive every instance made from it, so this is the
    // *cached* entry point — the opposite policy from the catalog scan, which
    // unloads as soon as it has read the metadata. See `module.rs`.
    let module = cached_module(bundle_path)?;
    let (param_tx, param_rx) = bridge();
    let hosts = HostObjects::new(param_tx, repaint);

    // SAFETY: every call below is on a live COM object obtained from this
    // module's factory, in the order the VST3 lifecycle requires: create,
    // initialize, connect, configure buses, setupProcessing, setActive. Every
    // out-parameter is a local of the matching type, and every `tresult` is
    // checked before the value it wrote is used.
    unsafe {
        let component: ComPtr<IComponent> = create_instance(module.factory(), &cid)
            .map_err(|thrown| format!("vst3: '{plugin_id}': {thrown}"))?
            .ok_or_else(|| format!("vst3: could not create '{plugin_id}'"))?;

        let host_ptr = hosts
            .host
            .to_com_ptr::<IHostApplication>()
            .ok_or("vst3: host object does not expose IHostApplication")?;
        let initialized = guard::initialize(component.as_ptr().cast(), host_ptr.as_ptr().cast())
            .map_err(|thrown| format!("vst3: '{plugin_id}': {thrown}"))?;
        if initialized != kResultOk {
            return Err(format!("vst3: '{plugin_id}' failed to initialize"));
        }

        // From here on the component is initialised, so a failure must
        // terminate it (and the controller) before the last `release` (#59).

        let (controller, controller_is_component) =
            match obtain_controller(&component, module.factory(), &host_ptr) {
                Ok(pair) => pair,
                Err(e) => {
                    let failed_load = format!("'{plugin_id}' after a failed load");
                    terminate_halves(&component, None, false, &hosts.handler, &failed_load);
                    return Err(format!("vst3: '{plugin_id}': edit controller's {e}"));
                }
            };
        if let Some(controller) = &controller {
            connect(&component, controller);
            if let Some(handler) = hosts.handler.to_com_ptr() {
                controller.setComponentHandler(handler.as_ptr());
                hosts.handler.remember_controller(controller);
            }
        }

        let prepared = prepare(
            plugin_id,
            &component,
            controller.as_ref(),
            controller_is_component,
            saved_state,
            activation,
            max_frames,
        );
        let Prepared {
            processor,
            midi_map,
            io,
            tail_samples,
            setup,
        } = match prepared {
            Ok(prepared) => prepared,
            Err(e) => {
                let failed_load = format!("'{plugin_id}' after a failed load");
                terminate_halves(
                    &component,
                    controller.as_ref(),
                    controller_is_component,
                    &hosts.handler,
                    &failed_load,
                );
                return Err(e);
            }
        };

        Ok(LoadedPlugin {
            main: MainThreadHalf {
                component,
                controller,
                controller_is_component,
                host: hosts,
                _not_send: PhantomData,
            },
            processor,
            io,
            params: param_rx,
            midi_map,
            tail_samples,
            setup,
        })
    }
}

/// What [`prepare`] learns about a plugin, for its [`LoadedPlugin`].
struct Prepared {
    /// [`LoadedPlugin::processor`].
    processor: ComPtr<IAudioProcessor>,
    /// [`LoadedPlugin::midi_map`].
    midi_map: MidiMap,
    /// [`LoadedPlugin::io`].
    io: AudioIoLayout,
    /// [`LoadedPlugin::tail_samples`].
    tail_samples: u32,
    /// [`LoadedPlugin::setup`].
    setup: Activation,
}

/// The steps of a load that can fail once both halves are up and connected:
/// the audio processor, the saved preset, the buses, the processing setup and
/// activation. One `Err` for [`load`] to tear the plugin down on.
///
/// A throw in `setupProcessing` or `setActive(true)` leaves the plugin in no
/// known state, perhaps half-active: `load` terminates it all the same, with
/// no `setActive(false)`, rather than call again into a plugin that just
/// threw.
///
/// # Safety
///
/// Main thread; `component` initialised, never activated, and `controller`
/// (when given) initialised and connected to it.
unsafe fn prepare(
    plugin_id: &str,
    component: &ComPtr<IComponent>,
    controller: Option<&ComPtr<IEditController>>,
    controller_is_component: bool,
    saved_state: Option<&[u8]>,
    activation: Activation,
    max_frames: u32,
) -> Result<Prepared, String> {
    let processor = component
        .cast::<IAudioProcessor>()
        .ok_or_else(|| format!("vst3: '{plugin_id}' exposes no IAudioProcessor"))?;
    // SAFETY: the caller's contract.
    unsafe {
        // Before activation, and before the buses are configured, so a preset
        // that changes the plugin's own bus layout is honoured by the query
        // below rather than overwritten by it.
        if let Some(bytes) = saved_state.filter(|b| !b.is_empty()) {
            state::apply(component, controller, controller_is_component, bytes)
                .map_err(|thrown| format!("vst3: '{plugin_id}': {thrown}"))?;
        }

        // Needs the controller, so it happens here rather than in the voice.
        let midi_map = controller
            .and_then(|c| c.cast::<IMidiMapping>())
            .map(|mapping| MidiMap::query(&mapping))
            .unwrap_or_else(MidiMap::empty);

        let io = configure_buses(component, &processor);
        check_bus_capacity(&io).map_err(|e| format!("vst3: '{plugin_id}': {e}"))?;
        // Asked once: it is a property of this `setupProcessing`, not of any
        // particular block.
        let tail_samples = processor.getTailSamples();

        // Last, so a failure before it leaves the plugin inactive and the
        // teardown needs no `setActive(false)`.
        let setup = activate(component, &processor, activation, max_frames)
            .map_err(|e| format!("vst3: '{plugin_id}' {e}"))?;
        Ok(Prepared {
            processor,
            midi_map,
            io,
            tail_samples,
            setup,
        })
    }
}

/// `mode` as VST3's `ProcessModes`, for `ProcessSetup` and every block's
/// `ProcessData` alike: the two must agree.
pub(super) fn process_mode(mode: ProcessMode) -> int32 {
    match mode {
        ProcessMode::Realtime => REALTIME,
        ProcessMode::Offline => OFFLINE,
    }
}

/// Sets `processor` up for `activation` (its rate and mode) and blocks of up
/// to `max_frames`, activates `component` and starts it processing: the end
/// of a load, and of a [`reactivate`]. Returns the activation it was set up
/// for, whose mode every block's `ProcessData` must carry: `activation`, except
/// that a plugin refusing the offline setup is set up for real time
/// instead, and renders the export as it plays. Loading it again, as for a
/// refused rate, would only have it refuse again
/// (`archive/490-offline-export.md` § Phases, 3).
///
/// # Safety
///
/// `component` must be initialised and inactive, and `processor` the same
/// plugin seen as its audio processor, with no `process` call in flight.
unsafe fn activate(
    component: &ComPtr<IComponent>,
    processor: &ComPtr<IAudioProcessor>,
    activation: Activation,
    max_frames: u32,
) -> Result<Activation, String> {
    let Activation { sample_rate, mode } = activation;
    let set_up = |mode| {
        let mut setup = ProcessSetup {
            processMode: process_mode(mode),
            symbolicSampleSize: SAMPLE_32,
            maxSamplesPerBlock: max_frames as int32,
            sampleRate: sample_rate,
        };
        // SAFETY: the caller's contract; `setup` is a local of the right
        // type.
        unsafe { guard::setup_processing(processor.as_ptr(), &mut setup) }
            .map(|result| result == kResultOk)
    };
    let mode = if set_up(mode)? {
        mode
    } else if mode == ProcessMode::Offline && set_up(ProcessMode::Realtime)? {
        warn!("vst3: the plugin refused the offline setup; it renders in real-time mode");
        ProcessMode::Realtime
    } else {
        return Err(format!("rejected {sample_rate} Hz / {max_frames} frames"));
    };
    // SAFETY: the caller's contract.
    unsafe {
        if guard::set_active(component.as_ptr(), true)? != kResultOk {
            return Err("refused to activate".to_string());
        }
        // Left on for the plugin's lifetime rather than toggled with the
        // transport: Stev plays live notes while stopped, so a voice is
        // never truly idle in the sense `setProcessing(false)` describes.
        processor.setProcessing(1);
    }
    Ok(Activation { sample_rate, mode })
}

/// Activates `component` again for `activation`, in place: stop processing,
/// deactivate, `setupProcessing` with the new rate and mode, activate
/// (`archive/480-audio-settings.md` decision 8; `archive/490-offline-export.md` decision 6
/// for the mode, `kOffline` for an audio export's render). The instance, its controller and
/// its state are untouched. Returns the plugin's tail at the new rate
/// (`getTailSamples` counts samples) and the activation it was set up for
/// ([`activate`]). A plugin that refuses to deactivate
/// is left as it is, and one that refuses the new setup inactive.
///
/// # Safety
///
/// Main thread, `component` initialised and active, and its voice out of the
/// mixer, so no `process` call can be in flight.
pub(super) unsafe fn reactivate(
    component: &ComPtr<IComponent>,
    activation: Activation,
    max_frames: u32,
) -> Result<(u32, Activation), String> {
    let processor = component
        .cast::<IAudioProcessor>()
        .ok_or("exposes no IAudioProcessor")?;
    // SAFETY: the caller's contract, in the order the VST3 lifecycle wants a
    // processing setup changed: only while inactive.
    unsafe {
        processor.setProcessing(0);
        if guard::set_active(component.as_ptr(), false)? != kResultOk {
            return Err("refused to deactivate".to_string());
        }
        let setup = activate(component, &processor, activation, max_frames)?;
        Ok((processor.getTailSamples(), setup))
    }
}

/// Creates one instance of class `cid` from `factory`, cast to `I`: `None`
/// when the factory declines, `Err` when it throws ([`guard`]).
///
/// # Safety
///
/// `factory` must be a live plugin factory.
unsafe fn create_instance<I: Interface>(
    factory: &ComPtr<IPluginFactory>,
    cid: &TUID,
) -> Result<Option<ComPtr<I>>, String> {
    let mut obj: *mut c_void = std::ptr::null_mut();
    // SAFETY: the caller guarantees a live factory; `cid` and the interface id
    // are both borrowed for the duration of the call, and `obj` is a local the
    // factory writes an owned reference into.
    let result = unsafe {
        guard::create_instance(
            factory.as_ptr(),
            cid.as_ptr().cast(),
            I::IID.as_ptr().cast(),
            &mut obj as *mut *mut c_void,
        )
    }?;
    if result != kResultOk || obj.is_null() {
        return Ok(None);
    }
    // SAFETY: `createInstance` returns an already-`addRef`'d object, which is
    // exactly what `from_raw` adopts.
    Ok(unsafe { ComPtr::from_raw(obj.cast::<I>()) })
}

/// Gets the plugin's edit controller, and reports whether it turned out to be
/// the *same object* as the component.
///
/// The caller needs that second fact, not just the controller: single- and
/// dual-component plugins need different state handling, and this is the only
/// place the difference is observable.
///
/// A controller that can't be had costs only the editor, so the plugin loads
/// without one; a controller whose `createInstance` or `initialize` throws
/// fails the load (`Err`), since the plugin is in no known state after it.
///
/// # Safety
///
/// `component` must be an initialised component and `factory` its factory.
unsafe fn obtain_controller(
    component: &ComPtr<IComponent>,
    factory: &ComPtr<IPluginFactory>,
    host: &ComPtr<IHostApplication>,
) -> Result<(Option<ComPtr<IEditController>>, bool), String> {
    // Single-component: one object implements both interfaces.
    if let Some(controller) = component.cast::<IEditController>() {
        return Ok((Some(controller), true));
    }
    let mut cid: TUID = [0; 16];
    // SAFETY: the caller guarantees a live component; `cid` is a local of the
    // matching type for the out-parameter.
    if unsafe { component.getControllerClassId(&mut cid) } != kResultOk {
        return Ok((None, false));
    }
    // SAFETY: the caller guarantees a live factory.
    let Some(controller) = (unsafe { create_instance::<IEditController>(factory, &cid) })? else {
        return Ok((None, false));
    };
    // SAFETY: freshly created, not yet initialised — this is the required call.
    if unsafe { guard::initialize(controller.as_ptr().cast(), host.as_ptr().cast()) }? != kResultOk
    {
        return Ok((None, false));
    }
    Ok((Some(controller), false))
}

/// Wires the component and controller to each other, so the pair can exchange
/// the messages a split plugin relies on (a preset change reaching the UI, for
/// instance). Both directions, as the spec requires. A plugin that exposes no
/// connection points simply isn't wired.
///
/// # Safety
///
/// Both must be live, initialised objects.
unsafe fn connect(component: &ComPtr<IComponent>, controller: &ComPtr<IEditController>) {
    let (Some(from), Some(to)) = (
        component.cast::<IConnectionPoint>(),
        controller.cast::<IConnectionPoint>(),
    ) else {
        return;
    };
    // SAFETY: the caller guarantees both are live; each is handed the other's
    // pointer, which outlives the connection because both are held in the same
    // `MainThreadHalf`.
    unsafe {
        from.connect(to.as_ptr());
        to.connect(from.as_ptr());
    }
}

/// Unwires the component and controller from each other, the exact inverse of
/// [`connect`]. Both directions, and before either half is terminated.
///
/// # Safety
///
/// Both must still be live, initialised objects.
unsafe fn disconnect(component: &ComPtr<IComponent>, controller: &ComPtr<IEditController>) {
    let (Some(from), Some(to)) = (
        component.cast::<IConnectionPoint>(),
        controller.cast::<IConnectionPoint>(),
    ) else {
        return;
    };
    // SAFETY: the caller guarantees both are live; each is handed the other's
    // pointer, which is valid because both are still held by the caller.
    unsafe {
        from.disconnect(to.as_ptr());
        to.disconnect(from.as_ptr());
    }
}

/// The end of every teardown, a removal's and a failed load's alike: forget
/// the controller in `handler`, disconnect the two halves, terminate the
/// controller if it is an object of its own, then the component — the reverse
/// of `load` (`180` § Teardown order). Each `terminate` is guarded, and a
/// throw is logged under `label` while the teardown carries on: the plugin is
/// on its way out, and there is nothing left to fail.
///
/// # Safety
///
/// Main thread; `component` initialised and inactive (or in no known state
/// after a throw in its activation, [`prepare`]), `controller` (when
/// given) initialised and connected by [`connect`], or the component itself
/// when `controller_is_component`. Runs at most once per plugin.
pub(super) unsafe fn terminate_halves(
    component: &ComPtr<IComponent>,
    controller: Option<&ComPtr<IEditController>>,
    controller_is_component: bool,
    handler: &ComponentHandler,
    label: &str,
) {
    // Before the controller goes, as `remember_controller` requires.
    handler.forget_controller();
    let report = |result: Result<_, String>| {
        if let Err(thrown) = result {
            error!("vst3: {label}: teardown: {thrown}");
        }
    };
    // SAFETY: the caller's contract.
    unsafe {
        if let Some(controller) = controller {
            disconnect(component, controller);
            // A single-component plugin's controller is the component,
            // terminated once, below.
            if !controller_is_component {
                report(guard::terminate(controller.as_ptr().cast()));
            }
        }
        report(guard::terminate(component.as_ptr().cast()));
    }
}

/// Negotiates bus arrangements, activates every bus, and reports the resulting
/// channel layout.
///
/// Three things happen here that all matter:
///
/// - **Every audio bus is activated.** A bus the host never activates may be
///   left unallocated by the plugin, and `process` then writes through a null
///   channel pointer. This is the same crash the CLAP host hit with aux output
///   ports, arrived at from the other direction.
/// - **Every event input bus is activated**, or an instrument receives no notes
///   at all and is simply silent — with no error anywhere to explain it.
/// - **The layout is read back after negotiation, not assumed.**
///   `setBusArrangements` is a request; a plugin may decline it and keep its own
///   layout, so the buffers are sized from what `getBusInfo` reports afterwards.
///
/// # Safety
///
/// Both must belong to the same initialised, not-yet-activated plugin.
unsafe fn configure_buses(
    component: &ComPtr<IComponent>,
    processor: &ComPtr<IAudioProcessor>,
) -> AudioIoLayout {
    // SAFETY: the caller guarantees live objects; every index below is drawn
    // from the plugin's own reported bus count, and every out-parameter is a
    // local of the matching type.
    unsafe {
        let mut inputs = bus_arrangements(component, INPUT);
        let mut outputs = bus_arrangements(component, OUTPUT);
        processor.setBusArrangements(
            inputs.as_mut_ptr(),
            inputs.len() as int32,
            outputs.as_mut_ptr(),
            outputs.len() as int32,
        );

        for (media, dir) in [
            (AUDIO, INPUT),
            (AUDIO, OUTPUT),
            (EVENT, INPUT),
            (EVENT, OUTPUT),
        ] {
            for index in 0..component.getBusCount(media, dir) {
                component.activateBus(media, dir, index, 1);
            }
        }

        AudioIoLayout::new(
            channel_counts(component, INPUT),
            channel_counts(component, OUTPUT),
        )
    }
}

/// The speaker arrangement to request for each audio bus in `dir` — whatever
/// channel count the plugin already declares, expressed as a mask.
///
/// # Safety
///
/// `component` must be live.
unsafe fn bus_arrangements(component: &ComPtr<IComponent>, dir: int32) -> Vec<SpeakerArrangement> {
    // SAFETY: the caller guarantees a live component.
    unsafe { channel_counts(component, dir) }
        .into_iter()
        .map(speaker_arrangement)
        .collect()
}

/// Channel count of every audio bus in `dir`, in bus order.
///
/// # Safety
///
/// `component` must be live.
unsafe fn channel_counts(component: &ComPtr<IComponent>, dir: int32) -> Vec<u16> {
    // SAFETY: the caller guarantees a live component; indices come from its own
    // `getBusCount`, and `info` is a local of the matching type.
    unsafe {
        (0..component.getBusCount(AUDIO, dir))
            .map(|index| {
                let mut info = std::mem::zeroed();
                if component.getBusInfo(AUDIO, dir, index, &mut info) == kResultOk {
                    info.channelCount.clamp(0, i32::from(u16::MAX)) as u16
                } else {
                    0
                }
            })
            .collect()
    }
}

/// Every parameter's title and default, by id, with its index: the knob
/// panel's labels and ⌘-click resets, and the names of what a MIDI
/// controller drives in the log. Read at load, and again when the plugin
/// says its titles changed. Empty when the plugin has no edit controller.
pub(super) fn parameter_infos(
    controller: Option<&ComPtr<IEditController>>,
) -> HashMap<ParamID, (int32, KnobParameter)> {
    let Some(controller) = controller else {
        return HashMap::new();
    };
    // SAFETY: a live, initialised edit controller on the main thread.
    let count = unsafe { controller.getParameterCount() };
    (0..count)
        .filter_map(|index| {
            let (id, info) = parameter_at(controller, index)?;
            Some((id, (index, info)))
        })
        .collect()
}

/// The parameter at `index`: its id, title and default.
pub(super) fn parameter_at(
    controller: &ComPtr<IEditController>,
    index: int32,
) -> Option<(ParamID, KnobParameter)> {
    // SAFETY: a live, initialised edit controller on the main thread; `info`
    // is a local of the matching type, read only when the call succeeds.
    unsafe {
        let mut info: ParameterInfo = std::mem::zeroed();
        (controller.getParameterInfo(index, &mut info) == kResultOk).then(|| {
            (
                info.id,
                KnobParameter {
                    name: string128_text(&info.title),
                    default_value: info.defaultNormalizedValue.clamp(0.0, 1.0),
                    steps: u32::try_from(info.stepCount).unwrap_or(0),
                },
            )
        })
    }
}

/// The text of a VST3 `String128`: UTF-16 up to its first `NUL`.
fn string128_text(units: &[u16]) -> String {
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// The low `channels` bits set — VST3's speaker arrangement is a channel
/// bitmask, and mono/stereo are its first one and two bits (`kSpeakerL`,
/// `kSpeakerL | kSpeakerR`). Good enough for the instrument layouts Stev
/// hosts; a surround bus would want a real arrangement constant.
fn speaker_arrangement(channels: u16) -> SpeakerArrangement {
    if channels >= 64 {
        return SpeakerArrangement::MAX;
    }
    (1u64 << channels) - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        /// A fake component laid out as `IComponent`, every guarded method
        /// throwing when `throws`; `guard_test.cpp`.
        fn stev_test_fake_component(throws: bool) -> *mut IComponent;
        /// How many times the fake's `terminate` was called.
        fn stev_test_fake_terminated(component: *mut IComponent) -> int32;
        /// Frees a [`stev_test_fake_component`].
        fn stev_test_free_fake_component(component: *mut IComponent);
    }

    /// Runs [`terminate_halves`] on a fake component and, unless
    /// `controller_is_component`, a fake controller of its own, every method
    /// throwing when `throws`. Returns how many times each was terminated.
    fn terminate_fakes(controller_is_component: bool, throws: bool) -> (int32, int32) {
        let hosts = HostObjects::new(bridge().0, Arc::new(OnceLock::new()));
        // SAFETY: the fakes are made here, used only by `terminate_halves`
        // (whose `release` they ignore, and whose `IConnectionPoint` query
        // they refuse, so nothing is disconnected) and freed once, after the
        // `ComPtr`s that point at them are gone. The fake controller is laid
        // out as `IComponent`, whose `IPluginBase` part, the only part
        // `terminate_halves` calls, `IEditController` shares.
        unsafe {
            let component_raw = stev_test_fake_component(throws);
            let controller_raw = if controller_is_component {
                component_raw
            } else {
                stev_test_fake_component(throws)
            };
            {
                let component = ComPtr::from_raw(component_raw).expect("a fake");
                let controller =
                    ComPtr::from_raw(controller_raw.cast::<IEditController>()).expect("a fake");
                terminate_halves(
                    &component,
                    Some(&controller),
                    controller_is_component,
                    &hosts.handler,
                    "test",
                );
            }
            let counts = (
                stev_test_fake_terminated(component_raw),
                stev_test_fake_terminated(controller_raw),
            );
            stev_test_free_fake_component(component_raw);
            if !controller_is_component {
                stev_test_free_fake_component(controller_raw);
            }
            counts
        }
    }

    #[test]
    fn a_split_plugin_has_each_half_terminated_once() {
        assert_eq!(terminate_fakes(false, false), (1, 1));
    }

    #[test]
    fn a_single_component_plugin_is_terminated_once() {
        assert_eq!(terminate_fakes(true, false), (1, 1));
    }

    #[test]
    fn a_throw_from_the_controller_still_terminates_the_component() {
        assert_eq!(terminate_fakes(false, true), (1, 1));
    }

    #[test]
    fn a_string128_reads_up_to_its_terminator() {
        let mut units = [0xFFFFu16; 128];
        for (slot, c) in units.iter_mut().zip("Macro 1".encode_utf16()) {
            *slot = c;
        }
        units[7] = 0;
        assert_eq!(string128_text(&units), "Macro 1");
        // No terminator: the whole buffer, lossily.
        assert_eq!(string128_text(&[0x41; 3]), "AAA");
    }

    #[test]
    fn speaker_arrangements_are_channel_masks() {
        assert_eq!(speaker_arrangement(0), 0);
        // kSpeakerL
        assert_eq!(speaker_arrangement(1), 1);
        // kSpeakerL | kSpeakerR
        assert_eq!(speaker_arrangement(2), 3);
        assert_eq!(speaker_arrangement(6), 0b11_1111);
    }

    #[test]
    fn an_absurd_channel_count_cannot_overflow_the_shift() {
        // `1 << 64` is undefined behaviour in C and a panic in debug Rust; a
        // plugin reporting nonsense must not take the app with it.
        assert_eq!(speaker_arrangement(64), SpeakerArrangement::MAX);
        assert_eq!(speaker_arrangement(u16::MAX), SpeakerArrangement::MAX);
    }
}
