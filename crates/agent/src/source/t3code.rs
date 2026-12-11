use super::{agy::sqlite, entries, validate_width, Buckets, SourceParser, SourceState};
use crate::Result;
use protocol::UsageBucketInput;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, ErrorKind},
    path::{Path, PathBuf},
};

pub struct T3CodeParser {
    providers: PathBuf,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct T3CodeState {
    homes: BTreeMap<PathBuf, BTreeMap<String, BTreeMap<String, sqlite::Cursor>>>,
}

impl T3CodeParser {
    pub fn new(home: &Path) -> Self {
        Self {
            providers: home.join("userdata/providers/antigravity"),
        }
    }

    fn profiles(&self, warnings: &mut Vec<String>) -> Result<Vec<(String, PathBuf)>> {
        let mut profiles = Vec::new();
        for entry in entries(&self.providers)? {
            let Some(id) = entry.file_name().and_then(|id| id.to_str()) else {
                continue;
            };
            let root = entry.join("antigravity-acp");
            if !root.is_dir() {
                continue;
            }
            let settings = root.join("settings.json");
            match personal_profile(&settings) {
                Ok(true) => profiles.push((id.into(), root)),
                Ok(false) => {}
                Err(err) => warnings.push(format!("{}: {err}", settings.display())),
            }
        }
        Ok(profiles)
    }
}

impl SourceParser for T3CodeParser {
    fn name(&self) -> &'static str {
        "t3code"
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.profiles(&mut Vec::new())
            .unwrap_or_default()
            .into_iter()
            .map(|(_, root)| root)
            .collect()
    }

    fn scan(&self, state: &mut SourceState, width: i64) -> Result<Vec<UsageBucketInput>> {
        validate_width(width)?;
        let mut warnings = Vec::new();
        let profiles = self.profiles(&mut warnings)?;
        let mut buckets = Buckets::default();
        if !profiles.is_empty() {
            let cursors = state
                .t3code
                .homes
                .entry(fs::canonicalize(&self.providers)?)
                .or_default();
            for (profile, root) in profiles {
                let sessions = cursors.entry(profile).or_default();
                for (id, db) in sqlite::databases(&root)? {
                    if let Err(err) = sessions.entry(id.clone()).or_default().update(&db, &id) {
                        warnings.push(format!("{}: {err}", db.display()));
                    }
                }
                for step in sessions.values().flat_map(|cursor| cursor.steps().values()) {
                    buckets.add(&step.model, step.timestamp, width, step.counts)?;
                }
            }
        }
        state.diagnostics.insert(self.name().into(), warnings);
        Ok(buckets.for_source(self.name()))
    }
}

fn personal_profile(settings: &Path) -> Result<bool> {
    let file = match File::open(settings) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(true),
        Err(err) => return Err(err.into()),
    };
    let settings: serde_json::Value = serde_json::from_reader(BufReader::new(file))?;
    Ok(settings["auth"]
        .get("type")
        .is_none_or(|kind| kind == "oauth-personal"))
}
