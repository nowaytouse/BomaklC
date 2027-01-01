use std::collections::BTreeSet;
use std::ops::RangeInclusive;

pub(super) struct DragSelection {
    pub(super) column: Option<usize>,
    row: usize,
    select: bool,
}

impl DragSelection {
    pub(super) fn new(column: Option<usize>, first_row: usize, select: bool) -> Self {
        Self {
            column,
            row: first_row,
            select,
        }
    }

    pub(super) fn sweep(&mut self, next: usize) -> Option<(RangeInclusive<usize>, bool)> {
        if self.row == next {
            return None;
        }
        let crossed = self.row.min(next)..=self.row.max(next);
        self.row = next;
        Some((crossed, self.select))
    }
}

#[derive(Default)]
pub(super) struct RangeSelection {
    anchor: Option<usize>,
    base: Option<BTreeSet<usize>>,
}

impl RangeSelection {
    pub(super) fn anchor(&mut self, index: usize) {
        self.anchor = Some(index);
        self.base = None;
    }

    pub(super) fn reset(&mut self) {
        self.anchor = None;
        self.base = None;
    }

    pub(super) fn extend(
        &mut self,
        from: usize,
        to: usize,
        selected: &mut BTreeSet<usize>,
        id_at: impl Fn(usize) -> Option<usize>,
    ) {
        let anchor = *self.anchor.get_or_insert(from);
        let base = self.base.get_or_insert_with(|| selected.clone());
        selected.clone_from(base);
        selected.extend((anchor.min(to)..=anchor.max(to)).filter_map(id_at));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_sweeps_jumps_and_reversals_without_stationary_changes() {
        let mut drag = DragSelection::new(Some(2), 3, true);
        assert_eq!(drag.column, Some(2));
        assert_eq!(drag.sweep(3), None);
        assert_eq!(drag.sweep(9), Some((3..=9, true)));
        assert_eq!(drag.sweep(5), Some((5..=9, true)));
        assert_eq!(drag.sweep(5), None);
    }

    #[test]
    fn drag_can_deselect_from_the_first_crossing() {
        let mut drag = DragSelection::new(None, 7, false);
        assert_eq!(drag.column, None);
        assert_eq!(drag.sweep(7), None);
        assert_eq!(drag.sweep(4), Some((4..=7, false)));
        assert_eq!(drag.sweep(6), Some((4..=6, false)));
    }

    #[test]
    fn range_reverses_and_shrinks_without_losing_other_selections() {
        let mut range = RangeSelection::default();
        let mut selected = BTreeSet::from([1, 8]);
        range.anchor(1);
        range.extend(1, 4, &mut selected, Some);
        assert_eq!(selected, BTreeSet::from([1, 2, 3, 4, 8]));
        range.extend(4, 2, &mut selected, Some);
        assert_eq!(selected, BTreeSet::from([1, 2, 8]));
        range.extend(2, 0, &mut selected, Some);
        assert_eq!(selected, BTreeSet::from([0, 1, 8]));
    }

    #[test]
    fn filtered_indices_map_to_document_ids() {
        let visible = [12, 3, 47, 9];
        let mut range = RangeSelection::default();
        let mut selected = BTreeSet::from([100]);
        range.extend(1, 3, &mut selected, |index| visible.get(index).copied());
        assert_eq!(selected, BTreeSet::from([3, 9, 47, 100]));
        range.extend(3, 2, &mut selected, |index| visible.get(index).copied());
        assert_eq!(selected, BTreeSet::from([3, 47, 100]));
    }

    #[test]
    fn reset_starts_a_fresh_document_or_filter_range() {
        let mut range = RangeSelection::default();
        let mut selected = BTreeSet::new();
        range.anchor(0);
        range.extend(0, 2, &mut selected, Some);
        range.reset();
        selected = BTreeSet::from([10]);
        range.extend(1, 2, &mut selected, |index| {
            [20, 30, 40].get(index).copied()
        });
        assert_eq!(selected, BTreeSet::from([10, 30, 40]));
        range.anchor(0);
        range.extend(0, 1, &mut selected, |index| {
            [20, 30, 40].get(index).copied()
        });
        assert_eq!(selected, BTreeSet::from([10, 20, 30, 40]));
    }
}
