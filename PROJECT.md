# PROJECT.md — dank-tool v4 (Rust)

Stable, verified project facts and Windows guardrails. Legacy Python v3.2.9 is archived on branch `v3` (tag `legacy-v3`). Keep `main` serving v3 until v4.0.0 release cutover (`__src__/executor_version.txt`, `__src__/updater.py`).

## Toolchain & Commands
- Platform: Windows 10/11 x86_64 MSVC, Rust ≥ 1.89 (MSRV: `rusqlite 0.44.0`, `sentry 0.49.6`).
- Inno Setup 6 (`JRSoftware.InnoSetup`, `6.7.3`): `C:\Program Files (x86)\Inno Setup 6\ISCC.exe`.
- Inno Setup 7 (`JRSoftware.InnoSetup.7`, `7.1.1`): `%LOCALAPPDATA%\Programs\Inno Setup 7\ISCC.exe` (supports `--version`). Use `JRSoftware.InnoSetup.7` — `winget upgrade JRSoftware.InnoSetup` only tracks 6.x.
- Verify: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`, `cargo tree -d`.

## Verified Windows & Crate Guardrails
- **Typosquat guard**: pin singular `tauri-winrt-notification = "0.8.1"`. Never install `tauri-winrt-notifications` (`RUSTSEC-2023-0117`) or `tauri-win-rt-notification` (`RUSTSEC-2023-0108`).
- **TLS**: `reqwest 0.13.x` removed `rustls-tls-webpki-roots`/`rustls-tls-native-roots`; use `rustls` (OS `rustls-platform-verifier`) or `rustls-no-provider` + `ring` if `aws-lc-rs` fails to build.
- **Sentry & Panic**: keep `panic = "unwind"` in `[profile.release]` (`strip = "none"`, `debug = "line-tables-only"`) so `ratatui` restores raw console mode and `sentry` flushes on panic. Disable `sentry` default features (`logs`/`metrics` are on by default in `0.49`). Initialize Sentry **before** Tokio runtime using `ClientOptions::default()` (`#[non_exhaustive]`). `init_sentry()` is release-only, so always verify with `cargo build --release`.
- **TUI ASCII Borders**: `ratatui::symbols::border::PLAIN` is still Unicode box-drawing; use an explicit `+`/`-`/`|` `border::Set` for legacy CJK `conhost.exe` (`tui-rs#372`).
- **Subprocess Timeouts & TUI Stdio**: route non-interactive patcher commands through `patchers::run_child_with_timeout(..., Some(&ctx.log_tx))` (`kill_on_drop(true)`, `stdin(null)`, piped `stdout`/`stderr` ANSI-stripped to Live Log so output never corrupts `ratatui`). Leave interactive tools unbounded (suspend `ratatui` or spawn `CREATE_NEW_CONSOLE`).
- **Ratatui Gauge Contrast**: never pass `accent_bold()` to `Gauge::gauge_style`; separate controls into the `Block` title and pair a muted bar fill (`accent_dim`) with high-contrast label text (`Modifier::REVERSED` under `NO_COLOR`).
- **Mutex & Inno**: `AppId={{ACFED132-AD87-4CCD-81C4-C4C4FCDAF642}`, `AppMutex=DankToolAppMutex,Global\DankToolAppMutex`, `DefaultDirName={autopf64}\dank-tool`, default x86 stub wrapper. Scoped `--elevated` child invocations skip acquiring `DankToolAppMutex`. Preserve `{app}\__local_modules__` and `%LOCALAPPDATA%\Dankware\`. Upgrade `[InstallDelete]` removes legacy `{app}\dank.tool.exe` + shortcuts.
- **Nuitka `[InstallDelete]`**: v3 is a Nuitka `.dist` layout (`aiohttp`, `panda3d`, `PIL`, `tcl`, `tk`), NOT PyInstaller `_internal`. Enumerate explicitly; never wildcard `{app}\*`.
- **Winsock MC Scanner**: disable both `SIO_UDP_CONNRESET` (`0x9800000C`) and `SIO_UDP_NETRESET` (`4-byte BOOL = 0` via `WSAIoctl`) and ignore `ErrorKind::ConnectionReset` on shared Bedrock UDP sockets. Java TCP uses single-connect SLP + `set_linger(Some(Duration::ZERO))` (256–512 default concurrency). Bedrock `26.71.1` is NetherNet-only: probe `GET http://<host>:19132/v1/join` (plaintext HTTP) regardless of UDP pong.
- **SQLite**: `rusqlite` `bundled`, WAL on local disks with `DELETE` journal fallback on network/OneDrive paths, `PRAGMA wal_checkpoint(TRUNCATE)` on clean exit.
- **Upstream patchers**:
  - SpotX `1.9`: live-fetch `refs/heads/main/run.ps1`, `-no_pause -defender_exclusions_off` (never touch Defender exclusions), restore `.bak` natively.
  - Spicetify `v2.46.7`: native ZIP extract to `%LOCALAPPDATA%\spicetify\`, config in `%APPDATA%\spicetify\`, `spicetify -q backup apply` / `restore`, **must NOT elevate**.
  - Vencord `v1.6.1`: `-repair` updates (no `-update`), `-branch dev` rejected (use `-location <path>` for `DiscordDevelopment`), **must NOT elevate**. `-install-openasar` exits `1` with `OpenAsar already installed` — treat captured message as idempotent `Ok`.
  - Millennium `v3.8.0`: ZIP-only (`wsock32.dll` + Lua VM), `HKCU\Software\Valve\Steam\SteamPath` priority, backup `wsock32.dll`, warn on non-ASCII `%USERPROFILE%` (`#932`), clean CEF `version.dll` hardlinks on uninstall.
  - SlimBrave: clean-room Rust policy delta engine over 35-value inventory + 2026 Brave/GenAI ADMX enums; never write `DnsOverHttpsMode="custom"` or `BraveShieldsDisabledForUrls`; never delete entire `BraveSoftware\Brave` key.
  - MAS `v3.14`: live-fetch raw `MAS/All-In-One-Version-KL/MAS_AIO.cmd` bytes verbatim (requires CRLF + trailing blank line; header uses underscores `Microsoft_Activation_Scripts` / `@set masver=`). Run inline via suspended `ratatui` when elevated, single elevated `cmd.exe /c call "<path>"` otherwise.
  - NetLimiter Pro & Sublime Text: dropped in v4.0.
