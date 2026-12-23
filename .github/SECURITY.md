# Security Policy

## Supported Versions
| Version | Supported |
| --- | --- |
| 4.x | Yes (active development on `main`) |
| 3.2.9 | Maintenance bridge only (`v3` / `legacy-v3`) |

## Reporting a Vulnerability
Do **not** open a public GitHub issue for security vulnerabilities.
Report privately via GitHub Security Advisories (`Security` → `Report a vulnerability` on this repository) with reproduction steps, affected version, and impact.

## Release Integrity & Privacy
- Releases ship `SHA256SUMS.txt` and GitHub build provenance attestations.
- Updates verify SHA-256 and, when `UPDATE_PUBKEY_HEX` is compiled in, fail closed without a valid Ed25519 `SHA256SUMS.txt.sig`.
- Crash telemetry (`sentry`, release builds only when `SENTRY_DSN` is set) runs with `send_default_pii = false`, drops `server_name`, and scrubs `%USERPROFILE%`, `USERNAME`, and IPv4 addresses across messages, exceptions, and breadcrumbs.
- Never submit PRs that tamper with Windows Defender exclusions or introduce unpinned typosquatted crates.
