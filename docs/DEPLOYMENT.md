# Deployment — server

Target: `server` (`ssh server`, 192.0.2.10, user `deploy`, amd64).
Compose dir: `/home/deploy/docker/agent-infra-atlas/`.
URL: `http://192.0.2.10:8790` — LAN only, never behind nginx-proxy-manager.

Placeholders: `server` = host alias, `deploy` = deploy user, `192.0.2.10` = host LAN IP.

## Build

Verified **2026-12-26**: the host reaches `docker.io`, `crates.io` and GitHub, so the image is built natively on the host:

```sh
rsync -a --delete --include '.env.example' --exclude '.env' --exclude '.env.*' \
  --exclude '.git' --exclude 'target' ./ server:/home/deploy/docker/agent-infra-atlas/
ssh server 'cd /home/deploy/docker/agent-infra-atlas && docker build -t agent-infra-atlas:latest . && docker compose up -d --no-build'
```

Fallback if registry access is lost: build `linux/amd64` on the Mac (`docker buildx build --platform linux/amd64 -t agent-infra-atlas:latest --load .`), `docker save | gzip`, rsync, `docker load`.

## What runs

- `agent-infra-atlas` — the service. Port `192.0.2.10:${PORT:-8790}:8790` (LAN IP only).
  Volume `agent-infra-atlas-data:/data`. Read-only mount `/home/deploy/dockerdata/nginx/npmplus:/npm:ro`.
  Hardening: uid 10001, `read_only`, tmpfs `/tmp` (64 MB), `cap_drop: ALL`, `no-new-privileges`, `mem_limit: 256m`, `pids_limit: 128`, healthcheck `atlas healthcheck`.
- `agent-infra-atlas-dockerproxy` — `ghcr.io/tecnativa/docker-socket-proxy:0.3.0`, `CONTAINERS=1`, `POST=0`, socket `:ro`, no published ports, own network (`agent-infra-atlas-net`). Not read-only: the haproxy entrypoint writes its config.
- `agent-infra-atlas-npmsnapshot` — copies the root-owned NPM SQLite DB (+ WAL/SHM) from `/home/deploy/dockerdata/nginx/nginx/npmplus` (source `:ro`) into the `agent-infra-atlas-npm-snapshot` volume (files chmod 644, atomic mv), which atlas mounts `:ro` at `/npm`.
- The dockerproxy image is already present on the host (used by sub-wave); pull if missing.

## Host `.env`

`/home/deploy/docker/agent-infra-atlas/.env` (mode 600, created once, never rsynced):

```
MCP_TOKEN=<64 hex from `openssl rand -hex 32`>
LAN_IP=192.0.2.10
PORT=8790
PUBLIC_BASE_URL=http://192.0.2.10:8790
```

## Verification checklist

```sh
ssh server 'docker ps --filter name=agent-infra-atlas --format "{{.Names}} {{.Status}} {{.Ports}}"'
ssh server 'docker inspect agent-infra-atlas --format "user={{.Config.User}} read_only={{.HostConfig.ReadonlyRootfs}} cap_drop={{.HostConfig.CapDrop}} sec={{.HostConfig.SecurityOpt}}"'
ssh server 'ss -tlnp | grep 8790'                    # 192.0.2.10:8790 only
curl -fsS http://192.0.2.10:8790/healthz
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.0.2.10:8790/mcp -H 'Content-Type: application/json' -d '{}'   # 401
```

With the token: `initialize` + `tools/list` (7 tools); `list_services` shows discovered docker+npm entries; `resolve_domain ha.example.com` resolves; `check_health` against `http://192.0.2.10:8789/healthz` returns ok; `/openapi.json` 200.

## Rollback

Record the previous image id (`docker image inspect agent-infra-atlas:latest --format '{{.Id}}'`), then
`docker tag <prev> agent-infra-atlas:latest && docker compose up -d --no-build`. Schema is additive-only.
