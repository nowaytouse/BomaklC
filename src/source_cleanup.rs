//! A reviewed export authorizes a browser-side preview, never a direct profile write.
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

const PREFIX: &[u8] = b"<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<!-- BomaklC Chrome handoff v1 -->\n";

#[must_use]
pub fn is_bound_input(path: &Path) -> bool {
    let mut prefix = [0; PREFIX.len()];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut prefix))
        .is_ok()
        && prefix == PREFIX
}

#[derive(Serialize)]
struct Plan {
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
    let output = fs::read(&audit.output_path)?;
    ensure!(
        input.starts_with(PREFIX) && blake3::hash(&input).to_hex().as_str() == doc.input_hash,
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
        !removed.is_empty()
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
    let plan = Plan {
        schema: "bomaklc-source-cleanup-v1",
        source_sha256: format!("{:x}", Sha256::digest(&input)),
        export_sha256: format!("{:x}", Sha256::digest(output)),
        removed: original
            .into_iter()
            .enumerate()
            .filter_map(|(i, r)| removed.contains(&i).then_some(r))
            .collect(),
    };
    let mut temp = tempfile::NamedTempFile::new_in(
        destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    temp.write_all(&serde_json::to_vec(&plan)?)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(destination)
        .context("Cannot create a new original-bookmark review plan")?;
    Ok(plan.removed.len())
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
        assert_eq!(
            data["export_sha256"],
            format!("{:x}", Sha256::digest(fs::read(&out)?))
        );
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
