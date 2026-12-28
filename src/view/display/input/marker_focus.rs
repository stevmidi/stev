//! The arranger's marker strip under the pointer and the keyboard
//! (`KeyFocus::Markers`, `archive/600-markers.md` decisions 6–8). A press on a flag
//! selects its marker and gives the strip the keyboard; released where it
//! was, it recalls the marker as its digit does, and dragged past the latch
//! it moves it, previewed until the release commits it as one undo step. A
//! press on the strip's `MARKERS` label gives it the keyboard too. With it:
//! `Delete` removes the selected marker and selects the one before it (else
//! after), `⌘R` names it, `←`/`→` select its neighbours; `Esc` (or Tab, a
//! pane command, a click elsewhere) gives the keyboard back to the pane.
//!
//! The tempo section markers' flags sit in the same strip and take the same
//! gestures (`archive/740-tempo-sections.md` decision 3): a press selects one, a
//! drag moves it from bar line to bar line between its neighbours, `Delete`
//! merges its section into the one before. A click recalls nothing, and
//! there is no name to give.

use std::borrow::Cow;

use egui::Key;

use crate::core::input_event::{InputEvent, is_pane_focus_key};
use crate::core::keymap::Action;
use crate::models::markers::MarkerChange;
use crate::models::tempo_map::SectionChange;

use super::*;

/// What a key does while the marker strip has the keyboard.
#[derive(Debug, PartialEq, Eq)]
enum MarkerStripKey {
    /// Put back the marker being dragged; nothing is committed.
    CancelDrag,
    /// Remove the selected marker.
    Remove,
    /// Open the rename field over the selected marker; nothing on a section
    /// marker, which has no name.
    Rename,
    /// Select the flag before (`true`) or after the selected one.
    Select {
        /// Toward the start.
        before: bool,
    },
    /// Give the keyboard back to the pane.
    Leave {
        /// False when the key still goes on to do its usual work.
        consumed: bool,
    },
}

/// The marker strip's keymap, by the key and the action the keymap
/// resolves it to (`action`), with a flag drag held or not (`dragging`):
/// `Esc` cancels the drag, else leaves; Delete (`Delete`/`⌫`, whatever it is
/// bound to) removes, `⌘R` (Rename track) names; plain `←`/`→` select; Tab
/// and every pane command ([`Action::leaves_marker_strip`]) hand the
/// keyboard back and act. `None` — the digits, `⌘⌥1`–`⌘⌥9`, the transport, the
/// zoom — falls through to the pane as usual.
fn marker_strip_key(
    key: Key,
    modifiers: KeyModifiers,
    action: Option<Action>,
    dragging: bool,
) -> Option<MarkerStripKey> {
    let plain = !modifiers.command && !modifiers.alt && !modifiers.shift;
    match (key, action) {
        (Key::Escape, _) if dragging => Some(MarkerStripKey::CancelDrag),
        (Key::Escape, _) => Some(MarkerStripKey::Leave { consumed: true }),
        (Key::Tab, _) if modifiers.shift || is_pane_focus_key(key, modifiers) => {
            Some(MarkerStripKey::Leave { consumed: false })
        }
        (Key::ArrowLeft | Key::ArrowRight, _) if plain => Some(MarkerStripKey::Select {
            before: key == Key::ArrowLeft,
        }),
        (_, Some(Action::DeleteSelection | Action::DeleteNotes)) => Some(MarkerStripKey::Remove),
        (_, Some(Action::RenameTrack)) => Some(MarkerStripKey::Rename),
        (_, Some(action)) if action.leaves_marker_strip() => {
            Some(MarkerStripKey::Leave { consumed: false })
        }
        _ => None,
    }
}

impl Display {
    /// Whether `flag`'s marker is there.
    pub(in crate::view::display) fn has_flag(&self, flag: StripFlag) -> bool {
        match flag {
            StripFlag::Marker(number) => self.markers.get(number).is_some(),
            StripFlag::Section(tick) => self.tempo_map.has_change_at(tick),
        }
    }

    /// Selects `flag` and gives the marker strip the keyboard, back from the
    /// browser if it had it.
    fn select_flag(&mut self, flag: StripFlag) {
        if self.key_focus == KeyFocus::Browser {
            self.leave_browser();
        }
        self.key_focus = KeyFocus::Markers(flag);
    }

    /// A press on the marker strip at `(x, y)`, from `handle_mouse_click`:
    /// on a flag, selects its marker and holds it for a drag or a click
    /// (`begin_marker_drag`); on the `MARKERS` label beside the strip,
    /// selects the flag at or before the cursor (else the first) without
    /// moving anything. Anywhere else in the strip, the ruler's click:
    /// playback from there (`play_from_x`), the keyboard back to the pane,
    /// so the ruler and the strip are one place to click
    /// (`archive/600-markers.md` decisions 6 and 7).
    /// Hit-tested before the focus changes, with the selected flag still on
    /// top, so a press where it covers another takes it, the one that shows.
    pub(super) fn handle_marker_strip_press(&mut self, x: f32, y: f32) {
        if let Some(flag) = self.strip_flag_at(x, y) {
            self.select_flag(flag);
            self.begin_marker_drag(flag, x, y);
        } else if x < self.content_origin_x()
            && let Some(flag) = flag_at_or_before(
                &strip_order(&self.markers, &self.tempo_map),
                self.render_cursor_tick(),
            )
        {
            self.select_flag(flag);
        } else {
            self.key_focus = KeyFocus::Pane;
            self.play_from_x(x);
        }
    }

    /// Holds `flag` for a drag from `(x, y)`. Nothing moves or is
    /// recalled until the pointer moves past the latch or is released; the
    /// cursor line hides, as for the loop band's drag.
    fn begin_marker_drag(&mut self, flag: StripFlag, x: f32, y: f32) {
        let held = match flag {
            StripFlag::Marker(number) => self
                .markers
                .get(number)
                .map(|marker| (marker.tick, (0, i32::MAX))),
            StripFlag::Section(tick) => self
                .tempo_map
                .move_room(tick, self.meter())
                .map(|room| (tick, room)),
        };
        let Some((from, room)) = held else {
            return;
        };
        self.gesture.hover_cursor = None;
        self.gesture.marker_drag = Some(MarkerDrag::new(
            flag,
            (x, y),
            from,
            self.screen_x_to_tick(x),
            room,
        ));
    }

    /// Follows a held flag to the pointer at `(x, y)`: past the latch, the
    /// marker's preview moves on the zoom-adaptive arranger grid
    /// (`pointer_grid_ticks`), a section marker's on the bar lines whatever
    /// the zoom or the snap.
    pub(super) fn extend_marker_drag(&mut self, x: f32, y: f32) {
        let Some(MarkerDrag { origin, flag, .. }) = self.gesture.marker_drag else {
            return;
        };
        let pointer_tick = self.screen_x_to_tick(x);
        let grid = match flag {
            StripFlag::Marker(_) => self.pointer_grid_ticks(),
            StripFlag::Section(_) => self.meter().bar_ticks(),
        };
        let past_threshold = past_drag_threshold(origin, (x, y), Self::DRAG_THRESHOLD_PX);
        if let Some(drag) = self.gesture.marker_drag.as_mut() {
            drag.extend(pointer_tick, grid, past_threshold);
        }
    }

    /// Ends a held flag on release: a drag commits the move
    /// (`MarkerChange::Move`, one undo step; nothing when it came back to
    /// where it was), a click recalls a numbered marker as its digit does. A
    /// section marker moved stays selected at its new bar.
    pub(super) fn finish_marker_drag(&mut self) {
        let Some(drag) = self.gesture.marker_drag.take() else {
            return;
        };
        // Removed while held (`Delete` takes the press with it, but a
        // marker can go by other ways too): nothing to move or recall.
        if !self.has_flag(drag.flag) {
            return;
        }
        match (drag.flag, drag.drop_tick()) {
            (StripFlag::Marker(number), Some(tick)) => {
                self.change_marker(number, MarkerChange::Move(tick));
            }
            (StripFlag::Section(from), Some(tick)) => {
                self.change_section(from, SectionChange::Move(tick));
                if self.key_focus == KeyFocus::Markers(drag.flag) {
                    self.key_focus = KeyFocus::Markers(StripFlag::Section(tick));
                }
            }
            (StripFlag::Marker(number), None) if !drag.dragging => {
                self.input_event_tx
                    .send(InputEvent::Action(Action::RecallMarker(number)))
                    .ok();
            }
            (_, None) => {}
        }
    }

    /// Sends `change` to marker `number` (`InputEvent::ChangeMarker`, one
    /// undo step) and makes it in the view's mirror at once. The mirror is
    /// otherwise a frame or two behind (`UiEvent::MarkersChanged`), and a
    /// dropped flag flickered back to where it was before landing. The
    /// sequencer's list replaces this one when it arrives; it applies the
    /// same `Markers::change`, so the two agree.
    pub(in crate::view::display) fn change_marker(&mut self, number: u8, change: MarkerChange) {
        self.markers.change(number, &change);
        // The sequencer answers each with exactly one list, in order
        // (`follow_markers`).
        self.markers_in_flight += 1;
        self.input_event_tx
            .send(InputEvent::ChangeMarker { number, change })
            .ok();
    }

    /// [`change_marker`](Self::change_marker) for the section marker at
    /// `tick` (`InputEvent::ChangeTempoSection`): in the view's copy of the
    /// tempo map at once, by the same `TempoMap::change` as the sequencer's.
    fn change_section(&mut self, tick: i32, change: SectionChange) {
        self.tempo_map.change(tick, change);
        self.sections_in_flight += 1;
        self.input_event_tx
            .send(InputEvent::ChangeTempoSection { tick, change })
            .ok();
    }

    /// Takes the sequencer's tempo map (`UiEvent::TempoMapChanged`), the
    /// strip's selection with it: [`follow_markers`](Self::follow_markers)
    /// for the section markers ([`follow_section_selection`]).
    pub(in crate::view::display) fn follow_sections(&mut self, map: TempoMap) {
        match answer_kind(&mut self.sections_in_flight) {
            MirrorAnswer::Stale => return,
            MirrorAnswer::Own => {}
            MirrorAnswer::Other => {
                if self
                    .gesture
                    .marker_drag
                    .is_some_and(|drag| section_drag_is_stale(drag.flag, &self.tempo_map, &map))
                {
                    self.gesture.marker_drag = None;
                }
                if let KeyFocus::Markers(selected) = self.key_focus {
                    let next = follow_section_selection(
                        selected,
                        &self.tempo_map,
                        &map,
                        &self.flags_deleted,
                    );
                    self.key_focus = next.map_or(KeyFocus::Pane, KeyFocus::Markers);
                }
            }
        }
        self.tempo_map = map;
    }

    /// Takes the sequencer's markers (`UiEvent::MarkersChanged`) and moves
    /// the strip's selection with them while it has the keyboard
    /// ([`follow_marker_selection`]): an undo of a `Delete` selects the marker it
    /// brings back, so it is on top again where it overlaps, and a redo
    /// moves the selection on as the `Delete` did. The answers to the
    /// strip's own changes, which the mirror already holds, move nothing
    /// ([`answer_kind`]): one older than the mirror would read as a marker
    /// coming back.
    pub(in crate::view::display) fn follow_markers(&mut self, markers: Markers) {
        match answer_kind(&mut self.markers_in_flight) {
            MirrorAnswer::Stale => return,
            MirrorAnswer::Own => {}
            MirrorAnswer::Other => {
                if let KeyFocus::Markers(selected) = self.key_focus {
                    let next = follow_marker_selection(
                        selected,
                        &self.markers,
                        &markers,
                        &self.flags_deleted,
                    );
                    self.key_focus = next.map_or(KeyFocus::Pane, KeyFocus::Markers);
                }
            }
        }
        self.markers = markers;
    }

    /// The markers as the strip shows them: with a flag dragged, the
    /// marker at its drop, any it would replace gone — the drop's own rule,
    /// so the preview is what the release commits.
    pub(in crate::view::display) fn shown_markers(&self) -> Cow<'_, Markers> {
        match self.gesture.marker_drag {
            Some(MarkerDrag {
                flag: StripFlag::Marker(number),
                dragging: true,
                target,
                ..
            }) => {
                let mut markers = self.markers.clone();
                markers.change(number, &MarkerChange::Move(target));
                Cow::Owned(markers)
            }
            _ => Cow::Borrowed(&self.markers),
        }
    }

    /// The marker strip's keys while it has the keyboard, `flag`
    /// selected ([`marker_strip_key`]). Returns whether it consumed `event`.
    pub(super) fn handle_marker_strip_key(&mut self, flag: StripFlag, event: &InputEvent) -> bool {
        let Some((key, modifiers)) = (match *event {
            InputEvent::KeyPressed { key, modifiers } => Some((key, modifiers)),
            _ => None,
        }) else {
            return false;
        };
        let action = self.pressed_action(key, modifiers);
        // `⌘n` sets marker `n` afresh: when it comes back it is new, not an
        // undo of the strip's `Delete`, so it doesn't take the selection
        // (`follow_marker_selection`), and so for `S` and a section marker.
        // The key goes on to the pane as usual.
        let placed = match action {
            Some(Action::SetMarker(number)) => Some(StripFlag::Marker(number)),
            Some(Action::AddTempoSection) => Some(StripFlag::Section(
                self.meter()
                    .bar_line_at_or_before(self.render_cursor_tick()),
            )),
            _ => None,
        };
        self.flags_deleted
            .retain(|&deleted| Some(deleted) != placed);
        let dragging = self.gesture.marker_drag.is_some();
        match marker_strip_key(key, modifiers, action, dragging) {
            Some(MarkerStripKey::CancelDrag) => {
                self.gesture.marker_drag = None;
                true
            }
            Some(MarkerStripKey::Remove) => {
                if self
                    .gesture
                    .marker_drag
                    .is_some_and(|drag| drag.flag == flag)
                {
                    self.gesture.marker_drag = None;
                }
                self.remove_flag(flag);
                true
            }
            Some(MarkerStripKey::Rename) => {
                if let StripFlag::Marker(number) = flag {
                    self.open_marker_rename(number);
                }
                true
            }
            Some(MarkerStripKey::Select { before }) => {
                let order = strip_order(&self.markers, &self.tempo_map);
                if let Some(next) = flag_neighbour(&order, flag, before) {
                    self.key_focus = KeyFocus::Markers(next);
                }
                true
            }
            Some(MarkerStripKey::Leave { consumed }) => {
                self.key_focus = KeyFocus::Pane;
                consumed
            }
            None => false,
        }
    }

    /// `Delete`: removes `flag`'s marker and selects the one of its kind
    /// before it, else after, so chained presses never go from the numbered
    /// markers on to the tempo sections, whose removal is heard, or back.
    /// With none left the pane takes the keyboard.
    fn remove_flag(&mut self, flag: StripFlag) {
        if !self.flags_deleted.contains(&flag) {
            self.flags_deleted.push(flag);
        }
        let next = match flag {
            StripFlag::Marker(number) => {
                let next = self.markers.selected_after_removing(number);
                self.change_marker(number, MarkerChange::Remove);
                next.map(StripFlag::Marker)
            }
            StripFlag::Section(tick) => {
                let next = self.tempo_map.selected_after_removing(tick);
                self.change_section(tick, SectionChange::Remove);
                next.map(StripFlag::Section)
            }
        };
        self.key_focus = next.map_or(KeyFocus::Pane, KeyFocus::Markers);
    }
}

/// Every flag of the strip with its tick, in tick order; a section marker
/// before a numbered one on the same tick. What `←`/`→` step through.
fn strip_order(markers: &Markers, map: &TempoMap) -> Vec<(i32, StripFlag)> {
    let sections = map
        .changes()
        .iter()
        .map(|change| (change.tick, StripFlag::Section(change.tick)));
    let numbered = markers
        .as_slice()
        .iter()
        .map(|marker| (marker.tick, StripFlag::Marker(marker.number)));
    let mut order: Vec<_> = sections.chain(numbered).collect();
    order.sort_by_key(|&(tick, _)| tick);
    order
}

/// The tick of the strip's last flag, a marker's or a section's; 0 with none.
/// Both lists are in tick order.
pub(in crate::view::display) fn last_flag_tick(markers: &Markers, map: &TempoMap) -> i32 {
    let marker = markers.as_slice().last().map_or(0, |marker| marker.tick);
    let section = map.changes().last().map_or(0, |change| change.tick);
    marker.max(section)
}

/// The flag before `flag` in `order` (`before`), or the one after it.
/// `None` at either end, or when `flag` isn't there.
fn flag_neighbour(order: &[(i32, StripFlag)], flag: StripFlag, before: bool) -> Option<StripFlag> {
    let at = order.iter().position(|&(_, other)| other == flag)?;
    let at = if before { at.checked_sub(1)? } else { at + 1 };
    order.get(at).map(|&(_, other)| other)
}

/// The last flag in `order` at or before `tick`, else the first: the one a
/// click on the strip's `MARKERS` label selects (the cursor's tick). `None`
/// when there are none.
fn flag_at_or_before(order: &[(i32, StripFlag)], tick: i32) -> Option<StripFlag> {
    order
        .iter()
        .rfind(|&&(at, _)| at <= tick)
        .or_else(|| order.first())
        .map(|&(_, flag)| flag)
}

/// What a marker list or a tempo map from the sequencer is to the view's
/// mirror of it
/// ([`answer_kind`]).
#[derive(Debug, PartialEq, Eq)]
enum MirrorAnswer {
    /// The answer to one of the strip's changes, with more of them still to
    /// answer: older than the mirror, which already holds those. Dropped.
    Stale,
    /// The answer to the strip's last change: what the mirror holds.
    Own,
    /// Anything else: an undo, a redo, a set, a time edit, a load.
    Other,
}

/// Which answer the next list is, given the strip's changes not yet
/// answered (`in_flight`), counting it off. The sequencer answers each
/// change with exactly one list, in order. A list it sent on its own just
/// before a change can be taken for that change's answer; the next one then
/// reads as `Other`, which is only a selection follow on a list the mirror
/// already holds.
fn answer_kind(in_flight: &mut usize) -> MirrorAnswer {
    match *in_flight {
        0 => MirrorAnswer::Other,
        1 => {
            *in_flight = 0;
            MirrorAnswer::Own
        }
        _ => {
            *in_flight -= 1;
            MirrorAnswer::Stale
        }
    }
}

/// The selected flag after the markers go from `old` to `new`: a marker the
/// strip deleted (`deleted`) back, if exactly one marker came back (an undo
/// of a `Delete`; a new one from `⌘n` is not selected); else, when the
/// selected marker is gone (a redo of a `Delete`, an undo of a set), the
/// one before it, else after, as `Delete` picks; else the same one. `None`
/// when nothing is left to select. A selected section marker gives way only
/// to a deleted marker coming back.
fn follow_marker_selection(
    selected: StripFlag,
    old: &Markers,
    new: &Markers,
    deleted: &[StripFlag],
) -> Option<StripFlag> {
    let mut back = new
        .as_slice()
        .iter()
        .map(|marker| marker.number)
        .filter(|&number| old.get(number).is_none());
    if let (Some(number), None) = (back.next(), back.next())
        && deleted.contains(&StripFlag::Marker(number))
    {
        return Some(StripFlag::Marker(number));
    }
    let StripFlag::Marker(number) = selected else {
        return Some(selected);
    };
    if new.get(number).is_some() {
        return Some(selected);
    }
    old.selected_after_removing(number)
        .filter(|&number| new.get(number).is_some())
        .map(StripFlag::Marker)
}

/// [`follow_marker_selection`] for the section markers, which are known by
/// their tick alone: while one is still on the selected tick it stays
/// selected, so the highlight never jumps. With that one gone, as many as
/// before are the same ones, moved (an undo of a drag, a time edit), and the
/// selection keeps its place among them. When markers only went, a neighbour
/// is selected; when some went and others moved (an undo of a captured
/// performance), nothing says which one it was, and nothing is.
fn follow_section_selection(
    selected: StripFlag,
    old: &TempoMap,
    new: &TempoMap,
    deleted: &[StripFlag],
) -> Option<StripFlag> {
    if new.changes().len() == old.changes().len() + 1
        && let Some(back) = new
            .changes()
            .iter()
            .find(|change| !old.has_change_at(change.tick))
        && deleted.contains(&StripFlag::Section(back.tick))
    {
        return Some(StripFlag::Section(back.tick));
    }
    let StripFlag::Section(tick) = selected else {
        return Some(selected);
    };
    if new.has_change_at(tick) {
        return Some(selected);
    }
    if new.changes().len() == old.changes().len()
        && let Some(at) = old.position(tick)
    {
        return new
            .changes()
            .get(at)
            .map(|change| StripFlag::Section(change.tick));
    }
    let only_removed = new
        .changes()
        .iter()
        .all(|change| old.has_change_at(change.tick));
    old.selected_after_removing(tick)
        .filter(|&tick| only_removed && new.has_change_at(tick))
        .map(StripFlag::Section)
}

/// Whether a held drag of `flag` no longer fits once the tempo map goes from
/// `old` to `new`: a section marker's drag knows it by its tick and has its
/// room from the press, so any section marker placed, moved or gone (an
/// undo with the button down) ends it, or the drop could move another one.
/// A tempo change alone doesn't, nor does a numbered marker's drag mind.
fn section_drag_is_stale(flag: StripFlag, old: &TempoMap, new: &TempoMap) -> bool {
    let ticks =
        |map: &TempoMap| -> Vec<i32> { map.changes().iter().map(|change| change.tick).collect() };
    matches!(flag, StripFlag::Section(_)) && ticks(old) != ticks(new)
}

#[cfg(test)]
mod tests {
    use egui::Key;

    use super::StripFlag::{Marker, Section};
    use super::{
        MarkerStripKey, MirrorAnswer, answer_kind, flag_at_or_before, flag_neighbour,
        follow_marker_selection, follow_section_selection, last_flag_tick, marker_strip_key,
        section_drag_is_stale, strip_order,
    };
    use crate::core::input_event::KeyModifiers;
    use crate::core::keymap::Action;
    use crate::core::time::Meter;
    use crate::models::markers::Markers;
    use crate::models::tempo_map::{TempoChange, TempoMap};

    /// Section markers at `ticks`.
    fn sections(ticks: &[i32]) -> TempoMap {
        TempoMap::from_saved(
            500_000,
            ticks.iter().map(|&tick| TempoChange {
                tick,
                tempo_us: 600_000,
            }),
        )
    }

    #[test]
    fn esc_cancels_a_drag_before_it_leaves() {
        assert_eq!(
            marker_strip_key(Key::Escape, KeyModifiers::default(), None, true),
            Some(MarkerStripKey::CancelDrag)
        );
        assert_eq!(
            marker_strip_key(Key::Escape, KeyModifiers::default(), None, false),
            Some(MarkerStripKey::Leave { consumed: true })
        );
    }

    /// Delete, whatever it is bound to, removes the marker; `⌘R` names it.
    #[test]
    fn delete_removes_and_rename_names() {
        for action in [Action::DeleteSelection, Action::DeleteNotes] {
            assert_eq!(
                marker_strip_key(Key::Backspace, KeyModifiers::default(), Some(action), false),
                Some(MarkerStripKey::Remove)
            );
        }
        let command = KeyModifiers {
            command: true,
            ..KeyModifiers::default()
        };
        assert_eq!(
            marker_strip_key(Key::R, command, Some(Action::RenameTrack), false),
            Some(MarkerStripKey::Rename)
        );
    }

    /// Plain arrows select; with a modifier they are the pane's.
    #[test]
    fn plain_arrows_select_the_neighbours() {
        assert_eq!(
            marker_strip_key(Key::ArrowLeft, KeyModifiers::default(), None, false),
            Some(MarkerStripKey::Select { before: true })
        );
        assert_eq!(
            marker_strip_key(Key::ArrowRight, KeyModifiers::default(), None, false),
            Some(MarkerStripKey::Select { before: false })
        );
        let alt = KeyModifiers {
            alt: true,
            ..KeyModifiers::default()
        };
        assert_eq!(marker_strip_key(Key::ArrowLeft, alt, None, false), None);
    }

    /// Tab and a pane command hand the keyboard back and still act; the
    /// marker keys and the transport stay with the strip.
    #[test]
    fn tab_and_pane_commands_hand_back() {
        assert_eq!(
            marker_strip_key(Key::Tab, KeyModifiers::default(), None, false),
            Some(MarkerStripKey::Leave { consumed: false })
        );
        assert_eq!(
            marker_strip_key(
                Key::A,
                KeyModifiers::default(),
                Some(Action::SelectAllClips),
                false
            ),
            Some(MarkerStripKey::Leave { consumed: false })
        );
        for action in [
            Action::RecallMarker(2),
            Action::SetMarker(2),
            Action::TogglePlayback,
        ] {
            assert_eq!(
                marker_strip_key(Key::Num2, KeyModifiers::default(), Some(action), false),
                None
            );
        }
    }

    /// Delete 2 (selecting 1), undo, redo, undo: the selection follows the
    /// marker that comes and goes, so it is the one on top each time.
    #[test]
    fn undo_and_redo_of_a_delete_carry_the_selection() {
        let both = Markers::from_placed(&[(1, 0), (2, 100)]);
        let one = Markers::from_placed(&[(1, 0)]);
        // The deleted set keeps 2 through the undo, so the redo and the
        // undo after it go on following it.
        assert_eq!(
            follow_marker_selection(Marker(1), &one, &both, &[Marker(2)]),
            Some(Marker(2))
        );
        assert_eq!(
            follow_marker_selection(Marker(2), &both, &one, &[Marker(2)]),
            Some(Marker(1))
        );
        assert_eq!(
            follow_marker_selection(Marker(1), &one, &both, &[Marker(2)]),
            Some(Marker(2))
        );
    }

    /// Two deletes undone come back in turn, each selected as it returns.
    #[test]
    fn chained_deletes_unwind_in_order() {
        let all = Markers::from_placed(&[(1, 0), (2, 100), (3, 200)]);
        let two = Markers::from_placed(&[(1, 0), (2, 100)]);
        let one = Markers::from_placed(&[(1, 0)]);
        assert_eq!(
            follow_marker_selection(Marker(1), &one, &two, &[Marker(3), Marker(2)]),
            Some(Marker(2))
        );
        assert_eq!(
            follow_marker_selection(Marker(2), &two, &all, &[Marker(3)]),
            Some(Marker(3))
        );
    }

    /// A change that leaves the selected marker and brings nothing back
    /// keeps the selection (the echo of the strip's own change too); one
    /// that leaves nothing selects nothing.
    #[test]
    fn otherwise_the_selection_stays_or_goes() {
        let both = Markers::from_placed(&[(1, 0), (2, 100)]);
        let moved = Markers::from_placed(&[(1, 0), (2, 400)]);
        assert_eq!(
            follow_marker_selection(Marker(2), &both, &moved, &[]),
            Some(Marker(2))
        );
        assert_eq!(
            follow_marker_selection(Marker(2), &both, &both, &[]),
            Some(Marker(2))
        );
        assert_eq!(
            follow_marker_selection(Marker(2), &both, &Markers::default(), &[]),
            None
        );
    }

    /// A marker `⌘n` makes is new, not one the strip deleted: the
    /// selection stays where it was.
    #[test]
    fn a_new_marker_leaves_the_selection() {
        let one = Markers::from_placed(&[(2, 0)]);
        let set = Markers::from_placed(&[(2, 0), (5, 960)]);
        assert_eq!(
            follow_marker_selection(Marker(2), &one, &set, &[]),
            Some(Marker(2))
        );
        assert_eq!(
            follow_marker_selection(Marker(2), &one, &set, &[Marker(7)]),
            Some(Marker(2))
        );
    }

    /// Two quick changes: the first answer is older than the mirror and is
    /// dropped, the second is the mirror's own; after that, lists are the
    /// sequencer's own news.
    #[test]
    fn answers_to_quick_changes_count_off() {
        let mut in_flight = 2;
        assert_eq!(answer_kind(&mut in_flight), MirrorAnswer::Stale);
        assert_eq!(answer_kind(&mut in_flight), MirrorAnswer::Own);
        assert_eq!(answer_kind(&mut in_flight), MirrorAnswer::Other);
        assert_eq!(in_flight, 0);
    }

    /// `←`/`→` go through both kinds of flag by tick, the section first
    /// where they share one; the label picks the last at or before the
    /// cursor, else the first.
    #[test]
    fn the_strip_is_one_row_of_flags() {
        let markers = Markers::from_placed(&[(1, 960), (2, 3840)]);
        let order = strip_order(&markers, &sections(&[3840, 7680]));
        let flags: Vec<_> = order.iter().map(|&(_, flag)| flag).collect();
        assert_eq!(flags, [Marker(1), Section(3840), Marker(2), Section(7680)]);
        assert_eq!(flag_neighbour(&order, Marker(2), true), Some(Section(3840)));
        assert_eq!(
            flag_neighbour(&order, Marker(2), false),
            Some(Section(7680))
        );
        assert_eq!(flag_neighbour(&order, Marker(1), true), None);
        assert_eq!(flag_neighbour(&order, Section(7680), false), None);
        assert_eq!(flag_at_or_before(&order, 0), Some(Marker(1)));
        assert_eq!(flag_at_or_before(&order, 3840), Some(Marker(2)));
        assert_eq!(flag_at_or_before(&order, 9999), Some(Section(7680)));
        assert_eq!(flag_at_or_before(&[], 0), None);
    }

    /// A drag undone, or a time edit, moves the selected section marker:
    /// the selection goes with it.
    #[test]
    fn a_moved_section_marker_stays_selected() {
        let (old, new) = (sections(&[3840, 7680]), sections(&[3840, 11_520]));
        assert_eq!(
            follow_section_selection(Section(7680), &old, &new, &[]),
            Some(Section(11_520))
        );
        // One moved onto the tick another had.
        assert_eq!(
            follow_section_selection(Section(3840), &old, &sections(&[7680, 9600]), &[]),
            Some(Section(7680))
        );
    }

    /// Regression (code review 2026-12-26): undoing a stopped take that
    /// folded one section and placed another leaves as many as before, and
    /// the selection jumped to the unfolded one, so `Delete` removed it.
    #[test]
    fn a_section_marker_still_there_stays_selected() {
        let (taken, undone) = (sections(&[7680, 11_520]), sections(&[3840, 7680]));
        assert_eq!(
            follow_section_selection(Section(7680), &taken, &undone, &[]),
            Some(Section(7680))
        );
    }

    /// Regression (code review 2026-12-26): undoing a captured performance
    /// takes its markers away and moves the later ones back, and the
    /// selection jumped to an earlier one, so `Delete` removed it.
    #[test]
    fn a_section_marker_lost_among_moved_ones_leaves_none_selected() {
        let captured = sections(&[3840, 7680, 9600, 15_360]);
        let undone = sections(&[3840, 7680, 11_520]);
        assert_eq!(
            follow_section_selection(Section(15_360), &captured, &undone, &[]),
            None
        );
        let undone = sections(&[3840, 11_520]);
        assert_eq!(
            follow_section_selection(Section(9600), &captured, &undone, &[]),
            None
        );
    }

    /// Regression (code review 2026-12-26): an undo with a section flag held
    /// put another section on its tick, and the drop moved that one.
    #[test]
    fn section_markers_changing_end_a_held_section_drag() {
        let (old, new) = (sections(&[1920, 3840]), sections(&[3840, 7680]));
        assert!(section_drag_is_stale(Section(3840), &old, &new));
        assert!(!section_drag_is_stale(Marker(1), &old, &new));
        let mut retimed = old.clone();
        retimed.set_section_tempo(1920, 400_000);
        assert!(!section_drag_is_stale(Section(3840), &old, &retimed));
    }

    /// Undo and redo of a `Delete` carry the selection, as for the numbered
    /// markers; one `S` places is new and leaves it.
    #[test]
    fn a_deleted_section_marker_back_is_selected() {
        let (both, one) = (sections(&[3840, 7680]), sections(&[3840]));
        let follow = follow_section_selection;
        assert_eq!(
            follow(Section(3840), &one, &both, &[Section(7680)]),
            Some(Section(7680))
        );
        assert_eq!(
            follow(Section(7680), &both, &one, &[Section(7680)]),
            Some(Section(3840))
        );
        assert_eq!(follow(Section(3840), &one, &both, &[]), Some(Section(3840)));
        assert_eq!(follow(Section(3840), &one, &sections(&[]), &[]), None);
        assert_eq!(
            follow(Marker(1), &both, &one, &[]),
            Some(Marker(1)),
            "a numbered marker selected"
        );
    }

    #[test]
    fn the_last_flag_is_the_furthest_of_both_kinds() {
        let bar = Meter::FOUR_FOUR.bar_ticks();
        let map = TempoMap::new(500_000);
        assert_eq!(last_flag_tick(&Markers::default(), &map), 0);
        let markers = Markers::from_placed(&[(2, 90 * bar), (1, 4 * bar)]);
        assert_eq!(last_flag_tick(&markers, &map), 90 * bar);
        let map = sections(&[8 * bar, 120 * bar]);
        assert_eq!(last_flag_tick(&markers, &map), 120 * bar);
        assert_eq!(last_flag_tick(&Markers::default(), &map), 120 * bar);
    }
}
