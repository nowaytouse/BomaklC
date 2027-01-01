//! Restore marks only. A prior report is not an authorization or a source of paths.
use super::*;
use std::io::Read;

#[derive(Deserialize)]
struct Removed {
    id: usize,
    url: String,
    title: String,
    path: Vec<String>,
}
#[derive(Deserialize)]
struct Report {
    schema_version: String,
    output_hash: String,
    #[serde(default)]
    review_layout_hash: Option<String>,
    source_count: usize,
    retained_count: usize,
    removed_count: usize,
    removed_items: Vec<Removed>,
    folder_mode: FolderMode,
    #[serde(default)]
    folder_edits: FolderEdits,
}

pub(super) fn read(path: &Path) -> Result<Vec<u8>> {
    const LIMIT: u64 = 256 * 1024 * 1024;
    let meta = path
        .symlink_metadata()
        .context("Missing HTML or .review-audit.json")?;
    ensure!(
        meta.is_file() && meta.len() <= LIMIT,
        "Expected regular file up to 256 MiB"
    );
    let mut buf = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 == meta.len(), "File changed");
    Ok(buf)
}

pub(crate) struct Restored {
    pub decisions: BTreeMap<usize, Decision>,
    pub mode: FolderMode,
    pub edits: FolderEdits,
    paired: Option<ReviewAudit>,
}

impl Restored {
    /// Only rebind freshly imported rows. No path or permission comes from JSON.
    pub fn matched_export(&mut self, doc: &ReviewDocument) -> Option<ReviewAudit> {
        let mut copy = self.paired.take()?;
        if copy.input_hash != doc.input_hash
            || copy.input_path != doc.input_path
            || copy.output_path == doc.input_path
        {
            return None;
        }
        copy.removed_items = self
            .decisions
            .keys()
            .map(|&i| doc.items.get(i).cloned())
            .collect::<Option<Vec<_>>>()?;
        Some(copy)
    }
}

/// The picker pins a pair of files, not an instruction to open a path from JSON.
/// Keep just the summary while the user selects the original sources.
#[derive(Clone, Debug)]
pub(crate) struct SavedReview {
    selected: PathBuf,
    pub missing_html: bool,
    audit_hash: blake3::Hash,
    pub source_count: usize,
    pub retained_count: usize,
    pub removed_count: usize,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PairError {
    #[error("Choose the exported HTML or its .review-audit.json")]
    WrongFile,
    #[error("Missing or unreadable HTML or report")]
    Missing,
    #[error("Invalid audit")]
    Invalid,
    #[error("Export and audit do not match")]
    Mismatch,
}

impl SavedReview {
    pub fn file_name(&self) -> String {
        self.selected
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    pub fn open(selected: &Path) -> std::result::Result<Self, PairError> {
        let (summary, _, _) = Self::read_pair(selected)?;
        Ok(summary)
    }

    fn read_pair(
        selected: &Path,
    ) -> std::result::Result<(Self, Report, Option<Vec<u8>>), PairError> {
        let html = if let Some(stem) = selected
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".review-audit.json"))
        {
            let full = selected.with_file_name(format!("{stem}.html"));
            let short = selected.with_file_name(format!("{stem}.htm"));
            if missing(&full) && !missing(&short) {
                short
            } else {
                full
            }
        } else {
            selected.to_owned()
        };
        if !html
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
        {
            return Err(PairError::WrongFile);
        }
        let bytes = read(&audit_path_for(&html)).map_err(|_| PairError::Missing)?;
        let audit_hash = blake3::hash(&bytes);
        let report: Report = serde_json::from_slice(&bytes).map_err(|_| PairError::Invalid)?;
        drop(bytes);
        if report.schema_version != "bookmark-review-audit-v1"
            || blake3::Hash::from_hex(&report.output_hash).is_err()
            || report.removed_items.len() != report.removed_count
            || report.source_count.checked_sub(report.removed_count) != Some(report.retained_count)
        {
            return Err(PairError::Invalid);
        }
        let saved = if selected == audit_path_for(&html) && missing(&html) {
            None
        } else {
            let bytes = read(&html).map_err(|_| PairError::Missing)?;
            if blake3::hash(&bytes).to_hex().as_str() != report.output_hash {
                return Err(PairError::Mismatch);
            }
            Some(bytes)
        };
        let summary = Self {
            selected: if saved.is_none() {
                selected.to_owned()
            } else {
                html
            },
            missing_html: saved.is_none(),
            audit_hash,
            source_count: report.source_count,
            retained_count: report.retained_count,
            removed_count: report.removed_count,
        };
        Ok((summary, report, saved))
    }

    pub fn restore(&self, input: &Path, hash: &str) -> Result<Restored> {
        let (summary, report, saved) = Self::read_pair(&self.selected)?;
        ensure!(
            summary.audit_hash == self.audit_hash && summary.missing_html == self.missing_html,
            PairError::Mismatch
        );
        let source = read(input)?;
        ensure!(
            blake3::hash(&source).to_hex().as_str() == hash,
            "Input changed"
        );
        let document = Html::parse_document(std::str::from_utf8(&source)?);
        let anchors = selector("a[href]")?;
        let all = document.select(&anchors).collect::<Vec<_>>();
        ensure!(report.source_count == all.len(), "Different source counts");
        let mut decisions = BTreeMap::new();
        let mut omitted = Vec::new();
        for item in report.removed_items {
            let a = *all.get(item.id).context("Invalid row")?;
            ensure!(
                a.attr("href") == Some(item.url.as_str())
                    && a.text().collect::<String>() == item.title
                    && folder_path(a) == item.path
                    && decisions.insert(item.id, Decision::Remove).is_none(),
                "Excluded bookmark or folder changed"
            );
            omitted.push(a);
        }
        let records = netscape::records(
            &document,
            &omitted,
            report.folder_mode,
            &report.folder_edits,
            None,
        )?;
        let body = records.html;
        let rendered = format!("{}{body}</DL><p>\n", crate::sync::exporter::NETSCAPE_HEADER);
        let layout_hash = review_layout_hash(&rendered)?;
        let matches = match saved {
            Some(bytes) => layout_hash == review_layout_hash(std::str::from_utf8(&bytes)?)?,
            None => {
                blake3::hash(rendered.as_bytes()).to_hex().as_str() == report.output_hash
                    || report.review_layout_hash.as_deref() == Some(layout_hash.as_str())
            }
        };
        ensure!(matches, "Retained bookmarks or folders changed");
        Ok(Restored {
            paired: (!self.missing_html).then(|| ReviewAudit {
                schema_version: "bookmark-review-audit-v1",
                generated_at: Utc::now(),
                input_path: input.to_owned(),
                input_hash: hash.to_owned(),
                output_path: self.selected.clone(),
                output_hash: report.output_hash,
                review_layout_hash: layout_hash,
                folder_mode: report.folder_mode,
                folder_edits: report.folder_edits.clone(),
                empty_folders_removed: records.pruned,
                folders_merged: records.merged,
                separators_removed: records.separators_removed,
                source_count: all.len(),
                retained_count: all.len() - decisions.len(),
                removed_count: decisions.len(),
                removed_items: vec![],
            }),
            decisions,
            mode: report.folder_mode,
            edits: report.folder_edits,
        })
    }
}

fn missing(path: &Path) -> bool {
    matches!(path.symlink_metadata(), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safari_deleted_export_can_replay_matching_unchanged_source() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let input = tmp.path().join("source.html");
        fs::write(
            &input,
            include_str!("../../../tests/fixtures/native-grouped-review.html"),
        )?;
        let doc = ReviewDocument::load(&input, None, None)?;
        let html = tmp.path().join("export.html");
        let marks = BTreeMap::from([(1, Decision::Remove)]);
        doc.export_copy(&marks, &html, true)?;
        fs::remove_file(&html)?;
        let saved = SavedReview::open(&audit_path_for(&html))?;
        assert_eq!(saved.restore(&input, &doc.input_hash)?.decisions, marks);
        assert!(saved
            .restore(&input, &doc.input_hash)?
            .matched_export(&doc)
            .is_none());
        assert!(!html.exists());
        Ok(())
    }

    #[test]
    fn summary_reads_only_the_sibling_pair_and_rechecks_after_source_selection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("source.html");
        fs::write(
            &source,
            include_str!("../../../tests/fixtures/native-grouped-review.html"),
        )?;
        let doc = ReviewDocument::load(&source, None, None)?;
        let html = tmp.path().join("saved.htm");
        let audit = audit_path_for(&html);
        let marks = BTreeMap::from([(0, Decision::Remove)]);
        let record = doc.export_copy(&marks, &html, true)?;
        let pair = SavedReview::open(&audit)?;
        assert_eq!(pair.file_name(), "saved.htm");
        assert_eq!(
            (pair.source_count, pair.retained_count, pair.removed_count),
            (doc.items.len(), doc.items.len() - 1, 1)
        );
        assert_eq!(pair.restore(&source, &doc.input_hash)?.decisions, marks);
        // Unchanged output is not enough if the chosen report was replaced in the meantime.
        fs::write(&audit, serde_json::to_vec(&record)?)?;
        assert!(pair.restore(&source, &doc.input_hash).is_err());
        assert!(matches!(
            SavedReview::open(&tmp.path().join("plan.json")),
            Err(PairError::WrongFile)
        ));
        assert!(matches!(
            SavedReview::open(&source),
            Err(PairError::Missing)
        ));
        fs::write(&html, "another export")?;
        assert!(matches!(
            SavedReview::open(&audit),
            Err(PairError::Mismatch)
        ));
        fs::write(&audit, b"{}")?;
        assert!(matches!(SavedReview::open(&html), Err(PairError::Invalid)));
        Ok(())
    }

    #[test]
    fn old_exports_restore_exclusions_without_trusting_saved_paths() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let input = tmp.path().join("in.html");
        let output = tmp.path().join("reviewed.html");
        let html = r#"<DL><p><DT><H3 ADD_DATE="123">Profile</H3><DL><p>
        <DT><A HREF="https://fixture.invalid/">Same</A>
        <DT><A HREF="https://fixture.invalid/">Same</A>
        <DT><A HREF="https://fixture.invalid/other">Other</A></DL><p></DL><p>"#;
        fs::write(&input, html)?;
        let doc = ReviewDocument::load(&input, None, None)?;
        let decisions = BTreeMap::from([(1, Decision::Remove)]);
        doc.export_copy(&decisions, &output, true)?;
        let audit = audit_path_for(&output);
        let mut data: Value = serde_json::from_slice(&fs::read(&audit)?)?;
        data["input_path"] = "never-read".into();
        data["output_path"] = "never-read".into();
        fs::write(&audit, serde_json::to_vec(&data)?)?;
        let reimport = |text: &str, chosen: &Path| -> Result<Restored> {
            fs::write(&input, text)?;
            SavedReview::open(chosen)?
                .restore(&input, blake3::hash(text.as_bytes()).to_hex().as_ref())
        };
        assert_eq!(
            reimport(&html.replace("123", "456"), &audit)?.decisions,
            decisions
        );
        let rebound = ReviewDocument::load(&input, None, None)?;
        let receipt = SavedReview::open(&audit)?
            .restore(&input, &rebound.input_hash)?
            .matched_export(&rebound)
            .unwrap();
        assert_eq!(receipt.output_path, output);
        let excluded = std::collections::HashSet::from([1]);
        assert_eq!(
            rebound.verify_export(&receipt, &excluded)?,
            fs::read(&output)?
        );
        fs::write(&input, html)?;
        assert!(rebound.verify_export(&receipt, &excluded).is_err());
        assert!(reimport(&html.replace("Other", "Changed"), &output).is_err());
        assert!(reimport(&html.replace("Same", "Changed"), &output).is_err());
        fs::write(&output, "changed")?;
        assert!(reimport(html, &output).is_err());
        assert!(reimport(html, &audit).is_err());
        fs::remove_file(&output)?;
        assert_eq!(
            reimport(&html.replace("123", "456"), &audit)?.decisions,
            decisions
        );
        assert!(reimport(&html.replace("Other", "Changed"), &audit).is_err());
        data.as_object_mut().unwrap().remove("review_layout_hash");
        fs::write(&audit, serde_json::to_vec(&data)?)?;
        assert_eq!(reimport(html, &audit)?.decisions, decisions);
        assert!(reimport(&html.replace("123", "456"), &audit).is_err());
        Ok(())
    }
}
