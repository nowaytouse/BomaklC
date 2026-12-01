use crate::health::review::{Decision, ReviewDocument};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct ExactDuplicates {
    /// (document index, first occurrence in this group), ordered by first appearance.
    pub rows: Vec<(usize, bool)>,
    pub groups: usize,
}

impl ExactDuplicates {
    pub fn find(doc: &ReviewDocument) -> Self {
        let mut by_url = std::collections::HashMap::<&str, Vec<usize>>::new();
        for (index, item) in doc.items.iter().enumerate() {
            by_url.entry(&item.url).or_default().push(index);
        }
        let mut groups: Vec<_> = by_url.into_values().filter(|g| g.len() > 1).collect();
        groups.sort_unstable_by_key(|group| group[0]);
        Self {
            groups: groups.len(),
            rows: groups
                .into_iter()
                .flat_map(|group| group.into_iter().enumerate().map(|(n, i)| (i, n == 0)))
                .collect(),
        }
    }

    pub fn copies(&self) -> usize {
        self.rows.len() - self.groups
    }

    pub fn mark_copies(
        &self,
        doc: &ReviewDocument,
        decisions: &mut BTreeMap<usize, Decision>,
    ) -> usize {
        let before = decisions.len();
        for &(index, first) in &self.rows {
            if !first {
                decisions
                    .entry(doc.items[index].id)
                    .or_insert(Decision::Remove);
            }
        }
        decisions.len() - before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(matches.mark_copies(&doc, &mut decisions), 1);
        assert_eq!(matches.mark_copies(&doc, &mut decisions), 0);
        let out = tmp.path().join("out.html");
        let audit = doc.export_copy(&decisions, &out, true)?;
        assert_eq!(audit.removed_count, 1);
        let retained = ReviewDocument::load(&out, None, None)?;
        assert_eq!(
            retained
                .items
                .iter()
                .map(|i| i.title.as_str())
                .collect::<Vec<_>>(),
            ["first", "query", "anchor", "second"]
        );
        assert_eq!(retained.items[3].path, ["Folder"]);
        Ok(())
    }
}
