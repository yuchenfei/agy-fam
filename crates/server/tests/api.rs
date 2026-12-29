use axum::{
    body::{to_bytes, Body},
    http::{header, HeaderMap, Request, StatusCode},
    Router,
};
use protocol::*;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use server::{router_with_binaries_dir, BootstrapAdmin, Database};
use tower::ServiceExt;

const WEB: &str = "synthetic-admin-web";
const INGEST: &str = "synthetic-admin-ingest";
const PASSWORD: &str = "synthetic-password";

#[tokio::test]
async fn activation_transitions_to_normalized_username_and_password_login() {
    let server = TestServer::new();
    let activation = server.login(WEB).await;
    let earlier_activation = server.login(WEB).await;
    let active = activation.ok_json::<Value>(StatusCode::OK);
    assert_eq!(active["member"]["needs_credential_setup"], true);
    assert_eq!(active["member"]["username"], Value::Null);
    assert_eq!(active["member"].get("google_email"), Some(&Value::Null));
    let submit_setup = |body| {
        server.web(
            "POST",
            "/api/v1/account/setup",
            activation.cookie(),
            Some(body),
        )
    };
    let mut incomplete = json!({"username":"admin.user","password":PASSWORD});
    let missing: ErrorResponse = submit_setup(incomplete.clone())
        .await
        .ok_json(StatusCode::BAD_REQUEST);
    assert!(missing.error.contains("google_email"));
    for invalid in [Value::Null, json!("   "), json!("admin@@example.test")] {
        incomplete["google_email"] = invalid;
        let response: ErrorResponse = submit_setup(incomplete.clone())
            .await
            .ok_json(StatusCode::BAD_REQUEST);
        assert!(response.error.contains("google_email"));
    }
    let setup = |username, password| {
        submit_setup(
            json!({"username":username,"password":password,"name":" Renamed ","google_email":" Admin@Example.TEST "}),
        )
    };
    setup("a!", PASSWORD)
        .await
        .expect_status(StatusCode::BAD_REQUEST);
    setup("admin.user", "short")
        .await
        .expect_status(StatusCode::BAD_REQUEST);
    let configured: Value = setup("  Admin.User  ", PASSWORD)
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(configured["username"], "admin.user");
    assert_eq!(configured["name"], "Renamed");
    assert_eq!(configured["google_email"], "admin@example.test");
    assert_eq!(configured["needs_credential_setup"], false);
    server
        .me(earlier_activation.cookie())
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    assert_eq!(
        server
            .me(activation.cookie())
            .await
            .ok_json::<Value>(StatusCode::OK),
        configured
    );
    let members = server
        .web("GET", "/api/v1/admin/members", activation.cookie(), None)
        .await
        .ok_json::<Value>(StatusCode::OK);
    assert_eq!(members[0]["google_email"], "admin@example.test");
    setup("other", PASSWORD)
        .await
        .expect_status(StatusCode::CONFLICT);
    server
        .login(WEB)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    server
        .password_login(" ADMIN.User ", "bad-password")
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    let login = server.password_login(" ADMIN.User ", PASSWORD).await;
    assert_eq!(login.ok_json::<Value>(StatusCode::OK)["member"], configured);
    assert_ne!(login.cookie(), activation.cookie());
    let conn = rusqlite::Connection::open(&server.path).unwrap();
    let (password_hash, web_hash): (String, String) = conn
        .query_row(
            "SELECT password_hash, web_token_hash FROM members WHERE username = 'admin.user'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(password_hash.starts_with("$argon2id$v=19$"));
    use sha2::{Digest, Sha256};
    assert_ne!(web_hash, hex::encode(Sha256::digest(WEB.as_bytes())));
    conn.execute(
        "UPDATE members SET web_token_hash = ?1 WHERE username = 'admin.user'",
        [hex::encode(Sha256::digest(WEB.as_bytes()))],
    )
    .unwrap();
    assert_eq!(
        server
            .login(WEB)
            .await
            .ok_json::<Value>(StatusCode::UNAUTHORIZED)["error"],
        "account already configured; sign in with username and password"
    );
}

#[tokio::test]
async fn login_rate_limits_after_ten_failures() {
    let server = TestServer::new();
    for index in 0..10 {
        let reply = server.password_login("unknown-user", PASSWORD).await;
        assert_eq!(
            reply.ok_json::<Value>(StatusCode::UNAUTHORIZED)["error"],
            "invalid username or password"
        );
        if index == 4 {
            server.login(WEB).await.expect_status(StatusCode::OK);
        }
    }
    let reply = server.password_login("unknown-user", PASSWORD).await;
    assert_eq!(
        reply.ok_json::<Value>(StatusCode::TOO_MANY_REQUESTS)["error"],
        "too many failed login attempts"
    );
    assert_eq!(reply.headers[header::RETRY_AFTER], "60");
}

#[tokio::test]
async fn profile_updates_own_identity_and_rejects_normalized_duplicate_usernames() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    server
        .setup(admin.cookie(), "admin-user")
        .await
        .expect_status(StatusCode::OK);
    let member = server.create_member(admin.cookie(), "Member").await;
    let login = server.login(&member.web_token).await;
    server
        .setup(login.cookie(), "member-user")
        .await
        .expect_status(StatusCode::OK);
    let profile = |body| {
        server.web(
            "PATCH",
            "/api/v1/account/profile",
            login.cookie(),
            Some(body),
        )
    };
    profile(json!({"username":" ADMIN-USER ", "name":"Unchanged"}))
        .await
        .expect_status(StatusCode::CONFLICT);
    let me: MemberIdentity = server.me(login.cookie()).await.ok_json(StatusCode::OK);
    assert_eq!(me.name, "Member");
    let updated: MemberIdentity = profile(json!({"username":" New.User "}))
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(updated.username.as_deref(), Some("new.user"));
    let updated: MemberIdentity = profile(json!({"name":" New Name "}))
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(updated.name, "New Name");
    assert_eq!(updated.username.as_deref(), Some("new.user"));
    assert_eq!(updated.id, member.member.id);
    server
        .password_login("member-user", PASSWORD)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    server
        .password_login("new.user", PASSWORD)
        .await
        .expect_status(StatusCode::OK);
}

#[tokio::test]
async fn profile_updates_google_email_and_preserves_it_when_omitted() {
    let server = TestServer::new();
    let activation = server.login(WEB).await;
    let cookie = activation.cookie();
    server
        .setup(cookie, "admin-user")
        .await
        .expect_status(StatusCode::OK);
    let profile = |body| server.web("PATCH", "/api/v1/account/profile", cookie, Some(body));
    let invalid: ErrorResponse =
        profile(json!({"google_email":"admin@example", "name":"Rejected"}))
            .await
            .ok_json(StatusCode::BAD_REQUEST);
    assert!(invalid.error.contains("google_email"));
    let current: Value = server.me(cookie).await.ok_json(StatusCode::OK);
    assert_eq!(current["name"], "Test Admin");
    assert_eq!(current["google_email"], "admin-user@example.test");

    let updated: Value = profile(json!({"google_email":"  New.Admin@Example.TEST  "}))
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(updated["google_email"], "new.admin@example.test");
    let renamed: Value = profile(json!({"name":"Renamed"}))
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(renamed["google_email"], "new.admin@example.test");
    assert_eq!(
        server.me(cookie).await.ok_json::<Value>(StatusCode::OK),
        renamed
    );
}

#[tokio::test]
async fn password_change_verifies_current_password_and_revokes_other_sessions() {
    let server = TestServer::new();
    let activation = server.login(WEB).await;
    server
        .setup(activation.cookie(), "admin-user")
        .await
        .expect_status(StatusCode::OK);
    let other = server.password_login("admin-user", PASSWORD).await;
    let current = server.password_login("admin-user", PASSWORD).await;
    let change = |password, new_password| {
        server.web(
            "POST",
            "/api/v1/account/password",
            current.cookie(),
            Some(json!({"current_password":password,"new_password":new_password})),
        )
    };
    let new_password = "another-password";
    change("wrong-password", new_password)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    change(PASSWORD, "short")
        .await
        .expect_status(StatusCode::BAD_REQUEST);
    server
        .me(other.cookie())
        .await
        .expect_status(StatusCode::OK);
    change(PASSWORD, new_password)
        .await
        .expect_status(StatusCode::NO_CONTENT);
    server
        .me(current.cookie())
        .await
        .expect_status(StatusCode::OK);
    for cookie in [activation.cookie(), other.cookie()] {
        server
            .me(cookie)
            .await
            .expect_status(StatusCode::UNAUTHORIZED);
    }
    server
        .password_login("admin-user", PASSWORD)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    server
        .password_login("admin-user", new_password)
        .await
        .expect_status(StatusCode::OK);
}

#[tokio::test]
async fn account_devices_only_returns_the_signed_in_members_heartbeats() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server.create_member(admin.cookie(), "Member").await;
    let login = server.login(&member.web_token).await;
    for (token, id) in [
        (INGEST, "admin-device"),
        (&member.ingest_token, "member-device"),
    ] {
        ingest(&server, "usage", token, usage(id, 5))
            .await
            .expect_status(StatusCode::OK);
    }
    let path = "/api/v1/account/devices";
    server
        .request("GET", path, None, None)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    let devices: Vec<AdminDeviceView> = server
        .web("GET", path, login.cookie(), None)
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, "member-device");
    assert_eq!(devices[0].member_id, member.member.id);
    assert!(devices[0].last_seen_at > 0);
    let admin_devices: Vec<AdminDeviceView> = server
        .web("GET", path, admin.cookie(), None)
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(admin_devices.len(), 1);
    assert_eq!(admin_devices[0].id, "admin-device");
}

#[tokio::test]
async fn self_service_ingest_rotation_only_replaces_the_members_ingest_token() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server.create_member(admin.cookie(), "Member").await;
    let login = server.login(&member.web_token).await;
    let path = "/api/v1/account/rotate-ingest-token";
    let reply: Value = server
        .web("POST", path, login.cookie(), None)
        .await
        .ok_json(StatusCode::OK);
    let rotated = reply["ingest_token"].as_str().unwrap();
    assert_ne!(rotated, member.ingest_token);
    ingest(
        &server,
        "usage",
        &member.ingest_token,
        usage("member-device", 1),
    )
    .await
    .expect_status(StatusCode::UNAUTHORIZED);
    ingest(&server, "usage", rotated, usage("member-device", 1))
        .await
        .expect_status(StatusCode::OK);
    ingest(&server, "usage", INGEST, usage("admin-device", 1))
        .await
        .expect_status(StatusCode::OK);
    server
        .me(login.cookie())
        .await
        .expect_status(StatusCode::OK);
    server
        .login(&member.web_token)
        .await
        .expect_status(StatusCode::OK);
}

#[tokio::test]
async fn admin_ingest_rotation_requires_admin_and_preserves_web_credentials() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server.create_member(admin.cookie(), "Member").await;
    let activation = server.login(&member.web_token).await;
    server
        .setup(activation.cookie(), "member-user")
        .await
        .expect_status(StatusCode::OK);
    let path = format!(
        "/api/v1/admin/members/{}/rotate-ingest-token",
        member.member.id
    );
    server
        .web("POST", &path, activation.cookie(), None)
        .await
        .expect_status(StatusCode::FORBIDDEN);
    let reply: Value = server
        .web("POST", &path, admin.cookie(), None)
        .await
        .ok_json(StatusCode::OK);
    let rotated = reply["ingest_token"].as_str().unwrap();
    ingest(
        &server,
        "usage",
        &member.ingest_token,
        usage("member-device", 1),
    )
    .await
    .expect_status(StatusCode::UNAUTHORIZED);
    ingest(&server, "usage", rotated, usage("member-device", 1))
        .await
        .expect_status(StatusCode::OK);
    server
        .me(activation.cookie())
        .await
        .expect_status(StatusCode::OK);
    server
        .password_login("member-user", PASSWORD)
        .await
        .expect_status(StatusCode::OK);
}

#[tokio::test]
async fn admin_reset_login_revokes_web_sessions_and_preserves_ingest_credentials() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server.create_member(admin.cookie(), "Member").await;
    let activation = server.login(&member.web_token).await;
    server
        .setup(activation.cookie(), "member-user")
        .await
        .expect_status(StatusCode::OK);
    let login = server.password_login("member-user", PASSWORD).await;
    let path = format!("/api/v1/admin/members/{}/reset-login", member.member.id);
    server
        .web("POST", &path, login.cookie(), None)
        .await
        .expect_status(StatusCode::FORBIDDEN);
    let reset: Value = server
        .web("POST", &path, admin.cookie(), None)
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(reset["member"]["id"], member.member.id);
    assert_eq!(reset["member"]["username"], "member-user");
    assert_eq!(reset["member"]["has_password"], false);
    assert!(reset.get("ingest_token").is_none());
    for cookie in [activation.cookie(), login.cookie()] {
        server
            .me(cookie)
            .await
            .expect_status(StatusCode::UNAUTHORIZED);
    }
    server
        .me(admin.cookie())
        .await
        .expect_status(StatusCode::OK);
    server
        .password_login("member-user", PASSWORD)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    server
        .login(&member.web_token)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    let new_token = reset["web_token"].as_str().unwrap();
    let new_activation = server.login(new_token).await;
    let response: LoginResponse = new_activation.ok_json(StatusCode::OK);
    assert!(response.member.needs_credential_setup);
    assert_eq!(response.member.id, member.member.id);
    server
        .setup(new_activation.cookie(), "member-user")
        .await
        .expect_status(StatusCode::OK);
    server
        .login(new_token)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    ingest(
        &server,
        "usage",
        &member.ingest_token,
        usage("member-device", 1),
    )
    .await
    .expect_status(StatusCode::OK);
}

struct TestServer {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    binaries_dir: std::path::PathBuf,
    app: Router,
}

impl TestServer {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let binaries_dir = dir.path().join("binaries");
        std::fs::create_dir_all(&binaries_dir).unwrap();
        let app = Self::open_app(&path, &binaries_dir);
        Self {
            _dir: dir,
            path,
            app,
            binaries_dir,
        }
    }

    fn open_app(path: &std::path::Path, binaries_dir: &std::path::Path) -> Router {
        let (db, _) = Database::open(
            path,
            BootstrapAdmin {
                name: "Test Admin".into(),
                web_token: Some(WEB.into()),
                ingest_token: Some(INGEST.into()),
            },
        )
        .unwrap();
        router_with_binaries_dir(db, "https://family.example", binaries_dir.to_owned())
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        auth: Option<(header::HeaderName, &str)>,
        body: Option<Value>,
    ) -> Reply {
        let mut request = Request::builder().method(method).uri(path);
        if let Some((header, value)) = auth {
            request = request.header(
                header,
                header::HeaderValue::from_bytes(value.as_bytes()).unwrap(),
            );
        }
        let body = match body {
            Some(body) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: to_bytes(body, 1024 * 1024).await.unwrap().to_vec(),
        }
    }

    async fn login(&self, token: &str) -> Reply {
        self.request(
            "POST",
            "/api/v1/auth/login",
            None,
            Some(json!({"token": token})),
        )
        .await
    }

    async fn web(&self, method: &str, path: &str, cookie: &str, body: Option<Value>) -> Reply {
        self.request(method, path, Some((header::COOKIE, cookie)), body)
            .await
    }

    async fn setup(&self, cookie: &str, username: &str) -> Reply {
        self.web(
            "POST",
            "/api/v1/account/setup",
            cookie,
            Some(json!({"username":username, "password":PASSWORD, "google_email":format!("{username}@example.test")})),
        )
        .await
    }

    async fn me(&self, cookie: &str) -> Reply {
        self.web("GET", "/api/v1/auth/me", cookie, None).await
    }

    async fn password_login(&self, username: &str, password: &str) -> Reply {
        self.request(
            "POST",
            "/api/v1/auth/login",
            None,
            Some(json!({"username":username, "password":password})),
        )
        .await
    }

    async fn create_member(&self, cookie: &str, name: &str) -> CreateMemberResponse {
        self.request(
            "POST",
            "/api/v1/admin/members",
            Some((header::COOKIE, cookie)),
            Some(json!({"name": name, "role": "member"})),
        )
        .await
        .ok_json(StatusCode::CREATED)
    }
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn expect_status(&self, status: StatusCode) {
        assert_eq!(
            self.status,
            status,
            "{}",
            String::from_utf8_lossy(&self.body)
        );
    }

    fn ok_json<T: DeserializeOwned>(&self, status: StatusCode) -> T {
        self.expect_status(status);
        serde_json::from_slice(&self.body).unwrap()
    }

    fn cookie(&self) -> &str {
        self.expect_status(StatusCode::OK);
        let cookie = self.headers[header::SET_COOKIE].to_str().unwrap();
        for flag in [
            "HttpOnly",
            "SameSite=Lax",
            "Path=/",
            "Secure",
            "Max-Age=2592000",
        ] {
            assert!(cookie.split(';').any(|part| part.trim() == flag));
        }
        cookie.split(';').next().unwrap()
    }
}

#[tokio::test]
async fn public_health_check_reports_build_metadata() {
    let server = TestServer::new();
    let health = server.request("GET", "/healthz", None, None).await;
    let body = health.ok_json::<Value>(StatusCode::OK);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["repository"], env!("CARGO_PKG_REPOSITORY"));
    assert!(body.get("agent_version").is_none());
    use sha2::{Digest, Sha256};
    let index = server.request("GET", "/", None, None).await;
    let digest = hex::encode(Sha256::digest(&index.body));
    let build = format!("{}-{}", env!("CARGO_PKG_VERSION"), &digest[..12]);
    assert_eq!(body["build_id"], build);
    for response in [
        server.login(WEB).await,
        server.request("GET", "/api/v1/auth/me", None, None).await,
        server.request("GET", "/api/v1/missing", None, None).await,
    ] {
        assert_eq!(response.headers["x-app-build"], build);
        assert_eq!(response.headers["x-app-version"], env!("CARGO_PKG_VERSION"));
    }

    std::fs::write(server.binaries_dir.join("VERSION"), "v0.5.0\n").unwrap();
    let body = server
        .request("GET", "/healthz", None, None)
        .await
        .ok_json::<Value>(StatusCode::OK);
    assert_eq!(body["agent_version"], "0.5.0");
}

#[tokio::test]
async fn sessions_survive_restart_and_renew_only_in_the_final_fifteen_days() {
    const DAY: i64 = 86400;
    let mut server = TestServer::new();
    let login = server.login(WEB).await;
    let cookie = login.cookie();
    drop(server.app);
    server.app = TestServer::open_app(&server.path, &server.binaries_dir);
    let conn = rusqlite::Connection::open(&server.path).unwrap();
    let expiry = || {
        conn.query_row("SELECT expires_at FROM sessions", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
    };
    let set_expiry = |value: i64| {
        assert_eq!(
            conn.execute("UPDATE sessions SET expires_at = ?1", [value])
                .unwrap(),
            1
        )
    };
    let now = || chrono::Utc::now().timestamp();
    let original = expiry();
    let me = server.me(cookie).await;
    me.expect_status(StatusCode::OK);
    assert!(!me.headers.contains_key(header::SET_COOKIE));
    assert_eq!(expiry(), original);

    for path in [
        "/api/v1/dashboard/summary",
        "/api/v1/dashboard/me",
        "/api/v1/auth/me",
        "/api/v1/admin/settings",
    ] {
        let before = now();
        set_expiry(before + 15 * DAY);
        let renewed = server.web("GET", path, cookie, None).await;
        assert_eq!(renewed.cookie(), cookie);
        assert!((before + 30 * DAY..=now() + 30 * DAY).contains(&expiry()));
        let later = now() + 15 * DAY + 60;
        set_expiry(later);
        let unchanged = server.web("GET", path, cookie, None).await;
        unchanged.expect_status(StatusCode::OK);
        assert!(!unchanged.headers.contains_key(header::SET_COOKIE));
        assert_eq!(expiry(), later);
    }

    set_expiry(now());
    let expired = server.me(cookie).await;
    expired.expect_status(StatusCode::UNAUTHORIZED);
    assert!(!expired.headers.contains_key(header::SET_COOKIE));
    server.login(WEB).await.expect_status(StatusCode::OK);
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn cookies_authenticate_members_and_logout_revokes_sessions() {
    let server = TestServer::new();
    server
        .request("GET", "/", None, None)
        .await
        .expect_status(StatusCode::OK);
    for path in [
        "/api/v1/auth/me",
        "/api/v1/dashboard/summary",
        "/api/v1/admin/settings",
    ] {
        server
            .request("GET", path, None, None)
            .await
            .expect_status(StatusCode::UNAUTHORIZED);
    }
    server
        .login(INGEST)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    let login = server.login(WEB).await;
    let cookie = login.cookie();
    let login_body: LoginResponse = login.ok_json(StatusCode::OK);
    let me: MemberIdentity = server
        .request(
            "GET",
            "/api/v1/auth/me",
            Some((header::COOKIE, cookie)),
            None,
        )
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(me, login_body.member);
    assert_eq!(me.role, Role::Admin);
    let logout = server
        .request(
            "POST",
            "/api/v1/auth/logout",
            Some((header::COOKIE, cookie)),
            None,
        )
        .await;
    logout.expect_status(StatusCode::NO_CONTENT);
    assert!(logout.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .contains("Max-Age=0"));
    server
        .request(
            "GET",
            "/api/v1/auth/me",
            Some((header::COOKIE, cookie)),
            None,
        )
        .await
        .expect_status(StatusCode::UNAUTHORIZED);

    // The production connection enforces foreign keys and records a valid database.
    let conn = rusqlite::Connection::open(&server.path).unwrap();
    let member_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM members", [], |r| r.get(0))
        .unwrap();
    assert_eq!(member_count, 1);
}

#[tokio::test]
async fn forbidden_and_disabled_members_cannot_use_privileged_routes() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server.create_member(admin.cookie(), "Test Member").await;
    let login = server.login(&member.web_token).await;
    for (method, path) in [
        ("GET", "/api/v1/admin/members"),
        ("POST", "/api/v1/admin/members"),
        ("PATCH", "/api/v1/admin/members/1"),
        ("GET", "/api/v1/admin/devices"),
        ("GET", "/api/v1/admin/settings"),
        ("PATCH", "/api/v1/admin/settings"),
    ] {
        server
            .request(method, path, Some((header::COOKIE, login.cookie())), None)
            .await
            .expect_status(StatusCode::FORBIDDEN);
    }
    let path = format!("/api/v1/admin/members/{}", member.member.id);
    server
        .request(
            "PATCH",
            &path,
            Some((header::COOKIE, admin.cookie())),
            Some(json!({"enabled":false})),
        )
        .await
        .expect_status(StatusCode::OK);
    server
        .login(&member.web_token)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    server
        .request(
            "GET",
            "/api/v1/dashboard/me",
            Some((header::COOKIE, login.cookie())),
            None,
        )
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    let bearer = format!("Bearer {}", member.ingest_token);
    server
        .request(
            "POST",
            "/api/v1/ingest/usage",
            Some((header::AUTHORIZATION, &bearer)),
            None,
        )
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    server
        .web(
            "PATCH",
            &path,
            admin.cookie(),
            Some(json!({"enabled":true})),
        )
        .await
        .expect_status(StatusCode::OK);
    server
        .me(login.cookie())
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
}

fn usage(device: &str, input: i64) -> Value {
    json!({
        "protocol_version": PROTOCOL_VERSION,
        "device": {"device_id":device,"device_name":"Collector","os":"linux","agent_version":"1.0","is_quota_probe":false},
        "buckets": [{"source":"new-ultra-source","model":"gemini","bucket_start":chrono::Utc::now().timestamp(),
            "input_tokens":input, "cached_tokens":2,"output_tokens":3,"thinking_tokens":1,"request_count":1,"est_cost_usd":null}]
    })
}

async fn ingest(server: &TestServer, kind: &str, token: &str, body: Value) -> Reply {
    server
        .request(
            "POST",
            &format!("/api/v1/ingest/{kind}"),
            Some((header::AUTHORIZATION, &format!("Bearer {token}"))),
            Some(body),
        )
        .await
}

#[tokio::test]
async fn usage_retries_replace_buckets_and_update_the_owning_device() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server.create_member(admin.cookie(), "Test Member").await;
    let mut body = usage("collector", 10);
    ingest(&server, "usage", WEB, body.clone())
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    let first: IngestUsageResponse = ingest(&server, "usage", INGEST, body.clone())
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(first.accepted_buckets, 1);
    ingest(&server, "usage", &member.ingest_token, body.clone())
        .await
        .expect_status(StatusCode::CONFLICT);
    body["buckets"][0]["input_tokens"] = json!(-1);
    ingest(&server, "usage", INGEST, body.clone())
        .await
        .expect_status(StatusCode::BAD_REQUEST);
    body["buckets"][0]["input_tokens"] = json!(25);
    body["device"]["agent_version"] = json!("2.0");
    for _ in 0..2 {
        ingest(&server, "usage", INGEST, body.clone())
            .await
            .expect_status(StatusCode::OK);
    }
    let conn = rusqlite::Connection::open(&server.path).unwrap();
    let counters = conn
        .query_row(
            "SELECT COUNT(*), SUM(input_tokens) FROM usage_buckets",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .unwrap();
    assert_eq!(counters, (1, 25));
    let devices: Vec<AdminDeviceView> = server
        .request(
            "GET",
            "/api/v1/admin/devices",
            Some((header::COOKIE, admin.cookie())),
            None,
        )
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(devices.len(), 1);
    assert_eq!(
        devices[0].member_id,
        admin.ok_json::<LoginResponse>(StatusCode::OK).member.id
    );
    assert_eq!(devices[0].agent_version, "2.0");
    assert!(devices[0].last_seen_at >= body["buckets"][0]["bucket_start"].as_i64().unwrap());
}

async fn summary(server: &TestServer, cookie: &str) -> DashboardSummaryResponse {
    server
        .request(
            "GET",
            "/api/v1/dashboard/summary?range=5h",
            Some((header::COOKIE, cookie)),
            None,
        )
        .await
        .ok_json(StatusCode::OK)
}

async fn settings(server: &TestServer, cookie: &str, patch: Value) -> SettingsView {
    server
        .request(
            "PATCH",
            "/api/v1/admin/settings",
            Some((header::COOKIE, cookie)),
            Some(patch),
        )
        .await
        .ok_json(StatusCode::OK)
}

#[tokio::test]
async fn settings_reject_invalid_intervals_and_cycles_without_partial_updates() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let cookie = admin.cookie();
    let get_settings = || server.web("GET", "/api/v1/admin/settings", cookie, None);
    let defaults: Value = get_settings().await.ok_json(StatusCode::OK);
    for (patch, message) in [
        (
            json!({"usage_interval_minutes":2}),
            "usage_interval_minutes must be between 3 and 60",
        ),
        (
            json!({"usage_interval_minutes":61}),
            "usage_interval_minutes must be between 3 and 60",
        ),
        (
            json!({"quota_interval_minutes":2}),
            "quota_interval_minutes must be between 3 and 60",
        ),
        (
            json!({"quota_interval_minutes":61}),
            "quota_interval_minutes must be between 3 and 60",
        ),
        (
            json!({"probe_stale_cycles":1}),
            "probe_stale_cycles must be between 2 and 10",
        ),
        (
            json!({"probe_stale_cycles":11}),
            "probe_stale_cycles must be between 2 and 10",
        ),
    ] {
        let mut patch = patch;
        patch["visibility_mode"] = json!("anonymous_others");
        let response: ErrorResponse = server
            .web("PATCH", "/api/v1/admin/settings", cookie, Some(patch))
            .await
            .ok_json(StatusCode::BAD_REQUEST);
        assert_eq!(response.error, message);
        assert_eq!(
            get_settings().await.ok_json::<Value>(StatusCode::OK),
            defaults
        );
    }
    assert_eq!(
        defaults,
        json!({
            "visibility_mode": "transparent",
            "usage_interval_minutes": 10,
            "quota_interval_minutes": 10,
            "probe_stale_cycles": 3,
            "probe_stale_minutes": 30,
            "auto_update_agents": true
        })
    );
    for (interval, cycles) in [(3, 2), (60, 10)] {
        let updated = settings(
            &server,
            cookie,
            json!({
                "usage_interval_minutes": interval,
                "quota_interval_minutes": interval,
                "probe_stale_cycles": cycles
            }),
        )
        .await;
        assert_eq!(updated.probe_stale_minutes, interval * cycles);
        assert_eq!(
            get_settings().await.ok_json::<SettingsView>(StatusCode::OK),
            updated
        );
    }
}

#[tokio::test]
async fn usage_heartbeat_returns_latest_sync_intervals() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let mut heartbeat = usage("collector", 0);
    heartbeat["buckets"] = json!([]);
    let cookie = admin.cookie();
    for (usage_minutes, quota_minutes, cycles, patch) in [
        (10, 10, 3, json!({})),
        (10, 3, 3, json!({"quota_interval_minutes": 3})),
        (
            60,
            3,
            2,
            json!({"usage_interval_minutes": 60, "probe_stale_cycles": 2}),
        ),
        (
            5,
            20,
            4,
            json!({"usage_interval_minutes": 5, "quota_interval_minutes": 20, "probe_stale_cycles": 4}),
        ),
    ] {
        let updated = settings(&server, cookie, patch).await;
        assert_eq!(updated.usage_interval_minutes, usage_minutes);
        assert_eq!(updated.quota_interval_minutes, quota_minutes);
        assert_eq!(updated.probe_stale_cycles, cycles);
        assert_eq!(updated.probe_stale_minutes, quota_minutes * cycles);
        assert_eq!(
            server
                .web("GET", "/api/v1/admin/settings", cookie, None)
                .await
                .ok_json::<SettingsView>(StatusCode::OK),
            updated
        );
        let response: Value = ingest(&server, "usage", INGEST, heartbeat.clone())
            .await
            .ok_json(StatusCode::OK);
        assert_eq!(
            response,
            json!({
                "accepted_buckets": 0,
                "sync_policy": {
                    "usage_interval_minutes": usage_minutes,
                    "quota_interval_minutes": quota_minutes,
                    "auto_update": true
                }
            })
        );
    }
}

#[tokio::test]
async fn usage_heartbeat_returns_the_authenticated_members_current_google_email() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server.create_member(admin.cookie(), "Member").await;
    let activation = server.login(&member.web_token).await;
    let cookie = activation.cookie();
    let heartbeat = |device| {
        let mut body = usage(device, 0);
        body["buckets"] = json!([]);
        body
    };
    let member_usage = |device| ingest(&server, "usage", &member.ingest_token, heartbeat(device));
    let unbound: Value = member_usage("member-laptop").await.ok_json(StatusCode::OK);
    assert!(unbound["sync_policy"].is_object());
    assert!(unbound["sync_policy"].get("google_email").is_none());

    server
        .setup(admin.cookie(), "admin-user")
        .await
        .expect_status(StatusCode::OK);
    server
        .setup(cookie, "member-user")
        .await
        .expect_status(StatusCode::OK);
    let bound: Value = member_usage("member-laptop").await.ok_json(StatusCode::OK);
    assert_eq!(
        bound["sync_policy"]["google_email"],
        "member-user@example.test"
    );

    server
        .web(
            "PATCH",
            "/api/v1/account/profile",
            cookie,
            Some(json!({"google_email":" Updated@Example.TEST "})),
        )
        .await
        .expect_status(StatusCode::OK);
    for device in ["member-laptop", "member-desktop"] {
        let updated: Value = member_usage(device).await.ok_json(StatusCode::OK);
        assert_eq!(
            updated["sync_policy"]["google_email"],
            "updated@example.test"
        );
    }
    let other: Value = ingest(&server, "usage", INGEST, heartbeat("admin-device"))
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(
        other["sync_policy"]["google_email"],
        "admin-user@example.test"
    );
}

#[tokio::test]
async fn five_hour_summary_keeps_seven_days_of_quota_changes_and_gap_edges() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let start = chrono::Utc::now().timestamp() - 6 * 86400;
    for minute in [-2880, 0, 1, 2, 3, 4, 5, 6, 50, 51, 52] {
        let body = json!({
            "protocol_version": PROTOCOL_VERSION, "device": usage("probe", 0)["device"],
            "captured_at": start + minute * 60,
            "pools": [{"pool_name": "Gemini",
                       "remaining_5h_pct": if minute < 2 {90.0} else {89.95},
                       "remaining_7d_pct": if minute < 3 {80.0} else {79.0},
                       "reset_5h_at": start + if minute < 4 {3600} else {7200},
                       "reset_7d_at": start + if minute < 5 {86400} else {172800}},
                      {"pool_name": "Claude & GPT",
                       "remaining_5h_pct": match minute {
                           1 => 49.98,
                           2 => 49.96,
                           m if m >= 3 => 49.94,
                           _ => 50.0,
                       }}]
        });
        ingest(&server, "quota", INGEST, body)
            .await
            .expect_status(StatusCode::OK);
    }
    let response = summary(&server, admin.cookie()).await;
    let minutes = |pool: &str| {
        response
            .quota_history
            .iter()
            .filter(|p| p.snapshot.pool_name == pool)
            .map(|p| (p.at - start) / 60)
            .collect::<Vec<_>>()
    };
    assert_eq!(minutes("Gemini"), [0, 2, 3, 4, 5, 6, 50, 52]);
    assert_eq!(minutes("Claude & GPT"), [0, 3, 6, 50, 52]);
}

#[tokio::test]
async fn quota_selects_latest_snapshot_per_pool_and_uses_configured_heartbeat_threshold() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let cookie = admin.cookie();
    let initial = summary(&server, cookie).await;
    assert!(initial.probe_status.stale);
    assert_eq!(initial.probe_status.stale_after_minutes, 30);
    let now = chrono::Utc::now().timestamp();
    let quota = |captured_at, pools| {
        json!({"protocol_version":PROTOCOL_VERSION,
        "device":usage("probe", 0)["device"], "captured_at": captured_at, "pools":pools})
    };
    let pool = |name, percent| json!({"pool_name":name, "remaining_5h_pct":percent, "remaining_7d_pct":90.0});
    let result: IngestQuotaResponse = ingest(
        &server,
        "quota",
        INGEST,
        quota(now, vec![pool("Gemini", 0.0), pool("Claude", 80.0)]),
    )
    .await
    .ok_json(StatusCode::OK);
    assert_eq!(result.accepted_pools, 2);
    ingest(
        &server,
        "quota",
        INGEST,
        quota(now - 60, vec![pool("Gemini", 40.0)]),
    )
    .await
    .expect_status(StatusCode::OK);
    ingest(
        &server,
        "quota",
        INGEST,
        quota(now + 1, vec![pool("Gemini", 101.0)]),
    )
    .await
    .expect_status(StatusCode::BAD_REQUEST);
    let fresh = summary(&server, cookie).await;
    assert!(!fresh.probe_status.stale);
    assert_eq!(fresh.probe_status.device_id.as_deref(), Some("probe"));
    assert_eq!(fresh.quota_pools.len(), 2);
    assert_eq!(fresh.quota_pools[0].snapshot.pool_name, "Gemini");
    assert_eq!(fresh.quota_pools[1].snapshot.pool_name, "Claude");
    let gemini = &fresh.quota_pools[0];
    assert_eq!(gemini.captured_at, now);
    assert_eq!(gemini.snapshot.remaining_5h_pct, Some(0.0));
    rusqlite::Connection::open(&server.path)
        .unwrap()
        .execute("UPDATE devices SET last_seen_at = ?1", [now - 25 * 60])
        .unwrap();
    assert!(!summary(&server, cookie).await.probe_status.stale);
    for (patch, minutes, stale) in [
        (
            json!({"usage_interval_minutes":5,"quota_interval_minutes":8}),
            24,
            true,
        ),
        (json!({"probe_stale_cycles":4}), 32, false),
        (json!({"quota_interval_minutes":6}), 24, true),
    ] {
        let config = settings(&server, cookie, patch).await;
        assert_eq!(config.probe_stale_minutes, minutes);
        let probe = summary(&server, cookie).await.probe_status;
        assert_eq!(probe.stale_after_minutes, minutes);
        assert_eq!(probe.stale, stale);
    }
}

#[tokio::test]
async fn anonymous_summary_aggregates_others_and_personal_breakdowns_stay_scoped() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let admin = login.cookie();
    let bob = server.create_member(admin, "Private Bob").await;
    let carol = server.create_member(admin, "Private Carol").await;
    for (token, device, input) in [
        (INGEST, "admin-device", 5),
        (&bob.ingest_token, "bob-device", 11),
        (&carol.ingest_token, "carol-device", 12),
    ] {
        ingest(&server, "usage", token, usage(device, input))
            .await
            .expect_status(StatusCode::OK);
    }
    ingest(
        &server,
        "quota",
        &bob.ingest_token,
        json!({
            "protocol_version": PROTOCOL_VERSION,
            "device": usage("bob-device", 0)["device"],
            "captured_at": chrono::Utc::now().timestamp(),
            "pools": [{"pool_name":"Gemini", "remaining_5h_pct":20.0}]
        }),
    )
    .await
    .expect_status(StatusCode::OK);
    let transparent = summary(&server, admin).await;
    assert_eq!(transparent.visibility_mode, VisibilityMode::Transparent);
    assert_eq!(
        transparent.probe_status.device_id.as_deref(),
        Some("bob-device")
    );
    assert_eq!(
        transparent.quota_pools[0].source_device_id.as_deref(),
        Some("bob-device")
    );
    assert_eq!(transparent.members.len(), 3);
    assert!(transparent
        .members
        .iter()
        .any(|m| m.member_id == Some(bob.member.id)
            && m.member_name.as_deref() == Some("Private Bob")));
    settings(
        &server,
        admin,
        json!({"visibility_mode":"anonymous_others"}),
    )
    .await;
    let anon = summary(&server, admin).await;
    assert_eq!(anon.visibility_mode, VisibilityMode::AnonymousOthers);
    assert_eq!(anon.members.len(), 2);
    assert_eq!(anon.probe_status.device_id, None);
    assert_eq!(anon.quota_pools[0].source_device_id, None);
    assert_eq!(anon.quota_pools[0].snapshot.remaining_5h_pct, Some(20.0));
    let others = anon.members.iter().find(|m| !m.is_self).unwrap();
    assert_eq!(
        (
            others.member_id,
            others.member_name.as_deref(),
            others.totals.input_tokens
        ),
        (None, None, 23)
    );
    let bob_login = server.login(&bob.web_token).await;
    let bob_summary = summary(&server, bob_login.cookie()).await;
    assert_eq!(
        bob_summary
            .members
            .iter()
            .find(|m| m.is_self)
            .unwrap()
            .member_id,
        Some(bob.member.id)
    );
    let personal: DashboardMeResponse = server
        .request(
            "GET",
            "/api/v1/dashboard/me?range=7d",
            Some((header::COOKIE, bob_login.cookie())),
            None,
        )
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(personal.totals.input_tokens, 11);
    assert_eq!(personal.by_source[0].source, "new-ultra-source");
    assert_eq!(personal.by_model[0].model, "gemini");
    assert_eq!(personal.by_device[0].device_id, "bob-device");
    assert_eq!(personal.time_series[0].totals.input_tokens, 11);
    server
        .request(
            "GET",
            "/api/v1/dashboard/me?range=bad",
            Some((header::COOKIE, bob_login.cookie())),
            None,
        )
        .await
        .expect_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn dashboard_keeps_hermes_oauth_out_of_family_usage() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let admin = login.cookie();
    let member = server.create_member(admin, "Test Member").await;
    let now = chrono::Utc::now().timestamp();
    for (source, device, model, start, input) in [
        ("agy-cli", "family", "gemini", now - 300, 10),
        ("hermes-pilot", "family", "gemini", now - 300, 40),
        ("hermes-pilot", "pilot", "pilot-model", now, 60),
        ("hermes", "legacy", "legacy-model", now, 30),
    ] {
        let mut body = usage(device, input);
        let bucket = &mut body["buckets"][0];
        bucket["source"] = json!(source);
        bucket["model"] = json!(model);
        bucket["bucket_start"] = json!(start);
        ingest(&server, "usage", INGEST, body)
            .await
            .expect_status(StatusCode::OK);
    }
    let mut body = usage("other-pilot", 300);
    body["buckets"][0]["source"] = json!("hermes-pilot");
    ingest(&server, "usage", &member.ingest_token, body)
        .await
        .expect_status(StatusCode::OK);

    for visibility in ["transparent", "anonymous_others"] {
        settings(&server, admin, json!({"visibility_mode": visibility})).await;
        let view = summary(&server, admin).await;
        let comparison: Vec<_> = view
            .members
            .iter()
            .map(|entry| (entry.is_self, entry.totals.input_tokens))
            .collect();
        assert_eq!(comparison, [(true, 10), (false, 0)]);
    }

    let personal: DashboardMeResponse = server
        .request(
            "GET",
            "/api/v1/dashboard/me",
            Some((header::COOKIE, admin)),
            None,
        )
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(personal.totals.input_tokens, 10);
    assert_eq!(personal.totals.request_count, 1);
    let sources: Vec<_> = personal
        .by_source
        .iter()
        .map(|entry| (entry.source.as_str(), entry.totals.input_tokens))
        .collect();
    assert_eq!(sources, [("agy-cli", 10), ("hermes-pilot", 100)]);
    assert_eq!(personal.by_model.len(), 1);
    assert_eq!(personal.by_model[0].model, "gemini");
    assert_eq!(personal.by_model[0].totals, personal.totals);
    assert_eq!(personal.by_device.len(), 1);
    assert_eq!(personal.by_device[0].device_id, "family");
    assert_eq!(personal.by_device[0].totals, personal.totals);
    assert_eq!(personal.time_series.len(), 1);
    assert_eq!(personal.time_series[0].bucket_start, now - 300);
    assert_eq!(personal.time_series[0].totals, personal.totals);
}

#[tokio::test]
async fn rotation_replaces_both_tokens_and_revokes_existing_cookies() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server.create_member(admin.cookie(), "Before").await;
    let login = server.login(&member.web_token).await;
    let path = format!(
        "/api/v1/admin/members/{}?rotate_tokens=true",
        member.member.id
    );
    let rotated: CreateMemberResponse = server
        .request(
            "PATCH",
            &path,
            Some((header::COOKIE, admin.cookie())),
            Some(json!({"name":"After"})),
        )
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(rotated.member.id, member.member.id);
    assert_eq!(rotated.member.name, "After");
    assert_ne!(rotated.web_token, member.web_token);
    assert_ne!(rotated.ingest_token, member.ingest_token);
    server
        .login(&member.web_token)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    server
        .login(&rotated.web_token)
        .await
        .expect_status(StatusCode::OK);
    server
        .request(
            "GET",
            "/api/v1/auth/me",
            Some((header::COOKIE, login.cookie())),
            None,
        )
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    ingest(&server, "usage", &member.ingest_token, usage("device", 1))
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    ingest(&server, "usage", &rotated.ingest_token, usage("device", 1))
        .await
        .expect_status(StatusCode::OK);
    let all: Vec<AdminMemberView> = server
        .request(
            "GET",
            "/api/v1/admin/members",
            Some((header::COOKIE, admin.cookie())),
            None,
        )
        .await
        .ok_json(StatusCode::OK);
    assert!(all.contains(&rotated.member));
}

#[tokio::test]
async fn install_guide_requires_login_and_generates_three_commands() {
    let server = TestServer::new();
    let path = "/api/v1/dashboard/install-guide";
    server
        .request("GET", path, None, None)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    let login = server.login(WEB).await;
    let guide: InstallGuideResponse = server
        .request("GET", path, Some((header::COOKIE, login.cookie())), None)
        .await
        .ok_json(StatusCode::OK);
    let unix = "curl -fsSL https://family.example/install.sh | bash";
    assert_eq!(guide.macos_command, unix);
    assert_eq!(guide.linux_command, unix);
    assert_eq!(
        guide.windows_command,
        "irm https://family.example/install.ps1 | iex"
    );
}

#[tokio::test]
async fn ingest_explains_rejected_credentials() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    let member = server
        .create_member(admin.cookie(), "Disabled Member")
        .await;
    server
        .request(
            "PATCH",
            &format!("/api/v1/admin/members/{}", member.member.id),
            Some((header::COOKIE, admin.cookie())),
            Some(json!({"enabled": false})),
        )
        .await
        .expect_status(StatusCode::OK);

    let malformed = "missing or malformed Authorization: Bearer <ingest_token> header";
    let whitespace = "ingest_token contains whitespace; trim spaces or newlines";
    let cases = [
        (None, malformed),
        (Some("Basic synthetic".to_owned()), malformed),
        (Some("Bearer ".to_owned()), malformed),
        (Some("Bearer synthetic token".to_owned()), whitespace),
        (Some("Bearer synthetic\u{a0}token".to_owned()), whitespace),
        (
            Some(format!("Bearer {WEB}")),
            "received a web_token; agy-agent requires an ingest_token",
        ),
        (
            Some(format!("Bearer {}", member.ingest_token)),
            "member account is disabled",
        ),
        (
            Some("Bearer synthetic-unknown".to_owned()),
            "invalid or rotated ingest_token",
        ),
    ];
    for endpoint in ["usage", "quota"] {
        for (authorization, message) in &cases {
            let reply: Value = server
                .request(
                    "POST",
                    &format!("/api/v1/ingest/{endpoint}"),
                    authorization
                        .as_deref()
                        .map(|header| (header::AUTHORIZATION, header)),
                    Some(json!({})),
                )
                .await
                .ok_json(StatusCode::UNAUTHORIZED);
            assert_eq!(reply, json!({"error": message}));
        }
    }
}

#[tokio::test]
async fn dashboard_prices_each_bucket_before_grouping_and_hides_empty_breakdowns() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let admin = login.cookie();
    let now = chrono::Utc::now().timestamp();
    for (device, source, model, millions, requests, cost) in [
        ("main", "agy-cli", "MODEL_PLACEHOLDER_M404", 1, 1, None),
        ("main", "agy-cli", "MODEL_PLACEHOLDER_M405", 1, 1, Some(0.5)),
        ("main", "agy-cli", "claude-sonnet-5-5", 1, 1, Some(0.0)),
        ("main", "agy-cli", "google/Gemini-4-Neon-trial", 1, 1, None),
        ("main", "agy-cli", "unknown", 1, 1, None),
        ("main", "agy-cli", "request-only", 0, 1, None),
        ("main", "hermes-pilot", "MODEL_PLACEHOLDER_M535", 1, 1, None),
        ("main", "hermes-pilot", "gemini-4-neon", 1, 1, None),
        ("empty", "empty-source", "empty-model", 0, 0, None),
        ("empty", "hermes-pilot", "empty-pilot", 0, 0, None),
    ] {
        let mut body = usage(device, 0);
        body["buckets"][0] = json!({
            "source":source, "model":model, "bucket_start":now,
            "input_tokens":millions*1_000_000, "cached_tokens":millions*2_000_000,
            "output_tokens":millions*1_000_000, "thinking_tokens":millions*500_000,
            "request_count":requests, "est_cost_usd":cost
        });
        ingest(&server, "usage", INGEST, body)
            .await
            .expect_status(StatusCode::OK);
    }
    let me: DashboardMeResponse = server
        .web("GET", "/api/v1/dashboard/me", admin, None)
        .await
        .ok_json(StatusCode::OK);
    // Sonnet costs 12.2 plus explicit 0.5 and 0.0, Neon costs 18.3.
    assert_eq!(me.totals.est_cost_usd, Some(31.0));
    assert_eq!(me.totals.request_count, 6);
    assert_eq!(summary(&server, admin).await.members[0].totals, me.totals);
    assert_eq!(me.by_device.len(), 1);
    assert_eq!(me.by_device[0].totals, me.totals);
    assert_eq!(me.time_series.len(), 1);
    assert_eq!(me.time_series[0].totals, me.totals);
    assert_eq!(me.by_source.len(), 2);
    assert_eq!(me.by_source[0].totals, me.totals);
    assert_eq!(me.pilot_by_model.len(), 1);
    let pilot = &me.pilot_by_model[0];
    assert_eq!(pilot.model, "gemini-4-neon");
    assert_eq!(pilot.totals.request_count, 2);
    assert_eq!(pilot.totals.est_cost_usd, Some(36.6));
    assert_eq!(me.by_source[1].totals, pilot.totals);
    assert_eq!(me.by_model.len(), 4);
    let model = |name| {
        &me.by_model
            .iter()
            .find(|row| row.model == name)
            .unwrap()
            .totals
    };
    assert_eq!(model("claude-sonnet-5-5").request_count, 3);
    assert_eq!(model("claude-sonnet-5-5").est_cost_usd, Some(12.7));
    assert_eq!(model("unknown").est_cost_usd, None);
    assert_eq!(model("request-only").request_count, 1);
    for (range, width) in [("5h", 300), ("7d", 3600), ("30d", 21600)] {
        let response: DashboardMeResponse = server
            .web(
                "GET",
                &format!("/api/v1/dashboard/me?range={range}"),
                admin,
                None,
            )
            .await
            .ok_json(StatusCode::OK);
        let trend = response.trend.unwrap();
        assert_eq!(trend.base_seconds, width);
        assert_eq!(trend.usage.len(), 2);
        assert!(trend.usage.iter().all(|u| u.at == trend.end - width));
        assert_eq!(trend.usage[0].pool, "Claude & GPT");
        assert_eq!(trend.usage[1].pool, "Gemini");
        let amounts = trend
            .usage
            .iter()
            .map(|u| &u.amount)
            .chain([&trend.unassigned]);
        assert_eq!(
            amounts.clone().map(|a| a.tokens).sum::<i64>(),
            me.totals.total_tokens()
        );
        assert_eq!(
            amounts.clone().map(|a| a.requests).sum::<i64>(),
            me.totals.request_count
        );
        assert_eq!(amounts.filter_map(|a| a.usd).sum::<f64>(), 31.0);
    }
}

#[tokio::test]
async fn admin_controls_auto_updates_on_usage_heartbeats() {
    let server = TestServer::new();
    let admin = server.login(WEB).await;
    for enabled in [false, true] {
        let updated = settings(
            &server,
            admin.cookie(),
            json!({"auto_update_agents": enabled}),
        )
        .await;
        assert_eq!(updated.auto_update_agents, enabled);
        assert_eq!(
            settings(
                &server,
                admin.cookie(),
                json!({"usage_interval_minutes": 5})
            )
            .await
            .auto_update_agents,
            enabled
        );
        let view: Value = server
            .web("GET", "/api/v1/admin/settings", admin.cookie(), None)
            .await
            .ok_json(StatusCode::OK);
        assert_eq!(view["auto_update_agents"], enabled);
        let reply: Value = ingest(&server, "usage", INGEST, usage("collector", 0))
            .await
            .ok_json(StatusCode::OK);
        assert_eq!(reply["sync_policy"]["auto_update"], enabled);
        assert!(reply["sync_policy"].get("agent_version").is_none());
    }
    std::fs::write(server.binaries_dir.join("VERSION"), "0.5.0\n").unwrap();
    let reply: Value = ingest(&server, "usage", INGEST, usage("collector", 0))
        .await
        .ok_json(StatusCode::OK);
    assert_eq!(reply["sync_policy"]["agent_version"], "0.5.0");

    std::fs::write(server.binaries_dir.join("VERSION"), "not-a-semver\n").unwrap();
    let reply: Value = ingest(&server, "usage", INGEST, usage("collector", 0))
        .await
        .ok_json(StatusCode::OK);
    assert!(reply["sync_policy"].get("agent_version").is_none());
}

#[tokio::test]
async fn trend_scopes_identity_models_and_prices_to_the_session() {
    let server = TestServer::new();
    let path = "/api/v1/dashboard/me?range=5h";
    server
        .request("GET", path, None, None)
        .await
        .expect_status(StatusCode::UNAUTHORIZED);
    let login = server.login(WEB).await;
    let admin = login.cookie();
    let b = server.create_member(admin, "Private B").await;
    let c = server.create_member(admin, "Private C").await;
    let other = server.login(&b.web_token).await;
    let now = chrono::Utc::now().timestamp() - 60;
    for (token, device, source, model, cost) in [
        (INGEST, "a", "agy-cli", "MODEL_PLACEHOLDER_M404", None),
        (INGEST, "a", "agy-cli", "claude-sonnet-5-5", Some(0.5)),
        (INGEST, "a", "agy-cli", "not-gemini", None),
        (INGEST, "a", "hermes", "gemini", None),
        (INGEST, "a", "hermes-pilot", "gemini", None),
        (&b.ingest_token, "private-b", "source-b", "gpt-secret", None),
        (
            &c.ingest_token,
            "private-c",
            "source-c",
            "claude-secret",
            Some(1.0),
        ),
    ] {
        let mut body = usage(device, 1_000_000);
        body["buckets"][0] = json!({
            "source":source,"model":model,"bucket_start":now,"input_tokens":1_000_000,
            "cached_tokens":0,"output_tokens":0,"thinking_tokens":0,"request_count":1,"est_cost_usd":cost
        });
        ingest(&server, "usage", token, body)
            .await
            .expect_status(StatusCode::OK);
    }
    for mode in ["transparent", "anonymous_others"] {
        settings(&server, admin, json!({"visibility_mode":mode})).await;
        for cookie in [admin, other.cookie()] {
            let response = server.web("GET", path, cookie, None).await;
            let raw = std::str::from_utf8(&response.body).unwrap();
            let data = response.ok_json::<Value>(StatusCode::OK);
            if mode == "anonymous_others" {
                let forbidden = if cookie == admin {
                    ["Private B", "source-b", "private-b", "gpt-secret"]
                } else {
                    ["Test Admin", "agy-cli", "not-gemini", "claude-sonnet"]
                };
                for value in forbidden {
                    assert!(!raw.contains(value), "leaked {value}");
                }
            }
            let t = &data["trend"];
            assert_eq!(t["visibility_mode"], mode);
            assert_eq!(
                t["end"].as_i64().unwrap() - t["start"].as_i64().unwrap(),
                18000
            );
            assert_eq!(t["base_seconds"], 300);
            assert_eq!(t["sample_seconds"], 600);
            let rows = t["usage"].as_array().unwrap();
            assert_eq!(rows.len(), if mode == "transparent" { 3 } else { 2 });
            assert!(rows.iter().all(|r| r["pool"] == "Claude & GPT"));
            assert!(
                !raw.contains("private-c")
                    && !raw.contains("source-c")
                    && !raw.contains("claude-secret")
            );
            let mine = rows.iter().find(|r| r["is_self"] == true).unwrap();
            if cookie == admin {
                assert_eq!(data["totals"]["request_count"], 3);
                assert_eq!(data["totals"]["partial"], true);
                assert_eq!(mine["model"], "claude-sonnet-5-5");
                assert_eq!(mine["amount"]["tokens"], 2000000);
                assert_eq!(mine["amount"]["usd"], 2.5);
                assert_eq!(t["unassigned"]["tokens"], 1000000);
                assert!(t["unassigned"]["usd"].is_null());
                assert!(!raw.contains("gpt-secret"));
            } else {
                assert_eq!(
                    t["unassigned"],
                    json!({"requests":1,"tokens":1000000,"usd":null,"partial":false})
                );
                assert_eq!(mine["model"], "gpt-secret");
                assert!(!raw.contains("sonnet"));
            }
            for row in rows.iter().filter(|r| r["is_self"] == false) {
                assert!(row["model"].is_null());
                if mode == "anonymous_others" {
                    assert!(!raw.contains("Private C"));
                    assert!(row["member_id"].is_null() && row["member_name"].is_null());
                    assert_eq!(
                        row["amount"]["requests"],
                        if cookie == admin { 2 } else { 3 }
                    );
                    if cookie == admin {
                        assert_eq!(row["amount"]["partial"], true);
                    }
                } else {
                    assert!(row["member_id"].is_number() && row["member_name"].is_string());
                }
            }
        }
    }
}

#[tokio::test]
async fn trend_history_keeps_one_predecessor_and_last_write_per_instant() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let now = chrono::Utc::now().timestamp();
    for (offset, pct) in [
        (21000, 99.),
        (19000, 80.),
        (100, 65.),
        (200, 70.),
        (100, 0.),
    ] {
        let body = json!({
            "protocol_version":PROTOCOL_VERSION,"device":usage("probe-only",0)["device"],
            "captured_at":now-offset,
            "pools":[{"pool_name":"Gemini","remaining_5h_pct":pct,"reset_5h_at":now+600}]
        });
        ingest(&server, "quota", INGEST, body)
            .await
            .expect_status(StatusCode::OK);
    }
    let data = server
        .web("GET", "/api/v1/dashboard/me", login.cookie(), None)
        .await
        .ok_json::<Value>(StatusCode::OK);
    assert!(!data.to_string().contains("probe-only"));
    let history = data["trend"]["history"].as_array().unwrap();
    assert_eq!(
        history
            .iter()
            .map(|r| r["remaining_5h_pct"].as_f64().unwrap())
            .collect::<Vec<_>>(),
        [80., 70., 0.]
    );
    assert_eq!(history[1]["at"], now - 200);
    assert_eq!(history[1]["reset_5h_at"], now + 600);
    assert!(history[1]["remaining_7d_pct"].is_null());
}

#[tokio::test]
async fn trend_includes_both_endpoints_and_groups_gemini_aliases_across_buckets() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let mut body = usage("boundaries", 1);
    let template = body["buckets"][0].clone();
    // Populate every second around each edge so a wall-clock tick cannot move the fixture off the boundary.
    let now = chrono::Utc::now().timestamp();
    let mut buckets = Vec::new();
    for edge in [now - 18000, now - 17700, now] {
        for delta in -2..=60 {
            let mut row = template.clone();
            row["bucket_start"] = json!(edge + delta);
            row["model"] = json!(if delta % 2 == 0 {
                "MODEL_PLACEHOLDER_M535"
            } else {
                "gemini-4-neon"
            });
            buckets.push(row);
        }
    }
    body["buckets"] = json!(buckets);
    ingest(&server, "usage", INGEST, body)
        .await
        .expect_status(StatusCode::OK);
    let data: DashboardMeResponse = server
        .web("GET", "/api/v1/dashboard/me", login.cookie(), None)
        .await
        .ok_json(StatusCode::OK);
    let trend = data.trend.unwrap();
    let elapsed = trend.end - now;
    assert!((0..60).contains(&elapsed));
    assert_eq!(data.time_series.first().unwrap().bucket_start, trend.start);
    assert_eq!(data.time_series.last().unwrap().bucket_start, trend.end);
    assert!(trend
        .usage
        .iter()
        .all(|u| u.pool == "Gemini" && u.model.as_deref() == Some("gemini-4-neon")));
    assert_eq!(
        trend
            .usage
            .iter()
            .map(|u| (u.at, u.amount.requests))
            .collect::<Vec<_>>(),
        [
            (trend.start, 63),
            (trend.start + 300, 61 - elapsed),
            (trend.end - 300, 3 + elapsed)
        ]
    );
    assert_eq!(data.totals.request_count, 127);
}

#[tokio::test]
async fn capacity_residual_is_admin_only_in_both_visibility_modes() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let admin = login.cookie();
    let member = server.create_member(admin, "Sample").await;
    let viewer = server.login(&member.web_token).await;
    let now = chrono::Utc::now().timestamp();
    let mut data = usage("capacity-probe", 10);
    data["buckets"][0]["bucket_start"] = json!(now - 7200);
    data["buckets"][0]["est_cost_usd"] = json!(7.0);
    let mut excluded = data["buckets"][0].clone();
    excluded["source"] = json!("hermes-pilot");
    data["buckets"].as_array_mut().unwrap().push(excluded);
    ingest(&server, "usage", INGEST, data.clone())
        .await
        .expect_status(StatusCode::OK);
    for (at, left) in [(now - 7500, 95.0), (now - 600, 80.0), (now - 600, 85.0)] {
        ingest(
            &server,
            "quota",
            INGEST,
            json!({
                "protocol_version":PROTOCOL_VERSION, "device":data["device"], "captured_at":at,
                "pools":[{"pool_name":"Gemini","remaining_7d_pct":left}]
            }),
        )
        .await
        .expect_status(StatusCode::OK);
    }
    for mode in ["transparent", "anonymous_others"] {
        settings(&server, admin, json!({"visibility_mode":mode})).await;
        let mut public = None;
        for (cookie, is_admin) in [(admin, true), (viewer.cookie(), false)] {
            let response = server
                .request(
                    "GET",
                    "/api/v1/dashboard/summary",
                    Some((header::COOKIE, cookie)),
                    None,
                )
                .await
                .ok_json::<Value>(StatusCode::OK);
            let mut estimate = response["quota_pools"][0]["capacity_estimate"].clone();
            assert_eq!(estimate["mixed_weekly_usd"], 70.0);
            if is_admin {
                assert!(estimate
                    .as_object_mut()
                    .unwrap()
                    .remove("residual")
                    .unwrap()
                    .is_object());
                public = Some(estimate);
            } else {
                assert!(estimate.get("residual").is_none());
                assert_eq!(Some(estimate), public);
            }
        }
    }
}

#[path = "cases/capacity.rs"]
mod capacity_cases;

#[path = "cases/cycles.rs"]
mod cycle_cases;
