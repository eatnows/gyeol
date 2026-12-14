//! Text shaping and measuring. Needs no GPU, so layout code and tests can use it directly.
use std::borrow::Cow;
use std::collections::HashMap;

use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style as FontStyle, Weight, Wrap,
};

use crate::{rich::Span, scene::Rect};

/// How a run of text looks: size plus optional family, weight and slant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    /// A font family by name (`"Menlo"`); the system's default sans-serif when `None` or missing.
    pub family: Option<&'static str>,
    /// CSS-style font weight, `1..=1000` (400 regular, 500 medium, 600 semibold, 700 bold). A font
    /// without that exact weight renders its nearest one; variable fonts render it exactly.
    pub weight: u16,
    pub italic: bool,
}

impl TextStyle {
    pub fn new(size: f32) -> TextStyle {
        TextStyle {
            size,
            family: None,
            weight: 400,
            italic: false,
        }
    }

    pub fn family(mut self, family: &'static str) -> TextStyle {
        self.family = Some(family);
        self
    }

    pub fn bold(self) -> TextStyle {
        self.weight(700)
    }

    /// A numeric weight such as 500 or 600 (clamped to `1..=1000`).
    pub fn weight(mut self, weight: u16) -> TextStyle {
        self.weight = weight.clamp(1, 1000);
        self
    }

    pub fn italic(mut self) -> TextStyle {
        self.italic = true;
        self
    }

    fn key(&self) -> (u32, Option<&'static str>, u16, bool) {
        (self.size.to_bits(), self.family, self.weight, self.italic)
    }
}

impl From<f32> for TextStyle {
    fn from(size: f32) -> TextStyle {
        TextStyle::new(size)
    }
}

type FontKey = (Option<Cow<'static, str>>, u16, bool);

/// Text, style, the wrap width's bits (none: one line) and each span's length and font (none: plain text).
type ShapedKey = (
    String,
    (u32, Option<&'static str>, u16, bool),
    Option<u32>,
    Vec<(usize, FontKey)>,
);

/// Where one span sits on one line of laid-out text, relative to the text's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpanRun {
    /// Index into the spans the text was laid out from.
    pub span: usize,
    /// The line's full height, as wide as the span's glyphs on that line.
    pub rect: Rect,
    /// Distance from the text's top to this line's baseline.
    pub baseline: f32,
}

/// The font a span ends up with: its own choices over the element's.
fn span_font(span: &Span, style: TextStyle) -> FontKey {
    (
        span.family.clone().or(style.family.map(Cow::Borrowed)),
        span.weight.unwrap_or(style.weight),
        style.italic || span.italic,
    )
}

fn attrs((family, weight, italic): &FontKey) -> Attrs<'_> {
    let mut attrs = Attrs::new();
    if let Some(name) = family {
        attrs = attrs.family(Family::Name(name));
    }
    if *weight != 400 {
        attrs = attrs.weight(Weight(*weight));
    }
    if *italic {
        attrs = attrs.style(FontStyle::Italic);
    }
    attrs
}

/// Shapes text with system fonts (with per-script fallback) and answers measuring questions.
///
/// Shaped text is cached while it keeps being used, so measuring the same string many times per
/// frame is cheap.
pub struct Shaper {
    font_system: FontSystem,
    shaped: HashMap<ShapedKey, (Buffer, u64)>,
    frame: u64,
}

impl Default for Shaper {
    fn default() -> Self {
        Self::new()
    }
}

impl Shaper {
    pub fn new() -> Self {
        let mut font_system = FontSystem::new();
        // `fontdb` (which cosmic-text sits on) has no built-in "sans-serif" generic-family alias on
        // macOS, so `TextStyle`'s default (`family: None`, meant to mean "the system's default
        // sans-serif") would otherwise fail to resolve to anything and fall back to whatever
        // arbitrary font the shaper picks next — not the real system UI font. macOS does ship the
        // system font (San Francisco) as a queryable face named "System Font"; point the alias at it.
        #[cfg(target_os = "macos")]
        font_system.db_mut().set_sans_serif_family("System Font");
        Shaper {
            font_system,
            shaped: HashMap::new(),
            frame: 0,
        }
    }

    /// Height of one line of text at `size`.
    pub fn line_height(size: f32) -> f32 {
        (size * 1.4).round()
    }

    /// The size of `text` wrapped to lines at most `max_width` wide: at spaces, or between characters
    /// when a single word is wider than that (so unspaced Korean or CJK text breaks anywhere). Explicit
    /// `\n` start new lines; each line is [`Shaper::line_height`] tall. The width is the longest line.
    pub fn wrapped_size(
        &mut self,
        text: &str,
        style: impl Into<TextStyle>,
        max_width: f32,
    ) -> (f32, f32) {
        self.measure_wrapped(text, &[], style.into(), max_width)
    }

    /// The width of `text` laid out on one line.
    pub fn width(&mut self, text: &str, style: impl Into<TextStyle>) -> f32 {
        self.measure_width(text, &[], style.into())
    }

    /// Like [`Shaper::wrapped_size`], for the spans of a [`rich_text`](crate::rich_text).
    pub fn rich_wrapped_size(
        &mut self,
        spans: &[Span],
        style: impl Into<TextStyle>,
        max_width: f32,
    ) -> (f32, f32) {
        self.measure_wrapped(&crate::rich::concat(spans), spans, style.into(), max_width)
    }

    /// Like [`Shaper::width`], for the spans of a [`rich_text`](crate::rich_text).
    pub fn rich_width(&mut self, spans: &[Span], style: impl Into<TextStyle>) -> f32 {
        self.measure_width(&crate::rich::concat(spans), spans, style.into())
    }

    /// Where each span lands, line by line, when `spans` are laid out wrapped at `wrap` (none: on one
    /// line). A span that wraps has one run per line; spans without glyphs have none.
    pub fn span_runs(
        &mut self,
        spans: &[Span],
        style: impl Into<TextStyle>,
        wrap: Option<f32>,
    ) -> Vec<SpanRun> {
        let (buffer, _) =
            self.buffer_and_fonts_wrapped(&crate::rich::concat(spans), spans, style.into(), wrap);
        let mut runs: Vec<SpanRun> = Vec::new();
        for run in buffer.layout_runs() {
            let line_start = runs.len();
            for glyph in run.glyphs {
                let right = glyph.x + glyph.w;
                if runs.len() > line_start && runs[runs.len() - 1].span == glyph.metadata {
                    let last = runs.last_mut().expect("checked above");
                    let end = (last.rect.x + last.rect.w).max(right);
                    last.rect.x = last.rect.x.min(glyph.x);
                    last.rect.w = end - last.rect.x;
                } else {
                    runs.push(SpanRun {
                        span: glyph.metadata,
                        rect: Rect::new(glyph.x, run.line_top, right - glyph.x, run.line_height),
                        baseline: run.line_y,
                    });
                }
            }
        }
        runs
    }

    fn measure_wrapped(
        &mut self,
        text: &str,
        spans: &[Span],
        style: TextStyle,
        max_width: f32,
    ) -> (f32, f32) {
        let (buffer, _) = self.buffer_and_fonts_wrapped(text, spans, style, Some(max_width));
        let (mut width, mut lines) = (0f32, 0usize);
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            lines += 1;
        }
        (width, lines.max(1) as f32 * Self::line_height(style.size))
    }

    fn measure_width(&mut self, text: &str, spans: &[Span], style: TextStyle) -> f32 {
        let (buffer, _) = self.buffer_and_fonts_wrapped(text, spans, style, None);
        buffer.layout_runs().next().map_or(0., |run| run.line_w)
    }

    /// The x offset of the caret before the character at byte index `byte` (clamped to the text).
    /// Positions inside a multi-character cluster snap to the cluster's start.
    pub fn caret_x(&mut self, text: &str, style: impl Into<TextStyle>, byte: usize) -> f32 {
        let (buffer, _) = self.buffer_and_fonts(text, style.into());
        let Some(run) = buffer.layout_runs().next() else {
            return 0.;
        };
        for glyph in run.glyphs {
            if byte <= glyph.start {
                return glyph.x;
            }
            if byte < glyph.end {
                return glyph.x;
            }
        }
        run.line_w
    }

    /// The byte index of the caret position closest to `x` (used for clicking into text).
    pub fn hit(&mut self, text: &str, style: impl Into<TextStyle>, x: f32) -> usize {
        let (buffer, _) = self.buffer_and_fonts(text, style.into());
        let Some(run) = buffer.layout_runs().next() else {
            return 0;
        };
        for glyph in run.glyphs {
            if x < glyph.x + glyph.w / 2. {
                return glyph.start.min(text.len());
            }
        }
        text.len()
    }

    pub(crate) fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Forgets text that was not used since the last frame began.
    pub(crate) fn end_frame(&mut self) {
        let frame = self.frame;
        self.shaped.retain(|_, (_, last_used)| *last_used == frame);
    }

    /// The shaped `text`, plus the font system (needed to rasterize its glyphs).
    pub(crate) fn buffer_and_fonts(
        &mut self,
        text: &str,
        style: TextStyle,
    ) -> (&Buffer, &mut FontSystem) {
        self.buffer_and_fonts_wrapped(text, &[], style, None)
    }

    /// Like [`Shaper::buffer_and_fonts`], wrapped at `wrap` logical pixels when given. With `spans`
    /// (whose text is `text`), each glyph's `metadata` is the index of the span it came from.
    pub(crate) fn buffer_and_fonts_wrapped(
        &mut self,
        text: &str,
        spans: &[Span],
        style: TextStyle,
        wrap: Option<f32>,
    ) -> (&Buffer, &mut FontSystem) {
        let frame = self.frame;
        let fonts: Vec<FontKey> = spans.iter().map(|s| span_font(s, style)).collect();
        let entry = self
            .shaped
            .entry((
                text.to_string(),
                style.key(),
                wrap.map(f32::to_bits),
                spans
                    .iter()
                    .zip(&fonts)
                    .map(|(s, font)| (s.text.len(), font.clone()))
                    .collect(),
            ))
            .or_insert_with(|| {
                let size = style.size;
                let mut buffer = Buffer::new(
                    &mut self.font_system,
                    Metrics::new(size, Self::line_height(size)),
                );
                buffer.set_wrap(if wrap.is_some() {
                    Wrap::WordOrGlyph
                } else {
                    Wrap::None
                });
                buffer.set_size(wrap, None);
                let base_font = (style.family.map(Cow::Borrowed), style.weight, style.italic);
                let base = attrs(&base_font);
                if spans.is_empty() {
                    buffer.set_text(text, &base, Shaping::Advanced, None);
                } else {
                    buffer.set_rich_text(
                        spans
                            .iter()
                            .zip(&fonts)
                            .enumerate()
                            .map(|(i, (span, font))| (span.text.as_str(), attrs(font).metadata(i))),
                        &base,
                        Shaping::Advanced,
                        None,
                    );
                }
                buffer.shape_until_scroll(&mut self.font_system, false);
                (buffer, frame)
            });
        entry.1 = frame;
        (&entry.0, &mut self.font_system)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_positions_grow_with_the_text_and_hit_inverts_them() {
        let mut shaper = Shaper::new();
        let text = "Hello 한글 world";
        let mut last = -1.0;
        for (byte, _) in text.char_indices() {
            let x = shaper.caret_x(text, 16., byte);
            assert!(
                x > last,
                "caret x must increase at byte {byte}: {x} <= {last}"
            );
            last = x;
            assert_eq!(
                shaper.hit(text, 16., x + 0.5),
                byte,
                "clicking just right of the caret at {byte}"
            );
        }
        let end = shaper.caret_x(text, 16., text.len());
        assert!(end > last);
        assert!((end - shaper.width(text, 16.)).abs() < 0.01);
        assert_eq!(
            shaper.hit(text, 16., end + 50.),
            text.len(),
            "clicking past the end lands at the end"
        );
        assert_eq!(shaper.hit(text, 16., -5.), 0);
    }

    #[test]
    fn empty_text_has_no_width() {
        let mut shaper = Shaper::new();
        assert_eq!(shaper.width("", 16.), 0.);
        assert_eq!(shaper.caret_x("", 16., 0), 0.);
        assert_eq!(shaper.hit("", 16., 10.), 0);
    }

    #[test]
    fn numeric_weights_are_clamped_and_bold_is_700() {
        assert_eq!(TextStyle::new(16.).weight(600).weight, 600);
        assert_eq!(TextStyle::new(16.).weight(0).weight, 1);
        assert_eq!(TextStyle::new(16.).weight(5000).weight, 1000);
        assert_eq!(TextStyle::new(16.).bold(), TextStyle::new(16.).weight(700));
        assert_ne!(
            TextStyle::new(16.).weight(500),
            TextStyle::new(16.),
            "weights are part of the shaping cache key"
        );
        let mut shaper = Shaper::new();
        let (light, regular, heavy) = (
            TextStyle::new(16.).weight(300),
            TextStyle::new(16.),
            TextStyle::new(16.).weight(800),
        );
        let mut w = |s| shaper.width("Hello world", s);
        let (l, r, h) = (w(light), w(regular), w(heavy));
        assert!(l <= r && r < h, "heavier text is not narrower: {l} {r} {h}");
    }

    #[test]
    fn style_changes_the_measured_width() {
        let mut shaper = Shaper::new();
        let plain = shaper.width("Hello world", 16.);
        let bold = shaper.width("Hello world", TextStyle::new(16.).bold());
        assert!(bold > plain, "bold text is wider: {bold} vs {plain}");
        let mono = |s: &mut Shaper, t: &str| s.width(t, TextStyle::new(16.).family("Menlo"));
        assert_eq!(
            mono(&mut shaper, "iiiiii"),
            mono(&mut shaper, "WWWWWW"),
            "a monospace family gives every character the same width"
        );
        assert_ne!(
            shaper.width("iiiiii", 16.),
            shaper.width("WWWWWW", 16.),
            "the default family is proportional"
        );
    }

    fn sample() -> Vec<Span> {
        vec![
            Span::new("한글 "),
            Span::new("bold").bold(),
            Span::new(" 😀 end"),
        ]
    }

    #[test]
    fn plain_spans_measure_like_the_same_plain_text() {
        let mut shaper = Shaper::new();
        let spans = [Span::new("Hello "), Span::new("한글 world")];
        assert_eq!(
            shaper.rich_width(&spans, 16.),
            shaper.width("Hello 한글 world", 16.)
        );
        assert_eq!(
            shaper.rich_wrapped_size(&spans, 16., 60.),
            shaper.wrapped_size("Hello 한글 world", 16., 60.),
            "wrapping ignores where one span ends and the next begins"
        );
    }

    #[test]
    fn a_bold_span_widens_the_text_and_spans_tile_the_line() {
        let mut shaper = Shaper::new();
        let spans = sample();
        let plain: Vec<Span> = spans.iter().map(|s| Span::new(s.text.clone())).collect();
        let width = shaper.rich_width(&spans, 16.);
        assert!(width > shaper.rich_width(&plain, 16.), "bold is wider");
        let runs = shaper.span_runs(&spans, 16., None);
        assert_eq!(
            runs.iter().map(|r| r.span).collect::<Vec<_>>(),
            [0, 1, 2],
            "Korean, bold and emoji spans each get a run"
        );
        for pair in runs.windows(2) {
            let end = pair[0].rect.x + pair[0].rect.w;
            assert!((end - pair[1].rect.x).abs() < 0.5, "no gap or overlap");
        }
        let last = runs.last().unwrap().rect;
        assert!((last.x + last.w - width).abs() < 0.5);
        assert!(runs.iter().all(|r| r.rect.w > 0. && r.rect.h == 22.));
    }

    #[test]
    fn a_wrapped_span_has_a_run_on_each_line() {
        let mut shaper = Shaper::new();
        let spans = [
            Span::new("가나다라마바사아자차카타파하 "),
            Span::new("end").bold(),
        ];
        let (_, height) = shaper.rich_wrapped_size(&spans, 16., 60.);
        let runs = shaper.span_runs(&spans, 16., Some(60.));
        let first: Vec<&SpanRun> = runs.iter().filter(|r| r.span == 0).collect();
        assert!(first.len() > 1, "the Korean span wraps: {runs:?}");
        assert!(first.windows(2).all(|p| p[1].rect.y > p[0].rect.y));
        let lines = runs
            .iter()
            .map(|r| r.rect.y.to_bits())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(lines.len() as f32 * 22., height);
    }

    #[test]
    fn a_span_family_can_be_chosen_at_run_time() {
        let mut shaper = Shaper::new();
        let chosen = String::from("Menlo");
        let mono = [
            Span::new("iiiiii").family(chosen.clone()),
            Span::new("WWWWWW").family(chosen),
        ];
        let runs = shaper.span_runs(&mono, 16., None);
        assert!(
            (runs[0].rect.w - runs[1].rect.w).abs() < 0.01,
            "a String names the font like a literal does"
        );
    }

    #[test]
    fn a_span_font_overrides_the_elements() {
        let mut shaper = Shaper::new();
        let mono = [
            Span::new("iiiiii").family("Menlo"),
            Span::new("WWWWWW").family("Menlo"),
        ];
        let runs = shaper.span_runs(&mono, 16., None);
        assert!((runs[0].rect.w - runs[1].rect.w).abs() < 0.01);
    }
}
