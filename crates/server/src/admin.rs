use axum::{
    extract::{rejection::QueryRejection, Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use protocol::{
    AdminDeviceView, AdminMemberView, CreateMemberRequest, CreateMemberResponse,
    ResetLoginResponse, RotateIngestTokenResponse, SettingsView, UpdateMemberRequest,
    UpdateMemberResponse, UpdateSettingsRequest, MAX_PROBE_STALE_CYCLES, MAX_SYNC_INTERVAL_MINUTES,
    MIN_PROBE_STALE_CYCLES, MIN_SYNC_INTERVAL_MINUTES,
};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::Deserialize;

use crate::{
    body,
    db::{enum_name, insert_member, member_name, member_view, random_token, settings, token_hash},
    App, Body, Error,
};

pub(crate) async fn members(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
) -> Result<Json<Vec<AdminMemberView>>, Error> {
    app.web(&session, true, |db, _| {
        let mut statement = db
            .conn
            .prepare("SELECT id, name, role, enabled, created_at, username, password_hash IS NOT NULL, google_email FROM members ORDER BY id")?;
        let rows = statement
            .query_map([], member_view)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Json(rows))
    })
    .await
}

pub(crate) async fn create_member(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
    request: Body<CreateMemberRequest>,
) -> Result<impl IntoResponse, Error> {
    app.web(&session, true, |db, _| {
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
    Extension(session): Extension<crate::WebSession>,
    Path(id): Path<i64>,
    options: Result<Query<MemberOptions>, QueryRejection>,
    request: Body<UpdateMemberRequest>,
) -> Result<Response, Error> {
    app.web(&session, true, move |db, _| {
        let Query(options) = options.map_err(|err| Error::BadRequest(err.body_text()))?;
        let request = body(request)?;
        let name = request.name.as_deref().map(member_name).transpose()?;
        let tokens = options.rotate_tokens.then(|| (random_token(), random_token()));
        let web_hash = tokens.as_ref().map(|(web, _)| token_hash(web));
        let ingest_hash = tokens.as_ref().map(|(_, ingest)| token_hash(ingest));
        let tx = db.conn.transaction()?;
        let member = tx.query_row(
            "UPDATE members SET name = COALESCE(?2, name), role = COALESCE(?3, role), enabled = COALESCE(?4, enabled),
                web_token_hash = COALESCE(?5, web_token_hash), ingest_token_hash = COALESCE(?6, ingest_token_hash)
             WHERE id = ?1 RETURNING id, name, role, enabled, created_at, username, password_hash IS NOT NULL, google_email",
            params![id, name, request.role.map(enum_name), request.enabled, web_hash, ingest_hash],
            member_view,
        ).optional()?.ok_or(Error::NotFound)?;
        if !member.enabled || tokens.is_some() {
            crate::db::revoke_sessions(&tx, id, None)?;
        }
        tx.commit()?;
        Ok(match tokens {
            Some((web_token, ingest_token)) => Json(CreateMemberResponse { member, web_token, ingest_token }).into_response(),
            None => Json(UpdateMemberResponse { member }).into_response(),
        })
    }).await
}

pub(crate) async fn reset_login(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
    Path(id): Path<i64>,
) -> Result<Json<ResetLoginResponse>, Error> {
    app.web(&session, true, move |db, _| {
        let web_token = random_token();
        let tx = db.conn.transaction()?;
        let member = tx.query_row(
                "UPDATE members SET password_hash = NULL, web_token_hash = ?2 WHERE id = ?1
             RETURNING id, name, role, enabled, created_at, username, password_hash IS NOT NULL, google_email",
                params![id, token_hash(&web_token)],
                member_view,
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        crate::db::revoke_sessions(&tx, id, None)?;
        tx.commit()?;
        Ok(Json(ResetLoginResponse { member, web_token }))
    })
    .await
}

pub(crate) async fn rotate_ingest_token(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
    Path(id): Path<i64>,
) -> Result<Json<RotateIngestTokenResponse>, Error> {
    app.web(&session, true, move |db, _| {
        Ok(Json(RotateIngestTokenResponse {
            ingest_token: db.rotate_ingest_token(id)?,
        }))
    })
    .await
}

pub(crate) async fn devices(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
) -> Result<Json<Vec<AdminDeviceView>>, Error> {
    app.web(&session, true, |db, _| Ok(Json(db.devices(None)?)))
        .await
}

pub(crate) async fn get_settings(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
) -> Result<Json<SettingsView>, Error> {
    app.web(&session, true, |db, _| Ok(Json(settings(&db.conn)?)))
        .await
}

pub(crate) async fn update_settings(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
    request: Body<UpdateSettingsRequest>,
) -> Result<Json<SettingsView>, Error> {
    app.web(&session, true, |db, _| {
        let request = body(request)?;
        let tx = db
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = settings(&tx)?;
        let usage_interval = request
            .usage_interval_minutes
            .unwrap_or(current.usage_interval_minutes);
        let quota_interval = request
            .quota_interval_minutes
            .unwrap_or(current.quota_interval_minutes);
        let stale_cycles = request
            .probe_stale_cycles
            .unwrap_or(current.probe_stale_cycles);
        for (field, value, min, max) in [
            (
                "usage_interval_minutes",
                usage_interval,
                MIN_SYNC_INTERVAL_MINUTES,
                MAX_SYNC_INTERVAL_MINUTES,
            ),
            (
                "quota_interval_minutes",
                quota_interval,
                MIN_SYNC_INTERVAL_MINUTES,
                MAX_SYNC_INTERVAL_MINUTES,
            ),
            (
                "probe_stale_cycles",
                stale_cycles,
                MIN_PROBE_STALE_CYCLES,
                MAX_PROBE_STALE_CYCLES,
            ),
        ] {
            if !(min..=max).contains(&value) {
                return Err(Error::BadRequest(format!(
                    "{field} must be between {min} and {max}"
                )));
            }
        }
        for (key, value) in [
            ("visibility_mode", request.visibility_mode.map(enum_name)),
            (
                "auto_update_agents",
                request.auto_update_agents.map(|value| value.to_string()),
            ),
            (
                "usage_interval_minutes",
                request
                    .usage_interval_minutes
                    .map(|value| value.to_string()),
            ),
            (
                "quota_interval_minutes",
                request
                    .quota_interval_minutes
                    .map(|value| value.to_string()),
            ),
            (
                "probe_stale_cycles",
                request.probe_stale_cycles.map(|value| value.to_string()),
            ),
        ] {
            if let Some(value) = value {
                tx.execute(
                    "UPDATE settings SET value = ?2 WHERE key = ?1",
                    params![key, value],
                )?;
            }
        }
        let view = settings(&tx)?;
        tx.commit()?;
        Ok(Json(view))
    })
    .await
}
