use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "BomaklC",
    version,
    about = "Review bookmarks and reading lists, then export one clean HTML copy"
)]
struct Args {
    #[arg(long)]
    input: Option<PathBuf>,
    #[arg(long)]
    db: Option<PathBuf>,
    #[arg(long)]
    source_review: Option<PathBuf>,
    /// Open the compatibility review window with the same document.
    #[arg(long)]
    classic: bool,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    if args.classic {
        browser_bookmark_sync::native_review::start(args.input, args.db, args.source_review)
    } else {
        browser_bookmark_sync::bomaklc_ui::start(args.input, args.db, args.source_review)
    }
}
