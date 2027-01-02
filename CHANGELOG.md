# Changelog

## [0.14.0](https://github.com/eatnows/gyeol/compare/v0.13.0...v0.14.0) (2027-01-02)


### ⚠ BREAKING CHANGES

* **input:** Style gains text_line_height, so a Style literal or pattern that names every field no longer compiles.

### Features

* **input:** set the line height of text fields and text ([a6eb25e](https://github.com/eatnows/gyeol/commit/a6eb25ee6dc8d25753ff98814e4e802ae91b590d))

## [0.13.0](https://github.com/eatnows/gyeol/compare/v0.12.0...v0.13.0) (2027-01-02)


### Features

* wake the UI thread for background results while the window is hidden ([406bfb8](https://github.com/eatnows/gyeol/commit/406bfb8a2034066b4f0cab229b36b3eb73532bd6))


### Bug Fixes

* deliver a wake once per turn of the event loop ([d1d56fe](https://github.com/eatnows/gyeol/commit/d1d56feeb1c537cc13de7650a1b6ad58522662fc))

## [0.12.0](https://github.com/eatnows/gyeol/compare/v0.11.2...v0.12.0) (2026-12-30)


### ⚠ BREAKING CHANGES

* **view:** Enter and Space no longer call `on_click` on an element that got its focus from a mouse click.

### Bug Fixes

* **view:** press a focused element with Enter or Space only after Tab ([700ccf0](https://github.com/eatnows/gyeol/commit/700ccf035d7cf188063856aa205ad60939b75ea9))

## [0.11.2](https://github.com/eatnows/gyeol/compare/v0.11.1...v0.11.2) (2026-12-30)


### Bug Fixes

* give Korean text the lines it was measured with in any font ([2478756](https://github.com/eatnows/gyeol/commit/2478756e9a059b095448caa79032cff0ef212b62))
* keep the spaces a line has room for where cosmic-text does not break ([ef5b3b5](https://github.com/eatnows/gyeol/commit/ef5b3b572736fcaada85c3dfead696349a454063))
* **text:** empty the glyph atlas into a fresh texture ([a61db2e](https://github.com/eatnows/gyeol/commit/a61db2ec82f86f9bc7e676df2592cd258c36da3d))
* **text:** keep drawing new glyphs once the glyph atlas fills up ([4f4f30f](https://github.com/eatnows/gyeol/commit/4f4f30f94b97ecd4375ac9c6eeee0f517ad5a231))
* wrap spaced Korean text between words, not between syllables ([7c1a524](https://github.com/eatnows/gyeol/commit/7c1a52443496d76a49b6e397bef0852c6e43d43a))

## [0.11.1](https://github.com/eatnows/gyeol/compare/v0.11.0...v0.11.1) (2026-12-30)


### Bug Fixes

* **text:** make room for every line of unwrapped text ([9c9a876](https://github.com/eatnows/gyeol/commit/9c9a876b21d22d50b75f167f964dc5c4192d64bc))
* **text:** make the width of text with line breaks its longest line ([137e1af](https://github.com/eatnows/gyeol/commit/137e1af64856039e49ba6e6a2e6c08df3f8e90cb))
* **text:** measure wrapped text at the width it is drawn at ([0c1c482](https://github.com/eatnows/gyeol/commit/0c1c482784e4816b841b1f02ff073b45ccab469f))

## [0.11.0](https://github.com/eatnows/gyeol/compare/v0.10.0...v0.11.0) (2026-12-27)


### ⚠ BREAKING CHANGES

* **shell:** `Platform` is gone from the public API. Apps reach the window system through the methods of `Cx`, as before; tests observe it through `testing::TestHost`.
* **renderer:** `Renderer`, `Acquired` and the `renderer` module are gone from the public API. To draw without a window, use `snapshot::scene` or `snapshot::view`. They draw over a checkerboard by default; pass `Background::Transparent` to `scene_with` or `view_with` to keep the alpha channel, which is straight, not premultiplied. Each call sets up the GPU anew. Windows are opened with `run` or `run_view`; drawing into a winit window of your own is no longer possible.
* **view:** `Cursor` no longer converts into `winit::window::CursorIcon`. Match on `Cursor` where a winit cursor is needed.

### Features

* **renderer:** hide Renderer and Acquired ([2952685](https://github.com/eatnows/gyeol/commit/29526855fc6608412eef7d9f02da64a62e69bedf))
* **shell:** hide the Platform trait ([1c99593](https://github.com/eatnows/gyeol/commit/1c9959364c82635e25f7a1fc46d399b493ee38a6))
* **view:** stop converting Cursor into winit's CursorIcon ([7a825f8](https://github.com/eatnows/gyeol/commit/7a825f80e2424702cf0e1fb1266b21b17ae24842))


### Bug Fixes

* **text:** ignore the metrics of fonts whose em is zero ([6694a70](https://github.com/eatnows/gyeol/commit/6694a70ee9a6ac32d8faa351cf79a0bffc266533))
* **text:** keep the baseline the same whatever the script ([c17880f](https://github.com/eatnows/gyeol/commit/c17880fe789f7b2d1b4f7de44e39073a08c20972))
* **text:** take the baseline from symbol fonts too ([67fa19a](https://github.com/eatnows/gyeol/commit/67fa19aa7fd6e5e4416dab5bd1951470e8415451))

## [0.10.0](https://github.com/eatnows/gyeol/compare/v0.9.0...v0.10.0) (2026-12-26)


### Features

* read pen pressure, tilt and the eraser on Windows ([7d79249](https://github.com/eatnows/gyeol/commit/7d792493dbba65244586b09a7df7ba6d6ab39cdf))


### Bug Fixes

* do not show where the spaces of a masked field are ([e0e4602](https://github.com/eatnows/gyeol/commit/e0e460296a1a494387f22b9a1bff554b0428b128))

## [0.9.0](https://github.com/eatnows/gyeol/compare/v0.8.2...v0.9.0) (2026-12-26)


### Features

* color ranges of a text input's text ([bb36927](https://github.com/eatnows/gyeol/commit/bb369274e38e4382ef3bf9ebaa2d8482f7f23b7b))


### Bug Fixes

* stop Ctrl+Right at the next word on Windows ([65e55a6](https://github.com/eatnows/gyeol/commit/65e55a6847042e79efcd356466ec493e1cde39d8))


### Performance Improvements

* lay a text input out once however many marks it has ([1a5f36b](https://github.com/eatnows/gyeol/commit/1a5f36b8e8fe9b7df32595cd74d25cd14cc6d847))

## [0.8.2](https://github.com/eatnows/gyeol/compare/v0.8.1...v0.8.2) (2026-12-23)


### Bug Fixes

* build on Intel Macs ([011efaa](https://github.com/eatnows/gyeol/commit/011efaa2948c68f8929ceabfee5ad28e93ebbf8c))

## [0.8.1](https://github.com/eatnows/gyeol/compare/v0.8.0...v0.8.1) (2026-12-23)


### Bug Fixes

* give the unsupported systems' save dialog its window argument ([35c26f3](https://github.com/eatnows/gyeol/commit/35c26f39533dbd34f0c8895b01ae5bf2ea6edffc))

## [0.8.0](https://github.com/eatnows/gyeol/compare/v0.7.0...v0.8.0) (2026-12-23)


### Features

* let touch and pen act as the mouse on Windows ([a841360](https://github.com/eatnows/gyeol/commit/a84136006c216a364611d8406aedcb9f80fbe431))
* open the system's file dialogs on Windows ([29460e8](https://github.com/eatnows/gyeol/commit/29460e88a57289f155583ec4c409b315d54cca7b))
* report reduced motion and transparency on Windows ([d0b4d36](https://github.com/eatnows/gyeol/commit/d0b4d36223ffeee93ce9b53e6e9cb0f73b690123))
* support transparent windows, appearance and the system font on Windows ([83d7cec](https://github.com/eatnows/gyeol/commit/83d7cec35e3b5c4bdeab9c923cf82918b2938b02))


### Bug Fixes

* move and delete by words with Ctrl in Windows text fields ([e101d81](https://github.com/eatnows/gyeol/commit/e101d81dcfc575ae5d2ab6c7e5a7129e49179226))


### Performance Improvements

* read the system font list once per process ([124143a](https://github.com/eatnows/gyeol/commit/124143a8a6821f66b299fcb512ef7e4886922a38))

## [0.7.0](https://github.com/eatnows/gyeol/compare/v0.6.0...v0.7.0) (2026-12-21)


### Features

* let a scroll container keep the wheel to itself ([adf9a5f](https://github.com/eatnows/gyeol/commit/adf9a5fc96b3fb189168c882b2aca8b1b33fa659))

## [0.6.0](https://github.com/eatnows/gyeol/compare/v0.5.0...v0.6.0) (2026-12-15)


### ⚠ BREAKING CHANGES

* **event:** Event::KeyDown and Event::KeyUp gain a physical field; patterns without .. and code that builds these events must be updated.

### Features

* **event:** report the physical key with every key event ([4228fda](https://github.com/eatnows/gyeol/commit/4228fda83bf890dae5907ad46c2568d0d6b69eb3))

## [0.5.0](https://github.com/eatnows/gyeol/compare/v0.4.0...v0.5.0) (2026-12-15)


### ⚠ BREAKING CHANGES

* `NamedKey` and `Event` are now `#[non_exhaustive]` and have new variants, so exhaustive `match`es on them must add a wildcard arm.

### Features

* **event:** add function and system keys to NamedKey ([e23c242](https://github.com/eatnows/gyeol/commit/e23c2428afbe390e653d5070a424fe57a908e5ca))
* **event:** report modifier changes as Event::ModifiersChanged ([c722d46](https://github.com/eatnows/gyeol/commit/c722d4683b84e12d4803c1fde5e947150dbd8d0b))
* **testing:** add TestHost::key_up and TestHost::modifiers_changed ([3ef7e74](https://github.com/eatnows/gyeol/commit/3ef7e748c1deeb2dffd2d5edbf51e066c59040fc))

## [0.4.0](https://github.com/eatnows/gyeol/compare/v0.3.0...v0.4.0) (2026-12-14)


### ⚠ BREAKING CHANGES

* `Cursor` has a new variant and is `#[non_exhaustive]`, so exhaustive `match`es on it must add a wildcard arm.

### Features

* add Cursor::None to hide the mouse pointer over an element ([647dfc9](https://github.com/eatnows/gyeol/commit/647dfc9239d2290e02c523b90fbe828da4c22207))


### Bug Fixes

* give the pointer back when a hidden element goes away under a still mouse ([87e999a](https://github.com/eatnows/gyeol/commit/87e999afa87b93eafbe3d0899c2f5895ce8be2fa))

## [0.3.0](https://github.com/eatnows/gyeol/compare/v0.2.0...v0.3.0) (2026-12-14)


### ⚠ BREAKING CHANGES

* InputStyle can no longer be built with a struct literal outside the crate; use InputStyle::new and the builder methods.
* scene::Text has a new `spans` field and is #[non_exhaustive], so code that builds it with a struct literal or matches it exhaustively no longer compiles (use Text::new or Text::rich). Span is new in this change set and is #[non_exhaustive] too; its `family` is Option<Cow<'static, str>>.

### Features

* add a multiline mode to TextInput ([6c3d4d7](https://github.com/eatnows/gyeol/commit/6c3d4d7ba02e03c625e62ffd025bdb5a66c75c40))
* add Cx::is_scrolled_to_end and Cx::scroll_to_end for follow-the-end logs ([c99fd02](https://github.com/eatnows/gyeol/commit/c99fd02789b81cdbc1023be14fabf6f64a8a6326))
* add Cx::start_window_drag for app-drawn title bars ([f1663c1](https://github.com/eatnows/gyeol/commit/f1663c1517d7944296f62c3851ad4eb875465f15))
* add inline rich text spans ([02ff233](https://github.com/eatnows/gyeol/commit/02ff2330041da78ce29724c0e855476aefce03b2))
* move TextInput to line start and end with Ctrl+A and Ctrl+E on macOS ([79d27d7](https://github.com/eatnows/gyeol/commit/79d27d75d35e40a869a0e0ddbfa91a09aeab7728))

## [0.2.0](https://github.com/eatnows/gyeol/compare/v0.1.1...v0.2.0) (2026-12-06)


### Features

* add hover tooltips ([527ca88](https://github.com/eatnows/gyeol/commit/527ca88cdecd5c788fae567305584e25301a0867))

## [0.1.1](https://github.com/eatnows/gyeol/compare/v0.1.0...v0.1.1) (2026-12-05)


### Bug Fixes

* enable crates.io publishing ([af41c8a](https://github.com/eatnows/gyeol/commit/af41c8a7a87de21f5938a60b84816e0476ccc2e6))
* update yanked transitive dependencies ([582e6d7](https://github.com/eatnows/gyeol/commit/582e6d7516378bab4528ea34f008de3df60708a9))

## [0.1.0](https://github.com/eatnows/gyeol/compare/v0.0.2...v0.1.0) (2026-12-05)


### ⚠ BREAKING CHANGES

* The project no longer offers the MIT license option for new versions.

### Miscellaneous Chores

* use Apache-2.0 as the project license ([658080f](https://github.com/eatnows/gyeol/commit/658080f2a1bf4a2642fc67cddd13e7a7e63d815c))

## [0.0.2](https://github.com/eatnows/gyeol/compare/gyeol-v0.0.1...gyeol-v0.0.2) (2026-12-05)


### Bug Fixes

* gate release automation on successful CI ([ff0a83f](https://github.com/eatnows/gyeol/commit/ff0a83fe7ce9547f509b33b79f3df673a91766a7))
* handle invalid virtual list row heights ([e92bf38](https://github.com/eatnows/gyeol/commit/e92bf388956d11ee5b4a17f92b94cae7ddef0a4c))
* track identified click targets across layouts ([#6](https://github.com/eatnows/gyeol/issues/6)) ([be5c80f](https://github.com/eatnows/gyeol/commit/be5c80f61e715d687353e6a8ee300911cc5e0117))

## Changelog
