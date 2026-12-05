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
   100,100 at 1100×900 and saves `site/images/guide/step-N.png`; the crop is
   `x,y,w,h` in points inside the window below its title bar.
4. In `site/index.html`, the step's `<img>` points at `images/guide/step-N.png`
   with `width`/`height` the PNG's pixel size (twice the points on a 2× screen).

Check the still against **Must show** before keeping it: that is what the
step's text promises. Retake when the UI visibly changes, not on every
release: `main` is append-only, so every retake stays in history.

## The projects

Your own playing, saved here so anyone can retake a still. MIDI Out tracks
only: the stills are silent, so no plugins are needed, and a project with
none opens on any machine. A newer Stev migrates an older file as it opens
it (`docs/620-stable-project-file.md`), so they keep working; save one again
only when its step changes.

## The shot list

### Step 1: Capture the first clip and set the tempo

- **Project**: `step-1.stev`: one track, one clip captured with the stopped
  `\` from a longer stretch of playing, its edges moved with `[`/`]`, the
  tempo fitted with `Enter`.
- **Set up**: click the clip; the clip view docked under the arranger (it
  always gets 40% of the height; the split doesn't drag). Zoom (`-`) or scroll so the clip's window and a
  bar or two before it are in view (at 1100 points wide the window starts off
  screen to the right). Then drag right on the octave legend (left of the
  piano keys) until the phrase's rows fill the piano roll's height, and drag
  up or down there to centre them: opened docked, a two-octave phrase gets
  thin rows and 2 px notes. Outlying notes before the phrase may fall off
  the edge; the still needs the phrase and some playing before it, not every
  note. A phrase within about an octave thickens the most.
- **Crop**: none.
- **Must show**: the kept phrase inside its window, the playing before it
  dimmed outside the window: Stev found the phrase in what was played.

### Step 2: Expand a clip with new notes

- **Project**: `step-2.stev`: the step-1 project, or one a little further on.
- **Set up**: the clip view docked, the zoom and rows as in step 1. Put the
  clip cursor in the clip where the new part goes, play a short phrase, then
  `\` with the transport stopped. Shoot while the take is open. A take is never saved, so
  this step needs playing each time.
- **Crop**: none.
- **Must show**: the take opened trimmed to the phrase, at the cursor inside
  the clip, playing in place.

### Step 3: Build the arrangement with new clips

- **Project**: `step-3.stev`: three or four tracks with clips captured along
  the timeline, some later in the song than the first.
- **Set up**: the clip panel hidden (`Shift+Tab`) or docked small, the cursor
  on a track with room after its last clip.
- **Crop**: the arranger.
- **Must show**: an arrangement growing across tracks and along time, made
  of captured clips.

### Step 4: Find new ideas with the performance lane

- **Project**: `step-4.stev`: the step-3 arrangement, longer, with some
  clips inserted by a performance capture.
- **Set up**: click the performance lane to select it (it arms), the cursor
  where the hand should light; press and hold a key on the MIDI keyboard if
  the still should show a held key lit.
- **Crop**: the arranger, the lane and the tracks under it.
- **Must show**: the lane selected above the tracks with the hand lit, and
  the arrangement it plays.

### Step 5: Export stems and mix in your DAW

- **Project**: `step-4.stev` again: the finished arrangement.
- **Set up**: the arranger focused, `⌘A` so the marquee covers the whole
  song. Don't start the export: a MIDI Out project has no plugin track to
  render, and the still only needs the selection.
- **Crop**: the arranger.
- **Must show**: the whole song inside the marquee, ready for `⌘⇧R`.
