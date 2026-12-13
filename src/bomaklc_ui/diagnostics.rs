//! Only fixed event codes: never copy user paths, URLs or OS error strings.
use std::collections::VecDeque;

use super::history::Store;

#[derive(Default)]
pub(super) struct Session {
    events: VecDeque<String>,
    persistent: bool,
    pub failed: bool,
}

impl Session {
    pub fn local() -> Self {
        let result = Store::local().and_then(|s| s.events());
        Self {
            persistent: true,
            failed: result.is_err(),
            events: result.unwrap_or_default(),
        }
    }
    pub fn clear(&mut self) -> bool {
        self.failed = self.persistent && Store::local().and_then(|s| s.clear_log()).is_err();
        if !self.failed {
            self.events.clear();
        }
        !self.failed
    }
    pub fn record(&mut self, code: &'static str) {
        if self.events.len() >= 80 {
            self.events.pop_front();
        }
        let entry = format!(
            "{} {code}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z")
        );
        if self.persistent && Store::local().and_then(|s| s.log(&entry)).is_err() {
            self.failed = true;
        }
        self.events.push_back(entry);
    }
    pub fn recent(&self) -> String {
        self.events
            .iter()
            .rev()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn report(&self) -> String {
        format!(
            "BomaklC {}\n{}",
            env!("CARGO_PKG_VERSION"),
            self.events.iter().cloned().collect::<Vec<_>>().join("\n")
        )
    }
}

#[test]
fn session_keeps_bounded_recent_events() {
    let mut s = Session::default();
    s.record("old");
    for _ in 0..79 {
        s.record("scan.started");
    }
    s.record("export.failed");
    assert!(!s.report().contains("old"));
    assert_eq!(s.report().lines().count(), 81);
    assert_eq!(s.recent().lines().count(), 5);
    assert!(s
        .recent()
        .lines()
        .next()
        .unwrap()
        .ends_with("export.failed"));
}
