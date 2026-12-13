//! Native bindings live only in the workspace. Never infer them from HTML or a report.
use super::*;
use crate::data_types::{manifest::InventoryReport, models::BrowserKind};
use crate::health::review::escaped;
use serde_json::Value;
use std::fmt::Write as _;
use std::sync::Arc;

struct Entry {
    stamp: String,
    title: String,
    url: String,
    added: i64,
    parents: Vec<(String, String)>,
}

#[derive(Clone)]
pub(crate) struct Profile {
    #[cfg(target_os = "macos")]
    pub(super) installation: String,
    pub label: String,
    pub browser: &'static str,
    wrapper: String,
    offset: usize,
    entries: Arc<Vec<Entry>>,
    digest: String,
}

pub(crate) fn capture(inventory: &InventoryReport, mut offset: usize) -> Vec<Profile> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut ambiguous = HashSet::new();
    for inst in &inventory.installations {
        let name = &inst.installation.name;
        for profile in &inst.profiles {
            let start = offset;
            offset += profile.bookmark_count;
            if !profile.read_success
                || profile.bookmark_count == 0
                || !matches!(inst.installation.kind, BrowserKind::Chromium(_))
            {
                continue;
            }
            let browser = match name.as_str() {
                "Brave" | "Brave Beta" | "Brave Nightly" => "Brave",
                "Google Chrome"
                | "Google Chrome Canary"
                | "Google Chrome Beta"
                | "Google Chrome Dev" => "Chrome",
                _ => continue,
            };
            let Some(path) = &profile.snapshot_path else {
                continue;
            };
            // Unsupported stores are still importable as copies.
            let Ok(entries) = read_entries(&path.join("Bookmarks")) else {
                continue;
            };
            if entries.len() != profile.bookmark_count {
                continue;
            }
            let stamps = entries.iter().map(|r| r.stamp.as_str()).collect::<Vec<_>>();
            let digest = format!("{:x}", Sha256::digest(stamps.join("\n")));
            if !seen.insert(digest.clone()) {
                ambiguous.insert(digest);
                continue;
            }
            result.push(Profile {
                #[cfg(target_os = "macos")]
                installation: name.clone(),
                label: format!("{name} · {} ({})", profile.profile.name, profile.profile.id),
                browser,
                wrapper: format!("{name} ({})", profile.profile.name),
                offset: start,
                entries: Arc::new(entries),
                digest,
            });
        }
    }
    result.retain(|p| !ambiguous.contains(&p.digest));
    result
}

fn read_entries(path: &Path) -> Result<Vec<Entry>> {
    fn walk(
        n: &Value,
        parents: &mut Vec<(String, String)>,
        seen: &mut HashSet<String>,
        entries: &mut Vec<Entry>,
    ) -> Result<()> {
        let id = n["id"].as_str().context("Missing id")?;
        ensure!(
            id.parse::<u64>()? > 0 && seen.insert(id.into()),
            "Invalid or duplicate id"
        );
        let title = n["name"].as_str().context("Missing name")?;
        match n["type"].as_str() {
            Some("folder") => {
                parents.push((id.into(), title.into()));
                for child in n["children"].as_array().context("Missing children")? {
                    walk(child, parents, seen, entries)?;
                }
                parents.pop();
            }
            Some("url") => {
                let parent = &parents.last().context("No parent")?.0;
                let url = n["url"].as_str().context("Missing URL")?;
                let micros = n["date_added"]
                    .as_str()
                    .context("Missing creation date")?
                    .parse::<i64>()?;
                let added = micros / 1000 - 11_644_473_600_000;
                ensure!(added > 0 && !url.is_empty(), "Unverifiable bookmark");
                // Same tuple as the extension. Includes the exact occurrence, not just its URL.
                let stamp = format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&(
                        id, parent, title, url, added, &parents
                    ))?)
                );
                entries.push(Entry {
                    stamp,
                    title: title.into(),
                    url: url.into(),
                    added,
                    parents: parents.clone(),
                });
            }
            _ => anyhow::bail!("Unknown node"),
        }
        Ok(())
    }
    let file: Value = serde_json::from_reader(std::io::BufReader::new(fs::File::open(path)?))?;
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for root in file["roots"].as_object().context("Missing roots")?.values() {
        walk(root, &mut Vec::new(), &mut seen, &mut entries)?;
    }
    Ok(entries)
}

impl Profile {
    /// Keep only identities captured by the browser reader, at their exact rows
    /// in the combined document. Never match arbitrary HTML by title or URL.
    pub(crate) fn merged(
        doc: &ReviewDocument,
        prior: &[Self],
        added: &[Self],
        shift: usize,
    ) -> Vec<Self> {
        let mut profiles = prior.to_vec();
        for profile in added {
            let mut next = profile.clone();
            next.offset += shift;
            profiles.push(next);
        }
        let mut labels = std::collections::HashMap::new();
        let mut digests = std::collections::HashMap::new();
        for p in &profiles {
            *labels.entry(p.label.as_str()).or_insert(0) += 1;
            *digests.entry(p.digest.as_str()).or_insert(0) += 1;
        }
        profiles
            .iter()
            .filter(|p| {
                labels[p.label.as_str()] == 1 && digests[p.digest.as_str()] == 1 && p.matches(doc)
            })
            .cloned()
            .collect()
    }

    pub fn matches(&self, doc: &ReviewDocument) -> bool {
        self.entries.iter().enumerate().all(|(i, e)| {
            let index = self.offset + i;
            doc.items.get(index).is_some_and(|r| {
                r.id == index
                    && r.title == e.title
                    && r.url == e.url
                    && r.path
                        .iter()
                        .eq(std::iter::once(&self.wrapper).chain(e.parents.iter().map(|p| &p.1)))
            })
        })
    }

    pub fn range(&self) -> std::ops::Range<usize> {
        self.offset..self.offset + self.entries.len()
    }

    pub(super) fn build(
        &self,
        doc: &ReviewDocument,
        audit: &ReviewAudit,
        migrated: bool,
        allow_missing_copy: bool,
    ) -> Result<(Plan, Vec<usize>, String)> {
        ensure!(
            self.matches(doc)
                && audit.input_path == doc.input_path
                && audit.input_hash == doc.input_hash
                && audit.source_count == doc.items.len()
                && audit.removed_count == audit.removed_items.len()
                && audit.source_count.checked_sub(audit.removed_count)
                    == Some(audit.retained_count),
            "Review changed"
        );
        let mut excluded = HashSet::new();
        for r in &audit.removed_items {
            ensure!(
                excluded.insert(r.id)
                    && doc.items.get(r.id).is_some_and(|v| v.id == r.id
                        && v.path == r.path
                        && v.title == r.title
                        && v.url == r.url),
                "Invalid selection"
            );
        }
        // A direct connection may outlive Safari's delete-after-import prompt.
        // Only replay an export that was already verified at request creation.
        let output = if allow_missing_copy
            && matches!(audit.output_path.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            doc.replay_export(audit, &excluded)?
        } else {
            doc.verify_export(audit, &excluded)?
        };
        let rows = self
            .range()
            .filter(|i| excluded.contains(i) != migrated)
            .collect::<Vec<_>>();
        ensure!(!rows.is_empty(), "No bookmarks in this scope");
        let mut recovery = crate::sync::exporter::NETSCAPE_HEADER.to_owned();
        let mut previous: &[(String, String)] = &[];
        let mut removed = Vec::new();
        for i in &rows {
            let e = &self.entries[*i - self.offset];
            let common = previous
                .iter()
                .zip(&e.parents)
                .take_while(|(a, b)| a == b)
                .count();
            for _ in common..previous.len() {
                recovery.push_str("</DL><p>\n");
            }
            for (_, name) in &e.parents[common..] {
                writeln!(recovery, "<DT><H3>{}</H3>\n<DL><p>", escaped(name))?;
            }
            previous = &e.parents;
            writeln!(
                recovery,
                "<DT><A HREF=\"{}\" ADD_DATE=\"{}\" DATA-BOMAKLC-RESTORE=\"{}\">{}</A>",
                escaped(&e.url),
                e.added / 1000,
                e.stamp,
                escaped(&e.title)
            )?;
            removed.push(e.stamp.clone());
        }
        for _ in 0..=previous.len() {
            recovery.push_str("</DL><p>\n");
        }
        Ok((
            Plan {
                native_browser: Some(self.browser),
                app_commitment: None,
                recovery_sha256: None,
                schema: if migrated {
                    "bomaklc-native-migrated-v1"
                } else {
                    "bomaklc-native-marked-v1"
                },
                source_sha256: self.digest.clone(),
                export_sha256: format!("{:x}", Sha256::digest(output)),
                removed,
            },
            rows,
            recovery,
        ))
    }
}
