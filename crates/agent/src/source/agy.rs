mod sqlite;

use super::{entries, validate_width, Buckets, Counts, SourceParser, SourceState};
use crate::{wal_copy::FileStamp, Result};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub struct AgyParser {
    source: &'static str,
    roots: Vec<PathBuf>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct AgyState {
    roots: BTreeMap<String, BTreeMap<String, Session>>,
}

type Steps = BTreeMap<i64, Step>;

#[derive(Default, Serialize, Deserialize)]
struct Session {
    sqlite: Steps,
    sqlite_stamp: Option<(FileStamp, Option<FileStamp>)>,
    transcript: Option<LogCursor>,
    using_sqlite: bool,
}

#[derive(Serialize, Deserialize)]
struct LogCursor {
    path: PathBuf,
    stamp: FileStamp,
    offset: u64,
    anchor: u64,
    steps: Steps,
}

#[derive(Serialize, Deserialize)]
struct Step {
    model: String,
    timestamp: i64,
    has_thinking: bool,
    counts: Counts,
}

impl AgyParser {
    pub fn new(source: &'static str, roots: Vec<PathBuf>) -> Self {
        Self { source, roots }
    }

    pub fn discover(gemini: &Path) -> [Self; 2] {
        [
            Self::new("agy-cli", vec![gemini.join("antigravity-cli")]),
            Self::new(
                "agy-gui",
                ["antigravity", "antigravity-ide", "antigravity-idea"]
                    .map(|root| gemini.join(root))
                    .into(),
            ),
        ]
    }
}

impl SourceParser for AgyParser {
    fn name(&self) -> &'static str {
        self.source
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.roots
            .iter()
            .filter(|path| path.is_dir())
            .filter_map(|root| fs::canonicalize(root).ok())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn scan(&self, state: &mut SourceState, width: i64) -> Result<Vec<protocol::UsageBucketInput>> {
        validate_width(width)?;
        let agy = state.agy.entry(self.source.into()).or_default();
        let mut warnings = Vec::new();
        for root in self.paths() {
            let sessions = agy
                .roots
                .entry(root.to_string_lossy().into_owned())
                .or_default();
            let mut discovered = BTreeMap::<String, (Option<PathBuf>, Option<PathBuf>)>::new();
            for entry in entries(&root.join("conversations"))? {
                if entry
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("db"))
                {
                    if let Some(id) = entry.file_stem().and_then(|id| id.to_str()) {
                        let id = id.to_ascii_lowercase();
                        discovered.entry(id).or_default().0 = Some(entry);
                    }
                }
            }
            for entry in entries(&root.join("brain"))? {
                let Some(id) = entry.file_name().and_then(|id| id.to_str()) else {
                    continue;
                };
                let dir = entry.join(".system_generated/logs");
                if dir.is_dir() {
                    discovered.entry(id.to_ascii_lowercase()).or_default().1 = Some(dir);
                }
            }
            for (id, (db, logs)) in discovered {
                let session = sessions.entry(id.clone()).or_default();
                session.using_sqlite = false;
                if let Some(db) = db {
                    match sqlite::scan(&db, &id, session.sqlite_stamp) {
                        Ok(sqlite::Scan::Unchanged) => {
                            session.using_sqlite = !session.sqlite.is_empty()
                        }
                        Ok(sqlite::Scan::Read(stamp, steps)) => {
                            if !steps.is_empty() {
                                session.sqlite = steps;
                                session.using_sqlite = true;
                                session.sqlite_stamp = Some(stamp);
                            }
                        }
                        Err(err) => warnings.push(format!("{}: {err}", db.display())),
                    }
                }
                if !session.using_sqlite {
                    if let Some(dir) = logs {
                        for file in ["transcript.jsonl", "transcript_full.jsonl"] {
                            let path = dir.join(file);
                            if !path.is_file() {
                                continue;
                            }
                            match read_log(&path, &mut session.transcript) {
                                Ok(()) => break,
                                Err(err) => warnings.push(format!("{}: {err}", path.display())),
                            }
                        }
                    }
                }
            }
        }
        let mut unique = BTreeMap::<(&str, i64), (u8, &Step)>::new();
        for sessions in agy.roots.values() {
            for (id, session) in sessions {
                let current = session.using_sqlite;
                let actual = session
                    .sqlite
                    .iter()
                    .map(|(&index, step)| (index, if current { 3 } else { 1 }, step));
                let transcript = session
                    .transcript
                    .iter()
                    .filter(|_| !current)
                    .flat_map(|cursor| cursor.steps.iter().map(|(&index, step)| (index, 2, step)));
                for (index, rank, step) in actual.chain(transcript) {
                    let picked = unique.entry((id, index)).or_insert((rank, step));
                    if rank > picked.0 {
                        *picked = (rank, step);
                    }
                }
            }
        }
        let mut missing_thinking = 0;
        let mut buckets = Buckets::default();
        for (_, step) in unique.into_values() {
            if !step.has_thinking {
                missing_thinking += 1;
            }
            buckets.add(&step.model, step.timestamp, width, step.counts)?;
        }
        if missing_thinking > 0 {
            warnings.push(format!(
                "{missing_thinking} steps lack thinking token counts"
            ));
        }
        state.diagnostics.insert(self.source.into(), warnings);
        Ok(buckets.for_source(self.source))
    }
}

fn anchor(file: &mut File, offset: u64) -> std::io::Result<u64> {
    let len = offset.min(256);
    file.seek(SeekFrom::Start(offset - len))?;
    let mut bytes = vec![0; len as usize];
    file.read_exact(&mut bytes)?;
    let mut hash = DefaultHasher::new();
    bytes.hash(&mut hash);
    Ok(hash.finish())
}

fn read_log(path: &Path, cursor: &mut Option<LogCursor>) -> Result<()> {
    let mut file = File::open(path)?;
    let stamp = FileStamp::from_metadata(&file.metadata()?)?;
    if cursor
        .as_ref()
        .is_some_and(|old| old.path == path && old.stamp == stamp)
    {
        return Ok(());
    }
    let resumes = match cursor.as_ref() {
        Some(old)
            if old.path == path
                && old.stamp.identity == stamp.identity
                && stamp.len > old.stamp.len =>
        {
            anchor(&mut file, old.offset)? == old.anchor
        }
        _ => false,
    };
    let start = cursor
        .as_ref()
        .filter(|_| resumes)
        .map_or(0, |old| old.offset);
    file.seek(SeekFrom::Start(start))?;
    // Limit each scan to the length observed at open, so a growing writer cannot delay sync.
    let mut reader = BufReader::new((&mut file).take(stamp.len - start));
    let mut offset = start;
    let mut update = Steps::new();
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? > 0 {
        if line.last() != Some(&b'\n') {
            break;
        }
        offset += line.len() as u64;
        if let Ok(raw) = serde_json::from_slice::<TranscriptStep>(&line) {
            if let Some(step) = raw.into_step() {
                update.insert(step.0, step.1);
            }
        }
        line.clear();
    }
    let anchor = anchor(&mut file, offset)?;
    let end_stamp = FileStamp::from_metadata(&file.metadata()?)?;
    if end_stamp != stamp && end_stamp.len <= stamp.len {
        return Err(crate::Error::Invalid("transcript changed while reading"));
    }
    if resumes {
        let mut steps = std::mem::take(&mut cursor.as_mut().expect("resume cursor exists").steps);
        steps.append(&mut update);
        update = steps;
    }
    *cursor = Some(LogCursor {
        path: path.into(),
        offset,
        stamp,
        anchor,
        steps: update,
    });
    Ok(())
}

#[derive(Deserialize)]
struct TranscriptStep {
    #[serde(rename = "type", alias = "step_type")]
    kind: String,
    step_index: i64,
    #[serde(alias = "createdAt")]
    created_at: String,
    model: Option<String>,
    generator_model: Option<String>,
    response_model: Option<String>,
    input_tokens: Option<i64>,
    cache_read_tokens: Option<i64>,
    output_tokens: Option<i64>,
    thinking_tokens: Option<i64>,
    status: Option<TranscriptStatus>,
    billing_provider: Option<String>,
}

fn planner(name: &str) -> bool {
    matches!(
        name,
        "PLANNER_RESPONSE" | "CORTEX_STEP_TYPE_PLANNER_RESPONSE"
    )
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TranscriptStatus {
    Name(String),
    Enum(i64),
}

impl TranscriptStatus {
    fn is_active(self) -> bool {
        match self {
            Self::Name(name) => matches!(
                name.trim()
                    .to_ascii_uppercase()
                    .trim_start_matches("CORTEX_STEP_STATUS_"),
                "PENDING" | "RUNNING" | "GENERATING" | "WAITING" | "QUEUED"
            ),
            Self::Enum(status) => matches!(status, 1 | 2 | 8 | 9 | 11),
        }
    }
}

impl TranscriptStep {
    fn into_step(self) -> Option<(i64, Step)> {
        if !planner(&self.kind)
            || self.step_index < 0
            || self
                .billing_provider
                .is_some_and(|provider| provider != "google-ai-ultra")
            || self.status.is_some_and(TranscriptStatus::is_active)
        {
            return None;
        }
        let counts = Counts {
            input: self.input_tokens.unwrap_or(0),
            cached: self.cache_read_tokens.unwrap_or(0),
            output: self.output_tokens.unwrap_or(0),
            thinking: self.thinking_tokens.unwrap_or(0),
            requests: 1,
            cost: None,
        };
        if !counts.valid()
            || [
                self.input_tokens,
                self.cache_read_tokens,
                self.output_tokens,
                self.thinking_tokens,
            ]
            .iter()
            .all(Option::is_none)
        {
            return None;
        }
        let timestamp = DateTime::parse_from_rfc3339(&self.created_at)
            .ok()?
            .timestamp();
        let model = [self.model, self.generator_model, self.response_model]
            .into_iter()
            .flatten()
            .find(|model| !model.trim().is_empty())
            .unwrap_or_else(|| "unknown".into());
        Some((
            self.step_index,
            Step {
                model,
                timestamp,
                has_thinking: self.thinking_tokens.is_some(),
                counts,
            },
        ))
    }
}
