# Contributing

```sh
cargo test --lib --examples --all-features   # same as CI
cargo clippy --all-targets --all-features
cargo fmt
```

- Logic goes through the headless harness in `src/testing.rs`; add a test next to the code you change.
- Visual changes: `cargo run --example snapshot --features snapshot` renders to PNG.
- Commit messages: short imperative subject (`Add …`, `Fix …`).
- By contributing you agree your work is licensed `MIT OR Apache-2.0`, like the rest of the crate.

## Branches (git flow)

| Branch | Purpose | Merges into |
|---|---|---|
| `main` | Released code, tagged `vX.Y.Z` | — |
| `dev` | Integration branch; default target of PRs | `main` via `release/*` |
| `feature/*` | New work, branched from `dev` | `dev` |
| `release/*` | Release prep, branched from `dev` | `main` and back into `dev` |
| `hotfix/*` | Urgent fix, branched from `main` | `main` and back into `dev` |

`main` and `dev` only accept pull requests with a passing `test` check; open your PR against `dev`.
