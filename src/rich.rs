//! Inline rich text: one text element whose runs differ in weight, slant, color and decoration.
use crate::scene::Color;

/// One run of a [`rich_text`](crate::rich_text): its text plus how it differs from the text around it.
///
/// What a span leaves unset it inherits from the element (size, family, weight, color). Line breaking,
/// measuring and hit testing treat all spans as one text, so a word may wrap in the middle of a span.
///
/// ```
/// use gyeol::Span;
/// let _ = [Span::new("Run "), Span::new("cargo test").family("Menlo"), Span::new(" first").bold()];
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// The run's characters.
    pub text: String,
    /// CSS-style weight (`1..=1000`); the element's weight when `None`.
    pub weight: Option<u16>,
    /// Slanted, on top of an italic element.
    pub italic: bool,
    /// A font family by name; the element's family when `None`.
    pub family: Option<&'static str>,
    /// Text color; the element's when `None`.
    pub color: Option<Color>,
    /// Fills the area behind the run (an inline code chip, a highlight).
    pub background: Option<Color>,
    /// A line under the run, in its text color.
    pub underline: bool,
    /// A line through the run, in its text color.
    pub strike: bool,
    /// What [`Element::on_span_click`](crate::Element::on_span_click) reports when this run is clicked.
    pub id: Option<u64>,
}

impl Span {
    /// A run of `text` that looks like the text around it.
    pub fn new(text: impl Into<String>) -> Span {
        Span {
            text: text.into(),
            weight: None,
            italic: false,
            family: None,
            color: None,
            background: None,
            underline: false,
            strike: false,
            id: None,
        }
    }

    /// Weight 700.
    pub fn bold(self) -> Span {
        self.weight(700)
    }

    /// A numeric weight such as 500 or 600 (clamped to `1..=1000`).
    pub fn weight(mut self, weight: u16) -> Span {
        self.weight = Some(weight.clamp(1, 1000));
        self
    }

    /// Slants the run.
    pub fn italic(mut self) -> Span {
        self.italic = true;
        self
    }

    /// Sets the font family by name (`"Menlo"` for code).
    pub fn family(mut self, family: &'static str) -> Span {
        self.family = Some(family);
        self
    }

    /// Sets the text color.
    pub fn color(mut self, color: Color) -> Span {
        self.color = Some(color);
        self
    }

    /// Fills the area behind the run with `color`.
    pub fn background(mut self, color: Color) -> Span {
        self.background = Some(color);
        self
    }

    /// Draws a line under the run.
    pub fn underline(mut self) -> Span {
        self.underline = true;
        self
    }

    /// Draws a line through the run.
    pub fn strike(mut self) -> Span {
        self.strike = true;
        self
    }

    /// Makes the run clickable through [`Element::on_span_click`](crate::Element::on_span_click),
    /// which is told `id`.
    pub fn id(mut self, id: u64) -> Span {
        self.id = Some(id);
        self
    }
}

/// The text of `spans`, one after the other.
pub(crate) fn concat(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}
