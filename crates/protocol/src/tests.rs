use crate::*;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::fmt::Debug;

mod dashboard;
mod members;

fn round_trip<T: Debug + PartialEq + Serialize + DeserializeOwned>(wire: Value) -> T {
    let decoded: T = serde_json::from_value(wire.clone()).unwrap();
    let encoded = serde_json::to_value(&decoded).unwrap();
    assert_eq!(encoded, wire);
    assert_eq!(serde_json::from_value::<T>(encoded).unwrap(), decoded);
    decoded
}

fn device_wire() -> Value {
    json!({
        "device_id": "device-1",
        "device_name": "Collector",
        "os": "macos",
        "agent_version": "0.1.0",
        "is_quota_probe": true
    })
}

fn usage_wire() -> Value {
    json!({
        "protocol_version": 1,
        "device": device_wire(),
        "buckets": [{
            "source": "another-ultra-client",
            "model": "gemini",
            "bucket_start": 300,
            "input_tokens": 10,
            "cached_tokens": 5,
            "output_tokens": 4,
            "thinking_tokens": 2,
            "request_count": 1,
            "est_cost_usd": null
        }]
    })
}

fn quota_wire() -> Value {
    json!({
        "protocol_version": 1,
        "device": device_wire(),
        "captured_at": 301,
        "pools": [{
            "pool_name": "Gemini",
            "remaining_5h_pct": 0.0,
            "reset_5h_at": 3600,
            "remaining_7d_pct": 100.0,
            "reset_7d_at": null
        }]
    })
}

#[test]
fn ingest_payloads_use_snake_case_and_allow_new_sources() {
    assert_eq!(PROTOCOL_VERSION, 1);
    round_trip::<IngestUsageRequest>(usage_wire());
    round_trip::<IngestUsageResponse>(json!({"accepted_buckets": 1}));
    round_trip::<IngestQuotaRequest>(quota_wire());
    round_trip::<IngestQuotaResponse>(json!({"accepted_pools": 1}));
    for (os, name) in [
        (OsKind::Macos, "macos"),
        (OsKind::Windows, "windows"),
        (OsKind::Linux, "linux"),
    ] {
        assert_eq!(round_trip::<OsKind>(json!(name)), os);
    }
}

#[test]
fn usage_response_round_trips_sync_policy_when_present() {
    round_trip::<IngestUsageResponse>(json!({
        "accepted_buckets": 0,
        "sync_policy": {"usage_interval_minutes": 10, "quota_interval_minutes": 3, "auto_update": false}
    }));
    round_trip::<IngestUsageResponse>(json!({
        "accepted_buckets": 0,
        "sync_policy": {
            "usage_interval_minutes": 10,
            "quota_interval_minutes": 3,
            "auto_update": true,
            "agent_version": "0.4.0",
            "google_email": "alex@example.test"
        }
    }));
}

#[test]
fn usage_accepts_new_sources_zero_counts_and_heartbeat_only_requests() {
    let mut request: IngestUsageRequest = serde_json::from_value(usage_wire()).unwrap();
    let bucket = &mut request.buckets[0];
    bucket.input_tokens = 0;
    bucket.cached_tokens = 0;
    bucket.output_tokens = 0;
    bucket.thinking_tokens = 0;
    bucket.request_count = 0;
    assert_eq!(request.validate(), Ok(()));
    request.buckets.clear();
    assert_eq!(request.validate(), Ok(()));
}

#[test]
fn usage_rejects_blank_required_fields() {
    let mut wire = usage_wire();
    wire["device"]["device_id"] = json!("");
    let request: IngestUsageRequest = serde_json::from_value(wire).unwrap();
    assert_eq!(request.validate(), Err(ValidationError::EmptyDeviceId));

    for field in ["source", "model"] {
        let mut wire = usage_wire();
        wire["buckets"][0][field] = json!(" \t");
        let request: IngestUsageRequest = serde_json::from_value(wire).unwrap();
        assert_eq!(
            request.validate(),
            Err(ValidationError::EmptyBucketField { index: 0, field })
        );
    }
}

#[test]
fn usage_rejects_every_negative_counter() {
    for field in [
        "input_tokens",
        "cached_tokens",
        "output_tokens",
        "thinking_tokens",
        "request_count",
    ] {
        let mut wire = usage_wire();
        wire["buckets"][0][field] = json!(-1);
        let request: IngestUsageRequest = serde_json::from_value(wire).unwrap();
        assert_eq!(
            request.validate(),
            Err(ValidationError::NegativeBucketCount { index: 0, field })
        );
    }
}

#[test]
fn quota_accepts_inclusive_bounds_and_missing_percentages() {
    let mut request: IngestQuotaRequest = serde_json::from_value(quota_wire()).unwrap();
    assert_eq!(request.validate(), Ok(()));
    request.pools[0].remaining_5h_pct = None;
    request.pools[0].remaining_7d_pct = None;
    assert_eq!(request.validate(), Ok(()));
}

#[test]
fn quota_rejects_blank_required_fields() {
    let mut request: IngestQuotaRequest = serde_json::from_value(quota_wire()).unwrap();
    request.device.device_id = " \n".into();
    assert_eq!(request.validate(), Err(ValidationError::EmptyDeviceId));
    request.device.device_id = "device-1".into();
    request.pools[0].pool_name.clear();
    assert_eq!(
        request.validate(),
        Err(ValidationError::EmptyPoolName { index: 0 })
    );
}

#[test]
fn quota_rejects_out_of_range_or_non_finite_percentages_in_each_window() {
    for value in [-0.01, 100.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut request: IngestQuotaRequest = serde_json::from_value(quota_wire()).unwrap();
        request.pools[0].remaining_5h_pct = Some(value);
        assert_eq!(
            request.validate(),
            Err(ValidationError::InvalidQuotaPercent {
                index: 0,
                field: "remaining_5h_pct"
            })
        );
        request.pools[0].remaining_5h_pct = None;
        request.pools[0].remaining_7d_pct = Some(value);
        assert_eq!(
            request.validate(),
            Err(ValidationError::InvalidQuotaPercent {
                index: 0,
                field: "remaining_7d_pct"
            })
        );
    }
}

#[test]
fn legacy_policy_does_not_authorize_updates() {
    let policy: SyncPolicy = serde_json::from_value(json!({
        "usage_interval_minutes": 10, "quota_interval_minutes": 3
    }))
    .unwrap();
    let wire = serde_json::to_value(policy).unwrap();
    assert_eq!(wire["auto_update"], false);
    assert!(wire.get("agent_version").is_none());
}
