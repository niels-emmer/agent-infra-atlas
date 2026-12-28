# Decision log — atlas

## 2026-12-26 — initial design

- **Sources:** running Docker containers (via GET-only `tecnativa/docker-socket-proxy` sidecar), nginx-proxy-manager proxy hosts (via read-only mount + temp snapshot of DB/WAL), manual registrations. Rejected: direct Docker socket mount in atlas (root-equivalent) — the sidecar limits to GET containers/networks/images.
- **Manual wins:** `upsert_discovered` never overwrites `source='manual'` entries by name; discovery owns `docker`/`npm` entries. This lets agents register richer metadata (health_url, repo, tags) without discovery clobbering it.
- **Kinds:** `service|mcp|integration|container|web`; sources `manual|docker|npm`.
- **Health:** only entries with a `health_url` are probed. Probes are plain `http://`, 3 s timeout; link-local/metadata/degenerate IPs refused. `ok = status < 400`. Background interval 60 s (min 5).
- **Changes:** append-only table; registration, discovery add/change, NPM host add/remove, and health transitions emit rows. `what_changed(since_epoch)`.
- **NPM snapshot:** copy `database.sqlite` + `-wal` + `-shm` to a temp dir per scan so the read-only mount is never written and WAL contents are honoured. Delete temp after.
- **Domain resolution:** mirror `proxy_host` rows in `proxy_hosts`; `resolve_domain` matches domains case-insensitively.
- **No scan/health cadence on startup:** tasks tick immediately then at interval.
- **Tool surface:** `help`, `list_services`, `get_service`, `check_health`, `what_changed`, `resolve_domain`, `register_service` (7).
- **REST:** mirror under `/v1/services`, `/v1/changes`, `/v1/health`, `/v1/domains/{domain}`; CLI `list|get|changes|resolve|import`.
- **Kit:** `agent-infra-kit` `kit-v0.1.2`; container: rust 1.91 → debian-bookworm-slim, uid 10001, read-only rootfs, cap_drop ALL, LAN-only bind.
- **Sidecar:** dockerproxy = ghcr.io/tecnativa/docker-socket-proxy:0.3.0 with only CONTAINERS=1, POST=0, socket `:ro`, no ports, own bridge; cannot be read_only (its haproxy entrypoint writes /usr/local/etc/haproxy).

## 2026-12-26 — security audit (first pass) + fixes

First @security-auditor pass: **FAILED** (0 critical, 2 HIGH, 1 MEDIUM). Fixes before publish:
- **B1 SSRF guard bypass**: replaced literal-IP check with `ProbePolicy` — resolve host, filter `to_socket_addrs` results through the IPv4-CIDR allowlist `ALLOWED_PROBE_CIDRS` (default `192.168.0.0/16`), always deny link-local/metadata/broadcast/unspecified/multicast, unwrap IPv4-mapped IPv6, deny bare IPv6, connect to the vetted SocketAddr (no re-resolution). Loopback no longer implicitly allowed (tests pass an explicit 127.0.0.0/8 policy).
- **B2 health_url validation**: store now requires `http://` only for health_url (matching the probe), rejects whitespace/control chars in URLs and validates `host`.
- **B3 publish hygiene**: LAN IP kept deliberately (the install prompt targets the owner's LAN; not a secret); host paths/username remain in runbook (accepted).
Advisories applied: dockerproxy narrowed to CONTAINERS=1 only (was CONTAINERS/NETWORKS/IMAGES). NPM data dir is root-owned 770 and not readable by uid 10001, so an `npmsnapshot` sidecar copies DB+WAL+SHM (read-only source mount) into a shared volume readable by atlas; the direct read-only mount of the root-owned dir was replaced.
Second pass (2026-12-26): **PASSED** — B1 and B2 verified closed (resolve-then-check allowlist, connect pinned to vetted SocketAddr, http-only health_url, control-char rejection). Applied remaining advisories: probe response read capped at 64 KiB; doc drift fixed (CONTAINERS=1, NPM snapshot trust boundary); dockerproxy hardening (cap_drop/no-new-privileges) left off because haproxy's entrypoint failed under read-only and the working sub-wave sidecar is likewise unhardened — recorded as AR-7.

## 2026-12-27 — defaults and docs generalized for public consumption

- **Decision:** `ALLOWED_PROBE_CIDRS` defaults to the generic RFC1918 range `192.168.0.0/16`; discovery matches only `0.0.0.0`, `::` and the configured `LAN_HOST` instead of any hardcoded address; docs use RFC 5737 `192.0.2.10` as an example.
- **Why:** the published docs, code defaults and history carried a specific LAN address and internal identifiers.

## 2026-12-28 — agent usage contract (three layers)

- **Decision:** the "when to use atlas" contract lives in three layers: (1) MCP server `instructions` + tool descriptions + `help` — universal, travels with the connection to any MCP client; (2) `AGENT-USAGE.md` (delimited `agent-infra:atlas:start`/`end` block) + the `INSTALL.md` prompt — install-time always-on instructions for hosts that load global instruction files; (3) no cross-service coupling — each service ships its own contract, the suite-level combined doc lives in `agent-infra`.
- **Why:** layer 1 reaches every client without setup; layer 2 makes the rules always-on for agents that only read their global instructions; keeping services decoupled means a service can be installed or removed alone.
- **Invariant:** the three layers keep the same when-to-use triggers; change them together.
