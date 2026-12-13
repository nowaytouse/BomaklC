//! User-started checks reuse the existing independent supervisor.

use crate::health::review::remembered_results;
use crate::native_preferences::NetworkSettings;
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
#[cfg(target_os = "macos")]
use std::fs::OpenOptions;
#[cfg(target_os = "macos")]
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;

#[derive(Clone)]
pub struct ScanHandle {
    pub directory: PathBuf,
}

pub(crate) struct SavedCheck {
    pub directory: PathBuf,
    pub started: String,
    pub status: Option<ScanStatus>,
}

fn check_root() -> Result<PathBuf> {
    Ok(crate::native_preferences::PreferencesStore::local()?
        .path()
        .parent()
        .context("App data directory missing")?
        .join("checks"))
}

pub(crate) fn recent() -> Result<Vec<SavedCheck>> {
    recent_in(&check_root()?)
}

pub(crate) const DEMO: &[u8] = include_bytes!("../tests/fixtures/native-grouped-review.html");

// Old versions submitted the built-in sample as a normal check. Compare only
// exact-size candidates, without parsing user input or guessing from hostnames.
pub(crate) fn is_demo_copy(path: &Path) -> bool {
    use std::io::Read;
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == DEMO.len() as u64) {
        return false;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(DEMO.len() as u64 + 1).read_to_end(&mut bytes))
        .is_ok()
        && bytes == DEMO
}

fn recent_in(root: &Path) -> Result<Vec<SavedCheck>> {
    let entries = match fs::read_dir(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir()
            || !entry.file_name().to_string_lossy().starts_with("clean-")
        {
            continue;
        }
        let directory = entry.path();
        let request = directory.join("launch-request.json");
        if !request.is_file()
            || request.is_symlink()
            || !directory.join("input.html").is_file()
            || directory.join("input.html").is_symlink()
            || is_demo_copy(&directory.join("input.html"))
        {
            continue;
        }
        candidates.push((request.metadata()?.modified()?, directory));
    }
    candidates.sort_unstable_by(|a, b| b.cmp(a));
    Ok(candidates
        .into_iter()
        .take(20)
        .map(|(timestamp, directory)| {
            let started = chrono::DateTime::<chrono::Local>::from(timestamp)
                .format("%Y-%m-%d  %H:%M:%S")
                .to_string();
            let handle = ScanHandle { directory };
            let status = handle.status().ok();
            SavedCheck {
                directory: handle.directory,
                started,
                status,
            }
        })
        .collect())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanStatus {
    pub state: String,
    pub phase: String,
    pub completed: Option<u64>,
    pub total: Option<u64>,
    pub exit_code: Option<i64>,
    pub error: Option<String>,
    pub failure: Option<String>,
}

impl ScanHandle {
    pub fn input(&self) -> PathBuf {
        self.directory.join("input.html")
    }
    pub fn db(&self) -> PathBuf {
        self.directory.join("bookmark-health.sqlite")
    }
    pub fn report(&self) -> PathBuf {
        self.directory.join("import-report.json")
    }

    pub fn diagnostic_log(&self) -> Option<PathBuf> {
        [
            "supervisor.stderr.log",
            "health/browser-sync.log",
            "run-manifest.json",
        ]
        .into_iter()
        .map(|name| self.directory.join(name))
        .find(|p| p.is_file() && !p.is_symlink())
    }

    // Older workers only left the underlying parse error on stderr. Recognize
    // this exact diagnostic without copying paths or bookmark data to the UI.
    fn legacy_parse_failure(&self) -> Option<String> {
        use std::io::{Read, Seek, SeekFrom};
        let path = self.directory.join("supervisor.stderr.log");
        if !fs::symlink_metadata(&path).ok()?.is_file() {
            return None;
        }
        let mut file = fs::File::open(path).ok()?;
        let offset = file.metadata().ok()?.len().saturating_sub(8192);
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut tail = Vec::new();
        file.take(8192).read_to_end(&mut tail).ok()?;
        String::from_utf8_lossy(&tail)
            .contains("bookmark HTML could not be parsed completely without data loss")
            .then(|| "legacy_html".into())
    }

    pub fn status(&self) -> Result<ScanStatus> {
        // The worker publishes its receipt last. Never combine a new receipt
        // with a stale progress snapshot read before the worker exited.
        let receipt = read_optional(&self.directory.join("process-exit.json"))?;
        let status = read_optional(&self.directory.join("health/check-status.json"))?;
        let manifest = read_optional(&self.directory.join("run-manifest.json"))?;
        let exit_code = receipt
            .as_ref()
            .and_then(|v| v["process_exit_code"].as_i64());
        Ok(ScanStatus {
            state: if exit_code.is_some_and(|code| code != 0) {
                "failed"
            } else {
                status
                    .as_ref()
                    .and_then(|v| v["status"].as_str())
                    .or_else(|| manifest.as_ref().and_then(|v| v["status"].as_str()))
                    .unwrap_or("starting")
            }
            .into(),
            phase: status
                .as_ref()
                .and_then(|v| v["phase"].as_str())
                .unwrap_or("preparing")
                .into(),
            completed: status
                .as_ref()
                .and_then(|v| v["completed_targets"].as_u64()),
            total: status.as_ref().and_then(|v| v["total_targets"].as_u64()),
            exit_code,
            failure: status
                .as_ref()
                .and_then(|s| s["failure"].as_str())
                .map(str::to_owned)
                .or_else(|| {
                    if exit_code == Some(1)
                        && status.as_ref().is_some_and(|s| s["phase"] == "preparing")
                    {
                        self.legacy_parse_failure()
                    } else {
                        None
                    }
                }),
            error: manifest
                .as_ref()
                .and_then(|v| v["error"].as_str())
                .map(str::to_owned),
        })
    }

    /// Verify every eligible Site/Content target before presenting a complete run.
    pub fn verify_complete(&self) -> Result<()> {
        self.verify_input()?;
        let status = self.status()?;
        ensure!(
            status.exit_code == Some(0),
            "No successful process exit receipt"
        );
        let plan: Value =
            serde_json::from_slice(&fs::read(self.directory.join("health/probe-plan.json"))?)?;
        ensure!(
            plan["scope"] == "content" && plan["partial"] == false,
            "The plan is not a full content check"
        );
        let targets = plan["targets"]
            .as_array()
            .context("Content target list missing")?;
        let site_targets = plan["site_preflight"]["targets"]
            .as_array()
            .context("Site target list missing")?;
        ensure!(status.state == "completed", "Checking is not complete");
        if !targets.is_empty() {
            ensure!(
                status.phase == "content"
                    && status.total.is_some()
                    && status.completed == status.total,
                "Content coverage counters are incomplete"
            );
        }
        if targets.is_empty() && site_targets.is_empty() && !self.db().exists() {
            return Ok(());
        }
        let conn = Connection::open_with_flags(self.db(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.pragma_update(None, "query_only", "ON")?;
        let tx = conn.unchecked_transaction()?;
        let mut query = tx.prepare("SELECT DISTINCT c.original_url FROM health_checks c JOIN health_runs r ON r.run_id=c.run_id WHERE r.completed=1 AND c.finished_at IS NOT NULL AND (c.bookmark_id LIKE 'site:%')=?1")?;
        for (site, targets) in [
            (false, &plan["targets"]),
            (true, &plan["site_preflight"]["targets"]),
        ] {
            let mut observed = query
                .query_map([site], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?;
            observed.extend(
                remembered_results(&tx, if site { "site" } else { "content" })?
                    .into_iter()
                    .map(|row| row.url),
            );
            let targets = targets
                .as_array()
                .context("Probe plan target list missing")?;
            for target in targets {
                let url = target["probe_url"].as_str().context("Probe URL missing")?;
                ensure!(
                    observed.contains(url),
                    "Missing completed evidence for a planned target"
                );
            }
        }
        Ok(())
    }

    pub(crate) fn verify_input(&self) -> Result<()> {
        #[cfg(not(target_os = "macos"))]
        anyhow::bail!("Independent batch verification currently requires macOS");
        #[cfg(target_os = "macos")]
        {
            let manifest = read_optional(&self.directory.join("run-manifest.json"))?
                .context("Launch manifest missing")?;
            let expected = manifest["input_sha256"]
                .as_str()
                .context("Launch input hash missing")?;
            ensure!(
                sha256(&self.input())? == expected,
                "Batch input changed since launch"
            );
            Ok(())
        }
    }
}

fn read_optional(path: &Path) -> Result<Option<Value>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).with_context(|| format!("Read {}", path.display()))?,
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn begin(
    input: &Path,
    expected_hash: &str,
    report: Option<&Value>,
    network: NetworkSettings,
) -> Result<ScanHandle> {
    ensure!(
        expected_hash != blake3::hash(DEMO).to_hex().as_str(),
        "Sample checks stay offline"
    );
    network.validate().map_err(anyhow::Error::msg)?;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (input, expected_hash, report, network);
        anyhow::bail!("Independent checks currently require macOS");
    }
    #[cfg(target_os = "macos")]
    {
        let root = check_root()?;
        fs::create_dir_all(&root)?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        let directory = tempfile::Builder::new()
            .prefix("clean-")
            .tempdir_in(&root)?
            .keep();
        let handle = ScanHandle { directory };
        let current = std::env::current_exe()?;
        let parent = current.parent().context("Executable directory missing")?;
        let binary = [
            parent.join("bsync"),
            parent.join("browser-bookmark-sync"),
            parent.join("../Resources/bsync"),
        ]
        .into_iter()
        .find(|path| path.is_file())
        .context("The App's check engine is missing. Reinstall the complete App bundle.")?;
        let bytes = fs::read(input)?;
        ensure!(
            blake3::hash(&bytes).to_hex().as_str() == expected_hash,
            "Input changed since import"
        );
        write_new(&handle.input(), &bytes)?;
        fs::copy(binary, handle.directory.join("bsync"))?;
        if let Some(report) = report {
            write_new(&handle.report(), &serde_json::to_vec_pretty(report)?)?;
        }
        let dns_policy = handle.directory.join("dns-policy.json");
        write_new(
            &dns_policy,
            &serde_json::to_vec_pretty(&network.dns_policy())?,
        )?;
        let launcher = handle.directory.join("launch-clean-scan.py");
        write_new(&launcher, include_bytes!("../scripts/launch-clean-scan.py"))?;
        let python = [
            "/opt/homebrew/bin/python3",
            "/usr/local/bin/python3",
            "/usr/bin/python3",
        ]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .context("Python 3 is required for the independent check supervisor")?;
        let input_hash = sha256(&handle.input())?;
        let binary_hash = sha256(&handle.directory.join("bsync"))?;
        let dns_hash = sha256(&dns_policy)?;
        for verify in [true, false] {
            let mut command = Command::new(python);
            command
                .arg(&launcher)
                .arg("--batch")
                .arg(&handle.directory)
                .arg("--remember-green")
                .arg("--input-sha256")
                .arg(&input_hash)
                .arg("--binary-sha256")
                .arg(&binary_hash)
                .arg("--timeout")
                .arg(network.timeout_secs.to_string())
                .arg("--scheduling")
                .arg(match network.scheduling {
                    crate::native_preferences::ScanScheduling::Conservative => "conservative",
                    crate::native_preferences::ScanScheduling::ExtraGentle => "extra_gentle",
                })
                .arg("--dns-policy")
                .arg(&dns_policy)
                .arg("--dns-policy-sha256")
                .arg(&dns_hash);
            if let Some(proxy) = network.proxy_url() {
                command.arg("--proxy").arg(proxy);
            } else {
                command.arg("--direct");
            }
            if verify {
                command.arg("--verify-only");
            }
            let output = command.output().context("Launch check supervisor")?;
            ensure!(
                output.status.success(),
                "Check launch refused: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(handle)
    }
}

#[cfg(target_os = "macos")]
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn sha256(path: &Path) -> Result<String> {
    let output = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()?;
    ensure!(output.status.success(), "Could not hash the check copy");
    let hash = String::from_utf8(output.stdout)?
        .split_whitespace()
        .next()
        .context("SHA-256 output missing")?
        .to_owned();
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid SHA-256 output"
    );
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_copies_do_not_enter_recent_checks() -> Result<()> {
        let root = tempfile::tempdir()?;
        let batch = root.path().join("clean-demo");
        fs::create_dir(&batch)?;
        fs::write(batch.join("input.html"), DEMO)?;
        fs::write(batch.join("launch-request.json"), "{}")?;
        assert!(recent_in(root.path())?.is_empty());
        assert!(batch.join("input.html").exists());
        let mut edited = DEMO.to_vec();
        edited[0] = b' ';
        fs::write(batch.join("input.html"), edited)?;
        assert_eq!(recent_in(root.path())?.len(), 1);
        Ok(())
    }

    #[test]
    fn recent_only_lists_submitted_copies_and_classifies_legacy_failure() -> Result<()> {
        let root = tempfile::tempdir()?;
        let batch = root.path().join("clean-synthetic");
        fs::create_dir_all(batch.join("health"))?;
        fs::write(batch.join("input.html"), "<DL></DL>")?;
        assert!(recent_in(root.path())?.is_empty());
        fs::write(batch.join("launch-request.json"), "{}")?;
        fs::write(
            batch.join("health/check-status.json"),
            br#"{"status":"aborted","phase":"preparing"}"#,
        )?;
        fs::write(
            batch.join("supervisor.stderr.log"),
            "private diagnostic: bookmark HTML could not be parsed completely without data loss",
        )?;
        assert_eq!(
            recent_in(root.path())?[0].status.as_ref().unwrap().failure,
            None
        );
        fs::write(
            batch.join("process-exit.json"),
            br#"{"process_exit_code":1}"#,
        )?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&batch, root.path().join("clean-linked"))?;
        let history = recent_in(root.path())?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].directory, batch);
        let status = history[0].status.as_ref().unwrap();
        assert_eq!(status.failure.as_deref(), Some("legacy_html"));
        assert!(status.error.is_none());
        Ok(())
    }

    #[test]
    fn invalid_network_is_rejected_before_batch_preparation() {
        let network = NetworkSettings {
            timeout_secs: 0,
            ..NetworkSettings::default()
        };
        let error = begin(Path::new("nonexistent-input"), "unused", None, network)
            .err()
            .unwrap();
        assert!(error.to_string().contains("Request timeout"));
    }
    #[test]
    fn missing_receipt_is_not_completion_and_abort_is_preserved() {
        let directory = tempfile::tempdir().unwrap();
        let handle = ScanHandle {
            directory: directory.path().into(),
        };
        assert_eq!(handle.status().unwrap().state, "starting");
        assert!(handle.verify_complete().is_err());
        fs::create_dir(directory.path().join("health")).unwrap();
        fs::write(
            directory.path().join("health/check-status.json"),
            br#"{"status":"aborted","phase":"site","completed_targets":9,"total_targets":10}"#,
        )
        .unwrap();
        let state = handle.status().unwrap();
        assert_eq!(state.state, "aborted");
        assert_eq!(state.completed, Some(9));
        assert!(handle.verify_complete().is_err());
        fs::write(
            directory.path().join("run-manifest.json"),
            br#"{"status":"failed","error":"supervisor could not start"}"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("process-exit.json"),
            br#"{"process_exit_code":1}"#,
        )
        .unwrap();
        let failed = handle.status().unwrap();
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.error.as_deref(), Some("supervisor could not start"));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn successful_exit_requires_every_planned_site_and_content_target() {
        let directory = tempfile::tempdir().unwrap();
        let handle = ScanHandle {
            directory: directory.path().into(),
        };
        fs::create_dir(directory.path().join("health")).unwrap();
        record_input(&handle);
        fs::write(
            directory.path().join("process-exit.json"),
            br#"{"process_exit_code":0}"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("health/check-status.json"),
            br#"{"status":"completed","phase":"content","completed_targets":1,"total_targets":1}"#,
        )
        .unwrap();
        fs::write(directory.path().join("health/probe-plan.json"), br#"{"scope":"content","partial":false,"targets":[{"probe_url":"https://example.com/page"}],"site_preflight":{"targets":[{"probe_url":"https://example.com/"}]}}"#).unwrap();
        let conn = Connection::open(handle.db()).unwrap();
        conn.execute_batch("CREATE TABLE health_runs(run_id TEXT,completed INTEGER); CREATE TABLE health_checks(run_id TEXT,bookmark_id TEXT,original_url TEXT,finished_at TEXT); INSERT INTO health_runs VALUES('run',1); INSERT INTO health_checks VALUES('run','site:example','https://example.com/','now');").unwrap();
        assert!(handle.verify_complete().is_err());
        conn.execute(
            "INSERT INTO health_checks VALUES('run','bookmark','https://example.com/page','now')",
            [],
        )
        .unwrap();
        assert!(handle.verify_complete().is_ok());
        fs::write(handle.input(), "changed input").unwrap();
        assert!(handle.verify_complete().is_err());
        fs::write(handle.input(), "original input").unwrap();
        conn.execute("UPDATE health_runs SET completed=0", [])
            .unwrap();
        assert!(handle.verify_complete().is_err());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn completed_empty_content_plan_does_not_require_a_nonexistent_phase() {
        let directory = tempfile::tempdir().unwrap();
        let handle = ScanHandle {
            directory: directory.path().into(),
        };
        fs::create_dir(directory.path().join("health")).unwrap();
        record_input(&handle);
        fs::write(
            directory.path().join("process-exit.json"),
            br#"{"process_exit_code":0}"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("health/check-status.json"),
            br#"{"status":"completed","phase":"site","completed_targets":0,"total_targets":0}"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("health/probe-plan.json"),
            br#"{"scope":"content","partial":false,"targets":[],"site_preflight":{"targets":[]}}"#,
        )
        .unwrap();
        // A check with no eligible site or content targets does not create a database.
        assert!(handle.verify_complete().is_ok());
        fs::write(
            directory.path().join("process-exit.json"),
            br#"{"process_exit_code":1}"#,
        )
        .unwrap();
        assert_eq!(handle.status().unwrap().state, "failed");
        assert!(handle.verify_complete().is_err());
    }

    #[cfg(target_os = "macos")]
    fn record_input(handle: &ScanHandle) {
        fs::write(handle.input(), "original input").unwrap();
        let manifest = serde_json::json!({"input_sha256":sha256(&handle.input()).unwrap()});
        fs::write(
            handle.directory.join("run-manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }
}
