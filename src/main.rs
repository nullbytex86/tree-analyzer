use clap::Parser;
#[derive(Debug, Parser)]
#[command(
    name = "tree-analyzer",
    version,
    about = "Know your storage. Reclaim your space. A fast, safety-focused terminal disk analyzer and cleaner.\n\nRun without arguments to open the interactive TUI."
)]
struct Args {
    #[command(subcommand)]
    command: Option<tree_analyzer::cli::Command>,
}

fn main() -> anyhow::Result<()> {
    match Args::parse().command {
        Some(command) => tree_analyzer::cli::run(command),
        None => tree_analyzer::tui::run(),
    }
}
