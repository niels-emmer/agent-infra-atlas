//! MCP server implementation for atlas (rmcp `ServerHandler` + tool dispatch).

use crate::probe::{self, ProbePolicy};
use crate::store::{RegisterInput, Store};
use agent_infra_kit::args::{self, Args};
use agent_infra_kit::mcp::{err_json, ok_json, schema, tool};
use rmcp::model::*;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler};
use serde_json::{json, Value};
use std::sync::Arc;

pub const HELP: &str = r#"# atlas — LAN service catalogue + health oracle

What exists on the home LAN, where it is, how to call it, and whether it is up.

## Tools
- `list_services(kind?, tag?, source?, enabled_only?)` — filter the catalogue.
  Kinds: `service`, `mcp`, `integration`, `container`, `web`; sources: `manual`, `docker`, `npm`.
- `get_service(service)` — one entry by name or id, with its latest health.
- `check_health(service?, url?)` — probe now (HTTP GET, 3 s). With `service`, uses its
  `health_url` and records the result (emits a change on up/down transitions).
- `what_changed(since?, limit?)` — change log, newest first; `since` = epoch seconds.
- `resolve_domain(domain)` — nginx-proxy-manager forward target(s) for a domain.
- `register_service(name, kind?, url?, host?, port?, description?, repo_url?, tags?,
  auth_note?, health_url?, enabled?)` — add/update a manual entry (manual wins over
  discovery with the same name). `auth_note` is informational — never put secrets in it.
- `help` — this guide.

## Notes
- Docker containers (running) and nginx-proxy-manager hosts are discovered automatically
  every ~60 s (`source: docker|npm`). Manual entries have `source: manual`.
- `health_url` must be `http://…` (plain HTTP); link-local/metadata IPs are refused.
- `GET /healthz` (open) · `POST /mcp` · `GET /openapi.json` · REST `/v1/services`.
"#;

#[derive(Clone)]
pub struct AtlasServer {
    pub store: Arc<Store>,
    pub policy: Arc<ProbePolicy>,
}

impl AtlasServer {
    pub fn new(store: Arc<Store>, policy: Arc<ProbePolicy>) -> Self {
        Self { store, policy }
    }

    pub fn tool_defs() -> Vec<Tool> {
        vec![
            tool(
                "help",
                "Return the onboarding and usage guide for atlas.",
                schema(json!({}), &[]),
            ),
            tool(
                "list_services",
                "List the service catalogue with optional filters. Kinds: service, mcp, integration, container, web; sources: manual, docker, npm.",
                schema(
                    json!({
                        "kind": {"type": "string", "enum": ["service", "mcp", "integration", "container", "web"]},
                        "tag": {"type": "string"},
                        "source": {"type": "string", "enum": ["manual", "docker", "npm"]},
                        "enabled_only": {"type": "boolean", "description": "Default true"}
                    }),
                    &[],
                ),
            ),
            tool(
                "get_service",
                "Get one service by name or numeric id, including its latest health check.",
                schema(json!({"service": {"type": "string"}}), &["service"]),
            ),
            tool(
                "check_health",
                "Probe an HTTP health URL now (3 s). With `service`, uses its health_url and records the result (emits a change if up/down flips).",
                schema(json!({"service": {"type": "string"}, "url": {"type": "string"}}), &[]),
            ),
            tool(
                "what_changed",
                "Recent change log entries (newest first): service added/updated/removed, health up/down, npm host added/removed. `since` is epoch seconds.",
                schema(
                    json!({
                        "since": {"type": "integer", "description": "Epoch seconds (optional)"},
                        "limit": {"type": "integer", "description": "Default 100 (cap 500)"}
                    }),
                    &[],
                ),
            ),
            tool(
                "resolve_domain",
                "Resolve a domain through the nginx-proxy-manager mirror: forward host/port and enabled flag.",
                schema(json!({"domain": {"type": "string"}}), &["domain"]),
            ),
            tool(
                "register_service",
                "Register or update a manual service entry (manual entries win over discovery with the same name).",
                schema(
                    json!({
                        "name": {"type": "string", "description": "1-100 chars, letters/digits/_.-"},
                        "kind": {"type": "string", "enum": ["service", "mcp", "integration", "container", "web"], "description": "Default service"},
                        "url": {"type": "string", "description": "http:// or https:// URL"},
                        "host": {"type": "string"},
                        "port": {"type": "integer", "description": "1-65535"},
                        "description": {"type": "string", "description": "<=500 chars"},
                        "repo_url": {"type": "string"},
                        "tags": {"type": "array", "items": {"type": "string"}},
                        "auth_note": {"type": "string", "description": "Informational only, <=300 chars; never a secret"},
                        "health_url": {"type": "string", "description": "http:// URL to probe"},
                        "enabled": {"type": "boolean"}
                    }),
                    &["name"],
                ),
            ),
        ]
    }

    fn arg_err(e: String) -> anyhow::Error {
        anyhow::anyhow!(e)
    }

    pub async fn dispatch(&self, name: &str, args: &Args) -> CallToolResult {
        match self.dispatch_inner(name, args).await {
            Ok(value) => ok_json(value),
            Err(err) => err_json(err.to_string()),
        }
    }

    async fn dispatch_inner(&self, name: &str, args: &Args) -> anyhow::Result<Value> {
        match name {
            "help" => Ok(json!({"help": HELP})),
            "list_services" => {
                let kind = args::opt_str(args, "kind").map_err(Self::arg_err)?;
                let tag = args::opt_str(args, "tag").map_err(Self::arg_err)?;
                let source = args::opt_str(args, "source").map_err(Self::arg_err)?;
                let enabled_only = args::opt_bool(args, "enabled_only")
                    .map_err(Self::arg_err)?
                    .unwrap_or(true);
                self.store.list(
                    kind.as_deref(),
                    tag.as_deref(),
                    source.as_deref(),
                    enabled_only,
                )
            }
            "get_service" => {
                let service = args::require_str(args, "service").map_err(Self::arg_err)?;
                match self.store.get(&service)? {
                    Some(v) => Ok(v),
                    None => Err(anyhow::anyhow!("service not found: {service}")),
                }
            }
            "check_health" => {
                let service = args::opt_str(args, "service").map_err(Self::arg_err)?;
                let url = args::opt_str(args, "url").map_err(Self::arg_err)?;
                if let Some(url) = url {
                    let result = probe::probe(&url, &self.policy);
                    return Ok(json!({
                        "service": service,
                        "url": url,
                        "ok": result.ok,
                        "status_code": result.status_code,
                        "latency_ms": result.latency_ms,
                        "error": result.error
                    }));
                }
                let Some(service) = service else {
                    return Err(anyhow::anyhow!("provide `service` or `url`"));
                };
                let Some(found) = self.store.get(&service)? else {
                    return Err(anyhow::anyhow!("service not found: {service}"));
                };
                let Some(health_url) = found.get("health_url").and_then(Value::as_str) else {
                    return Err(anyhow::anyhow!(
                        "service {service} has no health_url; register one first"
                    ));
                };
                let id = found.get("id").and_then(Value::as_i64).unwrap_or(0);
                let result = probe::probe(health_url, &self.policy);
                if id > 0 {
                    let _ = self.store.record_health(
                        id,
                        result.ok,
                        result.status_code.map(|c| c as i64),
                        Some(result.latency_ms),
                        result.error.as_deref(),
                    );
                }
                Ok(json!({
                    "service": service,
                    "url": health_url,
                    "ok": result.ok,
                    "status_code": result.status_code,
                    "latency_ms": result.latency_ms,
                    "error": result.error
                }))
            }
            "what_changed" => {
                let since = args::opt_u64(args, "since")
                    .map_err(Self::arg_err)?
                    .map(|v| v as i64);
                let limit = args::opt_u64(args, "limit").map_err(Self::arg_err)?;
                self.store.changes(since, limit)
            }
            "resolve_domain" => {
                let domain = args::require_str(args, "domain").map_err(Self::arg_err)?;
                self.store.resolve_domain(&domain)
            }
            "register_service" => {
                let input = RegisterInput {
                    name: args::require_str(args, "name").map_err(Self::arg_err)?,
                    kind: args::opt_str(args, "kind").map_err(Self::arg_err)?,
                    url: args::opt_str(args, "url").map_err(Self::arg_err)?,
                    host: args::opt_str(args, "host").map_err(Self::arg_err)?,
                    port: args::opt_u64(args, "port")
                        .map_err(Self::arg_err)?
                        .map(|v| v as i64),
                    description: args::opt_str(args, "description").map_err(Self::arg_err)?,
                    repo_url: args::opt_str(args, "repo_url").map_err(Self::arg_err)?,
                    tags: args::opt_string_list(args, "tags").map_err(Self::arg_err)?,
                    auth_note: args::opt_str(args, "auth_note").map_err(Self::arg_err)?,
                    health_url: args::opt_str(args, "health_url").map_err(Self::arg_err)?,
                    enabled: args::opt_bool(args, "enabled").map_err(Self::arg_err)?,
                };
                self.store.register(input)
            }
            other => Err(anyhow::anyhow!("unknown tool: {other}")),
        }
    }
}

impl ServerHandler for AtlasServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("atlas", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "LAN service catalogue + health oracle. Call `help` first. Use list_services/get_service/check_health/what_changed/resolve_domain/register_service.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(Self::tool_defs()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let result = self.dispatch(&request.name, &args).await;
        Ok(result.into())
    }
}
