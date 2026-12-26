# Tempo sections

**Status: agreed 2026-12-25; phase 1 built 2026-12-25, phase 2 built 2026-12-26. Issue: #68.** A project can change tempo along the timeline. `S` places a section marker on the bar at the arranger cursor; from there on the music plays at that marker's tempo, until the next section marker. A section is the stretch from one marker to the next (the first one from bar 1, at the project tempo), and nothing about it is stored beyond the markers. The point is capture: **a section's only clip is its tempo reference, exactly as a project's only clip is today** (`220`), so a noodle played stopped at its own speed can be captured, shaped and fitted with Enter inside the project, in a section of its own, instead of in a new project. Reverses `280`'s *Not planned* line on tempo changes along the timeline; the meter stays one per project.

## Background

Many projects start as noodling, and a new idea is usually captured stopped, at whatever speed the hand chose. In a project that already has a tempo, that take doesn't fit: a later clip is rounded to whole bars at the project tempo when it is committed (`040`), the played length is gone, and Enter only fits the project's only clip. So today each new idea goes into a new project. Tempo sections let it stay in the project, and also allow arrangements that change tempo on purpose.

What the design leans on:

- **The first-clip workflow is already a rule that reads what's there, not a stored state** (`220` § Fitting the tempo is an action): "while the project has one clip" is checked when the user acts. Replacing *the project* with *the section* in that rule carries the whole workflow over: the stopped `/`, the loop, `[`/`]`, Enter and `⌥=`/`⌥-`.
- **Everything is placed in ticks.** Clips, notes, automation (`730`), markers and the grid are musical time; the tempo only says how fast playback moves through it. A tempo change never moves anything.
- **The markers' strip and gestures exist** (`600`): flags under the ruler, a drag to move, a focused strip with `Delete`, carried by the time edits.
- **The meter is already saved as a list** of `MeterData { bar_index, … }` (`060`), the shape a tempo list takes too.
- **`S` is free** (`010` lists bare `S`, `D`, `U` as spare).

## Decisions

1. **A section marker holds a tempo from its bar onward, until the next one.** Step changes only, no ramps. The first section starts at bar 1 with the project tempo and has no marker: it can't be dragged or deleted. A project without section markers is one section, so it behaves exactly as Stev does today.

2. **Sections are placed by hand, never by Stev.** `S` places a section marker on the bar line at or before the arranger cursor (running or stopped, always the cursor, as markers are, `600` decision 3), at the tempo already in effect there, so nothing sounds different until a fit or a tempo change. `S` where a section marker already is does nothing. A command (`Action::AddTempoSection`), rebindable, a row in the keymap table. A stopped take does start one by itself (decision 13, which reverses the first version of this decision: extending a song at its own tempo now takes a running capture, or a stopped one trimmed with `]`).

3. **Section markers are their own kind, not numbered markers.** They sit in the marker strip (`600` decision 2), drawn differently from the numbered flags and labelled with their BPM (`93.00`), never taking one of the nine slots: a recall slot jumps, a section marker sets the tempo, and one flag shouldn't do both jobs. From the strip they take the markers' gestures: a drag moves one, snapped to bar lines, held after the previous section marker and before the next; focused, `Delete` removes it. No names, no recall by digit. A click on a section flag selects it and moves nothing. The two kinds share the strip's one selection: `←`/`→` step through every flag by tick, while `Delete` goes on to the next marker of the same kind, so a run of deletes among the numbered markers never reaches a tempo.

4. **Bars are bars in every section.** Section markers snap to bar lines, so bar lines run straight across a tempo change, and the arranger and the piano roll stay drawn in ticks: a bar is as wide at 140 BPM as at 90, the fast section only plays through it sooner (Ableton's arrangement, not Logic's time-scaled one). The grid, snap, the density levels, triplets, quantize and the metronome all work from that grid, at the section's tempo.

5. **A section's only clip is its tempo reference.** Everything `220` says of the project's only clip holds for the only clip in a section:
   - a stopped `/` into an empty section keeps the take's exact window, no whole-bar rounding, the loop goes over it and looping turns on;
   - while it is the section's only clip, the loop follows its edges, and `[`/`]` are exact;
   - **Enter fits that section's tempo** to it (`RetimeClipEdit::fit_sole_clip` → per section), with the octave correction and the 20–300 BPM refusal as today; other sections keep theirs;
   - `⌥=`/`⌥-` on it move that section's tempo with it, keeping its sound.

   Once a second clip is in the section, the ordinary rules apply there, as in a project today. The loop rule applies to every section with one clip, a one-clip intro of a finished song included (accepted 2026-12-25: such a clip is mostly trimmed right after its first take anyway). The clip doesn't set the tempo by itself: Enter does, as today.

6. **A clip belongs to the section its start is in**, counting clips on all tracks. A section's "only clip" is the only clip whose start lies in that stretch of the arrangement.

7. **Enter refuses a clip that runs past the next section marker**, with a footer line, as it refuses a fit outside the tempo range (`040`): fitted, its notes would play across two tempos. Trim it with `]` or move the marker. Likewise a stopped `/` into an empty section treats the next section marker as the end of its room, as it does the next clip (`040`), so the exact window never crosses it.

8. **The BPM chip, tap tempo (`T`) and the stopped metronome act on one section.** Stopped, the section at the cursor: the click pulses at that section's tempo, so a noodle can be played to it. Running, the section under the playhead, so a tap or a chip drag changes what is heard. The chip shows that section's tempo.

9. **Deleting a section marker merges its section into the one before.** Its clips keep their ticks and so play at the earlier tempo: a fitted noodle sounds faster or slower until `⌘Z`.

10. **Time edits carry section markers, and duplicate time copies them.** Insert time and delete time move them as they move numbered markers (`600` decision 9), except that what follows a deleted span keeps its tempo (decided 2026-12-25): when a section starts inside the span and runs on past it, its marker moves to the cut; only the markers of sections deleted whole are removed. A marker that a delete from bar 1 brings to bar 1 becomes the first section, its tempo the project tempo. So deleting the time around a section marker doesn't remove it: decision 9 does. Unlike numbered markers, **duplicate time copies the section markers inside the source span** (decided 2026-12-25), so the copied bars keep their tempo changes. The copy opens at the tempo its source started at: when that isn't the tempo where it lands, a section marker is placed at the copy's start too (`TempoMap::copy_span`). Only the time-range duplicate (`⌘⇧D`) copies them; duplicating clips copies no time and no markers.

11. **An emptied section keeps its tempo.** An empty *project* resets to the default tempo (`060`); a section whose clips are all removed keeps its marker's tempo, set on purpose.

12. **Undoable, saved, dropped from templates.** Placing, moving and deleting a section marker, and every tempo change, are undo steps (the tempo edits as today, `SetTempoEdit`/`RetimeClipEdit`, now per section). Saved in `ProjectData` beside `tempo_us` (which stays the first section's tempo), as a list `tempo_changes: Vec<TempoChangeData { tick, tempo_us }>` (the marker's tick, always on a bar line: a tick, as the numbered markers' `MarkerData::tick`, so a meter change never moves one), `#[serde(default, skip_serializing_if = "Vec::is_empty")]`, hashed by the fingerprint. An older Stev would ignore the list and play every section at the first tempo, so **`PROJECT_FORMAT` goes to 4** (`620`). Save as template drops them, as it drops markers: a template has one tempo.

13. **A stopped take starts its own section** (added while building phase 1, 2026-12-25, after hand-testing an Enter-only version: by the time of Enter the commit had already rounded the take and left the loop alone, so the first-clip workflow never ran). A stopped `/` (no marquee) that lands in a section holding other clips places a section marker on the bar line at or before the take, at the tempo already there, so the take is its section's only clip and gets everything a project's first clip does from the commit on: the exact window, the loop over it with looping on, exact `[`/`]` with the loop following, and Enter fitting the tempo from the window as `]` left it. If a clip in the old section starts after the take (any track), a second marker on the bar line at or before that clip keeps the old tempo for it, and the take's room ends there. Neither marker changes what is heard until the take's tempo is set. Part of the commit's own undo step (`CommitClipEdit` holds the map before and after; `Sequencer::take_section_map` plans it). No marker when the take is already alone in its section, nor when another clip on any track plays between the take's bar line and its start (one that starts in that bar, or runs on over the bar line: fitted, the take would leave it playing across two tempos), or the next one starts in that same bar: the take then shares its section and is rounded as a later clip is. A running take and a marquee `/` place none. The metronome plays no part. `S` and the stopped take are separate: `S` places a marker and nothing else.

14. **A finished section at the same tempo folds into the one before** (added 2026-12-25, after hand-testing: a run of takes at one tempo left a row of equal flags). The next stopped take (no marquee) removes, in its own undo step, every section marker that repeats the tempo before it and whose section's only clip is whole bars from a bar line of its own (`Clip::is_whole_bars`, the check that makes Enter a no-op): such a take has nothing left to fit. Not at the take's `/`, when its tempo isn't known yet, nor at Enter, which a take trimmed to whole bars with `]` never needs. Kept: a take still to be fitted, an empty section (an `S` placed ahead of a take), a section of several clips, one after an only clip still to be fitted (folding would stop that clip being an only clip), and the markers at both ends of the section the new take lands in. Tempos compare exactly, never "near enough": rounding one to the other would change how a take plays. A marker placed with `S` folds by the same rule, as nothing says who placed it. A folded clip is an ordinary later clip: the loop no longer follows it and `⌥=`/`⌥-` leave the tempo alone. (`Sequencer::fold_finished_sections`.)

## Technical choices

- **The tempo map** is a model of its own (`models/tempo_map.rs`, like `Markers`): the first tempo and the changes, sorted by tick, one per tick, none at tick 0; the time between two ticks through it (`nanos_between`); its own insert/delete/copy for the time edits. The sequencer owns it (`Sequencer::tempo_map`); the view gets a copy whenever it differs from the last one sent (`UiEvent::TempoMapChanged`, from the `"sequencer"` thread's loop, so every path that changes it is covered).
- **The live tempo.** The shared `tempo` atomic, which the clock, the plugins' `BlockTransport`, the MIDI input stamping and the chip read, holds the tempo of the live section: the playhead's while running, the cursor's while stopped (`Sequencer::publish_tempo`, after every tick played and every command). So none of those readers changed: the clock reads the atomic at each ~1 ms firing and takes a change within one firing; ticks are counted one per firing as before, so the `clock_tick ≡ playback_tick (mod region_length)` invariant (`150`) is untouched.
- **The metronome** needs nothing: it clicks on ticks, and a change falls on a bar line, which is a beat.
- **Plugin blocks** take the tempo at block granularity: a block straddling a change reports the tempo of the section it began in, and the next block the new one. Splitting blocks at a change was dropped: notes are placed by sample from their instant, which already follows the change, so only a synced LFO or delay hears it a block late. The MIDI-out delay queue (`160`) needs nothing.
- **A loop region across a change** plays both tempos; nothing special.
- **Audio export** renders in virtual time and follows the map: each tick of the run carries its instant from `nanos_between` over the plan's start, so a run across a change changes pace there. The export folder's name carries the tempo the export starts at. **A MIDI clip export** writes the tempo of the clip's section.
- **The performance lane**: a jump into another section lands in that section's tempo; launch quantize (`610`) waits for the beat of the section it leaves. Rendering a run (`/` on the armed lane) that crosses a section marker is **refused** with a footer line at first and left for later.
- **A running `/` across a change** works on ticks as today; pinned with a test rather than designed for.
- **Automation** is in ticks and is untouched by a tempo change or a fit, as today.
- **The MCP server** reports each section's tempo in its reads; writing section markers waits for a later phase.

## What it does not do

- **No tempo ramps**, no tempo automation lane.
- **No meter changes**: one meter per project still (the meter list stays one entry).
- **No automatic sections** beyond the stopped take's (decision 13): none from a running capture, a gap or a detected tempo, nor from whether the metronome was on.
- **No time-scaled arranger** (decision 4).
- **No section markers in the overview** or the clip view.

## Docs and tests the build owes

- `010`: `S`, the strip's gestures on section markers (and `FIXED` for the mouse). `020`: the section's only clip in § Views. `030`: the section flags in the marker strip, the chip showing the section's tempo. `040` and `220`: "the project's only clip" → "a section's only clip", Enter's per-section fit and its new refusal, the room ending at the next section marker. `050`: the section-marker edit, duplicate time copying them. `060`: `TempoChangeData`, format 4, the template rule, the emptied-section tempo. `110`/`610`: jumps across sections, the refused run. `130`/`180`: the per-block tempo and the split. `150`: the clock across a change. `360`: the reads. `280` and the README: the Not planned line removed. `CHANGELOG.md` `[Unreleased]`: Added, and the format bump under Breaking if `620` says so.
- Tests: the tempo map (tick ↔ time across changes, one per bar, insert/delete/duplicate time), the section of a clip, the per-section only-clip rules (stopped `/` exact into an empty section and rounded into a section with a clip, Enter fitting only that section, refused across the next marker, `⌥=`/`⌥-`), the loop rule per section, `T` and the chip acting on the cursor's or the playhead's section, delete merging, undo of each, the save round trip, an older project loading as one section, a frozen format-4 fixture, the template dropping them, the clock invariant across a change, the metronome across a change, the plugin block split, an offline export across a change.

## Phases

1. **Sections you can place and fit** (built 2026-12-25, with decision 13). The tempo map and its persistence (format 4), playback, the clock, the metronome and the plugin transport across a change, `S`, the section flags in the strip with their BPM, the per-section only-clip rules (stopped `/`, loop, `[`/`]`, Enter, `⌥=`/`⌥-`), the chip and `T` per section, the time edits, templates.
2. **Editing them in the strip** (built 2026-12-26). Dragging and deleting section markers from the focused strip.
3. **The rest.** Export details, the performance lane across sections (the refused run), the MCP reads.
