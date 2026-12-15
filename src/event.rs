//! Input events, independent of the windowing library.

/// Which modifier keys are held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Cmd on macOS, the Windows key elsewhere.
    pub logo: bool,
}

impl Modifiers {
    /// The platform's shortcut modifier: Cmd on macOS, Ctrl elsewhere.
    pub fn command(self) -> bool {
        if cfg!(target_os = "macos") {
            self.logo
        } else {
            self.ctrl
        }
    }
}

/// Moves `held` to `new` and returns the [`Event::ModifiersChanged`] to deliver, or `None` when nothing
/// changed. The shell and [`TestHost`](crate::testing::TestHost) both decide this here, so they agree: the
/// state is updated before the event goes out, and an unchanged set sends nothing.
pub(crate) fn modifiers_event(held: &mut Modifiers, new: Modifiers) -> Option<Event> {
    if *held == new {
        return None;
    }
    *held = new;
    Some(Event::ModifiersChanged(new))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Other(u16),
}

/// How far the wheel or trackpad moved. Positive `y` scrolls content up (towards its start).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollDelta {
    /// Notched wheels report lines.
    Lines(f32, f32),
    /// Trackpads report logical pixels.
    Pixels(f32, f32),
}

/// A key that has no text of its own.
///
/// Non-exhaustive: more keys may be added, so `match` it with a wildcard arm. Keys not listed here (and the
/// modifier keys themselves, see [`Event::ModifiersChanged`]) arrive as [`Key::Other`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NamedKey {
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    /// Not present on Mac keyboards.
    PrintScreen,
    /// Not present on Mac keyboards.
    ContextMenu,
    /// Not present on Mac keyboards.
    Pause,
    /// Not present on Mac keyboards.
    ScrollLock,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// A key that produces text, as the layout labels it (`"a"`, `"1"`, `" "`).
    Char(String),
    Named(NamedKey),
    Other,
}

/// A key by where it sits on the keyboard, whatever the layout or input language says it types.
///
/// [`Key`] answers "what does this key mean now" (`"ㅁ"` under a Korean layout, `"q"` under AZERTY where QWERTY
/// has `"a"`); a `KeyCode` answers "which key was it". Use it when the position matters (WASD movement, a
/// shortcut that must stay on the same key in every layout) or to tell the left and right modifier keys apart.
///
/// Names and meaning follow the web's `KeyboardEvent.code`, with one difference: the Cmd / Windows key is
/// `SuperLeft` / `SuperRight` (the web calls it `MetaLeft` / `MetaRight`). Letter and symbol keys are named for
/// their place on a US keyboard, so `KeyA` is the key right of Caps Lock even where it is labelled `Q` or `ㅁ`.
/// `Lang1` and `Lang2` are the Hangul/Eisu/Kana keys, which only some keyboards have, and `IntlBackslash`,
/// `IntlRo` and `IntlYen` exist on ISO and JIS keyboards only.
///
/// On macOS the system reports fewer keys than this list names, because the list also serves other keyboards
/// and platforms. These arrive as [`PhysicalKey::Unidentified`] there: `Lang1`, `Lang2`, `Convert`,
/// `NonConvert`, `KanaMode`, `IntlRo`, `IntlBackslash`, `NumpadComma`, `ContextMenu`, `PrintScreen`,
/// `ScrollLock` and `Pause`; the Help key is reported as `Insert`. A press of `CapsLock` or
/// `Fn` is not delivered at all. Do not make a shortcut depend only on one of these.
///
/// Non-exhaustive: more keys may be added, so `match` it with a wildcard arm. Keys not listed here (media,
/// browser and launcher keys, `F25` and up, …) arrive as [`PhysicalKey::Unidentified`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyCode {
    // Letters, digits and symbols, named for their US position.
    KeyA,
    KeyB,
    KeyC,
    KeyD,
    KeyE,
    KeyF,
    KeyG,
    KeyH,
    KeyI,
    KeyJ,
    KeyK,
    KeyL,
    KeyM,
    KeyN,
    KeyO,
    KeyP,
    KeyQ,
    KeyR,
    KeyS,
    KeyT,
    KeyU,
    KeyV,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Backquote,
    Backslash,
    BracketLeft,
    BracketRight,
    Comma,
    Equal,
    Minus,
    Period,
    Quote,
    Semicolon,
    Slash,
    IntlBackslash,
    IntlRo,
    IntlYen,
    // Whitespace and control.
    Backspace,
    CapsLock,
    ContextMenu,
    Enter,
    Space,
    Tab,
    Escape,
    // Modifiers. `SuperLeft` / `SuperRight` are Cmd on macOS and the Windows key elsewhere.
    ShiftLeft,
    ShiftRight,
    ControlLeft,
    ControlRight,
    AltLeft,
    AltRight,
    SuperLeft,
    SuperRight,
    Fn,
    // Input-method keys.
    Lang1,
    Lang2,
    Convert,
    NonConvert,
    KanaMode,
    // Navigation and editing.
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Help,
    // Number pad.
    NumLock,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    NumpadAdd,
    NumpadSubtract,
    NumpadMultiply,
    NumpadDivide,
    NumpadDecimal,
    NumpadEnter,
    NumpadEqual,
    NumpadComma,
    // System and function keys. Not all of them exist on a Mac keyboard.
    PrintScreen,
    ScrollLock,
    Pause,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
}

/// The key that was pressed, by position: see [`KeyCode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhysicalKey {
    /// A key in the [`KeyCode`] list.
    Code(KeyCode),
    /// The key has no [`KeyCode`]: it is not in the list, the system did not say which key it was, or the
    /// event comes from a source that has no physical key (such as [`TestHost::key`](crate::testing::TestHost::key)).
    Unidentified,
}

/// Input-method (IME) composition, e.g. Korean syllables being assembled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ime {
    /// The text being composed, shown provisionally. Empty means the composition ended.
    /// `cursor` is a byte range inside `text`, if the input method reports one.
    Preedit {
        text: String,
        cursor: Option<(usize, usize)>,
    },
    /// Finished text to insert.
    Commit(String),
}

/// The operating system's light/dark preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemTheme {
    Light,
    Dark,
}

/// Non-exhaustive: more events may be added, so `match` it with a wildcard arm.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Event {
    MouseMoved {
        pos: (f32, f32),
    },
    MousePressed {
        button: MouseButton,
        pos: (f32, f32),
        click_count: u32,
    },
    MouseReleased {
        button: MouseButton,
        pos: (f32, f32),
    },
    Scroll {
        delta: ScrollDelta,
        pos: (f32, f32),
    },
    KeyDown {
        key: Key,
        /// The same key by position, whatever the layout: `KeyA` for `Key::Char("ㅁ")` under a Korean layout.
        /// A modifier key pressed on its own arrives as `Key::Other` with its code (`ShiftLeft`, …).
        physical: PhysicalKey,
        /// Text this key press types (never control characters). Ignore it while a shortcut modifier is held.
        text: Option<String>,
        repeat: bool,
    },
    KeyUp {
        key: Key,
        /// The key by position, as in [`Event::KeyDown`].
        physical: PhysicalKey,
    },
    Ime(Ime),
    /// The set of held modifier keys changed (`Shift`, `Ctrl`, `Alt` or `Cmd` went down or up). The payload is
    /// the new state, and [`Cx::modifiers`](crate::Cx::modifiers) already holds it when this arrives. Use it
    /// to react to a modifier on its own: the key events for a modifier (`Key::Other`, see
    /// [`PhysicalKey`]) are the system's best guess at press and release, while this is the reliable state.
    ModifiersChanged(Modifiers),
    /// The window gained or lost keyboard focus.
    FocusChanged(bool),
    /// The operating system switched between light and dark.
    ThemeChanged(SystemTheme),
    /// A system display accessibility option changed, such as macOS's Reduce Transparency or Reduce Motion
    /// (see [`Cx::reduce_transparency`](crate::Cx::reduce_transparency) and
    /// [`Cx::prefers_reduced_motion`](crate::Cx::prefers_reduced_motion)); read the options again.
    DisplayOptionsChanged,
    /// Files were dropped on the window. Several files dropped together arrive as one event.
    FilesDropped(Vec<std::path::PathBuf>),
    /// Files are being dragged over the window (`true`), or the drag left or ended (`false`).
    FilesHovered(bool),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cx, Element, View, div, testing::TestHost};

    #[derive(Default)]
    struct Watcher {
        seen: Vec<(Modifiers, Modifiers)>,
    }

    impl View for Watcher {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div()
        }

        fn event(&mut self, event: &Event, cx: &mut Cx) {
            if let Event::ModifiersChanged(m) = event {
                self.seen.push((*m, cx.modifiers));
            }
        }
    }

    #[test]
    fn a_view_hears_modifier_changes_with_the_same_value_in_cx() {
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let mut host = TestHost::new(Watcher::default(), (100., 100.));
        host.modifiers_changed(shift);
        assert_eq!(host.state().seen, vec![(shift, shift)]);
        host.modifiers_changed(shift);
        assert_eq!(
            host.state().seen.len(),
            1,
            "the same set again is not a change"
        );
        host.modifiers_changed(Modifiers::default());
        assert_eq!(
            host.state().seen[1],
            (Modifiers::default(), Modifiers::default())
        );
    }

    #[test]
    fn set_modifiers_alone_does_not_notify_the_view() {
        let mut host = TestHost::new(Watcher::default(), (100., 100.));
        host.set_modifiers(Modifiers {
            shift: true,
            ..Default::default()
        });
        assert!(host.state().seen.is_empty());
    }

    #[test]
    fn an_unchanged_set_of_modifiers_sends_nothing_and_a_change_updates_first() {
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let mut held = Modifiers::default();
        assert_eq!(modifiers_event(&mut held, Modifiers::default()), None);
        assert_eq!(
            modifiers_event(&mut held, shift),
            Some(Event::ModifiersChanged(shift))
        );
        assert_eq!(held, shift, "the held state is already the new one");
        assert_eq!(modifiers_event(&mut held, shift), None, "same set again");
    }

    /// Records the keys and positions of every key event.
    #[derive(Default)]
    struct Presses(Vec<(bool, Key, PhysicalKey)>);
    impl View for Presses {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div()
        }
        fn event(&mut self, event: &Event, _: &mut Cx) {
            match event {
                Event::KeyDown { key, physical, .. } => self.0.push((true, key.clone(), *physical)),
                Event::KeyUp { key, physical } => self.0.push((false, key.clone(), *physical)),
                _ => {}
            }
        }
    }

    #[test]
    fn key_up_reaches_the_view() {
        let mut host = TestHost::new(Presses::default(), (100., 100.));
        host.key_up(Key::Named(NamedKey::F5));
        assert_eq!(
            host.state().0,
            vec![(false, Key::Named(NamedKey::F5), PhysicalKey::Unidentified)]
        );
    }

    #[test]
    fn physical_keys_follow_the_key_position_not_the_layout() {
        let mut host = TestHost::new(Presses::default(), (100., 100.));
        let a = PhysicalKey::Code(KeyCode::KeyA);
        // The key right of Caps Lock under a Korean layout, and under AZERTY (where it types "q").
        host.key_with(Key::Char("ㅁ".into()), a, Some("ㅁ"));
        host.key_with(Key::Char("q".into()), a, Some("q"));
        assert_eq!(
            host.state().0,
            vec![
                (true, Key::Char("ㅁ".into()), a),
                (true, Key::Char("q".into()), a)
            ]
        );
    }

    #[test]
    fn key_up_carries_the_physical_key() {
        let mut host = TestHost::new(Presses::default(), (100., 100.));
        let shift = PhysicalKey::Code(KeyCode::ShiftRight);
        host.key_with(Key::Other, shift, None);
        host.key_up_with(Key::Other, shift);
        assert_eq!(
            host.state().0,
            vec![(true, Key::Other, shift), (false, Key::Other, shift)]
        );
    }

    #[test]
    fn plain_key_helpers_report_an_unidentified_physical_key() {
        let mut host = TestHost::new(Presses::default(), (100., 100.));
        host.key(Key::Char("a".into()), Some("a"));
        host.key_up(Key::Char("a".into()));
        assert!(
            host.state()
                .0
                .iter()
                .all(|(_, _, p)| *p == PhysicalKey::Unidentified)
        );
        assert_eq!(host.state().0.len(), 2);
    }
}
