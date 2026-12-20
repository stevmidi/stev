# VST3 Instrument Host

`src/core/plugin_host/vst3/` is the VST3 format module of the plugin host —
one of the two formats behind the shared `InstrumentVoice` / `InstrumentEditor`
traits described in `130-plugin-host.md`. **Read `130` first**: everything about
the audio path, the event scheduler, the mixer, the transport snapshot, the
editor window and its key forwarding are shared and lives there. This file is only
about what VST3 does differently.

**VST3 and newer only — never VST2.** The VST2 SDK is no longer licensed by Steinberg and can't be redistributed under the project's `MIT OR Apache-2.0`, so no VST2 (or older) hosting, headers or bindings enter the repo. Using the "VST" name follows Steinberg's trademark guidelines; see `080` § Licensing.

## Status

**VST3 hosting is feature-complete.** A track can be routed to a VST3 instrument
from the browser panel's Plugins category, it makes sound, responds to the mod wheel and pitch bend,
`⌘P` opens its editor, and its preset survives a project save.

Note that a VST3 track survives save/load without the `format` field the plan
reserved for it: `sync_instruments_to_tracks` matches a persisted
`InstrumentRef` against the catalog by bundle path plus class id, and a `.vst3`
path can only match a VST3 entry. The field is still worth adding for
robustness, but it is not what makes the round-trip work.

## Why raw bindings, and why not `vst3-host`

The host is written directly against the [`vst3`](https://crates.io/crates/vst3)
crate (Micah Johnston, MIT/Apache-2.0) — raw bindings generated from Steinberg's
C++ headers. That crate sits where `clap-sys` sits, **not** where `clack-host`
sits: it wraps COM pointer handling and nothing else, so the safe host layer
CLAP gets for free from `clack-host` is ours to write.

Considered and rejected:

- **`vst3-sys`** (RustAudio) — GPLv3. Would infect the whole app. It is also
  less complete and effectively superseded by `vst3`.
- **`vst3-host`** (MIT, ~0.9) — the closest thing to a `clack-host` equivalent,
  and genuinely useful as a *reference implementation* for the COM plumbing.
  Rejected as a dependency because it ships its own `cpal` stream and `midir`
  and states its audio path is "correctness-first, not lock-free/real-time
  tuned" — precisely the part `core::audio` already does carefully. Using it
  would mean fighting it for control of the realtime path.

**Licensing is not a constraint any more.** Steinberg relicensed the VST3 SDK to
**MIT** in late 2025 (SDK 3.8). No signed agreement, no GPL, no source-disclosure
obligation. Most advice online predates this and should be disregarded.

## Module layout

| File | Responsibility |
|---|---|
| `mod.rs` | `scan_catalog()` — VST3's single entry point into the shared catalog — and `forget_scan_failures` (clears the cached failures before a rescan). |
| `module.rs` | `Vst3Module` (a loaded module + its `IPluginFactory`), `with_module` (load, use, unload; the scan), `cached_module` (load and keep; instantiation), `module_file` (the file holding a bundle's code, the cache's key). The loading itself is `Library` (`CFBundle`, `bundleEntry`/`bundleExit`). |
| `child.rs` | The out-of-process scanner: `SCAN_FLAG`, `run_if_scan_child` (the child half, called first thing in `main`), `scan_bundle_out_of_process` (the parent half), the per-bundle timeout. The process setup keeps the child out of the Dock (`prepare_scan_child`, `configure_scan_command`). |
| `cache.rs` | `ScanCache` — the on-disk record of what each bundle yielded, keyed by its code's mtime and size, so a cold scan happens once per plugin install rather than once per launch. |
| `discovery.rs` | `scan_catalog()` (cache-or-spawn per bundle), `classes_in_bundle` (the child's actual work), the three-tier `getClassInfo*` fallback, the instrument filter, `uid_to_hex` / `uid_from_hex`. |
| `guard.rs` | The load's and the teardown's plugin calls made through a C++ shim (`guard.cpp`, compiled by `build.rs` with `cc`, its `try` and description shared with CLAP's in `../guard.hpp`) that catches an exception the plugin throws and returns it as an `Err` (§ A plugin that throws). `guard_test.cpp` holds what its tests call (entry points that throw, and a fake component laid out as `IComponent`, so each wrapper's vtable read is tested), linked into the test build only. |
| `enums.rs` | The C-enum constants the host uses (bus directions and media types, process modes, the sample size, the `ProcessContext` flags) at the type the API takes (`int32`; the bindings type them `u32`). |
| `component.rs` | `load()` — the COM lifecycle from a class id to an activated plugin — plus `LoadedPlugin`/`MainThreadHalf`, controller acquisition, connection-point wiring and unwiring, bus configuration, and `terminate_halves`, the end of every teardown (§ Teardown order). |
| `host.rs` | The COM objects handed *to* a plugin: `Vst3Host` (`IHostApplication`, including `createInstance`), `ComponentHandler`, `HostEventList` (`IEventList`). |
| `params.rs` | The UI→processor parameter bridge: `ParamSender`/`ParamReceiver` over an `rtrb` ring, and the `IParameterChanges` / `IParamValueQueue` the plugin reads. |
| `message.rs` | `HostMessage` (`IMessage`) and `HostAttributeList` (`IAttributeList`) — the objects a plugin asks the host to create so its two halves can exchange messages. |
| `voice.rs` | `Vst3Voice` — `impl InstrumentVoice`; the `ProcessData` assembly over the shared `PortBuffers` (`../buffers.rs`), the `ProcessContext` translation (tempo, positions in quarter notes, the cycle, and the project's meter as `timeSigNumerator`/`Denominator` with `barPositionMusic` from `BlockTransport`; and the playhead in samples, `projectTimeSamples`, which the spec counts as always valid; `continousTimeSamples`, project time without the loop, is optional and left out), and the observed-silence idle rule. |
| `editor.rs` | `Vst3Editor` — `impl InstrumentEditor`; the `IPlugView` lifecycle, `HostPlugFrame` (the `IPlugFrame` a view resizes itself through), the `!Send` half's ownership and teardown ordering. |
| `events.rs` | MIDI → VST3: `translate` (the three-way split), `NoteIds` pairing from `../note_ids.rs` (note-on ↔ note-off; a stray off becomes `-1`), `MidiMap` (the `IMidiMapping` table). |
| `state.rs` | Preset capture and restore: the two-half container format, `capture`, `apply`. |
| `stream.rs` | `MemoryStream` — the in-memory `IBStream` a plugin reads and writes its state through. |

## Loading a bundle

A `.vst3` bundle's executable exports three C symbols: `bundleEntry` /
`bundleExit` (module lifecycle) and `GetPluginFactory` (the class factory).

The bundle is loaded through **`CFBundle`**, not a bare `dlopen`, because
`bundleEntry` is *handed the `CFBundleRef`* — that is how a plugin locates its
own resources, and JUCE-based plugins in particular need it. Passing null there
leaves them unable to find their UI assets. `objc2-core-foundation` supplies
`CFBundle`; it was already in the tree via `objc2-foundation`, so it pulls no
new crates.

`GetPluginFactory` returns a pointer the plugin has already `addRef`'d, so it is
adopted directly into a `ComPtr` rather than retained again.

### The scan unloads every module, and that is load-bearing

`with_module` loads a bundle, runs one closure against it, then calls
`bundleExit` and unloads. **This is not tidiness — it is what keeps app exit
alive.**

`bundleEntry` is not a cheap metadata read. A big plugin starts its real runtime
there: Kontakt 7/8, Komplete Kontrol, Massive X and Reaktor 6 were each observed
spinning up `boost::asio` and `spdlog` worker thread pools during a scan. Leave
~60 of those loaded for the process lifetime and `exit()` eventually runs all of
their static destructors, underneath their own still-running threads, in an
order nobody has ever tested. Observed result, with every scanned module held
loaded:

```
exit → __cxa_finalize_ranges → std::terminate → _objc_terminate → abort
```

— a C++ exception escaping a static destructor at process teardown. Calling
`bundleExit` as soon as the metadata is read lets each module tear itself down
while its runtime is still healthy. It also made the scan **3.3× faster**
(92 s → 27 s), since the process is no longer accumulating sixty plugin runtimes.

This is sound only because the scan instantiates nothing — the module is the
caller's alone and no plugin object outlives the closure. **Instantiation will
need the opposite policy**: a module a plugin instance came from must stay
loaded for as long as that instance lives, mirroring `clap::discovery`'s
`ENTRY_CACHE`. That is a different lifetime and gets its own entry point when
loading lands.

## Enumerating classes

A factory lists *classes*, not plugins, and every kind of class is in the same
list — audio effects, instruments, and the separate edit-controller classes that
pair with them. Two filters narrow it to what the plugin catalog should offer:

1. `PClassInfo::category` must be `"Audio Module Class"` (`kVstAudioEffectClass`
   in the headers — a `#define` of a plain string literal, so the generated
   bindings don't carry it and we declare it ourselves).
2. `PClassInfo2::subCategories` must contain the token `Instrument`. It is a
   `|`-separated list, matched **by token, not substring**, so `Instrument|Synth`
   matches and a hypothetical `NotAnInstrument` does not.

Class info is read through the richest call the factory supports, in order:
`IPluginFactory3::getClassInfoUnicode` (proper UTF-16 names) →
`IPluginFactory2::getClassInfo2` → `IPluginFactory::getClassInfo`. The tiers are
**not** interchangeable: only `IPluginFactory2` and up report sub-categories, so
a factory offering only the bare `IPluginFactory` yields classes with no
sub-categories, which filter 2 then rejects. That is the correct outcome —
offering every audio module and hoping it's an instrument would be worse than
offering none. Such factories are vanishingly rare in practice.

Each class's **vendor** (`690`) is its own (`PClassInfo2::vendor`,
`PClassInfoW::vendor`), else the factory's (`PFactoryInfo::vendor`, read once
through `getFactoryInfo`): the plain `PClassInfo` has none, so it always takes
the factory's (`class_vendor`). It is kept in the cache with the class.

## Class UIDs

VST3 identifies a class by a 16-byte `TUID`, where CLAP uses a string id.
`PluginCatalogEntry::plugin_id` carries it as **32 lowercase hex characters**
(`uid_to_hex`), so the shared catalog and the persisted `InstrumentRef` need no
VST3-specific field.

This is a plain hex dump of the raw bytes, deliberately **not** Steinberg's
canonical `FUID` registry string: nothing outside Stev reads it, so all it
must do is decode back to the same 16 bytes and stay stable across runs. A test
pins the exact encoding — including the sign boundary, since `TUID` is
`[c_char; 16]` and so signed on macOS — because the decoder that
instantiates a class by id has to agree with it.

## Catalog delivery is incremental

`catalog::scan_catalog` takes a callback and, at launch, fires it **once per
format**, each time with the whole catalog so far (plugins and failures), already
sorted. `start_plugin_catalog_scan`
forwards each to `Display` (waking the UI), which replaces what it holds; the sender is dropped
when the scan finishes, so a **disconnected channel is what marks the scan
complete** (and `plugin_catalog_rx.is_some()` therefore means "still scanning").

The reason is the cost asymmetry: a CLAP scan is close to instant, a VST3 scan of
~60 bundles takes ~27 s. Waiting for the slow one would leave the browser's
Plugins category empty of *every* plugin — CLAP included — for that whole time, which would have
been a regression against the CLAP-only behaviour. Formats are scanned cheapest
first. While the scan is still running the Plugins row's refresh arrow turns
(`660` decision 8), so a plugin that simply hasn't been found *yet* doesn't
read as one that isn't installed.

A **rescan** (the browser's Plugins refresh button, `CatalogScan::Rescan`, `660`) fires it
once, at the end: the browser already has a list, and a delivery after CLAP
would drop every VST3 plugin from it until VST3 finished, which is 30 s per
hung plugin. It runs the whole scan again on a fresh thread after
`vst3::forget_scan_failures` (`ScanCache::clear_failures`, saved): unchanged good bundles are cache hits, the failed
ones, new installs and updated plugins are scanned.

## Scanning runs out of process, and it has to

**A VST3 bundle cannot be scanned inside Stev at all.** Two separate
failures established this, in order:

1. **Spawning the scan before `NSApplication` exists hangs the app on launch** —
   no window, no crash, the log simply stopping after the virtual MIDI ports.
   Plugin `bundleEntry` code touches AppKit from whatever thread calls it, and
   doing that while winit is concurrently creating `NSApplication` on the main
   thread wedges launch.
2. **Some plugins' `bundleEntry` requires the main thread outright**, which no
   amount of ordering can provide. Kontakt 8's constructs a full Qt
   `QApplication`, whose Cocoa platform integration calls HIToolbox's Text
   Services Manager, which asserts it is on the main queue and traps:

   ```text
   scan → ModuleStartup::startup() → ni::qt::Module::Module
        → QApplicationPrivate::init → QCocoaIntegration → QCocoaInputContext
        → TSMGetInputSourcePropertyWithSetter
        → islGetInputSourceListWithAdditions → dispatch_assert_queue → SIGILL
   ```

Our own main thread is not available to give: it belongs to winit/egui, a cold
scan takes seconds to a minute, and handing it to a second GUI toolkit's event
dispatcher is exactly the conflict every serious host scans out-of-process to
avoid. A CLAP `init()` is a light entry-point registration and provokes none of
this, which is why the CLAP scan has always been a plain background thread.

### The design

The parent re-invokes **its own binary** with `--scan-vst3-bundle <bundle>
<out.json>`, **one child per bundle**. The child scans that bundle on *its* main
thread — which is free — writes the class list as JSON, and exits. A bundle
that would not load, or threw while loading, is a result too: the child writes
the reason in place of the classes (`ScanResult`, a `Result` of the classes
or a `ScanFailure`), so
it is cached as a failure, not as an effect. Before `660` a throw came back as
an empty list and was cached as "no instruments", with nothing logged.

- `run_if_scan_child` is the **first statement in `main`**, before any app
  setup. A scan child must not open an audio device, MIDI ports or a window.
- **One child per bundle**, not one for the batch, so a plugin that crashes or
  hangs costs exactly itself. The parent records the failure and the rest of the
  catalog is unaffected.
- **Results go to a file, not stdout.** Plugins print to stdout and stderr as
  they initialise (Repro-1 also writes a log to the Desktop) and would corrupt a
  piped payload. The child's own stdio is sent to `/dev/null`.
- **The child ends with `libc::_exit`**, never a normal return. A normal exit
  runs the loaded plugin's static destructors underneath its own still-running
  worker threads, which is its own reliable way to abort (see the `bundleExit`
  section above — same failure, different trigger). The result file is written
  and closed first.
- **The child stays out of the Dock.** Inside `Stev.app` the child carries the
  bundle's identity, so a plugin that brings up AppKit during `bundleEntry`
  made it a regular app, and a second Stev icon flashed in the Dock during a
  scan (`archive/330` § 2). The child sets its `NSApplication` to `Prohibited` before
  scanning, and the parent sets `QT_MAC_DISABLE_FOREGROUND_APPLICATION_TRANSFORM`
  on it, because Qt (Kontakt 8) makes its process a regular app at startup
  whatever the policy already is. Only `LSUIElement` in the plist or that
  variable stops it. What remains is accepted: creating `NSApplication`
  checks the child in as a regular app (the plist says so) before the policy
  call lands, so during a full scan the Dock briefly starts opening a space
  and closes it again, with no icon. Avoiding that needs the child known as
  `LSUIElement` from launch (a helper app inside the bundle, or `LSUIElement`
  on `Stev.app` with the main app made regular at launch), which costs more
  than the flicker.
- A child that outlives `SCAN_TIMEOUT` (30 s) is killed and recorded as failed.
  Generous on purpose: the heaviest sampler libraries take seconds to
  initialise, and a false timeout costs the user that plugin.
- **A child that leaves no result is named from how it ended**
  (`verdict_without_result`): killed by a signal is `crashed` (the detail
  names it, e.g. `signal: 11 (SIGSEGV)`), killed at the timeout is `hung`. A
  throw is `threw` and any other load error `would not load`, both from the
  child's result. The kind is chosen from how the scan ended, never parsed
  from the message (`660` § Decisions 1–3).
- **Only what the plugin did is cached.** When Stev can't run the scan (no
  path to its own binary, a spawn or wait that fails) or the child exits
  without a result and without a signal (it couldn't write the file, or the
  plugin ended the process itself), `scan_bundle_out_of_process` returns no
  verdict: the log says why and that the bundle is tried again at the next
  launch, and nothing is cached. A signal sent from outside is taken for a
  crash, as it can't be told apart.

### The cache

`ScanCache` (`vst3-catalog-cache.json` in the platform cache directory,
`paths::cache_dir()`, e.g. `~/Library/Caches/stev/`) records what each bundle yielded, keyed by the
**modification time and size of the file holding its code** (`module_file`: the
executable in `Contents/MacOS`). An unchanged bundle is never rescanned;
updating or reinstalling one invalidates just that entry. Not the bundle
folder's time, which it once was: a folder's time changes only when an entry
directly in it does, so an installer overwriting the executable in place
would leave a folder key stale (`archive/630-windows-vst3-host.md` decision
12). A bundle whose code
can't be found falls back to the folder, so its failed scan is still
remembered. Measured on a
20-bundle collection: **cold 3.5 s, warm 60 ms.**

Three things are deliberately cached that might look like they need not be:

- **Effect-only bundles**, as an entry with no classes. Most installed bundles
  are effects, so not remembering them would leave most of the scan cost in
  place.
- **Failed scans, with the reason** (`CachedBundle::failure`), so a plugin that
  crashes or hangs its child, or won't load, is skipped next launch rather
  than costing its full timeout every single start. Each launch logs the skip
  with the reason and lists the bundle as a failure in the browser. Changing
  the plugin clears it, and so does the browser's Rescan
  (`clear_failures`); it is never retried on its own (`660` decision 5).
- **Nothing about uninstalled bundles** — `retain_installed` drops them, so the
  file does not grow forever.

`CACHE_VERSION` guards the format; a file from another version is discarded
rather than misread, which is always safe because the scan is reproducible.
Version 3 (`660`) keeps a failure's reason in place of a `failed` flag, and
discards version 2's files because they hold throwing plugins as effects.
Version 4 (`690`) keeps each class's vendor (`CachedClass::vendor`); a
version-3 file has none, so every bundle is scanned again once, a failure the
old file held included.

### Testing limitation

The parent half cannot be exercised from a unit test: `scan_bundle_out_of_process`
spawns `std::env::current_exe()`, which under `cargo test` is the **test
binary**, whose `main` is libtest's and never calls `run_if_scan_child`. The
child half, the cache and every pure helper are unit-tested; the loop that joins
them is covered by running the app.

## Loading a plugin

`component::load` runs on the **eframe main thread** — required, since some
plugins' module initialisation demands it, and since the `!Send` half must be
created where it will live. The sequence is fixed by the spec and every step
matters:

1. `createInstance(cid, IComponent)` from the cached module's factory.
2. `component.initialize(IHostApplication)`.
3. Query `IAudioProcessor` off the component.
4. Get the edit controller: the same object for a single-component plugin,
   otherwise `getControllerClassId` + a second `createInstance` + its own
   `initialize`.
5. `IConnectionPoint::connect` **both ways**, then `setComponentHandler`.
6. Configure buses (below), `setupProcessing`, `setActive(true)`,
   `setProcessing(true)` (`component::activate`).

A change of the stream's rate reactivates the plugin in place
(`component::reactivate`, from `Vst3Editor::reactivate`, with the voice out
of the mixer): `setProcessing(false)`, `setActive(false)`, then step 6's
`setupProcessing` at the new rate and on. The voice takes the new rate and
the tail `getTailSamples` gives now (`archive/480-audio-settings.md`).

The same path switches the plugin's mode for an audio export
(`archive/490-offline-export.md` decision 6): `ProcessSetup::processMode` is
`kOffline` for the export's render and `kRealtime` otherwise, and every
block's `ProcessData::processMode` is the mode the setup was given
(`component::process_mode`, `Vst3Voice::setup`). A plugin that refuses
the offline setup is set up for real time again and renders the export in
that mode.

### A plugin that throws

A plugin is C++, and one may let an exception out of a call into it. FM8
1.4.6's module entry throws when it can't create its settings folder (#53).
Rust cannot catch a foreign exception: it unwinds through the Rust frames
without their cleanup, and the first `catch_unwind` it meets (winit's, around
the frame on the main thread) aborts the app. So the calls of a load are made
from C++, inside `try`, by a small shim (`guard.cpp`, `guard.rs`), and a throw
comes back as an `Err` naming the exception's type and `what()`, e.g.
`vst3: '…': createInstance threw std::runtime_error: thrower: create`. The
load fails as any other, the track says it could not load, and the log has
the text.

Guarded: `bundleEntry`, `GetPluginFactory`, the component's and the
controller's `createInstance` and `initialize`, `setupProcessing` and
`setActive` (a reactivation's too), the saved preset's `setState` and
`setComponentState` (`state::apply`), and the teardown's `setActive(false)`
and `terminate` (`Vst3Editor::terminate`, and a failed load's, § Teardown
order). A preset the plugin throws on
fails the load, as a throw in any load call does: the plugin is in no known
state after it. A throw in the teardown is logged and the teardown goes on,
since the plugin is on its way out and `Drop` has nothing to fail. The scan's
entry and factory go through the same `load_module`, so a scan child records
a throwing plugin as a failure (`threw`, with the text) rather than crashing. Not guarded: `process` on
the audio thread, where a guard would cost every block and a throw mid-render
is past saving; and the rest of the main-thread calls (buses, the handler,
the editor's view, `getState`), none seen to throw. A plugin that threw is not
remembered as unusable: a later load calls it again and fails the same way, or
succeeds once its cause is fixed. A module whose entry or factory threw is left
mapped without its `bundleExit`: a module that just threw may throw again
there, and `bundleExit` is not guarded.

`fixtures/plugins/thrower/` is a test plugin that throws at the stage
`STEV_THROW_AT` names, for checking this by hand. CLAP plugins are not
guarded through tables of their own handed to `clack-host`, which makes the
calls: the entry and the plugin factory only (`130` § A plugin that throws).

### The Send split

CLAP gets this for free: `clack-host` hands back a `!Send` `PluginInstance` and
a `Send` `PluginAudioProcessor`. VST3 has no such division, so `load` returns
`LoadedPlugin { main: MainThreadHalf, processor, io }` and Stev maintains it.

**The compiler will not catch a mistake here.** `ComPtr<I>` is unconditionally
`Send` in these bindings, so nothing stops an `IComponent` being moved to the
audio thread. The split is upheld by *construction* — only `processor` ever
leaves the main thread — and `MainThreadHalf` carries a
`PhantomData<*const ()>` so at least the main-thread half cannot be moved by
accident. This is the largest hand-asserted invariant in the module.

### Bus configuration

Three things in `configure_buses` are load-bearing:

- **Every audio bus is activated.** A bus the host never activates may be left
  unallocated by the plugin, and `process` then writes through a null channel
  pointer — the same crash commit `bbb6d06` fixed for CLAP aux output ports,
  reached from the other direction.
- **Every event input bus is activated**, or an instrument receives no notes at
  all and is silent with no error anywhere to explain it.
- **The layout is read back after negotiation, not assumed.**
  `setBusArrangements` is a request a plugin may decline, so buffers are sized
  from what `getBusInfo` reports afterwards.

The negotiated layout must then fit the fixed per-block arrays `render_block`
fills (`MAX_BUSES` = 64 buses and `MAX_CHANNELS` = 256 channels per direction,
in `voice.rs`); `check_bus_capacity` rejects a larger one at load with an error,
rather than the audio thread truncating buses the plugin expects.

## Rendering a block

`Vst3Voice::render_block` assembles one `ProcessData`. Two details differ from
the CLAP path:

- **Channel-pointer arrays are rebuilt every block** rather than cached, in
  fixed-size arrays on the stack (`fill_buses` packs every bus's channel
  pointers into one flat array, then points each `AudioBusBuffers` at its
  slice). A cached `*mut *mut f32` would silently rot if a buffer ever moved,
  and raw pointers stored on the voice would make it `!Send` — needing another
  hand-asserted `unsafe impl Send`. They used to be `collect()`ed into fresh
  `Vec`s, which allocated and freed on the audio thread every block.
- **There is no `ProcessStatus::Sleep`.** Nothing in VST3 says "I am done until
  you send me something", so idling has to be inferred — and **getting it wrong
  loses audio**, not just a block of CPU. A sleeping voice is not processed at
  all, so anything the plugin would have produced on its own (a feedback delay
  whose taps are separated by digital silence) simply never happens.

  Two things therefore decide it together, in `may_sleep` (`../idle.rs`'s
  `SilenceIdle`, the rule shared with AU since `680`, which has no sleep signal
  either):

  - **`getTailSamples`**, the plugin's own answer to "how much longer might I
    still produce output". `kInfiniteTail` (`u32::MAX`) means *never sleep this
    voice*.
  - **`MIN_SILENT_SAMPLES`** (10 240, ~0.2 s at 48 kHz), a floor that stops a
    voice thrashing in and out of sleep across the gaps in a busy part. It is
    explicitly not a tail estimate.

  Silence is tested as exactly `0.0`, so an asymptotically decaying tail keeps
  the voice awake by itself — the failure direction is staying awake too long,
  which is safe.

  Measured across the installed collection: 14 of 16 plugins declare **no** tail
  and so sleep on the floor alone, while **Kontakt 8 and Reaktor 6 declare an
  infinite tail and never sleep**. That is the plugin's own instruction — both
  are hosts-within-hosts that can begin producing output at any time — but it
  does mean those two cost a `process()` call per block even while silent. If
  that ever matters on the DSP meter, capping an infinite tail at some generous
  bound (tens of seconds of continuous digital silence) is the knob to reach
  for, and would be a one-line change in `may_sleep`.

  **A sleeping voice still gets a heartbeat**: one `process` call with
  nothing in it every `HEARTBEAT_SAMPLES` (4096, ~85 ms at 48 kHz), checked in
  `wake_on_request`. Its silence count is left alone, so a silent heartbeat
  goes straight back to sleep and one that made sound keeps the voice awake.
  Each voice's count restarts at a phase spread by track (`staggered_for`),
  so voices that fall asleep together after a transport stop don't all beat in
  the same block and wake the worker pool for nothing.
  A plugin may advance internal state one `process` call at a time (smoothing
  toward a freshly loaded patch, setup handed over from its loading thread),
  and a voice that is never called freezes that mid-way, to be finished under
  the next note. Without the heartbeat, Omnisphere's first load in a session
  played its first key with a short high-pitched burst over the patch (and,
  before an intermediate fix, on all eight parts). DAWs call `process` every
  block, so they never show it.

`HostEventList` holds its events in an `UnsafeCell` and is `unsafe impl Sync`.
The invariant is ownership, not synchronisation: one list belongs to one voice,
every access is on the audio thread inside one `render_into`, and the VST3 spec
scopes `ProcessData` to the `process` call so the plugin cannot retain it. The
safety comment on the impl states this in full.

## The editor

A VST3 editor is an `IPlugView` the **edit controller** creates on demand. The
window it lives in is the same
[`PluginWindow`](crate::core::plugin_host::window) the CLAP host embeds into, so
both formats share the window plumbing, the remembered position, and the
key forwarding (`editor_keys.rs`) — `PluginWindow::new` registers itself,
so that came for free.

The open sequence, in the order the spec requires:

1. `controller.createView(kEditor)`.
2. `isPlatformTypeSupported("NSView")` — a plugin that says no gets no editor
   rather than a blank window.
3. `getSize` for the initial window size.
4. `PluginWindow::new` at that size, at the remembered position.
5. **`setFrame` before `attached`**, so a view that wants to resize itself
   during attach has somewhere to say so.
6. `attached(content_view, "NSView")`.
7. `getSize` **again** — some plugins only report a meaningful size once
   attached — and, if it changed, resize the window to match and tell the view
   with `onSize`. Skipping the `onSize` left Kontakt laid out at the 900-point
   fallback width inside its wider window until a mouse move made it look
   again.

Closing runs it backwards: `removed()`, then `setFrame(null)`, then drop the
window. **Closing destroys the view; it is never merely hidden.** A
hidden-but-alive editor keeps its animation timers running and measurably raises
idle CPU — the lesson from the CLAP host, and it applies identically here.

### Differences from the CLAP editor

- **There is no floating option.** A CLAP plugin may own its own OS window and
  many do; a VST3 view is always parented into one of ours. That makes this the
  simpler of the two paths — no `create_floating` branch, no plugin-initiated
  window close to detect.
- **Resize requests are answered on the spot.** CLAP's `request_resize` can
  be called from anywhere (including the audio thread), so only one made on
  the main thread is carried out at once; the rest are stashed in atomics and
  applied by the next `pump` (`130`). `IPlugFrame::resizeView` is always a
  UI-thread call, and the plugin expects it carried out by the time it returns:
  `HostPlugFrame` resizes the window, then calls `onSize` on the view — the
  order the spec gives, and what Steinberg's editor host does.

  The frame reaches the window through a `Weak<PluginWindow>` set just before
  `attached`; the editor holds the only strong `Rc`, so closing still drops the
  window, and a request with no live window returns `kResultFalse`. A request
  made from inside the plugin's own `onSize` is refused rather than recursed
  into. An earlier version deferred the whole thing to the next frame to avoid
  re-entering the editor; sharing the window instead of borrowing it removes
  that concern, and the deferral is what plugins are entitled not to expect.
- **`pump` returns `None`, always.** CLAP has a host timer extension whose
  callbacks the host must drive, and the returned interval is what schedules
  them. VST3 has no equivalent — the view animates off the AppKit run loop — so
  there is nothing to schedule.

`pump` also acts on the title-bar close button (it never reaches the plugin:
`PluginWindow`'s delegate refuses the close and records it, so the view is torn
down with the window still on screen and the window dropped after, just as
with `⌘P`; a no-longer-visible window counts as closed too) and keeps the editor floating above the main window while
Stev is active and no project dialog is open (`editor_level`), both
exactly as the CLAP editor does.

## Single- vs dual-component plugins

**This distinction decides how much work the host has to do, and getting it
wrong produces a bug that looks like anything but a host bug.**

A VST3 plugin comes in one of two shapes:

- **Single-component** — one object implements both `IComponent` and
  `IEditController`. Moving a control in the UI mutates the very state `process`
  reads, so the sound follows with no host involvement at all. Repro-1 is one.
- **Dual-component** — the processor and the controller are *separate objects*
  that share nothing. Everything that has to cross between them goes through the
  host. Spire and Serum 2 are both like this.

**You cannot tell which a plugin is from the outside**, and guessing is a
mistake this file made once already — Serum 2 was assumed single-component
purely because it made sound. The only reliable test is whether
`component.cast::<IEditController>()` succeeds (single) or
`getControllerClassId` is needed (dual), which is what `obtain_controller` does.

For a dual-component plugin the host owes it two channels, and Stev
initially had neither:

1. **Parameter changes**, via `IComponentHandler::performEdit` → the host queues
   them → they arrive as `ProcessData::inputParameterChanges` in the next block.
   This is [`params`](super::params).
2. **Messages**, via `IConnectionPoint` — but a plugin *cannot allocate an
   `IMessage` itself*. It asks the host through
   `IHostApplication::createInstance`, and a host that declines silently removes
   the channel. This is [`message`](super::message).

The symptom of missing these is precise and thoroughly misleading: the plugin
loads, the editor opens, the preset browser works, every control in the UI
updates and shows the right values — **and the sound never changes**, because
only the controller ever heard about any of it. Nothing errors. Nothing logs.

**The two channels are independent, and a plugin may need either.** That is not
a theoretical point — the two plugins that forced this work each needed a
different one:

| Plugin | `createInstance` calls at load | What was broken | Fixed by |
|---|---|---|---|
| **Spire** | 0 | Loaded and played, editor and preset browser both worked, but the sound never left the init patch | `params` — the `performEdit` bridge |
| **Serum 2** | 3 | Would not load at all | `message` — host-created `IMessage`/`IAttributeList` |

Implementing only the one that explained the symptom in hand would have left the
other plugin broken, with no hint as to why. Both are host obligations the spec
states plainly; neither is optional.

Worth knowing when the next plugin misbehaves: a dual-component plugin that
won't load is probably being refused something by `createInstance`, and one
whose UI works but whose sound is stuck is probably missing the parameter
relay. Neither reports an error.

### The parameter bridge

`performEdit` is a UI-thread call and `process` is on the audio thread, so the
crossing is an `rtrb` ring — the same reasoning as every other audio-thread feed
here, since a `crossbeam_channel` may allocate inside `pop`.

- The producer is behind a `Mutex`. Not for the audio thread's sake — it never
  touches it — but because `performEdit` is *specified* as UI-thread and
  plugins have been known to report from their own workers, where a `RefCell`
  would panic and a mutex merely serialises.
- Every change lands at **sample offset 0**. `performEdit` carries no timing
  information; it is a gesture, not an automation curve.
- Repeated changes to one parameter within a block **collapse to the latest**. A
  knob drag emits many; the plugin should see one queue holding where it ended
  up.
- The queue pool is pre-allocated (`MAX_PARAMS_PER_BLOCK` = 512), so a preset
  load that touches hundreds of parameters never allocates on the audio thread.
  When a block is full, `drain_ui` stops (it peeks before it pops) and the rest
  stay in the ring for the following blocks, in order — a preset loaded from
  the plugin's own UI can send thousands of `performEdit`s at once. Stopping
  also caps what a burst of distinct parameters costs one block in the linear
  dedupe scan (repeats to parameters already in the block still drain). Only a MIDI CC that finds the
  block full is dropped; it has no ring to wait in.
- A sleeping voice is woken while the ring is non-empty
  (`Vst3Voice::wake_on_request`, via `ParamReceiver::ui_pending`). Without that,
  a knob turned while the voice slept — or the tail of a carried-over burst —
  would reach the processor only with the next note, and a ⌘S in between
  would save the processor's stale state.

### Parameter knobs

The knob panel drives a VST3 plugin's parameters by ID (`archive/400-parameter-knobs.md`; the format-neutral side is `130` § What it does). Everything rides on the objects above:

- **Names and defaults** come from `getParameterInfo` over every index, at load (`component::parameter_infos`): the title and `defaultNormalizedValue` by `ParamID`, with the index each was read at, kept in `Vst3Editor::parameters`. The same map names the MIDI map's targets in the load's log line. **Read again** (2026-12-16): the whole list when `restartComponent` says `kParamTitlesChanged` or `kReloadComponent` (`ComponentHandler::params_stale`, taken in `take_parameter_gestures`), and one parameter at the start of every turn of it, which the knob panel asks for (`InstrumentEditor::refresh_parameter`, the choice in `refresh_for`, unit-tested: one `getParameterInfo` at the parameter's index, the whole list if the index holds another ID now, nothing for an ID not in the list, so a hidden parameter's turns never cost a full read). The turn's start is there because Omnisphere names its host-automation slots (`Spec 8`) only once a control is given one in its own menu (Enable Host Automation), and the knob kept the slot's load-time name. The MIDI map's names stay as logged at load.
- **Values** are `getParamNormalized` on the edit controller, read each frame the panel draws (`Vst3Editor::parameter_value`). A preset change, a turn in the editor and Stev's own set all show, since each ends on the controller.
- **Setting one** (`Vst3Editor::set_parameter`) tells the controller first, `setParamNormalized`, so the plugin's editor follows, then the processor through the same parameter ring the editor's own turns use (`ParamSender::send`, § The parameter bridge): at sample offset 0 of the next block, waking a sleeping voice. Both halves of a single-component plugin get it the same way.
- **Playing one** (`Vst3Voice::queue_param`, a track's recorded move) goes straight into the block's `HostParameterChanges` on the audio thread, placed on its sample: a queue's one point now carries a sample offset, the last change's when a parameter moves twice in a block. A mapped MIDI CC takes the same path with its own offset; the editor's turns stay at offset 0, having no timing to give. `Vst3Editor::follow_parameter` then tells the edit controller with `setParamNormalized` under the `host_edit` guard, so the editor follows, without sending the processor anything; `set_parameter` is that plus the ring.
- **The editor's turns** already arrive at `beginEdit` / `performEdit` / `endEdit`. `ComponentHandler` now also hands a copy to the knob panel (`ParameterGesture::Begin` / `Move` / `End`, an unbounded channel the editor drains each frame) and wakes the UI through the app's egui context, so the knob follows at once; `restartComponent` wakes it too, for a preset that moved a knob's parameter, and with `kParamValuesChanged` reports `ParameterGesture::ValuesChanged`, which the unsaved prompt counts (`060` § Unsaved changes; `install_editor` drops what the load itself reported). `beginEdit` reported each control's own ID and title before any value moved, in both Spire (`macro1`, ID 714) and Serum 2 (`HIGH BOOST`, ID 7000000) — the probe behind `400` § Background — which is what assigning a knob by turning the control rests on. `Begin` and `Move` carry `monotonic_nanos` at the call, since the frame that handles them is later and a take wants when they happened. `Begin` also carries where the parameter stood: by the time the frame runs, the first `performEdit` has moved it, and a click that jumps a control would lose its start value. So the handler keeps an uncounted pointer to the edit controller (`remember_controller` at load, `forget_controller` in `component::terminate_halves`, before the controller goes; a counted one would be a cycle, as the controller holds the handler) and reads `getParamNormalized` in `beginEdit`.
- **The dirty flag** (issue #4): `ComponentHandler` also implements `IComponentHandler2`. `setDirty(true)` sets a flag that `take_gestures` reports as one `ParameterGesture::ValuesChanged` a frame, however often it is called, which the unsaved prompt counts (`060` § Unsaved changes); `setDirty(false)` is ignored, and `requestOpenEditor` is refused (`kNotImplemented`: an editor opens only on `⌘P`); `startGroupEdit` / `finishGroupEdit` are accepted and ignored, since each change in a group still comes through `performEdit`.
- **No echo** (`400` decision 6): a plugin may answer `setParamNormalized` with a `performEdit` of its own. `ComponentHandler::host_edit` is set around Stev's `setParamNormalized`, and `report` drops whatever arrives meanwhile, so Stev's own move is never read as the user's turn (the change still crosses to the processor). A plugin that reports it later, from a timer, isn't caught.

## State persistence

VST3 splits state in two and a host is expected to keep **both**:

- `IComponent::getState` — the processor's state. This is the sound.
- `IEditController::getState` — whatever the UI wants to remember that is not a
  parameter (the open page, a zoom level, a browser filter).

**…but only when the controller is a separate object.** On a single-component
plugin `IEditController::getState` *is* `IComponent::getState` on the very same
object, so treating the two halves independently stores the plugin's state twice
and, on restore, applies it three times (`setState`, `setComponentState`,
`setState` again) — none of which the spec asks for. Fixing it halved those blobs
(Repro-1 12807 → 6410 bytes).

`controller_has_own_state` is the single rule both `capture` and `apply` consult,
deliberately one function rather than a condition written twice — they must
agree, and the failure when they don't looks nothing like a state bug.

Both halves go into one blob so the rest of Stev keeps seeing a plugin's
state as a single opaque `Vec<u8>`, the same shape CLAP's blob has, in the same
base64 field of the `.stev`. The container is `MSV3` + a version byte + two
length-prefixed halves; anything that is not a well-formed blob of a known
version is **refused**, and the plugin loads at its defaults. A wrong preset is
worse than no preset.

**Restore order is fixed by the spec**, and `apply` follows it exactly:

1. `component.setState(stream)` — before activation.
2. **`component_stream.rewind()`**, then
   `controller.setComponentState(stream)` — *the same bytes*, so the UI ends up
   showing what the processor is actually doing. The rewind is not optional: the
   plugin's own `setState` leaves the cursor at the end, and a controller handed
   an exhausted stream silently restores nothing and reports no error.
3. `controller.setState(controller_stream)` — its own state, if any.

### Teardown order, and why it is not cosmetic

`Vst3Editor::terminate` runs strictly backwards from `load`:

1. `setProcessing(false)`
2. `component.setActive(false)`
3. **disconnect both connection points**
4. `controller.terminate()`, skipped for a single-component plugin, whose
   controller is the component (terminating it twice was a bug until #53's
   branch)
5. `component.terminate()`

An earlier version terminated the controller *first*, while the component was
still active and the two were still connected, and never disconnected at all.
That reproducibly segfaulted u-he's Repro-1 and Repro-5 — they are entitled to
assume a host tears down in the reverse of the order it built up. It went
unnoticed through two phases because the probes of the time never terminated a
plugin at all.

Steps 3 to 5 are `component::terminate_halves` (which first clears the
component handler's pointer to the controller), shared with a **load that
fails** after the component is initialised: no `IAudioProcessor`, a controller
that throws as it is made, a preset the plugin throws on, too many channels,
or a refused `setupProcessing` or activation (#59). That load disconnects and terminates
what it initialised before the last `release`, as a removal does, rather than
dropping a plugin that is still initialised; a plugin may free threads, files
or a licence session only in `terminate`, and one that just threw is in no
known state. No `setActive(false)`: activation is the load's last step, so a
failure before it leaves the plugin inactive. A component or controller whose
own `initialize` failed is released without a `terminate`. A throw in the
cleanup is logged and the cleanup carries on, and the load's own error is the
one reported. The Thrower fixture's `terminate` prints
`thrower: terminated` to check this by hand
(`fixtures/plugins/thrower/README.md`).

## MIDI, and the three ways VST3 splits one stream

CLAP takes MIDI 1.0 bytes verbatim (only notes become native events, and only
on a plugin that accepts them, `130` § Native CLAP notes). VST3 has no general
MIDI input at all, and
one incoming stream fans out three ways:

| MIDI | Becomes |
|---|---|
| note on / note off | a typed `Event`, carrying a `noteId` |
| poly key pressure | a typed `Event`, carrying the *sounding* note's id |
| CC, channel pressure, pitch bend | a **parameter change** |
| anything else (program change, …) | dropped |

The third row is the awkward one and the reason this took its own phase. A VST3
plugin does not receive controllers. It exposes *parameters*, and tells the host
through `IMidiMapping` which parameter each controller ought to drive. So a mod
wheel does nothing at all unless the host asks that question and rewrites every
CC into automation on the answer.

`MidiMap` asks it once at load — 16 channels × 130 controllers, ~2000 vtable
calls — so the audio thread is left with an array index. The 130 is MIDI's 128
controllers plus VST3's two synthetic ones, `kAfterTouch` and `kPitchBend`,
which exist precisely because those messages have no CC number.

The load logs the answer at `info`: how many channel/controller pairs are
mapped, and channel 1's assignments by parameter title (`CC 1 → Mod Wheel, …`),
so which CCs reach a plugin can be read from
`~/Library/Logs/stev/stev.log` without a debugger.

Changes go into the same `params::HostParameterChanges` the UI relay fills.
That is why `ParamReceiver::reset` is called from `clear_events` at the **end**
of a block rather than at the start of `render_block`: CCs are pushed in during
the mixer's event dispatch, which runs first, and resetting later would throw
them away.

### `kResultOk` does not mean "mapped"

A plugin may report success from `getMidiControllerAssignment` and still write
**`kNoParamId`** (`0xFFFFFFFF`), meaning "this controller drives nothing".
Cthulhu does exactly that, for all 130. Taking the sentinel at face value routes
every CC to parameter `0xFFFFFFFF`. `assigned_param` is the one-line filter that
catches it, and it exists as a named function so it can be tested.

Measured across the installed collection: every plugin answers all 130 queries,
but Cthulhu's are all the sentinel (0 real mappings) and Spire maps only 12.
The rest map the full set.

## Known caveats

- **A cold scan still blocks VST3 plugins from appearing** for its duration —
  seconds on a small collection, up to a minute on a large one — and a project
  loaded before it lands (whose `sync_instruments_to_tracks` looks the plugin up
  in the catalog) will not find its plugin. The cache means this is a
  once-per-install cost rather than a once-per-launch one, and the catalog is
  delivered per format so CLAP plugins never wait for it. Not fixed: the
  project-load race.
- **`moduleinfo.json`** — the VST3 3.7.5+ manifest that exists precisely so
  hosts need not load the binary — would make a cold scan nearly free, but only
  9 of the 62 bundles measured here shipped one. Worth revisiting as a fast path
  *before* falling back to a child process, not as a replacement for it.
- **Sorting is by name across formats**, not grouped by format, so a plugin
  installed as both CLAP and VST3 appears as two adjacent rows distinguished
  only by the format tag. Deliberate — the user is looking for a name.
- **`bundleExit` is trusted to be safe to call.** It is by spec (the module
  refcounts the entry/exit pair) and every host does it, but a
  badly-behaved plugin could in principle misbehave here. A bundle that exports
  no `bundleExit` is simply left loaded.
- **A plugin that refuses to instantiate, throws while it loads (§ A plugin
  that throws), or kills the process, takes its track with it.** Measured across the installed collection: 15 of 17 classes
  instantiated and 11 produced audio from a note-on; the silent ones (Kontakt,
  Reaktor, DecentSampler) are correctly silent with no library loaded, and
  Cthulhu is a MIDI effect. Omnisphere's `createInstance` fails deterministically
  — handled as a load error, not a crash, most likely wanting authorization or a
  fuller host environment. The VST3 build of OsTIrus calls **`exit(0)`**
  somewhere in its own load path — a deliberate exit, not a crash, reproducible
  and at no consistent point. Nothing an in-process host can defend against, and
  its CLAP build is unaffected. Out-of-process *hosting* (not just scanning) is the only real
  answer, and is not planned.
- **Pitch bend is 14-bit and centre must land exactly on 0.5** — a pitch wheel
  that rests slightly sharp is immediately audible. The LSB-then-MSB assembly is
  pinned by a test, because getting it backwards still yields plausible numbers.
- **Note-offs must carry their note-on's `noteId`.** Handled by `NoteIds`, but
  it is the sort of invariant that is easy to break: a plugin that keys voices
  by id leaves the note sounding forever if they disagree. The table is per
  `NoteSource` (clip, live, audition), a tag `VoiceMessage::Midi` carries from
  the feeds to `queue_midi`: a live key over a clip's note of the same pitch is
  two notes, each ended only by its own off, so a plugin keying voices by id
  doubles them, as a DAW does, and neither cuts the other. A plugin keying by
  pitch lets one off end both, and that's the plugin's choice. Within one source
  a note-on over a key still sounding releases the old note first
  (`displaced_note_off`), so a source's single off closes the key, which is all
  `InstrumentNotes` sends on a stop. A note-on at velocity 0 counts as a
  note-off, per the running-status convention.
- **A plugin with no edit controller gets no editor**, and one whose view
  declines `NSView` gets none either. Both are logged and leave the instrument
  playing; neither is an error the user sees. Measured across the installed
  collection, every plugin that has a controller supports `NSView`.
- **Three plugins report a degenerate `0x0` view size** before attach —
  Kontakt 8 (whose `getSize` fails outright), Omnisphere and Spire. They open at
  the 900×600 fallback and are resized by the post-attach `getSize`, which is
  why that second query — and the `onSize` after it — is not optional.
- **Massive X's `createView` did not return** within 25 s in a bare test process
  with no `NSApplication`. Whether that reproduces inside the running app is
  unknown — the app does have a live `NSApp`, but `show()` is called
  synchronously from the UI thread with the run loop not pumping, so a view that
  needs the run loop to make progress would hang there. Nothing in the host can
  defend against a synchronous COM call that never returns. Worth checking
  first if an editor ever appears to freeze the app.
- **A plugin may restore its sound without restoring its browser UI, and that
  is not something a host can fix.** u-he's Repro-5 recalls the right patch and
  opens the right preset category, but its browser does not show the preset as
  *selected*. Verified identical in Ableton Live, so it is the plugin's own
  state handling, not Stev's. Worth remembering as a shape: a restore that is
  right in every audible respect and wrong in a cosmetic one is far more likely
  to be the plugin than the host — the cheap test is another host, or the same
  plugin in its other format.
- **A byte-identical state round-trip is not guaranteed, and not a bug.**
  Measured across the installed collection, 15 of 16 plugins report state and
  accept it back (OsTIrus is the exception — it exits the process, see below);
  9 return byte-identical bytes on a re-capture and 6 do not (Cthulhu,
  DecentSampler, Kontakt 8, Omnisphere, Spire, TAL BassLine 101).
  Plugin state routinely embeds timestamps, seeds, cached paths and UI state, so
  a differing re-capture says little either way. What the probe does establish is
  that `getState` produces data, `setState` accepts it, and the plugin survives
  both — not that the sound is identical. Only using it proves that.
- **`HostAttributeList::getBinary` hands back a borrowed pointer** into the
  stored `Vec`, valid only while that attribute list lives. That is the
  ownership the VST3 API specifies, but it means a plugin that stashes the
  pointer past the message's lifetime reads freed memory. Nothing can be done
  about it from this side.
