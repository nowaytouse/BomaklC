#[path = "../retired.rs"]
mod retired;

fn main() -> anyhow::Result<()> {
    retired::refuse()
}
