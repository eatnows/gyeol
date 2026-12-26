# AGENTS.md

Instructions for AI coding agents (Claude Code, Codex, Gemini/Antigravity, …) and a quick map for humans.
This is the single source of truth: `CLAUDE.md` and `GEMINI.md` only import it. Keep it short and factual.
Human-facing rules live in [CONTRIBUTING.md](CONTRIBUTING.md); do not duplicate them here.

## What this is

**gyeol** is a native UI toolkit for Rust on winit, wgpu, cosmic-text and taffy. It is a library: other
projects depend on its public API, so every `pub` item is a promise. macOS and Windows are supported;
the docs of `WindowOptions` say which options only work on macOS.

## Map

| Path | Role |
|---|---|
| `src/scene.rs` | Renderer-agnostic drawing description (`Scene`, `Quad`, `Color`, …) |
| `src/renderer.rs`, `*.wgsl` | wgpu renderer that draws a `Scene` |
| `src/element.rs`, `src/view.rs`, `src/layout.rs` | Declarative API (`div()`, `text()`, `Style`) and flexbox layout (taffy) |
| `src/input.rs`, `src/event.rs`, `src/pointer.rs` | `TextInput`, input events, IME, pen samples |
| `src/shell.rs` | Window + event loop: `App`, `Cx`, and the `Platform` trait that abstracts the window system |
| `src/macos.rs`, `src/macos/` | AppKit glue (objc2). **The only place `unsafe` is allowed** |
| `src/windows.rs`, `src/windows/` | Windows |
| `src/unsupported.rs` | Systems without a module of their own |
| `src/testing.rs` | `TestHost`: runs a `View` headlessly (no window, no GPU) for tests |
| `src/snapshot.rs` | Headless PNG rendering (`snapshot` feature) |
| `src/icon*` | SVG icons (`svg` feature) |
| `examples/` | Runnable demos; also compiled (and sometimes tested) by `cargo test --examples` |

Everything public is re-exported from `src/lib.rs`.

## Commands (same as CI; all must pass before you open a PR)

```sh
cargo fmt --check
cargo clippy --all-targets --all-features        # do not add new warnings
cargo test --lib --examples --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

Run `cargo fmt` to fix formatting. Never run it as a drive-by on code you are not changing.

## Writing code here

- **Tests live next to the code** in an inline `#[cfg(test)] mod tests`. Names are full sentences in snake_case
  (`a_click_needs_press_and_release_on_the_same_element`). Test behavior through `TestHost` (click, hover, type,
  `scene()`), not by reaching into private state. Never require a window or a GPU in a test.
- **Every behavior change ships with a test that fails without it.** A bug fix starts with the failing test.
- **A new window-system capability** (clipboard, cursor, dialogs, maximize, …) goes through `Platform` and `Cx` in
  `src/shell.rs`, is implemented by winit or by `src/macos/` when AppKit is needed, is recorded by the test
  platform in `src/testing.rs`, and gets a `TestHost` accessor so tests can observe it. `Cx::toggle_maximized` is a
  small example of the shape.
- **A new public API**: implement it in its module, re-export it from `src/lib.rs`, document it with `///`
  (module docs use `//!`), and add an example under `examples/` if a user would want to see it work.
- **Docs must build with `-D warnings`.** Ambiguous intra-doc links fail CI (use `` [`crate::icon()`] `` for the
  function, `mod@` for the module).
- **Errors** use `crate::Error` / `crate::Result`; add context with the `err("context")` helper.
- **`unsafe` stays under `src/macos*`**, with a comment saying why it is sound.
- **OS code lives in one module per system** and is called as `crate::os`, chosen only in `src/lib.rs`. Do not
  branch on "macOS or not" elsewhere. The platform-independent API must keep compiling and testing without it.
- **Optional features** (`snapshot`, `svg`) stay optional: code behind them uses `#[cfg(feature = "…")]` and the
  default build must not depend on their crates.
- **Dependencies**: do not add one for something a few lines of std or an existing dependency can do. Ask first.
- **Public API changes are breaking changes** (rename, remove, change a signature or behavior). Mark them `!`.
- Keep the diff small and on topic. No unrelated refactors, renames or reformatting.

## Workflow

1. Branch from `main`: `feat/…`, `fix/…`, `docs/…`, `chore/…`. Never push to `main` directly.
2. One logical change per PR. Implement with its tests (and example/docs if user-facing).
3. Run the four commands above.
4. Commit and **title the PR** with Conventional Commits (`feat: …`, `fix: …`, `feat!: …` for breaking).
   The commits that reach `main` decide the next version and the changelog (see CONTRIBUTING.md).
5. Open the PR against `main`; CI (`test`, `pr-title`) must pass.

## Do not

- Edit `version` in `Cargo.toml`, `Cargo.lock` version entries for this crate, or `CHANGELOG.md`: release-please owns them.
- Bump to `1.0.0`. Only the maintainer declares that.
- Commit `target/`, personal settings (`.claude/settings.local.json`, `CLAUDE.local.md`), local paths or secrets.
- Add tool- or person-specific config to the repo. Keep agent files generic so any contributor and any tool can use them.
