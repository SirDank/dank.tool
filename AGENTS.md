# AGENTS.md — dank-tool v4

See [PROJECT.md](PROJECT.md) for toolchain paths, verified Windows/crate guardrails, and upstream patcher invariants.

## Rules
- Branch discipline: develop v4 on `v4`. Leave `main` and `v3` (`legacy-v3`) untouched until v4.0.0 release cutover.
- Never reverse-engineer commercial licensing, write cracks, or bundle crack binaries. NetLimiter Pro and Sublime Text are dropped.
- Security: pin singular `tauri-winrt-notification` (never plural). Keep `panic = "unwind"` in `[profile.release]`. Disable `sentry` default features. Scrub usernames/paths/IPs before sending Sentry events.
- Minimal code (Honey): stdlib/native-first, edit before adding, no speculative abstractions.
- Verify before closing a phase: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo tree -d`.
