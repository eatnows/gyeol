# gyeol

[![crates.io](https://img.shields.io/crates/v/gyeol)](https://crates.io/crates/gyeol) [![docs.rs](https://img.shields.io/docsrs/gyeol)](https://docs.rs/gyeol) [![CI](https://img.shields.io/github/actions/workflow/status/eatnows/gyeol/ci.yml?branch=main&label=CI)](https://github.com/eatnows/gyeol/actions/workflows/ci.yml) [![License](https://img.shields.io/crates/l/gyeol)](https://github.com/eatnows/gyeol/blob/main/LICENSE-APACHE)

gyeol is an early-stage native UI toolkit for Rust. It combines a declarative view API with
[winit](https://github.com/rust-windowing/winit), [wgpu](https://wgpu.rs),
[cosmic-text](https://github.com/pop-os/cosmic-text), and [taffy](https://github.com/DioxusLabs/taffy).

**Status:** Experimental; APIs may change. macOS is the main platform. Windows is supported too, except for
a few window options that [`WindowOptions`](src/shell.rs) marks as macOS-only. Other systems have no
platform code yet.

![Settings example showing an editor font-size control and a code preview](docs/images/settings.png)

The [settings example](examples/settings.rs) demonstrates flexbox layout, hover styles, and click
handlers. This image is a headless render of its editor tab; run the example with `-- --editor` to
try it interactively.

## Install

Add gyeol from [crates.io](https://crates.io/crates/gyeol):

```sh
cargo add gyeol
```

See [CHANGELOG.md](CHANGELOG.md) for what changed in each release. Building requires Rust with support
for the 2024 edition and the system's build tools: the Xcode command line tools on macOS, the Visual Studio
Build Tools with C++ on Windows.

## Quick start

The following example displays a counter that increments when clicked:

```rust
use gyeol::{Cx, Element, View, div, run_view, text};

struct Counter {
    count: u32,
}

impl View for Counter {
    fn view(&self, _cx: &mut Cx) -> Element<Self> {
        div().p(24.).child(
            div()
                .id("counter")
                .p(12.)
                .on_click(|state: &mut Counter, _cx| state.count += 1)
                .child(text(format!("Clicked {} times", self.count))),
        )
    }
}

fn main() -> gyeol::Result<()> {
    run_view("Counter", Counter { count: 0 })
}
```

## Examples

From a checkout of the repository:

```sh
cargo run --example hello        # scenes, shapes, and text
cargo run --example settings     # flexbox layout, hover, and click handlers
cargo run --example textinput    # text input, IME composition, and marked text ranges
cargo run --example textarea     # multiline input with a chat composer
cargo run --example rich_text    # styled, clickable text spans
cargo run --example filelist     # virtualized list with 100,000 rows
cargo run --example interaction  # pointer input, overlays, and visual effects
cargo run --example background   # background thread results, also while minimized
```

Optional Cargo features enable additional examples and APIs:

- `svg`: parse and render SVG icons; try `cargo run --example icons --features svg`.
- `snapshot`: render views to PNG without opening a window. Try
  `cargo run --example snapshot --features snapshot -- snapshot.png`. Snapshot rendering still
  requires a compatible GPU.

Browse [`examples/`](examples/) for more, including images, pen input, window effects, and dialogs.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for the development and pull request workflow. To run the
library and example tests locally:

```sh
cargo test --lib --examples --all-features
```

## License

Copyright 2026 eatnows.

Licensed under the [Apache License, Version 2.0](LICENSE-APACHE).
