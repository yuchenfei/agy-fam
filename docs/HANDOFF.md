# Handoff & Status

## Current State

- **Completed (Phase 0)**: Architecture and stack (`README.md`), local `hermes` schema (`docs/sources/hermes.md`), `agy` OSS + macOS local structure (`docs/sources/agy.md`).
- **Completed (Phase 1 — Core Loop)**:
  - `crates/protocol`: Shared wire types, validation, `bucket_floor` (21 tests).
  - `crates/server`: SQLite WAL 5-table store, Bearer/Cookie auth, Ingest/Dashboard/Admin APIs, `rust-embed` static SPA hosting (10 tests).
  - `crates/agent` + `tests/fixtures/`: `agy-agent` CLI (`init`/`sync`/`status`/`uninstall`), WAL-safe read-only copy, `hermes` & `agy` (`cli`/`gui`) parsers, `AgyCliQuotaProvider` & `ExternalFileQuotaProvider`, 3-OS scheduler templates (13 tests).
  - `web/`, `Dockerfile`, `docker-compose.yml`: React + TS + Vite + Tailwind Chinese dashboard bundled into single-container Docker image.
  - Verification: `cd web && npm run build` passes; `RUSTFLAGS=-Dwarnings cargo test --workspace` passes (44 tests); `cargo fmt --all -- --check` passes.

- **Completed (Phase 2 — Distribution & CI/Release)**:
  - `crates/server`: Self-hosted `/dl/{artifact}` (5 allowlisted 3-OS agent filenames, JSON 404 on miss/traversal), `/install.sh`, `/install.ps1`, `BINARIES_DIR` config (49 total workspace tests pass).
  - `.github/workflows/ci.yml` & `.github/workflows/release.yml`: Web + Rust CI, 5-artifact 3-OS native `agy-agent` matrix release with `SHA256SUMS.txt`, and GHCR `linux/amd64` Docker publish.
  - Verified live on macOS: `agy usage --json` (`command.data.groups`), `disabled: true` on `gemini-5h` when weekly is `0%`, `1970-01-01T00:00:00Z` -> `null`, and end-to-end `server` + `agy-agent` sync against real local `hermes` & `agy` stores.

## Open Real-World Verifications

1. Confirm across family members whether `agy usage --json` reflects a single shared quota pool.
2. Validate Windows WAL copy under live writes and dual JSONL/SQLite output on `agy-gui` (Desktop 2.0 / IDE).

## Next: Deployment & Phase 3

- Deploy container to Unraid (`docker-compose.yml`), place 3-OS agent binaries into `/data/binaries`, expose via Cloudflare Tunnel, and run `agy-agent init --probe --schedule` on the Ubuntu VM.
- For the “我的明细” chart implementation, API visibility rules, zoom aggregation and quota regression tests, follow the [dashboard chart spec](specs/dashboard-charts.md) (pending review).
- Phase 3 (optional): burn-rate runway forecast, low-quota / stale-probe notifications.
