//! A track's automation (`archive/730-track-automation.md`): the recorded moves of
//! the plugin parameters its knobs drive, at arrangement ticks. The track
//! owns them, not its clips, so duplicating or moving a clip never touches
//! them.
//!
//! An [`Automation`] holds one curve per [`PluginParam`], each a list of
//! `(tick, value)` in tick order, one value per tick, the value normalized
//! to `0.0..=1.0`. A parameter holds each move's value until the next one,
//! and nothing is said about it before its first ([`Automation::in_force`]),
//! which is why a first ride writes the value from before it at tick 0
//! ([`Automation::start_at`]) and the time edits keep a move there.
//!
//! The curves sit behind an `Arc`, as a clip's events do: undo, the save
//! snapshot and the view all share them (`archive/420-large-projects.md`).
//! Pure data, unit-tested at the bottom of the file.

use std::ops::Range;
use std::sync::Arc;

use crate::models::knobs::PluginParam;

/// One recorded move: the arrangement tick (`>= 0`) and the normalized value
/// the parameter moves to there.
pub(crate) type AutomationMove = (i32, f64);

/// One parameter's moves, in tick order, one per tick, never empty.
#[derive(Clone, Debug, PartialEq)]
struct Curve {
    /// The parameter.
    param: PluginParam,
    /// Its moves, shared on their own so an edit of one parameter copies
    /// only that one's.
    moves: Arc<Vec<AutomationMove>>,
}

impl Curve {
    /// Whether it has a move at or after `tick`.
    fn reaches(&self, tick: i32) -> bool {
        self.moves.last().is_some_and(|&(at, _)| at >= tick)
    }
}

/// A track's automation. See the module docs.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Automation {
    /// One curve per parameter that has any move, in no particular order.
    curves: Arc<Vec<Curve>>,
}

impl Automation {
    /// The automation of a saved track, each parameter's moves held to the
    /// rules: in tick order, one per tick (the later of two wins), none
    /// before tick 0 or without a finite value, values clamped to
    /// `0.0..=1.0`.
    pub(crate) fn from_saved(
        curves: impl IntoIterator<Item = (PluginParam, Vec<AutomationMove>)>,
    ) -> Self {
        let mut automation = Self::default();
        for (param, moves) in curves {
            let mut moves: Vec<AutomationMove> = moves
                .into_iter()
                .filter(|&(tick, value)| tick >= 0 && value.is_finite())
                .collect();
            moves.sort_by_key(|&(tick, _)| tick);
            automation.replace(param, 0, i32::MAX, &moves);
        }
        automation
    }

    /// Every parameter with moves, and its moves.
    pub(crate) fn curves(&self) -> impl Iterator<Item = (PluginParam, &[AutomationMove])> + '_ {
        self.curves
            .iter()
            .map(|curve| (curve.param, curve.moves.as_slice()))
    }

    /// `param`'s moves; none when it has none.
    pub(crate) fn moves(&self, param: PluginParam) -> &[AutomationMove] {
        self.curves
            .iter()
            .find(|curve| curve.param == param)
            .map_or(&[], |curve| &curve.moves)
    }

    /// Whether `param` has any move.
    pub(crate) fn has_moves(&self, param: PluginParam) -> bool {
        !self.moves(param).is_empty()
    }

    /// The move in force at `tick`: `param`'s last one at or before it.
    pub(crate) fn in_force(&self, param: PluginParam, tick: i32) -> Option<AutomationMove> {
        move_in_force(self.moves(param), tick)
    }

    /// Whether `other` is this very automation: the same shared curves, or
    /// both empty. Cheap, and never wrong the other way: two equal ones
    /// built apart may read as different.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.curves, &other.curves)
            || (self.curves.is_empty() && other.curves.is_empty())
    }

    /// The address of the shared curves, which names them while they are
    /// held: what the fingerprint keys its cached hash on.
    pub(crate) fn address(&self) -> usize {
        Arc::as_ptr(&self.curves) as usize
    }

    /// Puts `moves` (in tick order, the last of two on one tick winning) in
    /// place of `param`'s moves in `start..end`. Those outside the span are
    /// dropped, so a caller can pass more than lands.
    pub(crate) fn replace(
        &mut self,
        param: PluginParam,
        start: i32,
        end: i32,
        moves: &[AutomationMove],
    ) {
        let mut landing: Vec<AutomationMove> = Vec::with_capacity(moves.len());
        for &(tick, value) in moves.iter().filter(|(tick, _)| (start..end).contains(tick)) {
            let landed = (tick, value.clamp(0.0, 1.0));
            match landing.last_mut() {
                Some(last) if last.0 == tick => *last = landed,
                _ => landing.push(landed),
            }
        }
        self.edit_moves(param, |list| {
            let span = span_of(list, start, end);
            list.splice(span, landing);
        });
    }

    /// Where `param` has no move yet, gives it `value` from tick 0: what it
    /// stood at before its first ride (decision 10).
    pub(crate) fn start_at(&mut self, param: PluginParam, value: f64) {
        if !self.has_moves(param) {
            self.replace(param, 0, 1, &[(0, value)]);
        }
    }

    /// Removes `param`'s moves in `start..end` and nothing else: the value
    /// before them holds (decision 21).
    pub(crate) fn remove_span(&mut self, param: PluginParam, start: i32, end: i32) {
        if !span_of(self.moves(param), start, end).is_empty() {
            self.replace(param, start, end, &[]);
        }
    }

    /// Makes room for `length` ticks at `tick`: every move from there on
    /// shifts later, and the gap holds the value before it (decision 19). A
    /// move at tick 0 pushed off it leaves a copy there, so the parameter
    /// still has a value from the start.
    pub(crate) fn insert_time(&mut self, tick: i32, length: i32) {
        if length <= 0 || !self.any_at_or_after(tick) {
            return;
        }
        self.edit_curves_from(tick, |moves| {
            let first = moves.first().copied();
            let from = moves.partition_point(|&(at, _)| at < tick);
            for (at, _) in &mut moves[from..] {
                *at += length;
            }
            if let Some((0, value)) = first
                && moves[0].0 != 0
            {
                moves.insert(0, (0, value));
            }
        });
    }

    /// Takes the time `start..end` out: the moves inside go, the later ones
    /// close up, and the value in force at the span's end is written at the
    /// join, so what follows sounds as it did (decision 19).
    pub(crate) fn delete_time(&mut self, start: i32, end: i32) {
        if start >= end || !self.any_at_or_after(start) {
            return;
        }
        self.edit_curves_from(start, |moves| {
            let span = span_of(moves, start, end);
            // In force at the end: its last move inside, unless one sits
            // right on it and closes up onto the join itself.
            let joined = moves.get(span.end).is_some_and(|&(tick, _)| tick == end);
            let held = moves[span.clone()]
                .last()
                .filter(|_| !joined)
                .map(|&(_, value)| (start, value));
            for (tick, _) in &mut moves[span.end..] {
                *tick -= end - start;
            }
            moves.splice(span, held);
        });
    }

    /// Puts the moves of `from` on `to` instead, or drops them with `None`:
    /// a knob reassigned, or its mapping removed.
    pub(crate) fn reassign(&mut self, from: PluginParam, to: Option<PluginParam>) {
        if !self.has_moves(from) {
            return;
        }
        let curves = Arc::make_mut(&mut self.curves);
        match to {
            Some(to) => {
                curves.retain(|curve| curve.param != to);
                for curve in curves.iter_mut().filter(|curve| curve.param == from) {
                    curve.param = to;
                }
            }
            None => curves.retain(|curve| curve.param != from),
        }
    }

    /// Whether any move sits at or after `tick`: whether a time edit there
    /// changes anything.
    pub(crate) fn any_at_or_after(&self, tick: i32) -> bool {
        self.curves.iter().any(|curve| curve.reaches(tick))
    }

    /// The tick of the last move of any parameter.
    pub(crate) fn last_tick(&self) -> Option<i32> {
        let last = |curve: &Curve| curve.moves.last().map(|&(tick, _)| tick);
        self.curves.iter().filter_map(last).max()
    }

    /// Runs `edit` on `param`'s moves, an empty list when it has none, and
    /// drops the curve when it leaves nothing.
    fn edit_moves(&mut self, param: PluginParam, edit: impl FnOnce(&mut Vec<AutomationMove>)) {
        let curves = Arc::make_mut(&mut self.curves);
        let at = curves
            .iter()
            .position(|curve| curve.param == param)
            .unwrap_or_else(|| {
                curves.push(Curve {
                    param,
                    moves: Arc::default(),
                });
                curves.len() - 1
            });
        edit(Arc::make_mut(&mut curves[at].moves));
        if curves[at].moves.is_empty() {
            curves.remove(at);
        }
    }

    /// Runs `edit`, which changes nothing before `tick`, on the moves of
    /// every curve reaching it, dropping those it empties. A curve over by
    /// then is left shared, not copied.
    fn edit_curves_from(&mut self, tick: i32, edit: impl Fn(&mut Vec<AutomationMove>)) {
        let curves = Arc::make_mut(&mut self.curves);
        for curve in curves.iter_mut().filter(|curve| curve.reaches(tick)) {
            edit(Arc::make_mut(&mut curve.moves));
        }
        curves.retain(|curve| !curve.moves.is_empty());
    }
}

/// The last of `moves` at or before `tick`.
pub(crate) fn move_in_force(moves: &[AutomationMove], tick: i32) -> Option<AutomationMove> {
    let after = moves.partition_point(|&(at, _)| at <= tick);
    after.checked_sub(1).map(|last| moves[last])
}

/// The indices of `moves` in `start..end`.
pub(crate) fn span_of(moves: &[AutomationMove], start: i32, end: i32) -> Range<usize> {
    let from = moves.partition_point(|&(tick, _)| tick < start);
    let to = moves.partition_point(|&(tick, _)| tick < end);
    from..to.max(from)
}

#[cfg(test)]
mod tests {
    use crate::models::knobs::test_param;

    use super::*;

    const CUTOFF: PluginParam = test_param(714);
    const DRIVE: PluginParam = test_param(2);

    fn cutoff(moves: &[AutomationMove]) -> Automation {
        Automation::from_saved([(CUTOFF, moves.to_vec())])
    }

    #[test]
    fn a_move_holds_until_the_next_and_nothing_is_in_force_before_the_first() {
        let automation = cutoff(&[(100, 0.25), (500, 0.75)]);
        assert_eq!(automation.in_force(CUTOFF, 99), None);
        assert_eq!(automation.in_force(CUTOFF, 100), Some((100, 0.25)));
        assert_eq!(automation.in_force(CUTOFF, 499), Some((100, 0.25)));
        assert_eq!(automation.in_force(CUTOFF, 1_000_000), Some((500, 0.75)));
        assert_eq!(automation.in_force(DRIVE, 500), None);
    }

    #[test]
    fn the_last_tick_is_the_furthest_of_every_parameter() {
        assert_eq!(Automation::default().last_tick(), None);
        let automation = Automation::from_saved([
            (CUTOFF, vec![(0, 0.1), (900, 0.2)]),
            (DRIVE, vec![(0, 0.1), (400, 0.2)]),
        ]);
        assert_eq!(automation.last_tick(), Some(900));
    }

    /// A hand-edited file can hold anything: it loads as a curve playback
    /// can walk.
    #[test]
    fn saved_moves_are_held_to_the_rules() {
        let automation = cutoff(&[
            (500, 7.0),
            (-10, 0.5),
            (100, 0.1),
            (100, 0.2),
            (200, f64::NAN),
        ]);
        assert_eq!(automation.moves(CUTOFF), [(100, 0.2), (500, 1.0)]);
        assert!(cutoff(&[]).curves().next().is_none(), "no empty curve");
    }

    /// A grip replaces what it covered, nothing more: the old curve before
    /// and after it stays, and nothing is written back at its end.
    #[test]
    fn a_replaced_span_keeps_the_curve_around_it() {
        let mut automation = cutoff(&[(0, 0.1), (100, 0.2), (200, 0.3), (300, 0.4)]);
        automation.replace(CUTOFF, 100, 300, &[(100, 0.5), (150, 0.6), (150, 0.7)]);
        assert_eq!(
            automation.moves(CUTOFF),
            [(0, 0.1), (100, 0.5), (150, 0.7), (300, 0.4)]
        );
        automation.replace(CUTOFF, 100, 300, &[(50, 0.9), (300, 0.9)]);
        assert_eq!(
            automation.moves(CUTOFF),
            [(0, 0.1), (300, 0.4)],
            "moves outside the span don't land"
        );
    }

    #[test]
    fn only_a_parameter_without_moves_is_given_a_start() {
        let mut automation = cutoff(&[(100, 0.2)]);
        automation.start_at(CUTOFF, 0.9);
        automation.start_at(DRIVE, 0.4);
        assert_eq!(automation.moves(CUTOFF), [(100, 0.2)]);
        assert_eq!(automation.moves(DRIVE), [(0, 0.4)]);
    }

    #[test]
    fn a_deleted_stretch_gives_back_the_value_before_it() {
        let mut automation = cutoff(&[(0, 0.1), (100, 0.2), (200, 0.3)]);
        automation.remove_span(CUTOFF, 50, 150);
        assert_eq!(automation.moves(CUTOFF), [(0, 0.1), (200, 0.3)]);
        assert_eq!(automation.in_force(CUTOFF, 120), Some((0, 0.1)));
        automation.remove_span(CUTOFF, 0, 201);
        assert!(!automation.has_moves(CUTOFF));
    }

    /// Undo, the view and the fingerprint hold the automation from before an
    /// edit, so every edit copies what it writes: one parameter's moves, not
    /// the track's.
    #[test]
    fn an_edit_of_one_parameter_leaves_the_others_shared() {
        let before = Automation::from_saved([(CUTOFF, vec![(0, 0.1)]), (DRIVE, vec![(0, 0.2)])]);
        let mut edited = before.clone();
        edited.replace(CUTOFF, 0, 10, &[(5, 0.9)]);
        assert_ne!(edited.moves(CUTOFF), before.moves(CUTOFF));
        assert!(std::ptr::eq(edited.moves(DRIVE), before.moves(DRIVE)));
    }

    /// A time edit copies only the curves it moves, as undo keeps the rest.
    #[test]
    fn a_time_edit_leaves_a_curve_over_before_it_shared() {
        let before = Automation::from_saved([(CUTOFF, vec![(0, 0.1)]), (DRIVE, vec![(900, 0.2)])]);
        let mut inserted = before.clone();
        inserted.insert_time(500, 100);
        let mut deleted = before.clone();
        deleted.delete_time(500, 600);

        for edited in [inserted, deleted] {
            assert_ne!(edited.moves(DRIVE), before.moves(DRIVE));
            assert!(std::ptr::eq(edited.moves(CUTOFF), before.moves(CUTOFF)));
        }
    }

    /// Nothing to change writes nothing, so shared curves stay shared.
    #[test]
    fn an_edit_with_nothing_to_do_keeps_the_curves_shared() {
        let automation = cutoff(&[(0, 0.1), (100, 0.2)]);
        let mut edited = automation.clone();
        edited.remove_span(CUTOFF, 10, 90);
        edited.remove_span(DRIVE, 0, 1000);
        edited.insert_time(101, 50);
        edited.delete_time(101, 200);
        edited.reassign(DRIVE, None);
        assert!(edited.is_same(&automation));
        edited.remove_span(CUTOFF, 0, 10);
        assert!(!edited.is_same(&automation));
        assert_eq!(automation.moves(CUTOFF).len(), 2, "the original is kept");
    }

    #[test]
    fn inserted_time_moves_the_later_moves_along() {
        let mut automation = cutoff(&[(0, 0.1), (100, 0.2), (200, 0.3)]);
        automation.insert_time(100, 50);
        assert_eq!(automation.moves(CUTOFF), [(0, 0.1), (150, 0.2), (250, 0.3)]);
        assert_eq!(automation.in_force(CUTOFF, 120), Some((0, 0.1)));
    }

    /// At the very start there is no value before the gap: the first one
    /// stays there, so the song never starts on a chance value.
    #[test]
    fn time_inserted_at_the_start_keeps_a_value_there() {
        let mut automation = cutoff(&[(0, 0.1), (100, 0.2)]);
        automation.insert_time(0, 50);
        assert_eq!(automation.moves(CUTOFF), [(0, 0.1), (50, 0.1), (150, 0.2)]);
    }

    #[test]
    fn deleted_time_closes_up_and_holds_the_value_from_its_end() {
        let mut automation = cutoff(&[(0, 0.1), (100, 0.2), (150, 0.3), (400, 0.4)]);
        automation.delete_time(100, 200);
        assert_eq!(automation.moves(CUTOFF), [(0, 0.1), (100, 0.3), (300, 0.4)]);
    }

    #[test]
    fn a_move_right_after_deleted_time_is_the_join() {
        let mut automation = cutoff(&[(0, 0.1), (100, 0.2), (200, 0.3)]);
        automation.delete_time(50, 200);
        assert_eq!(automation.moves(CUTOFF), [(0, 0.1), (50, 0.3)]);
    }

    /// With no move inside, the value is the same on both sides of the join.
    #[test]
    fn deleted_time_without_moves_only_closes_up() {
        let mut automation = cutoff(&[(0, 0.1), (400, 0.4)]);
        automation.delete_time(100, 200);
        assert_eq!(automation.moves(CUTOFF), [(0, 0.1), (300, 0.4)]);
    }

    #[test]
    fn a_reassigned_parameter_takes_its_moves_along() {
        let mut automation = cutoff(&[(0, 0.1)]);
        automation.replace(DRIVE, 0, 10, &[(5, 0.5)]);
        automation.reassign(CUTOFF, Some(test_param(9)));
        assert_eq!(automation.moves(test_param(9)), [(0, 0.1)]);
        assert!(!automation.has_moves(CUTOFF));
        automation.reassign(test_param(9), None);
        assert!(!automation.has_moves(test_param(9)));
        assert_eq!(automation.moves(DRIVE), [(5, 0.5)]);
    }
}
