# Track Automation

**Status: agreed 2026-12-20; phase 1 built and hand-tested 2026-12-20, phase 2 dropped (decision 15), phase 3 built 2026-12-20. Issue: #67.** A plugin parameter's recorded moves leave the clips and live on the track, at timeline positions. Riding a knob shapes the sound along the arrangement, so duplicating, moving or deleting a clip no longer touches it. `/` stays the way to record: notes and wheels go to the clip, knob moves to the track. Pitch bend, the mod wheel and the sustain pedal stay in the clip. Read `archive/400` (the knobs), `archive/370` (the landing rule this departs from), `100` (running capture), `600` decision 9 (how markers follow time edits) and `620` (the file format) first.

## Background

`400` decision 11 stored a parameter move in the clip's event list, so that every clip edit carried it for free. In use that is the wrong home (2026-12-20):

- **Automating is a track-level act.** The player evolves the sound along the timeline, but a ride without notes lands only in the lead clip, cut to that clip's length (`build_running_capture_insert`). The rest of the ride is dropped.
- **An arrangement is built by duplicating clips**, and the copies shouldn't all repeat the same parameter changes. With the moves in the clip, each copy has to be cleaned by hand.
- **The sound depends on where playback starts.** A parameter is chased only from the clip playback lands in (`Track::seek`, `Clip::controllers_at`). Open the filter in clip 2, start in clip 5, and the knob stays wherever it last was.

Spreading a ride over every clip it passed was considered first. It fixes the first point and not the second, and a ride through a gap would still be lost.

## Decisions

### Where the data lives

1. **The track owns its knobs' moves.** Per knob parameter (`PluginParam`), a list of `(tick, value)` in arrangement ticks, sorted, one value per tick, normalized 0–1 as now. No clip is needed for it to exist or to play.
2. **One home.** Clips hold no parameter moves at all, so clip and track data can never disagree. There is no switch between clip and track automation.
3. **Pitch bend, the mod wheel and sustain stay in the clip**, with `370`'s and `530`'s rules unchanged. They are part of how the notes were played, and a duplicate should have them. They also have a rest to return to, which a parameter doesn't.
4. **`400`'s knob rules carry over.** Reassigning a knob rewrites its moves to the new parameter; removing a mapping or swapping the plugin clears them, in the same undo step (`400` decisions 7, 8, 14). With one list per track instead of a pass over every clip, this gets simpler.

### What plays

5. **A parameter holds its last move until the next one**, through gaps, past the last clip and on a track with no clips. Nothing else is implied: the curve is its moves.
6. **Every start, seek, jump and loop wrap chases the value in force there**: the last move at or before that tick. The same place in the song always has the same sound. Before a parameter's first move nothing is sent, but decision 10 puts a move at tick 0, so in practice there is always one.
7. **Muting a clip doesn't mute automation**, and a muted or unsoloed track still sends it, as now. While the hand holds a knob, playback drops that parameter's moves, as now.

### What `/` records

8. **Knob moves land where they were heard.** A take with notes lands its notes and wheels as today, and the knob moves of the same pass go to the track at the timeline positions they were played at, all one undo step. Looping, the pass is the loop pass on the region grid (`100` § What a new clip retains), so a knob turned outside the new clip's slice of the loop still lands.
9. **A ride alone needs no clip.** With no notes in the buffer, the knob moves of the pass holding the last move land on the selected track: every move of the take when not looping, the last loop pass when looping. Lead clip, gap or empty track makes no difference. Wheel moves in the same take still need a lead clip and land there by `370`'s rule.
10. **The first ride keeps the sound before it.** Where the track has no move of that parameter yet, the value the knob had before the take's first turn is written at tick 0. Otherwise the stretch before the ride would play at whatever value the knob was left at. This replaces `400` decision 10's hold from the clip's window start.
11. **A grip replaces what it covered, nothing more.** From the moment the hand takes a knob to the moment it lets go, the old moves go and the new ones come in. Between two grips the old curve was what you heard, so it stays. `370` had to latch to the window's end because a wheel has no release; a knob does (`HoldKnob`, `ReleaseKnob`), in the panel and in the plugin's editor alike. Replacing to the end of the pass was the alternative (settled 2026-12-20); the catch accepted is that clearing an old ride means holding the knob through it, or deleting the stretch first.
12. **After a grip the value holds until the old curve's next move.** Nothing is written back at the end. `370`'s write-back is right for patching a clip, but here it would go wrong: ride bars 9–12 twice, and bar 13 on would be pinned to where the *first* ride ended.
13. **A knob already moved when the pass starts counts as a move there.** Looping with no automation yet, the value set in pass 1 is what pass 2 starts with. If the pass kept is pass 2, that value is written at its start. The same goes for a knob held across the wrap.
14. **A marquee limits the ride to its span** (`470`): only what was played inside it lands, and only there. A ride alone may be framed by a marquee over clips or over nothing; the refusals for an occupied or missing clip are about notes.
15. **Knob moves land only while playing** (revised 2026-12-20). `Space` ends the ride: a `/` after it lands the notes and wheels as any stopped take (decision 17) and drops the knob moves. As agreed, a ride alone was to be kept past the stop; dropped before it was built, since the author presses `/` while playing when the take was played along, and stopped when it was played stopped, never in between. Keeping it would also have needed a rule for a take with notes, which land at the cursor after a stop while the moves belong where they were heard.
16. **`,` and `.` step the knob moves with the pass** (`540`). Each step lands the pass over the automation from before the commit, so passes never stack. A looping ride alone can be stepped too.
17. **A take played while stopped drops its knob moves** (settled 2026-12-20). Its notes, pitch bend, mod wheel and sustain land in the clip exactly as today (decision 3); only the turns of Stev's knobs, in the panel or in the plugin's editor, are left out. Such a take has no place on the timeline until `/` gives it one, so its knob turns aren't automation. The knob stays where the hand left it, so the clip plays with the sound the noodle ended on unless the track already has automation for that knob, and the movement is recorded by riding the knob over the running clip. Keeping them, placed under the clip, was the alternative: they would stay behind when the clip is dragged elsewhere, as noodles often are, could replace automation already there, and would have to follow the take session and the tempo fit. It can be added later with no change to the file.

### What edits do to it

18. **Clip edits never touch automation**: duplicate, move, copy, paste, split, trim, merge, delete, mute, and the marquee's versions of them. The cost is accepted: a section moved by dragging its clips leaves its automation behind, and a knob move that belongs to a riff doesn't follow the riff.
19. **Time edits carry it, on every track**, inside their own undo step, as they carry markers:
    - **Insert time** moves the later moves along; the gap holds the value before it.
    - **Delete time** removes the moves inside and closes up. The value in force at the end of the span is written at the join, so the music after it sounds as it did.
20. **Duplicate time doesn't copy automation, to begin with.** The new stretch holds the value and waits to be ridden, for the same reason a duplicated clip brings none. Paste Time and the performance lane's `/` insert time the same way and follow the same rule. If use shows that a copy is wanted, it is a small addition: these all go through `DuplicateTimeEdit`, which would also copy the moves in the source span. Nothing saved changes, so no new format and no migration. Ableton copies, so this is the decision to watch.
21. **Deleting a stretch removes its moves and nothing else** (decision 5): the value before it holds until the next move. Deleting a ride therefore gives back the sound from before it. This replaces `380`'s write-back at the span's end for knob lanes only.
22. **Captured and deleted, never drawn** (`280`). No points to drag, no curve tools. Riding it again is the edit.

### The file

23. **The format goes to 3.** `TrackData` gains its automation and clips no longer carry `param_move`. An older Stev would drop the automation, so `620` decision 2 applies.
24. **Older projects are converted by a migration step**, the first one: each unmuted clip's parameter moves inside its window go to the track at the place they sounded, plus the value in force at the clip's start. Played from the top, the project sounds the same. What is lost was never heard: moves outside a clip's window, in a muted clip, or of a parameter no knob of the track holds. Unmuting such a clip or dragging its edge out no longer brings them back, so the changelog marks it **Breaking** (`620` decision 7).

## What you see

Settled 2026-12-20 from a mock-up of three layouts: the curve over the selected track's clips, a strip under the selected track, or a strip docked under the tracks. The docked strip was chosen. Over the clips the curve fights the notes, and a selected stretch looks like the marquee; under the selected track, the lanes below jump with every track selection.

25. **The automation lane is a strip docked at the bottom of the arranger**, under the tracks and above the clip panel, about 56px (tuned when built). It shows one knob at a time, the one selected in the knob panel, on the selected track, so it follows both selections and never moves. It doesn't scroll with the tracks; in time it scrolls and zooms with the arranger.
26. **Its header**, in the track-header column, names the knob (`Cutoff`) with the track's colour bar before it, the track under it, and the value in force at the right.
27. **The curve** is drawn as the clip view's knob lane draws it (`030` § the lower lane): the track's colour, flat where the value holds, gaps between clips included. The playhead crosses it.
28. **The user shows and hides it, nothing else does.** A command, Show or Hide Automation, `⌥⌘A` by default, rebindable, beside `⌥⌘B` and `⌥⌘E` in the View menu (`700`). It is never shown or hidden by what a track holds, so the layout changes only when asked to. Hidden at launch and not saved, like the browser.
29. **Shown with nothing to draw, it stays and says why** in `fg_dim`: no automation for this knob yet, an unassigned knob, or a track with no plugin.
30. **Hidden, automation still leaves a trace**: the data marker beside a knob's label means the track has moves for that knob, anywhere along it, so a knob that moves on its own can be explained. Until now it meant the open clip had some.
31. **Select a stretch and delete it.** A drag in the lane selects a stretch, snapped to the arranger grid, in the marquee's wash, and gives the lane the keyboard (`KeyFocus`, as the marker strip does, `600` decision 7); `Delete` then removes the moves there (decision 21). With the lane focused `⌘A` selects all of it. The arranger's marquee never reaches into it, and its own `Delete` still means clips.

**The clip view's knob lane** stays where it is and shows the same curve under the open clip. A span delete there edits the track.

## Not taken

- **Spreading a ride into the clips it passed**, or keeping it in clips and stripping it from duplicates (§ Background). The second would make a copy behave differently from a move.
- **Clip and track automation side by side**, as Ableton has it. Two sources need a rule for which wins.
- **Automating volume, pan or anything but a knob's parameter.** Stev arranges, a DAW mixes.
- **More than the eight knobs per track**, and recording parameters no knob holds (`400`).
- **Automation in `.mid` export or through MCP.** A clip's reads no longer list parameter moves; a read for the track's can come later.

## Building

1. **The data moves to the track.** The model (`models/automation.rs`, pure: land a grip, value at a tick, insert and delete time, remove a span), playback and the chase, the capture of notes with knobs and of a ride alone while running, `,`/`.`, the marquee, the stopped take dropping its knob moves, the clip and time edits, the knob edits, format 3 with its migration, and the clip view's lanes reading the track. It can't be split further without moves living in two places. After it, everything works but the arranger doesn't show it.
2. ~~`/` after a stop for a ride alone.~~ Dropped 2026-12-20 (decision 15); phase 3 keeps its number.
3. **The arranger's automation lane** (decisions 25–31): the docked strip, its toggle and View menu item, its selection and `Delete`.

### As built, phase 1

- **The turns have a recorder of their own**, so `Event` and the capture buffer carry no parameter payload at all: `Ride` (`sequencer/capture/ride.rs`), beside the buffer and emptied with it. It stamps in take ticks, which never wrap, and keeps where playback was heard at every wrap and jump. The capture clock agrees with playback in phase only, so stamping in it would have put a ride in the wrong bar after a jump or in the run-in to a loop.
- **Playback derives what is due** (`Track::due_param`): the move in force at the playhead against the one before, on every tick. There is no cursor to seek, so it plays with no clips and past the last one.
- **The view is told by comparison**, not by each edit: `EventHandlers::sync_automation` (`050`).
- **The knobs pass their value on at a jump** in a linear take as at a wrap (decision 13): the value the hand left is written where playback landed, when the track had nothing in force there.
- **The marquee's refusal** when no knob was turned inside it: `No knob was turned inside the marquee`.
- **The footer says a ride alone landed** (`Knob moves captured on the track`), since until phase 3 nothing in the arranger shows it.
- **`⌘A` in a knob's lane marks the stretch the clip plays**, not the whole track: the lane shows no more than that.

### As built, phase 3

- **The strip is part of the arranger's rect**, its bottom `AUTOMATION_LANE_H` (56px) taken off it while shown (`PaneRects::automation`, `pane.rs`), so the lanes' viewport shrinks and nothing of the tracks reaches into it. It is the arranger's in time: a scroll or zoom over it goes to the arranger (`pane_at_y`), and the arranger's grid, cursor line and playhead run across it. Maximized, there is no arranger and no lane; the toggle still flips whether it shows. Nor is there one in a window too short to keep the arranger's strips and a track lane above it: the tracks come first.
- **The knob it shows is the one last selected in the knob panel** (`RenderState::automation_knob`, set by `select_knob`), kept once the panel gives the keyboard back, and by position, as the clip view's knob lanes are, so it follows the selected track. With the clip panel hidden the knob panel is too, and the lane keeps the knob it had.
- **The value at the header's right is the one in force at the playhead**, which stands on the cursor while stopped, as whole percent of the parameter's range: the plugin's own text for a value isn't read.
- **A press in the lane leaves the cursor where it is** and drops the arranger's marquee, so the `Delete` after it can't be mistaken for one on clips, and two washes never show at once. The plain arrows still move the cursor and the track selection from the lane; with a modifier they are the marquee's and hand the keyboard back, as every pane command but the zoom, the grid, undo and redo does (`Action::leaves_automation_lane`). `⌘A` marks from bar 1 to the end of the arrangement or past the last move. A stretch belongs to one curve: a change of track or knob drops it, and so does another track coming to its track's position (an undo of a removal), so `Delete` never removes another track's moves.
- **The arranger's scroll and overview reach the last knob move on any track**, as they reach the last clip, so a ride past the clips can be scrolled to (`arranger_last_content_tick`).
- **The clip view's knob lane and the arranger's draw the same way** (`draw_lane_curve`); the arranger's has no window, so nothing is dimmed.

### Tests and docs the build owes

- **Tests:** the model above; a second ride over a loop leaves nothing of the first (decision 12); two grips keep the old curve between them; the tick-0 value; the pass-start value; a chase into a gap, past the last clip and on an empty track; a duplicated clip brings no automation; each time edit and its undo; stepping passes never stacks; a stopped take keeps its bends, mod wheel and pedal and drops its knob moves; a frozen format-2 fixture with moves in a trimmed clip, a muted clip and two clips with a gap, checked against where they sounded; a new `format-3/` fixture; the lane's geometry and hit test, and that the toggle alone changes the layout.
- **Docs:** `090`, `100`, `050`, `060`, `030` (lanes, § Knob Panel), `020`, `010`, `110` (what the lane's `/` copies), `130` (export renders it with or without clips), `360`. A pointer here from `400` decisions 10–11 and `370`. `CHANGELOG.md`, with the **Breaking** line from decision 24.
