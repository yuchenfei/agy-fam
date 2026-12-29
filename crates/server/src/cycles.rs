use protocol::{
    bucket_floor, DashboardPool, Observation, QuotaCycle, QuotaRefill, RangeQuery, TimeRange,
};
use rusqlite::{params, Connection, OptionalExtension};

use crate::Error;

pub(super) struct Window {
    pub range: TimeRange,
    pub pool: Option<&'static str>,
    pub cycle: Option<QuotaCycle>,
    pub history: Vec<Observation>,
    pub start: i64,
    pub end: i64,
    pub first_bucket: i64,
    pub last_bucket: i64,
}

enum Search {
    Current,
    Exact(i64),
    Previous(i64),
    Next(i64),
}

// Seek one consumed snapshot via quota_latest, even across long idle periods.
fn active(
    conn: &Connection,
    name: &str,
    range: TimeRange,
    now: i64,
    search: Search,
) -> rusqlite::Result<Option<(i64, f64)>> {
    let span = range.seconds();
    let suffix = if range == TimeRange::Hours5 {
        "5h"
    } else {
        "7d"
    };
    let (from, through, op, reset, order) = match search {
        Search::Current => (now - span, now, ">", now, "DESC"),
        Search::Exact(end) => (end.saturating_sub(span), end.min(now), "=", end, "DESC"),
        Search::Previous(start) => (0, start.min(now), "<=", start, "DESC"),
        Search::Next(end) => (end, now, ">=", end + span, "ASC"),
    };
    conn.query_row(
        &format!(
            "SELECT reset_{suffix}_at,remaining_{suffix}_pct FROM quota_snapshots q
         WHERE pool_name=?1 AND captured_at BETWEEN ?2 AND ?3
         AND remaining_{suffix}_pct < 100 AND reset_{suffix}_at {op} ?4
         AND reset_{suffix}_at > captured_at AND reset_{suffix}_at <= captured_at + ?5
         AND q.id = (SELECT latest.id FROM quota_snapshots latest
                     WHERE latest.pool_name = ?1 AND latest.captured_at = q.captured_at
                     ORDER BY latest.id DESC LIMIT 1)
         ORDER BY captured_at {order},id {order} LIMIT 1"
        ),
        params![name, from.max(0), through, reset, span],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
}

fn reading(row: &Observation, range: TimeRange) -> (Option<i64>, Option<f64>) {
    let s = &row.snapshot;
    match range {
        TimeRange::Hours5 => (s.reset_5h_at, s.remaining_5h_pct),
        TimeRange::Days7 => (s.reset_7d_at, s.remaining_7d_pct),
        TimeRange::Days30 => (None, None),
    }
}

fn samples(
    rows: &[Observation],
    name: &str,
    range: TimeRange,
    end: i64,
    stale_seconds: i64,
) -> Vec<(i64, f64)> {
    let mut points = Vec::new();
    let mut pending = Vec::new();
    let mut anchor = None;
    let span = end - range.seconds()..end;
    for row in rows
        .iter()
        .filter(|row| row.snapshot.pool_name == name && span.contains(&row.at))
    {
        match reading(row, range) {
            (Some(reset), Some(left)) if reset == end => {
                // Only bridge missing deadlines between nearby readings of this same cycle.
                if anchor.is_some_and(|at| row.at - at <= stale_seconds.min(6 * 3600)) {
                    points.append(&mut pending);
                }
                pending.clear();
                points.push((row.at, left));
                anchor = Some(row.at);
            }
            (None, Some(left)) if anchor.is_some() => pending.push((row.at, left)),
            (Some(reset), _) if reset != end => {
                anchor = None;
                pending.clear();
            }
            _ => {}
        }
    }
    points
}

pub(super) fn live_usage(
    rows: &[Observation],
    name: &str,
    range: TimeRange,
    now: i64,
    stale_seconds: i64,
) -> (Option<f64>, Vec<QuotaRefill>) {
    let active = rows
        .iter()
        .rev()
        .filter(|row| row.snapshot.pool_name == name)
        .find_map(|row| {
            let (reset, left) = reading(row, range);
            let (end, left) = (reset?, left?);
            (end > now && end <= row.at + range.seconds() && left < 100.0).then_some((end, left))
        });
    let Some((end, left)) = active else {
        return (None, Vec::new());
    };
    let points = samples(rows, name, range, end, stale_seconds);
    let (used_pct, refills) = usage(&points, left);
    (Some(used_pct), refills)
}

fn usage(points: &[(i64, f64)], left: f64) -> (f64, Vec<QuotaRefill>) {
    let mut refills = Vec::new();
    for i in 1..points.len() {
        let before = points[i - 1].1;
        let (at, after) = points[i];
        if crate::capacity::is_refill(before, after, points.get(i + 1).map(|p| p.1)) {
            refills.push(QuotaRefill {
                at,
                added_pct: after - before,
            });
        }
    }
    let remaining = match points {
        [.., before, after]
            if after.0 - before.0 <= 6 * 3600
                && crate::capacity::refill_candidate(before.1, after.1) =>
        {
            before.1
        }
        [.., last] => last.1,
        [] => left,
    };
    let used_pct = 100.0 - remaining + refills.iter().map(|r| r.added_pct).sum::<f64>();
    (used_pct, refills)
}

pub(super) fn window(
    conn: &Connection,
    query: RangeQuery,
    now: i64,
    stale_seconds: i64,
) -> Result<Window, Error> {
    let range = query.range.unwrap_or(TimeRange::Hours5);
    let pool = query.pool.map(DashboardPool::name);
    let Some(name) = pool.filter(|_| range != TimeRange::Days30) else {
        if query.cycle.is_some() {
            return Err(Error::BadRequest(
                "cycle requires a pool and 5h or 7d range".into(),
            ));
        }
        return Ok(Window {
            range,
            pool,
            cycle: None,
            history: Vec::new(),
            start: now - range.seconds(),
            end: now,
            first_bucket: now - range.seconds(),
            last_bucket: now,
        });
    };
    let search = query.cycle.map_or(Search::Current, Search::Exact);
    let selection = active(conn, name, range, now, search)?;
    if selection.is_none() && query.cycle.is_some() {
        return Err(Error::BadRequest("unknown quota cycle".into()));
    }
    let start = selection.map_or(now, |(end, _)| end - range.seconds());
    let previous = active(conn, name, range, now, Search::Previous(start))?.map(|(end, _)| end);
    let Some((end, left)) = selection else {
        return Ok(Window {
            range,
            pool,
            history: Vec::new(),
            start: now,
            end: now,
            first_bucket: now,
            last_bucket: now - 1,
            cycle: Some(QuotaCycle {
                start: None,
                end: None,
                current: true,
                previous,
                next: None,
                used_pct: None,
                incomplete: false,
                refills: Vec::new(),
            }),
        });
    };
    let current = end > now;
    let next = active(conn, name, range, now, Search::Next(end))?.map(|(end, _)| end);
    let history = super::history(conn, start, now.min(end - 1), pool, false)?;
    let points = samples(&history, name, range, end, stale_seconds);
    let incomplete = points.len() < 2
        || points[0].0 - start > stale_seconds
        || now.min(end) - points[points.len() - 1].0 > stale_seconds
        || points
            .windows(2)
            .any(|pair| pair[1].0 - pair[0].0 > stale_seconds);
    let (used_pct, refills) = usage(&points, left);
    // The straddling five-minute bucket belongs to the new cycle at both boundaries.
    Ok(Window {
        range,
        pool,
        history,
        start,
        end: end.min(now),
        first_bucket: bucket_floor(start, 300),
        last_bucket: if current {
            now
        } else {
            bucket_floor(end, 300) - 1
        },
        cycle: Some(QuotaCycle {
            start: Some(start),
            end: Some(end),
            current,
            previous,
            next,
            used_pct: Some(used_pct),
            incomplete,
            refills,
        }),
    })
}
