use crate::data_types::models::{BrowserInstallation, BrowserKind};

pub(super) type Row = (BrowserInstallation, bool, bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Off,
    On,
    Mixed,
}

#[derive(Clone, Copy)]
pub(super) enum Bulk {
    All,
    None,
    Bookmarks,
    Reading,
}

pub(super) fn supports_reading(row: &Row) -> bool {
    !matches!(row.0.kind, BrowserKind::Firefox(_))
}

pub(super) fn state(row: &Row) -> State {
    match (row.1, row.2 && supports_reading(row), supports_reading(row)) {
        (false, false, _) => State::Off,
        (true, true, _) | (true, _, false) => State::On,
        _ => State::Mixed,
    }
}

pub(super) fn apply(rows: &mut [Row], bulk: Bulk) {
    for row in rows {
        let reading = supports_reading(row);
        row.1 = matches!(bulk, Bulk::All | Bulk::Bookmarks);
        row.2 = reading && matches!(bulk, Bulk::All | Bulk::Reading);
    }
}

pub(super) fn paint(row: &mut Row, column: Option<usize>, select: bool) {
    match column {
        None | Some(2) => {
            row.1 = select;
            row.2 = select && supports_reading(row);
        }
        Some(0) => row.1 = select,
        Some(1) if supports_reading(row) => row.2 = select,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(kind: BrowserKind) -> Row {
        (
            BrowserInstallation {
                name: "fixture".into(),
                kind,
                channel: None,
                root_path: "/fixture".into(),
            },
            false,
            false,
        )
    }
    #[test]
    fn bulk_and_partial_states_respect_availability() {
        let mut rows = [
            row(BrowserKind::Firefox("fixture".into())),
            row(BrowserKind::Safari),
        ];
        assert_eq!(state(&rows[0]), State::Off);
        apply(&mut rows, Bulk::All);
        assert_eq!((rows[0].1, rows[0].2), (true, false));
        assert_eq!(state(&rows[0]), State::On);
        assert_eq!(state(&rows[1]), State::On);
        apply(&mut rows, Bulk::Bookmarks);
        assert_eq!(state(&rows[1]), State::Mixed);
        apply(&mut rows, Bulk::Reading);
        assert_eq!((rows[0].1, rows[0].2), (false, false));
        assert_eq!(state(&rows[1]), State::Mixed);
        apply(&mut rows, Bulk::None);
        assert!(rows.iter().all(|row| state(row) == State::Off));
        apply(&mut [], Bulk::All);
    }

    #[test]
    fn paint_respects_fixed_column_and_availability() {
        let mut firefox = row(BrowserKind::Firefox("fixture".into()));
        let mut safari = row(BrowserKind::Safari);
        paint(&mut firefox, Some(1), true);
        assert_eq!((firefox.1, firefox.2), (false, false));
        paint(&mut firefox, None, true);
        paint(&mut safari, None, true);
        assert_eq!((firefox.1, firefox.2), (true, false));
        assert_eq!((safari.1, safari.2), (true, true));
        paint(&mut safari, Some(0), false);
        assert_eq!((safari.1, safari.2), (false, true));
        paint(&mut safari, Some(1), false);
        assert_eq!(state(&safari), State::Off);
    }
}
