//! Selected-clip region and cursor operations on the `Sequencer`.
//!
//! This is the sequencer-side of what `models/clip/cursor_region.rs` does for
//! one clip: resolve "the selected clip", apply the edit, keep the transport in
//! step: the clip edge targets and trims, and the clip cursor.

use uuid::Uuid;

use crate::{
    core::time,
    models::{
        clip::{Clip, ClipBounds, ClipEdge, clip_window_with_edge_at, edge_reach},
        track::Track,
    },
};

use super::Sequencer;

/// What `[`/`]` would do: move `clip_id` (selected track) to `bounds` —
/// [`Sequencer::clip_edge_target`].
pub(crate) struct EdgeTarget {
    /// The clip the edge edit acts on.
    pub(crate) clip_id: Uuid,
    /// Its bounds after the edit.
    pub(crate) bounds: ClipBounds,
}

/// The ticks `clip`'s arrangement `edge` can be dragged between on `track`:
/// the end from a minimum clip length (`time::min_clip_length_ticks`) after
/// the start to the next clip's start; the start from the previous clip's end
/// (or however far the window can retreat before the events run out) to a
/// minimum length before the end. `None` when the limits cross.
fn edge_limits(track: &Track, clip: &Clip, edge: ClipEdge) -> Option<(i32, i32)> {
    let min_length = time::min_clip_length_ticks();
    let start_tick = clip.start_tick();
    let (lowest, highest) = match edge {
        ClipEdge::End => (
            start_tick + min_length,
            track.next_clip_start_after(start_tick).unwrap_or(i32::MAX),
        ),
        ClipEdge::Start => {
            let from_prev_clip = track.prev_clip_end_before(start_tick).unwrap_or(0);
            let from_region = start_tick - clip.region().start();
            (
                from_prev_clip.max(from_region),
                clip.end_tick() - min_length,
            )
        }
    };
    (lowest <= highest).then_some((lowest, highest))
}

/// `clip`'s bounds with its arrangement `edge` moved to `tick`: the end
/// changes the window's length, the start moves `start_tick` and the window
/// start by the same delta so the content stays put in time.
fn bounds_with_edge_at(clip: &Clip, edge: ClipEdge, tick: i32) -> ClipBounds {
    let mut bounds = clip.bounds();
    match edge {
        ClipEdge::End => bounds.region_end = bounds.region_start + (tick - clip.start_tick()),
        ClipEdge::Start => {
            bounds.region_start += tick - clip.start_tick();
            bounds.start_tick = tick;
        }
    }
    bounds
}

impl Sequencer {
    // --- Clip/region accessors ---
    /// The selected clip's cursor, in event ticks.
    pub(crate) fn selected_clip_cursor_tick(&self) -> Option<i32> {
        self.selected_clip().map(Clip::cursor_tick)
    }

    /// `⌥Space` in the clip view: where playback from the lead clip's cursor
    /// starts in the arrangement — the clip's start when the cursor sits on
    /// material outside the window (`Clip::play_from_arrangement_tick`).
    pub(crate) fn selected_clip_play_from_tick(&self) -> Option<i32> {
        self.selected_clip()
            .map(|clip| clip.play_from_arrangement_tick(clip.cursor_tick()))
    }

    /// Target tick for a grid-snapped cursor step (Left/Right inside a clip):
    /// see [`clip_cursor_grid_step_target`](Self::clip_cursor_grid_step_target).
    /// `step_ticks` is resolved by the view in `Clip` — the zoom-adaptive
    /// snap, the grid the mouse snaps to while snapping
    /// (`Display::cursor_grid_ticks`). `None` when no clip is selected. The
    /// caller routes the result through `set_clip_cursor_workflow` so the
    /// transport cursor stays in sync.
    pub(crate) fn grid_snapped_selected_clip_cursor_tick(&self, step_ticks: i32) -> Option<i32> {
        self.selected_clip_cursor_tick()
            .map(|current| Self::clip_cursor_grid_step_target(current, step_ticks))
    }

    /// Pure core of a grid-snapped clip-cursor step: `step_ticks > 0` jumps
    /// forward to the next multiple of `|step_ticks|`, otherwise back to the
    /// previous one (a full step back when already sitting exactly on one).
    /// A zero step is treated as a one-tick grid, never a division by zero.
    fn clip_cursor_grid_step_target(current: i32, step_ticks: i32) -> i32 {
        time::step_to_grid(current, step_ticks.abs().max(1), step_ticks.signum())
    }

    // --- Clip/region mutators ---
    /// The clip `[`/`]` trim in the arranger, on the selected track: for
    /// [`ClipEdge::Start`] the first one ending after the cursor, for
    /// [`ClipEdge::End`] the last one starting before it. That is the clip
    /// the cursor is inside, otherwise the nearest one on the side the edge
    /// faces, so the keys can grow a clip toward the cursor as well as shrink
    /// it. On a clip's start `]` means the clip before, although the clip
    /// starting there is the lead: ending that one at its own start could
    /// only cut it to the minimum length.
    pub(crate) fn arranger_edge_clip_id(&self, edge: ClipEdge) -> Option<Uuid> {
        let cursor = self.cursor_tick();
        let mut clips = self.selected_track()?.clips().iter();
        match edge {
            ClipEdge::Start => clips.find(|clip| clip.end_tick() > cursor),
            ClipEdge::End => clips.rfind(|clip| clip.start_tick() < cursor),
        }
        .map(Clip::id)
    }

    /// The clip Enter fits in a section of several, with its track's index:
    /// the lead clip, or with none the one on the selected track ending
    /// exactly at the cursor, which is where the arranger's `]` leaves it.
    /// On a split the lead, the clip starting there, wins, also right after a
    /// `]` that grew the clip before it up to the split.
    pub(crate) fn clip_to_fit(&self) -> Option<(usize, &Clip)> {
        let track_idx = self.selected_track_index()?;
        let clip = self.selected_clip().or_else(|| {
            let mut clips = self.selected_track()?.clips().iter();
            clips.find(|clip| clip.end_tick() == self.cursor_tick())
        })?;
        Some((track_idx, clip))
    }

    /// The arrangement span of the only clip of the section holding `tick`,
    /// on whichever track — `None` with none or more than one. While a
    /// section has one clip, the loop region is kept on it
    /// (`EventHandlers::clip_resized_workflow`,
    /// `220-capture-without-pending-view.md`, `archive/740-tempo-sections.md`
    /// decision 5); with no section markers, the project's only clip.
    pub(crate) fn sole_clip_span(&self, tick: i32) -> Option<(i32, i32)> {
        let (_, clip) = self.section_sole_clip(tick)?;
        Some((clip.start_tick(), clip.end_tick()))
    }

    /// Which clip `[`/`]` act on and the bounds they'd give it
    /// (`EventHandlers::clip_edge_to_cursor_workflow`). Always at the cursor
    /// the user placed, playing or not: in the arranger (`in_clip_view` off)
    /// an arrangement trim at the arranger cursor on
    /// [`Self::arranger_edge_clip_id`]'s clip; in the clip view a start/end
    /// marker on the lead clip at its cursor. `None` when there is nothing to
    /// act on or nothing would change.
    pub(crate) fn clip_edge_target(
        &self,
        edge: ClipEdge,
        in_clip_view: bool,
    ) -> Option<EdgeTarget> {
        if in_clip_view {
            return self.selected_clip_marker_at(edge, self.selected_clip()?.cursor_tick());
        }
        let clip_id = self.arranger_edge_clip_id(edge)?;
        let tick = self.cursor_tick();
        let bounds = match edge {
            ClipEdge::Start => self.clip_start_trimmed_to(clip_id, tick),
            ClipEdge::End => self.clip_end_trimmed_to(clip_id, tick),
        }?;
        Some(EdgeTarget { clip_id, bounds })
    }

    /// A start or end marker on the lead clip — `[`/`]` in the clip view at
    /// the clip cursor, and the window band's handles
    /// (`archive/290-framing-a-take.md`): `edge` of its window to
    /// `event_tick`, held inside its [`edge_reach`] (the cursor normally is),
    /// by the marker rule ([`clip_window_with_edge_at`]) against the room
    /// before the next clip on the selected track, its edges at least a beat
    /// apart (a tick for a take). The other edge never moves, except a take's
    /// end when its start needs it to.
    ///
    /// `[` moves only the start; the end stays — a marker, not a trim. The
    /// clip keeps its arrangement start, so the new 1.1.1 lands where the
    /// old one was and its length follows (decided with the user 2026-09-26;
    /// it used to keep the length and slide the end along). `]` ends the
    /// window exactly at the tick with any number of clips (2026-10-12; it
    /// used to round up to whole bars with more than one clip, for a
    /// metronome drift `150` has since fixed). `None` when there is no lead
    /// clip or nothing would change.
    pub(crate) fn selected_clip_marker_at(
        &self,
        edge: ClipEdge,
        event_tick: i32,
    ) -> Option<EdgeTarget> {
        let clip = self.selected_clip()?;
        let room = self.room_before_next_clip(clip.start_tick());
        let window = (clip.region().start(), clip.region().end());
        let reach = self.edge_reach_of(clip, edge);
        let framing_take = self.is_framing_take();
        let (region_start, region_end) =
            clip_window_with_edge_at(framing_take, edge, event_tick, window, room, reach)?;

        let mut bounds = clip.bounds();
        bounds.region_start = region_start;
        bounds.region_end = region_end;
        (bounds != clip.bounds()).then_some(EdgeTarget {
            clip_id: clip.id(),
            bounds,
        })
    }

    /// Where `edge` of `clip`, the selected clip, can be put ([`edge_reach`]).
    fn edge_reach_of(&self, clip: &Clip, edge: ClipEdge) -> (i32, i32) {
        let meter = self.meter();
        let window = (clip.region().start(), clip.region().end());
        let room = self.room_before_next_clip(clip.start_tick());
        edge_reach(edge, meter, window, room, clip.reach(meter))
    }

    /// The room a clip starting at `start_tick` on the selected track has
    /// before the next clip there; `None` with nothing after it. In a take
    /// session, whose take isn't on the track, the room the target has for
    /// it ([`take_room`](Self::take_room)).
    fn room_before_next_clip(&self, start_tick: i32) -> Option<i32> {
        if self.is_framing_take() {
            return self.take_room();
        }
        self.selected_track()?
            .next_clip_start_after(start_tick)
            .map(|next_start| next_start - start_tick)
    }

    /// Where the right edge of `clip_id` (on the selected track) would go for
    /// an arrangement-time
    /// trim to `target_end_tick` (the mouse edge drag, `]` in the arranger):
    /// the end moves, the start and the content stay where they are in time.
    /// Clamped to `[start + minimum clip length, next clip's start]` (a beat —
    /// `time::min_clip_length_ticks`). `None` on a no-op. Applied through
    /// `ResizeClipEdit`.
    pub(crate) fn clip_end_trimmed_to(
        &self,
        clip_id: Uuid,
        target_end_tick: i32,
    ) -> Option<ClipBounds> {
        let track = self.selected_track()?;
        let clip = track.get_clip_by_id(clip_id)?;
        let (lowest, highest) = edge_limits(track, clip, ClipEdge::End)?;
        let bounds =
            bounds_with_edge_at(clip, ClipEdge::End, target_end_tick.clamp(lowest, highest));
        (bounds != clip.bounds()).then_some(bounds)
    }

    /// Where the left edge of `clip_id` (on the selected track) would go for
    /// an arrangement-time trim to `target_start_tick` (the mouse edge drag, `[` in the arranger).
    /// Keeps `end_tick` fixed by moving `start_tick` and `region().start()`
    /// together by the same delta, so the loop's playback phase doesn't jump.
    /// Clamped between the previous clip's end (or 0) and however far
    /// `region().start()` can retreat before hitting 0 — a clip has no more
    /// original material to reveal past that point — and never past
    /// `end - minimum clip length` (a beat — `time::min_clip_length_ticks`).
    /// `None` on a no-op.
    pub(crate) fn clip_start_trimmed_to(
        &self,
        clip_id: Uuid,
        target_start_tick: i32,
    ) -> Option<ClipBounds> {
        let track = self.selected_track()?;
        let clip = track.get_clip_by_id(clip_id)?;
        let (lowest, highest) = edge_limits(track, clip, ClipEdge::Start)?;
        let bounds = bounds_with_edge_at(
            clip,
            ClipEdge::Start,
            target_start_tick.clamp(lowest, highest),
        );
        (bounds != clip.bounds()).then_some(bounds)
    }

    /// Where each clip of `tied` (`(track, clip)` pairs, on any track) goes
    /// when their `edge` is dragged to `target_tick` together (the mouse edge
    /// drag over a marquee, `020-views-and-state.md` § Clip Edge Drag-Resize):
    /// every clip moves its edge by the same delta, held to the tightest of
    /// their limits (each clip's own, as `clip_end_trimmed_to` and
    /// `clip_start_trimmed_to` have them) so the edges stay level. Only the
    /// clips that change are listed; a tied clip that is gone is skipped, one
    /// that cannot move at all holds the whole group still.
    pub(crate) fn tied_edges_trimmed_to(
        &self,
        tied: &[(usize, Uuid)],
        edge: ClipEdge,
        target_tick: i32,
    ) -> Vec<(usize, Uuid, ClipBounds)> {
        let clips: Vec<(usize, &Clip)> = tied
            .iter()
            .filter_map(|&(track_idx, clip_id)| {
                Some((track_idx, self.clip_on(track_idx, clip_id)?))
            })
            .collect();
        let mut lowest = i32::MIN;
        let mut highest = i32::MAX;
        for &(track_idx, clip) in &clips {
            let Some(track) = self.tracks().get(track_idx) else {
                return Vec::new();
            };
            let Some((low, high)) = edge_limits(track, clip, edge) else {
                return Vec::new();
            };
            lowest = lowest.max(low);
            highest = highest.min(high);
        }
        if lowest > highest {
            return Vec::new();
        }
        let tick = target_tick.clamp(lowest, highest);
        clips
            .into_iter()
            .filter_map(|(track_idx, clip)| {
                let bounds = bounds_with_edge_at(clip, edge, tick);
                (bounds != clip.bounds()).then_some((track_idx, clip.id(), bounds))
            })
            .collect()
    }

    /// `length` fitted into the room a clip starting at `start_tick` on the
    /// selected track has before the next clip and before `section_end`, the
    /// next tempo section marker (a clip past it would play across two
    /// tempos, `archive/740-tempo-sections.md` decision 7): unchanged when it fits,
    /// otherwise floored to the whole bars that fit there, or the bare gap
    /// when not even one bar does. For the stopped capture commit.
    pub(crate) fn fit_length_to_room(
        &self,
        start_tick: i32,
        length: i32,
        section_end: Option<i32>,
    ) -> i32 {
        let bar = self.meter().bar_ticks();
        let available = self
            .room_before_next_clip(start_tick)
            .into_iter()
            .chain(section_end.map(|end| end - start_tick))
            .min()
            .unwrap_or(length);
        if length <= available {
            length
        } else if available >= bar {
            available / bar * bar
        } else {
            available
        }
    }

    /// Maps the arranger cursor into the selected clip's event-tick space and
    /// parks the clip cursor there — done on entering the clip view.
    pub(crate) fn sync_selected_clip_cursor_with_arranger(&mut self) {
        let absolute_tick = self.cursor_tick();
        if let Some(clip) = self.selected_clip_mut() {
            clip.sync_clip_cursor_with_absolute_tick(absolute_tick);
        }
    }

    /// A click in the clip view: puts the selected clip's cursor at `tick`,
    /// held to where the clip's end can go ([`edge_reach`]) rather than to
    /// its reach. A clip made shorter leaves the view where it was, so the
    /// room after its end is on screen; a click there lets `]` make it longer
    /// again (2026-12-30). The keys keep to the reach
    /// ([`set_selected_clip_cursor_tick`](Self::set_selected_clip_cursor_tick)):
    /// they could take the cursor out of view.
    pub(crate) fn click_selected_clip_cursor(&mut self, tick: i32) {
        let Some((start, end)) = self
            .selected_clip()
            .map(|clip| self.edge_reach_of(clip, ClipEdge::End))
        else {
            return;
        };
        if let Some(clip) = self.selected_clip_mut() {
            clip.set_cursor_tick(tick.clamp(start, end));
        }
    }

    /// Moves the selected clip's cursor to `target_tick` (clamped by the clip).
    /// Returns the signed distance actually moved.
    pub(crate) fn set_selected_clip_cursor_tick(&mut self, target_tick: i32) -> i32 {
        let meter = self.meter();
        if let Some(clip) = self.selected_clip_mut() {
            let before = clip.cursor_tick();
            let delta = target_tick - before;
            clip.nudge_cursor_by_ticks(delta, meter);
            let after = clip.cursor_tick();
            after - before
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_cursor_grid_step_follows_the_given_grid() {
        let sixteenth = time::sixteenth_straight_ticks();
        let eighth = 2 * sixteenth;
        // On a 16th grid from a 16th that isn't an 8th...
        assert_eq!(
            Sequencer::clip_cursor_grid_step_target(sixteenth, sixteenth),
            eighth
        );
        // ...an 8th grid (zoomed out) lands on the next 8th, not a 16th away...
        assert_eq!(
            Sequencer::clip_cursor_grid_step_target(sixteenth, eighth),
            eighth
        );
        assert_eq!(
            Sequencer::clip_cursor_grid_step_target(3 * sixteenth, -eighth),
            eighth
        );
        // ...and from a boundary, back one full step.
        assert_eq!(Sequencer::clip_cursor_grid_step_target(eighth, -eighth), 0);
    }

    #[test]
    fn clip_cursor_grid_step_survives_a_zero_step() {
        assert_eq!(Sequencer::clip_cursor_grid_step_target(100, 0), 99);
    }
}
