use axum::{
    extract::{rejection::QueryRejection, Query, State},
    http::HeaderMap,
    Json,
};
use protocol::{
    DashboardMeResponse, DashboardSummaryResponse, DeviceBreakdown, InstallGuideResponse,
    MemberUsageSummary, ModelBreakdown, ProbeStatus, QuotaPoolSnapshot, QuotaPoolView,
    SourceBreakdown, TimeRange, TimeSeriesPoint, UsageTotals, VisibilityMode,
};
use rusqlite::{functions::FunctionFlags, params, Connection, OptionalExtension, Row};
use serde::Deserialize;

use crate::{
    db::{now, parse_enum, settings},
    pricing::canonical_model,
    App, Error, PricingCatalog,
};

#[derive(Deserialize)]
pub(crate) struct RangeQuery {
    range: Option<TimeRange>,
}

type Range = Result<Query<RangeQuery>, QueryRejection>;

fn read_range(query: Range) -> Result<TimeRange, Error> {
    let Query(query) = query.map_err(|err| Error::BadRequest(err.body_text()))?;
    Ok(query.range.unwrap_or(TimeRange::Hours5))
}

const SUMS: &str = "COALESCE(SUM(u.input_tokens), 0), COALESCE(SUM(u.cached_tokens), 0),
    COALESCE(SUM(u.output_tokens), 0), COALESCE(SUM(u.thinking_tokens), 0),
    COALESCE(SUM(u.request_count), 0), SUM(COALESCE(u.est_cost_usd,
        estimate_usd(u.model, u.input_tokens, u.cached_tokens, u.output_tokens)))";

const NONEMPTY: &str = "HAVING SUM(u.input_tokens + u.cached_tokens + u.output_tokens) > 0
    OR SUM(u.request_count) > 0";

// Pin one immutable catalog snapshot across all queries in this dashboard request.
fn register_pricing(conn: &Connection, catalog: PricingCatalog) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("canonical_model", 1, flags, |ctx| {
        Ok(canonical_model(ctx.get_raw(0).as_str()?).to_owned())
    })?;
    conn.create_scalar_function("estimate_usd", 4, flags, move |ctx| {
        // A member with no matching usage still has a left join row.
        let Some(model) = ctx.get_raw(0).as_str_or_null()? else {
            return Ok(None);
        };
        Ok(catalog.estimate(model, ctx.get(1)?, ctx.get(2)?, ctx.get(3)?))
    })
}

// Older collectors reported OAuth usage under `hermes`.
const FAMILY_SOURCE: &str = "u.source NOT IN ('hermes-pilot', 'hermes')";

fn totals(row: &Row<'_>, offset: usize) -> rusqlite::Result<UsageTotals> {
    Ok(UsageTotals {
        input_tokens: row.get(offset)?,
        cached_tokens: row.get(offset + 1)?,
        output_tokens: row.get(offset + 2)?,
        thinking_tokens: row.get(offset + 3)?,
        request_count: row.get(offset + 4)?,
        est_cost_usd: row.get(offset + 5)?,
    })
}

fn probe_status(
    conn: &Connection,
    member_id: i64,
    reveal: bool,
    ts: i64,
    minutes: u32,
) -> rusqlite::Result<ProbeStatus> {
    let latest = conn
        .query_row(
            "SELECT CASE WHEN ?2 OR d.member_id = ?1 THEN d.id END, d.last_seen_at
         FROM devices d JOIN members m ON m.id = d.member_id
         WHERE d.is_quota_probe = 1 AND m.enabled = 1 ORDER BY d.last_seen_at DESC, d.id LIMIT 1",
            params![member_id, reveal],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let (device_id, last_seen_at) = match latest {
        Some((device_id, seen)) => (device_id, Some(seen)),
        None => (None, None),
    };
    let stale = last_seen_at.is_none_or(|seen| ts.saturating_sub(seen) > i64::from(minutes) * 60);
    Ok(ProbeStatus {
        stale,
        device_id,
        last_seen_at,
        stale_after_minutes: minutes,
    })
}

fn latest_quota(
    conn: &Connection,
    member_id: i64,
    reveal: bool,
) -> rusqlite::Result<Vec<QuotaPoolView>> {
    let mut statement = conn.prepare(
        "WITH ranked AS (
             SELECT q.*, ROW_NUMBER() OVER (PARTITION BY pool_name ORDER BY captured_at DESC, id DESC) AS rank
             FROM quota_snapshots q
         )
         SELECT q.pool_name, q.remaining_5h_pct, q.reset_5h_at, q.remaining_7d_pct, q.reset_7d_at, q.captured_at,
                CASE WHEN ?2 OR d.member_id = ?1 THEN q.source_device_id END
         FROM ranked q JOIN devices d ON d.id = q.source_device_id WHERE q.rank = 1 ORDER BY q.pool_name",
    )?;
    let rows = statement.query_map(params![member_id, reveal], |row| {
        Ok(QuotaPoolView {
            snapshot: QuotaPoolSnapshot {
                pool_name: row.get(0)?,
                remaining_5h_pct: row.get(1)?,
                reset_5h_at: row.get(2)?,
                remaining_7d_pct: row.get(3)?,
                reset_7d_at: row.get(4)?,
            },
            captured_at: row.get(5)?,
            source_device_id: row.get(6)?,
        })
    })?;
    rows.collect()
}

fn member_summaries(
    conn: &Connection,
    member_id: i64,
    reveal: bool,
    start: i64,
    end: i64,
) -> rusqlite::Result<Vec<MemberUsageSummary>> {
    let group = if reveal { "m.id" } else { "m.id = ?1" };
    let mut statement = conn.prepare(&format!(
        "SELECT CASE WHEN ?4 OR m.id = ?1 THEN m.id END,
                CASE WHEN ?4 OR m.id = ?1 THEN m.name END, m.id = ?1, {SUMS}
         FROM members m LEFT JOIN usage_buckets u ON m.id = u.member_id
             AND u.bucket_start BETWEEN ?2 AND ?3 AND {FAMILY_SOURCE}
         GROUP BY {group} ORDER BY m.id = ?1 DESC, m.id",
    ))?;
    let rows = statement.query_map(params![member_id, start, end, reveal], |row| {
        Ok(MemberUsageSummary {
            member_id: row.get(0)?,
            member_name: row.get(1)?,
            is_self: row.get(2)?,
            totals: totals(row, 3)?,
        })
    })?;
    rows.collect()
}

pub(crate) async fn summary(
    State(app): State<App>,
    headers: HeaderMap,
    query: Range,
) -> Result<Json<DashboardSummaryResponse>, Error> {
    let catalog = app.pricing.read().await.clone();
    app.web(&headers, false, move |db, member| {
        register_pricing(&db.conn, catalog)?;
        let range = read_range(query)?;
        let ts = now();
        let tx = db.conn.transaction()?;
        let config = settings(&tx)?;
        let reveal = config.visibility_mode == VisibilityMode::Transparent;
        let response = DashboardSummaryResponse {
            range,
            visibility_mode: config.visibility_mode,
            probe_status: probe_status(&tx, member.id, reveal, ts, config.probe_stale_minutes)?,
            quota_pools: latest_quota(&tx, member.id, reveal)?,
            members: member_summaries(&tx, member.id, reveal, ts - range.seconds(), ts)?,
        };
        tx.commit()?;
        Ok(Json(response))
    })
    .await
}

pub(crate) async fn me(
    State(app): State<App>,
    headers: HeaderMap,
    query: Range,
) -> Result<Json<DashboardMeResponse>, Error> {
    let catalog = app.pricing.read().await.clone();
    app.web(&headers, false, move |db, member| {
        register_pricing(&db.conn, catalog)?;
        let range = read_range(query)?;
        let ts = now();
        let start = ts - range.seconds();
        let bindings = params![member.id, start, ts];
        let tx = db.conn.transaction()?;
        let member_filter = "WHERE u.member_id = ?1 AND u.bucket_start BETWEEN ?2 AND ?3";
        let filter = format!("{member_filter} AND {FAMILY_SOURCE}");
        let overall = tx.query_row(
            &format!("SELECT {SUMS} FROM usage_buckets u {filter}"), bindings, |row| totals(row, 0),
        )?;
        let by_source = tx.prepare(&format!(
            "SELECT u.source, {SUMS} FROM usage_buckets u {member_filter} AND u.source <> 'hermes'
             GROUP BY u.source {NONEMPTY} ORDER BY u.source",
        ))?.query_map(bindings, |r| Ok(SourceBreakdown { source: r.get(0)?, totals: totals(r, 1)? }))?
            .collect::<rusqlite::Result<_>>()?;
        let models = |condition: &str| {
            tx.prepare(&format!(
                "SELECT canonical_model(u.model), {SUMS} FROM usage_buckets u {member_filter}
                 AND {condition} GROUP BY 1 {NONEMPTY} ORDER BY 1",
            ))?.query_map(bindings, |r| Ok(ModelBreakdown { model: r.get(0)?, totals: totals(r, 1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()
        };
        let by_model = models(FAMILY_SOURCE)?;
        let pilot_by_model = models("u.source = 'hermes-pilot'")?;
        let by_device = tx.prepare(&format!(
            "SELECT d.id, d.device_name, d.os, {SUMS} FROM usage_buckets u JOIN devices d ON d.id = u.device_id
             {filter} GROUP BY d.id {NONEMPTY} ORDER BY d.id",
        ))?.query_map(bindings, |r| Ok(DeviceBreakdown {
            device_id: r.get(0)?, device_name: r.get(1)?, os: parse_enum(r, 2)?, totals: totals(r, 3)?,
        }))?.collect::<rusqlite::Result<_>>()?;
        let time_series = tx.prepare(&format!(
            "SELECT u.bucket_start, {SUMS} FROM usage_buckets u {filter} GROUP BY u.bucket_start ORDER BY u.bucket_start",
        ))?.query_map(bindings, |r| Ok(TimeSeriesPoint { bucket_start: r.get(0)?, totals: totals(r, 1)? }))?
            .collect::<rusqlite::Result<_>>()?;
        tx.commit()?;
        Ok(Json(DashboardMeResponse { range, totals: overall, by_source, by_model, pilot_by_model, by_device, time_series }))
    }).await
}

pub(crate) async fn install_guide(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Json<InstallGuideResponse>, Error> {
    let url = app.public_url.clone();
    app.web(&headers, false, move |_, _| {
        let installer_url = |script, quote: fn(&str) -> String| {
            let url = format!("{url}/{script}");
            if url
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b":/._-%".contains(&byte))
            {
                url
            } else {
                quote(&url)
            }
        };
        let shell = installer_url("install.sh", crate::distribution::bash_quote);
        let powershell = installer_url("install.ps1", crate::distribution::powershell_quote);
        let unix_command = format!("curl -fsSL {shell} | bash");
        Ok(Json(InstallGuideResponse {
            macos_command: unix_command.clone(),
            windows_command: format!("irm {powershell} | iex"),
            linux_command: unix_command,
        }))
    })
    .await
}
