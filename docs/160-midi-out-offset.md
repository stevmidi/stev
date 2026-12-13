# MIDI-output offset and the delay queue

Read alongside the `"midiout"` and `"audio-engine"` rows in
`000-architecture.md`, the sample-accurate scheduling section of
`130-plugin-host.md`, and `archive/140-device-frame-clock.md` (a *different* timing
concern — see *Relationship to 140/150* below).

**Status:** implemented 2026-09-03. Build gate green; the maintainer tests audio
behaviour manually — see the checklist at the end.

---

## The problem

A clip note bound for an external synth used to leave the app the instant the
sequencer thread processed its tick. A clip note bound for a hosted CLAP
instrument, or a metronome click, does not: both are placed at a target output
frame `AudioClock::frame_for(at) + RenderCtx::schedule_delay` — one whole buffer
of the running stream (the Audio tab's buffer size, 256 frames unless the user
picks another, ≈5.3 ms at 48 kHz) into the future, and then sit
behind the audio device's own output latency on top of that.

So MIDI OUT ran **early** against everything the app plays itself: at least the
one-buffer schedule delay, realistically 10–20 ms once the device's output
latency counts. On a track playing hardware and a track playing a plugin, the
hardware was ahead.

This is a **constant offset**, not jitter — which is why the fix is a
calibration setting rather than a clock change. The output thread's own
lateness is a rounding error beside it: the timing probe (§ Timing)
measures p99 under 30 µs on an Intel Mac, idle or with every core busy, since
the precise deadline wait below and the thread's real-time priority
(`core/thread_priority.rs`); before them, `select!`'s timeout alone was late by
up to ~1.3 ms idle and ~4.5 ms loaded.

## Why it cannot be auto-derived

Two of the three terms are unknown to the app:

1. `RenderCtx::schedule_delay` — known exactly.
2. The audio device's output latency — **not** known. `Mixer::render`
   (`src/core/audio/engine.rs`) takes `Instant::now()` at callback entry and
   ignores cpal's `OutputCallbackInfo::timestamp().playback`. Reading that would
   improve the default; it is not read today.
3. Whatever the external synth adds between receiving a byte and making a
   sound — unknowable in principle.

Hence a user-facing value in milliseconds, defaulted to the one term we do know
and dialled in by ear against the click.

## Design

**Scheduling, not frame placement.** MIDI bytes go to a port; the only lever is
*when `send()` is called*. So the equivalent of the CLAP path's frame offset is
to hold the message and write it later.

### The message

`src/core/midi/out_queue.rs` defines what travels on `midi_out_tx`:

```rust
pub(crate) struct MidiOutMessage {
    pub(crate) bytes: Vec<u8>,
    pub(crate) at: Option<Instant>,   // None = send on arrival
}
```

Only **clip playback** carries an instant — `Sequencer::tick` already receives
the tick's intended `Instant` for the CLAP path and now passes the same value to
MIDI out (`MidiOutMessage::at`). Everything else is `MidiOutMessage::now`:

| Sender | Why immediate |
|---|---|
| `MidiInputForwarder` live thru (`midi/input.rs`) | Playing a key must not feel laggy — same rationale as the CLAP live-note path bypassing the schedule delay |
| `Sequencer::chase_notes` | A seek has no tick instant; the instrument path uses `EventTime::Immediate` here and MIDI out matches it |
| `NoteLogger::release_notes` | The stuck-note safety net; delaying a release is never right |
| `Sequencer::reset_controllers` / `silence_leaving_track` | A stop or a track leaving: the wheel resets go with the note releases. A seek's wheel *chase* is ordinary clip playback (`Track::tick` drains it) and carries the next tick's instant |
| `Sequencer::preview_note` / `preview_notes` (`MidiOut` tracks) | UI-driven auditioning, not clip playback |

### The queue

`MidiOutQueue` — a `VecDeque<(Instant, Vec<u8>)>` kept in deadline order, with
**stable insertion**: a message inserts *after* everything already queued at the
same deadline. That matters because a clip that repeats a pitch back to back
puts the note-off and the next note-on on the same tick; reordering them hangs
the note.

`deadline_for(at, offset_ms, now)` returns `None` — meaning "send now" — for a
message with no instant, and for one whose deadline has already passed. So the
queue only ever holds messages with a real wait ahead of them, and **an offset
of 0 reproduces the old undelayed behaviour exactly** (the tick instant is
always slightly in the past by the time the output thread sees it).

### The thread

`start_midi_output_thread` (`src/core/threads/midi_output.rs`) spawns the
thread and runs `run_midi_output_loop`, which is generic over its port
(`MidiSink`) so the timing probe drives the same loop with a recorder. Each
pass:

1. flush everything due (`pop_due`), writing each through `send_midi_out`, which
   also records note on/off with the `NoteLogger`;
2. plan the wait (`plan_wait`): with nothing queued, block up to
   `MIDI_OUT_IDLE_TIMEOUT` (1 s); with the next deadline more than
   `PRECISE_WINDOW` (2 ms) away, block until that window opens; inside it,
   poll the channels and sleep in `POLL_SLICE`s (250 µs) down to `SPIN_TAIL`
   (500 µs), then spin. `select!`'s timeout is a condvar wait that overshoots
   by up to ~1.3 ms, so it never times the final approach; the short slices
   keep live thru from waiting behind a near deadline. A 200 µs tail let
   ~180 µs outliers through on an idle Mac, hence 500 (§ Timing);
3. `select!` over the three existing channels plus a `default(timeout)` arm
   (a zero timeout inside the window, followed by the sleep or spin).

**`ReleaseNotes` clears the queue before releasing.** This is the one place the
design can bite: a scheduled note-on belongs to a playback that has just ended,
and letting one out *after* the release pass would hang a note the logger no
longer knows about. Dropping the whole queue is safe precisely because
`NoteLogger` only ever logs what actually reached the port — anything still
sounding is in the log and gets its note-off; anything dropped never sounded.
A port reconnect clears the queue for the same reason (the messages were
addressed to the old port).

### The setting

`SettingsData.midi_out_offset_ms`, persisted in `settings.json`, mirrored live
into `SharedAtomics.midi_out_offset_ms` and read by the `"midiout"` thread per
message — so a change applies to the next note with no restart.

- Default `config::MIDI_OUT_OFFSET_DEFAULT_MS = 5` (nearest whole ms to one
  256-frame buffer at 48 kHz). It assumes the default 256 frames: another
  buffer, picked in the Audio tab or run by the device, moves the schedule
  delay, and the offset is then off by the difference until the user dials it
  in again; the Audio tab's readout shows the output latency to dial it by
  (`archive/480-audio-settings.md` § Not in this design). `SettingsData::Default` is **hand-written**, not
  derived, so a fresh install lands on 5 rather than `i32::default()`; the
  `#[serde(default = "…")]` does the same for an upgrading user's existing file.
- Range `0..=MIDI_OUT_OFFSET_MAX_MS` (200), clamped in
  `settings::clamp_midi_out_offset_ms`.
- No negative values. "Hardware should be *earlier* than the plugins" is what
  `0` already means — nothing can be sent before now.

### UI

The settings modal's MIDI tab (`⌘+,`) has a
third focus row, `MidiSettingsFocus::OutOffset`. Tab / ←/→ cycle
IN PORT → OUT PORT → OUT OFFSET → KEYBED (a click on the row focuses it too); on the
offset row **↑/↓ change the value** (it is a number, not a list) and each nudge
applies and saves at once (`Display::nudge_midi_out_offset` sends
`InputEvent::SetMidiOutOffset`, which publishes the atomic and saves the
offset alone). Enter does nothing
there — unlike a port, a value change touches no hardware. No drag.

---

## Tests

`src/core/midi/out_queue.rs` (pure, unit-tested):
deadline ordering regardless of push order; **stable order at equal deadlines**
(the note-off/note-on regression guard); nothing pops early; `clear` empties;
and the four `deadline_for` cases — no instant, elapsed deadline, pending
deadline, zero/negative offset.

`src/core/sequencer/playback.rs`: a `MidiOut` track's clip event carries the tick
`Instant`; a chased note carries `None`. The harness split
(`sequencer_with_both_outputs`) keeps the MIDI-out receiver alive so the message
can be inspected.

## Manual test checklist

1. Hardware synth and a CLAP instrument on the same beat — they land together at
   the default 5 ms, and audibly separate as the offset is dialled to 0 or 200.
2. Stop the transport mid-phrase on a MIDI-OUT track: no hanging note. This is
   the queue-clear path.
3. Change the loop region / seek while playing a MIDI-OUT track — chased notes
   still sound immediately, no lag on the seek.
4. Live keyboard thru to an external synth stays snappy at a 200 ms offset —
   proof that live thru bypasses the queue.
5. Change the OUT PORT while playing: no stuck note from the old port.
6. Set the offset, quit, relaunch — value persisted and still applied.
7. First run with no `settings.json` (or a hand-corrupted one) shows 5 ms, not 0.

---

## Timing

How evenly the `"clock"` and `"midiout"` threads keep time, measured on an Intel Mac with the timing probe; moved here from the archived `archive/260-porting.md`, whose Windows and Linux runs stay there.

### The timing probe

Built 2026-10-14 (`src/core/timing_probe.rs`). It gives each timing fix "before" numbers to beat, and the same run afterwards shows whether the fix worked.

- **An ignored test, not a mode of the app**: `cargo test --release timing_probe -- --ignored --nocapture`. It never ships and never runs in CI, but CI's `clippy --all-targets` compiles it, so it can't rot. It needs no window, audio device or MIDI port, so it also runs over SSH. Release builds, because that's what users run; the report prints with `println!`, the one sanctioned exception to the logging rule (`080` § Logging).
- **Settings by environment variable**: `STEV_PROBE_SECS` (default 60); `STEV_PROBE_LOAD=1` adds one busy thread per logical core at normal priority, standing in for a heavy session (raised priority only shows under contention, so measure idle and loaded); `STEV_PROBE_OUT` / `STEV_PROBE_IN` name the loopback ports, matched as a case-insensitive substring. `STEV_PROBE_OUT=virtual` loops through the probe's own virtual input instead, with no interface.
- **Priority, reported**: the probe keeps every `warn!`, and the report says for `"clock"` and `"midiout"` whether the raised priority was granted or refused, and why.
- **Clock jitter**: the real `Timer` at 1 ms records the gap between firings, mean as well as p50 / p99 / p99.9 / max (missed periods are skipped, which lifts the mean). The same timer feeds `"midiout"` as the sequencer does on a tick.
- **`"midiout"` lateness, from the real loop**: `run_midi_output_loop` is generic over its port (`MidiSink`), so the probe drives the very code the app runs, at the default offset, with a sequence number in each message's data bytes. It reports p50 / p99 / p99.9 / max of *arrival − deadline*, the count over 1 ms, and any lost.
  - **Recorder mode** (the default): a recorder stamps each write, Stev's scheduling alone. A three-note chord every 16th at 120 BPM plus single notes at random sub-millisecond phases.
  - **Loopback mode** (both port variables set): a real output into a real input, stamped in midir's callback, adding CoreMIDI and the driver both ways. With a USB MIDI interface, plug its Out into its own In. Notes go at least 5 ms apart: a 3-byte message takes ~1 ms on a 31.25 kbaud DIN wire, a constant, so compare before and after rather than reading the absolute figure.
- **Output**: one table per run, headed with OS, architecture, core count, duration, load and mode. The percentile maths is a pure function with its own tests.

### The fixes

In this order, each measured with the probe on the Intel Mac, 30 s runs:

- **A precise deadline wait in `"midiout"`** (2026-10-14; § The thread). Lateness p50 / p99 / max:

  | Run | Before | After |
  |---|---|---|
  | recorder, idle | 284 / 1261 / 1293 µs | 1 / 11 / 20 µs |
  | recorder, loaded | 944 / 3102 / 4371 µs | 1 / 1497 / 4157 µs |
  | virtual-port loopback, idle | 625 / 1315 / 1407 µs | 39 / 116 / 156 µs |

  Under load the remaining tail was the thread not being scheduled at all, which the priority fix is for.
- **One absolute-deadline timer** (2026-10-14, `core/timer.rs`): an `Instant`-based sleep-to-target with a 100 µs spin tail replaced the `mach_absolute_time` loop. Each target is one period after the last, so late wake-ups don't drift the period; a target already past re-anchors to now and fires at once. Ticks come out the same either way, since `Clock` credits real elapsed time. It matches the mach loop: clock gap p99 / max 1197 / 1327 µs idle (mach 1186 / 1727), 3.4–3.6 / 7.1–8.5 ms loaded (mach 3.1–3.3 / 7.5–8.5 ms).
- **Raised priority for the clock and `"midiout"` threads** (2026-10-14, `core/thread_priority.rs`): the time-constraint policy (clock: period 1 ms, computation 300 µs, constraint 1 ms; `"midiout"`: no period, computation 1 ms, constraint 2 ms; preemptible). A refusal is logged and the thread runs on. A QoS class (user-interactive) changed nothing. With every core busy:

  | | Clock gap p99 / max | `midiout` lateness p99 / max | Loopback p99 / max |
  |---|---|---|---|
  | no priority | 3.4–3.5 / 6.9–7.5 ms | 1.9 / 4.5 ms | — |
  | time-constraint | 1000.1 µs / 1.005–1.017 ms | 4–7 / 11–18 µs | 62 / 107 µs |

  Idle, the clock gap is p99 / max 1014 / 1038 µs, and recorder lateness 27 / 31 µs. The audio workers take no such policy: it made their overruns several times worse (`170` § Audio workgroup), and rerunning that test with the two timing threads raised came out the same.

**Out of scope**: CoreMIDI timestamped output, handing each message its time instead of waiting for it in `"midiout"`. Evaluated 2026-12-13 against the figures above and dropped (`280` § Not planned): `"midiout"` is already 15–100× under the 1 ms a USB frame or a DIN message adds, and messages handed to CoreMIDI early would break `ReleaseNotes`'s queue rule (§ The queue).

### By ear, and through a cable

- **`fixtures/timing/`** holds three MIDI Out-only projects (steady 16ths on drums, chords under a 32nd arpeggio, eight tracks sounding together), written by `src/core/project/timing_projects.rs`, with a README: Stev through a USB MIDI interface into a trusted DAW on a second computer, listening for evenness.
- **`midi_timing`** (`src/core/project/midi_timing.rs`, an ignored test like the probe) reads back a take of `1 Steady 16ths` recorded in that DAW and exported as `.mid`. It fits a steady grid to the hats, so neither the DAW's tempo nor the two machines' clocks matter, and leaves out of the fit a note more than a quarter step off, counting it in the report (issue #51). It covers what the probe can't: the app as run, the cable and the receiving computer's input. Much of a sub-millisecond tail is likely the path rather than Stev: a class-compliant USB MIDI interface moves data in 1 ms USB frames.

---

## Relationship to 140/150

Independent of both, and the only one of the three with an audible symptom today.

`140` (device-frame crediting) is about *what unit credits musical time* and is
deferred until an external timeline exists. `150` phase 2 is about *who owns
musical position* and concerns recording correctness. Neither affects whether
hardware and plugins land on the same beat — this file is that concern, and the
skew it removes was a fixed latency mismatch, not a clock problem.
