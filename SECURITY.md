# Security

## Reporting

Report suspected vulnerabilities privately via GitHub's "Report a vulnerability" (Security → Advisories) rather than a public issue.

## Model

atlas is a **LAN-only** service, bearer-token protected. It reads docker metadata through a GET-only socket-proxy sidecar and a read-only snapshot of the nginx-proxy-manager DB, and probes registered HTTP health URLs. No PII. Threat model: [docs/threat-models/atlas.md](docs/threat-models/atlas.md).

- Do not expose the service to the public internet.
- Never commit `.env` or tokens.
- The Docker socket is never mounted into atlas itself — only into the restricted `dockerproxy` sidecar (`POST=0`).
- `auth_note` is informational only; never store secrets in it.
- `health_url` probes are `http://` only and reject link-local/metadata/degenerate IPs.
