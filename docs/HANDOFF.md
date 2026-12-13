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

## Dashboard charts

- Implemented the [dashboard chart spec](specs/dashboard-charts.md) in the current worktree, including follow-up fixes from independent review. The extended `dashboard/me` contract is documented in [README](../README.md#我的明细与家庭趋势).
- The two ECharts grids share a viewport. A mobile tap displays both pools inside the visible viewport. A selected instant and zoomed time bounds persist across polling, while the full range follows the server clock.
- To verify from the repository root, run `(cd web && npm ci && npm test && npm run build)` before compiling Rust so rust-embed has the production assets. Run `cargo fmt --all -- --check` and `cargo test --workspace`.
- With local Chrome installed, run `cargo test -p server --test charts_browser -- --ignored --nocapture`. The harness serves the embedded app on loopback with a temporary synthetic database and offline prices. It exercises both visibility modes at 1366×1000 and 390×844. Screenshots are under `target/dashboard-charts/`. The browser test is excluded from the default workspace run.

## Open Real-World Verifications

1. Confirm across family members whether `agy usage --json` reflects a single shared quota pool.
2. Validate Windows WAL copy under live writes and dual JSONL/SQLite output on `agy-gui` (Desktop 2.0 / IDE).

## Next: Deployment & Phase 3

- Deploy container to Unraid (`docker-compose.yml`), place 3-OS agent binaries into `/data/binaries`, expose via Cloudflare Tunnel, and run `agy-agent init --probe --schedule` on the Ubuntu VM.
- Phase 3 (optional): burn-rate runway forecast, low-quota / stale-probe notifications.
