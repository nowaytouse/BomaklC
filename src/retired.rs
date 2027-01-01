pub(super) fn refuse() -> anyhow::Result<()> {
    anyhow::bail!(
        "This legacy command is disabled. Use collect, export, check or health quarantine for bookmark maintenance."
    )
}
