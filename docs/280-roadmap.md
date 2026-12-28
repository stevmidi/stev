# Roadmap

What Stev may do next, and what it won't. It picks up where the release plan (`archive/240-release-plan.md`) left off; that plan ended with the first public release, `v0.1.0`, on 2026-10-09. Nothing here is scheduled, but § Candidates is in priority order. Each candidate is weighed against § Principle when it comes up. A candidate that gets picked up gets its design here, or in its own `NNN-*.md` once it outgrows a section. When it lands, its entry is removed: the behaviour as built goes into the topic docs and `CHANGELOG.md` records it.

## Principle

**Build the app the author wants to use.** Stev is an opinionated sequencer built around capture: play freely, and keep what you just played. That workflow is why the app exists. It grows in that direction, not toward a general-purpose DAW, and a feature earns its place by serving that workflow, not by whether every user would want it. **Stev arranges; a DAW mixes.** There is no mixing DSP in the app (no EQ, compression or other effects), and that's a strength: the user stays on the arrangement. Per-track volume, pan, mute and solo stay, for hearing a sketch balanced while playing, and the hand-off to a DAW is a tidy stem set (`130` § Audio export). Others are welcome to fork it and take it elsewhere (§ Platforms). The licence and the agent-oriented docs make that practical, but the repo doesn't shape itself around forks. Every addition still follows the ground rules in `AGENTS.md`: tests in the same change, docs in sync, the build gate, permissive licences only.

## Platforms

**Stev is a macOS app, on Apple Silicon and Intel, and nothing else** (decided 2026-12-11, `archive/640-macos-only.md`; it reverses the Windows goal of 2026-12-10). The author makes music on macOS, and that is where Stev's bugs are found; a platform the author doesn't use would always be the version used least and tested last. The Linux and Windows code was removed, not left untested; the last commit with it is tagged `cross-platform-final`, and `build.rs` stops a build for any other target with one line. The release is a universal app (`archive/330-macos-app.md`); CI builds and tests on Apple Silicon, and Intel is checked by hand.

**Forks welcome, ports not taken in-tree.** Someone who wants Stev elsewhere is welcome to fork it, from `cross-platform-final` or from `main`, under the same licence and under a name of its own: the licences grant the code, not the name. Pull requests that add Linux or Windows support are closed with a pointer here (`CONTRIBUTING.md`).

## Candidates

Listed in priority order, highest first. The order is a priority, not a schedule; reorder it as priorities change.

Day-to-day priorities don't come from this list. They come from using the app and from the [issues](https://github.com/stevmidi/stev/issues), bugs that get in the way of making music first. These candidates are the larger things for when that leaves room, and none of them outranks a bug that costs a take or loses work.

### Apple Silicon, played by hand

The macOS app ships a universal build, but the Apple Silicon slice has never been played by hand: the author's one machine is an Intel Mac, and CI (`macos-26`, Apple Silicon) only proves compile, lint, docs and unit tests. Real-time audio, plugin loading and editors, and the worker pool's core choice (`170`) are all unchecked there, and most Mac musicians are on Apple Silicon. With Stev a macOS app, this is its largest blind spot. An hour on a borrowed machine, or a report from someone who has one, would settle most of it ([issue #5](https://github.com/stevmidi/stev/issues/5)). Do it before anything that puts Stev in front of a wider audience (§ A signed macOS app).

### A signed macOS app

Level 1, an unsigned universal `Stev.app` in a zip attached to each release by CI, is built (`archive/330-macos-app.md`, 2026-10-25). Its first launch needs Gatekeeper's *Open Anyway* (README § Download), once per version: the approval belongs to one ad-hoc-signed build, so every update asks again (seen 0.6.0 → 0.7.0, 2026-10-26). The README gives `xattr -dr com.apple.quarantine` as the Terminal shortcut. The levels left build on it:

2. **A signed and notarized `.app` / `.dmg`.** Opens without a warning. Needs the Apple Developer Program ($99/year) and signing + notarization secrets in the release workflow. Notarization requires the hardened runtime, which refuses to load code signed by anyone else. The app therefore needs the `com.apple.security.cs.disable-library-validation` entitlement, or no CLAP/VST3 plugin will load (every DAW ships with it).

   Decided 2026-10-25: not yet. The fee recurs for as long as releases are signed, and nothing yet shows who downloads Stev. Level 1's *Open Anyway* is asked once per version, so each update costs users the same steps, and the bundle script and release workflow carry over, with signing slotted in at the end. Enrol when one of these happens:
   - People report trouble with *Open Anyway*, at the first launch or after an update, or someone is heard to have given up at it.
   - The Homebrew cask (level 3) is wanted. Homebrew has been phasing out casks that fail Gatekeeper, so check its current policy then.
   - Stev is put in front of a wider audience: a forum post, a video, a store-like listing.

   An individual account signs as the author's own name. Signing as "Stev" needs a legal entity and a D-U-N-S number.
3. **A Homebrew cask** (`brew install --cask stev`), on top of level 2.

A **self-updater** (Sparkle) downloading and installing in place needs level 2's signing plus an EdDSA-signed appcast, and overlaps with level 3's cask: optional after level 2, not before. The manual Check for updates (`archive/330` § 3) stays until then.

### Export to audio: what's left

The stem export is built (`⌘+⇧+R`, as built in `130` § Audio export, phase plan in `archive/300-export-to-audio.md`). One follow-up (offline rendering, #11, is built: `archive/490-offline-export.md`):
- **Tails that end on silence:** the files ringing out past the selection until the output is measured silent, and the export waiting for the same silence before it starts. Designed as phase 4 of `archive/300-export-to-audio.md` (detector, thresholds, caps) and deferred 2026-10-19: DAW users don't expect it, Ableton doesn't do it, and the selection already sets the length. If a tail from playback just before the start ever reaches the files, try its smaller cousin first: a short fixed pause before the start.

### What macOS-only makes possible

Each its own design if picked up (`640` § Candidates); their order among the rest is still the author's to settle.

- **Audio Units hosting.** Many macOS-only instruments ship as AU, some only as AU. A large feature, but one only a macOS app can justify, and the format-agnostic host (`130`) was built to take another format. Agreed 2026-12-12 in `680-audio-units.md`: AUv2 first (phase 1 built 2026-12-12), AUv3 when one is wanted.

### Website extras

The site is live at stevmidi.com (2026-10-22), with a five-step guide in stills since 2026-12-05 (four silent capture loops before it, from 2026-10-24); as built in `000` § Website. One option remains, not promised: a video of the guide's flow with sound on YouTube, linked from the guide, which needs a loopback driver to record the app's output.

**GitHub Discussions.** The site's *Take part* section sends bugs to the issue form and feature ideas to an issue after `CONTRIBUTING.md` § What fits. Discussions, with an Ideas and a Q&A category, would keep ideas and questions out of the issue list, which would then hold only bugs and agreed work, and an idea is easier to decline there. Decided 2026-10-28: not yet. An empty Discussions tab makes a new one-person project look quieter than it is, and a few users split across two places make both look emptier. Turning it on takes a minute, and GitHub converts an issue to a discussion, so nothing filed before then is lost. Turn it on when either of these happens:

- feature ideas or "how do I…" questions start crowding the bug reports in Issues;
- ideas get closed as not planned often enough that a softer place to decline them would help.

It then also changes the *Suggest a feature* card on the site, the feature line in `.github/ISSUE_TEMPLATE/config.yml`, `CONTRIBUTING.md` § What fits and `000` § Website. Private notes stay in the author's Obsidian vault either way.

**Donations.** A *Support with a donation* card beside the three in *Take part*, as IINA has, backed by GitHub Sponsors and a `.github/FUNDING.yml` so the repo shows a Sponsor button too. Decided 2026-10-28: not yet. With no traction a donation link earns nothing and reads as asking before giving. Revisit when the project has traction: reports or pull requests from people other than the author arriving regularly, or release downloads showing steady users. The first thing donations would pay for is the Apple Developer fee behind a signed app (§ A signed macOS app). Setting it up then means enrolling in Sponsors, which handles payouts and tax forms, adding `FUNDING.yml`, the card and its line in `000` § Website.

## Not planned

Mirrored in the README's *Not planned* list, so nobody expects these. Some may come later if the capture workflow needs them, but none is on the roadmap.

- meter changes along the timeline (one meter per project; the meter is stored as a list so changes could extend the format later, `060`). Tempo changes are tempo sections, `740`
- detecting the meter from a take: Enter fits the tempo in the project's meter and the meter chip sets it. Probed 2026-10-27 over the pinned takes and dropped. A free noodle doesn't reveal its meter: its phrase ends on a rest of unknown length, so 10–12 played eighths fit two bars of 3/4 as well as two of 4/4, and the accents were at noise level. A cleanly repeating riff does (one 3/4 test take repeated its rhythm exactly every three beats), but its whole-bar length fits 4/4 just as well, and a three-beat riff can be meant over 4/4. Too narrow and too subjective to save one click on the chip; Ableton's Capture doesn't detect the meter either
- audio tracks and audio recording, and so no freezing or bounce-in-place either: Stev is a MIDI sequencer at heart (decided 2026-11-14). A plugin too heavy for the machine is met with a larger buffer (`170` § What this cannot fix)
- a built-in sampler or other built-in instrument: sampler and instrument plugins cover it, loaded through the plugin host (`130`)
- mixing: built-in EQ, compression or other effects, effect plugins, sends, a mixer panel (Stev arranges, a DAW mixes: § Principle; the hand-off is a stem export)
- MIDI clock / Ableton Link / external sync
- notation
- a richer browser: search, tags, favourites, preview playback, sample/preset categories (the browser has a Projects category of folders, `.stev` and `.mid` files, and a Plugins category of vendor folders)
- richer piano-roll editing: a draw/pencil mode, paint-drag, erase gestures, ⌥-drag duplicate, unsnapped drawing, drawing velocity in the velocity panel, Shift-click to add to the selection, drawing clips in the arranger
- more than 16 tracks, track reordering, track groups/folders
- DAW integration: Mackie Control or other control-surface sync (removed 2026-10-07; `archive/120-daw-track-sync.md`)
- Linux and Windows (§ Platforms): Stev is a macOS app; fork it to take it elsewhere
- CoreMIDI timestamped output, handing each MIDI Out message its time instead of sending it on time from `"midiout"`. Evaluated 2026-12-13 and dropped: the probe puts `"midiout"`'s lateness at p99 5–30 µs and the CoreMIDI loopback at 62 µs, while a class-compliant USB interface moves data in 1 ms frames and a DIN message takes ~1 ms, so the most it could gain is inaudible. midir can't send at a future time, so the output would move to the `coremidi` crate; messages handed over early break the stop's rule that only what reached the port is logged and released (`160` § The queue), and `MIDIFlushOutput` doesn't reach the virtual port, whose receivers may play a future-stamped message on arrival, early. Only an interface whose driver schedules the timestamp in hardware would gain. Back only if `midi_timing` or a user shows MIDI Out jitter above the 1 ms the link adds (`160` § Timing)

**Never in scope:** VST2 or any VST format older than VST3. The VST2 SDK is no longer licensed by Steinberg and cannot be redistributed under `MIT OR Apache-2.0`; only VST3 (MIT since SDK 3.8) and newer formats. See `180-vst3-host.md`.
