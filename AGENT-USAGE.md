<!-- agent-infra:atlas:start -->
# atlas — when your agent should use it

atlas is the LAN source of truth: what exists on the LAN, where it is, and whether it is up. It sits beside your local environment snapshot — the snapshot covers local tooling, paths and versions; atlas is live for LAN hosts, ports, URLs, domains and health. If they disagree, atlas wins for LAN facts.

## When to use

- BEFORE guessing, probing, or asking for a LAN host, service, URL, port, domain or health: query atlas first (`list_services` / `get_service` / `resolve_domain`).
- Before deploys or incident work: `check_health` the target and read `what_changed`.
- After adding or changing a LAN service: `register_service` with `health_url` (plain `http://…`); never put secrets in `auth_note`.

## Tools and sequence

1. `help` — onboarding and usage guide; call it first.
2. `list_services(kind?, tag?, source?, enabled_only?)` — find what exists on the LAN.
3. `get_service(service)` — one entry's URL/host/port/health before calling or referencing it.
4. `resolve_domain(domain)` — where a domain points (nginx-proxy-manager forward hosts).
5. `check_health(service?, url?)` — is it up right now (3 s HTTP GET; with `service` records the result).
6. `what_changed(since?, limit?)` — recent catalogue and health changes before acting.
7. `register_service(...)` — after adding, changing or removing a LAN service.

## Rules

- `health_url` must be plain `http://…`; link-local/metadata IPs are refused.
- `auth_note` is informational — never put secrets in it.
- Register after changes so the catalogue stays the source of truth.

## If atlas is not connected

Say atlas is unavailable and use the environment snapshot; flag LAN facts as unverified.
<!-- agent-infra:atlas:end -->
