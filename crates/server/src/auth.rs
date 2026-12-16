use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{ConnectInfo, State},
    http::header,
    response::{IntoResponse, Response},
    Extension, Json,
};
use protocol::{LoginRequest, LoginResponse, MemberIdentity, SetupCredentialsRequest};
use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    body,
    db::{identity, member_name, now, random_token, token_hash, Database},
    App, Body, Error, SESSION_SECONDS,
};

const INVALID_LOGIN: Error = Error::Credentials("invalid username or password");
const LOGIN_WINDOW: Duration = Duration::from_secs(60);
const LOGIN_FAILURES: u8 = 10;

#[derive(Default)]
pub(crate) struct LoginLimits {
    windows: HashMap<Option<IpAddr>, (Instant, u8)>,
}

impl LoginLimits {
    fn begin(&mut self, ip: Option<IpAddr>, now: Instant) -> Result<Instant, Error> {
        self.windows
            .retain(|_, (start, _)| now.duration_since(*start) < LOGIN_WINDOW);
        let (start, attempts) = self.windows.entry(ip).or_insert((now, 0));
        if *attempts >= LOGIN_FAILURES {
            let remaining = LOGIN_WINDOW - now.duration_since(*start);
            return Err(Error::TooManyLoginAttempts(
                remaining.as_nanos().div_ceil(1_000_000_000) as u64,
            ));
        }
        // Pending attempts reserve a slot so concurrent requests cannot exceed the limit.
        *attempts += 1;
        Ok(*start)
    }

    fn refund(&mut self, ip: Option<IpAddr>, window: Instant) {
        if let Some((start, attempts)) = self.windows.get_mut(&ip) {
            if *start == window {
                *attempts -= 1;
            }
        }
    }
}

pub(crate) async fn login(
    State(app): State<App>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    request: Body<LoginRequest>,
) -> Result<Response, Error> {
    let request = body(request)?;
    let credentials = match (request.username, request.password, request.token) {
        (None, None, Some(token)) => LoginCredentials::Token(token),
        (Some(username), Some(password), None) => LoginCredentials::Password(username, password),
        _ => {
            return Err(Error::BadRequest(
                "provide either token or username and password".into(),
            ))
        }
    };
    let ip = peer.map(|Extension(ConnectInfo(addr))| addr.ip());
    let window = app
        .login_limits
        .lock()
        .map_err(|_| Error::Worker)?
        .begin(ip, Instant::now())?;
    let result = authenticate(&app, credentials).await;
    if !matches!(
        &result,
        Err(Error::Unauthorized | Error::Credentials(_) | Error::AccountConfigured)
    ) {
        app.login_limits
            .lock()
            .map_err(|_| Error::Worker)?
            .refund(ip, window);
    }
    let (member, session) = result?;
    Ok((
        [(
            header::SET_COOKIE,
            app.cookie_header(&session, SESSION_SECONDS),
        )],
        Json(LoginResponse { member }),
    )
        .into_response())
}

enum LoginCredentials {
    Token(String),
    Password(String, String),
}

async fn authenticate(
    app: &App,
    credentials: LoginCredentials,
) -> Result<(MemberIdentity, String), Error> {
    match credentials {
        LoginCredentials::Token(token) => {
            app.run(move |db| {
                let member = db.verify_web_token(&token)?;
                new_session(db, member)
            })
            .await
        }
        LoginCredentials::Password(username, password) => {
            password_login(
                app,
                normalize_username(&username).ok_or(INVALID_LOGIN)?,
                password,
            )
            .await
        }
    }
}

async fn password_login(
    app: &App,
    username: String,
    password: String,
) -> Result<(MemberIdentity, String), Error> {
    let (id, hash) = app.run({
        let username = username.clone();
        move |db| {
            db.conn.query_row(
                "SELECT id, password_hash FROM members WHERE username = ?1 AND enabled = 1 AND password_hash IS NOT NULL",
                [username], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            ).optional()?.ok_or(INVALID_LOGIN)
        }
    }).await?;
    let hash = password_work(app, move || {
        if !verify_password(&hash, &password)? {
            return Err(INVALID_LOGIN);
        }
        Ok(hash)
    })
    .await?;
    app.run(move |db| {
        let member = db
            .conn
            .query_row(
                "SELECT id, name, role, username, password_hash IS NULL, google_email FROM members
             WHERE id = ?1 AND username = ?2 AND password_hash = ?3 AND enabled = 1",
                params![id, username, hash],
                identity,
            )
            .optional()?
            .ok_or(INVALID_LOGIN)?;
        new_session(db, member)
    })
    .await
}

fn new_session(
    db: &mut Database,
    member: MemberIdentity,
) -> Result<(MemberIdentity, String), Error> {
    let token = random_token();
    let now = now();
    let tx = db.conn.transaction()?;
    tx.execute("DELETE FROM sessions WHERE expires_at <= ?1", [now])?;
    tx.execute(
        "INSERT INTO sessions (token_hash, member_id, expires_at) VALUES (?1, ?2, ?3)",
        params![token_hash(&token), member.id, now + SESSION_SECONDS],
    )?;
    tx.commit()?;
    Ok((member, token))
}

pub(crate) async fn setup(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
    request: Body<SetupCredentialsRequest>,
) -> Result<Json<MemberIdentity>, Error> {
    let (username, password, name, google_email) = app
        .web(&session, false, move |_, member| {
            if !member.needs_credential_setup {
                return Err(Error::AlreadySetup);
            }
            let request = body(request)?;
            let username = valid_username(&request.username)?;
            let google_email = valid_google_email(&request.google_email)?;
            let name = request
                .name
                .as_deref()
                .map(member_name)
                .transpose()?
                .map(str::to_owned);
            Ok((username, request.password, name, google_email))
        })
        .await?;
    let hash = password_work(&app, move || hash_password(&password)).await?;
    let keep_hash = session.hash.clone();
    app.web(&session, false, move |db, member| {
        let tx = db.conn.transaction()?;
        let configured = update_identity(&tx,
            "UPDATE members SET username = ?2, name = COALESCE(?3, name), password_hash = ?4, web_token_hash = ?5, google_email = ?6
             WHERE id = ?1 AND enabled = 1 AND password_hash IS NULL
             RETURNING id, name, role, username, password_hash IS NULL, google_email",
            params![member.id, username, name, hash, token_hash(&random_token()), google_email],
        )?.ok_or(Error::AlreadySetup)?;
        crate::db::revoke_sessions(&tx, member.id, Some(&keep_hash))?;
        tx.commit()?;
        Ok(Json(configured))
    }).await
}

pub(crate) fn update_identity(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Option<MemberIdentity>, Error> {
    conn.query_row(sql, params, identity)
        .optional()
        .map_err(|error| match error {
            rusqlite::Error::SqliteFailure(_, Some(ref message))
                if message == "UNIQUE constraint failed: members.username" =>
            {
                Error::UsernameConflict
            }
            _ => error.into(),
        })
}

pub(crate) async fn password_work<T: Send + 'static>(
    app: &App,
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let permit = app
        .password_workers
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| Error::Worker)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| Error::Worker)?
}

fn normalize_username(username: &str) -> Option<String> {
    let username = username.trim();
    ((3..=32).contains(&username.len())
        && username
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')))
    .then(|| username.to_ascii_lowercase())
}

pub(crate) fn valid_username(username: &str) -> Result<String, Error> {
    normalize_username(username).ok_or_else(|| {
        Error::BadRequest("username must be 3–32 characters from [a-z0-9._-]".into())
    })
}

pub(crate) fn valid_google_email(email: &str) -> Result<String, Error> {
    let email = email.trim();
    if let Some((local, domain)) = email.split_once('@') {
        if !local.is_empty()
            && domain.contains('.')
            && !domain.contains('@')
            && !email.contains(char::is_whitespace)
        {
            return Ok(email.to_ascii_lowercase());
        }
    }
    Err(Error::BadRequest(
        "google_email must be a valid email address".into(),
    ))
}

pub(crate) fn hash_password(password: &str) -> Result<String, Error> {
    if password.chars().take(8).count() < 8 {
        return Err(Error::BadRequest(
            "password must be at least 8 characters".into(),
        ));
    }
    let salt = SaltString::encode_b64(&rand::rng().random::<[u8; 16]>())
        .map_err(|_| Error::PasswordHash)?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| Error::PasswordHash)
}

pub(crate) fn verify_password(hash: &str, password: &str) -> Result<bool, Error> {
    use argon2::password_hash::Error as HashError;
    let hash = PasswordHash::new(hash).map_err(|_| Error::PasswordHash)?;
    if hash.algorithm.as_str() != "argon2id" {
        return Err(Error::PasswordHash);
    }
    match Argon2::default().verify_password(password.as_bytes(), &hash) {
        Ok(()) => Ok(true),
        Err(HashError::Password) => Ok(false),
        Err(_) => Err(Error::PasswordHash),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_are_normalized_and_limited_to_the_ascii_contract() {
        assert_eq!(normalize_username("  A._-9  ").as_deref(), Some("a._-9"));
        assert!(normalize_username("abc").is_some());
        assert!(normalize_username(&"a".repeat(32)).is_some());
        for invalid in ["ab", "a b", "a/b", "aéz", &"a".repeat(33)] {
            assert_eq!(normalize_username(invalid), None, "{invalid:?}");
        }
    }

    #[test]
    fn google_email_trims_outer_whitespace_and_lowercases_ascii() {
        assert_eq!(
            valid_google_email("\t É.X+Alias@EXAMPLE.TEST \n").unwrap(),
            "É.x+alias@example.test"
        );
    }

    #[test]
    fn google_email_rejects_invalid_address_parts() {
        for email in [
            "",
            "  ",
            "user.example.test",
            "@example.test",
            "user@",
            "user@example",
            "user@@example.test",
            "user name@example.test",
            "user@exam\u{a0}ple.test",
        ] {
            assert!(
                matches!(valid_google_email(email), Err(Error::BadRequest(_))),
                "{email:?}"
            );
        }
    }

    #[test]
    fn password_hashes_use_independent_argon2id_salts() {
        let password = "测试密码测试密码";
        let a = hash_password(password).unwrap();
        let b = hash_password(password).unwrap();
        let first = PasswordHash::new(&a).unwrap();
        let second = PasswordHash::new(&b).unwrap();
        assert_eq!(first.algorithm.as_str(), "argon2id");
        assert_ne!(first.salt.unwrap(), second.salt.unwrap());
        assert!(verify_password(&a, password).unwrap());
        assert!(!verify_password(&b, "wrong-password").unwrap());
        assert!(matches!(
            hash_password("测试密码"),
            Err(Error::BadRequest(_))
        ));
    }

    #[test]
    fn login_windows_expire_and_are_isolated_by_peer_ip() {
        let mut limits = LoginLimits::default();
        let first = Some("192.0.2.1".parse().unwrap());
        let second = Some("192.0.2.2".parse().unwrap());
        let now = Instant::now();
        for _ in 0..LOGIN_FAILURES {
            assert_eq!(limits.begin(first, now).unwrap(), now);
        }
        assert!(matches!(
            limits.begin(first, now + Duration::from_secs(59)),
            Err(Error::TooManyLoginAttempts(1))
        ));
        assert!(limits.begin(second, now).is_ok());
        let expires = now + LOGIN_WINDOW;
        assert_eq!(limits.begin(first, expires).unwrap(), expires);
        limits.refund(first, now);
        assert_eq!(limits.windows[&first].1, 1);
    }
}
