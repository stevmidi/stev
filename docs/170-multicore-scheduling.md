# Multicore Scheduling for the Audio Callback

Spreading the per-block plugin render across cores instead of running it all on
the one `cpal` callback thread. `src/core/audio/worker_pool.rs` +
`InstrumentMixer`'s render pass.

## Why: deadline, not throughput

The audio callback has `frames / sample_rate` seconds of wall clock to produce a
block — **5.33 ms** at 256 frames / 48 kHz — and it gets one thread. So the
constraint is

```
Σ (per-voice process time)  <  5.33 ms     on ONE core
```

You can have every other core idle and still drop out. This is why process CPU
percent is the wrong instrument: it is a throughput figure averaged over all
cores. A measured example (5 instrument tracks playing, 2026-09-04): the
`DSP` readout showed **67%** of the block deadline while Activity Monitor showed
**75%** for the whole process — i.e. the callback thread *was* nearly the entire
app, pinned to one core, two-thirds of the way to a dropout while using well
under 10% of the machine. `AudioLoad` (see `000-architecture.md`) measures the
number that actually matters.

Two things to know before reading the numbers. **`DSP` at 100% is a dropout,
not a warning** — CoreAudio calls the IOProc once per buffer period and has no
queue, so a callback that takes longer than its period leaves the device with
nothing to play. Treat ~80% as the working ceiling, since the peak hold is a
lagging indicator and ordinary jitter closes the rest. And a deadline overrun
always clicks, but **not every click is an overrun** — voice stealing inside a
plugin, an abrupt gain change or a note-reset burst all click with the meter at
30%, so the meter rules the deadline in or out rather than detecting glitches in
general. The latched `OVR` chip is what actually catches a rare one — and the
`XRUN` chip next to it is the *device's* verdict (CoreAudio's
`kAudioDeviceProcessorOverload`, via cpal's `ErrorKind::Xrun`), which counts
the whole IO cycle, not just this render. Read them as a pair: `OVR` alone means
the render ran past its (deliberately strict) budget but the safety offset
absorbed it; `XRUN` alone means the glitch came from outside the render — the IO
thread pre-empted, device contention — which the render-side timer cannot see.

**When it was the code, the journal says which code.** Every overrun writes one
line to `~/Library/Logs/stev/audio-overruns.log` (path printed at engine
start; see `000-architecture.md` § audio engine):

```
2026-09-21 14:03:11.482  OVERRUN  256f  used 6120/5333 µs (114%)  | click 3 µs  | instruments 6050 µs [t3 5900, t1 120] barrier 5810 µs  | other 67 µs
```

Read it left to right: how far over (`used/budget`), then which source, then —
inside `instruments` — which track, heaviest first, 1-based as the arranger
numbers them, and `barrier`: how long the callback waited at the worker pool's
barrier after its own share, for workers still rendering (part of
`instruments`, not another source; shown when the session has workers). A
worker on a heavy track makes it high, so read it against the tracks: a barrier
near a track's figure is that track; a barrier well above every track is time
lost between them. `other` is what no source accounts for: the mix-down, format
conversion and the worker-pool hand-off. Three shapes to recognise:

- **one track dominates** (`t3 5900` of 6050) — that plugin, on that block;
  next stop is Instruments' Time Profiler on the IO thread, or the plugin's own
  settings (oversampling, voice count);
- **`instruments` high but every track small** — the render pass was cheap and
  the time went between the voices. Until 2026-11-14 this was the barrier
  waiting for a worker slow to *wake*, even with nothing left for it to do
  (issue #32, *The cost that is left* below); the revoke removed that. If it
  still appears, `barrier` says whether the wait was at the barrier (a worker
  that took the section and then lost its CPU before claiming an item) or
  elsewhere in the mixer's pass;
- **`other` high** — outside every source: mix-down or conversion, which
  should be constant and tiny, so look for an outside cause (denormals not
  flushed, a debug build, the machine throttling).

A sustained overload writes the first eight lines of each quarter-second drain
and a `… N more overrun(s) in this burst` summary, so the file stays readable;
it rotates to `.1` at 4 MB.

Note the corollary when reading results: **parallelising makes process CPU% go
up and the `DSP` readout go down.** More cores busy, less wall clock per block.
The `DSP` figure is the one to compare before and after.

Measured on one project, 5 instrument tracks playing, i7-8700B (6 physical /
12 logical):

| | DSP (deadline) | process CPU |
|---|---|---|
| serial | 67% | 75% |
| pool, first cut | 25% | 370% |
| pool, idle spin fixed | 25–27% | 97% |

And the same project grown to **8 instrument tracks** (several playing chords),
6 runners: **56% average / peak crossing 70%**, 226% process CPU. That is the
queueing model, not overhead — 8 items over 6 runners means two runners take two
items each, so the makespan is ~2× the per-item cost. The serial equivalent would
have been ~107%, i.e. dropouts; it is clean at 56%.

> **"Voice" here means one hosted plugin instance — one per track — not a synth
> voice.** `ClapVoice` is an unfortunate name for it. Notes played into a track
> do not add items to the pool; they make that track's item **more expensive**,
> and chords make per-item cost vary a lot between tracks. That variance is what
> makes cost-ordered claiming worth more than it first appears.

The middle row is the cautionary one — see *The cost that is left*. The last row
is ~4.3 ms of CPU work per 5.33 ms block finishing in a 1.4 ms window, i.e. about
3.2 cores' worth of concurrency out of 5 runners. The gap from 5 is load
imbalance: makespan is bounded below by the single most expensive voice, which is
what cost-ordered claiming would chip at. Total work rose ~30% (75% → 97%), the
ordinary price of parallelising — syscalls, the caller's barrier spin, and voices
no longer sharing cache.

Useful corollary of being imbalance-bound rather than throughput-bound: **voices
added up to the core count are nearly free.** Filling all 8 tracks should stay in
the 25–35% range, against the ~107% the serial version would have needed.

## Why it is tractable here

A real DAW's hard problem is the graph: track → bus → sidechain → master imposes
an ordering, and latency compensation makes it worse. This app has none of that.
`TrackOutput::Instrument` tracks are independent, fanning into one stereo sum, so
the dependency graph is a single fan-in and needs no analysis at all.

That shape is what `InstrumentMixer::render_into`'s two passes express (see
`130-plugin-host.md`):

- **render pass** — one `process()` per voice into its own `out_bufs`. All the
  cost, fully independent, parallel.
- **summing pass** — gain ramp accumulated into the shared mix, in track order.
  Order-dependent and shared, so it stays on the callback thread. It is a couple
  of multiply-adds per frame per track; parallelising it would cost more than it
  saves.

Calling `process()` from a worker thread is legal CLAP. `[audio-thread]` is a
**per-instance** constraint — one instance's audio-thread calls must not overlap
each other — not a promise that the host uses one thread for everything. Hosts
routinely use a different thread per instance, and per block.

## `WorkerPool`

`WorkerPool::for_each(items, runners, f)` is rayon-shaped
(`T: Send`, `F: Fn(usize, &mut T) + Sync`) but allocates nothing, locks nothing,
and steals nothing across sections — all forbidden on the audio thread.

`runners` is how many threads should take part *including the caller*; pass the
count of items that will really do work. `InstrumentMixer` passes its awake-voice
count, so a block with one busy voice runs inline and never pays to wake anyone,
and a block with three doesn't wake a worker per empty track slot.

### The handshake, and why it is sound

One `for_each` call is a section. Each worker has one state word,
`IDLE → PUBLISHED → TAKEN → IDLE`:

1. the caller writes the type-erased `Job` and resets the shared claim cursor;
2. it stores `PUBLISHED` (release) in each participating worker's state and
   unparks it;
3. a worker that wakes swaps `PUBLISHED → TAKEN` (acquire); only then may it
   read `job`;
4. every runner — the workers that took the section *and the caller* —
   `fetch_add`s indices off the shared cursor and runs them until exhausted;
   each worker then stores `IDLE` (release);
5. the caller, done with its share, **revokes** each worker still `PUBLISHED`
   (swaps it back to `IDLE`), and spins (never parks — it is the real-time
   thread) only on the workers that took the section, until they are `IDLE`.

Steps 3 and 5 swap the same word, so exactly one wins: a worker either took the
section and is waited for, or was revoked and never reads `job`. A worker
touches `job` only while `TAKEN`, and the caller never rewrites `job` until
every worker is `IDLE`. **There is therefore no such thing as a straggler from a
previous section** — the failure mode that makes the obvious "publish a
generation counter and let workers pick it up" design unsound, because a late
worker can otherwise mix one section's job pointer with the next section's
cursor. It also means the `JobCtx` on the caller's stack outlives every
dereference of it, which is what licenses the raw-pointer payload. A revoked
worker's unpark token is left behind: it wakes once for nothing and parks
again.

The payload is a `*mut T`, never a `&mut [T]`: runners hold `&mut` to disjoint
indices concurrently, so no reference spanning the whole slice may exist while
they run. The claim cursor handing each index out exactly once is what makes each
of those `&mut` unique.

An item that panics is contained (`catch_unwind` in `run_claimed`) — otherwise a
worker would never get back to `IDLE` and the audio thread would spin forever.

### Invariants to keep

- **`for_each` must never return before every runner is done.** `InstrumentMixer`
  relies on this: `HostShutdown.in_process` is set around the whole of
  `render_into`, so it still means "no `process()` call is in flight" only
  because the barrier has closed. App-exit plugin teardown depends on it.
- **`f` must not block.** Every runner is a real-time thread and the caller waits
  for all of them.
- **Worker count** is `min(cores - 1, MAX_TRACKS - 1)`, and **0 off macOS** —
  the CLAP mixer is the only source with per-item independent work, so other
  platforms get an empty pool rather than parked threads that would never run.
  `cores` is `available_parallelism()` today, which is a placeholder: it counts
  SMT siblings on Intel and E-cores on Apple Silicon, both of which
  over-provision (see *Thread-count sizing*). It only bites at high awake
  counts, because `runners` already clamps to the work actually available.

### The cost that is left

Until 2026-11-14 the caller waited for every worker it had unparked to *wake*
and ack, even once it had run every item itself. A parked worker usually wakes
in ~10–50 µs, but not always: the overrun journal held ~1,600 blocks (from
2026-10-14, every worker in the device workgroup) where `instruments` ran
milliseconds over while all the tracks' times *added together* fitted the
budget in 98% of them — mostly two to four voices, the caller able to render
the lot alone (issue #32). The workgroup did not bound the wake-up; the revoke
in step 5 removes the wait instead.

What is left is a worker that took the section and then lost its CPU. Mid-item,
that voice's own timer shows it, so the journal names the track; between the
swap and claiming an item, the barrier waits with every track small, and the
journal's `barrier` figure shows it.

**Idle workers must not spin.** A worker spins (`SPIN_ROUNDS`, single-digit µs)
only in the moment *after finishing a section*, when another might already be on
its way; a worker that is merely idle parks with no spin at all, on a long
`PARK_TIMEOUT` that exists only as a lost-wakeup backstop. Getting this wrong is
expensive and invisible from the `DSP` readout, which measures only the callback:
an earlier version re-spun 20 000 `pause` iterations after every 1 ms park
timeout, which is a ~50% duty cycle per worker *forever*, playing or not. On a
thermally constrained machine that is not merely wasted CPU — it costs turbo
headroom and so makes the number you are trying to improve worse. Note
`spin_loop()` is `pause`, ~140 cycles on modern x86; spin counts that look small
are not.

## Audio workgroup (done)

**Why.** CoreAudio runs its IO thread, the one `cpal` calls back on, with
time-constraint scheduling and in the output device's audio workgroup. The
`WorkerPool`'s threads were ordinary threads in no workgroup. Under CPU
pressure the scheduler could pre-empt a worker while the callback sat
*spinning at the barrier* waiting for it. In September 2026 the overrun
journal showed that as the dominant glitch (`instruments` at 120–177 ms with
every track under 1 ms, on the i7-8700B under provoked load).

**What each worker does.** `src/core/audio/workgroup.rs`. The engine builds
one `DeviceWorkgroup` for the device it opened. `WorkerPool::new` takes an
`on_start` hook that each worker runs on itself before its first section,
holding what it returns until the thread exits; the pool knows nothing about
workgroups. The engine's hook is `DeviceWorkgroup::join`, which runs
**`os_workgroup_join`** on the device's IO-thread workgroup
(`kAudioDevicePropertyIOThreadOSWorkgroup`, macOS 11+) and returns a `Joined`
guard. That tells the scheduler the
worker shares the IO thread's deadline. On Apple Silicon it should be
make-or-break: without it the workers can land on E-cores, and the result can
be *worse* than serial. That is unverified, since only an Intel Mac has been
available.

The device is found through cpal's `Device::id()`, which on CoreAudio is the
device UID, turned back into an `AudioDeviceID` by
`kAudioHardwarePropertyTranslateUIDToDevice`. So the workgroup is the *opened*
device's, not whatever is default now, and stays right if device selection is
ever added. The workgroup is retained for the group's life and released when
the pool is dropped, after every worker has left (`Joined`'s drop, on the
worker's own thread, with its own boxed join token; each guard holds the
group by `Arc`). `os_workgroup_join` and
`_leave` are looked up with `dlsym`, not linked, so an older macOS still
launches, with workers outside any workgroup.

The join is best effort: a refused one leaves the worker as it was. The
overrun journal's session header says how many joined
(`11 workers (11 in the device workgroup)`). `DeviceWorkgroup::default()`
(tests, other platforms) has no workgroup and joins nobody.

**Workers get no time-constraint policy, on purpose.** Giving each worker
`THREAD_TIME_CONSTRAINT_POLICY` (period = the buffer, computation half or all
of it) was built and measured, and taken out. One project, 7 plugin tracks,
twelve `yes` processes loading every logical CPU of the i7-8700B, ~26 s of
playing each; the overruns counted leave out the start and stop spikes every
run has:

| Workers | Overruns | Track that went over |
|---|---|---|
| neither (as before) | 7 | t7 ×5, t2 ×2 |
| workgroup only (shipped) | 10 | t7 ×8, t2 ×2 |
| time-constraint only | 56 | t2 ×54, t7 ×2 |
| both | 94 | t2 ×86, t7 ×8 |

With the policy on, track 2's plugin (Serum 2, preset *ARP - Blossom Tree
Sprites*) sat at the budget in nearly every line; without it, it never led. The
author keeps that project as the reference for a rerun. Why it happens is not
known; the journal can't say which thread ran which track or what the plugin
does inside `process()`. Any
later attempt at worker priority should rerun this table. The workgroup alone
measured neutral on Intel, which is what it should be there. The `"clock"` and `"midiout"` threads, which render nothing, do take the policy (`260` § The fixes); a rerun of this table with them on (2026-10-14) came out the same.

**The join did not remove the September shape** ("`instruments` high but every
track small"). It did not appear in any of these runs, the "neither" run
included, so this load doesn't reproduce it; the journal then showed it about
1,600 times with every worker in the workgroup. The cause was the barrier
waiting for workers to wake, not where they ran, and the revoke fixed it (issue
#32, *The cost that is left* above). The join stays for what it is meant to do
on Apple Silicon.

**A device change re-joins.** The engine rebuilds its stream on a device
change, a rate change or the system default moving
(`archive/480-audio-settings.md`), and rebuilds the `WorkerPool` with it: the old
workers leave their group as their threads exit, and the new ones join the
new device's workgroup. So the workers are never left in a workgroup
CoreAudio cancelled, or in another device's.

## Not done yet

**Cost-ordered claiming.** Keep an EWMA of each voice's last block time and claim
expensive voices first (longest-processing-time-first). Materially better
makespan when one track is a monster and three are cheap; the claim cursor would
walk an order array instead of `0..len`.

## Considered, deferred: look-ahead rendering for non-armed tracks

The idea: keep the armed/live track on the device block size for responsiveness,
and let the other tracks render in **larger blocks, ahead of time**, so their
cost stops competing for the callback's 5.33 ms.

It is standard practice and every major DAW ships a version of it — Reaper's
*anticipative FX processing* (which automatically excludes record-armed /
input-monitored tracks), Cubase's *ASIO-Guard*, Studio One's *Dropout
Protection*, Logic's *Process Buffer Range* (global rather than per-track) and
its *Low Latency Mode*, which instead bypasses high-latency plugins on the live
path. `live_instrument_target` already identifies the armed track here, so the
two-tier split has an obvious seam.

**What it is not:** a per-track *device* buffer. There is one hardware callback
at one size — CoreAudio calls the IOProc every `frames` and has no queue (see
*Why: deadline, not throughput*). What these features decouple is the
**processing** block from the **device** block: non-live tracks are rendered
ahead into per-track ring buffers on worker threads, and the callback drains
those (a memcpy) while synchronously rendering only the live track.

**What it buys is deadline slack, not less CPU.** The hard per-block deadline
becomes a soft one the size of the look-ahead ring, so a transient spike — a
chord landing on three tracks at once, a plugin's voice allocator, a page fault —
is absorbed instead of clicking. Amortizing per-block fixed costs (plugin
`process()` entry, the barrier handshake, cache warm-up) is a real but secondary
win, and it is largest with many cheap plugins at small buffers.

**What it costs is staleness.** Anything rendered ahead cannot react to anything
that happens after it was rendered: fader moves, automation, a knob turned in a
plugin editor, live MIDI. That is exactly why every DAW above excludes the armed
track, and the flush-on-change logic (seek, loop wrap, tempo change, clip edit,
gain change) is where the complexity and the bugs would live.

CLAP-wise the setup is cheap: `engine::load` already activates with
`min_frames_count: 1, max_frames_count: max_frames`, and `process()` may be
called with any count up to that maximum. Voices rendering at *different* block
sizes therefore needs nothing but activating every voice at the **largest** size
any voice might see — a track moving between the live tier and the anticipated
tier needs no reactivation.

### Why it is deferred

- **This pool is imbalance-bound, not overhead-bound.** The measurements above
  say makespan is bounded below by the single most expensive voice, and that
  voices added up to the core count are nearly free (8 tracks at 56%). Larger
  blocks do not touch imbalance; **cost-ordered claiming** does, and is a far
  smaller change that comes first. (The **audio workgroup**, the other one
  listed here before, is in: *Audio workgroup*.)
- **It cuts across the timebase work.** Sample-accurate scheduling, `pending` +
  `RenderCtx::schedule_delay`, `150-clock-position-sync.md`'s
  `clock_tick ≡ playback_tick (mod region_length)` invariant and
  `160-midi-out-offset.md` all exist to land clip MIDI, the click and CLAP audio
  on one instant. Pre-rendered audio still *plays out* at the correct sample, so
  that alignment survives; what does not come free is the requirement that clip
  events be **known a window ahead**. Loop wraps, a capture committed into the region
  currently playing, and a quantization change all invalidate precisely that
  window.
- **The app's maximum size already fits.** With 8 tracks (then the fixed count) landing in
  the 25–35% band after the pool, there is no problem left to solve at the
  sizes this app can actually reach.

### What would justify picking it up

Any one of these, not the general wish for headroom:

1. Plugins get much heavier than the current set — large sampled instruments,
   convolution reverb — and the `DSP` meter's peak tick sits near the ~80% working ceiling
   with the workgroup and cost-ordered claiming already in.
2. Per-track effect *chains* arrive. That is also when the fan-in shape this
   pool relies on (*Why it is tractable here*) stops holding, so the two changes
   want designing together.
3. The single-most-expensive-voice floor is the thing being hit. Freeze /
   bounce-in-place is not the answer: it needs audio tracks, which Stev will
   not have (`280` § Not planned).

If it is picked up, the tiers should be a property of the *voice*, not a global
mode, and the first cut should anticipate exactly one block — enough to prove the
flush paths against loop wraps and running capture before the ring gets any
deeper.

## Thread-count sizing (done)

`core::audio::topology::max_dsp_threads` is the ceiling on runner threads; the
`runners` argument to `for_each` is what actually keeps a quiet block from
engaging anyone. **The ceiling is architecture-dependent**, and getting there
took two wrong turns worth recording, because both look reasonable in isolation:

1. `available_parallelism()` — wrong on Apple Silicon, where it counts E-cores.
2. Physical cores only — wrong on x86, and for a subtler reason: the alternative
   to putting an item on an SMT sibling is not "a free core", it is *running two
   items back to back on one core*. Two independent DSP threads sharing a core is
   never slower than that, and usually 10–30% faster. Capping at physical cores
   forced 8 tracks through 6 runners, i.e. a full second round for two of them.

The distinction is what the extra logical CPUs *are*. On x86 they are siblings of
the same fast cores, so using them beats queueing. On Apple Silicon they are
efficiency cores — several times slower, and an item placed on one holds the
barrier up for everyone, which is worse than queueing behind a P-core. So:
logical count on x86, performance cluster on aarch64.

`performance_core_count` reads it via `sysctlbyname("hw.perflevel0.physicalcpu")`
— the physical core count of the highest-performance cluster, which is the
P-cores on Apple Silicon and simply all the cores on a homogeneous Intel Mac,
which does publish the perf-level keys (an i7-8700B reports 6 for it and for
`hw.physicalcpu` alike). `hw.physicalcpu` is the fallback for kernels predating
perf levels, and `available_parallelism()` the last resort off macOS, where the
pool is empty anyway.

**Measured on x86 (i7-8700B, 8 tracks).** 6 runners → 8 runners took the busiest
sections from ~56% average / peak over 70% to **53/73%**, with quieter sections at
**44/54%**. So SMT bought a little on the average and did *not* worsen the peak —
worth keeping, but the effective gain is closer to 1.05× per shared core than the
1.2× the textbook figure suggests. Audio stayed clean throughout.

The consequence worth noting: with 8 items and 8 runners, **every runner takes
exactly one item**, so there is no packing decision left and cost-ordered claiming
buys nothing at full track count. It matters again now that a project can hold
`MAX_TRACKS` (16) tracks, more than the thread ceiling on most machines — not
measured yet. The makespan is now bounded by the single most
expensive track, which is the floor described under *What this cannot fix*.

## Denormal flush (done)

`core::audio::denormals::flush_denormals_to_zero` sets `MXCSR` bits 15 (`FTZ`)
and 6 (`DAZ`), removing the microcode assist a decaying reverb / delay / filter
tail otherwise triggers on x86 — on the order of a hundred cycles per operation,
and the reason a meter can climb *after* you stop playing. `MXCSR` is per-thread,
so it is set on entry to each `cpal` callback (that thread isn't ours to hook)
and once per `WorkerPool` worker, both through `thread_role::enter_render_thread`. No-op on aarch64, where subnormals already run
at close to full speed. `_mm_setcsr` is deprecated in Rust, so it is
`stmxcsr`/`ldmxcsr` via `asm!`.

It made **no measurable difference** on the project measured above (25% before
and after). The likely reason is that most modern plugins already do this
themselves — JUCE's `ScopedNoDenormals` is in every JUCE `processBlock` — so the
host-side flush is redundant for them. It is kept as cheap insurance for plugins
that don't, and because the cost is a few dozen cycles per callback. Do not
expect it to show up in a benchmark; expect it to stop one badly-behaved plugin
from falling off a cliff during its release tail.

## What this cannot fix

Parallelism redistributes; it does not reduce total work. The floor is the
**single most expensive voice** — one plugin that alone exceeds the block
deadline is still a dropout with any number of cores. The levers for that are
elsewhere: a larger buffer (the Audio tab, `archive/480-audio-settings.md`) and
look-ahead processing for non-armed tracks (*Considered, deferred* above).
Freeze / bounce-in-place is ruled out (2026-11-14): it needs audio tracks, and
Stev is a MIDI sequencer at heart (`280` § Not planned). A track *disable* was
rejected the same day: the heavy track has to keep playing with the
arrangement, and a muted track already stops costing CPU once its plugin goes
idle (`130` § Idle voices are skipped), unless the plugin never reports
silence.
