//! Write the browser interchange dialect, not an HTML5 serialization of its repaired DOM.
mod layout;
use super::{folder_headings, preceding_record, selector, FolderMode};
use anyhow::{ensure, Result};
pub use layout::{FolderEdits, FolderPreview};
use scraper::{ElementRef, Html};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

pub(crate) fn escaped(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\r', "&#13;")
        .replace('\n', "&#10;")
}

fn attributes(out: &mut String, entry: ElementRef<'_>) -> Result<()> {
    // Some line-oriented readers require HREF to be the first attribute.
    if let Some(href) = entry.attr("href") {
        write!(out, " HREF=\"{}\"", escaped(href))?;
    }
    for (name, value) in entry.value().attrs().filter(|(n, _)| *n != "href") {
        ensure!(
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
                && !name.starts_with("on")
                && name != "style",
            "unsupported bookmark attribute: {name}"
        );
        write!(out, " {}=\"{}\"", name.to_ascii_uppercase(), escaped(value))?;
    }
    Ok(())
}

fn description_text(entry: ElementRef<'_>) -> Result<String> {
    // A DD may wrap the following folder's DL (HTML5 tree construction). Do not copy its links as prose.
    let mut parts = Vec::new();
    let mut pending = entry.children().rev().collect::<Vec<_>>();
    while let Some(node) = pending.pop() {
        if let Some(text) = node.value().as_text() {
            parts.push(text.to_string());
        }
        if let Some(el) = ElementRef::wrap(node) {
            match el.value().name() {
                "dl" | "dt" | "dd" => continue,
                "a" | "h3" => {
                    anyhow::bail!("a bookmark description contains nested bookmark markup")
                }
                "br" => parts.push("\n".to_owned()),
                _ => pending.extend(el.children().rev()),
            }
        }
    }
    Ok(parts.concat().trim().to_owned())
}

pub(super) struct Records {
    pub html: String,
    pub headings: Vec<String>,
    pub pruned: usize,
    pub merged: usize,
    pub separators_removed: usize,
}

pub(super) fn records(
    document: &Html,
    omitted: &[ElementRef<'_>],
    mode: FolderMode,
    edits: &FolderEdits,
    preview: Option<&mut FolderPreview>,
) -> Result<Records> {
    let omitted = omitted.iter().map(|el| el.id()).collect::<HashSet<_>>();
    let mut descriptions = HashMap::new();
    for dd in document.select(&selector("dd")?) {
        let text = description_text(dd)?;
        if text.is_empty() {
            continue;
        }
        let owner = preceding_record(dd)
            .ok_or_else(|| anyhow::anyhow!("bookmark description has no identifiable owner"))?;
        ensure!(
            descriptions.insert(owner.id(), text).is_none(),
            "multiple descriptions cannot be attributed to one bookmark record"
        );
    }
    let entries = selector("h3, a[href], hr")?;
    let layout = layout::Layout::build(
        document
            .select(&entries)
            .filter(|el| !omitted.contains(&el.id()))
            .map(|el| (el, descriptions.remove(&el.id()))),
        mode,
        edits,
    )?;
    let mut out = String::new();
    let mut headings = Vec::new();
    let mut pending = layout
        .roots
        .iter()
        .rev()
        .copied()
        .map(Some)
        .collect::<Vec<_>>();
    while let Some(next) = pending.pop() {
        let Some(index) = next else {
            out.push_str("</DL><p>\n");
            continue;
        };
        let entry = &layout.entries[index];
        let el = entry.element;
        let name = el.value().name();
        match name {
            "a" | "h3" => {
                let tag = if name == "a" { "A" } else { "H3" };
                write!(out, "<DT><{tag}")?;
                attributes(&mut out, el)?;
                writeln!(out, ">{}</{tag}>", escaped(&el.text().collect::<String>()))?;
                if let Some(text) = &entry.note {
                    writeln!(out, "<DD>{}", escaped(text))?;
                }
                if name == "h3" {
                    out.push_str("<DL><p>\n");
                    headings.push(el.html());
                    pending.push(None);
                    pending.extend(entry.children.iter().rev().copied().map(Some));
                }
            }
            "hr" => {
                out.push_str("<HR");
                attributes(&mut out, el)?;
                out.push_str(">\n");
            }
            _ => unreachable!(),
        }
    }
    if let Some(preview) = preview {
        layout.preview(preview);
        preview.digest = blake3::hash(out.as_bytes()).to_hex().to_string();
    }
    Ok(Records {
        html: out,
        headings,
        pruned: layout.pruned,
        merged: layout.merged,
        separators_removed: layout.separators_removed,
    })
}
