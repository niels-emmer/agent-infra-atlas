# Architecture

```
          ┌─────────────── agent-infra-atlas (axum, MCP + REST) ───────────────┐
agent ────┤ /healthz (open) · /openapi.json · /mcp · /v1/services · /v1/changes │
          └──────────────┬───────────────────────────────┬──────────────────────┘
                         │                               │
            Store (SQLite /data/atlas.db)      background tasks (spawn_blocking)
              services · proxy_hosts             ├─ discovery::scan() every 60 s
              health · changes                   │    ├─ GET dockerproxy:2375/containers/json
                                                  │    │    (GET-only socket-proxy sidecar)
                                                  │    └─ snapshot of /npm/database.sqlite
                                                  └─ probe health_urls (3 s) every 60 s
```

- **Discovery is read-only and diffed**: `upsert_discovered` inserts new entries and updates
  discovered entries whose fields changed; it never overwrites `source='manual'` entries.
  `replace_proxy_hosts` mirrors NPM's proxy_host rows and emits `npm_host_added/removed`.
- **Health**: only services with a `health_url` are probed (background + on-demand
  `check_health`). `record_health` stores the latest row and emits `health_up`/`health_down`
  only on transitions.
- **Changes** is an append-only table; `what_changed(since)` reads it newest-first.
- **OpenAPI**: `tool_defs()` feeds both `tools/list` and `x-mcp-tools`.
- **Sidecar**: `dockerproxy` (`tecnativa/docker-socket-proxy:0.3.0`, `POST=0`) is the only
  container with the Docker socket; it shares `agent-infra-atlas-net` with atlas.
- **Config/deps**: same `agent-infra-kit` scaffold as the other suite services.
