use agent::wal_copy::WalSnapshot;
use rusqlite::Connection;
use std::{collections::BTreeMap, fs, path::Path, time::SystemTime};

fn directory_state(path: &Path) -> BTreeMap<String, (Vec<u8>, SystemTime)> {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let modified = entry.metadata().unwrap().modified().unwrap();
            (
                entry.file_name().into_string().unwrap(),
                (fs::read(entry.path()).unwrap(), modified),
            )
        })
        .collect()
}

#[test]
fn reads_uncheckpointed_wal_without_touching_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("writer.db");
    let writer = Connection::open(&original).unwrap();
    writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE sample(n); PRAGMA wal_checkpoint(TRUNCATE); INSERT INTO sample VALUES (42);").unwrap();
    let source = tempfile::tempdir().unwrap();
    let db = source.path().join("sample.db");
    fs::copy(&original, &db).unwrap();
    fs::copy(
        dir.path().join("writer.db-wal"),
        source.path().join("sample.db-wal"),
    )
    .unwrap();
    let main_only = dir.path().join("main-only.db");
    fs::copy(&db, &main_only).unwrap();
    let main_conn = Connection::open(&main_only).unwrap();
    assert_eq!(
        main_conn
            .query_row("SELECT count(*) FROM sample", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let before = directory_state(source.path());
    assert_eq!(before.len(), 2);
    let snapshot = WalSnapshot::open(&db).unwrap();
    assert_eq!(
        snapshot
            .connection()
            .query_row("SELECT n FROM sample", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        42
    );
    assert!(snapshot
        .connection()
        .execute("DELETE FROM sample", [])
        .is_err());
    drop(snapshot);
    assert_eq!(before, directory_state(source.path()));
}

#[test]
fn refuses_rollback_journals() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sample.db");
    Connection::open(&db)
        .unwrap()
        .execute("CREATE TABLE sample(n)", [])
        .unwrap();
    fs::write(dir.path().join("sample.db-journal"), []).unwrap();
    assert!(WalSnapshot::open(&db).is_err());
}
