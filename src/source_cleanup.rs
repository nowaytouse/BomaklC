//! A reviewed export authorizes a browser-side preview, never a direct profile write.
//! The private request directory also contains the verified recovery HTML.
pub mod bridge;
pub(crate) mod native;
use crate::health::review::{ReviewAudit, ReviewDocument};
use anyhow::{ensure, Context, Result};
use scraper::{Html, Selector};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::Path,
};

fn sha256_hex(input: impl AsRef<[u8]>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(input) {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    hex
}

#[test]
fn receipt_digest_matches_browser_sha256() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

const PREFIX: &[u8] = b"<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<!-- BomaklC Chrome handoff v1 -->\n";
const BRAVE: &[u8] = b"<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<!-- BomaklC Brave handoff v1 -->\n";

// Keep the producer in sync with the helper's bounded reads. These limits
// apply only to original-bookmark cleanup, not ordinary HTML export.
const PLAN_LIMIT: usize = 128 * 1024 * 1024;
const HTML_LIMIT: usize = 256 * 1024 * 1024;

#[must_use]
pub fn is_bound_input(path: &Path) -> bool {
    let mut prefix = [0; PREFIX.len()];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut prefix))
        .is_ok()
        && (prefix == PREFIX || prefix.starts_with(BRAVE))
}

#[derive(Serialize)]
struct Plan {
    #[serde(skip_serializing_if = "Option::is_none")]
    native_browser: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_commitment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery_sha256: Option<String>,
    schema: &'static str,
    source_sha256: String,
    export_sha256: String,
    removed: Vec<String>,
}

fn refs(html: &[u8]) -> Result<Vec<String>> {
    let doc = Html::parse_document(std::str::from_utf8(html)?);
    let anchors =
        Selector::parse("a[href]").map_err(|e| anyhow::anyhow!("Invalid selector: {e}"))?;
    let mut seen = HashSet::new();
    doc.select(&anchors)
        .map(|a| {
            let id = a
                .value()
                .attr("data-bomaklc-ref")
                .context("Bookmark has no browser binding")?;
            ensure!(
                uuid::Uuid::try_parse(id).is_ok() && seen.insert(id.to_owned()),
                "Ambiguous browser binding"
            );
            Ok(id.to_owned())
        })
        .collect()
}

/// Only the opaque references of explicitly removed occurrences travel to the browser.
pub fn write_plan(doc: &ReviewDocument, audit: &ReviewAudit, destination: &Path) -> Result<usize> {
    let plan = build_plan(doc, audit, false)?;
    publish(destination, &plan.bytes()?)?;
    Ok(plan.removed.len())
}

impl Plan {
    fn bytes(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() <= PLAN_LIMIT,
            "plan.json: {} bytes, limit {} MiB",
            bytes.len(),
            PLAN_LIMIT / (1024 * 1024)
        );
        Ok(bytes)
    }
}

fn build_plan(doc: &ReviewDocument, audit: &ReviewAudit, migrated: bool) -> Result<Plan> {
    ensure!(
        audit.input_path == doc.input_path
            && audit.input_hash == doc.input_hash
            && doc
                .coverage
                .as_ref()
                .and_then(|v| v.get("manual_files_merged"))
                .and_then(|v| v.as_bool())
                != Some(true),
        "This export does not belong to the original browser handoff"
    );
    let input = fs::read(&doc.input_path)?;
    let size = fs::metadata(&audit.output_path)?.len();
    ensure!(
        size <= HTML_LIMIT as u64,
        "Export HTML: {size} bytes, limit 256 MiB"
    );
    let output = fs::read(&audit.output_path)?;
    ensure!(
        (input.starts_with(PREFIX) || input.starts_with(BRAVE))
            && blake3::hash(&input).to_hex().as_str() == doc.input_hash,
        "The original browser handoff is missing or changed"
    );
    ensure!(
        blake3::hash(&output).to_hex().as_str() == audit.output_hash,
        "The reviewed export changed; export again"
    );
    let original = refs(&input)?;
    ensure!(
        original.len() == doc.items.len() && original.len() == audit.source_count,
        "Source counts disagree"
    );
    let mut removed = HashSet::new();
    for row in &audit.removed_items {
        ensure!(
            doc.items.get(row.id).is_some_and(|item| item.id == row.id
                && item.url == row.url
                && item.title == row.title
                && item.path == row.path)
                && removed.insert(row.id),
            "Invalid or repeated source selection"
        );
    }
    ensure!(
        (migrated || !removed.is_empty())
            && removed.len() == audit.removed_count
            && audit.retained_count == original.len() - removed.len(),
        "No verified removal selection"
    );
    let kept: Vec<_> = original
        .iter()
        .enumerate()
        .filter(|(i, _)| !removed.contains(i))
        .map(|(_, r)| r.clone())
        .collect();
    ensure!(
        refs(&output)? == kept,
        "Retained browser identities changed; no original may be removed"
    );
    ensure!(
        !migrated || !kept.is_empty(),
        "No exported bookmarks to migrate"
    );
    Ok(Plan {
        native_browser: None,
        app_commitment: None,
        recovery_sha256: None,
        schema: if migrated {
            "bomaklc-migrated-cleanup-v1"
        } else {
            "bomaklc-source-cleanup-v1"
        },
        source_sha256: sha256_hex(&input),
        export_sha256: sha256_hex(output),
        removed: if migrated {
            kept
        } else {
            original
                .into_iter()
                .enumerate()
                .filter_map(|(i, r)| removed.contains(&i).then_some(r))
                .collect()
        },
    })
}

/// Explicit request only. The destination comes from this session's export,
/// never from a report opened on disk. Missing files are not recreated on read.
pub(crate) fn rebuild_html(doc: &ReviewDocument, audit: &ReviewAudit) -> Result<()> {
    let excluded = audit.removed_items.iter().map(|r| r.id).collect();
    let bytes = doc.replay_export(audit, &excluded)?;
    publish(&audit.output_path, &bytes)
}

fn publish(destination: &Path, bytes: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(
        destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(destination)
        .context("Cannot create a new file without overwriting existing data")?;
    Ok(())
}

pub(crate) struct Request {
    pub link: Option<bridge::Link>,
    profile: Option<native::Profile>,
    pub directory: std::path::PathBuf,
    pub migrated: bool,
    pub count: usize,
    pub browser: &'static str,
    pub rows: Vec<usize>,
    recovery_hash: String,
    digest: String,
    proof: String,
    pub sent: bool,
}

impl Request {
    pub fn profile_label(&self) -> &str {
        self.profile
            .as_ref()
            .map_or(self.browser, |p| p.label.as_str())
    }

    #[cfg(test)]
    pub fn prepare(doc: &ReviewDocument, audit: &ReviewAudit, migrated: bool) -> Result<Self> {
        Self::for_profile(doc, audit, migrated, None)
    }

    pub fn for_profile(
        doc: &ReviewDocument,
        audit: &ReviewAudit,
        migrated: bool,
        profile: Option<&native::Profile>,
    ) -> Result<Self> {
        let (mut plan, rows, recovery) = if let Some(p) = profile {
            p.build(doc, audit, migrated, false)?
        } else {
            let plan = build_plan(doc, audit, migrated)?;
            let excluded: HashSet<_> = audit.removed_items.iter().map(|row| row.id).collect();
            let rows = (0..doc.items.len())
                .filter(|id| excluded.contains(id) != migrated)
                .collect::<Vec<_>>();
            let recovery = doc.recovery_html(&rows)?;
            (plan, rows, recovery)
        };
        // A process reading ready.json must not be able to authorize by simply copying it.
        let proof = uuid::Uuid::new_v4().to_string();
        plan.app_commitment = Some(sha256_hex(proof.as_bytes()));
        ensure!(rows.len() == plan.removed.len(), "Recovery count mismatch");
        ensure!(
            recovery.len() <= HTML_LIMIT,
            "Recovery.html: {} bytes, limit 256 MiB",
            recovery.len()
        );
        let recovery_hash = sha256_hex(recovery.as_bytes());
        plan.recovery_sha256 = Some(recovery_hash.clone());
        let bytes = plan.bytes()?;
        let directory = tempfile::Builder::new().prefix("BomaklC-").tempdir_in(
            audit
                .output_path
                .parent()
                .context("Missing export directory")?,
        )?;
        publish(&directory.path().join("Recovery.html"), recovery.as_bytes())?;
        publish(&directory.path().join("plan.json"), &bytes)?;
        let directory = directory.keep();
        Ok(Self {
            link: None,
            profile: profile.cloned(),
            directory,
            rows,
            recovery_hash,
            migrated,
            count: plan.removed.len(),
            sent: false,
            proof,
            browser: if let Some(p) = profile {
                p.browser
            } else if fs::read(&doc.input_path)?.starts_with(BRAVE) {
                "Brave"
            } else {
                "Chrome"
            },
            digest: sha256_hex(bytes),
        })
    }

    fn marker(&self, name: &str) -> Result<serde_json::Value> {
        if let Some(link) = &self.link {
            return link.marker(name);
        }
        self.read_marker(&self.directory.join(name))
    }

    fn read_marker(&self, path: &Path) -> Result<serde_json::Value> {
        let meta = path
            .symlink_metadata()
            .context("Open the helper and authorize this request first")?;
        ensure!(
            meta.is_file() && meta.len() <= 2048,
            "Invalid helper receipt"
        );
        let mut bytes = Vec::new();
        fs::File::open(path)?.take(2049).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 2048, "Oversized receipt");
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        ensure!(
            value["digest"] == self.digest && value["count"] == self.count,
            "Mismatched receipt"
        );
        Ok(value)
    }

    pub fn ready(&self) -> Result<serde_json::Value> {
        let ready = self.marker("ready.json")?;
        self.validate_ready(&ready)?;
        Ok(ready)
    }

    fn validate_ready(&self, ready: &serde_json::Value) -> Result<()> {
        validate_approval(ready, &self.digest, self.count, &self.recovery_hash)
    }
}

fn validate_approval(
    ready: &serde_json::Value,
    digest: &str,
    count: usize,
    recovery_hash: &str,
) -> Result<()> {
    ensure!(
        ready.as_object().is_some_and(|v| v.len() == 6)
            && ready["digest"] == digest
            && ready["count"] == count,
        "Unexpected authorization fields"
    );
    let expires = ready["expires"].as_i64().context("Missing expiry")?;
    let now = chrono::Utc::now().timestamp_millis();
    ensure!(
        (now + 1..=now + 120_000).contains(&expires)
            && ready["nonce"]
                .as_str()
                .is_some_and(|s| uuid::Uuid::try_parse(s).is_ok()),
        "Authorization expired"
    );
    ensure!(
        ready["receipt_hash"]
            .as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            && ready["recovery_hash"] == recovery_hash,
        "Missing verified recovery file"
    );
    Ok(())
}

impl Request {
    // Browsers without writable directory handles exchange the same signed-off
    // messages by file. Validate before publishing; never trust a download name.
    pub fn import_marker(&self, path: &Path) -> Result<()> {
        ensure!(self.link.is_none(), "Direct connection active");
        let value = self.read_marker(path)?;
        let name = if self.sent {
            self.validate_done(value.clone())?;
            "done.json"
        } else {
            self.validate_ready(&value)?;
            "ready.json"
        };
        publish(&self.directory.join(name), &serde_json::to_vec(&value)?)
    }

    pub fn supports_direct(&self) -> bool {
        cfg!(target_os = "macos") && self.profile.is_some()
    }

    fn verified_plan(
        &self,
        doc: &ReviewDocument,
        audit: &ReviewAudit,
        direct: bool,
    ) -> Result<Plan> {
        ensure!(!self.sent, "Request already sent");
        let mut plan = if let Some(p) = &self.profile {
            let (plan, rows, recovery) = p.build(doc, audit, self.migrated, direct)?;
            ensure!(
                rows == self.rows && sha256_hex(recovery) == self.recovery_hash,
                "Snapshot changed"
            );
            plan
        } else {
            build_plan(doc, audit, self.migrated)?
        };
        plan.app_commitment = Some(sha256_hex(self.proof.as_bytes()));
        plan.recovery_sha256 = Some(self.recovery_hash.clone());
        let bytes = plan.bytes()?;
        let path = self.directory.join("plan.json");
        let meta = path.symlink_metadata()?;
        ensure!(
            sha256_hex(&bytes) == self.digest
                && meta.is_file()
                && meta.len() == bytes.len() as u64
                && fs::read(path)? == bytes,
            "Plan changed"
        );
        let backup = self.directory.join("Recovery.html");
        ensure!(
            backup.symlink_metadata()?.is_file()
                && backup.symlink_metadata()?.len() <= HTML_LIMIT as u64
                && sha256_hex(fs::read(backup)?) == self.recovery_hash,
            "Recovery file changed"
        );
        Ok(plan)
    }

    pub fn confirm(&mut self, doc: &ReviewDocument, audit: &ReviewAudit) -> Result<()> {
        self.verified_plan(doc, audit, self.link.is_some())?;
        let mut ready = self.ready()?;
        ready["app_proof"] = self.proof.clone().into();
        if let Some(link) = &self.link {
            link.confirm(ready)?;
        } else {
            publish(
                &self.directory.join("confirm.json"),
                &serde_json::to_vec(&ready)?,
            )?;
        }
        self.sent = true;
        Ok(())
    }

    pub fn finished(&self) -> Result<()> {
        ensure!(self.sent, "Request not sent");
        self.validate_done(self.marker("done.json")?)
    }

    fn validate_done(&self, done: serde_json::Value) -> Result<()> {
        validate_receipt(done, self.marker("confirm.json")?)
    }
}

fn validate_receipt(mut done: serde_json::Value, mut sent: serde_json::Value) -> Result<()> {
    let token = done.get_mut("receipt").context("Missing receipt")?.take();
    let hash = sha256_hex(token.as_str().context("No receipt proof")?.as_bytes());
    done.as_object_mut()
        .context("Invalid receipt")?
        .remove("receipt");
    sent.as_object_mut()
        .context("Invalid confirmation")?
        .remove("app_proof");
    ensure!(
        done == sent && done["receipt_hash"] == hash,
        "Unverified completion"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::review::Decision;
    use std::collections::BTreeMap;

    #[test]
    #[ignore = "requires explicitly supplied Chrome binary; runs only in a new disposable profile"]
    fn isolated_chrome_delete_restore_roundtrip() -> Result<()> {
        let chrome=std::env::var_os("BOMAKLC_TEST_CHROME").context("Specify a local Google Chrome binary; profiles are always created in a temporary directory")?;
        let test = tempfile::tempdir()?;
        let phase = |name: &str| -> Result<()> {
            let status = std::process::Command::new("node")
                .arg("tests/fixtures/chrome_helper_qa.mjs")
                .arg(&chrome)
                .arg(test.path())
                .arg(name)
                .status()?;
            ensure!(status.success(), "Isolated Chrome phase failed: {name}");
            Ok(())
        };
        phase("capture")?;
        let doc = ReviewDocument::load(&test.path().join("source.html"), None, None)?;
        assert_eq!(doc.items.len(), 2);
        let audit = doc.export_copy(
            &BTreeMap::from([(1, Decision::Remove)]),
            &test.path().join("clean.html"),
            true,
        )?;
        assert_eq!(write_plan(&doc, &audit, &test.path().join("plan.json"))?, 1);
        phase("apply")
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "requires test host and Chrome Canary; registration only inside a disposable browser root"]
    fn isolated_chrome_direct_roundtrip() -> Result<()> {
        use crate::data_types::models::{BrowserInstallation, BrowserKind};
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let browser = std::env::var_os("BOMAKLC_TEST_CHROME").context("Chrome Canary required")?;
        let host = std::path::PathBuf::from(
            std::env::var_os("BOMAKLC_TEST_HOST").context("Host required")?,
        )
        .canonicalize()?;
        let temp = tempfile::tempdir()?;
        let launch = |phase: &str| {
            let mut c = Command::new("node");
            c.arg("tests/fixtures/chrome_helper_qa.mjs")
                .arg(&browser)
                .arg(temp.path())
                .arg(phase);
            c
        };
        ensure!(launch("capture").status()?.success(), "Capture failed");
        let root = temp.path().join("profile");
        let imported = crate::native_sources::collect_selected_browser_copy(
            vec![BrowserInstallation {
                name: "Google Chrome Canary".into(),
                kind: BrowserKind::Chromium("Chrome Canary".into()),
                channel: Some("Canary".into()),
                root_path: root.clone(),
            }],
            vec![],
            &Default::default(),
        )?;
        let doc = imported.document;
        ensure!(
            doc.items.len() == 2 && imported.profiles.len() == 1,
            "Expected isolated native fixture"
        );
        let audit = doc.export_copy(
            &BTreeMap::from([(1, Decision::Remove)]),
            &temp.path().join("export.html"),
            true,
        )?;
        let mut req = Request::for_profile(&doc, &audit, true, imported.profiles.first())?;
        fs::remove_file(&audit.output_path)?;
        let plan = req.verified_plan(&doc, &audit, true)?;
        let folder = root.join("NativeMessagingHosts");
        // The browser loaded the original project location. The app has
        // its own identical copy and a different path-derived extension ID.
        let bundled = temp
            .path()
            .join("BomaklC.app/Contents/Resources/browser-helper");
        fs::create_dir_all(&bundled)?;
        for entry in fs::read_dir(temp.path().join("browser-helper"))? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                fs::copy(entry.path(), bundled.join(entry.file_name()))?;
            }
        }
        req.link = Some(bridge::macos::listen(plan, &bundled, &host, &folder)?);
        assert!(req.confirm(&doc, &audit).is_err());
        let mut child = launch("direct")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
        if line.trim() != "ready" {
            let _ = child.wait();
            anyhow::bail!("No browser approval");
        }
        assert!(req.ready().is_ok());
        assert!(req.finished().is_err());
        assert!(req.import_marker(&req.directory.join("plan.json")).is_err());
        req.confirm(&doc, &audit)?;
        assert!(req.confirm(&doc, &audit).is_err());
        child.stdin.take().unwrap().write_all(b"confirmed\n")?;
        ensure!(child.wait()?.success(), "Direct browser exchange failed");
        req.finished()?;
        for file in ["ready.json", "confirm.json", "done.json"] {
            assert!(!req.directory.join(file).exists());
        }
        drop(req);
        assert!(!folder.join("local.bomaklc.review.json").exists());
        assert!(!audit.output_path.exists());
        Ok(())
    }

    #[test]
    #[ignore = "requires a Brave binary and a new disposable profile"]
    fn isolated_brave_app_migration_roundtrip() -> Result<()> {
        brave_roundtrip(false, false)
    }

    #[test]
    #[ignore = "requires a Brave binary and a new disposable profile"]
    fn isolated_brave_without_pickers_roundtrip() -> Result<()> {
        brave_roundtrip(true, false)
    }

    #[test]
    #[ignore = "requires a Brave binary and a new disposable profile"]
    fn isolated_brave_native_import_roundtrip() -> Result<()> {
        brave_roundtrip(true, true)
    }

    fn brave_roundtrip(files: bool, native: bool) -> Result<()> {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let browser =
            std::env::var_os("BOMAKLC_TEST_BRAVE").context("Specify a Brave executable")?;
        let temp = tempfile::tempdir()?;
        let launch = || {
            let mut cmd = Command::new("node");
            cmd.arg("tests/fixtures/chrome_helper_qa.mjs")
                .arg(&browser)
                .arg(temp.path());
            if files {
                cmd.env("BOMAKLC_QA_NO_PICKERS", "1");
            }
            cmd
        };
        ensure!(
            launch().arg("capture").status()?.success(),
            "Capture failed"
        );
        let imported;
        let (doc, profile) = if native {
            use crate::data_types::models::{BrowserInstallation, BrowserKind};
            imported = crate::native_sources::collect_selected_browser_copy(
                vec![BrowserInstallation {
                    name: "Brave Nightly".into(),
                    kind: BrowserKind::Chromium("Brave Nightly".into()),
                    channel: Some("Nightly".into()),
                    root_path: temp.path().join("profile"),
                }],
                vec![],
                &Default::default(),
            )?;
            assert_eq!(imported.profiles.len(), 1);
            (imported.document, imported.profiles.first())
        } else {
            (
                ReviewDocument::load(&temp.path().join("source.html"), None, None)?,
                None,
            )
        };
        ensure!(doc.items.len() == 2, "Not an isolated fixture");
        let audit = doc.export_copy(
            &BTreeMap::from([(1, Decision::Remove)]),
            &temp.path().join("clean.html"),
            true,
        )?;
        let mut request = Request::for_profile(&doc, &audit, true, profile)?;
        assert_eq!(request.browser, "Brave");
        assert_eq!(request.count, 1);
        assert!(request.confirm(&doc, &audit).is_err());
        if native {
            // Simulate accepting Safari's deletion prompt. The real extension
            // below must accept the recreated file against the original plan.
            fs::remove_file(temp.path().join("clean.html"))?;
            rebuild_html(&doc, &audit)?;
        }
        fs::copy(
            request.directory.join("plan.json"),
            temp.path().join("plan.json"),
        )?;
        let mut child = launch()
            .arg("migrate")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line)?;
        ensure!(line.trim() == "ready", "Helper not armed");
        if files {
            let ready = temp.path().join("ready.json");
            assert!(request
                .import_marker(&temp.path().join("plan.json"))
                .is_err());
            assert!(!request.directory.join("ready.json").exists());
            request.import_marker(&ready)?;
            assert!(request.import_marker(&ready).is_err());
        }
        assert!(request.finished().is_err());
        let recovery = request.directory.join("Recovery.html");
        let saved = fs::read(&recovery)?;
        fs::write(&recovery, b"changed")?;
        assert!(request.confirm(&doc, &audit).is_err());
        assert!(!request.directory.join("confirm.json").exists());
        fs::write(&recovery, saved)?;
        request.confirm(&doc, &audit)?;
        assert!(request.confirm(&doc, &audit).is_err());
        child.stdin.take().unwrap().write_all(b"confirmed\n")?;
        ensure!(child.wait()?.success(), "Migration or restore failed");
        if files {
            assert!(request
                .import_marker(&temp.path().join("ready.json"))
                .is_err());
            assert!(request.finished().is_err());
            request.import_marker(&temp.path().join("done.json"))?;
        }
        request.finished()
    }

    #[test]
    fn large_plan_above_previous_limit_is_serializable() -> Result<()> {
        let plan = Plan {
            native_browser: None,
            app_commitment: Some("a".repeat(64)),
            recovery_sha256: Some("b".repeat(64)),
            schema: "bomaklc-migrated-cleanup-v1",
            source_sha256: "c".repeat(64),
            export_sha256: "d".repeat(64),
            removed: (1..=1_103_198)
                .map(|n| uuid::Uuid::from_u128(n).to_string())
                .collect(),
        };
        assert!(plan.bytes()?.len() >= 43_025_102);
        assert_eq!(PLAN_LIMIT, 128 * 1024 * 1024);
        Ok(())
    }

    #[test]
    fn bound_duplicate_only_writes_the_removed_occurrence_and_rejects_stale_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (src, out, plan) = (
            temp.path().join("source.html"),
            temp.path().join("clean.html"),
            temp.path().join("plan.json"),
        );
        let ids = [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()];
        let links: String=ids.iter().map(|id|format!("<DT><A HREF=\"https://fixture.invalid/identical\" DATA-BOMAKLC-REF=\"{id}\">Same</A>\n")).collect();
        let input = format!("{}<DL><p>\n{links}</DL><p>\n", std::str::from_utf8(PREFIX)?);
        fs::write(&src, &input)?;
        let mut doc = ReviewDocument::load(&src, None, None)?;
        let audit = doc.export_copy(&BTreeMap::from([(1, Decision::Remove)]), &out, true)?;
        assert!(is_bound_input(&src));
        assert_eq!(write_plan(&doc, &audit, &plan)?, 1);
        let bytes = fs::read(&plan)?;
        let data: serde_json::Value = serde_json::from_slice(&bytes)?;
        assert_eq!(data["removed"], serde_json::json!([ids[1]]));
        let mut request = Request::prepare(&doc, &audit, true)?;
        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(request.directory.join("plan.json"))?)?;
        assert_eq!(json["removed"], serde_json::json!([ids[0]]));
        assert_eq!(json["schema"], "bomaklc-migrated-cleanup-v1");
        assert_eq!(
            json["recovery_sha256"],
            sha256_hex(fs::read(request.directory.join("Recovery.html"))?)
        );
        let expired = serde_json::json!({"digest":request.digest,"count":1,"expires":1,"nonce":uuid::Uuid::new_v4()});
        fs::write(
            request.directory.join("ready.json"),
            serde_json::to_vec(&expired)?,
        )?;
        assert!(request.confirm(&doc, &audit).is_err());
        assert!(!request.directory.join("confirm.json").exists());
        assert_eq!(data["export_sha256"], sha256_hex(fs::read(&out)?));
        assert!(write_plan(&doc, &audit, &plan).is_err());
        assert_eq!(fs::read(&plan)?, bytes);
        let second = temp.path().join("refuse.json");
        doc.coverage = Some(serde_json::json!({"manual_files_merged":true}));
        assert!(write_plan(&doc, &audit, &second).is_err());
        doc.coverage = None;
        fs::write(&src, format!("{input}<!-- changed -->"))?;
        assert!(write_plan(&doc, &audit, &second).is_err());
        fs::write(&src, input)?;
        fs::write(&out, b"changed")?;
        assert!(write_plan(&doc, &audit, &second).is_err());
        assert!(!second.exists());
        Ok(())
    }
}
