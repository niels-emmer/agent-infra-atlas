# atlas

LAN service catalogue + health oracle for AI agents. Answers **what exists on your LAN, where it is, how to call it, and whether it is up** — for OpenCode sessions and the NanoClaw agent team, without reading a 168 KB JSON file or probing ports by hand.

It discovers running Docker containers (through a GET-only socket proxy), nginx-proxy-manager hosts (from a read-only DB snapshot), and manual registrations (MCP servers, integrations, external services); health-probes entries with a `health_url`; and keeps a change log.

One small Rust service. MCP over Streamable HTTP (`POST /mcp`) + HTTP API. LAN-only, bearer-token protected, no UI.

Part of the [agent-infra](https://github.com/niels-emmer/agent-infra) suite.

Examples use `192.0.2.10` as a placeholder for your server's LAN address.

## Tools (MCP)

When to reach for atlas — and the rules for registering services — is in [AGENT-USAGE.md](AGENT-USAGE.md) (mirrored in the MCP `instructions`, tool descriptions and `help`).

| Tool | What it does |
| --- | --- |
| `help` | Onboarding and usage guide. |
| `list_services(kind?, tag?, source?, enabled_only?)` | Filter the catalogue (`service|mcp|integration|container|web`; source `manual|docker|npm`). |
| `get_service(service)` | One entry by name or id, with its latest health result. |
| `check_health(service?, url?)` | Probe an HTTP health URL now (3 s); with `service`, uses its `health_url` and records the result. |
| `what_changed(since?, limit?)` | Change log, newest first (`since` = epoch seconds). |
| `resolve_domain(domain)` | nginx-proxy-manager forward host/port + enabled flag for a domain. |
| `register_service(name, kind?, url?, host?, port?, description?, repo_url?, tags?, auth_note?, health_url?, enabled?)` | Add/update a manual entry (manual wins over discovery with the same name). |

## HTTP endpoints

| Method & path | Auth | Purpose |
| --- | --- | --- |
| `GET /healthz` | none (the only open path) | `{"status":"ok","version":"0.1.0","uptime_s":N}` |
| `POST /mcp` | Bearer | MCP Streamable HTTP (stateless, JSON-RPC 2.0) |
| `GET /openapi.json`, `GET /` | Bearer | OpenAPI 3.1 + `x-mcp-tools`; service info |
| `GET/POST /v1/services` · `GET/DELETE /v1/services/{id}` · `GET /v1/changes` · `GET /v1/health` · `GET /v1/domains/{domain}` | Bearer | REST API for scripts/CLI |

Full contract: [API.md](API.md).

## Stack

Rust 1.91 · axum 0.8 · rmcp 3.17 · rusqlite (bundled SQLite, WAL) · shared [`agent-infra-kit`](https://github.com/niels-emmer/agent-infra/tree/main/kit). Compose runs the service plus a `tecnativa/docker-socket-proxy` sidecar (GET-only) and a read-only mount of the nginx-proxy-manager data dir.

## Quick start (local)

```sh
cp .env.example .env           # set MCP_TOKEN=$(openssl rand -hex 32)
set -a; . ./.env; set +a
DOCKER_PROXY_URL= NPM_DATA_DIR= cargo run -- serve   # http://127.0.0.1:8790
curl -fsS http://127.0.0.1:8790/healthz
```

Fails closed without `MCP_TOKEN` / `MCP_TOKEN_FILE` (≥ 16 chars).

## Configuration

| Variable | Default | Notes |
| --- | --- | --- |
| `MCP_TOKEN` / `MCP_TOKEN_FILE` | — (required) | Bearer token; `MCP_TOKEN_FILE` wins; fail-closed. |
| `LAN_IP` | `192.0.2.10` | Host LAN address the compose port binding publishes on; override in `.env`. |
| `PORT` | `8790` | Container listen port; compose maps `${PORT:-8790}` on `LAN_IP`. |
| `BIND_HOST` | `0.0.0.0` | Keep `0.0.0.0` in the container; LAN-only is enforced by compose `ports:`. |
| `PUBLIC_BASE_URL` | `http://192.0.2.10:8790` | Advertised in `/openapi.json`. |
| `DB_PATH` | `/data/atlas.db` | SQLite path (volume `agent-infra-atlas-data`). |
| `DOCKER_PROXY_URL` | `http://dockerproxy:2375` | Restricted docker socket proxy; empty disables docker discovery. |
| `NPM_DATA_DIR` | `/npm` | Read-only nginx-proxy-manager data dir; empty disables NPM discovery. |
| `LAN_HOST` | `192.0.2.10` | Host used in URLs built for discovered containers. |
| `SCAN_INTERVAL_SECONDS` / `HEALTH_INTERVAL_SECONDS` | `60` / `60` | Background task intervals (min 5). |
| `ALLOWED_PROBE_CIDRS` | `192.168.0.0/16` | Probe destination allowlist (IPv4 CIDRs; RFC1918 default — narrow it to your LAN). Resolved IPs must match; link-local/metadata always denied; bare IPv6 denied; IPv4-mapped IPv6 unwrapped. |

## Install into your agent

See [INSTALL.md](INSTALL.md). Or:

```json
{
  "mcp": { "servers": { "atlas": {
    "type": "remote",
    "url": "http://192.0.2.10:8790/mcp",
    "headers": { "Authorization": "Bearer {env:ATLAS_MCP_TOKEN}" },
    "disabled": false
  } } }
}
```

## CLI

```sh
atlas serve | healthcheck | version
atlas list [--kind …] [--tag …] [--source …]
atlas get <service>
atlas changes [--since <epoch>] [--limit N]
atlas resolve <domain>
atlas import <services.json>     # JSON array of register_service payloads
```

## Testing

`cargo test` — 17 tests: store (7), discovery parsing incl. NPM SQLite fixture (3), MCP dispatch (4), probe/URL policy (3). CI: fmt, clippy `-D warnings`, tests, release build, `cargo audit` (one allowed unmaintained warning: `chrono`, transitive via `rmcp`).

## Deploy

Server LAN-only on `192.0.2.10:8790` (`docs/DEPLOYMENT.md`).

## Licence

MIT — see [LICENSE](LICENSE).
