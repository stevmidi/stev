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

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use egui::Pos2;
use log::{debug, error, warn};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::NSView;
use objc2_audio_toolbox::{
    AUListenerDispose, AUParameterListenerRef, AudioUnit, AudioUnitParameter,
    kAudioUnitProperty_ClassInfo, kAudioUnitProperty_CocoaUI, kAudioUnitProperty_ParameterInfo,
    kAudioUnitProperty_ParameterList, kAudioUnitProperty_PresentPreset, kAudioUnitScope_Global,
};
use objc2_core_foundation::{CFRetained, CFRunLoop, CFString, CFURL, kCFRunLoopCommonModes};
use objc2_foundation::{NSBundle, NSString, NSURL};

use crate::core::audio::MAX_FRAMES;
use crate::core::plugin_host::editor::{InstrumentEditor, ParameterGesture, ParameterInfo};
use crate::core::plugin_host::param_range::ParamRange;
use crate::core::plugin_host::voice::{Activation, InstrumentVoice};
use crate::core::plugin_host::window::{FALLBACK_SIZE, PluginWindow, editor_level, editor_title};
use crate::core::time::monotonic_nanos;
use crate::models::knobs::ParamId;

use super::ffi::{
    AUEventListenerAddEventType, AUEventListenerCreate, AudioUnitEvent, EVENT_BEGIN_GESTURE,
    EVENT_END_GESTURE, EVENT_PROPERTY_CHANGE, EVENT_VALUE_CHANGE,
};
use super::guard;
use super::host_clock::HostClock;
use super::params::{self, AuParam};
use super::unit::AuUnit;
use super::voice::AuVoice;

/// How often, at most, the listener reports one parameter's moves, in
/// seconds: often enough for a knob to follow a turn, and above zero so the
/// reports come on the main run loop rather than on whatever thread moved
/// it.
const NOTIFICATION_INTERVAL: f32 = 0.01;

/// The unit's parameters as the knobs see them, shared by the editor and
/// its listener's callback, which writes what the plugin's editor reported
/// for [`take_parameter_gestures`](InstrumentEditor::take_parameter_gestures).
struct Params {
    /// The unit, to read a parameter's value.
    unit: AuUnit,
    /// Every parameter's range, to normalize a value; replaced when the
    /// editor reads the list again.
    ranges: RefCell<HashMap<ParamId, ParamRange>>,
    /// Set when the parameter list may have changed: the unit said so, or
    /// a turn began (a plugin may rename a parameter without saying so, as
    /// Omnisphere names its host-automation slots). The editor reads the
    /// list again on its next take.
    stale: Cell<bool>,
    /// The reports since the last take, oldest first.
    queue: Mutex<Vec<ParameterGesture>>,
    /// Wakes the reactive UI, so the knob panel follows at once.
    repaint: Arc<OnceLock<egui::Context>>,
}

impl Params {
    /// Parameter `id`'s value in force, normalized.
    fn value(&self, id: ParamId) -> Option<f64> {
        let range = self.range(id)?;
        read_parameter(self.unit, id).map(|plain| range.normalized(f64::from(plain)))
    }

    /// Parameter `id`'s range.
    fn range(&self, id: ParamId) -> Option<ParamRange> {
        self.ranges.borrow().get(&id).copied()
    }

    /// Records `gesture` and wakes the UI.
    fn push(&self, gesture: ParameterGesture) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(gesture);
        }
        self.wake();
    }

    /// Marks the parameter list to be read again and wakes the UI.
    fn mark_stale(&self) {
        self.stale.set(true);
        self.wake();
    }

    /// Wakes the reactive UI.
    fn wake(&self) {
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
    }
}

/// The listener, and the [`Params`] its callback writes into.
struct Listener {
    /// The `AUEventListenerRef`.
    raw: AUParameterListenerRef,
    /// The callback's user data, alive until the listener is disposed.
    params: Rc<Params>,
}

impl Listener {
    /// A listener for every parameter in `params`, for preset changes and
    /// for changes to the parameter list, on the main run loop. `None` when the unit's events can't be listened
    /// to: the knobs then don't follow its editor.
    fn new(params: &Rc<Params>) -> Option<Self> {
        let params = Rc::clone(params);
        let ref_con = Rc::as_ptr(&params);
        let run_loop = CFRunLoop::main()?;
        // SAFETY: the main run loop on the main thread; `ref_con` stays
        // alive in `params` until `AUListenerDispose`.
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
        let listener = Self { raw, params };
        let ids: Vec<ParamId> = listener.params.ranges.borrow().keys().copied().collect();
        for id in ids {
            listener.listen_to(id);
        }
        for property in [
            kAudioUnitProperty_PresentPreset,
            kAudioUnitProperty_ClassInfo,
            kAudioUnitProperty_ParameterList,
            kAudioUnitProperty_ParameterInfo,
        ] {
            listener.add(EVENT_PROPERTY_CHANGE, property);
        }
        Some(listener)
    }

    /// Listens to parameter `id`'s moves and the begin and end of its turns.
    fn listen_to(&self, id: ParamId) {
        for event_type in [EVENT_VALUE_CHANGE, EVENT_BEGIN_GESTURE, EVENT_END_GESTURE] {
            self.add(event_type, id);
        }
    }

    /// Listens to events of `event_type` about `id`, a parameter or a
    /// property.
    fn add(&self, event_type: u32, id: u32) {
        let event = AudioUnitEvent {
            event_type,
            argument: global(self.params.unit.raw(), id),
        };
        // SAFETY: the live listener; `event` is a local copied in.
        unsafe { AUEventListenerAddEventType(self.raw, std::ptr::null_mut(), &event) };
    }

    /// Tells the unit's other listeners — its editor — that parameter `id`
    /// moved, leaving this one out: a move Stev made is never reported
    /// back as a gesture.
    fn notify(&self, id: ParamId) {
        let parameter = global(self.params.unit.raw(), id);
        // SAFETY: the live listener and unit, on the main thread.
        if let Err(error) = unsafe { guard::notify(self.raw, &parameter) } {
            warn!("au: parameter {id}: {error}");
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: the listener made in `new`, disposed once; its callbacks
        // stop before `params` is dropped after this.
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
    let (params, event) = unsafe { (&*ref_con.cast::<Params>(), &*event) };
    let id = event.argument.mParameterID;
    let gesture = match event.event_type {
        EVENT_VALUE_CHANGE => {
            let Some(range) = params.range(id) else {
                return;
            };
            ParameterGesture::Move(id, range.normalized(f64::from(value)), monotonic_nanos())
        }
        EVENT_BEGIN_GESTURE => {
            params.stale.set(true);
            ParameterGesture::Begin(id, params.value(id), monotonic_nanos())
        }
        EVENT_END_GESTURE => ParameterGesture::End(id),
        // The list changing is no change to the sound or the project: only
        // read again.
        EVENT_PROPERTY_CHANGE
            if id == kAudioUnitProperty_ParameterList || id == kAudioUnitProperty_ParameterInfo =>
        {
            params.mark_stale();
            return;
        }
        EVENT_PROPERTY_CHANGE => ParameterGesture::ValuesChanged,
        _ => return,
    };
    params.push(gesture);
}

/// `params` split into what the knob panel shows and the ranges.
fn split(
    params: HashMap<ParamId, AuParam>,
) -> (
    HashMap<ParamId, ParameterInfo>,
    HashMap<ParamId, ParamRange>,
) {
    params
        .into_iter()
        .map(|(id, p)| ((id, p.info), (id, p.range)))
        .unzip()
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

/// Parameter `id`'s plain value in `unit`. Read for the knobs every frame,
/// so a failure is logged at debug only.
fn read_parameter(unit: AuUnit, id: ParamId) -> Option<f32> {
    // SAFETY: a live unit, on the main thread.
    unsafe { guard::get_parameter(unit.raw(), id) }
        .inspect_err(|error| debug!("au: parameter {id}: {error}"))
        .ok()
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
    /// Every parameter's range and the gestures reported, shared with the
    /// listener.
    params: Rc<Params>,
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
        let (parameters, ranges) = split(params);
        let params = Rc::new(Params {
            unit,
            ranges: RefCell::new(ranges),
            stale: Cell::new(false),
            queue: Mutex::new(Vec::new()),
            repaint,
        });
        let listener = Listener::new(&params);
        Self {
            unit,
            _clock: clock,
            title: editor_title(plugin_name, track),
            window: None,
            window_top_left: None,
            parameters,
            params,
            listener,
            finished: false,
        }
    }

    /// Reads the unit's parameters again: their names and ranges, and
    /// listens to any new one. The voice keeps the ranges it was loaded
    /// with, so a parameter new since then isn't played from a clip until
    /// the plugin is loaded again.
    pub(super) fn reread_parameters(&mut self) {
        let (parameters, ranges) = split(params::read(self.unit));
        if let Some(listener) = &self.listener {
            let new: Vec<ParamId> = {
                let known = self.params.ranges.borrow();
                ranges
                    .keys()
                    .filter(|id| !known.contains_key(id))
                    .copied()
                    .collect()
            };
            for id in new {
                listener.listen_to(id);
            }
        }
        debug!(
            "au: {}: read {} parameters again",
            self.title,
            parameters.len()
        );
        self.parameters = parameters;
        *self.params.ranges.borrow_mut() = ranges;
    }

    /// Makes the plugin's view and puts it in a fresh window. Leaves the
    /// window `None` on any failure, so the instrument still plays without
    /// a UI.
    fn create(&mut self) {
        let Some(view) = cocoa_view(self.unit) else {
            warn!("au: {} has no editor view", self.title);
            return;
        };
        // A view laid out later may come back with no size yet: the window
        // then opens at the fallback, and fits the view once it has one.
        let mut size = view.frame().size;
        if size.width < 1.0 || size.height < 1.0 {
            (size.width, size.height) = FALLBACK_SIZE;
            view.setFrameSize(size);
        }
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
        voice.reactivated(activation, channels, tail);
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
        self.params.value(id)
    }

    /// Sets the parameter on the unit, which is the processor and the
    /// editor's model at once, then tells its editor, leaving the knobs'
    /// own listener out.
    fn set_parameter(&mut self, id: ParamId, value: f64) {
        let Some(range) = self.params.range(id) else {
            return;
        };
        // SAFETY: the live unit, on the main thread.
        if let Err(error) =
            unsafe { guard::set_parameter(self.unit.raw(), id, range.plain(value) as f32) }
        {
            warn!("au: parameter {id}: {error}");
        }
        self.follow_parameter(id, value);
    }

    /// Tells the plugin's editor the parameter moved. The scheduled move
    /// already set it on the unit, on its sample: setting it here too would
    /// put a frame-old value over a newer one.
    fn follow_parameter(&mut self, id: ParamId, _value: f64) {
        if let Some(listener) = &self.listener {
            listener.notify(id);
        }
    }

    /// Reads the parameter list again first if it may have changed, so a
    /// turn's start finds its parameter under its current name.
    fn take_parameter_gestures(&mut self) -> Vec<ParameterGesture> {
        if self.params.stale.take() {
            self.reread_parameters();
        }
        self.params
            .queue
            .lock()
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
    .inspect_err(|error| warn!("au: no Cocoa view info: {error}"))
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
    let Some(bundle) = NSBundle::bundleWithURL(url) else {
        warn!("au: no view bundle at {url:?}");
        return None;
    };
    let Some(name) = names.first().map(ToString::to_string) else {
        warn!("au: the Cocoa view info names no factory class");
        return None;
    };
    let Some(class): Option<&AnyClass> = bundle.classNamed(&NSString::from_str(&name)) else {
        warn!("au: view factory class {name} not found");
        return None;
    };
    // SAFETY: the factory class answers `new` as every `NSObject` does.
    let factory: Retained<AnyObject> = unsafe { msg_send![class, new] };
    // The factory's method is called from the C++ shim, which catches a
    // throw, through `objc_msgSend` with the method's own types: its type
    // encoding names `AudioUnit` as the plugin was built, which
    // `msg_send!`'s debug check would compare with `objc2`'s name for it.
    // SAFETY: the factory conforms to `AUCocoaUIBase`; a live unit, on the
    // main thread.
    let view = unsafe { guard::view_for(Retained::as_ptr(&factory).cast_mut(), unit.raw()) }
        .inspect_err(|error| warn!("au: {error}"))
        .ok()?;
    // SAFETY: the view is an autoreleased `NSView`; this retains it for as
    // long as the window shows it.
    let view = unsafe { Retained::retain(view.cast::<NSView>()) };
    if view.is_none() {
        warn!("au: view factory {name} made no view");
    }
    view
}
