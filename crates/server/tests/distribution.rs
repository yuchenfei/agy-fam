use std::{io::Write, process::Command};

use axum::{
    body::{to_bytes, Body},
    http::{header, Request, StatusCode},
    response::Response,
    Router,
};
use server::{router_with_binaries_dir, BootstrapAdmin, Database};
use tempfile::TempDir;
use tower::ServiceExt;

fn app() -> (TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Database::open(
        dir.path().join("test.db"),
        BootstrapAdmin {
            name: "Test admin".into(),
            web_token: None,
            ingest_token: None,
        },
    )
    .unwrap();
    let router = router_with_binaries_dir(db, "https://family.example", dir.path().join("release"));
    (dir, router)
}

async fn get(app: &Router, path: &str) -> Response {
    app.clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn shell_installer_matches_dashboard_arguments() {
    let (_dir, app) = app();
    let response = get(&app, "/install.sh").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/x-shellscript; charset=utf-8"
    );
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let script = std::str::from_utf8(&bytes).unwrap();
    for pattern in [
        "server='https://family.example'",
        "--server",
        "--token",
        "--os",
        "/dl/agy-agent-",
        "read -r -s -p 'Ingest token: ' token",
        "/dev/tty",
        "tr -d '[:space:]'",
    ] {
        assert!(script.contains(pattern), "missing {pattern}");
    }

    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&bytes).unwrap();
    let result = Command::new("bash")
        .arg("-n")
        .arg(file.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[tokio::test]
async fn powershell_installer_matches_dashboard_arguments() {
    let (_dir, app) = app();
    let response = get(&app, "/install.ps1").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let script = std::str::from_utf8(&bytes).unwrap();
    for pattern in [
        "$Server = 'https://family.example'",
        "[string]$Token",
        "Read-Host 'Ingest token' -AsSecureString",
        "$Token.Trim()",
        "[switch]$Probe",
        "[switch]$NoSchedule",
        "/dl/agy-agent-windows-x86_64.exe",
    ] {
        assert!(script.contains(pattern), "missing {pattern}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn shell_installer_passes_default_server_and_probe_arguments() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let (dir, app) = app();
    let bytes = to_bytes(get(&app, "/install.sh").await.into_body(), usize::MAX)
        .await
        .unwrap();
    let script = dir.path().join("install.sh");
    fs::write(&script, bytes).unwrap();
    let bin = dir.path().join("probe bin");
    fs::create_dir(&bin).unwrap();
    let curl = r#"#!/bin/bash
set -eu
[[ $1 == -fsSL && $2 == -o && $4 == -- ]]
printf '%s\n' "$5" > "$CAPTURE_DIR/url"
cat > "$3" <<'AGENT'
#!/bin/bash
printf '%s\n' "$@" >> "$CAPTURE_DIR/args"
AGENT
"#;
    let uname = "#!/bin/bash\ncase $1 in -s) echo Linux ;; -m) echo aarch64 ;; esac\n";
    for (name, contents) in [("curl", curl), ("agy", "#!/bin/bash\n"), ("uname", uname)] {
        let path = bin.join(name);
        fs::write(&path, contents).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut paths = vec![bin.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let agy = bin.join("agy");
    let args_file = dir.path().join("args");
    for (extra, server, os, probe) in [
        (
            vec![],
            "https://family.example",
            "linux",
            agy.to_str().unwrap(),
        ),
        (
            vec![
                "--agy-command",
                "/custom path/agy",
                "--server",
                "https://override.example/",
                "--os",
                "macos",
            ],
            "https://override.example",
            "macos",
            "/custom path/agy",
        ),
    ] {
        fs::write(&args_file, "").unwrap();
        let output = Command::new("bash")
            .arg(&script)
            .args([
                "--token",
                " \t synthetic-token \r\n",
                "--probe",
                "--no-schedule",
            ])
            .args(extra)
            .env("HOME", dir.path())
            .env("CAPTURE_DIR", dir.path())
            .env("PATH", std::env::join_paths(&paths).unwrap())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("url"))
                .unwrap()
                .trim_end(),
            format!("{server}/dl/agy-agent-{os}-arm64")
        );
        assert_eq!(
            fs::read_to_string(&args_file)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            [
                "init",
                "--server",
                server,
                "--token",
                "synthetic-token",
                "--probe",
                "--agy-command",
                probe,
                "sync"
            ]
        );
    }
}

async fn assert_json_not_found(response: Response) -> serde_json::Value {
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn invalid_download_paths_return_json_404() {
    let (_dir, app) = app();
    for path in [
        "/dl/unknown",
        "/dl/..%2Fetc%2Fpasswd",
        "/dl/%FF",
        "/dl/nested/agy-agent-macos-arm64",
        "/dl/",
        "/dl",
    ] {
        let response = get(&app, path).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert_json_not_found(response).await;
    }
}

#[tokio::test]
async fn missing_artifact_explains_how_to_publish_it() {
    let (_dir, app) = app();
    let artifact = "agy-agent-macos-arm64";
    let response = get(&app, &format!("/dl/{artifact}")).await;
    let body = assert_json_not_found(response).await;
    let message = body["error"].as_str().unwrap();
    assert!(message.contains("BINARIES_DIR"));
    assert!(message.contains(artifact));
}

#[tokio::test]
async fn serves_published_artifacts_as_binary_attachments() {
    let (dir, app) = app();
    let binaries_dir = dir.path().join("release");
    std::fs::create_dir(&binaries_dir).unwrap();
    let bytes = b"\x00agy-agent\xff\n";
    for artifact in [
        "agy-agent-macos-arm64",
        "agy-agent-macos-x86_64",
        "agy-agent-linux-x86_64",
        "agy-agent-linux-arm64",
        "agy-agent-windows-x86_64.exe",
    ] {
        std::fs::write(binaries_dir.join(artifact), bytes).unwrap();
        let response = get(&app, &format!("/dl/{artifact}")).await;
        assert_eq!(response.status(), StatusCode::OK, "{artifact}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/octet-stream"
        );
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            format!("attachment; filename=\"{artifact}\"")
        );
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], bytes);
    }
}
