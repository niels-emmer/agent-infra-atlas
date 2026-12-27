//! HTTP health probe for registered services (plain HTTP, short timeout).
//!
//! Security: the destination is resolved first, then **every** resolved IP is checked
//! against [`ProbePolicy`] (an allowlist of IPv4 CIDRs, default RFC1918
//! `192.168.0.0/16`). The connection is pinned to the vetted `SocketAddr` — no second
//! DNS resolution. Link-local/metadata, unspecified, broadcast and multicast addresses are
//! always refused; IPv4-mapped IPv6 is unwrapped to IPv4 before checking; bare IPv6 is
//! refused (the allowlist is IPv4-only).

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Default allowlist: the private RFC1918 192.168.0.0/16 range.
pub const DEFAULT_ALLOWED_PROBE_CIDRS: &str = "192.168.0.0/16";

#[derive(Debug, Clone, Copy)]
struct CidrV4 {
    network: u32,
    mask: u32,
}

/// Allowlist policy for probe destinations.
#[derive(Debug, Clone)]
pub struct ProbePolicy {
    allowed_v4: Vec<CidrV4>,
}

impl Default for ProbePolicy {
    fn default() -> Self {
        Self::parse(DEFAULT_ALLOWED_PROBE_CIDRS).expect("default probe policy must parse")
    }
}

impl ProbePolicy {
    /// Parse a comma-separated list of IPv4 CIDRs (e.g. `192.168.1.0/24,10.0.0.0/8`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut allowed_v4 = Vec::new();
        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (addr_str, prefix_str) = part
                .split_once('/')
                .ok_or_else(|| format!("invalid CIDR (expected a.b.c.d/len): {part}"))?;
            let addr: Ipv4Addr = addr_str
                .parse()
                .map_err(|_| format!("invalid IPv4 CIDR: {part}"))?;
            let prefix: u8 = prefix_str
                .parse()
                .map_err(|_| format!("invalid CIDR prefix: {part}"))?;
            if prefix > 32 {
                return Err(format!("invalid CIDR prefix: {part}"));
            }
            let mask = if prefix == 0 {
                0u32
            } else {
                u32::MAX << (32 - prefix)
            };
            allowed_v4.push(CidrV4 {
                network: u32::from(addr) & mask,
                mask,
            });
        }
        if allowed_v4.is_empty() {
            return Err("ALLOWED_PROBE_CIDRS has no entries".to_string());
        }
        Ok(Self { allowed_v4 })
    }

    /// True when `ip` may be probed.
    pub fn allows(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(v4) => {
                if v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                {
                    return false;
                }
                let n = u32::from(v4);
                self.allowed_v4.iter().any(|c| (n & c.mask) == c.network)
            }
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => self.allows(IpAddr::V4(v4)),
                None => false,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub ok: bool,
    pub status_code: Option<u16>,
    pub latency_ms: i64,
    pub error: Option<String>,
}

/// Parse a probe URL into `(host, port, path)`. `http://` only.
pub fn parse_http_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "health_url must start with http://".to_string())?;
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("health_url must not contain whitespace or control characters".to_string());
    }
    let (hostport, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if hostport.is_empty() {
        return Err("health_url has no host".to_string());
    }
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => {
            let port: u16 = p
                .parse()
                .map_err(|_| "invalid port in health_url".to_string())?;
            (h.to_string(), port)
        }
        None => (hostport.to_string(), 80u16),
    };
    if host.is_empty() {
        return Err("health_url has no host".to_string());
    }
    Ok((host, port, path.to_string()))
}

fn fail(message: String, started: Instant) -> ProbeResult {
    ProbeResult {
        ok: false,
        status_code: None,
        latency_ms: started.elapsed().as_millis() as i64,
        error: Some(message),
    }
}

/// Probe an HTTP health URL with a 3 s budget. `ok` = a status line with code < 400.
///
/// Resolution is screened by `policy` and the connection is pinned to an allowed address.
pub fn probe(url: &str, policy: &ProbePolicy) -> ProbeResult {
    let started = Instant::now();
    let (host, port, path) = match parse_http_url(url) {
        Ok(v) => v,
        Err(e) => return fail(e, started),
    };
    let timeout = Duration::from_secs(3);
    let resolved: Vec<SocketAddr> = match (host.as_str(), port).to_socket_addrs() {
        Ok(a) => a.collect(),
        Err(e) => return fail(format!("resolve: {e}"), started),
    };
    let allowed: Vec<SocketAddr> = resolved
        .into_iter()
        .filter(|addr| policy.allows(addr.ip()))
        .collect();
    let Some(addr) = allowed.first().copied() else {
        return fail(
            "resolved address is not allowed by the probe policy".to_string(),
            started,
        );
    };
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(s) => s,
        Err(e) => return fail(format!("connect: {e}"), started),
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUser-Agent: agent-infra-atlas/{}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        env!("CARGO_PKG_VERSION")
    );
    if let Err(e) = stream.write_all(request.as_bytes()) {
        return fail(format!("write: {e}"), started);
    }
    let mut raw = Vec::new();
    // Cap the response read (64 KiB is plenty for a status line + headers).
    let mut limited = stream.take(64 * 1024);
    let _ = limited.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw);
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok());
    let latency_ms = started.elapsed().as_millis() as i64;
    match status {
        Some(code) if code < 400 => ProbeResult {
            ok: true,
            status_code: Some(code),
            latency_ms,
            error: None,
        },
        Some(code) => ProbeResult {
            ok: false,
            status_code: Some(code),
            latency_ms,
            error: Some(format!("HTTP {code}")),
        },
        None => fail("no HTTP status line".to_string(), started),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(extra: &str) -> ProbePolicy {
        ProbePolicy::parse(&format!("{extra},192.0.2.0/24")).expect("policy")
    }

    #[test]
    fn policy_allows_only_allowed_cidrs_and_never_metadata() {
        let p = ProbePolicy::default();
        assert!(p.allows("192.168.1.252".parse().unwrap()));
        assert!(!p.allows("127.0.0.1".parse().unwrap()));
        assert!(!p.allows("172.16.0.1".parse().unwrap()));
        assert!(!p.allows("169.254.169.254".parse().unwrap()));
        assert!(!p.allows("10.0.0.1".parse().unwrap()));
        // Even if the allowlist contains 169.254/16, link-local stays denied.
        let wide = ProbePolicy::parse("0.0.0.0/0").unwrap();
        assert!(!wide.allows("169.254.169.254".parse().unwrap()));
        assert!(!wide.allows("255.255.255.255".parse().unwrap()));
        // IPv4-mapped IPv6 is unwrapped and checked as IPv4.
        assert!(!wide.allows("::ffff:169.254.169.254".parse().unwrap()));
        assert!(wide.allows("::ffff:192.168.1.252".parse().unwrap()));
        assert!(!wide.allows("::1".parse().unwrap()));
    }

    #[test]
    fn parse_rejects_bad_urls() {
        assert!(parse_http_url("https://example.com/healthz").is_err());
        assert!(parse_http_url("http://").is_err());
        assert!(parse_http_url("http://evil\r\nX: y/").is_err());
        assert!(parse_http_url("http://192.0.2.10:8789/healthz").is_ok());
    }

    #[test]
    fn probe_ok_and_policy_fail() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        // The default policy denies loopback; a policy that allows 127/8 succeeds.
        let denied = probe(
            &format!("http://127.0.0.1:{port}/healthz"),
            &ProbePolicy::default(),
        );
        assert!(!denied.ok);
        assert!(denied.error.unwrap_or_default().contains("not allowed"));

        let ok = probe(
            &format!("http://127.0.0.1:{port}/healthz"),
            &policy("127.0.0.0/8"),
        );
        assert!(ok.ok, "{ok:?}");
        assert_eq!(ok.status_code, Some(200));

        // A port with nothing listening fails cleanly (allowed but refused).
        let dead = TcpListener::bind("127.0.0.1:0").expect("bind");
        let dead_port = dead.local_addr().unwrap().port();
        drop(dead);
        let bad = probe(
            &format!("http://127.0.0.1:{dead_port}/healthz"),
            &policy("127.0.0.0/8"),
        );
        assert!(!bad.ok);
        assert!(bad.error.is_some());
    }
}
