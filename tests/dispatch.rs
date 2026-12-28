//! MCP dispatch integration tests for atlas (real SQLite, local probe server).

use agent_infra_kit::sqlite::Db;
use atlas::server::AtlasServer;
use atlas::store::Store;
use rmcp::model::CallToolResult;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

fn server() -> (AtlasServer, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("atlas.db")).expect("open db");
    let store = Arc::new(Store::new(db).expect("store"));
    let policy =
        Arc::new(atlas::probe::ProbePolicy::parse("127.0.0.0/8,192.0.2.0/24").expect("policy"));
    (AtlasServer::new(store, policy), dir)
}

fn as_args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn structured(result: CallToolResult) -> Value {
    result
        .structured_content
        .unwrap_or_else(|| json!({"error": "no structured content"}))
}

#[test]
fn tool_defs_cover_the_public_surface() {
    let names: BTreeSet<String> = AtlasServer::tool_defs()
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    let expected: BTreeSet<String> = [
        "help",
        "list_services",
        "get_service",
        "check_health",
        "what_changed",
        "resolve_domain",
        "register_service",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(names, expected);
}

#[test]
fn usage_contract_triggers_are_advertised() {
    use rmcp::ServerHandler;

    let instructions = server().0.get_info().instructions.unwrap_or_default();
    assert!(instructions.contains("source of truth"), "{instructions}");
    assert!(instructions.contains("BEFORE"), "{instructions}");
    assert!(instructions.contains("help"), "{instructions}");

    let defs = AtlasServer::tool_defs();
    let desc = |name: &str| -> String {
        defs.iter()
            .find(|t| t.name == name)
            .and_then(|t| t.description.as_deref())
            .unwrap_or("")
            .to_string()
    };
    assert!(desc("list_services").contains("Use first"));
    assert!(desc("get_service").contains("Use to look up"));
    assert!(desc("check_health").contains("BEFORE"));
    assert!(desc("what_changed").contains("before acting"));
    assert!(desc("resolve_domain").contains("BEFORE"));
    assert!(desc("register_service").contains("AFTER"));
    assert!(desc("register_service").contains("never put secrets"));

    assert!(atlas::server::HELP.contains("## When to use"));
    assert!(atlas::server::HELP.contains("BEFORE"));
}

#[tokio::test]
async fn register_list_get_health_and_changes() {
    let (server, _dir) = server();
    let help = structured(server.dispatch("help", &as_args(json!({}))).await);
    assert!(help["help"].as_str().unwrap_or("").contains("atlas"));

    let registered = structured(
        server
            .dispatch(
                "register_service",
                &as_args(json!({
                    "name": "claimd",
                    "kind": "mcp",
                    "url": "http://192.0.2.10:8789/mcp",
                    "description": "claim & lease broker",
                    "repo_url": "https://github.com/niels-emmer/agent-infra-claimd",
                    "tags": ["suite", "mcp"],
                    "health_url": "http://192.0.2.10:8789/healthz"
                })),
            )
            .await,
    );
    assert_eq!(registered["name"], "claimd");
    assert_eq!(registered["kind"], "mcp");

    let listed = structured(
        server
            .dispatch("list_services", &as_args(json!({"tag": "suite"})))
            .await,
    );
    assert_eq!(listed["count"], 1);

    let one = structured(
        server
            .dispatch("get_service", &as_args(json!({"service": "claimd"})))
            .await,
    );
    assert_eq!(one["name"], "claimd");

    // check_health with a live local probe target.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            use std::io::{Read, Write};
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let probe_url = format!("http://127.0.0.1:{port}/healthz");
    let checked = structured(
        server
            .dispatch("check_health", &as_args(json!({"url": probe_url})))
            .await,
    );
    assert_eq!(checked["ok"], true, "{checked}");

    let changed = structured(server.dispatch("what_changed", &as_args(json!({}))).await);
    assert!(changed["count"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn resolve_domain_and_errors() {
    let (server, _dir) = server();
    let resolved = structured(
        server
            .dispatch("resolve_domain", &as_args(json!({"domain": "example.com"})))
            .await,
    );
    assert_eq!(resolved["count"], 0);

    let missing = server
        .dispatch("get_service", &as_args(json!({"service": "nope"})))
        .await;
    assert_eq!(missing.is_error, Some(true));
    let no_probe = structured(server.dispatch("check_health", &as_args(json!({}))).await);
    assert!(no_probe["error"].as_str().unwrap_or("").contains("service"));
    let unknown = server.dispatch("nope", &as_args(json!({}))).await;
    assert_eq!(unknown.is_error, Some(true));
}
