# Changelog

## [0.3.0](https://github.com/eatnows/gyeol/compare/v0.2.0...v0.3.0) (2026-12-14)


### ⚠ BREAKING CHANGES

* EnterKey is #[non_exhaustive], so an exhaustive match on it needs a wildcard arm. TextInput::emacs_keys is renamed to is_emacs_keys.
* InputStyle can no longer be built with a struct literal outside the crate; use InputStyle::new and the builder methods.
* scene::Text has a new `spans` field and is #[non_exhaustive], so code that builds it with a struct literal or matches it exhaustively no longer compiles (use Text::new or Text::rich). Span is new in this change set and is #[non_exhaustive] too; its `family` is Option<Cow<'static, str>>. The release PR title must be `feat!:`.

### Features

* add a multiline mode to TextInput ([6c3d4d7](https://github.com/eatnows/gyeol/commit/6c3d4d7ba02e03c625e62ffd025bdb5a66c75c40))
* add Cx::is_scrolled_to_end and Cx::scroll_to_end for follow-the-end logs ([c99fd02](https://github.com/eatnows/gyeol/commit/c99fd02789b81cdbc1023be14fabf6f64a8a6326))
* add Cx::start_window_drag for app-drawn title bars ([f1663c1](https://github.com/eatnows/gyeol/commit/f1663c1517d7944296f62c3851ad4eb875465f15))
* add inline rich text spans ([02ff233](https://github.com/eatnows/gyeol/commit/02ff2330041da78ce29724c0e855476aefce03b2))
* let scroll_to_end win over a reveal and document the new rich text API ([6d4371f](https://github.com/eatnows/gyeol/commit/6d4371fb924da6d6936d3652570adc51bd0bf6cb))
* make EnterKey non_exhaustive and name the emacs getter is_emacs_keys ([8366f0a](https://github.com/eatnows/gyeol/commit/8366f0addafc28dd20ee048096fdb29dc99cbd34))
* make InputStyle non_exhaustive ([c6acf31](https://github.com/eatnows/gyeol/commit/c6acf3116af4002fb54c5e0a93321873cebd78bb))
* make span look and scroll-to-end independent of the previous frame ([c0c0620](https://github.com/eatnows/gyeol/commit/c0c0620648d10cd9ba5aafab3fcfb2c88a028ea5))
* move TextInput to line start and end with Ctrl+A and Ctrl+E on macOS ([79d27d7](https://github.com/eatnows/gyeol/commit/79d27d75d35e40a869a0e0ddbfa91a09aeab7728))


### Bug Fixes

* apply scroll requests made in tick and match span clicks by span ([2ac8ca7](https://github.com/eatnows/gyeol/commit/2ac8ca74670e8f63343a5230e7714733196b2c3e))
* redraw a multiline TextInput once its layout width is known ([7b7bb2f](https://github.com/eatnows/gyeol/commit/7b7bb2f458186db9a6ec7a20b2d18c2115b0ede6))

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
