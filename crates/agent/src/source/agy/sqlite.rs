use super::{planner, Step, Steps};
use crate::{
    source::{
        entries,
        protobuf::{self, Wire},
    },
    wal_copy::{FileStamp, WalSnapshot},
    Result,
};
use rusqlite::{types::ValueRef, Connection};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(super) type SnapshotStamp = (FileStamp, Option<FileStamp>);
// Re-decode cached SQLite rows whenever the model or token interpretation changes.
const DECODE_VERSION: u8 = 1;

#[derive(Default, Serialize, Deserialize)]
pub(in crate::source) struct Cursor {
    sqlite: Steps,
    sqlite_stamp: Option<SnapshotStamp>,
    #[serde(default)]
    sqlite_decode_version: u8,
}

impl Cursor {
    pub(in crate::source) fn steps(&self) -> &Steps {
        &self.sqlite
    }

    pub(in crate::source) fn update(&mut self, path: &Path, session: &str) -> Result<bool> {
        update(
            path,
            session,
            &mut self.sqlite,
            &mut self.sqlite_stamp,
            &mut self.sqlite_decode_version,
        )
    }
}

pub(super) fn update(
    path: &Path,
    session: &str,
    cached: &mut Steps,
    cached_stamp: &mut Option<SnapshotStamp>,
    decode_version: &mut u8,
) -> Result<bool> {
    let previous = cached_stamp.filter(|_| *decode_version == DECODE_VERSION);
    match scan(path, session, previous)? {
        Scan::Unchanged => Ok(!cached.is_empty()),
        Scan::Read(stamp, steps) if !steps.is_empty() => {
            *cached = steps;
            *cached_stamp = Some(stamp);
            *decode_version = DECODE_VERSION;
            Ok(true)
        }
        Scan::Read(_, _) => Ok(false),
    }
}

pub(in crate::source) fn databases(
    root: &Path,
) -> std::io::Result<impl Iterator<Item = (String, PathBuf)>> {
    Ok(entries(&root.join("conversations"))?
        .into_iter()
        .filter_map(|path| {
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("db"))
            {
                return None;
            }
            let id = path.file_stem()?.to_str()?.to_ascii_lowercase();
            Some((id, path))
        }))
}

enum Scan {
    Unchanged,
    Read(SnapshotStamp, Steps),
}

fn scan(path: &Path, session: &str, previous: Option<SnapshotStamp>) -> Result<Scan> {
    let companion = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        std::path::PathBuf::from(name)
    };
    let db =
        FileStamp::read(path)?.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    let stamp = (db, FileStamp::read(&companion("-wal"))?);
    if previous == Some(stamp) && !companion("-journal").exists() {
        return Ok(Scan::Unchanged);
    }
    let snapshot = WalSnapshot::open(path)?;
    let conn = snapshot.connection();
    let generation = read_generation(conn)?;
    let mut query =
        conn.prepare("SELECT idx, step_type, status, metadata FROM steps ORDER BY idx")?;
    let mut rows = query.query([])?;
    let mut result = Steps::new();
    while let Some(row) = rows.next()? {
        let allowed = match row.get_ref(1)? {
            ValueRef::Integer(n) => n == 15,
            ValueRef::Text(text) => std::str::from_utf8(text).is_ok_and(planner),
            _ => false,
        };
        let terminal = match row.get_ref(2)? {
            ValueRef::Integer(status) => matches!(status, 3 | 6 | 7 | 12),
            ValueRef::Text(text) => std::str::from_utf8(text).is_ok_and(|status| {
                matches!(
                    status.trim_start_matches("CORTEX_STEP_STATUS_"),
                    "DONE" | "CANCELED" | "ERROR" | "INTERRUPTED"
                )
            }),
            _ => false,
        };
        if !allowed || !terminal {
            continue;
        }
        let index = row.get::<_, i64>(0)?;
        let ValueRef::Blob(blob) = row.get_ref(3)? else {
            continue;
        };
        if let Some((index, step)) = decode_step(blob, session, index, &generation) {
            result.insert(index, step);
        }
    }
    Ok(Scan::Read(stamp, result))
}

fn decode_step(
    blob: &[u8],
    session: &str,
    mut index: i64,
    generation: &BTreeMap<i64, String>,
) -> Option<(i64, Step)> {
    let mut timestamp = None;
    let mut usage = None;
    let mut generator_model = None;
    for (field, value) in protobuf::fields(blob)? {
        match (field, value) {
            (1, Wire::Bytes(bytes)) => {
                timestamp = Some(0);
                for (field, value) in protobuf::fields(bytes)? {
                    if let (1, Wire::Number(seconds)) = (field, value) {
                        timestamp = Some(seconds as i64);
                    }
                }
            }
            (9, Wire::Bytes(bytes)) => usage = protobuf::usage(bytes),
            (11, _) => generator_model = protobuf::model(value),
            (20, Wire::Bytes(bytes)) => {
                for (field, value) in protobuf::fields(bytes)? {
                    match (field, value) {
                        (2, Wire::Number(raw)) => index = i64::try_from(raw).ok()?,
                        (4, Wire::Bytes(bytes)) => {
                            if protobuf::text(bytes)
                                .is_some_and(|origin| !origin.eq_ignore_ascii_case(session))
                            {
                                return None;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let timestamp = timestamp?;
    if chrono::DateTime::from_timestamp(timestamp, 0).is_none() || index < 0 {
        return None;
    }
    let usage = usage?;
    let model = usage
        .model
        .or_else(|| generation.get(&index).cloned())
        .or(generator_model)
        .unwrap_or_else(|| "unknown".into());
    Some((
        index,
        Step {
            timestamp,
            model,
            counts: usage.counts,
            has_thinking: usage.has_thinking,
        },
    ))
}

fn read_generation(conn: &Connection) -> Result<BTreeMap<i64, String>> {
    let mut result = BTreeMap::new();
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='gen_metadata')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(result);
    }
    let mut query = conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let index = row.get(0)?;
        let ValueRef::Blob(blob) = row.get_ref(1)? else {
            continue;
        };
        if let Some((indices, model)) = decode_generation(blob) {
            if indices.is_empty() {
                result.insert(index, model);
            } else {
                for index in indices {
                    result.insert(index, model.clone());
                }
            }
        }
    }
    Ok(result)
}

fn decode_generation(blob: &[u8]) -> Option<(Vec<i64>, String)> {
    let mut indices = Vec::new();
    let mut model = None;
    for (field, value) in protobuf::fields(blob)? {
        match (field, value) {
            (2, Wire::Number(index)) => indices.push(i64::try_from(index).ok()?),
            (2, Wire::Bytes(bytes)) => indices.extend(protobuf::packed_indices(bytes)?),
            (1, Wire::Bytes(bytes)) => {
                let mut from_usage = None;
                let mut response = None;
                let mut enum_model = None;
                for (field, value) in protobuf::fields(bytes)? {
                    match (field, value) {
                        (3, _) => enum_model = protobuf::model(value),
                        (4, Wire::Bytes(bytes)) => {
                            from_usage = protobuf::fields(bytes)?.into_iter().rev().find_map(
                                |(field, value)| {
                                    if field == 1 {
                                        protobuf::model(value)
                                    } else {
                                        None
                                    }
                                },
                            )
                        }
                        (19, Wire::Bytes(bytes)) => response = protobuf::text(bytes),
                        _ => {}
                    }
                }
                model = from_usage.or(response).or(enum_model);
            }
            _ => {}
        }
    }
    Some((indices, model?))
}
