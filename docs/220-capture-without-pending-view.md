# Capture Without the Pending View

**Status: complete (merged 2026-09-26).** The modal `PendingClip` view is gone: the stopped `/` commits a clip as an ordinary undoable edit; into a lead clip it opens a take session that inserts on Enter (`archive/290-framing-a-take.md`, 2026-10-13). `040-phrase-detection.md` holds the detection rules the stopped `/` uses. Adjusting the detected phrase ("Known gap") is solved by `archive/290`. Left open on purpose: the threads this spec scoped out (the metronome, fractional-bar loops, the Enter-while-playing phase glitch). The build history — the changes made to reach this spec, the phased plan, the gap-rule experiment and how the design was found — is in `archive/220-capture-without-pending-view-history.md`.

**Tempo sections** (`archive/740-tempo-sections.md`): everything this doc says of the project's only clip holds for the only clip in a tempo section, a project without section markers being one section: the stopped `/`'s exact window, the loop that follows it, exact `[`/`]`, Enter's fit and `⌥=`/`⌥-` all act on the clip's section and its tempo alone. A stopped take in a section with other clips is a later clip, looped all the same; Enter gives it a section of its own once it is trimmed off whole bars (`740` decision 13).

## Goal

Keep the valuable part of the retired modal `PendingClip` view, the phrase **detection** (`capture/phrase_start.rs`, `capture/window.rs`, `sequencer/tempo.rs`), and replace the modal session with ordinary, undoable edits on a committed clip.

## Principles

1. **Everything is an edit.** Every change is a `SequencerEdit`: it lands in the arranger and one ⌘Z takes it back.
2. **Edits never move the transport**, with one exception (below). No edit changes the loop region, the loop flag or the playhead. If an edit changes the music under a running playhead, the playhead stays where it is: a clip edge edit is heard from there at once (§ Playback during edits); other changes are picked up by the next loop wrap's seek. New transport behaviour during edits is added only when the user asks for it. **The exception, asked for by the user (2026-09-26): while the project has exactly one clip, the loop region is that clip**, so its end can be judged against the wrap before Enter sets the tempo; since 2026-12-27 a loop lying exactly on any clip follows it too. With it, asked for 2026-10-24: a retime of that clip with the tempo (Enter, `⌥=`/`⌥-`, their undo/redo) moves a running playhead with the notes, so the pass plays on in phase (§ Playback during edits).
3. **While a project has one clip, that clip's length is the tempo reference, so it is never rounded.** The tempo changes only when the user asks for it (Enter). Nothing about this is stored: every rule reads what's there at the moment of the action.
4. **Once there's more than one clip, loops are whole bars** (of the project's meter, `archive/270`) unless the user places an edge exactly. A loop that isn't whole bars drifts against the metronome click (`150`). Adapting the clock to arbitrary loop lengths is out of scope, for a later thread.

## The design

### `/` commits

| Transport | Lead clip under cursor | Result | With an arranger marquee (`470`) |
|---|---|---|---|
| Playing | none | Commit the last pass, cropped (unchanged, `100`). | The region is the marquee's span (its phases of the pass looping, its stretch of time linear), placed at its start; refused outside the loop or over a clip. |
| Playing | yes | Insert the last pass into that clip where it was heard, as an overdub: neither cursor anchors it (`InsertCaptureEdit::from_running_capture`; the window rules of `100`, undoable since phase 4). | A punch-in (`470` decision 9): the same window, then only what started inside the marquee cut to the clip lands (`Sequencer::capture_framing`, `Clip::punch_in`), a note running past closed on its last tick, the wheels latched to its end. Refused if it misses the clip. The clip view's span (the piano roll's marquee) does the same (`470` decision 11). |
| Stopped | none | **Commit a new clip framed by phrase detection** (`CommitClipEdit::from_stopped_capture`). | Exactly the marquee's length at its start; detection still finds the start; refused over a clip. |
| Stopped | yes | **Open a take session** on the take (`archive/290-framing-a-take.md` § Phase 2): framed like a clip, heard in place; Enter inserts it at the clip cursor (`InsertCaptureEdit::from_insert`), Esc cancels. | Ignored: the session has its own window band. |

A marquee frames the capture only when it has a tick range; a track-only one is no marquee. A marquee commit says what it captured in the footer ("Captured bars 3–4 (marquee)", a punch-in "Inserted bars 3–4 (marquee)") and keeps the marquee; see `archive/470-marquee-capture.md`.

The stopped commit places the clip at the arranger cursor on the selected track. It keeps the detected window: detected start, and tail at the last note edge + 2 beats, where notes still held end too (`040`). **The project's first clip keeps that window exactly** and leaves the tempo alone (see "Fitting the tempo"). **Every later clip is rounded to the nearest whole bars**, floored to the room before the next clip, keeping the window's end when the room cuts it (`040`). The clip is **not cropped**: the last `CAPTURE_BUFFER_BARS` (128) of the capture stay in it as material outside its window. The event space is rebased so the window starts on a bar line (`Clip::align_window_start_to_bar`), which gives quantize, swing and the clip view the phrase's grid. A commit never changes the event selection; the stopped one puts the loop over the take (below).

### Fitting the tempo is an action, not a state

The pending view kept the tempo fixed until confirm without storing anything: it *was* the state, and being modal it forbade everything else meanwhile. Without the modal, a stored "tempo not set yet" flag would need a rule for every path that can touch the clip (split, paste, undo, a second capture, load). So there is no such flag. Instead:

- **Enter fits the tempo to the clip** while the project has exactly one clip, checked when Enter is pressed. The tempo changes so the clip's length becomes whole bars, with the octave correction the pending confirm used, and the window goes onto a bar line. It is one undoable edit (`RetimeClipEdit`, which `⌥=`/`⌥-` share). With more than one clip, Enter gives a clip that isn't whole bars long a tempo section of its own at the fitted tempo, the others keeping theirs (`archive/740-tempo-sections.md` decision 13). Pressing it on a clip already whole bars from a bar line does nothing either. A fit that would set a tempo outside 20–300 BPM is refused in the footer (`040`).
- **While the project has one clip, `[`/`]` on it are exact**, same check. You shape the tempo reference freely and press Enter to fit, or reshape and press it again.
- **If Enter is never pressed**, the tempo stays what it was, as in any DAW where the tempo is what you set it to.
- **The metronome** clicks at the current tempo like anywhere else (out of scope here; see Decisions).

### The loop follows the clip it is on

The pending view looped the phrase while it was open, which is how its end was judged by ear. The same, with nothing stored (`clip_resized_workflow`). At first only for the project's only clip; since 2026-12-27 for any clip the loop lies exactly on (`archive/740-tempo-sections.md` decision 13):

- **The stopped `/` that makes a new clip** loops over it and turns looping on (`TransportCommand::LoopOver`); under a marquee, only for a section's first clip.
- **Every edge edit on a clip the loop lies exactly on, and Enter's tempo fit,** move the loop to its new span (`SetRegion`), leaving the loop on/off setting alone: a loop the user switched off stays off.
- **A loop anywhere else stays there**, but for a section's only clip, which takes the loop with it wherever it was (`Sequencer::sole_clip_span`). Unlike the pending view, nothing is restored after Enter: the loop stays on the clip.
- **An edge edit never moves the playhead.** An end pulled in behind a running playhead leaves it past the new loop end, where the transport doesn't wrap, so playback runs on. The user considers that the correct behaviour. Enter's fit is the one edit that moves it, to keep the pass in phase (§ Playback during edits).

### Edge edits `[` / `]`

Every edge change is an undoable `ResizeClipEdit`: keyboard and mouse alike. A mouse drag's per-move edits merge into one undo step by drag id, the `050` pattern for continuous drags. `[`/`]` accept any modifier but ⌘, so Nordic layouts that type brackets with ⌥ reach them.

| | Arranger (arranger cursor) | Clip view (clip cursor) |
|---|---|---|
| `[` | Trim the start to the cursor; the content stays put in time. | Move only the start to the cursor. The end stays, the clip keeps its place in the arrangement, and the length follows. |
| `]` | Trim the end to the cursor. | End exactly at the cursor; held to the room before the next clip, the start never moving (2026-12-29; from 2026-12-03 the window moved up to the cursor instead; with more than one clip it rounded *up* to the bar line until 2026-10-12). |
| Which clip | The one under the cursor, otherwise the nearest on the side the edge faces, so the keys can grow a clip as well as shrink it. | The lead clip. |

The mouse edge drag is the arranger trim, snapped to the view grid.

### Material outside the window

- **Reach.** A clip's *reach* is its window, widened to any note further out, its start then pulled back to the **bar line** at or before it (`reach_over`, the single rule). The keys hold the clip cursor to the reach (`Clip::reach`), and the clip view scrolls and zooms out over it and no further, so moving around never finds empty room after the clip (decided with the user 2026-12-29: the view should hold no surprises, and whoever wants more room makes the clip longer; the reach used to include a bar of headroom after the end). Longer than what the clip holds is the end handle's (`edge_reach`: a bar past the end per drag, as far as the next clip leaves room, in the scroll range only while it is held), the arranger's (`]`, the edge drag), or a click's and `]`: an end made earlier leaves the view where it was, with the room after it on screen, and a click there puts the cursor as far out as the handle goes (`Sequencer::click_selected_clip_cursor`, 2026-12-30; for a day it stopped at the end, so `]` could shorten a clip and not lengthen it again). It takes only room that already shows, and adds none to the reach. **Room on screen stays** (2026-12-30): shortening a clip never moves the view, so an end can be tuned out and in without a snap; the reach only stops the user scrolling or zooming further into the room, and once they have scrolled or zoomed away from it, it is gone (`clip_scroll_bounds`, the arranger's rule, `030` § Panes). `X`, `⌘J` and reopening the clip frame it without the room. Keeping the room per clip until a crop was built first and dropped the same day: a remembered end needed care at every split, retime, crop and reopening. The bar line lets a start moved past the gap before the first note come back to the bar line the clip began on (added 2026-10-12): before, the reach shrank to the first note and that bar line was lost.
- **Shading.** Outside the window, the note grid is shaded and notes are dimmed like muted ones. Those notes never play, with one exception: a note that starts before the window and is still held at its start (played a hair early, or cut by a split) is chased in at the start and sounds from there (`050` § Invariants), so it is drawn dimmed up to the start and lit from it, and its velocity bar stays lit (2026-12-03). Likewise a note still sounding at the window's end is released there, so the part past the end is dimmed. The window is a mask, never a wall: a note dragged with the mouse passes either edge as with the arrow keys (`020` § Note Move & Resize Drag).
- **`⌥Space`** from a cursor outside the window plays from the clip's start.

### The clip view

- **Grid:** Ableton's "Adaptive: Narrowest" density as built; since `710` the density is the user's, Narrow by default (a fitted 2-bar clip snaps to 32nds). Zooming in goes down to 256ths (`GridSurface::PianoRoll`). The arranger's grid is unchanged.
- **A stable view while editing edges.** When a clip is opened, the view frames the clip's window at that moment across the width, with up to a bar of what is kept on each side (`opening_span`), and that framing is then frozen. A clip with nothing kept outside it fills the width, and a zoom out does nothing. Kept notes further out are a scroll or a zoom out away. (Until 2026-12-28 it framed the whole reach, kept notes included; with 128 bars kept instead of 8, a two-bar phrase would have opened as a sliver. A take session opens the same way.) Edge edits (`[`, `]`, drags, and their undo) never change it: the only thing that changes on screen is the shading and which notes are dimmed.
- **The app never zooms or scrolls on the user's behalf.** No re-fit after an edit, no pinning, no following the clip cursor or the playhead, and no cap on how long a window the default framing shows. The view changes only when the user zooms or scrolls, moves the arranger cursor (the one exception, `archive/750-clip-view-state.md` decision 13: it is the user pointing at a place, and the clip view centres on it, in time only; at the home zoom only when the cursor is out of view), opens another clip (framed afresh, or as the user left it, centred on its cursor if zoomed), or crops the clip with `⌘J` (framed afresh too, but for the row height, decided 2026-12-27: the crop is a clean-up, and the hidden notes' space should go with them). A window resize keeps the same span of the clip visible at the new width. Enter's tempo fit (and its undo/redo, and `⌥=`/`⌥-`) rescales the clip's event ticks, so the view is mapped through the same retime (`UiEvent::ClipRetimed`, `follow_clip_retime`): every note stays on its pixel and only the grid moves under it. Without it the view kept the old ticks and a long capture's window landed far off screen. Lengthening a clip beyond the frozen framing puts the new end off-screen; the user scrolls to it. The vertical axis follows the same rule, and its zoom is the user's alone (`750` decision 16): opening a clip scrolls to its window's notes and edits hold that; only the user's scroll, octave-legend drag and `X` move it — plus a crop, and a capture insert (or its redo) whose take would land out of view, which scrolls just far enough to show it (decided from what's on screen, not from whether the user scrolled; `030` § Piano Roll). What the app should eventually do by itself is decided later, from real use.
- **This applies to the clip view only;** the arranger's zoom and follow are unchanged.

### Playback during edits

Nothing is done to the transport (principle 2): the playhead, the loop region and the loop flag stay — except a loop on the clip and Enter's in-phase playhead. Specifically:

- **An edge edit is heard at once** (changed 2026-10-12). `ResizeClipEdit` goes through `Sequencer::set_clip_bounds` → `Track::set_clip_bounds`: while playback is inside the clip and still inside it afterwards, the clip is re-seeked in place, so it plays its new window from the playhead — a note the switch stops sounding is released, a note sounding at the new point is chased in, and the wheels follow. Most visible for **moving the start in the clip view**: the clip keeps its arrangement start, so the same arrangement tick now maps to another point of the take. The playhead never moves.
  - Why it changed: the first version waited for the next wrap, as "the seamless option" — switching immediately jumps the music mid-bar. That held while `[` kept the clip's length and slid its end along, so the old window could play out intact. When `[` was changed the same day (2026-09-26) to keep the end and move only the start, the clip got shorter at once and its end (and with one clip the loop end) moved in: the old window couldn't play out any more, and the rest of the pass played the old point of the take, cut short, until the wrap — out of phase. The playback rule wasn't revisited then; the user heard it on 2026-10-12. With the band committing on release, the switch happens once per edit, not per pointer move.
- **Pulling the end in behind the playhead** leaves the playhead past the new end, where the transport doesn't wrap. Playback runs on linearly until the user restarts, which the user considers correct.
- **Enter while playing stays in phase** (changed 2026-10-24). The fit rescales the playing clip's ticks and the tempo together, so the clip sounds the same in wall-clock time, and the playhead moves with the notes: `RetimeClipEdit` on the project's only clip goes through `Sequencer::retime_clip_events` → `Track::retime_clip_events`, which maps the track's position through the edit's own `EventSpaceRetime` before re-seeking in place and moves `playback_tick` by the same amount. A note sounding at the playhead is still sounding at its new point, so nothing is released or chased; the pass plays on as heard. The loop region follows the clip as before (`clip_resized_workflow`), and that `SetRegion` realigns the clock onto the moved playhead (`150`). The same holds for `⌥=`/`⌥-` on the only clip and for undo/redo of either. With more than one clip a `⌥=`/`⌥-` leaves the tempo, so the clip sounds different, and the playhead stays (its notes that stop sounding are released, as any event edit). The metronome counts from playback, so it moves onto the new tempo's beat grid with it; the old grid's last click and the new one's first can fall any distance apart, so the first beat after a retime is skipped when it would sound less than half a beat after the last click — a near-doubled click otherwise (`Sequencer::take_playback_retimed` → `Metronome::playback_retimed`).
  - Why it changed: the playhead kept its tick while the clip was rescaled under it, so playback jumped to another point of the take — 1/9 of the way back for a 2¼-bar take fitted to 2 bars — until the next wrap. The pending view's confirm behaved the same way and it was first accepted; the user heard the jump in use and asked for a seamless fit.

### Behaviour table

| Edit | Clips in project | Stopped | Playing |
|---|---|---|---|
| stopped `/` | none yet | first clip, exact detected window; tempo untouched; loop over it, looping on | n/a |
| stopped `/` | one or more | nearest whole bars, floored to the room, the end kept (auto-fit dropped; see Decisions); loop over it, looping on | n/a |
| `[` clip view | any | start to the clip cursor; end stays | the new window from the playhead at once |
| `]` clip view | one | exact at the clip cursor; the loop follows | same; the loop follows, the playhead isn't moved |
| `]` clip view | more than one | exact at the clip cursor; a loop exactly on the clip follows | same; the playhead isn't moved (one left past the end runs on) |
| `[`/`]` arranger | any | trim at the arranger cursor; the loop follows with one clip, or when exactly on it | same; the playhead isn't moved |
| edge drag | any | trim on the grid; one undo step per drag | same |
| Enter | one | fit the tempo to the clip, once; the loop follows | same; the playhead moves with the notes, so the pass plays on in phase |
| Enter | more than one | a clip not whole bars long gets a tempo section of its own at the fitted tempo (`740` decision 13); the loop goes with it | same; the playhead moves with the notes |
| ⌘Z on Enter | one | old length, tempo and note timing back | same; in phase |

The stopped `/` into a lead clip opens a take session (`archive/290`), not an edit; its Enter is one undoable `InsertCaptureEdit` at the clip cursor, playing or stopped; nothing is sent to the transport.

Pinned by: `stopped_first_clip_is_exact_and_enter_fits_it`, `stopped_commit_window_is_the_retired_confirms`, `stopped_commit_floors_to_the_bars_before_the_next_clip`, `a_phrase_cut_by_the_room_keeps_its_end`, `a_gap_under_a_bar_keeps_the_detected_start`, `enter_inserts_the_whole_last_phrase_at_the_clip_cursor`, `enter_is_one_undo_step_back_to_the_clip_before_the_session`, `insert_running_capture_is_undoable`, `stopped_commit_into_the_lead_clip_is_one_undoable_insert` (`/`); `start_marker_moves_only_the_start`, `end_marker_rounds_up_to_whole_bars_and_stops_at_the_next_clip`, `the_end_is_exact_with_one_clip_and_rounds_up_with_more`, the `resize_clip` tests (edges); `enter_fits_the_tempo_to_the_only_clip_and_undoes_with_it`, `nothing_to_fit_on_a_whole_bar_clip_or_with_a_second_clip`, `enter_does_nothing_with_more_than_one_clip` (Enter). The playing column and the loop: `the_only_clip_keeps_the_loop_on_it_and_never_moves_the_playhead` and `with_two_clips_an_edge_edit_sends_nothing_to_the_transport` (handler-level) and `a_start_moved_while_playing_is_heard_at_once` / `a_start_moved_while_playing_releases_and_chases_notes` (drive `Sequencer::tick` across the edit and check the notes emitted).

## Decisions

Settled with the user (2026-09-26):

- **Detection stays, the modal is gone.** Correcting a detected start is a mouse or `[`/`]` job; phrase tokens as cursor stops were dropped (the user didn't miss them).
- **The stopped commit keeps outside material; the running commit doesn't.** Running passes overlap the same phase, so there's no linear timeline to keep. The kept span is 128 bars (8 until 2026-12-28, which lost work), stored like any other event with no DTO change.
- **`[`/`]` in both views** with the operands above. Clip view `[` moves only the start; the end changes only deliberately, with `]`. Clip-view `]` is exact (since 2026-10-12; it rounded up with more than one clip).
- **Fitting the tempo is an action (Enter), not a stored state.** Every rule reads the clip count when the action happens. No header hint and no automatic fit: Enter is the one way to fit the tempo.
- **The metronome is out of scope.** If it needs a change, it gets a separate fix.
- **One bar of end headroom** (removed 2026-12-29, § Reach). **Narrowest grid in the piano roll**; more grid options are future work. Snap-end-to-content is dropped.
- **The start detection is a pause rule** (2026-12-30, `040` § Phrase start). The scored rule was kept in September: F4's gap rule was checked on 15 real takes and did worse (6 of 15 started 3.6–9.6 beats late, details in the archive). 13 more takes showed the score leaning on bar lines nobody hears while stopped. The takes are pinned as `fixtures/captures/` (`the_detection_picks_every_fixture_start`).
- **The loop follows a clip's edges** while the project has one clip, or (since 2026-12-27) when it lies exactly on the clip as the edit begins, so a take's end can be judged against the wrap before Enter. Anywhere else it stays.
- **The clip view never zooms or scrolls on the user's behalf.** It frames the clip's window, and up to a bar of what is kept on each side, when the clip is first opened (later as the user left it, `archive/750-clip-view-state.md`) and holds that framing through edge edits; a tempo fit maps it onto the retimed notes, so they stay where they were on screen. The one edit that frames it afresh is the crop (`⌘J`), and the one thing it follows is the user moving the arranger cursor (`750` decision 13). The arranger is unchanged. What, if anything, the app should adjust automatically is decided later from use.
- **Enter works while playing, in phase.** The playhead is retimed with the notes (2026-10-24; first it kept its tick and the pass played out of phase until the next wrap).
- **Edits never move the transport**, except a loop on the edited clip and Enter's in-phase playhead. Any transport behaviour during edits is added only when the user asks for it.

## Known gap: adjusting the detected phrase (found 2026-09-26)

**Solved by `archive/290-framing-a-take.md`**: a window band in the clip view (phase 1, built 2026-10-12), and a take session that frames an insert before it lands (phase 2, built 2026-10-13). The gap as found:

Found by the user after phase 4, on real takes: **a stopped `/` commits detection's best guess, and a take the detection framed too long or too short can't be corrected the way the pending view allowed.** The pending view kept the take open: the user adjusted the phrase's start and end against the whole capture, then confirmed. Now:

- **A new clip** keeps the capture outside its window (the last `CAPTURE_BUFFER_BARS`), so `[`/`]` and the mouse can still move its edges over it. That covers most of it, but there is no view of the capture as a phrase: no token markers, no one-key "end at the last note".
- **An insert into a lead clip** adds only the detected phrase. The rest of the capture buffer is cleared on commit, so a phrase detected too short can't be lengthened, and a wrong start can only be fixed by editing notes.

The user wants this solved in the clip view rather than by bringing the modal back, **scoped in its own design doc** before any code. Questions for it: whether an insert should keep the capture as material outside the phrase, as a new clip does (where would it live inside an existing clip?); what the clip view shows of the take (token markers, the last-note end); which keys adjust it (the pending view had F1–F4, `+`/`-` and ⇧←/→ between tokens); and how that stays within this spec's principles (everything an edit, nothing stored, the view never moves on its own).

## Must not regress

- **The insert into a lead clip** lands the notes the pending insert confirm did (`stopped_insert_lands_the_detected_phrase_at_the_clip_cursor`), and the running insert's window rules are unchanged (`100`).
- **Detection output:** every take in `fixtures/captures/` still starts where the user picked (`the_detection_picks_every_fixture_start`); the committed window, and Enter's fit, keep the values an unedited pending confirm produced (`stopped_commit_window_is_the_retired_confirms`, `stopped_first_clip_is_exact_and_enter_fits_it`).
- **Notes crossing a window edge** play and release correctly (`track.rs` boundary handling; the adjacent-clips case is the one a naive fix misses).
- **A commit never changes the event selection or the loop region.**
- **The running-capture commit** (last pass, pre-roll kept) is unchanged.
- **No edit moves the playhead, and only the one-clip rule moves the loop.**
- **The metronome is unchanged from `main`.**
