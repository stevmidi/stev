# Porting to Linux and Windows

> **Archived 2026-12-11.** Stev is macOS only (`archive/640-macos-only.md`). The code this file describes was removed; the last commit with it is tagged `cross-platform-final`. Its macOS timing findings and the timing probe moved to `160-midi-out-offset.md` § Timing.

macOS is the supported platform (`280` § Platforms). Linux and Windows build and pass the tests in CI on every push to `main`, but nobody has checked that they *play* correctly, and Stev is a timing-critical app. The author doesn't plan to support them (`280` § Platforms), but ports are welcome (`CONTRIBUTING.md`). This file is for anyone who wants to take one on: what is macOS-only today, what matters most off macOS, how to measure it, a suggested path, and the terms (§ Rules for a port).

## What differs off macOS today

| Area | macOS | Linux / Windows | Where |
|---|---|---|---|
| **Sound** | a plugin host (CLAP, VST3) per track, plus MIDI Out | Linux: **MIDI Out only**, the whole `plugin_host` module is compiled out. Windows: VST3 plays, no editor yet (`630` phase 1, not yet hand-tested) | `main.rs`, `core/plugin_host/`, `130`, `630` |
| **The `"clock"` thread** | sleeps to an absolute `Instant` deadline one period after the last, spinning the last 100 µs | the same code; Windows 11 measured (§ What's left to measure): 1 ms on average, a few 3–9 ms stalls a run; Linux unmeasured | `core/timer.rs` |
| **The `"midiout"` wait** | `select!` timeout until 2 ms before a deadline, then 250 µs sleeps and a 500 µs spin | the same code, with a 3 ms window on Windows; Windows asks for a 1 ms system timer at start, without which it was up to ~15 ms late (§ Today, § What's left to measure); Linux unmeasured | `core/threads/midi_output.rs`, `core/thread_priority.rs` |
| **Thread priority** (`"clock"`, `"midiout"`) | time-constraint policy | Linux `SCHED_FIFO` 10 when `RLIMIT_RTPRIO` allows (no rtkit), Windows MMCSS "Pro Audio" (granted in every Windows 11 run); Linux unmeasured | `core/thread_priority.rs` |
| **Virtual MIDI port** (`Virtual: Stev`) | yes | Linux yes (`cfg(unix)`), Windows none: midir can't create one there; loopMIDI stands in (§ Windows: a virtual port with loopMIDI) | `core/midi/port.rs`, `output.rs`, `input.rs` |
| **MIDI hot-plug** | CoreMIDI client anchored to the main thread so new devices appear; an unplugged port is closed and reopened on its return | the same close and reopen, which Windows needs (its connection dies with the device); Windows 11 checked by hand 2026-12-10. The watcher sees an unplug only on its 2 s poll, so on Windows a device out and back within one poll stays dead until a relaunch: a fix would notice the dead connection itself (failed sends, the OS's device-change notifications). Linux never checked | `core/midi/port.rs`, `core/threads/midi_watcher.rs`, `000` § Threading Model |
| **Audio worker pool** | per-plugin render across cores | Linux: empty, nothing to render without the plugin host. Windows: as macOS, with workers at normal priority until `630` decision 23 is measured | `core/audio/engine.rs`, `170` |
| **Quit with unsaved changes** | ⌘Q rerouted through the window's close request, so the prompt runs | the window's close request; Windows 11 asks first (smoke test, 2026-12-10); Linux unchecked | `view/appkit.rs`, `060` § Unsaved changes |
| **Dragging a `.mid` in from the file manager** | the pointer is read from AppKit during the OS drag, so the ghost clip follows it | winit reports no pointer during a file drag: on Windows 11 the ghost stays put until the drop, and the drop lands where it's released (smoke test, 2026-12-10); Linux unchecked | `view/display/input/midi_drag.rs` |
| **Files** | library in `~/Documents/Stev`, `stev.log` and the overrun journal in `~/Library/Logs/stev`, settings and the recovery copy in `~/Library/Application Support/stev` | `dirs`' folders. Windows 11, checked 2026-12-10: library in `%USERPROFILE%\Documents\Stev` (under `OneDrive\Documents` when OneDrive backs up Documents), logs in `%LOCALAPPDATA%\stev\logs`, settings and the recovery copy in `%APPDATA%\stev`. Linux (unchecked): `~/Documents/Stev` (`~/Stev` with no XDG Documents folder), `~/.local/share/stev/logs`, `~/.config/stev` | `core/paths.rs`, `core/audio/journal.rs` |

Everything not in the table is shared code and behaves the same everywhere: the sequencer, capture, undo, persistence, the UI. The metronome click goes through `cpal`, which supports ALSA and WASAPI.

## What matters most

1. **MIDI Out timing.** Off macOS there is no plugin host, so MIDI Out is the only way Stev makes a sound, and its timing is the first thing a user judges. See § Timing; measure before fixing.
2. **A smoke test** (§ Smoke test), to find out what else is broken. Run on Windows 11 (2026-12-10), where only hot-plug was broken (now fixed); never run on Linux.
3. **Plugin hosting.** The host's core is format-agnostic (`InstrumentMixer`, `InstrumentVoice`, the merged catalog; `130`). What's macOS-only is the platform glue: where plugins are found (CLAP's search paths differ per OS; VST3 bundles are macOS-shaped, `180`), how an editor window is parented (CLAP's GUI extension has X11 and Win32 APIs alongside Cocoa), and the audio-thread work (`170`). This is the large one: open an issue before starting.
4. **The rest of the table**, as the smoke test finds them.

## A suggested path

Everything macOS has today, on Linux and Windows too, in stages that each stand on their own. It's a second and third platform, not a feature, and the ongoing cost matters more than the code. So a stage is promised to users only once it's done, and stopping after any stage leaves an honest state.

1. **Timing: measure the fixes.** The timing probe, the precise `"midiout"` deadline wait, the absolute-deadline clock timer and best-effort thread priority are built and were measured on macOS (2026-10-14). Windows 11 was measured on 2026-12-10, and its fix (asking for a 1 ms timer) is built and measured the same day. Linux is § What's left to measure, then fixing what it shows ([issue #6](https://github.com/stevmidi/stev/issues/6)).
2. **MIDI Out parity on Windows 11 and Ubuntu 24.04.** Run the smoke test (§ Smoke test) and fix what it finds: no virtual MIDI port on Windows (midir can't create one; loopMIDI documented, § Windows: a virtual port with loopMIDI), quit with unsaved changes, `.mid` file drag, MIDI hot-plug, and the library and log folders. When this lands, Stev is a MIDI Out sequencer on all three, with plugins on macOS only, and the README and `280` § Platforms and § Not planned say so.
3. **The plugin host, Windows first.** Windows has far more musicians and VST3 plugins. The host core is format-agnostic (`130`); what's needed is the platform glue: plugin search paths per OS, VST3 bundle layout (`180`), editor windows parented to Win32 (and X11 later), MMCSS as the workgroup join's counterpart (`170`), and expect another round of the GL-context clash with plugins that bring their own GL (NI, Qt). Linux CLAP/VST3 follows Windows; its plugin ecosystem is thin. The Windows design is `archive/630-windows-vst3-host.md` (agreed 2026-12-10).
4. **Packaging per OS** (an installer or archive per platform, as `archive/330-macos-app.md` does for macOS), only once stage 3 is solid.

## Timing

### Today

Measured on macOS with the probe below; Linux and Windows still traced from the code only:

- **The `"midiout"` wait was the bigger gap, and is fixed on macOS** (the first fix below). Every clip message used to wait for its intended instant plus the MIDI-output offset (`160`) in crossbeam's `select! … default(timeout)`, a condvar timeout: on an idle Intel Mac it was late by p99 1.26 ms, with 15% of messages over 1 ms. The fix sleeps the final 2 ms with Rust's `thread::sleep`, which on Windows 10 1803 and later uses a high-resolution waitable timer, so those sleeps should be sub-millisecond there without `timeBeginPeriod(1)`.
- **On Windows the `select!` timeout broke it** (traced from Rust 1.98's standard library, then measured 2026-12-10: up to 14.7 ms late in the probe, § What's left to measure, though not in the app). The far-off part of the wait, up to the precise window before the deadline, is still that timeout. On Windows it becomes a `WaitOnAddress` in whole milliseconds, which ends on the system timer tick: 15.6 ms by default, and per process since Windows 10 2004, so another app's `timeBeginPeriod` doesn't help. A wake-up up to ~15 ms late overshoots a 2 ms window entirely. **The fix** (built and measured 2026-12-10, the fourth below): Stev asks for a 1 ms timer at start (`request_fine_timer`, `core/thread_priority.rs`), and the window is 3 ms on Windows; the probe's lateness p99 went from 14 ms to 252 µs idle and 18 µs loaded.
- **The `"clock"` thread** (`core/timer.rs`) is now one absolute-deadline loop on every platform (the second fix below). Linux and Windows used to sleep *relative* to the end of each callback, so periods drifted and jittered. Tempo was never affected, because `Clock` credits musical time from real elapsed nanoseconds; tick granularity and jitter were.
- **Thread priority** is now requested for the two timing threads (the third fix below). Before it, no thread had real-time priority on any platform, and under load both timing threads were simply not scheduled for milliseconds at a time. The audio workers still take none: a time-constraint policy made their overruns several times worse (`170` § Audio workgroup).

### Measure first: the timing probe

Built 2026-10-14 (`src/core/timing_probe.rs`), to the design settled 2026-10-07. It gives each fix "before" numbers to beat, and the same run afterwards shows whether the fix worked.

- **An ignored test, not a mode of the app**: `#[test] #[ignore] timing_probe` in a new `src/core/timing_probe.rs` (`#[cfg(test)]`), after the `extract_picked_starts` precedent. Run it with `cargo test --release timing_probe -- --ignored --nocapture`. It never ships and never runs in CI, but can't rot, because CI's `clippy --all-targets` compiles it. Stev is a binary crate with no library, so an `examples/` program couldn't reach the real clock or `"midiout"` code. It needs no window, audio device or MIDI port, so it also runs over SSH. Release builds, because that's what users run; the report therefore prints with `println!`, the one sanctioned exception to the logging rule (the report on stdout is the point; `080` § Logging), noted at the call site.
- **Settings by environment variable** (the `STEV_CAPTURE_DIR` precedent): `STEV_PROBE_SECS` (default 60); `STEV_PROBE_LOAD=1` adds one busy thread per logical core at normal priority, standing in for a heavy session (raised priority only shows under contention, so every machine is measured idle and loaded); `STEV_PROBE_OUT` / `STEV_PROBE_IN` name the loopback ports. They match as a case-insensitive substring, unlike the app's exact-name selection, because the same interface has a different full name on each OS (ALSA appends client:port numbers). On macOS and Linux, `STEV_PROBE_OUT=virtual` loops through the probe's own virtual input instead, with no interface. On Windows the probe asks for the 1 ms system timer at the start, as the app does (the fourth fix); the `STEV_PROBE_TIMER_RES=1` switch that measured the 2026-12-10 runs with and without it is gone.
- **Priority, reported**: the probe installs a logger of its own that keeps every `warn!`, and the report says for `"clock"` and `"midiout"` whether the raised priority was granted or refused, and why. Otherwise a refused request (likely on a Linux live stick without `RLIMIT_RTPRIO`) would look like an ordinary run. Any other warning is printed under it.
- **Clock jitter**: the real platform `Timer` at 1 ms records the gap between firings. The same timer feeds `"midiout"`: each firing sends every message whose intended instant has passed, as the sequencer does on a tick. Report the **mean** as well as p50 / p99 / p99.9 / max, because a relative sleep loop drifts the mean itself above 1 ms, and the timer skips periods it missed under load rather than catching up, which also lifts the mean.
- **`"midiout"` lateness, from the real loop**, not a copy. The thread's loop moves into a function generic over the port it writes to: the app passes `MidiOutputConnection`, unchanged in behaviour, and the probe passes a recorder or a real port, so the deadline-wait fix changes the very code the probe measures. The probe feeds it as the sequencer does: messages stamped with an intended instant, the default offset (`MIDI_OUT_OFFSET_DEFAULT_MS`), a sequence number carried in the data bytes so every arrival is matched to its own deadline. Report p50 / p99 / p99.9 / max of *arrival − deadline*, the count over 1 ms, and any messages lost.
  - **Recorder mode** (the default, no ports set): a recorder stamps each write. It measures Stev's scheduling alone, the thing the fixes below change. The pattern is a three-note chord every 16th at 120 BPM plus single notes at random sub-millisecond phases, so deadlines don't all fall on whole milliseconds.
  - **Loopback mode** (both port variables set): writes to a real output port and listens on a real input, stamping arrivals with `Instant::now()` in midir's callback. That adds the OS MIDI stack and the driver both ways. With a USB MIDI interface, plug its Out into its own In, so the cable and USB are measured too. Send single notes at least 5 ms apart: a 3-byte message takes ~1 ms on a 31.25 kbaud DIN wire, and a chord would queue on the wire and measure the cable instead. That serialization is a constant, so compare across platforms and before/after rather than reading the absolute figure. Without an interface: on macOS and Linux, loop through the probe's own midir virtual port (`STEV_PROBE_OUT=virtual`); on Windows, loopMIDI or Windows MIDI Services' loopback provides the pair.
- **Output**: one table per run, headed with OS, architecture, core count, duration, load and mode. The percentile and summary maths is a pure function with its own `mod tests`.
- **On Windows, measure Windows 11.** Unlike 10, it stops honouring a process's timer-resolution request while that process's window is minimised or hidden, so the 1 ms timer (§ Today) must be checked on 11, in the app, with its window minimised.

### The fixes

In this order, each measured with the probe:

- **A precise deadline wait in `"midiout"`** (done 2026-10-14): inside 2 ms of the next deadline, poll the channels in 250 µs sleeps, then spin the last 500 µs, instead of trusting the `select!` timeout (`160` § The thread). On the Intel Mac, 30 s runs, lateness p50 / p99 / max:

  | Run | Before | After |
  |---|---|---|
  | recorder, idle | 284 / 1261 / 1293 µs | 1 / 11 / 20 µs |
  | recorder, loaded | 944 / 3102 / 4371 µs | 1 / 1497 / 4157 µs |
  | virtual-port loopback, idle | 625 / 1315 / 1407 µs | 39 / 116 / 156 µs |

  Under load the remaining tail is the thread not being scheduled at all, which is what the priority fix is for. On Windows the window is 3 ms (the fourth fix).
- **One absolute-deadline timer for every platform** (done 2026-10-14): an `Instant`-based sleep-to-target with a 100 µs spin tail replaced both `SleepTimer` and the macOS `mach_absolute_time` loop. Each target is one period after the last, so late wake-ups don't drift the period; a target already past (a stall of a whole period) re-anchors to now and fires at once, where the mach loop fired every missed period back to back. Ticks come out the same either way, since `Clock` credits real elapsed time and spreads a firing's ticks across it. On the Intel Mac it matches the mach loop: clock gap p99 / max 1197 / 1327 µs idle (mach 1186 / 1727), and 3.4–3.6 / 7.1–8.5 ms loaded across two runs each (mach 3.1–3.3 / 7.5–8.5 ms), with a mean of ~1.05 ms loaded because missed periods are skipped. The Linux gain is unmeasured; Windows 11's figures are in § What's left to measure.
- **Raise the clock and `"midiout"` threads' priority** (done 2026-10-14), best effort and hand-rolled, with no new crate (`core/thread_priority.rs`; each thread builds its own request beside the constants it derives from): macOS's time-constraint policy (clock: period 1 ms, computation 300 µs, constraint 1 ms; `"midiout"`: no period, computation 1 ms, constraint 2 ms; preemptible, so a thread that overruns its computation is demoted until it blocks); Linux `SCHED_FIFO` at priority 10, which needs `RLIMIT_RTPRIO` (an `audio` group) and is otherwise refused; Windows MMCSS "Pro Audio" (`AvSetMmThreadCharacteristicsW`). A refusal is logged in debug builds and the thread runs on. rtkit (D-Bus) was left out until a Linux probe run shows it's needed; `timeBeginPeriod(1)` became the fourth fix once Windows 11 was measured. A QoS class (user-interactive) was measured too and changed nothing on the Intel Mac. With every core busy, 30 s runs:

  | | Clock gap p99 / max | `midiout` lateness p99 / max | Loopback p99 / max |
  |---|---|---|---|
  | no priority | 3.4–3.5 / 6.9–7.5 ms | 1.9 / 4.5 ms | — |
  | time-constraint | 1000.1 µs / 1.005–1.017 ms | 4–7 / 11–18 µs | 62 / 107 µs |

  Idle, the clock gap is now p99 / max 1014 / 1038 µs (from 1186 / 1727), and recorder lateness p99 / max 27 / 31 µs. The audio-overrun run that ruled the policy out for the workers (`170` § Audio workgroup, the Serum 2 reference project under twelve `yes` processes) was rerun with it on and came out the same, so two more real-time threads, one spinning 10% of a core, don't compete with the audio callback measurably.
- **A 1 ms system timer on Windows** (built and measured 2026-12-10, from the Windows 11 runs in § What's left to measure): `main` calls `request_fine_timer` (`core/thread_priority.rs`) right after the log starts, before any timing thread. It opts the process out of Windows 11's rule of ignoring a hidden or minimised window's timer request (`SetProcessInformation`, `PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`; Windows 10 has no such rule and refuses the opt-out, logged only as `debug!`), then calls `timeBeginPeriod(1)`, never undone; a refusal is a `warn!`. The 1 ms tick alone still left the probe at p99 ~0.4 ms, because `dur2timeout` rounds the `select!` timeout up to a whole millisecond and the tick can add another, so on Windows `PRECISE_WINDOW` is 3 ms instead of 2 (`cfg`, so macOS stays as measured). The probe calls the same function on Windows, so its default run measures what the app does; its `STEV_PROBE_TIMER_RES` switch is gone. The `Win32_Media` feature of `windows-sys` is a normal dependency now (it was a dev-dependency for that switch). On the Windows 11 laptop, 30 s recorder runs, lateness p50 / p99 / max:

  | Run | Default timer | 1 ms timer, 2 ms window | 1 ms timer, 3 ms window (the fix) |
  |---|---|---|---|
  | recorder, idle | 5766 / 14006 / 14708 µs | 2.5 / 404 / 455 µs | 2.7 / 252 / 510 µs |
  | recorder, loaded | 8330 / 13257 / 13523 µs | 1.0 / 221 / 406 µs | 1.0 / 18 / 369 µs |

  None of the 960 messages was over 1 ms late, against ~780 on the default timer. Loaded, the 3 ms window brought p99 near the Mac's (4–7 µs loaded, 27 µs idle); idle, a few hundred µs of tail remain in a handful of messages (p99.9 = max with 960 samples). A likely cause is idle cores waking slowly from deep sleep states, as the idle clock's median gap of 1.03 ms suggests, but that is unmeasured. The raw reports are in `fixtures/timing/windows-timer-res.txt` (and the earlier runs in `win_test_results.txt`).
- **Same change**: `000` (the clock and `"midiout"` rows of the thread table), `160`'s jitter claim, and this file. All four fixes are in and measured on macOS and Windows 11; Linux is still to measure.

**Out of scope**: driver-timestamped MIDI output (CoreMIDI timestamps, Windows MIDI Services, ALSA sequencer queues). That's a per-platform rewrite of the output path, and belongs with external sync, which isn't planned (`280` § Not planned).

### What's left to measure

- **The machines:** Windows 11 natively and Ubuntu 24.04 from a live USB stick on the same machine, so the two are compared on the same hardware. An old low-power laptop makes a good worst case: run it plugged in, on the *High performance* power plan, cooled between loaded runs; a first release build may need `-j 2` on 4 GB of RAM. On the live stick nothing persists across a reboot: `apt install build-essential pkg-config libasound2-dev git`, install rustup (the pinned toolchain installs itself), and clone the repo.
- **Loopback hardware:** a USB MIDI interface with its Out plugged into its own In, on every machine.
- **Running it on Windows 11:** install the Visual Studio Build Tools ("Desktop development with C++"), rustup and Git, then clone the repo; the pinned toolchain installs itself on the first build. Plug in, on the *Best performance* power mode, and close other apps. In PowerShell, from the repo:

  ```powershell
  $env:STEV_PROBE_SECS = "30"
  cargo test --release timing_probe -- --ignored --nocapture          # idle
  $env:STEV_PROBE_LOAD = "1"
  cargo test --release timing_probe -- --ignored --nocapture          # loaded
  ```

  The probe asks for the 1 ms timer itself, as the app does; the 2026-12-10 runs below compared it with the default timer through a switch since removed. Then the same two with the interface looped back: `$env:STEV_PROBE_OUT = "UM-ONE"` and `$env:STEV_PROBE_IN = "UM-ONE"` (any substring of the port names; a missing port panics with the name it looked for). Check each report's `priority:` line says both threads were raised. `Remove-Item Env:NAME` clears a variable.
- **By ear, in the app:** `fixtures/timing/` holds three MIDI Out-only projects (steady 16ths on drums, chords under a 32nd arpeggio, eight tracks sounding together), written by `src/core/project/timing_projects.rs`, with a README on using them: through a USB MIDI interface into a trusted DAW on a second computer, listening for evenness, window in front and minimised. They are the in-app check of what the probe measures. The built-in *Microsoft GS Wavetable Synth* plays them with no setup, but adds a delay and unsteadiness of its own, so it answers the smoke test's question, not the timing one.
- **The app's output, measured:** a take of `1 Steady 16ths` recorded in that DAW and exported as `.mid` is read back by `midi_timing` (`src/core/project/midi_timing.rs`, an ignored test like the probe; how to run it is in the README). It fits a steady grid to the hats, so neither the DAW's tempo nor the two machines' clocks matter, and covers what the probe can't: the app as run, the cable and the receiving computer's input. Without a DIN coupler for the probe's hardware loopback, this stands in for it.
- **The baseline**, filled in from the runs:

  | Machine | Load | Clock mean / p99 / max | `midiout` recorder p99 / max | Loopback p99 / max |
  |---|---|---|---|---|
  | Intel Mac (reference) | idle / loaded | measured, § The fixes | measured, § The fixes | virtual port only, § The fixes |
  | Windows 11, default timer | idle | 1000.5 µs / 1.27 / 8.72 ms | 14.0 / 14.7 ms | not run |
  | Windows 11, default timer | loaded | 1001.0 µs / 1.04 / 9.01 ms | 13.3 / 13.5 ms | not run |
  | Windows 11, 1 ms timer | idle | 1000.2 µs / 1.49 / 3.68 ms | 404 / 455 µs | not run |
  | Windows 11, 1 ms timer | loaded | 1001.0 µs / 1.03 / 8.31 ms | 221 / 406 µs | not run |
  | Windows 11, the fix (1 ms timer, 3 ms window) | idle | 1000.1 µs / 1.48 / 2.40 ms | 252 / 510 µs | not run |
  | Windows 11, the fix (1 ms timer, 3 ms window) | loaded | 1000.6 µs / 1.03 / 9.94 ms | 18 / 369 µs | not run |
  | Ubuntu 24.04 (same machine) | idle / loaded | | | |
  | Old laptop, Windows (both timers) | idle / loaded | | | |

  Windows 11 measured 2026-12-10 on a 12-thread x86-64 laptop, 30 s runs, both timing threads' priority raised (MMCSS) in every run. The first four rows are from the 2026-12-10 switch (`STEV_PROBE_TIMER_RES`, since removed) with the 2 ms window; the last two are the fix, as the app runs it. The loopback wasn't run: the UM-ONE's fixed leads need a female-to-female DIN coupler to loop into themselves, and the in-app take below covers that ground.

- **In the app, through a cable** (`midi_timing` on a minute's take of `1 Steady 16ths`, Stev on the Windows 11 laptop → UM-ONE → DIN → a Scarlett's MIDI In → Bitwig on the Intel Mac, file resolution 94 µs):

  | Stev's window | Off the grid p50 / p99 / max | Gap error p50 / p99 / max | Over 1 ms |
  |---|---|---|---|
  | in front | 169 / 784 / 1814 µs | 98 / 942 / 1693 µs | 5 of 964 |
  | minimised | 177 / 759 / 1022 µs | 181 / 851 / 1132 µs | 1 of 975 |
  | minimised, with the fix (two minutes) | 272 / 955 / 1470 µs | 182 / 944 / 1225 µs | 6–9 of 973 |

  Heard as solid, both ways, and the take agrees. The take with the fix matches the one without, as expected, since something on the laptop already asked for a fine timer then (below). Its first hat landed 60 ms before the second (Bitwig catching one already sounding as the recording began), which threw `midi_timing`'s grid fit off by a whole step at the time; the row is measured without it. The fit has since been fixed ([issue #51](https://github.com/stevmidi/stev/issues/51)): it numbers each note's step from the nearest note on the pulse and leaves notes more than a quarter step off out of the fit, counting them in the report. Much of the sub-millisecond tail is likely the path rather than Stev: a class-compliant USB MIDI interface moves data in 1 ms USB frames.
- **What the Windows runs show:**
  - **The default timer breaks `"midiout"`, as traced** (§ Today): the recorder had 771 of 960 messages over 1 ms late, up to 14.7 ms, the 15.6 ms tick showing through the `select!` timeout. A 1 ms timer (the probe's since-removed `STEV_PROBE_TIMER_RES=1`) brings it under 0.5 ms, about 35 times better, though still above the Mac's ~27 µs. The likely remainder: `dur2timeout` rounds the timeout up to a whole millisecond and the 1 ms tick can add up to another, so a wake-up can land a little past the 2 ms window.
  - **The app doesn't show it.** Its take behaves like the 1 ms-timer probe runs, minimised too, so something loaded in the app but not in the probe (the graphics driver, the audio library or WinMM's MIDI are the suspects) already asks Windows for a finer timer, and Windows 11's rule for hidden windows didn't take it away. With the fix, `powercfg /energy` while Stev played minimised lists `stev.exe` as the only program asking for 1 ms, and three 1 ms requests from "a kernel component or device driver" it doesn't name, the likely source of the fine timer the app had before (`fixtures/timing/windows-timer-res-powercfg.txt`).
  - **The clock holds its 1 ms on average**, but idle cores wake later (median gaps 1.03–1.10 ms) and a few firings a run stall 3–9 ms. Tempo is unaffected, and the 5 ms MIDI-output offset absorbs any stall shorter than itself. In one loaded run the clock recorded only ~21 of its 30 s, as if the thread started ~9 s late under full load, before its priority was raised; the app starts its timing threads at launch, not under load.
  - **The fix, built and measured 2026-12-10** (§ The fixes, the fourth): ask for the 1 ms timer in the app itself rather than rely on whatever happens to ask today: `timeBeginPeriod(1)` at start on Windows, opting out of Windows 11's hidden-window rule (`PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`), and `PRECISE_WINDOW` widened to 3 ms on Windows for the rounding. The probe's default run now beats its old 1 ms-timer runs: p99 252 µs idle and 18 µs loaded (from 404 and 221), none over 1 ms. In the app, minimised, `powercfg /energy` shows Stev holding its 1 ms request, so the hidden-window opt-out works, and the take above is as even as before.

## Windows: a virtual port with loopMIDI

On macOS and Linux, Stev creates its own MIDI port, `Virtual: Stev`, for other apps on the same computer to play from or send to. On Windows it can't. Windows' classic MIDI API (WinMM, which midir uses) lets an app open ports but not create them: every port belongs to a driver. Until that changes, a loopback driver provides the port:

1. Install [loopMIDI](https://www.tobias-erichsen.de/software/loopmidi.html) (free for personal use, not bundled with Stev).
2. In loopMIDI, type a name such as `Stev Out` under *New port-name* and click **+**. A loopMIDI port is a loopback: whatever one app sends into it, every app listening on it receives.
3. In Stev's MIDI tab, pick `Stev Out` as the output. In the DAW, pick `Stev Out` as a MIDI input and arm a track on it.
4. To play Stev from another app, make a second port (`Stev In`), send to it from that app, and pick it as Stev's input.

Never pick the same loopMIDI port as both Stev's input and output. Stev passes its input through to its output, so the messages would go round in a loop; loopMIDI detects that and mutes the port. loopMIDI has to be running for the ports to exist, so tick its *Autostart* option, or start it before Stev. A port that appears after Stev has started is picked up within 2 s, as hot-plug is.

**Later: Windows MIDI Services.** Microsoft's new MIDI stack lets an app create a virtual device of its own, which older WinMM apps see too: the real counterpart of `Virtual: Stev`. midir doesn't support it, so it would mean a Windows-only output path, and loopMIDI would still be needed on machines without the new stack. It's a candidate once that stack is on most Windows 11 machines, and needs a Windows maintainer (§ Rules for a port).

## Smoke test

What a port should check by hand, since CI has no screen, audio or MIDI. Windows 11 passed every item on 2026-12-10, hot-plug after its fix (§ What differs off macOS today); Linux hasn't been run:

- MIDI in: a keyboard plays through, and capture (`\`) makes a clip.
- MIDI out: a track plays on an external synth or DAW, on its own channel, in time with the metronome click (`K`).
- Save, quit, reopen: the project comes back, and quitting with unsaved changes asks first.
- First run with no MIDI gear: what does a new user hear? On Windows, the built-in *Microsoft GS Wavetable Synth* should show up as a MIDI output and play a MIDI Out track with no setup. Linux has no built-in synth: check that a running FluidSynth or qsynth shows up and plays.
- Unplugging and replugging the MIDI interface while the app runs.
- Dragging a `.mid` in from the file manager.

An Ubuntu 24.04 live USB stick on a Windows machine covers both platforms on the same hardware (the CI Linux runner is pinned to 24.04 too).

## Rules for a port

- **Open an issue first**, and say which platform and stage you're taking on. The plugin host above all needs agreeing before work starts.
- **Stay to maintain it.** A port needs someone who uses that platform, since the author doesn't and can't reproduce its bugs. A platform without a maintainer stays untested, however much of a port has landed.
- **Keep the `cfg` boundary clean**: platform code lives behind `cfg(target_os = …)` in the platform modules, with no new platform assumptions in shared code, so a port stays a port and not an untangling job. CI on all three platforms enforces the compiling half.
- **Check the other platforms before pushing**: `check`, `clippy --all-targets` and `doc` take `--target` (`080` § Agentic Editing has the commands, including the Linux-from-macOS pkg-config stub). Removing a caller can leave items dead on one platform only.
- **Run the full build gate natively** on the platform you're porting to, tests included.
- **Update this file's table** as things change, along with the topic file for whatever you touched.
