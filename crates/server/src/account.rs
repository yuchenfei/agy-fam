use axum::{extract::State, http::StatusCode, Extension, Json};
use protocol::{
    AdminDeviceView, ChangePasswordRequest, MemberIdentity, RotateIngestTokenResponse,
    UpdateProfileRequest,
};
use rusqlite::{params, OptionalExtension};

use crate::{
    auth::{
        hash_password, password_work, update_identity, valid_google_email, valid_username,
        verify_password,
    },
    body,
    db::member_name,
    App, Body, Error,
};

pub(crate) async fn rotate_ingest_token(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
) -> Result<Json<RotateIngestTokenResponse>, Error> {
    app.web(&session, false, |db, member| {
        Ok(Json(RotateIngestTokenResponse {
            ingest_token: db.rotate_ingest_token(member.id)?,
        }))
    })
    .await
}

pub(crate) async fn devices(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
) -> Result<Json<Vec<AdminDeviceView>>, Error> {
    app.web(&session, false, |db, member| {
        Ok(Json(db.devices(Some(member.id))?))
    })
    .await
}

pub(crate) async fn profile(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
    request: Body<UpdateProfileRequest>,
) -> Result<Json<MemberIdentity>, Error> {
    app.web(&session, false, move |db, member| {
        let request = body(request)?;
        let username = request.username.as_deref().map(valid_username).transpose()?;
        let name = request.name.as_deref().map(member_name).transpose()?;
        let google_email = request.google_email.as_deref().map(valid_google_email).transpose()?;
        let member = update_identity(
            &db.conn,
            "UPDATE members SET username = COALESCE(?2, username), name = COALESCE(?3, name),
                google_email = COALESCE(?4, google_email)
             WHERE id = ?1 AND enabled = 1 RETURNING id, name, role, username, password_hash IS NULL, google_email",
            params![member.id, username, name, google_email],
        )?.ok_or(Error::Unauthorized)?;
        Ok(Json(member))
    }).await
}

pub(crate) async fn change_password(
    State(app): State<App>,
    Extension(session): Extension<crate::WebSession>,
    request: Body<ChangePasswordRequest>,
) -> Result<StatusCode, Error> {
    const INCORRECT_PASSWORD: Error = Error::Credentials("invalid current password");
    let keep_hash = session.hash.clone();
    let (old_hash, request) = app
        .web(&session, false, move |db, member| {
            let request = body(request)?;
            let hash: String = db
                .conn
                .query_row(
                    "SELECT password_hash FROM members WHERE id = ?1 AND password_hash IS NOT NULL",
                    [member.id],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(INCORRECT_PASSWORD)?;
            Ok((hash, request))
        })
        .await?;
    let (old_hash, new_hash) = password_work(&app, move || {
        if !verify_password(&old_hash, &request.current_password)? {
            return Err(INCORRECT_PASSWORD);
        }
        Ok((old_hash, hash_password(&request.new_password)?))
    })
    .await?;
    app.web(&session, false, move |db, member| {
        let tx = db.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE members SET password_hash = ?2 WHERE id = ?1 AND enabled = 1 AND password_hash = ?3",
            params![member.id, new_hash, old_hash],
        )?;
        if changed == 0 {
            return Err(INCORRECT_PASSWORD);
        }
        crate::db::revoke_sessions(&tx, member.id, Some(&keep_hash))?;
        tx.commit()?;
        Ok(StatusCode::NO_CONTENT)
    }).await
}
