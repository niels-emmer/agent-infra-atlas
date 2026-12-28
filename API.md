# atlas — Agent API

Machine-readable spec: `GET /openapi.json` (bearer token required; includes `x-mcp-tools`).

- **Base URL (LAN):** `http://192.0.2.10:8790`
- **MCP endpoint:** `POST http://192.0.2.10:8790/mcp` (MCP Streamable HTTP, stateless, JSON-RPC 2.0, JSON responses)
- **Auth:** `Authorization: Bearer $ATLAS_MCP_TOKEN` on every path except `GET /healthz`
- **Liveness:** `GET /healthz` → `{"status":"ok","version":"0.1.0","uptime_s":123}` (no auth)

## Connect

OpenCode (`opencode.json`, `mcp.servers`):

```json
{
  "mcp": {
    "servers": {
      "atlas": {
        "type": "remote",
        "url": "http://192.0.2.10:8790/mcp",
        "headers": { "Authorization": "Bearer {env:ATLAS_MCP_TOKEN}" },
        "disabled": false
      }
    }
  }
}
```

Token file: `~/.config/opencode/agent-infra.env` (`ATLAS_MCP_TOKEN=...`, mode 600, sourced from `~/.zshenv`).

### Raw JSON-RPC examples

The Streamable HTTP transport needs `Accept: application/json, text/event-stream`.

```sh
TOKEN="$ATLAS_MCP_TOKEN"
BASE="http://192.0.2.10:8790"
ACCEPT='Accept: application/json, text/event-stream'

curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1.0"}}}'

curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'

# register a manual MCP entry
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"register_service","arguments":{"name":"claimd","kind":"mcp","url":"http://192.0.2.10:8789/mcp","tags":["suite","mcp"],"health_url":"http://192.0.2.10:8789/healthz"}}}'
```

## Tools

When to use each tool: [AGENT-USAGE.md](AGENT-USAGE.md).

### `help`
No args → `{"help":"..."}`.

### `list_services`
`kind` (`service|mcp|integration|container|web`), `tag` (string), `source` (`manual|docker|npm`), `enabled_only` (bool, default true).
Returns `{"services":[service…], "count":N}`. A `service` is:
`{id, name, kind, url, host, port, description, repo_url, tags, auth_note, health_url, source, enabled, created_at, updated_at, health}`.
`health` is `null` or `{checked_at, ok, latency_ms, status_code, error}`.

### `get_service`
`service` = name or numeric id. Returns the service object; error `service not found`.

### `check_health`
`service` **or** `url`.
- `url`: probe `http://…` now (3 s, must be `http://`; link-local/metadata IPs refused).
- `service`: look up its `health_url`, probe, and record the result (a `health_up`/`health_down` change is emitted on transition).
Returns `{service, url, ok, status_code, latency_ms, error}`.

### `what_changed`
`since` (epoch seconds, optional), `limit` (default 100, cap 500).
Returns `{"changes":[{"id","at","kind","service","summary"}…], "count":N}`, newest first.
Kinds: `service_added`, `service_changed`, `service_registered`, `service_updated`, `service_removed`, `health_up`, `health_down`, `npm_host_added`, `npm_host_removed`.

### `resolve_domain`
`domain` (string). Returns `{"domain": "...", "proxy_hosts":[{"forward_host","forward_port","enabled"}…], "count":N}` from the nginx-proxy-manager mirror.

### `register_service`
Required `name` (1–100 chars, `[A-Za-z0-9_.-]`). Optional: `kind`, `url` (`http://`/`https://`), `host`, `port` (1–65535), `description` (≤500), `repo_url`, `tags` (array, ≤20 tags, ≤32 chars each), `auth_note` (≤300, informational — never a secret), `health_url` (`http://`), `enabled`.
Returns the service object. Manual entries win over discovery with the same name (source becomes `manual`).

## REST API (bearer)

```sh
# list
curl -fsS "$BASE/v1/services?kind=mcp&tag=suite" -H "Authorization: Bearer $TOKEN"

# register / update
curl -fsS -X POST "$BASE/v1/services" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"name":"claimd","kind":"mcp","url":"http://192.0.2.10:8789/mcp","health_url":"http://192.0.2.10:8789/healthz","tags":["suite"]}'

# get / delete
curl -fsS "$BASE/v1/services/claimd" -H "Authorization: Bearer $TOKEN"
curl -fsS -X DELETE "$BASE/v1/services/claimd" -H "Authorization: Bearer $TOKEN"

# changes / health summary / domain
curl -fsS "$BASE/v1/changes?since=1798300000&limit=50" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/health" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/domains/ha.example.com" -H "Authorization: Bearer $TOKEN"
```

## Limits / errors

- Body cap 1 MiB. Health probe timeout 3 s; `http://` only.
- Validation errors → `{"error":"…"}` (400 / `isError: true` in MCP).
- Unknown tool → `isError: true` with `{"error":"unknown tool: …"}`.
