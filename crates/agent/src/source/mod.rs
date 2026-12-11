mod agy;
mod hermes;
mod magpie;
mod protobuf;
mod t3code;

pub use agy::AgyParser;
pub use hermes::HermesParser;
pub use magpie::MagpieParser;
pub use t3code::T3CodeParser;

use crate::{Error, Result};
use protocol::{bucket_floor, UsageBucketInput};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub trait SourceParser {
    fn name(&self) -> &'static str;
    fn paths(&self) -> Vec<PathBuf>;
    /// Update the local cursor and return the source's complete cumulative buckets.
    fn scan(&self, state: &mut SourceState, width: i64) -> Result<Vec<UsageBucketInput>>;
}

#[derive(Default, Serialize, Deserialize)]
pub struct SourceState {
    hermes: hermes::HermesState,
    agy: BTreeMap<String, agy::AgyState>,
    #[serde(default)]
    magpie: Option<magpie::LogCursor>,
    #[serde(default)]
    t3code: t3code::T3CodeState,
    diagnostics: BTreeMap<String, Vec<String>>,
}

impl SourceState {
    pub fn diagnostics(&self) -> &BTreeMap<String, Vec<String>> {
        &self.diagnostics
    }
}

#[derive(Debug, Default, PartialEq, Clone, Copy, Serialize, Deserialize)]
struct Counts {
    input: i64,
    cached: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    cache_write: i64,
    output: i64,
    thinking: i64,
    requests: i64,
    cost: Option<f64>,
}

fn is_zero(count: &i64) -> bool {
    *count == 0
}

impl Counts {
    fn tokens(self) -> [i64; 6] {
        [
            self.input,
            self.cached,
            self.cache_write,
            self.output,
            self.thinking,
            self.requests,
        ]
    }

    fn valid(self) -> bool {
        self.tokens().iter().all(|count| *count >= 0)
            && self.cost.is_none_or(|cost| cost.is_finite() && cost >= 0.0)
    }

    fn diff(self, previous: Self) -> Option<Self> {
        if self
            .tokens()
            .into_iter()
            .zip(previous.tokens())
            .any(|(now, before)| now < before)
            || matches!((self.cost, previous.cost), (Some(now), Some(before)) if now < before)
        {
            return None;
        }
        Some(Self {
            input: self.input - previous.input,
            cached: self.cached - previous.cached,
            cache_write: self.cache_write - previous.cache_write,
            output: self.output - previous.output,
            thinking: self.thinking - previous.thinking,
            requests: self.requests - previous.requests,
            cost: self.cost.map(|cost| cost - previous.cost.unwrap_or(0.0)),
        })
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Buckets(BTreeMap<i64, BTreeMap<String, Counts>>);

impl Buckets {
    fn add(&mut self, model: &str, timestamp: i64, width: i64, counts: Counts) -> Result<()> {
        let bucket = self
            .0
            .entry(bucket_floor(timestamp, width))
            .or_default()
            .entry(model.to_owned())
            .or_default();
        let sum = |a: i64, b: i64| {
            a.checked_add(b)
                .ok_or(Error::Invalid("usage bucket counter overflow"))
        };
        let cost = match (bucket.cost, counts.cost) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        if cost.is_some_and(|cost| !cost.is_finite()) {
            return Err(Error::Invalid("usage bucket cost overflow"));
        }
        *bucket = Counts {
            input: sum(bucket.input, counts.input)?,
            cached: sum(bucket.cached, counts.cached)?,
            cache_write: sum(bucket.cache_write, counts.cache_write)?,
            output: sum(bucket.output, counts.output)?,
            thinking: sum(bucket.thinking, counts.thinking)?,
            requests: sum(bucket.requests, counts.requests)?,
            cost,
        };
        Ok(())
    }

    fn for_source(&self, source: &str) -> Vec<UsageBucketInput> {
        self.0
            .iter()
            .flat_map(|(&bucket_start, models)| {
                models.iter().map(move |(model, counts)| UsageBucketInput {
                    source: source.into(),
                    model: model.clone(),
                    bucket_start,
                    input_tokens: counts.input,
                    cached_tokens: counts.cached,
                    output_tokens: counts.output,
                    thinking_tokens: counts.thinking,
                    request_count: counts.requests,
                    est_cost_usd: counts.cost,
                })
            })
            .collect()
    }
}

fn log_anchor(file: &mut File, offset: u64) -> std::io::Result<u64> {
    let len = offset.min(256);
    file.seek(SeekFrom::Start(offset - len))?;
    let mut bytes = [0; 256];
    let bytes = &mut bytes[..len as usize];
    file.read_exact(bytes)?;
    let mut hash = DefaultHasher::new();
    bytes.hash(&mut hash);
    Ok(hash.finish())
}

fn validate_width(width: i64) -> Result<()> {
    if [300, 900].contains(&width) {
        Ok(())
    } else {
        Err(Error::Invalid("bucket width must be 300 or 900 seconds"))
    }
}

fn entries(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    match fs::read_dir(path) {
        Ok(entries) => {
            let mut paths = entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<std::io::Result<Vec<_>>>()?;
            paths.sort();
            Ok(paths)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}
