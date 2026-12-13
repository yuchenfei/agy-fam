use axum::{
    extract::State,
    http::{header, HeaderMap},
    Json,
};
use protocol::{
    DeviceMeta, IngestQuotaRequest, IngestQuotaResponse, IngestUsageRequest, IngestUsageResponse,
    SyncPolicy, PROTOCOL_VERSION,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use crate::{
    body,
    db::{enum_name, now, settings, token_hash},
    App, Body, Error,
};

fn bearer(headers: &HeaderMap) -> Result<String, Error> {
    const MALFORMED: Error = Error::IngestUnauthorized(
        "missing or malformed Authorization: Bearer <ingest_token> header",
    );
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| std::str::from_utf8(h.as_bytes()).ok());
    let (scheme, token) = value
        .and_then(|value| value.split_once(' '))
        .ok_or(MALFORMED)?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return Err(MALFORMED);
    }
    if token.contains(char::is_whitespace) {
        return Err(Error::IngestUnauthorized(
            "ingest_token contains whitespace; trim spaces or newlines",
        ));
    }
    if !token.is_ascii() {
        return Err(MALFORMED);
    }
    Ok(token_hash(token))
}

fn authenticate(conn: &Connection, hash: &str) -> Result<i64, Error> {
    let member: Option<(i64, bool)> = conn
        .query_row(
            "SELECT id, enabled FROM members WHERE ingest_token_hash = ?1",
            [hash],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, true)) = member {
        return Ok(id);
    }
    let web_token = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM members WHERE web_token_hash = ?1)",
        [hash],
        |row| row.get(0),
    )?;
    let message = if web_token {
        "received a web_token; agy-agent requires an ingest_token"
    } else if member.is_some() {
        "member account is disabled"
    } else {
        "invalid or rotated ingest_token"
    };
    Err(Error::IngestUnauthorized(message))
}

fn validate_version(version: u32) -> Result<(), Error> {
    if version != PROTOCOL_VERSION {
        return Err(Error::BadRequest(format!(
            "unsupported protocol_version {version}"
        )));
    }
    Ok(())
}

fn heartbeat(
    conn: &Connection,
    member_id: i64,
    device: &DeviceMeta,
    is_quota_probe: bool,
    ts: i64,
) -> Result<(), Error> {
    let count = conn.execute(
        "INSERT INTO devices (id, member_id, device_name, os, agent_version, is_quota_probe, last_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (id) DO UPDATE SET device_name = excluded.device_name, os = excluded.os,
             agent_version = excluded.agent_version, is_quota_probe = excluded.is_quota_probe,
             last_seen_at = MAX(devices.last_seen_at, excluded.last_seen_at)
         WHERE devices.member_id = excluded.member_id",
        params![device.device_id, member_id, device.device_name, enum_name(device.os), device.agent_version, is_quota_probe, ts],
    )?;
    if count == 0 {
        return Err(Error::DeviceConflict);
    }
    Ok(())
}

pub(crate) async fn usage(
    State(app): State<App>,
    headers: HeaderMap,
    request: Body<IngestUsageRequest>,
) -> Result<Json<IngestUsageResponse>, Error> {
    let hash = bearer(&headers)?;
    let binaries_dir = app.binaries_dir.clone();
    app.run(move |db| {
        let tx = db.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let member_id = authenticate(&tx, &hash)?;
        let request = body(request)?;
        validate_version(request.protocol_version)?;
        request.validate()?;
        let ts = now();
        let device = &request.device;
        heartbeat(&tx, member_id, device, device.is_quota_probe, ts)?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO usage_buckets (member_id, device_id, source, model, bucket_start,
                     input_tokens, cached_tokens, output_tokens, thinking_tokens, request_count, est_cost_usd, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT (device_id, source, model, bucket_start) DO UPDATE SET
                     input_tokens = excluded.input_tokens, cached_tokens = excluded.cached_tokens,
                     output_tokens = excluded.output_tokens, thinking_tokens = excluded.thinking_tokens,
                     request_count = excluded.request_count, est_cost_usd = excluded.est_cost_usd,
                     updated_at = excluded.updated_at",
            )?;
            for bucket in &request.buckets {
                insert.execute(params![member_id, device.device_id, bucket.source, bucket.model, bucket.bucket_start,
                    bucket.input_tokens, bucket.cached_tokens, bucket.output_tokens, bucket.thinking_tokens,
                    bucket.request_count, bucket.est_cost_usd, ts])?;
            }
        }
        let config = settings(&tx)?;
        let google_email = tx.query_row(
            "SELECT google_email FROM members WHERE id = ?1",
            [member_id],
            |row| row.get(0),
        )?;
        tx.commit()?;
        let agent_version = crate::distribution::agent_version(&binaries_dir);
        Ok(Json(IngestUsageResponse {
            accepted_buckets: request.buckets.len(),
            sync_policy: Some(SyncPolicy {
                usage_interval_minutes: config.usage_interval_minutes,
                quota_interval_minutes: config.quota_interval_minutes,
                google_email,
                agent_version,
                auto_update: config.auto_update_agents,
            }),
        }))
    }).await
}

pub(crate) async fn quota(
    State(app): State<App>,
    headers: HeaderMap,
    request: Body<IngestQuotaRequest>,
) -> Result<Json<IngestQuotaResponse>, Error> {
    let hash = bearer(&headers)?;
    app.run(move |db| {
        let tx = db.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let member_id = authenticate(&tx, &hash)?;
        let request = body(request)?;
        validate_version(request.protocol_version)?;
        request.validate()?;
        heartbeat(&tx, member_id, &request.device, true, now())?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO quota_snapshots (captured_at, source_device_id, pool_name, remaining_5h_pct,
                     reset_5h_at, remaining_7d_pct, reset_7d_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for pool in &request.pools {
                insert.execute(params![request.captured_at, request.device.device_id, pool.pool_name,
                    pool.remaining_5h_pct, pool.reset_5h_at, pool.remaining_7d_pct, pool.reset_7d_at])?;
            }
        }
        tx.commit()?;
        Ok(Json(IngestQuotaResponse { accepted_pools: request.pools.len() }))
    }).await
}
