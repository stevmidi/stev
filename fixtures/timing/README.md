# Timing projects

Small projects for listening to Stev's MIDI Out timing by ear on a machine
being measured (`docs/260-porting.md` § What's left to measure). The timing
probe gives the numbers; these are for hearing what they mean in the app.
Every track is MIDI Out, because plugins are silent off macOS, and nothing
in them is anyone's music or preset. Each is four bars at 120 BPM in 4/4,
with a loop region over all four.

- **1 Steady 16ths**: closed hats every 16th with an accent on the beat, a
  kick on every beat and a snare on 2 and 4, all on the drum channel (10).
  Listen against the click (`K`) for a flam or an uneven hat.
- **2 Chords and arpeggio**: four-note chords every half bar on channel 1
  under a 32nd-note arpeggio on channel 2. A late chord shows as a stumble
  in the run.
- **3 Eight tracks**: eight 16th lines on channels 1–8, every one sounding
  on the same ticks: the densest bursts the `"midiout"` thread sends. On a
  DIN cable each 3-byte message takes ~1 ms on the wire, so a burst of eight
  is spread over ~8 ms by the cable itself, on any machine, not by Stev.

## Using them

The setup to judge by: Stev on the machine being measured, its MIDI Out
through a USB MIDI interface's DIN cable into a second interface on another
computer, playing a DAW you trust there (Bitwig on a Mac, say) at a small
buffer. Then what you hear is Stev's output and the cable, and nothing else
unknown. Map General MIDI drums on channel 10 and any instrument on 1–8.

1. Copy the `.stev` files into Stev's projects folder, e.g.
   `Documents\Stev\Projects\Timing\` on Windows or
   `~/Documents/Stev/Projects/Timing/` elsewhere, and open them from the
   browser.
2. Pick the interface as the output in Settings → MIDI.
3. Play: looping is on unless turned off (`Ctrl+L` / `⌘L` toggles it), so
   the four bars repeat. Check both with Stev's window in front and
   minimised: Windows 11 may stop honouring a timer request from a hidden
   window.

Listen for **evenness**, not for lining up with the click: Stev's click
comes out of one machine and the notes out of the other, which is hard to
compare. Steady 16ths should sound like a machine; a hat that drifts or
stumbles now and then is what to listen for. A constant lag is the cable
and the DAW's buffer, not Stev.

Run the timing probe's loopback before moving the cable: it needs the same
interface with its Out plugged into its own In (`docs/260-porting.md`).

**With no setup**: on Windows the built-in *Microsoft GS Wavetable Synth*
plays General MIDI as soon as it is picked as the output. That's the
smoke test's question of what a new user hears, not a timing judgement:
it adds a large delay of its own and keeps no reliably steady time, so
unevenness heard through it can't be laid on Stev.

## Rewriting them

They are written by `src/core/project/timing_projects.rs`:

```sh
cargo test write_timing_projects -- --ignored
```

Commit the rewritten files. `every_timing_project_opens` checks that each
committed one still opens with the tracks and notes the generator makes.
