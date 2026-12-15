//! Shows the last key pressed and the modifiers held: function and system keys arrive as named keys,
//! and pressing or releasing Shift, Ctrl, Alt or Cmd on its own arrives as `Event::ModifiersChanged` (and as
//! a key event with `Key::Other`, whose position says whether it was the left or the right one).
//! The "Position" line is the key by where it sits, whatever the layout: switch to a Korean or Dvorak layout
//! and the letter changes but the position does not, and the left and right modifier keys differ.
//!
//!     cargo run --example keys
use gyeol::{
    Cx, Element, Event, Key, Modifiers, PhysicalKey, View, WindowOptions, div, run_view_with, text,
};

#[derive(Default)]
struct Keys {
    held: Modifiers,
    last: String,
    position: String,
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

fn position(physical: PhysicalKey) -> String {
    match physical {
        PhysicalKey::Code(code) => format!("{code:?}"),
        _ => "unidentified".into(),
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
            .child(text(format!("Position: {}", self.position)).text_size(22.))
    }

    fn event(&mut self, event: &Event, _cx: &mut Cx) {
        match event {
            Event::ModifiersChanged(m) => self.held = *m,
            Event::KeyDown {
                key: Key::Named(named),
                physical,
                ..
            } => {
                self.last = format!("{named:?}");
                self.position = position(*physical);
            }
            Event::KeyDown {
                key: Key::Char(c),
                physical,
                ..
            } => {
                self.last = format!("{c:?}");
                self.position = position(*physical);
            }
            // Keys without a name are Key::Other, but a modifier pressed on its own still says which one.
            Event::KeyDown { physical, .. } => self.position = position(*physical),
            _ => {}
        }
    }
}

fn main() {
    let options = WindowOptions::new("gyeol keys").size(480., 240.);
    if let Err(e) = run_view_with(options, Keys::default()) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gyeol::{KeyCode, NamedKey, testing::TestHost};

    #[test]
    fn it_shows_a_function_key_and_the_modifiers_held() {
        let mut h = TestHost::new(Keys::default(), (480., 240.));
        h.key(Key::Named(NamedKey::F5), None);
        h.modifiers_changed(Modifiers {
            shift: true,
            logo: true,
            ..Default::default()
        });
        assert!(h.scene().texts().any(|t| t.content == "Last key: F5"));
        assert!(h.scene().texts().any(|t| t.content == "Held: Shift + Cmd"));
    }

    #[test]
    fn it_shows_the_key_position_under_another_layout() {
        let mut h = TestHost::new(Keys::default(), (480., 240.));
        h.key_with(
            Key::Char("ㅁ".into()),
            PhysicalKey::Code(KeyCode::KeyA),
            Some("ㅁ"),
        );
        assert!(h.scene().texts().any(|t| t.content == "Last key: \"ㅁ\""));
        assert!(h.scene().texts().any(|t| t.content == "Position: KeyA"));
    }

    #[test]
    fn it_tells_the_right_shift_key_from_the_left() {
        let mut h = TestHost::new(Keys::default(), (480., 240.));
        h.key_with(Key::Other, PhysicalKey::Code(KeyCode::ShiftRight), None);
        assert!(
            h.scene()
                .texts()
                .any(|t| t.content == "Position: ShiftRight")
        );
    }
}
