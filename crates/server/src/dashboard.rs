use axum::{
    extract::{rejection::QueryRejection, Query, State},
    http::HeaderMap,
    Json,
};
use protocol::{
    DashboardMeResponse, DashboardSummaryResponse, DashboardTrend, DeviceBreakdown,
    InstallGuideResponse, MemberUsageSummary, ModelBreakdown, PoolUsage, ProbeStatus,
    QuotaPoolSnapshot, QuotaPoolView, RangeQuery, Role, SourceBreakdown, TimeRange,
    TimeSeriesPoint, UsageTotals, VisibilityMode,
};
use rusqlite::{functions::FunctionFlags, params, Connection, OptionalExtension, Row};

use crate::{
    db::{now, parse_enum, settings},
    pricing::canonical_model,
    App, Error, PricingCatalog,
};

type Range = Result<Query<RangeQuery>, QueryRejection>;

fn read_range(query: Range) -> Result<TimeRange, Error> {
    let Query(query) = query.map_err(|err| Error::BadRequest(err.body_text()))?;
    Ok(query.range.unwrap_or(TimeRange::Hours5))
}

const SUMS: &str = "COALESCE(SUM(u.input_tokens), 0), COALESCE(SUM(u.cached_tokens), 0),
    COALESCE(SUM(u.output_tokens), 0), COALESCE(SUM(u.thinking_tokens), 0),
    COALESCE(SUM(u.request_count), 0), SUM(COALESCE(u.est_cost_usd,
        estimate_usd(u.model, u.input_tokens, u.cached_tokens, u.output_tokens))),
    COUNT(*) FILTER (WHERE u.est_cost_usd IS NULL
        AND u.input_tokens + u.cached_tokens + u.output_tokens + u.request_count > 0
        AND estimate_usd(u.model,u.input_tokens,u.cached_tokens,u.output_tokens) IS NULL) > 0";

const NONEMPTY: &str = "HAVING SUM(u.input_tokens + u.cached_tokens + u.output_tokens) > 0
    OR SUM(u.request_count) > 0";

// Pin one immutable catalog snapshot across all queries in this dashboard request.
fn register_pricing(conn: &Connection, catalog: PricingCatalog) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("pool", 1, flags, |ctx| {
        let model = ctx.get_raw(0).as_str()?;
        let name = canonical_model(model.rsplit('/').next().unwrap_or(model)).to_ascii_lowercase();
        Ok(match name.split(['-', '_', ' ']).next() {
            Some("gemini") => Some("Gemini"),
            Some("claude" | "gpt") => Some("Claude & GPT"),
            _ => None,
        })
    })?;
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
pub(crate) const FAMILY_SOURCE: &str = "u.source NOT IN ('hermes-pilot', 'hermes')";

fn totals(row: &Row<'_>, offset: usize) -> rusqlite::Result<UsageTotals> {
    Ok(UsageTotals {
        input_tokens: row.get(offset)?,
        cached_tokens: row.get(offset + 1)?,
        output_tokens: row.get(offset + 2)?,
        thinking_tokens: row.get(offset + 3)?,
        request_count: row.get(offset + 4)?,
        est_cost_usd: row.get(offset + 5)?,
        partial: row.get::<_, Option<f64>>(offset + 5)?.is_some() && row.get(offset + 6)?,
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
         FROM ranked q JOIN devices d ON d.id = q.source_device_id WHERE q.rank = 1
         ORDER BY CASE q.pool_name WHEN 'Gemini' THEN 0 WHEN 'Claude & GPT' THEN 1 ELSE 2 END, q.pool_name",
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
            capacity_estimate: None,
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
        let start = ts - TimeRange::Days7.seconds();
        let mut observations = history(&tx, start, ts)?;
        // The trends query also returns a baseline before the requested range.
        observations.retain(|point| point.at >= start);
        let mut quota_pools = latest_quota(&tx, member.id, reveal)?;
        crate::capacity::populate(&tx, &mut quota_pools, ts, member.role == Role::Admin)?;
        let response = DashboardSummaryResponse {
            range,
            visibility_mode: config.visibility_mode,
            probe_status: probe_status(&tx, member.id, reveal, ts, config.probe_stale_minutes)?,
            quota_history: downsample(&observations, i64::from(config.probe_stale_minutes) * 60),
            quota_pools,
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
    let token = crate::session_cookie(&headers)
        .ok_or(Error::Unauthorized)?
        .to_owned();
    let pricing = app.pricing.clone();
    app.run(move |db| {
        let tx = db.conn.unchecked_transaction()?;
        let member = db.verify_session(&token)?;
        register_pricing(&tx, pricing.blocking_read().clone())?;
        let range = read_range(query)?;
        let ts = now();
        let start = ts - range.seconds();
        let bindings = params![member.id, start, ts];
        let trend = trend(&tx, member.id, range, start, ts)?;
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
        Ok(Json(DashboardMeResponse { trend: Some(trend), range, totals: overall, by_source, by_model, pilot_by_model, by_device, time_series }))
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

fn trend(
    conn: &Connection,
    viewer_id: i64,
    range: TimeRange,
    start: i64,
    end: i64,
) -> rusqlite::Result<DashboardTrend> {
    let config = settings(conn)?;
    let reveal = config.visibility_mode == VisibilityMode::Transparent;
    let base_seconds = match range {
        TimeRange::Hours5 => 300,
        TimeRange::Days7 => 3600,
        TimeRange::Days30 => 21600,
    };
    let filter = format!("u.bucket_start BETWEEN ?2 AND ?3 AND {FAMILY_SOURCE}");
    // Group by projected identity only. In anonymous mode every peer has the same null keys.
    let usage = conn
        .prepare(&format!(
            "SELECT pool(u.model),
             ?2 + (MIN(u.bucket_start,?3-1)-?2)/?4*?4,
             CASE WHEN m.id=?1 OR ?5 THEN m.id END,
             CASE WHEN m.id=?1 OR ?5 THEN m.name END,
             m.id=?1, CASE WHEN m.id=?1 THEN canonical_model(u.model) END, {SUMS}
             FROM usage_buckets u JOIN members m ON m.id=u.member_id
             WHERE {filter} AND pool(u.model) IS NOT NULL
             GROUP BY 1,2,3,4,5,6 {NONEMPTY} ORDER BY 1,2,5 DESC,3,6"
        ))?
        .query_map(params![viewer_id, start, end, base_seconds, reveal], |r| {
            Ok(PoolUsage {
                pool: r.get(0)?,
                at: r.get(1)?,
                member_id: r.get(2)?,
                member_name: r.get(3)?,
                is_self: r.get(4)?,
                model: r.get(5)?,
                amount: totals(r, 6)?.into(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let unassigned = conn
        .query_row(
            &format!("SELECT {SUMS} FROM usage_buckets u WHERE {filter} AND pool(u.model) IS NULL"),
            params![viewer_id, start, end],
            |r| totals(r, 0),
        )?
        .into();
    Ok(DashboardTrend {
        viewer_id,
        visibility_mode: config.visibility_mode,
        start,
        end,
        base_seconds,
        sample_seconds: config.quota_interval_minutes * 60,
        stale_seconds: config.probe_stale_minutes * 60,
        usage,
        unassigned,
        history: history(conn, start, end)?,
    })
}

fn history(
    conn: &Connection,
    start: i64,
    end: i64,
) -> rusqlite::Result<Vec<protocol::Observation>> {
    let mut statement = conn.prepare(
        "SELECT captured_at,pool_name,remaining_5h_pct,reset_5h_at,remaining_7d_pct,reset_7d_at
         FROM quota_snapshots
         WHERE pool_name = ?1 AND captured_at BETWEEN COALESCE(
             (SELECT MAX(captured_at) FROM quota_snapshots WHERE pool_name = ?1 AND captured_at < ?2), ?2
         ) AND ?3
         ORDER BY captured_at DESC, id DESC",
    )?;
    let mut result = Vec::new();
    for pool in ["Gemini", "Claude & GPT"] {
        let mut rows = statement
            .query_map(params![pool, start, end], |r| {
                Ok(protocol::Observation {
                    at: r.get(0)?,
                    snapshot: QuotaPoolSnapshot {
                        pool_name: r.get(1)?,
                        remaining_5h_pct: r.get(2)?,
                        reset_5h_at: r.get(3)?,
                        remaining_7d_pct: r.get(4)?,
                        reset_7d_at: r.get(5)?,
                    },
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.dedup_by_key(|r| r.at);
        result.extend(rows.into_iter().rev());
    }
    Ok(result)
}

fn downsample(rows: &[protocol::Observation], gap: i64) -> Vec<protocol::Observation> {
    fn changed(a: Option<f64>, b: Option<f64>) -> bool {
        match (a, b) {
            (Some(x), Some(y)) => (x - y).abs() >= 0.05 - 1e-12,
            _ => a != b,
        }
    }

    // history() groups by pool in chronological order.
    let mut result = Vec::new();
    for pool in rows.chunk_by(|a, b| a.snapshot.pool_name == b.snapshot.pool_name) {
        let mut last = &pool[0];
        result.push(last.clone());
        for i in 1..pool.len() {
            let point = &pool[i];
            let prev = &last.snapshot;
            let curr = &point.snapshot;
            // Keep both sides of outages and avoid creating gaps by thinning flat runs.
            if i + 1 == pool.len()
                || pool[i + 1].at - last.at > gap
                || point.at - pool[i - 1].at > gap
                || prev.reset_5h_at != curr.reset_5h_at
                || prev.reset_7d_at != curr.reset_7d_at
                || changed(prev.remaining_5h_pct, curr.remaining_5h_pct)
                || changed(prev.remaining_7d_pct, curr.remaining_7d_pct)
            {
                result.push(point.clone());
                last = point;
            }
        }
    }
    result
}
