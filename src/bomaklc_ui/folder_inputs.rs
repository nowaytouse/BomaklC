use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};

use crate::sync::cancellation::Cancellation;

const MAX_ENTRIES: usize = 100_000;
pub(super) const MAX_FILES: usize = 10_000;

pub(super) fn is_html(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("html") || s.eq_ignore_ascii_case("htm"))
}

fn is_package(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
        [
            "app",
            "bundle",
            "framework",
            "plugin",
            "pkg",
            "xpc",
            "appex",
            "kext",
            "photoslibrary",
            "photolibrary",
            "library",
        ]
        .iter()
        .any(|extension| s.eq_ignore_ascii_case(extension))
    })
}

pub(super) fn discover(roots: &[PathBuf], cancel: &Cancellation) -> Result<Vec<PathBuf>> {
    let mut pending = BTreeSet::new();
    for root in roots {
        cancel.check()?;
        let metadata = fs::symlink_metadata(root)
            .with_context(|| format!("Cannot inspect folder {}", root.display()))?;
        if !metadata.file_type().is_dir() || is_package(root) {
            bail!("Not a usable folder: {}", root.display());
        }
        pending.insert(
            fs::canonicalize(root)
                .with_context(|| format!("Cannot resolve folder {}", root.display()))?,
        );
    }

    let mut visited = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut entries_seen = 0usize;
    while let Some(dir) = pending.pop_first() {
        cancel.check()?;
        if !visited.insert(dir.clone()) {
            continue;
        }
        let metadata = fs::symlink_metadata(&dir)
            .with_context(|| format!("Cannot inspect folder {}", dir.display()))?;
        if !metadata.file_type().is_dir() || fs::canonicalize(&dir)? != dir {
            bail!("Folder changed during scan: {}", dir.display());
        }
        let entries =
            fs::read_dir(&dir).with_context(|| format!("Cannot read folder {}", dir.display()))?;
        for entry in entries {
            cancel.check()?;
            entries_seen += 1;
            if entries_seen > MAX_ENTRIES {
                bail!("Folder scan exceeded the limit of {MAX_ENTRIES} entries");
            }
            let entry =
                entry.with_context(|| format!("Cannot read an entry in {}", dir.display()))?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            let kind = entry
                .file_type()
                .with_context(|| format!("Cannot inspect {}", path.display()))?;
            if kind.is_dir() && !is_package(&path) {
                pending.insert(path);
            } else if kind.is_file() && is_html(&path) {
                files.insert(path);
                if files.len() > MAX_FILES {
                    bail!("Folder scan exceeded the limit of {MAX_FILES} HTML files");
                }
            }
        }
    }
    cancel.check()?;
    Ok(files.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn discovers_nested_html_once_and_skips_hidden_and_packages() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("nested")).unwrap();
        fs::create_dir(root.join(".hidden")).unwrap();
        fs::create_dir(root.join("Example.app")).unwrap();
        for name in [
            "z.HTM",
            "nested/a.HTML",
            "nested/no.txt",
            ".hidden/no.html",
            "Example.app/no.html",
            ".hidden.html",
        ] {
            fs::write(root.join(name), b"").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("nested"), root.join("link")).unwrap();
        let found = discover(
            &[root.to_path_buf(), root.join("nested")],
            &Cancellation::default(),
        )
        .unwrap();
        let root = fs::canonicalize(root).unwrap();
        assert_eq!(found, vec![root.join("nested/a.HTML"), root.join("z.HTM")]);
    }

    #[test]
    fn empty_invalid_and_cancelled_are_distinct() {
        let tmp = tempfile::tempdir().unwrap();
        let cancel = Cancellation::default();
        assert!(discover(&[tmp.path().to_path_buf()], &cancel)
            .unwrap()
            .is_empty());
        assert!(discover(&[tmp.path().join("missing")], &cancel).is_err());
        let file = tmp.path().join("file.html");
        fs::write(&file, b"").unwrap();
        assert!(discover(&[file], &cancel).is_err());
        cancel.cancel();
        assert!(discover(&[tmp.path().to_path_buf()], &cancel)
            .unwrap_err()
            .is::<crate::sync::cancellation::Cancelled>());
    }
}
