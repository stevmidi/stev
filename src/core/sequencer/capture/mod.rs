//! Committing the live capture buffer into clips.
//!
//! Every incoming note is fed into `capture_clip` (a rolling buffer) as it
//! arrives. `build_committed_capture` freezes a slice of it into a new
//! clip at the cursor (placed on the track — undoably — by `CommitClipEdit`);
//! `build_running_capture_insert` picks the slice `InsertCaptureEdit` inserts
//! into an existing clip, from either pane. The
//! window that gets frozen is derived from the loop region, or from the
//! arranger marquee when one frames a new clip — see
//! `100-running-capture.md` for the invariants and `archive/470-marquee-capture.md`.
//!
//! ## Module split
//!
//! - `mod.rs` — the capture buffer's input, the running `/` (commit and
//!   insert), and the types a take is handed on in (`CaptureInsert`,
//!   `CaptureTake`, `TakePlace`).
//! - `stopped_capture.rs` — the stopped `/`: framing a take by phrase
//!   detection into a new clip (`040-phrase-detection.md`,
//!   `220-capture-without-pending-view.md`).
//! - `take_framing.rs` — the take session the stopped `/` into a clip opens:
//!   framing the notes to insert, heard in place (`archive/290-framing-a-take.md`).
//! - `passes.rs` — the pass grid of a looping take, and one pass framed
//!   into a new clip (the running `/`, and `,`/`.` after it,
//!   `archive/540-earlier-pass.md`).
//! - `ride.rs` — the knob moves of a take, kept beside the buffer and landed
//!   on the track (`730-track-automation.md`).
//! - `window.rs` — the pure `calculate_*` helpers that derive bar-aligned
//!   capture / phrase windows (`100-running-capture.md`, `040-phrase-detection.md`).
//! - `phrase_tokens.rs` — phrase-token detection: where the last phrase starts.
//! - `capture_fixture.rs` (debug builds) — real takes kept as test data for
//!   the phrase-start detection (`fixtures/captures/`).

#[cfg(debug_assertions)]
mod capture_fixture;
mod passes;
mod phrase_tokens;
mod ride;
mod stopped_capture;
pub(super) mod take_framing;
mod window;

use std::time::Instant;

use uuid::Uuid;

use crate::{
    core::{
        agent::span_label,
        config,
        input_event::CaptureFrame,
        midi::message::{is_lane_octave_button, midi3, parse_controller},
        time::{self, Meter},
    },
    models::{
        clip::Clip,
        event::{Event, EventType},
        track::{Track, TrackOutput},
    },
};

use super::Sequencer;

pub(crate) use passes::{InsertGrid, PassFraming, PassGrid, RidePasses};
pub(super) use ride::Ride;
pub(crate) use ride::TakenRide;

/// A take's notes ready to insert into an existing clip — what
/// [`Sequencer::build_running_capture_insert`] and a take session's Enter
/// ([`Sequencer::finish_take_framing`]) hand `InsertCaptureEdit`.
pub(crate) struct CaptureInsert {
    /// Track the target clip is on.
    pub(crate) track_idx: usize,
    /// The clip the take goes into.
    pub(crate) clip_id: Uuid,
    /// The notes and wheel moves, already in the clip's event ticks.
    pub(crate) events: Vec<Event>,
    /// Where the take's wheel span ends, in the clip's event ticks: the
    /// wheels it moves latch to here, and the clip's old curve resumes
    /// ([`Clip::land_take`], which keeps it inside the clip's window).
    pub(crate) wheel_end: i32,
}

/// The capture buffer framed as `/` would frame it now
/// ([`Sequencer::capture_take`]), for the agent's `get_capture`.
pub(crate) struct CaptureTake {
    /// The take: its window is what `/` would keep, laid at tick 0, so
    /// [`Clip::played_events`] gives its notes in ticks from the take's start.
    pub(crate) clip: Clip,
    /// Where the take's start sits in the project.
    pub(crate) place: TakePlace,
    /// When the last note-on was captured, if it came in live.
    pub(crate) last_note_at: Option<Instant>,
}

/// Where a [`CaptureTake`] starts in the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TakePlace {
    /// Played looping: the take is the loop's last pass, starting at the
    /// loop region's start.
    LoopPass,
    /// Played running but not looping: the take starts on the bar line at
    /// this project tick.
    Linear(i32),
    /// Played stopped: no place in the project yet. The take starts where
    /// phrase detection puts the phrase.
    Stopped,
}

/// Why a marquee-framed `/` was refused
/// ([`Sequencer::capture_framing`], `archive/470-marquee-capture.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarqueeRefusal {
    /// Running and looping, the marquee isn't inside the loop region, so it
    /// can't line up with a pass (decision 3). Both spans ride along so the
    /// footer can name them: a marquee left over from earlier, or one a few
    /// ticks past the loop, is otherwise hard to spot.
    OutsideLoop {
        /// The marquee's `[start, end)`.
        marquee: (i32, i32),
        /// The loop region's `[start, end)`.
        region: (i32, i32),
    },
    /// The clip would overlap a clip on the selected track (decision 8).
    OverlapsClip,
    /// Running into the lead clip, the marquee misses the clip, so the
    /// punch-in has nowhere to land (decision 9).
    OutsideClip,
    /// The take is knob moves alone, none of them inside the marquee
    /// (`730-track-automation.md` decision 14).
    NoKnobTurned,
}

impl MarqueeRefusal {
    /// The footer line saying why nothing was captured, spans named in
    /// `meter`'s bars as the ruler counts them.
    pub(crate) fn message(self, meter: Meter) -> String {
        match self {
            Self::OutsideLoop { marquee, region } => format!(
                "While looping, the marquee ({}) must be inside the loop ({})",
                span_label(marquee.0, marquee.1, meter),
                span_label(region.0, region.1, meter),
            ),
            Self::OverlapsClip => "The marquee overlaps a clip".to_owned(),
            Self::OutsideClip => "The marquee is outside the clip".to_owned(),
            Self::NoKnobTurned => "No knob was turned inside the marquee".to_owned(),
        }
    }
}

/// What frames a `/` ([`Sequencer::capture_framing`], `archive/470-marquee-capture.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureFraming {
    /// Nothing: the loop frames a new clip, a running insert lands the
    /// whole pass, a stopped one opens the take session.
    Unframed,
    /// A new clip framed by the arranger marquee `[start, end)` (decisions
    /// 3–4).
    NewClip((i32, i32)),
    /// A running insert punched in over `span`, arrangement ticks inside the
    /// lead clip (decisions 9 and 11).
    PunchIn {
        /// The span that lands.
        span: (i32, i32),
        /// The marquee uncut, which limits the knob moves
        /// (`730-track-automation.md` decision 14).
        marquee: (i32, i32),
        /// The arrangement tick the footer counts bars from, as the
        /// framing pane's ruler does.
        ruler_origin: i32,
    },
    /// Running with a lead clip, the marquee misses the clip but the take is
    /// knob moves alone, which land on the track inside it.
    KnobMoves {
        /// The marquee, in arrangement ticks.
        marquee: (i32, i32),
    },
}

impl CaptureFraming {
    /// The marquee a new clip is framed by.
    pub(crate) fn new_clip(self) -> Option<(i32, i32)> {
        match self {
            Self::NewClip(span) => Some(span),
            _ => None,
        }
    }

    /// The span a running insert punches in over.
    pub(crate) fn punch_in(self) -> Option<(i32, i32)> {
        match self {
            Self::PunchIn { span, .. } => Some(span),
            _ => None,
        }
    }

    /// The marquee itself, in arrangement ticks, whatever it frames: the
    /// span knob moves land inside (`730-track-automation.md` decision 14).
    pub(crate) fn marquee(self) -> Option<(i32, i32)> {
        match self {
            Self::Unframed => None,
            Self::NewClip(marquee)
            | Self::PunchIn { marquee, .. }
            | Self::KnobMoves { marquee } => Some(marquee),
        }
    }
}

/// Whether `capture` is a take a running insert lands: a note, or wheel moves
/// alone (`archive/370-wheel-capture.md` § Decisions 3). A new clip needs a note.
fn insert_lands(capture: &Clip) -> bool {
    capture.has_notes() || capture.has_controller_moves()
}

impl Sequencer {
    /// Builds the clip a running-capture commit would place — the pure half of
    /// the commit, returning `(track index, positioned clip, pass grid)` without touching
    /// the track or the capture buffer. `None` when the capture holds no note or
    /// the clip wouldn't fit before the next clip on the track, so a no-op
    /// commit never enters the undo record. [`CommitClipEdit`] does the add
    /// and clears the buffer.
    ///
    /// `marquee` is the arranger marquee's tick span `[start, end)`, when it
    /// frames the capture (`archive/470-marquee-capture.md` decision 3): the take is
    /// kept exactly as without it, but the region is the marquee's span —
    /// its phases of the last pass when looping, its stretch of arrangement
    /// time when linear — placed at its start, never clamped to the room
    /// there. The `/` asks [`capture_framing`](Self::capture_framing)
    /// first, which says why a marquee can't frame one.
    ///
    /// The pass grid is the one the clip was framed on, when `,`/`.` can
    /// step it through the earlier passes: while looping, with a marquee or
    /// without (`archive/540-earlier-pass.md` decision 9).
    ///
    /// [`CommitClipEdit`]: crate::core::sequencer::edit::CommitClipEdit
    pub(crate) fn build_committed_capture(
        &self,
        marquee: Option<(i32, i32)>,
    ) -> Option<(usize, Clip, Option<PassGrid>)> {
        if !self.capture_clip.has_notes() {
            return None;
        }

        let track_idx = self.selected_track_index()?;
        let track = self.tracks.get(track_idx)?;

        // Where the clip goes and how long its region is.
        let (start_tick, region_length) = match marquee {
            Some((start, end)) => (start, end - start),
            None => {
                let cursor_tick = self.cursor_tick();
                (cursor_tick, self.cursor_region_length(cursor_tick, track))
            }
        };

        let anchor_tick = self.capture_anchor_tick(start_tick);
        let mut clip = self.normalize_running_capture(anchor_tick, region_length)?;
        clip.detect_and_store_swing();

        clip.set_start_tick(start_tick);
        let grid = self.pass_grid(anchor_tick, region_length);

        // A gap under the minimum clip length: the floor above made the clip wider than
        // the space, and `Track::add_clip` would refuse it.
        track.fits(&clip).then_some((track_idx, clip, grid))
    }

    /// The pass grid a new clip `region_length` long from `anchor_tick` is
    /// framed on while looping; `None` for a linear take, which has no
    /// passes.
    fn pass_grid(&self, anchor_tick: i32, region_length: i32) -> Option<PassGrid> {
        self.playback_is_looping().then(|| {
            PassGrid::new(
                self.region_start(),
                self.capture_loop_length(),
                anchor_tick,
                region_length,
            )
        })
    }

    /// The region (playable) length of a running commit at the cursor, with
    /// no marquee — the clip itself keeps the whole last pass, see
    /// `normalize_running_capture`.
    ///   Playback wrapping: the remainder of the current loop cycle from
    ///   where the cursor sits — cursor at the loop start gives a full
    ///   cycle, cursor a bar in gives one bar less.
    ///   Linear (loop off, or a start after the region end that never
    ///   wraps): the content played, last note-on rounded up to the next
    ///   bar.
    /// Either way clamped to the room before the next clip on `track` and
    /// floored to `min_clip_length_ticks` — a beat, the shortest a clip can
    /// be (a collapsed loop region can be zero-width). See
    /// `100-running-capture.md`.
    fn cursor_region_length(&self, cursor_tick: i32, track: &Track) -> i32 {
        // The committed clip must not overlap the next clip on the track.
        let available = track
            .next_clip_start_after(cursor_tick)
            .map(|next_start| next_start - cursor_tick)
            .unwrap_or(i32::MAX);
        let length = if self.playback_is_looping() {
            let loop_len = self.capture_loop_length();
            let phase = (cursor_tick - self.region_start()).rem_euclid(loop_len);
            loop_len - phase
        } else {
            self.linear_content_length(self.capture_anchor_tick(cursor_tick))
        };
        length.min(available).max(time::min_clip_length_ticks())
    }

    /// What the view's `frame` does to a `/` now, or why it is refused
    /// (`archive/470-marquee-capture.md`):
    ///
    /// - Without a lead clip, the arranger's marquee with a tick range frames
    ///   a new clip ([`new_clip_refusal`](Self::new_clip_refusal)).
    /// - Running into the lead clip, the marquee or the clip view's span
    ///   (mapped from the clip's event ticks) punches in over its cut to the
    ///   clip, refused when it misses the clip (decisions 9 and 11), unless
    ///   the take is knob moves alone, which need no clip. Its
    ///   `ruler_origin` is where the footer counts bars from: 0 for the
    ///   arranger, the bar line at or before the clip's window start for the
    ///   clip view, as that view's ruler counts.
    /// - Anything else is unframed: a track-only marquee, a stopped `/` into
    ///   the lead clip (the take session has its own band).
    ///
    /// Never refused on a buffer that would commit nothing anyway.
    pub(crate) fn capture_framing(
        &self,
        frame: Option<CaptureFrame>,
    ) -> Result<CaptureFraming, MarqueeRefusal> {
        let marquee = |frame| match frame {
            Some(CaptureFrame::Marquee(rect)) if rect.has_tick_range() => {
                Some((rect.start, rect.end))
            }
            _ => None,
        };
        let Some(clip) = self.selected_clip() else {
            return match marquee(frame) {
                Some(span) => self
                    .new_clip_refusal(span)
                    .map_or(Ok(CaptureFraming::NewClip(span)), Err),
                None => Ok(CaptureFraming::Unframed),
            };
        };
        if !self.is_running() {
            return Ok(CaptureFraming::Unframed);
        }
        let (span, ruler_origin) = match (frame, marquee(frame)) {
            (_, Some(span)) => (span, 0),
            (Some(CaptureFrame::ClipSpan((start, end))), None) => {
                // The view's `⌘L` maps the same span the same way, cut to the
                // window first (`clip_span_in_arrangement`, `view/display/pane.rs`).
                let window_start = clip.region().start();
                let offset = clip.start_tick() - window_start;
                let ruler_origin = offset + self.meter().bar_line_at_or_before(window_start);
                ((start + offset, end + offset), ruler_origin)
            }
            _ => return Ok(CaptureFraming::Unframed),
        };
        let start = span.0.max(clip.start_tick());
        let end = span.1.min(clip.end_tick());
        if start < end {
            Ok(CaptureFraming::PunchIn {
                span: (start, end),
                marquee: span,
                ruler_origin,
            })
        } else if !self.capture_clip.has_notes() && !self.taken_ride().is_empty() {
            Ok(CaptureFraming::KnobMoves { marquee: span })
        } else if insert_lands(&self.capture_clip) {
            Err(MarqueeRefusal::OutsideClip)
        } else {
            Ok(CaptureFraming::Unframed)
        }
    }

    /// Why a new clip framed by the marquee span `[start, end)` can't go
    /// ahead, or `None` when it can: running and looping, the marquee must
    /// lie inside the loop region to line up with a pass (decision 3); and
    /// the clip it frames must not overlap a clip on the selected track,
    /// since a length the user chose is never quietly shortened (decision
    /// 8). `None` on a buffer without a note, which commits nothing anyway.
    fn new_clip_refusal(&self, marquee: (i32, i32)) -> Option<MarqueeRefusal> {
        if !self.capture_clip.has_notes() {
            return None;
        }
        let (start, end) = marquee;
        if self.is_running()
            && self.playback_is_looping()
            && (start < self.region_start() || end > self.region_end())
        {
            return Some(MarqueeRefusal::OutsideLoop {
                marquee,
                region: (self.region_start(), self.region_end()),
            });
        }
        let track = self.tracks.get(self.selected_track_index()?)?;
        (!track.find_clip_ids_in(start, end).is_empty()).then_some(MarqueeRefusal::OverlapsClip)
    }

    /// Routes one live-input message into the capture buffer at `tick`, the
    /// `clock_tick` it landed on — its arrangement *position*. Returns
    /// whether a note-on kicked the selected track's meter
    /// ([`kick_live_meter`](Self::kick_live_meter)).
    /// The performance lane's octave buttons are never taken: one sent while
    /// the lane was armed can arrive after it was left
    /// (`570-lane-octave-buttons.md` § 3).
    pub(crate) fn handle_midi_input(&mut self, message: &[u8], tick: i32) -> bool {
        if is_lane_octave_button(message) {
            return false;
        }
        // A wheel or a knob the player moves: the armed track's synth is now
        // where the player put it, not where a clip did.
        if let Some(track) = self.selected_track_mut() {
            track.hand_controller_to_player(message);
        }

        self.mark_capture_clock(tick);
        self.mark_ride_clock(tick);
        if is_note_on(message) {
            self.capture_last_note_at = Some(Instant::now());
        }
        if let Some((controller, value)) = parse_controller(message)
            && let Some(i) = controller.resting_index()
        {
            self.live_resting[i] = (Some(value) != controller.rest()).then(|| midi3(message));
        }

        self.add_midi_event_to_capture(message, tick);
        self.kick_live_meter(message)
    }

    /// Records the release of a note the capture buffer still holds open,
    /// arriving while the performance lane is armed and takes the keyboard.
    /// Without it a key pressed on a track and let go on the lane would
    /// count as held at the next stopped `/`, and stretch over all played
    /// since. Everything else the lane is sent stays out of the buffer.
    pub(crate) fn record_release_while_armed(&mut self, message: &[u8], tick: i32) {
        let event = Event::from_midi(message);
        if event.event_type() != Some(EventType::NoteOff) {
            return;
        }
        let is_held = self
            .capture_clip
            .events()
            .iter()
            .rev()
            .filter(|earlier| earlier.is_note_edge())
            .find(|earlier| earlier.note_number() == event.note_number())
            .is_some_and(|last| last.event_type() == Some(EventType::NoteOn));
        if is_held {
            self.handle_midi_input(message, tick);
        }
    }

    /// Input of any kind reached the capture buffer at `tick`, its
    /// `clock_tick`.
    pub(super) fn mark_capture_clock(&mut self, tick: i32) {
        // Remember how far the capture clock's numbering sits from playback's,
        // so a commit can move the cursor into it (`capture_anchor_tick`). The
        // clock only matches playback's *phase* — it may be whole loops ahead —
        // and the sequencer doesn't hold `clock_tick`, so this input, stamped
        // with the clock's position, is the one place both are in hand at
        // once. Without it a take outside the loop (a linear take, windowed
        // from the anchor itself) commits nothing. Any message while running,
        // but never stopped: playback is parked at the cursor while the clock
        // keeps counting in, so the difference would not be whole loops.
        if self.is_running() {
            self.capture_clock_offset = Some(tick - self.playback_tick());
            if let Some(start_tick) = self.capture_held_start.take() {
                self.place_held_notes(tick, start_tick);
            }
        } else if self.capture_held_start.take().is_some() {
            // Input while stopped after a take that never got any: the held
            // notes, the buffer's only events, have no clock tick to land on
            // and were released anyway.
            self.capture_clip = Clip::new();
        }
    }

    /// Starts the capture of a running take from `start_tick`, where playback
    /// starts: empties the buffer, keeping what the player holds into the
    /// take — a chord pressed before the transport started would otherwise
    /// lose its note-ons and commit nothing. Each wheel off its rest lands
    /// on `start_tick`, then the notes still down: the first-pressed on
    /// `start_tick`, each other one after it by the gap it was pressed with,
    /// at most [`HELD_NOTE_SPREAD_TICKS`](config::HELD_NOTE_SPREAD_TICKS).
    /// Each note keeps its real release, which arrives once playing. They are
    /// in cursor ticks until the take's first input while running
    /// ([`place_held_notes`](Self::place_held_notes)). See
    /// `100-running-capture.md` § Notes held into a take.
    pub(crate) fn begin_running_take(&mut self, start_tick: i32) {
        // Playback starts again from somewhere else: a jump or a stop left
        // waiting for the beat (`610-launch-quantize.md` decision 5) is over.
        self.performance_lane_mut().cancel_waiting();
        let held = self.capture_clip.open_note_ons();
        let first_on = held.iter().map(Event::tick).min().unwrap_or(0);

        self.reset_capture();
        for wheel in self.live_resting.into_iter().flatten() {
            self.capture_clip
                .add_event(Event::from_midi_with_tick(&wheel, start_tick));
        }
        for mut note in held {
            let spread = (note.tick() - first_on).clamp(0, config::HELD_NOTE_SPREAD_TICKS);
            note.set_tick(start_tick + spread);
            note.set_length(0);
            self.capture_clip.add_event(note);
        }
        self.capture_held_start = (!self.capture_clip.events().is_empty()).then_some(start_tick);
        self.ticks_into_take = 0;
        self.ride.restart(start_tick);
    }

    /// On the take's first input while running, stamped `tick`: moves what
    /// [`begin_running_take`](Self::begin_running_take) carried from
    /// `start_tick` — the buffer's only events — into the clock's numbering.
    /// The clock stood [`ticks_into_take`](Self::ticks_into_take) earlier at
    /// the start, so the shift is exact however often the loop has wrapped
    /// since — the latest `capture_clock_offset` grows a loop with every
    /// wrap. Rounded to whole loops, dropping input latency, as
    /// [`capture_clock_shift`](Self::capture_clock_shift) does.
    fn place_held_notes(&mut self, tick: i32, start_tick: i32) {
        let clock_at_start = tick - self.ticks_into_take;
        let shift = time::snap_to_grid(clock_at_start - start_tick, self.capture_loop_length());
        let held = std::mem::replace(&mut self.capture_clip, Clip::new());
        for event in held.events() {
            let mut event = event.clone();
            event.set_tick(event.tick() + shift);
            self.capture_clip.add_event(event);
        }
    }

    /// Kicks the selected track's meter for a live note-on, as `tick` does for
    /// its clips: the keyboard plays the selected track. Not on a plugin track
    /// during an audio export, where the keyboard reaches no plugin
    /// (`130-plugin-host.md` § Audio export). Returns whether it kicked one,
    /// so [`handle_midi_input`](Self::handle_midi_input)'s
    /// caller can wake a stopped UI.
    fn kick_live_meter(&self, message: &[u8]) -> bool {
        if !is_note_on(message) {
            return false;
        }
        let Some(track) = self.selected_track() else {
            return false;
        };
        if self.audio_export.is_some() && matches!(track.output(), TrackOutput::Instrument(_)) {
            return false;
        }
        self.track_mix
            .mark_note_on(track.slot(), time::monotonic_nanos(), message[2]);
        true
    }

    /// The note pairs of `capture` (a crop, rebased to 0) whose onsets fall
    /// in `[0, keep_end_tick)` and the wheel moves inside it, shifted by
    /// `event_offset_ticks`: what a capture insert lands in its target clip
    /// (`InsertCaptureEdit`).
    pub(super) fn capture_events_to_insert(
        capture: &Clip,
        event_offset_ticks: i32,
        keep_end_tick: i32,
    ) -> Vec<Event> {
        let mut events = capture.cloned_events_in_range(0, keep_end_tick);
        for event in &mut events {
            event.set_tick(event.tick() + event_offset_ticks);
        }
        events
    }

    /// The running `/` with a lead clip: the notes and wheel moves the live
    /// capture lands in the selected clip, from the arranger or the clip view alike, since
    /// the clip view doesn't loop the transport on its clip
    /// (`archive/210-docked-clip-panel.md`). The pure half of the insert;
    /// [`InsertCaptureEdit`] adds the notes and clears the buffer. `None` on a
    /// buffer with neither notes nor wheel moves, or nothing that lands in
    /// the clip, so a no-op insert never enters the undo record. A take of
    /// wheel moves alone lands too, framed by the pass holding its last move
    /// (`archive/370-wheel-capture.md` § Decisions 3–4).
    ///
    /// An overdub: everything lands where it was heard, wherever the cursors
    /// are. Anchored on the first arrangement tick of the clip that playback
    /// goes through ([`overdub_anchor`](Self::overdub_anchor)): the clip's
    /// start, or the loop's start when the loop starts inside the clip. The
    /// clip cursor plays no part — anchoring on it dropped everything played
    /// at a phase before it, so a cursor left near the clip's end lost the
    /// whole take (removed 2026-10-31, `100-running-capture.md` § Anchor
    /// contract). The window is pinned at the anchor's phase in the arranger
    /// loop, in the pass holding the take's last note-on (or last controller
    /// move), so a note lands at the region phase it was played at.
    ///
    /// After the crop window is computed and rebased to 0, a `clip_offset` of
    /// `anchor - clip.start_tick()` converts from anchor-relative ticks into
    /// clip-local ticks (0-based from `clip.start_tick()`). Notes the shift
    /// would push past `clip.region_length()` — past the clip's span inside a
    /// longer loop — are discarded, never shifted into the clip.
    ///
    /// The wheels latch to the end of the loop pass the window starts in,
    /// not the window's: a one-bar loop over a four-bar clip hands back to
    /// the clip's own curve at the loop's end, and a wheel move after it
    /// belongs to another pass (`archive/370-wheel-capture.md`). Not looping, they
    /// latch to the window's end. Either way never past the clip's end.
    ///
    /// `ride` is the knob moves of the same take: without a note, the pass is
    /// the one holding the last move of either (`730-track-automation.md`).
    ///
    /// `punch_in` is a span of arrangement ticks inside the clip
    /// ([`CaptureFraming::PunchIn`]) when a marquee frames the `/` (`archive/470-marquee-capture.md` decision 9): the window is
    /// chosen as without it, then only what was played inside the span
    /// lands ([`Clip::punch_in`]), and the wheels latch to its end at the
    /// latest.
    ///
    /// The landing is frozen in the [`InsertGrid`] returned with the events,
    /// so `,`/`.` can land the earlier passes the same way
    /// (`archive/540-earlier-pass.md` phase 2).
    ///
    /// [`InsertCaptureEdit`]: crate::core::sequencer::edit::InsertCaptureEdit
    pub(crate) fn build_running_capture_insert(
        &self,
        punch_in: Option<(i32, i32)>,
        ride: &TakenRide,
    ) -> Option<(CaptureInsert, InsertGrid)> {
        let capture = self.capture_clip.clone();
        if !insert_lands(&capture) {
            return None;
        }

        let track_idx = self.selected_track_index()?;
        let clip = self.selected_clip()?;
        let clip_id = clip.id();
        let clip_start_tick = clip.start_tick();
        let region_length = clip.region_length().max(time::min_clip_length_ticks());
        let anchor = self.overdub_anchor(clip_start_tick, region_length);
        let loop_len = self
            .playback_is_looping()
            .then(|| self.capture_loop_length());
        let phase = loop_len.map_or(0, |len| (anchor - self.region_start()).rem_euclid(len));

        // The crop window is the target clip's length, pinned at the anchor's
        // phase in the arranger loop (independent of the clip). Shifted from
        // anchor-relative space into the clip's event ticks: the clip's first
        // arrangement tick is event tick `region.start` (non-zero once its
        // left edge was dragged in), then the anchor's offset into the clip.
        // Onsets the shift would push past the clip end — phases before the
        // anchor, played after the wrap — are dropped, not parked out of
        // region. The crop rebased the window to 0 and closed every note
        // inside it, so the whole room keeps every note; it also keeps a
        // wheel moved after the last note-off (a bend easing back).
        let clip_offset = anchor - clip_start_tick;
        let room = region_length - clip_offset;
        let insert_at = clip.region().start() + clip_offset;
        // `land_take` keeps the wheel span inside the clip.
        let mut wheel_room = loop_len.map_or(room, |len| len - phase);
        // The punch-in, in the window's ticks (tick 0 is the anchor).
        let punch_in = punch_in.map(|(start, end)| {
            let (start, end) = (start - anchor, end - anchor);
            wheel_room = wheel_room.min(end);
            (start.max(0), end.min(room))
        });

        let grid = InsertGrid {
            anchor: self.capture_anchor_tick(anchor),
            loop_len,
            phase,
            region_length,
            insert_at,
            room,
            wheel_end: insert_at + wheel_room,
            punch_in,
        };
        let last = grid.last_pass(&capture, ride);
        let events = grid.land(capture, last, last)?;
        let insert = CaptureInsert {
            track_idx,
            clip_id,
            events,
            wheel_end: grid.wheel_end(),
        };
        Some((insert, grid))
    }

    /// Where a running insert into a clip spanning `clip_start` for `length`
    /// ticks is anchored: the first of its arrangement ticks playback goes
    /// through — the loop's start when looping and the loop starts inside
    /// the clip, otherwise the clip's start (a loop starting before it
    /// reaches its start; not looping, playback runs through it from there).
    fn overdub_anchor(&self, clip_start: i32, length: i32) -> i32 {
        let loop_start = self.region_start();
        if self.playback_is_looping() && (clip_start..clip_start + length).contains(&loop_start) {
            loop_start
        } else {
            clip_start
        }
    }

    /// The played span of a linear take from `cursor_tick`: the last note-on
    /// rounded up to the next bar, at least one bar.
    fn linear_content_length(&self, cursor_tick: i32) -> i32 {
        let last_on = Self::last_inserted_event_tick(self.capture_clip.events(), EventType::NoteOn);
        let meter = self.meter();
        meter
            .next_bar_boundary_after(last_on - cursor_tick)
            .max(meter.bar_ticks())
    }

    /// Converts a live MIDI capture into a finalized, clip-local form ready for
    /// a new clip.
    ///
    /// The raw capture buffer (`self.capture_clip`) holds events in absolute
    /// transport ticks. Whether the take is *looping* or *linear* follows
    /// [`Self::playback_is_looping`] — the transport's own wrap condition, so a
    /// start after the region end is linear even with the loop flag on. In clip
    /// view the transport loop is the clip's own bounds.
    ///
    /// A new clip keeps the take as played and lets the region do the hiding:
    ///
    /// - looping: the *last pass only* — the **region-grid** pass holding the
    ///   last note-on ("the last wrap" as the loop shows it, whatever the
    ///   cursor: [`Self::calculate_running_region`] anchored on `region_start`),
    ///   kept whole via [`Clip::fold_into_loop`]. Phases the pass has not
    ///   reached yet stay empty: a take is one noodle per wrap, and the commit
    ///   is the last one, never topped up from the pass before. The region is
    ///   the slice from the anchor's phase, `[phase, phase + region_length)`;
    ///   the phases before it — the start of that same wrap — sit before
    ///   `region.start`, anything past a clamped window sits after
    ///   `region.end`, both there for the header-band edge drags to reveal. A
    ///   cursor accidentally a bar in therefore costs nothing: the whole wrap
    ///   is in the clip and the left edge brings the first bar back.
    ///   Notes within [`LATE_NOTE_TOLERANCE_TICKS`](config::LATE_NOTE_TOLERANCE_TICKS)
    ///   of a wrap anticipate the downbeat after it: they belong to the next
    ///   pass (the pass grid is read a tolerance early) and are relocated to
    ///   its phase 0 before the fold — inside the region when the anchor is
    ///   at phase 0, retained pre-roll otherwise (never teleported to a
    ///   mid-loop cursor);
    /// - linear: everything from the earliest note-on's bar (relative to the
    ///   anchor) through the content end, the region starting at the anchor.
    ///
    /// A silent region with retained pre-roll is still a clip: the user drags
    /// the left edge to reveal it.
    ///
    /// Both carry the wheels off their rest where the kept span
    /// starts onto its start ([`Clip::carry_resting_onto`]): a wheel set in an
    /// earlier pass, or before the transport started, and held, is part of
    /// the take (`archive/370-wheel-capture.md` § Decisions 7). The knobs turned in
    /// it are no part of the clip: they land on the track ([`TakenRide`]).
    ///
    /// A running insert frames its window through [`InsertGrid`] instead:
    /// `region_length` ticks pinned at the anchor's phase
    /// ([`Self::calculate_running_region`]), cropped, wrap-anticipating notes
    /// relocated to the *loop* start first (kept by the crop only when that
    /// is the anchor).
    ///
    /// Either way the result's tick origin is `0`. Returns `None` without a
    /// note.
    fn normalize_running_capture(&self, anchor_tick: i32, region_length: i32) -> Option<Clip> {
        let mut capture = self.capture_clip.clone();
        let bar = self.meter().bar_ticks();

        let transport_loop = self
            .playback_is_looping()
            .then(|| self.capture_loop_length());

        match transport_loop {
            Some(loop_len) => {
                // The *region-grid* pass holding the last note-on — "the last
                // wrap" as the loop shows it, whatever the cursor — kept whole:
                // the slice from the cursor is the region, the rest is pre-roll
                // for the left edge, so a misplaced cursor is a drag away.
                // A note-on within the tolerance of a wrap anticipates the
                // next pass's downbeat, so the pass grid is read that much
                // early: the anticipating note selects the pass it starts
                // and is relocated onto its downbeat (held length intact)
                // before the fold, never dragging the previous pass along.
                let grid = PassGrid::new(self.region_start(), loop_len, anchor_tick, region_length);
                let pass = grid.last_pass(&capture, &TakenRide::default());
                capture = grid.frame(capture, pass);
            }
            None => {
                // Whole bars of material before the anchor (a cursor moved
                // later mid-take), kept before `region.start`.
                let first_on = Self::first_inserted_event_tick(capture.events(), EventType::NoteOn);
                let before_anchor = (anchor_tick - first_on).max(0);
                let pre_roll = (before_anchor + bar - 1) / bar * bar;
                let retained_start = anchor_tick - pre_roll;
                // At least the region: a marquee may run past the content.
                let retained_end =
                    anchor_tick + self.linear_content_length(anchor_tick).max(region_length);
                capture.carry_resting_onto(retained_start);

                capture
                    .region_mut()
                    .set_region(Some(retained_start), Some(retained_end));
                capture.sort_events_by_tick();
                capture.calculate_note_lengths();
                capture.crop(retained_end - retained_start);
                capture
                    .region_mut()
                    .set_region(Some(pre_roll), Some(pre_roll + region_length));
            }
        }

        capture.has_notes().then_some(capture)
    }

    /// The capture buffer as `/` would frame it now, for the agent's
    /// `get_capture` (`360-mcp-server.md`): `None` without a note. Stopped,
    /// the window phrase detection gives the stopped `/`
    /// ([`build_stopped_capture_clip`](Self::build_stopped_capture_clip),
    /// before its bar rounding); running, the clip the running `/` builds
    /// ([`normalize_running_capture`](Self::normalize_running_capture)),
    /// its window widened over everything it keeps: the whole last pass
    /// when looping, the pre-roll before the cursor when not. Pure.
    pub(crate) fn capture_take(&self) -> Option<CaptureTake> {
        if !self.capture_clip.has_notes() {
            return None;
        }
        let (mut clip, place) = if self.is_running() {
            let anchor = self.capture_anchor_tick(self.cursor_tick());
            // The length only sizes a linear take's window: a looping one is
            // widened to the whole pass below.
            let mut clip =
                self.normalize_running_capture(anchor, self.linear_content_length(anchor))?;
            let (window_start, window_end) = (clip.region().start(), clip.region().end());
            let place = if self.playback_is_looping() {
                clip.region_mut()
                    .set_region(Some(0), Some(self.capture_loop_length()));
                TakePlace::LoopPass
            } else {
                clip.region_mut().set_region(Some(0), Some(window_end));
                TakePlace::Linear(self.cursor_tick() - window_start)
            };
            (clip, place)
        } else {
            (self.build_detected_phrase_clip(), TakePlace::Stopped)
        };
        clip.set_start_tick(0);
        Some(CaptureTake {
            clip,
            place,
            last_note_at: self.capture_last_note_at,
        })
    }

    /// `tick` (a cursor) in the capture clock's numbering — the anchor a
    /// commit windows the capture buffer from. The events are stamped in
    /// `clock_tick` space, which agrees with the cursor's only in *phase*:
    /// enough for a looping take (its pass index absorbs whole loops), not
    /// for a linear one, whose window starts at the anchor itself — a take
    /// played outside the loop used to commit nothing. See
    /// `100-running-capture.md` § Anchor contract.
    fn capture_anchor_tick(&self, tick: i32) -> i32 {
        tick + self.capture_clock_shift()
    }

    /// The whole-loop shift from cursor space into the capture clock's: the
    /// recorded `capture_clock_offset` rounded to the nearest multiple of the
    /// loop length, dropping the few ticks of input latency in it. `0` with
    /// no offset recorded (nothing captured while running).
    fn capture_clock_shift(&self) -> i32 {
        self.capture_clock_offset.map_or(0, |offset| {
            time::snap_to_grid(offset, self.capture_loop_length())
        })
    }

    /// The loop region's length, floored to `min_clip_length_ticks` (a beat)
    /// so a collapsed, zero-width region still gives a usable loop modulus.
    pub(super) fn capture_loop_length(&self) -> i32 {
        (self.region_end() - self.region_start()).max(time::min_clip_length_ticks())
    }

    /// Appends one incoming MIDI message to the rolling capture buffer at
    /// `tick` (capture-position space).
    fn add_midi_event_to_capture(&mut self, midi_message: &[u8], tick: i32) {
        let event = Event::from_midi_with_tick(midi_message, tick);
        self.capture_clip.add_event(event);
    }
}

/// Whether `message` is a note-on (status `0x9n` with a non-zero velocity —
/// velocity 0 is a note-off by convention).
fn is_note_on(message: &[u8]) -> bool {
    matches!(message, [status, _, velocity, ..] if status & 0xF0 == 0x90 && *velocity > 0)
}

#[cfg(test)]
mod tests {
    use crate::models::knobs::test_param;
    use std::{path::PathBuf, sync::atomic::Ordering, time::Instant};

    use crossbeam_channel::Receiver;

    use super::*;
    use crate::{
        core::{
            config,
            input_event::CaptureFrame,
            midi::{message::Controller, out_queue::MidiOutMessage},
            sequencer::edit::{
                CommitClipEdit, EditResult, InsertCaptureEdit, LandRideEdit, ResizeClipEdit,
                SequencerEdit,
            },
            sequencer::test_support::{
                bend_at, cc_at, clip_at, instrument_track_0, mod_at, note_off, note_on, rect,
                ride_knob, sequencer_with_outputs, test_sequencer, wheel_moves, wrap_loop,
            },
            time::{self, Meter},
            view_state::ViewState,
        },
        metadata::clip_metadata::ClipMetadata,
        models::{
            automation::Automation,
            clip::{Clip, ClipBounds},
            event::Event,
            knobs::{PluginParam, UNASSIGNED_KNOBS},
        },
    };
    use undo::{Edit, Record};
    use uuid::Uuid;

    // --- Helpers ---

    impl Sequencer {
        /// The old one-shot commit, kept for the tests below: builds the
        /// clip, places it and clears the buffer through the real
        /// [`CommitClipEdit`] path, returning the placed clip's metadata.
        fn commit_clip_to_track(&mut self) -> Option<ClipMetadata> {
            let mut edit =
                SequencerEdit::CommitClip(CommitClipEdit::from_running_capture(self, None)?);
            match edit.edit(self) {
                EditResult::ClipCommitted { clip } => Some(clip),
                _ => None,
            }
        }

        /// The edge drag's left-edge trim of the selected clip to `target`,
        /// through the real [`ResizeClipEdit`] path. Returns whether it moved.
        fn resize_selected_clip_region_start_to_tick(&mut self, target: i32) -> bool {
            let after = self
                .selected_clip_id()
                .and_then(|id| Some((id, self.clip_start_trimmed_to(id, target)?)));
            self.apply_resize(after)
        }

        /// The edge drag's right-edge trim, like
        /// [`resize_selected_clip_region_start_to_tick`](Self::resize_selected_clip_region_start_to_tick).
        fn resize_selected_clip_region_end_to_tick(&mut self, target: i32) -> bool {
            let after = self
                .selected_clip_id()
                .and_then(|id| Some((id, self.clip_end_trimmed_to(id, target)?)));
            self.apply_resize(after)
        }

        /// The running `/` with a lead clip, through the real
        /// [`InsertCaptureEdit`] path. `None` when nothing was inserted.
        fn insert_running_capture(&mut self) -> Option<()> {
            let edit = InsertCaptureEdit::from_running_capture(self, CaptureFraming::Unframed)?;
            SequencerEdit::InsertCapture(edit).edit(self);
            Some(())
        }

        /// Applies `after` to its clip as a [`ResizeClipEdit`].
        fn apply_resize(&mut self, after: Option<(Uuid, ClipBounds)>) -> bool {
            let Some(edit) =
                after.and_then(|(id, bounds)| ResizeClipEdit::for_clip(self, id, bounds, None))
            else {
                return false;
            };
            SequencerEdit::ResizeClip(edit).edit(self);
            true
        }
    }

    /// Constructs a minimal Sequencer with no transport thread, with the
    /// transport region initialised to `[region_start, region_start + region_len]`
    /// and playback parked at `region_start` — so the loop flag (on) means
    /// playback *is* wrapping. A test modelling a linear take flips the flag
    /// or parks `playback_tick` outside the region.
    fn make_sequencer(region_start: i32, region_len: i32) -> Sequencer {
        make_sequencer_with_midi_out(region_start, region_len).0
    }

    /// [`make_sequencer`], keeping the MIDI-out receiver so a test can watch
    /// what playback actually emits.
    fn make_sequencer_with_midi_out(
        region_start: i32,
        region_len: i32,
    ) -> (Sequencer, Receiver<MidiOutMessage>) {
        let (mut seq, midi_out_rx, _plugin_midi_rx) = sequencer_with_outputs(true);
        seq.playback_tick.store(region_start, Ordering::Relaxed);
        seq.set_global_region(region_start, region_start + region_len);
        // Select track 0 (always present after construction).
        let track_id = seq.track_id_by_index(0).unwrap();
        seq.select_track(Some(track_id));
        (seq, midi_out_rx)
    }

    /// Runs playback from the track position `from` up to (not including)
    /// `until`, one `Sequencer::tick` per tick, returning every emitted
    /// `(tick, status, note)`.
    fn play_ticks(
        seq: &mut Sequencer,
        midi_out_rx: &Receiver<MidiOutMessage>,
        from: i32,
        until: i32,
    ) -> Vec<(i32, u8, u8)> {
        let mut out = Vec::new();
        for t in from..until {
            seq.tick(Instant::now());
            while let Ok(msg) = midi_out_rx.try_recv() {
                out.push((t, msg.bytes[0] & 0xF0, msg.bytes[1]));
            }
        }
        out
    }

    /// Adds a committed clip at `start_tick` with `region_len` to the selected
    /// track, selects it, and returns its id.
    fn add_and_select_clip(seq: &mut Sequencer, start_tick: i32, region_len: i32) -> Uuid {
        let clip = clip_at(start_tick, region_len);
        let track = seq.selected_track_mut().unwrap();
        track.add_clip(&clip);
        let id = clip.id();
        seq.select_clip(Some(id));
        id
    }

    // --- capture_take ---

    /// The note-on ticks the take sounds, from its start.
    fn take_note_ons(seq: &Sequencer) -> Vec<i32> {
        seq.capture_take()
            .unwrap()
            .clip
            .played_events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .map(Event::tick)
            .collect()
    }

    /// The framing of a marquee wholly inside the lead clip.
    fn punched_in(marquee: (i32, i32)) -> CaptureFraming {
        CaptureFraming::PunchIn {
            span: marquee,
            marquee,
            ruler_origin: 0,
        }
    }

    #[test]
    fn capture_take_is_none_on_an_empty_buffer() {
        assert!(make_sequencer(0, 3840).capture_take().is_none());
    }

    #[test]
    fn capture_take_while_looping_is_the_last_pass_from_the_loop_start() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let loop_len = bar * 2;
        let mut seq = make_sequencer(bar * 4, loop_len);
        seq.running.store(true, Ordering::Relaxed);
        for cycle in 0..3 {
            let on = bar * 4 + cycle * loop_len + 600 + cycle * 10;
            seq.capture_clip.add_event(note_on(on));
            seq.capture_clip.add_event(note_off(on + 300));
        }
        let take = seq.capture_take().unwrap();
        assert_eq!(take.place, TakePlace::LoopPass);
        assert_eq!(take_note_ons(&seq), vec![620]);
    }

    #[test]
    fn capture_take_without_looping_is_the_commit_from_its_pre_roll() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.running.store(true, Ordering::Relaxed);
        seq.loop_enabled.store(false, Ordering::Relaxed);
        seq.playback_tick.store(bar * 5, Ordering::Relaxed);
        // The cursor a bar after the first note: that bar is pre-roll.
        seq.cursor_tick.store(bar * 6, Ordering::Relaxed);
        seq.capture_clip.add_event(note_on(bar * 5 + 100));
        seq.capture_clip.add_event(note_off(bar * 5 + 400));
        seq.capture_clip.add_event(note_on(bar * 6 + 960));
        seq.capture_clip.add_event(note_off(bar * 6 + 1200));
        let take = seq.capture_take().unwrap();
        assert_eq!(take.place, TakePlace::Linear(bar * 5));
        assert_eq!(take_note_ons(&seq), vec![100, bar + 960]);
    }

    #[test]
    fn capture_take_while_stopped_is_the_detected_phrase_and_knows_when() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        assert!(!seq.is_running());
        seq.handle_midi_input(&[0x90, 60, 100], bar + 960);
        seq.handle_midi_input(&[0x80, 60, 0], bar + 1400);
        let take = seq.capture_take().unwrap();
        assert_eq!(take.place, TakePlace::Stopped);
        assert!(take.last_note_at.is_some());
        let ons = take_note_ons(&seq);
        assert_eq!(ons.len(), 1);
        assert!(ons[0] >= 0 && ons[0] < bar, "{ons:?}");

        seq.reset_capture();
        assert!(seq.capture_take().is_none());
        assert!(seq.capture_last_note_at.is_none());
    }

    // --- the running insert's window (`InsertGrid::frame`) ---

    /// The window a running insert into a clip `region_len` long at tick 0
    /// frames on `seq`'s loop, rebased to 0.
    fn insert_window(seq: &Sequencer, region_len: i32) -> Option<Clip> {
        let loop_len = seq.playback_is_looping().then(|| seq.capture_loop_length());
        let grid = InsertGrid {
            anchor: 0,
            loop_len,
            phase: loop_len.map_or(0, |len| (-seq.region_start()).rem_euclid(len)),
            region_length: region_len,
            insert_at: 0,
            room: region_len,
            wheel_end: region_len,
            punch_in: None,
        };
        let capture = seq.capture_clip.clone();
        let last = grid.last_pass(&capture, &TakenRide::default());
        grid.frame(capture, last, last)
    }

    /// A bar-1 note in the capture buffer lands in bar 1 of the normalized clip.
    #[test]
    fn normalize_running_capture_bar1_note_stays_in_bar1() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));

        let result = insert_window(&seq, bar * 2).unwrap();

        let on_tick = result
            .events()
            .iter()
            .find(|e| e.event_type() == Some(EventType::NoteOn))
            .unwrap()
            .tick();

        assert!(
            on_tick < bar,
            "bar-1 note must stay in bar 1, got tick {on_tick}"
        );
    }

    /// A bar-2 note in the capture buffer lands in bar 2 of the normalized clip.
    #[test]
    fn normalize_running_capture_bar2_note_lands_in_bar2() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        let note_tick = bar + 600; // bar 2
        seq.capture_clip.add_event(note_on(note_tick));
        seq.capture_clip.add_event(note_off(note_tick + 300));

        let result = insert_window(&seq, bar * 2).unwrap();

        let on_tick = result
            .events()
            .iter()
            .find(|e| e.event_type() == Some(EventType::NoteOn))
            .unwrap()
            .tick();

        assert!(
            on_tick >= bar && on_tick < bar * 2,
            "bar-2 note must land in bar 2, got tick {on_tick}"
        );
    }

    /// An empty capture buffer produces `None`.
    #[test]
    fn normalize_running_capture_returns_none_on_empty_buffer() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let seq = make_sequencer(0, bar * 2);
        assert!(insert_window(&seq, bar * 2).is_none());
    }

    /// After crop, all event ticks are within `[0, region_length)`.
    #[test]
    fn normalize_running_capture_events_are_within_region_length() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let region_len = bar * 2;
        let mut seq = make_sequencer(0, region_len);

        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));

        let result = insert_window(&seq, region_len).unwrap();

        for event in result.events() {
            assert!(
                event.tick() >= 0 && event.tick() < region_len,
                "event tick {} must be within [0, {region_len})",
                event.tick()
            );
        }
    }

    // --- commit_clip_to_track ---

    /// The new clip is placed at `cursor_tick` in the arrangement.
    #[test]
    fn commit_clip_to_track_places_clip_at_cursor_tick() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(bar * 2, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar * 2 + 600));
        seq.capture_clip.add_event(note_off(bar * 2 + 900));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, bar * 2, "clip must start at cursor_tick");
    }

    /// A lane octave button sent while the lane was armed and taken after
    /// it was left is never recorded (`570-lane-octave-buttons.md` § 3); a
    /// CC with a rest beside it is.
    #[test]
    fn a_lane_octave_button_is_never_recorded() {
        let mut seq = make_sequencer(0, Meter::FOUR_FOUR.bar_ticks() * 2);
        seq.handle_midi_input(&[0xB0, 28, 127], 100);
        seq.handle_midi_input(&[0xB0, 29, 0], 110);
        assert!(seq.capture_clip.events().is_empty());
        seq.handle_midi_input(&[0xB0, 64, 127], 120);
        assert_eq!(seq.capture_clip.events().len(), 1);
    }

    /// A key pressed on a track and released with the performance lane
    /// armed ends where it was let go; the lane's own keys leave no trace.
    #[test]
    fn a_release_while_the_lane_is_armed_closes_the_held_note() {
        let mut seq = make_sequencer(0, Meter::FOUR_FOUR.bar_ticks() * 2);
        seq.handle_midi_input(&[0x90, 60, 100], 100);
        seq.record_release_while_armed(&[0x90, 64, 100], 200);
        seq.record_release_while_armed(&[0x80, 64, 0], 300);
        seq.record_release_while_armed(&[0x80, 60, 0], 400);
        seq.record_release_while_armed(&[0x80, 60, 0], 500);
        let ticks: Vec<i32> = seq.capture_clip.events().iter().map(Event::tick).collect();
        assert_eq!(ticks, vec![100, 400]);
        assert!(seq.capture_clip.open_note_ons().is_empty());
    }

    /// The builder is the pure half of the commit: it positions the clip but
    /// leaves the track and the capture buffer exactly as they were.
    #[test]
    fn build_committed_capture_does_not_touch_the_track_or_buffer() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));

        let (track_idx, clip, _) = seq.build_committed_capture(None).unwrap();

        assert_eq!(track_idx, seq.selected_track_index().unwrap());
        assert_eq!(clip.start_tick(), 0);
        assert!(seq.selected_track().unwrap().clips().is_empty());
        assert_eq!(seq.capture_clip.events().len(), 2);
    }

    /// All events in the committed clip have ticks within one loop, `[0, L)`
    /// — the clip's event space is the loop's phase circle.
    #[test]
    fn commit_clip_to_track_events_are_within_one_loop() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip.add_event(note_on(bar * 2 + bar + 600));
        seq.capture_clip.add_event(note_off(bar * 2 + bar + 900));

        seq.commit_clip_to_track().unwrap();

        let track = seq.selected_track().unwrap();
        let clip = track.clips().last().unwrap();
        for event in clip.events() {
            assert!(
                event.tick() >= 0 && event.tick() < bar * 2,
                "event tick {} must be within [0, L)",
                event.tick()
            );
        }
    }

    /// Capture buffer is cleared after a successful commit.
    #[test]
    fn commit_clip_to_track_clears_capture_buffer() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));

        seq.commit_clip_to_track().unwrap();

        assert!(
            seq.capture_clip.events().is_empty(),
            "capture buffer must be empty after commit"
        );
    }

    /// Improvising over several loop wraps and then committing must yield only
    /// the notes from the last pass — not the whole take.
    ///
    /// Regression guard for the `AlignToPlayback` bug: capture events are
    /// stamped with the free-running `clock_tick`, so each cycle of a take sits
    /// a whole region length further along. When a loop wrap wrongly dragged
    /// the clock back to `region_start`, every cycle was stamped into the same
    /// span and all of them landed inside the crop window. Here the stamps are
    /// what a correctly free-running clock produces, and the commit must keep
    /// only the last pass.
    #[test]
    fn commit_clip_to_track_keeps_only_the_last_loop_of_a_multi_cycle_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let loop_len = bar * 2;
        let mut seq = make_sequencer(0, loop_len);

        // Three passes over the loop, one note each at the same phase.
        for cycle in 0..3 {
            let on = cycle * loop_len + 600;
            seq.capture_clip.add_event(note_on(on));
            seq.capture_clip.add_event(note_off(on + 300));
        }

        seq.commit_clip_to_track().unwrap();

        let track = seq.selected_track().unwrap();
        let clip = track.clips().last().unwrap();
        let note_ons = note_on_ticks(clip);

        assert_eq!(
            note_ons,
            vec![600],
            "only the last loop of the take may be committed, got {note_ons:?}"
        );
    }

    /// The same take committed from a loop the clock has free-run far into
    /// still keeps one cycle — the window follows the loop index rather than
    /// assuming the capture buffer starts at the region.
    #[test]
    fn commit_clip_to_track_keeps_one_cycle_many_loops_into_a_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let loop_len = bar * 2;
        let mut seq = make_sequencer(0, loop_len);

        for cycle in 0..12 {
            // Two notes per pass, one per bar, so a window that swallowed a
            // neighbouring cycle would show up as four note-ons, not two.
            for beat in [600, bar + 600] {
                let on = cycle * loop_len + beat;
                seq.capture_clip.add_event(note_on(on));
                seq.capture_clip.add_event(note_off(on + 300));
            }
        }

        seq.commit_clip_to_track().unwrap();

        let track = seq.selected_track().unwrap();
        let clip = track.clips().last().unwrap();
        let note_ons = note_on_ticks(clip);

        assert_eq!(
            note_ons,
            vec![600, bar + 600],
            "twelve passes must still commit a single cycle, got {note_ons:?}"
        );
    }

    /// Returns `None` and does not panic when capture buffer is empty.
    #[test]
    fn commit_clip_to_track_returns_none_on_empty_capture() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        assert!(seq.commit_clip_to_track().is_none());
    }

    /// With looping on and the cursor at the loop start, the committed clip is
    /// exactly the loop region length — regardless of how little was played.
    #[test]
    fn commit_clip_to_track_loop_enabled_clip_matches_loop_region_length() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 3);

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));

        seq.commit_clip_to_track().unwrap();

        let track = seq.selected_track().unwrap();
        let clip = track.clips().last().unwrap();
        assert_eq!(clip.region_length(), bar * 3);
    }

    /// Looping, cursor a bar into a 2-bar loop: the clip fills the *remainder*
    /// of the loop cycle, not the whole loop.
    #[test]
    fn commit_clip_to_track_looping_sizes_to_remainder_of_loop_from_cursor() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(bar, bar * 2); // loop [bar, bar*3]
        seq.cursor_tick.store(bar * 2, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar * 2 + 100));
        seq.capture_clip.add_event(note_off(bar * 2 + 300));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, bar * 2);
        let clip = seq
            .selected_track()
            .unwrap()
            .get_clip_by_id(meta.clip_id)
            .unwrap();
        assert_eq!(clip.region_length(), bar);
    }

    /// A committed clip shrinks to the gap before the next clip on the track
    /// instead of failing to place (what the placeholder's auto-shrink did).
    #[test]
    fn commit_clip_to_track_shrinks_to_fit_before_next_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(bar, bar * 2); // loop [bar, bar*3]
        add_and_select_clip(&mut seq, bar * 2, bar); // existing clip [bar*2, bar*3]
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar + 100));
        seq.capture_clip.add_event(note_off(bar + 300));

        let meta = seq
            .commit_clip_to_track()
            .expect("commit must place a clip, not no-op");

        assert_eq!(meta.start_tick, bar);
        let clip = seq
            .selected_track()
            .unwrap()
            .get_clip_by_id(meta.clip_id)
            .unwrap();
        assert_eq!(clip.region_length(), bar);
    }

    /// With looping off, the clip runs from the cursor to the bar boundary after
    /// the last note-on.
    #[test]
    fn commit_clip_to_track_loop_disabled_is_content_sized_to_next_bar() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        seq.loop_enabled.store(false, Ordering::Relaxed);

        // Cursor at 0; last note-on lands in bar 3.
        seq.capture_clip.add_event(note_on(bar * 2 + 600));
        seq.capture_clip.add_event(note_off(bar * 2 + 900));

        seq.commit_clip_to_track().unwrap();

        let track = seq.selected_track().unwrap();
        let clip = track.clips().last().unwrap();
        assert_eq!(clip.region_length(), bar * 3);
    }

    /// A collapsed (zero-width) loop region must not panic the commit — the
    /// window is floored to one bar. Regression for `crop(0)` -> divide by zero
    /// in `Region::snap_to_grid`.
    #[test]
    fn commit_clip_to_track_zero_width_loop_region_does_not_panic() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(bar * 4, 0); // region [bar*4, bar*4]
        seq.cursor_tick.store(bar * 4, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar * 4 + 100));
        seq.capture_clip.add_event(note_off(bar * 4 + 300));

        seq.commit_clip_to_track().unwrap();

        let track = seq.selected_track().unwrap();
        let clip = track.clips().last().unwrap();
        assert_eq!(clip.region_length(), bar);
    }

    /// Looping, cursor on the last beat of a 2-bar loop: the remainder is one
    /// beat and that is the clip — the minimum clip length, not a bar, is the
    /// floor. (A bar floor used to push the clip past the loop end.)
    #[test]
    fn commit_clip_to_track_looping_remainder_can_be_shorter_than_a_bar() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let min_len = time::min_clip_length_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(bar * 2 - min_len, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar * 2 - min_len + 100));
        seq.capture_clip
            .add_event(note_off(bar * 2 - min_len + 300));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, bar * 2 - min_len);
        assert_eq!(meta.end_tick, bar * 2);
        assert_eq!(
            region_note_on_ticks(last_clip(&seq)),
            vec![bar * 2 - min_len + 100]
        );
    }

    /// A gap of one minimum clip length before the next clip is enough to
    /// commit into (it used to no-op below a bar); half of one still is not.
    #[test]
    fn commit_clip_to_track_fits_a_gap_of_the_minimum_clip_length() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let min_len = time::min_clip_length_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, min_len, bar);

        seq.capture_clip.add_event(note_on(100));
        seq.capture_clip.add_event(note_off(200));

        let meta = seq.commit_clip_to_track().expect("a one-step gap fits");
        assert_eq!(meta.end_tick, min_len);

        // Half a step: floored to a full step, which no longer fits → no-op.
        let mut seq2 = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq2, min_len / 2, bar);
        seq2.capture_clip.add_event(note_on(100));
        seq2.capture_clip.add_event(note_off(200));
        assert!(seq2.commit_clip_to_track().is_none());
    }

    /// With looping off, a single short note still yields a one-bar clip.
    #[test]
    fn commit_clip_to_track_loop_disabled_short_note_gets_one_bar_floor() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        seq.loop_enabled.store(false, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(100));
        seq.capture_clip.add_event(note_off(200));

        seq.commit_clip_to_track().unwrap();

        let track = seq.selected_track().unwrap();
        let clip = track.clips().last().unwrap();
        assert_eq!(clip.region_length(), bar);
    }

    /// The one-bar floor is a bar of the project's meter.
    #[test]
    fn commit_clip_to_track_loop_disabled_floor_is_a_bar_of_the_meter() {
        let three_four = Meter::new(3, 4).unwrap();
        let mut seq = make_sequencer(0, three_four.bar_ticks() * 8);
        seq.set_meter(three_four);
        seq.loop_enabled.store(false, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(100));
        seq.capture_clip.add_event(note_off(200));
        seq.commit_clip_to_track().unwrap();

        let clip = seq.selected_track().unwrap().clips().last().unwrap();
        assert_eq!(clip.region_length(), three_four.bar_ticks());
    }

    /// All NoteOn ticks of `clip`, sorted — retained pre-roll / post-window
    /// material included.
    fn note_on_ticks(clip: &Clip) -> Vec<i32> {
        let mut ticks: Vec<i32> = clip
            .events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .map(Event::tick)
            .collect();
        ticks.sort_unstable();
        ticks
    }

    /// [`note_on_ticks`] of the selected track's last clip.
    fn last_clip_note_on_ticks(seq: &Sequencer) -> Vec<i32> {
        note_on_ticks(last_clip(seq))
    }

    /// The NoteOn ticks of `clip` that fall inside its region — what plays.
    fn region_note_on_ticks(clip: &Clip) -> Vec<i32> {
        let region = clip.region();
        note_on_ticks(clip)
            .into_iter()
            .filter(|&t| t >= region.start() && t < region.end())
            .collect()
    }

    /// The selected track's last clip.
    fn last_clip(seq: &Sequencer) -> &Clip {
        seq.selected_track().unwrap().clips().last().unwrap()
    }

    /// Cursor a bar into a 2-bar loop; a take covering the whole wrap (bar 0
    /// then bar 1 of the same region pass), committed at its end. The region
    /// is the remainder from the cursor — the bar-1 note plays, at its region
    /// phase — and the bar-0 note is retained *before* the region for the
    /// left edge to reveal, not shifted into the clip and not dropped.
    #[test]
    fn commit_clip_to_track_mid_loop_cursor_keeps_events_at_their_region_phase() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        // Second wrap: bar 0, then bar 1.
        seq.capture_clip.add_event(note_on(bar * 2 + 100));
        seq.capture_clip.add_event(note_off(bar * 2 + 400));
        seq.capture_clip.add_event(note_on(bar * 3 + 600));
        seq.capture_clip.add_event(note_off(bar * 3 + 900));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, bar);
        assert_eq!(meta.end_tick - meta.start_tick, bar);
        let clip = last_clip(&seq);
        assert_eq!(clip.region().start(), bar);
        assert_eq!(region_note_on_ticks(clip), vec![bar + 600]);
        assert_eq!(last_clip_note_on_ticks(&seq), vec![100, bar + 600]);
    }

    /// The pass is the *region-grid* wrap, not "from the cursor": with the
    /// cursor a bar in, a note played after the wrap belongs to the next
    /// pass, and committing right after it keeps that pass alone — the
    /// previous wrap's bar-1 note is not carried along.
    #[test]
    fn commit_clip_to_track_post_wrap_note_selects_the_next_region_pass() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));
        seq.capture_clip.add_event(note_on(bar * 2 + 100));
        seq.capture_clip.add_event(note_off(bar * 2 + 400));

        seq.commit_clip_to_track().unwrap();

        let clip = last_clip(&seq);
        assert!(region_note_on_ticks(clip).is_empty());
        assert_eq!(last_clip_note_on_ticks(&seq), vec![100]);
    }

    /// Cursor on beat 2 (mid-bar) of a 2-bar loop, notes right after the
    /// cursor and in bar 2: every note lands at the region phase it was
    /// played at — nothing shifts by the cursor's offset into the bar.
    #[test]
    fn commit_clip_to_track_mid_bar_cursor_keeps_events_at_their_region_phase() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let beat = time::beats_to_ticks(1.0);
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(beat, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(beat + 100));
        seq.capture_clip.add_event(note_off(beat + 300));
        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, beat);
        let clip = last_clip(&seq);
        assert_eq!(clip.region().start(), beat);
        let arrangement_ticks: Vec<i32> = region_note_on_ticks(clip)
            .iter()
            .map(|&t| clip.start_tick() + t - clip.region().start())
            .collect();
        assert_eq!(
            arrangement_ticks,
            vec![beat + 100, bar + 600],
            "clip start + (event tick - region start) must equal the played tick"
        );
    }

    /// Loop off, three bars played, only one bar free before the next clip:
    /// the region holds the *first* bar from the cursor, not the last bar of
    /// content slid into place; the rest is retained past the region end.
    #[test]
    fn commit_clip_to_track_loop_disabled_available_clamp_keeps_the_first_bar() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        seq.loop_enabled.store(false, Ordering::Relaxed);
        add_and_select_clip(&mut seq, bar, bar); // next clip at bar 1

        for b in 0..3 {
            seq.capture_clip.add_event(note_on(bar * b + 600));
            seq.capture_clip.add_event(note_off(bar * b + 900));
        }

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, 0);
        assert_eq!(meta.end_tick, bar);
        let clip = seq
            .selected_track()
            .unwrap()
            .get_clip_by_id(meta.clip_id)
            .unwrap();
        assert_eq!(region_note_on_ticks(clip), vec![600]);
        assert_eq!(
            note_on_ticks(clip),
            vec![600, bar + 600, bar * 2 + 600],
            "material past the region end is retained for the right edge"
        );
    }

    /// A note played a hair ahead of the loop wrap anticipates the loop's
    /// downbeat. With the cursor a bar in, that downbeat is not the clip's
    /// start, so the note lands at phase 0 *before* the region — retained,
    /// not played, never teleported to the cursor. It starts the next pass,
    /// so the previous pass's bar-1 note is not carried along.
    #[test]
    fn commit_clip_to_track_late_note_is_not_relocated_to_a_mid_loop_cursor() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));
        seq.capture_clip.add_event(note_on(bar * 2 - 50));
        seq.capture_clip.add_event(note_off(bar * 2 + 100));

        seq.commit_clip_to_track().unwrap();

        let clip = last_clip(&seq);
        assert_eq!(clip.region().start(), bar);
        assert!(region_note_on_ticks(clip).is_empty());
        assert_eq!(last_clip_note_on_ticks(&seq), vec![0]);
    }

    /// Cursor at the loop start but the window clamped to one bar by a next
    /// clip: a note ahead of the wrap still anticipates the clip's own
    /// downbeat and is relocated to it — the relocation keys on the loop
    /// end, not the (shorter) window end.
    #[test]
    fn commit_clip_to_track_late_note_relocates_to_clip_start_when_window_is_clamped() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, bar, bar); // next clip at bar 1

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip.add_event(note_on(bar * 2 - 50));
        seq.capture_clip.add_event(note_off(bar * 2 + 100));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.end_tick, bar);
        let clip = seq
            .selected_track()
            .unwrap()
            .get_clip_by_id(meta.clip_id)
            .unwrap();
        let ons = note_on_ticks(clip);
        assert_eq!(ons, vec![0]);
    }

    /// The note from the private edge-case note: a chord played a hair ahead
    /// of the wrap, meant for bar 1. It starts the next pass — the commit is
    /// the chord on the downbeat alone, not the previous pass's noodle with
    /// the chord on top.
    #[test]
    fn commit_clip_to_track_early_chord_starts_the_next_pass() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        // The previous pass's noodle, bars 0 and 1.
        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));
        // The chord, a little early, held into the next pass.
        for (note, on) in [(60, bar * 2 - 40), (64, bar * 2 - 30), (67, bar * 2 - 20)] {
            seq.capture_clip
                .add_event(Event::new(on, 0, vec![0x90, note, 100]));
        }
        for note in [60, 64, 67] {
            seq.capture_clip
                .add_event(Event::new(bar * 2 + 400, 0, vec![0x80, note, 0]));
        }

        seq.commit_clip_to_track().unwrap();

        let clip = last_clip(&seq);
        assert_eq!(region_note_on_ticks(clip), vec![0, 10, 20]);
        assert_eq!(last_clip_note_on_ticks(&seq), vec![0, 10, 20]);
    }

    /// A chord rolled across the wrap — some notes just before it, the rest
    /// just after — stays whole on the downbeat: the pre-wrap notes belong to
    /// the pass the post-wrap ones select, not to the one before.
    #[test]
    fn commit_clip_to_track_chord_rolled_across_the_wrap_stays_whole() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));
        for (note, on) in [(60, bar * 2 - 30), (64, bar * 2 - 10), (67, bar * 2 + 10)] {
            seq.capture_clip
                .add_event(Event::new(on, 0, vec![0x90, note, 100]));
            seq.capture_clip
                .add_event(Event::new(bar * 2 + 400, 0, vec![0x80, note, 0]));
        }

        seq.commit_clip_to_track().unwrap();

        let clip = last_clip(&seq);
        let notes: Vec<(i32, u8)> = clip
            .events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .map(|e| (e.tick(), e.note_number().unwrap()))
            .collect();
        assert_eq!(notes, vec![(0, 60), (10, 67), (20, 64)]);
    }

    /// An early first note held into bar 1 keeps its held length — it is
    /// moved onto the downbeat before the fold, not closed at the loop end
    /// and then moved.
    #[test]
    fn commit_clip_to_track_early_held_note_keeps_its_length() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        seq.capture_clip.add_event(note_on(bar * 2 - 50));
        seq.capture_clip.add_event(note_off(bar * 2 + 400));

        seq.commit_clip_to_track().unwrap();

        let clip = last_clip(&seq);
        let edges: Vec<(i32, bool)> = clip
            .events()
            .iter()
            .map(|e| (e.tick(), e.event_type() == Some(EventType::NoteOn)))
            .collect();
        assert_eq!(edges, vec![(0, true), (450, false)]);
    }

    /// A note just outside the tolerance is a pickup at the end of the pass
    /// it was played in: it stays where it was played, with that pass.
    #[test]
    fn commit_clip_to_track_note_outside_the_tolerance_stays_in_its_pass() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        let pickup = bar * 2 - config::LATE_NOTE_TOLERANCE_TICKS - 1;

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip.add_event(note_on(pickup));
        seq.capture_clip.add_event(note_off(pickup + 10));

        seq.commit_clip_to_track().unwrap();

        assert_eq!(last_clip_note_on_ticks(&seq), vec![600, pickup]);
    }

    /// A linear take has no wrap to anticipate: a note near the content end
    /// stays where it was played instead of being relocated to tick 0.
    #[test]
    fn commit_clip_to_track_loop_disabled_does_not_relocate_a_note_near_the_content_end() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        seq.loop_enabled.store(false, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar - 50));
        seq.capture_clip.add_event(note_off(bar - 10));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.end_tick, bar);
        assert_eq!(last_clip_note_on_ticks(&seq), vec![bar - 50]);
    }

    /// Loop flag on but the cursor — and playback — start after the region
    /// end: the transport never wraps, so the take is linear and content-sized
    /// even though more than a loop length was played.
    #[test]
    fn commit_clip_to_track_start_after_the_region_is_a_linear_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(bar * 4, Ordering::Relaxed);
        seq.playback_tick.store(bar * 4, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar * 4 + 600));
        seq.capture_clip.add_event(note_off(bar * 4 + 900));
        seq.capture_clip.add_event(note_on(bar * 6 + 600));
        seq.capture_clip.add_event(note_off(bar * 6 + 900));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, bar * 4);
        assert_eq!(meta.end_tick, bar * 7);
        assert_eq!(last_clip_note_on_ticks(&seq), vec![600, bar * 2 + 600]);
    }

    /// Cursor before the region: playback runs in and then loops, so at
    /// commit the take is loop-shaped. The clip sits at the cursor and holds
    /// the last pass at its region phase; the lead-in and earlier pass go.
    #[test]
    fn commit_clip_to_track_start_before_the_region_commits_the_last_pass_at_its_phase() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(bar * 2, bar * 2); // loop [2b, 4b)
        seq.cursor_tick.store(0, Ordering::Relaxed);
        seq.playback_tick.store(bar * 2 + 700, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(600)); // lead-in
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip.add_event(note_on(bar * 2 + 600)); // pass 0
        seq.capture_clip.add_event(note_off(bar * 2 + 900));
        seq.capture_clip.add_event(note_on(bar * 4 + 600)); // pass 1
        seq.capture_clip.add_event(note_off(bar * 4 + 900));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, 0);
        assert_eq!(meta.end_tick, bar * 2);
        assert_eq!(last_clip_note_on_ticks(&seq), vec![600]);
    }

    /// The cursor was left on bar 2 by mistake and a full-wrap take was
    /// committed: the bar-1 notes are retained before the region, and the
    /// existing left-edge drag brings them back — trimming the clip start to
    /// the loop start moves `start_tick` and `region.start` together and
    /// every note is at its played arrangement tick.
    #[test]
    fn commit_clip_to_track_retains_pre_cursor_notes_the_left_edge_can_reveal() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(bar * 2 + 100));
        seq.capture_clip.add_event(note_off(bar * 2 + 400));
        seq.capture_clip.add_event(note_on(bar * 3 + 600));
        seq.capture_clip.add_event(note_off(bar * 3 + 900));

        let meta = seq.commit_clip_to_track().unwrap();
        seq.select_clip(Some(meta.clip_id));

        assert!(seq.resize_selected_clip_region_start_to_tick(0));

        let clip = seq.selected_clip().unwrap();
        assert_eq!(clip.start_tick(), 0);
        assert_eq!(clip.region().start(), 0);
        assert_eq!(clip.end_tick(), bar * 2, "the end stays put");
        let arrangement_ticks: Vec<i32> = region_note_on_ticks(clip)
            .iter()
            .map(|&t| clip.start_tick() + t - clip.region().start())
            .collect();
        assert_eq!(arrangement_ticks, vec![100, bar + 600]);
    }

    /// Every note at a phase before the cursor: the region is silent but the
    /// clip is still committed, holding them as pre-roll — the case that used
    /// to commit nothing at all.
    #[test]
    fn commit_clip_to_track_commits_a_silent_region_when_all_notes_precede_the_cursor() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        // Post-wrap, bar 0 of the next pass only.
        seq.capture_clip.add_event(note_on(bar * 2 + 100));
        seq.capture_clip.add_event(note_off(bar * 2 + 400));
        seq.capture_clip.add_event(note_on(bar * 2 + 600));
        seq.capture_clip.add_event(note_off(bar * 2 + 900));

        let meta = seq
            .commit_clip_to_track()
            .expect("a take with only pre-cursor notes must still commit");

        assert_eq!(meta.start_tick, bar);
        assert_eq!(meta.end_tick, bar * 2);
        let clip = last_clip(&seq);
        assert_eq!(clip.region().start(), bar);
        assert!(region_note_on_ticks(clip).is_empty());
        assert_eq!(last_clip_note_on_ticks(&seq), vec![100, 600]);
    }

    /// Committing mid-pass keeps the last pass only: the new pass's bar 0
    /// (pitch 62) is the take, and the previous pass's bar 1 (pitch 60) must
    /// not linger in the phases this pass has not reached yet. (A first cut
    /// kept "the most recent note at each phase" instead; the user found the
    /// leftovers from the second-last noodle wrong for the try-ideas-per-wrap
    /// workflow, 2026-09-19.)
    #[test]
    fn commit_clip_to_track_mid_pass_commit_keeps_the_last_pass_only() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));
        seq.capture_clip
            .add_event(Event::new(bar * 2 + 600, 0, vec![0x90, 62, 100]));
        seq.capture_clip
            .add_event(Event::new(bar * 2 + 900, 0, vec![0x80, 62, 0]));

        seq.commit_clip_to_track().unwrap();

        let clip = last_clip(&seq);
        let notes: Vec<(i32, u8)> = clip
            .events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .map(|e| (e.tick(), e.note_number().unwrap()))
            .collect();
        assert_eq!(notes, vec![(600, 62)]);
    }

    /// A note held across the wrap is closed at the loop end — never left
    /// with its off folded to before its on. (Its onset sits outside the
    /// late-note tolerance, so no relocation is in play.)
    #[test]
    fn commit_clip_to_track_note_held_across_the_wrap_is_closed_at_the_loop_end() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        let on_tick = bar * 2 - config::LATE_NOTE_TOLERANCE_TICKS * 2;

        seq.capture_clip.add_event(note_on(on_tick));
        seq.capture_clip.add_event(note_off(bar * 2 + 300));

        seq.commit_clip_to_track().unwrap();

        let clip = last_clip(&seq);
        let edges: Vec<(i32, bool)> = clip
            .events()
            .iter()
            .map(|e| (e.tick(), e.event_type() == Some(EventType::NoteOn)))
            .collect();
        assert_eq!(edges, vec![(on_tick, true), (bar * 2 - 1, false)]);
    }

    /// Loop off, cursor moved a bar later than where the take began: the
    /// bar before the cursor is retained as pre-roll and the left edge
    /// reveals it.
    #[test]
    fn commit_clip_to_track_linear_take_retains_notes_before_a_moved_cursor() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        seq.loop_enabled.store(false, Ordering::Relaxed);
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, bar);
        assert_eq!(meta.end_tick, bar * 2);
        let clip = last_clip(&seq);
        assert_eq!(clip.region().start(), bar);
        assert_eq!(region_note_on_ticks(clip), vec![bar + 600]);
        assert_eq!(last_clip_note_on_ticks(&seq), vec![600, bar + 600]);

        seq.select_clip(Some(meta.clip_id));
        assert!(seq.resize_selected_clip_region_start_to_tick(0));
        let clip = seq.selected_clip().unwrap();
        assert_eq!(clip.start_tick(), 0);
        assert_eq!(region_note_on_ticks(clip), vec![600, bar + 600]);
    }

    /// End to end, the way the arranger does it: commit with the cursor a bar
    /// in, play through a wrap, and drag the left edge back to the loop start
    /// while playback is in the gap before the clip. The revealed bar must
    /// sound at its own ticks in *this* wrap, and a note sounding through a
    /// later drag must still get its note-off.
    #[test]
    fn left_edge_drag_during_playback_keeps_phase_and_releases_notes() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let (mut seq, midi_out_rx) = make_sequencer_with_midi_out(0, bar * 2);
        seq.cursor_tick.store(bar, Ordering::Relaxed);

        // Second wrap of the take: bar 0 (pitch 60, held), bar 1 (pitch 62).
        seq.capture_clip.add_event(note_on(bar * 2 + 100));
        seq.capture_clip.add_event(note_off(bar * 2 + 900));
        seq.capture_clip
            .add_event(Event::new(bar * 3 + 600, 0, vec![0x90, 62, 100]));
        seq.capture_clip
            .add_event(Event::new(bar * 3 + 900, 0, vec![0x80, 62, 0]));
        let meta = seq.commit_clip_to_track().unwrap();
        seq.select_clip(Some(meta.clip_id));
        seq.running.store(true, Ordering::Relaxed);

        let whole_wrap = vec![
            (100, 0x90, 60),
            (900, 0x80, 60),
            (bar + 600, 0x90, 62),
            (bar + 900, 0x80, 62),
        ];

        // Loop wrap onto the region start: the clip at bar 1 is ahead.
        seq.reset_to_tick(0);
        assert!(play_ticks(&mut seq, &midi_out_rx, 0, 50).is_empty());

        // Drag the left edge back to the loop start mid-gap.
        assert!(seq.resize_selected_clip_region_start_to_tick(0));
        assert_eq!(
            play_ticks(&mut seq, &midi_out_rx, 50, bar * 2),
            whole_wrap,
            "revealed bar must sound at its own ticks in the current wrap"
        );

        // Next wrap; while pitch 60 is sounding, a real drag's first snapped
        // target overshoots *past* the playhead before heading back.
        seq.reset_to_tick(0);
        assert_eq!(
            play_ticks(&mut seq, &midi_out_rx, 0, 500),
            vec![(100, 0x90, 60)]
        );
        assert!(seq.resize_selected_clip_region_start_to_tick(bar));
        assert_eq!(
            play_ticks(&mut seq, &midi_out_rx, 500, 550),
            vec![(501, 0x80, 60)],
            "the sounding note must be released when the clip leaves the playhead"
        );
        assert!(seq.resize_selected_clip_region_start_to_tick(0));
        assert_eq!(
            play_ticks(&mut seq, &midi_out_rx, 550, bar * 2),
            // The stored off of the already-released note still passes by —
            // a redundant off, never a stuck note — then bar 1 in phase.
            vec![
                (900, 0x80, 60),
                (bar + 600, 0x90, 62),
                (bar + 900, 0x80, 62)
            ]
        );

        // And the wrap after that plays the whole revealed clip in phase.
        seq.reset_to_tick(0);
        assert_eq!(play_ticks(&mut seq, &midi_out_rx, 0, bar * 2), whole_wrap);
    }

    // --- clip edge resize clamps (the `Sequencer` fixture lives here) ---

    /// Either edge can shrink a clip down to the minimum clip length (a
    /// beat) but never below it — even though a zoomed-in arranger snaps the
    /// drag on a finer grid.
    #[test]
    fn edge_resize_clamps_clip_length_to_the_minimum() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let min_len = time::min_clip_length_ticks();
        let mut seq = make_sequencer(0, bar * 4);
        let clip_id = add_and_select_clip(&mut seq, bar, bar * 2);

        // Right edge: down to the minimum, not further.
        assert!(seq.resize_selected_clip_region_end_to_tick(bar + min_len));
        assert_eq!(seq.selected_clip().unwrap().region_length(), min_len);
        assert!(!seq.resize_selected_clip_region_end_to_tick(bar + min_len / 2));
        assert_eq!(seq.selected_clip().unwrap().region_length(), min_len);

        // Back out, then the left edge: up to `end - min_len`, not further.
        assert!(seq.resize_selected_clip_region_end_to_tick(bar * 3));
        assert!(seq.resize_selected_clip_region_start_to_tick(bar * 3 - min_len / 2));
        let clip = seq
            .selected_track()
            .unwrap()
            .get_clip_by_id(clip_id)
            .unwrap();
        assert_eq!(clip.start_tick(), bar * 3 - min_len);
        assert_eq!(clip.region_length(), min_len);
        assert_eq!(clip.end_tick(), bar * 3, "the end stays put");
    }

    // --- insert_running_capture ---

    /// An arranger cursor move to `tick`: the lead clip's cursor follows it,
    /// as `sync_clip_selection_to_cursor_workflow` does in the app.
    fn move_cursor(seq: &mut Sequencer, tick: i32) {
        seq.cursor_tick.store(tick, Ordering::Relaxed);
        seq.sync_selected_clip_cursor_with_arranger();
    }

    /// The NoteOn ticks of `seq`'s selected clip, sorted.
    fn selected_clip_note_on_ticks(seq: &Sequencer) -> Vec<i32> {
        note_on_ticks(seq.selected_clip().unwrap())
    }

    /// A running `/` into the lead clip brings the take's wheel moves along
    /// with its notes, as a new clip keeps them.
    #[test]
    fn insert_running_capture_carries_the_wheels_played_with_the_notes() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip
            .add_event(Event::new(700, 0, vec![0xE0, 0x00, 0x60]));
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip
            .add_event(Event::new(950, 0, vec![0xB0, 0x01, 70]));

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![600]);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![(700, vec![0xE0, 0x00, 0x60]), (950, vec![0xB0, 0x01, 70])]
        );
    }

    /// A 2-bar loop at 0 and a 2-bar lead clip there holding `curve`, with
    /// a note at 100–300 and `moves` in the capture buffer.
    fn take_over_curve(curve: Vec<Event>, moves: &[Event]) -> Sequencer {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);
        seq.selected_clip_mut().unwrap().restore_events(curve);
        let mut buffer = vec![note_on(100), note_off(300)];
        buffer.extend_from_slice(moves);
        buffer.sort_by_key(Event::tick);
        for event in buffer {
            seq.capture_clip.add_event(event);
        }
        seq
    }

    /// A second pass over a clip that already has a curve replaces it from
    /// the take's first move on instead of interleaving the two, and ⌘Z
    /// brings the old curve back.
    #[test]
    fn a_take_over_a_curve_replaces_it_instead_of_interleaving() {
        let curve = vec![mod_at(0, 20), mod_at(500, 40), mod_at(1000, 60)];
        let mut seq = take_over_curve(curve.clone(), &[mod_at(400, 90), mod_at(800, 100)]);
        let mut record = Record::new();

        let edit = InsertCaptureEdit::from_running_capture(&seq, CaptureFraming::Unframed).unwrap();
        record.edit(&mut seq, SequencerEdit::InsertCapture(edit));

        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (0, vec![0xB0, 0x01, 20]),
                (400, vec![0xB0, 0x01, 90]),
                (800, vec![0xB0, 0x01, 100]),
            ]
        );
        record.undo(&mut seq);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            wheel_moves(&curve)
        );
    }

    /// A take of notes alone leaves both of the clip's curves as they were.
    #[test]
    fn a_notes_only_take_leaves_both_wheels() {
        let curve = vec![bend_at(0, 0x60), mod_at(200, 40), bend_at(600, 0x40)];
        let mut seq = take_over_curve(curve.clone(), &[]);

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![100]);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            wheel_moves(&curve)
        );
    }

    /// Riding the mod wheel replaces the mod curve and leaves the bends.
    #[test]
    fn riding_one_wheel_leaves_the_other() {
        let curve = vec![bend_at(0, 0x60), mod_at(200, 40), bend_at(600, 0x40)];
        let mut seq = take_over_curve(curve, &[mod_at(150, 90)]);

        seq.insert_running_capture().unwrap();

        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (0, vec![0xE0, 0x00, 0x60]),
                (150, vec![0xB0, 0x01, 90]),
                (600, vec![0xE0, 0x00, 0x40]),
            ]
        );
    }

    /// A one-bar loop over a four-bar clip: the wheel latches to the loop's
    /// end, where the clip's old curve resumes, not to the clip's end; a
    /// move after the wrap belongs to another pass and stays out
    /// (`archive/370-wheel-capture.md` § Open question).
    #[test]
    fn a_short_loop_latches_the_wheel_to_the_pass_end() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(bar * 2, bar);
        add_and_select_clip(&mut seq, 0, bar * 4);
        let sweep: Vec<_> = (0..4).map(|i| mod_at(i * bar, 20 + i as u8 * 20)).collect();
        seq.selected_clip_mut().unwrap().restore_events(sweep);
        move_cursor(&mut seq, bar * 2);
        for event in [
            note_on(bar * 2 + 100),
            note_off(bar * 2 + 300),
            mod_at(bar * 2 + 960, 100),
            mod_at(bar * 3 + 100, 0),
        ] {
            seq.capture_clip.add_event(event);
        }

        seq.insert_running_capture().unwrap();

        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (0, vec![0xB0, 0x01, 20]),
                (bar, vec![0xB0, 0x01, 40]),
                (bar * 2, vec![0xB0, 0x01, 60]),
                (bar * 2 + 960, vec![0xB0, 0x01, 100]),
                (bar * 3, vec![0xB0, 0x01, 80]),
            ]
        );
    }

    /// A wheel set in an earlier pass and held counts as a move at the
    /// start of the pass the take lands from.
    #[test]
    fn a_wheel_held_from_an_earlier_pass_lands_from_the_window_start() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = take_over_curve(vec![mod_at(0, 20)], &[]);
        for event in [
            mod_at(500, 70),
            note_on(bar * 2 + 100),
            note_off(bar * 2 + 300),
        ] {
            seq.capture_clip.add_event(event);
        }

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![100]);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![(0, vec![0xB0, 0x01, 70])]
        );
    }

    /// Without a lead clip a take is its notes: a wheel wiggled with nothing
    /// played commits no clip, running or stopped, and stopped it opens no
    /// take session into a lead clip either (`archive/370-wheel-capture.md`
    /// § Decisions 2–3).
    #[test]
    fn a_capture_of_wheel_moves_alone_commits_no_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        for tick in [100, 400, 700] {
            seq.capture_clip.add_event(mod_at(tick, 90));
        }

        assert!(seq.build_committed_capture(None).is_none());
        assert!(seq.build_stopped_capture_clip(None).is_none());
        add_and_select_clip(&mut seq, 0, bar * 2);
        assert!(!seq.open_take_framing(ViewState::Clip));
    }

    /// Running with a lead clip, a take of wheel moves alone lands in it by
    /// the latch rule, and ⌘Z brings the old curve back.
    #[test]
    fn a_running_take_of_wheel_moves_alone_lands_in_the_lead_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);
        let curve = vec![mod_at(0, 20), mod_at(bar, 40)];
        seq.selected_clip_mut()
            .unwrap()
            .restore_events(curve.clone());
        for event in [mod_at(400, 90), mod_at(700, 100)] {
            seq.capture_clip.add_event(event);
        }
        let mut record = Record::new();

        let edit = InsertCaptureEdit::from_running_capture(&seq, CaptureFraming::Unframed).unwrap();
        record.edit(&mut seq, SequencerEdit::InsertCapture(edit));

        assert!(selected_clip_note_on_ticks(&seq).is_empty());
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (0, vec![0xB0, 0x01, 20]),
                (400, vec![0xB0, 0x01, 90]),
                (700, vec![0xB0, 0x01, 100])
            ]
        );
        assert!(seq.capture_clip.events().is_empty(), "buffer consumed");

        record.undo(&mut seq);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            wheel_moves(&curve)
        );
    }

    /// A wheel-only take over a loop played several times lands the pass
    /// holding its last move, carrying the value an earlier pass left the
    /// wheel at onto its start.
    #[test]
    fn a_wheel_only_take_lands_the_pass_holding_its_last_move() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar);
        add_and_select_clip(&mut seq, 0, bar);
        for event in [mod_at(300, 90), mod_at(bar * 2 + 600, 30)] {
            seq.capture_clip.add_event(event);
        }

        seq.insert_running_capture().unwrap();

        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![(0, vec![0xB0, 0x01, 90]), (600, vec![0xB0, 0x01, 30])]
        );
    }

    /// A knob turned with notes lands by the wheels' latch rule, and the
    /// other knobs' curves and the wheels are left as they were
    /// (`archive/390-knob-panel.md` decision 9).
    #[test]
    fn a_knob_take_with_notes_lands_and_leaves_the_other_controllers() {
        let curve = vec![
            cc_at(0, 14, 10),
            cc_at(0, 15, 40),
            mod_at(200, 50),
            cc_at(1000, 14, 60),
        ];
        let mut seq = take_over_curve(curve, &[cc_at(400, 14, 90), cc_at(800, 14, 100)]);

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![100]);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (0, vec![0xB0, 14, 10]),
                (0, vec![0xB0, 15, 40]),
                (200, vec![0xB0, 0x01, 50]),
                (400, vec![0xB0, 14, 90]),
                (800, vec![0xB0, 14, 100]),
            ]
        );
    }

    /// Running with a lead clip, a take of a plain CC alone lands in it like a
    /// wheel-only one, and ⌘Z brings the old curve back.
    #[test]
    fn a_running_take_of_a_cc_alone_lands_in_the_lead_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);
        let curve = vec![cc_at(0, 14, 20), cc_at(bar, 14, 40)];
        seq.selected_clip_mut()
            .unwrap()
            .restore_events(curve.clone());
        for event in [cc_at(400, 14, 90), cc_at(700, 14, 100)] {
            seq.capture_clip.add_event(event);
        }
        let mut record = Record::new();

        let edit = InsertCaptureEdit::from_running_capture(&seq, CaptureFraming::Unframed).unwrap();
        record.edit(&mut seq, SequencerEdit::InsertCapture(edit));

        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (0, vec![0xB0, 14, 20]),
                (400, vec![0xB0, 14, 90]),
                (700, vec![0xB0, 14, 100])
            ]
        );
        record.undo(&mut seq);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            wheel_moves(&curve)
        );
    }

    /// A knob turned with nothing played commits nothing stopped, as a
    /// wheel-only take doesn't, and opens no take session into a lead clip.
    #[test]
    fn a_stopped_take_of_a_knob_alone_commits_nothing() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        for tick in [100, 400, 700] {
            seq.capture_clip.add_event(cc_at(tick, 14, 90));
        }

        assert!(seq.build_committed_capture(None).is_none());
        assert!(seq.build_stopped_capture_clip(None).is_none());
        add_and_select_clip(&mut seq, 0, bar * 2);
        assert!(!seq.open_take_framing(ViewState::Clip));
    }

    /// A knob's CC has no rest to be off: where the player left it is never
    /// carried into a take, as a wheel off its rest is.
    #[test]
    fn a_turned_knob_is_not_carried_into_the_take() {
        assert!(take_after_wheel(&[[0xB0, 14, 64]]).is_empty());
    }

    // --- Knob moves (`730-track-automation.md`) ---

    /// The parameter on knob 0 of the selected track.
    const CUTOFF: PluginParam = test_param(714);

    /// Knob 0 of track 0, as [`ride_knob`] names it.
    const KNOB: (usize, usize) = (0, 0);

    /// [`make_sequencer`] running, with knob 0 of track 0 on [`CUTOFF`] and
    /// `moves` of it on the track.
    fn sequencer_with_knob(region_len: i32, moves: &[(i32, f64)]) -> Sequencer {
        let mut seq = make_sequencer(0, region_len);
        seq.running.store(true, Ordering::Relaxed);
        let mut knobs = UNASSIGNED_KNOBS;
        knobs[0] = Some(CUTOFF);
        seq.set_track_knobs(0, knobs);
        seq.tracks_mut()[0].set_automation(Automation::from_saved([(CUTOFF, moves.to_vec())]));
        seq
    }

    /// Track 0's moves of [`CUTOFF`].
    fn cutoff(seq: &Sequencer) -> Vec<(i32, f64)> {
        seq.tracks()[0].automation().moves(CUTOFF).to_vec()
    }

    /// The running `/` for knob moves alone, inside `within`.
    fn land_ride(
        seq: &Sequencer,
        within: Option<(i32, i32)>,
    ) -> Result<Option<SequencerEdit>, MarqueeRefusal> {
        Ok(LandRideEdit::from_running_capture(seq, within)?.map(SequencerEdit::from))
    }

    /// Notes and a ride in one take: the notes go into the clip, the ride
    /// on the track, over only what the hand covered, and one undo takes
    /// both back.
    #[test]
    fn a_take_with_notes_lands_its_ride_on_the_track() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let old = [(0, 0.1), (500, 0.2), (1000, 0.6)];
        let mut seq = sequencer_with_knob(bar * 2, &old);
        add_and_select_clip(&mut seq, 0, bar * 2);
        seq.capture_clip.add_event(note_on(100));
        seq.capture_clip.add_event(note_off(300));
        ride_knob(&mut seq, KNOB, 0.1, &[(400, 0.9), (800, 1.0)], 0);
        let mut record = Record::new();

        let edit = InsertCaptureEdit::from_running_capture(&seq, CaptureFraming::Unframed).unwrap();
        record.edit(&mut seq, SequencerEdit::InsertCapture(edit));

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![100]);
        assert_eq!(seq.selected_clip().unwrap().events().len(), 2);
        let landed = vec![(0, 0.1), (400, 0.9), (800, 1.0), (1000, 0.6)];
        assert_eq!(cutoff(&seq), landed);

        record.undo(&mut seq);
        assert_eq!(cutoff(&seq), old);
        assert!(seq.selected_clip().unwrap().events().is_empty());
        record.redo(&mut seq);
        assert_eq!(cutoff(&seq), landed);
    }

    /// The same without a lead clip: the new clip takes the notes.
    #[test]
    fn a_new_clips_commit_lands_the_ride_too() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = sequencer_with_knob(bar * 2, &[]);
        seq.capture_clip.add_event(note_on(100));
        seq.capture_clip.add_event(note_off(300));
        ride_knob(&mut seq, KNOB, 0.2, &[(bar, 0.3), (bar + 400, 0.9)], 0);
        let mut record = Record::new();

        let edit = CommitClipEdit::from_running_capture(&seq, None).unwrap();
        record.edit(&mut seq, SequencerEdit::CommitClip(edit));

        assert_eq!(seq.tracks()[0].clips().len(), 1);
        assert_eq!(
            cutoff(&seq),
            vec![(0, 0.2), (bar, 0.3), (bar + 400, 0.9)],
            "the value from before the first turn holds from tick 0"
        );
        record.undo(&mut seq);
        assert!(seq.tracks()[0].clips().is_empty());
        assert!(cutoff(&seq).is_empty());
    }

    /// A ride alone needs no clip, and leaves the one it passes over alone.
    /// Linear, it lands where it was heard, jumps included.
    #[test]
    fn a_ride_alone_lands_without_a_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        for lead_clip in [false, true] {
            let mut seq = sequencer_with_knob(0, &[]);
            if lead_clip {
                add_and_select_clip(&mut seq, 0, bar);
            }
            ride_knob(&mut seq, KNOB, 0.2, &[(400, 0.9)], 0);
            seq.playback_tick.store(bar * 4, Ordering::Relaxed);
            seq.mark_ride_jump(bar * 4);
            ride_knob(&mut seq, KNOB, 0.9, &[(bar * 4 + 100, 0.5)], 0);
            let mut record = Record::new();

            let edit = land_ride(&seq, None).unwrap().unwrap();
            record.edit(&mut seq, edit);

            let landed = cutoff(&seq);
            assert_eq!(
                landed,
                vec![(0, 0.2), (400, 0.9), (bar * 4, 0.9), (bar * 4 + 100, 0.5)],
                "what the knob stood at was heard where playback jumped to"
            );
            assert_eq!(seq.tracks()[0].clips().len(), usize::from(lead_clip));
            assert!(
                land_ride(&seq, None).unwrap().is_none(),
                "the commit spent the buffer"
            );
            record.undo(&mut seq);
            assert!(cutoff(&seq).is_empty());
            record.redo(&mut seq);
            assert_eq!(cutoff(&seq), landed);
        }
    }

    /// Looping, only the pass holding the last move lands, at the loop's
    /// own ticks.
    #[test]
    fn a_looping_ride_alone_lands_its_last_pass() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = sequencer_with_knob(bar, &[(0, 0.5)]);
        ride_knob(&mut seq, KNOB, 0.5, &[(400, 0.9)], 0);
        wrap_loop(&mut seq);
        ride_knob(&mut seq, KNOB, 0.5, &[(700, 0.1)], bar);

        let mut edit = land_ride(&seq, None).unwrap().unwrap();
        edit.edit(&mut seq);

        assert_eq!(cutoff(&seq), vec![(0, 0.5), (700, 0.1)]);
    }

    /// A knob put on another parameter under the hand is let go of: put back
    /// later, the old one isn't held through the next take, which would
    /// flatten its automation.
    #[test]
    fn a_knob_reassigned_while_held_is_not_held_into_the_next_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let moves = [(0, 0.5), (700, 0.1)];
        let mut seq = sequencer_with_knob(bar, &moves);
        let (track_idx, knob) = KNOB;
        let assigned = *seq.tracks()[track_idx].knobs();
        seq.hold_knob(track_idx, knob, Some(0.9), 0);
        seq.tracks_mut()[track_idx].set_knob(knob, Some(test_param(9)));
        seq.release_knob(track_idx, knob, 10);
        seq.set_track_knobs(track_idx, assigned);

        seq.reset_capture();
        assert!(seq.taken_ride().is_empty());

        // One still under the hand is.
        seq.hold_knob(track_idx, knob, Some(0.9), 20);
        seq.reset_capture();
        assert!(!seq.taken_ride().is_empty());
    }

    /// A marquee limits the ride to what was heard inside it, over a clip or
    /// not, and one over none of it is refused.
    #[test]
    fn a_marquee_limits_the_ride() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = sequencer_with_knob(bar * 4, &[(0, 0.5)]);
        ride_knob(
            &mut seq,
            KNOB,
            0.5,
            &[(400, 0.6), (bar + 100, 0.7), (bar * 2 + 100, 0.8)],
            0,
        );

        assert!(matches!(
            land_ride(&seq, Some((bar * 3, bar * 4))),
            Err(MarqueeRefusal::NoKnobTurned)
        ));
        let mut edit = land_ride(&seq, Some((bar, bar * 2))).unwrap().unwrap();
        edit.edit(&mut seq);
        assert_eq!(
            cutoff(&seq),
            vec![(0, 0.5), (bar, 0.6), (bar + 100, 0.7)],
            "the value it was ridden into the marquee with starts it"
        );
    }

    /// A marquee that misses the lead clip still frames a ride alone: knob
    /// moves need no clip.
    #[test]
    fn a_marquee_outside_the_lead_clip_frames_a_ride_alone() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = sequencer_with_knob(bar * 4, &[]);
        add_and_select_clip(&mut seq, 0, bar);
        ride_knob(&mut seq, KNOB, 0.5, &[(bar * 2, 0.6)], 0);
        let marquee = (bar * 2, bar * 3);
        let framed = |seq: &Sequencer| {
            seq.capture_framing(Some(CaptureFrame::Marquee(rect(
                marquee.0, marquee.1, 0, 0,
            ))))
        };
        assert_eq!(framed(&seq), Ok(CaptureFraming::KnobMoves { marquee }));

        seq.capture_clip.add_event(note_on(100));
        assert_eq!(framed(&seq), Err(MarqueeRefusal::OutsideClip));
    }

    /// A take played while stopped has no place in time, so it drops its
    /// knob turns; its wheels stay (decision 14).
    #[test]
    fn a_stopped_take_drops_its_knob_turns_and_keeps_its_wheels() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = sequencer_with_knob(bar * 2, &[]);
        seq.running.store(false, Ordering::Relaxed);
        for tick in [0, bar / 2, bar, bar + bar / 2] {
            seq.capture_clip.add_event(note_on(tick));
            seq.capture_clip.add_event(mod_at(tick + 100, 50));
            seq.capture_clip.add_event(note_off(tick + 200));
        }
        ride_knob(&mut seq, KNOB, 0.2, &[(bar / 4, 0.5)], 0);
        assert!(seq.taken_ride().is_empty());

        let (_, clip) = seq.build_stopped_capture_clip(None).unwrap();
        assert!(!wheel_moves(clip.events()).is_empty());
        let mut edit: SequencerEdit = CommitClipEdit::from_stopped_capture(&seq, None)
            .unwrap()
            .into();
        edit.edit(&mut seq);
        assert!(cutoff(&seq).is_empty());
    }

    /// A turn lands where it was heard: its input stamp is a little behind
    /// playback by the time it is read, and the clock loops ahead of it.
    #[test]
    fn a_turns_stamp_places_it_behind_playback() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = sequencer_with_knob(bar, &[(0, 0.5)]);
        seq.begin_running_take(0);
        wrap_loop(&mut seq);
        wrap_loop(&mut seq);
        seq.playback_tick.store(400, Ordering::Relaxed);
        seq.hold_knob(0, 0, Some(0.5), bar * 2 + 395);
        seq.turn_knob(0, 0, 0.8, bar * 2 + 397);
        seq.release_knob(0, 0, bar * 2 + 398);

        let mut edit = land_ride(&seq, None).unwrap().unwrap();
        edit.edit(&mut seq);
        assert_eq!(cutoff(&seq), vec![(0, 0.5), (395, 0.5), (397, 0.8)]);
    }

    /// A move outside a turn is a preset the plugin loaded, not the hand:
    /// it counts for the unsaved prompt, since the knob moved, but no take
    /// keeps it.
    #[test]
    fn a_move_with_no_turn_is_counted_but_not_captured() {
        let mut seq = sequencer_with_knob(1920, &[]);
        seq.turn_knob(0, 0, 0.5, 100);
        assert!(seq.taken_ride().is_empty());
        assert_eq!(seq.tracks()[0].knobs_by_hand()[0], Some(0.5));
    }

    /// A parameter with no knob reaches nothing to record: the view only
    /// sends a knob's turns, and a knob with no parameter records none.
    #[test]
    fn a_knob_with_no_parameter_records_nothing() {
        let mut seq = sequencer_with_knob(1920, &[]);
        seq.hold_knob(0, 3, Some(0.1), 100);
        seq.turn_knob(0, 3, 0.5, 110);
        assert!(seq.taken_ride().is_empty());
    }

    /// What lands is the selected track's: another track's knob is left out.
    #[test]
    fn another_tracks_turn_does_not_land() {
        let mut seq = sequencer_with_knob(1920, &[]);
        let mut knobs = UNASSIGNED_KNOBS;
        knobs[0] = Some(CUTOFF);
        seq.set_track_knobs(1, knobs);
        seq.hold_knob(1, 0, Some(0.1), 100);
        seq.turn_knob(1, 0, 0.5, 110);
        assert!(seq.taken_ride().is_empty());
    }

    /// A knob reassigned since the turn: its old parameter lands nowhere.
    #[test]
    fn a_turn_of_a_parameter_no_knob_holds_now_is_dropped() {
        let mut seq = sequencer_with_knob(1920, &[]);
        ride_knob(&mut seq, KNOB, 0.2, &[(400, 0.9)], 0);
        assert!(!seq.taken_ride().is_empty());
        seq.set_track_knobs(0, UNASSIGNED_KNOBS);
        assert!(seq.taken_ride().is_empty());
    }

    /// The capture buffer takes a wheel move off the input like a note.
    #[test]
    fn a_wheel_move_reaches_the_capture_buffer() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);

        seq.handle_midi_input(&[0xE0, 0x00, 0x50], 300);

        let ticks = |clip: &Clip| -> Vec<i32> { clip.events().iter().map(Event::tick).collect() };
        assert_eq!(ticks(&seq.capture_clip), vec![300]);
    }

    /// Regression: committing used to select the note at the clip cursor
    /// whenever the cursor fell inside the inserted span — invisibly, since
    /// nothing published it. A commit never changes the selection: with
    /// nothing selected before, nothing is selected after, not even the new
    /// notes. The captured note sits exactly on the cursor (tick 0), the one
    /// case the old code fired in.
    #[test]
    fn insert_running_capture_selects_nothing_when_nothing_was_selected() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);

        seq.capture_clip.add_event(note_on(0));
        seq.capture_clip.add_event(note_off(300));

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![0]);
        assert!(seq.selected_clip().unwrap().selected_event_ids().is_empty());
    }

    /// Regression: the same commit used to *replace* an existing selection
    /// with the note at the cursor. Whatever was selected before a commit
    /// stays selected after it, and only that.
    #[test]
    fn insert_running_capture_keeps_an_existing_selection() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);
        let existing = note_on(bar);
        let existing_id = existing.id();
        {
            let clip = seq.selected_clip_mut().unwrap();
            clip.add_event(existing);
            clip.add_event(note_off(bar + 300));
            clip.sort_events_by_tick();
            clip.calculate_note_lengths();
            clip.select_event(Some(existing_id));
        }

        seq.capture_clip.add_event(note_on(0));
        seq.capture_clip.add_event(note_off(300));

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![0, bar]);
        assert_eq!(
            seq.selected_clip().unwrap().selected_event_ids(),
            vec![existing_id]
        );
    }

    /// Cursor at clip start: a bar-1 note is inserted at bar 1 (clip_offset = 0).
    #[test]
    fn insert_running_capture_bar1_note_at_clip_start() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let clip_start = bar * 3; // clip at bar 4
        let mut seq = make_sequencer(clip_start, bar * 2);
        add_and_select_clip(&mut seq, clip_start, bar * 2);

        // Cursor at clip start — clip_offset will be 0.
        move_cursor(&mut seq, clip_start);

        // Note played at clock_tick == clip_start + 600 (bar 1 of the clip).
        seq.capture_clip.add_event(note_on(clip_start + 600));
        seq.capture_clip.add_event(note_off(clip_start + 900));

        seq.insert_running_capture().unwrap();

        let clip = seq.selected_clip().unwrap();
        let on_tick = clip
            .events()
            .iter()
            .find(|e| e.event_type() == Some(EventType::NoteOn))
            .unwrap()
            .tick();

        assert!(
            on_tick < bar,
            "bar-1 note must be in bar 1 of clip, got tick {on_tick}"
        );
    }

    /// Regression: a clip whose left edge was dragged in keeps its events but
    /// starts its region past them (non-destructive trim), so its first
    /// arrangement tick is event tick `region.start`, not 0. The commit used to
    /// shift notes by the cursor's offset from the clip start alone, landing
    /// them *before* the region — kept, but never played or drawn.
    #[test]
    fn insert_running_capture_lands_inside_a_left_trimmed_region() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        // Was bar 2..4 (region 0..2 bars); the left edge dragged in a bar
        // leaves bar 3..4 with region 1..2 bars.
        let clip_start = bar * 2;
        let mut seq = make_sequencer(clip_start, bar);
        add_and_select_clip(&mut seq, bar, bar * 2);
        assert!(seq.resize_selected_clip_region_start_to_tick(clip_start));
        assert_eq!(seq.selected_clip_region_start(), Some(bar));

        move_cursor(&mut seq, clip_start);
        seq.capture_clip.add_event(note_on(clip_start + 600));
        seq.capture_clip.add_event(note_off(clip_start + 900));

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![bar + 600]);
    }

    /// Cursor at clip start: a bar-2 note is inserted at bar 2 of a 2-bar clip.
    #[test]
    fn insert_running_capture_bar2_note_at_clip_start() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let clip_start = bar * 3; // clip at bar 4
        let mut seq = make_sequencer(clip_start, bar * 2);
        add_and_select_clip(&mut seq, clip_start, bar * 2);

        move_cursor(&mut seq, clip_start);

        let note_tick = clip_start + bar + 600; // bar 2 of the clip
        seq.capture_clip.add_event(note_on(note_tick));
        seq.capture_clip.add_event(note_off(note_tick + 300));

        seq.insert_running_capture().unwrap();

        let clip = seq.selected_clip().unwrap();
        let on_tick = clip
            .events()
            .iter()
            .find(|e| e.event_type() == Some(EventType::NoteOn))
            .unwrap()
            .tick();

        assert!(
            on_tick >= bar && on_tick < bar * 2,
            "bar-2 note must be in bar 2 of clip, got tick {on_tick}"
        );
    }

    /// An overdub lands the last pass where it was heard, wherever the
    /// cursors are: the cursors a bar into a 2-bar clip, the post-wrap note
    /// at a phase before them lands at its phase, and the pass before it
    /// (one note) is not the take.
    #[test]
    fn insert_running_capture_lands_notes_before_the_cursor_phase() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let clip_start = bar * 3;
        let mut seq = make_sequencer(clip_start, bar * 2);
        add_and_select_clip(&mut seq, clip_start, bar * 2);
        move_cursor(&mut seq, clip_start + bar);

        seq.capture_clip.add_event(note_on(clip_start + bar + 600));
        seq.capture_clip.add_event(note_off(clip_start + bar + 900));
        seq.capture_clip
            .add_event(note_on(clip_start + bar * 2 + 100));
        seq.capture_clip
            .add_event(note_off(clip_start + bar * 2 + 400));

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![100]);
    }

    /// Regression (knobs.stev, 2026-10-31): a clip cursor left a few ticks
    /// inside the clip's end — where Enter's tempo fit could leave it after
    /// `]` — anchored every take there, and everything played before it was
    /// dropped: a knob turn landed nothing. The clip cursor plays no part.
    #[test]
    fn insert_running_capture_ignores_a_clip_cursor_near_the_end() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);
        seq.set_selected_clip_cursor_tick(bar * 2 - 16);
        for event in [
            note_on(600),
            note_off(900),
            cc_at(bar + 100, 14, 30),
            cc_at(bar + 200, 14, 60),
        ] {
            seq.capture_clip.add_event(event);
        }

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![600]);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (bar + 100, vec![0xB0, 14, 30]),
                (bar + 200, vec![0xB0, 14, 60])
            ]
        );
    }

    /// A loop starting inside the clip: the take lands from the loop's
    /// start, where playback goes through the clip, not from the clip's.
    #[test]
    fn insert_running_capture_into_a_clip_longer_than_the_loop_lands_at_the_loop() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(bar * 2, bar); // loop over bar 3
        add_and_select_clip(&mut seq, 0, bar * 4);
        seq.set_selected_clip_cursor_tick(0);
        seq.capture_clip.add_event(note_on(bar * 2 + 600));
        seq.capture_clip.add_event(note_off(bar * 2 + 900));

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![bar * 2 + 600]);
    }

    /// A 2-bar clip inside a 4-bar arranger loop, cursor at the clip start:
    /// notes played past the clip's span (bars 2-3 of the same pass) are
    /// dropped, not slid back into the clip.
    #[test]
    fn insert_running_capture_drops_notes_played_past_the_clip_span() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 4);
        add_and_select_clip(&mut seq, 0, bar * 2);
        move_cursor(&mut seq, 0);

        seq.capture_clip.add_event(note_on(600));
        seq.capture_clip.add_event(note_off(900));
        seq.capture_clip.add_event(note_on(bar * 3 + 600));
        seq.capture_clip.add_event(note_off(bar * 3 + 900));

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![600]);
    }

    /// Regression: the insert anchored on the arranger cursor, which `⌥Space`
    /// leaves where it was. A 4-bar clip under a 4-bar loop, the arranger
    /// cursor at bar 3, the take played from the clip cursor at bar 2 with
    /// `⌥Space`: its notes in bars 2–3 sat at phases before the arranger
    /// cursor and were all dropped. Neither cursor anchors the take now.
    #[test]
    fn insert_running_capture_ignores_the_arranger_cursor() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 4);
        add_and_select_clip(&mut seq, 0, bar * 4);
        move_cursor(&mut seq, bar * 2);
        seq.set_selected_clip_cursor_tick(bar);

        seq.capture_clip.add_event(note_on(bar + 600));
        seq.capture_clip.add_event(note_off(bar + 900));
        seq.capture_clip.add_event(note_on(bar * 2 + 600));
        seq.capture_clip.add_event(note_off(bar * 2 + 900));

        seq.insert_running_capture().unwrap();

        assert_eq!(
            selected_clip_note_on_ticks(&seq),
            vec![bar + 600, bar * 2 + 600]
        );
    }

    /// Returns `None` on empty capture buffer.
    #[test]
    fn insert_running_capture_returns_none_on_empty_capture() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let clip_start = bar * 3;
        let mut seq = make_sequencer(clip_start, bar * 2);
        add_and_select_clip(&mut seq, clip_start, bar * 2);

        move_cursor(&mut seq, clip_start);

        assert!(seq.insert_running_capture().is_none());
    }

    /// Capture buffer is cleared after a successful commit.
    #[test]
    fn insert_running_capture_clears_capture_buffer() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let clip_start = bar * 3;
        let mut seq = make_sequencer(clip_start, bar * 2);
        add_and_select_clip(&mut seq, clip_start, bar * 2);

        move_cursor(&mut seq, clip_start);

        seq.capture_clip.add_event(note_on(clip_start + 600));
        seq.capture_clip.add_event(note_off(clip_start + 900));

        seq.insert_running_capture().unwrap();

        assert!(
            seq.capture_clip.events().is_empty(),
            "capture buffer must be empty after commit"
        );
    }

    /// The running insert is one undo step: undo takes the notes back out,
    /// redo puts the same ones back, and the buffer stays cleared.
    #[test]
    fn insert_running_capture_is_undoable() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let clip_start = bar * 3;
        let mut seq = make_sequencer(clip_start, bar * 2);
        add_and_select_clip(&mut seq, clip_start, bar * 2);
        move_cursor(&mut seq, clip_start);
        seq.capture_clip.add_event(note_on(clip_start + 600));
        seq.capture_clip.add_event(note_off(clip_start + 900));

        let mut record: Record<SequencerEdit> = Record::new();
        let edit = InsertCaptureEdit::from_running_capture(&seq, CaptureFraming::Unframed).unwrap();
        record.edit(&mut seq, SequencerEdit::InsertCapture(edit));
        assert_eq!(selected_clip_note_on_ticks(&seq), vec![600]);

        record.undo(&mut seq);
        assert!(seq.selected_clip().unwrap().events().is_empty());
        assert!(seq.capture_clip.events().is_empty());

        record.redo(&mut seq);
        assert_eq!(selected_clip_note_on_ticks(&seq), vec![600]);
    }

    // --- a take outside the loop: the clock's numbering vs. the cursor's ---

    /// Feeds one note (on at `playback + 600`, off 300 later) through the real
    /// input dispatch while running, stamping its `position` `clock_ahead`
    /// ticks ahead of playback — the free-running clock after some loop
    /// passes, which only ever matches playback's phase.
    fn play_note_with_clock_ahead(seq: &mut Sequencer, playback: i32, clock_ahead: i32) {
        seq.running.store(true, Ordering::Relaxed);
        for (offset, message) in [(600, [0x90, 60, 100]), (900, [0x80, 60, 0])] {
            input_at(
                seq,
                message,
                playback + offset,
                playback + offset + clock_ahead,
            );
        }
    }

    /// Regression: a take into a clip outside the loop region — a linear
    /// take — committed nothing. The clock sat whole loops ahead of the
    /// cursor, and a linear window starts at the anchor itself, so it missed
    /// every note. Since the clip view stopped looping the transport on its
    /// clip, this is any take in a clip the loop doesn't cover.
    #[test]
    fn insert_running_capture_outside_the_loop_finds_the_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2); // loop [0, 2b)
        let clip_start = bar * 2; // the clip at bar 3..5, past the loop
        add_and_select_clip(&mut seq, clip_start, bar * 2);
        move_cursor(&mut seq, clip_start);

        // Seven loop passes ahead, plus three ticks of input latency.
        play_note_with_clock_ahead(&mut seq, clip_start, bar * 2 * 7 + 3);
        assert!(!seq.playback_is_looping(), "the take must be linear");

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![603]);
    }

    /// The same for a new clip: a linear take outside the loop is placed and
    /// content-sized from the cursor, not from wherever the clock's numbering
    /// happens to be.
    #[test]
    fn commit_clip_to_track_outside_the_loop_finds_the_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2); // loop [0, 2b)
        seq.cursor_tick.store(bar * 4, Ordering::Relaxed);

        play_note_with_clock_ahead(&mut seq, bar * 4, bar * 2 * 5 - 2);

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!((meta.start_tick, meta.end_tick), (bar * 4, bar * 5));
        assert_eq!(last_clip_note_on_ticks(&seq), vec![598]);
    }

    /// Clearing the buffer forgets the offset: the next take measures its own.
    #[test]
    fn reset_capture_forgets_the_clock_offset() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        play_note_with_clock_ahead(&mut seq, bar * 4, bar * 2 * 3);
        assert_eq!(seq.capture_clock_shift(), bar * 2 * 3);

        seq.reset_capture();

        assert_eq!(seq.capture_clock_shift(), 0);
    }

    // --- notes held into a running take ---

    /// Feeds `message` through the real input dispatch, stamped `clock`, with
    /// playback at `playback`.
    fn input_at(seq: &mut Sequencer, message: [u8; 3], playback: i32, clock: i32) {
        seq.playback_tick.store(playback, Ordering::Relaxed);
        seq.handle_midi_input(&message, clock);
    }

    /// Presses `notes` while stopped, at their clock ticks, then starts the
    /// transport from the cursor as Space does.
    fn hold_then_start(seq: &mut Sequencer, notes: &[(u8, i32)]) {
        let cursor = seq.cursor_tick();
        for &(note, clock) in notes {
            input_at(seq, [0x90, note, 100], cursor, clock);
        }
        seq.begin_running_take(cursor);
        seq.running.store(true, Ordering::Relaxed);
    }

    /// `(tick, note, length)` of each note-on in `clip`, sorted.
    fn notes_of(clip: &Clip) -> Vec<(i32, u8, i32)> {
        let mut notes: Vec<_> = clip
            .events()
            .iter()
            .filter(|e| e.event_type() == Some(EventType::NoteOn))
            .map(|e| (e.tick(), e.note_number().unwrap(), e.end_tick() - e.tick()))
            .collect();
        notes.sort_unstable();
        notes
    }

    /// `(tick, note)` of each note-on in `clip`, sorted.
    fn ons_of(clip: &Clip) -> Vec<(i32, u8)> {
        notes_of(clip)
            .into_iter()
            .map(|(tick, note, _)| (tick, note))
            .collect()
    }

    /// Regression: a chord held before the transport started lost its
    /// note-ons (the start emptied the buffer), so a commit before the first
    /// wrap left it out. It lands on the cursor, rolled as it was pressed,
    /// each note held as long as it really was.
    #[test]
    fn a_chord_held_before_the_start_commits_at_the_cursor_with_its_spread() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        hold_then_start(&mut seq, &[(60, 50_000), (64, 50_030), (67, 50_060)]);

        // Five loops ahead, plus input latency.
        let ahead = bar * 2 * 5 + 2;
        seq.ticks_into_take = 1000;
        for note in [60, 64, 67] {
            input_at(&mut seq, [0x80, note, 0], 1000, 1000 + ahead);
        }
        input_at(&mut seq, [0x90, 62, 100], 1200, 1200 + ahead);
        input_at(&mut seq, [0x80, 62, 0], 1400, 1400 + ahead);

        seq.commit_clip_to_track().unwrap();

        // The chord's start drops the input latency; its releases and the
        // played note keep it, as every played note does.
        assert_eq!(
            notes_of(last_clip(&seq)),
            vec![(0, 60, 1002), (30, 64, 972), (60, 67, 942), (1202, 62, 200)]
        );
    }

    /// A note added long after the first lands at most a quarter after it,
    /// and a chord still held at the commit, with no input since the start,
    /// commits too.
    #[test]
    fn held_notes_spread_at_most_a_quarter_and_commit_while_still_held() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        hold_then_start(&mut seq, &[(60, 50_000), (64, 50_000 + time::PPQN * 3)]);

        seq.commit_clip_to_track().unwrap();

        assert_eq!(
            ons_of(last_clip(&seq)),
            vec![(0, 60), (config::HELD_NOTE_SPREAD_TICKS, 64)]
        );
    }

    /// Only what is still held at the start is carried: a note released
    /// before it stays out of the take.
    #[test]
    fn a_note_released_before_the_start_is_not_held_into_the_take() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        input_at(&mut seq, [0x90, 60, 100], 0, 50_000);
        input_at(&mut seq, [0x80, 60, 0], 0, 50_100);
        hold_then_start(&mut seq, &[(64, 50_200)]);

        seq.commit_clip_to_track().unwrap();

        assert_eq!(ons_of(last_clip(&seq)), vec![(0, 64)]);
    }

    /// The held chord belongs to the first pass: once the loop has wrapped
    /// and a later pass holds the last note, the commit keeps that pass
    /// alone, as for any note played in an earlier pass.
    #[test]
    fn a_wrap_leaves_the_held_chord_in_the_first_pass() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        hold_then_start(&mut seq, &[(60, 50_000)]);

        // The clock three loops ahead at the start, one more after the wrap.
        let ahead = bar * 2 * 3;
        seq.ticks_into_take = 500;
        input_at(&mut seq, [0x80, 60, 0], 500, 500 + ahead);
        let wrapped = bar * 2 + 200;
        input_at(&mut seq, [0x90, 62, 100], 200, wrapped + ahead);
        input_at(&mut seq, [0x80, 62, 0], 400, wrapped + 200 + ahead);

        seq.commit_clip_to_track().unwrap();

        assert_eq!(notes_of(last_clip(&seq)), vec![(200, 62, 200)]);
    }

    /// A chord held through the wrap, its release the take's first input:
    /// it still starts on the cursor in the first pass — the clock offset at
    /// the release is a loop more than at the start, and the chord is placed
    /// by the start's.
    #[test]
    fn a_chord_released_after_the_wrap_still_starts_the_first_pass() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let loop_len = bar * 2;
        let mut seq = make_sequencer(0, loop_len);
        hold_then_start(&mut seq, &[(60, 50_000)]);

        let ahead = loop_len * 3;
        seq.ticks_into_take = loop_len + 300;
        input_at(&mut seq, [0x80, 60, 0], 300, loop_len + 300 + ahead);

        seq.commit_clip_to_track().unwrap();

        // Held across the wrap, so closed at the loop's end.
        assert_eq!(notes_of(last_clip(&seq)), vec![(0, 60, loop_len - 1)]);
    }

    /// A linear take (loop off, cursor past the region) starts its held
    /// chord on the cursor too, the clip placed there.
    #[test]
    fn a_linear_take_starts_its_held_chord_on_the_cursor() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.loop_enabled.store(false, Ordering::Relaxed);
        move_cursor(&mut seq, bar * 4);
        hold_then_start(&mut seq, &[(60, 50_000), (64, 50_020)]);
        assert!(!seq.playback_is_looping(), "the take must be linear");

        let ahead = bar * 2 * 7;
        seq.ticks_into_take = 900;
        for note in [60, 64] {
            input_at(
                &mut seq,
                [0x80, note, 0],
                bar * 4 + 900,
                bar * 4 + 900 + ahead,
            );
        }

        let meta = seq.commit_clip_to_track().unwrap();

        assert_eq!(meta.start_tick, bar * 4);
        assert_eq!(notes_of(last_clip(&seq)), vec![(0, 60, 900), (20, 64, 880)]);
    }

    /// The wheel moves of a take started after the wheel `moves`, made
    /// while stopped before an earlier reset emptied the buffer.
    fn take_after_wheel(moves: &[[u8; 3]]) -> Vec<(i32, Vec<u8>)> {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        for &message in moves {
            input_at(&mut seq, message, 0, 40_000);
        }
        seq.reset_capture();
        hold_then_start(&mut seq, &[]);
        seq.ticks_into_take = 300;
        input_at(&mut seq, [0x90, 60, 100], 300, 300);
        input_at(&mut seq, [0x80, 60, 0], 500, 500);
        seq.commit_clip_to_track().unwrap();
        wheel_moves(last_clip(&seq).events())
    }

    /// The mod wheel the player left off its rest — even before a reset
    /// emptied the buffer — starts the take on the cursor; one back at rest
    /// adds nothing.
    #[test]
    fn a_mod_wheel_off_its_rest_is_carried_into_the_take() {
        assert_eq!(
            take_after_wheel(&[[0xB0, 1, 64]]),
            vec![(0, Controller::MOD_WHEEL.message(64))]
        );
        assert!(take_after_wheel(&[[0xB0, 1, 64], [0xB0, 1, 0]]).is_empty());
    }

    /// The bend's twin: a bend held into the take starts it on the cursor,
    /// alongside a held mod wheel; one back at centre adds nothing.
    #[test]
    fn a_bend_off_its_rest_is_carried_into_the_take() {
        assert_eq!(
            take_after_wheel(&[[0xE0, 0, 0x60], [0xB0, 1, 64]]),
            vec![
                (0, Controller::PitchBend.message(0x3000)),
                (0, Controller::MOD_WHEEL.message(64)),
            ]
        );
        assert!(take_after_wheel(&[[0xE0, 0, 0x60], [0xE0, 0, 0x40]]).is_empty());
    }

    /// The sustain pedal held down into the take starts it on the cursor,
    /// as a wheel does; one lifted adds nothing; half-pedalling is carried
    /// at its value (`archive/530-sustain-capture.md` decisions 1–2).
    #[test]
    fn a_pedal_held_down_is_carried_into_the_take() {
        assert_eq!(
            take_after_wheel(&[[0xB0, 64, 127]]),
            vec![(0, Controller::SUSTAIN.message(127))]
        );
        assert_eq!(
            take_after_wheel(&[[0xB0, 64, 40]]),
            vec![(0, Controller::SUSTAIN.message(40))]
        );
        assert!(take_after_wheel(&[[0xB0, 64, 127], [0xB0, 64, 0]]).is_empty());
    }

    /// Running with a lead clip, riding the pedal alone replaces the clip's
    /// pedal from the first press to the window's end and leaves its mod
    /// wheel; ⌘Z brings the old pedal back (`archive/530-sustain-capture.md`
    /// decision 3).
    #[test]
    fn a_running_take_of_the_pedal_alone_lands_in_the_lead_clip() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);
        let curve = vec![mod_at(0, 20), cc_at(200, 64, 127), cc_at(bar, 64, 0)];
        seq.selected_clip_mut()
            .unwrap()
            .restore_events(curve.clone());
        for event in [cc_at(400, 64, 0), cc_at(700, 64, 127)] {
            seq.capture_clip.add_event(event);
        }
        let mut record = Record::new();

        let edit = InsertCaptureEdit::from_running_capture(&seq, CaptureFraming::Unframed).unwrap();
        record.edit(&mut seq, SequencerEdit::InsertCapture(edit));

        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (0, vec![0xB0, 0x01, 20]),
                (200, vec![0xB0, 64, 127]),
                (400, vec![0xB0, 64, 0]),
                (700, vec![0xB0, 64, 127]),
            ]
        );
        record.undo(&mut seq);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            wheel_moves(&curve)
        );
    }

    /// A take with notes and no pedal leaves the clip's pedal alone.
    #[test]
    fn a_notes_only_take_leaves_the_clips_pedal() {
        let curve = vec![cc_at(0, 64, 127), cc_at(1000, 64, 0)];
        let mut seq = take_over_curve(curve.clone(), &[]);

        seq.insert_running_capture().unwrap();

        assert_eq!(selected_clip_note_on_ticks(&seq), vec![100]);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            wheel_moves(&curve)
        );
    }

    /// The held notes commit with a running `/` into a selected clip too.
    #[test]
    fn insert_running_capture_keeps_a_chord_held_before_the_start() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);
        hold_then_start(&mut seq, &[(60, 50_000), (64, 50_040)]);
        seq.ticks_into_take = 600;
        for note in [60, 64] {
            input_at(&mut seq, [0x80, note, 0], 600, 600 + bar * 2 * 4);
        }

        seq.insert_running_capture().unwrap();

        assert_eq!(
            ons_of(seq.selected_clip().unwrap()),
            vec![(0, 60), (40, 64)]
        );
    }

    #[test]
    fn is_note_on_treats_velocity_zero_as_a_note_off() {
        assert!(is_note_on(&[0x93, 60, 1]));
        assert!(!is_note_on(&[0x90, 60, 0]));
        assert!(!is_note_on(&[0x80, 60, 64]));
        assert!(!is_note_on(&[0xB0, 7, 100]));
        assert!(!is_note_on(&[0x90]));
    }

    // --- capture_events_to_insert ---

    /// Positive offset shifts events correctly into clip-local space.
    #[test]
    fn capture_events_to_insert_positive_offset_shifts_into_clip_space() {
        let bar = Meter::FOUR_FOUR.bar_ticks();

        // Capture: note-on at 600, note-off at 900 (both relative to region_start after crop).
        let mut capture = Clip::new();
        capture.add_event(note_on(600));
        capture.add_event(note_off(900));
        capture.sort_events_by_tick();
        capture.calculate_note_lengths();

        // clip_offset = region_start (bar) - clip.start_tick (0) = bar
        let clip_offset = bar;
        let events = Sequencer::capture_events_to_insert(&capture, clip_offset, bar * 2);

        let on_tick = events
            .iter()
            .find(|e| e.event_type() == Some(EventType::NoteOn))
            .expect("NoteOn must be present")
            .tick();

        assert_eq!(
            on_tick,
            600 + bar,
            "NoteOn must be shifted by clip_offset into clip-local space"
        );
    }

    /// Zero offset (region_start == clip.start_tick()) must leave event ticks unchanged.
    #[test]
    fn capture_events_to_insert_zero_offset_preserves_ticks() {
        let bar = Meter::FOUR_FOUR.bar_ticks();

        let mut capture = Clip::new();
        capture.add_event(note_on(600));
        capture.add_event(note_off(900));
        capture.sort_events_by_tick();
        capture.calculate_note_lengths();

        let events = Sequencer::capture_events_to_insert(&capture, 0, bar * 2);

        let on_tick = events
            .iter()
            .find(|e| e.event_type() == Some(EventType::NoteOn))
            .expect("NoteOn must be present")
            .tick();

        assert_eq!(on_tick, 600, "zero offset must not shift event ticks");
    }

    // --- Track meter ---

    #[test]
    fn a_live_note_on_kicks_the_selected_tracks_meter_with_its_velocity() {
        let mut seq = test_sequencer();
        let track1 = seq.track_id_by_index(1);
        seq.select_track(track1);
        let slot = seq.tracks()[1].slot();

        assert!(!seq.kick_live_meter(&[0x80, 60, 0]));
        // A velocity-0 note-on is a note-off.
        assert!(!seq.kick_live_meter(&[0x90, 60, 0]));
        assert!(!seq.kick_live_meter(&[0xE0, 0x00, 0x60]));
        assert_eq!(seq.track_mix.last_note_on(slot), None);

        assert!(seq.kick_live_meter(&[0x90, 60, 90]));
        assert_eq!(seq.track_mix.last_note_on(slot).map(|(_, v)| v), Some(90));
        let other = seq.tracks()[0].slot();
        assert_eq!(seq.track_mix.last_note_on(other), None);
    }

    #[test]
    fn during_an_audio_export_a_live_note_kicks_no_plugin_tracks_meter() {
        // The keyboard reaches no plugin during a run; MIDI out still plays.
        let mut seq = test_sequencer();
        instrument_track_0(&mut seq);
        seq.tracks_mut()[0].add_clip(&clip_at(0, 480));
        let plan = seq.audio_export_plan(Some(rect(0, 480, 0, 0))).unwrap();
        seq.begin_audio_export(plan, PathBuf::new(), Instant::now());

        let track0 = seq.track_id_by_index(0);
        seq.select_track(track0);
        assert!(!seq.kick_live_meter(&[0x90, 60, 100]));

        let track1 = seq.track_id_by_index(1);
        seq.select_track(track1);
        assert!(seq.kick_live_meter(&[0x90, 60, 100]));
    }

    // --- The marquee frames the capture (`archive/470-marquee-capture.md`) ---

    /// One note-on a bar, 100 ticks in, for bars `0..bars`.
    fn note_each_bar(seq: &mut Sequencer, bars: i32) {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        for i in 0..bars {
            seq.capture_clip.add_event(note_on(bar * i + 100));
            seq.capture_clip.add_event(note_off(bar * i + 400));
        }
    }

    /// Looping, the marquee's span of the pass plays, at the marquee: two
    /// bars of an eight-bar loop with the cursor at its start, and the whole
    /// pass is still in the clip for the edges to reveal.
    #[test]
    fn a_looping_marquee_frames_its_span_of_the_pass_at_its_start() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        note_each_bar(&mut seq, 8);

        let (_, clip, _) = seq
            .build_committed_capture(Some((bar * 2, bar * 4)))
            .unwrap();

        assert_eq!(clip.start_tick(), bar * 2);
        assert_eq!(
            (clip.region().start(), clip.region().end()),
            (bar * 2, bar * 4)
        );
        assert_eq!(
            region_note_on_ticks(&clip),
            vec![bar * 2 + 100, bar * 3 + 100]
        );
        assert_eq!(note_on_ticks(&clip).len(), 8, "the whole pass is kept");
    }

    /// The marquee frames the pass as the loop sees it: a note anticipating
    /// the wrap belongs to the next pass's downbeat, outside a marquee over
    /// the loop's last bar, as without a marquee.
    #[test]
    fn a_marquee_over_the_last_bar_leaves_a_wrap_anticipating_note_to_the_downbeat() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.capture_clip.add_event(note_on(bar + 100));
        seq.capture_clip.add_event(note_off(bar + 400));
        let early = bar * 2 - config::LATE_NOTE_TOLERANCE_TICKS / 2;
        seq.capture_clip.add_event(note_on(early));
        seq.capture_clip.add_event(note_off(early + 300));

        let (_, clip, _) = seq.build_committed_capture(Some((bar, bar * 2))).unwrap();

        assert_eq!(
            note_on_ticks(&clip),
            vec![0],
            "the next pass, from its downbeat"
        );
        assert!(region_note_on_ticks(&clip).is_empty());
    }

    /// Looping, a marquee not inside the loop lines up with no pass: the
    /// running `/` refuses it and says why.
    #[test]
    fn a_looping_marquee_outside_the_loop_is_refused() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        seq.running.store(true, Ordering::Relaxed);
        note_each_bar(&mut seq, 2);
        let marquee = (bar, bar * 3);

        assert_eq!(
            marquee_refusal(&seq, marquee),
            Some(MarqueeRefusal::OutsideLoop {
                marquee,
                region: (0, bar * 2),
            })
        );
        assert_eq!(marquee_refusal(&seq, (0, bar)), None);
    }

    /// The refusal's footer line names both spans, off the bar lines as the
    /// ruler counts positions, so a marquee a little past the loop shows
    /// where it is.
    #[test]
    fn the_outside_loop_refusal_names_both_spans() {
        let meter = Meter::FOUR_FOUR;
        let (bar, beat) = (meter.bar_ticks(), meter.beat_ticks());
        let refusal = MarqueeRefusal::OutsideLoop {
            marquee: (bar * 164 + beat * 2, bar * 168),
            region: (bar * 164 + beat * 3, bar * 168),
        };
        assert_eq!(
            refusal.message(meter),
            "While looping, the marquee (165+2–169) must be inside the loop (165+3–169)"
        );
    }

    /// Linear, the region is the marquee's stretch of arrangement time: each
    /// note still plays where it was played, and every note is kept.
    #[test]
    fn a_linear_marquee_frames_its_span_in_arrangement_time() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        seq.loop_enabled.store(false, Ordering::Relaxed);
        for t in [bar + 100, bar * 3 + 100, bar * 5 + 100] {
            seq.capture_clip.add_event(note_on(t));
            seq.capture_clip.add_event(note_off(t + 300));
        }

        let (_, clip, _) = seq
            .build_committed_capture(Some((bar * 2, bar * 4)))
            .unwrap();

        assert_eq!(clip.start_tick(), bar * 2);
        assert_eq!(clip.region_length(), bar * 2);
        let played: Vec<i32> = region_note_on_ticks(&clip)
            .into_iter()
            .map(|t| clip.start_tick() + t - clip.region().start())
            .collect();
        assert_eq!(played, vec![bar * 3 + 100], "heard where it was played");
        assert_eq!(note_on_ticks(&clip).len(), 3, "nothing is cropped");
    }

    /// A linear marquee past the last note is still the marquee's length: a
    /// silent region, the take kept before it.
    #[test]
    fn a_linear_marquee_past_the_take_keeps_its_length() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        seq.loop_enabled.store(false, Ordering::Relaxed);
        note_each_bar(&mut seq, 2);

        let (_, clip, _) = seq
            .build_committed_capture(Some((bar * 6, bar * 9)))
            .unwrap();

        assert_eq!(clip.start_tick(), bar * 6);
        assert_eq!(clip.region_length(), bar * 3);
        assert!(region_note_on_ticks(&clip).is_empty());
        assert_eq!(note_on_ticks(&clip).len(), 2);
    }

    /// A marquee clip over a clip is refused, never shortened to the room.
    #[test]
    fn a_marquee_over_a_clip_is_refused() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 8);
        seq.running.store(true, Ordering::Relaxed);
        seq.selected_track_mut()
            .unwrap()
            .add_clip(&clip_at(bar * 3, bar));
        note_each_bar(&mut seq, 8);
        let marquee = (bar * 2, bar * 4);

        assert!(seq.build_committed_capture(Some(marquee)).is_none());
        assert_eq!(
            marquee_refusal(&seq, marquee),
            Some(MarqueeRefusal::OverlapsClip)
        );
        assert_eq!(marquee_refusal(&seq, (bar * 4, bar * 6)), None);
    }

    /// An empty buffer commits nothing, marquee or not, and isn't refused.
    #[test]
    fn a_marquee_over_an_empty_buffer_is_not_refused() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let seq = make_sequencer(0, bar * 2);
        seq.running.store(true, Ordering::Relaxed);
        assert_eq!(marquee_refusal(&seq, (bar * 4, bar * 6)), None);
        assert!(seq.build_committed_capture(Some((0, bar))).is_none());
    }

    // --- The punch-in overdub (`archive/470-marquee-capture.md` decision 9) ---

    /// A note of `pitch` from `on` to `off`.
    fn pitched_note(pitch: u8, on: i32, off: i32) -> [Event; 2] {
        [
            Event::new(on, 0, vec![0x90, pitch, 100]),
            Event::new(off, 0, vec![0x80, pitch, 0]),
        ]
    }

    /// A 2-bar loop at 0 and a 2-bar lead clip there, `events` in the
    /// capture buffer.
    fn punch_into_lead_clip(events: &[Event]) -> Sequencer {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 2);
        add_and_select_clip(&mut seq, 0, bar * 2);
        let mut buffer = events.to_vec();
        buffer.sort_by_key(Event::tick);
        for event in buffer {
            seq.capture_clip.add_event(event);
        }
        seq
    }

    /// Only the notes that start inside the marquee land, where they were
    /// heard; one running past its end is closed on its last tick.
    #[test]
    fn a_punch_in_lands_the_notes_that_start_inside_the_marquee() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let marquee = (bar / 2, bar + bar / 2);
        let mut take = Vec::new();
        take.extend(pitched_note(60, 100, 300)); // before
        take.extend(pitched_note(67, 1800, 2100)); // starts before, ends inside
        take.extend(pitched_note(62, 2000, 2400)); // inside
        take.extend(pitched_note(64, 5000, 6000)); // runs past the end
        take.extend(pitched_note(65, 6000, 6200)); // after
        let seq = punch_into_lead_clip(&take);

        let (insert, _) = seq
            .build_running_capture_insert(Some(marquee), &TakenRide::default())
            .unwrap();

        let notes: Vec<(i32, Vec<u8>)> = insert
            .events
            .iter()
            .map(|e| (e.tick(), e.midi_message().to_vec()))
            .collect();
        assert_eq!(
            notes,
            vec![
                (2000, vec![0x90, 62, 100]),
                (2400, vec![0x80, 62, 0]),
                (5000, vec![0x90, 64, 100]),
                (marquee.1 - 1, vec![0x80, 64, 0]),
            ]
        );
        assert_eq!(insert.wheel_end, marquee.1);
    }

    /// A wheel ridden through the marquee lands from its first move inside
    /// to the marquee's end, the clip's old value written back there; its
    /// moves outside are dropped.
    #[test]
    fn a_punch_in_latches_the_wheels_to_the_marquee_end() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let marquee = (bar / 2, bar + bar / 2);
        let mut seq = punch_into_lead_clip(&[
            mod_at(1000, 50),
            mod_at(2500, 90),
            mod_at(4000, 100),
            mod_at(6000, 30),
        ]);
        seq.selected_clip_mut()
            .unwrap()
            .restore_events(vec![mod_at(0, 20)]);
        let mut record = Record::new();

        let edit = InsertCaptureEdit::from_running_capture(&seq, punched_in(marquee)).unwrap();
        record.edit(&mut seq, SequencerEdit::InsertCapture(edit));

        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![
                (0, vec![0xB0, 0x01, 20]),
                (2500, vec![0xB0, 0x01, 90]),
                (4000, vec![0xB0, 0x01, 100]),
                (marquee.1, vec![0xB0, 0x01, 20]),
            ]
        );
        record.undo(&mut seq);
        assert_eq!(
            wheel_moves(seq.selected_clip().unwrap().events()),
            vec![(0, vec![0xB0, 0x01, 20])]
        );
    }

    /// A marquee over part of the clip with nothing played inside it lands
    /// nothing, so nothing enters the record.
    #[test]
    fn a_punch_in_with_nothing_inside_lands_nothing() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let seq = punch_into_lead_clip(&pitched_note(60, 100, 300));
        assert!(
            InsertCaptureEdit::from_running_capture(&seq, punched_in((bar, bar * 2))).is_none()
        );
    }

    /// `/`'s refusal of an arranger marquee over `span`, if any.
    fn marquee_refusal(seq: &Sequencer, span: (i32, i32)) -> Option<MarqueeRefusal> {
        let marquee = CaptureFrame::Marquee(rect(span.0, span.1, 0, 0));
        seq.capture_framing(Some(marquee)).err()
    }

    /// Running into the lead clip, the marquee punches in over its cut to
    /// the clip; one that misses the clip is refused, unless the buffer
    /// would land nothing; stopped, it frames nothing.
    #[test]
    fn a_marquee_into_the_lead_clip_punches_in_over_its_cut() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let framing = |seq: &Sequencer, start, end| {
            seq.capture_framing(Some(CaptureFrame::Marquee(rect(start, end, 0, 0))))
        };
        let seq = punch_into_lead_clip(&[]);
        seq.running.store(true, Ordering::Relaxed);
        assert_eq!(
            framing(&seq, bar * 3, bar * 4),
            Ok(CaptureFraming::Unframed)
        );

        let seq = punch_into_lead_clip(&pitched_note(60, 100, 300));
        seq.running.store(true, Ordering::Relaxed);
        assert_eq!(
            framing(&seq, bar * 3, bar * 4),
            Err(MarqueeRefusal::OutsideClip)
        );
        assert_eq!(
            framing(&seq, bar, bar * 4),
            Ok(CaptureFraming::PunchIn {
                span: (bar, bar * 2),
                marquee: (bar, bar * 4),
                ruler_origin: 0
            })
        );
        seq.running.store(false, Ordering::Relaxed);
        assert_eq!(
            framing(&seq, bar * 3, bar * 4),
            Ok(CaptureFraming::Unframed)
        );
    }

    /// A ride of a parameter no knob holds any more lands nothing, so a
    /// marquee outside the lead clip isn't refused over it.
    #[test]
    fn a_marquee_outside_the_lead_clip_over_unheld_knob_moves_is_not_refused() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = sequencer_with_knob(bar * 4, &[]);
        add_and_select_clip(&mut seq, 0, bar);
        ride_knob(&mut seq, KNOB, 0.2, &[(400, 0.5)], 0);
        seq.set_track_knobs(0, UNASSIGNED_KNOBS);
        let marquee = CaptureFrame::Marquee(rect(bar * 3, bar * 4, 0, 0));
        assert_eq!(
            seq.capture_framing(Some(marquee)),
            Ok(CaptureFraming::Unframed)
        );
    }

    /// The clip view's span is in the lead clip's event ticks: it maps into
    /// the arrangement through the clip's start and window, and the footer
    /// counts bars from the bar holding the window's start, as that view's
    /// ruler does. Without a lead clip it frames nothing.
    #[test]
    fn a_clip_view_span_maps_through_the_lead_clips_window() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let mut seq = make_sequencer(0, bar * 4);
        seq.running.store(true, Ordering::Relaxed);
        add_and_select_clip(&mut seq, bar * 2, bar * 2);
        seq.selected_clip_mut()
            .unwrap()
            .region_mut()
            .set_region(Some(bar + 960), Some(bar * 3 + 960));
        let span = Some(CaptureFrame::ClipSpan((bar + 960, bar * 2)));

        assert_eq!(
            seq.capture_framing(span),
            Ok(CaptureFraming::PunchIn {
                span: (bar * 2, bar * 3 - 960),
                marquee: (bar * 2, bar * 3 - 960),
                ruler_origin: bar * 2 - 960
            })
        );
        seq.select_clip(None);
        assert_eq!(seq.capture_framing(span), Ok(CaptureFraming::Unframed));
    }
}
