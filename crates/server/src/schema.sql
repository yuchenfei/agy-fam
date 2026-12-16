CREATE TABLE members (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    web_token_hash TEXT NOT NULL UNIQUE,
    ingest_token_hash TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    created_at INTEGER NOT NULL,
    username TEXT,
    password_hash TEXT,
    google_email TEXT
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY NOT NULL,
    member_id INTEGER NOT NULL REFERENCES members(id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS sessions_by_member ON sessions(member_id);
CREATE INDEX IF NOT EXISTS sessions_by_expiry ON sessions(expires_at);

CREATE TABLE devices (
    id TEXT PRIMARY KEY NOT NULL,
    member_id INTEGER NOT NULL REFERENCES members(id),
    device_name TEXT NOT NULL,
    os TEXT NOT NULL CHECK (os IN ('macos', 'windows', 'linux')),
    agent_version TEXT NOT NULL,
    is_quota_probe INTEGER NOT NULL CHECK (is_quota_probe IN (0, 1)),
    last_seen_at INTEGER NOT NULL
);

CREATE TABLE quota_snapshots (
    id INTEGER PRIMARY KEY,
    captured_at INTEGER NOT NULL,
    source_device_id TEXT NOT NULL REFERENCES devices(id),
    pool_name TEXT NOT NULL,
    remaining_5h_pct REAL,
    reset_5h_at INTEGER,
    remaining_7d_pct REAL,
    reset_7d_at INTEGER
);
CREATE INDEX quota_latest ON quota_snapshots (pool_name, captured_at DESC, id DESC);

CREATE TABLE usage_buckets (
    member_id INTEGER NOT NULL REFERENCES members(id),
    device_id TEXT NOT NULL REFERENCES devices(id),
    source TEXT NOT NULL,
    model TEXT NOT NULL,
    bucket_start INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL,
    cached_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    thinking_tokens INTEGER NOT NULL,
    request_count INTEGER NOT NULL,
    est_cost_usd REAL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (device_id, source, model, bucket_start)
);
CREATE INDEX usage_by_member_and_time ON usage_buckets (member_id, bucket_start);
CREATE INDEX usage_by_time ON usage_buckets (bucket_start);

CREATE TABLE settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
INSERT INTO settings (key, value) VALUES
    ('auto_update_agents', 'true'),
    ('visibility_mode', 'transparent'),
    ('usage_interval_minutes', '10'),
    ('quota_interval_minutes', '10'),
    ('probe_stale_cycles', '3');
