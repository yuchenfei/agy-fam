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
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Deserialize;

use crate::{
    admin::settings,
    db::{now, parse_enum},
    App, Error,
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
    COALESCE(SUM(u.request_count), 0), SUM(u.est_cost_usd)";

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
         FROM members m LEFT JOIN usage_buckets u ON m.id = u.member_id AND u.bucket_start BETWEEN ?2 AND ?3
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
    app.web(&headers, false, |db, member| {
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
    app.web(&headers, false, |db, member| {
        let range = read_range(query)?;
        let ts = now();
        let start = ts - range.seconds();
        let bindings = params![member.id, start, ts];
        let tx = db.conn.transaction()?;
        let filter = "WHERE u.member_id = ?1 AND u.bucket_start BETWEEN ?2 AND ?3";
        let overall = tx.query_row(
            &format!("SELECT {SUMS} FROM usage_buckets u {filter}"), bindings, |row| totals(row, 0),
        )?;
        let by_source = tx.prepare(&format!(
            "SELECT u.source, {SUMS} FROM usage_buckets u {filter} GROUP BY u.source ORDER BY u.source",
        ))?.query_map(bindings, |r| Ok(SourceBreakdown { source: r.get(0)?, totals: totals(r, 1)? }))?
            .collect::<rusqlite::Result<_>>()?;
        let by_model = tx.prepare(&format!(
            "SELECT u.model, {SUMS} FROM usage_buckets u {filter} GROUP BY u.model ORDER BY u.model",
        ))?.query_map(bindings, |r| Ok(ModelBreakdown { model: r.get(0)?, totals: totals(r, 1)? }))?
            .collect::<rusqlite::Result<_>>()?;
        let by_device = tx.prepare(&format!(
            "SELECT d.id, d.device_name, d.os, {SUMS} FROM usage_buckets u JOIN devices d ON d.id = u.device_id
             {filter} GROUP BY d.id ORDER BY d.id",
        ))?.query_map(bindings, |r| Ok(DeviceBreakdown {
            device_id: r.get(0)?, device_name: r.get(1)?, os: parse_enum(r, 2)?, totals: totals(r, 3)?,
        }))?.collect::<rusqlite::Result<_>>()?;
        let time_series = tx.prepare(&format!(
            "SELECT u.bucket_start, {SUMS} FROM usage_buckets u {filter} GROUP BY u.bucket_start ORDER BY u.bucket_start",
        ))?.query_map(bindings, |r| Ok(TimeSeriesPoint { bucket_start: r.get(0)?, totals: totals(r, 1)? }))?
            .collect::<rusqlite::Result<_>>()?;
        tx.commit()?;
        Ok(Json(DashboardMeResponse { range, totals: overall, by_source, by_model, by_device, time_series }))
    }).await
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub(crate) async fn install_guide(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Json<InstallGuideResponse>, Error> {
    let url = app.public_url.clone();
    app.web(&headers, false, move |_, _| {
        // Ingest tokens cannot be recovered from the database. Prompt for the issued token locally.
        let unix = |platform| {
            let script = format!(r#"set -e
read -r -s -p 'Ingest token: ' token
printf '\n'
file=$(mktemp)
trap 'rm -f "$file"' EXIT
curl -fsSL -o "$file" -- "$2"
bash "$file" --server "$1" --token "$token" --os {platform}"#);
            format!("bash -c {} -- {} {}", shell_quote(&script), shell_quote(&url), shell_quote(&format!("{url}/install.sh")))
        };
        let ps_url = url.replace('\'', "''");
        let windows_command = format!(r#"$server = '{ps_url}'; $token = ([pscredential]::new('token', (Read-Host 'Ingest token' -AsSecureString))).GetNetworkCredential().Password; $file = Join-Path ([System.IO.Path]::GetTempPath()) ('agy-install-' + [guid]::NewGuid().ToString() + '.ps1'); try {{ Invoke-WebRequest -ErrorAction Stop -Uri '{ps_url}/install.ps1' -OutFile $file; & $file -Server $server -Token $token }} finally {{ Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue }}"#);
        Ok(Json(InstallGuideResponse { macos_command: unix("macos"), windows_command, linux_command: unix("linux") }))
    }).await
}
