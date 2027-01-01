use std::process::Command;

#[test]
fn retired_commands_and_aliases_exit_before_logging_or_file_access() -> std::io::Result<()> {
    let scratch = tempfile::tempdir()?;
    let dir = scratch.path().join("unused");
    let log = dir.join("retired.log");
    let source = scratch.path().join("fixture.html");
    std::fs::write(&source, b"synthetic input")?;
    for name in [
        "history",
        "hist",
        "export-data",
        "data",
        "organize",
        "org",
        "o",
        "pipeline",
        "full-process",
        "process",
        "pipe",
        "waterfox-cleanup",
        "wc",
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_browser-bookmark-sync"));
        cmd.current_dir(scratch.path())
            .arg("--log-file")
            .arg(&log)
            .arg(name);
        if matches!(name, "organize" | "org" | "o") {
            cmd.arg("--file")
                .arg(&source)
                .args(["--rules", "missing.json"]);
        }
        let output = cmd.output()?;
        assert!(!output.status.success(), "{name}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("disabled"),
            "{name}"
        );
        assert!(!dir.exists(), "{name} created log directory");
        assert_eq!(std::fs::read(&source)?, b"synthetic input");
    }
    Ok(())
}

#[test]
fn legacy_launchers_do_not_need_a_sibling_cli() -> std::io::Result<()> {
    let scratch = tempfile::tempdir()?;
    for (i, tool) in [
        env!("CARGO_BIN_EXE_full_process"),
        env!("CARGO_BIN_EXE_waterfox_cleanup"),
    ]
    .into_iter()
    .enumerate()
    {
        let binary = scratch
            .path()
            .join(format!("retired-{i}{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(tool, &binary)?;
        let output = Command::new(binary).current_dir(scratch.path()).output()?;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("disabled"));
    }
    Ok(())
}
