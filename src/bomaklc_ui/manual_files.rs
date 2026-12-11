//! Stage a combined local HTML copy before touching the open review.
use super::*;
use crate::health::review::netscape_bookmark_fragment;
use crate::sync::cancellation::Cancellation;
use anyhow::{ensure, Context as _, Result};
use scraper::{Html, Selector};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

type Prior = (PathBuf, String, Option<Value>);

impl Workspace {
    pub(super) fn pick_manual_files(&mut self, cx: &mut Context<'_, Self>) {
        if self.prompting || self.busy || self.browser_picker.is_none() {
            return;
        }
        self.prompting = true;
        let title = copy::tr(
            self.prefs.language,
            "添加书签 HTML（可多选）",
            "Add bookmark HTML files (multi-select)",
        );
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(title.into()),
        });
        cx.spawn(async move |this,cx| {
            let result=picker.await;
            let _=this.update(cx,|this,cx| {
                this.prompting=false;
                match result {
                    Ok(Ok(Some(paths))) if this.browser_picker.is_some() => {
                        if paths.iter().all(|p| is_html(p)) {
                            for path in paths {
                                if !this.manual_files.contains(&path) {this.manual_files.push(path);}
                            }
                            this.message=copy::tr(this.prefs.language,"文件已选，点导入后才会读取。","Files selected. Import to read them.").into();
                        } else {
                            this.message=copy::tr(this.prefs.language,"请选择 .html 或 .htm 书签导出文件。原选择未更改。","Choose .html or .htm bookmark exports. Your selection was not changed.").into();
                        }
                    }
                    Ok(Err(e))=>this.message=format!("{}: {e}",copy::tr(this.prefs.language,"无法选择文件","Could not choose files")),
                    Err(e)=>this.message=format!("{}: {e}",copy::tr(this.prefs.language,"文件选择器已关闭","File picker closed")),
                    _=>{}
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn import_with_manual_files(&mut self, cx: &mut Context<'_, Self>) {
        if self.busy || self.prompting || self.manual_files.is_empty() || !self.can_replace(cx) {
            return;
        }
        let Some(picker) = self.browser_picker.take() else {
            return;
        };
        let bookmarks: Vec<_> = picker.iter().filter(|r| r.1).map(|r| r.0.clone()).collect();
        let lists: Vec<_> = picker.iter().filter(|r| r.2).map(|r| r.0.clone()).collect();
        let locals: Vec<_> = picker
            .iter()
            .skip(self.picker_scope.installed)
            .filter(|r| r.1 || r.2)
            .map(|r| r.0.name.clone())
            .collect();
        let issues = self.browser_picker_issues.clone();
        let prior = self.doc.as_ref().map(|d| {
            (
                d.input_path.clone(),
                d.input_hash.clone(),
                d.coverage.clone(),
            )
        });
        let files = self.manual_files.clone();
        let cancel = Cancellation::default();
        self.import_cancellation = Some(cancel.clone());
        self.busy = true;
        self.message = copy::tr(
            self.prefs.language,
            "正在合并所选来源，原审阅保持不变…",
            "Combining selected sources; your current review is unchanged…",
        )
        .into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let worker = cancel.clone();
            let result = cx
                .background_spawn(async move {
                    let browser = if bookmarks.is_empty() && lists.is_empty() {
                        None
                    } else {
                        Some(native_sources::collect_selected_browser_copy_with_issues(
                            bookmarks, lists, issues, &worker,
                        )?)
                    };
                    stage(prior, browser.as_ref(), &files, &worker)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.import_cancellation = None;
                let result = cancel.check().and(result).and_then(|mut combined| {
                    if let Some(old) = &this.doc {
                        inherit_review(old, &mut combined.document)?;
                    }
                    let decisions = std::mem::take(&mut this.decisions);
                    let undo = std::mem::take(&mut this.undo);
                    let previous_marks = std::mem::take(&mut this.last_exported);
                    let mut local = std::mem::take(&mut this.local_selections);
                    local.extend(locals);
                    local.sort();
                    local.dedup();
                    this.accept(
                        combined.document,
                        Some(combined.directory),
                        combined.sources,
                    );
                    this.decisions = decisions;
                    this.undo = undo;
                    this.last_exported = previous_marks;
                    this.update_mark_counts();
                    this.local_selections = local;
                    this.manual_files.clear();
                    this.message = copy::tr(
                        this.prefs.language,
                        "已合并所选来源。已有的审阅标记保持不变。",
                        "Selected sources combined. Existing review decisions were kept.",
                    )
                    .into();
                    Ok(())
                });
                if let Err(e) = result {
                    this.browser_picker = Some(picker);
                    this.message = if cancel.is_cancelled() {
                        copy::tr(
                            this.prefs.language,
                            "已取消导入；原审阅和文件选择均已保留。",
                            "Import cancelled; your review and file selection were kept.",
                        )
                        .into()
                    } else {
                        format!(
                            "{}: {e:#}",
                            copy::tr(
                                this.prefs.language,
                                "导入未完成，已保留原审阅和文件选择",
                                "Import failed; your review and file selection were kept"
                            )
                        )
                    };
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn stage(
    prior: Option<Prior>,
    browser: Option<&BrowserImport>,
    files: &[PathBuf],
    cancel: &Cancellation,
) -> Result<BrowserImport> {
    const INPUT_LIMIT: u64 = 256 * 1024 * 1024;
    cancel.check()?;
    ensure!(!files.is_empty(), "Choose at least one bookmark file");
    let directory = tempfile::Builder::new()
        .prefix("bomaklc-combined-")
        .tempdir()?;
    let input = directory.path().join("combined.html");
    let mut out = std::io::BufWriter::new(File::create_new(&input)?);
    out.write_all(crate::sync::exporter::NETSCAPE_HEADER.as_bytes())?;
    let mut remaining = INPUT_LIMIT;
    let mut seen = BTreeSet::new();
    let mut installations = Vec::new();
    let mut external = Vec::new();
    let mut limitations = Vec::new();
    let mut count = 0usize;
    let selector = |pattern| {
        Selector::parse(pattern).map_err(|e| anyhow::anyhow!("Invalid bookmark selector: {e}"))
    };
    let anchors = selector("a[href]")?;
    let lists = selector("dl")?;
    let records = selector("dl a[href], dl h3, dl hr")?;
    let sources = prior
        .as_ref()
        .map(|(p, h, r)| (p, Some(h), r.as_ref()))
        .into_iter()
        .chain(browser.map(|b| {
            (
                &b.document.input_path,
                Some(&b.document.input_hash),
                b.document.coverage.as_ref(),
            )
        }))
        .chain(files.iter().map(|p| (p, None, None)));
    for (path, expected, coverage) in sources {
        cancel.check()?;
        if expected.is_none() {
            ensure!(
                is_html(path),
                "Not a bookmark HTML file: {}",
                path.display()
            );
        }
        let canonical = path
            .canonicalize()
            .with_context(|| format!("Find {}", path.display()))?;
        ensure!(
            seen.insert(canonical.clone()),
            "File already included: {}",
            path.display()
        );
        ensure!(
            canonical.is_file(),
            "Not a regular file: {}",
            path.display()
        );
        let file = File::open(&canonical).with_context(|| format!("Open {}", path.display()))?;
        ensure!(
            file.metadata()?.len() <= remaining,
            "Combined HTML inputs exceed 256 MiB"
        );
        let mut html = String::new();
        file.take(remaining + 1)
            .read_to_string(&mut html)
            .with_context(|| format!("Read UTF-8 bookmark file {}", path.display()))?;
        ensure!(
            html.len() as u64 <= remaining,
            "Combined HTML inputs exceed 256 MiB"
        );
        remaining -= html.len() as u64;
        if let Some(hash) = expected {
            ensure!(
                blake3::hash(html.as_bytes()).to_hex().as_str() == hash,
                "Reviewed input changed: {}",
                path.display()
            );
        }
        let doc = Html::parse_document(&html);
        ensure!(
            doc.select(&lists).next().is_some(),
            "Not a bookmark folder list: {}",
            path.display()
        );
        if expected.is_none() {
            let declared = doc.tree.root().children().any(|n|
                matches!(n.value(),scraper::node::Node::Doctype(d) if d.name().eq_ignore_ascii_case("netscape-bookmark-file-1")));
            ensure!(
                declared || doc.select(&records).next().is_some(),
                "No bookmark records or bookmark export header: {}",
                path.display()
            );
        }
        let n = doc.select(&anchors).count();
        let fragment = netscape_bookmark_fragment(&doc)
            .with_context(|| format!("Read bookmark folders in {}", path.display()))?;
        writeln!(out, "{fragment}")?;
        count += n;
        if let Some(report) = coverage {
            let detail = report.get("sources").unwrap_or(report);
            if let Some(entries) = detail["installed_browsers"].as_array() {
                installations.extend(entries.iter().cloned());
            }
            if let Some(entries) = detail["external_files_and_directories"].as_array() {
                for entry in entries {
                    if entry["source_type"] == "HTML Bookmark File" {
                        if let Some(path) = entry["source_path"].as_str() {
                            seen.insert(PathBuf::from(path));
                        }
                    }
                }
                external.extend(entries.iter().cloned());
            }
            if let Some(entries) = report["limitations"].as_array() {
                limitations.extend(entries.iter().cloned());
            }
            if detail.get("installed_browsers").is_none()
                && detail.get("external_files_and_directories").is_none()
            {
                limitations.push(json!(
                    "Previous review had no detailed per-source inventory."
                ));
            }
        } else {
            external.push(json!({"source_type":"HTML Bookmark File","browser":path.file_name().unwrap_or_default().to_string_lossy(),"profile":"HTML","status":"complete","source_path":canonical,"bookmark_count":n}));
        }
    }
    writeln!(out, "</DL><p>")?;
    out.flush()?;
    drop(out);
    cancel.check()?;
    let mut coverage = json!({"manual_files_merged":true,"sources":{"installed_browsers":installations,"external_files_and_directories":external}});
    if !limitations.is_empty() {
        coverage["limitations"] = Value::Array(limitations);
    }
    let mut document = ReviewDocument::load(&input, None, None)?;
    ensure!(
        document.items.len() == count,
        "Bookmark count changed while combining inputs"
    );
    let sources = native_sources::rows_from_report(&coverage);
    document.coverage = Some(coverage);
    cancel.check()?;
    Ok(BrowserImport {
        document,
        directory,
        sources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn fixture(dir: &Path, name: &str, url: &str) -> Result<PathBuf> {
        let file = dir.join(name);
        fs::write(&file,format!("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n<DT><H3>Work</H3>\n<DL><p>\n<DT><A HREF=\"{url}\" ADD_DATE=\"123\">{name}</A>\n</DL><p>\n</DL><p>"))?;
        Ok(file)
    }
    fn previous(doc: &ReviewDocument) -> Option<Prior> {
        Some((
            doc.input_path.clone(),
            doc.input_hash.clone(),
            doc.coverage.clone(),
        ))
    }
    #[test]
    fn combined_files_and_browser_keep_review_identity_and_file_receipts() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let same = "https://example.invalid/link";
        let initial = fixture(tmp.path(), "first.html", same)?;
        let mut old = ReviewDocument::load(&initial, None, None)?;
        old.items[0].verdict = "live".into();
        let dir = tempfile::tempdir()?;
        let b = fixture(dir.path(), "browser.html", same)?;
        let mut browser = ReviewDocument::load(&b, None, None)?;
        browser.coverage = Some(
            json!({"sources":{"installed_browsers":[{"browser_name":"Test Browser","profiles":[{"profile_name":"Work","profile_id":"1","read_success":true,"bookmark_count":1}]}]}}),
        );
        let browser = BrowserImport {
            document: browser,
            directory: dir,
            sources: vec![],
        };
        let files = [
            fixture(tmp.path(), "extra.HTM", same)?,
            fixture(tmp.path(), "more.html", "https://example.invalid/more")?,
        ];
        let mut result = stage(
            previous(&old),
            Some(&browser),
            &files,
            &Cancellation::default(),
        )?;
        inherit_review(&old, &mut result.document)?;
        assert_eq!(
            result
                .document
                .items
                .iter()
                .map(|r| (r.id, r.title.as_str(), r.path.clone()))
                .collect::<Vec<_>>(),
            ["first.html", "browser.html", "extra.HTM", "more.html"]
                .into_iter()
                .enumerate()
                .map(|(i, t)| (i, t, vec!["Work".to_owned()]))
                .collect::<Vec<_>>()
        );
        assert_eq!(result.document.items[0].verdict, "live");
        assert_eq!(result.document.items[2].verdict, "untested");
        assert_eq!(
            copy::file_receipt(true, &result.sources).as_deref(),
            Some("已读取 3 个书签文件，共 3 条书签")
        );
        assert_eq!(
            result.document.coverage.as_ref().unwrap()["manual_files_merged"],
            true
        );
        assert!(result
            .sources
            .iter()
            .any(|r| r.browser == "Test Browser" && r.count == Some(1)));
        assert!(files
            .iter()
            .all(|f| result.sources.iter().any(|r| r.browser
                == f.file_name().unwrap().to_string_lossy()
                && r.count == Some(1))));
        let output = tmp.path().join("reviewed.html");
        let audit =
            result
                .document
                .export_copy(&BTreeMap::from([(0, Decision::Remove)]), &output, true)?;
        assert_eq!(audit.retained_count, 3);
        let retained = ReviewDocument::load(&output, None, None)?;
        assert_eq!(
            retained
                .items
                .iter()
                .map(|r| r.title.as_str())
                .collect::<Vec<_>>(),
            ["browser.html", "extra.HTM", "more.html"]
        );
        assert!(stage(
            previous(&result.document),
            None,
            &files,
            &Cancellation::default()
        )
        .is_err());
        Ok(())
    }
    #[test]
    fn invalid_second_file_changed_prior_and_cancel_never_modify_input() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let initial = fixture(tmp.path(), "first.html", "https://first.invalid/")?;
        let old = ReviewDocument::load(&initial, None, None)?;
        let good = fixture(tmp.path(), "good.html", "https://second.invalid/")?;
        let bad = tmp.path().join("bad.html");
        fs::write(
            &bad,
            "<dl><dt>Dictionary term</dt><dd>Not a bookmark export</dd></dl>",
        )?;
        let original = fs::read(&initial)?;
        assert!(stage(
            previous(&old),
            None,
            &[good.clone(), bad],
            &Cancellation::default()
        )
        .is_err());
        assert_eq!(fs::read(&initial)?, original);
        let cancel = Cancellation::default();
        cancel.cancel();
        assert!(stage(previous(&old), None, std::slice::from_ref(&good), &cancel).is_err());
        fs::write(&initial, b"changed")?;
        assert!(stage(previous(&old), None, &[good], &Cancellation::default()).is_err());
        assert_eq!(fs::read(&initial)?, b"changed");
        Ok(())
    }
}

fn is_html(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("html") || s.eq_ignore_ascii_case("htm"))
}

fn inherit_review(old: &ReviewDocument, merged: &mut ReviewDocument) -> Result<()> {
    let prefix = merged
        .items
        .get_mut(..old.items.len())
        .context("Merged review lost existing bookmarks")?;
    ensure!(
        prefix
            .iter()
            .zip(&old.items)
            .all(|(a, b)| a.id == b.id && a.url == b.url && a.title == b.title && a.path == b.path),
        "Existing bookmarks no longer match; refusing to reassign review decisions"
    );
    prefix.clone_from_slice(&old.items);
    Ok(())
}
