//! Discovery parsing tests (docker JSON fixture, NPM sqlite fixture).

use atlas::discovery::{parse_docker_containers, parse_npm_services, read_npm_rows};
use serde_json::json;

#[test]
fn parses_running_containers_and_skips_exited() {
    let body = json!([
        {
            "Id": "abc123def456",
            "Names": ["/agent-infra-claimd"],
            "Image": "agent-infra-claimd:latest",
            "State": "running",
            "Ports": [{"IP": "192.168.101.252", "PrivatePort": 8789, "PublicPort": 8789, "Type": "tcp"}],
            "Labels": {"com.docker.compose.project": "agent-infra-claimd", "com.docker.compose.service": "claimd"}
        },
        {
            "Id": "deadbeef",
            "Names": ["/old-container"],
            "Image": "old:latest",
            "State": "exited",
            "Ports": [],
            "Labels": {}
        }
    ]);
    let items = parse_docker_containers(&body, "192.168.101.252");
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.name, "agent-infra-claimd");
    assert_eq!(item.kind, "container");
    assert_eq!(item.url.as_deref(), Some("http://192.168.101.252:8789"));
    assert_eq!(item.port, Some(8789));
    assert_eq!(item.source, "docker");
    assert!(item
        .tags
        .contains(&"compose:agent-infra-claimd".to_string()));
    assert!(item
        .description
        .as_deref()
        .unwrap()
        .contains("compose agent-infra-claimd/claimd"));
}

#[test]
fn reads_npm_sqlite_fixture_and_maps_domains() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conn = rusqlite::Connection::open(dir.path().join("database.sqlite")).expect("open");
    conn.execute_batch(
        "CREATE TABLE proxy_host (id INTEGER PRIMARY KEY, domain_names TEXT, forward_host TEXT, forward_port INTEGER, enabled INTEGER, is_deleted INTEGER);
         INSERT INTO proxy_host VALUES (1, '[\"macjuu.com\"]', 'macjuu-services', 3000, 1, 0);
         INSERT INTO proxy_host VALUES (2, '[\"old.example\"]', 'gone', 3000, 1, 1);
         INSERT INTO proxy_host VALUES (3, '[\"disabled.example\"]', 'off', 3000, 0, 0);",
    )
    .expect("seed");
    drop(conn);

    let rows = read_npm_rows(dir.path()).expect("read rows");
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .any(|r| r.domains == vec!["macjuu.com".to_string()] && r.enabled));
    assert!(rows
        .iter()
        .any(|r| r.domains == vec!["disabled.example".to_string()] && !r.enabled));

    let items = parse_npm_services(&rows);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "macjuu.com");
    assert_eq!(items[0].url.as_deref(), Some("https://macjuu.com"));
    assert_eq!(items[0].kind, "web");
    assert_eq!(items[0].source, "npm");
}

#[test]
fn missing_npm_dir_is_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    assert!(read_npm_rows(dir.path()).is_err());
}
