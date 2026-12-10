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
