#[cfg(test)]
mod tests;

use super::{log_anchor, validate_width, Buckets, Counts, SourceParser, SourceState};
use crate::{wal_copy::FileStamp, Error, Result};
use chrono::DateTime;
use protocol::UsageBucketInput;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub struct MagpieParser {
    candidates: Vec<PathBuf>,
    filter: AccountFilter,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AccountFilter {
    accounts: BTreeSet<String>,
    email: Option<String>,
}

impl AccountFilter {
    fn accepts(&self, account: &str) -> bool {
        let account = account.trim().to_ascii_lowercase();
        if self.email.as_deref() == Some(account.as_str()) {
            return true;
        }
        if !self.accounts.is_empty() {
            return self.accounts.contains(&account);
        }
        self.email.is_none() || !account.contains('@')
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct LogCursor {
    path: PathBuf,
    stamp: FileStamp,
    offset: u64,
    anchor: u64,
    width: i64,
    filter: AccountFilter,
    buckets: Buckets,
}

impl MagpieParser {
    pub const SOURCE: &str = "magpie";

    pub fn new(
        candidates: Vec<PathBuf>,
        accounts: &[String],
        synced_google_email: Option<&str>,
    ) -> Self {
        let normalize = |account: &str| account.trim().to_ascii_lowercase();
        Self {
            candidates,
            filter: AccountFilter {
                accounts: accounts.iter().map(|account| normalize(account)).collect(),
                email: synced_google_email
                    .map(normalize)
                    .filter(|email| !email.is_empty()),
            },
        }
    }

    fn path(&self) -> Option<&Path> {
        self.candidates
            .iter()
            .find(|path| path.is_file())
            .map(PathBuf::as_path)
    }

    fn read_log(
        &self,
        path: &Path,
        mut file: File,
        state: &mut SourceState,
        width: i64,
    ) -> Result<()> {
        let stamp = FileStamp::from_metadata(&file.metadata()?)?;
        let prior = state.magpie.as_ref().filter(|old| {
            old.path == path
                && old.stamp.identity == stamp.identity
                && old.width == width
                && old.filter == self.filter
        });
        if prior.is_some_and(|old| old.stamp == stamp) {
            return Ok(());
        }
        let resume = match prior {
            Some(old)
                if stamp.len > old.stamp.len
                    && log_anchor(&mut file, old.offset)? == old.anchor =>
            {
                Some(old)
            }
            _ => None,
        };
        let start = resume.map_or(0, |old| old.offset);
        let mut buckets = resume.map_or_else(Buckets::default, |old| old.buckets.clone());
        file.seek(SeekFrom::Start(start))?;
        // Bound the scan to the length at open and only advance past complete lines.
        let mut reader = BufReader::new((&mut file).take(stamp.len - start));
        let mut line = Vec::new();
        let mut offset = start;
        while reader.read_until(b'\n', &mut line)? > 0 && line.last() == Some(&b'\n') {
            offset += line.len() as u64;
            if let Ok(row) = serde_json::from_slice::<UsageRow>(&line) {
                row.add_to(&mut buckets, width, &self.filter)?;
            }
            line.clear();
        }
        let end_anchor = log_anchor(&mut file, offset)?;
        let end_stamp = FileStamp::from_metadata(&file.metadata()?)?;
        if end_stamp != stamp
            && (end_stamp.len <= stamp.len
                || matches!(resume, Some(old) if log_anchor(&mut file, old.offset)? != old.anchor))
        {
            return Err(Error::Invalid("Magpie usage log changed while reading"));
        }
        state.magpie = Some(LogCursor {
            path: path.into(),
            stamp,
            offset,
            anchor: end_anchor,
            width,
            filter: self.filter.clone(),
            buckets,
        });
        Ok(())
    }
}

impl SourceParser for MagpieParser {
    fn name(&self) -> &'static str {
        Self::SOURCE
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.path().map(Path::to_owned).into_iter().collect()
    }

    fn scan(&self, state: &mut SourceState, width: i64) -> Result<Vec<UsageBucketInput>> {
        validate_width(width)?;
        if let Some(path) = self.path() {
            match File::open(path) {
                Ok(file) => {
                    self.read_log(path, file, state, width)?;
                    return Ok(state
                        .magpie
                        .as_ref()
                        .expect("log cursor exists")
                        .buckets
                        .for_source(self.name()));
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
        state.magpie = None;
        Ok(Vec::new())
    }
}

#[derive(Deserialize)]
struct UsageRow {
    t: String,
    provider: String,
    model: String,
    source: Option<String>,
    #[serde(rename = "providerAccount")]
    provider_account: Option<String>,
    #[serde(rename = "in")]
    input: Option<i64>,
    #[serde(rename = "out")]
    output: Option<i64>,
    cache_read: Option<i64>,
    cache_write: Option<i64>,
    reasoning: Option<i64>,
}

impl UsageRow {
    fn add_to(self, buckets: &mut Buckets, width: i64, filter: &AccountFilter) -> Result<()> {
        if !matches!(self.provider.as_str(), "agy-cli" | "agy-tui")
            || self.source.as_deref() == Some("log")
            || self.model.trim().is_empty()
            || !filter.accepts(self.provider_account.as_deref().unwrap_or_default())
        {
            return Ok(());
        }
        let counts = Counts {
            input: self.input.unwrap_or(0),
            cached: self.cache_read.unwrap_or(0),
            cache_write: self.cache_write.unwrap_or(0),
            output: self.output.unwrap_or(0),
            thinking: self.reasoning.unwrap_or(0),
            ..Counts::default()
        };
        if counts == Counts::default() || !counts.valid() {
            return Ok(());
        }
        if let Ok(time) = DateTime::parse_from_rfc3339(&self.t) {
            buckets.add(
                &self.model,
                time.timestamp(),
                width,
                Counts {
                    requests: 1,
                    ..counts
                },
            )?;
        }
        Ok(())
    }
}
