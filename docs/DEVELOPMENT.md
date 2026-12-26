# Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
```

Local server (discovery disabled):

```sh
cp .env.example .env
sed -i '' 's/^MCP_TOKEN=.*/MCP_TOKEN='"$(openssl rand -hex 32)"'/' .env
set -a; . ./.env; set +a
DOCKER_PROXY_URL= NPM_DATA_DIR= cargo run -- serve      # 127.0.0.1:8790
```

Tests: `tests/store.rs` (catalogue/health/changes), `tests/discovery.rs` (docker JSON fixture,
NPM SQLite fixture), `tests/dispatch.rs` (MCP dispatch + local probe server), unit tests in
`src/probe.rs`. Everything uses temp dirs / local sockets — no external network.

Add a tool in three places: `tool_defs()` (schema), `dispatch_inner()` (handler), `API.md` + `README.md`.
Keep `tool_defs()` as the only tool list so `/openapi.json` stays in sync.

Conventions: see the suite `docs/CONVENTIONS.md`. No secrets in repo or tests.
