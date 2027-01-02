//! Text shaping and measuring. Needs no GPU, so layout code and tests can use it directly.
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use cosmic_text::{
    Attrs, Buffer, Ellipsize, Family, FontSystem, LayoutLine, LayoutRun, Metrics, ShapeBuffer,
    ShapeGlyph, ShapeLine, ShapeWord, Shaping, Style as FontStyle, Weight, Wrap, fontdb,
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

/// The line height, as a multiple of the font size, of text that does not set one.
pub(crate) const LINE_HEIGHT: f32 = 1.4;

/// A [`TextStyle`] with the line height it is laid out at: what it takes to shape text. The line height
/// is a multiple of the size, [`LINE_HEIGHT`] when `None`. Not a field of `TextStyle`, whose fields are
/// all public.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Font {
    pub style: TextStyle,
    pub line_height: Option<f32>,
}

impl Font {
    /// The height of its lines, in whole logical pixels.
    pub fn height(&self) -> f32 {
        self.line_height
            .map(|times| (times, (self.style.size * times).round()))
            .filter(|&(times, height)| times > 0. && height.is_finite())
            // At least a pixel: cosmic-text does not take a line height of zero.
            .map_or_else(
                || Shaper::line_height(self.style.size),
                |(_, height)| height.max(1.),
            )
    }
}

impl From<TextStyle> for Font {
    fn from(style: TextStyle) -> Font {
        Font {
            style,
            line_height: None,
        }
    }
}

impl From<f32> for Font {
    fn from(size: f32) -> Font {
        TextStyle::new(size).into()
    }
}

type FontKey = (Option<Cow<'static, str>>, u16, bool);

/// Text, style, the wrap width's bits (none: one line) and each span's length and font (none: plain text).
type ShapedKey = (
    String,
    (u32, Option<&'static str>, u16, bool),
    // The line height's bits.
    u32,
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

/// Korean: syllables, and the jamo of decomposed (NFD) and compatibility text.
fn is_hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{A960}'..='\u{A97F}'
        | '\u{AC00}'..='\u{D7FF}' | '\u{FFA0}'..='\u{FFDC}')
}

/// Whether words end at `c`: at whitespace, except the no-break spaces, and at a zero width space.
fn is_word_end(c: char) -> bool {
    c == '\u{200B}' || c.is_whitespace() && !matches!(c, '\u{A0}' | '\u{2007}' | '\u{202F}')
}

/// cosmic-text follows UAX #14, which lets a line break between any two Korean syllables, so wrapping
/// splits words. These are the lines of each paragraph (by index) where that happened, with the lines
/// ended at the space before such a word instead.
///
/// Paragraphs with a tab or right-to-left text are left as they are: a tab is as wide as its place on
/// the line makes it, so moving one would mean shaping the paragraph again.
fn keep_korean_words(buffer: &Buffer, size: f32, wrap: f32) -> HashMap<usize, Vec<LayoutLine>> {
    let mut scratch = ShapeBuffer::default();
    let mut kept = HashMap::new();
    for (i, line) in buffer.lines.iter().enumerate() {
        let (Some(shape), Some(layout)) = (line.shape_opt(), line.layout_opt()) else {
            continue;
        };
        let text = line.text();
        // A paragraph on one line has nothing to move.
        if layout.len() > 1
            && !shape.rtl
            && shape.spans.len() == 1
            && !text.contains('\t')
            && text.contains(is_hangul)
        {
            kept.insert(i, korean_lines(text, shape, &mut scratch, size, wrap));
        }
    }
    kept
}

/// `words` cut at every space, so a line may break there, and where the words start that
/// cosmic-text had kept together with the one before: it does not break `값 /tmp` at its space.
fn words_at_spaces(text: &str, words: &[ShapeWord]) -> (Vec<ShapeWord>, Vec<usize>) {
    let (mut split, mut glued) = (Vec::new(), Vec::new());
    for word in words {
        let is_space = |g: &ShapeGlyph| &text[g.start..g.end] == " ";
        for glyphs in word.glyphs.chunk_by(|a, b| !is_space(a) && !is_space(b)) {
            let blank = is_space(&glyphs[0]);
            if blank && !word.blank {
                glued.push(glyphs[glyphs.len() - 1].end);
            }
            split.push(ShapeWord {
                blank: word.blank || blank,
                glyphs: glyphs.to_vec(),
            });
        }
    }
    (split, glued)
}

/// The lines of `shape` (of `text`, left to right) wrapped at `wrap`, ended early before a Korean word
/// that would be split, and at a space cosmic-text would not break at by itself.
///
/// cosmic-text fills the lines here, one at a time, from the words already shaped. Shaping the text of
/// a line again could change its width, as fonts may kern across a space: text would then not fit the
/// box that was measured for it.
fn korean_lines(
    text: &str,
    shape: &ShapeLine,
    scratch: &mut ShapeBuffer,
    size: f32,
    wrap: f32,
) -> Vec<LayoutLine> {
    // Where each word starts, and whether it is Korean: found once, however many lines a word fills.
    let kinds: Vec<(usize, bool)> = text
        .split(is_word_end)
        .map(|w| {
            let start = w.as_ptr() as usize - text.as_ptr() as usize;
            (start, w.contains(is_hangul))
        })
        .collect();
    // Lines are only ended early at a space: what follows the last one is laid out in one go.
    let last_space = text.rfind(' ');
    let (words, glued) = words_at_spaces(text, &shape.spans[0].words);
    let mut probe = shape.clone();
    let mut layout = Vec::new();
    let mut lines = Vec::new();
    // The byte the next line starts at, and the first word reaching past it.
    let (mut from, mut first) = (0, 0);
    loop {
        let to_the_end = last_space.is_none_or(|space| from > space);
        // Enough words to fill a line and spill over.
        let (mut width, mut spilled) = (0., 0);
        let line = &mut probe.spans[0].words;
        line.clear();
        for word in &words[first..] {
            let mut word = word.clone();
            word.glyphs.retain(|g| g.start >= from);
            width += word.width(size);
            spilled += usize::from(!word.blank && width > wrap);
            line.push(word);
            if spilled == 2 && !to_the_end {
                break;
            }
        }
        probe.layout_to_buffer(
            scratch,
            size,
            Some(wrap),
            Wrap::WordOrGlyph,
            Ellipsize::None,
            None,
            &mut layout,
            None,
            Default::default(),
        );
        // The next line, past `from`, so this ends even where nothing fits and a line comes out empty.
        let next = layout
            .iter()
            .enumerate()
            .filter_map(|(i, l)| Some((i, l.glyphs.iter().map(|g| g.start).min()?)))
            .find(|&(_, next)| next > from);
        let Some((filled, next)) = next.filter(|_| !to_the_end) else {
            lines.append(&mut layout);
            return lines;
        };
        let inside_a_word =
            !text[..next].ends_with(is_word_end) && !text[next..].starts_with(is_word_end);
        let start = if inside_a_word {
            let (word, korean) = kinds[kinds.partition_point(|&(start, _)| start <= next) - 1];
            // A word that starts its line is wider than the line, and may be split.
            (korean && text[..word].ends_with(' ')).then_some(word)
        } else {
            let word = text.len() - text[next..].trim_start_matches(' ').len();
            glued.binary_search(&word).is_ok().then_some(word)
        };
        let start = start.filter(|&start| start > from);
        for mut line in layout.drain(..filled) {
            end_line(&mut line, text, start, wrap);
            lines.push(line);
        }
        from = start.unwrap_or(next);
        first = words.partition_point(|w| w.glyphs.iter().all(|g| g.end <= from));
    }
}

/// Ends a soft-wrapped `line` before `next`, the word that starts the next one, when given. The space
/// before that word is left out, as are any others at the end that the line has no room for.
fn end_line(line: &mut LayoutLine, text: &str, next: Option<usize>, wrap: f32) {
    let glyphs = &mut line.glyphs;
    let count = glyphs.len();
    if let Some(next) = next {
        glyphs.retain(|g| g.start < next);
    }
    // A line inside the paragraph keeps one glyph, which tells where it is.
    while let Some(g) = glyphs.last().filter(|g| glyphs.len() > 1 || g.start == 0)
        && &text[g.start..g.end] == " "
        && (Some(g.end) == next || g.x + g.w > wrap)
    {
        glyphs.pop();
    }
    if glyphs.len() < count {
        line.w = glyphs.last().map_or(0., |g| g.x + g.w);
    }
}

/// Laid-out text whose lines all have their baseline at the same height.
pub(crate) struct ShapedText {
    buffer: Buffer,
    /// The paragraphs that do not have the lines cosmic-text gave them: see [`keep_korean_words`].
    kept: HashMap<usize, Vec<LayoutLine>>,
    /// Distance from the top of a line to its baseline; cosmic-text's own when `None`.
    baseline: Option<f32>,
}

impl ShapedText {
    /// The lines of the text. cosmic-text centers each line by the fonts its glyphs came from, which
    /// puts Korean in a fallback font higher than Latin next to it; here `line_y` depends on the
    /// style alone.
    pub(crate) fn layout_runs(&self) -> impl Iterator<Item = LayoutRun<'_>> {
        let line_height = self.buffer.metrics().line_height;
        let mut top = 0.;
        let paragraphs = self.buffer.lines.iter().enumerate();
        paragraphs
            .flat_map(|(i, paragraph)| {
                let lines = self.kept.get(&i).map(Vec::as_slice);
                let lines = lines
                    .or(paragraph.layout_opt().map(Vec::as_slice))
                    .unwrap_or_default();
                lines.iter().map(move |line| (i, paragraph, line))
            })
            .map(move |(line_i, paragraph, line)| {
                let height = line.line_height_opt.unwrap_or(line_height);
                let line_top = top;
                top += height;
                let line_y = match self.baseline {
                    Some(baseline) => line_top + baseline,
                    // Where cosmic-text puts it.
                    None => {
                        let glyphs = line.max_ascent + line.max_descent;
                        line_top + (height - glyphs) / 2. + line.max_ascent
                    }
                };
                LayoutRun {
                    line_i,
                    text: paragraph.text(),
                    rtl: paragraph.shape_opt().is_some_and(|shape| shape.rtl),
                    glyphs: &line.glyphs,
                    decorations: &line.decorations,
                    line_y,
                    line_top,
                    line_height: height,
                    line_w: line.w,
                }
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

    /// Height of one line of text at `size`, unless an [`Element::line_height`](crate::Element::line_height)
    /// or an [`InputStyle::line_height`](crate::InputStyle::line_height) says otherwise.
    pub fn line_height(size: f32) -> f32 {
        (size * LINE_HEIGHT).round()
    }

    /// The size of `text` wrapped to lines at most `max_width` wide: at spaces, or between characters
    /// when a single word is wider than that (so unspaced Korean or CJK text breaks anywhere). Explicit
    /// `\n` start new lines; each line is [`Shaper::line_height`] tall. The width is the longest line.
    ///
    /// A Korean word is kept whole when a plain space (U+0020) comes before it. It may still break
    /// between syllables in a paragraph with a tab or right-to-left text, or next to other spaces
    /// such as U+3000 or U+200B.
    pub fn wrapped_size(
        &mut self,
        text: &str,
        style: impl Into<TextStyle>,
        max_width: f32,
    ) -> (f32, f32) {
        self.measure(text, &[], Into::<TextStyle>::into(style), Some(max_width))
    }

    /// The width of `text` without wrapping: that of its longest line when it has line breaks.
    pub fn width(&mut self, text: &str, style: impl Into<TextStyle>) -> f32 {
        self.measure(text, &[], Into::<TextStyle>::into(style), None)
            .0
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
            Into::<TextStyle>::into(style),
            Some(max_width),
        )
    }

    /// Like [`Shaper::width`], for the spans of a [`rich_text`](crate::rich_text).
    pub fn rich_width(&mut self, spans: &[Span], style: impl Into<TextStyle>) -> f32 {
        let style: TextStyle = style.into();
        self.measure(&crate::rich::concat(spans), spans, style, None)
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
        self.span_runs_at(spans, Into::<TextStyle>::into(style).into(), wrap)
    }

    /// [`Shaper::span_runs`] at a line height of the caller's choosing.
    pub(crate) fn span_runs_at(
        &mut self,
        spans: &[Span],
        font: Font,
        wrap: Option<f32>,
    ) -> Vec<SpanRun> {
        let (buffer, _) =
            self.buffer_and_fonts_wrapped(&crate::rich::concat(spans), spans, font, wrap);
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
        style: impl Into<Font>,
        wrap: Option<f32>,
    ) -> (f32, f32) {
        let font = style.into();
        let (buffer, _) = self.buffer_and_fonts_wrapped(text, spans, font, wrap);
        let (mut width, mut lines) = (0f32, 0usize);
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            lines += 1;
        }
        (width, lines.max(1) as f32 * font.height())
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

    /// The lines `text` is laid out in when wrapped at `wrap` (none: only at line breaks), for placing a
    /// caret.
    pub(crate) fn visual_lines(
        &mut self,
        text: &str,
        style: impl Into<Font>,
        wrap: Option<f32>,
    ) -> Vec<VisualLine> {
        let (buffer, _) = self.buffer_and_fonts_wrapped(text, &[], style, wrap);
        // Glyph offsets count from the start of their paragraph.
        let mut starts = vec![0];
        for (i, line) in buffer.buffer.lines.iter().enumerate() {
            starts.push(starts[i] + line.text().len() + line.ending().as_str().len());
        }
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
        style: impl Into<Font>,
        wrap: Option<f32>,
    ) -> (&ShapedText, &mut FontSystem) {
        let font: Font = style.into();
        let (style, line_height) = (font.style, font.height());
        let frame = self.frame;
        let fonts: Vec<FontKey> = spans.iter().map(|s| span_font(s, style)).collect();
        let entry = self
            .shaped
            .entry((
                text.to_string(),
                style.key(),
                line_height.to_bits(),
                wrap.map(f32::to_bits),
                spans
                    .iter()
                    .zip(&fonts)
                    .map(|(s, font)| (s.text.len(), font.clone()))
                    .collect(),
            ))
            .or_insert_with(|| {
                let size = style.size;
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
                let kept = wrap
                    .filter(|_| text.contains(is_hangul))
                    .map(|wrap| keep_korean_words(&buffer, size, wrap))
                    .unwrap_or_default();
                let extent = *self
                    .extents
                    .entry(base_font)
                    .or_insert_with_key(|font| primary_extent(&mut self.fonts, font));
                // The font's ascent and descent, centered in the line.
                let baseline = extent.map(|(ascent, descent)| {
                    let (ascent, descent) = (size * ascent, size * descent);
                    (line_height - (ascent + descent)) / 2. + ascent
                });
                let shaped = ShapedText {
                    buffer,
                    kept,
                    baseline,
                };
                (shaped, frame)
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
    fn a_line_height_that_is_no_size_gives_the_default() {
        let height = |times| {
            let mut font = Font::from(16.);
            font.line_height = Some(times);
            font.height()
        };
        for times in [0., -1., f32::NAN, f32::INFINITY, f32::MAX] {
            assert_eq!(height(times), 22., "{times}");
        }
        assert_eq!((height(2.), height(0.001)), (32., 1.));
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

    // ---- Korean words ----

    const PROSE: &str =
        "저장하지 않은 변경 사항이 있습니다. 창을 닫으면 작업한 내용이 모두 사라집니다.";
    const MIXED: &str = "설정 파일은 /Users/guest/설정.toml 또는 /tmp 에 123개를 (기본값)은 둡니다 -- 그림.png를 \
                         한글 and English 섞인 文章 漢字かな 그리고 another-word";
    const JAMO: &str = "ㅋㅋㅋㅋ 정말 ㅏㅏㅏㅏ 그렇네 ㄱㄱㄱ 맞아요";
    const SPACED: &str =
        "저장하지   않은    변경     사항이 있습니다.  창을  닫으면   작업한      내용이  모두";

    /// `text` with its Hangul syllables decomposed into jamo, as macOS file names are.
    fn nfd(text: &str) -> String {
        let jamo = |base: u32, i: u32| char::from_u32(base + i).unwrap();
        let mut out = String::new();
        for c in text.chars() {
            match u32::from(c).checked_sub(0xAC00).filter(|&i| i < 11172) {
                Some(i) => {
                    out.extend([jamo(0x1100, i / 588), jamo(0x1161, i % 588 / 28)]);
                    if i % 28 > 0 {
                        out.push(jamo(0x11A7, i % 28));
                    }
                }
                None => out.push(c),
            }
        }
        out
    }

    fn korean_texts() -> [String; 4] {
        [PROSE.into(), MIXED.into(), JAMO.into(), nfd(PROSE)]
    }

    /// Words as a reader sees them, with the byte each starts at.
    fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
        text.split_whitespace()
            .map(move |w| (w.as_ptr() as usize - text.as_ptr() as usize, w))
    }

    fn is_korean(word: &str) -> bool {
        word.chars()
            .any(|c| matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7A3}'))
    }

    fn line_texts<'a>(shaper: &mut Shaper, text: &'a str, width: f32) -> Vec<&'a str> {
        shaper
            .visual_lines(text, 14., Some(width))
            .iter()
            .map(|l| &text[l.start..l.end])
            .collect()
    }

    /// What cosmic-text lays out by itself: each line's paragraph, width and glyphs.
    type Laid = Vec<(usize, u32, Vec<(usize, usize, u32, u32)>)>;

    fn laid<'a>(runs: impl Iterator<Item = LayoutRun<'a>>) -> Laid {
        runs.map(|r| {
            let glyphs = r
                .glyphs
                .iter()
                .map(|g| (g.start, g.end, g.x.to_bits(), g.w.to_bits()))
                .collect();
            (r.line_i, r.line_w.to_bits(), glyphs)
        })
        .collect()
    }

    fn cosmic_alone(shaper: &mut Shaper, text: &str, width: f32) -> Laid {
        let mut buffer = Buffer::new(&mut shaper.fonts, Metrics::new(14., 20.));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_size(Some(width), None);
        buffer.set_text(text, &Attrs::new(), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut shaper.fonts, false);
        laid(buffer.layout_runs())
    }

    fn ours(shaper: &mut Shaper, text: &str, width: f32) -> Laid {
        let (buffer, _) =
            shaper.buffer_and_fonts_wrapped(text, &[], TextStyle::new(14.), Some(width));
        laid(buffer.layout_runs())
    }

    #[test]
    fn a_korean_word_that_does_not_fit_moves_to_the_next_line_whole() {
        let mut shaper = Shaper::new();
        let width = shaper.width("저장하지 않은 변", 14.) + 0.5;
        assert_eq!(line_texts(&mut shaper, PROSE, width)[0], "저장하지 않은");
    }

    #[test]
    fn the_space_before_a_slash_is_a_place_to_wrap_like_any_other() {
        let mut shaper = Shaper::new();
        let width = shaper.width("설정 파일은 /", 14.) + 0.5;
        assert_eq!(line_texts(&mut shaper, MIXED, width)[0], "설정 파일은");
    }

    #[test]
    fn a_word_wider_than_the_line_starts_its_own_line_and_breaks_between_syllables() {
        let mut shaper = Shaper::new();
        let lines = line_texts(&mut shaper, "앞 가나다라마바사아자차카타파하", 70.);
        assert_eq!(lines[0], "앞");
        assert!(lines.len() > 2, "{lines:?}");
        assert_eq!(lines[1..].concat(), "가나다라마바사아자차카타파하");
    }

    /// How wide `bytes` of `text` are in their paragraph: alone they can be kerned otherwise.
    fn width_in_place(paragraph: &VisualLine, bytes: std::ops::Range<usize>) -> f32 {
        let glyphs = paragraph.glyphs.iter();
        glyphs.filter(|g| bytes.contains(&g.0)).map(|g| g.3).sum()
    }

    #[test]
    fn no_korean_word_that_fits_a_line_is_ever_broken_in_two() {
        let mut shaper = Shaper::new();
        for style in fonts() {
            for text in korean_texts().iter().map(String::as_str).chain([SPACED]) {
                let paragraph = shaper.visual_lines(text, style, None).remove(0);
                for width in (40..420).step_by(3) {
                    let width = width as f32 + 0.5;
                    let lines = shaper.visual_lines(text, style, Some(width));
                    for (start, word) in words(text).filter(|(_, w)| is_korean(w)) {
                        let end = start + word.len();
                        assert!(
                            width_in_place(&paragraph, start..end) > width - 0.01
                                || lines.iter().any(|l| l.start <= start && end <= l.end),
                            "{word:?} is broken at {width}, {style:?}: {lines:?}"
                        );
                    }
                    // Every visible character is on exactly one line, in order.
                    let mut at = 0;
                    for l in &lines {
                        assert!(l.start >= at && text[at..l.start].trim().is_empty());
                        at = l.end;
                    }
                    assert!(text[at..].trim().is_empty(), "{text:?} at {width}");
                }
            }
        }
    }

    #[test]
    fn a_korean_word_moves_down_only_when_it_does_not_fit() {
        let mut shaper = Shaper::new();
        for style in fonts() {
            for text in korean_texts() {
                let paragraph = shaper.visual_lines(&text, style, None).remove(0);
                for width in (40..420).step_by(3) {
                    let width = width as f32 + 0.5;
                    let lines = shaper.visual_lines(&text, style, Some(width));
                    for pair in lines.windows(2) {
                        let next = words(&text).find(|&(start, _)| start == pair[1].start);
                        let Some((start, word)) = next.filter(|(_, w)| is_korean(w)) else {
                            continue;
                        };
                        let joined = pair[0].start..start + word.len();
                        assert!(
                            width_in_place(&paragraph, joined) > width - 0.01,
                            "{word:?} had room at {width}, {style:?}"
                        );
                    }
                }
            }
        }
    }

    /// Fonts that differ in the width of a space and in kerning across one (Futura does that), so that
    /// what holds does not hang on the system's own. One that is not installed is the system's again.
    fn fonts() -> impl Iterator<Item = TextStyle> {
        let named = [
            "Futura",
            "Arial Unicode MS",
            "Menlo",
            "Malgun Gothic",
            "Consolas",
        ];
        let named = named.into_iter().map(|f| TextStyle::new(14.).family(f));
        [TextStyle::new(14.)].into_iter().chain(named)
    }

    #[test]
    fn korean_text_measures_the_width_and_lines_it_is_drawn_with() {
        let mut shaper = Shaper::new();
        for style in fonts() {
            for text in korean_texts() {
                for width in (40..420).step_by(3) {
                    let width = width as f32 + 0.5;
                    let (measured, height) = shaper.wrapped_size(&text, style, width);
                    assert!(measured <= width, "{measured} at {width}: {text:?}");
                    let lines = shaper.visual_lines(&text, style, Some(width));
                    assert_eq!(lines.len() as f32 * Shaper::line_height(14.), height);
                    // A box as wide as its text gives it the same lines.
                    let again = shaper.wrapped_size(&text, style, measured + 0.01).1;
                    assert_eq!(again, height, "{measured} of {width}, {style:?}: {text:?}");
                    let drawn = crate::layout::wrap_width(measured);
                    let drawn = shaper.wrapped_size(&text, style, drawn).1;
                    assert!(
                        drawn <= height,
                        "{measured} of {width}, {style:?}: {text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn runs_of_spaces_overflow_no_more_often_than_without_word_wrapping() {
        let mut shaper = Shaper::new();
        let (mut before, mut after) = ((0, 0), (0, 0));
        for width in 40..420 {
            let width = width as f32 + 0.5;
            let again = |l: &Laid| {
                let widest = l.iter().map(|l| f32::from_bits(l.1)).fold(0., f32::max);
                crate::layout::wrap_width(widest)
            };
            let over = |l: &Laid| l.iter().filter(|l| f32::from_bits(l.1) > width).count();
            let native = cosmic_alone(&mut shaper, SPACED, width);
            let kept = ours(&mut shaper, SPACED, width);
            before.0 += over(&native);
            after.0 += over(&kept);
            before.1 += usize::from(
                cosmic_alone(&mut shaper, SPACED, again(&native)).len() != native.len(),
            );
            after.1 += usize::from(ours(&mut shaper, SPACED, again(&kept)).len() != kept.len());
        }
        assert!(
            after.0 <= before.0,
            "overflowing lines: {before:?} -> {after:?}"
        );
        assert!(
            after.1 <= before.1,
            "unstable widths: {before:?} -> {after:?}"
        );
    }

    #[test]
    fn spaces_the_line_above_has_no_room_for_are_left_out_of_both() {
        let mut shaper = Shaper::new();
        let text = ".x     .다";
        let width = shaper.width(".x   ", 14.) + 0.5;
        let lines = shaper.visual_lines(text, 14., Some(width));
        assert!(lines.iter().all(|l| l.width <= width), "{lines:?}");
        assert_eq!(&text[lines.last().unwrap().start..], ".다");
    }

    #[test]
    fn spaces_the_line_above_has_room_for_stay_on_it() {
        let mut shaper = Shaper::new();
        // Before a word that cosmic-text breaks at, and one that it does not.
        for text in ["값은    나다", "값은    /tmp"] {
            for style in fonts() {
                let paragraph = shaper.visual_lines(text, style, None).remove(0);
                let width = width_in_place(&paragraph, 0..9) + 0.1;
                let lines = shaper.visual_lines(text, style, Some(width));
                assert_eq!(&text[lines[0].start..lines[0].end], "값은   ", "{style:?}");
                assert_eq!(lines[1].start, 10);
            }
        }
    }

    #[test]
    fn a_space_cosmic_text_does_not_break_at_still_ends_a_line() {
        let mut shaper = Shaper::new();
        // UAX #14 allows no break between `(` and what follows, spaces or not.
        let text = "가나 (  값은 둡니다";
        let width = shaper.width("가나 ( ", 14.) + 0.5;
        assert_eq!(line_texts(&mut shaper, text, width)[0].trim_end(), "가나 (");
        // A space before the only word of a line is such a place too.
        let width = shaper.width(" 가나다", 14.) - 1.;
        assert_eq!(line_texts(&mut shaper, " 가나다", width), ["", "가나다"]);
    }

    #[test]
    fn a_paragraph_with_a_tab_is_left_to_cosmic_text() {
        let mut shaper = Shaper::new();
        for text in [
            "저장하지 않은\t변경 사항이 있습니다. 창을 닫으면\t",
            "한글이다\t\t\t\t값은",
        ] {
            for width in 20..300 {
                let width = width as f32 + 0.5;
                assert_eq!(
                    ours(&mut shaper, text, width),
                    cosmic_alone(&mut shaper, text, width),
                    "{width}"
                );
            }
        }
        // Only that paragraph.
        let width = shaper.width("저장하지 않은 변", 14.) + 0.5;
        let lines = line_texts(&mut shaper, "가\t나\n저장하지 않은 변경", width);
        assert_eq!(lines, ["가\t나", "저장하지 않은", "변경"]);
    }

    #[test]
    fn a_word_without_korean_breaks_as_before_in_korean_text() {
        let mut shaper = Shaper::new();
        let text = "한 文章漢字文章漢字文章漢字 Supercalifragilistic";
        for width in 30..200 {
            let width = width as f32 + 0.5;
            let native = cosmic_alone(&mut shaper, text, width);
            // But for a space at the end of a line that has no room for it.
            let native: Vec<_> = native
                .iter()
                .map(|(_, _, glyphs)| text[glyphs[0].0..glyphs[glyphs.len() - 1].1].trim_end())
                .collect();
            let lines = line_texts(&mut shaper, text, width);
            let lines: Vec<_> = lines.iter().map(|l| l.trim_end()).collect();
            assert_eq!(lines, native, "{width}");
        }
    }

    #[test]
    fn text_without_korean_is_laid_out_as_cosmic_text_does_it() {
        let mut shaper = Shaper::new();
        for text in [
            "Closing the window   discards /Users/guest/file-name.txt\tand everything you did.",
            "关闭窗口后，所做的工作都会消失。ウィンドウを閉じると作業内容は失われます。",
            "a\r\nb c d e f g h\n\nsupercalifragilisticexpialidocious",
        ] {
            for width in 20..300 {
                let width = width as f32 + 0.5;
                assert_eq!(
                    ours(&mut shaper, text, width),
                    cosmic_alone(&mut shaper, text, width),
                    "{width}"
                );
            }
        }
    }

    #[test]
    fn a_paragraph_with_right_to_left_text_is_left_to_cosmic_text() {
        let mut shaper = Shaper::new();
        for text in ["저장 שלום עולם 저장하지않은 변경", "שלום 저장하지않은 עולם"]
        {
            for width in 30..200 {
                let width = width as f32 + 0.5;
                assert_eq!(
                    ours(&mut shaper, text, width),
                    cosmic_alone(&mut shaper, text, width),
                    "{width}"
                );
            }
        }
    }

    #[test]
    fn line_offsets_count_every_kind_of_line_break() {
        let mut shaper = Shaper::new();
        let text = "가나다 라마바 사아자\r\n차카타 파하거\r너더러 머버서";
        let width = shaper.width("라마바", 14.) + 0.5;
        assert_eq!(
            line_texts(&mut shaper, text, width),
            [
                "가나다",
                "라마바",
                "사아자",
                "차카타",
                "파하거",
                "너더러",
                "머버서"
            ]
        );
        let lines = shaper.visual_lines(text, 14., Some(width));
        assert_eq!(
            lines.iter().map(|l| l.hard_end).collect::<Vec<_>>(),
            [false, false, true, false, true, false, true]
        );
    }

    #[test]
    fn spans_of_different_fonts_wrap_at_words_and_keep_their_glyphs() {
        let mut shaper = Shaper::new();
        let spans = [
            Span::new("저장하지 않은 변"),
            Span::new("경 사항이").bold(),
            Span::new(" 있습니다. "),
            Span::new("자세히 알아보기").family(crate::os::MONOSPACE),
            Span::new("\n창을 닫으면 "),
            Span::new("사라집니다").italic(),
        ];
        let text = crate::rich::concat(&spans);
        let span_of = |byte: usize| {
            let mut end = 0;
            spans
                .iter()
                .position(|s| {
                    end += s.text.len();
                    byte < end
                })
                .unwrap()
        };
        for width in 130..420 {
            let width = width as f32 + 0.5;
            let (buffer, _) =
                shaper.buffer_and_fonts_wrapped(&text, &spans, TextStyle::new(14.), Some(width));
            let (mut at, mut paragraph, mut lines) = (0, usize::MAX, Vec::new());
            for run in buffer.layout_runs() {
                if run.line_i != paragraph {
                    paragraph = run.line_i;
                    at += text[at..].find(run.text).expect("its text, in order");
                }
                for g in run.glyphs {
                    assert_eq!(g.metadata, span_of(at + g.start), "at {width}");
                }
                let start = run.glyphs.iter().map(|g| g.start).min().unwrap();
                let end = run.glyphs.iter().map(|g| g.end).max().unwrap();
                lines.push(at + start..at + end);
                if run.glyphs.iter().any(|g| g.end == run.text.len()) {
                    at += run.text.len();
                }
            }
            for (start, word) in words(&text) {
                assert!(
                    lines
                        .iter()
                        .any(|l| l.start <= start && start + word.len() <= l.end),
                    "{word:?} is broken at {width}: {lines:?}"
                );
            }
        }
    }
}
