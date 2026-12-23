//! The controller lanes' keyboard focus (`KeyFocus::WheelLane`) and its
//! span: a press in a controller lane (a wheel's, the pedal's or a knob's)
//! places the clip cursor, drops the note selection and gives the lane the
//! keyboard, a press-drag there marks a span of the shown controller, `⌘A`
//! marks the whole curve, `Delete` clears the span — a wheel back to rest
//! (the pedal up, `InputEvent::ClearControllerSpan`), a knob's moves removed
//! from the track (`InputEvent::ClearAutomationSpan`) — `Esc` drops the span
//! and then the focus. A note command takes the keyboard back to the notes and
//! acts there ([`Action::leaves_wheel_lane`]). See `archive/380-wheel-lane.md`
//! decisions 14–19 and `archive/390-knob-panel.md` decisions 11 and 13.

use egui::Key;

use crate::core::input_event::InputEvent;
use crate::core::keymap::Action;

use super::gestures::snapped_span;
use super::*;

/// What a key does while the wheel lane has the keyboard.
#[derive(Debug, PartialEq, Eq)]
enum WheelLaneKey {
    /// Clear the span (nothing without one).
    ClearSpan,
    /// Mark the clip's whole extent.
    MarkAll,
    /// Drop the span.
    DropSpan,
    /// Give the keyboard back to the notes.
    Leave,
    /// Give the keyboard back to the notes and let the key act there.
    HandBack,
}

/// The wheel lane's keymap, by the action the keymap resolves the press to
/// (`action`): Delete notes (`Delete`/`⌫`) clears the span, Select
/// all notes (`⌘A`) marks the whole curve, whatever they are bound to; any
/// other clip-view command hands the keyboard back first
/// ([`Action::leaves_wheel_lane`]), and so does an arrow with notes
/// selected, which edits them. Esc, not a command, drops the span or, with
/// none, leaves. `None` — every other key, the transport and `W` among
/// them — falls through to the clip view as usual.
fn wheel_lane_key(
    key: Key,
    action: Option<Action>,
    has_span: bool,
    has_event_selection: bool,
) -> Option<WheelLaneKey> {
    match (key, action) {
        (Key::Escape, _) if has_span => Some(WheelLaneKey::DropSpan),
        (Key::Escape, _) => Some(WheelLaneKey::Leave),
        (Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown, _)
            if has_event_selection =>
        {
            Some(WheelLaneKey::HandBack)
        }
        (_, Some(Action::DeleteNotes)) => Some(WheelLaneKey::ClearSpan),
        (_, Some(Action::SelectAllNotes)) => Some(WheelLaneKey::MarkAll),
        (_, Some(action)) if action.leaves_wheel_lane() => Some(WheelLaneKey::HandBack),
        _ => None,
    }
}

impl Display {
    /// Whether the wheel lane has the keyboard.
    pub(in crate::view::display) fn wheel_lane_has_keyboard(&self) -> bool {
        self.key_owner() == KeyFocus::WheelLane
    }

    /// What the lower lane shows the curve of: a wheel, or a knob's
    /// parameter on the selected track — `None` for velocity.
    pub(in crate::view::display) fn clip_lane_curve(&self) -> Option<LaneCurve> {
        match self.shown_clip_lane() {
            ClipLane::Knob(knob) => self.knob_plugin_param(knob).map(LaneCurve::Param),
            lane => lane.controller().map(LaneCurve::Controller),
        }
    }

    /// The lane under the piano roll as it shows: the chosen one
    /// (`RenderState::clip_lane`), but velocity in place of a knob's lane
    /// whose knob has no parameter on the selected track — the lead clip's
    /// — since a lane belongs to a parameter (`archive/400-parameter-knobs.md`
    /// decision 14). Drawn so, not stored: back on a track whose knob there
    /// has one, its lane shows again, the choice never switched by itself
    /// (`archive/380-wheel-lane.md` decision 7).
    pub(in crate::view::display) fn shown_clip_lane(&self) -> ClipLane {
        match self.render.clip_lane {
            ClipLane::Knob(knob) if self.knob_param(knob).is_none() => ClipLane::Velocity,
            lane => lane,
        }
    }

    /// Shows `lane` under the piano roll — a gutter label, a knob or `W`.
    /// Velocity gives the keyboard back to the notes; a switch between two
    /// controllers keeps the lane's focus but drops the span, which was the
    /// other one's. The knob panel's selection is its own: a lane switch
    /// leaves it alone.
    pub(in crate::view::display) fn set_clip_lane(&mut self, lane: ClipLane) {
        if lane == self.render.clip_lane {
            return;
        }
        self.render.clip_lane = lane;
        self.clear_wheel_span();
        if lane == ClipLane::Velocity && self.key_focus == KeyFocus::WheelLane {
            self.key_focus = KeyFocus::Pane;
        }
    }

    /// Drops the note selection and the duplicate span the marquee left: a
    /// press on a surface beside the notes (a controller lane, a knob), so
    /// the `Delete` that follows can't be mistaken for one on the notes. Not
    /// in a take session, where the command behind it cancels the take.
    pub(super) fn drop_note_selection(&mut self) {
        self.gesture.duplicate_span = None;
        if self.has_event_selection() {
            self.input_event_tx
                .send(InputEvent::ClearEventSelection)
                .ok();
        }
    }

    /// A press in a wheel lane at `x`: the lane takes the keyboard, the note
    /// selection goes, and the span is dropped, anchored at the snapped tick
    /// for a drag to mark one
    /// ([`extend_wheel_span`](Self::extend_wheel_span)). Clip pane only.
    pub(super) fn begin_wheel_span(&mut self, x: f32) {
        self.key_focus = KeyFocus::WheelLane;
        self.drop_note_selection();
        self.gesture.wheel_span = None;
        self.gesture.wheel_span_anchor = Some(self.snapped_tick_at(x));
    }

    /// A drag from a wheel-lane press: the span from the anchor to the
    /// snapped tick under `x`, either way round; none while they meet. A
    /// no-op with no press. Clip pane only.
    pub(super) fn extend_wheel_span(&mut self, x: f32) {
        if let Some(anchor) = self.gesture.wheel_span_anchor {
            self.gesture.wheel_span = self.lane_span_to(anchor, x);
        }
    }

    /// A lane drag's span from `anchor` to the snapped tick under `x`,
    /// either way round, on the pointer's grid; none while they meet. The
    /// wheel lane's and the automation lane's.
    pub(super) fn lane_span_to(&self, anchor: i32, x: f32) -> Option<(i32, i32)> {
        let tick = self.snapped_tick_at(x);
        snapped_span(
            anchor.min(tick),
            anchor.max(tick),
            self.pointer_grid_ticks(),
        )
    }

    /// Drops the wheel span and any drag marking one.
    pub(in crate::view::display) fn clear_wheel_span(&mut self) {
        self.gesture.wheel_span = None;
        self.gesture.wheel_span_anchor = None;
    }

    /// The span goes with the focus: once anything else has the keyboard, a
    /// span left over is dropped. Run each frame before the input.
    pub(super) fn drop_stale_wheel_span(&mut self) {
        if self.key_focus != KeyFocus::WheelLane {
            self.clear_wheel_span();
        }
    }

    /// The key press a focus beside the notes (a wheel lane, the knob panel)
    /// reads, with the action the keymap resolves it to: `None` for anything
    /// else, and for what goes on past it — a clipboard chord, which first
    /// hands the keyboard back to the notes as a note command does, and Esc
    /// during an audio export, which goes on to cancel it.
    pub(super) fn focus_key_press(
        &mut self,
        event: &InputEvent,
    ) -> Option<(Key, KeyModifiers, Option<Action>)> {
        match *event {
            InputEvent::KeyPressed { key, .. }
                if key == Key::Escape && self.is_exporting_audio() =>
            {
                None
            }
            InputEvent::KeyPressed { key, modifiers } => {
                Some((key, modifiers, self.pressed_action(key, modifiers)))
            }
            InputEvent::Copy { .. } | InputEvent::Cut { .. } | InputEvent::Paste { .. } => {
                self.key_focus = KeyFocus::Pane;
                None
            }
            _ => None,
        }
    }

    /// Clears the shown curve from `start` to `end`, the lead clip's event
    /// ticks, as one undo step: a wheel back to rest in the clip
    /// (`InputEvent::ClearControllerSpan`), a knob's moves removed from the
    /// track there (`InputEvent::ClearAutomationSpan`).
    pub(super) fn send_clear_lane_span(&self, start: i32, end: i32) {
        let event = match self.clip_lane_curve() {
            Some(LaneCurve::Controller(controller)) => InputEvent::ClearControllerSpan {
                controller,
                start,
                end,
            },
            Some(LaneCurve::Param(param)) => {
                let (Some(track_idx), Some(offset)) = (self.knobs_track(), self.lead_clip_offset())
                else {
                    return;
                };
                InputEvent::ClearAutomationSpan {
                    track_idx,
                    param,
                    start: start + offset,
                    end: end + offset,
                }
            }
            None => return,
        };
        self.input_event_tx.send(event).ok();
    }

    /// The wheel lane's keys while it has the keyboard ([`wheel_lane_key`],
    /// read through [`focus_key_press`](Self::focus_key_press)). Returns
    /// whether it consumed `event`.
    pub(super) fn handle_wheel_lane_key(&mut self, event: &InputEvent) -> bool {
        let Some((key, _, action)) = self.focus_key_press(event) else {
            return false;
        };
        let has_span = self.gesture.wheel_span.is_some();
        match wheel_lane_key(key, action, has_span, self.has_event_selection()) {
            Some(WheelLaneKey::ClearSpan) => {
                if let Some((start, end)) = self.gesture.wheel_span.take() {
                    self.send_clear_lane_span(start, end);
                }
                true
            }
            Some(WheelLaneKey::MarkAll) => {
                // A knob's curve runs along the whole track: the stretch
                // the clip plays is what the lane is about.
                let (start, end) = match self.clip_lane_curve() {
                    Some(LaneCurve::Param(_)) => self.clip_window_for_render(),
                    _ => self.render.lead_clip_extent,
                };
                self.gesture.wheel_span = (start < end).then_some((start, end));
                true
            }
            Some(WheelLaneKey::DropSpan) => {
                self.clear_wheel_span();
                true
            }
            Some(WheelLaneKey::Leave) => {
                self.key_focus = KeyFocus::Pane;
                true
            }
            Some(WheelLaneKey::HandBack) => {
                self.key_focus = KeyFocus::Pane;
                false
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::Key;

    use super::{WheelLaneKey, wheel_lane_key};
    use crate::core::keymap::Action;

    /// Delete notes clears the span, whether there is one or not (the press
    /// is the lane's either way: it never deletes notes).
    #[test]
    fn delete_rests_the_span() {
        for has_span in [true, false] {
            assert_eq!(
                wheel_lane_key(Key::Delete, Some(Action::DeleteNotes), has_span, true),
                Some(WheelLaneKey::ClearSpan)
            );
        }
    }

    /// Esc drops the span first, then the focus.
    #[test]
    fn escape_drops_the_span_then_leaves() {
        assert_eq!(
            wheel_lane_key(Key::Escape, None, true, false),
            Some(WheelLaneKey::DropSpan)
        );
        assert_eq!(
            wheel_lane_key(Key::Escape, None, false, false),
            Some(WheelLaneKey::Leave)
        );
    }

    /// Select all notes marks the curve: the action, not a hard-coded chord.
    #[test]
    fn select_all_marks_the_curve() {
        assert_eq!(
            wheel_lane_key(Key::A, Some(Action::SelectAllNotes), false, false),
            Some(WheelLaneKey::MarkAll)
        );
    }

    /// A clip-view command hands the keyboard back
    /// (`Action::leaves_wheel_lane`); the transport stays with the lane.
    #[test]
    fn clip_commands_hand_the_keyboard_back() {
        assert_eq!(
            wheel_lane_key(Key::M, Some(Action::MuteNotes), true, true),
            Some(WheelLaneKey::HandBack)
        );
        assert_eq!(
            wheel_lane_key(Key::Space, Some(Action::TogglePlayback), true, true),
            None
        );
    }

    /// The arrows edit selected notes, so they hand back then; with none
    /// selected they move the cursor from the lane.
    #[test]
    fn arrows_hand_back_only_with_notes_selected() {
        assert_eq!(
            wheel_lane_key(Key::ArrowUp, None, false, true),
            Some(WheelLaneKey::HandBack)
        );
        assert_eq!(wheel_lane_key(Key::ArrowLeft, None, false, false), None);
    }
}
