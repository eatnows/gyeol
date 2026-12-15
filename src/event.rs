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
        /// Text this key press types (never control characters). Ignore it while a shortcut modifier is held.
        text: Option<String>,
        repeat: bool,
    },
    KeyUp {
        key: Key,
    },
    Ime(Ime),
    /// The set of held modifier keys changed (`Shift`, `Ctrl`, `Alt` or `Cmd` went down or up). The payload is
    /// the new state, and [`Cx::modifiers`](crate::Cx::modifiers) already holds it when this arrives. Use it
    /// to react to a modifier on its own, which no [`Event::KeyDown`] reports.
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

    #[test]
    fn key_up_reaches_the_view() {
        struct Keys(Vec<Key>);
        impl View for Keys {
            fn view(&self, _: &mut Cx) -> Element<Self> {
                div()
            }
            fn event(&mut self, event: &Event, _: &mut Cx) {
                if let Event::KeyUp { key } = event {
                    self.0.push(key.clone());
                }
            }
        }
        let mut host = TestHost::new(Keys(Vec::new()), (100., 100.));
        host.key_up(Key::Named(NamedKey::F5));
        assert_eq!(host.state().0, vec![Key::Named(NamedKey::F5)]);
    }
}
