//! Family-wide equivalent capacity from settled quota changes.
use std::collections::BTreeMap;

use protocol::{
    bucket_floor, CapacityResidual, ModelCapacityEstimate, PoolCapacityEstimate, QuotaPoolView,
    TimeRange,
};
use rusqlite::Connection;

use crate::dashboard::FAMILY_SOURCE;

struct Snap {
    at: i64,
    left: f64,
    reset: Option<i64>,
}

struct Bucket {
    at: i64,
    model: String,
    usd: Option<f64>,
}

pub(crate) fn populate(
    conn: &Connection,
    pools: &mut [QuotaPoolView],
    now: i64,
    admin: bool,
) -> rusqlite::Result<()> {
    let start = now - TimeRange::Days30.seconds();
    let mut snapshots = conn.prepare(
        "SELECT captured_at, remaining_7d_pct, reset_7d_at, remaining_5h_pct, reset_5h_at
         FROM quota_snapshots WHERE pool_name = ?1 AND captured_at BETWEEN ?2 AND ?3
         ORDER BY captured_at, id DESC",
    )?;
    let mut usage = conn.prepare(&format!(
        "SELECT u.bucket_start, canonical_model(u.model), COALESCE(u.est_cost_usd,
            estimate_usd(u.model, u.input_tokens, u.cached_tokens, u.output_tokens))
         FROM usage_buckets u WHERE u.bucket_start BETWEEN ?2 AND ?3 AND {FAMILY_SOURCE}
         AND pool(u.model) = ?1
         AND u.input_tokens + u.cached_tokens + u.output_tokens + u.request_count > 0
         ORDER BY u.bucket_start"
    ))?;
    for view in pools {
        let name = view.snapshot.pool_name.as_str();
        if !matches!(name, "Gemini" | "Claude & GPT") {
            continue;
        }
        let args = rusqlite::params![name, start, now];
        let mut weekly = Vec::new();
        let mut five_hour = Vec::new();
        let mut rows = snapshots.query(args)?;
        while let Some(row) = rows.next()? {
            let at = row.get(0)?;
            for (column, snaps) in [(1, &mut weekly), (3, &mut five_hour)] {
                if let Some(left) = row.get(column)? {
                    snaps.push(Snap {
                        at,
                        left,
                        reset: row.get(column + 1)?,
                    });
                }
            }
        }
        weekly.dedup_by_key(|s| s.at);
        five_hour.dedup_by_key(|s| s.at);
        let buckets = usage
            .query_map(args, |r| {
                Ok(Bucket {
                    at: r.get(0)?,
                    model: r.get(1)?,
                    usd: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        view.capacity_estimate = Some(estimate(&weekly, &buckets, now, admin));
        view.mixed_5h_usd =
            settled_samples(&five_hour, &buckets, now, TimeRange::Hours5).mixed_usd();
    }
    Ok(())
}

// Usage between probes can hide the full reading after a large refill.
pub(crate) fn refill_candidate(before: f64, after: f64) -> bool {
    let rise = after - before;
    rise >= 20.0 || (after >= 99.0 && rise >= 5.0)
}

// A lone peak can be a replica. Require the next reading to stay at least
// one point above the old level.
pub(crate) fn is_refill(before: f64, after: f64, next: Option<f64>) -> bool {
    refill_candidate(before, after) && next.is_some_and(|left| left - before >= 1.0)
}

fn glitch(a: &Snap, b: &Snap, c: &Snap) -> bool {
    c.at - a.at <= 1500
        && a.left - b.left > 0.1
        && c.left - b.left > 0.1
        && (c.left - a.left).abs() < 0.15
}

fn settled_len(cycle: &[&Snap], cutoff: i64) -> usize {
    // A refund immediately followed by a new burst can settle beyond the buffer.
    for i in (1..cycle.len().saturating_sub(1)).rev() {
        let peak = cycle[i];
        if peak.at <= cutoff {
            break;
        }
        if peak.left - cycle[i - 1].left > 0.3 && cycle[i + 1].left < peak.left - 0.5 {
            return i + 1;
        }
    }
    cycle.partition_point(|s| s.at <= cutoff)
}

#[derive(Default)]
struct Model {
    sample: f64,
    // Sparse column of the episode matrix.
    amounts: Vec<(usize, f64)>,
    beta: f64,
}

#[derive(Default)]
struct Samples<'a> {
    models: BTreeMap<&'a str, Model>,
    drops: Vec<f64>,
    net_drop: f64,
    reported: f64,
    idle: f64,
    unpriced: bool,
    until: i64,
    next_bucket: usize,
}

impl<'a> Samples<'a> {
    fn cycle(&mut self, snaps: &[&Snap], buckets: &'a [Bucket]) {
        if snaps.len() < 2 {
            return;
        }
        // Only a trailing run of zeros confirms exhaustion. An isolated dip
        // inside the sample must not truncate later usage.
        let mut last = snaps.len() - 1;
        while last > 0 && snaps[last].left == 0.0 && snaps[last - 1].left == 0.0 {
            last -= 1;
        }
        let mut anchor = snaps[0];
        // Adjacent segments can overlap by one five-minute bucket. Keep the
        // next segment's lookback out of the exhausted tail, too.
        let mut from = buckets
            .partition_point(|b| b.at < anchor.at - 300)
            .max(self.next_bucket);
        if last + 1 < snaps.len() {
            self.next_bucket = buckets.partition_point(|b| b.at < snaps[snaps.len() - 1].at);
        }
        let net = anchor.left - snaps[last].left;
        if net <= 0.01 {
            return;
        }
        self.net_drop += net;
        self.until = snaps[last].at;
        for i in 1..=last {
            let s = snaps[i];
            let drop = anchor.left - s.left;
            if i != last {
                let quiet = buckets.partition_point(|b| b.at <= s.at)
                    == buckets.partition_point(|b| b.at < s.at - 75 * 60);
                if !quiet
                    || snaps[i + 1].left - s.left > 0.05
                    || (drop <= 0.02 && s.at - anchor.at <= 3600)
                {
                    continue;
                }
            }
            let end = buckets.partition_point(|b| b.at < s.at);
            self.episode(drop, &buckets[from..end]);
            from = end;
            anchor = s;
        }
        self.next_bucket = self.next_bucket.max(from);
    }

    fn episode(&mut self, drop: f64, buckets: &'a [Bucket]) {
        // Mixed totals include even the very small episodes omitted from the fit.
        let mut amounts = BTreeMap::new();
        let mut total = 0.0;
        for b in buckets {
            match b.usd {
                Some(usd) if usd > 0.0 => {
                    total += usd;
                    *amounts.entry(b.model.as_str()).or_insert(0.0) += usd;
                }
                None => self.unpriced = true,
                _ => {}
            }
        }
        self.reported += total;
        let keep = drop > 0.005 || total > 0.01;
        for (name, usd) in amounts {
            let model = self.models.entry(name).or_default();
            model.sample += usd;
            if keep {
                model.amounts.push((self.drops.len(), usd));
            }
        }
        if keep {
            self.drops.push(drop.max(0.0));
        }
        if total == 0.0 && drop > 0.02 {
            self.idle += drop;
        }
    }

    fn mixed_usd(&self) -> Option<f64> {
        (self.net_drop >= 3.0 && self.reported >= 1.0)
            .then(|| self.reported / self.net_drop * 100.0)
    }

    fn fit(&mut self) -> f64 {
        // Coordinate descent on nonnegative coefficients, updating Xβ in place.
        let mut predicted = vec![0.0; self.drops.len()];
        for _ in 0..500 {
            let mut changed = false;
            for model in self.models.values_mut() {
                let mut norm = 0.0;
                let mut gradient = 0.0;
                for &(i, x) in &model.amounts {
                    norm += x * x;
                    gradient += x * (self.drops[i] - predicted[i]);
                }
                if norm == 0.0 {
                    continue;
                }
                let beta = (model.beta + gradient / norm).max(0.0);
                let delta = beta - model.beta;
                model.beta = beta;
                for &(i, x) in &model.amounts {
                    predicted[i] += delta * x;
                    changed |= (delta * x).abs() > 1e-10;
                }
            }
            if !changed {
                break;
            }
        }
        predicted.iter().sum()
    }
}

fn monthly(weekly: f64) -> f64 {
    weekly * 30.0 / 7.0
}

fn settled_samples<'a>(
    snaps: &[Snap],
    buckets: &'a [Bucket],
    now: i64,
    window: TimeRange,
) -> Samples<'a> {
    let mut samples = Samples::default();
    let cutoff = now - 80 * 60;
    // Split before filtering dips: a real drop just before expiry can look
    // like a replica glitch when the next reading is idle and full.
    let mut deadline = None;
    let mut idle = true;
    let mut periods = snaps
        .chunk_by(|a, b| {
            idle &= a.left == 100.0;
            deadline = a.reset.or(deadline);
            let expired = deadline.is_some_and(|end| end <= b.at);
            let changed = matches!((deadline, b.reset), (Some(x), Some(y)) if x.abs_diff(y) > 300);
            let gap = b.at - a.at;
            // A full idle probe reports a rolling deadline. Allow one minute
            // for CLI latency and rounding of this placeholder only.
            let rolling = a
                .reset
                .is_some_and(|end| end.abs_diff(a.at + window.seconds()) <= 60);
            let idle_start = idle
                && (deadline.is_none() || rolling)
                && b.left < 100.0
                && b.reset.is_some_and(|end| {
                    end > b.at && (a.at..=b.at).contains(&(end - window.seconds()))
                });
            if gap > 6 * 3600
                || b.reset.is_some_and(|end| end <= b.at)
                || (!idle_start && (expired || changed || gap >= window.seconds()))
            {
                deadline = None;
                idle = true;
                return false;
            }
            true
        })
        .peekable();
    while let Some(period) = periods.next() {
        let clean: Vec<_> = period
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                (i == 0 || i + 1 == period.len() || !glitch(&period[i - 1], s, &period[i + 1]))
                    .then_some(s)
            })
            .collect();
        // Only the last idle probe is needed as the full baseline. Usage in
        // earlier buckets can belong to a different cycle during a probe gap.
        let Some(first_use) = clean.iter().position(|s| s.left < 100.0) else {
            continue;
        };
        let mut start = first_use.saturating_sub(1);
        if first_use > 0 {
            if let Some(end) = clean[first_use].reset.filter(|&end| {
                end > clean[first_use].at && end <= clean[first_use].at + window.seconds()
            }) {
                let first_bucket = bucket_floor(end - window.seconds(), 300);
                samples.next_bucket = samples
                    .next_bucket
                    .max(buckets.partition_point(|b| b.at < first_bucket));
            }
        }
        for i in start + 1..clean.len() {
            if is_refill(
                clean[i - 1].left,
                clean[i].left,
                clean.get(i + 1).map(|s| s.left),
            ) {
                samples.cycle(&clean[start..i], buckets);
                start = i;
            }
        }
        let mut cycle = &clean[start..];
        // Don't let an unconfirmed final peak erase earlier settled usage.
        if let [.., before, after] = cycle {
            if refill_candidate(before.left, after.left) {
                cycle = &cycle[..cycle.len() - 1];
            }
        }
        if periods.peek().is_none() && buckets.last().is_some_and(|b| b.at > cutoff) {
            cycle = &cycle[..settled_len(cycle, cutoff)];
        }
        samples.cycle(cycle, buckets);
    }

    samples
}

fn estimate(snaps: &[Snap], buckets: &[Bucket], now: i64, admin: bool) -> PoolCapacityEstimate {
    let mut samples = settled_samples(snaps, buckets, now, TimeRange::Days7);
    let predicted = samples.fit();
    let drop = samples.net_drop;
    let weekly = samples.mixed_usd();
    let sufficient = weekly.is_some();
    let sole = samples.models.len() == 1;
    let mut models: Vec<_> = samples
        .models
        .into_iter()
        .map(|(name, m)| {
            let rate = (sufficient && m.beta > 1e-6 && (sole || m.sample >= 2.0)).then_some(m.beta);
            let weekly_usd = rate.map(|beta| 100.0 / beta);
            ModelCapacityEstimate {
                model: name.to_owned(),
                sample_usd: m.sample,
                share_pct: m.sample / samples.reported * 100.0,
                weekly_usd,
                monthly_usd: weekly_usd.map(monthly),
                pct_per_usd: rate,
            }
        })
        .collect();
    models.sort_by(|a, b| b.sample_usd.total_cmp(&a.sample_usd));
    let residual = admin.then(|| {
        let net_pct = drop - predicted;
        let share_pct = if drop > 0.0 {
            net_pct / drop * 100.0
        } else {
            0.0
        };
        CapacityResidual {
            net_pct,
            share_pct,
            idle_drop_pct: samples.idle,
            suspect_untracked: share_pct > 5.0 || samples.idle >= 1.0,
        }
    });
    PoolCapacityEstimate {
        settled_drop_7d_pct: drop,
        reported_usd: samples.reported,
        episode_count: samples.drops.len() as u32,
        sufficient,
        mixed_weekly_usd: weekly,
        mixed_monthly_usd: weekly.map(monthly),
        has_unpriced: samples.unpriced,
        settled_until: samples.until,
        models,
        residual,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(min: i64, left: f64) -> Snap {
        Snap {
            at: min * 60,
            left,
            reset: None,
        }
    }
    fn bucket(min: i64, model: &str, usd: f64) -> Bucket {
        Bucket {
            at: min * 60,
            model: model.into(),
            usd: Some(usd),
        }
    }
    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-7, "{actual} != {expected}");
    }

    #[test]
    fn replica_dip_does_not_create_idle_loss() {
        let snaps = [
            snap(0, 90.59),
            snap(90, 86.59),
            snap(96, 85.63),
            snap(102, 86.59),
            snap(110, 86.59),
        ];
        let e = estimate(&snaps, &[bucket(5, "a", 4.0)], 300 * 60, true);
        assert_eq!(e.episode_count, 1);
        let r = e.residual.unwrap();
        close(r.net_pct, 0.0);
        close(r.idle_drop_pct, 0.0);
        assert!(!r.suspect_untracked);
        assert!(glitch(&snaps[1], &snaps[2], &snaps[3]));
    }

    #[test]
    fn refund_settles_but_new_burst_is_trimmed() {
        let snaps = [snap(0, 90.0), snap(5, 89.0), snap(75, 89.8), snap(85, 88.8)];
        let buckets = [bucket(0, "a", 1.0), bucket(80, "a", 6.0)];
        for now in [100, 158] {
            let e = estimate(&snaps, &buckets, now * 60, true);
            assert_eq!(e.settled_until, 75 * 60);
            close(e.settled_drop_7d_pct, 0.2);
            close(e.reported_usd, 1.0);
            assert!(!e.sufficient);
            assert_eq!(e.mixed_weekly_usd, None);
            close(e.residual.unwrap().net_pct, 0.0);
        }
        let e = estimate(&snaps[..3], &buckets[..1], 75 * 60, false);
        assert_eq!(e.episode_count, 0);
    }

    #[test]
    fn quiet_window_includes_usage_exactly_75_minutes_ago() {
        let buckets = [bucket(0, "a", 4.0)];
        for (minute, episodes) in [(75, 1), (76, 2)] {
            let snaps = [snap(0, 90.0), snap(minute, 87.0), snap(160, 86.0)];
            let e = estimate(&snaps, &buckets, 200 * 60, true);
            assert_eq!(e.episode_count, episodes);
            close(e.settled_drop_7d_pct, 4.0);
        }
    }

    #[test]
    fn quiet_anchors_separate_model_rates_and_hide_small_samples() {
        let snaps = [
            snap(0, 100.0),
            snap(90, 98.0),
            snap(180, 95.0),
            snap(270, 91.0),
            snap(360, 90.0),
        ];
        let buckets = [
            bucket(-5, "a", 12.0),
            bucket(95, "b", 6.0),
            bucket(185, "a", 6.0),
            bucket(190, "b", 6.0),
            bucket(275, "c", 1.0),
        ];
        let e = estimate(&snaps, &buckets, 500 * 60, true);
        assert_eq!(e.episode_count, 4);
        close(e.mixed_weekly_usd.unwrap(), 310.0);
        close(e.mixed_monthly_usd.unwrap(), 310.0 * 30.0 / 7.0);
        close(e.models[0].weekly_usd.unwrap(), 600.0);
        close(e.models[1].weekly_usd.unwrap(), 200.0);
        close(e.models[1].share_pct, 1200.0 / 31.0);
        assert_eq!(e.models[2].weekly_usd, None);
        assert_eq!(e.models[2].pct_per_usd, None);
        close(e.residual.unwrap().net_pct, 0.0);
    }

    #[test]
    fn idle_loss_is_flagged_and_residual_is_private() {
        let snaps = [snap(0, 80.0), snap(90, 76.0), snap(180, 74.0)];
        let buckets = [
            bucket(0, "a", 1.5),
            Bucket {
                at: 95 * 60,
                model: "unknown".into(),
                usd: None,
            },
        ];
        let e = estimate(&snaps, &buckets, 300 * 60, true);
        assert!(e.has_unpriced);
        close(e.models[0].weekly_usd.unwrap(), 37.5);
        let r = e.residual.unwrap();
        close(r.idle_drop_pct, 2.0);
        close(r.net_pct, 2.0);
        assert!(r.suspect_untracked);
        assert!(estimate(&snaps, &buckets, 300 * 60, false)
            .residual
            .is_none());
    }

    #[test]
    fn resets_and_exhausted_cycles_do_not_distort_totals() {
        let mut snaps = [
            snap(0, 10.0),
            snap(90, 5.0),
            snap(100, 0.0),
            snap(190, 0.0),
            snap(200, 100.0),
            snap(290, 96.0),
        ];
        snaps[1].reset = Some(6000);
        snaps[2].reset = Some(610800);
        let buckets = [
            bucket(5, "a", 5.0),
            bucket(110, "a", 50.0),
            bucket(205, "a", 4.0),
            bucket(290, "a", 2.0),
        ];
        let e = estimate(&snaps, &buckets, 400 * 60, false);
        close(e.settled_drop_7d_pct, 9.0);
        close(e.reported_usd, 9.0);
        assert_eq!(e.episode_count, 2);
    }
}
