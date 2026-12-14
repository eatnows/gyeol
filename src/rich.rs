//! Inline rich text: one text element whose runs differ in weight, slant, color and decoration.
use std::borrow::Cow;

use crate::{element::Cursor, scene::Color};

/// One run of a [`rich_text`](crate::rich_text): its text plus how it differs from the text around it.
///
/// What a span leaves unset it inherits from the element (size, family, weight, color). Line breaking,
/// measuring and hit testing treat all spans as one text, so a word may wrap in the middle of a span.
///
/// ```
/// use gyeol::Span;
/// let _ = [Span::new("Run "), Span::new("cargo test").family("Menlo"), Span::new(" first").bold()];
/// ```
///
/// Each span carries its own [`Decoration`] and [`Cursor`], so the look of links and code chips is the
/// app's to decide.
///
/// Build spans with [`Span::new`] and the builder methods; the struct is `#[non_exhaustive]` so that
/// later versions can add fields without breaking callers.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Span {
    /// The run's characters.
    pub text: String,
    /// CSS-style weight (`1..=1000`); the element's weight when `None`.
    pub weight: Option<u16>,
    /// Slanted, on top of an italic element.
    pub italic: bool,
    /// A font family by name, from a literal or looked up at run time (a user's chosen code font);
    /// the element's family when `None`.
    pub family: Option<Cow<'static, str>>,
    /// Text color; the element's when `None`.
    pub color: Option<Color>,
    /// Fills the area behind the run (an inline code chip, a highlight).
    pub background: Option<Color>,
    /// A line under the run, in its text color.
    pub underline: bool,
    /// A line through the run, in its text color.
    pub strike: bool,
    /// What [`Element::on_span_click`](crate::Element::on_span_click) reports when this run is
    /// clicked: an app-chosen number (an index into its own list of links, a hash of the target).
    /// Only the primary (left) button clicks a span, and only a press and release on the same run
    /// count. Runs without an id are not clickable.
    pub id: Option<u64>,
    /// The mouse cursor over a clickable run (one with an `id`); [`Cursor::Pointer`] when `None`. It
    /// applies only while the element's own cursor is the default: an element that sets a cursor
    /// keeps it over its runs.
    pub cursor: Option<Cursor>,
    /// Where this run's lines and background sit.
    pub decoration: Decoration,
}

/// Where the lines and the background of a [`Span`] are drawn, in em: multiples of the text size, so
/// they scale with it. The default is a thin underline just below the baseline, a strikethrough
/// through the x-height and a background a little shorter than the line.
///
/// The fields are public and the struct is deliberately not `#[non_exhaustive]`, so that
/// `Decoration { thickness: 0.1, ..Decoration::default() }` works; a new field would be a breaking
/// change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decoration {
    /// Thickness of underline and strikethrough (never thinner than one pixel).
    pub thickness: f32,
    /// How far an underline sits below the baseline.
    pub underline_offset: f32,
    /// How far a strikethrough sits above the baseline.
    pub strike_offset: f32,
    /// Height of the background, centered on the line (never taller than the line).
    pub background_height: f32,
}

impl Default for Decoration {
    fn default() -> Decoration {
        Decoration {
            thickness: 1. / 14.,
            underline_offset: 0.12,
            strike_offset: 0.3,
            background_height: 1.2,
        }
    }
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
            cursor: None,
            decoration: Decoration::default(),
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
    pub fn family(mut self, family: impl Into<Cow<'static, str>>) -> Span {
        self.family = Some(family.into());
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

    /// The mouse cursor over this run when it is clickable, that is when it has an [`id`](Span::id)
    /// (a hand by default). Ignored when the element sets a cursor of its own.
    pub fn cursor(mut self, cursor: Cursor) -> Span {
        self.cursor = Some(cursor);
        self
    }

    /// Places this run's lines and background (see [`Decoration`]).
    pub fn decoration(mut self, decoration: Decoration) -> Span {
        self.decoration = decoration;
        self
    }
}

/// The text of `spans`, one after the other.
pub(crate) fn concat(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}
