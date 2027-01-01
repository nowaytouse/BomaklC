use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "BomaklC",
    version,
    about = "Review bookmarks and reading lists, then export one clean HTML copy"
)]
struct Args {
    /// Open an exported HTML file or an existing check directory. Never starts a check.
    #[arg(long, value_name = "HTML_OR_CHECK_FOLDER")]
    input: Option<PathBuf>,
    #[arg(long)]
    db: Option<PathBuf>,
    #[arg(long)]
    source_review: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    if let Some(origin) = std::env::args_os()
        .nth(1)
        .and_then(|v| v.into_string().ok())
        .filter(|v| v.starts_with("chrome-extension://"))
    {
        return browser_bookmark_sync::source_cleanup::bridge::relay(&origin);
    }
    let args = Args::parse();
    browser_bookmark_sync::bomaklc_ui::start(args.input, args.db, args.source_review)
}
