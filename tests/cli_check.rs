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
