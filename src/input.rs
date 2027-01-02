//! A text field: [`TextInput`] holds the editing state and [`text_input`] draws it. A field is a single
//! line unless [`TextInput::set_multiline`] makes it a text area.
//!
//! The app keeps one [`TextInput`] per field in its state. Drawing and mouse handling go through the
//! element returned by [`text_input`]; keyboard and input-method events are forwarded by the app from
//! [`View::event`](crate::View::event) to [`TextInput::event`], which also reports edits and Enter:
//!
//! ```ignore
//! struct Form { name: TextInput, note: TextInput }
//!
//! impl View for Form {
//!     fn view(&self, cx: &mut Cx) -> Element<Self> {
//!         let style = InputStyle::new(16.).placeholder("Name");
//!         div().px(12.).py(8.).bg(white).rounded(8.)
//!             .child(text_input(&self.name, &style, cx, |s: &mut Form| &mut s.name))
//!         // ... a second text_input for `note`
//!     }
//!     fn event(&mut self, event: &Event, cx: &mut Cx) {
//!         if self.name.event(event, cx) == InputChange::Submitted { /* Enter pressed */ }
//!         self.note.event(event, cx);
//!     }
//! }
//! ```
//!
//! **Focus.** Each state has its own `focused` flag. Pressing a field focuses it; pressing anywhere
//! else (the fields' outside-press handlers) blurs it, so at most one field is focused. Keys only
//! reach the focused field. Tab and Escape are reported as [`InputChange::Tab`] / [`InputChange::Escape`]
//! for the app to act on (see [`cycle_focus`]).
//!
//! **Multiple lines.** `set_multiline(true)` turns a field into a text area: line breaks are kept when
//! typing, pasting and composing, long lines wrap at the element's width, the element grows with its
//! text (up to [`InputStyle::max_height`], then it scrolls and follows the caret), Up and Down move
//! between lines keeping the column, and Home and End go to the start and end of the line. What Enter
//! does is the app's choice ([`EnterKey`]): a chat box submits on Enter and breaks the line on
//! Shift+Enter, a note field does the opposite. A masked field is always a single line.
use std::{
    cell::Cell,
    ops::Range,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use crate::{
    element::{Element, div, rich_text, text},
    event::{Event, Ime, Key, Modifiers, NamedKey},
    layout::wrap_width,
    rich::{Decoration, Span},
    scene::{Color, Rect},
    shaper::{self, Font, LINE_HEIGHT, Shaper, SpanRun, TextStyle, VisualLine},
    shell::Cx,
};

const BLINK: Duration = Duration::from_millis(530);
/// Room after the text so the caret at the end is not clipped.
const CARET_ROOM: f32 = 2.;
/// How wide, as a share of the font size, a selected line break is drawn at the end of its line.
const NEWLINE_WIDTH: f32 = 0.3;
/// How far the background of a mark reaches past its text on the left and right.
const MARK_PAD: f32 = 2.;
const MARK_RADIUS: f32 = 6.;

/// What a masked field draws for each character.
const MASK: char = '•';

/// What an event did to a field, for the app to react to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputChange {
    /// Nothing the app needs to know about (the caret may still have moved).
    None,
    /// The text changed (typing, deleting, pasting, committing a composition).
    Edited,
    /// Enter was pressed in the focused field.
    Submitted,
    /// Tab was pressed; `back` when Shift was held. Move focus with [`cycle_focus`].
    Tab { back: bool },
    /// Escape was pressed in the focused field.
    Escape,
}

/// What Enter does in a [multiline](TextInput::set_multiline) field. A single-line field always
/// submits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum EnterKey {
    /// Enter inserts a line break, and Cmd+Enter (Ctrl+Enter elsewhere) submits: a note or comment box.
    #[default]
    Newline,
    /// Enter submits ([`InputChange::Submitted`]) and Shift+Enter inserts a line break: a chat box.
    Submit,
}

/// The state of one text field (a single line unless [`TextInput::set_multiline`] says otherwise): text, caret and selection, the input method's
/// provisional text, and whether the field has keyboard focus.
///
/// All offsets are byte indices on `char` boundaries. Editing methods work without a window, so they
/// can be tested headlessly; [`TextInput::event`] maps real events onto them.
pub struct TextInput {
    id: u64,
    text: String,
    caret: usize,
    anchor: usize,
    preedit: String,
    focused: bool,
    window_active: bool,
    epoch: Instant,
    revision: u64,
    /// The look the field was last drawn with; events need it to measure text.
    style: Cell<Font>,
    ime_enabled: Cell<bool>,
    masked: bool,
    emacs_keys: bool,
    multiline: bool,
    enter: EnterKey,
    /// The width the text was last laid out at in a multiline field (events need it to find lines).
    wrap: Cell<Option<f32>>,
    /// The caret sits at the end of a soft-wrapped line rather than at the start of the next one.
    upstream: bool,
    /// The column Up and Down aim for, so a short line in between does not lose it.
    goal_x: Option<f32>,
}

impl Default for TextInput {
    fn default() -> Self {
        Self::new()
    }
}

impl TextInput {
    pub fn new() -> TextInput {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        TextInput {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            text: String::new(),
            caret: 0,
            anchor: 0,
            preedit: String::new(),
            focused: false,
            window_active: true,
            epoch: Instant::now(),
            revision: 0,
            style: Cell::new(Font::from(14.)),
            ime_enabled: Cell::new(false),
            masked: false,
            emacs_keys: true,
            multiline: false,
            enter: EnterKey::default(),
            wrap: Cell::new(None),
            upstream: false,
            goal_x: None,
        }
    }

    pub fn with_text(text: impl Into<String>) -> TextInput {
        let mut input = Self::new();
        input.set_text(text);
        input
    }

    // ---- masking -----------------------------------------------------------------------------

    /// Turns password-style masking on or off (off by default). While masked the field draws one
    /// `•` per character and never puts its text on the clipboard ([`copy`](Self::copy) and
    /// [`cut`](Self::cut) do nothing; paste still works). [`text`](Self::text) stays the plain text,
    /// and the caret, selection, clicks and composition all follow the masked display. Moving, selecting and
    /// deleting by words take the whole text as one word, so that they do not show where its spaces are.
    pub fn set_masked(&mut self, masked: bool) {
        self.masked = masked;
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    /// Whether Ctrl+A and Ctrl+E move to the start and end of the line on macOS, as in its native
    /// text fields (on by default). Turn it off for an app that gives those keys another meaning;
    /// elsewhere Ctrl is the shortcut modifier and the keys never do this.
    pub fn set_emacs_keys(&mut self, on: bool) {
        self.emacs_keys = on;
    }

    /// Whether Ctrl+A and Ctrl+E move to the line start and end (see [`TextInput::set_emacs_keys`]).
    pub fn is_emacs_keys(&self) -> bool {
        self.emacs_keys
    }

    /// Makes the field a text area (off by default): line breaks are kept, long lines wrap at the
    /// field's width, and Up and Down move between lines. See [`EnterKey`] for what Enter does and
    /// [`InputStyle::max_height`] for how tall the field may grow. Turning it off again removes the line
    /// breaks from the text. A [masked](Self::set_masked) field stays a single line.
    pub fn set_multiline(&mut self, multiline: bool) {
        self.multiline = multiline;
        if !multiline && self.text.contains(['\n', '\r']) {
            let text = std::mem::take(&mut self.text);
            self.set_text(text);
        }
    }

    /// Whether the field is drawn and edited as several lines (see [`TextInput::set_multiline`]).
    pub fn is_multiline(&self) -> bool {
        self.multiline && !self.masked
    }

    /// Chooses what Enter does in a multiline field ([`EnterKey::Newline`] by default).
    pub fn set_enter_key(&mut self, enter: EnterKey) {
        self.enter = enter;
    }

    /// What Enter does in a multiline field (see [`TextInput::set_enter_key`]).
    pub fn enter_key(&self) -> EnterKey {
        self.enter
    }

    /// `s` with what the field cannot hold dropped: control characters, and line breaks unless it is
    /// multiline (where `\r\n` and `\r` become `\n`).
    fn sanitize(&self, s: &str) -> String {
        if !self.is_multiline() {
            return single_line(s);
        }
        s.replace("\r\n", "\n")
            .chars()
            .map(|c| if c == '\r' { '\n' } else { c })
            .filter(|&c| c == '\n' || !c.is_control())
            .collect()
    }

    /// `s` as drawn: itself, or one bullet per character when masked.
    fn display(&self, s: &str) -> String {
        if self.masked {
            MASK.to_string().repeat(s.chars().count())
        } else {
            s.to_string()
        }
    }

    /// The byte offset in the drawn text of the plain-text byte offset `byte`.
    fn to_display(&self, byte: usize) -> usize {
        if self.masked {
            self.text[..byte.min(self.text.len())].chars().count() * MASK.len_utf8()
        } else {
            byte
        }
    }

    /// The plain-text byte offset (on a char boundary) for a byte offset in the drawn text.
    fn from_display(&self, shown: usize) -> usize {
        if !self.masked {
            return shown;
        }
        self.text
            .char_indices()
            .nth(shown / MASK.len_utf8())
            .map_or(self.text.len(), |(i, _)| i)
    }

    /// The drawn text without the composition, for mapping clicks.
    fn display_text(&self) -> String {
        self.display(&self.text)
    }

    // ---- reading -----------------------------------------------------------------------------

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The caret's byte index.
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selected byte range `(start, end)`; empty (`start == end`) when nothing is selected.
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn selected_text(&self) -> &str {
        let (a, b) = self.selection();
        &self.text[a..b]
    }

    /// The text an input method is composing, shown at the caret but not yet part of [`TextInput::text`].
    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    pub fn is_composing(&self) -> bool {
        !self.preedit.is_empty()
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Counts text changes; compare two readings to see whether the text changed in between.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    // ---- focus -------------------------------------------------------------------------------

    /// Gives this field keyboard focus. Blur the others yourself when focusing from code; pressing a
    /// field does that automatically.
    pub fn focus(&mut self) {
        self.focused = true;
        self.restart_blink();
    }

    /// Takes focus away and abandons an unfinished composition.
    pub fn blur(&mut self) {
        self.focused = false;
        self.preedit.clear();
        self.ime_enabled.set(false);
    }

    fn restart_blink(&mut self) {
        self.epoch = Instant::now();
    }

    // ---- editing -----------------------------------------------------------------------------

    /// Replaces the text; the caret goes to the end and the selection and composition are dropped.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = self.sanitize(&text.into());
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.settle();
        self.preedit.clear();
        self.revision += 1;
    }

    pub fn clear(&mut self) {
        self.set_text("");
    }

    /// Forgets where the caret was heading (its column for Up and Down, the end of a wrapped line):
    /// every move and edit that does not set them again calls this.
    fn settle(&mut self) {
        self.upstream = false;
        self.goal_x = None;
    }

    fn replace(&mut self, a: usize, b: usize, with: &str) {
        self.text.replace_range(a..b, with);
        self.caret = a + with.len();
        self.anchor = self.caret;
        self.settle();
        self.revision += 1;
    }

    /// Types `s` at the caret, replacing the selection. Control characters are dropped, and so are line
    /// breaks unless the field is [multiline](Self::set_multiline).
    pub fn insert(&mut self, s: &str) {
        let s = self.sanitize(s);
        let (a, b) = self.selection();
        if s.is_empty() && a == b {
            return;
        }
        self.replace(a, b, &s);
    }

    /// Deletes the selection; false when there was none.
    pub fn delete_selection(&mut self) -> bool {
        let (a, b) = self.selection();
        if a == b {
            return false;
        }
        self.replace(a, b, "");
        true
    }

    /// Backspace: the selection, else the character (or word) before the caret.
    pub fn backspace(&mut self, word: bool) {
        if self.delete_selection() || self.caret == 0 {
            return;
        }
        let from = if word {
            self.word_start(self.caret)
        } else {
            self.prev(self.caret)
        };
        self.replace(from, self.caret, "");
    }

    /// Delete: the selection, else the character after the caret (or as far as [`TextInput::move_right`] goes
    /// by word).
    pub fn delete(&mut self, word: bool) {
        if self.delete_selection() || self.caret >= self.text.len() {
            return;
        }
        let to = if word {
            self.word_right(self.caret)
        } else {
            self.next(self.caret)
        };
        self.replace(self.caret, to, "");
    }

    /// Deletes everything before the caret on its line (Cmd+Backspace); at the start of a line, the
    /// line break before it. A single-line field has one line, so this clears everything before the caret.
    pub fn delete_to_start(&mut self) {
        if self.delete_selection() {
            return;
        }
        let start = self.line_start(self.caret);
        let from = if start == self.caret {
            self.prev(self.caret)
        } else {
            start
        };
        self.replace(from, self.caret, "");
    }

    // ---- moving and selecting ----------------------------------------------------------------

    /// Puts the caret at byte `index` (clamped to a character boundary). With `extend` the selection
    /// grows from where it started, otherwise it collapses.
    pub fn move_to(&mut self, index: usize, extend: bool) {
        let mut index = index.min(self.text.len());
        while !self.text.is_char_boundary(index) {
            index -= 1;
        }
        self.caret = index;
        if !extend {
            self.anchor = index;
        }
        self.settle();
    }

    /// Left arrow. Without `extend`, a selection collapses to its start first.
    pub fn move_left(&mut self, word: bool, extend: bool) {
        let to = if word {
            self.word_start(self.caret)
        } else if self.has_selection() && !extend {
            self.selection().0
        } else {
            self.prev(self.caret)
        };
        self.move_to(to, extend);
    }

    /// Right arrow. Without `extend`, a selection collapses to its end first. By `word` it goes to the end of
    /// the word; on Windows to the start of the next one, or to the end of the line.
    pub fn move_right(&mut self, word: bool, extend: bool) {
        let to = if word {
            self.word_right(self.caret)
        } else if self.has_selection() && !extend {
            self.selection().1
        } else {
            self.next(self.caret)
        };
        self.move_to(to, extend);
    }

    /// Moves the caret to the start of its line: the text between line breaks, which is all of it in a
    /// single-line field. A wrapped line is not split here (the layout is not known); [`TextInput::event`]
    /// moves to the start of the line as drawn.
    pub fn move_home(&mut self, extend: bool) {
        self.move_to(self.line_start(self.caret), extend);
    }

    /// Moves the caret to the end of its line (see [`TextInput::move_home`]).
    pub fn move_end(&mut self, extend: bool) {
        self.move_to(self.line_end(self.caret), extend);
    }

    /// Start of the line (between line breaks) holding `index`. A field that is not multiline has one
    /// line, whatever its text holds.
    fn line_start(&self, index: usize) -> usize {
        if !self.is_multiline() {
            return 0;
        }
        self.text[..index].rfind('\n').map_or(0, |i| i + 1)
    }

    /// End of the line (before its line break) holding `index`.
    fn line_end(&self, index: usize) -> usize {
        if !self.is_multiline() {
            return self.text.len();
        }
        self.text[index..]
            .find('\n')
            .map_or(self.text.len(), |i| index + i)
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
        self.settle();
    }

    /// Selects the word around byte `index` (double click).
    pub fn select_word_at(&mut self, index: usize) {
        let (a, b) = self.word_at(index);
        self.anchor = a;
        self.caret = b;
        self.settle();
    }

    /// Selects the line (between line breaks) around byte `index` (triple click in a multiline field).
    pub fn select_line_at(&mut self, index: usize) {
        let index = index.min(self.text.len());
        self.anchor = self.line_start(index);
        self.caret = self.line_end(index);
        self.settle();
    }

    /// The word around `index`; just after a word still picks that word, in whitespace it is empty. In a
    /// [masked](Self::set_masked) field it is the whole text.
    pub fn word_at(&self, index: usize) -> (usize, usize) {
        if self.masked {
            return (0, self.text.len());
        }
        let on_word = |i: usize| self.text[i..].chars().next().is_some_and(is_word);
        let start = if index > 0 && !on_word(index) {
            self.prev(index)
        } else {
            index
        };
        if !on_word(start) {
            return (index, index);
        }
        let mut a = start;
        while a > 0 && is_word(self.text[..a].chars().next_back().unwrap()) {
            a = self.prev(a);
        }
        let mut b = start;
        while b < self.text.len() && is_word(self.text[b..].chars().next().unwrap()) {
            b = self.next(b);
        }
        (a, b)
    }

    /// The boundary before `from`, stepping over a whole cluster (a base character with its
    /// combining marks, or a decomposed Hangul syllable).
    fn prev(&self, from: usize) -> usize {
        let mut chars = self.text[..from].char_indices().rev();
        let Some((mut i, _)) = chars.next() else {
            return 0;
        };
        while self.text[i..].chars().next().is_some_and(extends) {
            match chars.next() {
                Some((j, _)) => i = j,
                None => break,
            }
        }
        i
    }

    fn next(&self, from: usize) -> usize {
        let mut chars = self.text[from..].char_indices();
        if chars.next().is_none() {
            return from;
        }
        for (i, c) in chars {
            if !extends(c) {
                return from + i;
            }
        }
        self.text.len()
    }

    fn word_start(&self, from: usize) -> usize {
        if self.masked {
            return 0;
        }
        let mut i = from;
        while i > 0 && !is_word(self.text[..i].chars().next_back().unwrap()) {
            i = self.prev(i);
        }
        while i > 0 && is_word(self.text[..i].chars().next_back().unwrap()) {
            i = self.prev(i);
        }
        i
    }

    /// Where going right by words from `from` ends, as text fields of this system do it.
    fn word_right(&self, from: usize) -> usize {
        if self.masked {
            self.text.len()
        } else if crate::os::TO_NEXT_WORD {
            self.next_word(from)
        } else {
            self.word_end(from)
        }
    }

    /// The start of the word after the one at `from`. The end of a line is a stop of its own, so that
    /// deleting the last word of a line does not join it with the next.
    fn next_word(&self, from: usize) -> usize {
        let at = |i: usize| self.text[i..].chars().next();
        if at(from) == Some('\n') {
            return self.next(from);
        }
        let mut i = from;
        while at(i).is_some_and(is_word) {
            i = self.next(i);
        }
        while at(i).is_some_and(|c| !is_word(c) && c != '\n') {
            i = self.next(i);
        }
        i
    }

    fn word_end(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.text.len() && !is_word(self.text[i..].chars().next().unwrap()) {
            i = self.next(i);
        }
        while i < self.text.len() && is_word(self.text[i..].chars().next().unwrap()) {
            i = self.next(i);
        }
        i
    }

    // ---- clipboard ---------------------------------------------------------------------------

    /// Copies the selection to the clipboard (nothing when empty, and nothing while masked).
    pub fn copy(&self, cx: &Cx) {
        if self.has_selection() && !self.masked {
            cx.set_clipboard_text(self.selected_text());
        }
    }

    /// Copies the selection, then deletes it. Does nothing while masked.
    pub fn cut(&mut self, cx: &Cx) {
        if self.masked {
            return;
        }
        self.copy(cx);
        self.delete_selection();
    }

    /// Inserts the clipboard's text, replacing the selection.
    pub fn paste(&mut self, cx: &Cx) {
        if let Some(t) = cx.clipboard_text() {
            self.insert(&t);
        }
    }

    // ---- input method ------------------------------------------------------------------------

    /// Input-method composition: provisional text is shown at the caret and only a commit changes the
    /// text. Starting a composition replaces the selection, as the commit would.
    pub fn ime(&mut self, ime: Ime) {
        match ime {
            Ime::Preedit { text, .. } => {
                if self.preedit.is_empty() && !text.is_empty() {
                    self.delete_selection();
                }
                self.preedit = self.sanitize(&text);
            }
            Ime::Commit(text) => {
                self.preedit.clear();
                self.insert(&text);
            }
        }
    }

    // ---- keyboard ----------------------------------------------------------------------------

    /// Which end of its line a key moves the caret to (`false`: start, `true`: end), if it is one of the
    /// keys that do: Home and End, Left and Right with the system's modifier for it (Cmd on macOS, none on
    /// Windows), and Ctrl+A and Ctrl+E on macOS.
    fn line_edge(&self, key: &Key, mods: Modifiers) -> Option<bool> {
        let emacs = |c: &str, letter: &str| {
            self.emacs_keys && mods.ctrl && !mods.command() && c.eq_ignore_ascii_case(letter)
        };
        match key {
            Key::Named(NamedKey::Home) if !mods.command() => Some(false),
            Key::Named(NamedKey::End) if !mods.command() => Some(true),
            Key::Named(NamedKey::ArrowLeft) if crate::os::line(mods) => Some(false),
            Key::Named(NamedKey::ArrowRight) if crate::os::line(mods) => Some(true),
            Key::Char(c) if emacs(c, "a") => Some(false),
            Key::Char(c) if emacs(c, "e") => Some(true),
            _ => None,
        }
    }

    /// Whether Enter breaks the line (rather than submits) with `mods` held, in a multiline field.
    fn enter_breaks_line(&self, mods: Modifiers) -> bool {
        match self.enter {
            EnterKey::Submit => mods.shift,
            EnterKey::Newline => !mods.command(),
        }
    }

    /// Keyboard editing. `text` is what the key types. While an input method is composing it owns
    /// the keyboard, so keys are ignored here.
    ///
    /// This does not know how a multiline field is laid out, so there Home and End go to the start and
    /// end of the line between line breaks, and Up and Down do nothing; [`TextInput::event`] handles
    /// those keys on the lines as drawn.
    pub fn key(&mut self, key: &Key, text: Option<&str>, mods: Modifiers, cx: &Cx) -> InputChange {
        if self.is_composing() {
            return InputChange::None;
        }
        let before = self.revision;
        let word = crate::os::word(mods);
        let shift = mods.shift;
        let multi = self.is_multiline();
        if let Some(end) = self.line_edge(key, mods) {
            if end {
                self.move_end(shift);
            } else {
                self.move_home(shift);
            }
            return InputChange::None;
        }
        match key {
            Key::Named(NamedKey::Enter) if multi && self.enter_breaks_line(mods) => {
                self.insert("\n")
            }
            Key::Named(NamedKey::Enter) => return InputChange::Submitted,
            Key::Named(NamedKey::Tab) => return InputChange::Tab { back: shift },
            Key::Named(NamedKey::Escape) => return InputChange::Escape,
            Key::Named(NamedKey::Backspace) if crate::os::line(mods) => self.delete_to_start(),
            Key::Named(NamedKey::Backspace) => self.backspace(word),
            Key::Named(NamedKey::Delete) => self.delete(word),
            Key::Named(NamedKey::ArrowLeft) => self.move_left(word, shift),
            Key::Named(NamedKey::ArrowRight) => self.move_right(word, shift),
            // The start and end of the whole text.
            Key::Named(NamedKey::Home | NamedKey::ArrowUp) if multi && mods.command() => {
                self.move_to(0, shift)
            }
            Key::Named(NamedKey::End | NamedKey::ArrowDown) if multi && mods.command() => {
                self.move_to(self.text.len(), shift)
            }
            // Between lines: needs the layout, see `TextInput::event`.
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) if multi => {}
            Key::Named(NamedKey::Home | NamedKey::ArrowUp) => self.move_home(shift),
            Key::Named(NamedKey::End | NamedKey::ArrowDown) => self.move_end(shift),
            Key::Char(c) if mods.command() => match c.to_ascii_lowercase().as_str() {
                "a" => self.select_all(),
                "c" => self.copy(cx),
                "x" => self.cut(cx),
                "v" => self.paste(cx),
                _ => {}
            },
            _ if mods.command() => {}
            _ => {
                if let Some(t) = text {
                    self.insert(t);
                }
            }
        }
        if self.revision != before {
            InputChange::Edited
        } else {
            InputChange::None
        }
    }

    /// Handles the keys of a multiline field that depend on how its text wraps: Up and Down, and Home,
    /// End and their equivalents. Says whether `key` was one of them.
    fn layout_key(&mut self, key: &Key, cx: &mut Cx) -> bool {
        if !self.is_multiline() || self.is_composing() {
            return false;
        }
        let (mods, shift) = (cx.modifiers, cx.modifiers.shift);
        if let Some(end) = self.line_edge(key, mods) {
            if end {
                self.move_line_end(cx, shift);
            } else {
                self.move_line_start(cx, shift);
            }
            return true;
        }
        match key {
            Key::Named(NamedKey::ArrowUp) if !mods.command() => self.move_up(cx, shift),
            Key::Named(NamedKey::ArrowDown) if !mods.command() => self.move_down(cx, shift),
            _ => return false,
        }
        true
    }

    /// Feeds one event to the field; call it from [`View::event`](crate::View::event) for every field.
    ///
    /// Keys and input-method events only affect a focused field. Mouse events are handled by the
    /// element from [`text_input`], so they are ignored here. The caret is scrolled into view.
    pub fn event(&mut self, event: &Event, cx: &mut Cx) -> InputChange {
        if let Event::FocusChanged(active) = event {
            self.window_active = *active;
            self.restart_blink();
            return InputChange::None;
        }
        if !self.focused {
            return InputChange::None;
        }
        let before = self.revision;
        let change = match event {
            Event::KeyDown { key, text, .. } => {
                if self.layout_key(key, cx) {
                    InputChange::None
                } else {
                    self.key(key, text.as_deref(), cx.modifiers, cx)
                }
            }
            Event::Ime(ime) => {
                self.ime(ime.clone());
                if self.revision != before {
                    InputChange::Edited
                } else {
                    InputChange::None
                }
            }
            _ => return InputChange::None,
        };
        self.restart_blink();
        self.reveal_caret(cx);
        change
    }

    // ---- drawing support ---------------------------------------------------------------------

    fn scroll_id(&self) -> (&'static str, u64) {
        ("gyeol-text-input", self.id)
    }

    /// What is drawn: the text with the composition spliced in at the caret.
    fn shown(&self) -> String {
        let mut shown = self.display(&self.text);
        shown.insert_str(self.to_display(self.caret), &self.display(&self.preedit));
        shown
    }

    /// Where `marks` are in the drawn text, in the same order: moved past the composition, or split
    /// around it. Ranges [`InputStyle::mark`] ignores are left out.
    fn shown_marks(&self, marks: &[Mark]) -> Vec<Mark> {
        if self.masked {
            return Vec::new();
        }
        let (at, by) = (self.caret, self.preedit.len());
        let mut shown = Vec::new();
        for mark in marks {
            let (a, b) = (mark.range.start, mark.range.end.min(self.text.len()));
            if a >= b || !self.text.is_char_boundary(a) || !self.text.is_char_boundary(b) {
                continue;
            }
            let mut push = |range| {
                shown.push(Mark {
                    range,
                    ..mark.clone()
                })
            };
            if by == 0 || at >= b {
                push(a..b);
            } else if at <= a {
                push(a + by..b + by);
            } else {
                push(a..at);
                push(at + by..b + by);
            }
        }
        shown
    }

    fn caret_x(&self, shaper: &mut Shaper) -> f32 {
        shaper.caret_x(
            &self.shown(),
            self.style.get().style,
            self.to_display(self.caret) + self.display(&self.preedit).len(),
        )
    }

    /// Where the caret is drawn in the field's unscrolled content: `(x, top of its line)`.
    fn caret_point(&self, shaper: &mut Shaper) -> (f32, f32) {
        if !self.is_multiline() {
            return (self.caret_x(shaper), 0.);
        }
        let lines = self.lines(shaper);
        let (x, y, _) = shaper::caret_point(&lines, self.caret + self.preedit.len(), self.upstream);
        (x, y)
    }

    /// Notes the width the field was laid out at, which decides where its lines wrap. The latest layout
    /// knows it; before the first one lines break only at line breaks.
    fn sync_wrap(&self, cx: &Cx) {
        if self.is_multiline() {
            let width = cx.exact_width(self.scroll_id()).map(wrap_width);
            self.wrap.set(width);
        }
    }

    /// The lines of the drawn text (multiline fields are never masked, so these are the text's bytes).
    fn lines(&self, shaper: &mut Shaper) -> Vec<VisualLine> {
        shaper.visual_lines(&self.shown(), self.style.get(), self.wrap.get())
    }

    /// Up arrow in a multiline field: one line up, aiming for the column the caret started in; from the
    /// first line, to the start of the text. A no-op in a single-line field.
    pub fn move_up(&mut self, cx: &mut Cx, extend: bool) {
        self.move_vertical(cx, false, extend);
    }

    /// Down arrow in a multiline field: one line down, aiming for the column the caret started in; from
    /// the last line, to the end of the text. A no-op in a single-line field.
    pub fn move_down(&mut self, cx: &mut Cx, extend: bool) {
        self.move_vertical(cx, true, extend);
    }

    /// Moves the caret to the start of the line as drawn, wrapped lines included (Home). In a
    /// single-line field this is [`TextInput::move_home`].
    pub fn move_line_start(&mut self, cx: &mut Cx, extend: bool) {
        if !self.is_multiline() {
            return self.move_home(extend);
        }
        self.sync_wrap(cx);
        let lines = self.lines(cx.shaper);
        let line = &lines[shaper::line_at(&lines, self.caret, self.upstream)];
        self.move_to(line.start, extend);
    }

    /// Moves the caret to the end of the line as drawn (End). In a single-line field this is
    /// [`TextInput::move_end`].
    pub fn move_line_end(&mut self, cx: &mut Cx, extend: bool) {
        if !self.is_multiline() {
            return self.move_end(extend);
        }
        self.sync_wrap(cx);
        let lines = self.lines(cx.shaper);
        let line = &lines[shaper::line_at(&lines, self.caret, self.upstream)];
        let (end, soft) = (line.end, !line.hard_end);
        self.move_to(end, extend);
        // The end of a wrapped line is also the start of the next one: stay on this line.
        self.upstream = soft;
    }

    fn move_vertical(&mut self, cx: &mut Cx, down: bool, extend: bool) {
        if !self.is_multiline() {
            return;
        }
        self.sync_wrap(cx);
        let lines = self.lines(cx.shaper);
        let (x, ..) = shaper::caret_point(&lines, self.caret, self.upstream);
        let goal = self.goal_x.unwrap_or(x);
        let at = shaper::line_at(&lines, self.caret, self.upstream);
        let next = if down {
            lines.get(at + 1)
        } else {
            at.checked_sub(1).and_then(|i| lines.get(i))
        };
        let (to, upstream) = match next {
            Some(line) => shaper::hit_point(&lines, goal, line.top + line.height / 2.),
            None => (if down { self.text.len() } else { 0 }, false),
        };
        self.move_to(to, extend);
        self.upstream = upstream;
        self.goal_x = next.map(|_| goal);
    }

    /// Scrolls the field so the caret is visible once the next frame is laid out: sideways in a
    /// single-line field, up and down in a multiline one.
    fn reveal_caret(&self, cx: &mut Cx) {
        self.sync_wrap(cx);
        let (x, y) = self.caret_point(cx.shaper);
        let h = self.style.get().height();
        cx.scroll_to_reveal(self.scroll_id(), Rect::new(x, y, CARET_ROOM, h));
    }

    fn caret_on(&self, blink: bool) -> bool {
        self.focused
            && self.window_active
            && (!blink || (self.epoch.elapsed().as_millis() / BLINK.as_millis()) % 2 == 0)
    }
}

/// Moves focus between `fields` as Tab does: to the next (or previous when `back`) after the
/// focused one; the first (or last) when none is focused.
pub fn cycle_focus(fields: &mut [&mut TextInput], back: bool) {
    let n = fields.len();
    if n == 0 {
        return;
    }
    let current = fields.iter().position(|f| f.focused);
    let next = match (current, back) {
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
        (None, false) => 0,
        (None, true) => n - 1,
    };
    for (i, f) in fields.iter_mut().enumerate() {
        if i == next {
            f.focus();
        } else if f.focused {
            f.blur();
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Characters that continue the previous one: combining marks, variation selectors, a joiner, and
/// the vowels and final consonants of decomposed Hangul syllables.
fn extends(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{1160}'..='\u{11ff}' | '\u{302e}' | '\u{302f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}')
}

fn single_line(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

/// A range of the text drawn in its own colors.
#[derive(Clone, Debug)]
struct Mark {
    range: Range<usize>,
    color: Color,
    background: Color,
}

/// `text` cut into runs at the ends of `marks`, each in the color of the last mark that covers it.
fn marked_spans(text: &str, marks: &[Mark]) -> Vec<Span> {
    let mut cuts = vec![0, text.len()];
    cuts.extend(marks.iter().flat_map(|m| [m.range.start, m.range.end]));
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|w| {
            let mut span = Span::new(&text[w[0]..w[1]]);
            span.color = marks
                .iter()
                .rfind(|m| m.range.contains(&w[0]))
                .map(|m| m.color);
            span
        })
        .collect()
}

/// Rectangles behind the bytes `range` of `spans` laid out as `runs`: neighbors on a line are one, so a
/// mark that another one cuts into several spans keeps a single background.
fn mark_rects(spans: &[Span], runs: &[SpanRun], range: &Range<usize>) -> Vec<Rect> {
    let mut end = 0;
    let inside: Vec<bool> = spans
        .iter()
        .map(|s| {
            let start = end;
            end += s.text.len();
            range.contains(&start)
        })
        .collect();
    runs.chunk_by(|a, b| a.rect.y == b.rect.y && inside[a.span] == inside[b.span])
        .filter(|runs| inside[runs[0].span])
        .map(|runs| {
            let left = runs.iter().map(|r| r.rect.x).fold(f32::MAX, f32::min);
            let right = runs
                .iter()
                .map(|r| r.rect.x + r.rect.w)
                .fold(f32::MIN, f32::max);
            Rect {
                x: left,
                w: right - left,
                ..runs[0].rect
            }
        })
        .collect()
}

/// How a [`text_input`] looks. Background, border and padding belong to the element you wrap it in.
///
/// Build it with [`InputStyle::new`] and the builder methods; the struct is `#[non_exhaustive]` so that
/// later versions can add fields without breaking callers.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct InputStyle {
    pub font: TextStyle,
    pub color: Color,
    pub placeholder: String,
    pub placeholder_color: Color,
    pub selection: Color,
    pub caret: Color,
    /// Blink the caret (needs redraws every half second while focused). Off keeps it solid.
    pub blink: bool,
    /// The most a multiline field grows to; past it the text scrolls inside. `None`: no limit.
    pub max_height: Option<f32>,
    /// A scroll thumb for a multiline field whose text is taller than [`InputStyle::max_height`].
    pub scrollbar: Option<Color>,
    /// Line height as a multiple of the font size; see [`InputStyle::line_height`].
    pub line_height: Option<f32>,
    marks: Vec<Mark>,
}

impl InputStyle {
    pub fn new(size: f32) -> InputStyle {
        InputStyle {
            font: TextStyle::new(size),
            color: Color::hex(0x14202b),
            placeholder: String::new(),
            placeholder_color: Color::hex(0x8a96a3),
            selection: Color::hex(0x3b82f6).with_alpha(0.3),
            caret: Color::hex(0x14202b),
            blink: true,
            max_height: None,
            scrollbar: None,
            line_height: None,
            marks: Vec::new(),
        }
    }

    pub fn font(mut self, font: TextStyle) -> Self {
        self.font = font;
        self
    }

    /// The text color; the caret follows it unless set separately afterwards.
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self.caret = color;
        self
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    pub fn placeholder_color(mut self, color: Color) -> Self {
        self.placeholder_color = color;
        self
    }

    pub fn selection(mut self, color: Color) -> Self {
        self.selection = color;
        self
    }

    pub fn caret(mut self, color: Color) -> Self {
        self.caret = color;
        self
    }

    pub fn blink(mut self, on: bool) -> Self {
        self.blink = on;
        self
    }

    /// Limits how tall a [multiline](TextInput::set_multiline) field grows (logical pixels, the text
    /// area only, without the padding of the element around it). Taller text scrolls inside the field,
    /// which follows the caret. A single-line field ignores it.
    pub fn max_height(mut self, px: f32) -> Self {
        self.max_height = Some(px);
        self
    }

    /// Draws a scroll thumb in `color` when a multiline field's text overflows its
    /// [`max_height`](Self::max_height).
    pub fn scrollbar(mut self, color: Color) -> Self {
        self.scrollbar = Some(color);
        self
    }

    /// Each line is `times` the font size tall (rounded to whole pixels; 1.4 when not set), with the
    /// text in the middle of it, as [`Element::line_height`] does for other text: with the same number,
    /// text keeps its place when it turns into a field. An `Element::line_height` on an ancestor does not
    /// reach the field.
    ///
    /// The selection fills the whole line. The caret and the composition underline keep their size and
    /// stay with the text, inside the line. A number that is not positive and finite gives 1.4.
    ///
    /// ```
    /// use gyeol::InputStyle;
    /// let style = InputStyle::new(16.).line_height(1.9);
    /// ```
    pub fn line_height(mut self, times: f32) -> Self {
        self.line_height = Some(times);
        self
    }

    /// Draws the bytes `range` of [`TextInput::text`] in `color` on a rounded `background` (a search
    /// match, a tag, a misspelled word), like a [`Span`] of a [`rich_text`]. Call it once per range. It
    /// changes only how the text looks: the caret, the selection, editing and scrolling work as without
    /// it. There is no weight or size to set, because they would change the width of the text and put
    /// the caret and the line breaks in the wrong place.
    ///
    /// - **Composition.** The range counts bytes of the committed text, without the
    ///   [`preedit`](TextInput::preedit). Text composed before the range or at its start moves the mark
    ///   along, text composed at its end is not part of it, and text composed inside it is drawn
    ///   unmarked between the two marked halves.
    /// - **Order.** Mark backgrounds are at the back, then the selection or the composition underline,
    ///   then the text, then the caret. Selected text keeps the mark's `color`.
    /// - **Invalid ranges.** An end past the text is cut to it. A mark whose range is empty, reversed,
    ///   past the text or not on `char` boundaries is ignored. Where marks overlap, the text has the
    ///   color of the last one added, and the backgrounds are drawn over each other in the order added.
    /// - **Masked fields** ignore marks.
    /// - **Shape.** Each line of a wrapped range has its own background, as tall as a [`Span`]'s, 2 px
    ///   wider than the text on both sides and with a corner radius of 6 px. The text does not
    ///   move to make room, so at the very edge of the field those 2 px are clipped.
    ///
    /// The style does not follow edits: compute the ranges from the current text each time you build it.
    ///
    /// ```
    /// use gyeol::{Color, InputStyle};
    /// let (text, query) = ("the quick brown fox", "quick");
    /// let blue = Color::hex(0x2563eb);
    /// let mut style = InputStyle::new(14.);
    /// for (at, found) in text.match_indices(query) {
    ///     style = style.mark(at..at + found.len(), blue, blue.with_alpha(0.12));
    /// }
    /// ```
    pub fn mark(mut self, range: Range<usize>, color: Color, background: Color) -> Self {
        self.marks.push(Mark {
            range,
            color,
            background,
        });
        self
    }
}

/// Draws `input` with its selection, caret, composition underline and placeholder.
///
/// A single-line field is one line of text that scrolls sideways when it is wider than the element;
/// the element is as tall as a line. A [multiline](TextInput::set_multiline) field wraps its text at
/// the element's width and is as tall as the text, up to [`InputStyle::max_height`], then scrolls up
/// and down. Give the element a width (`.w(..)`, `.grow()`, or stretch it in a column) and wrap it in a
/// styled `div` for background, border and padding.
///
/// `field` finds this input inside the app state, for the mouse handlers: pressing focuses the field
/// and puts the caret there (shift extends, double click selects a word, triple click everything, or
/// the line in a multiline field), dragging selects, and pressing elsewhere blurs it.
pub fn text_input<S: 'static>(
    input: &TextInput,
    style: &InputStyle,
    cx: &mut Cx,
    field: impl Fn(&mut S) -> &mut TextInput + 'static,
) -> Element<S> {
    let font = style.font;
    let shaping = Font {
        style: font,
        line_height: style.line_height,
    };
    input.style.set(shaping);
    let line_h = shaping.height();
    // The caret and the underline are sized for a line of the default height, centered on this one as
    // the text is.
    let text_h = Shaper::line_height(font.size);
    let text_top = (line_h - text_h) / 2.;
    let id = input.scroll_id();
    let multi = input.is_multiline();
    if multi {
        // The wrap width is the one the previous layout gave the element. If this frame's layout gives
        // another (the first frame, a resize), the host draws one more frame so the overlays below
        // catch up.
        input.sync_wrap(cx);
        cx.built_against_width(crate::element::ElementId::new(id), cx.exact_width(id));
    }
    let shown = input.shown();
    let (caret_x, caret_y) = input.caret_point(cx.shaper);
    let lines = multi.then(|| input.lines(cx.shaper));

    // Rectangles covering the display bytes `a..b`, one per line.
    let rects = |cx: &mut Cx, a: usize, b: usize| -> Vec<Rect> {
        match &lines {
            Some(lines) => shaper::range_rects(lines, a, b, font.size * NEWLINE_WIDTH),
            None => {
                let (x0, x1) = (
                    cx.shaper.caret_x(&shown, font, a),
                    cx.shaper.caret_x(&shown, font, b),
                );
                vec![Rect::new(x0, 0., x1 - x0, line_h)]
            }
        }
    };

    let mut content = if let Some(lines) = &lines {
        let mut height = lines.last().map_or(line_h, |l| l.top + l.height);
        if shown.is_empty() && !style.placeholder.is_empty() {
            // The placeholder wraps too, and is the only thing there is to make the field tall.
            if let Some(wrap) = input.wrap.get() {
                height = height.max(
                    cx.shaper
                        .measure(&style.placeholder, &[], shaping, Some(wrap))
                        .1,
                );
            }
        }
        div().min_h(height)
    } else {
        div()
            .w(cx.shaper.width(&shown, font) + CARET_ROOM)
            .h(line_h)
    };
    // Always set, and here rather than on the element returned, so that neither an ancestor nor the
    // caller can give the text a line height that the caret does not have.
    content = content.line_height(style.line_height.unwrap_or(LINE_HEIGHT));
    let marks = input.shown_marks(&style.marks);
    // As tall as the background of a span, so those of wrapped lines do not touch.
    let mark_h = (font.size * Decoration::default().background_height).min(line_h);
    let spans = marked_spans(&shown, &marks);
    // All marks share one layout of the text, the one it is drawn with, however many there are.
    let runs = if marks.is_empty() {
        Vec::new()
    } else {
        let wrap = input.wrap.get().filter(|_| multi);
        cx.shaper.span_runs_at(&spans, shaping, wrap)
    };
    for mark in &marks {
        for r in mark_rects(&spans, &runs, &mark.range) {
            content = content.child(
                div()
                    .absolute()
                    .left(r.x - MARK_PAD)
                    .top(r.y + (r.h - mark_h) / 2.)
                    .w(r.w + 2. * MARK_PAD)
                    .h(mark_h)
                    .bg(mark.background)
                    .rounded(MARK_RADIUS),
            );
        }
    }
    if input.is_composing() {
        // The composition is underlined; nothing else is selected while it runs.
        let from = input.to_display(input.caret);
        for r in rects(cx, from, from + input.display(&input.preedit).len()) {
            content = content.child(
                div()
                    .absolute()
                    .left(r.x)
                    .top(r.y + (text_top + text_h - 3.).min(line_h - 1.5))
                    .w(r.w.max(0.))
                    .h(1.5)
                    .bg(style.color),
            );
        }
    } else if input.focused && input.has_selection() {
        let (a, b) = input.selection();
        for r in rects(cx, input.to_display(a), input.to_display(b)) {
            content = content.child(
                div()
                    .absolute()
                    .left(r.x)
                    .top(r.y)
                    .w(r.w)
                    .h(r.h)
                    .bg(style.selection)
                    .rounded(2.),
            );
        }
    }
    if shown.is_empty() {
        if !style.placeholder.is_empty() {
            let placeholder = text(style.placeholder.clone())
                .text_color(style.placeholder_color)
                .absolute()
                .left(0.)
                .top(0.);
            content = content.child(if multi {
                placeholder.right(0.).wrap_text()
            } else {
                placeholder
            });
        }
    } else {
        let drawn = if marks.is_empty() {
            text(shown)
        } else {
            rich_text(spans)
        };
        content = content.child(if multi { drawn.wrap_text() } else { drawn });
    }
    if input.caret_on(style.blink) && (input.is_composing() || !input.has_selection()) {
        content = content.child(
            div()
                .absolute()
                .left(caret_x)
                .top(caret_y + (text_top + 2.).max(0.))
                .w(1.5)
                .h((text_h - 4.).min(line_h))
                .bg(style.caret),
        );
    }

    if input.focused {
        if !input.ime_enabled.replace(true) {
            cx.set_ime_allowed(true);
        }
        if let Some(b) = cx.bounds(id) {
            let scroll = cx.scroll_offset(id);
            cx.set_ime_cursor_area(Rect::new(
                b.x + caret_x - scroll.0,
                b.y + caret_y - scroll.1,
                1.,
                line_h,
            ));
        }
        if style.blink && input.window_active {
            let period = BLINK.as_millis();
            cx.request_redraw_after(Duration::from_millis(
                (period - input.epoch.elapsed().as_millis() % period) as u64,
            ));
        }
    }

    // Where a press at `local` (relative to the element) lands in the text, and whether that is the
    // end of a wrapped line.
    fn hit(input: &TextInput, cx: &mut Cx, local: (f32, f32)) -> (usize, bool) {
        input.sync_wrap(cx);
        let scroll = cx.scroll_offset(input.scroll_id());
        let (x, y) = (local.0 + scroll.0, local.1 + scroll.1);
        if input.is_multiline() {
            let lines = input.lines(cx.shaper);
            shaper::hit_point(&lines, x, y)
        } else {
            let at = cx
                .shaper
                .hit(&input.display_text(), input.style.get().style, x);
            (input.from_display(at), false)
        }
    }

    let field = Rc::new(field);
    let (down, drag, outside) = (field.clone(), field.clone(), field);
    let mut root = div()
        .id(id)
        .cursor(crate::element::Cursor::Text)
        .text_size(font.size)
        .text_color(style.color)
        .on_mouse_down(move |s: &mut S, cx, e| {
            let input = down(s);
            input.focus();
            input.preedit.clear();
            let (index, upstream) = hit(input, cx, e.local);
            match e.click_count {
                1 => {
                    input.move_to(index, e.modifiers.shift);
                    input.upstream = upstream;
                }
                2 => input.select_word_at(index),
                _ if input.is_multiline() => input.select_line_at(index),
                _ => input.select_all(),
            }
            input.reveal_caret(cx);
        })
        .on_drag(move |s: &mut S, cx, e| {
            let input = drag(s);
            if e.click_count != 1 {
                return;
            }
            let (index, upstream) = hit(input, cx, e.local);
            input.move_to(index, true);
            input.upstream = upstream;
            input.restart_blink();
            input.reveal_caret(cx);
        })
        .on_mouse_down_outside(move |s: &mut S, _| {
            let input = outside(s);
            if input.focused {
                input.blur();
            }
        })
        .child(content);
    root = if multi {
        root = root.overflow_y_scroll();
        if let Some(max) = style.max_height {
            root = root.max_h(max);
        }
        if let Some(color) = style.scrollbar {
            root = root.scrollbar(color);
        }
        root
    } else {
        root.h(line_h).overflow_x_scroll()
    };
    if let Some(family) = font.family {
        root = root.text_family(family);
    }
    if font.weight != 400 {
        root = root.text_weight(font.weight);
    }
    if font.italic {
        root = root.text_italic();
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{event::NamedKey, testing::TestHost, view::View};

    struct Form {
        name: TextInput,
        note: TextInput,
        submitted: u32,
    }

    impl Form {
        fn new() -> Form {
            Form {
                name: TextInput::new(),
                note: TextInput::new(),
                submitted: 0,
            }
        }
    }

    fn style() -> InputStyle {
        InputStyle::new(16.).blink(false).placeholder("Type here")
    }

    impl View for Form {
        fn view(&self, cx: &mut Cx) -> Element<Form> {
            div()
                .p(20.)
                .gap(20.)
                .child(
                    div()
                        .w(200.)
                        .child(text_input(&self.name, &style(), cx, |s: &mut Form| {
                            &mut s.name
                        })),
                )
                .child(
                    div()
                        .w(200.)
                        .child(text_input(&self.note, &style(), cx, |s: &mut Form| {
                            &mut s.note
                        })),
                )
        }

        fn event(&mut self, event: &Event, cx: &mut Cx) {
            if self.name.event(event, cx) == InputChange::Submitted {
                self.submitted += 1;
            }
            self.note.event(event, cx);
        }
    }

    const NAME_AT: (f32, f32) = (30., 30.);
    const NOTE_AT: (f32, f32) = (30., 30. + 20. + 22.);

    fn host() -> TestHost<Form> {
        let mut h = TestHost::new(Form::new(), (300., 200.));
        h.frame();
        h
    }

    fn type_str(h: &mut TestHost<Form>, s: &str) {
        for c in s.chars() {
            let t = c.to_string();
            h.key(Key::Char(t.clone()), Some(&t));
        }
    }

    fn cmd() -> Modifiers {
        if cfg!(target_os = "macos") {
            Modifiers {
                logo: true,
                ..Default::default()
            }
        } else {
            Modifiers {
                ctrl: true,
                ..Default::default()
            }
        }
    }

    fn word() -> Modifiers {
        if cfg!(target_os = "macos") {
            Modifiers {
                alt: true,
                ..Default::default()
            }
        } else {
            Modifiers {
                ctrl: true,
                ..Default::default()
            }
        }
    }

    #[test]
    fn insert_delete_and_selection_replace() {
        let mut t = TextInput::with_text("hello world");
        t.move_to(5, false);
        t.insert(",");
        assert_eq!((t.text(), t.caret()), ("hello, world", 6));
        t.move_to(0, false);
        t.move_to(5, true);
        assert_eq!(t.selected_text(), "hello");
        t.insert("bye");
        assert_eq!(t.text(), "bye, world");
        t.select_all();
        t.backspace(false);
        assert_eq!((t.text(), t.caret()), ("", 0));
        t.backspace(false); // nothing left: no panic
        t.delete(false);
        t.insert("a\nb\tc");
        assert_eq!(
            t.text(),
            "abc",
            "single line: control characters are dropped"
        );
    }

    #[test]
    fn word_and_line_movement() {
        // Where going right from "bar" stops, and what is left when "foo" is deleted from its start.
        let (right, rest) = if crate::os::TO_NEXT_WORD {
            ("foo bar  ", "bar  ")
        } else {
            ("foo bar", " bar  ")
        };
        let mut t = TextInput::with_text("foo bar  baz");
        t.move_left(true, false);
        assert_eq!(t.caret(), "foo bar  ".len());
        t.move_left(true, false);
        assert_eq!(t.caret(), "foo ".len());
        t.move_right(true, false);
        assert_eq!(t.caret(), right.len());
        t.move_home(true);
        assert_eq!(t.selection(), (0, right.len()));
        t.move_right(false, false);
        assert_eq!(
            t.caret(),
            right.len(),
            "a plain arrow collapses the selection to its end"
        );
        t.move_end(false);
        t.backspace(true);
        assert_eq!(t.text(), "foo bar  ");
        t.move_home(false);
        t.delete(true);
        assert_eq!(
            t.text(),
            rest,
            "delete-word removes as far as the caret would go"
        );
    }

    #[test]
    fn the_next_word_starts_after_the_spaces_and_a_line_end_is_a_stop() {
        let mut t = TextInput::new();
        t.set_multiline(true);
        t.set_text("한글, two  \n three");
        let mut stops = vec![0];
        while *stops.last().unwrap() < t.text().len() {
            stops.push(t.next_word(*stops.last().unwrap()));
        }
        let stops: Vec<&str> = stops.iter().map(|i| &t.text()[*i..]).collect();
        assert_eq!(
            stops,
            [
                "한글, two  \n three",
                "two  \n three",
                "\n three",
                " three",
                "three",
                ""
            ]
        );
        assert_eq!(t.next_word(t.text().len()), t.text().len());
    }

    #[test]
    fn double_click_word_and_shift_selection_helpers() {
        let mut t = TextInput::with_text("hello 한글 world");
        t.select_word_at("hello 한".len());
        assert_eq!(t.selected_text(), "한글");
        assert_eq!(
            t.word_at("hello".len()),
            (0, 5),
            "just after a word still picks that word"
        );
    }

    #[test]
    fn korean_composition_becomes_text_only_on_commit() {
        let mut t = TextInput::new();
        for step in ["ㅎ", "하", "한"] {
            t.ime(Ime::Preedit {
                text: step.into(),
                cursor: None,
            });
            assert_eq!(
                (t.text(), t.preedit()),
                ("", step),
                "composing must not change the committed text"
            );
        }
        t.ime(Ime::Commit("한".into()));
        t.ime(Ime::Preedit {
            text: "ㄱ".into(),
            cursor: None,
        });
        t.ime(Ime::Preedit {
            text: "글".into(),
            cursor: None,
        });
        assert_eq!((t.text(), t.preedit()), ("한", "글"));
        t.ime(Ime::Commit("글".into()));
        assert_eq!(
            (t.text(), t.preedit(), t.caret()),
            ("한글", "", "한글".len())
        );
    }

    #[test]
    fn a_composition_can_be_cancelled_and_replaces_the_selection() {
        let mut t = TextInput::with_text("hello world");
        t.move_to(0, false);
        t.move_to(5, true);
        t.ime(Ime::Preedit {
            text: "ㅇ".into(),
            cursor: None,
        });
        assert_eq!(
            t.text(),
            " world",
            "starting to compose replaces the selection"
        );
        t.ime(Ime::Preedit {
            text: String::new(),
            cursor: None,
        });
        assert!(!t.is_composing());
        assert_eq!(t.text(), " world", "cancelling leaves the text as it was");
        t.ime(Ime::Commit("안녕".into()));
        assert_eq!(t.text(), "안녕 world");
        assert_eq!(t.caret(), "안녕".len());
    }

    #[test]
    fn decomposed_hangul_and_combining_marks_move_as_one_character() {
        // One syllable as conjoining jamo: choseong + jungseong + jongseong
        let mut t = TextInput::with_text("a\u{1112}\u{1161}\u{11ab}b");
        t.move_left(false, false);
        t.move_left(false, false);
        assert_eq!(t.caret(), 1, "one step over the whole syllable");
        t.move_end(false);
        t.move_left(false, false);
        t.backspace(false);
        assert_eq!(t.text(), "ab");
        let mut e = TextInput::with_text("e\u{301}x");
        e.move_left(false, false);
        e.backspace(false);
        assert_eq!(e.text(), "x", "the accent goes with its letter");
    }

    #[test]
    fn typing_focus_and_enter_through_the_app() {
        let mut h = host();
        assert!(
            h.scene().texts().any(|t| t.content == "Type here"),
            "an empty field shows its placeholder"
        );
        h.click(NAME_AT);
        assert!(h.state().name.is_focused() && !h.state().note.is_focused());
        assert!(h.ime_allowed());
        type_str(&mut h, "kim");
        assert_eq!(h.state().name.text(), "kim");
        assert!(h.scene().texts().any(|t| t.content == "kim"));
        // Typing goes to the focused field only.
        h.click(NOTE_AT);
        assert!(
            h.state().note.is_focused() && !h.state().name.is_focused(),
            "pressing another field moves focus"
        );
        type_str(&mut h, "x");
        assert_eq!((h.state().name.text(), h.state().note.text()), ("kim", "x"));
        h.key(Key::Named(NamedKey::Enter), None);
        assert_eq!(
            h.state().submitted,
            0,
            "Enter in the note does not submit the name"
        );
        h.click(NAME_AT);
        h.key(Key::Named(NamedKey::Enter), None);
        assert_eq!(h.state().submitted, 1);
        h.click((250., 190.));
        assert!(
            !h.state().name.is_focused(),
            "pressing outside every field blurs it"
        );
        type_str(&mut h, "zzz");
        assert_eq!(
            h.state().name.text(),
            "kim",
            "an unfocused field ignores keys"
        );
    }

    #[test]
    fn clicking_places_the_caret_and_dragging_selects() {
        let mut h = host();
        h.state_mut().name.set_text("hello world");
        h.frame();
        let wide = h.text_center("hello world");
        h.click((21., wide.1));
        assert_eq!(
            h.state().name.caret(),
            0,
            "a click at the left edge puts the caret first"
        );
        h.click((190., wide.1));
        assert_eq!(h.state().name.caret(), "hello world".len());
        h.mouse_down((21., wide.1));
        h.mouse_move((wide.0, wide.1));
        h.mouse_up((wide.0, wide.1));
        let (a, b) = h.state().name.selection();
        assert!(
            a == 0 && b > 0 && b < "hello world".len(),
            "dragging to the middle selects part: {a}..{b}"
        );
        h.mouse_down_n((21., wide.1), 2);
        assert_eq!(
            h.state().name.selected_text(),
            "hello",
            "double click selects a word"
        );
        h.mouse_down_n((21., wide.1), 3);
        assert_eq!(
            h.state().name.selected_text(),
            "hello world",
            "triple click selects all"
        );
    }

    #[test]
    fn clipboard_copy_cut_and_paste() {
        let mut h = host();
        h.click(NAME_AT);
        type_str(&mut h, "one two");
        h.set_modifiers(cmd());
        h.key(Key::Char("a".into()), Some("a"));
        h.key(Key::Char("c".into()), Some("c"));
        assert_eq!(h.clipboard().as_deref(), Some("one two"));
        h.key(Key::Char("x".into()), Some("x"));
        assert_eq!(h.state().name.text(), "");
        h.set_clipboard("pasted\nline");
        h.key(Key::Char("v".into()), Some("v"));
        assert_eq!(h.state().name.text(), "pastedline", "paste is one line");
        h.set_modifiers(word());
        h.key(Key::Named(NamedKey::Backspace), None);
        assert_eq!(h.state().name.text(), "");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn control_a_and_e_move_to_the_start_and_end_of_the_line() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let mut h = host();
        h.click(NAME_AT);
        type_str(&mut h, "one two");
        h.set_modifiers(ctrl);
        // The control characters the system sends along are not typed.
        h.key(Key::Char("a".into()), Some("\u{1}"));
        assert_eq!(
            (h.state().name.text(), h.state().name.caret()),
            ("one two", 0)
        );
        h.key(Key::Char("e".into()), Some("\u{5}"));
        assert_eq!(h.state().name.caret(), 7);
        h.set_modifiers(Modifiers {
            shift: true,
            ..ctrl
        });
        h.key(Key::Char("a".into()), Some("\u{1}"));
        assert_eq!(
            h.state().name.selected_text(),
            "one two",
            "Shift extends the selection"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn control_with_the_arrows_and_backspace_goes_by_words() {
        let mut h = host();
        h.click(NAME_AT);
        type_str(&mut h, "one two three");
        h.set_modifiers(Modifiers {
            ctrl: true,
            ..Default::default()
        });
        h.key(Key::Named(NamedKey::ArrowLeft), None);
        assert_eq!(h.state().name.caret(), 8);
        h.key(Key::Named(NamedKey::Backspace), None);
        assert_eq!(h.state().name.text(), "one three");
        assert_eq!(h.state().name.caret(), 4);
        h.key(Key::Named(NamedKey::ArrowLeft), None);
        h.key(Key::Named(NamedKey::ArrowRight), None);
        assert_eq!(h.state().name.caret(), 4, "the start of the next word");
        h.key(Key::Named(NamedKey::ArrowLeft), None);
        h.key(Key::Named(NamedKey::Delete), None);
        assert_eq!(h.state().name.text(), "three");
    }

    #[test]
    fn the_emacs_keys_are_on_until_the_app_turns_them_off() {
        let mut input = TextInput::new();
        assert!(input.is_emacs_keys());
        input.set_emacs_keys(false);
        assert!(!input.is_emacs_keys());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn control_a_and_e_do_nothing_once_the_app_turns_the_emacs_keys_off() {
        let mut h = host();
        h.state_mut().name.set_emacs_keys(false);
        h.click(NAME_AT);
        type_str(&mut h, "one two");
        h.set_modifiers(Modifiers {
            ctrl: true,
            ..Default::default()
        });
        h.key(Key::Char("a".into()), Some("\u{1}"));
        assert_eq!(
            (h.state().name.text(), h.state().name.caret()),
            ("one two", 7),
            "the caret stays and no control character is typed"
        );
    }

    #[test]
    fn ime_through_the_app_shows_the_composition_and_tells_the_ime_where_the_caret_is() {
        let mut h = host();
        h.click(NAME_AT);
        h.ime(Ime::Preedit {
            text: "하".into(),
            cursor: None,
        });
        assert!(
            h.scene().texts().any(|t| t.content == "하"),
            "the composition is drawn"
        );
        assert_eq!(h.state().name.text(), "");
        let area = h.ime_cursor_area().expect("the field reports its caret");
        assert!(area.x > 30. && area.y >= 20., "{area:?}");
        h.key(Key::Char("x".into()), Some("x"));
        assert_eq!(
            h.state().name.text(),
            "",
            "keys belong to the input method while composing"
        );
        h.ime(Ime::Commit("하".into()));
        assert_eq!(h.state().name.text(), "하");
    }

    #[test]
    fn long_text_scrolls_to_keep_the_caret_visible() {
        let mut h = host();
        h.click(NAME_AT);
        type_str(&mut h, "the quick brown fox jumps over the lazy dog");
        let id = h.state().name.scroll_id();
        h.frame();
        let offset = h.scroll_offset(id).0;
        assert!(offset > 0., "scrolled right to follow the caret");
        let at = h.state().name.caret_x(&mut Shaper::new());
        assert!(
            at - offset <= 200. + 1.,
            "the caret is inside the 200px field: {at} - {offset}"
        );
        h.key(Key::Named(NamedKey::Home), None);
        h.frame();
        assert_eq!(h.scroll_offset(id).0, 0., "Home scrolls back");
        // A click after scrolling maps through the offset.
        h.key(Key::Named(NamedKey::End), None);
        h.frame();
        h.click((21., 30.));
        let caret = h.state().name.caret();
        assert!(
            caret > 0,
            "the left edge of the scrolled field is not the start of the text (caret {caret})"
        );
    }

    #[test]
    fn cycle_focus_wraps_and_blurs_the_rest() {
        let (mut a, mut b) = (TextInput::new(), TextInput::new());
        cycle_focus(&mut [&mut a, &mut b], false);
        assert!(a.is_focused() && !b.is_focused());
        cycle_focus(&mut [&mut a, &mut b], false);
        assert!(!a.is_focused() && b.is_focused());
        cycle_focus(&mut [&mut a, &mut b], false);
        assert!(a.is_focused());
        cycle_focus(&mut [&mut a, &mut b], true);
        assert!(b.is_focused() && !a.is_focused());
    }

    // ---- masking ----

    #[test]
    fn masked_editing_matches_the_plain_field_for_multibyte_text() {
        let mut plain = TextInput::new();
        let mut masked = TextInput::new();
        masked.set_masked(true);
        assert!(masked.is_masked() && !plain.is_masked());
        for t in [&mut plain, &mut masked] {
            t.insert("pw한글é😀x");
            t.move_left(false, false);
            t.move_left(false, false);
            t.move_left(false, true);
            t.insert("Z");
            t.move_home(false);
            t.move_right(false, true);
            t.move_right(false, true);
            t.backspace(false);
            t.move_end(false);
            t.delete(false);
        }
        assert_eq!(masked.text(), plain.text());
        assert_eq!(
            (masked.caret(), masked.selection()),
            (plain.caret(), plain.selection())
        );
        assert_eq!(masked.selected_text(), plain.selected_text());
    }

    #[test]
    fn display_offsets_map_back_to_plain_byte_offsets() {
        let mut t = TextInput::with_text("a한😀é");
        t.set_masked(true);
        let ends: Vec<usize> = t
            .text()
            .char_indices()
            .map(|(i, _)| i)
            .chain([t.text().len()])
            .collect();
        for (n, &byte) in ends.iter().enumerate() {
            assert_eq!(t.to_display(byte), n * 3);
            assert_eq!(t.from_display(n * 3), byte);
        }
        assert_eq!(
            t.from_display(10_000),
            t.text().len(),
            "past the end clamps"
        );
        assert_eq!(t.shown(), "••••");
        assert_eq!(t.text(), "a한😀é", "the plain text is untouched");
    }

    #[test]
    fn a_masked_field_is_one_word_so_that_its_spaces_do_not_show() {
        // "correct horse, battery" with the caret inside the second word.
        let at = |masked: bool| {
            let mut t = TextInput::with_text("correct horse, battery");
            t.set_masked(masked);
            t.move_to(10, false);
            t
        };
        let len = at(true).text().len();
        let mut t = at(true);
        t.move_left(true, false);
        assert_eq!(t.caret(), 0);
        t.move_right(true, false);
        assert_eq!(t.caret(), len);
        let mut t = at(true);
        t.move_left(true, true);
        assert_eq!(t.selection(), (0, 10));
        let mut t = at(true);
        t.move_right(true, true);
        assert_eq!(t.selection(), (10, len));
        let mut t = at(true);
        t.backspace(true);
        assert_eq!(t.text(), "rse, battery");
        let mut t = at(true);
        t.delete(true);
        assert_eq!(t.text(), "correct ho");
        // Also on a space, where a double click in a plain field selects nothing.
        for index in [0, 7, 10, 14, len] {
            let mut t = at(true);
            t.select_word_at(index);
            assert_eq!(t.selection(), (0, len), "double click at {index}");
        }
        let mut t = at(false);
        t.select_word_at(10);
        assert_eq!(t.selected_text(), "horse", "a plain field keeps its words");
    }

    #[test]
    fn a_masked_field_draws_bullets_not_the_text() {
        let mut h = host();
        h.state_mut().name.set_masked(true);
        h.click(NAME_AT);
        type_str(&mut h, "s3한글");
        assert_eq!(h.state().name.text(), "s3한글");
        assert!(
            h.scene().texts().any(|t| t.content == "••••"),
            "four bullets"
        );
        assert!(
            h.scene()
                .texts()
                .all(|t| !t.content.contains("s3") && !t.content.contains('한')),
            "no plain text drawn"
        );
    }

    #[test]
    fn copy_and_cut_are_blocked_while_masked_but_paste_works() {
        let mut h = host();
        h.state_mut().name.set_masked(true);
        h.click(NAME_AT);
        type_str(&mut h, "secret");
        h.set_modifiers(cmd());
        h.key(Key::Char("a".into()), Some("a"));
        h.set_clipboard("untouched");
        h.key(Key::Char("c".into()), Some("c"));
        assert_eq!(h.clipboard().as_deref(), Some("untouched"));
        h.key(Key::Char("x".into()), Some("x"));
        assert_eq!(h.clipboard().as_deref(), Some("untouched"));
        assert_eq!(
            h.state().name.text(),
            "secret",
            "cut neither copies nor deletes"
        );
        h.set_clipboard("hunter2");
        h.key(Key::Char("v".into()), Some("v"));
        assert_eq!(
            h.state().name.text(),
            "hunter2",
            "paste replaces the selection"
        );
        h.state_mut().name.set_masked(false);
        h.key(Key::Char("a".into()), Some("a"));
        h.key(Key::Char("c".into()), Some("c"));
        assert_eq!(
            h.clipboard().as_deref(),
            Some("hunter2"),
            "unmasked copies again"
        );
    }

    #[test]
    fn clicks_selection_and_composition_follow_the_masked_display() {
        let mut h = host();
        h.state_mut().name.set_masked(true);
        h.state_mut().name.set_text("한글abc");
        h.frame();
        let bullets = h.text_center("•••••");
        h.click((21., bullets.1));
        assert_eq!(h.state().name.caret(), 0);
        h.click((190., bullets.1));
        assert_eq!(h.state().name.caret(), "한글abc".len());
        h.mouse_down((21., bullets.1));
        h.mouse_move((bullets.0, bullets.1));
        h.mouse_up((bullets.0, bullets.1));
        let (a, b) = h.state().name.selection();
        assert!(
            "한글abc".is_char_boundary(a) && "한글abc".is_char_boundary(b) && a < b,
            "{a}..{b}"
        );
        h.click((21., bullets.1));
        h.ime(Ime::Preedit {
            text: "하".into(),
            cursor: None,
        });
        assert!(h.state().name.is_composing());
        assert!(
            h.scene().texts().any(|t| t.content == "••••••"),
            "the composition is masked too"
        );
        h.ime(Ime::Commit("하".into()));
        assert_eq!(h.state().name.text(), "하한글abc");
    }

    #[test]
    fn a_long_masked_value_still_scrolls_to_the_caret() {
        let mut h = host();
        h.state_mut().name.set_masked(true);
        h.click(NAME_AT);
        type_str(&mut h, "the quick brown fox jumps over the lazy dog");
        h.frame();
        let id = h.state().name.scroll_id();
        assert!(h.scroll_offset(id).0 > 0.);
    }

    // ---- multiple lines ----

    mod multiline {
        use super::*;

        /// A 200 px wide text area at (20, 20); lines are 22 px tall.
        struct Area {
            input: TextInput,
            max: Option<f32>,
            /// The field is as wide as the window minus its margins, not 200 px.
            fluid: bool,
            placeholder: &'static str,
            submitted: u32,
            seen: Cell<Option<Rect>>,
        }

        const SELECTION: Color = Color::hex(0xff0000);

        impl View for Area {
            fn view(&self, cx: &mut Cx) -> Element<Area> {
                let mut style = InputStyle::new(16.)
                    .blink(false)
                    .selection(SELECTION)
                    .placeholder(self.placeholder);
                if let Some(max) = self.max {
                    style = style.max_height(max);
                }
                self.seen.set(cx.bounds(self.input.scroll_id()));
                let width = if self.fluid { cx.size().0 - 40. } else { 200. };
                div().p(20.).child(div().w(width).child(text_input(
                    &self.input,
                    &style,
                    cx,
                    |s: &mut Area| &mut s.input,
                )))
            }

            fn event(&mut self, event: &Event, cx: &mut Cx) {
                if self.input.event(event, cx) == InputChange::Submitted {
                    self.submitted += 1;
                }
            }
        }

        /// 34 syllables: three lines in a 200 px field (14, 14 and 6 with the usual system font).
        const KOREAN: &str = "가나다라마바사아자차카타파하거너더러머버서어저처커터퍼허고노도로모보";

        fn new_area(text: &str, max: Option<f32>) -> TestHost<Area> {
            let mut input = TextInput::new();
            input.set_multiline(true);
            input.set_text(text);
            TestHost::new(
                Area {
                    input,
                    max,
                    fluid: false,
                    placeholder: "",
                    submitted: 0,
                    seen: Cell::new(None),
                },
                (300., 400.),
            )
        }

        /// A focused multiline field holding `text` with the caret at the end, laid out until its
        /// width is known.
        fn area(text: &str, max: Option<f32>) -> TestHost<Area> {
            let mut h = new_area(text, max);
            h.frame();
            h.click((30., 30.));
            h.state_mut().input.move_to(text.len(), false);
            h.frame();
            h.frame();
            h
        }

        fn press(h: &mut TestHost<Area>, key: NamedKey) {
            h.key(Key::Named(key), None);
            h.frame();
        }

        fn press_with(h: &mut TestHost<Area>, mods: Modifiers, key: NamedKey) {
            h.set_modifiers(mods);
            press(h, key);
            h.set_modifiers(Modifiers::default());
        }

        fn shift() -> Modifiers {
            Modifiers {
                shift: true,
                ..Default::default()
            }
        }

        fn type_text(h: &mut TestHost<Area>, s: &str) {
            for c in s.chars() {
                let t = c.to_string();
                h.key(Key::Char(t.clone()), Some(&t));
            }
            h.frame();
        }

        fn input(h: &TestHost<Area>) -> &TextInput {
            &h.state().input
        }

        /// The lines the field's text is laid out in at its width.
        fn lines_of(text: &str) -> Vec<VisualLine> {
            lines_at(text, 200.)
        }

        fn lines_at(text: &str, width: f32) -> Vec<VisualLine> {
            Shaper::new().visual_lines(text, 16., Some(wrap_width(width)))
        }

        fn selection_quads(h: &TestHost<Area>) -> Vec<Rect> {
            h.scene()
                .quads()
                .filter(|q| q.background == SELECTION)
                .map(|q| q.bounds)
                .collect()
        }

        fn field_height(h: &TestHost<Area>) -> f32 {
            h.state().seen.get().expect("laid out").h
        }

        #[test]
        fn line_breaks_survive_typing_pasting_and_composing() {
            let mut h = area("", None);
            type_text(&mut h, "a");
            press(&mut h, NamedKey::Enter);
            type_text(&mut h, "b");
            assert_eq!(input(&h).text(), "a\nb");
            h.set_clipboard("x\r\ny\rz\tw");
            h.set_modifiers(cmd());
            h.key(Key::Char("v".into()), Some("v"));
            h.set_modifiers(Modifiers::default());
            assert_eq!(
                input(&h).text(),
                "a\nbx\ny\nzw",
                "\\r\\n and \\r become one break, other control characters go"
            );
            h.ime(Ime::Preedit {
                text: "한".into(),
                cursor: None,
            });
            h.ime(Ime::Commit("한\n글".into()));
            assert_eq!(input(&h).text(), "a\nbx\ny\nzw한\n글");
            assert_eq!(input(&h).caret(), input(&h).text().len());
        }

        #[test]
        fn the_enter_key_option_decides_between_a_line_break_and_submitting() {
            let mut h = area("ab", None);
            assert_eq!(input(&h).enter_key(), EnterKey::Newline, "the default");
            press(&mut h, NamedKey::Enter);
            assert_eq!((input(&h).text(), h.state().submitted), ("ab\n", 0));
            press_with(&mut h, cmd(), NamedKey::Enter);
            assert_eq!(h.state().submitted, 1, "Cmd+Enter submits");
            assert_eq!(input(&h).text(), "ab\n", "and breaks no line");
            press_with(&mut h, shift(), NamedKey::Enter);
            assert_eq!(input(&h).text(), "ab\n\n", "Shift+Enter breaks the line");
            assert_eq!(h.state().submitted, 1);

            h.state_mut().input.set_enter_key(EnterKey::Submit);
            press(&mut h, NamedKey::Enter);
            assert_eq!(h.state().submitted, 2, "Enter submits");
            assert_eq!(input(&h).text(), "ab\n\n");
            press_with(&mut h, shift(), NamedKey::Enter);
            assert_eq!(input(&h).text(), "ab\n\n\n", "Shift+Enter breaks the line");
            assert_eq!(h.state().submitted, 2);
        }

        #[test]
        fn a_single_line_or_masked_field_always_submits_and_never_breaks_lines() {
            let mut h = area("ab", None);
            h.state_mut().input.set_multiline(false);
            h.state_mut().input.set_enter_key(EnterKey::Newline);
            press_with(&mut h, shift(), NamedKey::Enter);
            press(&mut h, NamedKey::Enter);
            assert_eq!((input(&h).text(), h.state().submitted), ("ab", 2));
            h.state_mut().input.set_multiline(true);
            h.state_mut().input.set_masked(true);
            assert!(!input(&h).is_multiline(), "masking wins over multiline");
            press(&mut h, NamedKey::Enter);
            h.state_mut().input.insert("c\nd");
            assert_eq!((input(&h).text(), h.state().submitted), ("abcd", 3));
        }

        #[test]
        fn turning_multiline_off_joins_the_lines() {
            let mut t = TextInput::new();
            t.set_multiline(true);
            t.insert("a\nb\n");
            assert_eq!(t.text(), "a\nb\n");
            t.set_multiline(false);
            assert_eq!(t.text(), "ab");
            t.insert("x\ny");
            assert_eq!(t.text(), "abxy");
        }

        #[test]
        fn up_and_down_keep_the_column_across_short_and_blank_lines() {
            let text = "abcdef\nab\n\nabcdef";
            let mut h = area(text, None);
            assert_eq!(input(&h).caret(), text.len());
            press(&mut h, NamedKey::ArrowUp);
            assert_eq!(input(&h).caret(), "abcdef\nab\n".len(), "the blank line");
            press(&mut h, NamedKey::ArrowUp);
            assert_eq!(
                input(&h).caret(),
                "abcdef\nab".len(),
                "clamped to the short line"
            );
            press(&mut h, NamedKey::ArrowUp);
            assert_eq!(
                input(&h).caret(),
                6,
                "the column the caret started in is back"
            );
            press(&mut h, NamedKey::ArrowUp);
            assert_eq!(input(&h).caret(), 0, "from the first line to the start");
            press(&mut h, NamedKey::ArrowDown);
            assert_eq!(input(&h).caret(), 7, "column 0 of the next line");
            press(&mut h, NamedKey::ArrowDown);
            press(&mut h, NamedKey::ArrowDown);
            assert_eq!(input(&h).caret(), 11, "column 0 of the last line");
            press(&mut h, NamedKey::ArrowDown);
            assert_eq!(
                input(&h).caret(),
                text.len(),
                "from the last line to the end"
            );
        }

        #[test]
        fn shift_up_and_down_extend_the_selection_by_lines() {
            let mut h = area("one\ntwo\nthree", None);
            press_with(&mut h, shift(), NamedKey::ArrowUp);
            assert_eq!(input(&h).selected_text(), "\nthree");
            press_with(&mut h, shift(), NamedKey::ArrowUp);
            assert_eq!(input(&h).selected_text(), "\ntwo\nthree");
            press_with(&mut h, shift(), NamedKey::ArrowDown);
            assert_eq!(input(&h).selected_text(), "\nthree");
            press(&mut h, NamedKey::ArrowUp);
            assert!(!input(&h).has_selection(), "a plain arrow collapses it");
        }

        #[test]
        fn home_and_end_go_to_the_ends_of_the_line_as_drawn() {
            let mut h = area(KOREAN, None);
            let lines = lines_of(KOREAN);
            assert_eq!(lines.len(), 3);
            press(&mut h, NamedKey::Home);
            assert_eq!(input(&h).caret(), lines[2].start, "the last wrapped line");
            // A click in the second line, then Home and End stay on that line.
            h.click((30., 53.));
            press(&mut h, NamedKey::Home);
            assert_eq!(input(&h).caret(), lines[1].start);
            press(&mut h, NamedKey::End);
            assert_eq!(input(&h).caret(), lines[1].end);
            assert_eq!(
                h.ime_cursor_area().unwrap().y,
                42.,
                "the caret stays at the end of the second line, not the start of the third"
            );
            press(&mut h, NamedKey::Home);
            assert_eq!(
                input(&h).caret(),
                lines[1].start,
                "Home again: still that line"
            );
            press_with(&mut h, cmd(), NamedKey::ArrowDown);
            assert_eq!(input(&h).caret(), KOREAN.len(), "Cmd+Down: end of the text");
            press_with(&mut h, cmd(), NamedKey::ArrowUp);
            assert_eq!(input(&h).caret(), 0, "Cmd+Up: start of the text");
            if crate::os::line(cmd()) {
                press_with(&mut h, cmd(), NamedKey::ArrowRight);
                assert_eq!(
                    input(&h).caret(),
                    lines[0].end,
                    "Cmd+Right: end of the first line"
                );
                press_with(&mut h, cmd(), NamedKey::ArrowLeft);
                assert_eq!(input(&h).caret(), 0);
            }
            press_with(&mut h, shift(), NamedKey::End);
            assert_eq!(input(&h).selection(), (0, lines[0].end));
        }

        #[test]
        #[cfg(not(target_os = "windows"))] // goes by words there
        fn cmd_backspace_deletes_to_the_start_of_the_line() {
            let mut h = area("one\ntwo three", None);
            press_with(&mut h, cmd(), NamedKey::Backspace);
            assert_eq!(input(&h).text(), "one\n");
            press_with(&mut h, cmd(), NamedKey::Backspace);
            assert_eq!(
                input(&h).text(),
                "one",
                "at a line start it joins the lines"
            );
            press_with(&mut h, cmd(), NamedKey::Backspace);
            assert_eq!(input(&h).text(), "");
            press_with(&mut h, cmd(), NamedKey::Backspace);
            assert_eq!(input(&h).text(), "", "nothing left: no panic");
        }

        #[test]
        fn home_and_end_use_the_line_between_breaks_without_a_layout() {
            let mut t = TextInput::new();
            t.set_multiline(true);
            t.set_text("ab\ncd\nef");
            t.move_to(4, false);
            t.move_home(false);
            assert_eq!(t.caret(), 3);
            t.move_end(true);
            assert_eq!(t.selected_text(), "cd");
            t.select_line_at(7);
            assert_eq!(t.selected_text(), "ef");
        }

        #[test]
        fn text_wraps_at_the_width_the_caret_math_uses() {
            let h = area(KOREAN, None);
            let t = h.scene().texts().find(|t| t.content == KOREAN).unwrap();
            assert_eq!(t.wrap_width, Some(200.5));
            assert_eq!(field_height(&h), 66., "three lines");
        }

        #[test]
        fn a_field_between_whole_pixels_wraps_its_caret_lines_like_its_text() {
            for step in 0..60 {
                let mut h = new_area(KOREAN, None);
                h.state_mut().fluid = true;
                h.resize((200. + step as f32 * 0.7, 400.));
                h.frame();
                h.frame();
                let t = h.scene().texts().next().unwrap();
                let (drawn, content) = (t.wrap_width, t.content.clone());
                assert_eq!(input(&h).wrap.get(), drawn, "step {step}");
                let (_, tall) = Shaper::new().wrapped_size(&content, 16., drawn.unwrap());
                assert_eq!(field_height(&h), tall, "step {step}");
            }
        }

        #[test]
        fn a_resize_smaller_than_a_pixel_draws_the_field_again_at_its_new_width() {
            let mut h = new_area(KOREAN, None);
            h.state_mut().fluid = true;
            h.resize((240., 400.));
            h.advance(Duration::from_millis(1));
            assert_eq!(input(&h).wrap.get(), Some(wrap_width(200.)));
            h.resize((240.4, 400.));
            h.advance(Duration::from_millis(1));
            let drawn = h.scene().texts().next().unwrap().wrap_width;
            assert!(drawn > Some(wrap_width(200.)));
            assert_eq!(input(&h).wrap.get(), drawn);
        }

        #[test]
        fn clicks_land_on_the_wrapped_line_they_hit() {
            let mut h = area(KOREAN, None);
            let lines = lines_of(KOREAN);
            h.click((30., 53.));
            assert_eq!(
                input(&h).caret(),
                lines[1].start + "가".len(),
                "10 px into the second line is past the middle of its first syllable"
            );
            h.click((30., 75.));
            assert_eq!(input(&h).caret(), lines[2].start + "가".len());
            h.click((30., 31.));
            assert_eq!(input(&h).caret(), "가".len());
            // Past the end of a wrapped line is that line's end, drawn on that line.
            h.click((219., 31.));
            assert_eq!(input(&h).caret(), lines[0].end);
            assert_eq!(h.ime_cursor_area().unwrap().y, 20.);
            // Past the end of the last line is the end of the text.
            h.click((210., 75.));
            assert_eq!(input(&h).caret(), KOREAN.len());
        }

        #[test]
        fn dragging_selects_across_lines_and_highlights_each_one() {
            let mut h = area(KOREAN, None);
            h.mouse_down((30., 31.));
            h.mouse_move((64., 75.));
            h.mouse_up((64., 75.));
            let lines = lines_of(KOREAN);
            let (a, b) = input(&h).selection();
            assert_eq!(a, "가".len());
            assert_eq!(b, lines[2].start + "가나다".len());
            let quads = selection_quads(&h);
            assert_eq!(
                quads.iter().map(|q| q.y).collect::<Vec<_>>(),
                [20., 42., 64.]
            );
            let near = |a: f32, b: f32| (a - b).abs() < 0.5;
            assert!(
                near(quads[0].x, 20. + lines[0].glyphs[1].2),
                "from the second syllable"
            );
            assert!(
                near(quads[0].x + quads[0].w, 20. + lines[0].width),
                "to the end of the line"
            );
            assert!(near(quads[1].w, lines[1].width), "the middle line in full");
            assert!(
                near(quads[2].w, lines[2].glyphs[3].2),
                "three syllables of the last"
            );
        }

        #[test]
        fn selected_blank_lines_show_and_triple_click_selects_a_line() {
            let mut h = area("ab\n\ncd", None);
            h.state_mut().input.select_all();
            h.frame();
            let quads = selection_quads(&h);
            assert_eq!(
                quads.iter().map(|q| q.y).collect::<Vec<_>>(),
                [20., 42., 64.]
            );
            assert!(quads[1].w > 0., "an empty line still shows it is selected");
            h.mouse_down_n((30., 64.), 3);
            assert_eq!(input(&h).selected_text(), "cd");
            h.mouse_down_n((30., 20.), 2);
            assert_eq!(input(&h).selected_text(), "ab");
        }

        #[test]
        fn the_field_grows_with_its_text_until_max_height_then_scrolls_with_the_caret() {
            let mut h = area("1\n2", Some(66.));
            let id = input(&h).scroll_id();
            assert_eq!(field_height(&h), 44., "two lines");
            press(&mut h, NamedKey::Enter);
            type_text(&mut h, "3");
            assert_eq!(field_height(&h), 66., "three lines fit exactly");
            assert_eq!(h.scroll_offset(id).1, 0.);
            press(&mut h, NamedKey::Enter);
            type_text(&mut h, "4");
            h.frame();
            assert_eq!(field_height(&h), 66., "capped");
            assert_eq!(
                h.scroll_offset(id).1,
                22.,
                "scrolled one line to keep the caret in view"
            );
            press_with(&mut h, cmd(), NamedKey::ArrowUp);
            h.frame();
            assert_eq!(h.scroll_offset(id).1, 0., "back to the top with the caret");
            for _ in 0..3 {
                press(&mut h, NamedKey::ArrowDown);
            }
            assert_eq!(
                h.scroll_offset(id).1,
                22.,
                "moving down only as far as needed"
            );
        }

        #[test]
        fn without_a_max_height_the_field_never_scrolls() {
            let h = area("1\n2\n3\n4\n5", None);
            assert_eq!(field_height(&h), 110.);
            assert_eq!(h.scroll_offset(input(&h).scroll_id()).1, 0.);
        }

        #[test]
        fn a_trailing_line_break_is_an_empty_last_line_for_the_caret() {
            let mut h = area("a\n", None);
            assert_eq!(field_height(&h), 44.);
            let at = h.ime_cursor_area().unwrap();
            assert_eq!((at.x, at.y), (20., 42.));
            press(&mut h, NamedKey::Backspace);
            assert_eq!(input(&h).text(), "a");
            h.frame();
            let at = h.ime_cursor_area().unwrap();
            assert!(at.x > 20. && at.y == 20., "{at:?}");
            assert_eq!(field_height(&h), 22.);
        }

        #[test]
        fn a_composition_is_placed_on_the_line_it_is_typed_on() {
            let mut h = area("ab\ncd", None);
            h.ime(Ime::Preedit {
                text: "하".into(),
                cursor: None,
            });
            assert!(h.scene().texts().any(|t| t.content == "ab\ncd하"));
            let at = h.ime_cursor_area().unwrap();
            assert_eq!(at.y, 42., "second line");
            assert!(at.x > 20. + 16., "after `cd` and the syllable: {at:?}");
            h.ime(Ime::Commit("하".into()));
            assert_eq!(input(&h).text(), "ab\ncd하");

            // In wrapped text: on the last line, then in the middle of the second.
            let mut h = area(KOREAN, None);
            h.ime(Ime::Preedit {
                text: "한".into(),
                cursor: None,
            });
            let lines = lines_of(KOREAN);
            let at = h.ime_cursor_area().unwrap();
            let after = Shaper::new().width(&format!("{}한", &KOREAN[lines[2].start..]), 16.);
            assert_eq!(at.y, 64., "the last line");
            assert!(
                (at.x - (20. + after)).abs() < 0.5,
                "after the composed syllable: {at:?}"
            );
            h.ime(Ime::Preedit {
                text: String::new(),
                cursor: None,
            });
            h.state_mut()
                .input
                .move_to(lines[1].start + "가나".len(), false);
            h.ime(Ime::Preedit {
                text: "한".into(),
                cursor: None,
            });
            let at = h.ime_cursor_area().unwrap();
            let after = Shaper::new().width("가나한", 16.);
            assert_eq!(at.y, 42., "the second line");
            assert!((at.x - (20. + after)).abs() < 0.5, "{at:?}");
        }

        #[test]
        fn emoji_and_mixed_text_move_by_whole_characters_across_wrapped_lines() {
            let text = "😀😀😀😀😀😀😀😀😀😀😀😀 한글 abc 😀😀😀";
            let mut h = area(text, None);
            let lines = lines_of(text);
            assert!(lines.len() >= 2, "{} lines", lines.len());
            let mut at = vec![input(&h).caret()];
            for _ in 0..lines.len() {
                press(&mut h, NamedKey::ArrowUp);
                at.push(input(&h).caret());
            }
            for _ in 0..=lines.len() {
                press(&mut h, NamedKey::ArrowDown);
                at.push(input(&h).caret());
            }
            assert!(
                at.iter().all(|&i| text.is_char_boundary(i)),
                "no caret inside a character: {at:?}"
            );
            // Each Up moves exactly one line up, each Down one line down.
            let row = |i: usize| shaper::line_at(&lines, i, false);
            for n in 0..lines.len() - 1 {
                assert_eq!(
                    row(at[n]),
                    lines.len() - 1 - n,
                    "up {n} from the end: {at:?}"
                );
            }
            assert_eq!(
                at[lines.len()],
                0,
                "up from the first line reaches the start"
            );
            assert_eq!(*at.last().unwrap(), text.len(), "and down the end");
            // Clicking each line lands inside that line, never beyond its last character.
            for (n, line) in lines.iter().enumerate() {
                h.click((219., 31. + 22. * n as f32));
                let caret = input(&h).caret();
                assert_eq!(caret, line.end, "past the end of line {n}");
            }
        }

        #[test]
        fn the_first_frame_asks_for_another_one_because_it_did_not_know_the_width() {
            // `TestHost::new` paints the first frame.
            let mut h = new_area(KOREAN, None);
            assert!(h.next_wake().is_some(), "the width is only known after it");
            h.advance(Duration::from_millis(1));
            assert!(h.next_wake().is_none(), "settled once the width is known");
            assert_eq!(field_height(&h), 66., "three lines");
        }

        #[test]
        fn a_resize_redraws_until_the_text_is_laid_out_at_the_new_width() {
            let mut h = new_area(KOREAN, None);
            h.state_mut().fluid = true;
            h.advance(Duration::from_millis(1));
            h.frame();
            h.advance(Duration::from_millis(1));
            h.click((30., 30.));
            h.state_mut().input.move_to(KOREAN.len(), false);
            h.frame();
            h.advance(Duration::from_millis(1));
            assert!(h.next_wake().is_none());
            let wide = lines_at(KOREAN, 260.);
            assert_eq!(field_height(&h), 22. * wide.len() as f32);

            h.resize((160., 400.));
            assert!(
                h.next_wake().is_some(),
                "the frame that learned the new width asks for one more"
            );
            h.advance(Duration::from_millis(1));
            assert!(h.next_wake().is_none(), "and then settles");
            let narrow = lines_at(KOREAN, 120.);
            assert!(narrow.len() > wide.len());
            assert_eq!(field_height(&h), 22. * narrow.len() as f32);
            let at = h.ime_cursor_area().unwrap();
            assert_eq!(
                at.y,
                20. + 22. * (narrow.len() - 1) as f32,
                "the caret is on the last of the narrower lines"
            );
        }

        #[test]
        fn a_masked_or_single_line_field_has_one_line_whatever_its_text_holds() {
            let mut t = TextInput::new();
            t.set_multiline(true);
            t.set_text("ab\ncd");
            t.set_masked(true);
            t.move_home(false);
            assert_eq!(t.caret(), 0, "the break does not stop Home");
            t.move_end(true);
            assert_eq!(t.selected_text(), "ab\ncd");
            t.move_to(3, false);
            t.delete_to_start();
            assert_eq!(
                t.text(),
                "ab\ncd".replace("ab\n", ""),
                "back to the start of the one line"
            );
        }

        #[test]
        fn a_long_placeholder_wraps_and_makes_the_empty_field_tall_enough() {
            let mut h = new_area("", None);
            h.state_mut().placeholder = "가나다라마바사아자차카타파하거너더러머버서어저처커터퍼허";
            h.advance(Duration::from_millis(1));
            h.frame();
            h.frame();
            let t = h
                .scene()
                .texts()
                .find(|t| t.content == h.state().placeholder)
                .expect("the placeholder is drawn");
            assert_eq!(t.wrap_width, Some(200.5), "wrapped at the field's width");
            assert!(field_height(&h) >= 44., "{}", field_height(&h));
        }

        #[test]
        fn korean_wraps_at_words_without_moving_any_byte_of_the_field() {
            let text = "지금까지 작업하던 문서 변경사항전부 사라집니다";
            let mut h = area(text, None);
            let lines = lines_of(text);
            let drawn: Vec<_> = lines.iter().map(|l| &text[l.start..l.end]).collect();
            assert!(lines.len() >= 2, "{drawn:?}");
            for pair in lines.windows(2) {
                assert_eq!(&text[pair[0].end..pair[1].start], " ", "{drawn:?}");
                assert!(!pair[0].hard_end);
            }

            // Home and End stay on the line, Up and Down move between them.
            h.click((21., 31.));
            press(&mut h, NamedKey::End);
            assert_eq!(input(&h).caret(), lines[0].end);
            assert_eq!(h.ime_cursor_area().unwrap().y, 20.);
            press(&mut h, NamedKey::ArrowRight);
            assert_eq!(input(&h).caret(), lines[1].start);
            assert_eq!(h.ime_cursor_area().unwrap().y, 42.);
            press(&mut h, NamedKey::ArrowUp);
            assert_eq!(input(&h).caret(), 0);
            press(&mut h, NamedKey::ArrowDown);
            assert_eq!(input(&h).caret(), lines[1].start);
            press(&mut h, NamedKey::End);
            assert_eq!(input(&h).caret(), lines[1].end);
            press(&mut h, NamedKey::Home);
            assert_eq!(input(&h).caret(), lines[1].start);

            // A selection across the wrap copies the space that is there.
            press_with(&mut h, shift(), NamedKey::ArrowUp);
            assert_eq!(input(&h).selected_text(), &text[..lines[1].start]);
            assert_eq!(selection_quads(&h).len(), 1);
            h.set_modifiers(cmd());
            h.key(Key::Char("a".into()), Some("a"));
            h.key(Key::Char("c".into()), Some("c"));
            h.set_modifiers(Modifiers::default());
            assert_eq!(h.clipboard().as_deref(), Some(text));
            assert_eq!(input(&h).text(), text);
        }

        #[test]
        fn a_korean_composition_that_outgrows_its_line_takes_its_word_down() {
            let mut h = area("", None);
            let text = "가나다라 마바사 자차";
            let width = Shaper::new().width(text, 16.);
            assert!(width < 200., "starts on one line: {width}");
            // Words are added until the composed syllable is the one that does not fit.
            let mut typed = String::from(text);
            while Shaper::new().width(&format!("{typed}파"), 16.) <= 200.5 {
                typed.push('파');
            }
            h.state_mut().input.set_text(typed.as_str());
            h.state_mut().input.move_to(typed.len(), false);
            h.ime(Ime::Preedit {
                text: "파".into(),
                cursor: None,
            });
            h.frame();
            let at = h.ime_cursor_area().unwrap();
            let word = typed.rsplit(' ').next().unwrap();
            let after = Shaper::new().width(&format!("{word}파"), 16.);
            assert_eq!(at.y, 42., "on the second line");
            assert!(
                (at.x - (20. + after)).abs() < 0.5,
                "after its whole word: {at:?}"
            );
            h.ime(Ime::Commit("파".into()));
            assert_eq!(input(&h).text(), format!("{typed}파"));
        }

        #[test]
        fn wrapping_at_spaces_keeps_the_caret_on_the_line_it_is_drawn_on() {
            let text = "alpha beta gamma delta epsilon zeta eta theta";
            let mut h = area(text, None);
            let lines = lines_of(text);
            assert!(lines.len() >= 2, "{} lines", lines.len());
            // The space where the line wrapped is on neither line.
            assert!(lines[0].end < lines[1].start);
            h.click((30., 31.));
            press(&mut h, NamedKey::End);
            assert_eq!(input(&h).caret(), lines[0].end);
            assert_eq!(
                h.ime_cursor_area().unwrap().y,
                20.,
                "still on the first line"
            );
            press(&mut h, NamedKey::ArrowRight);
            assert_eq!(
                input(&h).caret(),
                lines[0].end + 1,
                "Right steps over the wrapping space onto the next line"
            );
            assert_eq!(h.ime_cursor_area().unwrap().y, 42.);
            // Clicking past the end of the first line lands before the space, on that line.
            h.click((219., 31.));
            assert_eq!(input(&h).caret(), lines[0].end);
            assert_eq!(h.ime_cursor_area().unwrap().y, 20.);
        }
    }

    mod marks {
        use super::*;
        use crate::scene::{Item, Quad};

        const INK: Color = Color::hex(0x0000ff);
        const CHIP: Color = Color::hex(0x00ff00);
        const SELECTION: Color = Color::hex(0xff0000);
        /// Where the field's text starts in the window.
        const LEFT: f32 = 20.;

        struct Field {
            input: TextInput,
            marks: Vec<Range<usize>>,
            max: Option<f32>,
            /// How many layouts the shaper held once the field was built.
            layouts: Cell<usize>,
        }

        impl View for Field {
            fn view(&self, cx: &mut Cx) -> Element<Field> {
                let mut style = InputStyle::new(16.).blink(false).selection(SELECTION);
                style.max_height = self.max;
                for range in &self.marks {
                    style = style.mark(range.clone(), INK, CHIP);
                }
                let field = text_input(&self.input, &style, cx, |s: &mut Field| &mut s.input);
                self.layouts.set(cx.shaper.layouts());
                div().p(LEFT).child(div().w(200.).child(field))
            }

            fn event(&mut self, event: &Event, cx: &mut Cx) {
                self.input.event(event, cx);
            }
        }

        /// A focused field with the caret at the end of `text`, laid out until its width is known.
        fn field(
            text: &str,
            multiline: bool,
            marks: impl IntoIterator<Item = Range<usize>>,
        ) -> TestHost<Field> {
            let mut input = TextInput::new();
            input.set_multiline(multiline);
            input.set_text(text);
            input.focus();
            let state = Field {
                input,
                marks: marks.into_iter().collect(),
                max: None,
                layouts: Cell::new(0),
            };
            let mut h = TestHost::new(state, (300., 300.));
            h.frame();
            h.frame();
            h
        }

        fn compose(h: &mut TestHost<Field>, at: usize, s: &str) {
            h.state_mut().input.move_to(at, false);
            h.ime(Ime::Preedit {
                text: s.into(),
                cursor: None,
            });
            h.frame();
        }

        fn chips(h: &TestHost<Field>) -> Vec<Quad> {
            let quads = h.scene().quads();
            quads.filter(|q| q.background == CHIP).cloned().collect()
        }

        /// The top of the 22 px line each background is on, none of them reaching the next line.
        fn chip_lines(h: &TestHost<Field>) -> Vec<f32> {
            let chips = chips(h);
            let lines = chips.iter().map(|q| {
                let line = LEFT + ((q.bounds.y - LEFT) / 22.).floor() * 22.;
                assert!(q.bounds.y > line && q.bounds.y + q.bounds.h < line + 22.);
                line
            });
            lines.collect()
        }

        /// The pieces of the drawn text that have the mark's color.
        fn inked(h: &TestHost<Field>) -> Vec<String> {
            let texts = h.scene().texts();
            texts
                .flat_map(|t| &t.spans)
                .filter(|s| s.color == Some(INK))
                .map(|s| s.text.clone())
                .collect()
        }

        fn drawn(h: &TestHost<Field>) -> String {
            h.scene().texts().next().expect("text").content.clone()
        }

        /// Asserts that `chip` is behind the text between two offsets of the single line `line`. Layout
        /// rounds to whole pixels, so it may be half a pixel off.
        #[track_caller]
        fn assert_behind(chip: &Quad, line: &str, range: Range<usize>) {
            let mut shaper = Shaper::new();
            let x0 = LEFT + shaper.caret_x(line, 16., range.start) - 2.;
            let x1 = LEFT + shaper.caret_x(line, 16., range.end) + 2.;
            let b = chip.bounds;
            assert!(
                (b.x - x0).abs() <= 0.51 && (b.x + b.w - x1).abs() <= 0.51,
                "{b:?} is not {x0}..{x1}"
            );
        }

        #[test]
        fn a_mark_colors_its_text_and_draws_a_rounded_background_behind_it() {
            let h = field("hi #태그 yo", false, Some(3..10));
            assert_eq!(inked(&h), ["#태그"]);
            assert_eq!(drawn(&h), "hi #태그 yo");
            let chips = chips(&h);
            assert_eq!(chips.len(), 1);
            assert_behind(&chips[0], "hi #태그 yo", 3..10);
            assert_eq!(chips[0].corner_radii, [6.; 4]);
        }

        #[test]
        fn a_mark_that_wraps_has_a_background_on_each_line() {
            let text = "가나다라마바사아자차카타파하거너더러머버서어저처";
            let lines = Shaper::new().visual_lines(text, 16., Some(wrap_width(200.)));
            assert_eq!(lines.len(), 2);
            let split = lines[1].start;
            let h = field(text, true, Some(split - 6..split + 3));
            let chips = chips(&h);
            assert_eq!(chip_lines(&h), [20., 42.]);
            assert_behind(&chips[0], &text[..split], split - 6..split);
            assert_behind(&chips[1], &text[split..], 0..3);
        }

        #[test]
        fn a_line_break_inside_a_mark_has_no_background_of_its_own() {
            let h = field("ab\n\ncd", true, Some(0..6));
            assert_eq!(chip_lines(&h), [20., 64.], "nothing on the blank line");
            assert_behind(&chips(&h)[0], "ab", 0..2);
        }

        #[test]
        fn a_mark_scrolls_sideways_with_the_text_and_is_clipped_to_the_field() {
            let text = "the quick #blue jumps over the lazy dog";
            let mut h = field(text, false, Some(10..15));
            let before = chips(&h)[0].bounds.x;
            h.key(Key::Named(NamedKey::End), None);
            h.frame();
            let id = h.state().input.scroll_id();
            let offset = h.scroll_offset(id).0;
            assert!(offset > 0.);
            let chip = &chips(&h)[0];
            assert!((chip.bounds.x - (before - offset)).abs() < 0.01);
            let origin = h.scene().texts().next().unwrap().origin.0;
            assert!((origin - (LEFT - offset)).abs() < 0.01, "with the text");
            let clip = chip.clip.expect("clipped");
            assert_eq!((clip.x, clip.w), (LEFT, 200.));
        }

        #[test]
        fn a_mark_scrolls_up_and_down_with_the_text_and_is_clipped_to_the_field() {
            let mut h = field("#a\n2\n3\n4", true, Some(0..2));
            h.state_mut().max = Some(44.);
            h.frame();
            h.key(Key::Named(NamedKey::End), None);
            h.frame();
            let id = h.state().input.scroll_id();
            assert_eq!(h.scroll_offset(id).1, 44.);
            h.state_mut().input.move_to(3, false);
            h.key(Key::Named(NamedKey::Home), None);
            h.frame();
            assert_eq!(h.scroll_offset(id).1, 22.);
            assert_eq!(chip_lines(&h), [20. - 22.], "one line up, with the text");
            let clip = chips(&h)[0].clip.expect("clipped");
            assert_eq!((clip.y, clip.h), (20., 44.));
        }

        #[test]
        fn a_composition_before_or_at_the_start_of_a_mark_moves_it() {
            for at in [0, 3] {
                let mut h = field("hi #태그", false, Some(3..10));
                compose(&mut h, at, "하");
                assert_eq!(inked(&h), ["#태그"], "composing at {at}");
                assert_behind(&chips(&h)[0], &drawn(&h), 6..13);
            }
        }

        #[test]
        fn a_composition_at_the_end_of_a_mark_is_not_part_of_it() {
            let mut h = field("hi #태그", false, Some(3..10));
            compose(&mut h, 10, "가");
            assert_eq!(drawn(&h), "hi #태그가");
            assert_eq!(inked(&h), ["#태그"]);
            assert_eq!(chips(&h).len(), 1);
            assert_behind(&chips(&h)[0], "hi #태그가", 3..10);
        }

        #[test]
        fn a_composition_inside_a_mark_is_unmarked_between_its_halves() {
            let mut h = field("hi #태그", false, Some(3..10));
            h.state_mut().input.move_to(7, false);
            h.frame();
            assert_eq!(chips(&h).len(), 1, "a caret alone does not split it");
            compose(&mut h, 7, "하");
            assert_eq!(drawn(&h), "hi #태하그");
            assert_eq!(inked(&h), ["#태", "그"]);
            let chips = chips(&h);
            assert_eq!(chips.len(), 2);
            assert_behind(&chips[0], "hi #태하그", 3..7);
            assert_behind(&chips[1], "hi #태하그", 10..13);
        }

        #[test]
        fn the_selection_is_drawn_over_the_mark_and_under_the_text() {
            for multiline in [false, true] {
                let mut h = field("hi #태그", multiline, Some(3..10));
                h.state_mut().input.select_all();
                h.frame();
                let items = &h.scene().items;
                let quad = |color| {
                    let is = |i: &Item| matches!(i, Item::Quad(q) if q.background == color);
                    items.iter().position(is).expect("drawn")
                };
                let text = items.iter().position(|i| matches!(i, Item::Text(_)));
                assert!(quad(CHIP) < quad(SELECTION));
                assert!(quad(SELECTION) < text.expect("drawn"));
                assert_eq!(inked(&h), ["#태그"], "keeps its color");
            }
        }

        #[test]
        fn an_end_past_the_text_is_cut_and_other_invalid_marks_are_ignored() {
            let h = field("a가b", false, Some(1..usize::MAX));
            assert_eq!(inked(&h), ["가b"]);
            let reversed = Range { start: 4, end: 1 };
            let bad = [reversed, 1..1, 0..2, 2..5, 5..9, 9..12];
            for multiline in [false, true] {
                let h = field("a가b", multiline, bad.clone());
                assert!(chips(&h).is_empty() && inked(&h).is_empty());
                assert_eq!(drawn(&h), "a가b");
            }
            assert!(chips(&field("", false, Some(0..3))).is_empty());
        }

        #[test]
        fn where_marks_overlap_the_last_one_colors_the_text() {
            let mark = |range, color| Mark {
                range,
                color,
                background: CHIP,
            };
            let spans = marked_spans("abcdef", &[mark(1..4, INK), mark(3..5, SELECTION)]);
            let got: Vec<_> = spans.iter().map(|s| (s.text.as_str(), s.color)).collect();
            assert_eq!(
                got,
                [
                    ("a", None),
                    ("bc", Some(INK)),
                    ("d", Some(SELECTION)),
                    ("e", Some(SELECTION)),
                    ("f", None)
                ]
            );
        }

        #[test]
        fn overlapping_backgrounds_are_drawn_in_the_order_added() {
            for order in [[1..4, 3..5], [3..5, 1..4]] {
                let h = field("abcdef", false, order.clone());
                let chips = chips(&h);
                assert_eq!(chips.len(), 2);
                for (chip, range) in chips.iter().zip(order) {
                    assert_behind(chip, "abcdef", range);
                }
            }
        }

        #[test]
        fn a_mark_in_right_to_left_text_is_behind_its_letters() {
            let text = "שלום";
            let mut shaper = Shaper::new();
            let whole = shaper.width(text, 16.);
            // The first letter is the rightmost one.
            let first = whole - shaper.caret_x(text, 16., 0);
            for multiline in [false, true] {
                let all = chips(&field(text, multiline, Some(0..8)));
                assert_eq!(all.len(), 1);
                let all = all[0].bounds;
                assert!((all.w - (whole + 4.)).abs() <= 1.01, "{all:?}");
                let rest = chips(&field(text, multiline, Some(2..8)));
                assert_eq!(rest.len(), 1);
                let rest = rest[0].bounds;
                assert_eq!(rest.x, all.x);
                assert!((all.w - rest.w - first).abs() <= 1.01, "{rest:?}");
            }
        }

        #[test]
        fn more_marks_do_not_lay_the_text_out_more_often() {
            let text = "abc ".repeat(30);
            for multiline in [false, true] {
                let layouts = |marks: usize| {
                    let marks = (0..marks).map(|i| i * 4..i * 4 + 3);
                    let mut h = field(&text, multiline, marks);
                    h.key(Key::Char("x".into()), Some("x"));
                    h.frame();
                    h.state().layouts.get()
                };
                assert_eq!(layouts(1), layouts(30));
            }
        }

        #[test]
        fn a_masked_field_ignores_marks() {
            let mut h = field("secret", false, Some(0..3));
            h.state_mut().input.set_masked(true);
            h.frame();
            assert!(chips(&h).is_empty() && inked(&h).is_empty());
        }

        #[test]
        fn marks_change_nothing_but_the_colors() {
            let text = "가나다 abc 라마바사아자차카타파하 xyz\n\nend";
            let run = |marks: Vec<Range<usize>>| {
                let mut h = field(text, true, marks);
                h.click((90., 50.));
                h.frame();
                let caret = (h.state().input.caret(), h.ime_cursor_area());
                let items = h.scene().items.iter();
                let rest: Vec<String> = items
                    .filter(|i| !matches!(i, Item::Quad(q) if q.background == CHIP))
                    .map(|i| match i {
                        Item::Text(t) => {
                            let mut t = t.clone();
                            t.spans.clear();
                            format!("{t:?}")
                        }
                        other => format!("{other:?}"),
                    })
                    .collect();
                (caret, rest)
            };
            assert_eq!(run(vec![]), run(vec![3..12, 20..30]));
            let plain = field(text, true, None);
            assert!(plain.scene().texts().all(|t| t.spans.is_empty()));
        }
    }

    mod line_height {
        use super::*;
        use crate::{Shaper, scene::Quad};

        const SELECTION: Color = Color::hex(0xff0000);
        const INK: Color = Color::hex(0x000080);
        const CARET: Color = Color::hex(0x00ff00);
        const CHIP: Color = Color::hex(0x0000ff);
        /// Behind the element around the text, so as tall as it is.
        const BODY: Color = Color::hex(0xeeeeee);
        /// Where the field's text starts in the window.
        const AT: f32 = 20.;
        /// 16 px text at 1.9.
        const LINE: f32 = 30.;
        const TEXT: &str = "alpha beta gamma delta epsilon 한글 줄 높이를 맞추는 긴 문장입니다\n\nzeta eta theta iota";

        struct Note {
            input: TextInput,
            /// Show the text as a field, not as plain text.
            editing: bool,
            times: Option<f32>,
            /// A line height on an element around it all.
            around: Option<f32>,
            max: Option<f32>,
            placeholder: &'static str,
            /// Mark the first two bytes.
            mark: bool,
            /// A line height on the element `text_input` returns.
            outside: Option<f32>,
        }

        impl View for Note {
            fn view(&self, cx: &mut Cx) -> Element<Note> {
                let mut root = div().p(AT).text_size(16.);
                if let Some(times) = self.around {
                    root = root.line_height(times);
                }
                let mut body = div().w(200.).bg(BODY);
                body = if self.editing {
                    let mut style = InputStyle::new(16.)
                        .blink(false)
                        .selection(SELECTION)
                        .caret(CARET);
                    style.line_height = self.times;
                    style.max_height = self.max;
                    style.placeholder = self.placeholder.into();
                    if self.mark {
                        style = style.mark(0..2, INK, CHIP);
                    }
                    let mut field =
                        text_input(&self.input, &style, cx, |s: &mut Note| &mut s.input);
                    if let Some(times) = self.outside {
                        field = field.line_height(times);
                    }
                    body.child(field)
                } else {
                    if let Some(times) = self.times {
                        body = body.line_height(times);
                    }
                    body.child(crate::element::text(self.input.text()).wrap_text())
                };
                root.child(body)
            }

            fn event(&mut self, event: &Event, cx: &mut Cx) {
                self.input.event(event, cx);
            }
        }

        fn note(text: &str, multiline: bool) -> Note {
            let mut input = TextInput::new();
            input.set_multiline(multiline);
            input.set_text(text);
            input.focus();
            Note {
                input,
                editing: true,
                times: Some(1.9),
                around: None,
                max: None,
                placeholder: "",
                mark: false,
                outside: None,
            }
        }

        fn host(note: Note) -> TestHost<Note> {
            let mut h = TestHost::new(note, (300., 600.));
            h.frame();
            h.frame();
            h
        }

        /// The window y of each drawn line's baseline.
        fn baselines(h: &TestHost<Note>) -> Vec<f32> {
            let mut shaper = Shaper::new();
            let text = h.scene().texts().next().expect("the text");
            let (shaped, _) = shaper.buffer_and_fonts_wrapped(
                &text.content,
                &text.spans,
                text.font(),
                text.wrap_width,
            );
            shaped
                .layout_runs()
                .map(|run| text.origin.1 + run.line_y)
                .collect()
        }

        fn caret(h: &TestHost<Note>) -> Rect {
            let caret = h.scene().quads().find(|q| q.background == CARET);
            caret.expect("a caret").bounds
        }

        fn press(h: &mut TestHost<Note>, key: NamedKey) {
            h.key(Key::Named(key), None);
        }

        #[test]
        fn a_field_keeps_every_baseline_of_plain_text_at_the_same_line_height() {
            for times in [None, Some(1.), Some(1.9), Some(2.35)] {
                let mut plain = note(TEXT, true);
                (plain.editing, plain.times) = (false, times);
                let plain = baselines(&host(plain));
                let mut field = note(TEXT, true);
                field.times = times;
                assert!(plain.len() >= 5, "{} lines", plain.len());
                assert_eq!(baselines(&host(field)), plain, "{times:?}");
                let line = (16. * times.unwrap_or(1.4)).round();
                for pair in plain.windows(2) {
                    assert!((pair[1] - pair[0] - line).abs() < 0.01, "{pair:?}");
                }
            }
        }

        #[test]
        fn the_caret_selection_and_underline_follow_the_lines() {
            let mut h = host(note("ab\ncd", true));
            // 4 px above and below a default line of 22: the caret stays 2 px inside that.
            assert_eq!(
                (caret(&h).y, caret(&h).h),
                (AT + LINE + 4. + 2., 18.),
                "caret"
            );
            let ime = h.ime_cursor_area().expect("focused");
            assert_eq!((ime.y, ime.h), (AT + LINE, LINE));

            h.state_mut().input.select_all();
            h.frame();
            let rows: Vec<(f32, f32)> = h
                .scene()
                .quads()
                .filter(|q: &&Quad| q.background == SELECTION)
                .map(|q| (q.bounds.y, q.bounds.h))
                .collect();
            assert_eq!(rows, [(AT, LINE), (AT + LINE, LINE)]);

            h.state_mut().input.move_end(false);
            h.ime(Ime::Preedit {
                text: "한".into(),
                cursor: None,
            });
            // The underline is in the text color, which is not the caret's here.
            let ink = InputStyle::new(16.).color;
            let underline = h.scene().quads().find(|q| q.background == ink);
            assert_eq!(
                underline.expect("composing").bounds.y,
                AT + LINE + 4. + 22. - 3.
            );
        }

        fn quad(h: &TestHost<Note>, color: Color) -> Rect {
            let quad = h.scene().quads().find(|q| q.background == color);
            quad.expect("a quad of that color").bounds
        }

        #[test]
        fn the_caret_and_underline_stay_inside_a_line_shorter_than_the_text() {
            for multiline in [false, true] {
                let mut field = note("ab", multiline);
                field.times = Some(1.);
                let mut h = host(field);
                let inside = |r: Rect| r.h >= 1. && r.y >= AT && r.y + r.h <= AT + 16.;
                assert!(inside(caret(&h)), "{:?}", caret(&h));
                h.ime(Ime::Preedit {
                    text: "한".into(),
                    cursor: None,
                });
                let underline = quad(&h, InputStyle::new(16.).color);
                assert!(inside(underline), "{underline:?}");
            }
        }

        #[test]
        fn a_mark_is_in_the_middle_of_its_tall_line() {
            let mut field = note("ab\ncd", true);
            field.mark = true;
            let chip = quad(&host(field), CHIP);
            // Rounded to whole pixels.
            assert!(
                (chip.y + chip.h / 2. - (AT + LINE / 2.)).abs() <= 0.5,
                "{chip:?}"
            );
        }

        #[test]
        fn a_wrapped_placeholder_makes_the_field_as_tall_as_its_lines() {
            let mut field = note("", true);
            field.placeholder = "a placeholder long enough to wrap onto a second line";
            assert_eq!(quad(&host(field), BODY).h, 2. * LINE);
        }

        #[test]
        fn a_single_line_selection_fills_the_tall_line() {
            let mut h = host(note("abc", false));
            h.state_mut().input.select_all();
            h.frame();
            let selection = quad(&h, SELECTION);
            assert_eq!((selection.y, selection.h), (AT, LINE));
        }

        #[test]
        fn a_line_height_on_the_returned_element_does_not_part_the_text_from_the_caret() {
            let mut field = note("ab\ncd", true);
            field.outside = Some(2.5);
            assert_eq!(
                baselines(&host(field)),
                baselines(&host(note("ab\ncd", true)))
            );
        }

        #[test]
        fn presses_and_arrows_move_between_tall_lines() {
            let mut h = host(note("ab\ncd\nef", true));
            // 5 px above the bottom of the first line, which a default line would not reach.
            h.click((AT + 1., AT + LINE - 5.));
            assert_eq!(h.state().input.caret(), 0);
            h.click((AT + 1., AT + 2. * LINE + 5.));
            assert_eq!(h.state().input.caret(), 6);
            press(&mut h, NamedKey::ArrowUp);
            assert_eq!(h.state().input.caret(), 3);
            press(&mut h, NamedKey::ArrowDown);
            assert_eq!(h.state().input.caret(), 6);
        }

        #[test]
        fn a_capped_field_scrolls_by_tall_lines() {
            let mut field = note("1\n2\n3\n4\n5", true);
            field.max = Some(2. * LINE);
            let mut h = host(field);
            h.key(Key::Char("6".into()), Some("6"));
            h.frame();
            let id = h.state().input.scroll_id();
            assert_eq!(h.scroll_offset(id).1, 3. * LINE);
            assert_eq!(h.ime_cursor_area().expect("focused").y, AT + LINE);
        }

        #[test]
        fn a_single_line_field_is_one_tall_line() {
            let mut h = host(note("abc", false));
            assert_eq!(h.ime_cursor_area().expect("focused").h, LINE);
            let mut plain = note("abc", false);
            plain.editing = false;
            assert_eq!(baselines(&h), baselines(&host(plain)));
            // Near the bottom of the line is still inside the field.
            h.click((AT + 1., AT + LINE - 2.));
            assert_eq!(h.state().input.caret(), 0);
        }

        #[test]
        fn a_field_without_a_line_height_is_drawn_as_before_whatever_is_around_it() {
            let scene = |times, around, multiline| {
                let mut field = note(if multiline { "ab\ncd" } else { "ab" }, multiline);
                (field.times, field.around) = (times, around);
                let h = host(field);
                (caret(&h), format!("{:?}", h.scene()))
            };
            for multiline in [false, true] {
                let unset = scene(None, None, multiline);
                let y = AT + if multiline { 22. } else { 0. } + 2.;
                assert_eq!((unset.0.y, unset.0.h), (y, 18.));
                assert_eq!(scene(Some(1.4), None, multiline), unset);
                assert_eq!(scene(None, Some(1.9), multiline), unset);
            }
        }
    }
}
