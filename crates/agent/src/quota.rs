use crate::{Error, Result};
use chrono::DateTime;
use protocol::QuotaPoolSnapshot;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const MAX_OUTPUT_BYTES: u64 = 1024 * 1024;

pub struct QuotaObservation {
    pub captured_at: i64,
    pub pools: Vec<QuotaPoolSnapshot>,
}

pub trait QuotaProvider {
    fn collect(&self, now: i64) -> Result<QuotaObservation>;
}

pub struct AgyCliQuotaProvider {
    pub command: PathBuf,
}

impl AgyCliQuotaProvider {
    pub fn parse(json: &str) -> Result<Vec<QuotaPoolSnapshot>> {
        let payload: Value = serde_json::from_str(json)?;
        let groups = ["/command/data/groups", "/data/groups", "/groups"]
            .into_iter()
            .find_map(|path| payload.pointer(path).and_then(Value::as_array))
            .ok_or(Error::Invalid("agy usage response is missing groups"))?;
        let mut pools = BTreeMap::new();
        for group in groups {
            let label = read_text(group, &["displayName", "display_name", "name", "groupName"]);
            let group_id = read_text(group, &["groupId", "group_id", "id"]);
            let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
                continue;
            };
            for bucket in buckets {
                let id = read_text(bucket, &["bucketId", "bucket_id", "id"]).unwrap_or_default();
                let Some(window) =
                    Window::parse(read_text(bucket, &["window"]).unwrap_or_default(), id)
                else {
                    continue;
                };
                if bucket.get("enabled").and_then(Value::as_bool) == Some(false)
                    || bucket.get("disabled").and_then(Value::as_bool) == Some(true)
                {
                    continue;
                }
                let fraction = bucket
                    .get("remainingFraction")
                    .or_else(|| bucket.get("remaining_fraction"))
                    .and_then(Value::as_f64);
                let pct = fraction
                    .filter(|value| (0.0..=1.0).contains(value))
                    .map(|value| value * 100.0);
                let reset = read_text(bucket, &["resetTime", "reset_time"])
                    .and_then(timestamp)
                    .filter(|&time| time != 0);
                if pct.is_none() && reset.is_none() {
                    continue;
                }
                let Some(name) = pool_name(label, group_id, id) else {
                    continue;
                };
                put(&mut pools, name, window, pct, reset);
            }
        }
        Ok(pools.into_values().collect())
    }
}

impl QuotaProvider for AgyCliQuotaProvider {
    fn collect(&self, now: i64) -> Result<QuotaObservation> {
        let dir = tempfile::tempdir()?;
        let command = if self.command.components().count() > 1 && self.command.is_relative() {
            std::fs::canonicalize(&self.command)?
        } else {
            self.command.clone()
        };
        let mut command = Command::new(command);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .args(["usage", "--json"])
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut stdout = child
            .stdout
            .take()
            .expect("stdout is piped")
            .take(MAX_OUTPUT_BYTES + 1);
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().spawn(move || {
            let mut output = Vec::new();
            let _ = sender.send(stdout.read_to_end(&mut output).map(|_| output));
        });
        let result = (|| {
            worker?;
            let deadline = Instant::now() + Duration::from_secs(30);
            let output = receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| Error::Invalid("agy usage output timed out"))??;
            if output.len() as u64 > MAX_OUTPUT_BYTES {
                return Err(Error::Invalid("agy usage output exceeds size limit"));
            }
            loop {
                if let Some(status) = child.try_wait()? {
                    if !status.success() {
                        return Err(Error::Invalid("agy usage failed"));
                    }
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(Error::Invalid("agy usage timed out"));
                }
                thread::sleep(Duration::from_millis(20));
            }
            let text = std::str::from_utf8(&output)
                .map_err(|_| Error::Invalid("agy usage returned invalid UTF-8"))?;
            Ok(QuotaObservation {
                captured_at: now,
                pools: Self::parse(text)?,
            })
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

pub struct ExternalFileQuotaProvider {
    pub path: PathBuf,
    pub max_age_seconds: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExternalFile {
    updated_at: String,
    buckets: BTreeMap<String, ExternalBucket>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExternalBucket {
    remaining_pct: Option<f64>,
    resets_at: Option<String>,
}

impl QuotaProvider for ExternalFileQuotaProvider {
    fn collect(&self, now: i64) -> Result<QuotaObservation> {
        let mut bytes = Vec::new();
        File::open(&self.path)?
            .take(MAX_OUTPUT_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_OUTPUT_BYTES {
            return Err(Error::Invalid("external quota file exceeds size limit"));
        }
        let file: ExternalFile = serde_json::from_slice(&bytes)?;
        let captured_at = timestamp(&file.updated_at)
            .ok_or(Error::Invalid("invalid external quota updatedAt"))?;
        if captured_at > now {
            return Err(Error::Invalid("external quota updatedAt is in the future"));
        }
        if now.saturating_sub(captured_at) > self.max_age_seconds {
            return Err(Error::Invalid("external quota file is stale"));
        }
        let mut pools = BTreeMap::new();
        for (name, prefix) in [("Gemini", "gemini"), ("Claude & GPT", "claude_gpt")] {
            for (suffix, window) in [("5h", Window::FiveHours), ("weekly", Window::Weekly)] {
                let Some(bucket) = file.buckets.get(&format!("{prefix}_{suffix}")) else {
                    continue;
                };
                let reset = match &bucket.resets_at {
                    None => None,
                    Some(value) => match timestamp(value) {
                        Some(time) if time > now => Some(time),
                        _ => continue,
                    },
                };
                let pct = bucket
                    .remaining_pct
                    .filter(|value| (0.0..=100.0).contains(value));
                if pct.is_some() || reset.is_some() {
                    put(&mut pools, name, window, pct, reset);
                }
            }
        }
        Ok(QuotaObservation {
            captured_at,
            pools: pools.into_values().collect(),
        })
    }
}

fn timestamp(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.timestamp())
}

fn read_text<'a>(value: &'a Value, fields: &[&str]) -> Option<&'a str> {
    fields
        .iter()
        .filter_map(|name| value.get(*name).and_then(Value::as_str))
        .map(str::trim)
        .find(|text| !text.is_empty())
}

#[derive(Clone, Copy)]
enum Window {
    FiveHours,
    Weekly,
}

impl Window {
    fn parse(window: &str, id: &str) -> Option<Self> {
        match window.to_ascii_lowercase().as_str() {
            "5h" | "five-hour" | "five_hour" | "five_hours" => return Some(Self::FiveHours),
            "7d" | "weekly" | "week" => return Some(Self::Weekly),
            _ => {}
        }
        let id = id.to_ascii_lowercase();
        if id.ends_with("-5h") || id.ends_with("_5h") {
            Some(Self::FiveHours)
        } else if ["-weekly", "_weekly", "-7d", "_7d"]
            .iter()
            .any(|suffix| id.ends_with(suffix))
        {
            Some(Self::Weekly)
        } else {
            None
        }
    }
}

fn pool_name<'a>(label: Option<&'a str>, group_id: Option<&'a str>, id: &str) -> Option<&'a str> {
    match label
        .or(group_id)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "gemini" => return Some("Gemini"),
        "3p" | "claude_gpt" | "claude-gpt" | "claude & gpt" => return Some("Claude & GPT"),
        "argon" => return Some("Argon"),
        "carbon" => return Some("Carbon"),
        _ => {}
    }
    let id = id.to_ascii_lowercase().replace('_', "-");
    for (prefix, name) in [
        ("gemini-", "Gemini"),
        ("3p-", "Claude & GPT"),
        ("claude-gpt-", "Claude & GPT"),
        ("argon-", "Argon"),
        ("carbon-", "Carbon"),
    ] {
        if id.starts_with(prefix) {
            return Some(name);
        }
    }
    label.or(group_id)
}

fn put(
    pools: &mut BTreeMap<String, QuotaPoolSnapshot>,
    name: &str,
    window: Window,
    pct: Option<f64>,
    reset: Option<i64>,
) {
    let pool = pools
        .entry(name.into())
        .or_insert_with(|| QuotaPoolSnapshot {
            pool_name: name.into(),
            remaining_5h_pct: None,
            reset_5h_at: None,
            remaining_7d_pct: None,
            reset_7d_at: None,
        });
    let (remaining, reset_at) = match window {
        Window::FiveHours => (&mut pool.remaining_5h_pct, &mut pool.reset_5h_at),
        Window::Weekly => (&mut pool.remaining_7d_pct, &mut pool.reset_7d_at),
    };
    *remaining = pct.or(*remaining);
    *reset_at = reset.or(*reset_at);
}
