use super::*;

#[test]
fn login_payloads_preserve_identity_and_role_names() {
    round_trip::<LoginRequest>(json!({"token": "synthetic-web-placeholder"}));
    round_trip::<LoginRequest>(json!({"username": "alex", "password": "synthetic-password"}));
    round_trip::<LoginResponse>(json!({"member": {
        "id": 7, "name": "Alex", "role": "member", "username": null, "google_email": null,
        "needs_credential_setup": true
    }}));
    assert_eq!(round_trip::<Role>(json!("admin")), Role::Admin);
    assert_eq!(round_trip::<Role>(json!("member")), Role::Member);
}

#[test]
fn member_views_accept_legacy_payloads_without_google_email() {
    let identity: MemberIdentity = serde_json::from_value(json!({
        "id": 7, "name": "Alex", "role": "member", "username": null, "needs_credential_setup": true
    }))
    .unwrap();
    assert_eq!(identity.google_email, None);
    let member: AdminMemberView = serde_json::from_value(json!({
        "id": 7, "name": "Alex", "role": "member", "enabled": true, "created_at": 120,
        "username": null, "has_password": false
    }))
    .unwrap();
    assert_eq!(member.google_email, None);
}

#[test]
fn admin_member_payloads_expose_tokens_only_at_creation() {
    let member = json!({
        "id": 7, "name": "Alex", "role": "member", "enabled": true, "created_at": 120,
        "username": null, "google_email": null, "has_password": false
    });
    round_trip::<CreateMemberRequest>(json!({"name": "Alex", "role": "member"}));
    round_trip::<CreateMemberResponse>(json!({
        "member": member,
        "web_token": "synthetic-web-placeholder",
        "ingest_token": "synthetic-ingest-placeholder"
    }));
    round_trip::<UpdateMemberResponse>(json!({"member": member}));
    round_trip::<UpdateMemberRequest>(json!({"name": null, "role": null, "enabled": false}));
    let partial: UpdateMemberRequest = serde_json::from_value(json!({"enabled": false})).unwrap();
    assert_eq!(partial.name, None);
    assert_eq!(partial.role, None);
    assert_eq!(partial.enabled, Some(false));
}

#[test]
fn account_payloads_round_trip_and_allow_partial_updates() {
    round_trip::<SetupCredentialsRequest>(json!({
        "username": "alex", "password": "synthetic-password", "name": null, "google_email": "alex@example.test"
    }));
    round_trip::<UpdateProfileRequest>(
        json!({"username": "alex", "name": null, "google_email": "alex@example.test"}),
    );
    let partial: UpdateProfileRequest = serde_json::from_value(json!({"name": "Alex"})).unwrap();
    assert_eq!(partial.username, None);
    assert_eq!(partial.google_email, None);
    round_trip::<ChangePasswordRequest>(json!({
        "current_password": "synthetic-password", "new_password": "another-password"
    }));
    round_trip::<RotateIngestTokenResponse>(
        json!({"ingest_token": "synthetic-ingest-placeholder"}),
    );
    round_trip::<ResetLoginResponse>(json!({
        "member": {
            "id": 7, "name": "Alex", "role": "member", "enabled": true, "created_at": 120,
            "username": "alex", "google_email": "alex@example.test", "has_password": false
        },
        "web_token": "synthetic-web-placeholder"
    }));
}

#[test]
fn admin_device_payload_preserves_member_association_and_heartbeat() {
    round_trip::<AdminDeviceView>(json!({
        "id": "device-1", "member_id": 7, "device_name": "Collector", "os": "linux",
        "agent_version": "0.1.0", "is_quota_probe": true, "last_seen_at": 330
    }));
}

#[test]
fn settings_payloads_preserve_visibility_names_and_allow_partial_updates() {
    assert_eq!(
        round_trip::<VisibilityMode>(json!("transparent")),
        VisibilityMode::Transparent
    );
    assert_eq!(
        round_trip::<VisibilityMode>(json!("anonymous_others")),
        VisibilityMode::AnonymousOthers
    );
    let old: SettingsView = serde_json::from_value(json!({
        "visibility_mode": "transparent", "usage_interval_minutes": 10,
        "quota_interval_minutes": 3, "probe_stale_cycles": 3, "probe_stale_minutes": 9
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(old).unwrap()["auto_update_agents"],
        true
    );
    round_trip::<SettingsView>(json!({
        "auto_update_agents": false,
        "visibility_mode": "transparent",
        "usage_interval_minutes": 10,
        "quota_interval_minutes": 3,
        "probe_stale_cycles": 3,
        "probe_stale_minutes": 9
    }));
    round_trip::<UpdateSettingsRequest>(json!({
        "auto_update_agents": false,
        "visibility_mode": "anonymous_others",
        "usage_interval_minutes": 10,
        "quota_interval_minutes": 3,
        "probe_stale_cycles": 3
    }));
    let partial: UpdateSettingsRequest =
        serde_json::from_value(json!({"probe_stale_cycles": 2})).unwrap();
    assert_eq!(
        serde_json::to_value(partial).unwrap(),
        json!({
            "auto_update_agents": null,
            "visibility_mode": null,
            "usage_interval_minutes": null,
            "quota_interval_minutes": null,
            "probe_stale_cycles": 2
        })
    );
}
