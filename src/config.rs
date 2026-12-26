//! Environment configuration for atlas.

use crate::probe::{ProbePolicy, DEFAULT_ALLOWED_PROBE_CIDRS};
use anyhow::Result;

pub const DEFAULT_PORT: u16 = 8790;
pub const DEFAULT_PUBLIC_BASE_URL: &str = "http://192.168.101.252:8790";
pub const DEFAULT_DB_PATH: &str = "/data/atlas.db";
pub const DEFAULT_LAN_HOST: &str = "192.168.101.252";
pub const DEFAULT_DOCKER_PROXY_URL: &str = "http://dockerproxy:2375";
pub const DEFAULT_NPM_DATA_DIR: &str = "/npm";

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub bind: String,
    pub public_base_url: String,
    pub db_path: String,
    pub token: String,
    pub docker_proxy_url: Option<String>,
    pub npm_data_dir: Option<String>,
    pub lan_host: String,
    pub scan_interval_seconds: u64,
    pub health_interval_seconds: u64,
    pub probe_policy: ProbePolicy,
}

fn opt_env(key: &str, default: &str) -> Option<String> {
    let value = std::env::var(key).unwrap_or_else(|_| default.to_string());
    let trimmed = value.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let port = agent_infra_kit::cli::port(DEFAULT_PORT);
        let bind = format!("{}:{}", agent_infra_kit::cli::bind_host(), port);
        let public_base_url = agent_infra_kit::cli::public_base_url(DEFAULT_PUBLIC_BASE_URL);
        let db_path = std::env::var("DB_PATH")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_DB_PATH.to_string());
        let token = agent_infra_kit::token::load_token()?;
        let cidr_raw = std::env::var("ALLOWED_PROBE_CIDRS")
            .unwrap_or_else(|_| DEFAULT_ALLOWED_PROBE_CIDRS.to_string());
        let probe_policy = ProbePolicy::parse(&cidr_raw)
            .map_err(|e| anyhow::anyhow!("ALLOWED_PROBE_CIDRS: {e}"))?;
        Ok(Self {
            port,
            bind,
            public_base_url,
            db_path,
            token,
            docker_proxy_url: opt_env("DOCKER_PROXY_URL", DEFAULT_DOCKER_PROXY_URL),
            npm_data_dir: opt_env("NPM_DATA_DIR", DEFAULT_NPM_DATA_DIR),
            lan_host: std::env::var("LAN_HOST")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| DEFAULT_LAN_HOST.to_string()),
            scan_interval_seconds: agent_infra_kit::cli::env_or("SCAN_INTERVAL_SECONDS", 60u64),
            health_interval_seconds: agent_infra_kit::cli::env_or("HEALTH_INTERVAL_SECONDS", 60u64),
            probe_policy,
        })
    }
}
