//! Inline rich text: one `rich_text()` whose runs differ in weight, slant, color, background and
//! lines (Markdown-like), wrapping as a whole. Click the link spans to see their ids.
//!
//!     cargo run --example rich_text
//!     cargo run --example rich_text --features snapshot -- --snapshot out.png [scale]   # headless
use gyeol::{
    Color, Cx, Decoration, Element, Span, View, WindowOptions, div, rich_text, run_view_with, text,
};

struct Doc {
    last_click: Option<u64>,
}

const INK: Color = Color::hex(0x14202b);
const LINK: Color = Color::hex(0x2f6fed);

/// What a Markdown-ish message would be turned into.
fn spans() -> Vec<Span> {
    let chip = Color::hex(0xe9ebef);
    vec![
        Span::new("Rich text mixes "),
        Span::new("bold").bold(),
        Span::new(", "),
        Span::new("italic").italic(),
        Span::new(", "),
        Span::new("struck").strike().color(Color::hex(0x8a94a0)),
        Span::new(" and "),
        Span::new("cargo test").family("Menlo").background(chip),
        Span::new(
            " in one paragraph, and it wraps across lines like plain text: 한글과 😀 이모지도 ",
        ),
        Span::new("섞어서").bold(),
        Span::new(" 줄바꿈됩니다. See the "),
        Span::new("docs").color(LINK).underline().id(1),
        Span::new(" or the "),
        Span::new("changelog")
            .color(LINK)
            .underline()
            .id(2)
            // Lines and chips are values too: this link has a bolder, lower underline.
            .decoration(Decoration {
                thickness: 0.12,
                underline_offset: 0.2,
                ..Decoration::default()
            }),
        Span::new("."),
    ]
}

impl View for Doc {
    fn view(&self, _cx: &mut Cx) -> Element<Doc> {
        let status = match self.last_click {
            Some(id) => format!("clicked link {id}"),
            None => "click a link".to_string(),
        };
        div()
            .p(20.)
            .gap(12.)
            .child(
                rich_text(spans())
                    .text_size(15.)
                    .text_color(INK)
                    .wrap_text()
                    .on_span_click(|s: &mut Doc, _, id| s.last_click = Some(id)),
            )
            .child(text(status).text_size(13.).text_color(Color::hex(0x8a94a0)))
    }

    fn background(&self) -> Color {
        Color::hex(0xfbfaf7)
    }
}

fn main() {
    #[cfg(feature = "snapshot")]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let (Some("--snapshot"), Some(path)) = (args.first().map(String::as_str), args.get(1)) {
            let scale = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(2.);
            let image = gyeol::snapshot::view(Doc { last_click: None }, (420., 190.), scale)
                .expect("render the snapshot");
            image.save_png(path).expect("save the png");
            println!("wrote {path}");
            return;
        }
    }
    let state = Doc { last_click: None };
    if let Err(e) = run_view_with(
        WindowOptions::new("gyeol rich text").size(420., 190.),
        state,
    ) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gyeol::testing::TestHost;

    #[test]
    fn clicking_a_link_span_is_reported() {
        let mut host = TestHost::new(Doc { last_click: None }, (420., 190.));
        let runs = gyeol::Shaper::new().span_runs(&spans(), 15., Some(380.5));
        let docs = runs.iter().find(|r| r.span == 11).unwrap().rect;
        host.click((20. + docs.x + docs.w / 2., 20. + docs.y + docs.h / 2.));
        assert_eq!(host.state().last_click, Some(1));
    }
}
