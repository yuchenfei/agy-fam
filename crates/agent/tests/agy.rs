use agent::source::{AgyParser, SourceParser, SourceState};
use rusqlite::{params, Connection};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn log_path(root: &Path) -> PathBuf {
    let logs = root.join("brain/example-session/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    logs.join("transcript.jsonl")
}

#[test]
fn counts_planner_steps_once_and_resumes_truncated_jsonl() {
    let home = tempfile::tempdir().unwrap();
    let log = log_path(home.path());
    fs::write(
        &log,
        include_bytes!("../../../tests/fixtures/transcript.jsonl"),
    )
    .unwrap();
    let parser = AgyParser::new("agy-cli", vec![home.path().into()]);
    let mut state = SourceState::default();
    let first = parser.scan(&mut state, 300).unwrap();
    assert_eq!(first.len(), 1);
    let bucket = &first[0];
    assert_eq!(
        (
            bucket.input_tokens,
            bucket.cached_tokens,
            bucket.output_tokens,
            bucket.thinking_tokens,
            bucket.request_count
        ),
        (15, 2, 15, 3, 2)
    );
    state = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(b"6}\n")
        .unwrap();
    let next = parser.scan(&mut state, 300).unwrap();
    assert_eq!(next.len(), 2);
    assert_eq!(next[1].input_tokens, 6);
    assert_eq!(parser.scan(&mut state, 300).unwrap(), next);
    fs::write(&log, b"\n").unwrap();
    assert!(parser.scan(&mut state, 300).unwrap().is_empty());
}

#[test]
fn prefers_sqlite_and_reads_model_from_generation_metadata() {
    let home = tempfile::tempdir().unwrap();
    let log = log_path(home.path());
    fs::write(
        log,
        include_bytes!("../../../tests/fixtures/transcript.jsonl"),
    )
    .unwrap();
    let db = home.path().join("conversations/example-session.db");
    fs::create_dir(db.parent().unwrap()).unwrap();
    let conn = Connection::open(db).unwrap();
    conn.execute_batch("CREATE TABLE steps(idx INTEGER, step_type INTEGER, status INTEGER, metadata BLOB); CREATE TABLE gen_metadata(idx INTEGER, data BLOB);").unwrap();
    let metadata: &[u8] = &[0x0a, 3, 8, 0xad, 2, 0x4a, 8, 16, 4, 24, 9, 40, 2, 72, 3];
    let generator: &[u8] = &[0x0a, 8, 0x9a, 1, 5, b'm', b'o', b'd', b'e', b'l'];
    conn.execute(
        "INSERT INTO steps VALUES(1,15,3,?1), (2,15,2,?1), (3,14,3,?1)",
        params![metadata],
    )
    .unwrap();
    conn.execute("INSERT INTO gen_metadata VALUES (1,?1)", params![generator])
        .unwrap();
    let parser = AgyParser::new("agy-gui", vec![home.path().into()]);
    let mut state = SourceState::default();
    let result = parser.scan(&mut state, 300).unwrap();
    assert_eq!(result.len(), 1);
    let bucket = &result[0];
    assert_eq!(
        (
            &*bucket.model,
            bucket.bucket_start,
            bucket.input_tokens,
            bucket.cached_tokens,
            bucket.output_tokens,
            bucket.thinking_tokens,
            bucket.request_count
        ),
        ("model", 300, 4, 2, 9, 3, 1)
    );
    let mut saved = serde_json::to_value(&state).unwrap();
    let roots = saved["agy"]["agy-gui"]["roots"].as_object_mut().unwrap();
    let session = &mut roots.values_mut().next().unwrap()["example-session"];
    session
        .as_object_mut()
        .unwrap()
        .remove("sqlite_decode_version");
    session["sqlite"]["1"]["counts"]["output"] = 6.into();
    let mut state = serde_json::from_value(saved).unwrap();
    assert_eq!(parser.scan(&mut state, 300).unwrap(), result);
}

#[test]
fn version_one_cursor_redecodes_unchanged_sqlite_model_ids() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("conversations/example-session.db");
    fs::create_dir(path.parent().unwrap()).unwrap();
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE steps(idx INTEGER, step_type INTEGER, status INTEGER, metadata BLOB)",
    )
    .unwrap();
    let ids = [1404u16, 1405, 1535];
    for (idx, id) in ids.into_iter().enumerate() {
        // Timestamp 301, usage with a two-byte model varint and one input token.
        let metadata = [
            0x0a,
            3,
            8,
            0xad,
            2,
            0x4a,
            5,
            8,
            (id as u8) | 0x80,
            (id >> 7) as u8,
            16,
            1,
        ];
        conn.execute(
            "INSERT INTO steps VALUES (?1,15,3,?2)",
            params![idx, metadata.as_slice()],
        )
        .unwrap();
    }
    drop(conn);
    let parser = AgyParser::new("agy-cli", vec![home.path().into()]);
    let mut state = SourceState::default();
    parser.scan(&mut state, 300).unwrap();
    let mut saved = serde_json::to_value(state).unwrap();
    let roots = saved["agy"]["agy-cli"]["roots"].as_object_mut().unwrap();
    let session = &mut roots.values_mut().next().unwrap()["example-session"];
    session["sqlite_decode_version"] = 1.into();
    for (idx, id) in ids.into_iter().enumerate() {
        session["sqlite"][idx.to_string()]["model"] =
            format!("MODEL_PLACEHOLDER_M{}", id - 1000).into();
    }
    let mut restored = serde_json::from_value(saved).unwrap();
    let buckets = parser.scan(&mut restored, 300).unwrap();
    let mut counts: Vec<_> = buckets
        .iter()
        .map(|b| (b.model.as_str(), b.input_tokens))
        .collect();
    counts.sort_unstable();
    assert_eq!(counts, [("claude-sonnet-5-5", 2), ("gemini-4-neon", 1)]);
}
