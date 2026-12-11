use super::*;
use std::{collections::BTreeMap, fs, io::Write};

fn row(provider: &str, source: &str, account: &str, model: &str, input: i64) -> String {
    format!(
        "{}\n",
        serde_json::json!({
            "t": "1970-01-01T01:15:02+01:00", "requestedModel": "group/main", "provider": provider,
            "source": source, "providerAccount": account, "model": model,
            "in": input, "out": 0,
        })
    )
}

fn append(path: &Path, value: &str) {
    File::options()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(value.as_bytes())
        .unwrap();
}

#[test]
fn plan_a_keeps_only_eligible_routes_and_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage.jsonl");
    let rows = [
        ("agy-cli", "gateway", " POOL@EXAMPLE.TEST ", "shared", 1),
        ("agy-tui", "gateway", "legacy-tui", "legacy", 2),
        ("agy-cli", "gateway", "other@example.test", "other", 4),
        ("agy-tui", "gateway", "Local-Override", "override", 8),
        ("codex", "gateway", "pool@example.test", "excluded", 16),
        ("google", "gateway", "pool@example.test", "excluded", 16),
        ("deepseek", "gateway", "pool@example.test", "excluded", 16),
        ("agy-tui", "log", "pool@example.test", "excluded", 16),
        ("agy-cli", "gateway", "pool@example.test", "  ", 16),
        ("agy-cli", "gateway", "pool@example.test", "zero", 0),
    ];
    let data: String = rows
        .into_iter()
        .map(|(provider, source, account, model, input)| {
            row(provider, source, account, model, input)
        })
        .collect();
    fs::write(&path, data).unwrap();
    let mut state = SourceState::default();
    let scan = |state: &mut SourceState, accounts: &[String], email| {
        MagpieParser::new(vec![path.clone()], accounts, email)
            .scan(state, 900)
            .unwrap()
            .into_iter()
            .map(|bucket| {
                assert_eq!(bucket.source, "magpie");
                assert_eq!(bucket.bucket_start, 900);
                (bucket.model, bucket.input_tokens)
            })
            .collect::<BTreeMap<_, _>>()
    };
    let expected = |models: &[(&str, i64)]| {
        models
            .iter()
            .map(|(model, input)| (model.to_string(), *input))
            .collect()
    };
    assert_eq!(
        scan(&mut state, &[], None),
        expected(&[("legacy", 2), ("other", 4), ("override", 8), ("shared", 1)])
    );
    assert_eq!(
        scan(&mut state, &[], Some(" Pool@Example.Test ")),
        expected(&[("legacy", 2), ("override", 8), ("shared", 1)])
    );
    assert_eq!(
        scan(
            &mut state,
            &["LOCAL-OVERRIDE".into(), "Other@Example.Test".into()],
            Some("pool@example.test")
        ),
        expected(&[("other", 4), ("override", 8), ("shared", 1)])
    );
}

#[test]
fn cursor_consumes_complete_lines_once_across_scans_and_resets_on_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage.jsonl");
    let parser = MagpieParser::new(vec![path.clone()], &[], None);
    let mut state = SourceState::default();
    assert!(parser.scan(&mut state, 300).unwrap().is_empty());
    let initial = row("agy-cli", "gateway", "legacy", "model", 10);
    let handoff = "{\"t\":\"1970-01-01T00:15:02Z\",\"provider\":\"agy-tui\",\"model\":\"model\",\"in\":0,\"out\":0,\"cache_read\":1,\"finish_reason\":\"tool_handoff\"}\n";
    let split = handoff.len() / 2;
    fs::write(&path, format!("{initial}{}", &handoff[..split])).unwrap();
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    let first = parser.scan(&mut state, 300).unwrap();
    assert_eq!(first[0].input_tokens, 10);
    assert_eq!(first[0].cached_tokens, 0);
    assert_eq!(state.magpie.as_ref().unwrap().offset, initial.len() as u64);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    assert_eq!(parser.scan(&mut state, 300).unwrap(), first);

    append(&path, &handoff[split..]);
    append(&path, "broken JSON\n");
    let more = "{\"t\":\"1970-01-01T00:15:02Z\",\"provider\":\"agy-tui\",\"model\":\"model\",\"in\":2,\"out\":3,\"reasoning\":4,\"cache_write\":5}\n";
    append(&path, more);
    let mut state: SourceState =
        serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
    let second = parser.scan(&mut state, 300).unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].cached_tokens, 1);
    assert_eq!(second[0].input_tokens, 12);
    assert_eq!(second[0].output_tokens, 3);
    assert_eq!(second[0].thinking_tokens, 4);
    assert_eq!(second[0].request_count, 3);
    assert_eq!(
        state.magpie.as_ref().unwrap().buckets.0[&900]["model"].cache_write,
        5
    );
    assert_eq!(parser.scan(&mut state, 300).unwrap(), second);

    fs::write(&path, more).unwrap();
    let truncated = parser.scan(&mut state, 300).unwrap();
    assert_eq!(truncated[0].input_tokens, 2);
    assert_eq!(truncated[0].request_count, 1);
    fs::rename(&path, dir.path().join("usage.jsonl.old")).unwrap();
    fs::write(&path, format!("{initial}{handoff}")).unwrap();
    let rotated = parser.scan(&mut state, 300).unwrap();
    assert_eq!(rotated[0].input_tokens, 10);
    assert_eq!(rotated[0].cached_tokens, 1);
    assert_eq!(rotated[0].request_count, 2);
    fs::remove_file(&path).unwrap();
    assert!(parser.scan(&mut state, 300).unwrap().is_empty());
}
