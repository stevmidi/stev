# Autoscroll While Dragging

**Status: agreed 2026-12-18, not built. One phase.** A drag held near or past the edge of the arranger or the clip view scrolls the view toward that edge, in time as well as up and down. Today only the vertical axis scrolls, and only for three drags. This design adds the time axis, covers every drag that places something in time, and starts the scroll from a zone just inside each edge rather than only past it.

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
   - **Clip view:** the scroll range is the home framing together with the clip's reach (the window, a bar of headroom after it, and every note, `clip_scroll_span`). A note move is applied live, so the range grows as the notes move; the window band's preview counts as the window. Where the range stops a drag before it reaches what the drag allows (a note moved before the window's start, say), the build widens it for the drag; the drag's own limits are never changed by this design.
10. **It scrolls until the drag can go no further.** At bar 1, at the top or bottom of the tracks or of the 128 notes, the view stops and the frame stops asking for the next one, as now.

### What stays the same

11. **The view stays where the drag left it.** On release nothing scrolls back, as for the vertical scroll today. In the arranger the scroll goes through `set_arranger_scroll_x`, which suspends cursor-follow like every user scroll, so the playhead's paging doesn't fight the drag; the cursor moving after the drop (a selection landing) re-arms the follow as any cursor move does. Whether that ever pages the view away from a drop is checked by hand.
12. **Running or stopped alike.** The clip view never follows the transport (`220`) and the arranger's follow is suspended by the scroll, so a running transport changes nothing.
13. **What a drag sends is unchanged.** Drags applied live (note move and resize, clip edge, loop band) keep sending one step per grid change, coalesced into one undo step by their drag id; the clip band move, marker flag and window band keep their preview and commit on release. A scroll only feeds the drag new positions.
14. **The keyboard is not involved.** A keyboard clip move (`via_keyboard`) and the arrow keys don't scroll on their own beyond what they do today.

## Not taken (for now)

- **The note marquee** (decision 2).
- **Drags in from the browser** (a `.mid` file, a plugin row): they drop on a track and rarely need to travel. Revisited if use shows a need.
- **A speed setting.** The curve is tuned by hand-testing, not exposed.
- **Momentum or smoothing** beyond the frame-rate-independent speed (`stable_dt`, capped by `MAX_AUTO_SCROLL_DT`).

## Building

One phase.

- One per-frame entry point per pane replaces `auto_scroll_note_area` and `auto_scroll_arranger_lanes`, asking the live drag which axes it scrolls (decision 1) and re-extending it at the clamped pointer (decision 8).
- A pure helper gives the signed scroll speed on one axis from the pointer, the area's span, the zone and whether the zone is armed (decisions 4–7); its `mod tests` cover the zone, the sign on each side, past the edge, the cap and a drag that starts in the zone. The existing `edge_scroll_speed` test moves to it.
- `arranger_last_content_tick` gains the drag preview's end (decision 9), with a test.
- The arming state for decision 6 lives with the drag (the gesture state), dropped with it.

### Docs and tests the build owes

- `020`: the note move's "Past the edge" bullet and the clip band, marquee, clip edge, window band and wheel span bullets.
- `030`: § Piano Roll and § Arranger Navigation (the edge scroll).
- `580`: the "No autoscroll" bullet replaced by a pointer to this doc.
- `CHANGELOG.md` under `[Unreleased]`.
