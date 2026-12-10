use agent::quota::{AgyCliQuotaProvider, ExternalFileQuotaProvider, QuotaProvider};

#[test]
fn accepts_three_cli_wrappers() {
    for fixture in [
        include_str!("../../../tests/fixtures/agy-usage-command.json"),
        include_str!("../../../tests/fixtures/agy-usage-data.json"),
        include_str!("../../../tests/fixtures/agy-usage-groups.json"),
    ] {
        let pools = AgyCliQuotaProvider::parse(fixture).unwrap();
        assert_eq!(pools.len(), 1);
        assert_eq!(pools[0].pool_name, "Gemini");
        assert_eq!(pools[0].remaining_5h_pct, Some(50.0));
        assert_eq!(pools[0].reset_5h_at, None);
    }
}

#[test]
fn keeps_zero_distinct_from_missing_and_matches_bucket_ids() {
    let pools =
        AgyCliQuotaProvider::parse(include_str!("../../../tests/fixtures/agy-usage-zero.json"))
            .unwrap();
    let gemini = pools
        .iter()
        .find(|pool| pool.pool_name == "Gemini")
        .unwrap();
    assert_eq!(gemini.remaining_5h_pct, Some(0.0));
    assert!(gemini.reset_5h_at.is_some());
    assert_eq!(gemini.remaining_7d_pct, None);
    let third_party = pools
        .iter()
        .find(|pool| pool.pool_name == "Claude & GPT")
        .unwrap();
    assert_eq!(third_party.remaining_7d_pct, Some(25.0));
}

#[test]
fn external_file_rejects_stale_and_future_observations_and_expired_windows() {
    let path = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        path.path(),
        include_bytes!("../../../tests/fixtures/external_quota.json"),
    )
    .unwrap();
    let provider = ExternalFileQuotaProvider {
        path: path.path().into(),
        max_age_seconds: 900,
    };
    let epoch = 946_684_800;
    let observation = provider.collect(epoch + 2).unwrap();
    assert_eq!(observation.captured_at, epoch);
    assert_eq!(observation.pools.len(), 1);
    assert_eq!(observation.pools[0].remaining_5h_pct, Some(0.0));
    assert_eq!(observation.pools[0].remaining_7d_pct, Some(40.0));
    assert!(provider.collect(epoch - 1).is_err());
    assert!(provider.collect(epoch + 901).is_err());
}

#[cfg(unix)]
#[test]
fn invokes_quoted_cli_path_with_fixed_arguments_in_an_empty_working_directory() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("example cli");
    let fixture = include_str!("../../../tests/fixtures/agy-usage-groups.json");
    let script = format!("#!/bin/sh\n[ \"$#\" = 2 ] && [ \"$1\" = usage ] && [ \"$2\" = --json ] || exit 2\n[ -z \"$(ls -A)\" ] || exit 3\nprintf '%s' '{fixture}'\n");
    fs::write(&executable, script).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let provider = AgyCliQuotaProvider {
        command: executable,
    };
    let observation = provider.collect(946_684_800).unwrap();
    assert_eq!(observation.captured_at, 946_684_800);
    assert_eq!(observation.pools[0].remaining_5h_pct, Some(50.0));
}
