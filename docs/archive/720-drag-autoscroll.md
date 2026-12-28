# Autoscroll While Dragging

**Status: agreed 2026-12-18, built and hand-tested 2026-12-18 (one phase). Issue: #66.** A drag held near or past the edge of the arranger or the clip view scrolls the view toward that edge, in time as well as up and down. Today only the vertical axis scrolls, and only for three drags. This design adds the time axis, covers every drag that places something in time, and starts the scroll from a zone just inside each edge rather than only past it.

## Background

The edge scroll Stev has today (`Display::auto_scroll_note_area`, `Display::auto_scroll_arranger_lanes` in `gestures.rs`, called once a frame from `rendering/mod.rs`):

- **Piano roll:** a note move held past the note area's top or bottom scrolls the rows, and the pitch follows the row at the edge (`020` § Note Move & Resize Drag).
- **Arranger:** a mouse marquee or a clip band drag held past the lanes' top or bottom scrolls the tracks (`030` § Arranger Navigation).

Both start only once the pointer is *past* the edge, and both use the same speed curve (`edge_scroll_speed`): a crawl just past the edge, faster the further out, capped. Each frame they re-apply the drag at the pointer, so the scroll keeps going while the mouse holds still, and they ask for the next frame. The scroll belongs to the user's gesture and stays where it ended, which keeps `220`'s rule that the app never scrolls on the user's behalf.

Nothing scrolls in time. Moving a clip, extending a marquee, or lengthening a clip or a note beyond the view means letting go, scrolling and grabbing again. `580` decided "no autoscroll while dragging off the edge of the view, as with the other edge drags"; this design reverses that.

## Decisions

### Which drags scroll

1. **Every drag that places something in time scrolls in time.** Those that already scroll up and down keep doing so:

   | Pane | Drag | Axes |
   |---|---|---|
   | Arranger | Clip band move (a whole clip or a marqueed block, `⌥` copy included) | time and tracks |
   | Arranger | Marquee (time selection) | time and tracks |
   | Arranger | Clip edge resize | time |
   | Arranger | Loop band, edge and body (`580`) | time |
   | Arranger | Marker flag (`600`) | time |
   | Clip view | Note move (`⌥` copy included) | time and pitch |
   | Clip view | Note resize | time |
   | Clip view | Window band handle (the lead clip's window in the timeline strip, `020` § Clip Edge Drag-Resize) | time |
   | Clip view | Wheel-lane span (`archive/380-wheel-lane.md`) | time |
   | Arranger | Automation-lane stretch (`730`, added with its phase 3) | time |

2. **The note marquee still doesn't scroll, on either axis.** The reason it was left out stands: the view sliding under a sweep whose notes audition is distracting, and it would select notes the user never saw. Ableton does the same.
3. **Drags that aren't about a place don't scroll:** the velocity drag, the octave-legend zoom drag, the overview drag (it is a scroll itself), the track header's volume and pan bars, the tempo chip.

### The inside zone

4. **The scroll starts in a zone just inside each edge, on all four edges of both panes.** The time axis needs it: with the window maximised or full screen, the right edge of the arranger is the edge of the display, macOS stops the pointer there, and a scroll that only starts past the edge would barely start, if at all. All four edges get it so the feel is the same everywhere, and today's vertical scroll starts a little earlier than it does now.
5. **One speed curve, measured from the zone's inner line.** `edge_scroll_speed` takes the distance from the inner line of the zone rather than from the edge: a crawl on entering the zone, faster toward the edge and past it, capped as now. The zone's width starts at 24 pt; hand-testing settles it, and whether the time axis wants its own constants (a lane is far wider than it is tall).
6. **A drag that begins inside a zone doesn't scroll toward that edge until it has left the zone once.** Grabbing a clip or a note that sits by the edge of the view must not set the view moving with the first pixel of the drag. Until the pointer leaves that zone, only the part past the edge counts, so pushing straight out past the edge still scrolls. Each edge is decided on its own.
7. **The two axes are independent.** Held in a corner zone, the view scrolls both ways at once, each at its own speed.

### Following the edge

8. **The dragged thing follows the edge, not the pointer.** As the vertical scroll does today (it re-extends the drag at the pointer held to the edge lane), each frame the drag is applied at the pointer held inside the visible content: what is being dragged travels with the edge as the view scrolls under it, and the grid snaps it as usual (`⌘` held inverts the snap, `710` decision 13).
9. **The scroll never runs into a wall short of where the drag can land.** While a scrolling drag is held, the pane's scroll range covers where the drag can go:
   - **Arranger, right:** the arranger can scroll until its last content tick reaches the left edge (`arranger_scroll_limit`), and a live marquee's end already counts. A drag's preview end counts too (the clip band ghost, the marker flag), so a clip can be carried as far right as the user likes. The clip edge resize and the loop band edit live, so their end already counts through the clips and the loop region.
   - **Arranger, left:** bar 1, as now.
   - **Clip view:** the scroll range is the clip's reach when it was opened together with its reach now (the window, a bar of headroom after it, and every note, `clip_scroll_span`). A note move is applied live, so the range grows as the notes move; the window band's preview counts as the window. Where the range stops a drag before it reaches what the drag allows (a note moved before the window's start, say), the build widens it for the drag; the drag's own limits are never changed by this design.
10. **It scrolls until the drag can go no further.** At bar 1, at the top or bottom of the tracks or of the 128 notes, the view stops and the frame stops asking for the next one, as now.

### What stays the same

11. **The view stays where the drag left it.** On release nothing scrolls back, as for the vertical scroll today. In the arranger the scroll goes through `set_arranger_scroll_x`, which suspends cursor-follow like every user scroll, so the playhead's paging doesn't fight the drag; the cursor moving after the drop (a selection landing) re-arms the follow as any cursor move does. Whether that ever pages the view away from a drop is checked by hand.
12. **Running or stopped alike.** The clip view never follows the transport (`220`) and the arranger's follow is suspended by the scroll, so a running transport changes nothing.
13. **What a drag sends is unchanged.** Drags applied live (note move and resize, clip edge, loop band) keep sending their steps as they do for a pointer move, coalesced into one undo step by their drag id; the clip band move, marker flag and window band keep their preview and commit on release. A scroll only feeds the drag new positions.
14. **The keyboard is not involved.** A keyboard clip move (`via_keyboard`) and the arrow keys don't scroll on their own beyond what they do today.

## Not taken (for now)

- **The note marquee** (decision 2).
- **Drags in from the browser** (a `.mid` file, a plugin row): they drop on a track and rarely need to travel. Revisited if use shows a need.
- **A speed setting.** The curve is tuned by hand-testing, not exposed.
- **Momentum or smoothing** beyond the frame-rate-independent speed (`stable_dt`, capped by `MAX_AUTO_SCROLL_DT`).

## Building

One phase.

- One per-frame entry point replaces `auto_scroll_note_area` and `auto_scroll_arranger_lanes`, asking the live drag which axes it scrolls (decision 1) and re-extending it at the clamped pointer (decision 8).
- A pure helper gives the signed scroll speed on one axis from the pointer, the area's span, the zone and whether the zone is armed (decisions 4–7); its `mod tests` cover the zone, the sign on each side, past the edge, the cap and a drag that starts in the zone. The existing `edge_scroll_speed` test moves to it.
- `arranger_last_content_tick` gains the drag preview's end (decision 9).
- The arming state for decision 6 lives with the drag (the gesture state), dropped with it.

## Changes while building

- **One entry point for both panes**, `Display::auto_scroll_drag` in a module of its own (`input/edge_scroll.rs`), rather than one per pane: the arming state belongs to the one drag held, and a per-pane pass would drop it in the pane the drag isn't in. The two `edge_overshoot` helpers gave way to plain band accessors (`ArrangerLayout::lanes_y_span`, `NoteAreaGeom::y_span`); the zone maths is in one place.
- **The clip view's widened range is kept after the release** (decision 9). A note resize grabbed at its end keeps the end inside the view, so the clip's reach never grows ahead of it and the view stalled. A note drag now widens `RenderState::clip_drag_span` by each frame's step, part of the scroll range until the clip view is framed afresh (another clip, leaving it, a project load) and mapped through a tempo fit's retime like the home framing. Kept so the view never jumps back on the release (decision 11); the window band and the wheel span don't widen it, as they stay within the clip's reach.
- **A note drag goes before tick 0 as far as it goes the other way** (found hand-testing: the left edge stopped a note at the clip's start while the right edge carried it on indefinitely). The pointer's tick was floored at 0 (`screen_x_to_tick`) and so was the widened range. A note has no limit in time (`NoteDrag::dragged_spans`, and the arrow keys' nudge was left unclamped below 0 by decision on 2026-10-28), so the note drag now reads the pointer unfloored (`screen_x_to_any_tick`) and `widened_drag_span` widens before 0 too. The note hit-test (`event_id_at`, every press on a note) and the event marquee read it unfloored too, so notes there can be selected again (found hand-testing), and the ruler numbers bars there on down from the window's count (0, −1 …; `ruler_bar_number` no longer stops at tick 0). Every other reader of the pointer keeps the floor: a cursor click, a new note, the window band, a wheel span, the arranger. A note dragged before tick 0 sits before the window and never plays, as one nudged there does. The floor also made the notes jump at the limit, and again on the release: an auto-scroll frame applied the drag at the view's edge, a pointer move at the floored tick, and the two snapped differently.
- **A speed scaled to each edge's room was tried and reverted.** The clip view's right edge felt slow next to its left: the speed grows a fixed amount per point (+15pt/s, capped at 3000 about 190pt in), and on the right only the zone and the 8pt padding lie before the window's edge (the display's in full screen), so the pointer can't get past about 630pt/s there, while on the left the keys and the browser give it room for the whole range. Squeezing the whole range into those ~32pt made both panes run away to the right, so the fixed curve is back. Open: how the right edge gets faster without that room.
- **The drag preview counts in the scroll clamp only.** First built into `arranger_last_content_tick`, it also moved the overview's span and the zoom-out floor, so the overview's blocks shrank and slid with every step of a clip drag (found hand-testing). It now goes into `arranger_scroll_limit` alone. A marquee's end still counts in `arranger_last_content_tick`, as it did before this design.
- **The overview shows the arrangement, never a preview.** A clip band ghost and a marker flag are previews: the overview and the zoom-out floor ignore them, and take the drop once, on the release. A loop band or clip edge drag changes the project live, so the overview follows it as it has since `580`, as Ableton's does. Holding those still too was tried and dropped: it needed the press state of every bound the drag moves (each clip's end in a marqueed resize). The live loop end and clip ends already count in the scroll clamp through the region and the clips, so those drags keep scrolling at the right edge with nothing added.
- **A note drag holds the view in range** (found hand-testing). After a long drag before the clip's start the view could sit at the range's left limit with the dragged note the furthest left; the next drag moving it right shrank the note's reach, the clamp pulled the view right, the tick under the still pointer moved later and the note with it, so it jumped a bar at a time. Fixed first at the drag's latch, which missed a note's start dragged far left and back: the reach grew with the starts, so the autoscroll never widened the span, and moving back the starts ran on to the notes' ends. Now, while a note drag is held, the scroll check takes the view into `clip_drag_span` each frame before it clamps (`sync_clip_scroll` → `hold_clip_view_in_range`; a click leaves the span alone), so the range never shrinks under a drag, whatever moved the view.
- **Changed 2026-12-28:** the arranger's limit is now 8 bars past the last content or the drag's preview, at the view's *right* edge, and it never pulls a view back, so the kept drag end (`arranger_drag_end`, below) is gone; `030` § Arranger Navigation.
- **From the code review.** A released drag's reach is kept in the arranger's clamp (`RenderState::arranger_drag_end`) until the content alone holds the view: without it, a marker dropped past the content, or a clip drop whose edit hadn't come back yet, lost its preview at the release and the clamp pulled the view back (decision 11). The clip view's range widens only when it would stop the scroll, so a note drag held in a zone inside the range leaves nothing behind. The piano roll marquee's duplicate span (`⌘D`, `⌘L`) is held at tick 0 while its box still reaches notes before it.
- **The marquee wins over a clip band drag** if both were ever held, as the old arranger pass had it.

### Docs and tests the build owes

- `020`: the note move's "Past the edge" bullet and the clip band, marquee, clip edge, window band and wheel span bullets, and the automation lane's focus bullet.
- `030`: § Piano Roll and § Arranger Navigation (the edge scroll).
- `580`: the "No autoscroll" bullet replaced by a pointer to this doc.
- `CHANGELOG.md` under `[Unreleased]`.
