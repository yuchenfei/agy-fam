use crate::{
    quota::{AgyCliQuotaProvider, ExternalFileQuotaProvider, QuotaProvider},
    scheduler,
    source::{AgyParser, HermesParser, MagpieParser, SourceParser, SourceState, T3CodeParser},
    update, Error, Result,
};
use chrono::Utc;
use clap::Args;
use protocol::{
    DeviceMeta, ErrorResponse, IngestQuotaRequest, IngestQuotaResponse, IngestUsageRequest,
    IngestUsageResponse, OsKind, SyncPolicy, UsageBucketInput, DEFAULT_SYNC_INTERVAL_MINUTES,
    MAX_SYNC_INTERVAL_MINUTES, MIN_SYNC_INTERVAL_MINUTES, PROTOCOL_VERSION,
};
use reqwest::{
    blocking::{Client, Response},
    Url,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File, TryLockError},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const CONFIG: &str = "config.json";
const STATE: &str = "state.json";
const USAGE_ENDPOINT: &str = "api/v1/ingest/usage";
const QUOTA_ENDPOINT: &str = "api/v1/ingest/quota";
const DEFAULT_QUOTA_MAX_AGE: i64 = 1200;

fn bucket_seconds_parser() -> impl TypedValueParser<Value = i64> {
    clap::builder::PossibleValuesParser::new(["300", "900"])
        .map(|width| width.parse::<i64>().expect("valid width"))
}

#[derive(Args)]
pub struct Init {
    #[arg(long)]
    server: String,
    #[arg(long)]
    token: String,
    #[arg(long)]
    probe: bool,
    /// Register the platform's per-user background task.
    #[arg(long)]
    schedule: bool,
    #[arg(long)]
    device_name: Option<String>,
    #[arg(long, default_value_t = 300, value_parser = bucket_seconds_parser())]
    bucket_seconds: i64,
    /// Collect independent Hermes OAuth pilot usage.
    #[arg(long)]
    hermes_pilot: bool,
    #[arg(long, value_delimiter = ',', default_value = "google-ai-ultra")]
    hermes_provider: Vec<String>,
    #[arg(long, requires = "probe", conflicts_with = "agy_command")]
    external_quota: Option<PathBuf>,
    #[arg(long, default_value_t = DEFAULT_QUOTA_MAX_AGE, value_parser = clap::value_parser!(i64).range(1..))]
    quota_max_age: i64,
    #[arg(long, requires = "probe")]
    agy_command: Option<PathBuf>,
}

#[derive(Args)]
#[group(required = true, multiple = true)]
pub struct SetConfig {
    #[arg(long, action = clap::ArgAction::Set)]
    auto_update: Option<bool>,
    #[arg(long, action = clap::ArgAction::Set)]
    probe: Option<bool>,
    #[arg(long, conflicts_with = "external_quota")]
    agy_command: Option<PathBuf>,
    #[arg(long)]
    external_quota: Option<PathBuf>,
    #[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
    quota_max_age: Option<i64>,
    #[arg(long, action = clap::ArgAction::Set)]
    hermes_pilot: Option<bool>,
    #[arg(long, value_delimiter = ',')]
    hermes_provider: Option<Vec<String>>,
    #[arg(long)]
    magpie_usage: Option<std::ffi::OsString>,
    #[arg(long)]
    magpie_accounts: Option<String>,
    #[arg(long)]
    t3_home: Option<std::ffi::OsString>,
    #[arg(long)]
    device_name: Option<String>,
    #[arg(long)]
    server: Option<String>,
    #[arg(long)]
    token: Option<String>,
    #[arg(long, value_parser = bucket_seconds_parser())]
    bucket_seconds: Option<i64>,
    #[arg(long, action = clap::ArgAction::Set)]
    schedule: Option<bool>,
}

use clap::builder::TypedValueParser;

fn default_auto_update() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct Config {
    #[serde(default = "default_auto_update")]
    auto_update: bool,
    server: String,
    token: String,
    device: DeviceMeta,
    bucket_seconds: i64,
    #[serde(default)]
    hermes_pilot: bool,
    hermes_provider: Vec<String>,
    scheduled: bool,
    quota: Option<QuotaConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quota_max_age: Option<i64>,
    #[serde(default)]
    hermes_home: Option<PathBuf>,
    #[serde(default)]
    gemini_dir: Option<PathBuf>,
    #[serde(default)]
    magpie_usage: Option<PathBuf>,
    #[serde(default)]
    magpie_accounts: Vec<String>,
    #[serde(default)]
    t3_home: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
enum QuotaConfig {
    Agy(PathBuf),
    External { path: PathBuf, max_age: i64 },
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    sources: SourceState,
    buckets: Vec<UsageBucketInput>,
    pending: Vec<UsageBucketInput>,
    pending_quota: Option<IngestQuotaRequest>,
    last_usage_sync: Option<i64>,
    #[serde(default)]
    last_update_attempt_at: Option<i64>,
    #[serde(default)]
    last_update_target_version: Option<String>,
    last_quota_sync: Option<i64>,
    last_quota_attempt: Option<i64>,
    quota_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sync_policy: Option<SyncPolicy>,
}

pub struct App {
    home: PathBuf,
    dir: PathBuf,
    os: OsKind,
}

impl App {
    pub fn new(dir: Option<PathBuf>) -> Result<Self> {
        let os = match env::consts::OS {
            "macos" => OsKind::Macos,
            "windows" => OsKind::Windows,
            "linux" => OsKind::Linux,
            _ => return Err(Error::Invalid("unsupported operating system")),
        };
        let home = env_path(if os == OsKind::Windows {
            "USERPROFILE"
        } else {
            "HOME"
        })
        .ok_or(Error::Invalid("home directory is unavailable"))?;
        let dir = dir
            .or_else(|| env_path("AGY_FAM_CONFIG_DIR"))
            .unwrap_or_else(|| {
                let base = match os {
                    OsKind::Windows => {
                        env_path("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"))
                    }
                    OsKind::Macos => home.join("Library/Application Support"),
                    OsKind::Linux => {
                        env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))
                    }
                };
                base.join("agy-fam")
            });
        Ok(Self {
            home,
            dir: std::path::absolute(dir)?,
            os,
        })
    }

    pub fn init(&self, options: Init) -> Result<()> {
        let token = options.token.trim();
        if token.is_empty() {
            return Err(Error::Invalid("ingest token must not be empty"));
        }
        self.create_directory()?;
        let _lock = self.lock()?;
        let previous: Option<Config> = read_optional(&self.dir.join(CONFIG))?;
        let server = server_url(&options.server)?.to_string();
        validate_hermes_provider(&options.hermes_provider)?;
        if previous.as_ref().is_some_and(|old| {
            old.server != server
                || old.token != token
                || old.bucket_seconds != options.bucket_seconds
        }) {
            return Err(Error::Invalid(
                "run uninstall before changing server, token, or bucket width",
            ));
        }
        let device = DeviceMeta {
            device_id: previous
                .as_ref()
                .map(|old| old.device.device_id.clone())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            device_name: options
                .device_name
                .or_else(|| previous.as_ref().map(|old| old.device.device_name.clone()))
                .unwrap_or_else(|| format!("{} collector", env::consts::OS)),
            os: self.os,
            agent_version: env!("CARGO_PKG_VERSION").into(),
            is_quota_probe: options.probe,
        };
        let quota = if !options.probe {
            None
        } else if let Some(path) = options.external_quota {
            Some(QuotaConfig::External {
                path: std::path::absolute(path)?,
                max_age: options.quota_max_age,
            })
        } else {
            Some(QuotaConfig::Agy(agy_command(options.agy_command)?))
        };
        let was_scheduled = previous.as_ref().is_some_and(|old| old.scheduled);
        let was_probe = previous.as_ref().is_some_and(|old| old.quota.is_some());
        let config = Config {
            auto_update: previous.as_ref().is_none_or(|old| old.auto_update),
            server,
            token: token.to_owned(),
            device,
            bucket_seconds: options.bucket_seconds,
            hermes_pilot: options.hermes_pilot,
            hermes_provider: options.hermes_provider,
            hermes_home: env_path("HERMES_HOME")
                .map(std::path::absolute)
                .transpose()?
                .or_else(|| {
                    previous
                        .as_ref()
                        .and_then(|config| config.hermes_home.clone())
                }),
            gemini_dir: env_path("ANTIGRAVITY_GEMINI_DIR")
                .map(std::path::absolute)
                .transpose()?
                .or_else(|| {
                    previous
                        .as_ref()
                        .and_then(|config| config.gemini_dir.clone())
                }),
            magpie_usage: previous
                .as_ref()
                .and_then(|config| config.magpie_usage.clone()),
            t3_home: previous.as_ref().and_then(|config| config.t3_home.clone()),
            magpie_accounts: previous.map_or_else(Vec::new, |config| config.magpie_accounts),
            scheduled: options.schedule || was_scheduled,
            quota,
            quota_max_age: None,
        };
        let http = Ingest::new(&config)?;
        let policy = http
            .usage(&config.device, Vec::new())?
            .map(clamp_sync_policy);
        self.update_config_schedule(
            was_scheduled,
            was_probe,
            &config,
            policy.as_ref(),
            options.schedule,
        )?;
        save(&self.dir.join(CONFIG), &config)?;
        if let Some(policy) = policy {
            let mut state = self.load_state()?;
            state.sync_policy = Some(policy);
            save(&self.dir.join(STATE), &state)?;
        }
        println!("Registered device {}", config.device.device_id);
        Ok(())
    }

    pub fn config_show(&self) -> Result<()> {
        let mut config = self.load_config()?;
        config.token = "***".into();
        println!("{}", serde_json::to_string_pretty(&config)?);
        Ok(())
    }

    pub fn config_set(&self, options: SetConfig) -> Result<()> {
        let _lock = self.lock()?;
        let mut config = self.load_config()?;
        let was_probe = config.quota.is_some();
        if let Some(url) = &options.server {
            config.server = server_url(url)?.to_string();
        }
        if let Some(token) = &options.token {
            let token = token.trim();
            if token.is_empty() {
                return Err(Error::Invalid("ingest token must not be empty"));
            }
            config.token = token.to_owned();
        }
        config.set_quota(&options)?;
        if let Some(enabled) = options.auto_update {
            config.auto_update = enabled;
        }
        if let Some(device_name) = options.device_name {
            config.device.device_name = device_name;
        }
        if let Some(bucket_seconds) = options.bucket_seconds {
            config.bucket_seconds = bucket_seconds;
        }
        if let Some(enabled) = options.hermes_pilot {
            config.hermes_pilot = enabled;
        }
        if let Some(providers) = options.hermes_provider {
            validate_hermes_provider(&providers)?;
            config.hermes_provider = providers;
        }
        if let Some(path) = options.magpie_usage {
            config.magpie_usage = (!path.is_empty())
                .then(|| std::path::absolute(path))
                .transpose()?;
        }
        if let Some(path) = options.t3_home {
            config.t3_home = (!path.is_empty())
                .then(|| std::path::absolute(path))
                .transpose()?;
        }
        if let Some(accounts) = options.magpie_accounts {
            config.magpie_accounts = accounts
                .split(',')
                .map(str::trim)
                .filter(|account| !account.is_empty())
                .map(str::to_ascii_lowercase)
                .collect();
        }
        let was_scheduled = config.scheduled;
        config.scheduled = options.schedule.unwrap_or(was_scheduled);
        self.update_config_schedule(
            was_scheduled,
            was_probe,
            &config,
            None,
            options.schedule == Some(true),
        )?;
        save(&self.dir.join(CONFIG), &config)?;
        println!("Configuration updated");
        Ok(())
    }

    pub fn configured_server(&self) -> Result<String> {
        Ok(self.load_config()?.server)
    }

    fn load_config(&self) -> Result<Config> {
        read_optional(&self.dir.join(CONFIG))?.ok_or(Error::Invalid("run agy-agent init first"))
    }

    fn load_state(&self) -> Result<State> {
        Ok(read_optional(&self.dir.join(STATE))?.unwrap_or_default())
    }

    fn update_config_schedule(
        &self,
        was_scheduled: bool,
        was_probe: bool,
        config: &Config,
        new_policy: Option<&SyncPolicy>,
        schedule_requested: bool,
    ) -> Result<()> {
        let probe = config.quota.is_some();
        // An explicit request can replace a legacy Windows task after an upgrade.
        let refresh = self.os == OsKind::Windows && schedule_requested;
        if config.scheduled
            && (refresh || !was_scheduled || probe != was_probe || new_policy.is_some())
        {
            let state = self.load_state()?;
            let previous = state.effective_sync_policy();
            let interval = wake_interval_minutes(new_policy.unwrap_or(previous), probe);
            if refresh || !was_scheduled || interval != wake_interval_minutes(previous, was_probe) {
                self.install_schedule(interval)?;
            }
        } else if !config.scheduled && was_scheduled {
            scheduler::uninstall(self.os, &self.home)?;
        }
        Ok(())
    }

    fn install_schedule(&self, interval_minutes: u32) -> Result<()> {
        scheduler::install_with_interval(
            self.os,
            &self.home,
            &env::current_exe()?,
            &self.dir,
            interval_minutes,
        )
    }

    #[cfg(target_os = "macos")]
    pub fn launchd_sync_worker(&self) -> Result<Option<std::process::ExitStatus>> {
        use std::{os::unix::process::CommandExt, process::Command};

        const WORKER: &str = "AGY_AGENT_LAUNCHD_SYNC_WORKER";
        if env::var_os(WORKER).is_some() || !self.load_config()?.scheduled {
            return Ok(None);
        }
        // bootout terminates the launchd job and its process group. A worker in
        // its own group can finish bootstrap and persist the policy afterward.
        let status = Command::new(env::current_exe()?)
            .arg("--config-dir")
            .arg(&self.dir)
            .arg("sync")
            .env(WORKER, "1")
            .process_group(0)
            .status()?;
        Ok(Some(status))
    }

    pub fn sync(&self, dry_run: bool) -> Result<()> {
        let _lock = if dry_run { None } else { Some(self.lock()?) };
        #[cfg(windows)]
        if !dry_run {
            update::cleanup_old_executable();
        }
        let mut config = self.load_config()?;
        config.device.agent_version = env!("CARGO_PKG_VERSION").into();
        let mut state = self.load_state()?;
        let mut buckets = Vec::new();
        for source in self.sources(Some(&config), &state)? {
            buckets.extend(source.scan(&mut state.sources, config.bucket_seconds)?);
        }
        let can_upload = |bucket: &UsageBucketInput| {
            config.hermes_pilot || bucket.source != HermesParser::SOURCE
        };
        // Preserve pilot history and retries while collection is disabled.
        buckets.extend(
            state
                .buckets
                .iter()
                .filter(|bucket| !can_upload(bucket))
                .cloned(),
        );
        state.queue(buckets);
        let pending = state
            .pending
            .iter()
            .filter(|bucket| can_upload(bucket))
            .cloned()
            .collect();
        let request = usage_request(&config.device, pending);
        request.validate()?;
        let state_path = self.dir.join(STATE);
        if dry_run {
            println!("{}", serde_json::to_string_pretty(&request)?);
            return Ok(());
        }
        save(&state_path, &state)?;
        let http = Ingest::new(&config)?;
        // Send an empty heartbeat or upload historical usage within the server's body limit.
        let batches = request
            .buckets
            .chunks(500)
            .chain(request.buckets.is_empty().then_some(&[][..]));
        let mut sync_policy = None;
        for batch in batches {
            sync_policy = http.usage(&config.device, batch.to_vec())?.or(sync_policy);
        }
        state.pending.retain(|bucket| !can_upload(bucket));
        // A cached schedule must never authorize a download from a legacy server.
        let target = sync_policy
            .as_ref()
            .filter(|policy| config.auto_update && policy.auto_update)
            .and_then(|policy| policy.agent_version.clone());
        if let Some(policy) = sync_policy.map(clamp_sync_policy) {
            let probe = config.quota.is_some();
            let interval = wake_interval_minutes(&policy, probe);
            if config.scheduled
                && interval != wake_interval_minutes(state.effective_sync_policy(), probe)
            {
                self.install_schedule(interval)?;
            }
            state.sync_policy = Some(policy);
        }
        state.last_usage_sync = Some(Utc::now().timestamp());
        save(&state_path, &state)?;
        if let Some(quota) = &config.quota {
            sync_quota(&state_path, &mut state, &config.device, &http, quota)?;
        }
        if let Some(version) = target {
            if let Err(err) = state.try_update(&state_path, &http, &version) {
                eprintln!(
                    "warning: auto-update to {version} failed: {}",
                    err.to_string().replace(['\n', '\r'], " ")
                );
            }
        }
        println!("Sync complete");
        Ok(())
    }

    pub fn status(&self) -> Result<()> {
        let config: Option<Config> = read_optional(&self.dir.join(CONFIG))?;
        let state = self.load_state()?;
        if let Some(config) = &config {
            println!("auto_update: {}", config.auto_update);
            println!(
                "Device {} (scheduled: {})",
                config.device.device_id, config.scheduled
            );
        } else {
            println!("Collector is not configured");
        }
        println!("hermes (family agy): skipped (placeholder)");
        let pilot_status = if config.as_ref().is_some_and(|config| config.hermes_pilot) {
            "enabled"
        } else {
            "disabled"
        };
        println!(
            "{} (independent oauth): {pilot_status}",
            HermesParser::SOURCE
        );
        for source in self.sources(config.as_ref(), &state)? {
            let paths = source.paths();
            println!("{}: {} detected", source.name(), paths.len());
            for path in paths {
                println!("  {}", path.display());
            }
            if let Some(messages) = state.sources.diagnostics().get(source.name()) {
                for message in messages {
                    println!("  {message}");
                }
            }
        }
        let policy = state.effective_sync_policy();
        println!("usage_interval_minutes: {}", policy.usage_interval_minutes);
        println!("quota_interval_minutes: {}", policy.quota_interval_minutes);
        println!(
            "google_email: {}",
            policy.google_email.as_deref().unwrap_or("none")
        );
        if policy.usage_interval_minutes != policy.quota_interval_minutes
            && config
                .as_ref()
                .is_some_and(|config| config.scheduled && config.quota.is_some())
        {
            println!(
                "wake_interval_minutes: {}",
                wake_interval_minutes(policy, true)
            );
        }
        println!("Last usage sync: {}", display_time(state.last_usage_sync));
        println!("Last quota sync: {}", display_time(state.last_quota_sync));
        println!("Pending usage buckets: {}", state.pending.len());
        if let Some(error) = state.quota_error {
            println!("Quota probe: {error}");
        }
        Ok(())
    }

    pub fn uninstall(&self) -> Result<()> {
        if !self.dir.is_dir() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let config: Option<Config> = read_optional(&self.dir.join(CONFIG))?;
        if config.is_some_and(|config| config.scheduled) {
            scheduler::uninstall(self.os, &self.home)?;
        }
        scheduler::remove_file(&self.dir.join(STATE))?;
        scheduler::remove_file(&self.dir.join(CONFIG))?;
        println!("Collector configuration removed");
        Ok(())
    }

    fn create_directory(&self) -> Result<()> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&self.dir)?;
        Ok(())
    }

    fn lock(&self) -> Result<File> {
        if !self.dir.exists() {
            return Err(Error::Invalid("run agy-agent init first"));
        }
        let mut options = File::options();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(self.dir.join(".lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(lock),
            Err(TryLockError::WouldBlock) => {
                Err(Error::Invalid("another agent command is running"))
            }
            Err(TryLockError::Error(err)) => Err(err.into()),
        }
    }

    fn sources(
        &self,
        config: Option<&Config>,
        state: &State,
    ) -> Result<Vec<Box<dyn SourceParser>>> {
        let gemini = env_path("ANTIGRAVITY_GEMINI_DIR")
            .or_else(|| config.and_then(|config| config.gemini_dir.clone()))
            .unwrap_or_else(|| self.home.join(".gemini"));
        let [cli, gui] = AgyParser::discover(&gemini);
        let candidates = if let Some(path) = config.and_then(|config| config.magpie_usage.clone()) {
            vec![path]
        } else {
            env_path("XDG_CONFIG_HOME")
                .into_iter()
                .chain([self.home.join(".config")])
                .chain(env_path("APPDATA").filter(|_| self.os == OsKind::Windows))
                .map(|base| base.join("magpie/usage.jsonl"))
                .collect()
        };
        let magpie = MagpieParser::new(
            candidates,
            config.map_or(&[], |config| config.magpie_accounts.as_slice()),
            state.effective_sync_policy().google_email.as_deref(),
        );
        let t3_home = config
            .and_then(|config| config.t3_home.clone())
            .or_else(|| env_path("T3CODE_HOME"))
            .unwrap_or_else(|| self.home.join(".t3"));
        let mut sources: Vec<Box<dyn SourceParser>> = vec![
            Box::new(cli),
            Box::new(gui),
            Box::new(magpie),
            Box::new(T3CodeParser::new(&t3_home)),
        ];
        // TODO: Add Hermes collection for the agy family pool when its mechanism is known.
        let Some(config) = config.filter(|config| config.hermes_pilot) else {
            return Ok(sources);
        };
        let hermes_home = if self.os == OsKind::Windows {
            env_path("LOCALAPPDATA")
                .map(|base| base.join("hermes"))
                .unwrap_or_else(|| self.home.join("AppData/Local/hermes"))
        } else {
            self.home.join(".hermes")
        };
        let hermes_override = env_path("HERMES_HOME").or_else(|| config.hermes_home.clone());
        sources.push(Box::new(HermesParser::discover(
            &hermes_home,
            hermes_override.as_deref(),
            config.hermes_provider.clone(),
        )?));
        Ok(sources)
    }
}

impl Config {
    fn set_quota(&mut self, options: &SetConfig) -> Result<()> {
        let changes_probe = options.probe.is_some()
            || options.agy_command.is_some()
            || options.external_quota.is_some();
        if !changes_probe && options.quota_max_age.is_none() {
            return Ok(());
        }
        if options.probe == Some(false)
            && (options.agy_command.is_some() || options.external_quota.is_some())
        {
            return Err(Error::Invalid(
                "--agy-command and --external-quota cannot be combined with --probe false",
            ));
        }
        let current_max_age = match &self.quota {
            Some(QuotaConfig::External { max_age, .. }) => Some(*max_age),
            _ => self.quota_max_age,
        };
        let max_age = options.quota_max_age.or(current_max_age);
        if let Some(path) = &options.external_quota {
            self.quota = Some(QuotaConfig::External {
                path: std::path::absolute(path)?,
                max_age: max_age.unwrap_or(DEFAULT_QUOTA_MAX_AGE),
            });
        } else if let Some(command) = &options.agy_command {
            self.quota = Some(QuotaConfig::Agy(agy_command(Some(command.clone()))?));
        } else {
            match options.probe {
                Some(false) => self.quota = None,
                Some(true) if !matches!(self.quota, Some(QuotaConfig::Agy(_))) => {
                    self.quota = Some(QuotaConfig::Agy(agy_command(None)?));
                }
                _ => {}
            }
        }
        if let Some(QuotaConfig::External {
            max_age: current, ..
        }) = &mut self.quota
        {
            *current = max_age.unwrap_or(DEFAULT_QUOTA_MAX_AGE);
            self.quota_max_age = None;
        } else {
            self.quota_max_age = max_age;
        }
        if changes_probe {
            self.device.is_quota_probe = self.quota.is_some();
        }
        Ok(())
    }
}

impl State {
    fn try_update(&mut self, path: &Path, http: &Ingest, version: &str) -> Result<()> {
        if !update::is_newer_version(version, env!("CARGO_PKG_VERSION")) {
            return Ok(());
        }
        if !update::allows_auto_update_server(&http.server) {
            return Err(Error::Invalid("automatic update requires an HTTPS server"));
        }
        let now = Utc::now().timestamp();
        if self.last_update_target_version.as_deref() == Some(version)
            && self
                .last_update_attempt_at
                .is_some_and(|last| now.saturating_sub(last) < 3600)
        {
            return Ok(());
        }
        self.last_update_attempt_at = Some(now);
        self.last_update_target_version = Some(version.to_owned());
        save(path, self)?;
        let target = fs::canonicalize(env::current_exe()?)?;
        update::install(&http.client, &http.server, &target, Some(version))
    }

    fn effective_sync_policy(&self) -> &SyncPolicy {
        static DEFAULT: SyncPolicy = SyncPolicy {
            usage_interval_minutes: DEFAULT_SYNC_INTERVAL_MINUTES,
            quota_interval_minutes: DEFAULT_SYNC_INTERVAL_MINUTES,
            google_email: None,
            agent_version: None,
            auto_update: false,
        };
        self.sync_policy.as_ref().unwrap_or(&DEFAULT)
    }

    fn queue(&mut self, current: Vec<UsageBucketInput>) {
        // Older collectors used `hermes` for OAuth usage. Drop queued writes with that label.
        self.pending.retain(|bucket| bucket.source != "hermes");
        self.buckets.retain(|bucket| bucket.source != "hermes");
        let mut pending: BTreeMap<_, _> = std::mem::take(&mut self.pending)
            .into_iter()
            .map(|bucket| (bucket_key(&bucket), bucket))
            .collect();
        let mut previous: BTreeMap<_, _> = std::mem::take(&mut self.buckets)
            .into_iter()
            .map(|bucket| (bucket_key(&bucket), bucket))
            .collect();
        for bucket in &current {
            let key = bucket_key(bucket);
            if previous.remove(&key).as_ref() != Some(bucket) {
                pending.insert(key, bucket.clone());
            }
        }
        for (key, bucket) in previous {
            pending.insert(
                key,
                UsageBucketInput {
                    input_tokens: 0,
                    cached_tokens: 0,
                    output_tokens: 0,
                    thinking_tokens: 0,
                    request_count: 0,
                    est_cost_usd: None,
                    ..bucket
                },
            );
        }
        self.buckets = current;
        self.pending = pending.into_values().collect();
    }
}

fn bucket_key(bucket: &UsageBucketInput) -> (String, String, i64) {
    (
        bucket.source.clone(),
        bucket.model.clone(),
        bucket.bucket_start,
    )
}

fn clamp_sync_policy(policy: SyncPolicy) -> SyncPolicy {
    let clamp = |minutes: u32| minutes.clamp(MIN_SYNC_INTERVAL_MINUTES, MAX_SYNC_INTERVAL_MINUTES);
    SyncPolicy {
        usage_interval_minutes: clamp(policy.usage_interval_minutes),
        quota_interval_minutes: clamp(policy.quota_interval_minutes),
        ..policy
    }
}

fn wake_interval_minutes(policy: &SyncPolicy, probe: bool) -> u32 {
    if probe {
        policy
            .usage_interval_minutes
            .min(policy.quota_interval_minutes)
    } else {
        policy.usage_interval_minutes
    }
}

fn sync_quota(
    path: &Path,
    state: &mut State,
    device: &DeviceMeta,
    http: &Ingest,
    quota: &QuotaConfig,
) -> Result<()> {
    let now = Utc::now().timestamp();
    let cooldown = i64::from(state.effective_sync_policy().quota_interval_minutes) * 60;
    if state.pending_quota.is_none()
        && state
            .last_quota_attempt
            .is_none_or(|attempt| now.saturating_sub(attempt) >= cooldown)
    {
        state.last_quota_attempt = Some(now);
        let provider: Box<dyn QuotaProvider> = match quota {
            QuotaConfig::Agy(command) => Box::new(AgyCliQuotaProvider {
                command: command.clone(),
            }),
            QuotaConfig::External { path, max_age } => Box::new(ExternalFileQuotaProvider {
                path: path.clone(),
                max_age_seconds: *max_age,
            }),
        };
        match provider.collect(now) {
            Ok(observation) if !observation.pools.is_empty() => {
                let request = IngestQuotaRequest {
                    protocol_version: PROTOCOL_VERSION,
                    device: device.clone(),
                    captured_at: observation.captured_at,
                    pools: observation.pools,
                };
                request.validate()?;
                if state
                    .last_quota_sync
                    .is_none_or(|captured| request.captured_at > captured)
                {
                    state.pending_quota = Some(request);
                }
                state.quota_error = None;
            }
            Ok(_) => {
                state.quota_error = Some("no quota windows were available".into());
            }
            Err(err) => {
                state.quota_error = Some(err.to_string());
                save(path, state)?;
                return Err(err);
            }
        }
        save(path, state)?;
    }
    if let Some(request) = &state.pending_quota {
        http.quota(request)?;
        state.last_quota_sync = Some(request.captured_at);
        state.pending_quota = None;
        save(path, state)?;
    }
    Ok(())
}

struct Ingest<'a> {
    client: Client,
    server: Url,
    token: &'a str,
}

impl<'a> Ingest<'a> {
    fn new(config: &'a Config) -> Result<Self> {
        Ok(Self {
            client: http_client()?,
            server: server_url(&config.server)?,
            token: &config.token,
        })
    }

    fn usage(
        &self,
        device: &DeviceMeta,
        buckets: Vec<UsageBucketInput>,
    ) -> Result<Option<SyncPolicy>> {
        let request = usage_request(device, buckets);
        request.validate()?;
        let reply: IngestUsageResponse = self.post(USAGE_ENDPOINT, &request)?;
        if reply.accepted_buckets != request.buckets.len() {
            return Err(Error::Invalid(
                "server did not acknowledge all usage buckets",
            ));
        }
        Ok(reply.sync_policy)
    }

    fn quota(&self, request: &IngestQuotaRequest) -> Result<()> {
        request.validate()?;
        let reply: IngestQuotaResponse = self.post(QUOTA_ENDPOINT, request)?;
        if reply.accepted_pools != request.pools.len() {
            return Err(Error::Invalid("server did not acknowledge all quota pools"));
        }
        Ok(())
    }

    fn post<T: DeserializeOwned>(&self, endpoint: &str, body: &impl Serialize) -> Result<T> {
        let url = self
            .server
            .join(endpoint)
            .map_err(|_| Error::Invalid("invalid ingest URL"))?;
        let response = self
            .client
            .post(url)
            .bearer_auth(self.token)
            .json(body)
            .send()?;
        Ok(require_success(response)?.json()?)
    }
}

pub(crate) fn http_client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

pub(crate) fn require_success(response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let detail = response
        .json::<ErrorResponse>()
        .ok()
        .filter(|body| !body.error.trim().is_empty())
        .map_or_else(String::new, |body| format!(": {}", body.error));
    Err(Error::HttpStatus { status, detail })
}

fn usage_request(device: &DeviceMeta, buckets: Vec<UsageBucketInput>) -> IngestUsageRequest {
    IngestUsageRequest {
        protocol_version: PROTOCOL_VERSION,
        device: device.clone(),
        buckets,
    }
}

pub(crate) fn server_url(url: &str) -> Result<Url> {
    let mut url =
        Url::parse(url).map_err(|_| Error::Invalid("server must be a valid HTTP(S) URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Invalid(
            "server must be an HTTP(S) base URL without credentials, query, or fragment",
        ));
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|_| Error::Invalid("invalid server base path"))?
            .push("");
    }
    Ok(url)
}

fn display_time(timestamp: Option<i64>) -> String {
    timestamp
        .and_then(|time| chrono::DateTime::from_timestamp(time, 0))
        .map_or_else(|| "never".into(), |time| time.to_rfc3339())
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn validate_hermes_provider(providers: &[String]) -> Result<()> {
    if providers.iter().any(|provider| provider.trim().is_empty()) {
        return Err(Error::Invalid(
            "Hermes provider allowlist contains a blank entry",
        ));
    }
    Ok(())
}

fn agy_command(command: Option<PathBuf>) -> Result<PathBuf> {
    resolve_command(
        command.unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "agy.exe" } else { "agy" })),
    )
}

fn resolve_command(command: PathBuf) -> Result<PathBuf> {
    if command.is_absolute() || command.components().count() > 1 {
        return Ok(std::path::absolute(command)?);
    }
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            let candidate = dir.join(&command);
            if candidate.is_file() {
                return Ok(std::path::absolute(candidate)?);
            }
        }
    }
    Ok(command)
}

fn read_optional<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match File::open(path) {
        Ok(file) => Ok(Some(serde_json::from_reader(std::io::BufReader::new(
            file,
        ))?)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let directory = path.parent().expect("state files have a directory");
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, value)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|err| err.error)?;
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Ok(())
}
