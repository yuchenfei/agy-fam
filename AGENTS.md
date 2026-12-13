# AGENTS.md

## Repo Map

- `crates/protocol/`: Shared Server/Agent wire types, validation, `bucket_floor`.
- `crates/server/`: Axum + SQLite WAL server, Argon2id auth, dynamic USD pricing (`pricing.rs`), `/dl/*` + `binaries/VERSION` distribution (`distribution.rs`), embedded React SPA (`web/dist/`).
- `crates/agent/`: Cross-platform CLI (`init`/`sync`/`status`/`config`/`update`/`uninstall`), WAL-safe copy (`wal.rs`), source parsers (`agy`, `magpie`, `t3code`, `hermes-pilot`), quota probe (`quota.rs`), OS schedulers (`scheduler.rs`), silent self-update (`update.rs`).
- `web/`: React + TypeScript + Vite + Tailwind SPA (`npm test`, `npm run build`).

## On-Demand Context

- **Current status & open verifications**: `docs/HANDOFF.md`.
- **Local collector format specs**: `docs/sources/{agy,hermes,magpie,t3code}.md`.
- **Deployment & user CLI**: `README.md`.

## Guardrails

- **Synthetic fixtures only**: Keep real `.db` files, conversation text, personal paths, emails, and tokens out of the repo and git history.
- **WAL-safe SQLite reads**: Open live SQLite sources only through `crates/agent/src/wal.rs` and assert source non-mutation in tests.
- **Releases**: Server/Web releases bump root `Cargo.toml` and push `v*` tags (Docker only); Agent releases bump `crates/agent/Cargo.toml` and push `agent-v*` tags (5-platform binaries + `VERSION`).
- **Commits**: Stage intended paths explicitly (`git add <paths>`) and commit with `gac -os -y`.

## Verification

```bash
(cd web && npm test && npm run build)
RUSTFLAGS=-Dwarnings cargo test --workspace
cargo fmt --all -- --check
```
