//! Text shaping and measuring. Needs no GPU, so layout code and tests can use it directly.
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, LayoutRun, Metrics, Shaping, Style as FontStyle, Weight,
    Wrap, fontdb,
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

/// The ascent and descent, in em, of the primary font of `font`: as in CSS, the first one with a space.
///
/// Shaping a space, instead of looking the font up, leaves the choice to cosmic-text, which also settles
/// missing families and weights. Symbol fonts have a space too, but often no Latin letters.
fn primary_extent(fonts: &mut FontSystem, font: &FontKey) -> Option<(f32, f32)> {
    let mut buffer = Buffer::new(fonts, Metrics::new(16., 16.));
    buffer.set_text(" ", &attrs(font), Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    let glyph = buffer.layout_runs().next()?.glyphs.first()?.clone();
    let font = fonts.get_font(glyph.font_id, glyph.font_weight)?;
    let metrics = font.metrics();
    in_em(metrics.ascent, metrics.descent, metrics.units_per_em)
}

/// Font units as ascent and descent in em; `None` for a broken font whose em is 0, as some bitmap fonts
/// have, because dividing by it would put the text at NaN.
fn in_em(ascent: f32, descent: f32, units_per_em: u16) -> Option<(f32, f32)> {
    let em = f32::from(units_per_em);
    (em > 0.).then_some((ascent / em, -descent / em))
}

/// Laid-out text whose lines all have their baseline at the same height.
pub(crate) struct ShapedText {
    buffer: Buffer,
    /// Distance from the top of a line to its baseline; cosmic-text's own when `None`.
    baseline: Option<f32>,
}

impl ShapedText {
    /// The lines of the text. cosmic-text centers each line by the fonts its glyphs came from, which
    /// puts Korean in a fallback font higher than Latin next to it; here `line_y` depends on the
    /// style alone.
    pub(crate) fn layout_runs(&self) -> impl Iterator<Item = LayoutRun<'_>> {
        self.buffer.layout_runs().map(|mut run| {
            if let Some(baseline) = self.baseline {
                run.line_y = run.line_top + baseline;
            }
            run
        })
    }
}

/// One laid-out line of text, as a caret sees it: a wrapped paragraph has several, and an empty paragraph
/// (a blank line, or the one after a trailing `\n`) has one without glyphs. Offsets are byte indices into
/// the whole text, positions are relative to the text's top-left corner.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VisualLine {
    pub start: usize,
    pub end: usize,
    pub top: f32,
    pub height: f32,
    pub width: f32,
    /// Each glyph's `(start, end, x, width)`.
    pub glyphs: Vec<(usize, usize, f32, f32)>,
    /// Whether this is the last line of its paragraph: a `\n` (or the end of the text) follows it, not
    /// a soft wrap.
    pub hard_end: bool,
}

impl VisualLine {
    /// The x of the caret at `byte` on this line; positions inside a cluster snap to its start.
    fn x_at(&self, byte: usize) -> f32 {
        for &(start, end, x, _) in &self.glyphs {
            if byte <= start || byte < end {
                return x;
            }
        }
        self.width
    }
}

/// The index of the line the caret at `byte` is drawn on. Where a soft wrap puts one offset at the end
/// of a line and the start of the next, the caret is on the next line unless `upstream` asks for the
/// end of the first.
pub(crate) fn line_at(lines: &[VisualLine], byte: usize, upstream: bool) -> usize {
    let i = lines
        .iter()
        .rposition(|l| l.start <= byte)
        .unwrap_or_default();
    if upstream && i > 0 && lines[i].start == byte && !lines[i - 1].hard_end {
        i - 1
    } else {
        i
    }
}

/// Where the caret at `byte` is drawn: `(x, line top, line height)`.
pub(crate) fn caret_point(lines: &[VisualLine], byte: usize, upstream: bool) -> (f32, f32, f32) {
    let Some(line) = lines.get(line_at(lines, byte, upstream)) else {
        return (0., 0., 0.);
    };
    let x = if upstream && byte == line.end && !line.hard_end {
        line.width
    } else {
        line.x_at(byte)
    };
    (x, line.top, line.height)
}

/// The caret position closest to the point `(x, y)`, and whether it is the end of a soft-wrapped line
/// (the `upstream` of [`line_at`]). A `y` above or below the text picks its first or last line.
pub(crate) fn hit_point(lines: &[VisualLine], x: f32, y: f32) -> (usize, bool) {
    let Some(line) = lines.iter().find(|l| y < l.top + l.height).or(lines.last()) else {
        return (0, false);
    };
    for &(start, _, gx, w) in &line.glyphs {
        if x < gx + w / 2. {
            return (start, false);
        }
    }
    (line.end, !line.hard_end)
}

/// Rectangles covering the bytes `a..b`, one per line they touch. A line break inside the range is
/// drawn as `newline_w` of extra width at the end of its line, so selected blank lines show up.
pub(crate) fn range_rects(lines: &[VisualLine], a: usize, b: usize, newline_w: f32) -> Vec<Rect> {
    let mut rects = Vec::new();
    for line in lines {
        let (from, to) = (a.max(line.start), b.min(line.end));
        let newline = line.hard_end && line.end >= a && line.end < b;
        if from >= to && !newline {
            continue;
        }
        let x0 = line.x_at(from.min(to));
        let x1 = line.x_at(to.max(from)) + if newline { newline_w } else { 0. };
        if x1 > x0 {
            rects.push(Rect::new(x0, line.top, x1 - x0, line.height));
        }
    }
    rects
}

/// The locale and the list of installed fonts, read from the system on first use and kept for the life
/// of the process.
fn system_fonts() -> &'static (String, fontdb::Database) {
    static FONTS: OnceLock<(String, fontdb::Database)> = OnceLock::new();
    FONTS.get_or_init(|| {
        #[cfg(test)]
        tests::FONT_LIST_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        read_system_fonts()
    })
}

fn read_system_fonts() -> (String, fontdb::Database) {
    let mut font_system = FontSystem::new();
    // `TextStyle`'s default (`family: None`) means the system's default sans-serif, but `fontdb` (which
    // cosmic-text sits on) does not know which font that is, so the alias is pointed at it.
    if let Some(family) = crate::os::SANS_SERIF {
        font_system.db_mut().set_sans_serif_family(family);
    }
    font_system.into_locale_and_db()
}

/// Font systems that dropped [`Shaper`]s have left behind. A font system remembers which fonts match a
/// style and keeps the font files it used open; building that again costs far more than the list itself.
type Spares = Mutex<Vec<FontSystem>>;

static SPARES: Spares = Mutex::new(Vec::new());

/// How many idle font systems are kept, so a burst of many `Shaper`s is not held on to forever.
const MAX_SPARES: usize = 32;

fn lock(spares: &Spares) -> MutexGuard<'_, Vec<FontSystem>> {
    spares.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A `Shaper`'s own font system, borrowed from `spares` while it lives. Nothing adds fonts to one after
/// it is built; one that had fonts of its own must not go back, or other `Shaper`s would see them.
struct Fonts {
    /// `Some` until dropped.
    system: Option<FontSystem>,
    spares: &'static Spares,
}

impl Fonts {
    fn take(spares: &'static Spares) -> Fonts {
        // Bound first, so the lock is not held while a new one is built.
        let spare = lock(spares).pop();
        let system = spare.unwrap_or_else(|| {
            let (locale, db) = system_fonts();
            FontSystem::new_with_locale_and_db(locale.clone(), db.clone())
        });
        Fonts {
            system: Some(system),
            spares,
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        // Dropped by unwinding: shaping may have stopped halfway, so do not pass this one on.
        if std::thread::panicking() {
            return;
        }
        let mut spares = lock(self.spares);
        if spares.len() < MAX_SPARES {
            spares.extend(self.system.take());
        }
    }
}

impl Deref for Fonts {
    type Target = FontSystem;

    fn deref(&self) -> &FontSystem {
        self.system.as_ref().expect("taken only on drop")
    }
}

impl DerefMut for Fonts {
    fn deref_mut(&mut self) -> &mut FontSystem {
        self.system.as_mut().expect("taken only on drop")
    }
}

/// Shapes text with system fonts (with per-script fallback) and answers measuring questions.
///
/// Shaped text is cached while it keeps being used, so measuring the same string many times per
/// frame is cheap.
///
/// The list of installed fonts is read once per process, when the first `Shaper` is made, and later
/// ones share it, so making one is cheap. Fonts installed, removed or replaced after that, and a
/// changed system locale, are seen only after the app is restarted.
pub struct Shaper {
    fonts: Fonts,
    shaped: HashMap<ShapedKey, (ShapedText, u64)>,
    /// The [`primary_extent`] of each font used so far, whatever the text and its size.
    extents: HashMap<FontKey, Option<(f32, f32)>>,
    frame: u64,
}

impl Default for Shaper {
    fn default() -> Self {
        Self::new()
    }
}

impl Shaper {
    pub fn new() -> Self {
        Shaper {
            fonts: Fonts::take(&SPARES),
            shaped: HashMap::new(),
            extents: HashMap::new(),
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
        self.measure(text, &[], style.into(), Some(max_width))
    }

    /// The width of `text` without wrapping: that of its longest line when it has line breaks.
    pub fn width(&mut self, text: &str, style: impl Into<TextStyle>) -> f32 {
        self.measure(text, &[], style.into(), None).0
    }

    /// Like [`Shaper::wrapped_size`], for the spans of a [`rich_text`](crate::rich_text).
    pub fn rich_wrapped_size(
        &mut self,
        spans: &[Span],
        style: impl Into<TextStyle>,
        max_width: f32,
    ) -> (f32, f32) {
        self.measure(
            &crate::rich::concat(spans),
            spans,
            style.into(),
            Some(max_width),
        )
    }

    /// Like [`Shaper::width`], for the spans of a [`rich_text`](crate::rich_text).
    pub fn rich_width(&mut self, spans: &[Span], style: impl Into<TextStyle>) -> f32 {
        self.measure(&crate::rich::concat(spans), spans, style.into(), None)
            .0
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

    /// The longest line and the height of all lines of `text` (or `spans`, whose text is `text`) as it
    /// is drawn: wrapped at `wrap` (none: only at line breaks).
    pub(crate) fn measure(
        &mut self,
        text: &str,
        spans: &[Span],
        style: TextStyle,
        wrap: Option<f32>,
    ) -> (f32, f32) {
        let (buffer, _) = self.buffer_and_fonts_wrapped(text, spans, style, wrap);
        let (mut width, mut lines) = (0f32, 0usize);
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            lines += 1;
        }
        (width, lines.max(1) as f32 * Self::line_height(style.size))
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

    /// The lines `text` is laid out in when wrapped at `wrap` (none: only at `\n`), for placing a caret.
    /// `text` may only break lines with `\n`.
    pub(crate) fn visual_lines(
        &mut self,
        text: &str,
        style: impl Into<TextStyle>,
        wrap: Option<f32>,
    ) -> Vec<VisualLine> {
        let (buffer, _) = self.buffer_and_fonts_wrapped(text, &[], style.into(), wrap);
        // Glyph offsets count from the start of their paragraph.
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        let runs: Vec<_> = buffer.layout_runs().collect();
        let mut lines = Vec::with_capacity(runs.len());
        for (n, run) in runs.iter().enumerate() {
            let base = starts.get(run.line_i).copied().unwrap_or(text.len());
            let glyphs: Vec<_> = run
                .glyphs
                .iter()
                .map(|g| (base + g.start, base + g.end, g.x, g.w))
                .collect();
            let start = glyphs.iter().map(|g| g.0).min().unwrap_or(base);
            let end = glyphs.iter().map(|g| g.1).max().unwrap_or(base);
            lines.push(VisualLine {
                start,
                end,
                top: run.line_top,
                height: run.line_height,
                width: run.line_w,
                glyphs,
                hard_end: runs.get(n + 1).is_none_or(|next| next.line_i != run.line_i),
            });
        }
        lines
    }

    pub(crate) fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Forgets text that was not used since the last frame began.
    pub(crate) fn end_frame(&mut self) {
        let frame = self.frame;
        self.shaped.retain(|_, (_, last_used)| *last_used == frame);
    }

    /// How many layouts are cached, for tests that count the shaping done.
    #[cfg(test)]
    pub(crate) fn layouts(&self) -> usize {
        self.shaped.len()
    }

    /// The shaped `text`, plus the font system (needed to rasterize its glyphs).
    pub(crate) fn buffer_and_fonts(
        &mut self,
        text: &str,
        style: TextStyle,
    ) -> (&ShapedText, &mut FontSystem) {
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
    ) -> (&ShapedText, &mut FontSystem) {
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
                let line_height = Self::line_height(size);
                let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, line_height));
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
                buffer.shape_until_scroll(&mut self.fonts, false);
                let extent = *self
                    .extents
                    .entry(base_font)
                    .or_insert_with_key(|font| primary_extent(&mut self.fonts, font));
                // The font's ascent and descent, centered in the line.
                let baseline = extent.map(|(ascent, descent)| {
                    let (ascent, descent) = (size * ascent, size * descent);
                    (line_height - (ascent + descent)) / 2. + ascent
                });
                (ShapedText { buffer, baseline }, frame)
            });
        entry.1 = frame;
        (&entry.0, &mut self.fonts)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    pub(super) static FONT_LIST_READS: AtomicUsize = AtomicUsize::new(0);

    /// Every glyph of some mixed text in several styles: the font it came from, and where it went.
    fn glyphs(shaper: &mut Shaper) -> Vec<(String, u16, u16, [u32; 3])> {
        let styles = [
            TextStyle::new(16.),
            TextStyle::new(13.).weight(600),
            TextStyle::new(16.).bold().italic(),
            TextStyle::new(14.).family("Menlo"),
            TextStyle::new(14.).family("No Such Family"),
        ];
        let text = "Hello, fi 123 한글 漢字 かな عربى 😀";
        let mut out = Vec::new();
        for style in styles {
            let (buffer, fonts) = shaper.buffer_and_fonts_wrapped(text, &[], style, Some(120.));
            for run in buffer.layout_runs() {
                for g in run.glyphs {
                    let face = fonts.db().face(g.font_id).expect("a shaped font");
                    out.push((
                        face.post_script_name.clone(),
                        face.weight.0,
                        g.glyph_id,
                        [g.x.to_bits(), g.w.to_bits(), run.line_y.to_bits()],
                    ));
                }
            }
        }
        out
    }

    #[test]
    fn shared_fonts_shape_like_a_fresh_read_of_the_system() {
        static OWN: Spares = Mutex::new(Vec::new());
        let shaper = || {
            let mut shaper = Shaper::new();
            shaper.fonts = Fonts::take(&OWN);
            shaper
        };
        // The reference is what `Shaper` used to build: cosmic-text's own font system, not ours.
        let mut reference = FontSystem::new();
        if let Some(family) = crate::os::SANS_SERIF {
            reference.db_mut().set_sans_serif_family(family);
        }
        let mut fresh = shaper();
        fresh.fonts.system = Some(reference);
        let expected = glyphs(&mut fresh);
        assert!(!expected.is_empty());

        // `fresh` is still alive, so this one is built from the shared list.
        let mut first = shaper();
        assert_eq!(glyphs(&mut first), expected, "built from the shared list");
        drop(first);
        assert_eq!(glyphs(&mut shaper()), expected, "reused");
    }

    #[test]
    fn the_system_font_list_is_read_once_for_all_shapers_and_threads() {
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| (Shaper::new(), Shaper::new()));
            }
        });
        assert_eq!(FONT_LIST_READS.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_dropped_font_system_is_reused_unless_a_panic_dropped_it() {
        static OWN: Spares = Mutex::new(Vec::new());
        let marked = |fonts: &mut Fonts| {
            fonts.system = Some(FontSystem::new_with_locale_and_db(
                "marker".into(),
                fontdb::Database::new(),
            ));
        };

        let mut fonts = Fonts::take(&OWN);
        marked(&mut fonts);
        drop(fonts);
        assert_eq!(Fonts::take(&OWN).locale(), "marker");

        lock(&OWN).clear();
        let panicked = std::panic::catch_unwind(|| {
            let mut fonts = Fonts::take(&OWN);
            marked(&mut fonts);
            panic!("mid shaping");
        });
        assert!(panicked.is_err());
        assert!(lock(&OWN).is_empty());
    }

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
    fn the_width_of_text_with_line_breaks_is_its_longest_line() {
        let mut shaper = Shaper::new();
        let long = shaper.width("a much longer line", 16.);
        for text in [
            "short\na much longer line",
            "a much longer line\nshort",
            "short\r\na much longer line\r\n",
            "short\n\na much longer line\n",
            "\na much longer line",
        ] {
            assert_eq!(shaper.width(text, 16.), long, "{text:?}");
            let half = text.len() / 2;
            let spans = [Span::new(&text[..half]), Span::new(&text[half..])];
            assert_eq!(shaper.rich_width(&spans, 16.), long, "rich {text:?}");
        }
        assert_eq!(shaper.width("\n", 16.), 0.);
        assert_eq!(shaper.rich_width(&[], 16.), 0.);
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
        let mono =
            |s: &mut Shaper, t: &str| s.width(t, TextStyle::new(16.).family(crate::os::MONOSPACE));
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
        let chosen = String::from(crate::os::MONOSPACE);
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
            Span::new("iiiiii").family(crate::os::MONOSPACE),
            Span::new("WWWWWW").family(crate::os::MONOSPACE),
        ];
        let runs = shaper.span_runs(&mono, 16., None);
        assert!((runs[0].rect.w - runs[1].rect.w).abs() < 0.01);
    }

    // ---- baselines ----

    /// The baseline of every line, as the glyphs are drawn, from the top of its own line.
    fn drawn_baselines(
        shaper: &mut Shaper,
        text: &str,
        spans: &[Span],
        style: TextStyle,
        wrap: Option<f32>,
    ) -> Vec<f32> {
        let (buffer, _) = shaper.buffer_and_fonts_wrapped(text, spans, style, wrap);
        buffer
            .layout_runs()
            .map(|run| run.line_y - run.line_top)
            .collect()
    }

    fn styles() -> Vec<TextStyle> {
        let mut styles = Vec::new();
        for size in [11., 13., 16., 34.] {
            let plain = TextStyle::new(size);
            styles.extend([
                plain,
                plain.weight(600),
                plain.bold().italic(),
                plain.family(crate::os::MONOSPACE),
                plain.family(crate::os::MONOSPACE).weight(600),
                plain.family("No Such Family"),
            ]);
        }
        styles
    }

    #[test]
    fn the_baseline_does_not_depend_on_the_script_of_the_text() {
        let mut shaper = Shaper::new();
        for style in styles() {
            let latin = drawn_baselines(&mut shaper, "Hello", &[], style, None);
            assert_eq!(latin.len(), 1);
            for text in ["한글", "Hello 한글", "漢字", "かな", "عربى", "😀", " "] {
                assert_eq!(
                    drawn_baselines(&mut shaper, text, &[], style, None),
                    latin,
                    "{text:?} in {style:?}"
                );
                let runs = shaper.span_runs(&[Span::new(text)], style, None);
                assert!(!runs.is_empty());
                assert!(
                    runs.iter().all(|r| r.baseline == latin[0]),
                    "underlines of {text:?} in {style:?}: {runs:?}"
                );
            }
        }
    }

    #[test]
    fn latin_text_keeps_the_baseline_its_own_font_gives_it() {
        let mut shaper = Shaper::new();
        for style in styles() {
            let (buffer, _) = shaper.buffer_and_fonts("Hello", style);
            let own = buffer.buffer.layout_runs().next().unwrap().line_y;
            let drawn = buffer.layout_runs().next().unwrap().line_y;
            assert_eq!(drawn, own, "{style:?}");
        }
    }

    #[test]
    fn a_font_whose_em_is_zero_gives_no_extent() {
        assert_eq!(in_em(0., 0., 0), None);
        assert_eq!(in_em(800., -200., 0), None);
        assert_eq!(in_em(800., -200., 1000), Some((0.8, 0.2)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_symbol_font_without_latin_letters_keeps_its_own_baseline() {
        let mut shaper = Shaper::new();
        let style = TextStyle::new(16.).family("Zapf Dingbats");
        let (buffer, fonts) = shaper.buffer_and_fonts("✓", style);
        let own = buffer.buffer.layout_runs().next().unwrap();
        let face = fonts.db().face(own.glyphs[0].font_id).unwrap();
        if face.families[0].0 != "Zapf Dingbats" {
            eprintln!("skipping, no Zapf Dingbats");
            return;
        }
        assert_eq!(buffer.layout_runs().next().unwrap().line_y, own.line_y);
        let own = own.line_y;
        assert_eq!(
            drawn_baselines(&mut shaper, "Hello", &[], style, None),
            [own]
        );
    }

    #[test]
    fn every_line_of_a_paragraph_has_the_same_baseline_and_height() {
        let mut shaper = Shaper::new();
        let text = "Hello world\n가나다라마바사아자차카타파하\n\n한글 mixed 😀 text";
        for style in styles() {
            let height = Shaper::line_height(style.size);
            let wrap = Some(style.size * 5.);
            let (buffer, _) = shaper.buffer_and_fonts_wrapped(text, &[], style, wrap);
            let runs: Vec<_> = buffer.layout_runs().collect();
            assert!(runs.len() > 4);
            let first = runs[0].line_y;
            for (i, run) in runs.iter().enumerate() {
                assert_eq!((run.line_top, run.line_height), (i as f32 * height, height));
                assert!(
                    (run.line_y - run.line_top - first).abs() < 0.001,
                    "line {i}"
                );
            }
        }
    }

    #[test]
    fn spans_in_other_fonts_sit_on_the_elements_baseline() {
        let mut shaper = Shaper::new();
        for style in styles() {
            let latin = drawn_baselines(&mut shaper, "Hello", &[], style, None)[0];
            let spans = [
                Span::new("한글").bold(),
                Span::new("code").family(crate::os::MONOSPACE),
                Span::new("기울임").italic().underline(),
                Span::new("missing").family("No Such Family").strike(),
            ];
            // Together on one line, and each on a line of its own.
            let mut lines = vec![spans.to_vec()];
            lines.extend(spans.iter().map(|s| vec![s.clone()]));
            for spans in lines {
                let text = crate::rich::concat(&spans);
                assert_eq!(
                    drawn_baselines(&mut shaper, &text, &spans, style, None),
                    [latin]
                );
                let runs = shaper.span_runs(&spans, style, None);
                assert!(runs.iter().all(|r| r.baseline == latin), "{runs:?}");
            }
        }
    }

    #[test]
    fn the_caret_and_its_line_do_not_depend_on_the_script_of_the_text() {
        let mut shaper = Shaper::new();
        for style in styles() {
            let mut line = |text: &str| {
                let lines = shaper.visual_lines(text, style, None);
                let (_, top, height) = caret_point(&lines, text.len(), false);
                (top, height)
            };
            let expected = (0., Shaper::line_height(style.size));
            for text in ["", "Hello", "한글", "Hello 한글"] {
                assert_eq!(line(text), expected, "{text:?} in {style:?}");
            }
        }
    }

    #[test]
    fn the_primary_font_is_looked_up_once_per_font_not_per_text_or_size() {
        let mut shaper = Shaper::new();
        for size in [12., 13., 14.] {
            for text in ["Hello", "한글", "mixed 한글"] {
                shaper.width(text, size);
                shaper.width(text, TextStyle::new(size).bold());
            }
            shaper.begin_frame();
            shaper.end_frame();
        }
        assert_eq!(shaper.layouts(), 0, "the texts are forgotten");
        assert_eq!(shaper.extents.len(), 2, "regular and bold");
    }

    // ---- lines ----

    #[test]
    fn blank_lines_and_a_trailing_newline_are_lines_of_their_own() {
        let mut shaper = Shaper::new();
        let text = "ab\n\ncd\n";
        let lines = shaper.visual_lines(text, 16., None);
        let spans: Vec<_> = lines.iter().map(|l| (l.start, l.end)).collect();
        assert_eq!(spans, [(0, 2), (3, 3), (4, 6), (7, 7)]);
        assert!(lines.iter().all(|l| l.hard_end && l.height == 22.));
        let tops: Vec<f32> = lines.iter().map(|l| l.top).collect();
        assert_eq!(tops, [0., 22., 44., 66.]);
        // The caret after the last newline is on the empty last line, at its left edge.
        assert_eq!(caret_point(&lines, text.len(), false), (0., 66., 22.));
        assert_eq!(
            caret_point(&lines, 3, false),
            (0., 22., 22.),
            "on the blank line"
        );
        let end_of_first = caret_point(&lines, 2, false);
        assert_eq!(end_of_first.1, 0., "the end of a line stays on that line");
        assert!(end_of_first.0 > 0.);
    }

    #[test]
    fn an_empty_text_has_one_line() {
        let mut shaper = Shaper::new();
        let lines = shaper.visual_lines("", 16., None);
        assert_eq!(caret_point(&lines, 0, false), (0., 0., 22.));
        assert_eq!(hit_point(&lines, 40., 100.), (0, false));
    }

    #[test]
    fn korean_wraps_between_syllables_and_clicks_map_back_to_bytes() {
        let mut shaper = Shaper::new();
        let text = "가나다라마바사아자차카타파하";
        let lines = shaper.visual_lines(text, 16., Some(60.5));
        assert!(lines.len() >= 3, "{} lines", lines.len());
        assert!(
            lines.iter().all(|l| l.width <= 60.5),
            "no line is wider than the wrap"
        );
        // The lines tile the text, in whole syllables.
        assert_eq!(lines[0].start, 0);
        assert_eq!(lines.last().unwrap().end, text.len());
        for pair in lines.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
            assert!(text.is_char_boundary(pair[1].start));
            assert!(!pair[0].hard_end);
        }
        // The break offset is drawn at the start of the next line, or at the end of the first one when upstream.
        let brk = lines[1].start;
        assert_eq!(caret_point(&lines, brk, false).1, lines[1].top);
        assert_eq!(caret_point(&lines, brk, true).1, lines[0].top);
        assert_eq!(caret_point(&lines, brk, true).0, lines[0].width);
        // Every caret position maps back to itself through hit_point.
        for (byte, _) in text.char_indices() {
            if byte == brk {
                continue;
            }
            let (x, y, h) = caret_point(&lines, byte, false);
            assert_eq!(
                hit_point(&lines, x + 0.5, y + h / 2.).0,
                byte,
                "byte {byte}"
            );
        }
        // Below the text picks the last line, above it the first.
        assert_eq!(hit_point(&lines, 0., 9999.).0, lines.last().unwrap().start);
        assert_eq!(hit_point(&lines, 0., -50.).0, 0);
        // Clicking past a wrapped line's end is the end of that line, not the start of the next.
        assert_eq!(hit_point(&lines, 500., 5.), (lines[0].end, true));
        assert_eq!(hit_point(&lines, 500., 9999.), (text.len(), false));
    }

    #[test]
    fn emoji_and_mixed_width_text_wrap_on_character_boundaries() {
        let mut shaper = Shaper::new();
        let text = "😀😀😀😀😀😀😀😀😀😀 hello 한글😀";
        let lines = shaper.visual_lines(text, 16., Some(70.));
        assert!(lines.len() > 1);
        for l in &lines {
            assert!(text.is_char_boundary(l.start) && text.is_char_boundary(l.end));
        }
        assert_eq!(lines[0].start, 0);
        assert_eq!(lines.last().unwrap().end, text.len());
    }

    #[test]
    fn range_rects_cover_each_line_and_mark_selected_line_breaks() {
        let mut shaper = Shaper::new();
        let text = "ab\n\ncd";
        let lines = shaper.visual_lines(text, 16., None);
        let rects = range_rects(&lines, 1, 5, 4.);
        assert_eq!(
            rects.len(),
            3,
            "first line, the blank line, last line: {rects:?}"
        );
        assert_eq!(
            rects.iter().map(|r| r.y).collect::<Vec<_>>(),
            [0., 22., 44.]
        );
        assert!(rects[0].x > 0., "starts after the `a`");
        assert_eq!(
            rects[1],
            Rect::new(0., 22., 4., 22.),
            "a blank line is only its break"
        );
        assert_eq!(rects[2].x, 0.);
        assert!(range_rects(&lines, 2, 2, 4.).is_empty());
        assert_eq!(
            range_rects(&lines, 0, 2, 4.).len(),
            1,
            "stopping before the newline does not select it"
        );
    }
}
