//! The zoom-adaptive timeline grid: [`GridTiers`] and the pure [`grid_tiers`]
//! that picks them from the on-screen scale. One rule drives the grid lines,
//! ruler labels, mouse/keyboard snap and cursor-follow paging of the arranger
//! and the piano roll alike, so what you see is what you snap to. Phase 2 of
//! `archive/190-arranger-zoom.md` (arranger) and of `archive/200-clip-view-zoom.md` (clip
//! views); the rendering side is `030-ui-design.md` § Grid Hierarchy.
//!
//! The ladder follows the project's [`Meter`]: binary subdivisions of the
//! counted beat up to the beat, the half bar when the numerator is even,
//! then doubling whole bars. Every rung divides every coarser one, so each
//! tier divides the next and a tick snapped at one zoom is still on the grid
//! at any coarser zoom. Most rungs are 2× their neighbour, so a tier switch
//! reads as half the lines appearing or vanishing; only the step from the
//! beat to the (half) bar can be wider (3× in 3/4, 7× in 7/8). No hysteresis
//! needed either way.
//!
//! How far below the beat the snap goes is the pane's [`GridDensity`]
//! (`⌘1`/`⌘2`, `710-grid-density-and-snap.md`): it scales the spacing a
//! sub-beat rung needs, and nothing else. What the rungs below the beat are
//! is the pane's [`Subdivision`] (`⌘3`): halves of the beat, or with
//! triplets on its thirds and their halves. The rungs from the beat up are
//! the same either way, so the triplet ladder keeps the invariant too (the
//! step from a third of the beat to the beat is 3×).

use std::iter::successors;

use crate::core::time::{Meter, PPQN, sixteenth_straight_ticks, sixteenth_triplet_ticks};

/// Coarsest structural spacing, in bars. Past this the bar tier stops
/// coarsening; the zoom-out floor (`ARRANGER_MIN_PX_PER_BEAT`) keeps it out
/// of reach in practice.
const MAX_BAR_TIER_BARS: i32 = 64;
/// Finest ladder rung, in ticks: a 256th note — the finest binary
/// subdivision of a quarter (and so of an eighth) that stays a whole tick.
/// The same in every meter. The piano roll snaps down to it when zoomed in
/// (setting a clip's end by ear needs ~5–10 ms, a 32nd is ~60 ms at 120 BPM);
/// the arranger's snap floor stops it well above.
const FINEST_RUNG_TICKS: i32 = PPQN / 64;

/// Snap / finest drawn tier: the finest rung at least this far apart, px.
/// 8 keeps the default 32-bar view's beat (≈ 9.95 px) as the snap and stops
/// the grid ever drawing lines tighter than it.
const MIN_SNAP_PX: f32 = 8.0;
/// The piano roll's spacing for the rungs finer than a beat at
/// [`GridDensity::Narrowest`] — Ableton's "Adaptive: Narrowest": a 2-bar clip
/// fitted to a ~1300 pt clip view snaps to 64ths, 16 steps a beat, and
/// zooming in keeps halving the step down to `FINEST_RUNG_TICKS`. Each wider
/// density doubles it (`710-grid-density-and-snap.md` decision 1), so the
/// default [`GridDensity::Narrow`] is 12 px.
const PIANO_ROLL_NARROWEST_SUB_BEAT_PX: f32 = 6.0;
/// The arranger's spacing for the rungs *finer than a beat* (8ths, 16ths) at
/// [`GridDensity::Narrowest`], doubled per wider density. Its default
/// [`GridDensity::Narrow`] is 16 px, the arranger's long-standing spacing:
/// 8ths arrive at 32 px/beat and 16ths at 64, so beats are the finest step
/// at full zoom-out on any window width. (With the 8 px snap threshold a
/// wide window's default 32-bar view, ≥ 16 px/beat, already showed 8ths
/// before any zooming.) Eye-tuned.
const ARRANGER_NARROWEST_SUB_BEAT_PX: f32 = 8.0;
/// Beat tier: drawn only when beats are at least this far apart, px.
const MIN_BEAT_PX: f32 = 8.0;
/// Bar tier: a bar line at least this far apart, px — below it the
/// structural tier coarsens to every 2, 4, 8 … bars.
const MIN_BAR_PX: f32 = 16.0;
/// Ruler graduations for the rungs finer than a beat: at least this far
/// apart, px. The ruler is a readout, not the snap grid — the piano roll's
/// narrowest 6 px snap lines are fine as faint in-lane grooves, but a crisp
/// `grid_major` tick every 6 px turns the strip between the bars into a comb.
/// Eye-tuned.
const MIN_RULER_SUB_BEAT_PX: f32 = 16.0;
/// Bar-number labels: at least this far apart, px — room for a three-digit
/// number at `FONT_SIZE_TL` plus the label's 3 px inset.
const MIN_LABEL_PX: f32 = 28.0;

/// In-lane strength of a bar line that crosses track seams — the arranger's.
/// There the lane seams, drawn in the same groove at full strength, are the
/// primary structure (tracks first, time second, as in Ableton / Bitwig):
/// full-strength bar lines matched the old 2px seams and closed every lane ×
/// bar cell into a tile, reading as a chessboard. 0.65 fixed that but made
/// bars too soft; with the seams thinned to a hairline
/// (`ARRANGER_LANE_SEAM_W`) the lattice is lighter overall and bars can sit
/// higher, still below the seams and above `BEAT_LINE_STRENGTH`. Eye-tuned.
const ARRANGER_BAR_LINE_STRENGTH: f32 = 0.8;
/// In-lane line strength of the beat tier when a finer tier sits under it —
/// the opacity of the shared groove colour (`grid_seam_color()`), which bar
/// lines draw at full strength. Eye-tuned; see `line_strength`.
const BEAT_LINE_STRENGTH: f32 = 0.5;
/// In-lane line strength of the finest visible tier (and of the beat tier
/// when it *is* the finest). Lowest of the three so the densest lines stay
/// the faintest. Eye-tuned; the near-black themes are the ones to check, as
/// their groove has the least room below the lane.
const SNAP_LINE_STRENGTH: f32 = 0.28;

/// The grid visible at one scale, every field in ticks (an amount), coarse →
/// fine: `label_ticks ≥ bar_ticks ≥ beat_ticks ≥ snap_ticks`, each dividing
/// the one before it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct GridTiers {
    /// Bar-number label spacing: a multiple of `bar_ticks`.
    pub(super) label_ticks: i32,
    /// Structural tier: every N bars (N ≥ 1). Groove tone, full-height ruler
    /// tick; also the cursor-follow paging unit.
    pub(super) bar_ticks: i32,
    /// Beat tier — `None` when beats are too tight to draw, or the bar tier
    /// has coarsened past one bar.
    pub(super) beat_ticks: Option<i32>,
    /// Finest visible tier, and the snap grid. Equal to `beat_ticks` (or
    /// `bar_ticks`) when nothing finer fits; a line is drawn once, as its
    /// coarsest tier.
    pub(super) snap_ticks: i32,
    /// Ruler graduation spacing: which lines get a tick hanging off the
    /// timeline strip. A multiple of `snap_ticks`, and equal to it at or
    /// above the beat; below the beat it thins to the finest rung at least
    /// `MIN_RULER_SUB_BEAT_PX` apart and never finer than a 16th — the
    /// in-lane grid keeps every snap line.
    pub(super) ruler_ticks: i32,
}

/// Which timeline a grid is for. The ladder and every threshold are shared
/// except the spacing a sub-beat rung (8th, 16th) needs before it is drawn,
/// and the snap floor: the arranger holds sub-beats back
/// (`ARRANGER_NARROWEST_SUB_BEAT_PX`) to keep its default view calm and stops
/// at a 16th, while the piano roll — where notes are placed — starts them
/// sooner (`PIANO_ROLL_NARROWEST_SUB_BEAT_PX`) and goes down to a 256th.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum GridSurface {
    /// The arranger: tracks of clips.
    Arranger,
    /// The clip view (`Clip`): one clip's notes.
    PianoRoll,
}

impl GridSurface {
    /// Minimum spacing, px, of a rung finer than a beat on this surface at
    /// `density`.
    fn min_sub_beat_px(self, density: GridDensity) -> f32 {
        let narrowest = match self {
            GridSurface::Arranger => ARRANGER_NARROWEST_SUB_BEAT_PX,
            GridSurface::PianoRoll => PIANO_ROLL_NARROWEST_SUB_BEAT_PX,
        };
        narrowest * density.spacing_factor()
    }

    /// The finest snap this surface ever uses (Logic's "division" floor): a
    /// 16th in the arranger, the ladder's finest rung in the piano roll.
    pub(super) const fn snap_floor_ticks(self) -> i32 {
        match self {
            GridSurface::Arranger => sixteenth_straight_ticks(),
            GridSurface::PianoRoll => FINEST_RUNG_TICKS,
        }
    }
}

/// How dense the adaptive grid gets below the beat, Ableton's five levels
/// (`710-grid-density-and-snap.md` decisions 1–7). Each is twice the
/// spacing of the next narrower one; the level only moves the sub-beat
/// threshold, so the beat and bar tiers and the snap floor are the same at
/// every level. One per pane, `Narrow` at each launch, never saved.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum GridDensity {
    /// The sparsest: sub-beat lines 16× the narrowest spacing.
    Widest,
    /// 8× the narrowest spacing.
    Wide,
    /// 4× the narrowest spacing.
    Medium,
    /// 2× the narrowest spacing: the default in both panes.
    #[default]
    Narrow,
    /// The densest: the surface's narrowest sub-beat spacing.
    Narrowest,
}

impl GridDensity {
    /// Every level, widest → narrowest, in declaration order.
    const ALL: [GridDensity; 5] = [
        GridDensity::Widest,
        GridDensity::Wide,
        GridDensity::Medium,
        GridDensity::Narrow,
        GridDensity::Narrowest,
    ];

    /// How many times the narrowest sub-beat spacing this level asks for:
    /// 16 at `Widest`, halving per level to 1 at `Narrowest`.
    fn spacing_factor(self) -> f32 {
        let narrower_steps = GridDensity::ALL.len() - 1 - self as usize;
        (1 << narrower_steps) as f32
    }

    /// The level `step` places along [`ALL`](Self::ALL) from this one
    /// (+1 narrower, `⌘1`; −1 wider, `⌘2`), stopping at either end.
    fn stepped(self, step: isize) -> GridDensity {
        // The variants are declared in `ALL`'s order.
        let at = (self as usize).saturating_add_signed(step);
        GridDensity::ALL[at.min(GridDensity::ALL.len() - 1)]
    }

    /// The nearest level `step`'s way (+1 narrower, −1 wider) whose snap
    /// (`snap_at`, the pane's `snap_ticks` at a level and the zoom now)
    /// differs from this one's, else this one: a grid key never moves to a
    /// level that looks the same, so no press is spent where it can't be
    /// seen and none has to be pressed back before the grid moves again
    /// (`710-grid-density-and-snap.md` § Changes while building).
    pub(super) fn visible_step(
        self,
        step: isize,
        snap_at: impl Fn(GridDensity) -> i32,
    ) -> GridDensity {
        let now = snap_at(self);
        successors(Some(self), |&level| {
            Some(level.stepped(step)).filter(|&next| next != level)
        })
        .find(|&level| snap_at(level) != now)
        .unwrap_or(self)
    }
}

/// What the ladder's rungs below the beat are (`710-grid-density-and-snap.md`
/// decisions 8–10): halves of the beat, or its thirds and their halves.
/// One per pane, `Straight` at each launch, never saved.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Subdivision {
    /// The beat's halves, quarters … down to a 256th: the default.
    #[default]
    Straight,
    /// The beat's thirds, sixths … (in 4/4: 1/8T, 1/16T, 1/32T …), `⌘3`.
    Triplet,
}

impl Subdivision {
    /// The other one: what `⌘3` switches to.
    pub(super) fn toggled(self) -> Subdivision {
        match self {
            Subdivision::Straight => Subdivision::Triplet,
            Subdivision::Triplet => Subdivision::Straight,
        }
    }

    /// The finest snap below the beat for a surface whose straight floor is
    /// `straight_floor` (`GridSurface::snap_floor_ticks`): the floor itself,
    /// or with triplets its triplet twin, two-thirds of it (a 16th's is a
    /// 1/16T, the arranger's; a 256th's a 1/256T, the piano roll's). The
    /// floor doesn't move (decision 4); triplets keep to its neighbourhood.
    fn floor_ticks(self, straight_floor: i32) -> i32 {
        match self {
            Subdivision::Straight => straight_floor,
            Subdivision::Triplet => straight_floor * 2 / 3,
        }
    }

    /// The finest rung the ruler graduates below the beat: a 16th, or its
    /// triplet twin, so a triplet ruler thins as a straight one does.
    fn finest_ruler_ticks(self) -> i32 {
        match self {
            Subdivision::Straight => sixteenth_straight_ticks(),
            Subdivision::Triplet => sixteenth_triplet_ticks(),
        }
    }
}

/// A pane's own grid choices (`710-grid-density-and-snap.md` decisions 5,
/// 7, 10 and 14): its density, its subdivision and whether snap is on. One
/// per pane, `Narrow` and straight with snap on at each launch, never saved.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct PaneGrid {
    /// How dense the adaptive grid gets below the beat (`⌘1`/`⌘2`).
    pub(super) density: GridDensity,
    /// Straight or triplet rungs below the beat (`⌘3`).
    pub(super) subdivision: Subdivision,
    /// Whether pointer gestures land on the grid (`⌘4`). The grid is drawn
    /// and the arrow keys step by it either way (decision 12).
    pub(super) snap: bool,
}

impl Default for PaneGrid {
    fn default() -> Self {
        PaneGrid {
            density: GridDensity::default(),
            subdivision: Subdivision::default(),
            snap: true,
        }
    }
}

/// The snap readout's text for a grid of `snap_ticks` in a meter with
/// `bar_ticks` (`710-grid-density-and-snap.md` decision 15): whole bars
/// as `1 Bar`, `2 Bars` …, anything finer as its fraction of a whole note
/// in lowest terms (`1/16`, `1/4`, and `3/8` for 6/8's dotted-quarter half
/// bar), as Ableton writes it. A triplet rung, whose fraction's denominator
/// has a factor of 3 (a 1/8T is a twelfth of a whole note), is named after
/// the straight value it is two-thirds of, with a `T`: `1/8T`, `1/16T`.
/// No straight rung has one: they are powers of two of the whole note, or
/// whole beats (the half bar).
pub(super) fn snap_label(snap_ticks: i32, bar_ticks: i32) -> String {
    if snap_ticks % bar_ticks == 0 {
        let bars = snap_ticks / bar_ticks;
        return if bars == 1 {
            "1 Bar".to_owned()
        } else {
            format!("{bars} Bars")
        };
    }
    let whole = 4 * PPQN;
    let common = gcd(snap_ticks, whole);
    let (numerator, denominator) = (snap_ticks / common, whole / common);
    if denominator % 3 == 0 {
        format!("{numerator}/{}T", denominator / 3 * 2)
    } else {
        format!("{numerator}/{denominator}")
    }
}

/// Greatest common divisor of two positive numbers.
fn gcd(a: i32, b: i32) -> i32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Which tier a grid line at some tick belongs to — its *coarsest* one, since
/// each line is drawn once. Rendering styles by role, never by rung: a bar
/// line looks like a bar line at any zoom.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum GridRole {
    /// On the structural tier (`bar_ticks`).
    Bar,
    /// On the beat tier, not the bar tier.
    Beat,
    /// Only on the snap tier.
    Snap,
}

impl GridTiers {
    /// The role of the grid line at `tick` (a multiple of `snap_ticks`).
    pub(super) fn role_at(&self, tick: i32) -> GridRole {
        if tick % self.bar_ticks == 0 {
            GridRole::Bar
        } else if self.beat_ticks.is_some_and(|beat| tick % beat == 0) {
            GridRole::Beat
        } else {
            GridRole::Snap
        }
    }

    /// Whether a finer tier sits under the beat tier. When it doesn't, the
    /// beat lines *are* the finest tier and take its dimmest tone — the
    /// finest visible tier is always the dimmest.
    pub(super) fn has_tier_below_beat(&self) -> bool {
        self.beat_ticks.is_some_and(|beat| self.snap_ticks < beat)
    }

    /// Opacity, `0.0..=1.0`, of the one groove colour an in-lane line of
    /// `role` is drawn in. Every tier inherits the bar groove and only gets
    /// softer, never a different hue or polarity, so the hierarchy reads the
    /// same in every theme and the translucent line blends with whatever it
    /// crosses (the selected-track tint, the piano-roll key rows). The finest
    /// visible tier is always the faintest: beats take the snap strength when
    /// nothing finer sits under them. `crosses_track_seams` (the arranger)
    /// softens the bar line below the lane seams it crosses — see
    /// `ARRANGER_BAR_LINE_STRENGTH`.
    pub(super) fn line_strength(&self, role: GridRole, crosses_track_seams: bool) -> f32 {
        match role {
            GridRole::Bar if crosses_track_seams => ARRANGER_BAR_LINE_STRENGTH,
            GridRole::Bar => 1.0,
            GridRole::Beat if self.has_tier_below_beat() => BEAT_LINE_STRENGTH,
            GridRole::Beat | GridRole::Snap => SNAP_LINE_STRENGTH,
        }
    }

    /// Whether the grid line at `tick` (a multiple of `snap_ticks`) gets a
    /// ruler tick. `ruler_ticks` divides the beat (or is the snap), so bar
    /// and beat lines always do.
    pub(super) fn has_ruler_tick(&self, tick: i32) -> bool {
        tick % self.ruler_ticks == 0
    }

    /// Whether the bar at `tick` gets its number drawn.
    pub(super) fn is_labelled(&self, tick: i32) -> bool {
        tick % self.label_ticks == 0
    }
}

/// The ladder's rungs in `meter` with `subdivision` below the beat, in ticks,
/// fine → coarse: a 256th, 128th … doubling up to the counted beat (a quarter
/// in x/4, an eighth in x/8), the half bar when the numerator is even (half
/// a 7/8 bar is off the beat grid), then 1, 2, 4 … `MAX_BAR_TIER_BARS` bars.
/// A rung that isn't above the beat (half a 2/4 bar, a whole 1/4 bar) is the
/// beat, listed once. With triplets the rungs below the beat are its third
/// and that halved while it stays a whole tick (5 ticks, a 1/768, at the
/// fine end in every meter); the floor (`Subdivision::floor_ticks`) stops
/// the snap well above it.
fn ladder(meter: Meter, subdivision: Subdivision) -> impl Iterator<Item = i32> {
    let beat = meter.beat_ticks();
    let bar = meter.bar_ticks();
    let (finest, below_beat) = match subdivision {
        Subdivision::Straight => (FINEST_RUNG_TICKS, beat / 2),
        Subdivision::Triplet => {
            let third = beat / 3;
            let finest = successors(Some(third), |&t| (t % 2 == 0).then_some(t / 2))
                .last()
                .unwrap_or(third);
            (finest, third)
        }
    };
    let sub_beat = successors(Some(finest), move |&t| (t < below_beat).then_some(t * 2));
    let half_bar = meter.half_bar_ticks();
    let bars =
        successors(Some(1), |&n| (n < MAX_BAR_TIER_BARS).then_some(n * 2)).map(move |n| bar * n);
    sub_beat.chain(
        [beat]
            .into_iter()
            .chain(half_bar.into_iter().chain(bars).filter(move |&t| t > beat)),
    )
}

/// Picks the grid tiers for `px_per_tick` on `surface` at `density` with
/// `subdivision` in `meter`, never subdividing the snap below
/// `snap_floor_ticks` (Logic's "division" floor), or with triplets its
/// triplet twin.
/// See the module docs and `archive/190-arranger-zoom.md` § The grid ladder
/// for the per-tier rules.
pub(super) fn grid_tiers(
    px_per_tick: f32,
    snap_floor_ticks: i32,
    surface: GridSurface,
    density: GridDensity,
    subdivision: Subdivision,
    meter: Meter,
) -> GridTiers {
    let bar = meter.bar_ticks();
    let beat = meter.beat_ticks();
    let spacing = |ticks: i32| ticks as f32 * px_per_tick;
    let min_sub_beat_px = surface.min_sub_beat_px(density);
    let snap_floor_ticks = subdivision.floor_ticks(snap_floor_ticks);

    // Finest rung at or above `min_ticks` whose lines are ≥ `min_px` apart.
    let finest_rung = |min_ticks: i32, min_px: f32| {
        ladder(meter, subdivision)
            .find(|&ticks| ticks >= min_ticks && spacing(ticks) >= min_px)
            .unwrap_or(bar * MAX_BAR_TIER_BARS)
    };

    let bar_ticks = finest_rung(bar, MIN_BAR_PX);
    let beat_ticks = (bar_ticks == bar && spacing(beat) >= MIN_BEAT_PX).then_some(beat);
    // Snap: the finest rung clearing its spacing threshold — the surface's
    // own one at the pane's density below the beat. Thresholds are fixed per
    // rung, so the tiers stay monotonic in zoom.
    let snap_ticks = ladder(meter, subdivision)
        .find(|&ticks| {
            let min_px = if ticks < beat {
                min_sub_beat_px
            } else {
                MIN_SNAP_PX
            };
            ticks >= snap_floor_ticks && spacing(ticks) >= min_px
        })
        .unwrap_or(bar * MAX_BAR_TIER_BARS)
        .min(bar_ticks);
    let label_ticks = finest_rung(bar_ticks, MIN_LABEL_PX);
    // Ruler: below the beat, the finest rung both wide enough and no finer
    // than a 16th (or a 1/16T), capped at the beat; at or above it, the snap
    // itself.
    let ruler_ticks = finest_rung(
        snap_ticks.max(subdivision.finest_ruler_ticks()),
        MIN_RULER_SUB_BEAT_PX,
    )
    .min(beat)
    .max(snap_ticks);

    GridTiers {
        label_ticks,
        bar_ticks,
        beat_ticks,
        snap_ticks,
        ruler_ticks,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GridDensity, GridRole, GridSurface, GridTiers, MIN_LABEL_PX, PaneGrid, Subdivision,
        grid_tiers, ladder, snap_label,
    };
    use crate::core::config::{ARRANGER_MIN_PX_PER_BEAT, BARS_IN_VIEWPORT, MAX_PX_PER_BEAT};
    use crate::core::time::{
        Meter, beats_to_ticks, px_per_beat_to_ppt, sixteenth_straight_ticks,
        sixteenth_triplet_ticks,
    };

    const FLOOR: i32 = sixteenth_straight_ticks();
    const FOUR_FOUR: Meter = Meter::FOUR_FOUR;
    const BOTH_SUBDIVISIONS: [Subdivision; 2] = [Subdivision::Straight, Subdivision::Triplet];

    /// Bar, beat, 16th, a label on every bar — the clip views' old fixed
    /// grid, and what the piano roll shows for a short clip.
    fn bar_beat_sixteenth() -> GridTiers {
        GridTiers {
            label_ticks: FOUR_FOUR.bar_ticks(),
            bar_ticks: FOUR_FOUR.bar_ticks(),
            beat_ticks: Some(beats_to_ticks(1.0)),
            snap_ticks: FLOOR,
            ruler_ticks: FLOOR,
        }
    }

    /// Both surfaces at every density.
    fn every_surface_and_density() -> impl Iterator<Item = (GridSurface, GridDensity)> {
        [GridSurface::Arranger, GridSurface::PianoRoll]
            .into_iter()
            .flat_map(|surface| GridDensity::ALL.map(|density| (surface, density)))
    }

    /// A dense sweep of the whole zoom range, coarse → fine.
    fn zoom_sweep() -> impl Iterator<Item = f32> {
        let steps = 400;
        let (lo, hi) = (ARRANGER_MIN_PX_PER_BEAT.ln(), MAX_PX_PER_BEAT.ln());
        (0..=steps).map(move |i| (lo + (hi - lo) * i as f32 / steps as f32).exp())
    }

    #[test]
    fn ladder_runs_a_256th_to_64_bars_doubling() {
        let bar = FOUR_FOUR.bar_ticks();
        let rungs: Vec<i32> = ladder(FOUR_FOUR, Subdivision::Straight).collect();
        assert_eq!(rungs.first(), Some(&(bar / 256)));
        assert_eq!(bar % 256, 0, "the finest rung is a whole tick count");
        assert_eq!(rungs.last(), Some(&(bar * 64)));
        assert!(rungs.windows(2).all(|w| w[1] == w[0] * 2), "{rungs:?}");
    }

    #[test]
    fn default_arranger_view_is_todays_bar_and_beat_grid() {
        let ppt = 1274.0 / BARS_IN_VIEWPORT as f32 / FOUR_FOUR.bar_ticks() as f32;
        let beat = beats_to_ticks(1.0);
        assert_eq!(
            grid_tiers(
                ppt,
                FLOOR,
                GridSurface::Arranger,
                GridDensity::Narrow,
                Subdivision::Straight,
                FOUR_FOUR
            ),
            GridTiers {
                label_ticks: FOUR_FOUR.bar_ticks(),
                bar_ticks: FOUR_FOUR.bar_ticks(),
                beat_ticks: Some(beat),
                snap_ticks: beat,
                ruler_ticks: beat,
            }
        );
    }

    #[test]
    fn tiers_are_monotonic_in_zoom() {
        let mut previous: Option<GridTiers> = None;
        for px_per_beat in zoom_sweep() {
            let tiers = grid_tiers(
                px_per_beat_to_ppt(px_per_beat),
                FLOOR,
                GridSurface::Arranger,
                GridDensity::Narrow,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            if let Some(prev) = previous {
                // Zooming in never coarsens a tier.
                assert!(tiers.label_ticks <= prev.label_ticks, "{px_per_beat}");
                assert!(tiers.bar_ticks <= prev.bar_ticks, "{px_per_beat}");
                assert!(tiers.snap_ticks <= prev.snap_ticks, "{px_per_beat}");
                assert!(
                    prev.beat_ticks.is_none() || tiers.beat_ticks.is_some(),
                    "beat tier vanished zooming in at {px_per_beat}"
                );
            }
            previous = Some(tiers);
        }
    }

    #[test]
    fn every_tier_divides_the_next_coarser_one() {
        for px_per_beat in zoom_sweep() {
            let t = grid_tiers(
                px_per_beat_to_ppt(px_per_beat),
                FLOOR,
                GridSurface::Arranger,
                GridDensity::Narrow,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            assert_eq!(t.label_ticks % t.bar_ticks, 0, "{px_per_beat}: {t:?}");
            assert_eq!(t.bar_ticks % t.snap_ticks, 0, "{px_per_beat}: {t:?}");
            if let Some(beat) = t.beat_ticks {
                assert_eq!(t.bar_ticks % beat, 0, "{px_per_beat}: {t:?}");
                assert_eq!(beat % t.snap_ticks, 0, "{px_per_beat}: {t:?}");
            }
            // And the bar tier is always whole bars.
            assert_eq!(
                t.bar_ticks % FOUR_FOUR.bar_ticks(),
                0,
                "{px_per_beat}: {t:?}"
            );
        }
    }

    #[test]
    fn snap_never_goes_below_the_floor() {
        for px_per_beat in zoom_sweep() {
            let t = grid_tiers(
                px_per_beat_to_ppt(px_per_beat),
                FLOOR,
                GridSurface::Arranger,
                GridDensity::Narrow,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            assert!(t.snap_ticks >= FLOOR, "{px_per_beat}: {t:?}");
        }
        // Fully zoomed in the snap is the floor itself, even though a 32nd
        // (480 px at 3840 px/beat) would clear the sub-beat spacing.
        let max = grid_tiers(
            px_per_beat_to_ppt(MAX_PX_PER_BEAT),
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(max.snap_ticks, FLOOR);
    }

    #[test]
    fn fully_zoomed_out_coarsens_bars_and_keeps_labels_apart() {
        let ppt = px_per_beat_to_ppt(ARRANGER_MIN_PX_PER_BEAT);
        let t = grid_tiers(
            ppt,
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert!(t.bar_ticks >= FOUR_FOUR.bars_to_ticks(2), "{t:?}");
        assert_eq!(t.beat_ticks, None);
        assert!(t.label_ticks as f32 * ppt >= MIN_LABEL_PX, "{t:?}");
    }

    #[test]
    fn half_bar_snap_appears_between_beat_and_bar() {
        // 5 px/beat: beats (5 px) too tight to draw or snap to, half-bars
        // (10 px) clear the snap threshold, bars (20 px) stay one bar.
        let t = grid_tiers(
            px_per_beat_to_ppt(5.0),
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(t.bar_ticks, FOUR_FOUR.bar_ticks());
        assert_eq!(t.beat_ticks, None);
        assert_eq!(t.snap_ticks, FOUR_FOUR.bar_ticks() / 2);
    }

    #[test]
    fn default_view_is_never_finer_than_beats_at_any_window_width() {
        // Fully zoomed out on a short project *is* the default 32-bar view,
        // so on a wide window too the finest step must not go below the beat
        // (a narrow one may go coarser — half-bars below 8 px/beat).
        for content_w in [900.0, 1274.0, 1800.0, 2400.0, 3400.0] {
            let ppt = content_w / BARS_IN_VIEWPORT as f32 / FOUR_FOUR.bar_ticks() as f32;
            let t = grid_tiers(
                ppt,
                FLOOR,
                GridSurface::Arranger,
                GridDensity::Narrow,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            assert!(
                t.snap_ticks >= beats_to_ticks(1.0),
                "content_w {content_w}: {t:?}"
            );
            assert!(!t.has_tier_below_beat(), "content_w {content_w}");
        }
        // From the reference width up it is exactly the beat.
        for content_w in [1274.0, 2400.0, 3400.0] {
            let ppt = content_w / BARS_IN_VIEWPORT as f32 / FOUR_FOUR.bar_ticks() as f32;
            assert_eq!(
                grid_tiers(
                    ppt,
                    FLOOR,
                    GridSurface::Arranger,
                    GridDensity::Narrow,
                    Subdivision::Straight,
                    FOUR_FOUR
                )
                .snap_ticks,
                beats_to_ticks(1.0)
            );
        }
    }

    #[test]
    fn zooming_in_adds_eighths_then_sixteenths_under_the_beat() {
        let beat = beats_to_ticks(1.0);
        // Just short of 8ths (15.9 px apart): still beats.
        let beats_only = grid_tiers(
            px_per_beat_to_ppt(31.8),
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(beats_only.snap_ticks, beat);
        let eighth = grid_tiers(
            px_per_beat_to_ppt(32.0),
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(
            (eighth.beat_ticks, eighth.snap_ticks),
            (Some(beat), beat / 2)
        );
        let sixteenth = grid_tiers(
            px_per_beat_to_ppt(64.0),
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(
            (sixteenth.beat_ticks, sixteenth.snap_ticks),
            (Some(beat), beat / 4)
        );
    }

    #[test]
    fn a_line_is_drawn_as_its_coarsest_tier() {
        let bar = FOUR_FOUR.bar_ticks();
        let beat = beats_to_ticks(1.0);
        let tiers = bar_beat_sixteenth();
        assert_eq!(tiers.role_at(0), GridRole::Bar);
        assert_eq!(tiers.role_at(3 * bar), GridRole::Bar);
        assert_eq!(tiers.role_at(bar + beat), GridRole::Beat);
        assert_eq!(tiers.role_at(bar + beat / 4), GridRole::Snap);
        assert!(tiers.has_tier_below_beat());
    }

    #[test]
    fn coarsened_bar_tier_demotes_odd_bars_to_snap_and_thins_labels() {
        // Zoomed out: structural tier every 2 bars, snap every bar, labels
        // every 4 — bar 2 (tick = 1 bar) is a snap line, unlabelled.
        let bar = FOUR_FOUR.bar_ticks();
        let tiers = GridTiers {
            label_ticks: 4 * bar,
            bar_ticks: 2 * bar,
            beat_ticks: None,
            snap_ticks: bar,
            ruler_ticks: bar,
        };
        assert_eq!(tiers.role_at(bar), GridRole::Snap);
        assert_eq!(tiers.role_at(2 * bar), GridRole::Bar);
        assert!(!tiers.is_labelled(2 * bar));
        assert!(tiers.is_labelled(4 * bar));
        assert!(!tiers.has_tier_below_beat());
    }

    #[test]
    fn default_arranger_beats_are_the_finest_tier() {
        let ppt = 1274.0 / BARS_IN_VIEWPORT as f32 / FOUR_FOUR.bar_ticks() as f32;
        assert!(
            !grid_tiers(
                ppt,
                FLOOR,
                GridSurface::Arranger,
                GridDensity::Narrow,
                Subdivision::Straight,
                FOUR_FOUR
            )
            .has_tier_below_beat()
        );
    }

    /// The grid keys skip the levels that look the same at this zoom, and
    /// stay put when no level further that way changes the grid.
    #[test]
    fn a_grid_key_skips_levels_that_change_nothing() {
        // As in a zoomed-out arranger: Widest … Medium all stop at the beat.
        let snap_at = |density: GridDensity| match density {
            GridDensity::Widest | GridDensity::Wide | GridDensity::Medium => 960,
            GridDensity::Narrow => 480,
            GridDensity::Narrowest => 480,
        };
        assert_eq!(
            GridDensity::Narrow.visible_step(-1, snap_at),
            GridDensity::Medium
        );
        assert_eq!(
            GridDensity::Medium.visible_step(-1, snap_at),
            GridDensity::Medium,
            "no wider level changes the grid"
        );
        assert_eq!(
            GridDensity::Narrow.visible_step(1, snap_at),
            GridDensity::Narrow,
            "Narrowest looks the same"
        );
        assert_eq!(
            GridDensity::Widest.visible_step(1, snap_at),
            GridDensity::Narrow,
            "the same-looking levels are skipped"
        );
    }

    #[test]
    fn snap_starts_on_at_narrow() {
        assert_eq!(
            PaneGrid::default(),
            PaneGrid {
                density: GridDensity::Narrow,
                subdivision: Subdivision::Straight,
                snap: true,
            }
        );
    }

    #[test]
    fn the_readout_names_every_rung_as_ableton_does() {
        let four_four = FOUR_FOUR.bar_ticks();
        let six_eight = Meter::new(6, 8).expect("6/8").bar_ticks();
        let cases = [
            (sixteenth_straight_ticks(), four_four, "1/16"),
            (beats_to_ticks(1.0) / 8, four_four, "1/32"),
            (15, four_four, "1/256"),
            (beats_to_ticks(1.0), four_four, "1/4"),
            (four_four / 2, four_four, "1/2"),
            (six_eight / 2, six_eight, "3/8"),
            (four_four, four_four, "1 Bar"),
            (4 * four_four, four_four, "4 Bars"),
            (six_eight, six_eight, "1 Bar"),
            // Triplets: named after the straight value they are 2/3 of.
            (beats_to_ticks(1.0) / 3, four_four, "1/8T"),
            (sixteenth_triplet_ticks(), four_four, "1/16T"),
            (beats_to_ticks(1.0) / 12, four_four, "1/32T"),
            (10, four_four, "1/256T"),
            (sixteenth_triplet_ticks(), six_eight, "1/16T"),
        ];
        for (snap, bar, label) in cases {
            assert_eq!(snap_label(snap, bar), label, "{snap} in a bar of {bar}");
        }
    }

    #[test]
    fn line_strength_falls_off_with_fineness() {
        let tiers = bar_beat_sixteenth();
        for crosses_track_seams in [false, true] {
            let bar = tiers.line_strength(GridRole::Bar, crosses_track_seams);
            let beat = tiers.line_strength(GridRole::Beat, crosses_track_seams);
            let snap = tiers.line_strength(GridRole::Snap, crosses_track_seams);
            assert!(bar <= 1.0, "{bar}");
            assert!(
                bar > beat && beat > snap && snap > 0.0,
                "{bar} {beat} {snap}"
            );
        }
    }

    #[test]
    fn arranger_bar_lines_sit_below_the_full_strength_track_seams() {
        let tiers = bar_beat_sixteenth();
        assert_eq!(tiers.line_strength(GridRole::Bar, false), 1.0);
        assert!(tiers.line_strength(GridRole::Bar, true) < 1.0);
        // Only the bar tier changes — beats and snap lines are the same on
        // either surface.
        for role in [GridRole::Beat, GridRole::Snap] {
            assert_eq!(
                tiers.line_strength(role, true),
                tiers.line_strength(role, false)
            );
        }
    }

    #[test]
    fn beats_that_are_the_finest_tier_draw_at_snap_strength() {
        let ppt = 1274.0 / BARS_IN_VIEWPORT as f32 / FOUR_FOUR.bar_ticks() as f32;
        let tiers = grid_tiers(
            ppt,
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(
            tiers.line_strength(GridRole::Beat, true),
            tiers.line_strength(GridRole::Snap, true)
        );
    }

    #[test]
    fn the_piano_roll_shows_sub_beats_sooner_than_the_arranger() {
        // 40 px/beat: 16ths 10 px apart. The arranger holds them back (and
        // its 8ths, 20 px, are the finest); the piano roll draws them.
        let ppt = px_per_beat_to_ppt(40.0);
        let beat = beats_to_ticks(1.0);
        assert_eq!(
            grid_tiers(
                ppt,
                FLOOR,
                GridSurface::Arranger,
                GridDensity::Narrow,
                Subdivision::Straight,
                FOUR_FOUR
            )
            .snap_ticks,
            beat / 2
        );
        // Its ruler thins the 10 px 16ths to 8ths (`MIN_RULER_SUB_BEAT_PX`).
        assert_eq!(
            grid_tiers(
                ppt,
                FLOOR,
                GridSurface::PianoRoll,
                GridDensity::Narrowest,
                Subdivision::Straight,
                FOUR_FOUR
            ),
            GridTiers {
                ruler_ticks: beat / 2,
                ..bar_beat_sixteenth()
            }
        );
    }

    #[test]
    fn a_fitted_clip_rulers_its_fine_snap_no_finer_than_16ths() {
        // A 2-bar clip fitted to ~1300 pt snaps to 64ths (≈ 10 px), but the
        // ruler graduates only every 16th — and zooming all the way in
        // never takes the ruler below the 16th either.
        let beat = beats_to_ticks(1.0);
        let floor = GridSurface::PianoRoll.snap_floor_ticks();
        let fitted = grid_tiers(
            1274.0 / FOUR_FOUR.bars_to_ticks(2) as f32,
            floor,
            GridSurface::PianoRoll,
            GridDensity::Narrowest,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(fitted.snap_ticks, beat / 16);
        assert_eq!(fitted.ruler_ticks, FLOOR);
        let max = grid_tiers(
            px_per_beat_to_ppt(MAX_PX_PER_BEAT),
            floor,
            GridSurface::PianoRoll,
            GridDensity::Narrowest,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(max.ruler_ticks, FLOOR);
        // Tight 16ths (beat ≈ 40 px) fall back to 8ths, then to the beat.
        let tight = grid_tiers(
            px_per_beat_to_ppt(24.0),
            floor,
            GridSurface::PianoRoll,
            GridDensity::Narrowest,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(tight.ruler_ticks, beat);
    }

    #[test]
    fn ruler_ticks_nest_and_never_thin_beats_or_bars() {
        for (surface, density) in every_surface_and_density() {
            for px_per_beat in zoom_sweep() {
                let ppt = px_per_beat_to_ppt(px_per_beat);
                let t = grid_tiers(
                    ppt,
                    surface.snap_floor_ticks(),
                    surface,
                    density,
                    Subdivision::Straight,
                    FOUR_FOUR,
                );
                assert_eq!(t.ruler_ticks % t.snap_ticks, 0, "{px_per_beat}: {t:?}");
                let beat = beats_to_ticks(1.0);
                if t.snap_ticks < beat {
                    assert_eq!(beat % t.ruler_ticks, 0, "{px_per_beat}: {t:?}");
                    assert!(t.ruler_ticks >= FLOOR, "{px_per_beat}: {t:?}");
                } else {
                    assert_eq!(t.ruler_ticks, t.snap_ticks, "{px_per_beat}: {t:?}");
                }
                assert!(t.has_ruler_tick(0));
                if let Some(beat) = t.beat_ticks {
                    assert!(t.has_ruler_tick(beat), "{px_per_beat}: {t:?}");
                }
            }
        }
    }

    #[test]
    fn snap_lines_off_the_ruler_step_get_no_ruler_tick() {
        let beat = beats_to_ticks(1.0);
        let tiers = GridTiers {
            snap_ticks: beat / 16,
            ruler_ticks: beat / 4,
            ..bar_beat_sixteenth()
        };
        assert!(!tiers.has_ruler_tick(beat / 16));
        assert!(!tiers.has_ruler_tick(beat / 8));
        assert!(tiers.has_ruler_tick(beat / 4));
        assert!(tiers.has_ruler_tick(beat));
    }

    #[test]
    fn a_fitted_two_bar_clip_snaps_to_64ths_like_abletons_narrowest() {
        // The clip view's home framing of a 2-bar clip: 16 steps a beat on
        // an ordinary window, finer on a wide one, never coarser than 32nds.
        let beat = beats_to_ticks(1.0);
        let floor = GridSurface::PianoRoll.snap_floor_ticks();
        for (content_w, snap) in [
            (1274.0_f32, beat / 16),
            (2100.0, beat / 32),
            (700.0, beat / 8),
        ] {
            let ppt = content_w / FOUR_FOUR.bars_to_ticks(2) as f32;
            let t = grid_tiers(
                ppt,
                floor,
                GridSurface::PianoRoll,
                GridDensity::Narrowest,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            assert_eq!(t.snap_ticks, snap, "content_w {content_w}: {t:?}");
        }
    }

    #[test]
    fn zoomed_all_the_way_in_the_piano_roll_snaps_to_256ths() {
        let floor = GridSurface::PianoRoll.snap_floor_ticks();
        let t = grid_tiers(
            px_per_beat_to_ppt(MAX_PX_PER_BEAT),
            floor,
            GridSurface::PianoRoll,
            GridDensity::Narrowest,
            Subdivision::Straight,
            FOUR_FOUR,
        );
        assert_eq!(t.snap_ticks, FOUR_FOUR.bar_ticks() / 256);
        assert_eq!(
            GridSurface::Arranger.snap_floor_ticks(),
            FLOOR,
            "the arranger keeps its 16th floor"
        );
    }

    #[test]
    fn piano_roll_tiers_are_monotonic_and_nest() {
        let mut previous: Option<GridTiers> = None;
        let floor = GridSurface::PianoRoll.snap_floor_ticks();
        for px_per_beat in zoom_sweep() {
            let t = grid_tiers(
                px_per_beat_to_ppt(px_per_beat),
                floor,
                GridSurface::PianoRoll,
                GridDensity::Narrowest,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            assert!(t.snap_ticks >= floor, "{px_per_beat}: {t:?}");
            assert_eq!(t.bar_ticks % t.snap_ticks, 0, "{px_per_beat}: {t:?}");
            if let Some(beat) = t.beat_ticks {
                assert_eq!(beat % t.snap_ticks, 0, "{px_per_beat}: {t:?}");
            }
            if let Some(prev) = previous {
                assert!(t.snap_ticks <= prev.snap_ticks, "{px_per_beat}");
                assert!(t.bar_ticks <= prev.bar_ticks, "{px_per_beat}");
                assert!(t.label_ticks <= prev.label_ticks, "{px_per_beat}");
            }
            previous = Some(t);
        }
    }

    #[test]
    fn each_density_doubles_the_sub_beat_threshold() {
        // `710-grid-density-and-snap.md` decision 1: the piano roll's 6, 12,
        // 24, 48, 96 px and the arranger's 8 … 128, narrowest → widest.
        for (surface, narrowest) in [(GridSurface::PianoRoll, 6.0), (GridSurface::Arranger, 8.0)] {
            let thresholds: Vec<f32> = GridDensity::ALL
                .iter()
                .rev()
                .map(|&d| surface.min_sub_beat_px(d))
                .collect();
            let expected: Vec<f32> = (0..5).map(|i| narrowest * (1 << i) as f32).collect();
            assert_eq!(thresholds, expected, "{surface:?}");
        }
        // Decision 2: both default to Narrow, the arranger's long-standing
        // 16 px.
        assert_eq!(GridDensity::default(), GridDensity::Narrow);
    }

    #[test]
    fn each_density_is_where_its_threshold_says_the_snap_halves() {
        // At each level an 8th appears exactly at the level's threshold.
        let beat = beats_to_ticks(1.0);
        for (surface, density) in every_surface_and_density() {
            let min_px = surface.min_sub_beat_px(density);
            let floor = surface.snap_floor_ticks();
            // 8ths exactly `min_px` apart: 2 × `min_px` a beat.
            let at = grid_tiers(
                px_per_beat_to_ppt(2.0 * min_px),
                floor,
                surface,
                density,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            assert_eq!(at.snap_ticks, beat / 2, "{surface:?} {density:?}");
            let below = grid_tiers(
                px_per_beat_to_ppt(2.0 * min_px - 0.1),
                floor,
                surface,
                density,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            assert_eq!(below.snap_ticks, beat, "{surface:?} {density:?}");
        }
    }

    #[test]
    fn the_default_piano_roll_home_snaps_one_step_wider_than_narrowest() {
        // Decision 2: a 1-, 2- and 4-bar clip fitted to ~1300 pt snaps to a
        // 64th, a 32nd and a 16th at Narrow.
        let beat = beats_to_ticks(1.0);
        let floor = GridSurface::PianoRoll.snap_floor_ticks();
        for (bars, snap) in [(1, beat / 16), (2, beat / 8), (4, beat / 4)] {
            let ppt = 1274.0 / FOUR_FOUR.bars_to_ticks(bars) as f32;
            let t = grid_tiers(
                ppt,
                floor,
                GridSurface::PianoRoll,
                GridDensity::Narrow,
                Subdivision::Straight,
                FOUR_FOUR,
            );
            assert_eq!(t.snap_ticks, snap, "{bars} bars: {t:?}");
        }
    }

    #[test]
    fn density_never_moves_the_beat_bar_or_label_tiers() {
        // Decision 3: only the snap below the beat (and so its ruler) changes.
        for surface in [GridSurface::Arranger, GridSurface::PianoRoll] {
            for px_per_beat in zoom_sweep() {
                let ppt = px_per_beat_to_ppt(px_per_beat);
                let floor = surface.snap_floor_ticks();
                let narrowest = grid_tiers(
                    ppt,
                    floor,
                    surface,
                    GridDensity::Narrowest,
                    Subdivision::Straight,
                    FOUR_FOUR,
                );
                for density in GridDensity::ALL {
                    let t = grid_tiers(
                        ppt,
                        floor,
                        surface,
                        density,
                        Subdivision::Straight,
                        FOUR_FOUR,
                    );
                    let at = format!("{surface:?} {density:?} {px_per_beat}: {t:?}");
                    assert_eq!(t.bar_ticks, narrowest.bar_ticks, "{at}");
                    assert_eq!(t.beat_ticks, narrowest.beat_ticks, "{at}");
                    assert_eq!(t.label_ticks, narrowest.label_ticks, "{at}");
                    assert!(t.snap_ticks >= narrowest.snap_ticks, "{at}");
                    if narrowest.snap_ticks >= beats_to_ticks(1.0) {
                        assert_eq!(t.snap_ticks, narrowest.snap_ticks, "{at}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_density_is_monotonic_in_zoom_and_reaches_the_floor() {
        // Decision 4: zoomed all the way in, every level reaches the floor
        // where the maximum zoom spreads it wide enough — all but the piano
        // roll's Widest, whose 96 px a 256th (60 px at `MAX_PX_PER_BEAT`)
        // never clears: it stops at a 128th.
        for (surface, density) in every_surface_and_density() {
            let floor = surface.snap_floor_ticks();
            let mut previous: Option<GridTiers> = None;
            for px_per_beat in zoom_sweep() {
                let t = grid_tiers(
                    px_per_beat_to_ppt(px_per_beat),
                    floor,
                    surface,
                    density,
                    Subdivision::Straight,
                    FOUR_FOUR,
                );
                if let Some(prev) = previous {
                    let at = format!("{surface:?} {density:?} {px_per_beat}");
                    assert!(t.snap_ticks <= prev.snap_ticks, "{at}");
                    assert!(t.bar_ticks <= prev.bar_ticks, "{at}");
                    assert!(t.label_ticks <= prev.label_ticks, "{at}");
                    assert!(t.ruler_ticks <= prev.ruler_ticks, "{at}");
                }
                previous = Some(t);
            }
            let max_ppt = px_per_beat_to_ppt(MAX_PX_PER_BEAT);
            let finest = ladder(FOUR_FOUR, Subdivision::Straight)
                .find(|&t| t >= floor && t as f32 * max_ppt >= surface.min_sub_beat_px(density))
                .unwrap();
            assert_eq!(
                previous.map(|t| t.snap_ticks),
                Some(finest),
                "{surface:?} {density:?}"
            );
        }
    }

    #[test]
    fn stepping_the_density_moves_one_level_and_stops_at_the_ends() {
        assert_eq!(GridDensity::Narrow.stepped(1), GridDensity::Narrowest);
        assert_eq!(GridDensity::Narrowest.stepped(1), GridDensity::Narrowest);
        assert_eq!(GridDensity::Narrow.stepped(-1), GridDensity::Medium);
        assert_eq!(GridDensity::Widest.stepped(-1), GridDensity::Widest);
    }

    /// Builds a meter the test knows is supported.
    fn meter(numerator: u8, denominator: u8) -> Meter {
        Meter::new(numerator, denominator).unwrap()
    }

    #[test]
    fn the_ladder_follows_the_meter() {
        let eighth = beats_to_ticks(1.0) / 2;
        // 3/4: binary up to the quarter, no half bar (odd numerator).
        let three_four: Vec<i32> = ladder(meter(3, 4), Subdivision::Straight).collect();
        assert_eq!(three_four[6..8], [eighth * 2, eighth * 6]);
        // 6/8: binary up to the eighth, the dotted-quarter half bar, the bar.
        let six_eight: Vec<i32> = ladder(meter(6, 8), Subdivision::Straight).collect();
        assert_eq!(six_eight[5..8], [eighth, eighth * 3, eighth * 6]);
        // 7/8: no half bar — half a 7/8 bar is off the eighth grid.
        let seven_eight: Vec<i32> = ladder(meter(7, 8), Subdivision::Straight).collect();
        assert_eq!(seven_eight[5..7], [eighth, eighth * 7]);
        // 2/4: the half bar *is* the beat, listed once.
        let two_four: Vec<i32> = ladder(meter(2, 4), Subdivision::Straight).collect();
        assert_eq!(two_four[6..8], [eighth * 2, eighth * 4]);
        for m in [meter(3, 4), meter(6, 8), meter(7, 8), meter(2, 4)] {
            let rungs: Vec<i32> = ladder(m, Subdivision::Straight).collect();
            assert_eq!(rungs.first(), Some(&15), "{m:?}");
            assert_eq!(rungs.last(), Some(&(m.bar_ticks() * 64)), "{m:?}");
        }
    }

    #[test]
    fn every_rung_divides_the_next_in_every_meter() {
        for subdivision in BOTH_SUBDIVISIONS {
            for n in 1..=16 {
                for d in [4, 8] {
                    let m = meter(n, d);
                    let rungs: Vec<i32> = ladder(m, subdivision).collect();
                    assert!(
                        rungs.windows(2).all(|w| w[1] > w[0] && w[1] % w[0] == 0),
                        "{m:?} {subdivision:?}: {rungs:?}"
                    );
                    assert!(rungs.contains(&m.beat_ticks()), "{m:?} {subdivision:?}");
                    assert!(rungs.contains(&m.bar_ticks()), "{m:?} {subdivision:?}");
                }
            }
        }
    }

    #[test]
    fn tiers_nest_and_bars_are_whole_bars_in_other_meters() {
        for (m, subdivision) in [
            meter(3, 4),
            meter(6, 8),
            meter(7, 8),
            meter(5, 4),
            FOUR_FOUR,
        ]
        .into_iter()
        .flat_map(|m| BOTH_SUBDIVISIONS.map(|subdivision| (m, subdivision)))
        {
            for (surface, density) in every_surface_and_density() {
                for px_per_beat in zoom_sweep() {
                    let ppt = px_per_beat_to_ppt(px_per_beat);
                    let t = grid_tiers(
                        ppt,
                        surface.snap_floor_ticks(),
                        surface,
                        density,
                        subdivision,
                        m,
                    );
                    let at = format!(
                        "{m:?} {subdivision:?} {surface:?} {density:?} {px_per_beat}: {t:?}"
                    );
                    assert_eq!(t.label_ticks % t.bar_ticks, 0, "{at}");
                    assert_eq!(t.bar_ticks % m.bar_ticks(), 0, "{at}");
                    assert_eq!(t.bar_ticks % t.snap_ticks, 0, "{at}");
                    assert_eq!(t.ruler_ticks % t.snap_ticks, 0, "{at}");
                    if let Some(beat) = t.beat_ticks {
                        assert_eq!(beat, m.beat_ticks(), "{at}");
                        assert_eq!(t.bar_ticks % beat, 0, "{at}");
                        assert_eq!(beat % t.snap_ticks, 0, "{at}");
                    }
                }
            }
        }
    }

    #[test]
    fn seven_eight_never_snaps_to_a_half_bar() {
        let m = meter(7, 8);
        for px_per_beat in zoom_sweep() {
            let ppt = px_per_beat_to_ppt(px_per_beat);
            let t = grid_tiers(
                ppt,
                FLOOR,
                GridSurface::Arranger,
                GridDensity::Narrow,
                Subdivision::Straight,
                m,
            );
            assert_ne!(t.snap_ticks, m.bar_ticks() / 2, "{px_per_beat}: {t:?}");
        }
    }

    #[test]
    fn six_eight_beat_lines_are_eighths() {
        // 40 px a quarter: eighths 20 px apart, beats drawn and snapped to.
        let t = grid_tiers(
            px_per_beat_to_ppt(40.0),
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            meter(6, 8),
        );
        let eighth = beats_to_ticks(1.0) / 2;
        assert_eq!(t.bar_ticks, eighth * 6);
        assert_eq!(t.beat_ticks, Some(eighth));
        assert_eq!(t.snap_ticks, eighth);
    }

    #[test]
    fn three_four_snaps_to_beats_then_bars_zooming_out() {
        // 5 px a quarter: beats too tight, and with no half bar in 3/4 the
        // snap goes straight to the bar.
        let m = meter(3, 4);
        let t = grid_tiers(
            px_per_beat_to_ppt(5.0),
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            m,
        );
        assert_eq!(t.beat_ticks, None);
        assert_eq!(t.snap_ticks, m.bar_ticks());
        let t = grid_tiers(
            px_per_beat_to_ppt(10.0),
            FLOOR,
            GridSurface::Arranger,
            GridDensity::Narrow,
            Subdivision::Straight,
            m,
        );
        assert_eq!(t.beat_ticks, Some(m.beat_ticks()));
        assert_eq!(t.snap_ticks, m.beat_ticks());
    }

    #[test]
    fn the_triplet_ladder_is_thirds_of_the_beat_and_their_halves() {
        // Decision 8: in 4/4 a 1/8T (320), 1/16T (160) … down to 5 ticks,
        // then the beat and the bars as in the straight ladder.
        let bar = FOUR_FOUR.bar_ticks();
        let rungs: Vec<i32> = ladder(FOUR_FOUR, Subdivision::Triplet).collect();
        assert_eq!(rungs[..8], [5, 10, 20, 40, 80, 160, 320, 960]);
        assert_eq!(rungs.last(), Some(&(bar * 64)));
        // In x/8 the beat is an eighth: 1/16T first.
        let six_eight: Vec<i32> = ladder(meter(6, 8), Subdivision::Triplet).collect();
        assert_eq!(six_eight[5..9], [160, 480, 1440, 2880]);
        // Decision 9: from the beat up, the two ladders are the same.
        for m in [FOUR_FOUR, meter(3, 4), meter(6, 8), meter(7, 8)] {
            let above = |subdivision| {
                ladder(m, subdivision)
                    .filter(|&t| t >= m.beat_ticks())
                    .collect::<Vec<i32>>()
            };
            assert_eq!(
                above(Subdivision::Straight),
                above(Subdivision::Triplet),
                "{m:?}"
            );
        }
    }

    #[test]
    fn triplets_change_nothing_when_the_snap_is_at_the_beat_or_coarser() {
        // Decision 9: a third of the beat is tighter than its half, so where
        // the straight grid stops at the beat the triplet one does too.
        for (surface, density) in every_surface_and_density() {
            for px_per_beat in zoom_sweep() {
                let ppt = px_per_beat_to_ppt(px_per_beat);
                let floor = surface.snap_floor_ticks();
                let tiers =
                    |subdivision| grid_tiers(ppt, floor, surface, density, subdivision, FOUR_FOUR);
                let (straight, triplet) =
                    (tiers(Subdivision::Straight), tiers(Subdivision::Triplet));
                let at = format!("{surface:?} {density:?} {px_per_beat}: {triplet:?}");
                if straight.snap_ticks >= beats_to_ticks(1.0) {
                    assert_eq!(triplet, straight, "{at}");
                } else {
                    assert_eq!(triplet.beat_ticks, straight.beat_ticks, "{at}");
                    assert_eq!(triplet.bar_ticks, straight.bar_ticks, "{at}");
                    assert_eq!(triplet.label_ticks, straight.label_ticks, "{at}");
                }
            }
        }
    }

    #[test]
    fn the_triplet_snap_stops_at_the_floors_triplet_twin() {
        // Zoomed all the way in: the arranger's 1/16T, the piano roll's
        // 1/256T (10 ticks), never the ladder's 5.
        for (surface, finest) in [
            (GridSurface::Arranger, sixteenth_triplet_ticks()),
            (GridSurface::PianoRoll, 10),
        ] {
            let at_zoom = |px_per_beat| {
                grid_tiers(
                    px_per_beat_to_ppt(px_per_beat),
                    surface.snap_floor_ticks(),
                    surface,
                    GridDensity::Narrowest,
                    Subdivision::Triplet,
                    FOUR_FOUR,
                )
            };
            assert_eq!(at_zoom(MAX_PX_PER_BEAT).snap_ticks, finest, "{surface:?}");
            for px_per_beat in zoom_sweep() {
                let t = at_zoom(px_per_beat);
                assert!(t.snap_ticks >= finest, "{surface:?} {px_per_beat}: {t:?}");
            }
        }
    }

    #[test]
    fn a_triplet_ruler_is_never_finer_than_a_sixteenth_triplet() {
        let beat = beats_to_ticks(1.0);
        for (surface, density) in every_surface_and_density() {
            for px_per_beat in zoom_sweep() {
                let t = grid_tiers(
                    px_per_beat_to_ppt(px_per_beat),
                    surface.snap_floor_ticks(),
                    surface,
                    density,
                    Subdivision::Triplet,
                    FOUR_FOUR,
                );
                let at = format!("{surface:?} {density:?} {px_per_beat}: {t:?}");
                if t.snap_ticks < beat {
                    assert!(t.ruler_ticks >= sixteenth_triplet_ticks(), "{at}");
                    assert_eq!(beat % t.ruler_ticks, 0, "{at}");
                }
            }
        }
        // A 2-bar clip fitted to ~1300 pt at Narrow: the snap is a 1/32T
        // (≈ 13 px apart, as the straight 1/32 is ≈ 20), the ruler a 1/16T.
        let t = grid_tiers(
            1274.0 / FOUR_FOUR.bars_to_ticks(2) as f32,
            GridSurface::PianoRoll.snap_floor_ticks(),
            GridSurface::PianoRoll,
            GridDensity::Narrow,
            Subdivision::Triplet,
            FOUR_FOUR,
        );
        assert_eq!(
            (t.snap_ticks, t.ruler_ticks),
            (beat / 12, sixteenth_triplet_ticks())
        );
    }

    #[test]
    fn the_triplet_grid_toggles_and_starts_off() {
        assert_eq!(Subdivision::default(), Subdivision::Straight);
        assert_eq!(Subdivision::Straight.toggled(), Subdivision::Triplet);
        assert_eq!(Subdivision::Triplet.toggled(), Subdivision::Straight);
    }
}
