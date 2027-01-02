//! A multi-line input: a chat composer that grows with its text up to 150 px, then scrolls and follows
//! the caret. Enter sends, Shift+Enter breaks the line (flip `EnterKey` to get the opposite), and Up and
//! Down move between lines. Long lines wrap, Korean included, and the input method composes on any line.
//!
//!     cargo run --example textarea
//!     cargo run --example textarea --features snapshot -- --snapshot out.png [scale]   # headless
use gyeol::{
    Align, Color, Cx, Element, EnterKey, Event, InputChange, InputStyle, TextInput, View, div,
    run_view, text, text_input,
};

const BG: Color = Color::hex(0xf3f5f7);
const SURFACE: Color = Color::hex(0xffffff);
const LINE: Color = Color::hex(0xdce2e8);
const INK: Color = Color::hex(0x14202b);
const DIM: Color = Color::hex(0x4a5866);
const ACCENT: Color = Color::hex(0x2f6fed);

struct Chat {
    composer: TextInput,
    sent: Vec<String>,
    blink: bool,
}

impl Chat {
    fn new() -> Chat {
        let mut composer = TextInput::new();
        composer.set_multiline(true);
        composer.set_enter_key(EnterKey::Submit);
        composer.focus();
        Chat {
            composer,
            sent: vec!["Shift+Enter breaks the line, Enter sends.".into()],
            blink: true,
        }
    }

    #[cfg(feature = "snapshot")]
    /// For snapshots: a long draft with line breaks, part of it selected, and a steady caret.
    fn draft() -> Chat {
        let mut chat = Chat::new();
        chat.blink = false;
        chat.composer.set_text(
            "여러 줄을 쓸 수 있어요.\n줄이 길어지면 입력창 너비에서 줄바꿈되고, 높이가 늘어나다가 150px 에서 멈춘 뒤 스크롤됩니다. Up and Down keep the column.\n\n세 번째 줄",
        );
        chat.composer.move_to("여러 줄을".len(), false);
        chat.composer
            .move_to("여러 줄을 쓸 수 있어요.\n줄이 길어지면".len(), true);
        chat
    }
}

impl View for Chat {
    fn view(&self, cx: &mut Cx) -> Element<Chat> {
        let style = InputStyle::new(15.)
            .color(INK)
            // The same as the sent messages, so a message keeps its shape.
            .line_height(1.5)
            .blink(self.blink)
            .placeholder("Message")
            .selection(ACCENT.with_alpha(0.25))
            .max_height(150.)
            .scrollbar(DIM.with_alpha(0.4));
        let (border, width) = if self.composer.is_focused() {
            (ACCENT, 2.)
        } else {
            (LINE, 1.)
        };
        div()
            .p(20.)
            .gap(12.)
            .h_full()
            .child(
                div()
                    .grow()
                    .gap(8.)
                    .children(self.sent.iter().map(|message| {
                        div()
                            .align_self(Align::End)
                            .max_w(300.)
                            .px(12.)
                            .py(8.)
                            .rounded(14.)
                            .bg(ACCENT)
                            .child(
                                text(message.clone())
                                    .text_size(15.)
                                    .line_height(1.5)
                                    .text_color(Color::hex(0xffffff))
                                    .wrap_text(),
                            )
                    })),
            )
            .child(
                div()
                    .px(12.)
                    .py(10.)
                    .bg(SURFACE)
                    .rounded(12.)
                    .border(width, border)
                    .child(text_input(&self.composer, &style, cx, |s: &mut Chat| {
                        &mut s.composer
                    })),
            )
            .child(
                text("Enter sends · Shift+Enter new line · Up/Down move between lines")
                    .text_size(12.)
                    .text_color(DIM),
            )
    }

    fn event(&mut self, event: &Event, cx: &mut Cx) {
        let change = self.composer.event(event, cx);
        if change == InputChange::Submitted && !self.composer.text().trim().is_empty() {
            self.sent.push(self.composer.text().trim_end().to_string());
            self.composer.clear();
        }
    }

    fn background(&self) -> Color {
        BG
    }
}

fn main() {
    #[cfg(feature = "snapshot")]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let (Some("--snapshot"), Some(path)) = (args.first().map(String::as_str), args.get(1)) {
            let scale = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(2.);
            let image = gyeol::snapshot::view(Chat::draft(), (420., 420.), scale)
                .expect("render the snapshot");
            image.save_png(path).expect("save the png");
            println!("wrote {path} ({}x{})", image.width, image.height);
            return;
        }
    }
    if let Err(e) = run_view("gyeol textarea", Chat::new()) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gyeol::{Key, Modifiers, NamedKey, testing::TestHost};

    fn host() -> TestHost<Chat> {
        let mut h = TestHost::new(Chat::new(), (420., 420.));
        h.frame();
        h
    }

    fn type_str(h: &mut TestHost<Chat>, s: &str) {
        for c in s.chars() {
            let t = c.to_string();
            h.key(Key::Char(t.clone()), Some(&t));
        }
    }

    fn shift_enter(h: &mut TestHost<Chat>) {
        h.set_modifiers(Modifiers {
            shift: true,
            ..Default::default()
        });
        h.key(Key::Named(NamedKey::Enter), None);
        h.set_modifiers(Modifiers::default());
    }

    #[test]
    fn enter_sends_and_shift_enter_breaks_the_line() {
        let mut h = host();
        type_str(&mut h, "one");
        shift_enter(&mut h);
        type_str(&mut h, "two");
        assert_eq!(h.state().composer.text(), "one\ntwo");
        assert_eq!(h.state().sent.len(), 1, "nothing sent yet");
        h.key(Key::Named(NamedKey::Enter), None);
        assert_eq!(h.state().sent.last().map(String::as_str), Some("one\ntwo"));
        assert!(h.state().composer.is_empty(), "the composer is cleared");
    }

    #[test]
    fn the_composer_stops_growing_at_150_px() {
        let mut h = host();
        let composer_height = |h: &TestHost<Chat>| {
            h.scene()
                .quads()
                .find(|q| q.background == SURFACE)
                .map(|q| q.bounds.h)
                .expect("the composer's box")
        };
        let one_line = composer_height(&h);
        for _ in 0..12 {
            type_str(&mut h, "x");
            shift_enter(&mut h);
        }
        h.frame();
        h.frame();
        let grown = composer_height(&h);
        assert!(
            grown > one_line,
            "it grew with its text: {one_line} -> {grown}"
        );
        // 150 px of text plus the box's padding and border.
        assert!(
            (150. ..=150. + 30.).contains(&grown),
            "and stopped at 150 px of text: {grown}"
        );
    }
}
