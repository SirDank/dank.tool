# Contributing to dank-tool

## Prerequisites
- Windows 10/11 x86_64
- Rust ≥ 1.89 (MSVC toolchain + VS Build Tools `cl.exe`)
- Inno Setup 7.1.1 (`winget install --id JRSoftware.InnoSetup.7`) for installer builds

## Branches
- Develop v4 changes on `main` (do not target `v3` or tag `legacy-v3`).
- `main` serves the live v3.2.9 update bridge until v4.0.0 release cutover.

## Local Checks
Run before opening a PR:
```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
cargo tree -d
```

## Security & Scope Rules
- Never reverse-engineer commercial licensing, write cracks, or commit crack binaries.
- Pin singular `tauri-winrt-notification` (never plural typosquats).
- Keep `panic = "unwind"` in `[profile.release]` and `sentry` `default-features = false`.
- Keep locale keys and `%{placeholder}` tokens in sync across all 11 files in `locales/`.
- Route non-interactive patcher subprocesses through `patchers::run_child_with_timeout`.
