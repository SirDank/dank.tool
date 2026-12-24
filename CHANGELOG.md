# Changelog

All notable changes to `dank-tool` are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed
- Legacy v3→v4 updater (`__src__/updater.py`) now falls back from `Downloads` to `%TEMP%` when saving the setup `.exe` and prints the actual path/error instead of swallowing it.

## [4.0.1] - 2026-12-23

### Changed
- Legacy v3→v4 updater (`__src__/updater.py`) now auto-launches the verified installer without an `[ENTER]` prompt.
- Updated `zip` to `9.10.0` (handling `entry.name()` returning `Result`) and `windows-sys` to `0.101.0`; upgraded workflow actions (`actions/checkout@v7`, `actions/attest-build-provenance@v4`, `softprops/action-gh-release@v3`).
- Release workflow now publishes the standalone portable executable (`dank-tool-*-portable.exe`) alongside the transition `.zip` for `v4.0.0 → v4.0.1` compatibility (drop `.zip` in `v4.0.2+`), setup `.exe`, `SHA256SUMS.txt`, and `SHA256SUMS.txt.sig`.
- Native self-updater now accepts `*-portable.exe` directly and only requires the asset matching the running mode (portable vs installer).
- CI workflow now uploads `target/release/dank-tool.exe` as the `dank-tool-windows-x86_64` artifact (7-day retention).

### Fixed
- Fixed `NameError: name 'urllib' is not defined` in the legacy v3→v4 updater by flattening helpers for `v3`'s `exec()` scope inside `dank_tool_installer()`.
- Fixed the legacy v3→v4 updater terminating its own spawned installer by launching via `os.startfile(...)` and removing `/t` from `taskkill`.

## [4.0.0] - 2026-12-22

### Added
- Full Rust rewrite (`edition = "2024"`, Windows x86_64 MSVC) replacing the legacy Python v3.2.9 app (archived on branch `v3`, tag `legacy-v3`).
- `ratatui` + `tachyonfx` TUI and `clap` CLI (`list`, `status`, `patch`, `restore`, `scan`, `update`, `settings`) with mouse + keyboard navigation, `NO_COLOR`, reduced motion, and true ASCII borders for legacy CJK `conhost.exe`.
- 7 compiled-in patcher modules: `spotify` (SpotX live-fetch + native Spicetify ZIP), `vencord` (channel-aware repair/install/uninstall, `-location` for `dev`), `millennium` (native ZIP + CEF hook cleanup), `slimbrave` (clean-room 23-value Brave policy delta engine with DoH validation & exact revert), `mas` (visible elevated live-fetch), `winrar`, and `revo`.
- Pure-`tokio` Minecraft server scanner with 466 weighted prefixes, RFC 6890 + `224.0.0.0/4` + AS112 exclusions, Java SLP (`SO_LINGER(0)`), Bedrock RakNet (`WSAIoctl` UDP reset guards) + NetherNet `GET /v1/join`, DB-IP Lite GeoIP, SQLite (`WAL` + `DELETE` fallback on UNC/OneDrive), TUI count cycling (`[c]`) & DB load (`[d]`), and CSV/TXT/JSON export.
- 11 LTR locales (`en`, `es`, `pt-BR`, `ru`, `de`, `fr`, `tr`, `it`, `uk`, `pl`, `vi`) with automated key and `%{placeholder}` parity tests.
- Native self-updater (`SHA-256` + fail-closed Ed25519 when `UPDATE_PUBKEY_HEX` is set; same-volume portable Rename-Swap with Program Files / OneDrive / read-only gates; installer `/SILENT /NORESTART /CLOSEAPPLICATIONS`).
- Timeout-guarded Tokio subprocess execution (`kill_on_drop(true)` + `start_kill()` + bounded wait) for non-interactive patchers.
- Optional release-only Sentry crash reporting (`default-features = false`, `send_default_pii = false`, scrubbing `%USERPROFILE%`, `USERNAME`, and IPv4 across messages, exceptions, and breadcrumbs).
- Inno Setup `7.1.1` installer (`installer/dank-tool.iss`) with exact Nuitka v3 `[InstallDelete]` preserving `{app}\__local_modules__` and removing legacy `dank.tool.exe`/shortcuts, plus portable `.zip` (`portable.flag`) and GitHub Actions CI/Release workflows with provenance attestation.

### Removed
- Dropped NetLimiter Pro, Sublime Text patcher, MC Server Builder, Winget wrapper, `dank.game`, Auto-Clicker, `masscan` bundling, OS Tools, `motm.txt`, and `runs.txt` (all archived on `v3`).
