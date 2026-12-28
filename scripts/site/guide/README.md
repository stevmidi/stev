# The website guide's stills

The five stills beside the steps of stevmidi.com's guide (*From a phrase to
an arrangement*, `docs/000-architecture.md` § Website) are taken from the
projects in this folder, one per step, so a retake after a UI change is
opening the project, setting up the view below and running the script. A
`.stev` file keeps the music but not the view (no cursor, selection, zoom or
open pane, `docs/060-persistence.md`), so each step says how to set it up.

## Taking one

1. Theme **Magenta Pulse** (the site's palette), the browser panel closed,
   the transport stopped unless the step says otherwise.
2. Open `step-N.stev` from this folder and set up the view as its step says.
3. Move the pointer off the window, then run
   `osascript scripts/site/guide-shot.applescript step-N [crop]`
   (or the *Stev Guide Still* Raycast command). It places the window at
   100,100 at 1100×700 and saves `site/images/guide/step-N.png`; the crop is
   `x,y,w,h` in points inside the window below its title bar. A still with
   no crop leaves off the window's hairline edge too (1098×670 points) and
   fills its bottom corners with the footer colour, with `ffmpeg`
   (`brew install ffmpeg`), so it is a clean rectangle the page rounds.
4. In `site/index.html`, the step's `<img>` points at `images/guide/step-N.png`
   with `width`/`height` the PNG's pixel size (twice the points on a 2× screen).

Check the still against **Must show** before keeping it: that is what the
step's text promises. Retake when the UI visibly changes, not on every
release: `main` is append-only, so every retake stays in history.

## The projects

Your own playing, saved here so anyone can retake a still. MIDI Out tracks
only: the stills are silent, so no plugins are needed, and a project with
none opens on any machine. A newer Stev migrates an older file as it opens
it (`docs/archive/620-stable-project-file.md`), so they keep working; save one again
only when its step changes.

## The shot list

### Step 1: Capture the first clip and set the tempo

- **Project**: `step-1.stev`: two tracks, one clip captured with the stopped
  `\` from a longer stretch of playing, its edges moved with `[`/`]`, the
  tempo fitted with `Enter`. Keep it to two tracks: with more, the notes in
  the docked clip view came out as thin lines.
- **Set up**: click the clip; the clip view docked under the arranger. Zoom
  (`-`) or scroll so the clip's window and a bar or two before it are in view
  (at 1100 points wide the window starts off screen to the right). If the
  notes are still thin, drag right on the octave legend (left of the piano
  keys) for taller rows, and up or down there to centre them.
- **Crop**: none.
- **Must show**: the kept phrase inside its window, the playing before it
  dimmed outside the window: Stev found the phrase in what was played.

### Step 2: Expand a clip with new notes

- **Project**: `step-2.stev`: the step-1 project with its clip and the loop
  stretched to two bars, so bar 2 is empty for the new part.
- **Set up**: the clip view docked, the zoom and rows as in step 1. Put the
  cursor at bar 2 in the clip, play a short phrase, then `\` with the
  transport stopped. Shoot while the take is open. A take is never saved, so
  this step needs playing each time. While the take is open the clip view
  counts bars from the captured playing, not the arranger's, so its ruler
  and the arranger's disagree: that is expected.
- **Crop**: none.
- **Must show**: the take opened trimmed to the phrase, at the cursor inside
  the clip, playing in place.

### Step 3: Build the arrangement with new clips

- **Project**: `step-3.stev`: three tracks with clips captured along the
  timeline to bar 5, some later in the song than the first.
- **Set up**: the clip view docked as in steps 1 and 2, the arranger
  scrolled to the top so track 1 is whole, the zoom showing the whole song.
  The cursor on one of the later clips, so the clip view shows part of the
  arrangement.
- **Crop**: none.
- **Must show**: an arrangement growing across tracks and along time, made
  of captured clips.

### Step 4: Find new ideas with the performance lane

- **Project**: `step-4.stev`: the step-3 arrangement with a fourth track,
  longer (to bar 8), the clips after bar 5 inserted by a performance capture.
- **Set up**: the clip view hidden (`Shift+Tab`): with the cursor on the
  lane there is no clip to show, and the tracks fill the window. Click the
  performance lane to select it (it arms), the cursor at bar 5. Press and
  hold a key on the MIDI keyboard while shooting, so the key shows lit and
  the arrangement plays from it: the faint lit hand alone hardly shows at
  page size.
- **Crop**: none.
- **Must show**: the lane selected above the tracks with the hand lit, and
  the arrangement it plays.

### Step 5: Export stems and mix in your DAW

- **Project**: `step-4.stev` again: the finished arrangement.
- **Set up**: the clip view hidden as in step 4, the arranger focused (no
  lane selected), `⌘A` so the marquee covers the whole song. Zoom out one
  step from step 4 so bar 8 and the marquee's end are in view. Don't start
  the export: a MIDI Out project has no plugin track to render, and the
  still only needs the selection.
- **Crop**: none.
- **Must show**: the whole song inside the marquee, ready for `⌘⇧R`.
