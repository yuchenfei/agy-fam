mod app;
mod update;

use agent::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "agy-agent",
    version,
    about = "Collect and upload local agy-fam usage metrics"
)]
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
    /// Inspect or edit the collector configuration.
    #[command(subcommand)]
    Config(ConfigAction),
    /// Check for and install a collector update from the server.
    Update(update::Update),
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Show the configuration with the token redacted.
    Show,
    /// Change one or more fields of the existing configuration.
    Set(app::SetConfig),
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let app = || app::App::new(cli.config_dir);
    match cli.command {
        Action::Init(options) => app()?.init(options),
        Action::Sync { dry_run } => app()?.sync(dry_run),
        Action::Status => app()?.status(),
        Action::Uninstall => app()?.uninstall(),
        Action::Config(ConfigAction::Show) => app()?.config_show(),
        Action::Config(ConfigAction::Set(options)) => app()?.config_set(options),
        Action::Update(options) => options.run(|| app()?.configured_server()),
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
