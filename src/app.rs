//! HTTP + MCP router for atlas: /healthz, /openapi.json, /mcp and the /v1 REST API.

use crate::probe::ProbePolicy;
use crate::server::AtlasServer;
use crate::store::{RegisterInput, Store};
use agent_infra_kit::args::{self, Args};
use agent_infra_kit::http;
use agent_infra_kit::mcp::RequestAuth;
use agent_infra_kit::openapi::build_openapi;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{any, get};
use axum::{middleware, Router};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::StreamableHttpService;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;
use tower::Service;
use tower_http::limit::RequestBodyLimitLayer;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub token: Arc<String>,
    pub started: Instant,
    pub openapi: Arc<Value>,
    pub mcp: StreamableHttpService<AtlasServer, LocalSessionManager>,
}

pub fn build_state(
    store: Arc<Store>,
    token: String,
    public_base_url: &str,
    policy: Arc<ProbePolicy>,
) -> AppState {
    let server_store = store.clone();
    let server_policy = policy.clone();
    let mcp = StreamableHttpService::new(
        move || {
            Ok(AtlasServer::new(
                server_store.clone(),
                server_policy.clone(),
            ))
        },
        Arc::new(LocalSessionManager::default()),
        http::streamable_config(&[]),
    );
    let openapi = build_openapi(
        "atlas",
        VERSION,
        "LAN service catalogue + health oracle for agents. MCP (Streamable HTTP, JSON-RPC 2.0) at POST /mcp; everything except GET /healthz requires a bearer token. The x-mcp-tools extension lists the MCP tools and their JSON Schemas.",
        public_base_url,
        &AtlasServer::tool_defs(),
        api_paths(),
    );
    AppState {
        store,
        token: Arc::new(token),
        started: Instant::now(),
        openapi: Arc::new(openapi),
        mcp,
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/openapi.json", get(openapi_handler))
        .route("/", get(root))
        .route("/mcp", any(mcp_handler))
        .route("/v1/services", get(list_services).post(register_service))
        .route("/v1/services/{id}", get(get_service).delete(delete_service))
        .route("/v1/changes", get(changes_handler))
        .route("/v1/health", get(health_summary))
        .route("/v1/domains/{domain}", get(resolve_domain))
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
        .layer(middleware::from_fn(http::security_headers))
        .with_state(state)
}

fn api_paths() -> Value {
    json!({
        "/v1/services": {
            "get": {
                "summary": "List services (query: kind, tag, source, enabled_only)",
                "responses": {"200": {"description": "Service list"}, "401": {"description": "Unauthorized"}}
            },
            "post": {
                "summary": "Register or update a manual service",
                "responses": {"200": {"description": "Service"}, "400": {"description": "Invalid request"}, "401": {"description": "Unauthorized"}}
            }
        },
        "/v1/services/{id}": {
            "get": {"summary": "Get one service by id or name", "responses": {"200": {"description": "Service"}, "404": {"description": "Not found"}}},
            "delete": {"summary": "Delete a service", "responses": {"200": {"description": "Deleted"}, "404": {"description": "Not found"}}}
        },
        "/v1/changes": {
            "get": {"summary": "Change log (query: since epoch seconds, limit)", "responses": {"200": {"description": "Changes"}}}
        },
        "/v1/health": {
            "get": {"summary": "Latest health results", "responses": {"200": {"description": "Health rows"}}}
        },
        "/v1/domains/{domain}": {
            "get": {"summary": "Resolve a domain via the nginx-proxy-manager mirror", "responses": {"200": {"description": "Proxy hosts"}}}
        }
    })
}

async fn healthz(State(st): State<AppState>) -> Json<Value> {
    Json(http::health_json(VERSION, st.started.elapsed()))
}

async fn openapi_handler(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json((*st.openapi).clone()).into_response()
}

async fn root(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json(json!({
        "service": "atlas",
        "version": VERSION,
        "description": "LAN service catalogue + health oracle for agents",
        "docs": "https://github.com/niels-emmer/agent-infra-atlas/blob/main/API.md",
        "mcp": "/mcp",
        "openapi": "/openapi.json",
        "health": "/healthz"
    }))
    .into_response()
}

async fn mcp_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    mut req: axum::extract::Request,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    req.extensions_mut()
        .insert(RequestAuth("default".to_string()));
    let mut service = st.mcp.clone();
    match service.call(req).await {
        Ok(resp) => resp.into_response(),
        Err(err) => {
            tracing::error!(%err, "mcp service error");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

fn json_or_error(result: anyhow::Result<Value>) -> Response {
    match result {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(err) => {
            tracing::debug!(%err, "request error");
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": err.to_string()})),
            )
                .into_response()
        }
    }
}

fn bad_request(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response()
}

fn args_from_body(body: &Value) -> Result<Args, Response> {
    body.as_object()
        .cloned()
        .ok_or_else(|| bad_request("request body must be a JSON object"))
}

fn to_anyhow(e: String) -> anyhow::Error {
    anyhow::anyhow!(e)
}

fn register_from_args(args: &Args) -> anyhow::Result<RegisterInput> {
    Ok(RegisterInput {
        name: args::require_str(args, "name").map_err(to_anyhow)?,
        kind: args::opt_str(args, "kind").map_err(to_anyhow)?,
        url: args::opt_str(args, "url").map_err(to_anyhow)?,
        host: args::opt_str(args, "host").map_err(to_anyhow)?,
        port: args::opt_u64(args, "port")
            .map_err(to_anyhow)?
            .map(|v| v as i64),
        description: args::opt_str(args, "description").map_err(to_anyhow)?,
        repo_url: args::opt_str(args, "repo_url").map_err(to_anyhow)?,
        tags: args::opt_string_list(args, "tags").map_err(to_anyhow)?,
        auth_note: args::opt_str(args, "auth_note").map_err(to_anyhow)?,
        health_url: args::opt_str(args, "health_url").map_err(to_anyhow)?,
        enabled: args::opt_bool(args, "enabled").map_err(to_anyhow)?,
    })
}

#[derive(Deserialize)]
struct ListQuery {
    kind: Option<String>,
    tag: Option<String>,
    source: Option<String>,
    enabled_only: Option<bool>,
}

async fn list_services(
    State(st): State<AppState>,
    Query(q): Query<ListQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let enabled_only = q.enabled_only.unwrap_or(true);
    json_or_error(st.store.list(
        q.kind.as_deref(),
        q.tag.as_deref(),
        q.source.as_deref(),
        enabled_only,
    ))
}

async fn register_service(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let args = match args_from_body(&body) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    json_or_error(register_from_args(&args).and_then(|input| st.store.register(input)))
}

async fn get_service(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    match st.store.get(&id) {
        Ok(Some(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "service not found"})),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(%err, "get_service failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

async fn delete_service(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    match st.store.unregister(&id) {
        Ok(v) if v.get("deleted").and_then(Value::as_bool) == Some(true) => {
            (StatusCode::OK, Json(v)).into_response()
        }
        Ok(v) => (StatusCode::NOT_FOUND, Json(v)).into_response(),
        Err(err) => {
            tracing::error!(%err, "delete_service failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct ChangesQuery {
    since: Option<i64>,
    limit: Option<u64>,
}

async fn changes_handler(
    State(st): State<AppState>,
    Query(q): Query<ChangesQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(st.store.changes(q.since, q.limit))
}

async fn health_summary(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let listed = match st.store.list(None, None, None, false) {
        Ok(v) => v,
        Err(err) => return json_or_error(Err(err)),
    };
    let services = listed
        .get("services")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let health: Vec<Value> = services
        .into_iter()
        .filter_map(|s| {
            let h = s.get("health")?;
            if h.is_null() {
                None
            } else {
                Some(json!({"name": s.get("name").cloned().unwrap_or(Value::Null), "health": h}))
            }
        })
        .collect();
    let count = health.len();
    (
        StatusCode::OK,
        Json(json!({"health": health, "count": count})),
    )
        .into_response()
}

async fn resolve_domain(
    State(st): State<AppState>,
    Path(domain): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(st.store.resolve_domain(&domain))
}
