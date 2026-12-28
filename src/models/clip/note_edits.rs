//! The piano roll's note edits: insert notes (a double-click, a paste), copy
//! the selection for the note clipboard, move or resize an explicit set of
//! notes by one drag, and the keyboard's nudges of them
//! ([`apply_note_nudge`](Clip::apply_note_nudge)).
//!
//! Unlike `edits.rs`, these take explicit ids rather than reading
//! `self.event_selection` (a drag can target a note the selection doesn't
//! hold yet), and they keep same-pitch notes from overlapping: wherever an
//! edited note and another note of the same pitch overlap, the earlier one is
//! trimmed to end where the later one starts, and with equal starts the
//! edited note wins and the other is removed. Overlaps between two untouched
//! notes are left alone. Every pairing is worked out *before* the edit moves
//! anything, because a transient same-pitch overlap would make
//! [`pair_note_events`](Clip::pair_note_events)'s per-pitch stack match the
//! wrong `NoteOff`. The undoable wrappers live in
//! `core/sequencer/edit/event_edits.rs`; see `docs/030-ui-design.md` § Piano Roll.

use std::collections::{HashMap, HashSet};
use std::ops::Add;
use std::sync::Arc;

use uuid::Uuid;

use crate::core::time::step_to_grid;
use crate::models::event::{Event, EventType};

use super::{Clip, pairing::NotePairing};

/// One note as `(start, end, pitch)` — event ticks and note number — the
/// shape [`NoteDrag::dragged_spans`] works on.
pub(crate) type NoteBounds = (i32, i32, u8);

/// The change one note drag makes to every note it targets. Deltas are in
/// ticks / semitones, relative to where the notes were when the drag began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoteDrag {
    /// Shift each note in time and pitch, keeping its length. The whole group
    /// moves by one delta, its pitch clamped, so the notes keep their shape.
    Move {
        /// Time shift, in ticks.
        delta_ticks: i32,
        /// Pitch shift, in semitones.
        delta_pitch: i32,
    },
    /// Move each note's start by `delta_ticks`, keeping its end.
    ResizeStart {
        /// Start shift, in ticks.
        delta_ticks: i32,
    },
    /// Move each note's end by `delta_ticks`, keeping its start.
    ResizeEnd {
        /// End shift, in ticks.
        delta_ticks: i32,
    },
}

/// One note as indices into `Clip::events`, with its pitch and span, for the
/// overlap pass.
#[derive(Clone, Copy)]
struct NoteSpan {
    /// Index of the `NoteOn`.
    on_idx: usize,
    /// Index of the paired `NoteOff`, if it has one.
    off_idx: Option<usize>,
    /// Note number.
    pitch: u8,
    /// Event tick of the `NoteOn`.
    start: i32,
    /// Event tick the note ends at.
    end: i32,
}

/// One note on the note clipboard ([`Clip::copy_selected_notes`]), placed
/// relative to the copy's earliest note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopiedNote {
    /// Ticks after the copy's earliest note start.
    pub(crate) offset: i32,
    /// Length in ticks.
    pub(crate) length: i32,
    /// The `NoteOn`'s MIDI bytes (status, pitch, velocity).
    pub(crate) midi_message: Vec<u8>,
    /// Whether the note was muted.
    pub(crate) muted: bool,
}

impl NoteDrag {
    /// Where this drag puts each of `notes` (`(start, end, pitch)`, in order)
    /// — the one rule both [`Clip::apply_note_drag`] and the piano roll's drag
    /// preview use, so the preview lands exactly where the release commits.
    ///
    /// The clip's window is no wall (`220-capture-without-pending-view.md`
    /// § Material outside the window): a drag puts a note anywhere in time,
    /// as the arrow keys do, and the window only decides what plays. A move
    /// clamps one pitch delta for the whole group, so every pitch stays in
    /// 0–127. A resize keeps every note at least a tick long. Same-pitch
    /// overlaps are not resolved here.
    pub(crate) fn dragged_spans(self, notes: &[NoteBounds]) -> Vec<NoteBounds> {
        match self {
            NoteDrag::Move {
                delta_ticks,
                delta_pitch,
            } => {
                let (min_pitch, max_pitch) =
                    min_max(notes.iter().map(|&(.., pitch)| i32::from(pitch))).unwrap_or((0, 0));
                let delta_pitch = delta_pitch.clamp(-min_pitch, 127 - max_pitch);
                notes
                    .iter()
                    .map(|&(start, end, pitch)| {
                        let pitch = (i32::from(pitch) + delta_pitch) as u8;
                        (start + delta_ticks, end + delta_ticks, pitch)
                    })
                    .collect()
            }
            NoteDrag::ResizeStart { delta_ticks } => notes
                .iter()
                .map(|&(start, end, pitch)| ((start + delta_ticks).min(end - 1), end, pitch))
                .collect(),
            NoteDrag::ResizeEnd { delta_ticks } => notes
                .iter()
                .map(|&(start, end, pitch)| (start, (end + delta_ticks).max(start + 1), pitch))
                .collect(),
        }
    }

    /// The same kind of drag with new deltas; a resize ignores `delta_pitch`.
    pub(crate) fn with_deltas(self, delta_ticks: i32, delta_pitch: i32) -> NoteDrag {
        match self {
            NoteDrag::Move { .. } => NoteDrag::Move {
                delta_ticks,
                delta_pitch,
            },
            NoteDrag::ResizeStart { .. } => NoteDrag::ResizeStart { delta_ticks },
            NoteDrag::ResizeEnd { .. } => NoteDrag::ResizeEnd { delta_ticks },
        }
    }

    /// Whether the drag changes nothing (every delta zero).
    pub(crate) fn is_noop(self) -> bool {
        match self {
            NoteDrag::Move {
                delta_ticks,
                delta_pitch,
            } => delta_ticks == 0 && delta_pitch == 0,
            NoteDrag::ResizeStart { delta_ticks } | NoteDrag::ResizeEnd { delta_ticks } => {
                delta_ticks == 0
            }
        }
    }
}

/// What the keyboard's note keys have done to the selected notes so far in
/// one run (`NudgeNotesEdit`): `←`/`→` move them in time, `↑`/`↓` in pitch,
/// `⇧←`/`⇧→` set their lengths. Totals since the run began, so each press
/// is worked out from where the notes started, as a drag step is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NoteNudge {
    /// Time shift, in ticks.
    pub(crate) ticks: i32,
    /// Pitch shift, in semitones.
    pub(crate) semitones: i32,
    /// Each note's length, by its `NoteOn` id, where `⇧←`/`⇧→` set one
    /// ([`length_nudge`](Clip::length_nudge)): a length, not a
    /// shift, since each end steps to its own grid line. `None` leaves
    /// every length as it is.
    pub(crate) lengths: Option<Arc<HashMap<Uuid, i32>>>,
}

impl NoteNudge {
    /// A time shift of `ticks`.
    pub(crate) fn time(ticks: i32) -> Self {
        Self {
            ticks,
            ..Self::default()
        }
    }

    /// A pitch shift of `semitones`.
    pub(crate) fn pitch(semitones: i32) -> Self {
        Self {
            semitones,
            ..Self::default()
        }
    }

    /// Notes set to `lengths`, by `NoteOn` id.
    pub(crate) fn lengths(lengths: HashMap<Uuid, i32>) -> Self {
        Self {
            lengths: Some(Arc::new(lengths)),
            ..Self::default()
        }
    }
}

/// Both nudges together: the shifts add up, and the lengths merge, a
/// note's later length replacing its earlier one (each press sets them from
/// where the notes are). A note the later press left out keeps its earlier
/// length: a press only lists the notes it changes.
impl Add for NoteNudge {
    type Output = Self;

    fn add(self, next: Self) -> Self {
        let lengths = match (self.lengths, next.lengths) {
            (Some(mut merged), Some(later)) => {
                Arc::make_mut(&mut merged).extend(later.iter().map(|(&id, &length)| (id, length)));
                Some(merged)
            }
            (earlier, later) => later.or(earlier),
        };
        Self {
            ticks: self.ticks + next.ticks,
            semitones: self.semitones + next.semitones,
            lengths,
        }
    }
}

impl Clip {
    /// `nudge` cut to what still moves one of the notes in `event_ids` (their
    /// `NoteOn` ids) from where they are now: no further up than the lowest
    /// note can go, no further down than the highest. Time is unclamped, and
    /// lengths are already held to a tick ([`length_nudge`]). A run
    /// adds the presses up, so without this a press past a limit would be
    /// held in the run's total, and the presses back would do nothing until
    /// they had undone it.
    ///
    /// [`length_nudge`]: Self::length_nudge
    pub(crate) fn reachable_nudge(&self, event_ids: &[Uuid], nudge: NoteNudge) -> NoteNudge {
        let targets = self.note_on_indices(event_ids);
        let pitches = min_max(
            targets
                .iter()
                .filter_map(|&on_idx| self.events[on_idx].note_number().map(i32::from)),
        );
        NoteNudge {
            semitones: pitches.map_or(0, |(lowest, highest)| {
                nudge.semitones.clamp(-highest, 127 - lowest)
            }),
            ..nudge
        }
    }

    /// `←`/`→` on the notes in `event_ids` (`NoteOn` ids), `step_ticks`
    /// signed by direction (`archive/710-grid-density-and-snap.md` § Changes while
    /// building): `onto_grid`, the time shift that steps the earliest note's
    /// start to the next grid line of `step_ticks` that way (onto the line
    /// first when it sits off it, as the cursor steps), zero with no notes;
    /// else `step_ticks` itself, the fine nudge. The rest move with the
    /// earliest, so the notes keep their timing to each other.
    pub(crate) fn time_nudge(
        &self,
        event_ids: &[Uuid],
        step_ticks: i32,
        onto_grid: bool,
    ) -> NoteNudge {
        if !onto_grid {
            return NoteNudge::time(step_ticks);
        }
        let earliest = self
            .note_on_indices(event_ids)
            .into_iter()
            .map(|on_idx| self.events[on_idx].tick())
            .min();
        NoteNudge::time(earliest.map_or(0, |start| {
            step_to_grid(start, step_ticks.abs().max(1), step_ticks.signum()) - start
        }))
    }

    /// `⇧←`/`⇧→` on the notes in `event_ids` (`NoteOn` ids), `step_ticks`
    /// signed by direction: `onto_grid`, each note's end stepped to its own
    /// next grid line of `step_ticks` that way (onto the line first when it
    /// sits off it); else moved by `step_ticks`, the fine nudge. Held a tick
    /// after its start. Only the notes that change are set; nothing at all
    /// when none would.
    pub(crate) fn length_nudge(
        &self,
        event_ids: &[Uuid],
        step_ticks: i32,
        onto_grid: bool,
    ) -> NoteNudge {
        let pairing = self.pair_note_events();
        let grid = step_ticks.abs().max(1);
        let lengths: HashMap<Uuid, i32> = self
            .note_on_indices(event_ids)
            .into_iter()
            .filter_map(|on_idx| {
                let start = self.events[on_idx].tick();
                let end = pairing.note_end_tick(&self.events, on_idx);
                let stepped = if onto_grid {
                    step_to_grid(end, grid, step_ticks.signum())
                } else {
                    end + step_ticks
                }
                .max(start + 1);
                (stepped != end).then(|| (self.events[on_idx].id(), stepped - start))
            })
            .collect();
        if lengths.is_empty() {
            NoteNudge::default()
        } else {
            NoteNudge::lengths(lengths)
        }
    }

    /// Applies `nudge` to the notes in `event_ids` (their `NoteOn` ids;
    /// others are skipped): each moved by `ticks` (unclamped: a note may go
    /// below 0), transposed by `semitones` (clamped to 0–127 per note) and
    /// given its length from `lengths`, if it has one there. Then
    /// same-pitch overlaps with the nudged notes are resolved as a drag's
    /// are (see the module docs). Called on the notes as the run found them,
    /// so a note stepped through a same-pitch note trims it only where it
    /// stops. A run back where it began changes nothing.
    pub(crate) fn apply_note_nudge(&mut self, event_ids: &[Uuid], nudge: &NoteNudge) {
        let targets = self.note_on_indices(event_ids);
        if targets.is_empty() || *nudge == NoteNudge::default() {
            return;
        }
        let pairing = self.pair_note_events();
        for &on_idx in &targets {
            self.nudge_note_pair(on_idx, nudge.ticks, &pairing);
            self.transpose_note_pair(on_idx, nudge.semitones, &pairing);
            let length = nudge
                .lengths
                .as_ref()
                .and_then(|lengths| lengths.get(&self.events[on_idx].id()).copied());
            if let Some(length) = length {
                let start = self.events[on_idx].tick();
                let off_idx = pairing.on_to_off.get(&on_idx).copied();
                self.set_note_end(on_idx, off_idx, start + length.max(1));
            }
        }
        let spans = self.note_spans(&pairing);
        self.resolve_overlaps(spans, &targets);
    }

    /// A new note pair for [`insert_notes`](Self::insert_notes): `NoteOn` at
    /// `tick` and `NoteOff` `length` ticks later, at `pitch` and `velocity`,
    /// on channel 1 (playback re-channels to the track). The start is clamped
    /// into the window, the end to the window end, the length to at least one
    /// tick, the pitch to 0–127 and the velocity to 1–127. Returns
    /// `(note_on, note_off)`.
    pub(crate) fn new_note(
        &self,
        tick: i32,
        length: i32,
        pitch: i32,
        velocity: i32,
    ) -> (Event, Event) {
        let (window_start, window_end) = (self.region.start(), self.region.end());
        let start = tick.clamp(window_start, (window_end - 1).max(window_start));
        let pitch = pitch.clamp(0, 127) as u8;
        let velocity = velocity.clamp(1, 127) as u8;
        self.note_pair(start, length, vec![0x90, pitch, velocity])
    }

    /// A `NoteOn` with `midi_message` at `start` and its `NoteOff` `length`
    /// ticks later — the end stopped at the window end, the length at least
    /// one tick. The one rule [`new_note`](Self::new_note) and
    /// [`pasted_notes`](Self::pasted_notes) build their notes by.
    fn note_pair(&self, start: i32, length: i32, midi_message: Vec<u8>) -> (Event, Event) {
        let end = (start + length).min(self.region.end()).max(start + 1);
        let note_on = Event::new(start, end - start, midi_message);
        let note_off = Self::note_off_for(&note_on, end);
        (note_on, note_off)
    }

    /// Adds the notes `(note_on, note_off)`, resolving same-pitch overlaps
    /// with them.
    pub(crate) fn insert_notes(&mut self, notes: impl IntoIterator<Item = (Event, Event)>) {
        let pairing = self.pair_note_events();
        let mut spans = self.note_spans(&pairing);

        let targets: Vec<usize> = notes
            .into_iter()
            .map(|(note_on, note_off)| self.append_note(&mut spans, note_on, note_off))
            .collect();
        self.resolve_overlaps(spans, &targets);
    }

    /// Appends `note_on` and its `note_off` to the event list (unsorted) and
    /// their [`NoteSpan`] to `spans`, for a [`resolve_overlaps`] pass to
    /// follow. Returns the `NoteOn`'s index.
    ///
    /// [`resolve_overlaps`]: Self::resolve_overlaps
    fn append_note(&mut self, spans: &mut Vec<NoteSpan>, note_on: Event, note_off: Event) -> usize {
        let on_idx = self.events.len();
        spans.push(NoteSpan {
            on_idx,
            off_idx: Some(on_idx + 1),
            pitch: note_on.note_number().unwrap_or(0),
            start: note_on.tick(),
            end: note_off.tick(),
        });
        self.events_mut().extend([note_on, note_off]);
        on_idx
    }

    /// The selected notes for the note clipboard, earliest first, each placed
    /// relative to the earliest start — so a paste lands that note on the
    /// paste tick and the rest keep their spacing after it. Empty with
    /// nothing selected.
    pub(crate) fn copy_selected_notes(&self) -> Vec<CopiedNote> {
        let mut on_indices = self.note_on_indices(self.event_selection.ids());
        on_indices.sort_by_key(|&on_idx| (self.events[on_idx].tick(), on_idx));
        let Some(first_start) = on_indices.first().map(|&on_idx| self.events[on_idx].tick()) else {
            return Vec::new();
        };

        let pairing = self.pair_note_events();
        on_indices
            .into_iter()
            .map(|on_idx| {
                let note_on = &self.events[on_idx];
                CopiedNote {
                    offset: note_on.tick() - first_start,
                    length: pairing.note_end_tick(&self.events, on_idx) - note_on.tick(),
                    midi_message: note_on.midi_message().to_vec(),
                    muted: note_on.is_muted(),
                }
            })
            .collect()
    }

    /// `⌘+D` in the clip view: copies of the selected notes
    /// ([`note_copies`](Self::note_copies)) `shift` ticks later — the length
    /// of the time span a piano-roll marquee leaves, so the notes keep their
    /// place in it — or, with none, flush after the selection, the earliest
    /// copy at the latest selected end. Every copy is kept whole, past the
    /// window's end too (drawn dimmed, not played), as a ⌥-drag copy is.
    /// Empty with nothing selected.
    pub(crate) fn duplicated_notes(&self, shift: Option<i32>) -> Vec<(Event, Event)> {
        let mut copies = self.note_copies(self.event_selection.ids());
        let delta = shift.unwrap_or_else(|| {
            let first_start = copies.iter().map(|(on, _)| on.tick()).min();
            let last_end = copies.iter().map(|(_, off)| off.tick()).max();
            last_end
                .zip(first_start)
                .map_or(0, |(end, start)| end - start)
        });
        for (note_on, note_off) in &mut copies {
            note_on.set_tick(note_on.tick() + delta);
            note_off.set_tick(note_off.tick() + delta);
        }
        copies
    }

    /// New note pairs for [`insert_notes`](Self::insert_notes): `notes` with
    /// the first landing at event tick `tick`. Only notes that start inside
    /// the window are kept, and their ends stop at the window end — a paste
    /// never extends the clip or hides notes outside it. Fresh ids.
    pub(crate) fn pasted_notes(&self, tick: i32, notes: &[CopiedNote]) -> Vec<(Event, Event)> {
        let (window_start, window_end) = (self.region.start(), self.region.end());
        notes
            .iter()
            .filter_map(|note| {
                let start = tick + note.offset;
                if start < window_start || start >= window_end {
                    return None;
                }
                let (mut note_on, mut note_off) =
                    self.note_pair(start, note.length, note.midi_message.clone());
                note_on.set_muted(note.muted);
                note_off.set_muted(note.muted);
                Some((note_on, note_off))
            })
            .collect()
    }

    /// Copies of the notes in `event_ids` (their `NoteOn` ids; others are
    /// skipped) exactly where they are — start, end, pitch, velocity and
    /// mute — as `(note_on, note_off)` with fresh ids: what a ⌥-drag leaves
    /// behind ([`apply_note_drag`](Self::apply_note_drag),
    /// `archive/460-copy-drag.md` § Phase 2), and what
    /// [`duplicated_notes`](Self::duplicated_notes) moves on.
    pub(crate) fn note_copies(&self, event_ids: &[Uuid]) -> Vec<(Event, Event)> {
        let pairing = self.pair_note_events();
        self.note_on_indices(event_ids)
            .into_iter()
            .map(|on_idx| {
                let on = &self.events[on_idx];
                let end = pairing.note_end_tick(&self.events, on_idx);
                let mut note_on =
                    Event::new(on.tick(), end - on.tick(), on.midi_message().to_vec());
                let mut note_off = Self::note_off_for(&note_on, end);
                note_on.set_muted(on.is_muted());
                note_off.set_muted(on.is_muted());
                (note_on, note_off)
            })
            .collect()
    }

    /// Applies `drag` to the notes in `event_ids` (their `NoteOn` ids; others
    /// are skipped), placed by [`NoteDrag::dragged_spans`], adds
    /// `left_behind` (a ⌥ copy's [`note_copies`](Self::note_copies), taken
    /// before the drag; empty for a plain drag), then resolves same-pitch
    /// overlaps with the dragged notes. So where one lands on a copy, the
    /// copy is trimmed or replaced as any note it lands on is: the dragged
    /// note wins. The copies' overlaps with the other notes are left as the
    /// originals had them.
    pub(crate) fn apply_note_drag(
        &mut self,
        event_ids: &[Uuid],
        drag: NoteDrag,
        left_behind: &[(Event, Event)],
    ) {
        let targets = self.note_on_indices(event_ids);
        if targets.is_empty() {
            return;
        }

        let pairing = self.pair_note_events();
        let before: Vec<NoteBounds> = targets
            .iter()
            .map(|&on_idx| {
                let on = &self.events[on_idx];
                (
                    on.tick(),
                    pairing.note_end_tick(&self.events, on_idx),
                    on.note_number().unwrap_or(0),
                )
            })
            .collect();
        let after = drag.dragged_spans(&before);

        for ((&on_idx, &(start, end, pitch)), &(new_start, new_end, new_pitch)) in
            targets.iter().zip(&before).zip(&after)
        {
            match drag {
                NoteDrag::Move { .. } => {
                    self.nudge_note_pair(on_idx, new_start - start, &pairing);
                    if new_pitch != pitch {
                        let semitones = i32::from(new_pitch) - i32::from(pitch);
                        self.transpose_note_pair(on_idx, semitones, &pairing);
                    }
                }
                NoteDrag::ResizeStart { .. } => {
                    let note_on = &mut self.events_mut()[on_idx];
                    note_on.set_tick(new_start);
                    note_on.set_length(end - new_start);
                }
                NoteDrag::ResizeEnd { .. } => {
                    let off_idx = pairing.on_to_off.get(&on_idx).copied();
                    self.set_note_end(on_idx, off_idx, new_end);
                }
            }
        }

        let mut spans = self.note_spans(&pairing);
        for (note_on, note_off) in left_behind {
            self.append_note(&mut spans, note_on.clone(), note_off.clone());
        }
        self.resolve_overlaps(spans, &targets);
    }

    /// Every note in the list as a [`NoteSpan`], from a pairing taken before
    /// any tick moved (so the indices still match) but reading current ticks.
    fn note_spans(&self, pairing: &NotePairing) -> Vec<NoteSpan> {
        self.events
            .iter()
            .enumerate()
            .filter(|(_, event)| event.event_type() == Some(EventType::NoteOn))
            .map(|(on_idx, event)| NoteSpan {
                on_idx,
                off_idx: pairing.on_to_off.get(&on_idx).copied(),
                pitch: event.note_number().unwrap_or(0),
                start: event.tick(),
                end: pairing.note_end_tick(&self.events, on_idx),
            })
            .collect()
    }

    /// Trims or removes notes so no note in `targets` (`NoteOn` indices)
    /// overlaps another note of its pitch (see the module docs), then
    /// re-sorts via [`sort_events_by_tick`](Clip::sort_events_by_tick).
    fn resolve_overlaps(&mut self, spans: Vec<NoteSpan>, targets: &[usize]) {
        let targets: HashSet<usize> = targets.iter().copied().collect();
        let pitches: HashSet<u8> = spans
            .iter()
            .filter(|span| targets.contains(&span.on_idx))
            .map(|span| span.pitch)
            .collect();

        let mut removed: Vec<usize> = Vec::new();
        for pitch in pitches {
            let mut notes: Vec<NoteSpan> = spans
                .iter()
                .filter(|span| span.pitch == pitch)
                .copied()
                .collect();
            // On equal starts the edited note sorts last, so it is the one
            // kept below.
            notes.sort_by_key(|span| (span.start, targets.contains(&span.on_idx)));

            let mut kept: Option<NoteSpan> = None;
            for note in notes {
                let Some(earlier) = kept.as_mut() else {
                    kept = Some(note);
                    continue;
                };
                let involves_target =
                    targets.contains(&earlier.on_idx) || targets.contains(&note.on_idx);
                if involves_target && note.start < earlier.end {
                    if note.start == earlier.start {
                        removed.extend(
                            [Some(earlier.on_idx), earlier.off_idx]
                                .into_iter()
                                .flatten(),
                        );
                    } else {
                        earlier.end = note.start;
                        self.set_note_end(earlier.on_idx, earlier.off_idx, note.start);
                    }
                }
                if note.end > earlier.end || involves_target {
                    kept = Some(note);
                }
            }
        }

        removed.sort_unstable();
        for idx in removed.into_iter().rev() {
            self.events_mut().remove(idx);
        }
        self.sort_events_by_tick();
    }
}

/// The smallest and largest of `values`, `None` when empty.
pub(crate) fn min_max<T: Ord + Copy>(values: impl IntoIterator<Item = T>) -> Option<(T, T)> {
    values.into_iter().fold(None, |acc, value| {
        Some(acc.map_or((value, value), |(lo, hi)| (lo.min(value), hi.max(value))))
    })
}

/// Where a set of notes lies on the keyboard, for the piano roll to scroll
/// to them.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct PitchSpan {
    /// Lowest pitch.
    pub(crate) lo: u8,
    /// Highest pitch.
    pub(crate) hi: u8,
    /// Median pitch, always one of the notes' own: where to look when the
    /// whole span is too tall to show.
    pub(crate) median: u8,
}

impl PitchSpan {
    /// The span of `pitches`, `None` without any.
    pub(crate) fn of(pitches: impl IntoIterator<Item = u8>) -> Option<Self> {
        let mut pitches: Vec<u8> = pitches.into_iter().collect();
        pitches.sort_unstable();
        Some(Self {
            lo: *pitches.first()?,
            hi: *pitches.last()?,
            median: pitches[pitches.len() / 2],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pitch_span_has_a_played_note_as_its_median() {
        let span = PitchSpan::of([84, 36, 40]).unwrap();
        assert_eq!((span.lo, span.hi, span.median), (36, 84, 40));
        assert!([36, 84].contains(&PitchSpan::of([36, 84]).unwrap().median));
        assert_eq!(PitchSpan::of([]), None);
    }

    /// A clip with window `[0, 1920)` holding `notes` as `(start, end,
    /// pitch)`. Returns the clip and the `NoteOn` ids in `notes` order.
    fn clip_with(notes: &[(i32, i32, u8)]) -> (Clip, Vec<Uuid>) {
        let mut clip = Clip::new();
        clip.region_mut().set_region(Some(0), Some(1920));
        let mut ids = Vec::new();
        for &(start, end, pitch) in notes {
            let on = Event::new(start, end - start, vec![0x90, pitch, 100]);
            ids.push(on.id());
            clip.events_mut().push(on);
            clip.events_mut()
                .push(Event::new(end, 0, vec![0x80, pitch, 0]));
        }
        clip.sort_events_by_tick();
        (clip, ids)
    }

    /// Every note as `(start, end, pitch)`, read back through a fresh
    /// pairing (so a mismatched `NoteOff` shows up), sorted.
    fn notes(clip: &Clip) -> Vec<(i32, i32, u8)> {
        let pairing = clip.pair_note_events();
        assert!(pairing.orphan_note_offs.is_empty(), "orphan NoteOff");
        assert!(pairing.open_note_ons.is_empty(), "open NoteOn");
        let mut notes: Vec<_> = clip
            .note_spans(&pairing)
            .iter()
            .map(|span| (span.start, span.end, span.pitch))
            .collect();
        notes.sort_unstable();
        notes
    }

    #[test]
    fn a_nudge_moves_notes_in_time_pitch_and_length() {
        let (mut clip, ids) = clip_with(&[(120, 180, 60), (600, 700, 64)]);
        let origin = clip.clone();

        clip.apply_note_nudge(&ids[..1], &NoteNudge::time(20));
        assert_eq!(clip.checked_notes(), vec![(140, 200, 60), (600, 700, 64)]);

        let mut clip = origin.clone();
        let lengths = |length| NoteNudge::lengths([(ids[0], length)].into());
        clip.apply_note_nudge(&ids[..1], &(lengths(80) + lengths(0)));
        assert_eq!(
            clip.checked_notes(),
            vec![(120, 121, 60), (600, 700, 64)],
            "the later length wins, held to a tick"
        );

        let mut clip = origin;
        clip.apply_note_nudge(&ids, &(NoteNudge::pitch(3) + NoteNudge::time(-240)));
        assert_eq!(clip.checked_notes(), vec![(-120, -60, 63), (360, 460, 67)]);
    }

    /// A press past a limit is cut to what still moves a note, so a run's
    /// total never holds presses the notes couldn't follow.
    #[test]
    fn a_nudge_past_a_limit_is_cut_to_what_still_moves_a_note() {
        let (clip, ids) = clip_with(&[(0, 240, 126), (480, 500, 60)]);

        let up = clip.reachable_nudge(&ids, NoteNudge::pitch(12));
        assert_eq!(up, NoteNudge::pitch(12));
        let up = clip.reachable_nudge(&ids[..1], NoteNudge::pitch(12));
        assert_eq!(up, NoteNudge::pitch(1));
        let down = clip.reachable_nudge(&ids, NoteNudge::pitch(-200));
        assert_eq!(down, NoteNudge::pitch(-126));
        let earlier = clip.reachable_nudge(&ids, NoteNudge::time(-1000));
        assert_eq!(earlier, NoteNudge::time(-1000));
    }

    /// `←`/`→` step the earliest note's start onto the grid (to the line
    /// first when it sits off it) and move the rest with it, keeping their
    /// timing to each other (`archive/710-grid-density-and-snap.md`).
    #[test]
    fn a_grid_move_lands_the_earliest_start_on_the_grid() {
        // A 16th is 240 ticks. The first note is 30 late, the second 50.
        let (clip, ids) = clip_with(&[(270, 400, 60), (530, 600, 64)]);

        assert_eq!(clip.time_nudge(&ids, 240, true), NoteNudge::time(210));
        assert_eq!(clip.time_nudge(&ids, -240, true), NoteNudge::time(-30));
        assert_eq!(
            clip.time_nudge(&ids[1..], 240, true),
            NoteNudge::time(190),
            "the earliest selected note is the one that lands"
        );

        let (on_grid, ids) = clip_with(&[(240, 400, 60)]);
        assert_eq!(on_grid.time_nudge(&ids, 240, true), NoteNudge::time(240));
        assert_eq!(on_grid.time_nudge(&ids, -240, true), NoteNudge::time(-240));
        assert_eq!(on_grid.time_nudge(&[], 240, true), NoteNudge::time(0));
        // Off the grid it is the step itself, the fine nudge.
        assert_eq!(clip.time_nudge(&ids, -10, false), NoteNudge::time(-10));
    }

    /// `⇧←`/`⇧→` step each note's end to its own grid line, held a tick
    /// after its start; a note whose end wouldn't move is left out.
    #[test]
    fn a_grid_length_step_lands_each_end_on_the_grid() {
        let (mut clip, ids) = clip_with(&[(0, 200, 60), (100, 480, 64), (500, 510, 67)]);

        let longer = clip.length_nudge(&ids, 240, true);
        let mut lengthened = clip.clone();
        lengthened.apply_note_nudge(&ids, &longer);
        assert_eq!(
            lengthened.checked_notes(),
            vec![(0, 240, 60), (100, 720, 64), (500, 720, 67)]
        );

        let shorter = clip.length_nudge(&ids, -240, true);
        clip.apply_note_nudge(&ids, &shorter);
        assert_eq!(
            clip.checked_notes(),
            vec![(0, 1, 60), (100, 240, 64), (500, 501, 67)],
            "an end with no grid line after its start stops a tick in"
        );

        let (tiny, ids) = clip_with(&[(0, 1, 60)]);
        assert_eq!(
            tiny.length_nudge(&ids, -240, true),
            NoteNudge::default(),
            "nothing to shorten: no press"
        );
    }

    /// Off the grid (snap off, or `⌘` with it on) `⇧←`/`⇧→` move each end
    /// by the fine step, held a tick after its start.
    #[test]
    fn an_off_grid_length_step_moves_each_end_by_the_step() {
        let (mut clip, ids) = clip_with(&[(0, 205, 60), (100, 107, 64)]);
        let longer = clip.length_nudge(&ids, 10, false);
        clip.apply_note_nudge(&ids, &longer);
        assert_eq!(clip.checked_notes(), vec![(0, 215, 60), (100, 117, 64)]);

        let shorter = clip.length_nudge(&ids, -20, false);
        clip.apply_note_nudge(&ids, &shorter);
        assert_eq!(clip.checked_notes(), vec![(0, 195, 60), (100, 101, 64)]);
    }

    /// Regression: the run's lengths were replaced by each press's, and a
    /// press lists only the notes it changes, so a note already at its
    /// shortest got its old length back while the others shrank on.
    #[test]
    fn a_run_of_length_presses_keeps_the_notes_a_press_left_alone() {
        let (origin, ids) = clip_with(&[(0, 100, 60), (0, 480, 64)]);
        let mut clip = origin.clone();
        let first = clip.length_nudge(&ids, -240, true);
        clip.apply_note_nudge(&ids, &first);
        let second = clip.length_nudge(&ids, -240, true);

        let mut replayed = origin;
        replayed.apply_note_nudge(&ids, &(first + second));
        assert_eq!(replayed.checked_notes(), vec![(0, 1, 60), (0, 1, 64)]);
    }

    /// Regression: a note nudged onto the end of a same-pitch note used to
    /// sort its `NoteOn` ahead of that note's `NoteOff`, so pairing matched
    /// the off to the moved note and both lengths came out wrong.
    #[test]
    fn a_nudge_onto_a_same_pitch_note_end_keeps_both_notes_paired() {
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (480, 720, 60)]);

        clip.apply_note_nudge(&ids[..1], &NoteNudge::time(720));

        assert_eq!(clip.checked_notes(), vec![(480, 720, 60), (720, 960, 60)]);
    }

    /// Regression: a note stepped by `↓` through an overlapping note of the
    /// same pitch took that note's `NoteOff` with it, so the two traded
    /// ends (the piano roll drew the old lengths; playback and a merge held
    /// the other note on). Worked out from where the run began, the note
    /// trims the other only while it stops on its pitch.
    #[test]
    fn a_nudge_through_a_same_pitch_note_trims_it_only_where_it_stops() {
        let (origin, ids) = clip_with(&[(0, 400, 67), (300, 640, 70)]);

        let mut clip = origin.clone();
        clip.apply_note_nudge(&ids[1..], &NoteNudge::pitch(-3));
        assert_eq!(clip.checked_notes(), vec![(0, 300, 67), (300, 640, 67)]);

        let mut clip = origin;
        clip.apply_note_nudge(&ids[1..], &NoteNudge::pitch(-5));
        assert_eq!(clip.checked_notes(), vec![(0, 400, 67), (300, 640, 65)]);
    }

    /// A note grown or moved into a later note of its pitch ends where that
    /// one starts.
    #[test]
    fn a_nudge_into_a_same_pitch_note_trims_the_earlier_one() {
        let (origin, ids) = clip_with(&[(0, 240, 60), (480, 720, 60)]);

        let mut clip = origin.clone();
        clip.apply_note_nudge(&ids[..1], &NoteNudge::lengths([(ids[0], 720)].into()));
        assert_eq!(clip.checked_notes(), vec![(0, 480, 60), (480, 720, 60)]);

        let mut clip = origin;
        clip.apply_note_nudge(&ids[..1], &NoteNudge::time(360));
        assert_eq!(clip.checked_notes(), vec![(360, 480, 60), (480, 720, 60)]);
    }

    /// The length field of the `NoteOn` `id`.
    fn length_of(clip: &Clip, id: Uuid) -> i32 {
        let on = clip.events.iter().find(|e| e.id() == id).unwrap();
        on.end_tick() - on.tick()
    }

    #[test]
    fn insert_note_adds_a_paired_note() {
        let (mut clip, _) = clip_with(&[]);
        let (on, off) = clip.new_note(480, 480, 60, 100);
        clip.insert_notes([(on, off)]);
        assert_eq!(notes(&clip), vec![(480, 960, 60)]);
    }

    #[test]
    fn new_note_clamps_into_the_window_and_midi_ranges() {
        let (clip, _) = clip_with(&[]);
        let (on, off) = clip.new_note(1900, 480, 200, 0);
        assert_eq!((on.tick(), off.tick()), (1900, 1920));
        assert_eq!(on.note_number(), Some(127));
        assert_eq!(on.velocity(), Some(1));

        let (on, off) = clip.new_note(-50, 0, -3, 300);
        assert_eq!((on.tick(), off.tick()), (0, 1));
        assert_eq!(on.note_number(), Some(0));
        assert_eq!(on.velocity(), Some(127));
    }

    #[test]
    fn insert_note_trims_an_earlier_same_pitch_note() {
        let (mut clip, _) = clip_with(&[(0, 960, 60), (0, 960, 64)]);
        let (on, off) = clip.new_note(480, 480, 60, 100);
        clip.insert_notes([(on, off)]);
        assert_eq!(
            notes(&clip),
            vec![(0, 480, 60), (0, 960, 64), (480, 960, 60)]
        );
    }

    #[test]
    fn insert_note_is_trimmed_by_a_later_same_pitch_note() {
        let (mut clip, _) = clip_with(&[(480, 960, 60)]);
        let (on, off) = clip.new_note(0, 960, 60, 100);
        clip.insert_notes([(on, off)]);
        assert_eq!(notes(&clip), vec![(0, 480, 60), (480, 960, 60)]);
    }

    #[test]
    fn insert_note_replaces_a_same_pitch_note_with_the_same_start() {
        let (mut clip, _) = clip_with(&[(480, 500, 60)]);
        let (on, off) = clip.new_note(480, 480, 60, 100);
        let new_id = on.id();
        clip.insert_notes([(on, off)]);
        assert_eq!(notes(&clip), vec![(480, 960, 60)]);
        assert!(clip.events.iter().any(|e| e.id() == new_id));
    }

    #[test]
    fn copy_places_notes_relative_to_the_earliest_start() {
        let (mut clip, ids) = clip_with(&[(500, 600, 64), (0, 240, 60), (90, 960, 62)]);
        clip.restore_event_selection(&[ids[0], ids[2]]);
        let copied = clip.copy_selected_notes();
        let shape: Vec<_> = copied
            .iter()
            .map(|note| (note.offset, note.length, note.midi_message[1]))
            .collect();
        assert_eq!(shape, vec![(0, 870, 62), (410, 100, 64)]);
    }

    #[test]
    fn copy_with_nothing_selected_is_empty() {
        let (clip, _) = clip_with(&[(0, 240, 60)]);
        assert!(clip.copy_selected_notes().is_empty());
    }

    /// `notes` (as for [`clip_with`]) all selected and copied.
    fn copied(notes: &[(i32, i32, u8)]) -> Vec<CopiedNote> {
        let (mut source, ids) = clip_with(notes);
        source.restore_event_selection(&ids);
        source.copy_selected_notes()
    }

    #[test]
    fn paste_lands_the_earliest_note_on_the_tick_keeping_spacing() {
        let copied = copied(&[(10, 250, 60), (490, 730, 64), (970, 1210, 67)]);

        let (mut clip, _) = clip_with(&[]);
        let pasted = clip.pasted_notes(480, &copied);
        clip.insert_notes(pasted);
        assert_eq!(
            notes(&clip),
            vec![(480, 720, 60), (960, 1200, 64), (1440, 1680, 67)]
        );
    }

    #[test]
    fn paste_keeps_velocity_and_mute() {
        let (mut source, ids) = clip_with(&[(0, 240, 60)]);
        source.events_mut()[0].set_velocity(42);
        source.restore_event_selection(&ids);
        source.toggle_muted_for_selected_events();
        let copied = source.copy_selected_notes();

        let (clip, _) = clip_with(&[]);
        let pasted = clip.pasted_notes(960, &copied);
        let (on, off) = &pasted[0];
        assert_eq!(on.velocity(), Some(42));
        assert!(on.is_muted() && off.is_muted());
        assert_ne!(on.id(), source.events[0].id());
    }

    #[test]
    fn paste_drops_notes_past_the_window_and_trims_ends_at_it() {
        let copied = copied(&[(0, 480, 60), (480, 960, 62), (960, 1440, 64)]);

        let (mut clip, _) = clip_with(&[]);
        let pasted = clip.pasted_notes(1200, &copied);
        clip.insert_notes(pasted);
        assert_eq!(notes(&clip), vec![(1200, 1680, 60), (1680, 1920, 62)]);

        assert!(clip.pasted_notes(1920, &copied).is_empty());
    }

    #[test]
    fn paste_trims_or_replaces_same_pitch_notes_it_lands_on() {
        let copied = copied(&[(0, 480, 60), (480, 960, 62)]);

        let (mut clip, _) = clip_with(&[(0, 960, 60), (480, 600, 62)]);
        let pasted = clip.pasted_notes(0, &copied);
        clip.insert_notes(pasted);
        assert_eq!(notes(&clip), vec![(0, 480, 60), (480, 960, 62)]);
    }

    #[test]
    fn duplicate_lays_copies_flush_after_the_latest_selected_end() {
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (480, 960, 61), (1500, 1600, 62)]);
        clip.restore_event_selection(&ids[..2]);
        let duplicated = clip.duplicated_notes(None);
        assert!(duplicated.iter().all(|(on, _)| !ids.contains(&on.id())));
        clip.insert_notes(duplicated);
        assert_eq!(
            notes(&clip),
            vec![
                (0, 240, 60),
                (480, 960, 61),
                (960, 1200, 60),
                (1440, 1920, 61),
                (1500, 1600, 62),
            ]
        );
    }

    #[test]
    fn duplicate_by_a_span_length_moves_the_copies_that_far() {
        let (mut clip, ids) = clip_with(&[(240, 480, 60), (480, 960, 61), (1500, 1600, 62)]);
        clip.restore_event_selection(&ids[..2]);
        let duplicated = clip.duplicated_notes(Some(960));
        clip.insert_notes(duplicated);
        assert_eq!(
            notes(&clip),
            vec![
                (240, 480, 60),
                (480, 960, 61),
                (1200, 1440, 60),
                (1440, 1920, 61),
                (1500, 1600, 62),
            ]
        );
    }

    /// A copy past the window's end is kept whole, as a ⌥-drag copy is,
    /// rather than dropped or trimmed as a paste is.
    #[test]
    fn duplicate_keeps_copies_past_the_window_end_whole() {
        let (mut clip, ids) = clip_with(&[(960, 1440, 60), (1440, 1800, 62)]);
        clip.restore_event_selection(&ids);
        let duplicated = clip.duplicated_notes(None);
        clip.insert_notes(duplicated);
        assert_eq!(
            notes(&clip),
            vec![
                (960, 1440, 60),
                (1440, 1800, 62),
                (1800, 2280, 60),
                (2280, 2640, 62),
            ]
        );
    }

    #[test]
    fn duplicate_with_nothing_selected_is_empty() {
        let (clip, _) = clip_with(&[(0, 240, 60)]);
        assert!(clip.duplicated_notes(None).is_empty());
        assert!(clip.duplicated_notes(Some(960)).is_empty());
    }

    #[test]
    fn move_shifts_time_and_pitch_keeping_length() {
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (480, 720, 64)]);
        clip.apply_note_drag(
            &ids,
            NoteDrag::Move {
                delta_ticks: 240,
                delta_pitch: 2,
            },
            &[],
        );
        assert_eq!(notes(&clip), vec![(240, 480, 62), (720, 960, 66)]);
    }

    #[test]
    fn move_clamps_the_group_to_the_pitch_range_and_passes_the_window() {
        let (mut clip, ids) = clip_with(&[(240, 480, 120), (960, 1200, 60)]);
        clip.apply_note_drag(
            &ids,
            NoteDrag::Move {
                delta_ticks: -1000,
                delta_pitch: 20,
            },
            &[],
        );
        // Out past the window start, as an arrow key goes; the higher note
        // stops at 127.
        assert_eq!(notes(&clip), vec![(-760, -520, 127), (-40, 200, 67)]);
    }

    /// The window is no wall: a note goes out past either edge and back, as
    /// with the arrow keys (the recording of 2026-12-03 had the mouse stop at
    /// the edges while the arrows passed them).
    #[test]
    fn move_passes_either_window_edge_and_comes_back() {
        let (mut clip, ids) = clip_with(&[(1800, 1900, 60)]);
        let step = |clip: &mut Clip, delta_ticks| {
            clip.apply_note_drag(
                &ids,
                NoteDrag::Move {
                    delta_ticks,
                    delta_pitch: 0,
                },
                &[],
            );
        };
        step(&mut clip, 400);
        assert_eq!(notes(&clip), vec![(2200, 2300, 60)], "past the end");
        step(&mut clip, 200);
        assert_eq!(notes(&clip), vec![(2400, 2500, 60)], "further out");
        step(&mut clip, -2500);
        assert_eq!(notes(&clip), vec![(-100, 0, 60)], "past the start");
        step(&mut clip, 340);
        assert_eq!(notes(&clip), vec![(240, 340, 60)], "back in");
    }

    #[test]
    fn move_only_touches_the_targets() {
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (0, 240, 64)]);
        clip.apply_note_drag(
            &ids[..1],
            NoteDrag::Move {
                delta_ticks: 480,
                delta_pitch: 0,
            },
            &[],
        );
        assert_eq!(notes(&clip), vec![(0, 240, 64), (480, 720, 60)]);
    }

    #[test]
    fn move_across_a_same_pitch_note_keeps_every_note_paired() {
        // Moving the first note to start inside the second: the second (now
        // the earlier one) is trimmed to the moved note's start.
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (480, 960, 60)]);
        clip.apply_note_drag(
            &ids[..1],
            NoteDrag::Move {
                delta_ticks: 720,
                delta_pitch: 0,
            },
            &[],
        );
        assert_eq!(notes(&clip), vec![(480, 720, 60), (720, 960, 60)]);
        assert_eq!(length_of(&clip, ids[1]), 240);
    }

    #[test]
    fn move_onto_a_same_pitch_start_removes_the_other_note() {
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (480, 960, 60)]);
        clip.apply_note_drag(
            &ids[..1],
            NoteDrag::Move {
                delta_ticks: 480,
                delta_pitch: 0,
            },
            &[],
        );
        assert_eq!(notes(&clip), vec![(480, 720, 60)]);
        assert!(clip.events.iter().any(|e| e.id() == ids[0]));
    }

    #[test]
    fn move_leaves_overlaps_between_untouched_notes_alone() {
        let (mut clip, ids) = clip_with(&[(0, 960, 60), (480, 600, 60), (0, 240, 64)]);
        // The two pitch-60 notes overlap already; moving the pitch-64 one
        // must not touch them.
        let before = notes(&clip).len();
        clip.apply_note_drag(
            &ids[2..],
            NoteDrag::Move {
                delta_ticks: 240,
                delta_pitch: 0,
            },
            &[],
        );
        assert_eq!(notes(&clip).len(), before);
    }

    /// A ⌥-drag: the dragged notes move, keeping their ids, and fresh
    /// copies stay where they were.
    #[test]
    fn a_move_leaving_copies_keeps_the_notes_in_place_too() {
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (480, 720, 64)]);
        let copies = clip.note_copies(&ids);
        let copy_ids: Vec<Uuid> = copies.iter().map(|(on, _)| on.id()).collect();
        clip.apply_note_drag(
            &ids,
            NoteDrag::Move {
                delta_ticks: 960,
                delta_pitch: 2,
            },
            &copies,
        );
        assert_eq!(
            notes(&clip),
            vec![
                (0, 240, 60),
                (480, 720, 64),
                (960, 1200, 62),
                (1440, 1680, 66)
            ]
        );
        let tick_of = |id: Uuid| clip.events.iter().find(|e| e.id() == id).unwrap().tick();
        assert_eq!((tick_of(ids[0]), tick_of(ids[1])), (960, 1440));
        assert_eq!((tick_of(copy_ids[0]), tick_of(copy_ids[1])), (0, 480));
        assert!(copy_ids.iter().all(|id| !ids.contains(id)));
    }

    /// A copy dropped over part of its source wins there, as a move onto
    /// any same-pitch note does.
    #[test]
    fn a_move_leaving_a_copy_over_itself_trims_the_copy() {
        let (mut clip, ids) = clip_with(&[(0, 480, 60)]);
        let copies = clip.note_copies(&ids);
        let drag = NoteDrag::Move {
            delta_ticks: 240,
            delta_pitch: 0,
        };
        clip.apply_note_drag(&ids, drag, &copies);
        assert_eq!(notes(&clip), vec![(0, 240, 60), (240, 720, 60)]);
        assert_eq!(length_of(&clip, ids[0]), 480);
    }

    #[test]
    fn note_copies_keep_velocity_and_mute_with_fresh_ids() {
        let (mut clip, ids) = clip_with(&[(240, 720, 60)]);
        clip.restore_event_selection(&ids);
        clip.toggle_muted_for_selected_events();
        let copies = clip.note_copies(&ids);
        let [(on, off)] = copies.as_slice() else {
            panic!("one copy");
        };
        assert_ne!(on.id(), ids[0]);
        assert_eq!((on.tick(), off.tick()), (240, 720));
        assert_eq!(on.velocity(), Some(100));
        assert!(on.is_muted() && off.is_muted());
    }

    #[test]
    fn resize_end_grows_and_shrinks_keeping_a_tick() {
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (1800, 1900, 64)]);
        clip.apply_note_drag(&ids, NoteDrag::ResizeEnd { delta_ticks: 240 }, &[]);
        // The second grows past the window end.
        assert_eq!(notes(&clip), vec![(0, 480, 60), (1800, 2140, 64)]);
        assert_eq!(length_of(&clip, ids[0]), 480);

        clip.apply_note_drag(&ids, NoteDrag::ResizeEnd { delta_ticks: -1000 }, &[]);
        assert_eq!(notes(&clip), vec![(0, 1, 60), (1800, 1801, 64)]);
    }

    #[test]
    fn resize_end_into_a_later_same_pitch_note_stops_at_its_start() {
        let (mut clip, ids) = clip_with(&[(0, 240, 60), (480, 720, 60)]);
        clip.apply_note_drag(&ids[..1], NoteDrag::ResizeEnd { delta_ticks: 600 }, &[]);
        assert_eq!(notes(&clip), vec![(0, 480, 60), (480, 720, 60)]);
    }

    #[test]
    fn resize_start_keeps_the_end_and_a_tick() {
        let (mut clip, ids) = clip_with(&[(240, 480, 60)]);
        clip.apply_note_drag(&ids, NoteDrag::ResizeStart { delta_ticks: -120 }, &[]);
        assert_eq!(notes(&clip), vec![(120, 480, 60)]);
        assert_eq!(length_of(&clip, ids[0]), 360);

        // Past the window start.
        clip.apply_note_drag(&ids, NoteDrag::ResizeStart { delta_ticks: -1000 }, &[]);
        assert_eq!(notes(&clip), vec![(-880, 480, 60)]);

        // Never past its end: a tick long at least.
        clip.apply_note_drag(&ids, NoteDrag::ResizeStart { delta_ticks: 2000 }, &[]);
        assert_eq!(notes(&clip), vec![(479, 480, 60)]);
    }

    #[test]
    fn resize_start_over_an_earlier_same_pitch_note_trims_it() {
        let (mut clip, ids) = clip_with(&[(0, 480, 60), (480, 720, 60)]);
        clip.apply_note_drag(&ids[1..], NoteDrag::ResizeStart { delta_ticks: -240 }, &[]);
        assert_eq!(notes(&clip), vec![(0, 240, 60), (240, 720, 60)]);
    }

    /// The preview rule is the commit rule: `dragged_spans` predicts exactly
    /// where `apply_note_drag` puts the notes, clamps included.
    #[test]
    fn dragged_spans_match_what_apply_note_drag_commits() {
        let spans = [(240, 480, 120), (1800, 1900, 60)];
        for drag in [
            NoteDrag::Move {
                delta_ticks: -1000,
                delta_pitch: 20,
            },
            NoteDrag::ResizeStart { delta_ticks: -500 },
            NoteDrag::ResizeEnd { delta_ticks: 240 },
        ] {
            let (mut clip, ids) = clip_with(&spans);
            clip.apply_note_drag(&ids, drag, &[]);
            let mut predicted = drag.dragged_spans(&spans);
            predicted.sort_unstable();
            assert_eq!(notes(&clip), predicted, "{drag:?}");
        }
    }

    #[test]
    fn with_deltas_keeps_the_kind_of_drag() {
        let moved = NoteDrag::Move {
            delta_ticks: 0,
            delta_pitch: 0,
        };
        assert_eq!(
            moved.with_deltas(240, 2),
            NoteDrag::Move {
                delta_ticks: 240,
                delta_pitch: 2,
            }
        );
        assert_eq!(
            NoteDrag::ResizeEnd { delta_ticks: 0 }.with_deltas(-240, 5),
            NoteDrag::ResizeEnd { delta_ticks: -240 }
        );
    }

    #[test]
    fn note_drag_is_noop_only_with_every_delta_zero() {
        let still = NoteDrag::Move {
            delta_ticks: 0,
            delta_pitch: 0,
        };
        let pitch_only = NoteDrag::Move {
            delta_ticks: 0,
            delta_pitch: 1,
        };
        assert!(still.is_noop());
        assert!(!pitch_only.is_noop());
        assert!(NoteDrag::ResizeEnd { delta_ticks: 0 }.is_noop());
        assert!(!NoteDrag::ResizeStart { delta_ticks: -1 }.is_noop());
    }

    #[test]
    fn unknown_ids_are_a_no_op() {
        let (mut clip, _) = clip_with(&[(0, 240, 60)]);
        clip.apply_note_drag(
            &[Uuid::new_v4()],
            NoteDrag::Move {
                delta_ticks: 240,
                delta_pitch: 0,
            },
            &[],
        );
        assert_eq!(notes(&clip), vec![(0, 240, 60)]);
    }
}
