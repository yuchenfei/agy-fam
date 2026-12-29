use super::*;

// Fixture times are minutes relative to a settled observation window.
async fn capacity(
    snapshots: &[(i64, f64, Option<i64>)],
    usage_usd: &[(i64, f64)],
) -> PoolCapacityEstimate {
    let view = capacity_view(snapshots, &[], usage_usd).await;
    assert_eq!(view.mixed_5h_usd, None);
    view.capacity_estimate.unwrap()
}

async fn capacity_view(
    weekly: &[(i64, f64, Option<i64>)],
    five_hour: &[(i64, f64, Option<i64>)],
    usage_usd: &[(i64, f64)],
) -> QuotaPoolView {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let origin = bucket_floor(chrono::Utc::now().timestamp(), 300) - 2 * 86400;
    let at = |minute: i64| origin + minute * 60;
    let mut data = usage("capacity", 1);
    let template = data["buckets"][0].clone();
    let buckets: Vec<_> = usage_usd
        .iter()
        .map(|&(minute, usd)| {
            let mut bucket = template.clone();
            bucket["bucket_start"] = json!(at(minute));
            bucket["est_cost_usd"] = json!(usd);
            bucket
        })
        .collect();
    data["buckets"] = json!(buckets);
    let mut snapshots = std::collections::BTreeMap::new();
    for (window, readings) in [("7d", weekly), ("5h", five_hour)] {
        for &(minute, left, reset) in readings {
            let pool = snapshots
                .entry(minute)
                .or_insert_with(|| json!({"pool_name":"Gemini"}));
            pool[format!("remaining_{window}_pct")] = json!(left);
            pool[format!("reset_{window}_at")] = json!(reset.map(at));
        }
    }
    for (minute, pool) in snapshots {
        ingest(
            &server,
            "quota",
            INGEST,
            json!({
                "protocol_version": PROTOCOL_VERSION, "device": data["device"], "captured_at": at(minute),
                "pools": [pool]
            }),
        )
        .await
        .expect_status(StatusCode::OK);
    }
    ingest(&server, "usage", INGEST, data)
        .await
        .expect_status(StatusCode::OK);
    summary(&server, login.cookie()).await.quota_pools.remove(0)
}

#[tokio::test]
async fn capacity_adds_settled_usage_before_and_after_a_same_deadline_refill() {
    let reset = Some(7 * 1440);
    let estimate = capacity(
        &[
            (0, 100., reset),
            (90, 88.81, reset),
            (100, 100., reset),
            (190, 96., reset),
        ],
        &[(5, 11.19), (105, 4.)],
    )
    .await;
    assert!((estimate.settled_drop_7d_pct - 15.19).abs() < 1e-6);
    assert_eq!(estimate.reported_usd, 15.19);
    assert!((estimate.mixed_weekly_usd.unwrap() - 100.).abs() < 1e-6);
}

#[tokio::test]
async fn capacity_ignores_minor_recoveries_and_single_reading_spikes() {
    let reset = Some(7 * 1440);
    let estimate = capacity(
        &[
            (0, 100., reset),
            (30, 97., reset),
            (50, 100., reset),
            (90, 65., reset),
            (100, 100., reset),
            (110, 65., reset),
            (160, 63., reset),
        ],
        &[(10, 35.), (115, 2.)],
    )
    .await;
    assert_eq!(estimate.settled_drop_7d_pct, 37.);
    assert_eq!(estimate.mixed_weekly_usd, Some(100.));
}

#[tokio::test]
async fn capacity_separates_lightly_used_weeks_across_an_idle_full_reading() {
    let estimate = capacity(
        &[
            (0, 100., Some(100)),
            (90, 98., Some(100)),
            (100, 100., None),
            (120, 97., Some(10185)),
        ],
        &[(5, 2.), (105, 3.)],
    )
    .await;
    assert_eq!(estimate.settled_drop_7d_pct, 5.);
    assert_eq!(estimate.reported_usd, 5.);
    assert_eq!(estimate.mixed_weekly_usd, Some(100.));
}

#[tokio::test]
async fn capacity_keeps_a_last_minute_drop_when_the_deadline_field_goes_missing() {
    let estimate = capacity(
        &[
            (80, 100., Some(100)),
            (90, 98., None),
            (100, 100., None),
            (120, 97., Some(10185)),
        ],
        &[(85, 2.), (105, 3.)],
    )
    .await;
    assert_eq!(estimate.settled_drop_7d_pct, 5.);
    assert_eq!(estimate.reported_usd, 5.);
}

#[tokio::test]
async fn capacity_excludes_unobserved_consumption_during_a_long_probe_outage() {
    let reset = Some(7 * 1440);
    let estimate = capacity(
        &[
            (0, 100., reset),
            (90, 95., reset),
            (810, 60., reset),
            (900, 57., reset),
        ],
        &[(5, 5.), (360, 150.), (815, 3.)],
    )
    .await;
    assert_eq!(estimate.settled_drop_7d_pct, 8.);
    assert_eq!(estimate.reported_usd, 8.);
}

#[tokio::test]
async fn capacity_counts_a_boundary_bucket_only_once_when_a_refill_is_close() {
    let reset = Some(7 * 1440);
    let estimate = capacity(
        &[
            (0, 100., reset),
            (90, 90., reset),
            (92, 100., reset),
            (182, 95., reset),
        ],
        &[(88, 10.), (95, 5.)],
    )
    .await;
    assert_eq!(estimate.reported_usd, 15.);
    assert_eq!(estimate.models[0].sample_usd, 15.);
    assert_eq!(estimate.mixed_weekly_usd, Some(100.));
}

#[tokio::test]
async fn capacity_prices_five_hours_from_its_own_settled_drops_across_deadlines() {
    let week = Some(7 * 1440);
    let view = capacity_view(
        &[(0, 100., week), (190, 95., week)],
        &[
            (0, 100., Some(100)),
            (90, 80., Some(100)),
            (100, 100., None),
            (190, 70., Some(405)),
        ],
        &[(5, 2.), (105, 3.)],
    )
    .await;
    assert_eq!(view.mixed_5h_usd, Some(10.));
    assert_eq!(view.capacity_estimate.unwrap().mixed_weekly_usd, Some(100.));
}

#[tokio::test]
async fn capacity_preserves_settled_usage_while_a_possible_refill_awaits_confirmation() {
    let reset = Some(7 * 1440);
    let estimate = capacity(
        &[(0, 100., reset), (90, 88., reset), (100, 100., reset)],
        &[(5, 6.)],
    )
    .await;
    assert_eq!(estimate.settled_drop_7d_pct, 12.);
    assert_eq!(estimate.reported_usd, 6.);
    assert_eq!(estimate.mixed_weekly_usd, Some(50.));
}

#[tokio::test]
async fn capacity_counts_the_first_drop_after_a_rolling_idle_reset_in_both_windows() {
    let view = capacity_view(
        &[(0, 100., Some(10080)), (10, 80., Some(10088))],
        &[(0, 100., Some(300)), (10, 80., Some(308))],
        &[(5, 4.)],
    )
    .await;
    assert_eq!(view.mixed_5h_usd, Some(20.));
    let week = view.capacity_estimate.unwrap();
    assert_eq!(week.settled_drop_7d_pct, 20.);
    assert_eq!(week.mixed_weekly_usd, Some(20.));
}

#[tokio::test]
async fn capacity_accepts_seconds_of_probe_skew_on_rolling_idle_resets() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let at = bucket_floor(chrono::Utc::now().timestamp(), 300) - 86400;
    let mut data = usage("capacity", 1);
    for (offset, left, h, w) in [(0, 100, 18008, 604792), (600, 80, 18480, 605280)] {
        ingest(&server, "quota", INGEST, json!({
            "protocol_version": PROTOCOL_VERSION, "device": data["device"], "captured_at": at+offset,
            "pools": [{"pool_name":"Gemini", "remaining_5h_pct":left,"reset_5h_at":at+h,
                "remaining_7d_pct":left,"reset_7d_at":at+w}]
        })).await.expect_status(StatusCode::OK);
    }
    data["buckets"][0]["bucket_start"] = json!(at + 300);
    data["buckets"][0]["est_cost_usd"] = json!(4.);
    ingest(&server, "usage", INGEST, data)
        .await
        .expect_status(StatusCode::OK);
    let view = summary(&server, login.cookie()).await.quota_pools.remove(0);
    assert_eq!(view.mixed_5h_usd, Some(20.));
    assert_eq!(view.capacity_estimate.unwrap().settled_drop_7d_pct, 20.);
}

#[tokio::test]
async fn capacity_does_not_connect_an_idle_baseline_to_an_expired_or_stale_reading() {
    for (minute, reset) in [(299, 299), (361, 650)] {
        let view = capacity_view(
            &[],
            &[(0, 100., Some(300)), (minute, 80., Some(reset))],
            &[(minute - 5, 4.)],
        )
        .await;
        assert_eq!(view.mixed_5h_usd, None);
    }
}

#[tokio::test]
async fn capacity_does_not_treat_a_refill_in_an_active_cycle_as_a_rolling_idle_baseline() {
    let view = capacity_view(
        &[],
        &[
            (0, 20., Some(300)),
            (1, 100., Some(300)),
            (11, 80., Some(310)),
        ],
        &[(10, 4.)],
    )
    .await;
    assert_eq!(view.mixed_5h_usd, None);
}

#[tokio::test]
async fn capacity_requires_a_known_idle_start_to_bridge_a_five_hour_gap() {
    let unknown = capacity_view(&[], &[(0, 80., None), (300, 60., None)], &[(290, 2.)]).await;
    assert_eq!(unknown.mixed_5h_usd, None);

    let idle = capacity_view(&[], &[(0, 100., None), (300, 90., Some(590))], &[(290, 2.)]).await;
    assert_eq!(idle.mixed_5h_usd, Some(20.));
}

#[tokio::test]
async fn capacity_excludes_previous_cycle_cost_when_idle_gap_spans_five_hours() {
    for idle_reset in [None, Some(300)] {
        let view = capacity_view(
            &[],
            &[(0, 100., idle_reset), (330, 80., Some(620))],
            &[(15, 30.), (310, 10.), (320, 4.)],
        )
        .await;
        assert_eq!(view.mixed_5h_usd, Some(20.));
    }
}

#[tokio::test]
async fn capacity_counts_a_confirmed_large_refill_first_seen_below_full() {
    let reset = Some(7 * 1440);
    let estimate = capacity(
        &[
            (0, 100., reset),
            (90, 20., reset),
            (100, 97., reset),
            (190, 70., reset),
        ],
        &[(5, 80.), (105, 27.)],
    )
    .await;
    assert_eq!(estimate.settled_drop_7d_pct, 107.);
    assert_eq!(estimate.mixed_weekly_usd, Some(100.));
}

#[tokio::test]
async fn capacity_stops_at_the_first_zero_of_an_exhausted_tail() {
    let reset = Some(7 * 1440);
    let estimate = capacity(
        &[
            (0, 15., reset),
            (30, 0., reset),
            (40, 10., reset),
            (90, 0., reset),
            (120, 0., reset),
            (180, 0., reset),
        ],
        &[(5, 5.), (45, 10.), (95, 30.), (130, 50.)],
    )
    .await;
    assert_eq!(estimate.reported_usd, 15.);
    assert_eq!(estimate.models[0].sample_usd, 15.);
    assert_eq!(estimate.settled_drop_7d_pct, 15.);
    assert_eq!(estimate.mixed_weekly_usd, Some(100.));
}

#[tokio::test]
async fn capacity_does_not_reuse_exhausted_buckets_after_a_refill() {
    let reset = Some(7 * 1440);
    let estimate = capacity(
        &[
            (0, 15., reset),
            (90, 0., reset),
            (120, 0., reset),
            (122, 100., reset),
            (210, 95., reset),
        ],
        &[(5, 15.), (118, 30.), (125, 5.)],
    )
    .await;
    assert_eq!(estimate.reported_usd, 20.);
    assert_eq!(estimate.settled_drop_7d_pct, 20.);
}
