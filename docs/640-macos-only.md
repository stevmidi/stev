# macOS Only

**Status: agreed 2026-12-11; both phases built 2026-12-11 (tag `cross-platform-final` pushed). Two phases, then candidates. Issue: #55.** Stev becomes a macOS app and nothing else: the Linux and Windows code, their CI jobs and the docs about porting are removed, not just left untested. Intel Macs stay supported beside Apple Silicon. This reverses the goal of 2026-12-10 that Windows be supported like macOS (`630` § Status), and replaces `280` § Platforms' "ports welcome" with "forks welcome".

## Why

- **The author doesn't use Windows or Linux.** `260` § Rules for a port asks a port's maintainer to stay and use the platform, because the author can't reproduce its bugs. Taking Windows on as the author's own port broke that rule from the start: a Windows release would always be the version used least and tested last. macOS is where the author makes music, and where Stev's bugs are found.
- **Windows was costing shared code.** Phase 2 of `630` put a per-frame message pass into the shared editor pump (a no-op on macOS) and left an open stutter with Serum 2 that macOS doesn't have. Phase 1 measured shared WASAPI at 53.9 ms out, which led to a Steinberg agreement, trademark notices and an LLVM build for ASIO, with exclusive WASAPI after it. Each was reasonable alone; together they made the port the project.
- **Supported on one platform but compiled for three keeps the cost without the benefit.** That was Stev before 2026-12-10, and most of its cost is still here: 115 `cfg(plugin_host)` sites in 33 files and 79 sites for Linux or Windows in 26 (some files have both), three CI runners, a cross-platform clippy check before every push touching a gate (`080` § Agentic Editing), docs written for porters, and a `⌘`-means-`Ctrl` layer in the keymap. All of it serves platforms nobody uses Stev on.
- **What macOS-only makes possible** is listed in § Candidates. None of it is promised by this decision; each is picked up, or not, on its own merit.

## Decisions

1. **macOS only, on Apple Silicon and Intel.** The release stays a universal app (`release.yml` builds both slices today). CI's gate runs on Apple Silicon (`macos-26`), with a clippy pass for Intel (added 2026-12-11); Intel's tests run on the Intel Mac, as now. The minimum macOS version doesn't change here.
2. **The other platforms' code is removed, not gated.** Every `cfg(target_os = "windows")` and `cfg(target_os = "linux")` branch goes, with its files (`window/windows.rs`, `editor_keys/windows.rs`, the Windows module loader and scan-child setup, the Windows and Linux bodies in `thread_priority.rs`, `paths.rs`, `midi/port.rs`, `midi_drag.rs`, `workgroup.rs` and the rest), the Windows and Linux dependency tables in `Cargo.toml`, and the code that exists only because another OS needed a seam:
   - `run_held_back_messages` and its call in `pump_instrument_editors`;
   - `window::plugin_scale` (always `None` on macOS) and the scale plumbing behind it in the VST3 and CLAP editors;
   - the keymap's reading of `⌘` as `Ctrl` off macOS, and the README line saying so (the Keyboard tab's spelled-out labels, `⌘` as `Cmd+`, stay: the bundled fonts have no `⌘` glyph);
   - the per-OS split of `window/`, `editor_keys/`, `vst3/module/`, `vst3/child/` and `catalog::install_roots`, folded back into single files (each now a plain `.rs`, its folder gone).
3. **No gate is left for macOS itself.** With one platform, `cfg(target_os = "macos")` and `cfg(plugin_host)` say nothing: they are removed, with the `cfg_attr(not(…), allow(dead_code))` attributes they forced. `build.rs` stops setting `plugin_host` and instead fails a build for any other target with one clear line ("Stev builds on macOS only, see `docs/640-macos-only.md`"), so a Linux or Windows user gets that message instead of a wall of `objc2` errors. The macOS dependency table becomes plain `[dependencies]`.
4. **Cross-platform libraries stay.** cpal, midir, eframe/winit, `dirs` and the rest cost almost nothing and work well on macOS. Removing *our* cross-platform code doesn't mean replacing them. One is replaced only when a native API solves a problem that is measured or felt in use (§ Candidates).
5. **What came out of the Windows work and is better on macOS too, stays:**
   - plugins told the playhead in samples (VST3) and seconds (CLAP);
   - the scan cache keyed on the plugin's executable rather than its bundle folder (`630` decision 12), which catches an in-place update on APFS too;
   - the timing probe and its fixes (`260` § Timing), as a macOS tool: the absolute-deadline `"clock"` loop, the short final sleep in `"midiout"`, raised priority for the two timing threads;
   - #53 (a plugin that throws while loading closes Stev) and #54 (rescan failed plugins) stay open: a foreign exception aborts on macOS too, and the cache's failed entries are shared. Their Windows wording gets a note that they apply on macOS.
6. **The Windows history is kept, findable.** Before anything is removed, the last commit with the cross-platform code is tagged `cross-platform-final` and pushed. `630` and `260` move to `docs/archive/` with a line at the top pointing to this file and the tag. The `windows-editor-keys` branch (phase 3's key probe, never run) is deleted locally and on origin; an unrun probe is quick to write again.
7. **Forks welcome, ports not taken in-tree.** `280` § Platforms says Stev is a macOS app; someone who wants it elsewhere is welcome to fork it from `cross-platform-final` or from `main`, under the same licence. `CONTRIBUTING.md` drops "a port, or a step of one" and "small Linux and Windows fixes" from what it invites, and its § Linux and Windows; the bug form (`bug_report.yml`) asks only for the macOS version and the Mac. `280` § Not planned says Linux and Windows, with no "unless a maintainer" clause. `CONTRIBUTING.md` says it bluntly, so nobody spends a weekend on a port first: "Pull requests that add Linux or Windows support are closed; fork Stev instead." Such a pull request is closed with a short comment pointing there. It also asks a fork to take a name of its own rather than "Stev", so it isn't mistaken for this project: the licences grant the code, not the name (Apache-2.0 § 6 says so outright).
8. **The issues.** #52 (VST3 on Windows) and #6 (MIDI Out timing on Linux and Windows) are closed as not planned, each with a comment pointing here. #5 (Apple Silicon reports) stays.
9. **Changelog.** The unreleased Windows lines (VST3 on Windows, the 1 ms timer, the hot-plug fix) are dropped, since no release ever carried them. One line goes under `Removed`: Stev no longer builds on Linux or Windows; both built from source only and were never supported. No project file is affected, so it isn't marked Breaking.

## Docs

In the same change as the code, as the ground rules ask:

- **Archived:** `260-porting.md` and `630-windows-vst3-host.md`, each with a pointer to this file and the tag. What in `260` § Timing is about macOS (the findings, the timing probe and how to run it) moves into `160-midi-out-offset.md` first, so the archive holds only what is Windows or Linux.
- **Rewritten:** `280` § Platforms (macOS only, Apple Silicon and Intel, forks welcome) and § Not planned; `000` (CI, the thread table's per-OS notes, the module layout, build instructions); `080` § Agentic Editing (the cross-platform check and its pkg-config stub go) and § Licensing (the ASIO exception goes); `130` and `180` lose their Windows sections and any "(macOS-only)" wording, which now says nothing; `170` loses MMCSS; `010` and the Keyboard tab lose their "`Ctrl` elsewhere" wording.
- **Outside `docs/`:** `AGENTS.md` (the opening paragraph, the gate's "CI runs on macOS, Linux and Windows", the index rows of `260` and `630` moved to Archived, this file added); the README (the status quote, the `⌘ is Ctrl` line, the build instructions' Linux packages, the Not planned list); `CONTRIBUTING.md` and the bug form (decision 7); the website's "Linux and Windows builds exist" sentence (`site/index.html`); `about.toml` already lists only the two macOS targets.
- **CI:** the gate's matrix becomes `macos-26` alone, and its Linux package step and Linux-only `fmt` condition go (`fmt` runs on macOS). The licence job and Pages stay on Ubuntu: they build nothing of Stev's.

## Phases

1. **Remove the other platforms.** Tag `cross-platform-final`, then on one branch: decisions 2, 5, 7 and 9, the CI change, the docs above, the build guard of decision 3. The gates for macOS stay in this phase, so its diff is deletions of whole branches and files, easy to check against the tag. Close the issues (8) when it lands.
2. **Remove the gates.** Decision 3's remaining part: every `cfg(target_os = "macos")`, `cfg(plugin_host)` and the `allow(dead_code)` attributes they forced, the per-OS file splits folded back (decision 2's last bullet), the macOS dependency table made plain. Mechanical and wide, so it is its own branch: nothing changes in behaviour, and the gate is the test.

Each phase gets the full build gate; neither needs a hand test beyond a launch and a plugin editor opened, since nothing macOS runs changes.

## Changes while building

- **The AI tab's `Unsupported` became `UnknownPath`** (phase 2). With `cfg(unix)` gone, the only way not to show the Claude Code command is a binary path Stev can't read, so the case and its line say that.
- **Port names match exactly** (phase 1). Stripping the ALSA client:port suffix went with Linux.

## Candidates

What macOS-only makes possible, each its own design if picked up, added to `280` § Candidates in the author's order. None is part of this decision.

- **A real menu bar.** A File menu with Save, Save As and New would make `⌘S`, `⇧⌘S` and `⌘N` work from a focused plugin editor as ordinary menu shortcuts, and the `NSEvent` local monitor that catches them today (`editor_keys`) could go.
- **CoreMIDI timestamped output.** CoreMIDI schedules a message for a future host time, so the `"midiout"` delay thread and its final-sleep wait (`160`) might give way to handing each message its time. Worth it only if the timing probe shows it beats what is measured now.
- **Audio Units hosting.** Many macOS-only instruments ship as AU, some only as AU. A large feature, but one only a macOS app can justify, and the format-agnostic host (`130`) was built to take another format.
- **A signed and notarized app** (#7, already in `280`): simpler with one platform to ship.
- **Shorter docs.** Done with the two phases: the porting material lived mostly in `260` and `630`, now archived and out of the index; the last asides in the indexed docs and comments went on 2026-12-11.

## Open questions

- **The order of the candidates** in `280`, decided when this lands.
