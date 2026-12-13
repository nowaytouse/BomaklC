//! Source-level import evidence for the native, copy-only bookmark cleaner.
//!
//! Discovery, a successful empty read, and an unsupported collection are different
//! states. A report count is the number of source records before deduplication;
//! it is never evidence of universal browser or Profile coverage.

use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;

use crate::health::review::ReviewDocument;
use crate::sync::cancellation::Cancellation;
use crate::sync::{reading_list, ExportConfig, SyncEngine};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceState {
    Imported,
    Empty,
    Detected,
    Unsupported,
    Unavailable,
    PermissionDenied,
    Failed,
    Unverified,
    Skipped,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceRow {
    pub browser: String,
    pub profile: String,
    /// Stable collection key; the UI supplies its localized label.
    pub collection: String,
    pub state: SourceState,
    /// Successfully read source records, not distinct URLs or retained records.
    pub count: Option<usize>,
    pub detail: String,
}

/// Only the interactive importer creates these ranges. Never trust a supplied
/// report or parse a browser identity out of an arbitrary folder title.
#[derive(Clone, Debug)]
pub(crate) struct Span {
    pub start: usize,
    pub len: usize,
    pub browser: String,
    pub profile: String,
    pub kind: &'static str,
}

impl Span {
    pub fn file(start: usize, len: usize, path: &Path) -> Self {
        Self {
            start,
            len,
            browser: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            profile: String::new(),
            kind: "file",
        }
    }
}

pub struct BrowserImport {
    pub(crate) profiles: Vec<crate::source_cleanup::native::Profile>,
    pub document: ReviewDocument,
    /// Retain this while the document is open; no browser source is writable.
    pub directory: tempfile::TempDir,
    pub sources: Vec<SourceRow>,
}

impl SourceRow {
    pub fn is_shared_safari_store(&self) -> bool {
        matches!(
            self.browser.as_str(),
            "Safari" | "Safari Technology Preview"
        ) && matches!(self.collection.as_str(), "bookmarks" | "reading_list")
    }
}

/// Count only profiles that contributed records, not detected, empty, or failed stores.
pub fn imported_profiles(rows: &[SourceRow]) -> Vec<String> {
    rows.iter()
        .filter(|r| {
            matches!(r.collection.as_str(), "bookmarks" | "reading_list")
                && r.state == SourceState::Imported
                && r.count.is_some_and(|n| n > 0)
                && !r.profile.is_empty()
                && r.profile != "Unidentified Profile"
                && !r.is_shared_safari_store()
        })
        .map(|r| format!("{} · {}", r.browser, r.profile))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
pub(crate) fn collect_selected_browser_copy(
    bookmarks: Vec<crate::data_types::models::BrowserInstallation>,
    reading_lists: Vec<crate::data_types::models::BrowserInstallation>,
    cancellation: &Cancellation,
) -> Result<BrowserImport> {
    collect_selected_browser_copy_with_issues(bookmarks, reading_lists, Vec::new(), cancellation)
}

pub(crate) fn collect_selected_browser_copy_with_issues(
    bookmarks: Vec<crate::data_types::models::BrowserInstallation>,
    reading_lists: Vec<crate::data_types::models::BrowserInstallation>,
    issues: Vec<Value>,
    cancellation: &Cancellation,
) -> Result<BrowserImport> {
    cancellation.check()?;
    anyhow::ensure!(
        !bookmarks.is_empty() || !reading_lists.is_empty(),
        "Select at least one browser collection"
    );
    let directory = tempfile::Builder::new()
        .prefix("bookmark-cleaner-import-")
        .tempdir()
        .context("create private browser-import directory")?;
    let html = directory.path().join("import.html");
    let report_path = directory.path().join("import-report.json");
    let html_path = html.to_str().context("import path must be UTF-8")?;
    let json_path = report_path
        .to_str()
        .context("source-report path must be UTF-8")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("create browser-import worker runtime")?;
    let mut profiles = Vec::new();
    runtime.block_on(async {
        let (extra, reports) = reading_list::collect_installed_lists_cancellable(
            "all",
            reading_lists,
            issues,
            true,
            cancellation,
        )
        .context("read supported browser/Profile reading lists")?;
        cancellation.check()?;
        SyncEngine::new()?
            .with_import_cancellation(cancellation.clone())
            .with_import_installations(bookmarks)
            .export_inspecting_snapshots(
                None,
                html_path,
                Some(json_path),
                &ExportConfig {
                    no_wrap: true,
                    // Import is lossless. Health checking decides URL eligibility;
                    // unsupported/nonpublic schemes are not silently discarded.
                    exclude_onion: false,
                    ..ExportConfig::default()
                },
                extra,
                reports,
                |inventory, offset| {
                    profiles = crate::source_cleanup::native::capture(inventory, offset);
                },
            )
            .await
            .context("export isolated browser/Profile bookmark copies")
    })?;
    cancellation.check()?;
    let mut document = ReviewDocument::load(&html, None, Some(&report_path))?;
    // A source mapping failure must not disable ordinary copy-only import.
    document.origins = imported_ranges(&document).unwrap_or_default();
    cancellation.check()?;
    let sources = document
        .coverage
        .as_ref()
        .map(rows_from_report)
        .unwrap_or_default();
    validate_import_read_results(&document, &sources)?;
    profiles.retain(|profile| profile.matches(&document));
    cancellation.check()?;
    Ok(BrowserImport {
        profiles,
        document,
        directory,
        sources,
    })
}

fn imported_ranges(doc: &ReviewDocument) -> Result<Vec<Span>> {
    let report = doc.coverage.as_ref().context("Missing import report")?;
    let sources = report.get("sources").unwrap_or(report);
    let mut ranges = Vec::new();
    let mut pos = 0usize;
    // SyncEngine writes reading lists first, then profile folders in inventory
    // order. The UI summary is sorted for display and must not be used here.
    let mut add = |browser: String,
                   profile: String,
                   kind: &'static str,
                   len: usize,
                   wrapper: Option<String>|
     -> Result<()> {
        if len == 0 {
            return Ok(());
        }
        let end = pos.checked_add(len).context("Invalid import count")?;
        let items = doc.items.get(pos..end).context("Missing imported items")?;
        anyhow::ensure!(
            items.iter().all(|b| b.path.first() == wrapper.as_ref()),
            "Import order does not match source inventory"
        );
        ranges.push(Span {
            start: pos,
            len,
            browser,
            profile,
            kind,
        });
        pos = end;
        Ok(())
    };
    for r in sources["external_files_and_directories"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if r["source_type"] == "reading_list" && r["status"] == "complete" {
            add(
                text(r, "browser", ""),
                external_profile_name(r, sources),
                "reading",
                number(r, "bookmark_count").unwrap_or_default(),
                None,
            )?;
        }
    }
    for b in sources["installed_browsers"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let browser = text(b, "browser_name", "");
        for p in b["profiles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["read_success"] == true)
        {
            let wrapper = format!("{browser} ({})", text(p, "profile_name", ""));
            add(
                browser.clone(),
                profile_name(p),
                "bookmarks",
                number(p, "bookmark_count").unwrap_or_default(),
                Some(wrapper),
            )?;
        }
    }
    anyhow::ensure!(pos == doc.items.len(), "Missing source inventory");
    Ok(ranges)
}

fn validate_import_read_results(document: &ReviewDocument, sources: &[SourceRow]) -> Result<()> {
    if document.items.is_empty()
        && sources
            .iter()
            .any(|row| !matches!(row.state, SourceState::Imported | SourceState::Empty))
    {
        let details = sources
            .iter()
            .filter(|row| !matches!(row.state, SourceState::Imported | SourceState::Empty))
            .map(|row| format!("{} / {}: {}", row.browser, row.profile, row.detail))
            .collect::<Vec<_>>()
            .join("\n");
        anyhow::bail!("No bookmark links were imported and source coverage is incomplete. Existing content must not be replaced.\n{details}");
    }
    Ok(())
}

/// Accept either the detailed export report or a source-review summary. The
/// summary cannot substantiate individual browser/Profile counts, so it remains
/// an explicitly unverified coverage row instead of invented imported sources.
pub fn rows_from_report(report: &Value) -> Vec<SourceRow> {
    let mut rows = Vec::new();
    let sources = report.get("sources").unwrap_or(report);
    if let Some(installations) = sources.get("installed_browsers").and_then(Value::as_array) {
        for installation in installations {
            let browser = text(installation, "browser_name", "Unknown browser");
            let discovery_error = string(installation, "discovery_error");
            let profiles = installation.get("profiles").and_then(Value::as_array);
            if let Some(error) = discovery_error {
                rows.push(SourceRow {
                    browser: browser.clone(),
                    profile: String::new(),
                    collection: "bookmarks".into(),
                    state: state_from_error(error),
                    count: None,
                    detail: format!("Profile discovery failed: {error}"),
                });
            }
            if profiles.is_none_or(Vec::is_empty) && discovery_error.is_none() {
                rows.push(SourceRow {
                    browser: browser.clone(),
                    profile: String::new(),
                    collection: "bookmarks".into(),
                    state: SourceState::Detected,
                    count: None,
                    detail: "Browser storage was detected, but no bookmark Profile was read. This is not a verified empty collection.".into(),
                });
            }
            for profile in profiles.into_iter().flatten() {
                let count = number(profile, "bookmark_count");
                let error = string(profile, "error");
                let (state, count) =
                    match (profile.get("read_success").and_then(Value::as_bool), error) {
                        (_, Some(error)) => (state_from_error(error), None),
                        (Some(true), None) => successful_read(count),
                        (Some(false), None) => (SourceState::Failed, None),
                        (None, None) => (SourceState::Detected, None),
                    };
                let mut detail = source_detail(profile, "source_path");
                if let Some(error) = error {
                    append_detail(&mut detail, error);
                }
                if state == SourceState::Detected {
                    append_detail(&mut detail, "The report has no successful-read evidence.");
                }
                if browser.contains("Safari") {
                    append_detail(&mut detail, "This count describes the bookmark store; custom Favorites-to-Profile mappings are not separately verified.");
                }
                rows.push(SourceRow {
                    browser: browser.clone(),
                    profile: profile_name(profile),
                    collection: "bookmarks".into(),
                    state,
                    count,
                    detail,
                });
            }
        }
    }
    if let Some(external) = sources
        .get("external_files_and_directories")
        .and_then(Value::as_array)
    {
        for source in external {
            let source_type = string(source, "source_type").unwrap_or("unknown");
            let historical = source_type.to_ascii_lowercase().contains("backup");
            let reading = source_type == "reading_list";
            let discovery = source_type == "browser_discovery";
            let collection = if discovery {
                "browser_discovery"
            } else if reading {
                "reading_list"
            } else if historical {
                "historical_backup"
            } else if source_type == "HTML Bookmark File" {
                "bookmark_html"
            } else {
                "external_bookmarks"
            };
            // Source evidence describes the read, not what a later URL filter kept.
            let count = number(source, "bookmark_count");
            let error = string(source, "error");
            let (state, count) = match error {
                Some(error) => (state_from_error(error), None),
                None => external_state(source, count),
            };
            let mut detail = source_detail(
                source,
                if reading || discovery {
                    "path"
                } else {
                    "source_path"
                },
            );
            if let Some(error) = error {
                append_detail(&mut detail, error);
            }
            if let Some(errors) = source.get("read_errors").and_then(Value::as_array) {
                for error in errors {
                    append_detail(&mut detail, &error.to_string());
                }
            }
            if discovery {
                append_detail(&mut detail, "Discovery could not inspect this candidate. It is not a verified browser/Profile or a successfully read empty collection.");
            } else if historical {
                append_detail(&mut detail, "Historical backup records; this does not prove the current browser's bookmarks are covered.");
            } else if source
                .get("detected_jsonlz4_backup_paths")
                .and_then(Value::as_array)
                .is_some_and(|paths| !paths.is_empty())
            {
                append_detail(&mut detail, "Includes historical JSONLZ4 backup records; their counts are not separately attributed to the current browser store.");
            }
            rows.push(SourceRow {
                browser: text(source, "browser", "External source"),
                profile: external_profile_name(source, sources),
                collection: collection.into(),
                state,
                count,
                detail,
            });
        }
    }
    if rows.is_empty() || report.get("limitations").is_some() {
        let limitations = report
            .get("limitations")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let mut detail = "This summary does not contain individually verified browser/Profile/collection reads. Load the detailed source report for source-level evidence.".to_owned();
        if !limitations.is_empty() {
            append_detail(&mut detail, &limitations);
        }
        rows.push(SourceRow {
            browser: "Source coverage".into(),
            profile: String::new(),
            collection: "source_coverage".into(),
            state: SourceState::Unverified,
            count: None,
            detail,
        });
    }
    rows.sort_by(|a, b| {
        (&a.browser, &a.profile, &a.collection).cmp(&(&b.browser, &b.profile, &b.collection))
    });
    rows
}

fn external_state(source: &Value, count: Option<usize>) -> (SourceState, Option<usize>) {
    match string(source, "status") {
        Some("complete" | "ok" | "imported" | "success") => {
            if source
                .get("read_errors")
                .and_then(Value::as_array)
                .is_some_and(|errors| !errors.is_empty())
            {
                (SourceState::Unverified, count.filter(|count| *count > 0))
            } else {
                successful_read(count)
            }
        }
        Some("unsupported") => (SourceState::Unsupported, None),
        Some("not_present" | "unavailable" | "missing") => (SourceState::Unavailable, None),
        Some("permission_denied") => (SourceState::PermissionDenied, None),
        Some("failed" | "error") => (SourceState::Failed, None),
        Some("detected") => (SourceState::Detected, None),
        Some("skipped") => (SourceState::Skipped, None),
        Some("partial") => (SourceState::Unverified, count.filter(|count| *count > 0)),
        // Existing direct-file import reports have no status field, but their
        // producer only emits these known shapes after a successful read.
        None if matches!(
            string(source, "source_type"),
            Some("Firefox/Waterfox JSONLZ4 Backup" | "SQLite Database" | "HTML Bookmark File")
        ) =>
        {
            successful_read(count)
        }
        _ => (SourceState::Unverified, None),
    }
}

fn successful_read(count: Option<usize>) -> (SourceState, Option<usize>) {
    match count {
        Some(0) => (SourceState::Empty, Some(0)),
        Some(count) => (SourceState::Imported, Some(count)),
        None => (SourceState::Unverified, None),
    }
}

fn state_from_error(error: &str) -> SourceState {
    let lower = error.to_ascii_lowercase();
    if lower.contains("permission denied")
        || lower.contains("operation not permitted")
        || lower.contains("access is denied")
    {
        SourceState::PermissionDenied
    } else if lower.contains("no such file")
        || lower.contains("file not found")
        || lower.contains("cannot find the file")
    {
        SourceState::Unavailable
    } else {
        SourceState::Failed
    }
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn text(value: &Value, key: &str, fallback: &str) -> String {
    string(value, key).unwrap_or(fallback).to_owned()
}

fn number(value: &Value, key: &str) -> Option<usize> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
}

fn source_detail(value: &Value, key: &str) -> String {
    text(value, key, "No source path was recorded.")
}

fn append_detail(detail: &mut String, value: &str) {
    detail.push('\n');
    detail.push_str(value);
}

fn profile_name(profile: &Value) -> String {
    let name = string(profile, "profile_name");
    let id = string(profile, "profile_id");
    match (name, id) {
        (Some(name), Some(id)) if name != id => format!("{name} ({id})"),
        (Some(name), _) => name.into(),
        (_, Some(id)) => id.into(),
        _ => "Unidentified Profile".into(),
    }
}

fn external_profile_name(source: &Value, sources: &Value) -> String {
    if let Some(id) = string(source, "profile_id") {
        return match string(source, "profile") {
            Some(name) if name != id => format!("{name} ({id})"),
            _ => id.into(),
        };
    }
    let browser = string(source, "browser");
    let path = string(source, "path").map(Path::new);
    if let (Some(browser), Some(path)) = (browser, path) {
        if let Some(installations) = sources.get("installed_browsers").and_then(Value::as_array) {
            for installation in installations {
                if string(installation, "browser_name") != Some(browser) {
                    continue;
                }
                for profile in installation
                    .get("profiles")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if string(profile, "source_path").is_some_and(|source| {
                        path == Path::new(source)
                            || path == Path::new(source).join("Sync Data/LevelDB")
                    }) {
                        return profile_name(profile);
                    }
                }
            }
        }
        // Chromium reading-only Profiles can be absent from the bookmarks list.
        // The collector records their canonical store suffix and human name.
        if path.ends_with(Path::new("Sync Data/LevelDB")) {
            if let Some(id) = path
                .parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .and_then(|id| id.to_str())
            {
                let name = string(source, "profile").unwrap_or(id);
                return if name == id {
                    id.into()
                } else {
                    format!("{name} ({id})")
                };
            }
        }
    }
    text(source, "profile", "Unidentified Profile")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_plans_are_profile_scoped_and_clones_are_ambiguous() -> Result<()> {
        use crate::data_types::models::{BrowserInstallation, BrowserKind};
        use crate::health::review::Decision;
        use crate::source_cleanup::Request;
        use std::fs;
        let tmp = tempfile::tempdir()?;
        let store = tmp.path().join("browser");
        let import = || {
            collect_selected_browser_copy(
                vec![BrowserInstallation {
                    name: "Brave".into(),
                    kind: BrowserKind::Chromium("Brave".into()),
                    channel: None,
                    root_path: store.clone(),
                }],
                vec![],
                &Cancellation::default(),
            )
        };
        for (profile, date) in [
            ("Default", "13300000000000000"),
            ("Profile 2", "13400000000000000"),
        ] {
            let path = store.join(profile);
            fs::create_dir_all(&path)?;
            let leaf = |id: &str| serde_json::json!({"id":id,"type":"url","url":"https://fixture.invalid/","name":"Twin","date_added":date});
            let data = serde_json::json!({"roots":{"bookmark_bar":{"id":"1","name":"Bar","type":"folder","children":[leaf("4"),leaf("5")]}}});
            fs::write(path.join("Bookmarks"), serde_json::to_vec(&data)?)?;
        }
        let batch = import()?;
        assert_eq!(batch.profiles.len(), 2);
        let doc = &batch.document;
        let profile = &batch.profiles[1];
        let start = profile.range().start;
        let audit = doc.export_copy(
            &std::collections::BTreeMap::from([(start, Decision::Remove)]),
            &tmp.path().join("clean.html"),
            true,
        )?;
        let migrated = Request::for_profile(doc, &audit, true, Some(profile))?;
        let marked = Request::for_profile(doc, &audit, false, Some(profile))?;
        assert_eq!(migrated.rows, [start + 1]);
        assert_eq!(marked.rows, [start]);
        for r in [migrated, marked] {
            assert!(r.directory.join("plan.json").is_file());
            assert_eq!(
                ReviewDocument::load(&r.directory.join("Recovery.html"), None, None)?
                    .items
                    .len(),
                1
            );
        }
        fs::write(&audit.output_path, "changed")?;
        assert!(Request::for_profile(doc, &audit, true, Some(profile)).is_err());
        fs::copy(
            store.join("Default/Bookmarks"),
            store.join("Profile 2/Bookmarks"),
        )?;
        assert!(import()?.profiles.is_empty());
        Ok(())
    }

    #[test]
    fn selected_bookmarks_keep_duplicate_occurrences_without_reading_other_stores() -> Result<()> {
        use crate::data_types::models::{BrowserInstallation, BrowserKind};
        let temp = tempfile::tempdir()?;
        let mut selected = Vec::new();
        for browser in ["A", "B"] {
            let root = temp.path().join(browser);
            for profile in ["Default", "Profile 1"] {
                let dir = root.join(profile);
                std::fs::create_dir_all(dir.join("Sync Data/LevelDB"))?;
                std::fs::write(dir.join("Sync Data/LevelDB/CURRENT"), "invalid")?;
                std::fs::write(dir.join("Bookmarks"), br#"{"roots":{"bookmark_bar":{"id":"1","type":"folder","name":"Bar","children":[{"id":"2","type":"url","name":"Duplicate","url":"https://fixture.invalid/same"}]}}}"#)?;
            }
            selected.push(BrowserInstallation {
                name: browser.into(),
                kind: BrowserKind::Chromium(browser.into()),
                channel: None,
                root_path: root,
            });
        }
        let unselected = temp.path().join("Unselected/Default/Bookmarks");
        std::fs::create_dir_all(unselected.parent().unwrap())?;
        std::fs::write(&unselected, b"not a bookmark file")?;
        let selected_file = temp.path().join("A/Default/Bookmarks");
        let before = std::fs::read(&selected_file)?;
        let result = collect_selected_browser_copy(selected, Vec::new(), &Cancellation::default())?;
        assert_eq!(result.document.items.len(), 4);
        assert_eq!(result.document.origins.len(), 4);
        assert_eq!(std::fs::read(&selected_file)?, before);
        assert_eq!(std::fs::read(&unselected)?, b"not a bookmark file");
        assert_eq!(
            result
                .sources
                .iter()
                .filter(|s| s.collection == "bookmarks" && s.state == SourceState::Imported)
                .count(),
            4
        );
        assert!(!result.sources.iter().any(|s| s.browser == "Unselected"));
        assert!(!result
            .sources
            .iter()
            .any(|s| s.collection == "reading_list"));
        assert!(
            collect_selected_browser_copy(Vec::new(), Vec::new(), &Cancellation::default())
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn reading_list_only_does_not_collect_bookmarks() -> Result<()> {
        use crate::data_types::models::{BrowserInstallation, BrowserKind};
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("Bookmarks.plist");
        std::fs::write(&path, br#"<?xml version="1.0"?><plist version="1.0"><dict><key>Children</key><array><dict><key>Title</key><string>com.apple.ReadingList</string><key>Children</key><array><dict><key>ReadingList</key><dict/><key>URLString</key><string>https://fixture.invalid/read</string><key>URIDictionary</key><dict><key>title</key><string>Reading fixture</string></dict></dict></array></dict></array></dict></plist>"#)?;
        let safari = BrowserInstallation {
            name: "Safari fixture".into(),
            kind: BrowserKind::Safari,
            channel: None,
            root_path: path,
        };
        let result =
            collect_selected_browser_copy(Vec::new(), vec![safari], &Cancellation::default())?;
        assert_eq!(result.document.items.len(), 1);
        assert_eq!(result.document.origins[0].kind, "reading");
        assert!(result
            .sources
            .iter()
            .any(|s| s.collection == "reading_list" && s.state == SourceState::Imported));
        assert!(!result.sources.iter().any(|s| s.collection == "bookmarks"));
        Ok(())
    }
    use serde_json::json;

    #[test]
    fn cancelled_browser_import_stops_before_any_live_source_read() {
        let cancellation = Cancellation::default();
        cancellation.cancel();
        let result = collect_selected_browser_copy(Vec::new(), Vec::new(), &cancellation);
        let error = result
            .err()
            .expect("cancelled import must not produce a document");
        assert!(error.is::<crate::sync::cancellation::Cancelled>());
    }
    #[test]
    fn unverified_discovery_is_not_a_browser_or_empty_collection() {
        let rows = rows_from_report(&json!({"sources":{"external_files_and_directories":[{
            "source_type":"browser_discovery", "browser":"Unclassified directory", "profile":"discord",
            "path":"/test/discord", "status":"unverified", "browser_identity_verified":false,
            "error":"Operation not permitted (os error 1)"
        }]}}));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].collection, "browser_discovery");
        assert_eq!(rows[0].state, SourceState::PermissionDenied);
        assert_eq!(rows[0].count, None);
        assert!(rows[0].detail.contains("not a verified browser/Profile"));
    }

    #[test]
    fn empty_partial_import_is_rejected_instead_of_replacing_previous_content() -> Result<()> {
        let input =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/review-bookmarks.html");
        let mut document = ReviewDocument::load(&input, None, None)?;
        let denied = SourceRow {
            browser: "Safari".into(),
            profile: "Default".into(),
            collection: "bookmarks".into(),
            state: SourceState::PermissionDenied,
            count: None,
            detail: "Operation not permitted".into(),
        };
        validate_import_read_results(&document, std::slice::from_ref(&denied))?;
        document.items.clear();
        assert!(validate_import_read_results(&document, &[denied]).is_err());
        Ok(())
    }

    #[test]
    fn failed_missing_and_unsupported_are_not_empty() {
        let report = json!({"sources":{"installed_browsers":[{
        "browser_name":"Browser", "profiles":[
            {"profile_name":"Empty", "read_success":true, "bookmark_count":0},
            {"profile_name":"Denied", "read_success":false, "bookmark_count":0, "error":"Permission denied (os error 13)"},
            {"profile_name":"Failed", "read_success":false, "bookmark_count":0},
            {"profile_name":"Detected", "bookmark_count":0},
            {"profile_name":"No count", "read_success":true}
        ]}], "external_files_and_directories":[
            {"browser":"Browser", "profile":"Unsupported", "source_type":"reading_list", "status":"unsupported", "bookmark_count":0},
            {"browser":"Browser", "profile":"Missing", "source_type":"reading_list", "status":"not_present", "bookmark_count":0}
        ]}});
        let rows = rows_from_report(&report);
        let row = |name: &str| rows.iter().find(|row| row.profile == name).unwrap();
        assert_eq!(
            (row("Empty").state, row("Empty").count),
            (SourceState::Empty, Some(0))
        );
        for (name, state) in [
            ("Denied", SourceState::PermissionDenied),
            ("Failed", SourceState::Failed),
            ("Detected", SourceState::Detected),
            ("No count", SourceState::Unverified),
            ("Unsupported", SourceState::Unsupported),
            ("Missing", SourceState::Unavailable),
        ] {
            assert_eq!((row(name).state, row(name).count), (state, None));
        }
    }

    #[test]
    fn reading_list_joins_profile_identity_without_merging_collections() {
        let report = json!({"sources":{"installed_browsers":[{
            "browser_name":"Chrome", "profiles":[{"profile_id":"Profile 1", "profile_name":"Work", "source_path":"/test/Profile 1", "read_success":true, "bookmark_count":8}]
        }], "external_files_and_directories":[
            {"browser":"Chrome", "profile":"Work", "path":"/test/Profile 1/Sync Data/LevelDB", "source_type":"reading_list", "status":"complete", "bookmark_count":2},
            {"browser":"Chrome", "profile":"Read only", "path":"/test/Profile 2/Sync Data/LevelDB", "source_type":"reading_list", "status":"complete", "bookmark_count":0}
        ]}});
        let rows = rows_from_report(&report);
        assert_eq!(rows.len(), 3);
        let work = rows
            .iter()
            .filter(|row| row.profile == "Work (Profile 1)")
            .collect::<Vec<_>>();
        assert_eq!(work.len(), 2);
        assert_ne!(work[0].collection, work[1].collection);
        assert_eq!(imported_profiles(&rows), ["Chrome · Work (Profile 1)"]);
        assert!(rows
            .iter()
            .any(|row| row.profile == "Read only (Profile 2)" && row.state == SourceState::Empty));
    }

    #[test]
    fn reading_only_identity_does_not_inherit_an_ancestor_and_shared_is_not_a_user() {
        let report = json!({"sources":{"installed_browsers":[{"browser_name":"Chrome","profiles":[
            {"profile_id":"Default", "profile_name":"Home", "source_path":"/test","read_success":true,"bookmark_count":0}
        ]}],"external_files_and_directories":[
            {"browser":"Chrome","profile":"Work","path":"/test/Profile 2/Sync Data/LevelDB","source_type":"reading_list","status":"complete","bookmark_count":2},
            {"browser":"Chrome","profile":"Work","profile_id":"Profile 3","path":"/other/location","source_type":"reading_list","status":"complete","bookmark_count":1},
            {"browser":"Safari","profile":"Default","source_type":"reading_list","status":"complete","bookmark_count":6}
        ]}});
        assert_eq!(
            imported_profiles(&rows_from_report(&report)),
            ["Chrome · Work (Profile 2)", "Chrome · Work (Profile 3)"]
        );
    }

    #[test]
    fn installation_without_profiles_is_detected_not_zero() {
        let rows = rows_from_report(
            &json!({"sources":{"installed_browsers":[{"browser_name":"Arc", "profiles":[], "total_bookmarks_collected":0}]}}),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].state, rows[0].count),
            (SourceState::Detected, None)
        );
    }

    #[test]
    fn summary_does_not_invent_individual_imports() {
        let rows = rows_from_report(
            &json!({"schema_version":"source-review-v1", "bookmark_profiles":22, "universal_source_coverage_verified":false, "limitations":["Safari Favorites mapping remains unverified."]}),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, SourceState::Unverified);
        assert_eq!(rows[0].count, None);
        assert!(rows[0].detail.contains("Favorites mapping"));
    }

    #[test]
    fn historical_backup_and_partial_directory_are_explicit() {
        let rows = rows_from_report(&json!({"sources":{"external_files_and_directories":[
            {"source_type":"Firefox/Waterfox JSONLZ4 Backup", "source_path":"/old/bookmarks.jsonlz4", "bookmark_count":12},
            {"source_type":"Firefox/Waterfox Profile Directory", "source_path":"/old", "status":"partial", "bookmark_count":0, "read_errors":[{"error":"bad backup"}]}
        ]}}));
        let backup = rows
            .iter()
            .find(|row| row.collection == "historical_backup")
            .unwrap();
        assert_eq!(
            (backup.state, backup.count),
            (SourceState::Imported, Some(12))
        );
        assert!(backup.detail.contains("Historical backup"));
        let partial = rows
            .iter()
            .find(|row| row.collection == "external_bookmarks")
            .unwrap();
        assert_eq!(
            (partial.state, partial.count),
            (SourceState::Unverified, None)
        );
    }

    #[test]
    fn contradictory_success_and_invalid_count_fail_closed() {
        let rows = rows_from_report(&json!({"sources":{"external_files_and_directories":[
            {"browser":"A", "source_type":"reading_list", "status":"complete", "bookmark_count":9, "error":"parse failure"},
            {"browser":"B", "source_type":"reading_list", "status":"complete", "bookmark_count":-1},
            {"browser":"C", "source_type":"reading_list", "status":"complete", "bookmark_count":0, "read_errors":[{"error":"partial parse"}]},
            {"browser":"D", "source_type":"reading_list", "status":"unknown_new_state", "bookmark_count":0}
        ]}}));
        assert_eq!(rows[0].state, SourceState::Failed);
        assert_eq!(rows[1].state, SourceState::Unverified);
        assert_eq!(rows[2].state, SourceState::Unverified);
        assert_eq!(rows[3].state, SourceState::Unverified);
        assert!(rows.iter().all(|row| row.count.is_none()));
    }

    #[test]
    fn filtered_zero_does_not_claim_a_nonempty_source_is_empty() {
        let rows = rows_from_report(&json!({"sources":{"external_files_and_directories":[
            {"browser":"A", "source_type":"reading_list", "status":"complete", "bookmark_count":4, "bookmark_count_after_filters":0}
        ]}}));
        assert_eq!(
            (rows[0].state, rows[0].count),
            (SourceState::Imported, Some(4))
        );
    }
}
