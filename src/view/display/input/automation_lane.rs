//! The arranger's automation lane under the pointer and the keyboard
//! (`KeyFocus::AutomationLane`, `archive/730-track-automation.md` decision 31). A
//! press in the lane gives it the keyboard and drops the arranger's marquee,
//! so the `Delete` that follows can't be mistaken for one on clips; a drag
//! marks a stretch of the shown knob's curve, snapped to the arranger grid.
//! With the keyboard there: `Delete` removes the moves in the stretch (the
//! value before them holds), `⌘A` marks the whole curve, `Esc` drops the
//! stretch and then leaves; a pane command hands the keyboard back and acts
//! there ([`Action::leaves_automation_lane`]). The cursor stays where it is.

use egui::{Key, pos2};
use uuid::Uuid;

use crate::core::input_event::{InputEvent, is_pane_focus_key};
use crate::core::keymap::Action;
use crate::models::knobs::PluginParam;

use super::*;

/// A stretch marked in the automation lane, or a press about to mark one
/// (`GestureState::automation_mark`). It belongs to one curve: a change of
/// track or knob drops it (`Display::drop_stale_automation_mark`), and so
/// does another track coming to its position (an undo of a track's removal),
/// so its `Delete` never lands on the wrong track.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(in crate::view::display) struct AutomationMark {
    /// The track whose automation is marked, by position.
    track_idx: usize,
    /// That track's identity (`TrackLane::id`): a position can change
    /// hands.
    track_id: Uuid,
    /// The parameter whose curve is marked.
    param: PluginParam,
    /// The tick the press landed on, `Some` while the button is held.
    pub(in crate::view::display) anchor: Option<i32>,
    /// The stretch, `(start, end)` in arrangement ticks, never empty.
    /// `None` until a drag marks one.
    pub(in crate::view::display) span: Option<(i32, i32)>,
}

impl AutomationMark {
    /// Whether the mark is still on the lane's curve: the same track, by
    /// position and identity (`track_id` the id at its position now), and
    /// the same parameter.
    fn is_on(&self, curve: Option<(usize, PluginParam)>, track_id: Option<Uuid>) -> bool {
        curve == Some((self.track_idx, self.param)) && track_id == Some(self.track_id)
    }
}

/// What a key does while the automation lane has the keyboard.
#[derive(Debug, PartialEq, Eq)]
enum AutomationLaneKey {
    /// Remove the moves in the stretch (nothing without one).
    ClearSpan,
    /// Mark the whole curve.
    MarkAll,
    /// Drop the stretch.
    DropSpan,
    /// Give the keyboard back to the pane.
    Leave {
        /// False when the key still goes on to do its usual work.
        consumed: bool,
    },
}

/// The automation lane's keymap, by the key and the action the keymap
/// resolves it to (`action`), with a stretch marked or not (`has_span`).
/// Delete and Select all are read by action, whatever they are bound to.
/// Tab, an arrow with a modifier (the marquee's keys) and every pane command
/// hand the keyboard back and act there. `None` — the plain arrows, which
/// move the cursor and the track selection, the transport, the zoom, undo —
/// falls through to the pane as usual, the lane keeping the keyboard.
fn automation_lane_key(
    key: Key,
    modifiers: KeyModifiers,
    action: Option<Action>,
    has_span: bool,
) -> Option<AutomationLaneKey> {
    let hand_back = Some(AutomationLaneKey::Leave { consumed: false });
    match (key, action) {
        (Key::Escape, _) if has_span => Some(AutomationLaneKey::DropSpan),
        (Key::Escape, _) => Some(AutomationLaneKey::Leave { consumed: true }),
        (Key::Tab, _) if modifiers.shift || is_pane_focus_key(key, modifiers) => hand_back,
        (Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown, _)
            if modifiers.shift || modifiers.alt || modifiers.command =>
        {
            hand_back
        }
        (_, Some(Action::DeleteSelection | Action::DeleteNotes)) => {
            Some(AutomationLaneKey::ClearSpan)
        }
        (_, Some(Action::SelectAllClips | Action::SelectAllNotes)) => {
            Some(AutomationLaneKey::MarkAll)
        }
        (_, Some(action)) if action.leaves_automation_lane() => hand_back,
        _ => None,
    }
}

impl Display {
    /// Shows or hides the automation lane (`Action::ToggleAutomationLane`).
    /// Hidden, it gives the keyboard back to the pane.
    pub(super) fn toggle_automation_lane(&mut self) {
        self.render.automation_lane = !self.render.automation_lane;
        if !self.render.automation_lane && self.key_focus == KeyFocus::AutomationLane {
            self.key_focus = KeyFocus::Pane;
        }
    }

    /// The curve the lane shows: the selected track and the parameter its
    /// knob `RenderState::automation_knob` drives. `None` with no track
    /// selected or nothing on the knob.
    pub(in crate::view::display) fn automation_lane_curve(&self) -> Option<(usize, PluginParam)> {
        let param = self.knob_plugin_param(self.render.automation_knob)?;
        Some((self.knobs_track()?, param))
    }

    /// Whether `(x, y)` is in the automation lane, its header column too.
    pub(in crate::view::display) fn is_mouse_on_automation_lane(&self, x: f32, y: f32) -> bool {
        self.pane_rects()
            .automation
            .is_some_and(|lane| lane.contains(pos2(x, y)))
    }

    /// The stretch marked in the lane, if any.
    pub(in crate::view::display) fn automation_span(&self) -> Option<(i32, i32)> {
        self.gesture.automation_mark?.span
    }

    /// A press in the lane at `x`: the lane takes the keyboard, the marquee
    /// goes, and over the curve a stretch is anchored at the snapped tick
    /// for a drag to mark
    /// ([`extend_automation_span`](Self::extend_automation_span)). The
    /// header column only takes the keyboard. Arranger only.
    pub(super) fn handle_automation_lane_press(&mut self, x: f32) {
        self.key_focus = KeyFocus::AutomationLane;
        self.clear_time_selection();
        self.gesture.automation_mark = self
            .automation_lane_curve()
            .filter(|_| self.content_x_on_screen(x))
            .map(|(track_idx, param)| AutomationMark {
                track_idx,
                track_id: self.tracks[track_idx].id,
                param,
                anchor: Some(self.snapped_tick_at(x)),
                span: None,
            });
    }

    /// A drag from a press in the lane: the stretch from the anchor to the
    /// snapped tick under `x`, either way round; none while they meet. A
    /// no-op with no press held. Arranger only.
    pub(super) fn extend_automation_span(&mut self, x: f32) {
        let Some(anchor) = self.gesture.automation_anchor() else {
            return;
        };
        let span = self.lane_span_to(anchor, x);
        if let Some(mark) = &mut self.gesture.automation_mark {
            mark.span = span;
        }
    }

    /// The button came up: a stretch dragged stays marked, a click leaves
    /// none.
    pub(super) fn finish_automation_span(&mut self) {
        if let Some(mark) = &mut self.gesture.automation_mark {
            mark.anchor = None;
        }
    }

    /// Drops the mark once the lane has lost the keyboard or shows another
    /// curve, whose moves it never covered. Run each frame before the input.
    pub(super) fn drop_stale_automation_mark(&mut self) {
        let Some(mark) = self.gesture.automation_mark else {
            return;
        };
        // `key_focus`, not `key_owner`: a press from the clip view marks before
        // the sequencer has moved the focus to the arranger.
        let track_id = self.tracks.get(mark.track_idx).map(|track| track.id);
        if self.key_focus != KeyFocus::AutomationLane
            || !mark.is_on(self.automation_lane_curve(), track_id)
        {
            self.gesture.automation_mark = None;
        }
    }

    /// The lane's keys while it has the keyboard ([`automation_lane_key`]).
    /// Returns whether it consumed `event`.
    pub(super) fn handle_automation_lane_key(&mut self, event: &InputEvent) -> bool {
        let Some((key, modifiers, action)) = self.focus_key_press(event) else {
            return false;
        };
        match automation_lane_key(key, modifiers, action, self.automation_span().is_some()) {
            Some(AutomationLaneKey::ClearSpan) => {
                if let Some(AutomationMark {
                    track_idx,
                    param,
                    span: Some((start, end)),
                    ..
                }) = self.gesture.automation_mark.take()
                {
                    self.input_event_tx
                        .send(InputEvent::ClearAutomationSpan {
                            track_idx,
                            param,
                            start,
                            end,
                        })
                        .ok();
                }
                true
            }
            Some(AutomationLaneKey::MarkAll) => {
                self.mark_whole_automation();
                true
            }
            Some(AutomationLaneKey::DropSpan) => {
                self.gesture.automation_mark = None;
                true
            }
            Some(AutomationLaneKey::Leave { consumed }) => {
                self.key_focus = KeyFocus::Pane;
                consumed
            }
            None => false,
        }
    }

    /// Marks the whole shown curve, from bar 1 past its last move to the end
    /// of the arrangement, whose end the last value holds through. Nothing
    /// with no moves.
    fn mark_whole_automation(&mut self) {
        self.gesture.automation_mark =
            self.automation_lane_curve().and_then(|(track_idx, param)| {
                let &(last, _) = self.tracks[track_idx].automation.moves(param).last()?;
                Some(AutomationMark {
                    track_idx,
                    track_id: self.tracks[track_idx].id,
                    param,
                    anchor: None,
                    span: Some((0, self.arranger_last_content_tick().max(last + 1))),
                })
            });
    }
}

#[cfg(test)]
mod tests {
    use egui::Key;

    use uuid::Uuid;

    use super::{AutomationLaneKey, AutomationMark, KeyModifiers, automation_lane_key};
    use crate::core::keymap::Action;
    use crate::models::knobs::test_param;

    const PLAIN: KeyModifiers = KeyModifiers {
        shift: false,
        command: false,
        alt: false,
        ctrl: false,
    };
    const HAND_BACK: Option<AutomationLaneKey> = Some(AutomationLaneKey::Leave { consumed: false });

    /// A stretch is dropped once its track's position holds another track
    /// (an undo of a removal puts one back there), even on the same
    /// parameter: its `Delete` would land on the wrong track.
    #[test]
    fn a_mark_is_tied_to_its_track_not_its_position() {
        let (ours, theirs) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let param = test_param(7);
        let mark = AutomationMark {
            track_idx: 2,
            track_id: ours,
            param,
            anchor: None,
            span: Some((0, 960)),
        };
        assert!(mark.is_on(Some((2, param)), Some(ours)));
        assert!(!mark.is_on(Some((2, param)), Some(theirs)));
        assert!(!mark.is_on(Some((1, param)), Some(ours)));
        assert!(!mark.is_on(None, Some(ours)));
    }

    /// Delete is the lane's with a stretch or without one: it never falls
    /// through to the clips.
    #[test]
    fn delete_never_reaches_the_clips() {
        for has_span in [true, false] {
            assert_eq!(
                automation_lane_key(Key::Delete, PLAIN, Some(Action::DeleteSelection), has_span),
                Some(AutomationLaneKey::ClearSpan)
            );
        }
    }

    #[test]
    fn select_all_marks_the_curve() {
        assert_eq!(
            automation_lane_key(Key::A, PLAIN, Some(Action::SelectAllClips), false),
            Some(AutomationLaneKey::MarkAll)
        );
    }

    #[test]
    fn escape_drops_the_stretch_then_leaves() {
        assert_eq!(
            automation_lane_key(Key::Escape, PLAIN, None, true),
            Some(AutomationLaneKey::DropSpan)
        );
        assert_eq!(
            automation_lane_key(Key::Escape, PLAIN, None, false),
            Some(AutomationLaneKey::Leave { consumed: true })
        );
    }

    /// The plain arrows move the cursor and the track selection from the
    /// lane; with a modifier they are the marquee's.
    #[test]
    fn only_modified_arrows_hand_the_keyboard_back() {
        let shift = KeyModifiers {
            shift: true,
            ..PLAIN
        };
        for key in [Key::ArrowLeft, Key::ArrowUp] {
            assert_eq!(automation_lane_key(key, PLAIN, None, true), None);
            assert_eq!(automation_lane_key(key, shift, None, true), HAND_BACK);
        }
    }

    #[test]
    fn pane_commands_hand_the_keyboard_back_and_the_transport_does_not() {
        for action in [Action::DeleteTime, Action::Split] {
            assert_eq!(
                automation_lane_key(Key::E, PLAIN, Some(action), true),
                HAND_BACK
            );
        }
        for action in [Action::TogglePlayback, Action::Undo, Action::ZoomIn] {
            assert_eq!(
                automation_lane_key(Key::Space, PLAIN, Some(action), true),
                None
            );
        }
        assert_eq!(automation_lane_key(Key::Tab, PLAIN, None, true), HAND_BACK);
    }
}
