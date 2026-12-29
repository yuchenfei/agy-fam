# Handoff & Status

## Production State

- **Server / Web**: `v0.5.8` deployed on Unraid (`ghcr.io/yuchenfei/agy-fam:v0.5.8`) behind Caddy HTTPS (`https://agy-fam.example.com`).
- **Agent (`agy-agent`)**: `v0.5.0` (5-platform binaries + `VERSION` served from `/data/binaries/`).
- **Decoupled releases**:
  - `v*` tags build and push Docker image only (no agent rebuild or auto-update).
  - `agent-v*` tags build 5-platform native `agy-agent` binaries + `VERSION` + `SHA256SUMS.txt`.
  - Server reads `/data/binaries/VERSION` dynamically for `/healthz` (`agent_version`) and `sync_policy.agent_version`.

## Implemented Milestones

- **Phase 0–2 (Core + Distribution + Auth + Cloud Policy)**:
  - Rust workspace (`protocol`, `server`, `agent`), SQLite WAL store, Argon2id username/password auth with activation tokens & IP rate limiting, self-hosted `/dl/{artifact}` + `/install.{sh,ps1}`.
  - Cloud-controlled `sync_policy` (usage/quota intervals, `probe_stale_cycles`, `auto_update_agents`) and silent post-sync agent self-update (SemVer upgrade-only, 5s `--version` self-check, 1h failure cooldown, HTTPS-only).
  - Multi-source read-only collectors: `agy` (`agy-cli` / `agy-gui`, also covers Paseo), `magpie` (`google_email` filtered), `t3code` (`oauth-personal` filtered), optional `hermes-pilot` (isolated from family pool).
  - Windows windowless `wscript.exe` scheduler + `CREATE_NO_WINDOW` for `agy` probe + `.old` cleanup.
- **Phase 3A (Pricing & Interactive Trends)**:
  - Dynamic USD equivalent cost estimation (built-in catalog + 24h `models.dev` refresh), compact K/M/B tokens, Hermes pilot per-model breakdown.
  - Per-pool ECharts trends on `/me` (Gemini by default; dynamic granularity zoom, member/model & remaining/consumed views, desktop hover, mobile tap, visibility-aware polling).
  - Overview and details share a pool and a 5h/7d cycle cursor keyed by the observed reset timestamp. Extra refills split consumption within a cycle; 30d stays rolling. The overview quota cards remain live during history navigation.
  - Overview quota cards with elapsed pace cursors, deviation labels, independent 5h/7d native SVG sparklines (with persistent visibility toggle, hover readout, and click-to-zoom), server-side 7-day flat-segment downsampling, and linear-regression ETA runway forecast.

## Verification

```bash
(cd web && npm test && npm run build)
RUSTFLAGS=-Dwarnings cargo test --workspace
cargo fmt --all -- --check
# Optional Chrome checks (local Chrome; E2E screenshots in target/dashboard-charts/):
(cd web && node --test tests/browser/dashboard-cycles.mjs)
RUSTFLAGS=-Dwarnings cargo test -p server --test charts_browser -- --ignored
```

## Open Real-World Verifications

1. Confirm across family members whether `agy usage --json` reflects a single shared quota pool.
2. Validate Windows WAL copy under live writes, `agy-gui` dual JSONL/SQLite output, and Windows silent auto-update `.old` swap on a real Windows machine.

## Optional Backlog

- Low-quota / stale-probe notifications (Webhook / Telegram).
