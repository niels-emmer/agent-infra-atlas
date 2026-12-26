# Threat model — atlas

Scope: a LAN-only, bearer-token-protected service catalogue. Reads Docker metadata via a restricted socket proxy, reads an NPM DB snapshot, probes registered HTTP health URLs.

## Assets
- The bearer token (full catalogue control: register/delete entries, trigger probes).
- Docker metadata (container names/images/ports), NPM host config (domains/forward targets) — infrastructure detail.
- Availability (scans + probes).

## Trust boundaries
- Internet ↔ LAN: not exposed; compose binds `192.168.101.252:8790` only, no NPM.
- LAN ↔ atlas: bearer on every path except `/healthz`.
- atlas ↔ Docker daemon: only through `dockerproxy` (GET-only `POST=0`, limited APIs), on a private bridge network; atlas has no socket.
- atlas ↔ NPM DB: an `npmsnapshot` sidecar (root, source mount `:ro`) copies DB+WAL+SHM into a shared volume readable by uid 10001; atlas mounts that snapshot `:ro` and copies to a temp dir per scan. The NPM dir is never written; the snapshot volume holds a readable copy of the NPM DB (same trust domain as atlas).
- atlas ↔ probe targets: outbound HTTP GET only (`http://`), 3 s timeout.

## STRIDE

| Threat | Vector | Mitigation |
| --- | --- | --- |
| Spoofing | Stolen bearer token | 256-bit random token, never logged, constant-time compare; 0600 env files. |
| Tampering | Registering/deleting entries | Authenticated `/mcp` + `/v1/*`; manual entries cannot be overwritten by discovery. |
| Repudiation | Who changed what | `changes` log records registrations, discovery diffs, health transitions; no per-agent identity (single token) — AR-1. |
| Information disclosure | Catalogue leaks internal topology | Acceptable: catalogue is the point; token-gated. `auth_note` must never hold secrets. |
| DoS | Flood of registrations / slow probes | 1 MiB body cap; 3 s probe timeout; probes selected only for entries with `health_url`; container mem/pids/cpu limits. No rate limit — AR-2. |
| SSRF | `health_url` / `check_health(url)` pointing at metadata or arbitrary hosts | `http://` only; resolve first, then every resolved IP must be inside `ALLOWED_PROBE_CIDRS` (default `192.168.101.0/24`); link-local/metadata/broadcast/unspecified always denied; bare IPv6 denied; IPv4-mapped IPv6 unwrapped to IPv4 and checked; connect pinned to the vetted SocketAddr (no second DNS resolution). |
| Elevation | Container escape via docker socket | Socket only in `dockerproxy` (POST=0, socket `:ro`, own container/network); atlas non-root read-only cap_drop ALL. |

## Accepted risks

- **AR-1** — single shared bearer token; no per-agent identity/audit attribution.
- **AR-2** — no rate limiting; LAN-only + token. A token holder can call `check_health` repeatedly.
- **AR-3** — any token holder can ask `check_health(url)` to probe any address inside `ALLOWED_PROBE_CIDRS` (the LAN) and read back ok/status/latency: a LAN port-scan oracle for trusted agents. Mitigated by the CIDR allowlist (default only the home LAN) and bearer auth; no rate limit (AR-2).
- **AR-6** — probe results record the error string in `changes.summary`; probe errors include hostnames/ports (already visible in the catalogue). Low.
- **AR-7** — the `agent-infra-atlas-dockerproxy` sidecar runs without read_only/cap_drop/no-new-privileges (haproxy entrypoint writes its config; the working sub-wave proxy is likewise unhardened). It holds only a read-only docker socket, exposes CONTAINERS read API, publishes no ports and shares only `agent-infra-atlas-net`.
- **AR-8** — the `agent-infra-atlas-npm-snapshot` volume holds a world-readable copy of the NPM DB; readable by uid 10001 (atlas).
- **AR-9** — probe response reads are capped at 64 KiB and the call at 3 s.
- **AR-4** — Docker/NPM metadata is exposed to any token holder (by design of a catalogue).
- **AR-5** — `dockerproxy` trusts the whole `agent-infra-atlas-net`; only atlas is on it.

## Residual
No auth beyond one token; no per-entry ownership. Registry data lives in a named volume (no automatic backup; rebuildable from discovery).
