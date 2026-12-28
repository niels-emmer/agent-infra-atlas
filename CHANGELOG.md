# Changelog

## [Unreleased]

- Agent usage contract: MCP server `instructions` and tool descriptions now state when to use
  atlas (BEFORE guessing/asking about LAN facts, before deploys/incident work, register after
  changes); `help` gains a `## When to use` section; new root `AGENT-USAGE.md` (delimited block
  for always-on install); `INSTALL.md` installs the usage rules and removes them on offboarding.

## [0.1.0] — 2026-12-26

- Initial release: service catalogue with docker (GET-only socket proxy) + nginx-proxy-manager
  discovery, manual registration, HTTP health probes, change log, domain resolution, 7 MCP
  tools, REST API, OpenAPI + `x-mcp-tools`, CLI, hardened container.
