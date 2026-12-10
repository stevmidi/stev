# The VST3 Host on Windows

**Status: drafted and agreed 2026-12-10; phase 1 built (not yet hand-tested on Windows, its probes and measurements not yet run). Four phases. Issue: #52.** Stage 3 of `260` § A suggested path: VST3 instruments on Windows 11, with their editors, so Windows does what macOS does and isn't only a MIDI Out sequencer. CLAP follows once VST3 works (decision 2). The goal behind it (decided 2026-12-10): **Windows becomes a fully supported platform, like macOS, with a Windows release downloadable from the website.** This design is the plugin host's part of that; the release itself is stage 4 (§ What it does not do). Read `130` (the format-agnostic host) and `180` (the VST3 module) first. This file is only about what changes on Windows.

## Background

Stage 2 is done: Windows 11 passed the smoke test on 2026-12-10, MIDI Out timing is measured and fixed (`260` § Timing), and loopMIDI stands in for the virtual port. Off macOS, though, the whole `plugin_host` module is compiled out, so a Windows user can't hear anything without external gear or the GS Wavetable Synth. That's the largest gap left, and `260` names Windows as the place to start: most musicians and most VST3 plugins are there.

Most of the host already doesn't care which OS it runs on. The mixer, voices, scheduling, transport snapshot, catalog merge, persistence, export, meters and note ids are plain Rust over cpal (`130` § Format-agnostic core), and the VST3 module's COM work (load sequence, the `Send` split, buses, `ProcessData`, events, `IMidiMapping`, state, the parameter bridge) is the same API on every OS. The `vst3` crate's bindings are generated for Windows too. What ties the host to macOS is a short list of glue, counted from the code on 2026-12-10:

| Glue                             | macOS today                                                                                                  | Where                                           |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------ | ----------------------------------------------- |
| Loading a module                 | `CFBundle`, `bundleEntry(CFBundleRef)` / `bundleExit`                                                        | `vst3/module.rs`                                |
| Where plugins are                | `/Library/Audio/Plug-Ins/VST3` and `~/Library/…`                                                             | `catalog::install_roots`                        |
| The scan child                   | out of the Dock (`Prohibited`, the Qt variable), ends with `libc::_exit`                                     | `vst3/child.rs`                                 |
| The editor window                | an `NSWindow` whose content `NSView` the plugin is attached to; positions as `NSPoint`                       | `window.rs`, `vst3/editor.rs`, `clap/editor.rs` |
| Keeping it above the main window | `NSWindow` levels from `editor_level`                                                                        | `window.rs`                                     |
| Keys from an editor              | the responder chain up to `EditorWindow`'s `keyDown:`, and an `NSEvent` local monitor for the project chords | `editor_keys.rs`                                |
| eframe's GL context              | taken back each frame from plugins that leave theirs current                                                 | `view/appkit.rs` (`MainGlContext`)              |
| Quit                             | `HostShutdown`, then `libc::_exit` so no plugin's static destructors run                                     | `shutdown.rs`, `Display::on_exit`               |
| Audio-thread help                | workers join the device's `os_workgroup`                                                                     | `core/audio/workgroup.rs` (`170`)               |
| The gate itself                  | `cfg(target_os = "macos")` on the module and ~140 sites in 42 files                                          | everywhere                                      |

## Decisions

1. **Windows 11 on x86-64 only.** Windows 10 is out of support, and the timing work was measured on 11 (`260`). ARM64 Windows (`arm64-win` / `arm64x-win` bundles) waits until someone has the machine and plugins built for it.
2. **VST3 first, then CLAP** (decided 2026-12-10). On Windows nearly every instrument ships as VST3, and many only as VST3. CLAP is cheap once the window and the gate are done (`clack-host` is cross-platform and the CLAP GUI extension has a `win32` API). Phase 4 builds it once phases 1–3 work, so a Windows release has both formats, as macOS does.
3. **One gate: a `plugin_host` cfg, set by a build script.** Writing `any(target_os = "macos", target_os = "windows")` at ~140 sites would be hard to read and easy to get wrong. A `build.rs` emits `cargo::rustc-cfg=plugin_host` for macOS and Windows (and `cargo::rustc-check-cfg=cfg(plugin_host)`, so a typo is a warning). It needs no crate. `cfg(plugin_host)` then means "this build has the plugin host", and `target_os` is kept for what really is per-OS: the glue in the table. The `allow(dead_code)` attributes `080` § Agentic Editing describes become `cfg_attr(not(plugin_host), …)`. Linux stays without the host and keeps compiling it out.
4. **The glue goes behind one API per piece, with a file per OS.** `window.rs` becomes `window/{mod,macos,windows}.rs`, and the same for module loading, the scan child's process setup and the editor keys. The shared API speaks in neutral types (a window position as `egui::Pos2` in logical points instead of `NSPoint`), so `vst3/editor.rs` and `clap/editor.rs` stay format code with no OS in them. This is the "keep the `cfg` boundary clean" rule of `260` § Rules for a port.
5. **Windows APIs through `windows-sys`**, already a dependency on Windows (`260` § The fixes, the fourth). New features only: `Win32_UI_WindowsAndMessaging`, `Win32_System_LibraryLoader`, `Win32_Graphics_Gdi`, `Win32_UI_HiDpi`, `Win32_System_Com`, `Win32_System_Diagnostics_Debug` (`SetErrorMode`). No new crate, so `deny.toml` and the notices don't change.
6. **Audio is WASAPI through cpal, as today.** ASIO is not part of this design. cpal's ASIO backend builds against Steinberg's ASIO SDK, whose licence (GPLv3, or a signed proprietary agreement) doesn't fit `080` § Licensing, so it would need a decision of its own. WASAPI's latency is measured in phase 1. If it's too high to play through, that is a finding to raise, not a reason to bring in ASIO quietly.
7. **The same promises as macOS, measured the same way.** The VST3 probes behind `180`'s numbers (instantiate, a note-on making sound, state round-trip, the MIDI map, the editor's size) are run against the Windows collection, and the results go into `180` § Known caveats beside the macOS ones.

### Loading a module (phase 1)

8. **A Windows `.vst3` is a DLL, in one of two layouts.** The bundle layout (SDK 3.6.10 and later) is a folder `Name.vst3/Contents/x86_64-win/Name.vst3`, where the inner file is the DLL. The older layout is a single DLL file named `Name.vst3`. Both are still installed, so the walk accepts both: a `.vst3` directory resolves to its `Contents/x86_64-win/` DLL, and a `.vst3` file is the DLL itself. `catalog::collect_bundles` today only takes directories.
9. **`LoadLibraryExW` with `LOAD_WITH_ALTERED_SEARCH_PATH`**, on the absolute path, so DLLs the plugin keeps beside its own are found. Then the optional `InitDll()` export (Windows' `bundleEntry`, taking no argument), `GetPluginFactory`, and on unload the optional `ExitDll()` and `FreeLibrary`. `with_module` and `cached_module` keep their lifetimes (`180` § The scan unloads every module): the scan unloads, instantiation keeps the module for the life of the process.
10. **COM is initialised as a single-threaded apartment on the thread that loads and runs plugins.** Plugins assume the host did it, and some (JUCE among them) use OLE for drag and drop in their editors. In the app that is the eframe main thread, where winit already calls `OleInitialize` for file drops. The load path checks the apartment once and logs if it isn't STA, and the scan child calls `OleInitialize` itself before it loads anything.

### Where plugins are (phase 1)

11. **The roots are the spec's:** `%COMMONPROGRAMFILES%\VST3` (`C:\Program Files\Common Files\VST3`, where nearly every installer puts them) and the per-user `%LOCALAPPDATA%\Programs\Common\VST3`, read from the environment and known-folder APIs, never hard-coded drive letters. `install_roots` becomes per-OS. Phase 4 adds CLAP's `%COMMONPROGRAMFILES%\CLAP` and `%LOCALAPPDATA%\Programs\Common\CLAP`.
12. **The scan cache is keyed on the DLL file's modification time and size, not the folder's.** On NTFS a folder's time changes only when an entry directly in it is added, removed or renamed. An installer that overwrites `Contents\x86_64-win\Name.vst3` in place leaves the bundle folder's time alone, so a folder key would keep a stale entry after an update. The same key is then used on macOS too (the bundle's executable), which `CACHE_VERSION` covers with a bump.
13. **`moduleinfo.json` stays out of scope.** `180` § Known caveats already counts it as a later fast path; nothing about Windows changes that.

### The scan child (phase 1)

14. **The child's process setup is per-OS; the protocol is shared.** `SCAN_FLAG`, one child per bundle, the result file, `SCAN_TIMEOUT` and the cache are as `180` § Scanning runs out of process. On Windows:
    - the parent spawns it with `CREATE_NO_WINDOW`, so Stev, a console-subsystem binary today, doesn't flash a console per bundle;
    - the child calls `SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX)` first, so a plugin that crashes takes only the child, with no "Stev has stopped working" dialog for the user to dismiss;
    - the child ends with `TerminateProcess` on itself, not `libc::_exit`. On Windows `_exit` still runs `ExitProcess`, which calls every loaded DLL's detach routine and so each plugin's static destructors, the very failure the child's ending exists to avoid (`180` § The design).
    - The Dock workarounds have no Windows counterpart and stay macOS-only.

### Quitting (phase 1)

15. **Quit ends the same way as on macOS: shutdown, then a hard exit.** On Windows `eframe::run_native` returns when the window closes, and `main` would then drop the leaked voices and run each plugin DLL's detach routine under its own threads. `Display::on_exit` keeps doing `HostShutdown` as it is, then flushes the log and ends with `TerminateProcess`, as macOS ends with `_exit` (`130` § App-exit shutdown). `shutdown::exit_now` becomes the one per-OS function both platforms call. The `std::process::exit(0)` fallback in `main` is gated on `plugin_host`.

### The editor window (phase 2)

16. **The editor lives in a top-level Win32 window of Stev's own**, registered once as a window class, whose client area is the parent `HWND` the plugin attaches to (`IPlugView::attached(hwnd, "HWND")`; `isPlatformTypeSupported("HWND")` first, as with `NSView`). The plugin's view becomes a child of it. The window is created and destroyed on the eframe main thread, where winit's message loop already dispatches every window of the thread, so its window procedure runs without a loop of our own. The open sequence, the second `getSize`, the resize answered on the spot, the remembered position and destroy-never-hide are all as `180` § The editor; only the window behind `PluginWindow` changes. No resizable frame, as on macOS (issue #8's decision).
17. **"Above the main window" is window ownership.** The editor window is created _owned_ by eframe's `HWND` (from `raw-window-handle`). Windows keeps an owned window above its owner, hides it when the owner is minimised and shows it again on restore, which is what macOS's level dance in `editor_level` approximates. While the main window shows a dialog the user must answer, the editor gets out of its way as on macOS (`130`; agreed 2026-12-10): it is moved behind the main window by dropping ownership for that time and restoring it after. A dialog hidden behind an editor is a trap: it holds the keyboard, so keys typed at the editor seem to do nothing and the app looks frozen. Phase 2 checks that this behaves; if it doesn't, the fallback is to move the editor off the dialog's rectangle, never to hide it with its view alive.
18. **Scaling is told to the plugin.** Windows, unlike macOS, leaves scaling to the plugin: a VST3 view on Windows expects `IPlugViewContentScaleSupport::setContentScaleFactor` with the monitor's scale, before `attached` and again when the window moves to a monitor with another scale (`WM_DPICHANGED`). winit makes the process per-monitor DPI aware, so without it an editor on a 150 % display comes out small. Window sizes cross the shared API in logical points (decision 4), and the Windows window converts to pixels.
19. **eframe's GL context is checked before anything is built for it.** On Windows a GL context is current per thread through WGL, and glutin's WGL backend compares the thread's current context with its own, so eframe should take its context back by itself, unlike on macOS (`130` § Main-thread GL context). Phase 2 tries Kontakt 8 and FM8 (the plugins that showed it on macOS) and adds a Windows `MainGlContext` only if the main window goes black.

### Keys from an editor (phase 3)

20. **Probe first, as macOS did.** With an editor focused, Windows sends keys to the plugin's child window and nothing passes up by itself: there is no responder chain. Some plugin frameworks forward the keys they don't use to the parent window (JUCE is said to), some swallow them, some never take focus. A logging probe in the editor window's procedure (`WM_KEYDOWN` / `WM_SYSKEYDOWN` that reach it, and from which child) is run against the Windows collection with a focused knob and a focused text field, as `130` § Known caveats records for macOS. The design of the routes waits for what it shows.
21. **The routes, if the probe shows what's expected.** The same two routes as `editor_keys.rs`, behind its existing queue (`take_editor_keys`), so everything after the queue is shared:
    - **Typed keys the plugin passes up** arrive in the editor window's procedure and are queued as a `KeyPressed` with their real modifiers.
    - **The project chords** (`Ctrl+S`, `Ctrl+Shift+S`, `Ctrl+N`, `PROJECT_CHORDS` with Ctrl for ⌘, as the keymap already reads it off macOS) are taken ahead of the plugin by a `WH_GETMESSAGE` hook on the main thread only (`SetWindowsHookExW` with the thread's id, never a global hook), and only while the foreground window is an editor window: the counterpart of the `NSEvent` local monitor.
22. **No route forces a plugin to give up a key.** A plugin that swallows the keys it doesn't use keeps them, as on macOS and in any host. If the probe finds common plugins that swallow `Space`, the question of a host-wide `Space` goes back to the user rather than into this design.

### The audio thread (phase 1, measured)

23. **The audio-thread help on Windows is decided by measurement.** On macOS the workers join the device's workgroup and deliberately take no real-time policy (`170` § Audio workgroup). Windows' counterpart is MMCSS: cpal's WASAPI thread and the workers could join the _Pro Audio_ task, which the timing threads already do (`260` § The fixes). Phase 1 runs `170`'s overrun table on the Windows laptop, a heavy project under `STEV_PROBE_LOAD`-style load, with the workers in no task and in _Pro Audio_, and logs whether cpal's own thread is in MMCSS. `DeviceWorkgroup` gets a Windows body only if the table says so; the default stays as macOS: workers with no priority.
24. **The latency the user plays through is measured and written down.** What buffer sizes the Audio tab offers on WASAPI shared mode, the stream's reported latency, and the clip schedule delay of one buffer (`130` § Known caveats) on the laptop's built-in output and a USB interface. Recorded in `260` beside the MIDI timing.

## What it does not do

- **No ASIO** (decision 6), and no exclusive-mode WASAPI unless phase 1's latency makes the case.
- **No Linux host.** Linux follows Windows (`260` § A suggested path), with its own design: X11 parenting, a thinner plugin ecosystem.
- **No out-of-process hosting.** A plugin that crashes or exits the process still takes Stev with it, as on macOS (`180` § Known caveats).
- **No VST2**, on Windows as anywhere (`080` § Licensing), however many Windows plugins still ship one.
- **No packaging.** The downloadable Windows release is stage 4 (`260`), designed on its own once this works, with its own decisions: the release workflow, `about.toml`'s targets (macOS only today), the GUI subsystem (`windows_subsystem = "windows"`, so no console window opens) and where logs go without one.

## Docs and tests the build owes

- **Tests**: the bundle-layout resolution (folder and single-file `.vst3`, a folder without `x86_64-win`), the Windows install roots from a given environment, the cache key on the DLL (a changed DLL under an unchanged folder rescans), the DPI conversion of a logical size. They are pure functions and run in CI's Windows job; the macOS tests that pin `/Library/…` paths become per-OS.
- **Every phase**: the build gate natively on Windows and the `--target` cross-checks from macOS (`260` § Rules for a port), since this moves `cfg` gates in 42 files.
- **Docs in the same change**: `130` and `180` lose "(macOS)" from their titles and gain a Windows section each where the glue differs; `000`'s thread table and module layout; `260`'s table rows _Sound_ and _Audio worker pool_, and stage 3 marked done; `080` § Agentic Editing for the `plugin_host` cfg; `CHANGELOG.md` under `Added`; the README's platform line. `280` § Platforms and § Not planned say plugins are macOS-only and that the author doesn't support Windows. They change when the goal is decided (2026-12-10): Windows is to be supported like macOS. Until stage 4 ships, they say Windows is being ported, with no promise yet to users (`260` § A suggested path: a stage is promised only once it's done).

## Phases

1. **A VST3 plays on Windows, without its editor.** The `plugin_host` cfg (decision 3), the host started on Windows, module loading (8–10), the roots and the cache key (11–12), the scan child (14), the quit path (15). A track picks a VST3 in the browser, plays clips and live notes, saves and restores its state, exports stems, and shows meters and the DSP load. `v` logs that the editor isn't there yet. The probes of decision 7 run here, and the measurements of decisions 23 and 24.
2. **The editor.** The Win32 `PluginWindow` (16), ownership and the dialog case (17), scaling (18), the GL check (19). With it the parameter knobs work (assigned by turning a control in the editor, `180` § Parameter knobs).
3. **Keys from an editor.** The probe (20), then the routes it supports (21).
4. **CLAP on Windows.** `clack-host` on Windows, the `win32` GUI API into the same window, CLAP's roots (decision 11). Floating CLAP GUIs as on macOS.

Each phase stands on its own and is hand-tested on the Windows 11 laptop before the next begins.

## Open questions

Decided 2026-12-10: Windows is to be supported like macOS, with a downloadable release (§ Status); CLAP follows VST3 in this design (decision 2); an editor drops behind the main window while a dialog shows, as on macOS (decision 17). Still open:

- **The Windows test set** (planned 2026-12-10, to be installed): Spire, Repro-5 and one Native Instruments plugin, FM8 or Kontakt 8. Each covers something the macOS host learned the hard way: Spire is dual-component and needs the parameter relay (`180` § Single- vs dual-component plugins), Repro-5 crashed on a wrong teardown order and restores its preset without its browser selection, and NI's Qt Quick editors caused the GL clash (decision 19). FM8 makes sound with no library loaded. Kontakt 8 is silent without one, but it is the harder test: its `getSize` fails before attach, it declares an infinite tail, and its `bundleEntry` starts Qt. None of the three is known to need host-created messages (`IHostApplication::createInstance`), which Serum 2 did on macOS, so a plugin that does (Serum 2, or the free Surge XT, which also has a CLAP build for phase 4) is worth adding when there's one to hand.
