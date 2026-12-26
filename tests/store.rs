//! Catalogue store tests against a real SQLite database.

use agent_infra_kit::sqlite::Db;
use atlas::store::{DiscoveredService, ProxyHostRow, RegisterInput, Store};
use serde_json::json;

fn new_store() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("atlas.db")).expect("open db");
    (Store::new(db).expect("store"), dir)
}

fn register(store: &Store, name: &str, kind: &str, tags: Vec<&str>) -> serde_json::Value {
    store
        .register(RegisterInput {
            name: name.to_string(),
            kind: Some(kind.to_string()),
            url: Some(format!("http://192.168.101.252:1/{name}")),
            description: Some(format!("{name} service")),
            tags: Some(tags.into_iter().map(str::to_string).collect()),
            ..Default::default()
        })
        .expect("register")
}

#[test]
fn register_list_get_delete() {
    let (store, _dir) = new_store();
    let svc = register(&store, "claimd", "mcp", vec!["suite", "agent"]);
    assert_eq!(svc["name"], "claimd");
    assert_eq!(svc["source"], "manual");
    assert_eq!(svc["tags"], json!(["suite", "agent"]));

    let all = store.list(None, None, None, true).unwrap();
    assert_eq!(all["count"], 1);

    let mcp = store.list(Some("mcp"), None, None, true).unwrap();
    assert_eq!(mcp["count"], 1);
    let tagged = store.list(None, Some("suite"), None, true).unwrap();
    assert_eq!(tagged["count"], 1);
    let wrong_tag = store.list(None, Some("nope"), None, true).unwrap();
    assert_eq!(wrong_tag["count"], 0);

    let one = store.get("claimd").unwrap().unwrap();
    assert_eq!(one["id"], svc["id"]);
    let by_id = store.get(&svc["id"].to_string()).unwrap().unwrap();
    assert_eq!(by_id["name"], "claimd");

    let deleted = store.unregister("claimd").unwrap();
    assert_eq!(deleted["deleted"], true);
    assert!(store.get("claimd").unwrap().is_none());
    let changes = store.changes(None, None).unwrap();
    let kinds: Vec<String> = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap().to_string())
        .collect();
    assert!(kinds.contains(&"service_removed".to_string()));
}

#[test]
fn rejects_invalid_registration() {
    let (store, _dir) = new_store();
    let bad = |input: RegisterInput| store.register(input).is_err();
    assert!(bad(RegisterInput {
        name: "".into(),
        ..Default::default()
    }));
    assert!(bad(RegisterInput {
        name: "has space".into(),
        ..Default::default()
    }));
    assert!(bad(RegisterInput {
        name: "ok".into(),
        kind: Some("weird".into()),
        ..Default::default()
    }));
    assert!(bad(RegisterInput {
        name: "ok".into(),
        url: Some("ftp://x".into()),
        ..Default::default()
    }));
    assert!(bad(RegisterInput {
        name: "ok".into(),
        port: Some(70000),
        ..Default::default()
    }));
    assert!(bad(RegisterInput {
        name: "ok".into(),
        tags: Some(vec!["x".repeat(40)]),
        ..Default::default()
    }));
}

#[test]
fn manual_entry_wins_over_discovery() {
    let (store, _dir) = new_store();
    register(&store, "claimd", "mcp", vec!["suite"]);
    let items = vec![DiscoveredService {
        name: "claimd".to_string(),
        kind: "container".to_string(),
        url: Some("http://192.168.101.252:8789".to_string()),
        host: Some("homeserver".to_string()),
        port: Some(8789),
        description: Some("docker container claimd".to_string()),
        repo_url: None,
        tags: vec!["docker".to_string()],
        health_url: None,
        source: "docker".to_string(),
    }];
    let (added, updated) = store.upsert_discovered(&items).unwrap();
    assert_eq!((added, updated), (0, 0));
    let svc = store.get("claimd").unwrap().unwrap();
    assert_eq!(svc["source"], "manual");
    assert_eq!(svc["kind"], "mcp");
}

#[test]
fn discovery_upsert_and_changes() {
    let (store, _dir) = new_store();
    let item = |description: &str, port: i64| DiscoveredService {
        name: "macjuu-services".to_string(),
        kind: "container".to_string(),
        url: Some(format!("http://192.168.101.252:{port}")),
        host: Some("homeserver".to_string()),
        port: Some(port),
        description: Some(description.to_string()),
        repo_url: None,
        tags: vec!["docker".to_string(), "compose:macjuu-dot-com".to_string()],
        health_url: None,
        source: "docker".to_string(),
    };
    let (added, updated) = store.upsert_discovered(&[item("desc A", 3000)]).unwrap();
    assert_eq!((added, updated), (1, 0));
    let (added, updated) = store.upsert_discovered(&[item("desc B", 3000)]).unwrap();
    assert_eq!((added, updated), (0, 1));
    let svc = store.get("macjuu-services").unwrap().unwrap();
    assert_eq!(svc["source"], "docker");
    assert_eq!(svc["description"], "desc B");
    let changes = store.changes(None, None).unwrap();
    let kinds: Vec<String> = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap().to_string())
        .collect();
    assert!(kinds.contains(&"service_added".to_string()));
    assert!(kinds.contains(&"service_changed".to_string()));
}

#[test]
fn proxy_hosts_replace_and_resolve() {
    let (store, _dir) = new_store();
    let rows = vec![
        ProxyHostRow {
            id: 1,
            domains: vec!["macjuu.com".to_string()],
            forward_host: "macjuu-services".to_string(),
            forward_port: 3000,
            enabled: true,
        },
        ProxyHostRow {
            id: 2,
            domains: vec!["ha.macjuu.com".to_string()],
            forward_host: "192.168.101.252".to_string(),
            forward_port: 8123,
            enabled: true,
        },
    ];
    store.replace_proxy_hosts(&rows).unwrap();
    let resolved = store.resolve_domain("ha.macjuu.com").unwrap();
    assert_eq!(resolved["count"], 1);
    assert_eq!(resolved["proxy_hosts"][0]["forward_port"], 8123);
    let missing = store.resolve_domain("nope.example").unwrap();
    assert_eq!(missing["count"], 0);

    store.replace_proxy_hosts(&rows[..1]).unwrap();
    let resolved = store.resolve_domain("ha.macjuu.com").unwrap();
    assert_eq!(resolved["count"], 0);
    let changes = store.changes(None, None).unwrap();
    let summaries: Vec<String> = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["summary"].as_str().unwrap().to_string())
        .collect();
    assert!(summaries
        .iter()
        .any(|s| s.contains("host removed: ha.macjuu.com")));
}

#[test]
fn health_transition_records_changes() {
    let (store, _dir) = new_store();
    let svc = register(&store, "claimd", "mcp", vec![]);
    let id = svc["id"].as_i64().unwrap();
    store
        .record_health(id, true, Some(200), Some(3), None)
        .unwrap();
    store
        .record_health(id, true, Some(200), Some(2), None)
        .unwrap();
    store
        .record_health(id, false, None, Some(3003), Some("connect: refused"))
        .unwrap();
    store
        .record_health(id, false, None, Some(3004), Some("connect: refused"))
        .unwrap();
    store
        .record_health(id, true, Some(200), Some(2), None)
        .unwrap();

    let one = store.get("claimd").unwrap().unwrap();
    assert_eq!(one["health"]["ok"], true);
    let changes = store.changes(None, None).unwrap();
    let kinds: Vec<String> = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(kinds.iter().filter(|k| *k == "health_down").count(), 1);
    assert_eq!(kinds.iter().filter(|k| *k == "health_up").count(), 1);
}

#[test]
fn changes_since_and_limit() {
    let (store, _dir) = new_store();
    register(&store, "one", "service", vec![]);
    register(&store, "two", "service", vec![]);
    let all = store.changes(None, None).unwrap();
    assert_eq!(all["count"], 2);
    let limited = store.changes(None, Some(1)).unwrap();
    assert_eq!(limited["count"], 1);
    let future = store.changes(Some(4_000_000_000), None).unwrap();
    assert_eq!(future["count"], 0);
}
