//! Running a [`View`] without a window or GPU, for tests: feed it input, look at the scene it paints.
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    sync::Arc,
    task::Waker,
    time::{Duration, Instant},
};

use crate::{
    element::Cursor,
    event::{Event, Ime, Key, Modifiers, MouseButton, PhysicalKey, ScrollDelta, SystemTheme},
    pointer::PointerSample,
    scene::{Rect, Scene},
    shaper::Shaper,
    shell::{App, Cx, Platform, UiWaker},
    view::{Host, View},
};

/// Remembers what the app asked the window for.
struct Recorder {
    /// The shell's own waker type; a wake stays pending here until [`TestHost::deliver_wake`].
    waker: Arc<UiWaker>,
    cursor: Cell<Cursor>,
    ime_allowed: Cell<bool>,
    ime_area: Cell<Option<Rect>>,
    theme: Cell<Option<SystemTheme>>,
    reduce_transparency: Cell<bool>,
    reduce_motion: Cell<bool>,
    next_pick: RefCell<Option<PathBuf>>,
    picks: RefCell<Vec<String>>,
    maximize_toggles: Cell<u32>,
    window_drags: Cell<u32>,
    clipboard: RefCell<Option<String>>,
}

impl Default for Recorder {
    fn default() -> Self {
        Recorder {
            waker: UiWaker::new(|| {}),
            cursor: Default::default(),
            ime_allowed: Default::default(),
            ime_area: Default::default(),
            theme: Default::default(),
            reduce_transparency: Default::default(),
            reduce_motion: Default::default(),
            next_pick: Default::default(),
            picks: Default::default(),
            maximize_toggles: Default::default(),
            window_drags: Default::default(),
            clipboard: Default::default(),
        }
    }
}

impl Platform for Recorder {
    fn waker(&self) -> Waker {
        Waker::from(self.waker.clone())
    }

    fn set_ime_allowed(&self, allowed: bool) {
        self.ime_allowed.set(allowed);
    }

    fn set_ime_cursor_area(&self, area: Rect) {
        self.ime_area.set(Some(area));
    }

    fn set_cursor(&self, cursor: Cursor) {
        self.cursor.set(cursor);
    }

    fn theme(&self) -> Option<SystemTheme> {
        self.theme.get()
    }

    fn clipboard_text(&self) -> Option<String> {
        self.clipboard.borrow().clone()
    }

    fn reduce_transparency(&self) -> bool {
        self.reduce_transparency.get()
    }

    fn reduce_motion(&self) -> bool {
        self.reduce_motion.get()
    }

    fn pick_file(&self, filters: &[(&str, &[&str])]) -> Option<PathBuf> {
        self.picks
            .borrow_mut()
            .push(format!("open {}", describe(filters)));
        self.next_pick.borrow_mut().take()
    }

    fn toggle_maximized(&self) {
        self.maximize_toggles.set(self.maximize_toggles.get() + 1);
    }

    fn start_window_drag(&self) {
        self.window_drags.set(self.window_drags.get() + 1);
    }

    fn pick_path(&self, filters: &[(&str, &[&str])]) -> Option<PathBuf> {
        self.picks
            .borrow_mut()
            .push(format!("path {}", describe(filters)));
        self.next_pick.borrow_mut().take()
    }

    fn pick_folder(&self) -> Option<PathBuf> {
        self.picks.borrow_mut().push("folder".to_string());
        self.next_pick.borrow_mut().take()
    }

    fn pick_save_path(&self, default_name: &str, filters: &[(&str, &[&str])]) -> Option<PathBuf> {
        self.picks
            .borrow_mut()
            .push(format!("save {default_name} {}", describe(filters)));
        self.next_pick.borrow_mut().take()
    }

    fn set_clipboard_text(&self, text: &str) {
        *self.clipboard.borrow_mut() = Some(text.to_string());
    }
}

fn describe(filters: &[(&str, &[&str])]) -> String {
    filters
        .iter()
        .map(|(name, exts)| format!("{name}:{}", exts.join(",")))
        .collect::<Vec<_>>()
        .join(";")
}

/// A [`View`] running headlessly at a fixed window size (scale factor 1).
pub struct TestHost<S: View> {
    host: Host<S>,
    shaper: Shaper,
    platform: Recorder,
    size: (f32, f32),
    scale: f32,
    modifiers: Modifiers,
    wake_at: Option<Instant>,
    exit: bool,
    hidden: bool,
    /// The host's own time: it moves only through [`TestHost::advance`].
    clock: Instant,
    scene: Scene,
    mouse: Option<(f32, f32)>,
    /// Pen samples to attach to the next pointer event.
    pointer: Vec<PointerSample>,
}

impl<S: View> TestHost<S> {
    /// Starts `state` in a window of `size` logical pixels and paints the first frame.
    pub fn new(state: S, size: (f32, f32)) -> Self {
        Self::with_scale(state, size, 1.)
    }

    /// Like [`TestHost::new`], on a display with `scale` device pixels per logical pixel (what the app
    /// sees as `cx.scale_factor()`; sizes and the scene stay in logical pixels).
    pub fn with_scale(state: S, size: (f32, f32), scale: f32) -> Self {
        let mut host = TestHost {
            host: Host::new(state),
            shaper: Shaper::new(),
            platform: Recorder::default(),
            size,
            scale,
            modifiers: Modifiers::default(),
            wake_at: None,
            exit: false,
            hidden: false,
            clock: Instant::now(),
            scene: Scene::default(),
            mouse: None,
            pointer: Vec::new(),
        };
        host.frame();
        host
    }

    pub fn state(&self) -> &S {
        &self.host.state
    }

    pub fn state_mut(&mut self) -> &mut S {
        &mut self.host.state
    }

    /// The scene of the latest frame.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The cursor the app last asked for.
    pub fn cursor(&self) -> Cursor {
        self.platform.cursor.get()
    }

    /// Whether the pointer is shown: false while the app asks for [`Cursor::None`].
    pub fn cursor_visible(&self) -> bool {
        self.platform.cursor.get() != Cursor::None
    }

    pub fn ime_allowed(&self) -> bool {
        self.platform.ime_allowed.get()
    }

    pub fn ime_cursor_area(&self) -> Option<Rect> {
        self.platform.ime_area.get()
    }

    /// Pretends the operating system switched to `theme` and delivers the change to the app.
    pub fn set_system_theme(&mut self, theme: SystemTheme) -> &Scene {
        self.platform.theme.set(Some(theme));
        self.event(Event::ThemeChanged(theme))
    }

    /// Pretends the user switched the system's Reduce Transparency option and delivers
    /// [`Event::DisplayOptionsChanged`]; `Cx::reduce_transparency` reports `reduce` from now on.
    pub fn set_reduce_transparency(&mut self, reduce: bool) -> &Scene {
        self.platform.reduce_transparency.set(reduce);
        self.event(Event::DisplayOptionsChanged)
    }

    /// Pretends the user switched the system's Reduce Motion option and delivers
    /// [`Event::DisplayOptionsChanged`]; `Cx::prefers_reduced_motion` reports `reduce` from now on
    /// (it is false until set).
    pub fn set_reduce_motion(&mut self, reduce: bool) -> &Scene {
        self.platform.reduce_motion.set(reduce);
        self.event(Event::DisplayOptionsChanged)
    }

    /// Simulates the user closing the window (close button, Cmd+Q). Asks the app through
    /// [`View::close_requested`]; returns whether the app would exit, which [`TestHost::exited`] also
    /// reports afterwards.
    pub fn request_close_for_test(&mut self) -> bool {
        let mut cx = Cx::new(
            &mut self.shaper,
            self.modifiers,
            self.size,
            self.scale,
            &self.platform,
            &mut self.wake_at,
        )
        .with_now(self.clock);
        let allowed = self.host.close_requested(&mut cx);
        self.exit |= allowed || cx.close;
        self.frame();
        self.exit
    }

    /// Whether the app has closed the window: it allowed a close request or called `Cx::request_close`.
    pub fn exited(&self) -> bool {
        self.exit
    }

    /// Covers or uncovers the window (minimized, occluded, screen locked). While hidden no frame is
    /// drawn, so [`View::tick`] and [`View::view`] do not run and [`TestHost::scene`] stays as it was;
    /// uncovering it draws a frame.
    pub fn set_hidden(&mut self, hidden: bool) -> &Scene {
        self.hidden = hidden;
        self.frame()
    }

    /// Delivers a pending wake of [`Cx::waker`] as the shell does: calls [`View::woken`], then draws a
    /// frame unless the window is hidden. Returns false, doing nothing, when nothing woke it. A thread
    /// that is still working has to be waited for, so call this until the expected result shows up.
    pub fn deliver_wake(&mut self) -> bool {
        let waker = self.platform.waker.clone();
        waker.deliver(|| {
            let mut cx = Cx::new(
                &mut self.shaper,
                self.modifiers,
                self.size,
                self.scale,
                &self.platform,
                &mut self.wake_at,
            )
            .with_now(self.clock);
            self.host.woken(&mut cx);
            self.exit |= cx.close;
            self.frame();
        })
    }

    /// Delivers a drop of `files` (as one [`Event::FilesDropped`], after a hover that ends).
    pub fn drop_files(&mut self, files: Vec<PathBuf>) -> &Scene {
        self.event(Event::FilesHovered(false));
        self.event(Event::FilesDropped(files))
    }

    /// Delivers [`Event::FilesHovered`] as if files were dragged over (or off) the window.
    pub fn hover_files(&mut self, over: bool) -> &Scene {
        self.event(Event::FilesHovered(over))
    }

    /// What the next `Cx::pick_file` / `pick_path` / `pick_folder` / `pick_save_path` returns (once; afterwards `None`, as if
    /// cancelled). `None` here means the user cancels.
    pub fn set_next_pick(&mut self, path: Option<PathBuf>) {
        *self.platform.next_pick.borrow_mut() = path;
    }

    /// How many times the app asked to toggle the window's maximized state (`Cx::toggle_maximized`).
    pub fn maximize_toggles(&self) -> u32 {
        self.platform.maximize_toggles.get()
    }

    /// How many times the app asked the window system to start moving the window (`Cx::start_window_drag`).
    pub fn window_drags(&self) -> u32 {
        self.platform.window_drags.get()
    }

    /// The dialogs the app opened so far, as `"open Images:png,jpg"`, `"path ..."`, `"folder"` / `"save name.png Images:png"`.
    pub fn picks(&self) -> Vec<String> {
        self.platform.picks.borrow().clone()
    }

    /// The text on the (fake) clipboard.
    pub fn clipboard(&self) -> Option<String> {
        self.platform.clipboard.borrow().clone()
    }

    pub fn set_clipboard(&mut self, text: &str) {
        *self.platform.clipboard.borrow_mut() = Some(text.to_string());
    }

    /// How far the scroll container `id` is scrolled.
    pub fn scroll_offset(&self, id: impl std::hash::Hash) -> (f32, f32) {
        self.host.scroll_offset(crate::element::ElementId::new(id))
    }

    /// Sets the held modifiers that [`Cx::modifiers`] reports, without telling the app. To also deliver
    /// the [`Event::ModifiersChanged`] a real window sends, use [`modifiers_changed`](Self::modifiers_changed).
    pub fn set_modifiers(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
    }

    /// Changes the held modifiers the way the shell does: [`Cx::modifiers`] gets the new value first, then
    /// the app receives [`Event::ModifiersChanged`]. Like the shell, it sends nothing when the set is
    /// already held.
    pub fn modifiers_changed(&mut self, modifiers: Modifiers) -> &Scene {
        match crate::event::modifiers_event(&mut self.modifiers, modifiers) {
            Some(event) => self.event(event),
            None => self.scene(),
        }
    }

    /// Resizes the window and paints a frame.
    pub fn resize(&mut self, size: (f32, f32)) {
        self.size = size;
        self.frame();
    }

    /// Lets `duration` of virtual time pass, running the frames that `Cx::request_redraw_after` asked for
    /// along the way: each runs at the moment it was due (so [`View::tick`] sees that time) and may ask
    /// for the next. Returns the latest scene.
    pub fn advance(&mut self, duration: Duration) -> &Scene {
        let target = self.clock + duration;
        // A guard against an app that asks to be redrawn immediately and forever.
        for _ in 0..100_000 {
            match self.wake_at {
                Some(at) if at <= target => {
                    self.clock = self.clock.max(at);
                    self.wake_at = None;
                    self.frame();
                }
                _ => break,
            }
        }
        self.clock = target;
        &self.scene
    }

    /// The host's current virtual time (what `View::tick` and `Cx::now` report).
    pub fn now(&self) -> Instant {
        self.clock
    }

    /// When the app asked to be redrawn next, if it did.
    pub fn next_wake(&self) -> Option<Instant> {
        self.wake_at
    }

    /// Paints a frame, as the shell does when the window asks for a redraw. Does nothing while the
    /// window is [hidden](TestHost::set_hidden).
    pub fn frame(&mut self) -> &Scene {
        if self.hidden {
            // As the shell does on a skipped frame.
            self.shaper.begin_frame();
            self.shaper.end_frame();
            return &self.scene;
        }
        self.shaper.begin_frame();
        let mut cx = Cx::new(
            &mut self.shaper,
            self.modifiers,
            self.size,
            self.scale,
            &self.platform,
            &mut self.wake_at,
        )
        .with_now(self.clock);
        self.scene = self.host.scene(&mut cx);
        self.shaper.end_frame();
        &self.scene
    }

    /// Draws the latest scene with `renderer`, using this host's fonts so text looks as it was measured.
    pub(crate) fn render(&mut self, renderer: &mut crate::renderer::Renderer) -> Vec<u8> {
        self.shaper.begin_frame();
        let pixels = renderer.render_to_image(&self.scene, &mut self.shaper);
        self.shaper.end_frame();
        pixels
    }

    /// Delivers `event`, then paints a frame (the shell redraws after every event too).
    pub fn event(&mut self, event: Event) -> &Scene {
        let samples = std::mem::take(&mut self.pointer);
        let current = samples.last().copied();
        let mut cx = Cx::new(
            &mut self.shaper,
            self.modifiers,
            self.size,
            self.scale,
            &self.platform,
            &mut self.wake_at,
        )
        .with_pointer(samples, current)
        .with_now(self.clock);
        self.host.event(event, &mut cx);
        self.exit |= cx.close;
        self.frame()
    }

    /// Moves the pointer to `pos`. Like a real window system, nothing is sent when it is already there.
    pub fn mouse_move(&mut self, pos: (f32, f32)) -> &Scene {
        if self.mouse == Some(pos) {
            return &self.scene;
        }
        self.mouse = Some(pos);
        self.event(Event::MouseMoved { pos })
    }

    pub fn mouse_down(&mut self, pos: (f32, f32)) {
        self.mouse_down_n(pos, 1);
    }

    /// Presses the primary button as the `click_count`-th click in a row (2 = double click).
    pub fn mouse_down_n(&mut self, pos: (f32, f32), click_count: u32) {
        self.mouse_move(pos);
        self.event(Event::MousePressed {
            button: MouseButton::Left,
            pos,
            click_count,
        });
    }

    pub fn mouse_up(&mut self, pos: (f32, f32)) {
        self.mouse_move(pos);
        self.event(Event::MouseReleased {
            button: MouseButton::Left,
            pos,
        });
    }

    /// Presses and releases the primary button at `pos`.
    pub fn click(&mut self, pos: (f32, f32)) {
        self.mouse_down(pos);
        self.mouse_up(pos);
    }

    /// Clicks the middle of the first text in the latest frame that reads `content`.
    pub fn click_text(&mut self, content: &str) {
        let pos = self.text_center(content);
        self.click(pos);
    }

    /// The middle of the first text in the latest frame that reads `content`.
    pub fn text_center(&mut self, content: &str) -> (f32, f32) {
        let Some(t) = self.scene.texts().find(|t| t.content == content) else {
            let all: Vec<&str> = self.scene.texts().map(|t| t.content.as_str()).collect();
            panic!("no text {content:?} on screen; there is {all:?}");
        };
        let (w, h) = self
            .shaper
            .measure(&t.content, &t.spans, t.font(), t.wrap_width);
        (t.origin.0 + w / 2., t.origin.1 + h / 2.)
    }

    pub fn scroll(&mut self, pos: (f32, f32), delta: ScrollDelta) -> &Scene {
        self.mouse_move(pos);
        self.event(Event::Scroll { delta, pos })
    }

    /// Delivers a pointer `event` as the platform would when a pen is in use: `samples` (oldest first,
    /// the last being the event's own reading) are what the app sees through `MouseEvent::pressure`,
    /// `pointer`, `tilt` and `Cx::pointer_samples`.
    pub fn pointer_event(&mut self, event: Event, samples: Vec<PointerSample>) -> &Scene {
        if let Event::MouseMoved { pos } = &event {
            self.mouse = Some(*pos);
        }
        self.pointer = samples;
        self.event(event)
    }

    /// A pen touching down at the position of `sample`.
    pub fn pen_down(&mut self, sample: PointerSample) {
        let pos = sample.pos;
        self.pointer_event(Event::MouseMoved { pos }, vec![sample.with_pressure(0.)]);
        self.pointer_event(
            Event::MousePressed {
                button: MouseButton::Left,
                pos,
                click_count: 1,
            },
            vec![sample],
        );
    }

    /// A pen moving (dragging when it is down) through `samples`; the event is at the last one.
    pub fn pen_move(&mut self, samples: Vec<PointerSample>) {
        let pos = samples.last().expect("at least one sample").pos;
        self.pointer_event(Event::MouseMoved { pos }, samples);
    }

    /// The pen lifting at `pos`.
    pub fn pen_up(&mut self, pos: (f32, f32)) {
        self.pointer_event(
            Event::MouseReleased {
                button: MouseButton::Left,
                pos,
            },
            vec![PointerSample::pen(pos, 0.)],
        );
    }

    /// Presses `key`; its [`physical`](Event::KeyDown::physical) key is [`PhysicalKey::Unidentified`]. Use
    /// [`key_with`](Self::key_with) to say which key it was.
    pub fn key(&mut self, key: Key, text: Option<&str>) -> &Scene {
        self.key_with(key, PhysicalKey::Unidentified, text)
    }

    /// Presses the key at `physical`, which types `key` under the layout being simulated, e.g.
    /// `Key::Char("ф".into())` on `PhysicalKey::Code(KeyCode::KeyA)`.
    pub fn key_with(&mut self, key: Key, physical: PhysicalKey, text: Option<&str>) -> &Scene {
        self.event(Event::KeyDown {
            key,
            physical,
            text: text.map(str::to_string),
            repeat: false,
        })
    }

    /// Releases `key` (the counterpart of [`key`](Self::key)).
    pub fn key_up(&mut self, key: Key) -> &Scene {
        self.key_up_with(key, PhysicalKey::Unidentified)
    }

    /// Releases the key at `physical` (the counterpart of [`key_with`](Self::key_with)).
    pub fn key_up_with(&mut self, key: Key, physical: PhysicalKey) -> &Scene {
        self.event(Event::KeyUp { key, physical })
    }

    pub fn ime(&mut self, ime: Ime) -> &Scene {
        self.event(Event::Ime(ime))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        element::{Element, div, text},
        scene::Color,
    };

    struct Counter {
        count: u32,
    }

    const IDLE: Color = Color::hex(0xdddddd);
    const HOT: Color = Color::hex(0xff8800);

    impl View for Counter {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div()
                .row()
                .gap(20.)
                .child(
                    div()
                        .w(100.)
                        .h(40.)
                        .bg(IDLE)
                        .hover_bg(HOT)
                        .on_click(|s: &mut Counter, _| s.count += 1)
                        .child(text("inc")),
                )
                .child(
                    div()
                        .w(100.)
                        .h(40.)
                        .bg(IDLE)
                        .on_click(|s: &mut Counter, _| s.count = 0)
                        .child(text("reset")),
                )
                .child(
                    div()
                        .w(100.)
                        .h(40.)
                        .bg(IDLE)
                        .child(text(format!("count {}", self.count))),
                )
        }
    }

    fn app() -> TestHost<Counter> {
        TestHost::new(Counter { count: 0 }, (500., 200.))
    }

    #[test]
    fn clicking_runs_the_handler_and_the_next_frame_shows_the_new_state() {
        let mut host = app();
        host.click_text("inc");
        host.click_text("inc");
        assert_eq!(host.state().count, 2);
        assert!(host.scene().texts().any(|t| t.content == "count 2"));
        host.click_text("reset");
        assert_eq!(host.state().count, 0);
    }

    #[test]
    fn a_click_needs_press_and_release_on_the_same_element() {
        let mut host = app();
        let inc = host.text_center("inc");
        let reset = host.text_center("reset");
        host.mouse_down(inc);
        host.mouse_up(reset);
        assert_eq!(host.state().count, 0, "dragged off the button: not a click");
        host.mouse_down(inc);
        host.mouse_up(inc);
        assert_eq!(host.state().count, 1);
    }

    struct Links {
        clicked: Vec<u64>,
        card_clicks: u32,
        narrow: bool,
    }

    fn link_spans() -> Vec<crate::Span> {
        use crate::Span;
        vec![
            Span::new("가나다 plain "),
            Span::new("link").underline().id(7),
            Span::new(" and 한글 "),
            Span::new("second link goes on and on").id(8),
        ]
    }

    impl View for Links {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let rich = crate::rich_text(link_spans())
                .text_size(16.)
                .on_span_click(|s: &mut Links, _, id| s.clicked.push(id));
            div().child(
                div()
                    .w(if self.narrow { 90. } else { 300. })
                    .on_click(|s: &mut Links, _| s.card_clicks += 1)
                    .child(if self.narrow { rich.wrap_text() } else { rich }),
            )
        }
    }

    /// The middle of the `n`th run of span `span` of [`link_spans`], as laid out at `wrap`.
    fn span_center(span: usize, n: usize, wrap: Option<f32>) -> (f32, f32) {
        let runs: Vec<_> = Shaper::new()
            .span_runs(&link_spans(), 16., wrap)
            .into_iter()
            .filter(|r| r.span == span)
            .collect();
        let r = runs[n].rect;
        (r.x + r.w / 2., r.y + r.h / 2.)
    }

    fn links(narrow: bool) -> TestHost<Links> {
        let state = Links {
            clicked: Vec::new(),
            card_clicks: 0,
            narrow,
        };
        TestHost::new(state, (400., 300.))
    }

    #[test]
    fn clicking_a_span_reports_its_id_and_not_the_card_around_it() {
        let mut host = links(false);
        host.click(span_center(1, 0, None));
        host.click(span_center(3, 0, None));
        assert_eq!(host.state().clicked, [7, 8]);
        assert_eq!(host.state().card_clicks, 0);
        host.click(span_center(0, 0, None));
        host.click(span_center(2, 0, None));
        assert_eq!(
            host.state().clicked,
            [7, 8],
            "spans without an id are not links"
        );
        assert_eq!(
            host.state().card_clicks,
            2,
            "their clicks go on to the card"
        );
    }

    #[test]
    fn a_span_click_needs_press_and_release_on_the_same_span() {
        let mut host = links(false);
        host.mouse_down(span_center(1, 0, None));
        host.mouse_up(span_center(3, 0, None));
        assert!(host.state().clicked.is_empty());
        assert_eq!(
            host.state().card_clicks,
            0,
            "a drag between spans clicks nothing"
        );
    }

    /// Rich text with links and no handler around it that would make the pointer a hand by itself.
    struct Bare;

    impl View for Bare {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div().child(
                crate::rich_text(link_spans())
                    .text_size(16.)
                    .on_span_click(|_: &mut Bare, _, _| {}),
            )
        }
    }

    #[test]
    fn the_pointer_is_a_hand_over_a_link_only() {
        let mut host = TestHost::new(Bare, (400., 300.));
        host.mouse_move(span_center(0, 0, None));
        assert_eq!(host.cursor(), Cursor::Default);
        host.mouse_move(span_center(1, 0, None));
        assert_eq!(host.cursor(), Cursor::Pointer);
        host.mouse_move(span_center(2, 0, None));
        assert_eq!(host.cursor(), Cursor::Default, "and back to normal past it");
    }

    /// A link whose span chooses its own cursor.
    struct Hand;

    impl View for Hand {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div().child(
                crate::rich_text([
                    crate::Span::new("plain "),
                    crate::Span::new("link").id(1).cursor(Cursor::Grab),
                ])
                .text_size(16.)
                .on_span_click(|_: &mut Hand, _, _| {}),
            )
        }
    }

    #[test]
    fn a_span_can_pick_its_own_cursor() {
        let mut host = TestHost::new(Hand, (400., 300.));
        let runs = Shaper::new().span_runs(
            &[crate::Span::new("plain "), crate::Span::new("link")],
            16.,
            None,
        );
        let r = runs[1].rect;
        host.mouse_move((r.x + r.w / 2., r.y + r.h / 2.));
        assert_eq!(host.cursor(), Cursor::Grab);
    }

    #[test]
    fn a_link_that_wraps_can_be_clicked_on_either_line() {
        let mut host = links(true);
        let second = Shaper::new()
            .span_runs(&link_spans(), 16., Some(90.))
            .iter()
            .filter(|r| r.span == 3)
            .count();
        assert!(second > 1, "the long link wraps at 90px");
        host.click(span_center(3, 0, Some(90.)));
        host.click(span_center(3, second - 1, Some(90.)));
        assert_eq!(host.state().clicked, [8, 8]);
    }

    struct KoreanLink {
        clicked: Vec<u64>,
    }

    fn korean_link_spans() -> Vec<crate::Span> {
        vec![
            crate::Span::new("저장하지 않은 내용은 "),
            crate::Span::new("자세히알아보기").id(9),
        ]
    }

    impl View for KoreanLink {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let rich = crate::rich_text(korean_link_spans())
                .text_size(16.)
                .wrap_text()
                .on_span_click(|s: &mut KoreanLink, _, id| s.clicked.push(id));
            div().child(div().w(170.).child(rich))
        }
    }

    #[test]
    fn a_korean_link_that_moved_down_whole_is_clicked_where_it_is_drawn() {
        let mut host = TestHost::new(
            KoreanLink {
                clicked: Vec::new(),
            },
            (400., 300.),
        );
        let runs = Shaper::new().span_runs(&korean_link_spans(), 16., Some(170.5));
        let link: Vec<_> = runs.iter().filter(|r| r.span == 1).collect();
        assert_eq!(link.len(), 1, "not broken in two: {runs:?}");
        assert_eq!(link[0].rect.x, 0.);
        host.click((2., link[0].rect.y + link[0].rect.h / 2.));
        assert_eq!(host.state().clicked, [9]);
    }

    /// Two separate runs with the same id, an empty run, and a plain gap between: `[a][gap][]b`.
    struct SameId {
        clicked: Vec<u64>,
        turned: bool,
    }

    fn same_id_spans() -> Vec<crate::Span> {
        use crate::Span;
        vec![
            Span::new("AB").id(5),
            Span::new(" a long gap between "),
            Span::new(""),
            Span::new("CD").id(5),
        ]
    }

    impl View for SameId {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let rich = crate::rich_text(same_id_spans())
                .text_size(16.)
                .on_span_click(|s: &mut SameId, _, id| s.clicked.push(id));
            div().child(
                div()
                    .w(300.)
                    .child(if self.turned { rich.rotate(180.) } else { rich }),
            )
        }
    }

    fn same_id(turned: bool) -> TestHost<SameId> {
        let state = SameId {
            clicked: Vec::new(),
            turned,
        };
        TestHost::new(state, (400., 300.))
    }

    #[test]
    fn a_press_and_release_on_two_spans_that_share_an_id_is_not_a_click() {
        let mut host = same_id(false);
        let runs = Shaper::new().span_runs(&same_id_spans(), 16., None);
        assert_eq!(
            runs.iter().map(|r| r.span).collect::<Vec<_>>(),
            [0, 1, 3],
            "the empty span has no run, and the others keep their indices"
        );
        let (a, b) = (runs[0].rect, runs[2].rect);
        host.mouse_down((a.x + 1., 10.));
        host.mouse_up((b.x + 1., 10.));
        assert!(host.state().clicked.is_empty());
        host.click((b.x + 1., 10.));
        assert_eq!(host.state().clicked, [5]);
    }

    #[test]
    fn link_hit_areas_are_where_the_text_is_drawn() {
        // Expectations that do not come from `span_runs`: the first link starts at the element's
        // left edge, and nothing past the end of the text is a link.
        let mut host = same_id(false);
        host.click((1., 10.));
        assert_eq!(
            host.state().clicked,
            [5],
            "the first letter of the first link"
        );
        host.click((250., 10.));
        host.click((290., 10.));
        assert_eq!(host.state().clicked, [5], "blank space after the text");
        host.click((1., 40.));
        assert_eq!(host.state().clicked, [5], "below the line");
    }

    #[test]
    fn a_turned_link_is_clicked_where_it_is_drawn() {
        let mut host = same_id(true);
        let runs = Shaper::new().span_runs(&same_id_spans(), 16., None);
        let (b, line_h) = (runs[2].rect, Shaper::line_height(16.));
        // Turned half a revolution about the middle of the element (300 wide, one line tall), the
        // far end of the text is at the left edge and the text is upside down.
        let turned = (300. - (b.x + b.w / 2.), line_h - line_h / 2.);
        host.click(turned);
        assert_eq!(host.state().clicked, [5]);
        host.click((b.x + b.w / 2., line_h / 2.));
        assert_eq!(host.state().clicked, [5], "the unturned place is empty now");
    }

    struct ChangingButton {
        changed: bool,
        resize: bool,
        clicks: usize,
    }

    impl View for ChangingButton {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let id = if self.resize || !self.changed {
                "first"
            } else {
                "second"
            };
            div().child(
                div()
                    .id(id)
                    .w(if self.resize && self.changed {
                        120.
                    } else {
                        100.
                    })
                    .h(40.)
                    .on_mouse_down(|s: &mut Self, _, _| s.changed = true)
                    .on_click(|s: &mut Self, _| s.clicks += 1),
            )
        }
    }

    #[test]
    fn a_replacement_button_does_not_receive_the_original_buttons_click() {
        let mut host = TestHost::new(
            ChangingButton {
                changed: false,
                resize: false,
                clicks: 0,
            },
            (200., 100.),
        );
        host.click((10., 10.));
        assert_eq!(host.state().clicks, 0);
    }

    #[test]
    fn a_button_still_receives_a_click_when_its_size_changes() {
        let mut host = TestHost::new(
            ChangingButton {
                changed: false,
                resize: true,
                clicks: 0,
            },
            (200., 100.),
        );
        host.click((10., 10.));
        assert_eq!(host.state().clicks, 1);
    }

    #[test]
    fn clicking_where_nothing_listens_does_nothing() {
        let mut host = app();
        host.click((450., 150.));
        host.click_text("count 0");
        assert_eq!(host.state().count, 0);
    }

    #[test]
    fn hovering_changes_the_cursor_and_the_painted_color() {
        let mut host = app();
        let inc = host.text_center("inc");
        let scene = host.mouse_move(inc);
        assert_eq!(scene.quads().next().unwrap().background, HOT);
        assert_eq!(host.cursor(), Cursor::Pointer);
        host.mouse_move((450., 150.));
        assert_eq!(host.cursor(), Cursor::Default);
        assert_eq!(host.scene().quads().next().unwrap().background, IDLE);
    }

    struct Rows;

    impl View for Rows {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let mut list = div().id("rows").h(90.).overflow_y_scroll();
            for i in 0..20 {
                list = list.child(div().h(30.).child(text(format!("row {i}"))));
            }
            div().child(list)
        }
    }

    fn y_of(host: &TestHost<Rows>, content: &str) -> f32 {
        host.scene()
            .texts()
            .find(|t| t.content == content)
            .unwrap()
            .origin
            .1
    }

    #[test]
    fn the_wheel_scrolls_a_list_and_stops_at_both_ends() {
        let mut host = TestHost::new(Rows, (300., 300.));
        assert_eq!(y_of(&host, "row 1"), 30.);

        host.scroll((10., 10.), ScrollDelta::Pixels(0., -50.));
        assert_eq!(y_of(&host, "row 1"), -20., "content moved up by 50");

        host.scroll((10., 10.), ScrollDelta::Lines(0., -1.));
        assert_eq!(
            y_of(&host, "row 1"),
            -60.,
            "one wheel notch is 40 logical pixels"
        );

        host.scroll((10., 10.), ScrollDelta::Pixels(0., -100_000.));
        assert_eq!(
            y_of(&host, "row 19"),
            60.,
            "at the end the last row sits at the bottom of the 90px viewport"
        );

        host.scroll((10., 10.), ScrollDelta::Pixels(0., 100_000.));
        assert_eq!(y_of(&host, "row 0"), 0., "back at the start");
    }

    struct ScrollObserver {
        observed_offset: f32,
    }

    impl View for ScrollObserver {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let mut list = div().id("observed-list").h(90.).overflow_y_scroll();
            for _ in 0..20 {
                list = list.child(div().h(30.));
            }
            div().child(list)
        }

        fn event(&mut self, event: &Event, cx: &mut Cx) {
            if matches!(event, Event::Scroll { .. }) {
                self.observed_offset = cx.scroll_offset("observed-list").1;
            }
        }
    }

    #[test]
    fn an_app_hook_sees_the_scroll_offset_after_element_routing() {
        let mut host = TestHost::new(
            ScrollObserver {
                observed_offset: 0.,
            },
            (300., 300.),
        );
        host.scroll((10., 10.), ScrollDelta::Pixels(0., -50.));
        assert_eq!(host.state().observed_offset, 50.);
    }

    #[test]
    fn horizontal_wheel_movement_does_not_move_a_vertical_list() {
        let mut host = TestHost::new(Rows, (300., 300.));
        host.scroll((10., 10.), ScrollDelta::Pixels(-80., 0.));
        assert_eq!(y_of(&host, "row 0"), 0.);
        host.scroll((10., 10.), ScrollDelta::Pixels(-80., -30.));
        assert_eq!(y_of(&host, "row 0"), -30., "only the vertical part counts");
    }

    #[test]
    fn scrolling_outside_the_list_does_nothing() {
        let mut host = TestHost::new(Rows, (300., 300.));
        host.scroll((10., 200.), ScrollDelta::Pixels(0., -50.));
        assert_eq!(y_of(&host, "row 0"), 0.);
    }

    struct Big {
        selected: Option<usize>,
    }

    impl View for Big {
        fn view(&self, cx: &mut Cx) -> Element<Self> {
            let list = crate::list::uniform_list(cx, "big", 100_000, 20., |i| {
                div()
                    .on_click(move |s: &mut Big, _| s.selected = Some(i))
                    .child(text(format!("item {i}")))
            });
            div().child(list.h(100.))
        }
    }

    fn texts(host: &TestHost<Big>) -> Vec<String> {
        host.scene().texts().map(|t| t.content.clone()).collect()
    }

    #[test]
    fn a_huge_list_builds_only_the_rows_on_screen() {
        let mut host = TestHost::new(Big { selected: None }, (300., 300.));
        host.frame(); // the second frame knows the real viewport (100px), the first used the window's height
        let shown = texts(&host);
        assert!(
            shown.len() <= 100 / 20 + 2 * 2 + 1,
            "5 visible rows plus a little overscan, got {}",
            shown.len()
        );
        assert_eq!(shown[0], "item 0");

        host.scroll((10., 10.), ScrollDelta::Pixels(0., -10_000.));
        let shown = texts(&host);
        assert!(
            shown.len() <= 10,
            "still only a handful of rows, got {}",
            shown.len()
        );
        let row500 = host
            .scene()
            .texts()
            .find(|t| t.content == "item 500")
            .expect("row 500 is on screen");
        assert_eq!(
            row500.origin.1, 0.,
            "500 rows of 20px scrolled off: row 500 is at the top"
        );

        host.click_text("item 502");
        assert_eq!(
            host.state().selected,
            Some(502),
            "clicks reach the right row"
        );
    }

    #[test]
    fn scrolling_to_the_very_end_shows_the_last_rows() {
        let mut host = TestHost::new(Big { selected: None }, (300., 300.));
        host.frame();
        host.scroll((10., 10.), ScrollDelta::Pixels(0., -100_000_000.));
        let shown = texts(&host);
        assert!(shown.contains(&"item 99999".to_string()), "{shown:?}");
        assert!(shown.len() <= 10);
        let last = host
            .scene()
            .texts()
            .find(|t| t.content == "item 99999")
            .unwrap();
        assert_eq!(
            last.origin.1, 80.,
            "the last 20px row ends at the bottom of the 100px viewport"
        );
    }

    #[derive(Default)]
    struct Pad {
        log: Vec<String>,
    }

    impl View for Pad {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let pad = div()
                .id("pad")
                .w(100.)
                .h(100.)
                .bg(Color::hex(0xdddddd))
                .on_mouse_down(|s: &mut Pad, _, e| {
                    s.log
                        .push(format!("down {:?} n={}", e.local, e.click_count))
                })
                .on_drag(|s: &mut Pad, _, e| s.log.push(format!("drag {:?}", e.local)))
                .on_mouse_up(|s: &mut Pad, _, e| s.log.push(format!("up {:?}", e.local)));
            let plain = div()
                .w(100.)
                .h(100.)
                .on_mouse_down(|s: &mut Pad, _, _| s.log.push("plain down".into()));
            div()
                .row()
                .gap(20.)
                .child(div().w(20.).h(20.))
                .child(pad)
                .child(plain)
        }
    }

    #[test]
    fn a_press_is_captured_by_its_element_until_release_with_local_coordinates() {
        let mut host = TestHost::new(Pad::default(), (400., 200.));
        // The pad starts at x = 20 + 20 = 40.
        host.mouse_down_n((50., 30.), 2);
        host.mouse_move((90., 40.));
        host.mouse_move((300., 150.));
        host.mouse_up((300., 150.));
        host.mouse_move((60., 60.));
        assert_eq!(
            host.state().log,
            [
                "down (10.0, 30.0) n=2",
                "drag (50.0, 40.0)",
                "drag (260.0, 150.0)",
                "up (260.0, 150.0)"
            ],
            "moves outside the pad still reach it while pressed; nothing after the release"
        );
    }

    #[test]
    fn an_element_with_only_a_press_handler_does_not_capture() {
        let mut host = TestHost::new(Pad::default(), (400., 200.));
        host.mouse_down((200., 50.));
        host.mouse_move((50., 50.));
        host.mouse_up((50., 50.));
        assert_eq!(
            host.state().log,
            ["plain down"],
            "no drag or release events for it"
        );
    }

    /// Keys go to the app's `event` hook; it can use the clipboard and ask for regions to be revealed.
    #[derive(Default)]
    struct Keys {
        typed: String,
        pasted: Option<String>,
    }

    impl View for Keys {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let mut list = div().id("rows").h(90.).overflow_y_scroll();
            for i in 0..20 {
                list = list.child(div().h(30.).child(text(format!("row {i}"))));
            }
            div().child(list)
        }

        fn event(&mut self, event: &Event, cx: &mut Cx) {
            match event {
                Event::KeyDown {
                    key: Key::Char(c), ..
                } if c == "c" && cx.modifiers.command() => {
                    cx.set_clipboard_text(&format!("copied:{}", self.typed));
                }
                Event::KeyDown {
                    key: Key::Char(c), ..
                } if c == "v" && cx.modifiers.command() => self.pasted = cx.clipboard_text(),
                Event::KeyDown {
                    key: Key::Char(c),
                    text: Some(t),
                    ..
                } if c == "j" => {
                    self.typed.push_str(t);
                    cx.scroll_to_reveal("rows", Rect::new(0., 15. * 30., 10., 30.));
                }
                Event::KeyDown {
                    key: Key::Char(c), ..
                } if c == "k" => cx.scroll_to_reveal("rows", Rect::new(0., 0., 10., 30.)),
                _ => {}
            }
        }
    }

    #[test]
    fn the_app_hook_gets_keys_and_can_use_the_clipboard() {
        let mut host = TestHost::new(Keys::default(), (300., 300.));
        host.key(Key::Char("j".into()), Some("j"));
        host.set_modifiers(Modifiers {
            logo: true,
            ctrl: true,
            ..Default::default()
        });
        host.key(Key::Char("c".into()), Some("c"));
        assert_eq!(host.clipboard().as_deref(), Some("copied:j"));
        host.set_clipboard("from elsewhere");
        host.key(Key::Char("v".into()), Some("v"));
        assert_eq!(host.state().pasted.as_deref(), Some("from elsewhere"));
    }

    #[test]
    fn scroll_to_reveal_moves_the_least_needed() {
        let mut host = TestHost::new(Keys::default(), (300., 300.));
        host.key(Key::Char("j".into()), Some("j"));
        assert_eq!(
            host.scroll_offset("rows").1,
            15. * 30. + 30. - 90.,
            "row 15 is brought to the bottom edge"
        );
        host.key(Key::Char("j".into()), Some("j"));
        assert_eq!(
            host.scroll_offset("rows").1,
            15. * 30. + 30. - 90.,
            "already visible: no movement"
        );
        host.key(Key::Char("k".into()), Some("k"));
        assert_eq!(
            host.scroll_offset("rows").1,
            0.,
            "row 0 is brought back to the top"
        );
    }

    /// A log that pins itself to the bottom: "a" appends a line, "j" scrolls the log up a little.
    struct Log {
        lines: usize,
        stick: bool,
    }

    impl View for Log {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div().child(
                div()
                    .id("log")
                    .h(100.)
                    .overflow_y_scroll()
                    .children((0..self.lines).map(|_| div().h(20.))),
            )
        }

        fn event(&mut self, event: &Event, cx: &mut Cx) {
            if matches!(event, Event::KeyDown { key: Key::Char(c), .. } if c == "a") {
                let at_end = cx.is_scrolled_to_end("log");
                self.lines += 1;
                if self.stick && at_end {
                    cx.scroll_to_end("log");
                }
            }
        }
    }

    #[test]
    fn a_log_can_follow_its_end_until_the_reader_scrolls_away() {
        let mut host = TestHost::new(
            Log {
                lines: 3,
                stick: true,
            },
            (200., 300.),
        );
        let add = |host: &mut TestHost<Log>| {
            host.key(Key::Char("a".into()), Some("a"));
        };
        assert_eq!(host.scroll_offset("log").1, 0., "nothing to scroll yet");
        for _ in 0..4 {
            add(&mut host);
        }
        // 7 lines of 20px in a 100px log: 40px of overflow, and the newest line is in view.
        assert_eq!(host.scroll_offset("log").1, 40.);
        add(&mut host);
        assert_eq!(host.scroll_offset("log").1, 60., "follows each new line");

        host.scroll((10., 10.), ScrollDelta::Pixels(0., 30.));
        let away = host.scroll_offset("log").1;
        assert!(away < 60., "the reader scrolled up to {away}");
        add(&mut host);
        assert_eq!(host.scroll_offset("log").1, away, "not yanked back down");

        host.scroll((10., 10.), ScrollDelta::Pixels(0., -500.));
        add(&mut host);
        assert_eq!(
            host.scroll_offset("log").1,
            100.,
            "scrolled to the end again: follows again"
        );
    }

    #[test]
    fn without_scroll_to_end_a_log_stays_where_it_was() {
        let mut host = TestHost::new(
            Log {
                lines: 3,
                stick: false,
            },
            (200., 300.),
        );
        for _ in 0..6 {
            host.key(Key::Char("a".into()), Some("a"));
        }
        assert_eq!(host.scroll_offset("log").1, 0.);
    }

    /// A log fed from `tick`, as a timer-driven app does: one line per frame while `pending` lasts.
    struct TickLog {
        lines: usize,
        pending: usize,
    }

    impl View for TickLog {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div().child(
                div()
                    .id("log")
                    .h(100.)
                    .overflow_y_scroll()
                    .children((0..self.lines).map(|_| div().h(20.))),
            )
        }

        fn tick(&mut self, _: Instant, cx: &mut Cx) {
            if self.pending > 0 {
                let at_end = cx.is_scrolled_to_end("log");
                self.lines += 1;
                self.pending -= 1;
                if at_end {
                    cx.scroll_to_end("log");
                }
            }
        }
    }

    #[test]
    fn a_log_fed_from_tick_follows_its_end_without_any_input_event() {
        let mut host = TestHost::new(
            TickLog {
                lines: 0,
                pending: 8,
            },
            (200., 300.),
        );
        for _ in 0..7 {
            host.frame();
        }
        // 8 lines of 20px in a 100px log: 60px of overflow, the newest line in view.
        assert_eq!(host.state().lines, 8);
        assert_eq!(host.scroll_offset("log").1, 60.);
        host.scroll((10., 10.), ScrollDelta::Pixels(0., 30.));
        let away = host.scroll_offset("log").1;
        host.state_mut().pending = 2;
        host.frame();
        host.frame();
        assert_eq!(
            host.scroll_offset("log").1,
            away,
            "a reader who scrolled up is left alone"
        );
    }

    /// A log that is longer than its window from the very first frame and asks for its end there.
    struct Opening {
        lines: usize,
        reveal: bool,
        both: bool,
    }

    impl View for Opening {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div().child(
                div()
                    .id("log")
                    .h(100.)
                    .overflow_y_scroll()
                    .children((0..self.lines).map(|_| div().h(20.))),
            )
        }

        fn tick(&mut self, _: Instant, cx: &mut Cx) {
            if self.both {
                cx.scroll_to_end("log");
                cx.scroll_to_reveal("log", crate::scene::Rect::new(0., 100., 10., 20.));
            } else if self.reveal {
                cx.scroll_to_reveal("log", crate::scene::Rect::new(0., 400., 10., 20.));
            } else {
                cx.scroll_to_end("log");
            }
        }
    }

    #[test]
    fn a_log_that_asks_for_its_end_on_the_first_frame_starts_there() {
        let mut host = TestHost::new(
            Opening {
                lines: 30,
                reveal: false,
                both: false,
            },
            (200., 300.),
        );
        // 30 lines of 20px in a 100px log.
        assert_eq!(host.scroll_offset("log").1, 500.);
        host.frame();
        assert_eq!(host.scroll_offset("log").1, 500., "and stays");
    }

    #[test]
    fn asking_for_the_end_and_a_reveal_together_ends_at_the_end() {
        let host = TestHost::new(
            Opening {
                lines: 30,
                reveal: false,
                both: true,
            },
            (200., 300.),
        );
        assert_eq!(
            host.scroll_offset("log").1,
            500.,
            "not the reveal's top alignment"
        );
    }

    #[test]
    fn a_reveal_asked_for_a_container_that_is_new_this_frame_is_not_lost() {
        let mut host = TestHost::new(
            Opening {
                lines: 30,
                reveal: true,
                both: false,
            },
            (200., 300.),
        );
        // The row at 400..420 ends 320px below the top of a 100px view; the request came before the
        // container had ever been laid out.
        assert_eq!(host.scroll_offset("log").1, 320.);
        host.state_mut().reveal = false;
        host.frame();
        assert_eq!(host.scroll_offset("log").1, 500.);
    }

    struct Slider {
        events: Vec<(&'static str, crate::element::MouseEvent)>,
    }

    impl View for Slider {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            // A 200x20 scrub bar under a 100px spacer, inside a scroll container that is shorter than its content.
            let bar = div()
                .id("bar")
                .w(200.)
                .h(20.)
                .bg(IDLE)
                .on_mouse_down(|s: &mut Slider, _, e| s.events.push(("down", e)))
                .on_drag(|s: &mut Slider, _, e| s.events.push(("drag", e)))
                .on_mouse_up(|s: &mut Slider, _, e| s.events.push(("up", e)));
            div().child(
                div()
                    .id("list")
                    .h(150.)
                    .overflow_y_scroll()
                    .child(div().h(100.))
                    .child(bar)
                    .child(div().h(300.)),
            )
        }
    }

    #[test]
    fn mouse_events_carry_the_size_of_the_element_for_fractions_also_while_dragging_and_scrolled() {
        let mut host = TestHost::new(Slider { events: Vec::new() }, (400., 300.));
        // The bar is at y 100..120. Press 50px across it.
        host.mouse_down((50., 110.));
        let (kind, down) = host.state().events[0];
        assert_eq!(kind, "down");
        assert_eq!((down.size, down.local), ((200., 20.), (50., 10.)));
        assert_eq!(
            down.local.0 / down.size.0,
            0.25,
            "a quarter of the way across"
        );

        // Drag far outside the bar (to the right and below it): still the bar's size, local runs past it.
        host.mouse_move((390., 290.));
        let (kind, drag) = *host.state().events.last().unwrap();
        assert_eq!(kind, "drag");
        assert_eq!(
            drag.size,
            (200., 20.),
            "the captured element's size, not what is under the pointer"
        );
        assert_eq!(drag.local, (390., 190.));
        host.mouse_up((10., 5.));
        let (kind, up) = *host.state().events.last().unwrap();
        assert_eq!((kind, up.size, up.local), ("up", (200., 20.), (10., -95.)));

        // Scroll the list by 40: the bar is at y 60..80 now, and `local` is measured from where it is.
        host.scroll((10., 10.), ScrollDelta::Pixels(0., -40.));
        host.mouse_down((100., 70.));
        let (_, down) = *host.state().events.last().unwrap();
        assert_eq!(
            (down.size, down.local),
            ((200., 20.), (100., 10.)),
            "scrolling included"
        );
    }

    struct Tooltips {
        clicks: usize,
    }

    impl View for Tooltips {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div().child(
                div().w(80.).h(30.).overflow_hidden().child(
                    div()
                        .w(40.)
                        .h(30.)
                        .tooltip("Grid")
                        .on_click(|s: &mut Self, _| s.clicks += 1)
                        .child(text("icon")),
                ),
            )
        }
    }

    #[test]
    fn a_tooltip_follows_hover_without_changing_layout_or_intercepting_clicks() {
        let mut host = TestHost::new(Tooltips { clicks: 0 }, (120., 100.));
        host.mouse_move((100., 80.));
        assert!(!host.scene().texts().any(|t| t.content == "Grid"));
        host.mouse_move((10., 10.));
        let tip = host.scene().texts().find(|t| t.content == "Grid").unwrap();
        assert!(tip.origin.1 >= 30.);
        assert!(tip.clip.is_none());
        host.click((10., 10.));
        assert_eq!(host.state().clicks, 1);
        host.mouse_move((100., 80.));
        assert!(!host.scene().texts().any(|t| t.content == "Grid"));
    }

    struct Divider;

    impl View for Divider {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let glow = Color::hex(0xff8800);
            div().child(div().w(300.).h(2.).bg(Color::hex(0x444444)).hover(|h| {
                h.bg_layers([crate::scene::Gradient::linear(90.)
                    .stop(Color::TRANSPARENT)
                    .stop(glow)
                    .stop(Color::TRANSPARENT)])
                    .shadows([crate::scene::Shadow::new(0., 0., 10., 0., glow)])
            }))
        }
    }

    #[test]
    fn hover_style_appears_when_the_pointer_enters_and_goes_when_it_leaves() {
        let mut host = TestHost::new(Divider, (400., 100.));
        let quad = |host: &TestHost<Divider>| *host.scene().quads().next().unwrap();
        host.mouse_move((350., 50.)); // the host starts with the pointer at (0, 0), which is over the divider
        assert!(quad(&host).gradients.is_empty() && quad(&host).shadows.is_empty());
        host.mouse_move((100., 1.));
        assert_eq!(
            (quad(&host).gradients.len(), quad(&host).shadows.len()),
            (1, 1),
            "entered"
        );
        host.mouse_move((350., 50.));
        assert!(
            quad(&host).gradients.is_empty() && quad(&host).shadows.is_empty(),
            "left"
        );
    }

    struct Cursors;

    impl View for Cursors {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            div()
                .row()
                .child(div().w(50.).h(50.).cursor(Cursor::ResizeHorizontal))
                .child(div().w(50.).h(50.).cursor(Cursor::ResizeVertical))
                .child(div().w(50.).h(50.).cursor(Cursor::Grab))
                .child(div().w(50.).h(50.).cursor(Cursor::Grabbing))
                .child(div().w(50.).h(50.).cursor(Cursor::NotAllowed))
        }
    }

    #[test]
    fn the_new_cursors_are_reported_over_their_elements_and_map_to_window_cursors() {
        let mut host = TestHost::new(Cursors, (400., 100.));
        for (x, cursor) in [
            (25., Cursor::ResizeHorizontal),
            (75., Cursor::ResizeVertical),
            (125., Cursor::Grab),
            (175., Cursor::Grabbing),
            (225., Cursor::NotAllowed),
            (350., Cursor::Default),
        ] {
            host.mouse_move((x, 25.));
            assert_eq!(host.cursor(), cursor);
        }
        use crate::view::cursor_icon;
        use winit::window::CursorIcon;
        assert_eq!(cursor_icon(Cursor::ResizeHorizontal), CursorIcon::ColResize);
        assert_eq!(cursor_icon(Cursor::ResizeVertical), CursorIcon::RowResize);
        assert_eq!(cursor_icon(Cursor::Grab), CursorIcon::Grab);
        assert_eq!(cursor_icon(Cursor::Grabbing), CursorIcon::Grabbing);
        assert_eq!(cursor_icon(Cursor::NotAllowed), CursorIcon::NotAllowed);
    }

    /// Four 100x100 cells in a row: hidden, hidden with a plain child, hidden with a pointer child, plain.
    struct Hidden;

    impl View for Hidden {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let hidden = || div().w(100.).h(100.).cursor(Cursor::None);
            div()
                .row()
                .child(hidden())
                .child(hidden().child(div().w(50.).h(50.)))
                .child(hidden().child(div().w(50.).h(50.).cursor(Cursor::Pointer)))
                .child(div().w(100.).h(100.))
                .child(div().overlay().left(0.).top(150.).w(100.).h(40.).bg(HOT))
                .child(
                    div()
                        .id("drag")
                        .overlay()
                        .left(100.)
                        .top(150.)
                        .w(100.)
                        .h(40.)
                        .cursor(Cursor::None)
                        .on_mouse_down(|_: &mut Hidden, _, _| {})
                        .on_drag(|_: &mut Hidden, _, _| {}),
                )
        }
    }

    #[test]
    fn the_pointer_is_hidden_only_while_it_is_over_a_cursor_none_element() {
        let mut host = TestHost::new(Hidden, (400., 200.));
        assert!(host.cursor_visible());
        host.mouse_move((50., 50.));
        assert_eq!(host.cursor(), Cursor::None);
        assert!(!host.cursor_visible());
        host.mouse_move((60., 70.));
        assert!(
            !host.cursor_visible(),
            "moving inside it again changes nothing"
        );
        host.mouse_move((350., 50.));
        assert!(host.cursor_visible(), "back past its edge");
        host.mouse_move((50., 50.));
        host.mouse_move((50., 120.));
        assert!(host.cursor_visible(), "below it, over nothing");
    }

    #[test]
    fn a_child_without_a_cursor_inherits_none_and_one_with_a_cursor_wins() {
        let mut host = TestHost::new(Hidden, (400., 200.));
        host.mouse_move((125., 25.));
        assert!(!host.cursor_visible(), "plain child of a hidden parent");
        host.mouse_move((225., 25.));
        assert_eq!(host.cursor(), Cursor::Pointer);
        assert!(host.cursor_visible());
        host.mouse_move((275., 75.));
        assert!(!host.cursor_visible(), "the parent's part of that cell");
    }

    #[test]
    fn an_overlay_over_a_hidden_element_shows_the_pointer_again() {
        let mut host = TestHost::new(Hidden, (400., 200.));
        host.mouse_move((50., 170.));
        assert!(
            host.cursor_visible(),
            "an overlay with no cursor of its own"
        );
        host.mouse_move((150., 170.));
        assert!(!host.cursor_visible(), "an overlay that hides it");
    }

    #[test]
    fn a_drag_follows_the_pointer_position_for_the_cursor_not_the_captured_element() {
        let mut host = TestHost::new(Hidden, (400., 200.));
        host.mouse_down((150., 170.));
        assert!(!host.cursor_visible());
        host.mouse_move((350., 50.));
        assert!(host.cursor_visible(), "dragged out over a plain cell");
        host.mouse_move((150., 170.));
        assert!(!host.cursor_visible(), "and back onto the element");
        host.mouse_up((150., 170.));
        assert!(!host.cursor_visible());
    }

    #[test]
    fn losing_focus_shows_the_pointer_again() {
        let mut host = TestHost::new(Hidden, (400., 200.));
        host.mouse_move((50., 50.));
        assert!(!host.cursor_visible());
        host.event(Event::FocusChanged(false));
        assert!(host.cursor_visible());
        host.event(Event::FocusChanged(true));
        host.mouse_move((60., 60.));
        assert!(!host.cursor_visible(), "hidden again by the next move");
    }

    /// A 100x100 cell that hides the pointer while `canvas` is true, with a popup that can open over it.
    struct Switch {
        canvas: bool,
        popup: bool,
        shift: f32,
    }

    impl View for Switch {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            let mut root = div().w(200.).h(200.);
            if self.canvas {
                root = root.child(div().w(100.).h(100.).left(self.shift).cursor(Cursor::None));
            }
            if self.popup {
                root = root.child(div().overlay().left(0.).top(0.).w(100.).h(100.));
            }
            root
        }
    }

    fn switch() -> TestHost<Switch> {
        let mut host = TestHost::new(
            Switch {
                canvas: true,
                popup: false,
                shift: 0.,
            },
            (200., 200.),
        );
        host.mouse_move((50., 50.));
        assert!(!host.cursor_visible());
        host
    }

    #[test]
    fn the_pointer_comes_back_when_the_hidden_element_goes_away_under_a_still_mouse() {
        let mut host = switch();
        host.state_mut().canvas = false;
        host.frame();
        assert!(host.cursor_visible());
    }

    #[test]
    fn the_pointer_comes_back_when_a_popup_opens_over_the_hidden_element() {
        let mut host = switch();
        host.state_mut().popup = true;
        host.frame();
        assert!(host.cursor_visible());
    }

    #[test]
    fn the_pointer_comes_back_when_the_hidden_element_moves_out_from_under_it() {
        let mut host = switch();
        host.state_mut().shift = 100.;
        host.frame();
        assert!(host.cursor_visible());
    }

    #[test]
    fn a_hidden_pointer_stays_hidden_across_frames_while_the_element_is_under_it() {
        let mut host = switch();
        host.frame();
        host.frame();
        assert!(!host.cursor_visible());
    }

    #[test]
    fn cursor_none_maps_to_a_window_cursor_icon_that_stays_under_the_hidden_pointer() {
        assert_eq!(
            crate::view::cursor_icon(Cursor::None),
            winit::window::CursorIcon::Default
        );
    }

    struct Menu {
        outside: u32,
        inside_clicks: u32,
        opened: bool,
    }

    impl View for Menu {
        fn view(&self, _: &mut Cx) -> Element<Self> {
            // A 100x40 panel (at 20,20) with a descendant sticking out below it, a banner overlay that
            // covers part of the panel, and a bystander.
            let panel = div()
                .id("panel")
                .absolute()
                .left(20.)
                .top(20.)
                .w(100.)
                .h(40.)
                .bg(IDLE)
                .on_mouse_down_outside(|s: &mut Menu, _| s.outside += 1)
                .on_click(|s: &mut Menu, _| s.inside_clicks += 1)
                .child(
                    div()
                        .absolute()
                        .left(10.)
                        .top(30.)
                        .w(30.)
                        .h(40.)
                        .bg(HOT)
                        .on_click(|s: &mut Menu, _| s.inside_clicks += 10),
                );
            let banner = div()
                .overlay()
                .left(100.)
                .top(20.)
                .w(60.)
                .h(40.)
                .bg(HOT)
                .on_click(|_, _| {});
            div()
                .child(panel)
                .child(if self.opened { banner } else { div() })
                .child(div().absolute().left(200.).top(100.).w(50.).h(50.).bg(IDLE))
        }
    }

    #[test]
    fn an_outside_press_fires_only_outside_the_element_its_descendants_and_not_under_an_overlay() {
        let mut host = TestHost::new(
            Menu {
                outside: 0,
                inside_clicks: 0,
                opened: false,
            },
            (400., 300.),
        );
        host.mouse_down((50., 40.)); // inside the panel
        host.mouse_down((40., 80.)); // on the descendant, below the panel's box
        assert_eq!(
            host.state().outside,
            0,
            "presses on the element and on its descendants are not outside"
        );
        host.mouse_down((300., 200.)); // far away
        host.mouse_down((110., 40.)); // inside the panel's box (20..120), no overlay yet
        assert_eq!(host.state().outside, 1);
        host.state_mut().opened = true;
        host.frame();
        host.mouse_down((110., 40.)); // still inside the panel's box, but the banner overlay (100..160) covers it
        assert_eq!(
            host.state().outside,
            2,
            "a press that lands on an overlay above counts as outside"
        );
        host.mouse_down((60., 40.)); // inside the panel, away from the banner
        assert_eq!(host.state().outside, 2);
        host.click((110., 40.));
        assert_eq!(
            host.state().inside_clicks,
            0,
            "and the overlay blocked the click on the panel under it"
        );
    }

    #[derive(Default)]
    struct PenPad {
        log: Vec<(&'static str, crate::PointerKind, f32, Option<(f32, f32)>)>,
        samples_seen: Vec<usize>,
    }

    impl View for PenPad {
        fn view(&self, _cx: &mut Cx) -> Element<PenPad> {
            div().child(
                div()
                    .w(200.)
                    .h(200.)
                    .on_mouse_down(|s: &mut PenPad, _, e| {
                        s.log.push(("down", e.pointer, e.pressure, e.tilt))
                    })
                    .on_drag(|s: &mut PenPad, _, e| {
                        s.log.push(("drag", e.pointer, e.pressure, e.tilt))
                    })
                    .on_mouse_up(|s: &mut PenPad, _, e| {
                        s.log.push(("up", e.pointer, e.pressure, e.tilt))
                    }),
            )
        }

        fn event(&mut self, event: &Event, cx: &mut Cx) {
            if matches!(event, Event::MouseMoved { .. }) {
                self.samples_seen.push(cx.pointer_samples().len());
            }
        }
    }

    #[test]
    fn handlers_receive_pen_pressure_tilt_and_kind() {
        use crate::{PointerKind, PointerSample};
        let mut h = TestHost::new(PenPad::default(), (300., 300.));
        h.pen_down(PointerSample::pen((20., 20.), 0.4).tilt(0.5, -0.25));
        h.pen_move(vec![PointerSample::pen((30., 20.), 0.6).tilt(0.5, -0.25)]);
        h.pen_up((30., 20.));
        let log = &h.state().log;
        assert_eq!(log[0], ("down", PointerKind::Pen, 0.4, Some((0.5, -0.25))));
        assert_eq!(log[1], ("drag", PointerKind::Pen, 0.6, Some((0.5, -0.25))));
        assert_eq!(
            (log[2].0, log[2].1, log[2].2),
            ("up", PointerKind::Pen, 0.),
            "lifting reports zero pressure"
        );
    }

    #[test]
    fn the_eraser_is_told_apart_and_coalesced_samples_reach_cx() {
        use crate::{PointerKind, PointerSample};
        let mut h = TestHost::new(PenPad::default(), (300., 300.));
        h.pen_down(PointerSample::pen((10., 10.), 0.5).eraser());
        let burst = (1..=5)
            .map(|i| PointerSample::pen((10. + i as f32, 10.), i as f32 / 10.).eraser())
            .collect::<Vec<_>>();
        h.pen_move(burst);
        let log = &h.state().log;
        assert_eq!(log[1].1, PointerKind::Eraser);
        assert_eq!(log[1].2, 0.5, "the event reports its own (last) sample");
        assert_eq!(
            *h.state().samples_seen.last().unwrap(),
            5,
            "all five samples since the last event"
        );
    }

    #[test]
    fn without_pen_data_a_mouse_has_full_pressure_only_while_pressed() {
        use crate::PointerKind;
        let mut h = TestHost::new(PenPad::default(), (300., 300.));
        h.mouse_down((20., 20.));
        h.mouse_move((40., 20.));
        h.mouse_up((40., 20.));
        let log = &h.state().log;
        assert_eq!(log[0], ("down", PointerKind::Mouse, 1., None));
        assert_eq!(log[1], ("drag", PointerKind::Mouse, 1., None));
        assert_eq!(log[2], ("up", PointerKind::Mouse, 0., None));
        assert!(
            h.state().samples_seen.iter().all(|n| *n == 0),
            "no platform samples: the list is empty"
        );
    }

    /// Counts ticks.
    struct Clock {
        ticks: Vec<Instant>,
        interval: Option<Duration>,
    }

    impl View for Clock {
        fn tick(&mut self, now: Instant, cx: &mut Cx) {
            self.ticks.push(now);
            assert_eq!(now, cx.now());
            if let Some(every) = self.interval {
                cx.request_redraw_after(every);
            }
        }

        fn view(&self, _cx: &mut Cx) -> Element<Clock> {
            div().child(text(format!("{} ticks", self.ticks.len())))
        }
    }

    fn clock(interval: Option<Duration>) -> TestHost<Clock> {
        TestHost::new(
            Clock {
                ticks: Vec::new(),
                interval,
            },
            (100., 50.),
        )
    }

    #[test]
    fn tick_runs_before_view_on_every_frame_so_the_scene_shows_its_changes() {
        let mut h = clock(None);
        assert_eq!(h.state().ticks.len(), 1, "the first frame ticks");
        assert!(
            h.scene().texts().any(|t| t.content == "1 ticks"),
            "view saw the state tick had just changed"
        );
        h.frame();
        h.mouse_move((5., 5.)); // an event also paints a frame
        assert_eq!(h.state().ticks.len(), 3);
        assert!(h.scene().texts().any(|t| t.content == "3 ticks"));
    }

    #[test]
    fn request_redraw_after_in_tick_repeats_on_the_hosts_clock() {
        let every = Duration::from_millis(100);
        let mut h = clock(Some(every));
        let start = h.now();
        assert_eq!(h.state().ticks.len(), 1);
        assert_eq!(h.next_wake(), Some(start + every));
        h.advance(Duration::from_millis(99));
        assert_eq!(h.state().ticks.len(), 1, "not due yet");
        h.advance(Duration::from_millis(1));
        assert_eq!(h.state().ticks.len(), 2);
        h.advance(Duration::from_millis(350));
        let ticks = &h.state().ticks;
        assert_eq!(ticks.len(), 5, "three more fell due within 350ms");
        // Each tick saw the moment it was due, not the end of the advance.
        let offsets: Vec<u128> = ticks
            .iter()
            .map(|t| t.duration_since(start).as_millis())
            .collect();
        assert_eq!(offsets, [0, 100, 200, 300, 400]);
        assert_eq!(h.now().duration_since(start), Duration::from_millis(450));
        assert!(h.scene().texts().any(|t| t.content == "5 ticks"));
    }

    #[test]
    fn an_app_that_never_asks_is_not_redrawn_by_time() {
        let mut h = clock(None);
        h.advance(Duration::from_secs(10));
        assert_eq!(h.state().ticks.len(), 1);
        assert_eq!(h.next_wake(), None);
    }

    #[derive(Default)]
    struct Opts {
        events: u32,
        seen: Vec<bool>,
        motion: Vec<bool>,
    }

    impl View for Opts {
        fn view(&self, _cx: &mut Cx) -> Element<Opts> {
            div()
        }

        fn event(&mut self, event: &Event, cx: &mut Cx) {
            if matches!(event, Event::DisplayOptionsChanged) {
                self.events += 1;
                self.seen.push(cx.reduce_transparency());
                self.motion.push(cx.prefers_reduced_motion());
            }
        }
    }

    #[test]
    fn reduced_motion_defaults_off_and_follows_the_override() {
        let mut h = TestHost::new(Opts::default(), (50., 50.));
        h.set_reduce_motion(true);
        h.set_reduce_motion(false);
        assert_eq!(
            h.state().motion,
            [true, false],
            "the app is notified and reads the new value"
        );
    }

    #[test]
    fn changing_reduce_transparency_updates_cx_and_notifies_the_app() {
        let mut h = TestHost::new(Opts::default(), (50., 50.));
        h.frame();
        assert_eq!(h.state().events, 0);
        h.set_reduce_transparency(true);
        h.set_reduce_transparency(false);
        assert_eq!(
            (h.state().events, h.state().seen.as_slice()),
            (2, &[true, false][..]),
            "the app sees each change, with the new value already in effect"
        );
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;
    use crate::{Color, Element, div};

    struct Guard {
        dirty: bool,
        asked: u32,
    }

    impl View for Guard {
        fn view(&self, _cx: &mut Cx) -> Element<Guard> {
            div().child(
                div()
                    .id("btn")
                    .w(50.)
                    .h(20.)
                    .bg(Color::hex(0x888888))
                    .on_click(|_: &mut Guard, cx| cx.request_close()),
            )
        }
        fn close_requested(&mut self, _cx: &mut Cx) -> bool {
            self.asked += 1;
            !self.dirty
        }
    }

    #[test]
    fn a_refused_close_keeps_the_window_until_the_app_closes_it() {
        let mut h = TestHost::new(
            Guard {
                dirty: true,
                asked: 0,
            },
            (200., 100.),
        );
        assert!(!h.request_close_for_test());
        assert!(!h.exited());
        h.click((10., 10.));
        assert!(h.exited(), "Cx::request_close closes without asking again");
        assert_eq!(h.state().asked, 1);
    }

    #[test]
    fn an_allowed_close_exits_and_the_default_allows() {
        let mut h = TestHost::new(
            Guard {
                dirty: false,
                asked: 0,
            },
            (200., 100.),
        );
        assert!(h.request_close_for_test());
        assert!(h.exited());
        struct Plain;
        impl View for Plain {
            fn view(&self, _: &mut Cx) -> Element<Plain> {
                div()
            }
        }
        assert!(TestHost::new(Plain, (50., 50.)).request_close_for_test());
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::*;
    use crate::{Color, Element, div, text};

    const LONG: &str = "The quick brown fox jumps over the lazy dog and keeps running far past the edge of the bubble";

    struct Bubble(&'static str, bool);

    impl View for Bubble {
        fn view(&self, _cx: &mut Cx) -> Element<Bubble> {
            let t = text(self.0).text_size(14.);
            let t = if self.1 { t.wrap_text() } else { t };
            div()
                .p(10.)
                .child(div().max_w(200.).bg(Color::hex(0xdddddd)).child(t))
        }
    }

    fn bubble(h: &TestHost<Bubble>) -> Rect {
        let q = h
            .scene()
            .quads()
            .find(|q| q.background.a > 0.9)
            .expect("the bubble quad");
        q.bounds
    }

    #[test]
    fn a_long_sentence_wraps_inside_the_width_and_grows_taller() {
        let one_line = Shaper::line_height(14.);
        let h = TestHost::new(Bubble(LONG, true), (400., 400.));
        let b = bubble(&h);
        assert!(b.w <= 200.01, "stays inside max_width: {}", b.w);
        assert!(b.h >= one_line * 3., "several lines: {}", b.h);
        let t = h.scene().texts().next().unwrap();
        assert!(t.wrap_width.is_some_and(|w| w <= 200.6));
    }

    #[test]
    fn the_center_of_a_wrapped_text_is_inside_it() {
        let after_a_break: &str = format!("Hi\n{LONG}").leak();
        for text in [LONG, after_a_break] {
            let mut h = TestHost::new(Bubble(text, true), (400., 400.));
            let (b, center) = (bubble(&h), h.text_center(text));
            assert!(b.contains(center), "{center:?} in {b:?}");
        }
    }

    #[test]
    fn a_short_sentence_and_the_default_stay_on_one_line() {
        let one_line = Shaper::line_height(14.);
        let short = TestHost::new(Bubble("Hi there", true), (400., 400.));
        assert_eq!(bubble(&short).h, one_line);
        let unwrapped = TestHost::new(Bubble(LONG, false), (400., 400.));
        assert_eq!(bubble(&unwrapped).h, one_line, "wrapping is opt-in");
        assert!(
            unwrapped
                .scene()
                .texts()
                .next()
                .unwrap()
                .wrap_width
                .is_none()
        );
    }

    #[test]
    fn explicit_newlines_and_unspaced_korean_break() {
        let one_line = Shaper::line_height(14.);
        let nl = TestHost::new(Bubble("one\ntwo\nthree", true), (400., 400.));
        assert_eq!(bubble(&nl).h, 3. * one_line);
        let ko = TestHost::new(
            Bubble(
                "가나다라마바사아자차카타파하가나다라마바사아자차카타파하가나다라마바사아자차카타파하",
                true,
            ),
            (400., 400.),
        );
        let b = bubble(&ko);
        assert!(b.h >= 2. * one_line && b.w <= 200.01, "{b:?}");
    }
}

#[cfg(test)]
mod maximize_tests {
    use super::*;
    use crate::{Color, Element, div};

    struct TitleBar;

    impl View for TitleBar {
        fn view(&self, _cx: &mut Cx) -> Element<TitleBar> {
            div().child(
                div()
                    .id("bar")
                    .w(100.)
                    .h(30.)
                    .bg(Color::hex(0x888888))
                    .on_mouse_down(|_: &mut TitleBar, cx, e| {
                        if e.click_count == 2 {
                            cx.toggle_maximized();
                        } else {
                            cx.start_window_drag();
                        }
                    }),
            )
        }
    }

    #[test]
    fn a_double_click_handler_can_toggle_the_window_size() {
        let mut h = TestHost::new(TitleBar, (200., 100.));
        h.mouse_down_n((10., 10.), 1);
        assert_eq!(h.maximize_toggles(), 0);
        h.mouse_down_n((10., 10.), 2);
        assert_eq!(h.maximize_toggles(), 1);
    }

    #[test]
    fn pressing_the_drag_area_starts_a_window_drag() {
        let mut h = TestHost::new(TitleBar, (200., 100.));
        h.mouse_down((150., 80.));
        assert_eq!(h.window_drags(), 0, "outside the bar");
        h.mouse_down((10., 10.));
        assert_eq!(h.window_drags(), 1);
        h.mouse_down_n((10., 10.), 2);
        assert_eq!(h.window_drags(), 1, "the double click zooms instead");
        assert_eq!(h.maximize_toggles(), 1);
    }
}

#[cfg(test)]
mod rotate_tests {
    use super::*;
    use crate::{Color, Cx, Element, ElementId, div};

    struct Chevron {
        open: bool,
    }

    impl View for Chevron {
        fn view(&self, _cx: &mut Cx) -> Element<Self> {
            let arrow = div()
                .id(ElementId::new("arrow"))
                .w(20.)
                .h(20.)
                .bg(Color::hex(0xff0000))
                .rotate(if self.open { 90. } else { 0. })
                .rotate_transition(Duration::from_millis(150));
            div().child(arrow).child(
                div()
                    .w(50.)
                    .h(20.)
                    .on_click(|s: &mut Chevron, _| s.open = !s.open),
            )
        }
    }

    fn angle(h: &TestHost<Chevron>) -> f32 {
        h.scene()
            .quads()
            .find(|q| q.background.r == 1.)
            .map(|q| q.transform.b.atan2(q.transform.a).to_degrees())
            .expect("arrow")
    }

    #[test]
    fn a_rotation_transition_keeps_asking_for_frames_until_it_arrives() {
        let mut h = TestHost::new(Chevron { open: false }, (100., 100.));
        assert_eq!(angle(&h), 0.);
        h.state_mut().open = true;
        h.frame();
        assert!(
            angle(&h) < 1.,
            "the first frame of the change has barely moved"
        );
        h.advance(Duration::from_millis(75));
        let mid = angle(&h);
        assert!(mid > 20. && mid < 70., "halfway through: {mid}");
        h.advance(Duration::from_millis(200));
        assert!((angle(&h) - 90.).abs() < 0.01, "arrived without any input");
        assert!(h.wake_at.is_none(), "and stopped asking for frames");
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;
    use crate::{Color, Cx, Element, NamedKey, div, text};

    #[derive(Default)]
    struct Buttons {
        clicks: Vec<&'static str>,
        off: bool,
    }

    impl View for Buttons {
        fn view(&self, _cx: &mut Cx) -> Element<Self> {
            let idle = Color::hex(0x101010);
            let button = |name: &'static str, off: bool| {
                div()
                    .id(name)
                    .w(80.)
                    .h(30.)
                    .bg(idle)
                    .focusable()
                    .disabled(off)
                    .hover(|h| h.bg(Color::hex(0x202020)))
                    .pressed(|p| p.bg(Color::hex(0x303030)))
                    .focus_visible(|f| f.border_color(Color::hex(0xff00ff)))
                    .border(2., Color::TRANSPARENT)
                    .on_click(move |s: &mut Buttons, _| s.clicks.push(name))
                    .child(text(name))
            };
            div()
                .col()
                .child(button("a", false))
                .child(button("b", self.off))
                .child(button("c", false))
                .child(div().id("blank").w(80.).h(30.))
        }
    }

    fn shade(h: &TestHost<Buttons>, row: usize) -> u32 {
        (h.scene().quads().nth(row).expect("button").background.r * 255.).round() as u32
    }

    fn ring(h: &TestHost<Buttons>) -> Vec<usize> {
        h.scene()
            .quads()
            .enumerate()
            .filter(|(_, q)| q.border_color == Color::hex(0xff00ff))
            .map(|(i, _)| i)
            .collect()
    }

    fn tab(h: &mut TestHost<Buttons>, back: bool) {
        h.set_modifiers(Modifiers {
            shift: back,
            ..Default::default()
        });
        h.key(Key::Named(NamedKey::Tab), None);
        h.set_modifiers(Modifiers::default());
    }

    #[test]
    fn a_press_shows_the_pressed_style_until_release_or_leaving_and_still_clicks() {
        let mut h = TestHost::new(Buttons::default(), (200., 200.));
        h.mouse_move((10., 10.));
        assert_eq!(shade(&h, 0), 0x20, "hover");
        h.mouse_down((10., 10.));
        assert_eq!(shade(&h, 0), 0x30, "pressed");
        h.mouse_move((150., 10.));
        assert_eq!(shade(&h, 0), 0x10, "dragged off the button");
        h.mouse_move((10., 10.));
        assert_eq!(shade(&h, 0), 0x30, "and back on: pressed again");
        h.mouse_up((10., 10.));
        assert_eq!(
            (shade(&h, 0), h.state().clicks.as_slice()),
            (0x20, &["a"][..])
        );
    }

    #[test]
    fn tab_moves_focus_through_the_stops_and_enter_or_space_click_the_focused_one() {
        let mut h = TestHost::new(Buttons::default(), (200., 200.));
        assert!(ring(&h).is_empty(), "nothing is focused at first");
        tab(&mut h, false);
        assert_eq!(ring(&h), [0]);
        tab(&mut h, false);
        assert_eq!(ring(&h), [1]);
        h.key(Key::Named(NamedKey::Enter), None);
        h.key(Key::Char(" ".into()), Some(" "));
        assert_eq!(h.state().clicks, ["b", "b"]);
        tab(&mut h, false);
        tab(&mut h, false);
        assert_eq!(ring(&h), [0], "wraps around");
        tab(&mut h, true);
        assert_eq!(ring(&h), [2], "Shift+Tab goes back, wrapping the other way");
        h.key(Key::Char("x".into()), Some("x"));
        assert_eq!(h.state().clicks.len(), 2, "other keys do nothing");
    }

    #[test]
    fn a_mouse_click_only_moves_where_tab_continues_and_clicking_elsewhere_clears_focus() {
        let mut h = TestHost::new(Buttons::default(), (200., 200.));
        h.click((10., 40.));
        assert!(ring(&h).is_empty(), "no focus-visible after a mouse click");
        h.key(Key::Named(NamedKey::Enter), None);
        h.key(Key::Char(" ".into()), Some(" "));
        assert_eq!(
            h.state().clicks,
            ["b"],
            "and without the ring, Enter and Space do not press the button again"
        );
        tab(&mut h, false);
        assert_eq!(
            ring(&h),
            [2],
            "Tab continues from the clicked one, and now shows the ring"
        );
        h.key(Key::Named(NamedKey::Enter), None);
        assert_eq!(h.state().clicks, ["b", "c"], "so Enter presses that one");
        h.click((10., 70.));
        h.key(Key::Named(NamedKey::Enter), None);
        assert_eq!(
            h.state().clicks,
            ["b", "c", "c"],
            "until the mouse clicks it, which takes the ring away"
        );
        h.click((10., 100.));
        assert!(ring(&h).is_empty());
        h.key(Key::Named(NamedKey::Enter), None);
        assert_eq!(
            h.state().clicks.len(),
            3,
            "the blank area is no button, and Enter after the blur clicks nothing"
        );
    }

    #[test]
    fn a_disabled_button_is_skipped_by_tab_and_ignores_the_mouse() {
        let mut h = TestHost::new(
            Buttons {
                off: true,
                ..Default::default()
            },
            (200., 200.),
        );
        h.mouse_move((10., 40.));
        assert_eq!(shade(&h, 1), 0x10, "no hover");
        h.click((10., 40.));
        assert!(h.state().clicks.is_empty());
        tab(&mut h, false);
        tab(&mut h, false);
        assert_eq!(ring(&h), [2], "a, then c");
    }
}

#[cfg(test)]
mod focus_click_tests {
    use super::*;
    use crate::{Cx, Element, InputStyle, TextInput, div, text, text_input};

    struct Form {
        field: TextInput,
        clicks: u32,
    }

    impl View for Form {
        fn view(&self, cx: &mut Cx) -> Element<Self> {
            let style = InputStyle::new(14.);
            div()
                .col()
                .gap(10.)
                .child(div().w(200.).h(30.).child(text_input(
                    &self.field,
                    &style,
                    cx,
                    |s: &mut Form| &mut s.field,
                )))
                .child(
                    div()
                        .w(100.)
                        .h(40.)
                        .on_click(|s: &mut Form, _| s.clicks += 1)
                        .child(text("go")),
                )
        }
    }

    #[test]
    fn the_first_click_on_a_button_counts_while_a_field_is_focused() {
        let mut field = TextInput::new();
        field.focus();
        let mut host = TestHost::new(Form { field, clicks: 0 }, (400., 200.));
        host.frame();
        host.click_text("go");
        assert_eq!(
            host.state().clicks,
            1,
            "pressing elsewhere blurs the field, which must not cancel the click"
        );
    }
}

#[cfg(test)]
mod wake_tests {
    use super::*;
    use crate::element::{Element, div, text};
    use std::sync::mpsc;

    /// Takes in numbers from a channel, either when a frame is drawn or when woken.
    struct Inbox {
        incoming: mpsc::Receiver<u32>,
        drain_in_woken: bool,
        got: Vec<u32>,
        frames: u32,
        wakes: u32,
        waker: Option<Waker>,
        wake_again: bool,
    }

    impl Inbox {
        fn drain(&mut self) {
            self.got.extend(self.incoming.try_iter());
        }
    }

    impl View for Inbox {
        fn tick(&mut self, _: Instant, cx: &mut Cx) {
            self.frames += 1;
            self.waker = Some(cx.waker());
            if !self.drain_in_woken {
                self.drain();
            }
        }

        fn woken(&mut self, cx: &mut Cx) {
            self.wakes += 1;
            if self.drain_in_woken {
                self.drain();
            }
            if std::mem::take(&mut self.wake_again) {
                cx.waker().wake();
            }
        }

        fn view(&self, _: &mut Cx) -> Element<Self> {
            text(format!("got {}", self.got.len()))
        }
    }

    fn inbox(drain_in_woken: bool) -> (mpsc::Sender<u32>, TestHost<Inbox>, Waker) {
        let (send, incoming) = mpsc::channel();
        let host = TestHost::new(
            Inbox {
                incoming,
                drain_in_woken,
                got: Vec::new(),
                frames: 0,
                wakes: 0,
                waker: None,
                wake_again: false,
            },
            (200., 100.),
        );
        let waker = host.state().waker.clone().expect("the first frame ran");
        (send, host, waker)
    }

    fn shows(host: &TestHost<Inbox>, content: &str) -> bool {
        host.scene().texts().any(|t| t.content == content)
    }

    #[test]
    fn a_hidden_window_takes_in_results_in_woken_but_not_in_frames() {
        for drain_in_woken in [false, true] {
            let (send, mut host, waker) = inbox(drain_in_woken);
            host.set_hidden(true);
            send.send(1).unwrap();
            waker.wake();
            assert!(host.deliver_wake());
            assert_eq!(host.state().got.len(), usize::from(drain_in_woken));
        }
    }

    #[test]
    fn wakes_are_joined_and_one_made_while_woken_runs_calls_it_again() {
        let (_send, mut host, waker) = inbox(true);
        assert!(!host.deliver_wake());
        host.state_mut().wake_again = true;
        waker.wake_by_ref();
        waker.wake_by_ref();
        assert!(host.deliver_wake());
        assert!(host.deliver_wake());
        assert!(!host.deliver_wake());
        assert_eq!(host.state().wakes, 2);
    }

    #[test]
    fn a_wake_draws_one_frame_when_visible_and_the_newest_state_once_uncovered() {
        let (send, mut host, waker) = inbox(true);
        let frames = host.state().frames;
        send.send(1).unwrap();
        waker.wake_by_ref();
        host.deliver_wake();
        assert_eq!(host.state().frames, frames + 1);
        assert!(shows(&host, "got 1"));

        host.set_hidden(true);
        send.send(2).unwrap();
        waker.wake_by_ref();
        host.deliver_wake();
        assert_eq!(host.state().frames, frames + 1);
        assert!(shows(&host, "got 1"));
        host.set_hidden(false);
        assert!(shows(&host, "got 2"));
    }

    /// Answers each question of a background thread from `woken`.
    struct Asked {
        questions: mpsc::Receiver<(u32, mpsc::Sender<u32>)>,
        waker: Option<Waker>,
    }

    impl View for Asked {
        fn tick(&mut self, _: Instant, cx: &mut Cx) {
            self.waker = Some(cx.waker());
        }

        fn woken(&mut self, _: &mut Cx) {
            for (n, answer) in self.questions.try_iter() {
                answer.send(n * 2).unwrap();
            }
        }

        fn view(&self, _: &mut Cx) -> Element<Self> {
            div()
        }
    }

    #[test]
    fn a_background_thread_gets_answer_after_answer_from_a_hidden_window() {
        let (ask, questions) = mpsc::channel();
        let mut host = TestHost::new(
            Asked {
                questions,
                waker: None,
            },
            (200., 100.),
        );
        let waker = host.state().waker.clone().expect("the first frame ran");
        host.set_hidden(true);
        let worker = std::thread::spawn(move || {
            let mut n = 1;
            for _ in 0..5 {
                let (answer, answered) = mpsc::channel();
                ask.send((n, answer)).unwrap();
                waker.wake_by_ref();
                n = answered
                    .recv_timeout(Duration::from_secs(5))
                    .expect("the UI thread answers");
            }
            n
        });
        while !worker.is_finished() {
            if !host.deliver_wake() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(worker.join().unwrap(), 32);
    }

    #[test]
    fn waking_after_the_app_is_gone_does_nothing() {
        let (_send, host, waker) = inbox(true);
        drop(host);
        waker.wake_by_ref();
        std::thread::spawn(move || waker.wake()).join().unwrap();
    }

    /// Measures a new line of text every time it is woken, and asks to reveal it in a panel that the
    /// last frame did not have.
    struct Measures(u32, Option<Waker>);

    impl View for Measures {
        fn tick(&mut self, _: Instant, cx: &mut Cx) {
            self.1 = Some(cx.waker());
        }

        fn woken(&mut self, cx: &mut Cx) {
            self.0 += 1;
            let style = crate::TextStyle::new(14.);
            cx.shaper
                .measure(&format!("line {}", self.0), &[], style, None);
            cx.scroll_to_reveal("panel", Rect::new(0., 0., 1., self.0 as f32));
        }

        fn view(&self, _: &mut Cx) -> Element<Self> {
            div()
        }
    }

    #[test]
    fn nothing_piles_up_while_hidden() {
        let mut host = TestHost::new(Measures(0, None), (200., 100.));
        let waker = host.state().1.clone().expect("the first frame ran");
        host.set_hidden(true);
        for _ in 0..20 {
            waker.wake_by_ref();
            assert!(host.deliver_wake());
        }
        assert!(host.shaper.layouts() <= 1);
        assert_eq!(host.host.queued_reveals(), 1);
    }

    /// A log that follows its end as lines arrive in the background.
    struct Tail(u32, Option<Waker>);

    impl View for Tail {
        fn tick(&mut self, _: Instant, cx: &mut Cx) {
            self.1 = Some(cx.waker());
        }

        fn woken(&mut self, cx: &mut Cx) {
            self.0 += 50;
            cx.scroll_to_end("log");
        }

        fn view(&self, _: &mut Cx) -> Element<Self> {
            div()
                .id("log")
                .h(100.)
                .overflow_y_scroll()
                .children((0..self.0).map(|i| text(format!("line {i}"))))
        }
    }

    #[test]
    fn scroll_requests_made_in_woken_are_followed() {
        let mut host = TestHost::new(Tail(0, None), (200., 100.));
        let waker = host.state().1.clone().expect("the first frame ran");
        waker.wake_by_ref();
        assert!(host.deliver_wake());
        let (_, first) = host.scroll_offset("log");
        assert!(first > 0.);

        host.set_hidden(true);
        for _ in 0..3 {
            waker.wake_by_ref();
            assert!(host.deliver_wake());
        }
        host.set_hidden(false);
        assert!(host.scroll_offset("log").1 > first);
    }
}
