mod admin;
mod dashboard;
mod db;
mod error;
mod ingest;

use std::sync::{Arc, Mutex};

use axum::{
    extract::{rejection::JsonRejection, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
use protocol::{LoginRequest, LoginResponse, MemberIdentity, Role};
use serde_json::json;

pub use db::{BootstrapAdmin, Database, GeneratedAdminTokens};
pub use error::Error;

use db::{now, random_token, token_hash, Session};

const COOKIE_NAME: &str = "agy_session";
const SESSION_SECONDS: i64 = 7 * 24 * 60 * 60;

type Body<T> = Result<Json<T>, JsonRejection>;

#[derive(Clone)]
struct App {
    db: Arc<Mutex<Database>>,
    public_url: Arc<str>,
}

pub fn router(db: Database, public_url: &str) -> Router {
    let app = App {
        db: Arc::new(Mutex::new(db)),
        public_url: public_url.trim_end_matches('/').into(),
    };
    let api = Router::new()
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(auth_me))
        .route("/ingest/usage", post(ingest::usage))
        .route("/ingest/quota", post(ingest::quota))
        .route("/dashboard/summary", get(dashboard::summary))
        .route("/dashboard/me", get(dashboard::me))
        .route("/dashboard/install-guide", get(dashboard::install_guide))
        .route(
            "/admin/members",
            get(admin::members).post(admin::create_member),
        )
        .route("/admin/members/{id}", patch(admin::update_member))
        .route("/admin/devices", get(admin::devices))
        .route(
            "/admin/settings",
            get(admin::get_settings).patch(admin::update_settings),
        )
        .layer(middleware::map_response(no_store));
    Router::new()
        .route("/", get(|| async { "agy-fam" }))
        .route("/healthz", get(|| async { Json(json!({"status": "ok"})) }))
        .nest("/api/v1", api)
        .with_state(app)
}

async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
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

    async fn web<T, F>(&self, headers: &HeaderMap, admin: bool, work: F) -> Result<T, Error>
    where
        T: Send + 'static,
        F: FnOnce(&mut Database, MemberIdentity) -> Result<T, Error> + Send + 'static,
    {
        let token = session_cookie(headers)
            .ok_or(Error::Unauthorized)?
            .to_owned();
        self.run(move |db| {
            let member = db.verify_session(&token)?;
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

async fn login(
    State(app): State<App>,
    Json(request): Json<LoginRequest>,
) -> Result<Response, Error> {
    let (member, token) = app
        .run(move |db| {
            let member = db.verify_web_token(&request.token)?;
            let token = random_token();
            let now = now();
            db.sessions.retain(|_, session| session.expires_at > now);
            db.sessions.insert(
                token_hash(&token),
                Session {
                    member_id: member.id,
                    expires_at: now + SESSION_SECONDS,
                },
            );
            Ok((member, token))
        })
        .await?;
    Ok((
        [(
            header::SET_COOKIE,
            app.cookie_header(&token, SESSION_SECONDS),
        )],
        Json(LoginResponse { member }),
    )
        .into_response())
}

async fn logout(State(app): State<App>, headers: HeaderMap) -> Result<Response, Error> {
    if let Some(token) = session_cookie(&headers) {
        let hash = token_hash(token);
        app.run(move |db| {
            db.sessions.remove(&hash);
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
    headers: HeaderMap,
) -> Result<Json<MemberIdentity>, Error> {
    app.web(&headers, false, |_, member| Ok(Json(member))).await
}
