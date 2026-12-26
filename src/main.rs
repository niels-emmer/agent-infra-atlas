use anyhow::{anyhow, bail, Result};
use atlas::app::{build_router, build_state};
use atlas::config::Config;
use atlas::discovery;
use atlas::store::Store;
use clap::{Parser, Subcommand};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "atlas",
    version,
    about = "LAN service catalogue + health oracle for agents"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP + MCP server (default).
    Serve,
    /// Probe the local health endpoint (container healthcheck).
    Healthcheck,
    /// Print the version.
    Version,
    /// List services via the HTTP API.
    List {
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Get one service via the HTTP API.
    Get {
        service: String,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Show the change log.
    Changes {
        #[arg(long)]
        since: Option<i64>,
        #[arg(long)]
        limit: Option<u64>,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Resolve a domain via the nginx-proxy-manager mirror.
    Resolve {
        domain: String,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Bulk register services from a JSON array file (via the HTTP API).
    Import {
        file: String,
        #[arg(long)]
        base_url: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    agent_infra_kit::cli::init_logging("atlas=info,tower_http=warn");
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(Config::from_env()?).await,
        Command::Healthcheck => {
            let port = agent_infra_kit::cli::port(8790);
            agent_infra_kit::cli::healthcheck(port)
        }
        Command::Version => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::List {
            kind,
            tag,
            source,
            base_url,
        } => {
            let mut q = Vec::new();
            if let Some(k) = kind {
                q.push(format!("kind={k}"));
            }
            if let Some(t) = tag {
                q.push(format!("tag={}", percent_encode(&t)));
            }
            if let Some(s) = source {
                q.push(format!("source={s}"));
            }
            let qs = if q.is_empty() {
                String::new()
            } else {
                format!("?{}", q.join("&"))
            };
            api_call("GET", &format!("{}/v1/services{qs}", base(base_url)), None)
        }
        Command::Get { service, base_url } => api_call(
            "GET",
            &format!(
                "{}/v1/services/{}",
                base(base_url),
                percent_encode(&service)
            ),
            None,
        ),
        Command::Changes {
            since,
            limit,
            base_url,
        } => {
            let mut q = Vec::new();
            if let Some(since) = since {
                q.push(format!("since={since}"));
            }
            if let Some(limit) = limit {
                q.push(format!("limit={limit}"));
            }
            let qs = if q.is_empty() {
                String::new()
            } else {
                format!("?{}", q.join("&"))
            };
            api_call("GET", &format!("{}/v1/changes{qs}", base(base_url)), None)
        }
        Command::Resolve { domain, base_url } => api_call(
            "GET",
            &format!("{}/v1/domains/{}", base(base_url), percent_encode(&domain)),
            None,
        ),
        Command::Import { file, base_url } => {
            let raw = std::fs::read_to_string(&file)?;
            let Value::Array(items) = serde_json::from_str::<Value>(&raw)? else {
                bail!("import file must contain a JSON array of service objects");
            };
            let token = agent_infra_kit::token::load_token()?;
            let base_url = base(base_url);
            let mut ok = 0usize;
            for item in &items {
                let resp = agent_infra_kit::simple_http::request(
                    "POST",
                    &format!("{base_url}/v1/services"),
                    Some(&token),
                    Some(item),
                )?;
                if (200..300).contains(&resp.status) {
                    ok += 1;
                    let name = item.get("name").and_then(Value::as_str).unwrap_or("?");
                    println!("ok   {name}");
                } else {
                    println!("fail {resp_text}", resp_text = resp.text);
                }
            }
            println!("imported {ok}/{} services", items.len());
            Ok(())
        }
    }
}

fn base(flag: Option<String>) -> String {
    flag.or_else(|| std::env::var("ATLAS_BASE_URL").ok())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("http://127.0.0.1:{}", agent_infra_kit::cli::port(8790)))
}

fn api_call(method: &str, url: &str, body: Option<&Value>) -> Result<()> {
    let token = agent_infra_kit::token::load_token()?;
    let resp = agent_infra_kit::simple_http::request(method, url, Some(&token), body)
        .map_err(|e| anyhow!("request failed: {e}"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&resp.body).unwrap_or(resp.text.clone())
    );
    if !(200..300).contains(&resp.status) {
        anyhow::bail!("HTTP {}", resp.status);
    }
    Ok(())
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

async fn serve(cfg: Config) -> Result<()> {
    let db = agent_infra_kit::sqlite::Db::open(&cfg.db_path)?;
    let store = Arc::new(Store::new(db)?);

    // Background discovery scan.
    {
        let scan_store = store.clone();
        let docker_url = cfg.docker_proxy_url.clone();
        let npm_dir = cfg.npm_data_dir.clone();
        let lan_host = cfg.lan_host.clone();
        let interval = Duration::from_secs(cfg.scan_interval_seconds.max(5));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                let s = scan_store.clone();
                let d = docker_url.clone();
                let n = npm_dir.clone();
                let h = lan_host.clone();
                match tokio::task::spawn_blocking(move || {
                    discovery::scan(&s, d.as_deref(), n.as_deref(), &h)
                })
                .await
                {
                    Ok(report) => {
                        if !report.errors.is_empty() {
                            tracing::warn!(errors = ?report.errors, "atlas scan errors");
                        }
                        tracing::info!(docker = ?report.docker, npm = ?report.npm, "atlas scan complete");
                    }
                    Err(err) => tracing::warn!(%err, "atlas scan task failed"),
                }
            }
        });
    }

    // Background health probes.
    let probe_policy = Arc::new(cfg.probe_policy.clone());
    {
        let health_store = store.clone();
        let health_policy = probe_policy.clone();
        let interval = Duration::from_secs(cfg.health_interval_seconds.max(5));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                let s = health_store.clone();
                let policy = health_policy.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let targets = match s.services_for_health() {
                        Ok(t) => t,
                        Err(err) => {
                            tracing::warn!(%err, "health targets failed");
                            return;
                        }
                    };
                    for (id, name, url) in targets {
                        let result = atlas::probe::probe(&url, &policy);
                        if let Err(err) = s.record_health(
                            id,
                            result.ok,
                            result.status_code.map(|c| c as i64),
                            Some(result.latency_ms),
                            result.error.as_deref(),
                        ) {
                            tracing::warn!(%err, %name, "record_health failed");
                        }
                    }
                })
                .await;
            }
        });
    }

    let state = build_state(store, cfg.token.clone(), &cfg.public_base_url, probe_policy);
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!(bind = %cfg.bind, db = %cfg.db_path, "atlas listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(agent_infra_kit::http::shutdown_signal())
        .await?;
    Ok(())
}
