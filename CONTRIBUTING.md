# Contributing

```sh
cargo test --lib --examples --all-features   # same as CI
cargo clippy --all-targets --all-features
cargo fmt
```

- Logic goes through the headless harness in `src/testing.rs`; add a test next to the code you change.
- Visual changes: `cargo run --example snapshot --features snapshot` renders to PNG.
- Commit messages: short imperative subject (`Add …`, `Fix …`).
- By contributing you agree your work is licensed under Apache-2.0, like the rest of the crate.

## Workflow

`main` is the only long-lived branch and is always releasable. Branch from `main`, open a pull request against `main`, and it is merged once the `test` check passes.

## Commit messages and PR titles

Use [Conventional Commits](https://www.conventionalcommits.org). Each commit that reaches `main` is read by release-please, and its subject decides the next version:

| Commit subject | Effect (before 1.0) |
|---|---|
| `feat: …` | minor bump (`0.1.0` → `0.2.0`) |
| `fix: …`, `perf: …` | patch bump |
| `feat!: …` (the `!` in the subject) | minor bump (major once ≥ 1.0) |
| `docs:`, `test:`, `refactor:`, `chore:`, `ci:` | no release on their own |

Mark breaking changes with `!` in the commit subject and/or a `BREAKING CHANGE:` footer in the commit message. Do not mark changes that are not breaking.

## AI-assisted contributions

If you use an AI tool at any point in a contribution, disclose each tool with a
`Co-authored-by: Name <email>` trailer in the PR description and in each
commit message. Use the name and email specified by the tool provider;
for Codex, use `Codex <codex@openai.com>`. If no address is specified for a
tool, identify it by name and use an address under the reserved `.invalid`
domain. Such an address documents attribution but does not link a GitHub
account.

## Releases

Releases are automated by [release-please](https://github.com/googleapis/release-please). After merges to `main` it keeps one release PR open that bumps `Cargo.toml` and updates `CHANGELOG.md`. Pull requests are not tested on Windows, so a maintainer first runs `gh workflow run windows.yml --ref main` and merges that PR once it passes; this tags `vX.Y.Z` and publishes the GitHub Release. Publishing to crates.io runs the Windows tests again on the tag and stops if they fail. Do not edit the version or `CHANGELOG.md` by hand.

The project stays on `0.x` until the maintainer declares `1.0.0` (via `release-as` in `release-please-config.json`); automation never bumps to `1.0.0` on its own.
