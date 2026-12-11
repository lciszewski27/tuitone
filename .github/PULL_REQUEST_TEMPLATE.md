## Summary

<!-- What changes and why. Link the issue it addresses, if any. -->

## Type of change

- [ ] Bug fix
- [ ] Feature
- [ ] Docs / tooling
- [ ] Refactor (no behavior change)

## Verification

- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --all-targets -- -D warnings` passes
- [ ] `cargo test --locked` passes
- [ ] If provider/spectrum was touched: `cargo test -- --ignored` was run (or say why not)
- [ ] If UI changed: every touched screen still renders at 110 and 70 columns (snapshot tests in `src/ui/mod.rs` pass; add an assertion if a screen was added)
- [ ] No behavior/format changes snuck in — or they are called out above and CHANGELOG/README/AGENTS.md were updated to match
- [ ] No secrets (cookies, tokens, personal paths) in the diff, screenshots, or logs

## Notes for reviewers

<!-- Anything worth a second look: platform-specific paths (Windows), threading/channel boundaries, persistence files. -->
