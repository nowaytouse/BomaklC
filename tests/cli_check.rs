use std::{fs, process::Command};

#[test]
fn empty_check_still_writes_its_plan_but_non_bookmark_input_fails(
) -> Result<(), Box<dyn std::error::Error>> {
    for (html, valid) in [("<DL><p></DL>", true), ("not bookmarks", false)] {
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join("input.html"), html)?;
        let result = Command::new(env!("CARGO_BIN_EXE_browser-bookmark-sync"))
            .current_dir(temp.path())
            .args([
                "check",
                "--file",
                "input.html",
                "--slow",
                "--scope",
                "content",
                "--export-dir",
                "health",
                "--limit",
                "0",
            ])
            .output()?;
        assert_eq!(result.status.success(), valid);
        let plan = temp.path().join("health/probe-plan.json");
        assert_eq!(plan.exists(), valid);
        if valid {
            let json: serde_json::Value = serde_json::from_slice(&fs::read(plan)?)?;
            assert_eq!(json["targets"], serde_json::json!([]));
            assert_eq!(json["site_preflight"]["targets"], serde_json::json!([]));
        } else {
            let status: serde_json::Value =
                serde_json::from_slice(&fs::read(temp.path().join("health/check-status.json"))?)?;
            assert_eq!(status["status"], "aborted");
            assert_eq!(status["failure"], "bookmark_input");
        }
        assert!(!temp.path().join("bookmark-health.sqlite").exists());
    }
    Ok(())
}

#[test]
fn disabled_delete_fails_before_checking_and_preserves_output(
) -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let output_path = temp.path().join("existing-output.html");
    fs::write(&output_path, "preserve this output")?;
    let output = Command::new(env!("CARGO_BIN_EXE_browser-bookmark-sync"))
        .current_dir(temp.path())
        .arg("--log-file")
        .arg(temp.path().join("cli.log"))
        .args(["check", "--delete", "--file"])
        .arg(temp.path().join("not-read.html"))
        .arg("--output")
        .arg(&output_path)
        .output()?;

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--delete is disabled"));
    assert_eq!(fs::read_to_string(output_path)?, "preserve this output");
    assert!(!fs::read_to_string(temp.path().join("cli.log"))?.contains("读取收藏夹"));
    Ok(())
}

#[test]
fn check_protects_its_input_before_opening_log_status_or_plan(
) -> Result<(), Box<dyn std::error::Error>> {
    let html = "<DL><p></DL>";
    let nested = Some("missing/../health");
    for (input, log, export) in [
        ("input.html", Some("./input.html"), Some("health")),
        ("input.html", Some("missing/../input.html"), Some("health")),
        ("input.html", Some("alias.log"), Some("health")),
        ("browser-sync-check.log", None, None),
        ("health/browser-sync.log", None, Some("health")),
        ("health/check-status.json", None, Some("health")),
        ("health/probe-plan.json", None, Some("health")),
        ("health/check-status.json", Some("check.log"), nested),
        ("health/probe-plan.json", Some("check.log"), nested),
    ] {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join(input);
        fs::create_dir(temp.path().join("health"))?;
        fs::write(&file, html)?;
        if log == Some("alias.log") {
            fs::hard_link(&file, temp.path().join("alias.log"))?;
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_browser-bookmark-sync"));
        command.current_dir(temp.path());
        if let Some(path) = log {
            command.args(["--log-file", path]);
        }
        command.args(["check", "--file", input]);
        if let Some(dir) = export {
            command.args(["--export-dir", dir]);
        }
        let result = command.output()?;
        assert_eq!(fs::read_to_string(file)?, html, "{input} {log:?}");
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("conflicts with"));
        assert_eq!(
            fs::read_dir(temp.path().join("health"))?.count(),
            usize::from(input.starts_with("health/"))
        );
    }
    Ok(())
}

#[test]
fn check_does_not_record_proxy_credentials() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    fs::write(temp.path().join("input.html"), "<DL><p></DL>")?;
    let result = Command::new(env!("CARGO_BIN_EXE_browser-bookmark-sync"))
        .current_dir(temp.path())
        .args([
            "check",
            "--file",
            "input.html",
            "--proxy",
            "http://test-user:fake-password@127.0.0.1:9",
        ])
        .output()?;
    assert!(result.status.success());
    let log = fs::read(temp.path().join("browser-sync-check.log"))?;
    assert!(!log.is_empty());
    for bytes in [&log, &result.stderr, &result.stdout] {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains("test-user") && !text.contains("fake-password"));
    }
    Ok(())
}

#[test]
fn check_protects_the_input_from_both_report_stages() -> Result<(), Box<dyn std::error::Error>> {
    // The loopback address is rejected before a network request.
    let html = b"<DL><p>\n<DT><A HREF=\"http://127.0.0.1:9/fixture\">Saved</A>\n</DL><p>\n";
    for (scope, dir, input) in [
        ("site", Some("health"), "health/site/live.html"),
        ("content", Some("health"), "health/site/needs-review.html"),
        (
            "content",
            Some("health"),
            "health/content/content-health-report.html",
        ),
        ("site", None, "bookmark-health-run/health-report.html"),
        ("content", None, "bookmark-health-run/site-health.json"),
    ] {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join(input);
        fs::create_dir_all(file.parent().ok_or("missing input parent")?)?;
        fs::write(&file, html)?;
        let mut command = Command::new(env!("CARGO_BIN_EXE_browser-bookmark-sync"));
        command.current_dir(temp.path()).args([
            "--log-file",
            "check.log",
            "check",
            "--scope",
            scope,
            "--file",
            input,
            "--proxy",
            "http://127.0.0.1:9",
            "--secondary",
            "",
        ]);
        if let Some(dir) = dir {
            command.args(["--export-dir", dir]);
        }
        let result = command.output()?;
        assert!(fs::read(&file)? == html, "overwrote {input}");
        assert!(!result.status.success(), "{input}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("conflicts with"),
            "{input}"
        );
        assert!(!temp.path().join("check.log").exists(), "{input}");
    }
    Ok(())
}
