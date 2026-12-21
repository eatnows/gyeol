# Changelog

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
