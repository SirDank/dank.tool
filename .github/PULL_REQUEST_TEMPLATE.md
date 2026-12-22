## Summary
<!-- What changed and why -->

## Checklist
- [ ] `cargo fmt --check` passes
- [ ] `cargo clippy --all-targets -- -D warnings` passes
- [ ] `cargo test` passes
- [ ] `cargo build --release` passes (covers release-only `init_sentry()`)
- [ ] `CHANGELOG.md` updated if user-facing
- [ ] Locale files (`locales/*.yml`) stay in key + `%{placeholder}` parity
