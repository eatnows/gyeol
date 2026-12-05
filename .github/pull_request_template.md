<!-- PR title must follow Conventional Commits, e.g. `feat: add Style::opacity` or `fix: clamp scroll offset`. See CONTRIBUTING.md. -->

## Summary
<!-- What does this change, and why? -->

## Related issues
<!-- e.g. Closes #123 -->

## Type of change
- [ ] Bug fix
- [ ] New feature or API
- [ ] Breaking change (public API or behavior)
- [ ] Refactor / performance
- [ ] Docs, tests, CI or tooling

## How was this tested?
<!-- Headless `testing` tests, an example under `examples/`, or manual steps. For visual changes, attach a screenshot. -->

## Checklist
- [ ] If AI was used, each tool is disclosed with a `Co-authored-by` trailer in the PR description and will be included in the squash commit message
- [ ] `cargo fmt --check` passes
- [ ] `cargo clippy --all-targets --all-features` adds no new warnings
- [ ] `cargo test --lib --examples --all-features` passes
- [ ] New behavior has a test (see `src/testing.rs`)
- [ ] Public items have rustdoc, and `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features` passes
- [ ] `CHANGELOG.md` is updated for user-facing changes
