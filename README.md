# dank-tool v4

Windows x86_64 software patcher platform & high-speed pure-`tokio` Minecraft server scanner, rewritten in **Rust**.

> Legacy Python v3.2.9 is archived on branch [`v3`](https://github.com/SirDank/dank.tool/tree/v3) (tag `legacy-v3`).

## Features
- **TUI + CLI**: `ratatui` + `tachyonfx` dashboard (SirDank red/dark palette, `NO_COLOR`, ASCII-border fallback for legacy CJK `conhost.exe`, mouse + keyboard, live log drawer) and `clap` subcommands.
- **7 Patcher Modules** (fully compiled-in, SHA-256 backup/restore, per-action UAC elevation):
  - `spotify` — SpotX (`-no_pause -defender_exclusions_off`) + native Spicetify ZIP (unelevated)
  - `vencord` — `VencordInstallerCli.exe` (`-repair` / `-location`, unelevated)
  - `millennium` — native Steam Millennium ZIP + `wsock32.dll` backup + CEF hook cleanup
  - `slimbrave` — clean-room Rust Brave policy delta engine (2026 Brave/GenAI ADMX)
  - `mas` — visible elevated launch of `get.activated.win`
  - `winrar` / `revo` — bundled key/license installers with SHA-256 backup/restore
- **Pure-`tokio` MC Scanner**: Java 26.x single-connect SLP (`779`/`47`, `SO_LINGER(0)`) + Bedrock BIG-endian RakNet (`SIO_UDP_CONNRESET`/`SIO_UDP_NETRESET` off) + NetherNet plaintext HTTP `GET /v1/join` + local DB-IP Lite MMDB GeoIP (CC BY 4.0) + SQLite (`bundled`, WAL + OneDrive/UNC `DELETE` fallback).
- **11 LTR Locales**: `en`, `es`, `pt-BR`, `ru`, `de`, `fr`, `tr`, `it`, `uk`, `pl`, `vi`.
- **Portable Mode**: place an empty `portable.flag` beside `dank-tool.exe` to keep all data under `./data/`.

## CLI Usage
```powershell
dank-tool.exe                      # Launch interactive TUI
dank-tool.exe list [--json]
dank-tool.exe status [id] [--json]
dank-tool.exe patch <id> [--dry-run]
dank-tool.exe restore <id>
dank-tool.exe scan --type java|bedrock --mode targeted|random --count 1000
dank-tool.exe update [--check]
dank-tool.exe settings [get <key> | set <key> <value>]
```

## Build & Verify
```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```
Inno Setup `7.1.1`: `ISCC.exe installer\dank-tool.iss`

## Attribution
GeoIP data optionally uses [DB-IP Lite](https://db-ip.com/db/lite.php) (CC BY 4.0).
