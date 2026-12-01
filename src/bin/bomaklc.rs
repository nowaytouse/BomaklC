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
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    browser_bookmark_sync::bomaklc_ui::start(args.input, args.db, args.source_review)
}
