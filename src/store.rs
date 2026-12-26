//! SQLite store for the service catalogue: services, proxy hosts, health, changes.

use agent_infra_kit::sqlite::Db;
use anyhow::{anyhow, bail, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

pub const KINDS: &[&str] = &["service", "mcp", "integration", "container", "web"];
pub const SOURCES: &[&str] = &["manual", "docker", "npm"];
pub const MAX_NAME_LEN: usize = 100;
pub const MAX_TEXT_LEN: usize = 500;
pub const MAX_TAGS: usize = 20;
pub const MAX_TAG_LEN: usize = 32;

pub const SCHEMA: &[&str] = &["CREATE TABLE IF NOT EXISTS services (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL DEFAULT 'service',
        url TEXT,
        host TEXT,
        port INTEGER,
        description TEXT,
        repo_url TEXT,
        tags TEXT NOT NULL DEFAULT '[]',
        auth_note TEXT,
        health_url TEXT,
        source TEXT NOT NULL DEFAULT 'manual',
        enabled INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_services_kind ON services(kind);
    CREATE TABLE IF NOT EXISTS proxy_hosts (
        id INTEGER PRIMARY KEY,
        domains TEXT NOT NULL,
        forward_host TEXT NOT NULL,
        forward_port INTEGER NOT NULL,
        enabled INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS health (
        service_id INTEGER PRIMARY KEY REFERENCES services(id) ON DELETE CASCADE,
        checked_at INTEGER NOT NULL,
        ok INTEGER NOT NULL,
        latency_ms INTEGER,
        status_code INTEGER,
        error TEXT
    );
    CREATE TABLE IF NOT EXISTS changes (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        at INTEGER NOT NULL,
        kind TEXT NOT NULL,
        service TEXT,
        summary TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_changes_at ON changes(at);"];

const SERVICE_COLUMNS: &str = "id, name, kind, url, host, port, description, repo_url, tags, auth_note, health_url, source, enabled, created_at, updated_at";

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A discovered (docker/npm) service — produced by `discovery`.
#[derive(Debug, Clone)]
pub struct DiscoveredService {
    pub name: String,
    pub kind: String,
    pub url: Option<String>,
    pub host: Option<String>,
    pub port: Option<i64>,
    pub description: Option<String>,
    pub repo_url: Option<String>,
    pub tags: Vec<String>,
    pub health_url: Option<String>,
    pub source: String,
}

/// Manual registration input (`register_service`).
#[derive(Debug, Clone, Default)]
pub struct RegisterInput {
    pub name: String,
    pub kind: Option<String>,
    pub url: Option<String>,
    pub host: Option<String>,
    pub port: Option<i64>,
    pub description: Option<String>,
    pub repo_url: Option<String>,
    pub tags: Option<Vec<String>>,
    pub auth_note: Option<String>,
    pub health_url: Option<String>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct ProxyHostRow {
    pub id: i64,
    pub domains: Vec<String>,
    pub forward_host: String,
    pub forward_port: i64,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct HealthRow {
    pub checked_at: i64,
    pub ok: bool,
    pub latency_ms: Option<i64>,
    pub status_code: Option<i64>,
    pub error: Option<String>,
}

impl HealthRow {
    fn to_json(&self) -> Value {
        json!({
            "checked_at": self.checked_at,
            "ok": self.ok,
            "latency_ms": self.latency_ms,
            "status_code": self.status_code,
            "error": self.error
        })
    }
}

#[derive(Debug, Clone)]
pub struct Service {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub url: Option<String>,
    pub host: Option<String>,
    pub port: Option<i64>,
    pub description: Option<String>,
    pub repo_url: Option<String>,
    pub tags: Vec<String>,
    pub auth_note: Option<String>,
    pub health_url: Option<String>,
    pub source: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Service {
    pub fn to_json(&self, health: Option<&HealthRow>) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "kind": self.kind,
            "url": self.url,
            "host": self.host,
            "port": self.port,
            "description": self.description,
            "repo_url": self.repo_url,
            "tags": self.tags,
            "auth_note": self.auth_note,
            "health_url": self.health_url,
            "source": self.source,
            "enabled": self.enabled,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "health": health.map(HealthRow::to_json)
        })
    }
}

fn validate_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        bail!("name must be 1-{MAX_NAME_LEN} characters");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        bail!("name may contain only ASCII letters, digits and _ - .");
    }
    Ok(())
}

fn validate_url(field: &str, value: &str, allow_https: bool) -> Result<()> {
    if value.len() > MAX_TEXT_LEN {
        bail!("{field} must be at most {MAX_TEXT_LEN} characters");
    }
    if value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("{field} must not contain whitespace or control characters");
    }
    let rest = if let Some(rest) = value.strip_prefix("http://") {
        rest
    } else if allow_https {
        match value.strip_prefix("https://") {
            Some(rest) => rest,
            None => bail!("{field} must start with http:// (or https://)"),
        }
    } else {
        bail!("{field} must start with http://");
    };
    let hostport = rest.split('/').next().unwrap_or("");
    if hostport.is_empty() || hostport.starts_with(':') {
        bail!("{field} has no host");
    }
    Ok(())
}

fn validate_host(host: &str) -> Result<()> {
    if host.is_empty() || host.len() > 200 {
        bail!("host must be 1-200 characters");
    }
    if host.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("host must not contain whitespace or control characters");
    }
    Ok(())
}

fn validate_tags(tags: &[String]) -> Result<Vec<String>> {
    if tags.len() > MAX_TAGS {
        bail!("at most {MAX_TAGS} tags");
    }
    let mut out = Vec::with_capacity(tags.len());
    for tag in tags {
        let t = tag.trim();
        if t.is_empty() || t.len() > MAX_TAG_LEN {
            bail!("each tag must be 1-{MAX_TAG_LEN} characters");
        }
        out.push(t.to_string());
    }
    Ok(out)
}

fn row_to_service(row: &rusqlite::Row<'_>) -> rusqlite::Result<Service> {
    let tags_json: String = row.get(8)?;
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    Ok(Service {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        url: row.get(3)?,
        host: row.get(4)?,
        port: row.get(5)?,
        description: row.get(6)?,
        repo_url: row.get(7)?,
        tags,
        auth_note: row.get(9)?,
        health_url: row.get(10)?,
        source: row.get(11)?,
        enabled: row.get::<_, i64>(12)? != 0,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
    })
}

fn row_to_health(row: &rusqlite::Row<'_>) -> rusqlite::Result<HealthRow> {
    Ok(HealthRow {
        checked_at: row.get(0)?,
        ok: row.get::<_, i64>(1)? != 0,
        latency_ms: row.get(2)?,
        status_code: row.get(3)?,
        error: row.get(4)?,
    })
}

#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    pub fn new(db: Db) -> Result<Self> {
        db.migrate(SCHEMA)?;
        Ok(Self { db })
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    fn record_change(
        conn: &rusqlite::Connection,
        kind: &str,
        service: Option<&str>,
        summary: &str,
    ) -> Result<()> {
        conn.execute(
            "INSERT INTO changes (at, kind, service, summary) VALUES (?1, ?2, ?3, ?4)",
            params![now_epoch(), kind, service, summary],
        )?;
        Ok(())
    }

    fn find_by_name(conn: &rusqlite::Connection, name: &str) -> Result<Option<Service>> {
        let sql = format!("SELECT {SERVICE_COLUMNS} FROM services WHERE name = ?1");
        Ok(conn
            .query_row(&sql, params![name], row_to_service)
            .optional()?)
    }

    fn find_by_id(conn: &rusqlite::Connection, id: i64) -> Result<Option<Service>> {
        let sql = format!("SELECT {SERVICE_COLUMNS} FROM services WHERE id = ?1");
        Ok(conn
            .query_row(&sql, params![id], row_to_service)
            .optional()?)
    }

    fn health_for(conn: &rusqlite::Connection, service_id: i64) -> Result<Option<HealthRow>> {
        Ok(conn
            .query_row(
                "SELECT checked_at, ok, latency_ms, status_code, error FROM health WHERE service_id = ?1",
                params![service_id],
                row_to_health,
            )
            .optional()?)
    }

    /// Register or update a manual service entry.
    pub fn register(&self, input: RegisterInput) -> Result<Value> {
        validate_name(&input.name)?;
        let kind = input.kind.unwrap_or_else(|| "service".to_string());
        if !KINDS.contains(&kind.as_str()) {
            bail!("kind must be one of: {}", KINDS.join(", "));
        }
        if let Some(url) = input.url.as_deref() {
            validate_url("url", url, true)?;
        }
        if let Some(hurl) = input.health_url.as_deref() {
            validate_url("health_url", hurl, false)?;
        }
        if let Some(host) = input.host.as_deref() {
            validate_host(host)?;
        }
        if let Some(port) = input.port {
            if !(1..=65535).contains(&port) {
                bail!("port must be 1-65535");
            }
        }
        if let Some(text) = input.description.as_deref() {
            if text.len() > MAX_TEXT_LEN {
                bail!("description must be at most {MAX_TEXT_LEN} characters");
            }
        }
        if let Some(text) = input.repo_url.as_deref() {
            if text.len() > MAX_TEXT_LEN {
                bail!("repo_url must be at most {MAX_TEXT_LEN} characters");
            }
        }
        if let Some(text) = input.auth_note.as_deref() {
            if text.len() > 300 {
                bail!("auth_note must be at most 300 characters");
            }
        }
        let tags = validate_tags(input.tags.as_deref().unwrap_or(&[]))?;
        let tags_json = serde_json::to_string(&tags)?;
        let now = now_epoch();
        let enabled = input.enabled.unwrap_or(true) as i64;

        self.db.with(|conn| {
            let existed = Self::find_by_name(conn, &input.name)?;
            conn.execute(
                "INSERT INTO services (name, kind, url, host, port, description, repo_url, tags, auth_note, health_url, source, enabled, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'manual', ?11, ?12, ?12)
                 ON CONFLICT(name) DO UPDATE SET
                   kind = excluded.kind,
                   url = excluded.url,
                   host = excluded.host,
                   port = excluded.port,
                   description = excluded.description,
                   repo_url = excluded.repo_url,
                   tags = excluded.tags,
                   auth_note = excluded.auth_note,
                   health_url = excluded.health_url,
                   source = 'manual',
                   enabled = excluded.enabled,
                   updated_at = excluded.updated_at",
                params![
                    input.name,
                    kind,
                    input.url,
                    input.host,
                    input.port,
                    input.description,
                    input.repo_url,
                    tags_json,
                    input.auth_note,
                    input.health_url,
                    enabled,
                    now
                ],
            )?;
            let kind_name = if existed.is_some() { "service_updated" } else { "service_registered" };
            let summary = format!(
                "{} {} ({}, source manual)",
                if existed.is_some() { "Updated" } else { "Registered" },
                input.name,
                kind
            );
            Self::record_change(conn, kind_name, Some(&input.name), &summary)?;
            let service = Self::find_by_name(conn, &input.name)?
                .ok_or_else(|| anyhow!("service disappeared after register"))?;
            let health = Self::health_for(conn, service.id)?;
            Ok(service.to_json(health.as_ref()))
        })
    }

    /// Fetch one service by numeric id or by name.
    pub fn get(&self, id_or_name: &str) -> Result<Option<Value>> {
        self.db.with(|conn| {
            let service = if let Ok(id) = id_or_name.parse::<i64>() {
                Self::find_by_id(conn, id)?
            } else {
                Self::find_by_name(conn, id_or_name)?
            };
            Ok(service.map(|s| {
                let health = Self::health_for(conn, s.id).ok().flatten();
                s.to_json(health.as_ref())
            }))
        })
    }

    /// List services with optional filters.
    pub fn list(
        &self,
        kind: Option<&str>,
        tag: Option<&str>,
        source: Option<&str>,
        enabled_only: bool,
    ) -> Result<Value> {
        self.db.with(|conn| {
            let sql = format!("SELECT {SERVICE_COLUMNS} FROM services ORDER BY name");
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map([], row_to_service)?;
            let mut out = Vec::new();
            for row in iter {
                let service = row?;
                if enabled_only && !service.enabled {
                    continue;
                }
                if let Some(k) = kind {
                    if service.kind != k {
                        continue;
                    }
                }
                if let Some(s) = source {
                    if service.source != s {
                        continue;
                    }
                }
                if let Some(t) = tag {
                    if !service.tags.iter().any(|x| x == t) {
                        continue;
                    }
                }
                let health = Self::health_for(conn, service.id)?;
                out.push(service.to_json(health.as_ref()));
            }
            let count = out.len();
            Ok(json!({"services": out, "count": count}))
        })
    }

    /// Delete a service (by id or name).
    pub fn unregister(&self, id_or_name: &str) -> Result<Value> {
        self.db.with(|conn| {
            let service = if let Ok(id) = id_or_name.parse::<i64>() {
                Self::find_by_id(conn, id)?
            } else {
                Self::find_by_name(conn, id_or_name)?
            };
            let Some(service) = service else {
                return Ok(json!({"deleted": false, "error": "service not found"}));
            };
            conn.execute("DELETE FROM services WHERE id = ?1", params![service.id])?;
            Self::record_change(
                conn,
                "service_removed",
                Some(&service.name),
                &format!("Removed {}", service.name),
            )?;
            Ok(json!({"deleted": true, "name": service.name, "id": service.id}))
        })
    }

    /// Replace the proxy-host mirror; records added/removed domains in `changes`.
    pub fn replace_proxy_hosts(&self, rows: &[ProxyHostRow]) -> Result<()> {
        let now = now_epoch();
        self.db.with(|conn| {
            // Previous domain set for change detection.
            let mut stmt = conn.prepare("SELECT domains FROM proxy_hosts")?;
            let old_domains: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .filter_map(|r| r.ok())
                .collect();
            drop(stmt);
            let mut old_set: Vec<String> = Vec::new();
            for d in &old_domains {
                if let Ok(v) = serde_json::from_str::<Vec<String>>(d) {
                    old_set.extend(v);
                }
            }

            conn.execute("DELETE FROM proxy_hosts", [])?;
            {
                let mut ins = conn.prepare(
                    "INSERT INTO proxy_hosts (id, domains, forward_host, forward_port, enabled, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?;
                for row in rows {
                    ins.execute(params![
                        row.id,
                        serde_json::to_string(&row.domains)?,
                        row.forward_host,
                        row.forward_port,
                        row.enabled as i64,
                        now
                    ])?;
                }
            }

            let mut new_set: Vec<String> = Vec::new();
            for row in rows {
                if row.enabled {
                    new_set.extend(row.domains.clone());
                }
            }
            for d in &new_set {
                if !old_set.iter().any(|x| x == d) {
                    Self::record_change(conn, "npm_host_added", Some(d), &format!("nginx-proxy-manager host added: {d}"))?;
                }
            }
            for d in &old_set {
                if !new_set.iter().any(|x| x == d) {
                    Self::record_change(conn, "npm_host_removed", Some(d), &format!("nginx-proxy-manager host removed: {d}"))?;
                }
            }
            Ok(())
        })
    }

    /// Resolve a domain through the nginx-proxy-manager mirror.
    pub fn resolve_domain(&self, domain: &str) -> Result<Value> {
        let needle = domain.trim().trim_end_matches('.').to_ascii_lowercase();
        self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, domains, forward_host, forward_port, enabled FROM proxy_hosts",
            )?;
            let iter = stmt.query_map([], |row| {
                let domains_json: String = row.get(1)?;
                let domains: Vec<String> = serde_json::from_str(&domains_json).unwrap_or_default();
                Ok((
                    row.get::<_, i64>(0)?,
                    domains,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)? != 0,
                ))
            })?;
            let mut hosts = Vec::new();
            for row in iter {
                let (_, domains, forward_host, forward_port, enabled) = row?;
                if domains.iter().any(|d| d.eq_ignore_ascii_case(&needle)) {
                    hosts.push(json!({
                        "forward_host": forward_host,
                        "forward_port": forward_port,
                        "enabled": enabled
                    }));
                }
            }
            Ok(json!({"domain": needle, "proxy_hosts": hosts, "count": hosts.len()}))
        })
    }

    /// Upsert discovered services (docker/npm). Manual entries are never overwritten.
    /// Returns (added, updated).
    pub fn upsert_discovered(&self, items: &[DiscoveredService]) -> Result<(usize, usize)> {
        let now = now_epoch();
        self.db.with(|conn| {
            let mut added = 0usize;
            let mut updated = 0usize;
            for item in items {
                let existing = Self::find_by_name(conn, &item.name)?;
                match existing {
                    None => {
                        let tags = validate_tags(&item.tags).unwrap_or_default();
                        conn.execute(
                            "INSERT INTO services (name, kind, url, host, port, description, repo_url, tags, health_url, source, enabled, created_at, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, ?11)",
                            params![
                                item.name, item.kind, item.url, item.host, item.port,
                                item.description, item.repo_url, serde_json::to_string(&tags)?,
                                item.health_url, item.source, now
                            ],
                        )?;
                        Self::record_change(
                            conn,
                            "service_added",
                            Some(&item.name),
                            &format!("Discovered {} ({}, source {})", item.name, item.kind, item.source),
                        )?;
                        added += 1;
                    }
                    Some(existing) if existing.source == item.source => {
                        let tags = validate_tags(&item.tags).unwrap_or_default();
                        let tags_json = serde_json::to_string(&tags)?;
                        let changed = existing.url != item.url
                            || existing.kind != item.kind
                            || existing.description != item.description
                            || existing.port != item.port;
                        if changed {
                            conn.execute(
                                "UPDATE services SET kind = ?1, url = ?2, host = ?3, port = ?4, description = ?5, tags = ?6, updated_at = ?7 WHERE id = ?8",
                                params![item.kind, item.url, item.host, item.port, item.description, tags_json, now, existing.id],
                            )?;
                            Self::record_change(
                                conn,
                                "service_changed",
                                Some(&item.name),
                                &format!("Updated {} from {} discovery", item.name, item.source),
                            )?;
                            updated += 1;
                        }
                    }
                    Some(_) => {
                        // A manual entry with the same name wins; do not overwrite it.
                    }
                }
            }
            Ok((added, updated))
        })
    }

    /// Record a health probe result; emits `health_up`/`health_down` on transitions.
    pub fn record_health(
        &self,
        service_id: i64,
        ok: bool,
        status_code: Option<i64>,
        latency_ms: Option<i64>,
        error: Option<&str>,
    ) -> Result<()> {
        let now = now_epoch();
        self.db.with(|conn| {
            let previous = Self::health_for(conn, service_id)?;
            conn.execute(
                "INSERT INTO health (service_id, checked_at, ok, latency_ms, status_code, error)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(service_id) DO UPDATE SET
                   checked_at = excluded.checked_at,
                   ok = excluded.ok,
                   latency_ms = excluded.latency_ms,
                   status_code = excluded.status_code,
                   error = excluded.error",
                params![service_id, now, ok as i64, latency_ms, status_code, error],
            )?;
            if let Some(prev) = previous {
                if prev.ok != ok {
                    let name: String = conn.query_row(
                        "SELECT name FROM services WHERE id = ?1",
                        params![service_id],
                        |r| r.get(0),
                    )?;
                    let (kind, summary) = if ok {
                        ("health_up", format!("{name} is up again"))
                    } else {
                        (
                            "health_down",
                            format!("{name} is down: {}", error.unwrap_or("health check failed")),
                        )
                    };
                    Self::record_change(conn, kind, Some(&name), &summary)?;
                }
            }
            Ok(())
        })
    }

    /// Services that have a health_url and are enabled.
    pub fn services_for_health(&self) -> Result<Vec<(i64, String, String)>> {
        self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, health_url FROM services WHERE enabled = 1 AND health_url IS NOT NULL AND health_url <> '' ORDER BY name",
            )?;
            let iter = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?;
            let mut out = Vec::new();
            for row in iter {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Recent change log entries, newest first.
    pub fn changes(&self, since_epoch: Option<i64>, limit: Option<u64>) -> Result<Value> {
        let limit = limit.unwrap_or(100).min(500) as i64;
        self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, at, kind, service, summary FROM changes
                 WHERE (?1 IS NULL OR at >= ?1)
                 ORDER BY at DESC, id DESC LIMIT ?2",
            )?;
            let iter = stmt.query_map(params![since_epoch, limit], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "at": r.get::<_, i64>(1)?,
                    "kind": r.get::<_, String>(2)?,
                    "service": r.get::<_, Option<String>>(3)?,
                    "summary": r.get::<_, String>(4)?
                }))
            })?;
            let mut out = Vec::new();
            for row in iter {
                out.push(row?);
            }
            let count = out.len();
            Ok(json!({"changes": out, "count": count}))
        })
    }
}
