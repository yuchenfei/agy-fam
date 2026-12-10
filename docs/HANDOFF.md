# Handoff & Status

## Current State

- **Completed (Phase 0)**: Architecture and stack (`README.md`), local `hermes` schema (`docs/sources/hermes.md`), `agy` OSS + macOS local structure (`docs/sources/agy.md`).
- **Completed (Phase 1 — Core Loop)**:
  - `crates/protocol`: Shared wire types, validation, `bucket_floor` (21 tests).
  - `crates/server`: SQLite WAL 5-table store, Bearer/Cookie auth, Ingest/Dashboard/Admin APIs, `rust-embed` static SPA hosting (10 tests).
  - `crates/agent` + `tests/fixtures/`: `agy-agent` CLI (`init`/`sync`/`status`/`uninstall`), WAL-safe read-only copy, `hermes` & `agy` (`cli`/`gui`) parsers, `AgyCliQuotaProvider` & `ExternalFileQuotaProvider`, 3-OS scheduler templates (13 tests).
  - `web/`, `Dockerfile`, `docker-compose.yml`: React + TS + Vite + Tailwind Chinese dashboard bundled into single-container Docker image.
  - Verification: `cd web && npm run build` passes; `RUSTFLAGS=-Dwarnings cargo test --workspace` passes (44 tests); `cargo fmt --all -- --check` passes.

## Open Real-World Verifications (Blocked Until Weekly Quota Resets)

1. Run `agy usage --json` on the Ubuntu VM to confirm exact JSON wrapper, `0%` depleted payload shape, and whether family members share one quota pool.
2. Validate Windows WAL copy under live writes and dual JSONL/SQLite output on `agy-gui` (Desktop 2.0 / IDE).

## Next: Phase 2 (Family Rollout)

- Add `/dl/agy-agent-{os}-{arch}`, `/install.sh`, and `/install.ps1` distribution endpoints to `crates/server`.
- Add `.github/workflows/release.yml` for native 3-OS (`macos-latest`, `windows-latest`, `ubuntu-latest`) `agy-agent` matrix builds + Docker image publish.
- Deploy container to Unraid via `docker-compose.yml`, expose through Cloudflare Tunnel, and run `agy-agent init --probe` on the Ubuntu VM.
