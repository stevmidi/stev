# Hosting Audio Units

**Status: agreed 2026-12-12; phase 1 built 2026-12-12 and hand-tested 2026-12-13. Phase 2 waits for an AUv3 instrument the author wants (decision 15). Issue: #61.** Instrument Audio Units (type `aumu`) become a third plugin format beside CLAP and VST3, through the format-agnostic host (`130`): listed in the browser's Plugins category, loaded on a track, played, saved, exported, their editors opened with `⌘P` and their parameters on the knobs. Phase 1 hosts AUv2 in process; phase 2 adds AUv3 and anything else that has to load out of process. A candidate from `640` § Candidates and `280` § What macOS-only makes possible.

## Why

- **Some instruments are only reachable as AU.** Mac App Store instruments ship as AUv3 app extensions (mostly ports of iPad synths) and nothing else. Older instruments that ship as VST2 + AU are AU-only for Stev, since VST2 is never hosted. macOS also comes with instruments of its own: `DLSMusicDevice` (a General MIDI synth), `AUMIDISynth` and `AUSampler`.
- **The author has them.** On the author's Mac (2026-12-12), 25 of the 40 instrument AUs (Apple's three included) have no VST3 or CLAP copy: among them Pigments, Analog Lab V, MiniFreak V, Absynth 5, Kontakt 7, Komplete Kontrol, Maschine 2, Serum, OB-E, HALion Sonic, Retrologue and Padshop. Worth it, the author decided the same day.
- **Only a macOS app can justify it**, and Stev is one (`640`). It was the reason AU stayed out before.
- **The host was built for it.** Nothing above the format submodule names a format (`130` § Format-agnostic core); VST3 came in without a change to the mixer, the window or the key forwarding.
- **Nothing new to license.** `objc2-audio-toolbox` and `objc2-core-audio-types` are already in `Cargo.lock` through cpal (MIT / Apache-2.0 / Zlib).

## AU beside CLAP and VST3

With every format of a plugin installed, which one Stev should load. The order is decision 11's.

| | CLAP | AU | VST3 |
|---|---|---|---|
| MIDI in | bytes as played | bytes as played | notes only; CC, pitch bend and pressure only through the plugin's `IMidiMapping`, which some leave empty (Cthulhu maps none, Spire 12: `180` § MIDI) |
| Note ids | yes (#21) | no | yes (#20) |
| Idle | the plugin says (sleep) | observed silence | observed silence |
| Parameter timing | sample-exact by the format | a sample offset, some apply it at the block's start | sample offsets in queues |
| Listing | loads each bundle | the system registry, no plugin code | loads each bundle, out of process |
| Out of process | no | AUv3 by default, AUv2 on request (phase 2) | no |
| Builds | some wrapped (JUCE, `clap-wrapper`) and young | the Mac's best-tested: Logic hosts only AU and runs `auval` | widely used |

CLAP fits Stev best: MIDI as played, note ids, a real idle signal. AU comes next because it takes MIDI as played, which matters to a sequencer that records the mod wheel, pitch bend and sustain into clips; VST3 drops whatever its plugin doesn't map. Two things outweigh the order for one plugin: a shaky CLAP build (pick its AU or VST3), and a plugin that crashes (its AU out of process, phase 2). The choice sticks: a track's saved state is in its format's own form, and most vendors' states don't carry across formats.

## How AU maps onto the host

| Host piece | AU |
|---|---|
| Listing (`catalog`) | `AudioComponentFindNext` over type `aumu`: the system's registry, no bundle walk, no plugin code run |
| Load | AUv2: `AudioComponentInstanceNew`, then `AudioUnitInitialize`. AUv3: `AudioComponentInstantiate`, which answers through a callback |
| Activation (`Activation`) | `kAudioUnitProperty_StreamFormat` (non-interleaved `f32`, stereo, at the rate), `kAudioUnitProperty_MaximumFramesPerSlice`, `kAudioUnitProperty_OfflineRender`; a change is `AudioUnitUninitialize`, set, `AudioUnitInitialize` (the `480` reactivation path) |
| `queue_midi` | `MusicDeviceMIDIEvent` with its sample offset, made on the render thread just before the render |
| `queue_param` | `AudioUnitScheduleParameters`, an immediate event with its buffer offset |
| `render_block` / `sample` | `AudioUnitRender` on output bus 0 into the shared `PortBuffers` (`buffers.rs`) |
| `BlockTransport` | `kAudioUnitProperty_HostCallbacks`: beat and tempo, musical time (the meter), transport state, answered from the block's transport |
| State | `kAudioUnitProperty_ClassInfo`, a property list, written as a binary plist into `state: Arc<[u8]>` |
| Editor | AUv2: `kAudioUnitProperty_CocoaUI` gives a view factory, its `NSView` goes in `window.rs`'s window. AUv3: `kAudioUnitProperty_RequestViewController` gives an `NSViewController` |
| Knob assignment (`archive/400`) | an `AUEventListener` on the main run loop for the parameter gesture and value events |

## Decisions

1. **One C API for both generations.** Everything goes through the `AudioUnit` C API (`AudioComponent*`, `AudioUnit*`, `MusicDevice*`), not the Objective-C `AUAudioUnit`. macOS bridges an AUv3 to the C API, so phase 2 adds a way to load, not a second voice. The editor's two views are the only Objective-C. The module is `plugin_host/au/`, beside `clap/` and `vst3/`.

2. **The listing comes from the format, not the bundle walk.** AUs are not found by extension under install roots: the registry lists them, AUv3 extensions inside apps anywhere included. `PluginFormat` gets an `Au` variant whose scan calls `AudioComponentFindNext` instead of the shared walk; `bundle_extension` and `install_roots` stop being things every format has. Listing runs no plugin code, so AU gets no scan child, no cache and no scan failures (`660`): a plugin that is broken fails when it loads, as a CLAP plugin that loads but won't activate does today. The refresh button on the Plugins row lists them again (the registry changes as apps are installed).

3. **An AU is its component description.** Its identity is the three four-character codes, type, subtype and manufacturer, written `aumu/Subt/Manu` in `plugin_id`. The registry gives no bundle path, so `bundle_path` stays empty for an AU, and the catalog entry's identity (`PluginCatalogEntry::is`) is `(format, bundle_path, plugin_id)`. The name shown is `AudioComponentCopyName` without its `Manufacturer: ` prefix.

4. **The project file says the format, and the format goes up.** `TrackOutputData::Instrument` gets a `format` field (absent = CLAP or VST3, found from the catalog as now). An older Stev reading an AU track would see an empty `bundle_path`, fall back to MIDI Out and lose the plugin and its state on the next save, so `PROJECT_FORMAT` goes from 1 to 2 (`620`): an older Stev refuses the file whole. A frozen `format-2` fixture with an AU track. Projects without one could stay at 1, but one number for the file is simpler and an older Stev refusing a file that would have opened costs little; settled in the phase (open question).

5. **Rendering.** The voice dispatches its queued MIDI and parameter events, then calls `AudioUnitRender` with a time stamp whose sample time is `steady`, into its own `PortBuffers`. It sets the block's `BlockTransport` where its host callbacks (given a pointer to the voice's boxed transport) read it during the render, on whatever thread the render runs on, `WorkerPool` workers included. Only output bus 0; a mono bus feeds both channels, as in the other formats.

6. **Idle as VST3: observed silence.** AU has no sleep signal. The voice uses VST3's rule (`180` § Rendering a block): sleep after enough consecutive digital silence, bounded below by `MIN_SILENT_SAMPLES` and by the AU's `kAudioUnitProperty_TailTime`; any event wakes it. The idle rule moves out of `vst3/voice.rs` so both use one copy.

7. **Notes carry no ids.** AU takes MIDI 1 bytes; a live note and a clip note on the same pitch are the same note to the plugin, as on a MIDI Out track. MIDI 2 event lists (`MusicDeviceMIDIEventList`) are not used.

8. **State and presets.** Save reads `ClassInfo` and writes it with `CFPropertyListCreateData` as a binary plist; load parses it back and sets `ClassInfo` before `AudioUnitInitialize`. Captured on the same events as the other formats (`130` § Plugin state / presets, the recovery copy).

9. **Throws are caught where Stev makes the call.** As VST3 (`180` § A plugin that throws), the main-thread calls into the plugin, instantiate, initialize, `ClassInfo` both ways, the view factory, go through `guard.hpp`'s `try`. The render is not guarded, as no format's is. Most AUv2 are built on Apple's SDK, which already catches inside its dispatch; the guard is for the rest.

10. **Parameters.** `ParamId` is a `u32`, as `AudioUnitParameterID` is; the knobs name an AU parameter by its ID in the global scope. Names and ranges from `kAudioUnitProperty_ParameterInfo`; a value is normalized to 0…1 over its range for the knob lanes, as the other formats are.

11. **Listed beside the other formats, CLAP, AU, VST3.** A plugin sold in all three shows three times, labelled `CLAP`, `AU`, `VST3`, in that order (§ AU beside CLAP and VST3): the catalog sorts by name, then format, so `Au` is declared between `Clap` and `Vst3`. Nothing is hidden; every copy stays loadable. Apple's own instruments are listed.

12. **AUv3 loads without blocking the main thread for it (phase 2).** `AudioComponentInstantiate` answers on a queue of its own; the load is a pending step that the open-project flow polls per frame, as it already waits for the scan (`130` § Project persistence, `restore_waits_for_scan`), and that a plugin pick from the browser polls the same way. Never a semaphore on the main thread: an out-of-process instantiation may need the main thread to answer.

13. **Out of process where it has to be (phase 2).** AUv3 load out of process (`kAudioComponentInstantiation_LoadOutOfProcess`), the macOS default: a crash takes the plugin, not Stev, and is shown as the track's plugin gone (`kAudioComponentInstanceInvalidationNotification`), its state as last captured kept for a reload. AUv2 load in process, as CLAP and VST3 do, except an Intel-only AUv2 on Apple Silicon, which macOS can only run out of process, under Rosetta.

14. **The AU is told the audio workgroup.** Stev's render workers already join the device's workgroup (`170` § Audio workgroup); an AU that renders on threads of its own learns it from the block it gives the host through `kAudioUnitProperty_RenderContextObserver`, which the voice calls with the `DeviceWorkgroup` on activation and again when the engine rebuilds for a device change. Neither CLAP nor VST3 has a way to say this, so it is AU's alone.

15. **Phase 2 waits.** The author's Mac (2026-12-12) has 40 instrument AUs, all AUv2 (`.component`), and no AUv3 instrument. Phase 2 is built when there is an AUv3 the author wants on a track, so it is designed and hand-tested against a real one rather than written blind. Phase 1 already goes through the API an AUv3 uses (1), so nothing in it is undone then.

## Phases

### Phase 1: AUv2, in process

- `PluginFormat::Au` and the format-supplied listing (2, 3, 11); the `au/` module: load, activation and reactivation, the voice (5, 6, 7), state (8), the guard (9), parameters and the event listener (10), the workgroup (14), the editor's `NSView` through `CocoaUI`. A plugin without its own view opens as a CLAP or VST3 plugin without an editor does.
- The project-file field and the format bump (4), with the migration and the fixture.
- Tests on Apple's own instruments, which every macOS machine and the CI runner has: listing finds `DLSMusicDevice`; load, render a note, get sound; state round-trips; offline mode and a rate change reactivate; a parameter is set at a sample offset. The idle rule's tests move with it.
- Docs: `130` (the table of formats, the module layout, the listing), an AU section in `130` for what AU does differently (a topic file of its own, as `180` is for VST3, only if it outgrows that), `060` (the field), `620` (the bump), `640` and `280` (the candidate taken), `CHANGELOG.md` under `Added` and, for the format, `Breaking` (an older Stev refuses a project saved by this one).
- The hand test: a third-party AUv2 instrument and Apple's DLS synth, played, saved, reopened, exported, editor open and closed, a knob assigned by turning a control; one sold as AU and VST3 loaded both ways.

### Phase 2: AUv3 and out of process (waits, decision 15)

- `AudioComponentInstantiate` and the polled load (12); out of process (13), the invalidation notification and what the track shows; `RequestViewController` for the AUv3 editor.
- An Intel-only AUv2 on Apple Silicon loaded out of process.
- Tests: what can run without a third-party AUv3 (the polled load's state machine, the invalidation handling with a fake).
- The hand test: an App Store AUv3 instrument through the same steps as phase 1; a crash in it leaves Stev running.

## Changes while building

Phase 1, 2026-12-12:

- **No `format` field (4).** A project already names an AU on its own: an empty `bundle_path` with an `aumu/…` `plugin_id`, which no CLAP or VST3 plugin has, and every lookup of a saved plugin in the catalog is `PluginCatalogEntry::is(bundle_path, plugin_id)`. `TrackOutputData::into_output` now keeps an instrument whose `bundle_path` is empty when its `plugin_id` is not. An older Stev still drops it (it needs a `bundle_path`), so `PROJECT_FORMAT` goes to 2 as planned, with `fixtures/projects/format-2/everything.stev` holding an AU track. Every project saved from now on is format 2, AU or not: one number for the file (the open question, settled).
- **The workgroup (14) is left for later.** The device's workgroup is held inside the engine's mixer (`170`) and reaches no voice; giving one to an AU through `kAudioUnitProperty_RenderContextObserver` needs that plumbing, for a benefit only to an AU that renders on threads of its own. Phase 1 renders without it; an open question.
- **The transport is published, not pointed at (5).** The voice writes each block's `BlockTransport` into a `HostClock` of atomics (`host_clock.rs`) before the render, and the host callbacks read it: a plugin may also ask from its editor's thread while a render is publishing. The clock is shared by the voice and the editor, which keeps it until the unit is disposed.
- **State is set after `AudioUnitInitialize` (8).** Many AUv2 (Apple's SDK among them) rebuild their parameters on initialize, so a `ClassInfo` set before it can be overwritten. It is restored once the unit is initialized, as Logic does; a state that won't parse leaves the plugin at its default, with a warning, as in the other formats.
- **The idle rule** is `idle.rs`'s `SilenceIdle`, shared by VST3 and AU; the parameter range (plain ↔ normalized) `param_range.rs`'s `ParamRange`, shared by CLAP and AU.
- **The editor's view goes in through `PluginWindow::embed`,** which sizes the window to the view and follows the view's own resizing at once, inside the view's frame notification, the view kept at the window's corner. The window never sizes the view: hand-testing found Kontakt 8 and Absynth 5 running away on their resize handle (a trail of blank space, at worst a bare title bar) while the content view's autoresizing grew the view again with each fit, which the editor's `pump` then did a frame late. The factory's `uiViewForAudioUnit:withSize:` is called through `objc_msgSend` with a typed function pointer: the plugin's method encodes the `AudioUnit` argument under its own struct name, which `msg_send!`'s debug check would refuse.
- **Parameter names are read again** (2026-12-16): all of them when the unit reports a `ParameterList` property change (`Params::list_changed`, taken in `take_parameter_gestures`), and one at its turn's start, which the knob panel asks for (`InstrumentEditor::refresh_parameter`, `params::read_one`): Omnisphere names its host-automation slots only once a control is given one (Enable Host Automation), and a knob kept the slot's load-time name, a bare number. Names and defaults only, of the parameters the unit had at load: the ranges, the listener's parameters and the voice's ranges stay as loaded, so a parameter new since then isn't listed (and can't take a knob that would never move) until the plugin is loaded again. A list change alone is no unsaved change.
- **Omnisphere's AU loses its editor beside its VST3** (2026-12-16, not Stev's to fix): both bundles have the bundle identifier `com.spectrasonics.Amber` (read from their `Info.plist`s), and the AU, a wrapper of the VST build (`CVST2AUPluginFactory`), finds its `CocoaUI.bundle` by that identifier. Once the VST3 is loaded in the same process the lookup lands on the VST3's bundle, and `kAudioUnitProperty_CocoaUI` fails with `fnfErr` (-43): the AU plays, its editor won't open. Two of the same format are fine. Any host loading both formats in one process would see it. `cocoa_view` logs which step of the view's lookup failed, which is how this was found.
- **`follow_parameter` only notifies.** The unit is the processor and the editor's model at once, and the scheduled move already set its value on its sample, so following a played move is `AUParameterListenerNotify` alone, which the editor reads the value through. (First built as a second `AudioUnitSetParameter`; code review found that the UI's follow, a frame late, put an older value over a newer one during dense automation.) The knobs' own listener is left out of the notification, so a move never comes back as a gesture.
- **More calls guarded (9).** Code review: the view factory's `uiViewForAudioUnit:withSize:` and the main thread's parameter calls (get, set, `AUParameterListenerNotify`, which runs the plugin's own listeners) go through `guard.cpp` too; the view factory through `objc_msgSend` from C++, whose `catch` takes an Objective-C exception as well. A view that comes back with no size opens at `FALLBACK_SIZE`.
- **Kontakt 8's AU forgets its size on close (hand test).** Resized by its handle, it reopens at its default size, as it does in Ableton; its VST3 keeps the size. A remembered size asked of the view factory, then set on the view, was tried and taken out: Kontakt resets its own view either way. Left as Kontakt's.
- **AUv3 components are skipped in the listing** (`kAudioComponentFlag_IsV3AudioUnit`) until phase 2.

## Open questions

- **Hide duplicates?** Listing every copy lengthens the Plugins list for vendors that ship all three. Decision 11 orders them; showing only the first and loading the others on purpose is a later change to the browser, if the list gets in the way.
- **The workgroup** (decision 14): plumbing the device's workgroup from the engine's mixer to the voices, for an AU that renders on threads of its own (Changes while building).
- **`aumf` instruments.** Some instruments register as music effects (`aumf`: audio in, MIDI in). Stev hosts instruments only; whether to list `aumf` too is left until one is wanted.
- **AUv3 parameter addresses** are 64-bit; the C API's bridge gives them 32-bit IDs. Whether every AUv3 the author uses keeps its IDs stable across a save and reopen needs checking in phase 2.
- **The cost of out of process.** Every block of an out-of-process AU is a round trip to another process; how much load that adds at small buffers is measured in phase 2.
- **Signing.** A signed app with the hardened runtime loads third-party in-process plugins only with library validation turned off (`com.apple.security.cs.disable-library-validation`), which CLAP and VST3 already need; AU adds nothing new there, but #7 should say so.
