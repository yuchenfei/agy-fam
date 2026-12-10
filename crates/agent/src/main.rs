mod app;

use agent::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Collect and upload local agy-fam usage metrics")]
struct Cli {
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Configure the collector and verify the server accepts its token.
    Init(app::Init),
    /// Collect usage and send pending metrics.
    Sync {
        /// Print aggregate metrics without uploading or advancing local cursors.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show detected sources and the most recent sync state.
    Status,
    /// Remove the schedule and local collector data.
    Uninstall,
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let app = app::App::new(cli.config_dir)?;
    match cli.command {
        Action::Init(options) => app.init(options),
        Action::Sync { dry_run } => app.sync(dry_run),
        Action::Status => app.status(),
        Action::Uninstall => app.uninstall(),
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("agy-agent: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}
