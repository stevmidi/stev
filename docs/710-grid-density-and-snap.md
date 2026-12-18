# Grid Density, Triplets and Snap

**Status: agreed 2026-12-17. Three phases; phase 1 built 2026-12-18.** The grid stays adaptive to the zoom (`grid.rs`), but how dense it gets becomes the user's choice: `⌘1` narrows it and `⌘2` widens it across five levels, as in Ableton. `⌘3` turns on a triplet grid, `⌘4` turns snap off, and `⌘` pressed during a drag lets that drag go off the grid. The markers' set chords move from `⌘1`–`⌘9` to `⌘⌥1`–`⌘⌥9` to make room. Fixed grids (1/16 regardless of the zoom) are left for later.

## Why

- **The piano roll is too fine when fully zoomed out.** The clip view's zoom-out floor is the whole clip across the width, so a 1–4 bar clip has hundreds of pixels per bar even at home. The sub-beat threshold is 6 px (`PIANO_ROLL_MIN_SUB_BEAT_PX`), Ableton's Narrowest density, so home snaps to 1/32–1/128. Ableton defaults to Medium; most DAWs land on 1/16 for a bar or two.
- **One density doesn't fit every hand.** The 6 px was chosen so clip ends can be set by ear (~5–10 ms). That is a zoom-in job; it shouldn't make placing notes at home fiddly. A density the user steps through covers both.
- **No way to place off the grid.** Snap is always on, so a note can only be nudged off the grid by zooming in until the grid is finer than the nudge.
- **No triplets.** The ladder is binary; a triplet figure can't be drawn or moved onto its place.

## Decisions

### Density

1. **Five levels, Ableton's names:** Widest, Wide, Medium, Narrow, Narrowest. Each is twice the spacing of the next narrower one. The level sets the minimum spacing of a rung *finer than a beat* (`GridSurface::min_sub_beat_px` today): the piano roll's Narrowest is today's 6 px (Narrow 12, Medium 24, Wide 48, Widest 96), the arranger's 8 px (Narrow 16, Medium 32, Wide 64, Widest 128).
2. **Both panes default to Narrow.** For the piano roll that is one step wider than today: a 1-bar clip at home on a ~1300 pt view snaps to 1/64, 2 bars to 1/32, 4 bars to 1/16. For the arranger Narrow *is* today's 16 px, so its default view doesn't change.
3. **The beat and bar tiers are untouched.** `MIN_SNAP_PX`, `MIN_BEAT_PX`, `MIN_BAR_PX` and the ruler and label spacings stay as they are. The level only decides how far below the beat the snap goes, so Wide and Widest stop at the beat in a zoomed-out arranger rather than dropping beats.
4. **The finest rung stays reachable.** The floors (a 256th in the piano roll, a 16th in the arranger, `snap_floor_ticks`) don't move: at any level, zooming in far enough reaches them.
5. **Per pane, acting on the pane with the keyboard**, as the zoom keys do. `grid_tiers` already picks the surface from `active_pane()`; it gains the pane's level. One `GridDensity` enum, one level per pane.
6. **`⌘1` narrows, `⌘2` widens** (`Action::NarrowGrid`, `Action::WidenGrid`, category View, rebindable). At Narrowest (or Widest) the key does nothing.
7. **Not saved**: each pane starts at Narrow at every launch. Nothing is added to the settings or the project file. Saving it is part of the wider view-state topic (§ Not taken).

### Triplets

8. **`⌘3` toggles the triplet grid** (`Action::ToggleTripletGrid`). With it on, the rungs below the beat become thirds of the beat and their halves: beat/3, beat/6, beat/12 … down to the floor's neighbourhood (in 4/4: 1/8T, 1/16T, 1/32T …; in x/8 the beat is an eighth, so 1/16T first). PPQN 960 divides through every one of them down to 5 ticks.
9. **Only below the beat.** The beat, half bar and bar rungs stay as they are, so every rung still divides every coarser one (`grid.rs`'s invariant) and bar and beat lines stay on the snap grid. When the snap is at the beat or coarser, triplets change nothing.
10. **Per pane, as density is (decision 5), and not saved**: it starts off at each launch. Saving view state like this is a wider topic, left for later (§ Not taken).

### Snap

11. **`⌘4` toggles snap** (`Action::ToggleSnap`). With snap off, every gesture that snaps today takes the raw tick under the pointer: cursor clicks, note move and resize (the move's offset, which `gestures.rs` snaps relatively today), the window band's edges, wheel-lane spans, the duplicate span, and in the arranger time selection, clip moves and edges, the loop band (`580`) and marker drags (`600`). The arranger's clip-edge magnet (`pointer_tick_at`) goes off with it. The grid is still drawn.
12. **The arrow keys still step by the grid.** A key has no position to take a raw tick from, so `←`/`→` keep walking `snap_ticks`, snap on or off.
13. **`⌘` during a drag inverts snap for that drag**, Ableton's rule. Held *at the press* on a note, `⌘` is the velocity drag, as now (`020` § Velocity Drag). Pressed *after* a drag has started, it turns snap off (or on, with snap toggled off) for as long as it is held; released, the next move snaps again. Read live on each move, as `⌥` already is for copy. Applies to every drag in decision 11.
14. **Per pane, as density is (decision 5), and not saved**: snap starts on at each launch, so a forgotten snap off can't follow the user into the next session. A pane with snap off and one with it on is accepted; the readout (decision 15) says which.

### The readout

15. **The snap value is shown** (e.g. `1/16`, `1/16T`, struck or dimmed when snap is off), so a level, triplets or snap off is never invisible state. Where it sits (the right end of the timeline strip, as Ableton does, or the clip view's gutter) is decided from a mock-up first. Ableton's adaptive grid shows the value the zoom chose, and so does this.

### Markers move

16. **Setting a marker moves to `⌘⌥1`–`⌘⌥9`**; plain `1`–`9` still recall. The action ids stay; only the defaults change. The digit still names the slot. `⇧`-digits are out (Nordic layouts type `⇧7` as `/`, which is capture), `⌥`-digits too (Nordic `⌥8`/`⌥9` are `[`/`]`), `⌃`-digits are unused in Stev and macOS can claim them for Spaces. `⌘⌥` with a letter already works on Nordic layouts (`⌘⌥E`, `⌘⌥S`), which suggests the digit arrives as itself; the hand test confirms it.
17. **A saved keymap is safe.** `SettingsData::keymap` stores only overrides, and a user binding wins over a new default (`060`), so a user who rebound a marker keeps it, and the new grid default loses that chord.
18. **`⌘5`–`⌘9` become free.**

## Building

1. **Phase 1, density and the marker keys** (decisions 1–7, 16–18): `GridDensity`, the per-pane level on `Display`, `grid_tiers` taking the level, the two actions and the marker defaults in `ACTIONS`. Tests in `grid.rs` (each level's threshold, defaults equal to today's arranger, monotonic in zoom at every level) and the keymap's conflict test.
2. **Phase 2, snap** (decisions 11–15): the snap switch and the live `⌘` read behind one helper that every snap site calls instead of `cursor_grid_ticks` (the arrow step keeps the latter), and the readout after its mock-up.
3. **Phase 3, triplets** (decisions 8–10): a triplet ladder below the beat in `ladder`, the ruler's "no finer than a 16th" rule (`sixteenth_straight_ticks`) given its triplet twin, tests that every rung still divides the next.
4. **Hand test**, each phase: home on 1-, 2- and 4-bar clips at every level; `⌘⌥1` sets marker 1 on the author's Norwegian layout; `⌘` pressed mid-drag on notes, the window band, a clip edge, the loop band and a marker; `⌘` held at the press still the velocity drag.
5. **Docs and changelog**: `030` (the grid), `010` (the four keys, the markers' chords), `020` (§ Velocity Drag, the `⌘` rule), `600` (the set chords), `grid.rs`'s module doc and the stale `GridSurface` comment (it still says the piano roll uses 8 px). `CHANGELOG.md`: grid density, triplets and snap under `Added`; the marker chords under `Changed`.

## Changes while building

- **Phase 1: the piano roll's Widest doesn't reach the floor.** At `MAX_PX_PER_BEAT` (3840 px a beat) a 256th is 60 px apart, short of Widest's 96, so at Widest the piano roll's finest snap is a 128th; every other level, and the arranger at every level, reaches its floor (decision 4). Left as it is: raising the maximum zoom for one level wasn't worth it.

## Not taken (for now)

- **Fixed grids** (8 bars … 1/32 regardless of the zoom): left for later, by decision. When they come, the likely shape is narrowing and widening stepping past the adaptive levels into fixed ones.
- **Saving the density, triplet and snap settings**: left for a wider look at which view state is saved and where (Ableton saves them in the Set).
