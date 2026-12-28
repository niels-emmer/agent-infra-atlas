# atlas — working contract

LAN service catalogue + health oracle for agents: what exists, where, how to call it, is it up. **MCP over Streamable HTTP + HTTP API, LAN-only, bearer-token protected.** No UI.

Suite context: `agent-infra` (https://github.com/niels-emmer/agent-infra); shared crate `agent-infra-kit` pinned in `Cargo.toml`.

## Commands

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
cargo run -- serve          # needs MCP_TOKEN (>=16 chars); PORT default 8790
```

Local run with discovery disabled: `DOCKER_PROXY_URL= NPM_DATA_DIR= cargo run -- serve`.

## Architecture map

- `src/store.rs` — SQLite catalogue: `services`, `proxy_hosts`, `health`, `changes`; validation, register/list/get/unregister, `upsert_discovered`, `replace_proxy_hosts`, `resolve_domain`, `record_health`, `changes`.
- `src/discovery.rs` — read-only discovery: docker `/containers/json?all=1` via socket proxy (`parse_docker_containers`), NPM SQLite snapshot (`read_npm_rows`, copies DB+WAL+SHM to a temp dir), `parse_npm_services`, `scan()` orchestration.
- `src/probe.rs` — HTTP health probe (3 s timeout, `http://` only, blocks link-local/metadata/degenerate IPs); `validate_url`.
- `src/server.rs` — `AtlasServer` (rmcp `ServerHandler`), `tool_defs()`, `HELP`, `with_instructions`, async dispatch.
- `AGENT-USAGE.md` — the agent usage contract (when to call atlas, tool sequence, rules, fallback), wrapped in `agent-infra:atlas:start`/`end` markers for install-time always-on instructions.
- `src/app.rs` — axum router: `/healthz` (open), `/openapi.json`, `/`, `/mcp`, `/v1/services`, `/v1/services/{id}`, `/v1/changes`, `/v1/health`, `/v1/domains/{domain}`; security headers; 1 MiB body cap.
- `src/config.rs` — env config (see table in README).
- `src/main.rs` — CLI `serve|healthcheck|version|list|get|changes|resolve|import`; background scan + health tasks (spawn_blocking loops).
- `tests/store.rs`, `tests/discovery.rs`, `tests/dispatch.rs`, plus unit tests in `probe.rs`.

## Invariants / traps

- **Bearer on everything except `GET /healthz`** (including `/openapi.json`, `/`, `/mcp`, `/v1/*`). `MCP_TOKEN_FILE` wins; fail-closed; constant-time compare.
- **Manual entries win over discovery** (`upsert_discovered` never overwrites a `source='manual'` entry). Discovered entries: `source=docker|npm`. Kind: `service|mcp|integration|container|web`.
- **Discovery is read-only**: docker only via the GET-only `dockerproxy` sidecar (`POST=0`, socket mounted only into the proxy, never into atlas); NPM DB only via a read-only bind mount copied to a temp dir per scan. Never write NPM's DB; never mount the docker socket into atlas.
- **Probes**: `http://` only; resolve first then every resolved IP must match `ALLOWED_PROBE_CIDRS` (default `192.168.0.0/16`); link-local/metadata/broadcast/unspecified always denied; bare IPv6 denied; IPv4-mapped IPv6 unwrapped; connect is pinned to the vetted SocketAddr; 3 s timeout; `ok = 2xx/3xx`. `record_health` emits `health_up`/`health_down` only on transitions.
- **Persistence**: named volume `/data` (SQLite WAL). Changes are derived from discovery diffs + health transitions + registrations.
- `GET /healthz` → `{"status":"ok","version":"<v>","uptime_s":N}`.
- Never log tokens/Authorization/bodies. `auth_note` is informational only — never secrets.
- Scan/health intervals ≥ 5 s; blocking network calls run inside `spawn_blocking`.
- Start scripts/README/API.md must stay true; update them in the same change that alters a tool, arg or endpoint.
- **Usage contract stays in sync:** the MCP `instructions`, tool descriptions, `HELP` and `AGENT-USAGE.md` carry the same when-to-use triggers; change them together.

## Deploy (summary — full runbook in `docs/DEPLOYMENT.md`)

Server (`ssh server`, 192.0.2.10, user `deploy`) — verified 2026-12-26 it reaches docker.io/crates.io/GitHub, so the image is built natively on the host: rsync the repo (exclude `.git`, `target`, `.env`), `docker build -t agent-infra-atlas:latest .`, `docker compose up -d --no-build`. Compose runs `agent-infra-atlas` + the `agent-infra-atlas-dockerproxy` sidecar on `agent-infra-atlas-net`; NPM data mounted at `/npm:ro`. LAN-only bind `192.0.2.10:8790:8790`.

## Pointers

- API contract: `API.md` · Install prompt: `INSTALL.md` · Agent usage: `AGENT-USAGE.md` · Decisions: `docs/decision-log.md`
- Threat model: `docs/threat-models/atlas.md`
- Suite conventions: https://github.com/niels-emmer/agent-infra/blob/main/docs/CONVENTIONS.md
