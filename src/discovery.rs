//! Read-only discovery: docker containers (via a restricted socket-proxy) and the
//! nginx-proxy-manager SQLite snapshot.

use crate::store::{DiscoveredService, ProxyHostRow, Store};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Default)]
pub struct ScanReport {
    pub docker: Option<usize>,
    pub npm: Option<usize>,
    pub errors: Vec<String>,
}

/// Run one discovery pass. Errors are collected, never fatal.
pub fn scan(
    store: &Store,
    docker_url: Option<&str>,
    npm_dir: Option<&str>,
    lan_host: &str,
) -> ScanReport {
    let mut report = ScanReport::default();

    if let Some(url) = docker_url.filter(|u| !u.trim().is_empty()) {
        let endpoint = format!("{}/containers/json?all=1", url.trim_end_matches('/'));
        match agent_infra_kit::simple_http::request("GET", &endpoint, None, None) {
            Ok(resp) if resp.status == 200 => {
                let items = parse_docker_containers(&resp.body, lan_host);
                match store.upsert_discovered(&items) {
                    Ok((added, updated)) => report.docker = Some(added + updated),
                    Err(e) => report.errors.push(format!("docker merge: {e}")),
                }
            }
            Ok(resp) => report
                .errors
                .push(format!("docker proxy returned HTTP {}", resp.status)),
            Err(e) => report.errors.push(format!("docker proxy: {e}")),
        }
    }

    if let Some(dir) = npm_dir.filter(|d| !d.trim().is_empty()) {
        match read_npm_rows(Path::new(dir)) {
            Ok(rows) => {
                if let Err(e) = store.replace_proxy_hosts(&rows) {
                    report.errors.push(format!("npm hosts: {e}"));
                }
                let items = parse_npm_services(&rows);
                match store.upsert_discovered(&items) {
                    Ok((added, updated)) => report.npm = Some(added + updated),
                    Err(e) => report.errors.push(format!("npm merge: {e}")),
                }
            }
            Err(e) => report.errors.push(format!("npm read: {e}")),
        }
    }

    report
}

/// Map `/containers/json?all=1` output to discovered service rows (running containers only).
pub fn parse_docker_containers(body: &Value, lan_host: &str) -> Vec<DiscoveredService> {
    let mut out = Vec::new();
    let Some(arr) = body.as_array() else {
        return out;
    };
    for c in arr {
        let state = c.get("State").and_then(Value::as_str).unwrap_or("");
        if state != "running" {
            continue;
        }
        let name = c
            .get("Names")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .map(|s| s.trim_start_matches('/').to_string())
            .unwrap_or_else(|| {
                c.get("Id")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .chars()
                    .take(12)
                    .collect()
            });
        let image = c.get("Image").and_then(Value::as_str).unwrap_or("");
        let labels = c.get("Labels").and_then(Value::as_object);
        let label = |key: &str| -> Option<String> {
            labels
                .and_then(|m| m.get(key))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let project = label("com.docker.compose.project");
        let service = label("com.docker.compose.service");

        let mut public_port: Option<i64> = None;
        if let Some(ports) = c.get("Ports").and_then(Value::as_array) {
            for p in ports {
                let Some(pub_port) = p.get("PublicPort").and_then(Value::as_i64) else {
                    continue;
                };
                let ip = p.get("IP").and_then(Value::as_str).unwrap_or("");
                if ip == "0.0.0.0" || ip == "::" || ip == "192.168.101.252" || ip == lan_host {
                    public_port = Some(pub_port);
                    break;
                }
            }
        }

        let url = public_port.map(|p| format!("http://{lan_host}:{p}"));
        let description = match (&project, &service) {
            (Some(pr), Some(sv)) => {
                format!("docker container {name} — compose {pr}/{sv} (image {image})")
            }
            _ => format!("docker container {name} (image {image})"),
        };
        let mut tags = vec!["docker".to_string()];
        if let Some(pr) = &project {
            tags.push(format!("compose:{pr}"));
        }

        out.push(DiscoveredService {
            name,
            kind: "container".to_string(),
            url,
            host: Some("homeserver".to_string()),
            port: public_port,
            description: Some(description),
            repo_url: label("agent-infra.repo"),
            tags,
            health_url: label("agent-infra.health_url"),
            source: "docker".to_string(),
        });
    }
    out
}

/// Read proxy_host rows from a snapshot of the nginx-proxy-manager SQLite DB.
///
/// Copies the DB + WAL/SHM into a temp dir (the source mount is read-only) and reads
/// the copy, so the live NPM database is never touched.
pub fn read_npm_rows(dir: &Path) -> Result<Vec<ProxyHostRow>> {
    let src_db = dir.join("database.sqlite");
    if !src_db.exists() {
        return Err(anyhow!(
            "nginx-proxy-manager database not found at {}",
            src_db.display()
        ));
    }
    let tmp = std::env::temp_dir().join(format!("atlas-npm-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp)?;
    for file in [
        "database.sqlite",
        "database.sqlite-wal",
        "database.sqlite-shm",
    ] {
        let src = dir.join(file);
        if src.exists() {
            let _ = std::fs::copy(&src, tmp.join(file));
        }
    }
    let result = (|| -> Result<Vec<ProxyHostRow>> {
        let conn = rusqlite::Connection::open(tmp.join("database.sqlite"))?;
        let mut stmt = conn.prepare(
            "SELECT id, domain_names, forward_host, forward_port, enabled
             FROM proxy_host WHERE is_deleted = 0 ORDER BY id",
        )?;
        let iter = stmt.query_map([], |row| {
            let domains_json: String = row.get(1)?;
            let domains: Vec<String> = serde_json::from_str(&domains_json).unwrap_or_default();
            Ok(ProxyHostRow {
                id: row.get(0)?,
                domains,
                forward_host: row.get(2)?,
                forward_port: row.get(3)?,
                enabled: row.get::<_, i64>(4)? != 0,
            })
        })?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row?);
        }
        Ok(rows)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Map enabled proxy hosts to discovered web service rows (one per domain).
pub fn parse_npm_services(rows: &[ProxyHostRow]) -> Vec<DiscoveredService> {
    let mut out = Vec::new();
    for row in rows {
        if !row.enabled {
            continue;
        }
        for domain in &row.domains {
            out.push(DiscoveredService {
                name: domain.clone(),
                kind: "web".to_string(),
                url: Some(format!("https://{domain}")),
                host: Some("homeserver".to_string()),
                port: Some(row.forward_port),
                description: Some(format!(
                    "nginx-proxy-manager host {domain} -> {}:{}",
                    row.forward_host, row.forward_port
                )),
                repo_url: None,
                tags: vec!["web".to_string(), "npm".to_string()],
                health_url: None,
                source: "npm".to_string(),
            });
        }
    }
    out
}
