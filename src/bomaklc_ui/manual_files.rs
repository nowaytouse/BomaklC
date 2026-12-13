//! Stage a combined local HTML copy before touching the open review.
use super::*;
use crate::health::review::netscape_bookmark_fragment;
use crate::sync::cancellation::Cancellation;
use anyhow::{ensure, Context as _, Result};
use scraper::{Html, Selector};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Write};

type FileHashes = BTreeMap<PathBuf, String>;
struct Prior {
    origins: Vec<native_sources::Span>,
    profiles: Vec<crate::source_cleanup::native::Profile>,
    count: usize,
    path: PathBuf,
    hash: String,
    coverage: Option<Value>,
    files: FileHashes,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ImportMode {
    Append,
    New,
}

#[derive(Clone, Copy)]
pub(super) enum Pick {
    Files,
    Folders,
}

impl Workspace {
    pub(super) fn pick_manual_files(&mut self, pick: Pick, cx: &mut Context<'_, Self>) {
        if self.prompting || self.busy || self.browser_picker.is_none() {
            return;
        }
        self.prompting = true;
        let folders = matches!(pick, Pick::Folders);
        let l = self.prefs.language;
        let title = if folders {
            copy::tr(
                l,
                "选择书签文件夹（包含子文件夹）",
                "Choose bookmark folders (include subfolders)",
            )
        } else {
            copy::tr(
                l,
                "选择书签 HTML 文件（可多选）",
                "Choose bookmark HTML files",
            )
        };
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: true,
            prompt: Some(title.into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.prompting = false;
                match result {
                    Ok(Ok(Some(roots))) if this.browser_picker.is_some() => {
                        this.resolve_inputs(pick, roots, cx)
                    }
                    Ok(Err(e)) => {
                        this.message = format!(
                            "{}: {e}",
                            copy::tr(l, "无法选择来源", "Could not choose sources")
                        )
                    }
                    Err(e) => {
                        this.message = format!(
                            "{}: {e}",
                            copy::tr(l, "选择器意外关闭", "Picker closed unexpectedly")
                        )
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resolve_inputs(&mut self, pick: Pick, roots: Vec<PathBuf>, cx: &mut Context<'_, Self>) {
        let cancel = Cancellation::default();
        self.import_cancellation = Some(cancel.clone());
        self.busy = true;
        let l = self.prefs.language;
        self.message = copy::tr(
            l,
            "正在列出文件，尚未导入…",
            "Listing files, not importing yet…",
        )
        .into();
        cx.spawn(async move |this, cx| {
            let worker = cancel.clone();
            let paths = cx
                .background_spawn(async move {
                    match pick {
                        Pick::Folders => folder_inputs::discover(&roots, &worker),
                        Pick::Files => roots
                            .iter()
                            .map(|path| {
                                worker.check()?;
                                ensure!(
                                    folder_inputs::is_html(path),
                                    "{}",
                                    copy::tr(
                                        l,
                                        "请选择 .html 或 .htm 书签文件",
                                        "Choose .html or .htm bookmark exports"
                                    )
                                );
                                ensure!(
                                    path.symlink_metadata()?.is_file(),
                                    "Not a regular bookmark file: {}",
                                    path.display()
                                );
                                Ok(path.canonicalize()?)
                            })
                            .collect(),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.import_cancellation = None;
                if this.browser_picker.is_none() {
                    cx.notify();
                    return;
                }
                let added = cancel.check().and(paths).and_then(|paths| {
                    let mut seen: BTreeSet<_> = this.manual_files.iter().cloned().collect();
                    let empty = paths.is_empty();
                    let additions: Vec<_> = paths
                        .into_iter()
                        .filter(|p| seen.insert(p.clone()))
                        .collect();
                    ensure!(
                        seen.len() <= folder_inputs::MAX_FILES,
                        "{}",
                        copy::tr(
                            l,
                            "候选文件太多，请选择较小的文件夹。",
                            "Too many files. Choose a smaller folder."
                        )
                    );
                    let n = additions.len();
                    this.manual_files.extend(additions);
                    Ok((n, empty))
                });
                this.message = match added {
                    Ok((_, true)) => copy::tr(
                        l,
                        "没有找到 .html 或 .htm 文件，原选择不变。",
                        "No .html or .htm files found. Your selection is unchanged.",
                    )
                    .into(),
                    Ok((0, false)) => copy::tr(
                        l,
                        "这些文件已经在清单中，不会重复添加。",
                        "Those files are already in the list.",
                    )
                    .into(),
                    Ok((n, false)) if l.prefers_chinese() => {
                        format!("本次新增 {n} 个候选文件。请核对后再导入。")
                    }
                    Ok((n, false)) => {
                        format!("{n} files added to the list. Review before importing.")
                    }
                    Err(_) if cancel.is_cancelled() => copy::tr(
                        l,
                        "已取消，原选择不变。",
                        "Cancelled. Your selection is unchanged.",
                    )
                    .into(),
                    Err(e) => format!(
                        "{}: {e:#}",
                        copy::tr(
                            l,
                            "未添加文件，原选择不变",
                            "No files added; your selection is unchanged"
                        )
                    ),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn import_sources(&mut self, mode: ImportMode, cx: &mut Context<'_, Self>) {
        if self.busy || self.prompting || !self.can_replace(cx) {
            return;
        }
        let Some(picker) = &self.browser_picker else {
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
        if bookmarks.is_empty() && lists.is_empty() && self.manual_files.is_empty() {
            return;
        }
        let saved = if self.nav.current == Page::Restore {
            let Some(pair) = self
                .restore_selection
                .clone()
                .filter(|_| mode == ImportMode::New)
            else {
                return;
            };
            Some(pair)
        } else {
            None
        };
        let l = self.prefs.language;
        let append = mode == ImportMode::Append && self.doc.is_some() && !self.is_sample;
        let prior = self.doc.as_ref().filter(|_| append).map(|d| Prior {
            origins: d.origins.clone(),
            profiles: self.profiles.clone(),
            count: d.items.len(),
            path: d.input_path.clone(),
            hash: d.input_hash.clone(),
            coverage: d.coverage.clone(),
            files: self.imported_html.clone(),
        });
        let files = self.manual_files.clone();
        let cancel = Cancellation::default();
        self.import_cancellation = Some(cancel.clone());
        self.busy = true;
        self.message = if saved.is_some() {
            copy::tr(
                l,
                "正在读取原始来源并核对上次的审阅…",
                "Checking original sources against your saved review…",
            )
        } else {
            copy::tr(
                self.prefs.language,
                "正在合并所选来源，原审阅保持不变…",
                "Combining selected sources; your current review is unchanged…",
            )
        }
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
                    let (batch,hashes)=if files.is_empty() && prior.is_none() {
                        (browser.context("No browser source selected")?, BTreeMap::new())
                    } else {
                        stage(prior, browser.as_ref(), &files, &worker)?
                    };
                    worker.check()?;
                    let doc=&batch.document;
                    let restored=saved.map(|pair|restore::verify(&pair,&doc.input_path,&doc.input_hash,doc.items.len(),l)).transpose()?;
                    Ok::<_,anyhow::Error>((batch,hashes,restored))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.import_cancellation = None;
                if this.browser_picker.is_none() {
                    cx.notify();
                    return;
                }
                let result = cancel.check().and(result).and_then(|(mut combined, hashes, restored)| {
                    let existing = this.doc.as_ref().map_or(0, |d| d.items.len());
                    let total = combined.document.items.len();
                    let previous = if append {
                        inherit_review(this.doc.as_ref().context("Current review is no longer open")?, &mut combined.document)?;
                        Some((std::mem::take(&mut this.decisions),std::mem::take(&mut this.undo),std::mem::take(&mut this.last_exported),std::mem::take(&mut this.selected),this.document_index(this.cursor).unwrap_or_default(),std::mem::take(&mut this.local_selections)))
                    } else {None};
                    let migration=this.nav.current==Page::Restore && this.nav.parent()==Page::Cleanup;
                    let notes=if append {std::mem::take(&mut this.notes)} else {Default::default()};
                    this.browser_picker = None;
                    this.accept(
                        combined.document,
                        Some(combined.directory),
                        combined.sources,
                    );
                    this.local_selections = locals;
                    this.profiles = combined.profiles;
                    if !this.profiles.is_empty(){
                        let n=this.profiles.len();
                        this.message.push_str(&if this.prefs.language.prefers_chinese(){
                            format!(" · {n} 个用户可在导出后核对原件")
                        }else{format!(" · {n} profiles available for review after export")});
                    }
                    this.imported_html = hashes;
                    if let Some(saved)=restored {
                        this.apply_restored(saved,migration);
                    }
                    if let Some((decisions,undo,last_exported,selected,cursor,local)) = previous {
                        this.decisions = decisions;
                        this.undo = undo;
                        this.last_exported = last_exported;
                        this.selected = selected;
                        this.cursor = cursor;
                        this.update_mark_counts();
                        this.local_selections.extend(local);
                        this.local_selections.sort();
                        this.local_selections.dedup();
                        let added = total - existing;
                        this.message = if this.prefs.language.prefers_chinese() {
                            format!("已追加 {added} 条，现有 {total} 条书签。原有 {existing} 条的勾选、标记和撤销记录已保留。")
                        } else {
                            format!("Added {added} bookmarks; {total} in this review. Selections, decisions and undo were kept for the original {existing}.")
                        };
                        if !notes.is_empty() {
                            let changes:Vec<_>=notes.iter().map(|(&id,&note)|(id,Some(note))).collect();
                            if let Some(doc)=&this.doc {
                                if history::Store::local().and_then(|s|s.save_link_notes(&doc.input_hash,&changes)).is_err(){
                                    this.message=copy::tr(l,"已追加，人工复核只在本次打开时保留。请检查记录库。","Appended. Manual reviews are in memory only. Check History.").into();
                                }
                            }
                            this.notes.extend(notes);
                        }
                    }
                    this.manual_files.clear();
                    Ok(())
                });
                if let Err(e) = result {
                    this.diagnostics.record(if cancel.is_cancelled() {"import.cancelled"}else{"import.failed"});
                    this.message = if cancel.is_cancelled() {
                        copy::tr(
                            this.prefs.language,
                            "已取消导入；原审阅和文件选择均已保留。",
                            "Import cancelled; your review and file selection were kept.",
                        )
                        .into()
                    } else if this.nav.current==Page::Restore {
                        format!("{}: {e}",copy::tr(l,"未恢复，当前审阅未变","Not restored. Review unchanged"))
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
) -> Result<(BrowserImport, FileHashes)> {
    const INPUT_LIMIT: u64 = 256 * 1024 * 1024;
    cancel.check()?;
    ensure!(
        !files.is_empty() || browser.is_some(),
        "Choose at least one bookmark source"
    );
    let standalone = prior.is_none() && browser.is_none() && files.len() == 1;
    let directory = tempfile::Builder::new()
        .prefix("bomaklc-combined-")
        .tempdir()?;
    let input = directory.path().join("combined.html");
    let mut out = std::io::BufWriter::new(File::create_new(&input)?);
    if !standalone {
        out.write_all(crate::sync::exporter::NETSCAPE_HEADER.as_bytes())?;
    }
    let mut remaining = INPUT_LIMIT;
    // A user-supplied source report is not proof that a file's bytes are in this review.
    let mut verified = prior.as_ref().map(|p| p.files.clone()).unwrap_or_default();
    let mut seen: BTreeSet<PathBuf> = verified.keys().cloned().collect();
    let mut single_path = None;
    let mut added_files = 0;
    let mut file_spans = Vec::new();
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
        .map(|p| (&p.path, Some(&p.hash), p.coverage.as_ref()))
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
                folder_inputs::is_html(path),
                "Not a bookmark HTML file: {}",
                path.display()
            );
        }
        let canonical = path
            .canonicalize()
            .with_context(|| format!("Find {}", path.display()))?;
        let selected_meta = path
            .symlink_metadata()
            .with_context(|| format!("Inspect {}", path.display()))?;
        ensure!(
            selected_meta.is_file(),
            "Not a regular bookmark file: {}",
            path.display()
        );
        if expected.is_none() {
            ensure!(
                &canonical == path,
                "Selected path changed. Choose the file again: {}",
                path.display()
            );
        }
        let file = File::open(&canonical).with_context(|| format!("Open {}", path.display()))?;
        let opened = file.metadata()?;
        ensure!(
            opened.is_file(),
            "Bookmark file changed: {}",
            path.display()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                (selected_meta.dev(), selected_meta.ino()) == (opened.dev(), opened.ino()),
                "Bookmark file changed while opening: {}",
                path.display()
            );
        }
        ensure!(
            opened.len() <= remaining,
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
        let digest = blake3::hash(html.as_bytes()).to_hex().to_string();
        if expected.is_none() && seen.contains(&canonical) {
            ensure!(verified.get(&canonical) == Some(&digest),
                "已导入过此路径，但内容已变或无法核对。请排除此文件或开始新一轮 / Source changed or unverified: {}", path.display());
            continue;
        }
        seen.insert(canonical.clone());
        if let Some(hash) = expected {
            ensure!(
                &digest == hash,
                "Reviewed input changed: {}",
                path.display()
            );
            if files.contains(&canonical) {
                verified.insert(canonical.clone(), digest.clone());
            }
        } else {
            added_files += 1;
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
        if standalone {
            // A single handoff must retain its original bytes for the browser's identity checks.
            out.write_all(html.as_bytes())?;
            single_path = Some(canonical.clone());
        } else {
            let fragment = netscape_bookmark_fragment(&doc)
                .with_context(|| format!("Read bookmark folders in {}", path.display()))?;
            writeln!(out, "{fragment}")?;
        }
        if expected.is_none() && n > 0 {
            file_spans.push(native_sources::Span::file(count, n, &canonical));
        }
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
            verified.insert(canonical.clone(), digest);
            external.push(json!({"source_type":"HTML Bookmark File","browser":path.file_name().unwrap_or_default().to_string_lossy(),"profile":"HTML","status":"complete","source_path":canonical,"bookmark_count":n}));
        }
    }
    ensure!(
        added_files > 0 || browser.is_some(),
        "所选文件已全部在当前审阅中 / All selected files are already in this review."
    );
    if !standalone {
        writeln!(out, "</DL><p>")?;
    }
    out.flush()?;
    drop(out);
    cancel.check()?;
    let mut coverage = json!({"manual_files_merged":!standalone,"sources":{"installed_browsers":installations,"external_files_and_directories":external}});
    if !limitations.is_empty() {
        coverage["limitations"] = Value::Array(limitations);
    }
    let mut document = ReviewDocument::load(&input, None, None)?;
    if let Some(original) = single_path {
        // Future export and original-cleanup verification must recheck the actual source file.
        document.input_path = original;
    }
    ensure!(
        document.items.len() == count,
        "Bookmark count changed while combining inputs"
    );
    let sources = native_sources::rows_from_report(&coverage);
    document.coverage = Some(coverage);
    if let Some(previous) = &prior {
        document.origins.clone_from(&previous.origins);
    }
    if let Some(batch) = browser {
        let shift = prior.as_ref().map_or(0, |p| p.count);
        document
            .origins
            .extend(batch.document.origins.iter().cloned().map(|mut span| {
                span.start += shift;
                span
            }));
    }
    document.origins.extend(file_spans);
    let profiles = crate::source_cleanup::native::Profile::merged(
        &document,
        prior.as_ref().map_or(&[], |p| p.profiles.as_slice()),
        browser.map_or(&[], |b| b.profiles.as_slice()),
        prior.as_ref().map_or(0, |p| p.count),
    );
    cancel.check()?;
    Ok((
        BrowserImport {
            profiles,
            document,
            directory,
            sources,
        },
        verified,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    fn fixture(dir: &Path, name: &str, url: &str) -> Result<PathBuf> {
        let file = dir.join(name);
        fs::write(&file,format!("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n<DT><H3>Work</H3>\n<DL><p>\n<DT><A HREF=\"{url}\" ADD_DATE=\"123\">{name}</A>\n</DL><p>\n</DL><p>"))?;
        Ok(file.canonicalize()?)
    }
    fn previous(doc: &ReviewDocument) -> Option<Prior> {
        Some(Prior {
            origins: doc.origins.clone(),
            profiles: vec![],
            count: doc.items.len(),
            path: doc.input_path.clone(),
            hash: doc.input_hash.clone(),
            coverage: doc.coverage.clone(),
            files: BTreeMap::new(),
        })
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
            profiles: vec![],
            document: browser,
            directory: dir,
            sources: vec![],
        };
        let files = [
            fixture(tmp.path(), "extra.HTM", same)?,
            fixture(tmp.path(), "more.html", "https://example.invalid/more")?,
        ];
        let (mut result, _) = stage(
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
    fn folder_can_extend_a_single_import_or_start_a_separate_review() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let nested = dir.path().join("nested");
        fs::create_dir(&nested)?;
        let url = "https://shared.invalid/page";
        let first = fixture(dir.path(), "one.html", url)?;
        let second = fixture(&nested, "two.HTM", url)?;
        let cancel = Cancellation::default();
        let (mut base, files) = stage(None, None, std::slice::from_ref(&first), &cancel)?;
        base.document.items[0].verdict = "live".into();
        assert_eq!(base.document.input_path, first);
        assert_eq!(
            base.document.coverage.as_ref().unwrap()["manual_files_merged"],
            false
        );

        let mut prior = previous(&base.document).unwrap();
        prior.files = files;
        let discovered = folder_inputs::discover(&[dir.path().to_owned(), nested], &cancel)?;
        let (mut appended, hashes) = stage(Some(prior), None, &discovered, &cancel)?;
        inherit_review(&base.document, &mut appended.document)?;
        assert_eq!(hashes.len(), 2);
        assert_eq!(appended.document.items.len(), 2);
        let origins = &appended.document.origins;
        assert_eq!(origins.len(), 2);
        assert_eq!(
            (
                origins[0].start,
                origins[0].kind,
                origins[0].browser.as_str()
            ),
            (0, "file", "one.html")
        );
        assert_eq!(
            (
                origins[1].start,
                origins[1].kind,
                origins[1].browser.as_str()
            ),
            (1, "file", "two.HTM")
        );
        assert_eq!(appended.document.items[0].title, "one.html");
        assert_eq!(appended.document.items[0].verdict, "live");
        assert_eq!(appended.document.items[1].title, "two.HTM");
        assert_eq!(appended.document.items[1].verdict, "untested");
        assert_eq!(
            appended
                .sources
                .iter()
                .filter(|s| s.count == Some(1))
                .count(),
            2
        );

        let mut prior = previous(&appended.document).unwrap();
        prior.files = hashes;
        fs::write(
            &second,
            fs::read_to_string(&second)?.replace("shared.invalid", "changed.invalid"),
        )?;
        assert!(stage(Some(prior), None, &discovered, &cancel)
            .err()
            .unwrap()
            .to_string()
            .contains("Source changed"));
        assert_eq!(appended.document.items[1].url, url);
        let (fresh, _) = stage(None, None, &[second], &cancel)?;
        assert_eq!(fresh.document.items.len(), 1);
        assert_eq!(fresh.document.items[0].id, 0);
        assert_eq!(fresh.document.items[0].title, "two.HTM");
        assert_eq!(fresh.document.items[0].url, "https://changed.invalid/page");
        assert_eq!(fresh.document.items[0].verdict, "untested");
        Ok(())
    }

    #[test]
    fn single_handoff_stays_bound_but_folder_merge_cannot_clean_originals() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let first = fixture(dir.path(), "handoff.html", "https://keep.invalid/")?;
        let raw = fs::read_to_string(&first)?
            .replace("<TITLE>", "<!-- BomaklC Chrome handoff v1 -->\n<TITLE>")
            .replace(
                "<A HREF",
                "<A data-bomaklc-ref=\"00000000-0000-4000-8000-000000000001\" HREF",
            );
        fs::write(&first, &raw)?;
        let cancel = Cancellation::default();
        let (base, _) = stage(None, None, std::slice::from_ref(&first), &cancel)?;
        assert!(crate::source_cleanup::is_bound_input(
            &base.document.input_path
        ));
        let marks = BTreeMap::from([(0, Decision::Remove)]);
        let audit = base
            .document
            .export_copy(&marks, &dir.path().join("checked.html"), true)?;
        assert_eq!(
            crate::source_cleanup::write_plan(
                &base.document,
                &audit,
                &dir.path().join("plan.json")
            )?,
            1
        );
        assert_eq!(fs::read_to_string(&first)?, raw);

        let second = fixture(dir.path(), "two.html", "https://also.invalid/")?;
        let (mixed, _) = stage(None, None, &[first, second], &cancel)?;
        let audit =
            mixed
                .document
                .export_copy(&marks, &dir.path().join("combined-out.html"), true)?;
        let disallowed = dir.path().join("combined-plan.json");
        assert!(crate::source_cleanup::write_plan(&mixed.document, &audit, &disallowed).is_err());
        assert!(!disallowed.exists());
        Ok(())
    }

    #[test]
    fn mixed_html_keeps_only_browser_bindings_for_plan() -> Result<()> {
        use crate::data_types::models::{BrowserInstallation, BrowserKind};
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("browser");
        fs::create_dir_all(root.join("Default"))?;
        fs::write(root.join("Default/Bookmarks"),br#"{"roots":{"bookmark_bar":{"id":"1","name":"Bar","type":"folder","children":[{"id":"4","name":"One","type":"url","date_added":"13300000000000000","url":"https://example.invalid/"}]}}}"#)?;
        let cancel = Cancellation::default();
        let browser = native_sources::collect_selected_browser_copy(
            vec![BrowserInstallation {
                name: "Brave Nightly".into(),
                kind: BrowserKind::Chromium("Brave Nightly".into()),
                channel: None,
                root_path: root,
            }],
            vec![],
            &cancel,
        )?;
        assert_eq!(browser.profiles.len(), 1);
        let extra = fixture(tmp.path(), "extra.html", "https://example.invalid/")?;
        let (batch, _) = stage(None, Some(&browser), &[extra], &cancel)?;
        assert_eq!(
            batch.profiles.len(),
            1,
            "native identity lost when adding a file"
        );
        let audit =
            batch
                .document
                .export_copy(&BTreeMap::new(), &tmp.path().join("copy.html"), true)?;
        let verified = crate::health::review::resume::SavedReview::open(&audit.output_path)?
            .restore(&batch.document.input_path, &batch.document.input_hash)?
            .matched_export(&batch.document)
            .unwrap();
        let req = crate::source_cleanup::Request::for_profile(
            &batch.document,
            &verified,
            true,
            batch.profiles.first(),
        )?;
        assert_eq!(req.rows, [0]);
        assert!(req.directory.join("plan.json").is_file());
        assert!(req.directory.join("Recovery.html").is_file());
        let exact = fs::read(&audit.output_path)?;
        fs::remove_file(&audit.output_path)?;
        crate::source_cleanup::rebuild_html(&batch.document, &audit)?;
        assert_eq!(fs::read(&audit.output_path)?, exact);
        fs::write(&audit.output_path, "other file")?;
        assert!(crate::source_cleanup::rebuild_html(&batch.document, &audit).is_err());
        assert_eq!(fs::read(&audit.output_path)?, b"other file");
        let mut prior = previous(&batch.document).unwrap();
        prior.profiles = batch.profiles.clone();
        let (ambiguous, _) = stage(Some(prior), Some(&browser), &[], &cancel)?;
        assert!(ambiguous.profiles.is_empty());
        let (shifted, _) = stage(previous(&batch.document), Some(&browser), &[], &cancel)?;
        assert_eq!(shifted.profiles[0].range(), 2..3);
        Ok(())
    }

    #[test]
    fn restore_selected_sources_only_after_full_replay() -> Result<()> {
        use crate::health::review::resume::SavedReview;
        let tmp = tempfile::tempdir()?;
        let a = fixture(tmp.path(), "first.html", "https://example.invalid/1")?;
        let b = fixture(tmp.path(), "second.html", "https://example.invalid/2")?;
        let cancel = Cancellation::default();
        let (prior, _) = stage(None, None, &[a.clone(), b.clone()], &cancel)?;
        let html = tmp.path().join("reviewed.html");
        let marks = BTreeMap::from([(1, Decision::Remove)]);
        prior.document.export_copy(&marks, &html, true)?;
        drop(prior);
        let saved = SavedReview::open(&html)?;
        let replay = |files: &[PathBuf]| -> Result<_> {
            let (staged, _) = stage(None, None, files, &cancel)?;
            let d = &staged.document;
            restore::verify(
                &saved,
                &d.input_path,
                &d.input_hash,
                d.items.len(),
                LanguageChoice::SimplifiedChinese,
            )
        };
        let Err(error) = replay(std::slice::from_ref(&a)) else {
            anyhow::bail!("accepted missing source")
        };
        assert!(error.to_string().contains("上次有 2 条，所选来源有 1 条"));
        assert!(replay(&[b.clone(), a.clone()]).is_err());
        assert_eq!(replay(&[a, b])?.decisions, marks);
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
        let bad = bad.canonicalize()?;
        let original = fs::read(&initial)?;
        for prior in [None, previous(&old)] {
            let err = stage(
                prior,
                None,
                &[good.clone(), bad.clone()],
                &Cancellation::default(),
            )
            .err()
            .unwrap();
            assert!(err.to_string().contains("No bookmark records"), "{err:#}");
        }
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
