# Install atlas into your agent

## Ask your agent

Copy this prompt:

```
Install the agent-infra atlas MCP server for me.

Read these first:
- https://raw.githubusercontent.com/niels-emmer/agent-infra-atlas/main/INSTALL.md
- https://raw.githubusercontent.com/niels-emmer/agent-infra-atlas/main/API.md

Server: http://192.168.101.252:8790/mcp  (MCP Streamable HTTP)
Auth:   Authorization: Bearer $ATLAS_MCP_TOKEN   (token in ~/.config/opencode/agent-infra.env)

Add it to my OpenCode MCP config as mcp.servers.atlas (type remote), then verify
with initialize + tools/list and call the `help` tool. Tell me what it can do.
```

## Manual steps

1. On the Mac, ensure `ATLAS_MCP_TOKEN=<host MCP_TOKEN>` is in `~/.config/opencode/agent-infra.env` (mode 600; sourced from `~/.zshenv`).
2. Add to `~/.config/opencode/opencode.json` under `mcp.servers`:

   ```json
   "atlas": {
     "type": "remote",
     "url": "http://192.168.101.252:8790/mcp",
     "headers": { "Authorization": "Bearer {env:ATLAS_MCP_TOKEN}" },
     "disabled": false
   }
   ```

3. Restart the OpenCode service from a fresh shell when convenient (`opencode service restart`).
4. Verify:

   ```sh
   curl -fsS http://192.168.101.252:8790/healthz
   curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.168.101.252:8790/mcp -H 'Content-Type: application/json' -d '{}'   # 401
   ```

   Then `initialize` + `tools/list` with the bearer token lists 7 tools.

5. Ask your agent to call `help`, then `list_services`, `what_changed`, and `resolve_domain`.

## Notes for agents

- Only `GET /healthz` is unauthenticated.
- Docker containers (source `docker`) and nginx-proxy-manager hosts (source `npm`) are discovered automatically; manual entries are `source: manual`.
- Tool list: `help`, `list_services`, `get_service`, `check_health`, `what_changed`, `resolve_domain`, `register_service`.
- `auth_note` is informational — never put a secret in it.
