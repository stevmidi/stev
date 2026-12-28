# The Clip View Keeps Its View and Follows the Cursor

**Status: agreed 2026-12-28. Phase 1 built and hand-tested 2026-12-28; phase 2 built and hand-tested 2026-12-28. Issue: #69.** A clip's zoom and vertical scroll are remembered while Stev runs, so leaving a clip and coming back shows it as it was left. Where it is scrolled to in time isn't remembered: the arranger cursor decides that. A zoomed-in clip opens centred on the cursor, and moving the cursor in the arranger centres the clip view on it. Two phases.

## Background

Every clip opens at **home**: its window and a bar each side across the width, its notes' range down the height (`030` § Panes and § Piano Roll). The zoom and scroll the user sets after that last only until the view is framed again, which happens when:

- another clip becomes the lead clip, or none does (a click on empty space in the arranger is enough), and when the first one becomes the lead again (`LeadClipChanged` → `Display::show_lead_clip`);
- the clip view is hidden and shown (`ClipExited`, `ClipEntered`).

Moving the keyboard between the docked panes keeps the view. So a quick look at another clip costs the zoom that was set up for this one.

The clip view doesn't follow the cursor either. An arranger cursor move already sets the lead clip's own cursor to the same place (`020` § Views, "Two cursors, mirrored one way"), but the view stays put (`220`: the app never zooms or scrolls on the user's behalf), so in a zoomed-in clip the cursor is often off screen.

**What Ableton Live does**, from a screen recording (2026-12-28): every arranger cursor move centres the clip view on the cursor, however small the move and even when the new place was already on screen. The scroll is held at the clip's start, so near it the cursor sits left of the middle. When the whole clip fits, nothing moves. After the user has zoomed or scrolled the clip view, the next arranger click centres it again.

## Decisions

### What is kept (phase 1)

1. **Three values per clip:** the horizontal zoom, the row height (the octave-legend drag) and the vertical centre. Each is kept only if the user changed it, so an untouched clip still opens at home.
2. **Not the horizontal scroll.** The cursor decides it (decisions 6 and 9), except across a take session (decision 15). Keeping it as well would give two answers to where a clip opens.
3. **For the session, not in the project file.** Kept in the view by clip id, and dropped when a project is loaded or a new one started. Density, triplets and snap aren't saved either (`710` decisions 7, 10 and 14); saving view state is a wider topic. `PROJECT_FORMAT` doesn't change.
4. **It belongs to the clip, not to its copies.** A duplicate, a paste and the right half of a split have new ids and open at home. A clip that goes and comes back by undo keeps its view.
5. **What drops it:** a crop (`⌘J`, its undo and redo), which frames the clip afresh as it does today, whether or not the clip is open. The row height survives the crop, and a capture insert that lands out of view only scrolls (decision 16). A retime (`Enter`, `⌥=`/`⌥-`, undo and redo) of a clip that isn't open maps its kept zoom, as `follow_clip_retime` does for the open one.

### How a clip opens (phase 1)

6. **A clip with a kept zoom opens centred on its clip cursor**, held within the clip view's scroll range. When the lead clip changes, that cursor has just been set from the arranger's. When the clip view is hidden and shown, it is where the user left it, so the view comes back to where they were working. A clip with no kept zoom opens at home, as today.
7. **Never on an empty screen.** If none of the notes in the clip's window would be in view vertically (they were transposed from the arranger, say), the vertical centre opens at home instead; the row height stays (decision 16). Decided from what would be on screen, as `scroll_to_take` does. A clip with no notes keeps its view.
8. **`X` goes home when there is no `Z` to step back from.** Reopening a clip is how the view is reset today, and this design takes that away. Vertical scroll has no other way back, and a stray two-finger scroll would stay with the clip for the session. In the clip view, `X` with an empty history frames the clip as on its first opening, zoom, rows and scroll together, and drops what was kept. With a `Z` to step back from it does what it does now, and a second press goes home. The arranger's `X` is unchanged.

15. **A take session puts the clip's view back exactly as it was** (added 2026-12-28 from hand-testing). The stopped `/` in a clip shows the take in its place, and `Enter` or `Esc` returns to the clip. That is a detour, not a move to another place, so everything comes back, the horizontal scroll included. Centring on the cursor there moved the view for no reason the user could see. The take itself opens at home, as it is other music at other ticks, but at the clip's row height. Two things still differ: an insert that lands out of view vertically is scrolled to (decision 16), and a session opened while the clip view was hidden has no view to put back.

16. **Only the user changes the row height** (added 2026-12-28, after both phases). The rows used to be fitted to the clip's notes on opening it, on a capture landing out of view, on a crop and on a pane resize. In the docked panel that shrank the rows of nearly every clip by a different amount, so the vertical zoom seemed to change by itself. Now a clip the user hasn't zoomed has rows of one fixed height (`DEFAULT_ROW_H`), whatever it holds, and the app only scrolls: to the clip's notes on opening and cropping it, and just far enough to show a take that landed out of view. Notes too far apart to show together put their median note in the middle; a take like that moves nothing while its median note is already in view, so capturing again doesn't jump. The row height is kept per clip like the zoom and the scroll (decision 1); one height shared by all clips was considered and turned down. `X` with no `Z` to step back from still fits the rows, as the user's own request, and the clip keeps that height.

### Following the cursor (phase 2)

9. **An arranger cursor move centres the clip view on the cursor**, every time, as in Ableton: also when the cursor was already in view, and on a click where it already stands. Held within the scroll range, so it isn't centred near the clip's ends. Centring only when the cursor was out of view was considered: it moves less, but the cursor's place on screen is then never known in advance, and stepping with the arrows jumps each time it leaves the edge.
10. **At the home zoom the view stays while the cursor is in view.** Home shows the window and a bar each side, but the scroll range covers every note the clip holds, so plain centring would shift a clip that was never zoomed. A cursor out of view (the user scrolled away, or the window grew) is centred as in decision 9.
11. **In time only, and at once.** Zoom, row height and vertical scroll are never touched, and there is no animation.
12. **What counts is the user moving the arranger cursor:**

    | Follows | Doesn't |
    |---|---|
    | A click or a marquee press in the lanes | A cursor move inside the clip view |
    | The arrow keys and the other cursor keys in the arranger | Playback, a ruler click that plays, a marker recalled while running |
    | A marker recalled while stopped | An edit, its undo and its redo, wherever they leave the cursor |
    | A press on a clip's band or edge, which puts the cursor on its start | The user's own scroll and zoom, which hold until the next move |

    When the move changes the lead clip, the new one opens by decision 6.
13. **`220`'s rule gets one exception.** The app still never zooms or scrolls the clip view on its own: not after an edit, and not to follow the clip cursor or the playhead. Moving the arranger cursor is the user pointing at a place, and the clip view shows it.
14. **No setting and no key.** At home it does nothing, so it only acts on a clip the user has zoomed or scrolled.

## Left to hand-testing

- **A press on the open clip's band or edge** scrolls a zoomed-in clip view to the clip's start, since the press puts the cursor there. It follows the rule, but may be unwelcome when the press was only to move or trim the clip.
- **`X` after a manual zoom** goes home, since a manual zoom clears the `Z` history. Today it does nothing there.

## Not taken (for now)

- **Following the playhead** in the clip view.
- **Saving the views in the project** (decision 3).
- **Moving the arranger when the cursor moves in the clip view.** The mirroring stays one way (`020`).

## Building

**Phase 1: the kept view.**

- A map from clip id to the three `Option`s in the view (`RenderState`), written from `clip_px_per_beat`, `clip_row_h` and `clip_centre_row` just before they are reset. The render state has to know which clip those fields belong to: `lead_clip_time` outlives `ClipExited`, so a lead change while the clip view is hidden would otherwise overwrite a kept view with the reset values.
- `show_lead_clip` frames the clip at home first, since the home span and reach are needed either way, then applies what was kept: the zoom through `clip_zoom_state`, which holds it to the clip as it is now, and the scroll through `clip_scroll_bounds`.
- A take session (`020` § Views) shows a take of its own: nothing is kept for it. The view's whole framing is set aside when the session opens (`ClipFraming`) and put back when it ends on the same clip (decision 15).
- `zoom_clip_back` goes home on an empty history.
- Tests: the pure parts in `mod tests` (whether any note is in view, what is kept and when, the framing set aside and put back), and the case above, a lead change while hidden.

**Phase 2: the follow.**

- The sequencer tells the view, with a `UiEvent` sent after the clip cursor has been set, from the workflows that are the user's cursor moves: `TransportCommand::MoveCursor`, `set_cursor_workflow` and the band press (`SequencerCommand::SelectClipSpan`; sent by the command, not by `select_clip_span_workflow`, which clip moves and imports run too). Watching the cursor's atomic from the view, as `sync_arranger_scroll` does, can't tell a user's move from an undo's, misses a click on the same spot, and can read the clip cursor a frame early.
- The view centres through the same helper as decision 6.
- Tests: which commands send the event (an undo that moves the cursor doesn't), and decision 10 on the pure helper.

### Changes while building

- **The bookkeeping is a type of its own** (`kept_clip_views.rs`, `KeptClipViews`): the kept views and which clip the fields on screen belong to. A clip owns them only while the clip view shows it. Hidden, or with a take on screen, nothing owns them, so nothing is kept from them and what was kept waits. `Shift+Tab` from the arranger hides the panel without a `ClipExited`, so every hide goes through `hide_clip_panel`, which keeps the view first.
- **A lane click is a command of its own** (`SequencerCommand::PlaceCursorOnTrack`, added after phase 1), so it sends phase 2's event too. The three cursor-only paths (`MoveCursor`, `set_cursor_workflow`, the lane click) share `follow_user_cursor_move_workflow`: re-sync the lead clip, then `UiEvent::ArrangerCursorMoved`. The view answers in `follow_arranger_cursor`.

### Docs the build owes

- Phase 1: `010` (Clip-view zoom, `X`), `020` § Views, `030` § Piano Roll (the vertical viewport) and § Panes (Clip-view zoom), `220` (when the view changes).
- Phase 2: `220`'s two bullets on never zooming or scrolling and its row in `AGENTS.md`, `010` ("the view does not follow the clip cursor"), `020` ("Two cursors, mirrored one way"), `030` § Panes.
- Both: `CHANGELOG.md` under `[Unreleased]`.
