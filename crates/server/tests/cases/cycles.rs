use super::*;

async fn dashboard(server: &TestServer, cookie: &str, page: &str, query: &str) -> Value {
    server
        .web(
            "GET",
            &format!("/api/v1/dashboard/{page}?{query}"),
            cookie,
            None,
        )
        .await
        .ok_json(StatusCode::OK)
}

async fn report_bucket(
    server: &TestServer,
    token: &str,
    device: &str,
    source: &str,
    model: &str,
    at: i64,
    input: i64,
) {
    let mut body = usage(device, input);
    let bucket = &mut body["buckets"][0];
    bucket["source"] = json!(source);
    bucket["model"] = json!(model);
    bucket["bucket_start"] = json!(at);
    ingest(server, "usage", token, body)
        .await
        .expect_status(StatusCode::OK);
}

async fn report_pools(server: &TestServer, at: i64, pools: Value) {
    let body = json!({
        "protocol_version": PROTOCOL_VERSION, "device": usage("probe", 0)["device"],
        "captured_at": at, "pools": pools
    });
    ingest(server, "quota", INGEST, body)
        .await
        .expect_status(StatusCode::OK);
}

#[tokio::test]
async fn dashboard_pool_filters_monthly_usage_breakdowns_and_anonymous_trend() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let cookie = login.cookie();
    let peer = server.create_member(cookie, "Hidden Peer").await;
    settings(
        &server,
        cookie,
        json!({"visibility_mode":"anonymous_others"}),
    )
    .await;
    let at = chrono::Utc::now().timestamp() - 86400;
    for (source, model, input) in [
        ("agy-cli", "gemini", 100),
        ("agy-cli", "GPT-test", 10),
        ("agy-cli", "MODEL_PLACEHOLDER_M404", 20),
        ("agy-cli", "unknown", 70),
        ("hermes-pilot", "claude-test", 7),
        ("hermes-pilot", "gemini", 8),
    ] {
        report_bucket(&server, INGEST, "mine", source, model, at, input).await;
    }
    for (model, input) in [("provider/claude-hidden", 5), ("gemini", 80)] {
        report_bucket(
            &server,
            &peer.ingest_token,
            "peer",
            "agy-cli",
            model,
            at,
            input,
        )
        .await;
    }
    report_pools(
        &server,
        at,
        json!([{"pool_name":"Gemini","remaining_7d_pct":15},
        {"pool_name":"Claude & GPT","remaining_7d_pct":25}]),
    )
    .await;
    let query = "range=30d&pool=claude";
    let summary = dashboard(&server, cookie, "summary", query).await;
    let me = dashboard(&server, cookie, "me", query).await;
    assert_eq!(summary["members"][0]["totals"]["input_tokens"], 30);
    assert_eq!(summary["members"][1]["totals"]["input_tokens"], 5);
    assert!(summary.get("cycle").is_none() && me.get("cycle").is_none());
    assert_eq!(summary["quota_pools"].as_array().unwrap().len(), 2);
    assert_eq!(summary["quota_history"].as_array().unwrap().len(), 2);
    assert!(!summary.to_string().contains("Hidden Peer"));
    assert_eq!(me["totals"], summary["members"][0]["totals"]);
    for field in ["by_source", "by_device", "time_series"] {
        assert_eq!(me[field][0]["totals"], me["totals"]);
    }
    assert_eq!(me["by_model"].as_array().unwrap().len(), 2);
    assert_eq!(me["pilot_by_model"][0]["totals"]["input_tokens"], 7);
    assert_eq!(me["by_source"][1]["totals"]["input_tokens"], 7);
    let trend = &me["trend"];
    assert!(
        !trend.to_string().contains("Hidden Peer") && !trend.to_string().contains("claude-hidden")
    );
    assert_eq!(trend["usage"].as_array().unwrap().len(), 3);
    assert!(trend["usage"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["pool"] == "Claude & GPT"));
    assert_eq!(trend["unassigned"]["requests"], 1);
    assert_eq!(trend["history"].as_array().unwrap().len(), 1);
    assert_eq!(trend["history"][0]["pool_name"], "Claude & GPT");
}

#[tokio::test]
async fn dashboard_pool_starts_at_official_cycle_and_includes_first_partial_bucket_once() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let now = chrono::Utc::now().timestamp();
    let first_bucket = bucket_floor(now, 300) - 1800;
    let start = first_bucket + 90;
    let end = start + 18000;
    report_pools(
        &server,
        now - 60,
        json!([{"pool_name":"Gemini","remaining_5h_pct":80,"reset_5h_at":end}]),
    )
    .await;
    for (at, amount) in [
        (first_bucket - 300, 1),
        (first_bucket, 2),
        (first_bucket + 300, 8),
        (now + 300, 16),
    ] {
        report_bucket(&server, INGEST, "mine", "agy-cli", "gemini", at, amount).await;
    }
    let query = "range=5h&pool=gemini";
    let summary = dashboard(&server, login.cookie(), "summary", query).await;
    let me = dashboard(&server, login.cookie(), "me", query).await;
    assert_eq!(
        summary["cycle"],
        json!({"start":start,"end":end,"current":true,"previous":null,"next":null,
        "used_pct":20.0,"incomplete":true,"refills":[]})
    );
    assert_eq!(me["cycle"], summary["cycle"]);
    assert_eq!(summary["members"][0]["totals"]["input_tokens"], 10);
    assert_eq!(me["totals"]["input_tokens"], 10);
    assert_eq!(me["time_series"].as_array().unwrap().len(), 2);
    assert_eq!(me["trend"]["start"], start);
    assert!(me["trend"]["end"].as_i64().unwrap() < end);
    assert_eq!(me["trend"]["usage"][0]["at"], start);
    assert_eq!(me["trend"]["usage"].as_array().unwrap().len(), 1);
    assert_eq!(me["trend"]["usage"][0]["amount"]["requests"], 2);
}

#[tokio::test]
async fn dashboard_pool_idle_has_no_rolling_fallback_or_phantom_cycles() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let now = chrono::Utc::now().timestamp();
    for (offset, left, reset) in [
        (900, 80, now - 1000),
        (700, 77, now + 18000),
        (400, 100, now + 17600),
        (60, 100, now + 17940),
    ] {
        report_pools(
            &server,
            now - offset,
            json!([{"pool_name":"Gemini","remaining_5h_pct":left,"reset_5h_at":reset}]),
        )
        .await;
    }
    for model in ["gemini", "claude", "unknown"] {
        report_bucket(&server, INGEST, "mine", "agy-cli", model, now - 300, 44).await;
    }
    for query in ["range=5h&pool=gemini", "range=7d&pool=claude"] {
        let summary = dashboard(&server, login.cookie(), "summary", query).await;
        let me = dashboard(&server, login.cookie(), "me", query).await;
        assert_eq!(
            summary["cycle"],
            json!({"start":null,"end":null,"current":true,"previous":null,"next":null,
            "used_pct":null,"incomplete":false,"refills":[]})
        );
        assert_eq!(me["cycle"], summary["cycle"]);
        assert_eq!(summary["members"][0]["totals"]["request_count"], 0);
        assert_eq!(me["totals"]["request_count"], 0);
        assert_eq!(me["trend"]["usage"], json!([]));
        assert_eq!(me["trend"]["history"], json!([]));
        assert_eq!(me["trend"]["unassigned"]["requests"], 0);
        assert_eq!(me["trend"]["start"], me["trend"]["end"]);
    }
}

#[tokio::test]
async fn dashboard_pool_pages_through_active_weeks_across_idle_gaps_without_double_counting() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let cookie = login.cookie();
    let now = chrono::Utc::now().timestamp();
    let week = 604800;
    let boundary = bucket_floor(now, 300) - 6 * week;
    let first = boundary + 120;
    let second = first + week;
    let last = now - 7200;
    for (end, left) in [
        (first, 20),
        (second, 30),
        (second + week, 100),
        (last, 40),
        (now + 600, 100),
    ] {
        report_pools(
            &server,
            end - 900,
            json!([{"pool_name":"Claude & GPT","remaining_7d_pct":left,"reset_7d_at":end}]),
        )
        .await;
    }
    report_pools(
        &server,
        now - 30,
        json!([{"pool_name":"Gemini","remaining_7d_pct":60,"reset_7d_at":now+1000}]),
    )
    .await;
    for (at, amount) in [
        (boundary - 300, 5),
        (boundary, 7),
        (boundary + 300, 11),
        (boundary + week, 50),
    ] {
        report_bucket(&server, INGEST, "mine", "agy-cli", "gpt", at, amount).await;
    }
    let query = "range=7d&pool=claude";
    let idle = dashboard(&server, cookie, "me", query).await;
    assert!(idle["cycle"]["start"].is_null());
    assert_eq!(idle["cycle"]["previous"], last);
    for (end, prev, next, input) in [
        (last, Some(second), None, 0),
        (second, Some(first), Some(last), 18),
        (first, None, Some(second), 5),
    ] {
        let selected = format!("{query}&cycle={end}");
        let summary = dashboard(&server, cookie, "summary", &selected).await;
        let me = dashboard(&server, cookie, "me", &selected).await;
        assert_eq!(summary["cycle"], me["cycle"]);
        assert_eq!(me["cycle"]["current"], false);
        assert_eq!(me["cycle"]["previous"], json!(prev));
        assert_eq!(me["cycle"]["next"], json!(next));
        assert_eq!(me["cycle"]["end"], end);
        assert_eq!(me["cycle"]["start"], end - week);
        assert_eq!(me["cycle"]["incomplete"], true);
        assert_eq!(me["totals"]["input_tokens"], input);
        assert_eq!(summary["members"][0]["totals"], me["totals"]);
        assert_eq!(summary["quota_pools"][1]["reset_7d_at"], now + 600);
        assert_eq!(summary["quota_history"].as_array().unwrap().len(), 3);
        assert_eq!(me["trend"]["start"], end - week);
        assert_eq!(me["trend"]["end"], end);
        assert_eq!(me["trend"]["history"].as_array().unwrap().len(), 1);
        assert_eq!(me["trend"]["history"][0]["reset_7d_at"], end);
    }
}

#[tokio::test]
async fn dashboard_pool_trend_keeps_latest_bucket_inside_visible_cycle() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let now = chrono::Utc::now().timestamp();
    let latest = bucket_floor(now, 300);
    let first = latest - 1800;
    let start = first + 299;
    report_pools(
        &server,
        now,
        json!([{"pool_name":"Gemini","remaining_5h_pct":50,"reset_5h_at":start+18000}]),
    )
    .await;
    for at in [first, first + 300, first + 600, latest] {
        report_bucket(&server, INGEST, "mine", "agy-cli", "gemini", at, 5).await;
    }
    let me = dashboard(&server, login.cookie(), "me", "range=5h&pool=gemini").await;
    let trend = &me["trend"];
    let end = trend["end"].as_i64().unwrap();
    let rows = trend["usage"].as_array().unwrap();
    let visible: i64 = rows
        .iter()
        .filter(|row| (start..end).contains(&row["at"].as_i64().unwrap()))
        .map(|row| row["amount"]["requests"].as_i64().unwrap())
        .sum();
    assert_eq!(visible, 4);
    assert_eq!(me["totals"]["request_count"], visible);
    let bins: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                row["at"].as_i64().unwrap(),
                row["amount"]["requests"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(bins, [(start, 2), (start + 300, 1), (start + 1500, 1)]);
}

#[tokio::test]
async fn dashboard_pool_accumulates_confirmed_refills_without_restarting_cycle() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let start = chrono::Utc::now().timestamp() - 900;
    let end = start + 18000;
    for (offset, left) in [
        (0, 100),
        (60, 30),
        (120, 100),
        (180, 30),
        (240, 20),
        (300, 100),
        (360, 90),
        (420, 40),
        (480, 99),
        (540, 85),
        (600, 50),
    ] {
        report_pools(
            &server,
            start + offset,
            json!([{"pool_name":"Gemini","remaining_5h_pct":left,"reset_5h_at":end}]),
        )
        .await;
    }
    let query = "range=5h&pool=gemini";
    let summary = dashboard(&server, login.cookie(), "summary", query).await;
    let me = dashboard(&server, login.cookie(), "me", query).await;
    assert_eq!(me["cycle"]["used_pct"], 189.0);
    assert_eq!(
        me["cycle"]["refills"],
        json!([{"at":start+300,"added_pct":80.0}, {"at":start+480,"added_pct":59.0}])
    );
    assert_eq!(me["cycle"]["start"], start);
    assert_eq!(me["cycle"]["end"], end);
    assert!(me["cycle"]["previous"].is_null());
    assert_eq!(me["cycle"], summary["cycle"]);
}

#[tokio::test]
async fn dashboard_pool_preserves_used_quota_until_a_refill_is_confirmed() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let start = chrono::Utc::now().timestamp() - 900;
    let end = start + 18000;
    let query = "range=5h&pool=gemini";
    for (offset, left) in [(0, 100), (300, 20), (600, 100)] {
        report_pools(
            &server,
            start + offset,
            json!([{"pool_name":"Gemini","remaining_5h_pct":left,"reset_5h_at":end}]),
        )
        .await;
    }
    let pending = dashboard(&server, login.cookie(), "summary", query).await;
    assert_eq!(pending["cycle"]["used_pct"], 80.0);
    assert_eq!(pending["cycle"]["refills"], json!([]));
    assert_eq!(pending["quota_pools"][0]["remaining_5h_pct"], 100.0);

    report_pools(
        &server,
        start + 840,
        json!([{"pool_name":"Gemini","remaining_5h_pct":70,"reset_5h_at":end}]),
    )
    .await;
    let confirmed = dashboard(&server, login.cookie(), "me", query).await;
    assert_eq!(confirmed["cycle"]["used_pct"], 110.0);
    assert_eq!(
        confirmed["cycle"]["refills"],
        json!([{"at":start+600,"added_pct":80.0}])
    );
}

#[tokio::test]
async fn dashboard_pool_bridges_missing_refill_deadline_only_between_recent_same_cycle_samples() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let now = chrono::Utc::now().timestamp();
    let previous = now - 1200;
    let end = previous + 18000;
    let week = now + 86400;
    // A full reading at natural expiry, then a confirmed refill inside the new cycle.
    for (at, left, reset) in [
        (previous - 60, 30, Some(previous)),
        (previous, 100, None),
        (previous + 60, 60, Some(end)),
        (previous + 120, 100, None),
        (previous + 180, 95, Some(end)),
    ] {
        report_pools(
            &server,
            at,
            json!([{"pool_name":"Gemini","remaining_5h_pct":left,"reset_5h_at":reset}]),
        )
        .await;
    }
    for (age, left, reset) in [
        (30000, 60, Some(week)),
        (600, 100, None),
        (300, 95, Some(week)),
    ] {
        report_pools(
            &server,
            now - age,
            json!([{"pool_name":"Claude & GPT","remaining_7d_pct":left,"reset_7d_at":reset}]),
        )
        .await;
    }
    let query = "range=5h&pool=gemini";
    let summary = dashboard(&server, login.cookie(), "summary", query).await;
    let me = dashboard(&server, login.cookie(), "me", query).await;
    let refills = json!([{"at":previous+120,"added_pct":40.0}]);
    assert_eq!(me["cycle"]["used_pct"], 45.0);
    assert_eq!(me["cycle"]["refills"], refills);
    assert_eq!(summary["cycle"], me["cycle"]);
    assert_eq!(summary["quota_pools"][0]["refills_5h"], refills);
    assert!(summary["quota_pools"][1].get("refills_7d").is_none());
    let weekly = dashboard(&server, login.cookie(), "me", "range=7d&pool=claude").await;
    assert_eq!(weekly["cycle"]["refills"], json!([]));
    assert_eq!(weekly["cycle"]["used_pct"], 5.0);
}

#[tokio::test]
async fn dashboard_pool_history_keeps_both_live_pools_current_refills() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let now = chrono::Utc::now().timestamp();
    let past = now - 86400;
    let h = now + 3600;
    let w = now + 86400;
    for (offset, left) in [(900, 40), (600, 100), (300, 90)] {
        report_pools(
            &server,
            past - offset,
            json!([{"pool_name":"Gemini", "remaining_5h_pct":left, "reset_5h_at":past}]),
        )
        .await;
    }
    for (offset, g5, g7, c7) in [
        (900, 55, 60, 30),
        (600, 100, 100, 35),
        (300, 90, 80, 100),
        (60, 100, 75, 85),
    ] {
        report_pools(&server, now-offset, json!([
            {"pool_name":"Gemini", "remaining_5h_pct":g5, "reset_5h_at":h,"remaining_7d_pct":g7,"reset_7d_at":w},
            {"pool_name":"Claude & GPT", "remaining_5h_pct":100,"reset_5h_at":h,"remaining_7d_pct":c7,"reset_7d_at":w+60}
        ])).await;
    }
    let selected = format!("range=5h&pool=gemini&cycle={past}");
    let summary = dashboard(&server, login.cookie(), "summary", &selected).await;
    assert_eq!(
        summary["cycle"]["refills"],
        json!([{"at":past-600,"added_pct":60.0}])
    );
    assert_eq!(summary["cycle"]["next"], h);
    let gemini = &summary["quota_pools"][0];
    let claude = &summary["quota_pools"][1];
    // The last jump from 90 to 100 is still pending on the live card.
    assert_eq!(gemini["remaining_5h_pct"], 100.0);
    assert_eq!(gemini["used_5h_pct"], 55.0);
    assert_eq!(gemini["used_7d_pct"], 65.0);
    assert!(claude.get("used_5h_pct").is_none());
    assert_eq!(claude["used_7d_pct"], 80.0);
    assert_eq!(
        gemini["refills_5h"],
        json!([{"at":now-600,"added_pct":45.0}])
    );
    assert_eq!(
        gemini["refills_7d"],
        json!([{"at":now-600,"added_pct":40.0}])
    );
    assert!(claude.get("refills_5h").is_none());
    assert_eq!(
        claude["refills_7d"],
        json!([{"at":now-300,"added_pct":65.0}])
    );
}

#[tokio::test]
async fn dashboard_pool_cycle_coverage_tracks_configured_probe_gaps() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let cookie = login.cookie();
    let now = chrono::Utc::now().timestamp();
    let query = "pool=gemini&range=5h";
    let start = now - 2000;
    for offset in [50, 300, 1700, 1950] {
        report_pools(
            &server,
            start + offset,
            json!([{"pool_name":"Gemini", "remaining_5h_pct":70, "reset_5h_at":start+18000}]),
        )
        .await;
    }
    let complete = dashboard(&server, cookie, "me", query).await;
    assert_eq!(complete["cycle"]["incomplete"], false);
    settings(&server, cookie, json!({"probe_stale_cycles":2})).await;
    let incomplete = dashboard(&server, cookie, "summary", query).await;
    assert_eq!(incomplete["cycle"]["incomplete"], true);
    assert_eq!(incomplete["cycle"]["used_pct"], 30.0);
}

#[tokio::test]
async fn dashboard_pool_rejects_unknown_or_incompatible_cycles() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let now = chrono::Utc::now().timestamp();
    let end = now + 900;
    report_pools(
        &server,
        now - 60,
        json!([{"pool_name":"Gemini", "remaining_5h_pct":60,"reset_5h_at":end}]),
    )
    .await;
    for page in ["summary", "me"] {
        for query in [
            "range=5h&pool=claude",
            "range=7d&pool=gemini",
            "range=30d&pool=gemini",
            "range=5h",
            "pool=unknown",
        ] {
            let path = format!("/api/v1/dashboard/{page}?{query}&cycle={end}");
            server
                .web("GET", &path, login.cookie(), None)
                .await
                .expect_status(StatusCode::BAD_REQUEST);
        }
    }
}

#[tokio::test]
async fn dashboard_pool_last_sample_at_same_instant_wins_for_cycle_discovery() {
    let server = TestServer::new();
    let login = server.login(WEB).await;
    let now = chrono::Utc::now().timestamp();
    for end in [now - 86400, now + 1200] {
        for left in [30, 100] {
            report_pools(
                &server,
                end - 1800,
                json!([{"pool_name":"Gemini", "remaining_5h_pct":left,"reset_5h_at":end}]),
            )
            .await;
        }
    }
    let me = dashboard(&server, login.cookie(), "me", "pool=gemini&range=5h").await;
    assert!(me["cycle"]["end"].is_null());
    assert!(me["cycle"]["previous"].is_null());
}
