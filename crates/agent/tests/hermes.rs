use agent::source::{HermesParser, SourceParser, SourceState};
use rusqlite::Connection;

#[test]
fn hermes_diffs_complete_routes_across_buckets_and_persists_watermark() {
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("state.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE session_model_usage(session_id TEXT, model TEXT, billing_provider TEXT, billing_base_url TEXT, billing_mode TEXT, task TEXT, first_seen REAL, last_seen REAL, input_tokens INTEGER, cache_read_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER, api_call_count INTEGER, estimated_cost_usd REAL);
    INSERT INTO session_model_usage VALUES ('synthetic','example-model','google-ai-ultra','','','',1,301.9,10,2,8,3,1,0.5), ('synthetic','example-model','other-provider','','','',1,301.9,99,0,0,0,1,0), ('synthetic','example-model','google-ai-ultra','','','aux',1,302,2,0,2,1,1,0);").unwrap();
    let parser = HermesParser::new(vec![db], vec!["google-ai-ultra".into()]);
    let mut state = SourceState::default();
    let first = parser.scan(&mut state, 300).unwrap();
    assert_eq!(first.len(), 1);
    let bucket = &first[0];
    assert_eq!(bucket.source, "hermes-pilot");
    assert_eq!(
        (
            bucket.bucket_start,
            bucket.input_tokens,
            bucket.cached_tokens,
            bucket.output_tokens,
            bucket.thinking_tokens,
            bucket.request_count
        ),
        (300, 12, 2, 10, 4, 2)
    );
    assert_eq!(bucket.est_cost_usd, Some(0.5));
    state = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    assert_eq!(parser.scan(&mut state, 300).unwrap(), first);
    conn.execute("UPDATE session_model_usage SET last_seen=601, input_tokens=15, api_call_count=2 WHERE task='' AND billing_provider='google-ai-ultra'", []).unwrap();
    let next = parser.scan(&mut state, 300).unwrap();
    assert_eq!(next.len(), 2);
    assert_eq!(
        (
            next[1].bucket_start,
            next[1].input_tokens,
            next[1].request_count
        ),
        (600, 5, 1)
    );
    conn.execute("UPDATE session_model_usage SET last_seen=901, input_tokens=3 WHERE task='' AND billing_provider='google-ai-ultra'", []).unwrap();
    assert_eq!(parser.scan(&mut state, 300).unwrap(), next);
}
