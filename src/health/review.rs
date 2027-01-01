//! Native review model for exported HTML copies. Manual decisions never change health verdicts.
mod netscape;
#[cfg(feature = "gpui-ui")]
pub(crate) mod resume;
#[cfg(feature = "gpui-ui")]
pub(crate) use netscape::escaped;
pub use netscape::{FolderEdits, FolderPreview};

use anyhow::{ensure, Context, Result};
use chrono::Utc;
use rusqlite::{Connection, OpenFlags};
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize)]
pub struct ReviewEvidence {
    pub backend: String,
    pub status_code: Option<i64>,
    pub error_kind: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Clone, Default)]
struct ReviewSummary {
    verdict: String,
    last_checked_at: Option<String>,
    total_checks: i64,
    evidence: Vec<ReviewEvidence>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReviewItem {
    pub id: usize,
    pub title: String,
    pub url: String,
    pub path: Vec<String>,
    pub verdict: String,
    pub last_checked_at: Option<String>,
    pub total_checks: i64,
    pub evidence: Vec<ReviewEvidence>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Decision {
    Keep,
    Remove,
}

pub struct ReviewDocument {
    /// Ordered occurrence ranges captured by the importer, never inferred from a user's folder names.
    #[cfg(feature = "gpui-ui")]
    pub(crate) origins: Vec<crate::native_sources::Span>,
    pub input_path: PathBuf,
    pub input_hash: String,
    pub items: Vec<ReviewItem>,
    pub coverage: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderMode {
    Original,
    Prune,
    Organize,
}

#[derive(Debug, Serialize)]
pub struct ReviewAudit {
    pub schema_version: &'static str,
    pub generated_at: chrono::DateTime<Utc>,
    pub input_path: PathBuf,
    pub input_hash: String,
    pub output_path: PathBuf,
    pub output_hash: String,
    pub review_layout_hash: String,
    pub source_count: usize,
    pub retained_count: usize,
    pub removed_count: usize,
    pub empty_folders_removed: usize,
    pub folder_mode: FolderMode,
    pub folder_edits: FolderEdits,
    pub folders_merged: usize,
    pub separators_removed: usize,
    pub removed_items: Vec<ReviewItem>,
}

// Imports timestamp synthetic profile folders. Ignore only those folder-date
// attributes for review replay, never for authorizing a cleanup request.
fn review_layout_hash(html: &str) -> Result<String> {
    let dates = regex::Regex::new(r#"(?m)^<DT><H3 ADD_DATE="[0-9]+">"#)?;
    let normalized = dates.replace_all(html, "<DT><H3>");
    Ok(blake3::hash(normalized.as_bytes()).to_hex().to_string())
}

fn parse_export(html: &str) -> Result<Html> {
    let document = Html::parse_document(html);
    ensure!(
        document.select(&selector("a[href], dl")?).next().is_some(),
        "not a bookmark HTML export: no bookmark links or folder list found"
    );
    Ok(document)
}

/// Read only the links reviewed by the App. A health check never rewrites the
/// input, so it need not reconstruct a lossless tree from individual lines.
pub fn check_file_targets(input: &Path) -> Result<Vec<super::BookmarkTargetInput>> {
    let document = parse_export(&fs::read_to_string(input)?)?;
    // Preserve the CLI's occurrence IDs: headings also consume an ordinal.
    Ok(document
        .select(&selector("h3, a[href]")?)
        .enumerate()
        .filter(|(_, entry)| entry.value().name() == "a")
        .map(|(i, anchor)| super::BookmarkTargetInput {
            bookmark_id: format!("file:imported-{}", i + 1),
            original_url: anchor.value().attr("href").unwrap_or_default().to_owned(),
        })
        .collect())
}

impl ReviewDocument {
    pub fn load(input: &Path, db: Option<&Path>, source_review: Option<&Path>) -> Result<Self> {
        ensure!(
            input.is_file(),
            "input must be an existing exported HTML file"
        );
        let input_bytes = fs::read(input).with_context(|| format!("read {}", input.display()))?;
        let html = std::str::from_utf8(&input_bytes).context("exported HTML must be UTF-8")?;
        let parsed = parse_export(html)?;
        let coverage = source_review
            .map(|path| -> Result<Value> {
                serde_json::from_slice(
                    &fs::read(path).with_context(|| format!("read {}", path.display()))?,
                )
                .with_context(|| format!("parse {}", path.display()))
            })
            .transpose()?;
        let summaries = db.map(load_summaries).transpose()?.unwrap_or_default();
        Ok(Self {
            #[cfg(feature = "gpui-ui")]
            origins: Vec::new(),
            input_path: input.to_path_buf(),
            input_hash: blake3::hash(&input_bytes).to_hex().to_string(),
            items: collect_items(&parsed, &summaries)?,
            coverage,
        })
    }

    pub fn export_copy(
        &self,
        decisions: &BTreeMap<usize, Decision>,
        output: &Path,
        confirm: bool,
    ) -> Result<ReviewAudit> {
        self.export_copy_with_options(decisions, output, confirm, false)
    }

    pub fn export_copy_with_options(
        &self,
        decisions: &BTreeMap<usize, Decision>,
        output: &Path,
        confirm: bool,
        remove_empty_folders: bool,
    ) -> Result<ReviewAudit> {
        let mode = if remove_empty_folders {
            FolderMode::Prune
        } else {
            FolderMode::Original
        };
        self.export_copy_with_layout(decisions, output, confirm, mode)
    }

    pub fn export_copy_with_layout(
        &self,
        decisions: &BTreeMap<usize, Decision>,
        output: &Path,
        confirm: bool,
        mode: FolderMode,
    ) -> Result<ReviewAudit> {
        self.export_edited_copy(
            decisions,
            output,
            confirm,
            mode,
            &FolderEdits::default(),
            None,
        )
    }

    /// Produce a recovery file only for these source occurrences. The issuing
    /// browser independently renders its live tree and verifies the bytes.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn recovery_html(&self, ids: &[usize]) -> Result<String> {
        let bytes = fs::read(&self.input_path)?;
        ensure!(
            blake3::hash(&bytes).to_hex().as_str() == self.input_hash,
            "Source changed"
        );
        let document = Html::parse_document(std::str::from_utf8(&bytes)?);
        let anchors = selector("a[href]")?;
        let mut selected = ids.iter().copied().peekable();
        let omitted = document
            .select(&anchors)
            .enumerate()
            .filter_map(|(i, anchor)| selected.next_if_eq(&i).is_none().then_some(anchor))
            .collect::<Vec<_>>();
        ensure!(
            !ids.is_empty() && selected.next().is_none(),
            "Invalid recovery selection"
        );
        let records = netscape::records(
            &document,
            &omitted,
            FolderMode::Prune,
            &FolderEdits::default(),
            None,
        )?;
        // The writer escapes double quotes in text and attribute values.
        let body = records
            .html
            .replace(" DATA-BOMAKLC-REF=\"", " DATA-BOMAKLC-RESTORE=\"");
        let html = format!("{}{body}</DL><p>\n", crate::sync::exporter::NETSCAPE_HEADER);
        let parsed = Html::parse_document(&html);
        ensure!(
            parsed
                .select(&selector("a[href][data-bomaklc-restore]")?)
                .count()
                == ids.len(),
            "Incomplete recovery HTML"
        );
        Ok(html)
    }

    pub fn preview_layout(
        path: &Path,
        input_hash: &str,
        decisions: &BTreeMap<usize, Decision>,
        mode: FolderMode,
        edits: &FolderEdits,
    ) -> Result<FolderPreview> {
        let bytes = fs::read(path)?;
        ensure!(
            blake3::hash(&bytes).to_hex().as_str() == input_hash,
            "Review input changed"
        );
        let document = Html::parse_document(std::str::from_utf8(&bytes)?);
        let omitted = document
            .select(&selector("a[href]")?)
            .enumerate()
            .filter_map(|(i, el)| (decisions.get(&i) == Some(&Decision::Remove)).then_some(el))
            .collect::<Vec<_>>();
        let mut preview = FolderPreview::default();
        netscape::records(&document, &omitted, mode, edits, Some(&mut preview))?;
        Ok(preview)
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn verify_export(
        &self,
        audit: &ReviewAudit,
        excluded: &std::collections::HashSet<usize>,
    ) -> Result<Vec<u8>> {
        let bytes = self.replay_export(audit, excluded)?;
        let meta = audit.output_path.symlink_metadata()?;
        ensure!(
            meta.is_file()
                && meta.len() == bytes.len() as u64
                && fs::read(&audit.output_path)? == bytes,
            "Export changed; export again"
        );
        Ok(bytes)
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn replay_export(
        &self,
        audit: &ReviewAudit,
        excluded: &std::collections::HashSet<usize>,
    ) -> Result<Vec<u8>> {
        ensure!(
            audit.input_hash == self.input_hash && audit.input_path == self.input_path,
            "Different review"
        );
        let input = fs::read(&self.input_path)?;
        ensure!(
            blake3::hash(&input).to_hex().as_str() == self.input_hash,
            "Source changed"
        );
        let html = Html::parse_document(std::str::from_utf8(&input)?);
        let omitted = html
            .select(&selector("a[href]")?)
            .enumerate()
            .filter_map(|(i, a)| excluded.contains(&i).then_some(a))
            .collect::<Vec<_>>();
        let records = netscape::records(
            &html,
            &omitted,
            audit.folder_mode,
            &audit.folder_edits,
            None,
        )?;
        let bytes = format!(
            "{}{}</DL><p>\n",
            crate::sync::exporter::NETSCAPE_HEADER,
            records.html
        )
        .into_bytes();
        ensure!(bytes.len() <= 256 * 1024 * 1024, "Oversized export");
        if blake3::hash(&bytes).to_hex().as_str() == audit.output_hash {
            return Ok(bytes);
        }
        // A matched earlier export may have different synthetic folder dates.
        // Pin its actual bytes as well as both independently rendered layouts.
        // Never synthesize a replacement when only the normalized layout matches.
        let stored = resume::read(&audit.output_path)?;
        ensure!(
            blake3::hash(&stored).to_hex().as_str() == audit.output_hash
                && review_layout_hash(std::str::from_utf8(&stored)?)? == audit.review_layout_hash
                && review_layout_hash(std::str::from_utf8(&bytes)?)? == audit.review_layout_hash,
            "Export changed; export again"
        );
        Ok(stored)
    }

    pub fn export_edited_copy(
        &self,
        decisions: &BTreeMap<usize, Decision>,
        output: &Path,
        confirm: bool,
        mode: FolderMode,
        edits: &FolderEdits,
        preview_digest: Option<&str>,
    ) -> Result<ReviewAudit> {
        ensure!(
            confirm,
            "explicit confirmation is required to export a reviewed copy"
        );
        for id in decisions.keys() {
            ensure!(*id < self.items.len(), "unknown review item ID: {id}");
        }
        let audit_path = audit_path_for(output);
        ensure!(output != audit_path, "output and audit paths must differ");
        ensure_absent(output)?;
        ensure_absent(&audit_path)?;
        let input = fs::canonicalize(&self.input_path).context("resolve input copy")?;
        for target in [output, audit_path.as_path()] {
            let parent = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let resolved = fs::canonicalize(parent)
                .with_context(|| format!("resolve output directory {}", parent.display()))?
                .join(target.file_name().context("output needs a filename")?);
            ensure!(resolved != input, "output must not replace the input copy");
        }

        let input_bytes = fs::read(&self.input_path).context("re-read input copy")?;
        ensure!(
            blake3::hash(&input_bytes).to_hex().as_str() == self.input_hash,
            "input copy changed since review began"
        );
        let source = std::str::from_utf8(&input_bytes).context("exported HTML must be UTF-8")?;
        let document = Html::parse_document(source);
        let anchors = selector("a[href]")?;
        let headings = selector("h3")?;
        let before_headings = document.select(&headings).count();
        let before = snapshot(&document, &anchors);
        ensure!(
            before.len() == self.items.len(),
            "input bookmark count changed"
        );
        let mut retained = Vec::new();
        let mut omitted = Vec::new();
        let mut removed_items = Vec::new();
        for (id, anchor) in document.select(&anchors).enumerate() {
            ensure!(
                anchor.value().attr("href") == Some(self.items[id].url.as_str()),
                "input bookmark order changed"
            );
            if decisions.get(&id) == Some(&Decision::Remove) {
                omitted.push(anchor);
                removed_items.push(self.items[id].clone());
            } else {
                retained.push(before[id].clone());
            }
        }
        let records = netscape::records(&document, &omitted, mode, edits, None)?;
        if let Some(expected) = preview_digest {
            ensure!(
                blake3::hash(records.html.as_bytes()).to_hex().as_str() == expected,
                "The export preview has changed; preview again"
            );
        }
        let output_html = format!(
            "{}{}</DL><p>\n",
            crate::sync::exporter::NETSCAPE_HEADER,
            records.html
        );
        let verified = Html::parse_document(&output_html);
        let mut actual = snapshot(&verified, &anchors);
        if mode == FolderMode::Organize {
            // Compare complete occurrences, not URL sets: metadata, path and multiplicity matter.
            retained.sort_unstable();
            actual.sort_unstable();
        }
        ensure!(
            actual == retained,
            "retained bookmark URL or metadata changed"
        );
        let after_headings = verified
            .select(&headings)
            .map(|h| h.html())
            .collect::<Vec<_>>();
        ensure!(
            after_headings.len() + records.pruned + records.merged == before_headings
                && after_headings == records.headings,
            "folder metadata changed"
        );
        let audit = ReviewAudit {
            schema_version: "bookmark-review-audit-v1",
            generated_at: Utc::now(),
            input_path: self.input_path.clone(),
            input_hash: self.input_hash.clone(),
            output_path: output.to_path_buf(),
            output_hash: blake3::hash(output_html.as_bytes()).to_hex().to_string(),
            review_layout_hash: review_layout_hash(&output_html)?,
            empty_folders_removed: records.pruned,
            folder_mode: mode,
            folder_edits: edits.clone(),
            folders_merged: records.merged,
            separators_removed: records.separators_removed,
            source_count: self.items.len(),
            retained_count: retained.len(),
            removed_count: removed_items.len(),
            removed_items,
        };
        ensure!(
            blake3::hash(&fs::read(&self.input_path)?).to_hex().as_str() == self.input_hash,
            "input copy changed before output write"
        );
        let audit_json = serde_json::to_vec_pretty(&audit)?;
        let output_temp = prepare_temp(output, output_html.as_bytes())?;
        let audit_temp = prepare_temp(&audit_path, &audit_json)?;
        ensure!(
            blake3::hash(&fs::read(&self.input_path)?).to_hex().as_str() == self.input_hash,
            "input copy changed before publish"
        );
        // Publish new files only. If the second publish fails, remove only the first file we made.
        let published = output_temp
            .persist_noclobber(output)
            .with_context(|| format!("publish new {}", output.display()))?;
        if let Err(error) = audit_temp.persist_noclobber(&audit_path) {
            remove_if_same_file(output, &published)?;
            return Err(error).with_context(|| format!("publish new {}", audit_path.display()));
        }
        Ok(audit)
    }
}

/// Safe, ordered records for assembling an in-memory/local workspace from several exports.
#[cfg(feature = "gpui-ui")]
pub(crate) fn netscape_bookmark_fragment(doc: &Html) -> Result<String> {
    Ok(netscape::records(
        doc,
        &[],
        FolderMode::Original,
        &FolderEdits::default(),
        None,
    )?
    .html)
}

pub fn audit_path_for(output: &Path) -> PathBuf {
    output.with_extension("review-audit.json")
}

fn ensure_absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => anyhow::bail!("refusing to overwrite existing {}", path.display()),
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}

fn selector(value: &str) -> Result<Selector> {
    Selector::parse(value).map_err(|error| anyhow::anyhow!("invalid selector: {error}"))
}

fn snapshot(document: &Html, anchors: &Selector) -> Vec<(String, Vec<String>)> {
    document
        .select(anchors)
        .map(|a| (a.html(), folder_path(a)))
        .collect()
}

fn prepare_temp(path: &Path, data: &[u8]) -> Result<tempfile::NamedTempFile> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("create temporary file in {}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

fn remove_if_same_file(path: &Path, published: &File) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let original = published.metadata()?;
        let current = fs::symlink_metadata(path)?;
        if original.dev() == current.dev() && original.ino() == current.ino() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (path, published);
        anyhow::bail!("audit publish failed; output needs manual removal on this platform");
    }
}

fn collect_items(
    document: &Html,
    summaries: &HashMap<String, ReviewSummary>,
) -> Result<Vec<ReviewItem>> {
    let anchors = selector("a[href]")?;
    Ok(document
        .select(&anchors)
        .enumerate()
        .map(|(id, anchor)| {
            let url = anchor.value().attr("href").unwrap_or_default().to_owned();
            let summary = summaries.get(&url).cloned().unwrap_or_default();
            ReviewItem {
                id,
                title: anchor.text().collect(),
                url,
                path: folder_path(anchor),
                verdict: if summary.verdict.is_empty() {
                    "untested".into()
                } else {
                    summary.verdict
                },
                last_checked_at: summary.last_checked_at,
                total_checks: summary.total_checks,
                evidence: summary.evidence,
            }
        })
        .collect())
}

fn folder_path(anchor: ElementRef<'_>) -> Vec<String> {
    folder_headings(anchor)
        .iter()
        .map(|h| h.text().collect())
        .collect()
}

fn preceding_record(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let previous = el
        .prev_siblings()
        .filter_map(ElementRef::wrap)
        .find(|e| !matches!(e.value().name(), "p" | "dd"))?;
    match previous.value().name() {
        "h3" | "a" => Some(previous),
        "dt" => previous
            .child_elements()
            .find(|e| matches!(e.value().name(), "h3" | "a")),
        _ => None,
    }
}

pub(crate) fn folder_headings(anchor: ElementRef<'_>) -> Vec<ElementRef<'_>> {
    let mut path = Vec::new();
    for list in anchor.ancestors().filter_map(ElementRef::wrap) {
        if list.value().name() != "dl" {
            continue;
        }
        let heading = preceding_record(list).or_else(|| {
            list.parent()
                .and_then(ElementRef::wrap)
                .filter(|p| p.value().name() == "dd")
                .and_then(preceding_record)
        });
        if let Some(heading) = heading.filter(|h| h.value().name() == "h3") {
            path.push(heading);
        }
    }
    path.reverse();
    path
}

pub(crate) struct RememberedResult {
    pub url: String,
    verdict: String,
    at: String,
    status: i64,
}

/// Remembered rows belong to this completed scan, but never to its real-request tables.
pub(crate) fn remembered_results(
    tx: &rusqlite::Transaction<'_>,
    scope: &str,
) -> Result<Vec<RememberedResult>> {
    let present: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='health_scans')",
        [],
        |r| r.get(0),
    )?;
    if !present {
        return Ok(Vec::new());
    } // Older exports predate invocation membership.
    let mut query = tx.prepare(
        "SELECT t.bookmark_id,t.original_url,t.result_json,s.config_hash,s.started_at
        FROM health_scan_targets t JOIN health_scans s USING(scan_id)
        WHERE s.scope=?1 AND s.completed=1 AND s.rule_version=?2
        AND json_extract(t.result_json,'$.observations[0].backend')='green_memory'
        ORDER BY s.rowid DESC",
    )?;
    let mut rows = query.query(rusqlite::params![
        scope,
        super::state_machine::CURRENT_HEALTH_RULE_VERSION
    ])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let json: Value = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
        let id = row.get_ref(0)?.as_str()?;
        let url = row.get_ref(1)?.as_str()?;
        let obs = &json["observations"][0];
        let src = &obs["source"];
        let time = |value: &Value| -> Result<chrono::DateTime<Utc>> {
            Ok(chrono::DateTime::parse_from_rfc3339(
                value.as_str().context("Missing green observation time")?,
            )?
            .to_utc())
        };
        let start = time(&obs["started_at"])?;
        let end = time(&obs["finished_at"])?;
        let scanned = chrono::DateTime::parse_from_rfc3339(row.get_ref(4)?.as_str()?)?.to_utc();
        let status = obs["status_code"]
            .as_i64()
            .context("Missing remembered HTTP status")?;
        let verdict = json["verdict"]
            .as_str()
            .context("Missing remembered verdict")?;
        ensure!(
            json["bookmark_id"] == id
                && json["url"] == url
                && matches!(verdict, "live" | "recovered")
                && json["observations"]
                    .as_array()
                    .is_some_and(|a| a.len() == 1)
                && obs["actual_request"] == "no"
                && obs["cache_hit"] == true
                && obs["request_method"] == "REUSE"
                && (200..300).contains(&status)
                && start <= end
                && end <= scanned
                && super::state_machine::StateMachine::is_current_evidence(start, scanned)
                && src["config_hash"] == row.get_ref(3)?.as_str()?
                && src["rule_version"] == super::state_machine::CURRENT_HEALTH_RULE_VERSION
                && ["run_id", "check_id"].iter().all(|&key| src[key]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                    && src[key] == obs[key]),
            "Invalid remembered green evidence in batch"
        );
        out.push(RememberedResult {
            url: url.to_owned(),
            verdict: verdict.to_owned(),
            at: end.to_rfc3339(),
            status,
        });
    }
    Ok(out)
}

fn load_summaries(path: &Path) -> Result<HashMap<String, ReviewSummary>> {
    ensure!(path.is_file(), "health DB must be an existing file");
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("open read-only health DB {}", path.display()))?;
    conn.pragma_update(None, "query_only", "ON")?;
    let tx = conn.unchecked_transaction()?;
    // Only a summary whose exact content check belongs to a completed run is evidence.
    // URL matching is exact; site:* aggregate rows are never assigned to bookmarks.
    let mut stmt = tx.prepare(
        "WITH ranked AS (
            SELECT s.url, s.current_verdict, s.last_checked_at, s.total_checks,
                   c.check_id, r.rule_version,
                   ROW_NUMBER() OVER (
                     PARTITION BY s.url ORDER BY s.last_checked_at DESC, c.finished_at DESC, c.check_id DESC, s.summary_id DESC
                   ) AS rank
            FROM health_summaries s
            JOIN health_runs r ON r.run_id = s.last_run_id AND r.completed = 1
            JOIN health_checks c ON c.run_id = r.run_id
                AND c.bookmark_id = s.bookmark_id AND c.original_url = s.url
                AND c.finished_at IS NOT NULL
            WHERE s.bookmark_id NOT LIKE 'site:%'
        )
        SELECT ranked.url, ranked.current_verdict, ranked.last_checked_at,
               ranked.total_checks, a.backend, a.status_code, a.error_kind, a.finished_at,
               ranked.rule_version
        FROM ranked
        LEFT JOIN health_attempts a ON a.check_id = ranked.check_id
        WHERE ranked.rank = 1
        ORDER BY ranked.url, a.attempt_index, a.attempt_id",
    )?;
    let mut rows = stmt.query([])?;
    let mut summaries = HashMap::new();
    while let Some(row) = rows.next()? {
        let url: String = row.get(0)?;
        let verdict = row.get(1)?;
        let last_checked_at = row.get(2)?;
        let total_checks = row.get::<_, i64>(3)?.max(0);
        let recorded_rule: Option<String> = row.get(8)?;
        let current_rule = crate::health::state_machine::CURRENT_HEALTH_RULE_VERSION;
        let current_rules = recorded_rule.as_deref() == Some(current_rule);
        let summary = summaries.entry(url).or_insert_with(|| ReviewSummary {
            verdict: if current_rules { verdict } else { "needs_review".to_string() },
            last_checked_at,
            total_checks,
            evidence: if current_rules { Vec::new() } else {
                vec![ReviewEvidence {
                    backend: "rule_policy".to_string(),
                    error_kind: Some(format!("RuleVersionMismatch: recorded={}, current={current_rule}; recheck required", recorded_rule.as_deref().unwrap_or("unknown"))),
                    ..Default::default()
                }]
            },
        });
        if let Some(backend) = row.get::<_, Option<String>>(4)? {
            summary.evidence.push(ReviewEvidence {
                backend,
                status_code: row.get(5)?,
                error_kind: row.get(6)?,
                finished_at: row.get(7)?,
            });
        }
    }
    drop(rows);
    drop(stmt);
    for green in remembered_results(&tx, "content")? {
        summaries.entry(green.url).or_insert_with(|| ReviewSummary {
            verdict: green.verdict,
            last_checked_at: Some(green.at.clone()),
            total_checks: 0,
            evidence: vec![ReviewEvidence {
                backend: "green_memory".into(),
                status_code: Some(green.status),
                error_kind: None,
                finished_at: Some(green.at),
            }],
        });
    }
    tx.commit()?;
    Ok(summaries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    #[cfg(not(unix))]
    #[test]
    fn cleanup_without_file_identity_preserves_the_published_copy() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("review.html");
        fs::write(&output, b"published").unwrap();
        let published = File::open(&output).unwrap();
        let error = remove_if_same_file(&output, &published).unwrap_err();
        assert!(error.to_string().contains("manual removal"));
        assert_eq!(fs::read(&output).unwrap(), b"published");
    }

    #[test]
    fn duplicate_occurrence_removal_preserves_sibling_and_folder_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("export.html");
        let output = dir.path().join("reviewed.html");
        let html = "<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><p><DT><H3 ADD_DATE='42'>Folder</H3><DL><p><DT><A HREF='https://x/' ADD_DATE='1'>One</A><DT><A HREF='https://x/' ADD_DATE='2'>Two</A></DL><p></DL><p>";
        fs::write(&input, html).unwrap();
        let doc = ReviewDocument::load(&input, None, None).unwrap();
        assert_eq!(doc.items[0].path, ["Folder"]);
        assert_eq!(doc.items[1].path, ["Folder"]);
        let audit = doc
            .export_copy(&BTreeMap::from([(0, Decision::Remove)]), &output, true)
            .unwrap();
        assert_eq!((audit.removed_count, audit.retained_count), (1, 1));
        let saved = fs::read_to_string(&output).unwrap();
        let parsed = Html::parse_document(&saved);
        let anchor = parsed.select(&selector("a[href]").unwrap()).next().unwrap();
        assert_eq!(anchor.value().attr("add_date"), Some("2"));
        assert_eq!(anchor.text().collect::<String>(), "Two");
        let folder = parsed.select(&selector("h3").unwrap()).next().unwrap();
        assert_eq!(folder.value().attr("add_date"), Some("42"));
        assert_eq!(fs::read_to_string(&input).unwrap(), html);
        assert!(audit_path_for(&output).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&output, &audit_path_for(&output)] {
                assert_eq!(
                    fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
    }

    #[test]
    fn rejects_stale_input_invalid_decisions_and_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("export.html");
        let output = dir.path().join("reviewed.html");
        fs::write(&input, "<a href='x'>X</a>").unwrap();
        let doc = ReviewDocument::load(&input, None, None).unwrap();
        assert!(doc.export_copy(&BTreeMap::new(), &output, false).is_err());
        assert!(doc
            .export_copy(&BTreeMap::from([(2, Decision::Remove)]), &output, true)
            .is_err());
        assert!(doc.export_copy(&BTreeMap::new(), &input, true).is_err());
        fs::write(audit_path_for(&output), "existing audit").unwrap();
        assert!(doc.export_copy(&BTreeMap::new(), &output, true).is_err());
        assert!(!output.exists());
        assert_eq!(
            fs::read_to_string(audit_path_for(&output)).unwrap(),
            "existing audit"
        );
        fs::remove_file(audit_path_for(&output)).unwrap();
        fs::write(&input, "<a href='y'>Y</a>").unwrap();
        assert!(doc.export_copy(&BTreeMap::new(), &output, true).is_err());
        assert!(!output.exists());
    }

    #[test]
    fn read_only_db_ignores_site_and_incomplete_runs() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("health.sqlite");
        let db = crate::health::db::HealthDatabase::open(&db_path).unwrap();
        let now = Utc::now().to_rfc3339();
        for (run, completed, bookmark, url, verdict) in [
            ("complete", 1, "content:1", "https://x/", "needs_review"),
            ("site", 1, "site:x", "https://site/", "confirmed_dead"),
            (
                "partial",
                0,
                "content:2",
                "https://partial/",
                "confirmed_dead",
            ),
        ] {
            db.conn.execute("INSERT INTO health_runs (run_id,started_at,finished_at,completed,mode,rule_version) VALUES (?1,?2,?2,?3,'standard',?4)", params![run, now, completed, crate::health::state_machine::CURRENT_HEALTH_RULE_VERSION]).unwrap();
            db.conn.execute("INSERT INTO health_checks (check_id,run_id,bookmark_id,original_url,started_at,finished_at,run_verdict) VALUES (?1,?1,?2,?3,?4,?4,?5)", params![run, bookmark, url, now, verdict]).unwrap();
            db.conn.execute("INSERT INTO health_summaries (summary_id,bookmark_id,url,last_run_id,last_checked_at,current_verdict,total_checks,consecutive_failures) VALUES (?1,?2,?3,?4,?5,?6,1,0)", params![run, bookmark, url, run, now, verdict]).unwrap();
        }
        db.conn.execute(
            "INSERT INTO health_attempts (attempt_id,check_id,backend,backend_version,route,attempt_index,actual_request,cache_hit,method,status_code,error_kind,initial_url,redirect_count,response_time_ms,confidence,finished_at) VALUES ('attempt','complete','curl','1','direct',0,'yes',0,'GET',403,NULL,'https://x/',0,1,1,?1)",
            params![now],
        ).unwrap();
        drop(db);
        let before = fs::read(&db_path).unwrap();
        let summaries = load_summaries(&db_path).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries["https://x/"].evidence[0].backend, "curl");
        assert_eq!(fs::read(&db_path).unwrap(), before);
    }

    #[test]
    fn accuracy_review_downgrades_stale_rules_without_changing_the_db() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.html");
        let db_path = dir.path().join("health.sqlite");
        fs::write(&input, "<DL><DT><A HREF='https://old.example/'>Old</A><DT><A HREF='https://new.example/'>New</A></DL>").unwrap();
        let db = crate::health::db::HealthDatabase::open(&db_path).unwrap();
        let now = Utc::now().to_rfc3339();
        for (run, url, rule, verdict) in [
            ("old", "https://old.example/", "8", "confirmed_dead"),
            (
                "new",
                "https://new.example/",
                crate::health::state_machine::CURRENT_HEALTH_RULE_VERSION,
                "live",
            ),
        ] {
            db.conn.execute("INSERT INTO health_runs (run_id,started_at,finished_at,completed,mode,rule_version) VALUES (?1,?2,?2,1,'standard',?3)", params![run, now, rule]).unwrap();
            db.conn.execute("INSERT INTO health_checks (check_id,run_id,bookmark_id,original_url,started_at,finished_at,run_verdict) VALUES (?1,?1,?1,?2,?3,?3,?4)", params![run, url, now, verdict]).unwrap();
            db.conn.execute("INSERT INTO health_summaries (summary_id,bookmark_id,url,last_run_id,last_checked_at,current_verdict,total_checks,consecutive_failures) VALUES (?1,?1,?2,?1,?3,?4,1,0)", params![run, url, now, verdict]).unwrap();
        }
        drop(db);
        let before = fs::read(&db_path).unwrap();
        let doc = ReviewDocument::load(&input, Some(&db_path), None).unwrap();
        assert_eq!(doc.items[0].verdict, "needs_review");
        assert!(doc.items[0].evidence.iter().any(|e| e
            .error_kind
            .as_deref()
            .is_some_and(|error| error.starts_with("RuleVersionMismatch:"))));
        assert_eq!(doc.items[1].verdict, "live");
        assert_eq!(fs::read(&db_path).unwrap(), before);
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("export.html");
        fs::write(&input, [b'<', 0xff, b'>']).unwrap();
        assert!(ReviewDocument::load(&input, None, None).is_err());
        fs::write(&input, "ordinary text, not a bookmark export").unwrap();
        assert!(ReviewDocument::load(&input, None, None).is_err());
        fs::write(&input, "<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><p></DL>").unwrap();
        assert!(ReviewDocument::load(&input, None, None)
            .unwrap()
            .items
            .is_empty());
    }

    #[test]
    fn preview_exceptions_match_written_tree_and_stale_preview_cannot_publish() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("in.html");
        let output = dir.path().join("out.html");
        fs::write(
            &input,
            r#"<DL><DT><H3>Parent</H3><DL><DT><H3>Empty</H3><DL></DL></DL>
        <DT><H3>Same</H3><DL><DT><A HREF="https://a.test">A</A></DL>
        <DT><H3>Same</H3><DL><DT><A HREF="https://b.test">B</A></DL></DL>"#,
        )?;
        let doc = ReviewDocument::load(&input, None, None)?;
        let mode = FolderMode::Organize;
        let decisions = BTreeMap::new();
        let preview = |edits: &FolderEdits| {
            ReviewDocument::preview_layout(&input, &doc.input_hash, &decisions, mode, edits)
        };
        let mut edits = FolderEdits::default();
        let before = preview(&edits)?;
        assert_eq!((before.pruned, before.merged), (2, 1));
        for c in before.changes {
            if c.merge_into.is_some() {
                edits.keep_separate.insert(c.id);
            }
            if c.path.ends_with("Empty") {
                edits.keep_empty.insert(c.id);
            }
        }
        let after = preview(&edits)?;
        assert_eq!((after.pruned, after.merged), (0, 0));
        assert!(after.changes.iter().all(|c| c.exempt));
        assert_eq!(
            after
                .rows
                .iter()
                .map(|r| (r.depth, r.title.as_str()))
                .collect::<Vec<_>>(),
            [
                (0, "Parent"),
                (1, "Empty"),
                (0, "Same"),
                (1, "A"),
                (0, "Same"),
                (1, "B")
            ]
        );
        assert!(doc
            .export_edited_copy(
                &decisions,
                &output,
                true,
                mode,
                &edits,
                Some(&before.digest)
            )
            .is_err());
        assert!(!output.exists());
        doc.export_edited_copy(&decisions, &output, true, mode, &edits, Some(&after.digest))?;
        let html = fs::read_to_string(output)?;
        assert_eq!(html.matches("<H3>Same").count(), 2);
        assert!(html.contains("<H3>Empty"));
        Ok(())
    }

    #[test]
    fn organized_copy_prunes_dead_branches_and_combines_matching_folders() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("in.html");
        let output = dir.path().join("out.html");
        let original = r#"<DL>
<DT><A HREF="https://root.test">Root</A>
<DT><H3>Gone</H3><DL><DT><H3>Nested</H3><DL><HR><DT><A HREF="https://gone.test">Gone</A></DL></DL>
<DT><H3>Work</H3><DL><DT><A HREF="https://same.test">First</A><DD>First note</DL>
<DT><H3>Work</H3><DL><DT><A HREF="https://same.test" TAGS="second">Second</A><DD>Second note</DL>
</DL>"#;
        fs::write(&input, original)?;
        let doc = ReviewDocument::load(&input, None, None)?;
        let decisions = BTreeMap::from([(1, Decision::Remove)]);
        let audit = doc.export_copy_with_layout(&decisions, &output, true, FolderMode::Organize)?;
        assert_eq!(audit.empty_folders_removed, 2);
        assert_eq!((audit.folders_merged, audit.separators_removed), (1, 1));
        let html = fs::read_to_string(&output)?;
        assert_eq!(html.matches("<DT><H3").count(), 1);
        assert!(!html.contains("<HR"));
        assert!(html.contains("First note") && html.contains("Second note"));
        assert!(html.contains("TAGS=\"second\""));
        let saved = ReviewDocument::load(&output, None, None)?;
        assert_eq!(
            saved
                .items
                .iter()
                .map(|i| i.title.as_str())
                .collect::<Vec<_>>(),
            ["First", "Second", "Root"]
        );
        assert_eq!(saved.items[0].path, ["Work"]);
        assert_eq!(saved.items[1].path, ["Work"]);
        assert!(saved.items[2].path.is_empty());
        assert_eq!(fs::read_to_string(input)?, original);
        Ok(())
    }

    #[test]
    fn nested_netscape_copy_removes_only_selected_occurrences() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("input.html");
        let output = dir.path().join("reviewed.html");
        let original = include_bytes!("../../tests/fixtures/review-bookmarks.html");
        fs::write(&input, original)?;
        let doc = ReviewDocument::load(&input, None, None)?;
        assert_eq!(doc.items.len(), 5);
        assert_eq!(doc.items[3].path, ["工作 & 资料", "子文件夹"]);
        let audit = doc.export_copy(
            &BTreeMap::from([(1, Decision::Remove), (3, Decision::Remove)]),
            &output,
            true,
        )?;
        let saved = ReviewDocument::load(&output, None, None)?;
        assert_eq!((audit.removed_count, saved.items.len()), (2, 3));
        assert_eq!(saved.items[1].title, "重复条目 B");
        assert_eq!(saved.items[0].url, "https://example.com/a?x=1&y=2");
        assert_eq!(fs::read(input)?, original);
        Ok(())
    }
}
