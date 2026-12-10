use std::{io::ErrorKind, path::Path as FilePath};

use axum::{
    extract::{rejection::PathRejection, Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::json;

use crate::App;

const ARTIFACTS: [&str; 5] = [
    "agy-agent-macos-arm64",
    "agy-agent-macos-x86_64",
    "agy-agent-linux-x86_64",
    "agy-agent-linux-arm64",
    "agy-agent-windows-x86_64.exe",
];

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/dl", get(download_not_found))
        .route("/dl/", get(download_not_found))
        .route("/dl/{*artifact}", get(download))
        .route("/install.sh", get(install_sh))
        .route("/install.ps1", get(install_ps1))
}

async fn install_sh(State(app): State<App>) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8")],
        include_str!("install.sh").replacen("__PUBLIC_URL__", &bash_quote(&app.public_url), 1),
    )
}

async fn install_ps1(State(app): State<App>) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        include_str!("install.ps1").replacen(
            "__PUBLIC_URL__",
            &powershell_quote(&app.public_url),
            1,
        ),
    )
}

pub(crate) fn bash_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub(crate) fn powershell_quote(value: &str) -> String {
    format!(
        "'{}'",
        value
            .replace('\'', "''")
            .replace('‘', "‘‘")
            .replace('’', "’’")
    )
}

async fn download_not_found() -> Response {
    json_error(StatusCode::NOT_FOUND, "not found")
}

async fn download(
    State(app): State<App>,
    artifact: Result<Path<String>, PathRejection>,
) -> Response {
    let Ok(Path(artifact)) = artifact else {
        return download_not_found().await;
    };
    if !ARTIFACTS.contains(&artifact.as_str()) {
        return download_not_found().await;
    }

    match read_binary(&app.binaries_dir.join(&artifact)).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{artifact}\""),
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(error) if error.kind() == ErrorKind::NotFound => json_error(
            StatusCode::NOT_FOUND,
            &format!(
                "{artifact} is unavailable. Ask an administrator to place it in BINARIES_DIR."
            ),
        ),
        Err(error) => {
            eprintln!("Could not read distribution artifact {artifact}: {error}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "internal server error")
        }
    }
}

async fn read_binary(path: &FilePath) -> std::io::Result<Vec<u8>> {
    if !tokio::fs::symlink_metadata(path).await?.is_file() {
        return Err(ErrorKind::NotFound.into());
    }
    tokio::fs::read(path).await
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
