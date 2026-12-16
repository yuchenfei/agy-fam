use rusqlite::Connection;
use sha2::{Digest, Sha256};

#[test]
fn startup_migrates_version_one_without_overwriting_existing_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "PRAGMA user_version = 1;
         CREATE TABLE members (
             id INTEGER PRIMARY KEY, name TEXT NOT NULL, role TEXT NOT NULL,
             web_token_hash TEXT NOT NULL UNIQUE, ingest_token_hash TEXT NOT NULL UNIQUE,
             enabled INTEGER NOT NULL, created_at INTEGER NOT NULL
         );
         CREATE TABLE devices (id TEXT PRIMARY KEY, member_id INTEGER REFERENCES members(id));
         CREATE TABLE settings (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
         INSERT INTO settings VALUES ('visibility_mode', 'transparent');
         INSERT INTO members VALUES (42, 'Legacy', 'admin', 'legacy-web', 'legacy-ingest', 1, 123);
         INSERT INTO devices VALUES ('legacy-device', 42);",
    )
    .unwrap();
    drop(conn);

    for expected_email in [None, Some("legacy@example.test")] {
        let (db, generated) = server::Database::open(
            &path,
            server::BootstrapAdmin {
                name: "Replacement".into(),
                web_token: None,
                ingest_token: None,
            },
        )
        .unwrap();
        assert!(generated.web_token.is_none() && generated.ingest_token.is_none());
        drop(db);
        let conn = Connection::open(&path).unwrap();
        let indexes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_index_list('sessions') WHERE origin = 'c'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 2);
        let row = conn
            .query_row(
                "SELECT m.name, m.web_token_hash, m.ingest_token_hash, m.username, m.password_hash, m.google_email
             FROM members m JOIN devices d ON m.id = d.member_id WHERE d.id = 'legacy-device'",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "Legacy".into(),
                "legacy-web".into(),
                "legacy-ingest".into(),
                None,
                None,
                expected_email.map(str::to_owned),
            )
        );
        assert!(conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_index_list('members')
                           WHERE name = 'idx_members_username' AND [unique] = 1 AND partial = 1)",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap());
        if expected_email.is_none() {
            conn.execute(
                "UPDATE members SET google_email = 'legacy@example.test' WHERE id = 42",
                [],
            )
            .unwrap();
        }
    }
}

#[test]
fn startup_migrates_legacy_probe_minutes_to_clamped_cycles_once() {
    for (legacy_minutes, expected_cycles) in [
        (None, "3"),
        (Some("0"), "2"),
        (Some("20"), "2"),
        (Some("21"), "3"),
        (Some("41"), "5"),
        (Some("4294967295"), "10"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let open = || {
            server::Database::open(
                &path,
                server::BootstrapAdmin {
                    name: "Test Admin".into(),
                    web_token: None,
                    ingest_token: None,
                },
            )
            .unwrap()
        };
        drop(open());
        let conn = Connection::open(&path).unwrap();
        conn.execute("DELETE FROM settings WHERE key <> 'visibility_mode'", [])
            .unwrap();
        if let Some(minutes) = legacy_minutes {
            conn.execute(
                "INSERT INTO settings VALUES ('probe_stale_minutes', ?1)",
                [minutes],
            )
            .unwrap();
        }
        let value = |key: &str| {
            conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        drop(open());
        assert_eq!(value("auto_update_agents"), "true");
        conn.execute(
            "UPDATE settings SET value = 'false' WHERE key = 'auto_update_agents'",
            [],
        )
        .unwrap();
        assert_eq!(value("usage_interval_minutes"), "10");
        assert_eq!(value("quota_interval_minutes"), "10");
        assert_eq!(
            value("probe_stale_cycles"),
            expected_cycles,
            "{legacy_minutes:?}"
        );
        conn.execute(
            "UPDATE settings SET value = '7' WHERE key = 'probe_stale_cycles'",
            [],
        )
        .unwrap();
        drop(open());
        assert_eq!(value("probe_stale_cycles"), "7");
        assert_eq!(value("auto_update_agents"), "false");
    }
}

#[test]
fn startup_initializes_wal_and_logs_generated_credentials_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    // A bad bind address lets startup finish initializing the DB, then exit.
    let run = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_server"))
            .env("DATABASE_PATH", &path)
            .env("BIND_ADDR", "invalid-bind-address")
            .env("ADMIN_NAME", "Synthetic admin")
            .env_remove("ADMIN_WEB_TOKEN")
            .env_remove("ADMIN_INGEST_TOKEN")
            .output()
            .unwrap()
    };
    let first = run();
    assert!(path.is_file(), "startup must initialize the database");
    let first_log = String::from_utf8(first.stderr).unwrap();
    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        conn.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    let (name, web, ingest): (String, String, String) = conn.query_row(
        "SELECT name, web_token_hash, ingest_token_hash FROM members WHERE role='admin' AND enabled=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(name, "Synthetic admin");
    for (label, hash) in [("ADMIN_WEB_TOKEN", web), ("ADMIN_INGEST_TOKEN", ingest)] {
        let prefix = format!("{label}=");
        let token = first_log
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap();
        assert_eq!(hash, hex::encode(Sha256::digest(token.as_bytes())));
    }
    let second_log = String::from_utf8(run().stderr).unwrap();
    assert!(!second_log.contains("ADMIN_WEB_TOKEN="));
    assert!(!second_log.contains("ADMIN_INGEST_TOKEN="));
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM members", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}
