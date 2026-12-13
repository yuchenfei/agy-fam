use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Command, Output},
    thread,
    time::Duration,
};

fn run(config: &Path, home: &Path, args: &[&str]) -> Output {
    run_exe(
        Path::new(env!("CARGO_BIN_EXE_agy-agent")),
        config,
        home,
        args,
    )
}

fn run_exe(exe: &Path, config: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(exe)
        .arg("--config-dir")
        .arg(config)
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("LOCALAPPDATA", home)
        .env("APPDATA", home.join("roaming"))
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .env_remove("HERMES_HOME")
        .env_remove("ANTIGRAVITY_GEMINI_DIR")
        .env_remove("T3CODE_HOME")
        .output()
        .unwrap()
}

fn request(stream: TcpStream, fail: bool) -> serde_json::Value {
    ingest_request(stream, "usage", fail, None)
}

fn ingest_request(
    stream: TcpStream,
    endpoint: &str,
    fail: bool,
    policy: Option<(u32, u32)>,
) -> serde_json::Value {
    ingest_with_policy(
        stream,
        endpoint,
        fail,
        policy.map(|(usage, quota)| sync_policy(usage, quota)),
    )
}

fn ingest_with_policy(
    mut stream: TcpStream,
    endpoint: &str,
    fail: bool,
    policy: Option<serde_json::Value>,
) -> serde_json::Value {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, format!("POST /api/v1/ingest/{endpoint} HTTP/1.1\r\n"));
    let mut length = 0;
    let mut authorized = false;
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap(),
            "authorization" => authorized = value.trim() == "Bearer synthetic-token",
            _ => {}
        }
    }
    assert!(authorized);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let count = |key: &str| json[key].as_array().unwrap().len();
    let reply = if fail {
        serde_json::json!({"error": "try again later"})
    } else if endpoint == "quota" {
        serde_json::json!({"accepted_pools": count("pools")})
    } else {
        let mut reply = serde_json::json!({"accepted_buckets": count("buckets")});
        if let Some(policy) = policy {
            reply["sync_policy"] = policy;
        }
        reply
    }
    .to_string();
    let status = if fail {
        "503 Service Unavailable"
    } else {
        "200 OK"
    };
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", reply.len(), reply).unwrap();
    json
}

fn sync_policy(usage: u32, quota: u32) -> serde_json::Value {
    serde_json::json!({
        "usage_interval_minutes": usage,
        "quota_interval_minutes": quota,
        "auto_update": false,
    })
}

fn policy_server(
    responses: Vec<(&'static str, Option<(u32, u32)>)>,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        for (endpoint, policy) in responses {
            ingest_request(listener.accept().unwrap().0, endpoint, false, policy);
        }
    });
    (server, worker)
}

fn read_state(config: &Path) -> serde_json::Value {
    serde_json::from_reader(fs::File::open(config.join("state.json")).unwrap()).unwrap()
}

#[test]
fn init_persists_the_synced_google_email_for_status() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let status = || successful_stdout(run(&config, home.path(), &["status"]));
    assert!(status().contains("google_email: none"));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let mut policy = sync_policy(5, 15);
    policy["google_email"] = "pool@example.test".into();
    let reply = policy.clone();
    let worker = thread::spawn(move || {
        ingest_with_policy(listener.accept().unwrap().0, "usage", false, Some(reply));
    });
    successful_stdout(run(
        &config,
        home.path(),
        &["init", "--server", &server, "--token", "synthetic-token"],
    ));
    worker.join().unwrap();
    assert_eq!(read_state(&config)["sync_policy"], policy);
    assert!(status().contains("google_email: pool@example.test"));
}

#[test]
fn sync_collects_magpie_by_default_using_the_server_email() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let source = home.path().join(".config/magpie/usage.jsonl");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    let rows = [
        (
            "agy-cli",
            "gateway",
            " POOL@example.test ",
            "synthetic-cli",
            7,
            0,
        ),
        ("agy-tui", "gateway", "legacy-tui", "synthetic-tui", 3, 0),
        (
            "agy-tui",
            "gateway",
            "other@example.test",
            "other-model",
            50,
            0,
        ),
        (
            "agy-cli",
            "log",
            "pool@example.test",
            "backfill-model",
            50,
            0,
        ),
        (
            "agy-cli",
            "gateway",
            "pool@example.test",
            "synthetic-cli",
            0,
            1,
        ),
    ];
    let usage: String = rows
        .into_iter()
        .map(|(provider, source, account, model, input, cache_read)| {
            format!(
                "{}\n",
                serde_json::json!({
                    "t": "1970-01-01T01:05:02+01:00", "requestedModel": "group/main",
                    "provider": provider, "source": source, "providerAccount": account,
                    "model": model, "in": input, "out": 0, "cache_read": cache_read,
                    "finish_reason": if cache_read == 1 { "tool_handoff" } else { "stop" },
                })
            )
        })
        .collect();
    fs::write(&source, &usage).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let mut policy = sync_policy(5, 15);
    policy["google_email"] = "pool@example.test".into();
    let worker = thread::spawn(move || {
        request(listener.accept().unwrap().0, false);
        [
            ingest_with_policy(listener.accept().unwrap().0, "usage", false, Some(policy)),
            request(listener.accept().unwrap().0, false),
            request(listener.accept().unwrap().0, false),
        ]
    });
    successful_stdout(run(
        &config,
        home.path(),
        &["init", "--server", &server, "--token", "synthetic-token"],
    ));
    for _ in 0..3 {
        successful_stdout(run(&config, home.path(), &["sync"]));
    }
    let [before_policy, filtered, unchanged] = worker.join().unwrap();
    assert_eq!(before_policy["buckets"].as_array().unwrap().len(), 3);
    let buckets = filtered["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0]["model"], "other-model");
    assert_eq!(buckets[0]["input_tokens"], 0);
    assert_eq!(unchanged["buckets"], serde_json::json!([]));
    let state = read_state(&config);
    assert_eq!(state["sync_policy"]["google_email"], "pool@example.test");
    let saved = state["buckets"].as_array().unwrap();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0]["source"], "magpie");
    assert_eq!(saved[0]["model"], "synthetic-cli");
    assert_eq!(saved[0]["bucket_start"], 300);
    assert_eq!(saved[0]["input_tokens"], 7);
    assert_eq!(saved[0]["cached_tokens"], 1);
    assert_eq!(saved[0]["request_count"], 2);
    assert_eq!(saved[1]["source"], "magpie");
    assert_eq!(saved[1]["model"], "synthetic-tui");
    assert_eq!(fs::read_to_string(source).unwrap(), usage);
}

#[test]
fn magpie_prefers_configured_path_then_xdg_and_home_defaults() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    write_config(&config, "https://example.test/");
    let preview_models = || {
        let stdout = successful_stdout(run(&config, home.path(), &["sync", "--dry-run"]));
        let request: protocol::IngestUsageRequest = serde_json::from_str(&stdout).unwrap();
        request
            .buckets
            .into_iter()
            .map(|bucket| bucket.model)
            .collect::<Vec<_>>()
    };
    let paths = [
        (".config/magpie/usage.jsonl", "home-model"),
        ("xdg/magpie/usage.jsonl", "xdg-model"),
        ("custom.jsonl", "custom-model"),
    ];
    if cfg!(windows) {
        let windows = home.path().join("roaming/magpie/usage.jsonl");
        fs::create_dir_all(windows.parent().unwrap()).unwrap();
        fs::write(windows, format!("{}\n", serde_json::json!({
            "t": "1970-01-01T00:05:02Z", "provider": "agy-cli", "model": "windows-model", "in": 1,
        }))).unwrap();
        assert_eq!(preview_models(), ["windows-model"]);
    }
    for (relative, model) in paths {
        let path = home.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::json!({
                    "t": "1970-01-01T00:05:02Z", "provider": "agy-cli", "model": model, "in": 1,
                })
            ),
        )
        .unwrap();
        if relative == "custom.jsonl" {
            successful_stdout(run(
                &config,
                home.path(),
                &["config", "set", "magpie_usage", path.to_str().unwrap()],
            ));
        }
        assert_eq!(preview_models(), [model]);
    }
    fs::remove_file(home.path().join("custom.jsonl")).unwrap();
    assert!(preview_models().is_empty());
    assert!(!config.join("state.json").exists());
}

fn t3_profile(home: &Path, profile: &str) -> std::path::PathBuf {
    home.join("userdata/providers/antigravity")
        .join(profile)
        .join("antigravity-acp")
}

#[test]
fn sync_collects_t3code_personal_profiles_by_default_without_touching_the_wal() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let worker =
        thread::spawn(move || [(); 2].map(|()| request(listener.accept().unwrap().0, false)));
    write_config(&config, &server);
    let preview = || {
        let stdout = successful_stdout(run(&config, home.path(), &["sync", "--dry-run"]));
        serde_json::from_str::<protocol::IngestUsageRequest>(&stdout)
            .unwrap()
            .buckets
    };
    assert!(preview().is_empty());

    let t3 = home.path().join(".t3");
    let writer_db = home.path().join("writer.db");
    let writer = rusqlite::Connection::open(&writer_db).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA wal_autocheckpoint=0;
             CREATE TABLE steps(idx INTEGER, step_type INTEGER, status INTEGER, metadata BLOB);
             PRAGMA wal_checkpoint(TRUNCATE);
             INSERT INTO steps VALUES(1,15,3,X'0a0308ad024a0b08fc0b1004180748055007');",
        )
        .unwrap();
    for (profile, auth) in [
        ("personal", Some("oauth-personal")),
        ("legacy", None),
        ("api-key", Some("gemini-api-key")),
        ("business", Some("oauth-business")),
        ("platform", Some("agent-platform")),
    ] {
        let root = t3_profile(&t3, profile);
        let conversations = root.join("conversations");
        fs::create_dir_all(&conversations).unwrap();
        if let Some(auth) = auth {
            fs::write(
                root.join("settings.json"),
                serde_json::json!({"auth": {"type": auth}}).to_string(),
            )
            .unwrap();
        }
        fs::copy(&writer_db, conversations.join("example.db")).unwrap();
        fs::copy(
            home.path().join("writer.db-wal"),
            conversations.join("example.db-wal"),
        )
        .unwrap();
    }
    let personal = t3_profile(&t3, "personal").join("conversations");
    let snapshot = || {
        let mut files: Vec<_> = fs::read_dir(&personal)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        files.sort();
        let db_and_wal = ["example.db", "example.db-wal"].map(|name| {
            let path = personal.join(name);
            (
                fs::read(&path).unwrap(),
                path.metadata().unwrap().modified().unwrap(),
            )
        });
        (files, db_and_wal)
    };
    let before = snapshot();
    assert_eq!(before.0.len(), 2);
    let buckets = preview();
    assert_eq!(buckets.len(), 1);
    let bucket = &buckets[0];
    assert_eq!(
        (&*bucket.source, &*bucket.model),
        ("t3code", "gemini-4-neon")
    );
    assert_eq!(
        (
            bucket.request_count,
            bucket.output_tokens,
            bucket.thinking_tokens
        ),
        (2, 24, 10)
    );
    for _ in 0..2 {
        successful_stdout(run(&config, home.path(), &["sync"]));
    }
    let [first, second] = worker.join().unwrap();
    let expected = serde_json::to_value(buckets).unwrap();
    assert_eq!(first["buckets"], expected);
    assert_eq!(second["buckets"], serde_json::json!([]));
    let state = read_state(&config);
    assert_eq!(state["buckets"], expected);
    let homes = state["sources"]["t3code"]["homes"].as_object().unwrap();
    let profiles = homes.values().next().unwrap().as_object().unwrap();
    assert_eq!(profiles.len(), 2);
    for profile in ["personal", "legacy"] {
        assert!(profiles[profile]["example"]["sqlite_stamp"].is_array());
    }
    assert_eq!(snapshot(), before);

    fs::write(
        t3_profile(&t3, "personal").join("settings.json"),
        r#"{"auth":{"type":"oauth-business"}}"#,
    )
    .unwrap();
    let reclassified = preview();
    assert_eq!(reclassified.len(), 1);
    assert_eq!(reclassified[0].request_count, 1);
}

#[test]
fn config_set_t3_home_overrides_environment_and_can_be_cleared() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    write_config(&config, "https://example.test/");
    let fallback = t3_profile(&home.path().join(".t3"), "default");
    let from_env = home.path().join("environment");
    let env_profile = t3_profile(&from_env, "environment");
    let custom = home.path().join("custom t3");
    let custom_profile = t3_profile(&custom, "custom");
    for profile in [&fallback, &env_profile, &custom_profile] {
        fs::create_dir_all(profile).unwrap();
    }
    let status = |with_env| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agy-agent"));
        command
            .args(["status", "--config-dir"])
            .arg(&config)
            .env("HOME", home.path())
            .env("USERPROFILE", home.path());
        if with_env {
            command.env("T3CODE_HOME", &from_env);
        } else {
            command.env_remove("T3CODE_HOME");
        }
        successful_stdout(command.output().unwrap())
    };
    assert!(status(false).contains(fallback.to_str().unwrap()));
    assert!(status(true).contains(env_profile.to_str().unwrap()));
    for key in ["t3_home", "t3-home", "--t3_home", "--t3-home"] {
        successful_stdout(run(
            &config,
            home.path(),
            &["config", "set", key, custom.to_str().unwrap()],
        ));
        assert_eq!(read_config(&config)["t3_home"], custom.to_str().unwrap());
        let output = status(true);
        assert!(output.contains(custom_profile.to_str().unwrap()));
        assert!(!output.contains(env_profile.to_str().unwrap()));
        successful_stdout(run(&config, home.path(), &["config", "set", key, ""]));
        assert!(read_config(&config)["t3_home"].is_null());
        assert!(status(true).contains(env_profile.to_str().unwrap()));
    }
}

#[test]
fn sync_persists_policy_and_uses_the_new_quota_cooldown() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let (server, worker) = policy_server(vec![
        ("usage", None),
        ("usage", Some((5, 15))),
        ("usage", None),
        ("quota", None),
    ]);
    write_config(&config, &server);
    successful_stdout(run(&config, home.path(), &["sync"]));
    let state_path = config.join("state.json");
    let mut state = read_state(&config);
    let now = chrono::Utc::now();
    let last_attempt = now.timestamp() - 12 * 60;
    state["last_quota_attempt"] = last_attempt.into();
    fs::write(&state_path, state.to_string()).unwrap();
    let status = successful_stdout(run(&config, home.path(), &["status"]));
    assert!(status.contains("usage_interval_minutes: 10"));
    assert!(status.contains("quota_interval_minutes: 10"));

    let quota = home.path().join("quota.json");
    successful_stdout(run(
        &config,
        home.path(),
        &["config", "set", "--external-quota", quota.to_str().unwrap()],
    ));
    // The file does not exist yet, so an early probe would fail the sync.
    successful_stdout(run(&config, home.path(), &["sync"]));
    let mut state = read_state(&config);
    assert_eq!(state["last_quota_attempt"], last_attempt);
    assert_eq!(state["sync_policy"], sync_policy(5, 15));
    let status = successful_stdout(run(&config, home.path(), &["status"]));
    assert!(status.contains("usage_interval_minutes: 5"));
    assert!(status.contains("quota_interval_minutes: 15"));

    let elapsed_attempt = now.timestamp() - 15 * 60;
    state["last_quota_attempt"] = elapsed_attempt.into();
    fs::write(&state_path, state.to_string()).unwrap();
    fs::write(
        quota,
        serde_json::json!({
            "updatedAt": now.to_rfc3339(),
            "buckets": {"gemini_5h": {"remainingPct": 75}},
        })
        .to_string(),
    )
    .unwrap();
    successful_stdout(run(&config, home.path(), &["sync"]));
    let state = read_state(&config);
    assert_eq!(state["sync_policy"], sync_policy(5, 15));
    assert!(state["last_quota_attempt"].as_i64().unwrap() > elapsed_attempt);
    assert_eq!(state["last_quota_sync"], now.timestamp());
    worker.join().unwrap();
}

#[test]
fn sync_clamps_server_policy_before_persisting_it() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let (server, worker) = policy_server(vec![
        ("usage", Some((0, u32::MAX))),
        ("usage", Some((u32::MAX, 0))),
    ]);
    write_config(&config, &server);
    for expected in [sync_policy(3, 60), sync_policy(60, 3)] {
        successful_stdout(run(&config, home.path(), &["sync"]));
        assert_eq!(read_state(&config)["sync_policy"], expected);
    }
    worker.join().unwrap();
}

fn sync_hermes(args: &[&str]) -> (serde_json::Value, String) {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let hermes = home
        .path()
        .join(if cfg!(windows) { "hermes" } else { ".hermes" });
    fs::create_dir(&hermes).unwrap();
    rusqlite::Connection::open(hermes.join("state.db"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE session_model_usage(session_id TEXT, model TEXT, billing_provider TEXT,
                billing_base_url TEXT, billing_mode TEXT, task TEXT, first_seen REAL, last_seen REAL,
                input_tokens INTEGER, cache_read_tokens INTEGER, output_tokens INTEGER,
                reasoning_tokens INTEGER, api_call_count INTEGER, estimated_cost_usd REAL);
            INSERT INTO session_model_usage VALUES
                ('synthetic', 'example-model', 'google-ai-ultra', '', '', '', 300, 301, 10, 2, 8, 3, 1, NULL),
                ('synthetic', 'custom-model', 'example-provider', '', '', '', 300, 301, 42, 2, 8, 3, 1, NULL);",
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let requests = thread::spawn(move || {
        assert_eq!(
            request(listener.accept().unwrap().0, false)["buckets"],
            serde_json::json!([])
        );
        request(listener.accept().unwrap().0, false)
    });
    let mut init_args = vec!["init", "--server", &server, "--token", "synthetic-token"];
    init_args.extend_from_slice(args);
    for command in [&init_args[..], &["sync"][..]] {
        let output = run(&config, home.path(), command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let status = run(&config, home.path(), &["status"]);
    assert!(status.status.success());
    (
        requests.join().unwrap(),
        String::from_utf8(status.stdout).unwrap(),
    )
}

fn write_config(config: &Path, server: &str) -> serde_json::Value {
    let value = serde_json::json!({
        "server": server,
        "token": "synthetic-token",
        "device": {
            "device_id": "synthetic-device",
            "device_name": "Example collector",
            "os": std::env::consts::OS,
            "agent_version": env!("CARGO_PKG_VERSION"),
            "is_quota_probe": false
        },
        "bucket_seconds": 300,
        "hermes_provider": ["google-ai-ultra"],
        "scheduled": false,
        "quota": null
    });
    fs::create_dir_all(config).unwrap();
    fs::write(config.join("config.json"), value.to_string()).unwrap();
    value
}

fn successful_stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn cli_reports_workspace_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_agy-agent"))
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(
        successful_stdout(output).trim(),
        concat!("agy-agent ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn config_show_redacts_the_token() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    write_config(&config, "https://example.test/");
    let path = config.join("config.json");
    let before = fs::read(&path).unwrap();
    let stdout = successful_stdout(run(&config, home.path(), &["config", "show"]));
    assert!(!stdout.contains("synthetic-token"));
    let shown: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(shown["token"], "***");
    assert_eq!(shown["device"]["device_id"], "synthetic-device");
    assert_eq!(fs::read(&path).unwrap(), before);
}

fn read_config(config: &Path) -> serde_json::Value {
    serde_json::from_reader(fs::File::open(config.join("config.json")).unwrap()).unwrap()
}

#[test]
fn config_set_accepts_positional_keys_and_mixed_syntax() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    write_config(&config, "https://example.test/");
    let set = |args: &[&str]| {
        let mut command = vec!["config", "set"];
        command.extend_from_slice(args);
        successful_stdout(run(&config, home.path(), &command));
        read_config(&config)
    };
    assert_eq!(set(&["probe", "true"])["device"]["is_quota_probe"], true);
    assert_eq!(set(&["hermes_pilot=true"])["hermes_pilot"], true);
    let saved = set(&["probe", "false", "hermes_pilot", "false"]);
    assert_eq!(saved["device"]["is_quota_probe"], false);
    assert_eq!(saved["hermes_pilot"], false);
    let saved = set(&["probe=true", "hermes-pilot=true", "--device_name", "probe"]);
    assert_eq!(saved["device"]["is_quota_probe"], true);
    assert_eq!(saved["hermes_pilot"], true);
    assert_eq!(saved["device"]["device_name"], "probe");
    let saved = set(&[
        "external_quota",
        home.path().join("quota.json").to_str().unwrap(),
        "quota-max-age=900",
        "hermes_provider",
        "one,two",
        "device-name=Example=one",
        "server=https://new.example.test/base",
        "token=synthetic=token",
        "bucket_seconds=900",
        "schedule=false",
    ]);
    assert_eq!(saved["quota"]["External"]["max_age"], 900);
    assert_eq!(saved["hermes_provider"], serde_json::json!(["one", "two"]));
    assert_eq!(saved["device"]["device_name"], "Example=one");
    assert_eq!(saved["server"], "https://new.example.test/base/");
    assert_eq!(saved["token"], "synthetic=token");
    assert_eq!(saved["bucket_seconds"], 900);
    assert_eq!(saved["scheduled"], false);
    let saved = set(&["device-name", "-", "probe=false"]);
    assert_eq!(saved["device"]["device_name"], "-");
    assert_eq!(saved["device"]["is_quota_probe"], false);
    let custom = home.path().join("custom agy");
    assert_eq!(
        set(&["agy_command", custom.to_str().unwrap()])["quota"]["Agy"],
        custom.to_str().unwrap()
    );
}

#[test]
fn config_set_accepts_magpie_keys_and_clears_empty_values() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    write_config(&config, "https://example.test/");
    let usage = home.path().join("synthetic usage.jsonl");
    let set = |args: &[&str]| {
        successful_stdout(run(
            &config,
            home.path(),
            &[&["config", "set"], args].concat(),
        ));
        read_config(&config)
    };
    for args in [
        [
            "magpie_usage",
            usage.to_str().unwrap(),
            "--magpie_accounts",
            " Pool@Example.Test ,legacy-tui",
        ],
        [
            "--magpie-usage",
            usage.to_str().unwrap(),
            "magpie-accounts",
            " Pool@Example.Test ,legacy-tui",
        ],
    ] {
        let saved = set(&args);
        assert_eq!(saved["magpie_usage"], usage.to_str().unwrap());
        assert_eq!(
            saved["magpie_accounts"],
            serde_json::json!(["pool@example.test", "legacy-tui"])
        );
    }
    let cleared = set(&["magpie-usage=", "--magpie_accounts", ""]);
    assert!(cleared["magpie_usage"].is_null());
    assert_eq!(cleared["magpie_accounts"], serde_json::json!([]));
}

#[test]
fn config_set_reports_invalid_positional_edits_without_writing() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let original = write_config(&config, "https://example.test/");
    for (args, fragments) in [
        (
            &["probe", "true", "unknown_key=1"][..],
            ["unexpected argument", "unknown"],
        ),
        (
            &["hermes_pilot"][..],
            ["a value is required", "hermes-pilot"],
        ),
        (&["probe=maybe"][..], ["invalid value", "true, false"]),
        (&["help"][..], ["unexpected argument", "help"]),
        (
            &["config_dir=elsewhere", "probe=true"][..],
            ["unexpected argument", "config_dir"],
        ),
        (
            &["bucket-seconds", "600"][..],
            ["invalid value", "300, 900"],
        ),
    ] {
        let mut command = vec!["config", "set"];
        command.extend_from_slice(args);
        let output = run(&config, home.path(), &command);
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        for fragment in fragments {
            assert!(error.contains(fragment), "{error}");
        }
        assert_eq!(read_config(&config), original);
    }
}

#[test]
fn config_set_individual_flags_preserve_device_id_and_token() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let original = write_config(&config, "https://example.test/");
    let set = |args: &[&str]| {
        let mut command = vec!["config", "set"];
        command.extend_from_slice(args);
        successful_stdout(run(&config, home.path(), &command));
        let saved = read_config(&config);
        assert_eq!(
            saved["device"]["device_id"],
            original["device"]["device_id"]
        );
        assert_eq!(saved["token"], original["token"]);
        assert_eq!(saved["server"], original["server"]);
        saved
    };

    let probe = set(&["--probe", "true"]);
    assert_eq!(probe["device"]["is_quota_probe"], true);
    assert_eq!(
        Path::new(probe["quota"]["Agy"].as_str().unwrap())
            .file_name()
            .unwrap(),
        if cfg!(windows) { "agy.exe" } else { "agy" }
    );
    let disabled = set(&["--probe", "false"]);
    assert_eq!(disabled["device"]["is_quota_probe"], false);
    assert!(disabled["quota"].is_null());

    let custom = home.path().join("custom agy");
    let command = set(&["--agy-command", custom.to_str().unwrap()]);
    assert_eq!(command["quota"]["Agy"], custom.to_str().unwrap());
    assert_eq!(command["device"]["is_quota_probe"], true);
    assert_eq!(set(&["--probe", "true"])["quota"], command["quota"]);
    assert_eq!(set(&["--hermes-pilot", "true"])["hermes_pilot"], true);
    assert_eq!(set(&["--hermes-pilot", "false"])["hermes_pilot"], false);
    let renamed = set(&["--device-name", "Renamed collector"]);
    assert_eq!(renamed["device"]["device_name"], "Renamed collector");
    assert_eq!(renamed["quota"], command["quota"]);
}

#[test]
fn config_set_stores_external_quota_age_and_multiple_settings() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    write_config(&config, "https://example.test/");
    successful_stdout(run(
        &config,
        home.path(),
        &["config", "set", "--quota-max-age", "900"],
    ));
    assert!(read_config(&config)["quota"].is_null());
    let external = home.path().join("external_quota.json");
    successful_stdout(run(
        &config,
        home.path(),
        &[
            "config",
            "set",
            "--external-quota",
            external.to_str().unwrap(),
            "--hermes-provider",
            "example,example-two",
            "--server",
            "https://new.example.test/base",
            "--token",
            "  replacement-token  ",
            "--bucket-seconds",
            "900",
        ],
    ));
    let saved = read_config(&config);
    assert_eq!(
        saved["quota"]["External"]["path"],
        external.to_str().unwrap()
    );
    assert_eq!(saved["quota"]["External"]["max_age"], 900);
    assert_eq!(saved["device"]["is_quota_probe"], true);
    assert_eq!(
        saved["hermes_provider"],
        serde_json::json!(["example", "example-two"])
    );
    assert_eq!(saved["server"], "https://new.example.test/base/");
    assert_eq!(saved["token"], "replacement-token");
    assert_eq!(saved["bucket_seconds"], 900);
    successful_stdout(run(
        &config,
        home.path(),
        &["config", "set", "--quota-max-age", "1800"],
    ));
    assert_eq!(read_config(&config)["quota"]["External"]["max_age"], 1800);
}

#[test]
fn config_set_rejects_empty_edits_and_tokens() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let original = write_config(&config, "https://example.test/");
    for (args, expected) in [
        (
            &["config", "set"][..],
            "following required arguments were not provided",
        ),
        (
            &["config", "set", "--device-name", "New", "--token", "  "][..],
            "ingest token must not be empty",
        ),
        (
            &[
                "config",
                "set",
                "--probe",
                "false",
                "--agy-command",
                "custom-agy",
            ][..],
            "cannot be combined with --probe false",
        ),
    ] {
        let output = run(&config, home.path(), args);
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected), "{error}");
        assert_eq!(read_config(&config), original);
    }
}

#[cfg(unix)]
struct TestScheduler<'a> {
    home: &'a Path,
    bin: std::path::PathBuf,
    calls: std::path::PathBuf,
    task_present: std::path::PathBuf,
    definition: std::path::PathBuf,
}

#[cfg(unix)]
impl<'a> TestScheduler<'a> {
    fn new(home: &'a Path) -> Self {
        use std::os::unix::fs::PermissionsExt;

        let bin = home.join("bin");
        fs::create_dir(&bin).unwrap();
        let fake_command = |name: &str, body: &str| {
            let path = bin.join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let definition = if cfg!(target_os = "macos") {
            fake_command("id", "printf '1234\\n'");
            fake_command(
                "launchctl",
                r#"printf '%s\n' "$1" >> "$CALL_LOG"
case $1 in
    print) [ -e "$TASK_PRESENT" ] ;;
    bootstrap) : > "$TASK_PRESENT" ;;
    bootout)
        if [ -n "$TEST_JOB_PGID" ]; then
            pgid=$(/bin/ps -p "$PPID" -o pgid=)
            [ "$((pgid))" != "$TEST_JOB_PGID" ] || exit 1
        fi
        /bin/rm "$TASK_PRESENT" ;;
    *) exit 1 ;;
esac"#,
            );
            home.join("Library/LaunchAgents/com.agy-fam.agent.plist")
        } else {
            fake_command("systemctl", r#"printf '%s\n' "$*" >> "$CALL_LOG""#);
            home.join("systemd/user/agy-agent.timer")
        };
        Self {
            home,
            bin,
            calls: home.join("calls"),
            task_present: home.join("active-schedule"),
            definition,
        }
    }

    fn run(&self, config: &Path, args: &[&str]) -> Output {
        use std::os::unix::process::CommandExt;

        let exe = env!("CARGO_BIN_EXE_agy-agent");
        let mut command = if cfg!(target_os = "macos") && args == ["sync"] {
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", "export TEST_JOB_PGID=$$; exec \"$@\"", "sh", exe])
                .process_group(0);
            command
        } else {
            Command::new(exe)
        };
        command
            .args(args)
            .arg("--config-dir")
            .arg(config)
            .env("HOME", self.home)
            .env("XDG_CONFIG_HOME", self.home)
            .env("PATH", &self.bin)
            .env("CALL_LOG", &self.calls)
            .env("TASK_PRESENT", &self.task_present)
            .env_remove("HERMES_HOME")
            .env_remove("ANTIGRAVITY_GEMINI_DIR")
            .env_remove("T3CODE_HOME")
            .output()
            .unwrap()
    }

    fn assert_interval(&self, minutes: u32) {
        let definition = fs::read_to_string(&self.definition).unwrap();
        let expected = if cfg!(target_os = "macos") {
            format!(
                "<key>StartInterval</key><integer>{}</integer>",
                minutes * 60
            )
        } else {
            format!("OnUnitInactiveSec={minutes}min")
        };
        assert!(definition.contains(&expected), "{definition}");
    }
}

#[cfg(unix)]
#[test]
fn sync_updates_the_platform_task_only_when_usage_interval_changes() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let scheduler = TestScheduler::new(home.path());
    let (server, worker) = policy_server(vec![
        ("usage", Some((5, 15))),
        ("usage", Some((5, 15))),
        ("usage", Some((5, 20))),
        ("usage", Some((7, 20))),
    ]);
    write_config(&config, &server);
    successful_stdout(scheduler.run(&config, &["config", "set", "schedule=true"]));
    scheduler.assert_interval(10);
    let initial_calls = fs::read(&scheduler.calls).unwrap();

    successful_stdout(scheduler.run(&config, &["sync"]));
    assert_eq!(read_state(&config)["sync_policy"], sync_policy(5, 15));
    scheduler.assert_interval(5);
    let updated_calls = fs::read(&scheduler.calls).unwrap();
    assert!(updated_calls.len() > initial_calls.len());
    let definition = fs::metadata(&scheduler.definition)
        .unwrap()
        .modified()
        .unwrap();

    for quota in [15, 20] {
        successful_stdout(scheduler.run(&config, &["sync"]));
        assert_eq!(read_state(&config)["sync_policy"], sync_policy(5, quota));
        assert_eq!(fs::read(&scheduler.calls).unwrap(), updated_calls);
        assert_eq!(
            fs::metadata(&scheduler.definition)
                .unwrap()
                .modified()
                .unwrap(),
            definition
        );
    }

    successful_stdout(scheduler.run(&config, &["sync"]));
    scheduler.assert_interval(7);
    assert_eq!(read_state(&config)["sync_policy"], sync_policy(7, 20));
    assert!(fs::read(&scheduler.calls).unwrap().len() > updated_calls.len());
    successful_stdout(scheduler.run(&config, &["config", "set", "schedule=false"]));
    successful_stdout(scheduler.run(&config, &["config", "set", "schedule=true"]));
    scheduler.assert_interval(7);
    worker.join().unwrap();
}

#[cfg(unix)]
#[test]
fn sync_updates_the_probe_task_for_a_shorter_quota_interval() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let scheduler = TestScheduler::new(home.path());
    let (server, worker) = policy_server(vec![
        ("usage", None),
        ("usage", Some((10, 3))),
        ("usage", Some((15, 3))),
        ("quota", None),
    ]);
    write_config(&config, &server);
    successful_stdout(scheduler.run(&config, &["sync"]));
    let state_path = config.join("state.json");
    let mut state = read_state(&config);
    let now = chrono::Utc::now();
    let recent_attempt = now.timestamp() - 60;
    state["last_quota_attempt"] = recent_attempt.into();
    fs::write(&state_path, state.to_string()).unwrap();
    let quota = home.path().join("quota.json");
    successful_stdout(scheduler.run(
        &config,
        &[
            "config",
            "set",
            "--external-quota",
            quota.to_str().unwrap(),
            "--schedule",
            "true",
        ],
    ));
    scheduler.assert_interval(10);

    // The file is absent while the probe is cooling down.
    successful_stdout(scheduler.run(&config, &["sync"]));
    scheduler.assert_interval(3);
    let calls = fs::read(&scheduler.calls).unwrap();
    let mut state = read_state(&config);
    assert_eq!(state["last_quota_attempt"], recent_attempt);
    assert_eq!(state["sync_policy"], sync_policy(10, 3));
    let status = successful_stdout(scheduler.run(&config, &["status"]));
    assert!(status.contains("usage_interval_minutes: 10"));
    assert!(status.contains("quota_interval_minutes: 3"));
    assert!(status.contains("wake_interval_minutes: 3"));

    state["last_quota_attempt"] = (now.timestamp() - 3 * 60).into();
    fs::write(&state_path, state.to_string()).unwrap();
    fs::write(
        &quota,
        serde_json::json!({
            "updatedAt": now.to_rfc3339(),
            "buckets": {"gemini_5h": {"remainingPct": 75}},
        })
        .to_string(),
    )
    .unwrap();
    successful_stdout(scheduler.run(&config, &["sync"]));
    assert_eq!(read_state(&config)["last_quota_sync"], now.timestamp());
    assert_eq!(fs::read(&scheduler.calls).unwrap(), calls);
    worker.join().unwrap();
}

#[cfg(unix)]
#[test]
fn config_set_reschedules_when_probe_changes_the_wake_interval() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let scheduler = TestScheduler::new(home.path());
    let (server, worker) = policy_server(vec![("usage", Some((10, 3)))]);
    write_config(&config, &server);
    successful_stdout(scheduler.run(&config, &["config", "set", "--schedule", "true"]));
    scheduler.assert_interval(10);
    let calls = fs::read(&scheduler.calls).unwrap();
    successful_stdout(scheduler.run(&config, &["sync"]));
    scheduler.assert_interval(10);
    assert_eq!(fs::read(&scheduler.calls).unwrap(), calls);

    successful_stdout(scheduler.run(&config, &["config", "set", "--probe", "true"]));
    scheduler.assert_interval(3);
    let calls = fs::read(&scheduler.calls).unwrap();
    successful_stdout(scheduler.run(
        &config,
        &["config", "set", "--probe", "true", "--schedule", "true"],
    ));
    assert_eq!(fs::read(&scheduler.calls).unwrap(), calls);

    successful_stdout(scheduler.run(&config, &["config", "set", "--probe", "false"]));
    scheduler.assert_interval(10);
    successful_stdout(scheduler.run(&config, &["config", "set", "--schedule", "false"]));
    let calls = fs::read(&scheduler.calls).unwrap();
    successful_stdout(scheduler.run(&config, &["config", "set", "--probe", "true"]));
    assert_eq!(fs::read(&scheduler.calls).unwrap(), calls);
    assert!(!scheduler.definition.exists());
    successful_stdout(scheduler.run(&config, &["config", "set", "--schedule", "true"]));
    scheduler.assert_interval(3);
    worker.join().unwrap();
}

#[cfg(unix)]
#[test]
fn reinitializing_a_scheduled_device_updates_only_a_changed_wake_interval() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let scheduler = TestScheduler::new(home.path());
    let (server, worker) = policy_server(vec![
        ("usage", None),
        ("usage", Some((10, 3))),
        ("usage", None),
        ("usage", None),
    ]);
    let init = ["init", "--server", &server, "--token", "synthetic-token"];
    let initialize =
        |flags: &[&str]| successful_stdout(scheduler.run(&config, &[&init[..], flags].concat()));
    initialize(&["--schedule"]);
    successful_stdout(scheduler.run(&config, &["sync"]));
    scheduler.assert_interval(10);

    initialize(&["--probe"]);
    scheduler.assert_interval(3);
    let calls = fs::read(&scheduler.calls).unwrap();
    initialize(&["--probe", "--schedule"]);
    assert_eq!(fs::read(&scheduler.calls).unwrap(), calls);
    worker.join().unwrap();
}

#[cfg(unix)]
#[test]
fn config_set_schedule_registers_and_removes_the_platform_task() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let original = write_config(&config, "https://example.test/");
    let scheduler = TestScheduler::new(home.path());
    let expected_calls = if cfg!(target_os = "macos") {
        "print\nbootstrap\nprint\nbootout\n"
    } else {
        "--user daemon-reload\n--user enable --now agy-agent.timer\n--user disable --now agy-agent.timer\n--user daemon-reload\n"
    };
    for (value, scheduled) in [("true", true), ("true", true), ("false", false)] {
        successful_stdout(scheduler.run(&config, &["config", "set", "--schedule", value]));
        let saved = read_config(&config);
        assert_eq!(saved["scheduled"], scheduled);
        assert_eq!(saved["device"], original["device"]);
        assert_eq!(saved["token"], original["token"]);
    }
    assert_eq!(fs::read_to_string(scheduler.calls).unwrap(), expected_calls);
}

fn accept_request(listener: &TcpListener) -> TcpStream {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(std::time::Instant::now() < deadline, "no request received");
                thread::sleep(Duration::from_millis(10));
            }
            Err(err) => panic!("{err}"),
        }
    };
    stream.set_nonblocking(false).unwrap();

    stream
}

fn serve_download(mut stream: TcpStream, path: &str, status: &str, body: &[u8]) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, format!("GET {path} HTTP/1.1\r\n"));
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
    }
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    stream.write_all(body).unwrap();
}

fn update_server(
    responses: Vec<(String, &'static str, Vec<u8>)>,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        for (path, status, body) in responses {
            serve_download(accept_request(&listener), &path, status, &body);
        }
    });
    (server, worker)
}

fn update_artifact() -> Option<String> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    match (os, arch) {
        ("macos" | "linux", "aarch64") => Some(format!("agy-agent-{os}-arm64")),
        ("macos" | "linux", "x86_64") => Some(format!("agy-agent-{os}-x86_64")),
        ("windows", "x86_64") => Some("agy-agent-windows-x86_64.exe".into()),
        _ => None,
    }
}

const MATCHING_HEALTH: &[u8] = concat!(
    r#"{"status":"ok","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#""}"#
)
.as_bytes();
const LEGACY_HEALTH: &[u8] = br#"{"status":"ok"}"#;

#[test]
fn update_check_reports_matching_versions_from_config() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let (server, worker) = update_server(vec![(
        "/healthz".into(),
        "200 OK",
        MATCHING_HEALTH.to_vec(),
    )]);
    write_config(&config, &server);
    let stdout = successful_stdout(run(&config, home.path(), &["update", "--check"]));
    worker.join().unwrap();
    assert!(stdout.contains(concat!("Local version: ", env!("CARGO_PKG_VERSION"))));
    assert!(stdout.contains(concat!("Server version: ", env!("CARGO_PKG_VERSION"))));
    assert!(stdout.contains("already up to date"));
}

#[test]
fn update_check_prefers_agent_version_over_server_version() {
    let home = tempfile::tempdir().unwrap();
    let body = concat!(
        r#"{"status":"ok","version":"9.9.9","agent_version":""#,
        env!("CARGO_PKG_VERSION"),
        r#""}"#
    )
    .as_bytes()
    .to_vec();
    let (server, worker) = update_server(vec![("/healthz".into(), "200 OK", body)]);
    let stdout = successful_stdout(run(
        &home.path().join("missing"),
        home.path(),
        &["update", "--server", &server, "--check"],
    ));
    worker.join().unwrap();
    assert!(stdout.contains(concat!("Server version: ", env!("CARGO_PKG_VERSION"))));
    assert!(stdout.contains("already up to date"));
}

#[test]
fn update_check_accepts_a_server_without_version() {
    let home = tempfile::tempdir().unwrap();
    let (server, worker) = update_server(vec![(
        "/base/healthz".into(),
        "200 OK",
        LEGACY_HEALTH.to_vec(),
    )]);
    let stdout = successful_stdout(run(
        &home.path().join("missing"),
        home.path(),
        &["update", "--server", &format!("{server}/base"), "--check"],
    ));
    worker.join().unwrap();
    assert!(stdout.contains("Server version: unknown"));
}

#[test]
fn update_replaces_a_target_with_the_downloaded_bytes() {
    let Some(artifact) = update_artifact() else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let target = home.path().join("test-agent.exe");
    fs::write(&target, b"old executable").unwrap();
    #[cfg(windows)]
    fs::write(target.with_extension("exe.old"), b"stale backup").unwrap();
    let (server, worker) = update_server(vec![
        ("/healthz".into(), "200 OK", MATCHING_HEALTH.to_vec()),
        (
            format!("/dl/{artifact}"),
            "200 OK",
            fs::read(env!("CARGO_BIN_EXE_agy-agent")).unwrap(),
        ),
    ]);
    write_config(&config, "https://ignored.example.test/");
    successful_stdout(run(
        &config,
        home.path(),
        &[
            "update",
            "--server",
            &server,
            "--force",
            "--target-path",
            target.to_str().unwrap(),
        ],
    ));
    worker.join().unwrap();
    assert_eq!(
        fs::read(&target).unwrap(),
        fs::read(env!("CARGO_BIN_EXE_agy-agent")).unwrap()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(target).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 2);
    }
    #[cfg(windows)]
    assert_eq!(
        fs::read(target.with_extension("exe.old")).unwrap(),
        b"old executable"
    );
}

#[test]
fn update_preserves_the_target_when_the_artifact_is_missing() {
    let Some(artifact) = update_artifact() else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let target = home.path().join("test-agent.exe");
    fs::write(&target, b"old executable").unwrap();
    let (server, worker) = update_server(vec![
        ("/healthz".into(), "200 OK", LEGACY_HEALTH.to_vec()),
        (
            format!("/dl/{artifact}"),
            "404 Not Found",
            br#"{"error":"artifact is unavailable"}"#.to_vec(),
        ),
    ]);
    let output = run(
        &home.path().join("missing"),
        home.path(),
        &[
            "update",
            "--server",
            &server,
            "--target-path",
            target.to_str().unwrap(),
        ],
    );
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("HTTP 404 Not Found: artifact is unavailable"),
        "{error}"
    );
    worker.join().unwrap();
    assert_eq!(fs::read(target).unwrap(), b"old executable");
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
}

#[test]
fn update_rejects_an_empty_artifact() {
    let Some(artifact) = update_artifact() else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let target = home.path().join("test-agent.exe");
    fs::write(&target, b"old executable").unwrap();
    let (server, worker) = update_server(vec![
        ("/healthz".into(), "200 OK", LEGACY_HEALTH.to_vec()),
        (format!("/dl/{artifact}"), "200 OK", b"".to_vec()),
    ]);
    let output = run(
        &home.path().join("missing"),
        home.path(),
        &[
            "update",
            "--server",
            &server,
            "--target-path",
            target.to_str().unwrap(),
        ],
    );
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("downloaded agent is empty"), "{error}");
    worker.join().unwrap();
    assert_eq!(fs::read(target).unwrap(), b"old executable");
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
}

#[test]
fn default_init_skips_hermes_oauth_usage() {
    let (sync, status) = sync_hermes(&[]);
    assert_eq!(sync["buckets"], serde_json::json!([]));
    assert!(status.contains("hermes (family agy): skipped (placeholder)"));
    assert!(status.contains("hermes-pilot (independent oauth): disabled"));
}

#[test]
fn pilot_opt_in_uploads_oauth_usage_under_its_own_source() {
    let (sync, status) = sync_hermes(&["--hermes-pilot"]);
    let buckets = sync["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0]["source"], "hermes-pilot");
    assert_eq!(buckets[0]["model"], "example-model");
    assert_eq!(buckets[0]["input_tokens"], 10);
    assert!(status.contains("hermes (family agy): skipped (placeholder)"));
    assert!(status.contains("hermes-pilot (independent oauth): enabled"));
}

#[test]
fn pilot_provider_override_keeps_the_independent_source() {
    let (sync, _) = sync_hermes(&["--hermes-pilot", "--hermes-provider", "example-provider"]);
    let buckets = sync["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0]["source"], "hermes-pilot");
    assert_eq!(buckets[0]["model"], "custom-model");
}

#[test]
fn init_trims_token_before_requesting_and_saving() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let request_thread = thread::spawn(move || {
        for _ in 0..2 {
            request(listener.accept().unwrap().0, false);
        }
    });
    for _ in 0..2 {
        let init = run(
            &config,
            home.path(),
            &[
                "init",
                "--server",
                &server,
                "--token",
                " \t synthetic-token \r\n",
            ],
        );
        assert!(
            init.status.success(),
            "{}",
            String::from_utf8_lossy(&init.stderr)
        );
    }
    request_thread.join().unwrap();
    let saved: serde_json::Value =
        serde_json::from_reader(fs::File::open(config.join("config.json")).unwrap()).unwrap();
    assert_eq!(saved["token"], "synthetic-token");
}

#[test]
fn cli_initializes_previews_syncs_and_uninstalls() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let logs = home
        .path()
        .join(".gemini/antigravity-cli/brain/example/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(
        logs.join("transcript.jsonl"),
        include_bytes!("../../../tests/fixtures/transcript.jsonl"),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let requests = thread::spawn(move || {
        (0..5)
            .map(|index| request(listener.accept().unwrap().0, index == 1))
            .collect::<Vec<_>>()
    });
    let init = run(
        &config,
        home.path(),
        &["init", "--server", &server, "--token", "synthetic-token"],
    );
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let before = fs::read_dir(&config).unwrap().count();
    let dry_run = run(&config, home.path(), &["sync", "--dry-run"]);
    assert!(
        dry_run.status.success(),
        "{}",
        String::from_utf8_lossy(&dry_run.stderr)
    );
    assert!(String::from_utf8_lossy(&dry_run.stdout).contains("example-model"));
    assert_eq!(fs::read_dir(&config).unwrap().count(), before);
    let failed = run(&config, home.path(), &["sync"]);
    assert!(!failed.status.success());
    let error = String::from_utf8(failed.stderr).unwrap();
    assert!(
        error.contains("HTTP 503 Service Unavailable: try again later"),
        "{error}"
    );
    assert!(run(&config, home.path(), &["sync"]).status.success());
    assert!(run(&config, home.path(), &["sync"]).status.success());
    fs::write(logs.join("transcript.jsonl"), b"\n").unwrap();
    assert!(run(&config, home.path(), &["sync"]).status.success());
    let requests = requests.join().unwrap();
    assert_eq!(requests[0]["buckets"], serde_json::json!([]));
    assert_eq!(requests[1]["buckets"][0]["request_count"], 2);
    assert_eq!(requests[2]["buckets"], requests[1]["buckets"]);
    assert_eq!(requests[3]["buckets"], serde_json::json!([]));
    assert_eq!(requests[4]["buckets"][0]["request_count"], 0);
    assert_eq!(
        requests[4]["buckets"][0]["bucket_start"],
        requests[1]["buckets"][0]["bucket_start"]
    );
    assert_eq!(requests[0]["device"], requests[1]["device"]);
    assert!(run(&config, home.path(), &["status"]).status.success());
    assert!(run(&config, home.path(), &["uninstall"]).status.success());
    assert!(!config.join("config.json").exists());
}

#[test]
fn config_set_controls_auto_update_for_legacy_configs() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    write_config(&config, "https://example.test/");
    let cli = |args: &[&str]| successful_stdout(run(&config, home.path(), args));
    assert!(cli(&["status"]).contains("auto_update: true"));
    for (key, enabled) in [
        ("auto_update", false),
        ("auto-update", true),
        ("--auto-update", false),
    ] {
        cli(&["config", "set", key, &enabled.to_string()]);
        assert_eq!(read_config(&config)["auto_update"], enabled);
        assert!(cli(&["status"]).contains(&format!("auto_update: {enabled}")));
    }
}

#[cfg(unix)]
#[test]
fn manual_update_checks_version_and_exit_status_before_replacement() {
    let Some(artifact) = update_artifact() else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let target = home.path().join("collector");
    let wrong: &[u8] = b"#!/bin/sh\necho agy-agent 8.0.0\n";
    for script in [
        wrong,
        b"#!/bin/sh\necho agy-agent 9.0.0\nexit 1\n",
        b"#!/bin/sh\necho agy-agent 9.0.0\nhead -c 8192 /dev/zero\n",
    ] {
        fs::write(&target, b"original").unwrap();
        let (server, worker) = update_server(vec![
            (
                "/healthz".into(),
                "200 OK",
                br#"{"version":"9.0.0"}"#.to_vec(),
            ),
            (format!("/dl/{artifact}"), "200 OK", script.to_vec()),
        ]);
        let output = run(
            home.path(),
            home.path(),
            &[
                "update",
                "--server",
                &server,
                "--target-path",
                target.to_str().unwrap(),
            ],
        );
        worker.join().unwrap();
        assert!(!output.status.success());
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
    }
}

fn sync_with_update(
    home: &Path,
    version: &str,
    enabled: bool,
    download: Option<(&'static str, &'static [u8])>,
) -> Output {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = home.join("collector");
    let server = format!("http://{}", listener.local_addr().unwrap());
    if config.exists() {
        successful_stdout(run(&config, home, &["config", "set", "server", &server]));
    } else {
        write_config(&config, &server);
    }
    let mut policy = sync_policy(5, 10);
    policy["auto_update"] = enabled.into();
    policy["agent_version"] = version.into();
    let state_dir = config.clone();
    let worker = thread::spawn(move || {
        ingest_with_policy(
            accept_request(&listener),
            "usage",
            false,
            Some(policy.clone()),
        );
        if let Some((status, body)) = download {
            let stream = accept_request(&listener);
            let state = read_state(&state_dir);
            assert_eq!(state["last_update_target_version"], policy["agent_version"]);
            assert!(state["last_update_attempt_at"].is_i64());
            serve_download(
                stream,
                &format!("/dl/{}", update_artifact().unwrap()),
                status,
                body,
            );
        }
    });
    let exe = home.join("agy-agent.exe");
    if !exe.exists() {
        fs::copy(env!("CARGO_BIN_EXE_agy-agent"), &exe).unwrap();
    }
    let output = run_exe(&exe, &config, home, &["sync"]);
    worker.join().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Sync complete"));
    output
}

#[test]
fn sync_requires_both_switches_and_a_newer_version() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    #[cfg(windows)]
    fs::write(home.path().join("agy-agent.exe.old"), b"stale").unwrap();
    for (version, enabled) in [
        (env!("CARGO_PKG_VERSION"), true),
        ("0.0.1", true),
        ("9.0.0", false),
        ("9.0", true),
    ] {
        let output = sync_with_update(home.path(), version, enabled, None);
        assert!(output.stderr.is_empty());
        assert!(read_state(&config)["last_update_attempt_at"].is_null());
    }
    #[cfg(windows)]
    assert!(!home.path().join("agy-agent.exe.old").exists());
    successful_stdout(run(
        &config,
        home.path(),
        &["config", "set", "auto_update", "false"],
    ));
    assert!(sync_with_update(home.path(), "9.0.0", true, None)
        .stderr
        .is_empty());
    assert!(read_state(&config)["last_update_attempt_at"].is_null());
}

#[test]
fn sync_warns_on_missing_artifact_then_skips_the_same_version() {
    if update_artifact().is_none() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let output = sync_with_update(
        home.path(),
        "9.0.0",
        true,
        Some(("404 Not Found", br#"{"error":"missing\nartifact"}"#)),
    );
    let warning = String::from_utf8(output.stderr).unwrap();
    assert_eq!(warning.lines().count(), 1);
    assert!(warning.contains("404"), "{warning}");
    assert!(sync_with_update(home.path(), "9.0.0", true, None)
        .stderr
        .is_empty());

    let config = home.path().join("collector");
    let mut state = read_state(&config);
    state["last_update_attempt_at"] = (chrono::Utc::now().timestamp() - 3600).into();
    fs::write(config.join("state.json"), state.to_string()).unwrap();
    let retry = sync_with_update(home.path(), "9.0.0", true, Some(("404 Not Found", b"")));
    assert!(String::from_utf8_lossy(&retry.stderr).contains("404"));
}

#[cfg(unix)]
#[test]
fn sync_times_out_a_hung_self_check_without_replacing_the_agent() {
    if update_artifact().is_none() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let output = sync_with_update(
        home.path(),
        "9.0.0",
        true,
        Some(("200 OK", b"#!/bin/sh\nexec sleep 10\n")),
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("timed out"),
        "{output:?}"
    );
    assert_eq!(
        fs::read(home.path().join("agy-agent.exe")).unwrap(),
        fs::read(env!("CARGO_BIN_EXE_agy-agent")).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn sync_rejects_wrong_version_then_installs_a_different_target_immediately() {
    if update_artifact().is_none() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let exe = home.path().join("agy-agent.exe");
    let script = b"#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho agy-agent 9.0.1\n";
    let output = sync_with_update(home.path(), "9.0.0", true, Some(("200 OK", script)));
    let warning = String::from_utf8(output.stderr).unwrap();
    assert_eq!(warning.lines().count(), 1);
    assert!(warning.contains("version mismatch"), "{warning}");
    assert_eq!(
        fs::read(&exe).unwrap(),
        fs::read(env!("CARGO_BIN_EXE_agy-agent")).unwrap()
    );
    let output = sync_with_update(home.path(), "9.0.1", true, Some(("200 OK", script)));
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(fs::read(&exe).unwrap(), script);
}
