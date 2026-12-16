mod account;
mod admin;
mod auth;
mod capacity;
mod dashboard;
mod db;
mod distribution;
mod error;
mod ingest;
mod pricing;

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
};

use axum::{
    extract::{rejection::JsonRejection, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
pub use pricing::PricingCatalog;
use protocol::{MemberIdentity, Role};
use serde_json::json;
use tokio::sync::{RwLock, Semaphore};

pub use db::{BootstrapAdmin, Database, GeneratedAdminTokens};
pub use error::Error;

use db::token_hash;

const COOKIE_NAME: &str = "agy_session";
const SESSION_SECONDS: i64 = 30 * 24 * 60 * 60;

type Body<T> = Result<Json<T>, JsonRejection>;

#[derive(Clone)]
struct App {
    pricing: Arc<RwLock<PricingCatalog>>,
    db: Arc<Mutex<Database>>,
    public_url: Arc<str>,
    binaries_dir: Arc<Path>,
    login_limits: Arc<Mutex<auth::LoginLimits>>,
    password_workers: Arc<Semaphore>,
}

pub fn router(db: Database, public_url: &str) -> Router {
    router_with_binaries_dir(db, public_url, PathBuf::from("data/binaries"))
}

pub fn router_with_binaries_dir(db: Database, public_url: &str, binaries_dir: PathBuf) -> Router {
    router_with_pricing(db, public_url, binaries_dir, Arc::default())
}

pub fn router_with_pricing(
    db: Database,
    public_url: &str,
    binaries_dir: PathBuf,
    pricing: Arc<RwLock<PricingCatalog>>,
) -> Router {
    let app = App {
        pricing,
        db: Arc::new(Mutex::new(db)),
        public_url: public_url.trim_end_matches('/').into(),
        binaries_dir: binaries_dir.into(),
        login_limits: Arc::default(),
        password_workers: Arc::new(Semaphore::new(2)),
    };
    let api = Router::new()
        .route("/account/setup", post(auth::setup))
        .route("/account/profile", patch(account::profile))
        .route("/account/password", post(account::change_password))
        .route("/account/devices", get(account::devices))
        .route(
            "/account/rotate-ingest-token",
            post(account::rotate_ingest_token),
        )
        .route("/auth/me", get(auth_me))
        .route("/dashboard/summary", get(dashboard::summary))
        .route("/dashboard/me", get(dashboard::me))
        .route("/dashboard/install-guide", get(dashboard::install_guide))
        .route(
            "/admin/members",
            get(admin::members).post(admin::create_member),
        )
        .route("/admin/members/{id}", patch(admin::update_member))
        .route("/admin/members/{id}/reset-login", post(admin::reset_login))
        .route(
            "/admin/members/{id}/rotate-ingest-token",
            post(admin::rotate_ingest_token),
        )
        .route("/admin/devices", get(admin::devices))
        .route(
            "/admin/settings",
            get(admin::get_settings).patch(admin::update_settings),
        )
        .route_layer(middleware::from_fn_with_state(app.clone(), web_session))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(logout))
        .route("/ingest/usage", post(ingest::usage))
        .route("/ingest/quota", post(ingest::quota))
        .layer(middleware::map_response(no_store));
    Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", api)
        .merge(distribution::routes())
        .fallback(serve_web)
        .with_state(app)
}

async fn healthz(State(app): State<App>) -> Json<serde_json::Value> {
    let mut payload = json!({
        "status": "ok",
        "version": VERSION,
        "build_id": BUILD_ID.as_str(),
        "repository": env!("CARGO_PKG_REPOSITORY"),
    });
    if let Some(agent_version) = distribution::read_agent_version(&app.binaries_dir).await {
        payload["agent_version"] = json!(agent_version);
    }
    Json(payload)
}

#[derive(rust_embed::RustEmbed)]
#[folder = "../../web/dist/"]
struct WebAssets;

const VERSION: &str = env!("CARGO_PKG_VERSION");
static BUILD_ID: LazyLock<String> = LazyLock::new(|| {
    WebAssets::get("index.html").map_or_else(
        || VERSION.to_owned(),
        |index| {
            format!(
                "{VERSION}-{}",
                hex::encode(&index.metadata.sha256_hash()[..6])
            )
        },
    )
});

async fn serve_web(method: Method, uri: Uri) -> Response {
    let path = uri.path();
    if path == "/api" || path.starts_with("/api/") {
        return no_store(
            (StatusCode::NOT_FOUND, Json(json!({"error": "not found"}))).into_response(),
        )
        .await;
    }
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::NOT_FOUND.into_response();
    }

    let path = path.trim_start_matches('/');
    let (path, asset) = match WebAssets::get(path) {
        Some(asset) => (path, asset),
        None => match WebAssets::get("index.html") {
            Some(asset) => ("index.html", asset),
            None => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let mut response = ([(header::CONTENT_TYPE, mime.as_ref())], asset.data).into_response();
    if path == "index.html" {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    response
}

async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert("x-app-build", HeaderValue::from_static(&BUILD_ID));
    response
        .headers_mut()
        .insert("x-app-version", HeaderValue::from_static(VERSION));
    response
}

// A single request can verify twice around asynchronous password work.
#[derive(Clone)]
struct WebSession {
    hash: String,
    renewed: Arc<AtomicBool>,
}

async fn web_session(
    State(app): State<App>,
    mut request: axum::extract::Request,
    next: middleware::Next,
) -> Result<Response, Error> {
    let token = session_cookie(request.headers())
        .ok_or(Error::Unauthorized)?
        .to_owned();
    let session = WebSession {
        hash: token_hash(&token),
        renewed: Arc::default(),
    };
    request.extensions_mut().insert(session.clone());
    let mut response = next.run(request).await;
    if session.renewed.load(Ordering::Relaxed) {
        response.headers_mut().insert(
            header::SET_COOKIE,
            app.cookie_header(&token, SESSION_SECONDS),
        );
    }
    Ok(response)
}

impl App {
    async fn run<T, F>(&self, work: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Database) -> Result<T, Error> + Send + 'static,
    {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || work(&mut *db.lock().map_err(|_| Error::Worker)?))
            .await
            .map_err(|_| Error::Worker)?
    }

    async fn web<T, F>(&self, session: &WebSession, admin: bool, work: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Database, MemberIdentity) -> Result<T, Error> + Send + 'static,
    {
        let session = session.clone();
        self.run(move |db| {
            let (member, renewed) = db.verify_session(&session.hash)?;
            if renewed {
                session.renewed.store(true, Ordering::Relaxed);
            }
            if admin && member.role != Role::Admin {
                return Err(Error::Forbidden);
            }
            work(db, member)
        })
        .await
    }

    fn cookie_header(&self, token: &str, age: i64) -> HeaderValue {
        let secure = if self.public_url.starts_with("https://") {
            "; Secure"
        } else {
            ""
        };
        HeaderValue::from_str(&format!(
            "{COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={age}{secure}"
        ))
        .unwrap()
    }
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == COOKIE_NAME && !value.is_empty()).then_some(value))
}

fn body<T>(json: Body<T>) -> Result<T, Error> {
    json.map(|Json(value)| value)
        .map_err(|err| Error::BadRequest(err.body_text()))
}

async fn logout(State(app): State<App>, headers: HeaderMap) -> Result<Response, Error> {
    if let Some(token) = session_cookie(&headers) {
        let hash = token_hash(token);
        app.run(move |db| {
            db.conn
                .execute("DELETE FROM sessions WHERE token_hash = ?1", [hash])?;
            Ok(())
        })
        .await?;
    }
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, app.cookie_header("", 0))],
    )
        .into_response())
}

async fn auth_me(
    State(app): State<App>,
    axum::Extension(session): axum::Extension<WebSession>,
) -> Result<Json<MemberIdentity>, Error> {
    app.web(&session, false, |_, member| Ok(Json(member))).await
}

#[cfg(test)]
mod static_tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;

    async fn get_path(path: &str) -> (StatusCode, String, String) {
        let directory = tempfile::tempdir().unwrap();
        let (db, _) = Database::open(
            directory.path().join("test.db"),
            BootstrapAdmin {
                name: "Test admin".into(),
                web_token: None,
                ingest_token: None,
            },
        )
        .unwrap();
        let response = router(db, "http://localhost")
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|header| header.to_str().unwrap().to_owned())
            .unwrap_or_default();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (
            status,
            content_type,
            String::from_utf8(bytes.to_vec()).unwrap(),
        )
    }

    #[tokio::test]
    async fn serves_the_application_shell_for_root_and_spa_paths() {
        for path in ["/", "/me"] {
            let (status, content_type, body) = get_path(path).await;
            assert_eq!(status, StatusCode::OK);
            assert!(
                content_type.starts_with("text/html"),
                "{path}: {content_type}"
            );
            assert!(body.contains("id=\"root\""), "{path}");
        }
    }

    #[tokio::test]
    async fn unknown_api_paths_return_json_404() {
        for path in ["/api/v1/nonexistent", "/api/v2/nonexistent"] {
            let (status, content_type, body) = get_path(path).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(content_type, "application/json", "{path}");
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&body).unwrap(),
                json!({"error": "not found"})
            );
        }
    }
}
