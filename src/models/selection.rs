//! A generic id-set selection with a moving "lead".
//!
//! Used for track, clip and per-clip event selection. It keeps a set of
//! selected [`Uuid`]s plus a *lead* — the most-recently focused id, which edits
//! that act on "the one selected thing" use. `select` collapses to a single id;
//! `set_ids` replaces the whole set (and, unlike `select`, may empty it).
//! Each change to the set counts a [`generation`](Selection::generation), so
//! an edit can tell the selection it was made under is no longer the one in
//! place, even when the same ids came back since.

use uuid::Uuid;

/// A set of selected ids with a lead. See the module docs.
#[derive(Debug, Clone)]
pub(crate) struct Selection {
    /// The moving lead of a range selection (most-recently focused id).
    selected_id: Option<Uuid>,
    /// Every selected id, lead included.
    selected_ids: Vec<Uuid>,
    /// How many times the set has changed. Not part of equality.
    generation: u64,
}

/// Two selections are equal when they select the same ids with the same
/// lead, however often either changed.
impl PartialEq for Selection {
    fn eq(&self, other: &Self) -> bool {
        self.selected_id == other.selected_id && self.selected_ids == other.selected_ids
    }
}

impl Selection {
    /// An empty selection.
    pub(crate) fn new() -> Self {
        Self {
            selected_id: None,
            selected_ids: Vec::new(),
            generation: 0,
        }
    }

    /// Counts every change to the selected set: a call that leaves the set
    /// as it was (an edit restoring the selection it was made under) doesn't
    /// count. The keyboard's note
    /// nudges run on while it stays the same (`NudgeNotesEdit`).
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Counts a change when the set is no longer `before`.
    fn count_change(&mut self, before: &[Uuid]) {
        if self.selected_ids != before {
            self.generation += 1;
        }
    }

    // --- Lead / primary ---

    /// The lead id, if anything is selected.
    pub(crate) fn selected_id(&self) -> Option<Uuid> {
        self.selected_id
    }

    /// A copy of the full selected set.
    pub(crate) fn selected_ids(&self) -> Vec<Uuid> {
        self.selected_ids.clone()
    }

    /// The full selected set, borrowed.
    pub(crate) fn ids(&self) -> &[Uuid] {
        &self.selected_ids
    }

    /// Whether nothing is selected.
    pub(crate) fn is_empty(&self) -> bool {
        self.selected_ids.is_empty()
    }

    /// Replace the entire selection with a single event.
    pub(crate) fn select(&mut self, id: Option<Uuid>) -> Option<Uuid> {
        let old = self.selected_id;
        let before = std::mem::take(&mut self.selected_ids);
        self.selected_id = id;
        self.selected_ids.extend(id);
        self.count_change(&before);
        old
    }

    /// Replace the selected set wholesale (e.g. from a marquee drag). Lead
    /// becomes the last id in `ids` (or `None` if `ids` is empty) — unlike
    /// `select()`, this can legitimately empty the selection.
    pub(crate) fn set_ids(&mut self, ids: Vec<Uuid>) {
        self.selected_id = ids.last().copied();
        let before = std::mem::replace(&mut self.selected_ids, ids);
        self.count_change(&before);
    }

    /// Empties the selection, returning the ids that were selected.
    pub(crate) fn clear_selection(&mut self) -> Vec<Uuid> {
        self.selected_id = None;
        let before = std::mem::take(&mut self.selected_ids);
        self.count_change(&before);
        before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change to the set counts; setting the same set again doesn't, and
    /// coming back to an earlier set still counts as a change.
    #[test]
    fn the_generation_counts_changes_to_the_set_only() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut selection = Selection::new();
        selection.select(Some(a));
        assert_eq!(selection.generation(), 1);
        selection.select(Some(a));
        selection.set_ids(vec![a]);
        assert_eq!(selection.generation(), 1);
        selection.select(Some(b));
        selection.select(Some(a));
        assert_eq!(selection.generation(), 3);
        selection.clear_selection();
        selection.clear_selection();
        assert_eq!(selection.generation(), 4);
    }

    #[test]
    fn set_ids_replaces_the_set_and_moves_lead_to_the_last_id() {
        let mut selection = Selection::new();
        selection.select(Some(Uuid::new_v4())); // pre-existing lead

        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        selection.set_ids(vec![a, b]);

        assert_eq!(selection.selected_ids(), vec![a, b]);
        assert_eq!(selection.selected_id(), Some(b));
    }

    #[test]
    fn set_ids_with_empty_vec_clears_lead() {
        let mut selection = Selection::new();
        selection.select(Some(Uuid::new_v4()));

        selection.set_ids(vec![]);

        assert!(selection.selected_ids().is_empty());
        assert_eq!(selection.selected_id(), None);
    }

    #[test]
    fn clear_selection_returns_the_old_ids_and_empties_the_set() {
        let mut selection = Selection::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        selection.set_ids(vec![a, b]);

        assert_eq!(selection.clear_selection(), vec![a, b]);
        assert!(selection.is_empty());
        assert_eq!(selection.selected_id(), None);
    }
}
