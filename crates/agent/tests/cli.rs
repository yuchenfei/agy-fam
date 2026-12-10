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
    Command::new(env!("CARGO_BIN_EXE_agy-agent"))
        .arg("--config-dir")
        .arg(config)
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("LOCALAPPDATA", home)
        .env_remove("HERMES_HOME")
        .env_remove("ANTIGRAVITY_GEMINI_DIR")
        .output()
        .unwrap()
}

fn request(mut stream: TcpStream, fail: bool) -> serde_json::Value {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("POST /api/v1/ingest/usage "), "{line}");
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
    let count = json["buckets"].as_array().unwrap().len();
    let reply = if fail {
        r#"{"error":"try again later"}"#.to_owned()
    } else {
        format!(r#"{{"accepted_buckets":{count}}}"#)
    };
    let status = if fail {
        "503 Service Unavailable"
    } else {
        "200 OK"
    };
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", reply.len(), reply).unwrap();
    json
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
#[test]
fn config_set_schedule_registers_and_removes_the_platform_task() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("collector");
    let original = write_config(&config, "https://example.test/");
    let bin = home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let fake_command = |name: &str, body: &str| {
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let expected_calls = if cfg!(target_os = "macos") {
        fake_command("id", "printf '1234\\n'");
        fake_command(
            "launchctl",
            r#"printf '%s\n' "$1" >> "$CALL_LOG"
case $1 in
    print) [ -e "$TASK_PRESENT" ] ;;
    bootstrap) : > "$TASK_PRESENT" ;;
    bootout) /bin/rm "$TASK_PRESENT" ;;
    *) exit 1 ;;
esac"#,
        );
        "print\nbootstrap\nprint\nbootout\n"
    } else {
        fake_command("systemctl", r#"printf '%s\n' "$*" >> "$CALL_LOG""#);
        "--user daemon-reload\n--user enable --now agy-agent.timer\n--user disable --now agy-agent.timer\n--user daemon-reload\n"
    };
    let log = home.path().join("calls");
    for (value, scheduled) in [("true", true), ("true", true), ("false", false)] {
        successful_stdout(
            Command::new(env!("CARGO_BIN_EXE_agy-agent"))
                .args(["config", "set", "--schedule", value, "--config-dir"])
                .arg(&config)
                .env("HOME", home.path())
                .env("XDG_CONFIG_HOME", home.path())
                .env("PATH", &bin)
                .env("CALL_LOG", &log)
                .env("TASK_PRESENT", home.path().join("active-schedule"))
                .output()
                .unwrap(),
        );
        let saved = read_config(&config);
        assert_eq!(saved["scheduled"], scheduled);
        assert_eq!(saved["device"], original["device"]);
        assert_eq!(saved["token"], original["token"]);
    }
    assert_eq!(fs::read_to_string(log).unwrap(), expected_calls);
}

fn update_server(
    responses: Vec<(String, &'static str, &'static [u8])>,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        for (path, status, body) in responses {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(std::time::Instant::now() < deadline, "no request to {path}");
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(err) => panic!("{err}"),
                }
            };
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
    let (server, worker) = update_server(vec![("/healthz".into(), "200 OK", MATCHING_HEALTH)]);
    write_config(&config, &server);
    let stdout = successful_stdout(run(&config, home.path(), &["update", "--check"]));
    worker.join().unwrap();
    assert!(stdout.contains(concat!("Local version: ", env!("CARGO_PKG_VERSION"))));
    assert!(stdout.contains(concat!("Server version: ", env!("CARGO_PKG_VERSION"))));
    assert!(stdout.contains("already up to date"));
}

#[test]
fn update_check_accepts_a_server_without_version() {
    let home = tempfile::tempdir().unwrap();
    let (server, worker) = update_server(vec![("/base/healthz".into(), "200 OK", LEGACY_HEALTH)]);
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
    let (server, worker) = update_server(vec![
        ("/healthz".into(), "200 OK", MATCHING_HEALTH),
        (
            format!("/dl/{artifact}"),
            "200 OK",
            b"synthetic new executable",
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
    assert_eq!(fs::read(&target).unwrap(), b"synthetic new executable");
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
        ("/healthz".into(), "200 OK", LEGACY_HEALTH),
        (
            format!("/dl/{artifact}"),
            "404 Not Found",
            br#"{"error":"artifact is unavailable"}"#,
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
        ("/healthz".into(), "200 OK", LEGACY_HEALTH),
        (format!("/dl/{artifact}"), "200 OK", b""),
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
