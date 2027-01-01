//! Plan a copy by DOM occurrence, never by URL. The flat arena avoids recursive
//! traversal (including recursive Drop) on deeply nested imported files.
use super::{folder_headings, ElementRef, FolderMode, HashMap};
use anyhow::{ensure, Result};
use std::collections::BTreeSet;

/// A source occurrence can be exempted from either cleanup rule, independently of its name.
#[derive(Clone, Default, Debug, serde::Serialize, serde::Deserialize)]
pub struct FolderEdits {
    pub keep_empty: BTreeSet<usize>,
    pub keep_separate: BTreeSet<usize>,
}

pub struct PreviewRow {
    pub id: usize,
    pub depth: usize,
    pub title: String,
    pub url: Option<String>,
    pub children: Option<usize>,
}

pub struct FolderChange {
    pub id: usize,
    pub path: String,
    pub merge_into: Option<usize>,
    pub exempt: bool,
}

#[derive(Default)]
pub struct FolderPreview {
    pub rows: Vec<PreviewRow>,
    pub changes: Vec<FolderChange>,
    pub pruned: usize,
    pub merged: usize,
    pub separators: usize,
    pub digest: String,
}

pub(super) struct Entry<'a> {
    pub element: ElementRef<'a>,
    pub note: Option<String>,
    pub children: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Layout<'a> {
    pub entries: Vec<Entry<'a>>,
    pub roots: Vec<usize>,
    pub pruned: usize,
    pub merged: usize,
    pub separators_removed: usize,
    changes: Vec<(usize, Option<usize>, bool)>,
}

impl<'a> Layout<'a> {
    pub fn build(
        records: impl Iterator<Item = (ElementRef<'a>, Option<String>)>,
        mode: FolderMode,
        edits: &FolderEdits,
    ) -> Result<Self> {
        let mut layout = Self::default();
        let mut parents: Vec<usize> = Vec::new();
        for (element, note) in records {
            let path = folder_headings(element);
            parents.truncate(path.len());
            ensure!(
                parents.len() == path.len()
                    && parents
                        .iter()
                        .zip(path)
                        .all(|(&i, h)| layout.entries[i].element.id() == h.id()),
                "bookmark hierarchy could not be represented without moving an entry"
            );
            let index = layout.entries.len();
            if let Some(&parent) = parents.last() {
                layout.entries[parent].children.push(index);
            } else {
                layout.roots.push(index);
            }
            if element.value().name() == "h3" {
                parents.push(index);
            }
            layout.entries.push(Entry {
                element,
                note,
                children: Vec::new(),
            });
        }
        if mode != FolderMode::Original {
            layout.prune(mode, edits);
        }
        if mode == FolderMode::Organize {
            layout.organize(edits);
        }
        Ok(layout)
    }

    // Filter each child list before its parent, including branches emptied by a review decision.
    fn prune(&mut self, mode: FolderMode, edits: &FolderEdits) {
        let mut empty = vec![false; self.entries.len()];
        let plain_rule = |i: usize| {
            let e = self.entries[i].element;
            e.value().name() == "hr" && e.value().attrs().next().is_none()
        };
        let rules: Vec<_> = (0..self.entries.len()).map(plain_rule).collect();
        let mut trim = |children: &mut Vec<usize>, empty: &[bool]| {
            let mut edge = true;
            children.retain(|&i| {
                if empty[i] {
                    return false;
                }
                if mode == FolderMode::Organize && rules[i] && edge {
                    self.separators_removed += 1;
                    return false;
                }
                edge = rules[i];
                true
            });
            if mode == FolderMode::Organize && children.last().is_some_and(|&i| rules[i]) {
                children.pop();
                self.separators_removed += 1;
            }
        };
        for (i, entry) in self.entries.iter_mut().enumerate().rev() {
            if entry.element.value().name() != "h3" {
                continue;
            }
            trim(&mut entry.children, &empty);
            if entry.children.is_empty() && entry.note.is_none() {
                let exempt = edits.keep_empty.contains(&i);
                self.changes.push((i, None, exempt));
                empty[i] = !exempt;
                self.pruned += usize::from(!exempt);
            }
        }
        trim(&mut self.roots, &empty);
    }

    fn organize(&mut self, edits: &FolderEdits) {
        // Merge parents before visiting children so equal subpaths from different
        // input files can also be combined. A separator starts a new section.
        let mut pending = vec![None::<usize>];
        while let Some(parent) = pending.pop() {
            let mut children = match parent {
                Some(i) => std::mem::take(&mut self.entries[i].children),
                None => std::mem::take(&mut self.roots),
            };
            let mut first: HashMap<String, usize> = HashMap::new();
            children.retain(|&i| {
                let entry = &self.entries[i];
                let el = entry.element;
                if el.value().name() == "hr" {
                    first.clear();
                }
                if el.value().name() != "h3" {
                    return true;
                }
                if !edits.keep_empty.contains(&i)
                    && entry.note.is_none()
                    && el.value().attrs().next().is_none()
                {
                    let title = el.text().collect::<String>();
                    if !title.trim().is_empty() {
                        if let Some(&target) = first.get(&title) {
                            let exempt = edits.keep_separate.contains(&i);
                            self.changes.push((i, Some(target), exempt));
                            if exempt {
                                pending.push(Some(i));
                                return true;
                            }
                            let items = std::mem::take(&mut self.entries[i].children);
                            self.entries[target].children.extend(items);
                            self.merged += 1;
                            return false;
                        }
                        first.insert(title, i);
                    }
                }
                pending.push(Some(i));
                true
            });
            for section in children.split_mut(|&i| self.entries[i].element.value().name() == "hr") {
                // Stable: preserve manual bookmark order inside every section.
                section.sort_by_cached_key(|&i| {
                    let el = self.entries[i].element;
                    let link = el.value().name() != "h3";
                    (
                        link,
                        if link {
                            String::new()
                        } else {
                            el.text().collect::<String>().to_lowercase()
                        },
                    )
                });
            }
            match parent {
                Some(i) => self.entries[i].children = children,
                None => self.roots = children,
            }
        }
    }

    pub fn preview(&self, preview: &mut FolderPreview) {
        preview.merged = self.merged;
        preview.pruned = self.pruned;
        preview.separators = self.separators_removed;
        for &(id, merge_into, exempt) in &self.changes {
            let el = self.entries[id].element;
            let path = folder_headings(el)
                .into_iter()
                .chain([el])
                .map(|e| e.text().collect::<String>())
                .collect::<Vec<_>>()
                .join("  /  ");
            preview.changes.push(FolderChange {
                id,
                path,
                merge_into,
                exempt,
            });
        }
        preview.changes.sort_by_key(|change| change.id);
        let mut pending: Vec<_> = self.roots.iter().rev().map(|&i| (i, 0)).collect();
        while let Some((id, depth)) = pending.pop() {
            let entry = &self.entries[id];
            let el = entry.element;
            preview.rows.push(PreviewRow {
                id,
                depth,
                title: el.text().collect(),
                url: el.attr("href").map(str::to_owned),
                children: (el.value().name() == "h3").then_some(entry.children.len()),
            });
            pending.extend(entry.children.iter().rev().map(|&i| (i, depth + 1)));
        }
    }
}
