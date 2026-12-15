//! Shows the last key pressed and the modifiers held: function and system keys arrive as named keys,
//! and pressing or releasing Shift, Ctrl, Alt or Cmd on its own arrives as `Event::ModifiersChanged`.
//!
//!     cargo run --example keys
use gyeol::{Cx, Element, Event, Key, Modifiers, View, WindowOptions, div, run_view_with, text};

#[derive(Default)]
struct Keys {
    held: Modifiers,
    last: String,
}

fn held(m: Modifiers) -> String {
    let names = [
        (m.shift, "Shift"),
        (m.ctrl, "Ctrl"),
        (m.alt, "Alt"),
        (m.logo, "Cmd"),
    ];
    let held: Vec<_> = names
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| *n)
        .collect();
    if held.is_empty() {
        "none".into()
    } else {
        held.join(" + ")
    }
}

impl View for Keys {
    fn view(&self, _: &mut Cx) -> Element<Keys> {
        div()
            .p(32.)
            .gap(10.)
            .child(text("Press F1-F24, Insert, a letter, or a modifier").text_size(15.))
            .child(text(format!("Held: {}", held(self.held))).text_size(22.))
            .child(text(format!("Last key: {}", self.last)).text_size(22.))
    }

    fn event(&mut self, event: &Event, _cx: &mut Cx) {
        match event {
            Event::ModifiersChanged(m) => self.held = *m,
            Event::KeyDown {
                key: Key::Named(named),
                ..
            } => self.last = format!("{named:?}"),
            Event::KeyDown {
                key: Key::Char(c), ..
            } => self.last = format!("{c:?}"),
            // Keys without a name (the modifiers themselves among them) are Key::Other.
            _ => {}
        }
    }
}

fn main() {
    let options = WindowOptions::new("gyeol keys").size(480., 200.);
    if let Err(e) = run_view_with(options, Keys::default()) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gyeol::{NamedKey, testing::TestHost};

    #[test]
    fn it_shows_a_function_key_and_the_modifiers_held() {
        let mut h = TestHost::new(Keys::default(), (480., 200.));
        h.key(Key::Named(NamedKey::F5), None);
        h.modifiers_changed(Modifiers {
            shift: true,
            logo: true,
            ..Default::default()
        });
        assert!(h.scene().texts().any(|t| t.content == "Last key: F5"));
        assert!(h.scene().texts().any(|t| t.content == "Held: Shift + Cmd"));
    }
}
