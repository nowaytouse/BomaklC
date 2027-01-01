use browser_bookmark_sync::{
    browsers::Bookmark,
    sync::{export_bookmarks_to_html, import_bookmarks_from_html},
    url_checker::collect_urls_from_bookmarks,
};

#[test]
fn ordinary_text_is_not_an_empty_bookmark_export() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("input.html");
    std::fs::write(&input, "this is not a bookmark export")?;

    assert!(import_bookmarks_from_html(&input.to_string_lossy()).is_err());
    Ok(())
}

#[test]
fn partially_parsed_html_is_rejected_instead_of_losing_links(
) -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("input.html");
    std::fs::write(
        &input,
        "<DL>\n<DT><A HREF=\"https://example.com/one\">One</A><DT><A HREF=\"https://example.com/two\">Two</A>\n</DL>",
    )?;

    assert!(import_bookmarks_from_html(&input.to_string_lossy()).is_err());
    Ok(())
}

#[test]
fn unsupported_url_entities_are_rejected_instead_of_changing_the_url(
) -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("input.html");
    std::fs::write(
        &input,
        "<DL>\n<DT><A HREF=\"https://example.com/?x=1&#38;y=2\">Example</A>\n</DL>",
    )?;

    assert!(import_bookmarks_from_html(&input.to_string_lossy()).is_err());
    Ok(())
}

#[test]
fn unicode_attributes_do_not_shift_url_byte_offsets() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("input.html");
    std::fs::write(
        &input,
        "<DL>\n<DT><A DATA-NOTE=\"İ\" HREF=\"https://example.com/\">Example</A>\n</DL>",
    )?;

    let bookmarks = import_bookmarks_from_html(&input.to_string_lossy())?;
    assert_eq!(
        collect_urls_from_bookmarks(&bookmarks),
        ["https://example.com/"]
    );
    Ok(())
}

#[test]
fn oversized_bookmark_dates_do_not_panic() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("input.html");
    std::fs::write(
        &input,
        "<DL>\n<DT><A HREF=\"https://example.com/\" ADD_DATE=\"9223372036854775807\">Example</A>\n</DL>",
    )?;

    let bookmarks = import_bookmarks_from_html(&input.to_string_lossy())?;
    assert_eq!(
        collect_urls_from_bookmarks(&bookmarks),
        ["https://example.com/"]
    );
    assert_eq!(bookmarks[0].date_added, None);
    Ok(())
}

#[test]
fn unsupported_folder_title_entities_are_rejected_instead_of_changed(
) -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("input.html");
    std::fs::write(
        &input,
        "<DL>\n<DT><H3>Fish &copy; Docs</H3>\n<DL>\n</DL>\n</DL>",
    )?;

    assert!(import_bookmarks_from_html(&input.to_string_lossy()).is_err());
    Ok(())
}

#[test]
fn explicitly_empty_bookmark_export_is_accepted() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("input.html");
    std::fs::write(
        &input,
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<DL><p>\n</DL><p>\n",
    )?;

    assert!(import_bookmarks_from_html(&input.to_string_lossy())?.is_empty());
    Ok(())
}

#[test]
fn generated_html_round_trip_preserves_nested_bookmarks() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempfile::tempdir()?;
    let output = temp.path().join("round-trip.html");
    let leaf = Bookmark {
        id: "leaf".into(),
        title: "中文 & reading".into(),
        url: Some("https://example.com/?a=1&b=2".into()),
        folder: false,
        children: vec![],
        date_added: Some(1700000000000),
        date_modified: None,
    };
    let folder = Bookmark {
        id: "folder".into(),
        title: "阅读 & 工作".into(),
        url: None,
        folder: true,
        children: vec![leaf],
        date_added: Some(1700000000000),
        date_modified: None,
    };
    export_bookmarks_to_html(&[folder], &output.to_string_lossy())?;

    let bookmarks = import_bookmarks_from_html(&output.to_string_lossy())?;
    assert_eq!(bookmarks.len(), 1);
    assert!(bookmarks[0].folder);
    assert_eq!(bookmarks[0].title, "阅读 & 工作");
    assert_eq!(bookmarks[0].children[0].title, "中文 & reading");
    assert_eq!(
        collect_urls_from_bookmarks(&bookmarks),
        ["https://example.com/?a=1&b=2"]
    );
    Ok(())
}

#[test]
fn compact_lists_preserve_ancestors_ordinals_and_duplicates() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let duplicate = "https://example.invalid/x";
    let markup = concat!(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<DL><p>\n",
        "<DT><H3 ADD_DATE=\"1\">A</H3>\n<DL><p>\n",
        "<DT><H3 ADD_DATE=\"2\">B</H3>\n<DL><p>\n",
        "<DT><A HREF=\"https://example.invalid/x\" ADD_DATE=\"3\">inside</A>\n",
        "</DL><p>\n</DL><p>\n",
        "<DT><A HREF=\"https://example.invalid/x\" ADD_DATE=\"4\">root</A>\n",
        "<DT><H3 ADD_DATE=\"5\">A</H3>\n<DL><p>\n",
        "<DT><A HREF=\"https://example.invalid/x\" ADD_DATE=\"6\">sibling</A>\n",
        "</DL><p>\n</DL><p>\n"
    );
    let packed = markup
        .replace("</DL><p>\n", "</DL><p>")
        .replace("</H3>\n", "</H3>");
    let closed = markup.replace("</DL><p>\n</DL>", "</DL><p></DL>");
    for (i, html) in [markup, &closed, &packed].iter().enumerate() {
        let input = temp.path().join(format!("input-{i}.html"));
        let output = temp.path().join(format!("output-{i}.html"));
        std::fs::write(&input, html)?;
        let original = import_bookmarks_from_html(&input.to_string_lossy())?;
        export_bookmarks_to_html(&original, &output.to_string_lossy())?;
        let replay = import_bookmarks_from_html(&output.to_string_lossy())?;
        for tree in [&original, &replay] {
            assert_eq!(collect_urls_from_bookmarks(tree), [duplicate; 3]);
            assert_eq!(tree.len(), 3);
            assert_eq!(
                (&*tree[0].title, &*tree[1].title, &*tree[2].title),
                ("A", "root", "A")
            );
            assert_eq!(tree[0].children.len(), 1);
            let child = &tree[0].children[0];
            assert_eq!(child.title, "B");
            assert_eq!(child.children[0].title, "inside");
            assert_eq!(tree[1].id, "imported-4");
            assert_eq!(tree[1].date_added, Some(4000));
            assert_eq!(tree[2].children[0].title, "sibling");
        }
    }
    Ok(())
}

#[test]
fn legacy_lists_decode_escaped_literals_once() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("legacy.htm");
    let output = temp.path().join("roundtrip.html");
    std::fs::write(
        &input,
        concat!(
        "<dl><p>\r\n<dt><h3>工作 &amp; &amp;lt;</h3><dl><p>\r\n",
        "<dd>description\r\n<!-- </DL></DL> -->\r\n",
        "<dt><a href=\"https://example.invalid/?a=1&amp;b=&amp;lt;\">&amp;quot; &lt; &#39;</a>\r\n",
        "</dl><p></dl><p>"
    ),
    )?;
    let tree = import_bookmarks_from_html(&input.to_string_lossy())?;
    export_bookmarks_to_html(&tree, &output.to_string_lossy())?;
    let replay = import_bookmarks_from_html(&output.to_string_lossy())?;
    for items in [&tree, &replay] {
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "工作 & &lt;");
        assert_eq!(items[0].children[0].title, "&quot; < '");
        assert_eq!(
            collect_urls_from_bookmarks(items),
            ["https://example.invalid/?a=1&b=&lt;"]
        );
    }
    Ok(())
}

#[test]
fn older_mixed_case_folder_descriptions_keep_the_parent() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("old.htm");
    let html = concat!(
        "<DL><p>\n<Dt> <H3>First</H3>\n<Dd>folder description\n<Dl><p>\n",
        "<dT> <A HrEf=\"https://example.invalid/1\">leaf</a>\n",
        "</Dl><p><Dt> <h3>Empty</h3><DL><p></DL></DL>"
    );
    std::fs::write(&input, html)?;
    let tree = import_bookmarks_from_html(&input.to_string_lossy())?;
    assert_eq!(tree.len(), 2);
    assert_eq!(tree[0].children[0].title, "leaf");
    assert_eq!(tree[1].title, "Empty");
    assert!(tree[1].folder && tree[1].children.is_empty());
    Ok(())
}
