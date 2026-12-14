use super::*;

fn totals_wire() -> Value {
    json!({
        "input_tokens": 10, "cached_tokens": 5, "output_tokens": 4,
        "thinking_tokens": 2, "request_count": 1, "est_cost_usd": 0.25
    })
}

#[test]
fn time_range_uses_query_values_as_json_strings() {
    for (wire, range, seconds) in [
        ("5h", TimeRange::Hours5, 18_000),
        ("7d", TimeRange::Days7, 604_800),
        ("30d", TimeRange::Days30, 2_592_000),
    ] {
        assert_eq!(wire.parse(), Ok(range));
        assert_eq!(round_trip::<TimeRange>(json!(wire)), range);
        assert_eq!(range.seconds(), seconds);
    }
}

#[test]
fn time_range_rejects_unknown_spellings() {
    for wire in ["", "5H", " 7d", "1d"] {
        assert!(wire.parse::<TimeRange>().is_err());
        assert!(serde_json::from_value::<TimeRange>(json!(wire)).is_err());
    }
}

#[test]
fn bucket_floor_rounds_down_on_either_side_of_zero() {
    for (ts, expected) in [
        (-601, -900),
        (-600, -600),
        (-599, -600),
        (-301, -600),
        (-300, -300),
        (-299, -300),
        (-1, -300),
        (0, 0),
        (1, 0),
        (299, 0),
        (300, 300),
        (301, 300),
    ] {
        assert_eq!(bucket_floor(ts, 300), expected, "timestamp {ts}");
    }
    assert_eq!(bucket_floor(1_801, 900), 1_800);
    assert_eq!(bucket_floor(i64::MIN, 1), i64::MIN);
    assert_eq!(bucket_floor(i64::MAX, 1), i64::MAX);
}

#[test]
#[should_panic(expected = "bucket width must be positive")]
fn bucket_floor_rejects_zero_width() {
    bucket_floor(300, 0);
}

#[test]
#[should_panic(expected = "bucket width must be positive")]
fn bucket_floor_rejects_negative_width() {
    bucket_floor(300, -300);
}

#[test]
#[should_panic(expected = "bucket start is outside the i64 range")]
fn bucket_floor_rejects_unrepresentable_start() {
    bucket_floor(i64::MIN, 300);
}

#[test]
fn total_tokens_counts_cached_input_and_output_once() {
    let totals = round_trip::<UsageTotals>(totals_wire());
    assert_eq!(totals.total_tokens(), 19);
}

#[test]
fn dashboard_summary_round_trips_quota_probe_and_anonymous_members() {
    let mut wire = json!({
        "range": "7d",
        "visibility_mode": "anonymous_others",
        "probe_status": {"stale": true, "device_id": null, "last_seen_at": null, "stale_after_minutes": 30},
        "quota_history": [{
            "pool_name": "Gemini", "at": 301,
            "remaining_5h_pct": 0.0, "reset_5h_at": 3600,
            "remaining_7d_pct": null, "reset_7d_at": null
        }],
        "quota_pools": [{
            "pool_name": "Gemini", "captured_at": 301, "source_device_id": "device-1",
            "remaining_5h_pct": 0.0, "reset_5h_at": 3600,
            "remaining_7d_pct": null, "reset_7d_at": null
        }],
        "members": [
            {"member_id": 7, "member_name": "Alex", "is_self": true, "totals": totals_wire()},
            {"member_id": null, "member_name": null, "is_self": false, "totals": totals_wire()}
        ]
    });
    let old = round_trip::<DashboardSummaryResponse>(wire.clone());
    assert!(old.quota_pools[0].capacity_estimate.is_none());
    let mut current = wire.clone();
    current["quota_pools"][0]["capacity_estimate"] = json!({
        "settled_drop_7d_pct": 10.0, "reported_usd": 7.0, "episode_count": 2,
        "sufficient": true, "mixed_weekly_usd": 70.0, "mixed_monthly_usd": 300.0,
        "settled_until": 301, "has_unpriced": true,
        "models": [{"model":"gemini", "sample_usd":7.0, "share_pct":100.0,
            "weekly_usd":70.0, "monthly_usd":300.0, "pct_per_usd":1.42857}],
        "residual":{"net_pct":0.0,"share_pct":0.0,"idle_drop_pct":0.0,"suspect_untracked":false}
    });
    round_trip::<DashboardSummaryResponse>(current);
    wire.as_object_mut().unwrap().remove("quota_history");
    let legacy: DashboardSummaryResponse = serde_json::from_value(wire).unwrap();
    assert!(legacy.quota_history.is_empty());
}

#[test]
fn dashboard_me_round_trips_every_breakdown_and_series_point() {
    let mut wire = json!({
        "range": "5h",
        "totals": totals_wire(),
        "by_source": [{"source": "agy-cli", "totals": totals_wire()}],
        "by_model": [{"model": "gemini", "totals": totals_wire()}],
        "pilot_by_model": [{"model": "pilot", "totals": totals_wire()}],
        "by_device": [{"device_id": "device-1", "device_name": "Collector", "os": "macos", "totals": totals_wire()}],
        "time_series": [{"bucket_start": 300, "totals": totals_wire()}]
    });
    round_trip::<DashboardMeResponse>(wire.clone());
    wire.as_object_mut().unwrap().remove("pilot_by_model");
    let legacy: DashboardMeResponse = serde_json::from_value(wire).unwrap();
    assert!(legacy.pilot_by_model.is_empty());
}

#[test]
fn install_guide_round_trips_commands_for_every_platform() {
    round_trip::<InstallGuideResponse>(json!({
        "macos_command": "example-macos-command",
        "windows_command": "example-windows-command",
        "linux_command": "example-linux-command"
    }));
}

#[test]
fn anonymous_trend_round_trips_partial_cost_and_nullable_observations() {
    let amount = json!({"tokens":19,"requests":2,"usd":0.25,"partial":true});
    round_trip::<DashboardTrend>(json!({
        "viewer_id":1, "visibility_mode":"anonymous_others", "start":100, "end":18100,
        "base_seconds":300, "sample_seconds":600, "stale_seconds":1800,
        "usage":[{"pool":"Gemini","at":100,"member_id":null,"member_name":null,
                  "is_self":false,"model":null,"amount":amount}],
        "unassigned":{"tokens":0,"requests":0,"usd":null,"partial":false},
        "history":[{"pool_name":"Gemini","at":99,"remaining_5h_pct":0.0,"reset_5h_at":700,
                    "remaining_7d_pct":null,"reset_7d_at":null}]
    }));
}
