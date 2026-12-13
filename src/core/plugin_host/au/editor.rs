//! The main-thread half of a hosted AU: the instance's lifetime, its
//! editor window, and its parameters for the knob panel.
//!
//! An AUv2 editor is an `NSView` the plugin makes: `kAudioUnitProperty_CocoaUI`
//! names a bundle and a view-factory class in it, whose
//! `uiViewForAudioUnit:withSize:` returns the view. The view goes in the
//! same [`PluginWindow`] the other formats use, which keeps the window
//! around it as it resizes itself. Closing destroys the view, as in every
//! format.
//!
//! Parameter gestures from the plugin's own editor arrive through an
//! `AUEventListener` on the main run loop: the value changes and the
//! begin/end of each turn, and a preset change as a whole.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use egui::Pos2;
use log::{debug, error, warn};
use objc2::ffi::objc_msgSend;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::NSView;
use objc2_audio_toolbox::{
    AUListenerDispose, AUParameterListenerNotify, AUParameterListenerRef, AudioUnit,
    AudioUnitGetParameter, AudioUnitParameter, AudioUnitSetParameter, kAudioUnitProperty_ClassInfo,
    kAudioUnitProperty_CocoaUI, kAudioUnitProperty_PresentPreset, kAudioUnitScope_Global,
};
use objc2_core_foundation::{CFRetained, CFRunLoop, CFString, CFURL, kCFRunLoopCommonModes};
use objc2_foundation::{NSBundle, NSSize, NSString, NSURL};

use crate::core::audio::MAX_FRAMES;
use crate::core::plugin_host::editor::{InstrumentEditor, ParameterGesture, ParameterInfo};
use crate::core::plugin_host::param_range::ParamRange;
use crate::core::plugin_host::voice::{Activation, InstrumentVoice};
use crate::core::plugin_host::window::{PluginWindow, editor_level, editor_title};
use crate::core::time::monotonic_nanos;
use crate::models::knobs::ParamId;

use super::ffi::{
    AUEventListenerAddEventType, AUEventListenerCreate, AudioUnitEvent, EVENT_BEGIN_GESTURE,
    EVENT_END_GESTURE, EVENT_PROPERTY_CHANGE, EVENT_VALUE_CHANGE,
};
use super::guard;
use super::host_clock::HostClock;
use super::params::AuParam;
use super::unit::AuUnit;
use super::voice::AuVoice;

/// How often, at most, the listener reports one parameter's moves, in
/// seconds: often enough for a knob to follow a turn, and above zero so the
/// reports come on the main run loop rather than on whatever thread moved
/// it.
const NOTIFICATION_INTERVAL: f32 = 0.01;

/// What the listener's callback writes into: everything the plugin's editor
/// reported, for [`take_parameter_gestures`](InstrumentEditor::take_parameter_gestures).
struct Gestures {
    /// The unit, to read a parameter's value as a turn begins.
    unit: AuUnit,
    /// Every parameter's range, to normalize a reported value.
    ranges: HashMap<ParamId, ParamRange>,
    /// The reports since the last take, oldest first.
    queue: Mutex<Vec<ParameterGesture>>,
    /// Wakes the reactive UI, so the knob panel follows at once.
    repaint: Arc<OnceLock<egui::Context>>,
}

impl Gestures {
    /// Parameter `id`'s value in force, normalized.
    fn value(&self, id: ParamId) -> Option<f64> {
        let range = self.ranges.get(&id)?;
        read_parameter(self.unit, id).map(|plain| range.normalized(f64::from(plain)))
    }

    /// Records `gesture` and wakes the UI.
    fn push(&self, gesture: ParameterGesture) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(gesture);
        }
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
    }
}

/// The listener, and the [`Gestures`] its callback writes into.
struct Listener {
    /// The `AUEventListenerRef`.
    raw: AUParameterListenerRef,
    /// The callback's user data, alive until the listener is disposed.
    gestures: Box<Gestures>,
}

impl Listener {
    /// A listener for every parameter in `ranges` and for preset changes, on
    /// the main run loop. `None` when the unit's events can't be listened
    /// to: the knobs then don't follow its editor.
    fn new(gestures: Gestures) -> Option<Self> {
        let gestures = Box::new(gestures);
        let ref_con: *const Gestures = &*gestures;
        let run_loop = CFRunLoop::main()?;
        // SAFETY: the main run loop on the main thread; `ref_con` stays
        // alive in `gestures` until `AUListenerDispose`.
        let mut raw: AUParameterListenerRef = std::ptr::null_mut();
        let status = unsafe {
            AUEventListenerCreate(
                on_event,
                ref_con.cast_mut().cast(),
                &*run_loop,
                kCFRunLoopCommonModes.map_or(std::ptr::null(), |mode| mode as *const CFString),
                NOTIFICATION_INTERVAL,
                0.0,
                &mut raw,
            )
        };
        if status != 0 || raw.is_null() {
            warn!(
                "au: no parameter listener ({})",
                guard::describe_status(status)
            );
            return None;
        }
        let unit = gestures.unit.raw();
        let add = |event_type, id| {
            let event = AudioUnitEvent {
                event_type,
                argument: global(unit, id),
            };
            // SAFETY: the live listener; `event` is a local copied in.
            unsafe { AUEventListenerAddEventType(raw, std::ptr::null_mut(), &event) };
        };
        for &id in gestures.ranges.keys() {
            for event_type in [EVENT_VALUE_CHANGE, EVENT_BEGIN_GESTURE, EVENT_END_GESTURE] {
                add(event_type, id);
            }
        }
        for property in [
            kAudioUnitProperty_PresentPreset,
            kAudioUnitProperty_ClassInfo,
        ] {
            add(EVENT_PROPERTY_CHANGE, property);
        }
        Some(Self { raw, gestures })
    }

    /// Tells the unit's other listeners — its editor — that parameter `id`
    /// moved, leaving this one out: a move Stev made is never reported
    /// back as a gesture.
    fn notify(&self, id: ParamId) {
        let mut parameter = global(self.gestures.unit.raw(), id);
        // SAFETY: the live listener and unit; `parameter` is a local.
        unsafe {
            AUParameterListenerNotify(
                self.raw,
                std::ptr::null_mut(),
                NonNull::from(&mut parameter),
            );
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: the listener made in `new`, disposed once; its callbacks
        // stop before `gestures` is dropped after this.
        unsafe { AUListenerDispose(self.raw) };
    }
}

/// `AUEventListenerProc`: one report from the plugin, on the main run loop.
unsafe extern "C-unwind" fn on_event(
    ref_con: *mut c_void,
    _object: *mut c_void,
    event: *const AudioUnitEvent,
    _host_time: u64,
    value: f32,
) {
    // SAFETY: the listener hands back the user data it was given, alive
    // until it is disposed, and an event valid for the call.
    let (gestures, event) = unsafe { (&*ref_con.cast::<Gestures>(), &*event) };
    let id = event.argument.mParameterID;
    let gesture = match event.event_type {
        EVENT_VALUE_CHANGE => {
            let Some(range) = gestures.ranges.get(&id) else {
                return;
            };
            ParameterGesture::Move(id, range.normalized(f64::from(value)), monotonic_nanos())
        }
        EVENT_BEGIN_GESTURE => ParameterGesture::Begin(id, gestures.value(id), monotonic_nanos()),
        EVENT_END_GESTURE => ParameterGesture::End(id),
        EVENT_PROPERTY_CHANGE => ParameterGesture::ValuesChanged,
        _ => return,
    };
    gestures.push(gesture);
}

/// Parameter `id` in the global scope of `unit`.
fn global(unit: AudioUnit, id: ParamId) -> AudioUnitParameter {
    AudioUnitParameter {
        mAudioUnit: unit,
        mParameterID: id,
        mScope: kAudioUnitScope_Global,
        mElement: 0,
    }
}

/// Parameter `id`'s plain value in `unit`.
fn read_parameter(unit: AuUnit, id: ParamId) -> Option<f32> {
    let mut value = 0.0f32;
    // SAFETY: a live unit; `value` is a local.
    let status = unsafe {
        AudioUnitGetParameter(
            unit.raw(),
            id,
            kAudioUnitScope_Global,
            0,
            NonNull::from(&mut value),
        )
    };
    (status == 0).then_some(value)
}

/// One loaded AU's main-thread state.
pub(super) struct AuEditor {
    /// The instance, disposed by [`terminate`](Self::terminate).
    unit: AuUnit,
    /// The clock the unit's host callbacks read, kept alive as long as the
    /// unit (the voice's copy may go first).
    _clock: Arc<HostClock>,
    /// Window title — the plugin name plus its track number.
    title: String,
    /// The window, holding the plugin's view, while the editor is open.
    window: Option<PluginWindow>,
    /// Where the window's title bar was when it was last closed.
    window_top_left: Option<Pos2>,
    /// Every parameter's name and default, by ID.
    parameters: HashMap<ParamId, ParameterInfo>,
    /// Every parameter's range, by ID.
    ranges: HashMap<ParamId, ParamRange>,
    /// The listener for the plugin's own parameter moves.
    listener: Option<Listener>,
    /// Set once the unit is disposed, so `deactivate` and `Drop` don't do
    /// it twice.
    finished: bool,
}

impl AuEditor {
    /// The main-thread half of a freshly loaded `unit`, with its
    /// `parameters`. The view is not made until the first
    /// [`show`](InstrumentEditor::show).
    pub(super) fn new(
        unit: AuUnit,
        clock: Arc<HostClock>,
        plugin_name: &str,
        track: usize,
        params: HashMap<ParamId, AuParam>,
        repaint: Arc<OnceLock<egui::Context>>,
    ) -> Self {
        let ranges: HashMap<_, _> = params.iter().map(|(id, p)| (*id, p.range)).collect();
        let listener = Listener::new(Gestures {
            unit,
            ranges: ranges.clone(),
            queue: Mutex::new(Vec::new()),
            repaint,
        });
        Self {
            unit,
            _clock: clock,
            title: editor_title(plugin_name, track),
            window: None,
            window_top_left: None,
            parameters: params.into_iter().map(|(id, p)| (id, p.info)).collect(),
            ranges,
            listener,
            finished: false,
        }
    }

    /// Makes the plugin's view and puts it in a fresh window. Leaves the
    /// window `None` on any failure, so the instrument still plays without
    /// a UI.
    fn create(&mut self) {
        let Some(view) = cocoa_view(self.unit) else {
            warn!("au: {} has no editor view", self.title);
            return;
        };
        let size = view.frame().size;
        let Some(window) =
            PluginWindow::new(&self.title, size.width, size.height, self.window_top_left)
        else {
            warn!("au: could not create plugin window");
            return;
        };
        window.embed(view);
        debug!(
            "au: plugin editor created ({:.0}x{:.0})",
            size.width, size.height
        );
        self.window = Some(window);
    }

    /// Closes the editor, stops listening and disposes the unit. Idempotent,
    /// so `deactivate` and `Drop` can both call it. The voice is gone by
    /// then: the mixer has acked its drop.
    fn terminate(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.teardown_gui();
        self.listener = None;
        if let Err(error) = self.unit.dispose() {
            error!("au: {}: teardown: {error}", self.title);
        }
    }
}

impl InstrumentEditor for AuEditor {
    fn show(&mut self) {
        if self.window.is_none() && !self.finished {
            self.create();
        }
        if let Some(window) = &self.window {
            window.show();
        }
    }

    fn is_open(&self) -> bool {
        self.window.is_some()
    }

    fn teardown_gui(&mut self) {
        if let Some(window) = self.window.take() {
            self.window_top_left = Some(window.frame_top_left());
            // The view leaves the window before the window goes; the factory
            // made it for us, so dropping our reference releases it.
            window.unembed();
        }
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        if self.finished {
            return None;
        }
        self.unit.save_state()
    }

    fn deactivate(&mut self) {
        self.terminate();
    }

    /// Uninitialize, set up for `activation`, initialize again; the voice
    /// told its new rate, channels and tail. The unit's state is kept.
    fn reactivate(
        &mut self,
        voice: Box<dyn InstrumentVoice>,
        activation: Activation,
    ) -> Result<Box<dyn InstrumentVoice>, String> {
        let mut voice = voice
            .into_any()
            .downcast::<AuVoice>()
            .map_err(|_| "not an AU voice".to_string())?;
        if self.finished {
            return Err("already disposed".to_string());
        }
        self.unit.deactivate()?;
        let channels = self.unit.activate(activation, MAX_FRAMES as u32)?;
        let tail = self.unit.tail_samples(activation.sample_rate);
        voice.reactivated(activation, channels, MAX_FRAMES, tail);
        Ok(voice)
    }

    fn pump(&mut self, yield_to_main: bool) -> Option<Duration> {
        let window = self.window.as_ref()?;
        if window.take_closed() {
            self.teardown_gui();
            return None;
        }
        // The view resizes itself (an editor's zoom); the window follows it
        // on its own (`PluginWindow::embed`).
        window.set_level(editor_level(true, yield_to_main));
        None
    }

    fn has_parameters(&self) -> bool {
        !self.parameters.is_empty()
    }

    fn parameter_info(&self, id: ParamId) -> Option<&ParameterInfo> {
        self.parameters.get(&id)
    }

    fn parameter_value(&self, id: ParamId) -> Option<f64> {
        let range = self.ranges.get(&id)?;
        read_parameter(self.unit, id).map(|plain| range.normalized(f64::from(plain)))
    }

    /// Sets the parameter on the unit, which is the processor and the
    /// editor's model at once, then tells its editor, leaving the knobs'
    /// own listener out.
    fn set_parameter(&mut self, id: ParamId, value: f64) {
        let Some(range) = self.ranges.get(&id) else {
            return;
        };
        // SAFETY: the live unit.
        unsafe {
            AudioUnitSetParameter(
                self.unit.raw(),
                id,
                kAudioUnitScope_Global,
                0,
                range.plain(value) as f32,
                0,
            );
        }
        if let Some(listener) = &self.listener {
            listener.notify(id);
        }
    }

    /// The same as [`set_parameter`](Self::set_parameter): the scheduled
    /// move reached the sound already, and setting the value again here is
    /// what the editor reads.
    fn follow_parameter(&mut self, id: ParamId, value: f64) {
        self.set_parameter(id, value);
    }

    fn take_parameter_gestures(&mut self) -> Vec<ParameterGesture> {
        self.listener
            .as_ref()
            .and_then(|listener| listener.gestures.queue.lock().ok())
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default()
    }
}

impl Drop for AuEditor {
    fn drop(&mut self) {
        // Best effort, for paths that drop without deactivating (a project
        // switch, app exit), as for the other formats.
        self.terminate();
    }
}

/// `uiViewForAudioUnit:withSize:`, made through `objc_msgSend` itself: the
/// factory is the plugin's class, and its method's type encoding is the
/// plugin's too, which `msg_send!`'s debug check would compare with
/// `objc2`'s own names for the types.
type ViewFactoryFn =
    unsafe extern "C-unwind" fn(*mut AnyObject, Sel, AudioUnit, NSSize) -> *mut NSView;

/// The unit's own editor view, made by its Cocoa view factory, or `None` if
/// it has none or won't make one. Main thread only.
fn cocoa_view(unit: AuUnit) -> Option<Retained<NSView>> {
    MainThreadMarker::new()?;
    // `AudioUnitCocoaViewInfo`: a bundle URL, then one or more class names,
    // each retained for us.
    // SAFETY: a live unit on the main thread; the property is an array of
    // pointers.
    let items: Vec<usize> = unsafe {
        guard::get_property_array(
            unit.raw(),
            kAudioUnitProperty_CocoaUI,
            kAudioUnitScope_Global,
            0,
        )
    }
    .ok()?;
    let mut items = items
        .into_iter()
        .map(|item| NonNull::new(item as *mut c_void));
    // SAFETY: the unit handed the URL and names over retained;
    // `CFRetained` releases each.
    let url = unsafe { CFRetained::<CFURL>::from_raw(items.next()??.cast()) };
    let names: Vec<CFRetained<CFString>> = items
        .flatten()
        // SAFETY: as above.
        .map(|name| unsafe { CFRetained::<CFString>::from_raw(name.cast()) })
        .collect();
    // SAFETY: `CFURL` and `NSURL` are toll-free bridged.
    let url: &NSURL = unsafe { &*(&*url as *const CFURL).cast::<NSURL>() };
    let bundle = NSBundle::bundleWithURL(url)?;
    let class: &AnyClass = bundle.classNamed(&NSString::from_str(&names.first()?.to_string()))?;
    // SAFETY: the factory class answers `new` as every `NSObject` does.
    let factory: Retained<AnyObject> = unsafe { msg_send![class, new] };
    // SAFETY: `objc_msgSend` called as the factory's method; the factory
    // conforms to `AUCocoaUIBase`, whose method takes the unit and a size
    // and returns an autoreleased view. A zero size asks for its default.
    let view = unsafe {
        let send: ViewFactoryFn =
            std::mem::transmute(objc_msgSend as unsafe extern "C-unwind" fn());
        send(
            Retained::as_ptr(&factory).cast_mut(),
            sel!(uiViewForAudioUnit:withSize:),
            unit.raw(),
            NSSize::new(0.0, 0.0),
        )
    };
    // SAFETY: the view is autoreleased; this retains it for as long as the
    // window shows it.
    unsafe { Retained::retain(view) }
}
