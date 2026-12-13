//! The worker publishes exactly one result per target. This cursor reads only
//! committed changes for display, never evidence for quarantine or export.
use super::*;
use crate::native_scan::ScanStatus;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Reader {
    conn: Option<Connection>,
    scan: String,
    seq: u64,
}

pub(super) struct Delta {
    phase: String,
    rows: Vec<(String, Signal)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Reachable,
    Protected,
    Review,
    Temporary,
    Suspected,
    Dead,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Reachable => "Live",
            Self::Protected => "Protected",
            Self::Review => "Needs review",
            Self::Temporary => "Temporary failure",
            Self::Suspected => "Probably dead · review",
            Self::Dead => "Confirmed dead",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Signal {
    pub kind: Kind,
    pub status: Option<u16>,
    pub blocked: bool,
    pub reused: bool,
    pub arrived: Instant,
}

impl Reader {
    pub fn read(
        &mut self,
        handle: &ScanHandle,
        status: &mut ScanStatus,
    ) -> anyhow::Result<Option<Delta>> {
        if status.exit_code.is_some() || status.state != "running" {
            return Ok(None);
        }
        if self.conn.is_none() {
            if !handle.db().is_file() {
                return Ok(None);
            }
            // macOS aliases /var to /private/var. Resolve only the directory;
            // SQLite must still reject a symlink in place of the database.
            let path = handle
                .directory
                .canonicalize()?
                .join("bookmark-health.sqlite");
            let conn = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            conn.busy_timeout(Duration::from_millis(45))?;
            conn.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF")?;
            self.conn = Some(conn);
        }
        let Some(conn) = &self.conn else {
            return Ok(None);
        };
        let tx = conn.unchecked_transaction()?;
        let (scan,phase,total):(String,String,i64)=tx.query_row(
            "SELECT scan_id,scope,planned_targets FROM health_scans WHERE partial=0 AND rule_version=?1 ORDER BY rowid DESC LIMIT 1",
            [crate::health::state_machine::CURRENT_HEALTH_RULE_VERSION], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let total = u64::try_from(total)?;
        if phase != status.phase || Some(total) != status.total {
            return Ok(None);
        }
        let mut seq = if scan == self.scan { self.seq } else { 0 };
        let mut pending = Vec::new();
        {
            let mut stmt=tx.prepare_cached(
                "SELECT completion_seq,original_url,bookmark_id,result_json FROM health_scan_targets
                 WHERE scan_id=?1 AND completion_seq>?2 ORDER BY completion_seq LIMIT 512")?;
            let mut rows = stmt.query(rusqlite::params![scan, i64::try_from(seq)?])?;
            while let Some(row) = rows.next()? {
                let next = u64::try_from(row.get::<_, i64>(0)?)?;
                anyhow::ensure!(
                    next == seq + 1 && next <= total,
                    "Inconsistent live progress"
                );
                let url: String = row.get(1)?;
                let id: &str = row.get_ref(2)?.as_str()?;
                let json: serde_json::Value = serde_json::from_str(row.get_ref(3)?.as_str()?)?;
                anyhow::ensure!(
                    json["url"] == url && json["bookmark_id"] == id,
                    "Mismatched target"
                );
                let signal = Signal::from_result(&json);
                pending.push((url, signal));
                seq = next;
            }
        }
        tx.commit()?;
        self.seq = seq;
        self.scan = scan;
        status.completed = Some(status.completed.unwrap_or(0).max(seq));
        Ok((!pending.is_empty()).then_some(Delta {
            phase,
            rows: pending,
        }))
    }
}

impl Signal {
    fn from_result(result: &serde_json::Value) -> Self {
        let observations = result["observations"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let kind = match result["verdict"].as_str() {
            Some("live" | "recovered") => Kind::Reachable,
            Some("protected") => Kind::Protected,
            Some("temporary_failure") => Kind::Temporary,
            Some("probable_dead") => Kind::Suspected,
            Some("confirmed_dead") => Kind::Dead,
            _ => Kind::Review,
        };
        let status = observations
            .iter()
            .rev()
            .find_map(|o| u16::try_from(o["status_code"].as_u64()?).ok());
        Self {
            kind,
            status,
            blocked: observations.iter().any(|o| {
                o["error_kind"]
                    .as_str()
                    .is_some_and(|e| e.starts_with("SecurityBlocked:"))
            }),
            reused: observations.iter().any(|o| {
                matches!(
                    o["backend"].as_str(),
                    Some("green_memory" | "same_day_resume")
                ) || o["request_method"] == "REUSE"
            }),
            arrived: Instant::now(),
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    pub pages: HashMap<String, Signal>,
    pub last: Option<(String, Signal)>,
    pub reachable: usize,
    pub review: usize,
    pub dead: usize,
    pub revision: usize,
    pub previous: f32,
}

impl View {
    pub fn progress_bar(&self, p: Palette, fraction: f32) -> gpui::Div {
        let start = self.previous.min(fraction);
        div()
            .h(px(5.))
            .w_full()
            .rounded_full()
            .bg(rgb(p.line))
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(rgb(p.accent))
                    .with_animation(
                        ("check-fill", self.revision),
                        gpui::Animation::new(Duration::from_millis(155)),
                        move |v, t| {
                            v.w(gpui::relative(
                                fraction - (fraction - start) * (1. - t).powi(3),
                            ))
                        },
                    ),
            )
    }

    pub fn push(&mut self, delta: Delta) {
        for (url, signal) in delta.rows {
            self.revision += 1;
            let host = reqwest::Url::parse(&url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_default();
            self.last = Some((host, signal));
            // A home page is not evidence about any bookmark, even "/" itself.
            if delta.phase == "content" && self.pages.insert(url, signal).is_none() {
                match signal.kind {
                    Kind::Reachable => self.reachable += 1,
                    Kind::Dead => self.dead += 1,
                    _ => self.review += 1,
                }
            }
        }
    }
}

impl Workspace {
    // Demo data never reaches the network, the scan supervisor or either database.
    pub(super) fn play_demo(&mut self, cx: &mut Context<'_, Self>) {
        let Some(doc) = self.doc.as_ref() else { return };
        let mut seen = BTreeSet::new();
        let urls: Vec<_> = doc
            .items
            .iter()
            .filter(|i| seen.insert(&i.url))
            .map(|i| i.url.clone())
            .collect();
        let total = urls.len() as u64;
        self.live = View::default();
        self.health.phase = health_check::Phase::Starting;
        self.message = copy::tr(
            self.prefs.language,
            "离线演示，不访问网页，不保存记录。",
            "Offline demo. No network requests or saved results.",
        )
        .into();
        self.scan_watch = Some(cx.spawn(async move |this, cx| {
            for (idx, url) in urls.into_iter().enumerate() {
                cx.background_executor()
                    .timer(Duration::from_millis(375))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    if !this.is_sample {
                        return false;
                    }
                    let (kind, status) = match idx % 6 {
                        1 => (Kind::Protected, 403),
                        3 => (Kind::Review, 404),
                        5 => (Kind::Temporary, 503),
                        _ => (Kind::Reachable, 200),
                    };
                    this.live.previous = this.health.fraction().unwrap_or_default();
                    this.live.push(Delta {
                        phase: "content".into(),
                        rows: vec![(
                            url,
                            Signal {
                                kind,
                                status: Some(status),
                                blocked: false,
                                reused: false,
                                arrived: Instant::now(),
                            },
                        )],
                    });
                    let done = idx as u64 + 1;
                    this.health.phase = if done == total {
                        health_check::Phase::DemoDone
                    } else {
                        health_check::Phase::Running(ScanStatus {
                            state: "running".into(),
                            phase: "content".into(),
                            completed: Some(done),
                            total: Some(total),
                            ..Default::default()
                        })
                    };
                    cx.notify();
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    return;
                }
            }
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::{
        db::HealthDatabase,
        models::{HealthVerdict, ProbeContext, ProbeTarget},
        targets::ProbeScope,
    };
    #[test]
    fn shows_each_commit_in_finish_order_without_mixing_sites_and_pages() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let handle = ScanHandle {
            directory: tmp.path().into(),
        };
        let db = HealthDatabase::open(handle.db())?;
        let mut ctx = ProbeContext {
            run_id: "test".into(),
            check_id: String::new(),
            proxy_url: None,
            timeout_secs: 10,
            slow_mode: true,
            probe_scope: ProbeScope::Site,
            dns_policy_hash: "mock".into(),
            allow_private_ips: false,
            history_db_path: None,
            secondary_backends: vec![],
            artifact_dir: None,
        };
        let a = "https://synthetic.test/";
        let b = "https://synthetic.test/post";
        let target = |id, url| ProbeTarget::from_url(id, url).unwrap();
        let mut status = ScanStatus {
            state: "running".into(),
            phase: "site".into(),
            completed: Some(0),
            total: Some(1),
            ..Default::default()
        };
        let mut reader = Reader::default();
        let mut view = View::default();
        db.record_scan_start("s", &ctx, &[target("root", a)], false)?;
        assert!(reader.read(&handle, &mut status)?.is_none());
        db.record_scan_target("s", "root", a, HealthVerdict::Live, &[])?;
        view.push(reader.read(&handle, &mut status)?.unwrap());
        assert_eq!(status.completed, Some(1));
        assert!(view.pages.is_empty());
        ctx.probe_scope = ProbeScope::Content;
        db.record_scan_start("c", &ctx, &[target("a", a), target("b", b)], false)?;
        db.record_scan_target("c", "b", b, HealthVerdict::Protected, &[])?;
        assert!(reader.read(&handle, &mut status)?.is_none());
        status.phase = "content".into();
        status.total = Some(2);
        status.completed = Some(0);
        view.push(reader.read(&handle, &mut status)?.unwrap());
        assert_eq!(status.completed, Some(1));
        assert_eq!(view.pages[b].kind, Kind::Protected);
        assert!(!view.pages.contains_key(a));
        assert!(reader.read(&handle, &mut status)?.is_none());
        assert!(db
            .record_scan_target("c", "b", b, HealthVerdict::Live, &[])
            .is_err());
        db.record_scan_target("c", "a", a, HealthVerdict::Live, &[])?;
        view.push(reader.read(&handle, &mut status)?.unwrap());
        assert_eq!(status.completed, Some(2));
        assert_eq!((view.reachable, view.review, view.dead), (1, 1, 0));
        assert!(reader.read(&handle, &mut status)?.is_none());
        Ok(())
    }
}
