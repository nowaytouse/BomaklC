use browser_bookmark_sync::health::review::{Decision, ReviewDocument};
use std::{collections::BTreeMap, fs};

#[test]
fn reviewed_export_uses_bookmark_records_and_retains_folder_and_anchor_attributes(
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("source.html");
    fs::write(&input, include_bytes!("fixtures/review-bookmarks.html"))?;
    let out = temp.path().join("reviewed.html");
    let doc = ReviewDocument::load(&input, None, None)?;
    doc.export_copy(&BTreeMap::from([(1, Decision::Remove)]), &out, true)?;
    let saved = fs::read_to_string(&out)?;
    assert_eq!(
        saved.lines().next(),
        Some("<!DOCTYPE NETSCAPE-Bookmark-file-1>")
    );
    assert!(saved.lines().any(|l| l
        .trim_start()
        .starts_with("<DT><A HREF=\"https://example.com/a?x=1&amp;y=2\"")));
    assert!(saved.contains("TAGS=\"keep\""));
    let cli = browser_bookmark_sync::sync::import_bookmarks_from_html(&out.to_string_lossy())?;
    assert_eq!(
        cli[0].children[0].url.as_deref(),
        Some("https://example.com/a?x=1&y=2")
    );
    assert_eq!(
        ReviewDocument::load(&out, None, None)?.items[2].path,
        ["工作 & 资料", "子文件夹"]
    );
    Ok(())
}

#[test]
fn executable_html_attributes_are_not_published_in_a_bookmark_copy() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("source.html");
    let copy = dir.path().join("safe.html");
    fs::write(
        &input,
        r#"<DL><DT><A HREF="https://example.invalid" ONCLICK="void 0">Demo</A></DL>"#,
    )?;
    let result =
        ReviewDocument::load(&input, None, None)?.export_copy(&BTreeMap::new(), &copy, true);
    assert!(result.is_err());
    assert!(!copy.exists());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires the Safari framework and Xcode command-line tools; uses synthetic data only"]
fn apple_reader_imports_reviewed_file_without_touching_a_browser_profile() -> anyhow::Result<()> {
    use serde_json::json;
    use std::process::Command;
    let temp = tempfile::tempdir()?;
    let reader = temp.path().join("reader");
    let status = Command::new("/usr/bin/xcrun")
        .args([
            "clang",
            "-fobjc-arc",
            "-framework",
            "Foundation",
            "tests/fixtures/safari_bookmark_reader.m",
            "-o",
        ])
        .arg(&reader)
        .status()?;
    anyhow::ensure!(status.success(), "compile Apple reader probe");
    let input = temp.path().join("fixture.html");
    fs::write(&input, include_bytes!("fixtures/review-bookmarks.html"))?;
    let out = temp.path().join("reviewed.html");
    ReviewDocument::load(&input, None, None)?.export_copy(
        &BTreeMap::from([(1, Decision::Remove)]),
        &out,
        true,
    )?;
    let parsed = Command::new(reader).arg(out).output()?;
    anyhow::ensure!(
        parsed.status.success(),
        "Safari reader unavailable or rejected output ({}): {}",
        parsed.status,
        String::from_utf8_lossy(&parsed.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&parsed.stdout)?,
        json!([
            ["folder", ""],
            ["folder", "工作 & 资料"],
            ["bookmark", "保留条目", "https://example.com/a?x=1&y=2"],
            ["bookmark", "重复条目 B", "https://example.com/duplicate"],
            ["folder", "子文件夹"],
            ["bookmark", "待复核示例", "https://example.com/review"],
            ["end"],
            ["end"],
            [
                "bookmark",
                "不可直接打开的地址",
                "javascript:alert('must-not-run')"
            ],
            ["end"]
        ])
    );
    Ok(())
}

#[test]
fn pruning_is_opt_in_recursive_and_preserves_separate_same_name_folders() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("in.html");
    fs::write(
        &input,
        r#"<DL>
<DT><H3>Collection</H3><DL><DT><H3>Empty child</H3><DL><DT><A HREF="https://remove.invalid/">One</A><DD>Removed link notes</DL></DL>
<DT><H3 DATA-FOLDER="keep">Collection</H3><DD>Folder notes<DL><DT><A HREF="https://keep.invalid/?a=1&amp;b=2" DATA-BOMAKLC-REF="test">Two &amp; Three</A><DD>Link notes</DL>
<DT><H3>Separators</H3><DL><HR></DL>
</DL>"#,
    )?;
    let doc = ReviewDocument::load(&input, None, None)?;
    let removed = BTreeMap::from([(0, Decision::Remove)]);
    for (prune, folder_count) in [(false, 4), (true, 2)] {
        let out = dir.path().join(format!("{prune}.html"));
        let audit = doc.export_copy_with_options(&removed, &out, true, prune)?;
        let saved = fs::read_to_string(&out)?;
        assert_eq!(saved.matches("<DT><H3").count(), folder_count);
        assert_eq!(audit.empty_folders_removed, 4 - folder_count);
        assert_eq!(
            audit.output_hash,
            blake3::hash(saved.as_bytes()).to_hex().as_str()
        );
        assert!(saved.contains("Folder notes"));
        assert!(saved.contains("Link notes"));
        assert!(saved.contains("DATA-BOMAKLC-REF=\"test\""));
        assert!(saved.contains("<HR>"));
        assert!(!saved.contains("Removed link notes"));
        assert_eq!(
            ReviewDocument::load(&out, None, None)?.items[0].path,
            ["Collection"]
        );
    }
    Ok(())
}
