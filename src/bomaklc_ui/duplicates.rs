use crate::health::review::{Decision, ReviewDocument};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct GroupRow {
    pub group: usize,
    pub ordinal: usize,
    pub size: usize,
}

pub(super) enum DuplicateRule {
    First,
    Random,
    ShortestFolder,
    LongestFolder,
    ExactFolder(Vec<String>),
}

#[derive(Default)]
pub(super) struct KeepOnlyPlan {
    pub eligible_groups: usize,
    pub skipped_none: usize,
    pub skipped_multiple: usize,
    pub skipped_protected: usize,
    pub kept: usize,
    pub removals: usize,
    pub changes: BTreeMap<usize, Decision>,
}

impl KeepOnlyPlan {
    pub fn apply(&self, decisions: &mut BTreeMap<usize, Decision>) -> usize {
        let mut changed = 0;
        for (&id, &decision) in &self.changes {
            if decisions.get(&id) != Some(&decision) {
                decisions.insert(id, decision);
                changed += 1;
            }
        }
        changed
    }
}

#[derive(Default)]
pub(super) struct ExactDuplicates {
    /// (document index, first occurrence in this group), ordered by first appearance.
    pub rows: Vec<(usize, bool)>,
    pub groups: usize,
    pub row_info: Vec<GroupRow>,
    pub folders: Vec<Vec<String>>,
}

impl ExactDuplicates {
    pub fn group_range(&self, row: usize) -> Option<std::ops::Range<usize>> {
        let info = self.row_info.get(row)?;
        let start = row + 1 - info.ordinal;
        Some(start..start + info.size)
    }

    pub fn keep_this_copy(
        &self,
        row: usize,
        doc: &ReviewDocument,
        decisions: &BTreeMap<usize, Decision>,
    ) -> Option<KeepOnlyPlan> {
        let group = &self.rows[self.group_range(row)?];
        let mut plan = KeepOnlyPlan::default();
        plan.mark_group(group, doc.items[self.rows[row].0].id, doc, decisions);
        Some(plan)
    }
    pub fn find(doc: &ReviewDocument) -> Self {
        let mut by_url = std::collections::HashMap::<&str, Vec<usize>>::new();
        for (index, item) in doc.items.iter().enumerate() {
            by_url.entry(&item.url).or_default().push(index);
        }
        let mut groups: Vec<_> = by_url.into_values().filter(|g| g.len() > 1).collect();
        groups.sort_unstable_by_key(|group| group[0]);
        let row_info = groups
            .iter()
            .enumerate()
            .flat_map(|(group, rows)| {
                (1..=rows.len()).map(move |ordinal| GroupRow {
                    group: group + 1,
                    ordinal,
                    size: rows.len(),
                })
            })
            .collect();
        Self {
            groups: groups.len(),
            row_info,
            folders: groups
                .iter()
                .flatten()
                .map(|&index| doc.items[index].path.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            rows: groups
                .into_iter()
                .flat_map(|group| group.into_iter().enumerate().map(|(n, i)| (i, n == 0)))
                .collect(),
        }
    }

    pub fn copies(&self) -> usize {
        self.rows.len() - self.groups
    }

    fn group_rows(&self) -> impl Iterator<Item = &[(usize, bool)]> {
        self.rows.chunk_by(|_, next| !next.1)
    }

    pub fn choose(&self, doc: &ReviewDocument, rule: &DuplicateRule) -> BTreeSet<usize> {
        self.group_rows()
            .filter_map(|group| {
                let path_len = |index: usize| {
                    let path = &doc.items[index].path;
                    path.iter().map(|s| s.chars().count()).sum::<usize>()
                        + path.len().saturating_sub(1)
                };
                let index = match rule {
                    DuplicateRule::First => Some(group[0].0),
                    DuplicateRule::Random => Some(
                        group[(uuid::Uuid::new_v4().as_u128() % group.len() as u128) as usize].0,
                    ),
                    DuplicateRule::ShortestFolder => {
                        group.iter().map(|row| row.0).min_by_key(|&i| path_len(i))
                    }
                    DuplicateRule::LongestFolder => {
                        group
                            .iter()
                            .map(|row| row.0)
                            .fold(None, |best, i| match best {
                                Some(b) if path_len(b) >= path_len(i) => Some(b),
                                _ => Some(i),
                            })
                    }
                    DuplicateRule::ExactFolder(path) => group
                        .iter()
                        .find(|row| doc.items[row.0].path == *path)
                        .map(|row| row.0),
                }?;
                Some(doc.items[index].id)
            })
            .collect()
    }

    pub fn keep_only_plan(
        &self,
        doc: &ReviewDocument,
        selected: &BTreeSet<usize>,
        decisions: &BTreeMap<usize, Decision>,
    ) -> KeepOnlyPlan {
        let mut plan = KeepOnlyPlan::default();
        for group in self.group_rows() {
            let selected_ids: Vec<_> = group
                .iter()
                .map(|row| doc.items[row.0].id)
                .filter(|id| selected.contains(id))
                .collect();
            if selected_ids.is_empty() {
                plan.skipped_none += 1;
                continue;
            }
            if selected_ids.len() > 1 {
                plan.skipped_multiple += 1;
                continue;
            }
            let keep = selected_ids[0];
            plan.mark_group(group, keep, doc, decisions);
        }
        plan
    }
}

impl KeepOnlyPlan {
    fn mark_group(
        &mut self,
        group: &[(usize, bool)],
        keep: usize,
        doc: &ReviewDocument,
        decisions: &BTreeMap<usize, Decision>,
    ) {
        if group
            .iter()
            .map(|row| doc.items[row.0].id)
            .any(|id| id != keep && decisions.get(&id) == Some(&Decision::Keep))
        {
            self.skipped_protected += 1;
            return;
        }
        self.eligible_groups += 1;
        self.kept += 1;
        self.removals += group.len() - 1;
        for id in group.iter().map(|row| doc.items[row.0].id) {
            let decision = if id == keep {
                Decision::Keep
            } else {
                Decision::Remove
            };
            if decisions.get(&id) != Some(&decision) {
                self.changes.insert(id, decision);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_group_preview_uses_the_displayed_row_not_document_order() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("in.html");
        std::fs::write(
            &input,
            include_str!("../../tests/fixtures/native-grouped-review.html"),
        )?;
        let doc = ReviewDocument::load(&input, None, None)?;
        let groups = ExactDuplicates::find(&doc);
        assert_eq!(groups.group_range(1), Some(0..2));
        assert_eq!(groups.group_range(2), Some(2..4));
        assert!(groups.group_range(4).is_none());
        let row = 3; // The Work copy is much later in document order.
        assert_eq!(doc.items[groups.rows[row].0].path, ["工作"]);
        let old = BTreeMap::from([(0, Decision::Keep)]);
        let plan = groups.keep_this_copy(row, &doc, &old).unwrap();
        assert_eq!(
            (plan.eligible_groups, plan.removals, plan.skipped_none),
            (1, 1, 0)
        );
        let mut marked = old.clone();
        assert_eq!(plan.apply(&mut marked), 2);
        assert_eq!(marked[&0], Decision::Keep);
        assert!(!marked.contains_key(&1));
        let blocked = groups.keep_this_copy(2, &doc, &marked).unwrap();
        assert_eq!(blocked.skipped_protected, 1);
        assert!(blocked.changes.is_empty());
        let out = dir.path().join("out.html");
        let audit = doc.export_copy(&marked, &out, true)?;
        assert_eq!(
            (
                audit.source_count,
                audit.retained_count,
                audit.removed_count
            ),
            (20, 19, 1)
        );
        let reopened = ReviewDocument::load(&out, None, None)?;
        assert_eq!(
            reopened
                .items
                .iter()
                .filter(|i| i.url == "https://learn.example.test/start")
                .count(),
            2
        );
        let copies: Vec<_> = reopened
            .items
            .iter()
            .filter(|i| i.url == "https://docs.example.test/rust")
            .collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].path, ["工作"]);
        Ok(())
    }
    #[test]
    fn rules_and_plan_preserve_unrelated_bookmarks_and_decisions() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let input = tmp.path().join("in.html");
        std::fs::write(&input, "<DL><DT><A HREF='https://x.test/?q=1#f'>root</A><DT><A HREF='https://unique.test/'>unique</A><DT><H3>a/b</H3><DL><DT><A HREF='https://x.test/?q=1#f'>slash</A></DL><DT><H3>a</H3><DL><DT><H3>b</H3><DL><DT><A HREF='https://x.test/?q=1#f'>nested</A></DL></DL><DT><H3>猫</H3><DL><DT><A HREF='https://y.test/'>cat</A><DT><A HREF='https://y.test/'>cat2</A></DL><DT><A HREF='https://x.test/?q=2#f'>query</A><DT><A HREF='https://x.test/?q=1#g'>fragment</A></DL>")?;
        let doc = ReviewDocument::load(&input, None, None)?;
        let dup = ExactDuplicates::find(&doc);
        assert_eq!((dup.groups, dup.copies()), (2, 3));
        assert_eq!(
            dup.row_info,
            [
                GroupRow {
                    group: 1,
                    ordinal: 1,
                    size: 3
                },
                GroupRow {
                    group: 1,
                    ordinal: 2,
                    size: 3
                },
                GroupRow {
                    group: 1,
                    ordinal: 3,
                    size: 3
                },
                GroupRow {
                    group: 2,
                    ordinal: 1,
                    size: 2
                },
                GroupRow {
                    group: 2,
                    ordinal: 2,
                    size: 2
                }
            ]
        );
        assert_eq!(
            dup.folders,
            [
                vec![],
                vec!["a".to_string(), "b".to_string()],
                vec!["a/b".to_string()],
                vec!["猫".to_string()]
            ]
        );
        assert_eq!(
            dup.choose(&doc, &DuplicateRule::First),
            BTreeSet::from([0, 4])
        );
        assert_eq!(
            dup.choose(&doc, &DuplicateRule::ShortestFolder),
            BTreeSet::from([0, 4])
        );
        assert_eq!(
            dup.choose(&doc, &DuplicateRule::LongestFolder),
            BTreeSet::from([2, 4])
        );
        assert_eq!(
            dup.choose(
                &doc,
                &DuplicateRule::ExactFolder(vec!["a".into(), "b".into()])
            ),
            BTreeSet::from([3])
        );
        let random = dup.choose(&doc, &DuplicateRule::Random);
        assert_eq!(random.len(), 2);
        let mut decisions = BTreeMap::from([
            (0, Decision::Remove),
            (4, Decision::Keep),
            (1, Decision::Keep),
        ]);
        let plan = dup.keep_only_plan(&doc, &BTreeSet::from([0, 5]), &decisions);
        assert_eq!(
            (
                plan.eligible_groups,
                plan.skipped_protected,
                plan.kept,
                plan.removals
            ),
            (1, 1, 1, 2)
        );
        assert_eq!(plan.apply(&mut decisions), 3);
        assert_eq!(plan.apply(&mut decisions), 0);
        let output = tmp.path().join("out.html");
        let audit = doc.export_copy(&decisions, &output, true)?;
        assert_eq!(audit.removed_count, 2);
        let retained = ReviewDocument::load(&output, None, None)?;
        assert_eq!(
            retained
                .items
                .iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["root", "unique", "cat", "cat2", "query", "fragment"]
        );
        let skipped = dup.keep_only_plan(&doc, &BTreeSet::from([0, 2]), &BTreeMap::new());
        assert_eq!((skipped.skipped_multiple, skipped.skipped_none), (1, 1));
        assert!(skipped.changes.is_empty());
        Ok(())
    }
    #[test]
    fn groups_by_full_url_keeps_first_and_respects_manual_keep() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("sample.html");
        std::fs::write(&path, "<DL><DT><A HREF='https://example.test/q?a=1#top'>first</A><DT><A HREF='https://example.test/q?a=2#top'>query</A><DT><A HREF='https://example.test/q?a=1#end'>anchor</A><DT><H3>Folder</H3><DL><DT><A HREF='https://example.test/q?a=1#top'>second</A><DT><A HREF='https://example.test/q?a=1#top'>third</A></DL></DL>")?;
        let doc = ReviewDocument::load(&path, None, None)?;
        let matches = ExactDuplicates::find(&doc);
        assert_eq!((matches.groups, matches.copies()), (1, 2));
        assert_eq!(matches.rows, [(0, true), (3, false), (4, false)]);
        let mut decisions = BTreeMap::from([(3, Decision::Keep)]);
        let plan = matches.keep_only_plan(
            &doc,
            &matches.choose(&doc, &DuplicateRule::First),
            &decisions,
        );
        assert_eq!(plan.skipped_protected, 1);
        assert_eq!(plan.apply(&mut decisions), 0);
        let plan = matches.keep_only_plan(&doc, &BTreeSet::from([3]), &decisions);
        assert_eq!(plan.apply(&mut decisions), 2);
        let out = tmp.path().join("out.html");
        let audit = doc.export_copy(&decisions, &out, true)?;
        assert_eq!(audit.removed_count, 2);
        let retained = ReviewDocument::load(&out, None, None)?;
        assert_eq!(
            retained
                .items
                .iter()
                .map(|i| i.title.as_str())
                .collect::<Vec<_>>(),
            ["query", "anchor", "second"]
        );
        assert_eq!(retained.items[2].path, ["Folder"]);
        Ok(())
    }
}
