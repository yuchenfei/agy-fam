# Handoff & Phase 1 Plan

## Current State

- **Completed (Phase 0)**: Architecture and stack finalized (`README.md`), local `hermes` schema verified (`docs/sources/hermes.md`), `agy` OSS + macOS local structure documented (`docs/sources/agy.md`), Git initialized on `main`.
- **Not yet created**: Rust Cargo Workspace, `web/` frontend, `Dockerfile`, `docker-compose.yml`.

## Open Real-World Verifications (Blocked Until Weekly Quota Resets)

1. Run `agy usage --json` on the Ubuntu VM to confirm exact JSON wrapper (`command.data.groups` / `data.groups` / `groups`), `0%` depleted payload shape, and whether family members observe a single shared pool.
2. Validate Windows WAL copy under live writes and dual JSONL/SQLite output on `agy-gui` (Desktop 2.0 / IDE).

## Phase 1 Execution Slices (TDD)

Execute Slice 1 first; Slices 2 and 3 can run in parallel once `crates/protocol` compiles; Slice 4 integrates last.

### Slice 1 — Workspace & Protocol
- **Owned paths**: `Cargo.toml`, `crates/protocol/**`
- **Scope**: Workspace manifest + serde wire types for `ingest/usage`, `ingest/quota`, `dashboard/summary`, `dashboard/me`, `admin/*`, and health/probe status.
- **Done when**: `cargo test -p protocol` passes round-trip serialization tests for all wire payloads.

### Slice 2 — Server (`crates/server`)
- **Owned paths**: `crates/server/**`
- **Scope**: `axum` + `rusqlite (bundled, WAL)` + `rust-embed` (stub `web/dist` until Slice 4); 5-table schema & migrations; `Bearer` ingest auth + `HttpOnly` cookie web auth; idempotent `usage_buckets` upsert on `(device_id, source, model, bucket_start)`; member-scoped dashboard queries (`transparent` / `anonymous_others`) + probe stale detection.
- **Done when**: `cargo test -p server` passes integration tests covering auth rejection, duplicate bucket upsert idempotency, visibility modes, and stale-probe flag.

### Slice 3 — Agent (`crates/agent`)
- **Owned paths**: `crates/agent/**`, `tests/fixtures/**` (synthetic text only)
- **Scope**: `clap` CLI (`init`, `sync`, `status`, `uninstall`); `SourceParser` trait; `hermes` parser (WAL-safe copy, `billing_provider = 'google-ai-ultra'` filter, snapshot-diff bucketing, `reasoning_tokens` not double-counted in `output_tokens`); `agy-cli` parser (`transcript.jsonl` + SQLite fallback); `AgyCliQuotaProvider` (`agy usage --json`) + `ExternalFileQuotaProvider` (`external_quota.json`).
- **Done when**: `cargo test -p agent` passes synthetic WAL non-mutation tests, snapshot-diff & cross-bucket tests, `transcript.jsonl` edge-case tests (truncated line, tool step skip, step dedup), and quota parser tests (3 JSON wrappers, `0%`, stale rejection).

### Slice 4 — Web Dashboard & Single-Container Packaging
- **Owned paths**: `web/**`, `Dockerfile`, `docker-compose.yml`, `crates/server` static mount wiring
- **Scope**: React + TS + Vite + Tailwind UI (member login, 5h/7d quota cards + probe freshness badge, self-vs-others usage comparison, admin member/token management, 3-OS install snippet); multi-stage `Dockerfile` + Unraid `docker-compose.yml`.
- **Done when**: `web/` builds cleanly into `web/dist`, `cargo test --workspace` passes with embedded assets, and Docker image builds cleanly.
