mod app;
mod update;

use agent::Result;
use clap::{Parser, Subcommand};
use std::{ffi::OsString, path::PathBuf};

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
    #[command(
        after_help = "Use KEY VALUE or KEY=VALUE for each setting, for example:\n  agy-agent config set probe true hermes_pilot=true"
    )]
    Set(app::SetConfig),
}

fn config_set_args(mut args: Vec<OsString>) -> Vec<OsString> {
    // The global config directory can appear before either subcommand.
    let mut command = args.iter_mut().skip(1);
    for expected in ["config", "set"] {
        loop {
            match command.next().and_then(|arg| arg.to_str()) {
                Some("--config-dir") => {
                    command.next();
                }
                Some(arg) if arg.starts_with("--config-dir=") => {}
                Some(arg) if arg == expected => break,
                _ => return args,
            }
        }
    }

    // Route both spellings through clap's existing types, constraints and diagnostics.
    let mut expects_value = false;
    for arg in command {
        let bytes = arg.as_encoded_bytes();
        if expects_value && (!bytes.starts_with(b"-") || bytes == b"-") {
            expects_value = false;
            continue;
        }
        if bytes == b"--" {
            break;
        }
        expects_value = !bytes.contains(&b'=');
        if let Some(text) = arg.to_str() {
            if text.starts_with('-') && !text.starts_with("--") {
                continue;
            }
            let (key, suffix) = text.split_at(text.find('=').unwrap_or(text.len()));
            let key = key.strip_prefix("--").unwrap_or(key).replace('_', "-");
            if matches!(key.as_str(), "help" | "config-dir") {
                continue;
            }
            *arg = format!("--{key}{suffix}").into();
        }
    }
    args
}

fn run() -> Result<std::process::ExitCode> {
    use std::process::ExitCode;

    let cli = Cli::parse_from(config_set_args(std::env::args_os().collect()));
    let app = || app::App::new(cli.config_dir);
    match cli.command {
        Action::Init(options) => app()?.init(options),
        Action::Sync { dry_run } => {
            let app = app()?;
            #[cfg(target_os = "macos")]
            if !dry_run {
                if let Some(status) = app.launchd_sync_worker()? {
                    return Ok(status
                        .code()
                        .and_then(|code| u8::try_from(code).ok())
                        .map_or(ExitCode::FAILURE, ExitCode::from));
                }
            }
            app.sync(dry_run)
        }
        Action::Status => app()?.status(),
        Action::Uninstall => app()?.uninstall(),
        Action::Config(ConfigAction::Show) => app()?.config_show(),
        Action::Config(ConfigAction::Set(options)) => app()?.config_set(options),
        Action::Update(options) => options.run(|| app()?.configured_server()),
    }?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("agy-agent: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}
