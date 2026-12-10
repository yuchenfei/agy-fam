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
    for pattern in ["--server", "--token", "--os", "/dl/agy-agent-"] {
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
    for pattern in ["-Server", "-Token", "/dl/agy-agent-windows-x86_64.exe"] {
        assert!(script.contains(pattern), "missing {pattern}");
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
