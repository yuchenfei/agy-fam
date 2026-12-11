# AGENTS.md

## Context Pointers

- **Architecture, stack, schema, API**: read `README.md` when changing data models, endpoints, auth, or deployment topology.
- **Resume / next slice**: read `docs/HANDOFF.md` at session start to check phase status, open verifications, and Phase 1 acceptance bars.
- **Hermes parser**: read `docs/sources/hermes.md` when implementing or debugging `hermes` local `state.db` ingestion and snapshot-diff bucketing.
- **Antigravity parser & quota probe**: read `docs/sources/agy.md` when implementing or debugging `agy-cli` / `agy-gui` parsing, Windows WAL handling, or `agy usage --json` / `external_quota.json` quota probing.
- **Magpie parser** reads gateway `agy-cli` / `agy-tui` traffic by default and filters by `google_email`. For path discovery, deduplication, or account filtering, see [Magpie source spec](docs/sources/magpie.md).

## Guardrails

- **Synthetic fixtures only**: Build TDD tests from synthetic text fixtures (`.json`, `.jsonl`, `.sql`) and in-test temp SQLite/WAL builders. Keep real `.db` files, conversation text, personal paths, emails, and tokens out of the repo.
- **WAL-safe reads**: Copy live `.db` and `-wal` together into a private temp dir, verify source size and mtime before and after copy, open the copy `mode=ro`, then remove the temp dir. Assert in tests that source bytes, mtime, and file list remain unchanged (no `-shm` created).
- **Single-source wire types**: Define all Server/Agent request and response types once in `crates/protocol`. Keep `usage_buckets.source` open-ended (`hermes`, `agy-cli`, `agy-gui`, ...); multi-provider parsers filter strictly to shared Ultra pool providers.
- **No-prose transition**: Once a rule above is enforced by Rust types, lints, or automated tests, remove the duplicated prose from this file.
- **Commits**: Stage intended paths explicitly (`git add <paths>`) and commit with `gac -os -y`.

## Completion Bar

A slice is done only when its automated tests pass (`cargo test` / frontend build) and cover the contract's boundary cases (idempotent bucket upsert, provider filtering, WAL non-mutation, and auth/visibility isolation).
