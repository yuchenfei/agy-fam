use axum::{
    extract::{rejection::QueryRejection, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use protocol::{
    AdminDeviceView, AdminMemberView, CreateMemberRequest, CreateMemberResponse,
    ResetLoginResponse, RotateIngestTokenResponse, SettingsView, UpdateMemberRequest,
    UpdateMemberResponse, UpdateSettingsRequest,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;

use crate::{
    body,
    db::{
        enum_name, insert_member, member_name, member_view, parse_enum, random_token, token_hash,
    },
    App, Body, Error,
};

pub(crate) async fn members(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Json<Vec<AdminMemberView>>, Error> {
    app.web(&headers, true, |db, _| {
        let mut statement = db
            .conn
            .prepare("SELECT id, name, role, enabled, created_at, username, password_hash IS NOT NULL FROM members ORDER BY id")?;
        let rows = statement
            .query_map([], member_view)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Json(rows))
    })
    .await
}

pub(crate) async fn create_member(
    State(app): State<App>,
    headers: HeaderMap,
    request: Body<CreateMemberRequest>,
) -> Result<impl IntoResponse, Error> {
    app.web(&headers, true, |db, _| {
        let request = body(request)?;
        let web_token = random_token();
        let ingest_token = random_token();
        let member = insert_member(
            &db.conn,
            &request.name,
            request.role,
            &web_token,
            &ingest_token,
        )?;
        Ok((
            StatusCode::CREATED,
            Json(CreateMemberResponse {
                member,
                web_token,
                ingest_token,
            }),
        ))
    })
    .await
}

#[derive(Deserialize)]
pub(crate) struct MemberOptions {
    #[serde(default)]
    rotate_tokens: bool,
}

pub(crate) async fn update_member(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    options: Result<Query<MemberOptions>, QueryRejection>,
    request: Body<UpdateMemberRequest>,
) -> Result<Response, Error> {
    app.web(&headers, true, move |db, _| {
        let Query(options) = options.map_err(|err| Error::BadRequest(err.body_text()))?;
        let request = body(request)?;
        let name = request.name.as_deref().map(member_name).transpose()?;
        let tokens = options.rotate_tokens.then(|| (random_token(), random_token()));
        let web_hash = tokens.as_ref().map(|(web, _)| token_hash(web));
        let ingest_hash = tokens.as_ref().map(|(_, ingest)| token_hash(ingest));
        let member = db.conn.query_row(
            "UPDATE members SET name = COALESCE(?2, name), role = COALESCE(?3, role), enabled = COALESCE(?4, enabled),
                web_token_hash = COALESCE(?5, web_token_hash), ingest_token_hash = COALESCE(?6, ingest_token_hash)
             WHERE id = ?1 RETURNING id, name, role, enabled, created_at, username, password_hash IS NOT NULL",
            params![id, name, request.role.map(enum_name), request.enabled, web_hash, ingest_hash],
            member_view,
        ).optional()?.ok_or(Error::NotFound)?;
        if !member.enabled || tokens.is_some() {
            db.sessions.retain(|_, session| session.member_id != id);
        }
        Ok(match tokens {
            Some((web_token, ingest_token)) => Json(CreateMemberResponse { member, web_token, ingest_token }).into_response(),
            None => Json(UpdateMemberResponse { member }).into_response(),
        })
    }).await
}

pub(crate) async fn reset_login(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<ResetLoginResponse>, Error> {
    app.web(&headers, true, move |db, _| {
        let web_token = random_token();
        let member = db
            .conn
            .query_row(
                "UPDATE members SET password_hash = NULL, web_token_hash = ?2 WHERE id = ?1
             RETURNING id, name, role, enabled, created_at, username, password_hash IS NOT NULL",
                params![id, token_hash(&web_token)],
                member_view,
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        db.revoke_sessions(id, None);
        Ok(Json(ResetLoginResponse { member, web_token }))
    })
    .await
}

pub(crate) async fn rotate_ingest_token(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<RotateIngestTokenResponse>, Error> {
    app.web(&headers, true, move |db, _| {
        Ok(Json(RotateIngestTokenResponse {
            ingest_token: db.rotate_ingest_token(id)?,
        }))
    })
    .await
}

pub(crate) async fn devices(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Json<Vec<AdminDeviceView>>, Error> {
    app.web(&headers, true, |db, _| Ok(Json(db.devices(None)?)))
        .await
}

pub(crate) fn settings(conn: &Connection) -> rusqlite::Result<SettingsView> {
    conn.query_row(
        "SELECT v.value, CAST(p.value AS INTEGER) FROM settings v CROSS JOIN settings p
         WHERE v.key = 'visibility_mode' AND p.key = 'probe_stale_minutes'",
        [],
        |row| {
            Ok(SettingsView {
                visibility_mode: parse_enum(row, 0)?,
                probe_stale_minutes: row.get(1)?,
            })
        },
    )
}

pub(crate) async fn get_settings(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Json<SettingsView>, Error> {
    app.web(&headers, true, |db, _| Ok(Json(settings(&db.conn)?)))
        .await
}

pub(crate) async fn update_settings(
    State(app): State<App>,
    headers: HeaderMap,
    request: Body<UpdateSettingsRequest>,
) -> Result<Json<SettingsView>, Error> {
    app.web(&headers, true, |db, _| {
        let request = body(request)?;
        let tx = db.conn.transaction()?;
        if let Some(mode) = request.visibility_mode {
            tx.execute(
                "UPDATE settings SET value = ?1 WHERE key = 'visibility_mode'",
                [enum_name(mode)],
            )?;
        }
        if let Some(minutes) = request.probe_stale_minutes {
            tx.execute(
                "UPDATE settings SET value = ?1 WHERE key = 'probe_stale_minutes'",
                [minutes.to_string()],
            )?;
        }
        let view = settings(&tx)?;
        tx.commit()?;
        Ok(Json(view))
    })
    .await
}
