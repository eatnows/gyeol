//! Opens a window and drives an [`App`] with winit's event loop.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Wake, Waker},
    time::{Duration, Instant},
};

use winit::{
    application::ApplicationHandler,
    dpi::{LogicalPosition, LogicalSize},
    event::{ElementState, Ime as WinitIme, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{
        Key as WinitKey, KeyCode as WinitKeyCode, ModifiersState, NamedKey as WinitNamedKey,
        PhysicalKey as WinitPhysicalKey,
    },
    window::{Window, WindowId},
};

use crate::{
    error::{Result, err},
    event::{
        Event, Ime, Key, KeyCode, Modifiers, MouseButton, NamedKey, PhysicalKey, ScrollDelta,
        SystemTheme, modifiers_event,
    },
    pointer::{PointerSample, TouchAction, with_readings},
    renderer::{Acquired, Renderer},
    scene::{Rect, Scene},
    shaper::Shaper,
};

/// What the window offers an app. The shell implements it on a real window; tests use a recorder.
pub(crate) trait Platform {
    fn set_ime_allowed(&self, allowed: bool);
    fn set_ime_cursor_area(&self, area: Rect);
    fn set_cursor(&self, cursor: crate::element::Cursor);
    /// A waker that makes the app's `woken` run on the UI thread.
    fn waker(&self) -> Waker;
    /// The system's current light/dark preference, if it has one.
    fn theme(&self) -> Option<SystemTheme>;
    fn clipboard_text(&self) -> Option<String>;
    fn set_clipboard_text(&self, text: &str);
    /// Whether the user asked the system to reduce transparency (macOS: Accessibility > Display).
    fn reduce_transparency(&self) -> bool {
        false
    }
    /// Whether the user asked the system to reduce motion (macOS: Accessibility > Display).
    fn reduce_motion(&self) -> bool {
        false
    }
    /// Shows a modal "open" dialog; `None` when cancelled or not implemented on this platform.
    fn pick_file(&self, _filters: &[(&str, &[&str])]) -> Option<std::path::PathBuf> {
        None
    }
    /// Switches the window between its normal size and the size that fits the screen (macOS "zoom").
    fn toggle_maximized(&self) {}
    /// Hands the pressed mouse button to the window system to move the window with the pointer.
    fn start_window_drag(&self) {}
    /// Shows a modal dialog for a file or a folder; `None` when cancelled or not implemented.
    fn pick_path(&self, _filters: &[(&str, &[&str])]) -> Option<std::path::PathBuf> {
        None
    }
    /// Shows a modal "choose folder" dialog; `None` when cancelled or not implemented.
    fn pick_folder(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Shows a modal "save" dialog; `None` when cancelled or not implemented on this platform.
    fn pick_save_path(
        &self,
        _default_name: &str,
        _filters: &[(&str, &[&str])],
    ) -> Option<std::path::PathBuf> {
        None
    }
}

/// The waker behind [`Cx::waker`], shared by the shell and the test host: every wake between two
/// calls of `woken` becomes one notification.
pub(crate) struct UiWaker {
    pending: AtomicBool,
    notify: Box<dyn Fn() + Send + Sync>,
}

impl UiWaker {
    pub(crate) fn new(notify: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(UiWaker {
            pending: AtomicBool::new(false),
            notify: Box::new(notify),
        })
    }

    /// Runs `woken` once if there was a wake, and says whether it did. The mark is cleared first, so a
    /// wake arriving while `woken` runs notifies again instead of being lost.
    pub(crate) fn deliver(&self, woken: impl FnOnce()) -> bool {
        let pending = self.pending.swap(false, Ordering::SeqCst);
        if pending {
            woken();
        }
        pending
    }
}

impl Wake for UiWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if !self.pending.swap(true, Ordering::SeqCst) {
            (self.notify)();
        }
    }
}

struct WindowPlatform<'a>(&'a Window, &'a Arc<UiWaker>);

impl Platform for WindowPlatform<'_> {
    fn set_ime_allowed(&self, allowed: bool) {
        self.0.set_ime_allowed(allowed);
    }

    fn set_ime_cursor_area(&self, area: Rect) {
        self.0.set_ime_cursor_area(
            LogicalPosition::new(area.x, area.y),
            LogicalSize::new(area.w, area.h),
        );
    }

    fn set_cursor(&self, cursor: crate::element::Cursor) {
        // winit keeps the visibility per window and ignores a repeat (on macOS it is a cursor rect over the
        // view, not NSCursor hide/unhide), so nothing stays hidden once the pointer or the app leaves.
        self.0
            .set_cursor_visible(cursor != crate::element::Cursor::None);
        self.0.set_cursor(crate::view::cursor_icon(cursor));
    }

    fn waker(&self) -> Waker {
        Waker::from(self.1.clone())
    }

    fn theme(&self) -> Option<SystemTheme> {
        self.0.theme().map(system_theme)
    }

    fn clipboard_text(&self) -> Option<String> {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }

    fn set_clipboard_text(&self, text: &str) {
        if let Ok(mut clipboard) = arboard::Clipboard::new() {
            let _ = clipboard.set_text(text.to_string());
        }
    }

    fn reduce_transparency(&self) -> bool {
        crate::os::reduce_transparency()
    }

    fn reduce_motion(&self) -> bool {
        crate::os::reduce_motion()
    }

    fn pick_file(&self, filters: &[(&str, &[&str])]) -> Option<std::path::PathBuf> {
        crate::os::pick_file(self.0, filters)
    }

    fn toggle_maximized(&self) {
        self.0.set_maximized(!self.0.is_maximized());
    }

    fn start_window_drag(&self) {
        // Fails when no button is down (or the platform cannot); there is nothing to move then.
        let _ = self.0.drag_window();
    }

    fn pick_path(&self, filters: &[(&str, &[&str])]) -> Option<std::path::PathBuf> {
        crate::os::pick_path(self.0, filters)
    }

    fn pick_folder(&self) -> Option<std::path::PathBuf> {
        crate::os::pick_folder(self.0)
    }

    fn pick_save_path(
        &self,
        default_name: &str,
        filters: &[(&str, &[&str])],
    ) -> Option<std::path::PathBuf> {
        crate::os::pick_save_path(self.0, default_name, filters)
    }
}

fn system_theme(theme: winit::window::Theme) -> SystemTheme {
    match theme {
        winit::window::Theme::Light => SystemTheme::Light,
        winit::window::Theme::Dark => SystemTheme::Dark,
    }
}

/// What an [`App`] can see and ask for while it handles an event or paints a frame.
pub struct Cx<'a> {
    /// Measures text with the same fonts the renderer draws with.
    pub shaper: &'a mut Shaper,
    /// The modifier keys held right now.
    pub modifiers: Modifiers,
    size: (f32, f32),
    scale_factor: f32,
    platform: &'a dyn Platform,
    wake_at: &'a mut Option<Instant>,
    /// The time of this frame or event; [`Cx::request_redraw_after`] counts from it.
    now: Instant,
    /// Scroll positions and viewport sizes of the previous frame, for building only visible rows.
    pub(crate) scroll_info:
        std::collections::HashMap<crate::element::ElementId, crate::list::ScrollInfo>,
    /// Regions asked to be scrolled into view; applied once the event has been handled.
    pub(crate) reveals: Vec<(crate::element::ElementId, Rect)>,
    /// Containers asked to scroll to the end of their content (once).
    pub(crate) scroll_ends: Vec<crate::element::ElementId>,
    /// The width each scroll container had in the previous layout when the view was built against it
    /// (`None`: it had none yet). A view that lays things out by that width (a wrapping text field)
    /// records it with [`Cx::built_against_width`]; if the new layout gives another width, the host
    /// asks for one more frame so that the view catches up.
    pub(crate) built_widths: Vec<(crate::element::ElementId, Option<f32>)>,
    /// Pointer readings since the previous pointer event, oldest first.
    pub(crate) pointer_samples: Vec<crate::pointer::PointerSample>,
    /// The reading that belongs to the event being handled, when the platform gave one.
    pub(crate) pointer: Option<crate::pointer::PointerSample>,
    /// Set by [`Cx::request_close`].
    pub(crate) close: bool,
}

impl<'a> Cx<'a> {
    pub(crate) fn new(
        shaper: &'a mut Shaper,
        modifiers: Modifiers,
        size: (f32, f32),
        scale_factor: f32,
        platform: &'a dyn Platform,
        wake_at: &'a mut Option<Instant>,
    ) -> Self {
        Cx {
            shaper,
            modifiers,
            size,
            scale_factor,
            platform,
            wake_at,
            now: Instant::now(),
            scroll_info: Default::default(),
            reveals: Vec::new(),
            scroll_ends: Vec::new(),
            built_widths: Vec::new(),
            pointer_samples: Vec::new(),
            pointer: None,
            close: false,
        }
    }

    /// Closes the window and ends the app once the current event is handled, without asking
    /// [`View::close_requested`](crate::View::close_requested) again. Use it after the user confirmed
    /// closing. Call it from an event or click handler.
    pub fn request_close(&mut self) {
        self.close = true;
    }

    /// The drawable area in logical pixels.
    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// The time this frame or event is being handled at. [`View::tick`](crate::View::tick) gets the same
    /// value; headless hosts ([`TestHost`](crate::testing::TestHost)) run on their own clock.
    pub fn now(&self) -> Instant {
        self.now
    }

    pub(crate) fn with_now(mut self, now: Instant) -> Self {
        self.now = now;
        self
    }

    /// Asks for another frame after `after` (for blinking carets, animations). Each frame calls
    /// [`View::tick`](crate::View::tick) first, so an animation advances its state there and asks
    /// again; the earliest request wins when several are made.
    pub fn request_redraw_after(&mut self, after: Duration) {
        let at = self.now + after;
        *self.wake_at = Some(self.wake_at.map_or(at, |current| current.min(at)));
    }

    /// A handle other threads use to have [`View::woken`](crate::View::woken) (or [`App::woken`]) called
    /// on the UI thread, also while the window is hidden. Clone it into a background thread, send the
    /// result over a channel, then call [`wake`](std::task::Waker::wake_by_ref).
    ///
    /// Wakes made before `woken` gets to run become one call, so drain everything that is waiting. A
    /// wake made while `woken` runs calls it again. Waking after the window closed does nothing.
    ///
    /// A window that starts out covered (or behind a locked screen) draws no frame, so
    /// [`View::tick`](crate::View::tick) has not run and a thread started there does not exist until the
    /// window is first seen.
    pub fn waker(&self) -> Waker {
        self.platform.waker()
    }

    /// Turns input-method (IME) support on or off. Text fields want it on.
    pub fn set_ime_allowed(&self, allowed: bool) {
        self.platform.set_ime_allowed(allowed);
    }

    /// The text on the system clipboard, if any.
    pub fn clipboard_text(&self) -> Option<String> {
        self.platform.clipboard_text()
    }

    pub fn set_clipboard_text(&self, text: &str) {
        self.platform.set_clipboard_text(text);
    }

    /// How far the scroll container `id` was scrolled in the latest frame.
    pub fn scroll_offset(&self, id: impl std::hash::Hash) -> (f32, f32) {
        self.scroll_info
            .get(&crate::element::ElementId::new(id))
            .map_or((0., 0.), |i| i.offset)
    }

    /// The visible size of the scroll container `id` in the latest frame.
    pub fn viewport(&self, id: impl std::hash::Hash) -> Option<(f32, f32)> {
        self.scroll_info
            .get(&crate::element::ElementId::new(id))
            .map(|i| i.viewport)
    }

    /// The width of [`Cx::viewport`] before layout rounded it to whole pixels.
    pub(crate) fn exact_width(&self, id: impl std::hash::Hash) -> Option<f32> {
        self.scroll_info
            .get(&crate::element::ElementId::new(id))
            .map(|i| i.exact_width)
    }

    /// Where the scroll container `id` was in the window in the latest frame (position and size).
    pub fn bounds(&self, id: impl std::hash::Hash) -> Option<Rect> {
        self.scroll_info
            .get(&crate::element::ElementId::new(id))
            .map(|i| Rect::new(i.origin.0, i.origin.1, i.viewport.0, i.viewport.1))
    }

    /// Whether the scroll container `id` is scrolled all the way down (or has nothing to scroll), as
    /// of the latest frame. Ask before adding content to a log, then call [`Cx::scroll_to_end`] if it
    /// was, to keep the newest line in view while leaving a reader who scrolled up alone. Unknown
    /// containers count as at the end.
    pub fn is_scrolled_to_end(&self, id: impl std::hash::Hash) -> bool {
        self.scroll_info
            .get(&crate::element::ElementId::new(id))
            .is_none_or(|i| i.offset.1 >= i.max.1 - 0.5)
    }

    /// Scrolls the container `id` down to the end of its content, however far that is after the
    /// content changed this event or tick; the horizontal position stays. Takes effect for the next
    /// frame, so it also works for a container that is new in that frame.
    ///
    /// This is a one-shot request, not a mode: call it again whenever the content grows (every tick,
    /// or after checking [`Cx::is_scrolled_to_end`]) to keep following. A request for a container
    /// that is not in that frame's view is dropped. If [`Cx::scroll_to_reveal`] is asked for the
    /// same container in the same frame, the end wins vertically.
    pub fn scroll_to_end(&mut self, id: impl std::hash::Hash) {
        self.scroll_ends.push(crate::element::ElementId::new(id));
    }

    /// Scrolls the container `id` just enough that `region` (in the container's unscrolled content
    /// coordinates) is visible. Takes effect for the next frame. A container that was also asked to
    /// [`Cx::scroll_to_end`] stays at its end vertically.
    pub fn scroll_to_reveal(&mut self, id: impl std::hash::Hash, region: Rect) {
        self.reveals
            .push((crate::element::ElementId::new(id), region));
    }

    /// Notes that this frame's view was built for the container `id` being `width` wide (what
    /// [`Cx::exact_width`] reported, `None` before its first layout), so that the host draws another frame
    /// when the new layout turns out different.
    pub(crate) fn built_against_width(
        &mut self,
        id: crate::element::ElementId,
        width: Option<f32>,
    ) {
        self.built_widths.push((id, width));
    }

    /// Every pointer reading since the previous pointer event, oldest first; the last one is where
    /// the pointer is now. A frame can contain many pen samples, so draw strokes through all of them
    /// rather than only the event's position. Empty when the platform reports none (see
    /// [`crate::pointer`]); then use the event's own `pos`.
    pub fn pointer_samples(&self) -> &[crate::pointer::PointerSample] {
        &self.pointer_samples
    }

    pub(crate) fn with_pointer(
        mut self,
        samples: Vec<crate::pointer::PointerSample>,
        current: Option<crate::pointer::PointerSample>,
    ) -> Self {
        self.pointer_samples = samples;
        self.pointer = current;
        self
    }

    /// Kind, pressure and tilt for a mouse event; `pressed` is whether a button is down, for a pointer
    /// the platform said nothing about.
    pub(crate) fn pointer_state(
        &self,
        pressed: bool,
    ) -> (crate::pointer::PointerKind, f32, Option<(f32, f32)>) {
        match self.pointer {
            Some(s) => (s.kind, s.pressure, s.tilt),
            None => (
                crate::pointer::PointerKind::Mouse,
                if pressed { 1. } else { 0. },
                None,
            ),
        }
    }

    /// Shows the system's modal "open file" dialog and returns the chosen path, or `None` if the user
    /// cancelled. `filters` are `(description, extensions)` pairs such as `("Images", &["png", "jpg"])`;
    /// empty allows any file. The dialog blocks the app until it closes. Implemented on macOS
    /// (NSOpenPanel; the panel takes one combined extension list, so descriptions are not shown) and
    /// Windows; on other platforms this is **not implemented** and always returns `None`.
    pub fn pick_file(&self, filters: &[(&str, &[&str])]) -> Option<std::path::PathBuf> {
        self.platform.pick_file(filters)
    }

    /// Switches the window between its normal size and the size that fits the screen (macOS's
    /// "zoom"; maximize elsewhere), as a double click on a title bar does. Works for windows with a
    /// transparent title bar, whose drag area the app draws itself: call it from an event or mouse
    /// handler, for example when `click_count == 2` in `on_mouse_down`. The window resizes
    /// afterwards, which the app sees as the usual size change.
    pub fn toggle_maximized(&self) {
        self.platform.toggle_maximized();
    }

    /// Starts moving the window with the pointer, as dragging its title bar does, until the button is
    /// released. For a window whose title bar the app draws itself (a transparent title bar): call it
    /// from the `on_mouse_down` handler of the drag area, ideally not for the second press of a
    /// double click, which is [`Cx::toggle_maximized`]'s. Does nothing when no mouse button is down.
    pub fn start_window_drag(&self) {
        self.platform.start_window_drag();
    }

    /// Like [`Cx::pick_file`], but the user may choose a file matching `filters` **or a folder**
    /// (and create one in the dialog). Folders are not filtered. macOS (NSOpenPanel) and
    /// Windows, whose dialog cannot offer both and so chooses files only; **not implemented**
    /// elsewhere, where it returns `None`.
    pub fn pick_path(&self, filters: &[(&str, &[&str])]) -> Option<std::path::PathBuf> {
        self.platform.pick_path(filters)
    }

    /// Shows the system's modal "choose folder" dialog (files cannot be chosen; new folders can be
    /// created) and returns the folder, or `None` if cancelled. macOS and Windows; **not implemented**
    /// elsewhere, where it returns `None`.
    pub fn pick_folder(&self) -> Option<std::path::PathBuf> {
        self.platform.pick_folder()
    }

    /// Shows the system's modal "save" dialog pre-filled with `default_name` and returns the chosen
    /// path (the file is not created), or `None` if cancelled. `filters` as for [`Cx::pick_file`].
    /// macOS (NSSavePanel) and Windows; **not implemented** elsewhere, where it returns `None`.
    pub fn pick_save_path(
        &self,
        default_name: &str,
        filters: &[(&str, &[&str])],
    ) -> Option<std::path::PathBuf> {
        self.platform.pick_save_path(default_name, filters)
    }

    /// Whether the user turned on the system's "Reduce motion" accessibility option, so animations
    /// (spinners, transitions) should be calmed or skipped. On Windows: whether "Animation effects" is
    /// off. False on other systems and in headless snapshots. [`Event::DisplayOptionsChanged`] is sent
    /// when it changes.
    ///
    /// ```ignore
    /// fn event(&mut self, event: &Event, cx: &mut Cx) {
    ///     if matches!(event, Event::DisplayOptionsChanged) {
    ///         self.spin = !cx.prefers_reduced_motion();
    ///     }
    /// }
    /// ```
    pub fn prefers_reduced_motion(&self) -> bool {
        self.platform.reduce_motion()
    }

    /// Whether the user turned on the system's "Reduce transparency" accessibility option, so translucent
    /// glass should give way to solid colors. On Windows: whether "Transparency effects" is off. False on
    /// other systems. [`Event::DisplayOptionsChanged`] is sent when it changes.
    pub fn reduce_transparency(&self) -> bool {
        self.platform.reduce_transparency()
    }

    /// Whether the system prefers dark or light (light when it does not say).
    pub fn system_theme(&self) -> SystemTheme {
        self.platform.theme().unwrap_or(SystemTheme::Light)
    }

    /// Sets the mouse cursor shown over the window; [`Cursor::None`](crate::Cursor::None) hides it.
    /// Elements normally do this with [`Element::cursor`](crate::Element::cursor), which is applied on every
    /// mouse move and so overrides what is set here.
    pub fn set_cursor(&self, cursor: crate::element::Cursor) {
        self.platform.set_cursor(cursor);
    }

    /// Tells the input method where the caret is, so its candidate window appears next to it.
    pub fn set_ime_cursor_area(&self, area: Rect) {
        self.platform.set_ime_cursor_area(area);
    }
}

/// An application: reacts to input and describes each frame as a [`Scene`].
pub trait App {
    /// Called for every input event. A new frame is drawn afterwards.
    fn event(&mut self, _event: Event, _cx: &mut Cx) {}

    /// Called when the user asks to close the window (its close button, or Cmd+Q / Quit in the Dock
    /// on macOS). Return `true` to allow it (the default) or `false` to keep the window open; the app
    /// can close it later with [`Cx::request_close`].
    fn close_requested(&mut self, _cx: &mut Cx) -> bool {
        true
    }

    /// Called on the UI thread after the [`Cx::waker`] was woken; see
    /// [`View::woken`](crate::View::woken). A new frame is asked for afterwards. Does nothing by default.
    fn woken(&mut self, _cx: &mut Cx) {}

    /// Called when a frame is needed.
    fn scene(&mut self, cx: &mut Cx) -> Scene;
}

/// What other threads or the system can wake the event loop with.
#[derive(Clone, Copy, Debug)]
pub(crate) enum UserEvent {
    DisplayOptionsChanged,
    /// The app was asked to quit without a window event (Cmd+Q, Dock > Quit).
    QuitRequested,
    /// [`Cx::waker`] was woken.
    Woken,
}

/// How a window looks regardless of the system's light or dark setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    /// Follow the system (the default).
    #[default]
    System,
    Dark,
    Light,
}

/// The blur-and-tint recipe of the window's vibrancy (macOS `NSVisualEffectMaterial`); see
/// [`WindowOptions::vibrancy_material`]. Materials other than the first two adapt to the window's
/// [`Appearance`]: with `Dark` they give a dark translucent glass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Material {
    /// The default: the light, nearly opaque backdrop used behind a window's content.
    #[default]
    UnderWindowBackground,
    /// A dark translucent heads-up-display panel, dark whatever the appearance.
    HudWindow,
    Sidebar,
    Popover,
    Menu,
    FullScreenUI,
    UnderPageBackground,
    Titlebar,
}

/// How the window is opened.
#[derive(Clone, Debug)]
pub struct WindowOptions {
    pub title: String,
    /// Initial size in logical pixels.
    pub size: (f32, f32),
    /// The smallest size the user can resize to.
    pub min_size: Option<(f32, f32)>,
    /// A window whose unpainted (clear) parts show what is behind it; pair with a `Scene` background of
    /// `None` or a translucent color.
    pub transparent: bool,
    /// macOS: hide the title and make the titlebar transparent, letting the content fill the whole window
    /// (the traffic-light buttons float over it). Ignored elsewhere.
    pub transparent_titlebar: bool,
    /// macOS: where to put the traffic-light buttons, as (x from the left, y from the top) in logical
    /// pixels. Ignored elsewhere.
    pub traffic_lights: Option<(f32, f32)>,
    /// macOS: blur what is behind the window (NSVisualEffectView); needs `transparent`. Ignored elsewhere.
    pub vibrancy: bool,
    /// macOS: the vibrancy recipe; see [`Material`]. Needs `vibrancy`. Ignored elsewhere.
    pub vibrancy_material: Material,
    /// macOS and Windows: force a light or dark window, whatever the system setting. This decides how the
    /// title bar and the macOS vibrancy material are tinted and what [`Cx::system_theme`] reports.
    /// Ignored elsewhere.
    pub appearance: Appearance,
    /// macOS: deliver every mouse and pen movement instead of letting AppKit merge them to one per
    /// frame, so [`Cx::pointer_samples`] holds the device's full-rate samples. Costs more events.
    /// Applies to the whole app. Ignored elsewhere; Windows always delivers every pen movement.
    pub raw_pointer_samples: bool,
}

impl WindowOptions {
    pub fn new(title: impl Into<String>) -> Self {
        WindowOptions {
            title: title.into(),
            size: (900., 600.),
            min_size: None,
            transparent: false,
            transparent_titlebar: false,
            traffic_lights: None,
            vibrancy: false,
            vibrancy_material: Material::UnderWindowBackground,
            appearance: Appearance::System,
            raw_pointer_samples: false,
        }
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = (width, height);
        self
    }

    pub fn min_size(mut self, width: f32, height: f32) -> Self {
        self.min_size = Some((width, height));
        self
    }

    pub fn transparent(mut self, transparent: bool) -> Self {
        self.transparent = transparent;
        self
    }

    pub fn transparent_titlebar(mut self, on: bool) -> Self {
        self.transparent_titlebar = on;
        self
    }

    pub fn traffic_lights(mut self, x: f32, y: f32) -> Self {
        self.traffic_lights = Some((x, y));
        self
    }

    pub fn vibrancy(mut self, on: bool) -> Self {
        self.vibrancy = on;
        self
    }

    pub fn vibrancy_material(mut self, material: Material) -> Self {
        self.vibrancy_material = material;
        self
    }

    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = appearance;
        self
    }

    pub fn raw_pointer_samples(mut self, on: bool) -> Self {
        self.raw_pointer_samples = on;
        self
    }
}

/// Opens a window titled `title` and runs `app` until the window is closed.
pub fn run(title: &str, app: impl App) -> Result<()> {
    run_with(WindowOptions::new(title), app)
}

/// Opens a window as described by `options` and runs `app` until the window is closed.
pub fn run_with(options: WindowOptions, app: impl App) -> Result<()> {
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(err("create event loop"))?;
    let proxy = event_loop.create_proxy();
    let mut shell = Shell {
        options,
        app,
        window: None,
        renderer: None,
        shaper: Shaper::new(),
        modifiers: Modifiers::default(),
        cursor: (0., 0.),
        last_click: None,
        wake_at: None,
        failure: None,
        waker: {
            // `Mutex`: winit's proxy is not `Sync` on every platform.
            let proxy = Mutex::new(proxy.clone());
            UiWaker::new(move || {
                // Fails only once the event loop is gone, when there is no one left to tell.
                if let Ok(proxy) = proxy.lock() {
                    let _ = proxy.send_event(UserEvent::Woken);
                }
            })
        },
        proxy,
        exit_requested: false,
        system_events: None,
        trace: std::env::var_os("GYEOL_TRACE_REDRAW").map(|_| RedrawTrace {
            since: Instant::now(),
            asked: [0; 5],
            drawn: 0,
            skipped: 0,
        }),
        pen: None,
        touch: Default::default(),
        dropped: Vec::new(),
        files_hovered: false,
    };
    event_loop
        .run_app(&mut shell)
        .map_err(err("run event loop"))?;
    match shell.failure {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Clicks closer together than this in time and space count as a multi-click.
const MULTI_CLICK_TIME: Duration = Duration::from_millis(500);
const MULTI_CLICK_DISTANCE: f32 = 5.;
/// How long to wait before trying again when no frame could be acquired (surface reconfigured or timed out).
const RETRY_AFTER: Duration = Duration::from_millis(50);

/// Why a redraw was asked for, for [`RedrawTrace`].
#[derive(Clone, Copy)]
enum Why {
    Event,
    Resize,
    Timer,
    Retry,
    Start,
}

/// `GYEOL_TRACE_REDRAW=1` prints once a second how many frames were drawn or skipped and who asked
/// for them. Frames nobody here asked for ("unasked") come from the window system itself.
struct RedrawTrace {
    since: Instant,
    asked: [u32; 5],
    drawn: u32,
    skipped: u32,
}

impl RedrawTrace {
    fn report(&mut self) {
        if self.since.elapsed() < Duration::from_secs(1) {
            return;
        }
        let asked: u32 = self.asked.iter().sum();
        let a = self.asked;
        eprintln!(
            "[gyeol] frames/s: drawn {} skipped {} | asked: event {} resize {} timer {} retry {} start {} | unasked {}",
            self.drawn,
            self.skipped,
            a[0],
            a[1],
            a[2],
            a[3],
            a[4],
            (self.drawn + self.skipped).saturating_sub(asked)
        );
        *self = RedrawTrace {
            since: Instant::now(),
            asked: [0; 5],
            drawn: 0,
            skipped: 0,
        };
    }
}

/// Asks the window for a redraw.
fn ask(trace: &mut Option<RedrawTrace>, window: &Window, why: Why) {
    if let Some(t) = trace {
        t.asked[why as usize] += 1;
    }
    window.request_redraw();
}

struct Shell<A: App> {
    options: WindowOptions,
    app: A,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    shaper: Shaper,
    modifiers: Modifiers,
    cursor: (f32, f32),
    last_click: Option<(Instant, (f32, f32), MouseButton, u32)>,
    wake_at: Option<Instant>,
    failure: Option<crate::Error>,
    /// Wakes the event loop from outside it (a system notification) so it can deliver an event.
    proxy: winit::event_loop::EventLoopProxy<UserEvent>,
    /// What [`Cx::waker`] hands out.
    waker: Arc<UiWaker>,
    /// Set when the app asked to close (`Cx::request_close`); the loop exits once the event is done.
    exit_requested: bool,
    /// Keeps the subscriptions to system events alive for as long as the shell runs.
    system_events: Option<crate::os::SystemEvents>,
    trace: Option<RedrawTrace>,
    pen: Option<crate::os::PenInput>,
    touch: crate::pointer::TouchPointer,
    /// Files of the drop in progress; winit reports them one by one, delivered together in `about_to_wait`.
    dropped: Vec<std::path::PathBuf>,
    files_hovered: bool,
}

impl<A: App> Shell<A> {
    /// Hands `event` to the app, then draws a new frame.
    fn dispatch(&mut self, event: Event) {
        // Pen data the platform saw for this pointer event.
        let (samples, current) = match (&event, self.pen.as_mut()) {
            (
                Event::MouseMoved { pos }
                | Event::MousePressed { pos, .. }
                | Event::MouseReleased { pos, .. },
                Some(pen),
            ) => pen.take(*pos),
            _ => (Vec::new(), None),
        };
        self.dispatch_with(event, samples, current);
    }

    /// [`Shell::dispatch`] with the pointer readings that belong to `event`.
    fn dispatch_with(
        &mut self,
        event: Event,
        samples: Vec<PointerSample>,
        current: Option<PointerSample>,
    ) {
        let (Some(window), Some(renderer)) = (self.window.as_ref(), self.renderer.as_ref()) else {
            return;
        };
        let platform = WindowPlatform(window, &self.waker);
        let mut cx = Cx::new(
            &mut self.shaper,
            self.modifiers,
            renderer.logical_size(),
            window.scale_factor() as f32,
            &platform,
            &mut self.wake_at,
        )
        .with_pointer(samples, current);
        self.app.event(event, &mut cx);
        self.exit_requested |= cx.close;
        ask(&mut self.trace, window, Why::Event);
    }

    /// Lets the app take in what background threads produced, then draws a new frame. A hidden window
    /// skips that frame and draws the newest state when it is visible again.
    fn woken(&mut self) {
        let (Some(window), Some(renderer)) = (self.window.as_ref(), self.renderer.as_ref()) else {
            return;
        };
        let platform = WindowPlatform(window, &self.waker);
        let mut cx = Cx::new(
            &mut self.shaper,
            self.modifiers,
            renderer.logical_size(),
            window.scale_factor() as f32,
            &platform,
            &mut self.wake_at,
        );
        self.app.woken(&mut cx);
        self.exit_requested |= cx.close;
        ask(&mut self.trace, window, Why::Event);
    }

    /// The window's close button or a quit command: exit unless the app says no.
    fn close_requested(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(window), Some(renderer)) = (self.window.as_ref(), self.renderer.as_ref()) else {
            return event_loop.exit();
        };
        let platform = WindowPlatform(window, &self.waker);
        let mut cx = Cx::new(
            &mut self.shaper,
            self.modifiers,
            renderer.logical_size(),
            window.scale_factor() as f32,
            &platform,
            &mut self.wake_at,
        );
        let allowed = self.app.close_requested(&mut cx);
        if allowed || cx.close {
            event_loop.exit();
        } else {
            // The app may have changed state to show a confirmation.
            ask(&mut self.trace, window, Why::Event);
        }
    }

    /// Delivers what a touch makes the mouse do, with the pen's reading if a pen caused it.
    fn touched(&mut self, actions: Vec<TouchAction>, sample: Option<PointerSample>) {
        let button = MouseButton::Left;
        for (action, samples, current) in with_readings(actions, sample) {
            let event = match action {
                // Not `self.cursor`: the mouse is still where it was, and its wheel and buttons go there.
                TouchAction::Move(pos) => Event::MouseMoved { pos },
                TouchAction::Press(pos) => Event::MousePressed {
                    button,
                    pos,
                    click_count: self.click_count(button, pos),
                },
                TouchAction::Release(pos) => Event::MouseReleased { button, pos },
            };
            self.dispatch_with(event, samples, current);
        }
    }

    fn click_count(&mut self, button: MouseButton, at: (f32, f32)) -> u32 {
        let now = Instant::now();
        let count = match self.last_click {
            Some((when, pos, b, count))
                if b == button
                    && now.duration_since(when) < MULTI_CLICK_TIME
                    && (pos.0 - at.0).abs() < MULTI_CLICK_DISTANCE
                    && (pos.1 - at.1).abs() < MULTI_CLICK_DISTANCE =>
            {
                count + 1
            }
            _ => 1,
        };
        self.last_click = Some((now, at, button, count));
        count
    }
}

impl<A: App> ApplicationHandler<UserEvent> for Shell<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let mut attributes = Window::default_attributes()
            .with_title(self.options.title.as_str())
            .with_transparent(self.options.transparent)
            .with_inner_size(LogicalSize::new(self.options.size.0, self.options.size.1));
        if let Some((w, h)) = self.options.min_size {
            attributes = attributes.with_min_inner_size(LogicalSize::new(w, h));
        }
        attributes = crate::os::window_attributes(attributes, &self.options);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => {
                self.failure = Some(crate::Error(format!("create window: {e}")));
                event_loop.exit();
                return;
            }
        };
        match Renderer::new(window.clone(), self.options.transparent) {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(e) => {
                self.failure = Some(e);
                event_loop.exit();
                return;
            }
        }
        crate::os::window_created(&window, &self.options);
        self.pen = Some(crate::os::PenInput::install(
            &window,
            self.options.raw_pointer_samples,
        ));
        let proxy = self.proxy.clone();
        self.system_events = Some(crate::os::SystemEvents::install(move |event| {
            let _ = proxy.send_event(event);
        }));
        ask(&mut self.trace, &window, Why::Start);
        self.window = Some(window);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::DisplayOptionsChanged => self.dispatch(Event::DisplayOptionsChanged),
            UserEvent::QuitRequested => self.close_requested(event_loop),
            // Only here to wake the loop; `about_to_wait` delivers. winit (macOS) drains user events
            // until none is left, so calling `woken` here, where it may wake again, never returns.
            UserEvent::Woken => {}
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let (Some(window), Some(renderer)) = (self.window.clone(), self.renderer.as_mut()) else {
            return;
        };
        let scale = window.scale_factor() as f32;
        match event {
            WindowEvent::CloseRequested => self.close_requested(event_loop),
            WindowEvent::Resized(size) => {
                crate::os::window_resized(&window, &self.options);
                renderer.resize(size, scale);
                ask(&mut self.trace, &window, Why::Resize);
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                renderer.resize(window.inner_size(), scale);
                ask(&mut self.trace, &window, Why::Resize);
            }
            WindowEvent::RedrawRequested => {
                // Get the frame first: a window that cannot show one (hidden, minimized, screen locked)
                // costs nothing, instead of a full layout per redraw request that is thrown away.
                let frame = match renderer.acquire() {
                    Acquired::Ready(frame) => frame,
                    Acquired::Hidden => {
                        // `woken` may measure text; while hidden no frame lets go of it, so do it here.
                        self.shaper.begin_frame();
                        self.shaper.end_frame();
                        if let Some(t) = &mut self.trace {
                            t.skipped += 1;
                            t.report();
                        }
                        return;
                    }
                    Acquired::Retry => {
                        // Not a redraw request of its own, or a surface that keeps failing would spin.
                        let at = Instant::now() + RETRY_AFTER;
                        self.wake_at = Some(self.wake_at.map_or(at, |w| w.min(at)));
                        if let Some(t) = &mut self.trace {
                            t.skipped += 1;
                            t.asked[Why::Retry as usize] += 1;
                            t.report();
                        }
                        return;
                    }
                };
                self.shaper.begin_frame();
                let platform = WindowPlatform(&window, &self.waker);
                let mut cx = Cx::new(
                    &mut self.shaper,
                    self.modifiers,
                    renderer.logical_size(),
                    scale,
                    &platform,
                    &mut self.wake_at,
                );
                let scene = self.app.scene(&mut cx);
                renderer.render_acquired(frame, &scene, &mut self.shaper);
                self.shaper.end_frame();
                if let Some(t) = &mut self.trace {
                    t.drawn += 1;
                    t.report();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                // winit also reports a change of which side (left or right) is held; the app only cares
                // about the set, so `modifiers_event` drops those.
                if let Some(event) = modifiers_event(&mut self.modifiers, modifiers(m.state())) {
                    self.dispatch(event);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32 / scale, position.y as f32 / scale);
                self.dispatch(Event::MouseMoved { pos: self.cursor });
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let button = mouse_button(button);
                let pos = self.cursor;
                match state {
                    ElementState::Pressed => {
                        let click_count = self.click_count(button, pos);
                        self.dispatch(Event::MousePressed {
                            button,
                            pos,
                            click_count,
                        });
                    }
                    ElementState::Released => self.dispatch(Event::MouseReleased { button, pos }),
                }
            }
            WindowEvent::Touch(t) if crate::os::TOUCH_AS_MOUSE => {
                let pos = (t.location.x as f32 / scale, t.location.y as f32 / scale);
                let sample = self.pen.as_mut().and_then(|pen| pen.touch(&t, pos));
                let actions = self.touch.touch(t.id, t.phase, pos, Instant::now());
                self.touched(actions, sample);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let delta = match delta {
                    MouseScrollDelta::LineDelta(x, y) => ScrollDelta::Lines(x, y),
                    MouseScrollDelta::PixelDelta(p) => {
                        ScrollDelta::Pixels(p.x as f32 / scale, p.y as f32 / scale)
                    }
                };
                let pos = self.cursor;
                self.dispatch(Event::Scroll { delta, pos });
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let key = key(&event.logical_key);
                let physical = physical_key(&event.physical_key);
                match event.state {
                    ElementState::Pressed => {
                        let text = event
                            .text
                            .as_deref()
                            .filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
                            .map(str::to_string);
                        self.dispatch(Event::KeyDown {
                            key,
                            physical,
                            text,
                            repeat: event.repeat,
                        });
                    }
                    ElementState::Released => self.dispatch(Event::KeyUp { key, physical }),
                }
            }
            WindowEvent::Ime(ime) => match ime {
                WinitIme::Preedit(text, cursor) => {
                    self.dispatch(Event::Ime(Ime::Preedit { text, cursor }))
                }
                WinitIme::Commit(text) => self.dispatch(Event::Ime(Ime::Commit(text))),
                WinitIme::Enabled | WinitIme::Disabled => {}
            },
            // Frames are skipped while the window is hidden; draw as soon as it is visible again.
            WindowEvent::Occluded(false) => ask(&mut self.trace, &window, Why::Event),
            WindowEvent::HoveredFile(_) => {
                if !self.files_hovered {
                    self.files_hovered = true;
                    self.dispatch(Event::FilesHovered(true));
                }
            }
            WindowEvent::HoveredFileCancelled => {
                if std::mem::take(&mut self.files_hovered) {
                    self.dispatch(Event::FilesHovered(false));
                }
            }
            WindowEvent::DroppedFile(path) => {
                if std::mem::take(&mut self.files_hovered) {
                    self.dispatch(Event::FilesHovered(false));
                }
                self.dropped.push(path);
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    // The end of a contact may go to whatever took the focus (a dialog, say).
                    let actions = self.touch.cancel();
                    self.touched(actions, None);
                }
                self.dispatch(Event::FocusChanged(focused));
            }
            WindowEvent::ThemeChanged(theme) => {
                self.dispatch(Event::ThemeChanged(system_theme(theme)))
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // At most once per turn of the loop, so input, frames and quitting get their turn in between.
        // Before the exit check: `woken` may ask to close.
        let waker = self.waker.clone();
        waker.deliver(|| self.woken());
        if self.exit_requested {
            event_loop.exit();
        }
        if !self.dropped.is_empty() {
            let files = std::mem::take(&mut self.dropped);
            self.dispatch(Event::FilesDropped(files));
        }
        match self.wake_at {
            Some(at) if Instant::now() >= at => {
                self.wake_at = None;
                if let Some(window) = &self.window {
                    ask(&mut self.trace, window, Why::Timer);
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn mouse_button(button: winit::event::MouseButton) -> MouseButton {
    use winit::event::MouseButton as W;
    match button {
        W::Left => MouseButton::Left,
        W::Right => MouseButton::Right,
        W::Middle => MouseButton::Middle,
        W::Back => MouseButton::Other(3),
        W::Forward => MouseButton::Other(4),
        W::Other(n) => MouseButton::Other(n),
    }
}

fn modifiers(state: ModifiersState) -> Modifiers {
    Modifiers {
        shift: state.shift_key(),
        ctrl: state.control_key(),
        alt: state.alt_key(),
        logo: state.super_key(),
    }
}

/// Every [`KeyCode`] and the winit key code it comes from. The names are the same on both sides. Handed to a
/// macro so the conversion and its test cannot disagree about the list.
macro_rules! key_codes {
    ($macro:ident) => {
        $macro! {
        KeyA KeyB KeyC KeyD KeyE KeyF KeyG KeyH KeyI KeyJ KeyK KeyL KeyM KeyN KeyO KeyP KeyQ KeyR KeyS KeyT KeyU
        KeyV KeyW KeyX KeyY KeyZ Digit0 Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Backquote
        Backslash BracketLeft BracketRight Comma Equal Minus Period Quote Semicolon Slash IntlBackslash IntlRo
        IntlYen Backspace CapsLock ContextMenu Enter Space Tab Escape ShiftLeft ShiftRight ControlLeft
        ControlRight AltLeft AltRight SuperLeft SuperRight Fn Lang1 Lang2 Convert NonConvert KanaMode ArrowLeft
        ArrowRight ArrowUp ArrowDown Home End PageUp PageDown Insert Delete Help NumLock Numpad0 Numpad1 Numpad2
        Numpad3 Numpad4 Numpad5 Numpad6 Numpad7 Numpad8 Numpad9 NumpadAdd NumpadSubtract NumpadMultiply
        NumpadDivide NumpadDecimal NumpadEnter NumpadEqual NumpadComma PrintScreen ScrollLock Pause F1 F2 F3 F4
        F5 F6 F7 F8 F9 F10 F11 F12 F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24
        }
    };
}

fn physical_key(key: &WinitPhysicalKey) -> PhysicalKey {
    macro_rules! convert {
        ($($name:ident)*) => {
            match key {
                $(WinitPhysicalKey::Code(WinitKeyCode::$name) => PhysicalKey::Code(KeyCode::$name),)*
                // Keys outside the list, and keys the system could not name.
                _ => PhysicalKey::Unidentified,
            }
        };
    }
    key_codes!(convert)
}

fn key(key: &WinitKey) -> Key {
    match key {
        WinitKey::Character(s) => Key::Char(s.to_string()),
        WinitKey::Named(named) => match named {
            WinitNamedKey::Space => Key::Char(" ".into()),
            WinitNamedKey::Enter => Key::Named(NamedKey::Enter),
            WinitNamedKey::Escape => Key::Named(NamedKey::Escape),
            WinitNamedKey::Backspace => Key::Named(NamedKey::Backspace),
            WinitNamedKey::Delete => Key::Named(NamedKey::Delete),
            WinitNamedKey::Tab => Key::Named(NamedKey::Tab),
            WinitNamedKey::ArrowLeft => Key::Named(NamedKey::ArrowLeft),
            WinitNamedKey::ArrowRight => Key::Named(NamedKey::ArrowRight),
            WinitNamedKey::ArrowUp => Key::Named(NamedKey::ArrowUp),
            WinitNamedKey::ArrowDown => Key::Named(NamedKey::ArrowDown),
            WinitNamedKey::Home => Key::Named(NamedKey::Home),
            WinitNamedKey::End => Key::Named(NamedKey::End),
            WinitNamedKey::PageUp => Key::Named(NamedKey::PageUp),
            WinitNamedKey::PageDown => Key::Named(NamedKey::PageDown),
            WinitNamedKey::Insert => Key::Named(NamedKey::Insert),
            WinitNamedKey::PrintScreen => Key::Named(NamedKey::PrintScreen),
            WinitNamedKey::ContextMenu => Key::Named(NamedKey::ContextMenu),
            WinitNamedKey::Pause => Key::Named(NamedKey::Pause),
            WinitNamedKey::ScrollLock => Key::Named(NamedKey::ScrollLock),
            WinitNamedKey::F1 => Key::Named(NamedKey::F1),
            WinitNamedKey::F2 => Key::Named(NamedKey::F2),
            WinitNamedKey::F3 => Key::Named(NamedKey::F3),
            WinitNamedKey::F4 => Key::Named(NamedKey::F4),
            WinitNamedKey::F5 => Key::Named(NamedKey::F5),
            WinitNamedKey::F6 => Key::Named(NamedKey::F6),
            WinitNamedKey::F7 => Key::Named(NamedKey::F7),
            WinitNamedKey::F8 => Key::Named(NamedKey::F8),
            WinitNamedKey::F9 => Key::Named(NamedKey::F9),
            WinitNamedKey::F10 => Key::Named(NamedKey::F10),
            WinitNamedKey::F11 => Key::Named(NamedKey::F11),
            WinitNamedKey::F12 => Key::Named(NamedKey::F12),
            WinitNamedKey::F13 => Key::Named(NamedKey::F13),
            WinitNamedKey::F14 => Key::Named(NamedKey::F14),
            WinitNamedKey::F15 => Key::Named(NamedKey::F15),
            WinitNamedKey::F16 => Key::Named(NamedKey::F16),
            WinitNamedKey::F17 => Key::Named(NamedKey::F17),
            WinitNamedKey::F18 => Key::Named(NamedKey::F18),
            WinitNamedKey::F19 => Key::Named(NamedKey::F19),
            WinitNamedKey::F20 => Key::Named(NamedKey::F20),
            WinitNamedKey::F21 => Key::Named(NamedKey::F21),
            WinitNamedKey::F22 => Key::Named(NamedKey::F22),
            WinitNamedKey::F23 => Key::Named(NamedKey::F23),
            WinitNamedKey::F24 => Key::Named(NamedKey::F24),
            _ => Key::Other,
        },
        _ => Key::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakes_before_delivery_notify_once_and_a_wake_after_taking_notifies_again() {
        let (sent, notified) = std::sync::mpsc::channel();
        let waker = UiWaker::new(move || {
            let _ = sent.send(());
        });
        let handle = Waker::from(waker.clone());
        handle.wake_by_ref();
        handle.wake_by_ref();
        assert_eq!(notified.try_iter().count(), 1);
        assert!(waker.deliver(|| {}));
        assert!(!waker.deliver(|| panic!("nothing woke it")));
        handle.wake_by_ref();
        assert_eq!(notified.try_iter().count(), 1);
    }

    #[test]
    fn a_wake_made_during_delivery_is_left_for_the_next_one() {
        let waker = UiWaker::new(|| {});
        Waker::from(waker.clone()).wake();
        let mut runs = 0;
        assert!(waker.deliver(|| {
            runs += 1;
            Waker::from(waker.clone()).wake();
        }));
        assert_eq!(runs, 1);
        assert!(waker.deliver(|| {}));
    }

    #[test]
    fn function_and_system_keys_are_named_instead_of_other() {
        macro_rules! maps {
            ($($name:ident)*) => {$(
                assert_eq!(
                    key(&WinitKey::Named(WinitNamedKey::$name)),
                    Key::Named(NamedKey::$name),
                    stringify!($name)
                );
            )*};
        }
        maps!(Insert PrintScreen ContextMenu Pause ScrollLock);
        maps!(F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24);
    }

    #[test]
    fn every_listed_winit_key_code_maps_to_the_same_named_key_code() {
        macro_rules! maps {
            ($($name:ident)*) => {
                $(assert_eq!(
                    physical_key(&WinitPhysicalKey::Code(WinitKeyCode::$name)),
                    PhysicalKey::Code(KeyCode::$name),
                    stringify!($name)
                );)*
                // No wildcard: adding a `KeyCode` without listing it in `key_codes!` stops this compiling.
                for code in [$(KeyCode::$name),*] {
                    match code {
                        $(KeyCode::$name => {})*
                    }
                }
            };
        }
        key_codes!(maps);
    }

    #[test]
    fn winit_keys_outside_the_list_and_native_codes_are_unidentified() {
        use winit::keyboard::NativeKeyCode;
        for code in [
            WinitKeyCode::MediaPlayPause,
            WinitKeyCode::AudioVolumeUp,
            WinitKeyCode::F25,
            WinitKeyCode::NumpadParenLeft,
        ] {
            assert_eq!(
                physical_key(&WinitPhysicalKey::Code(code)),
                PhysicalKey::Unidentified,
                "{code:?}"
            );
        }
        assert_eq!(
            physical_key(&WinitPhysicalKey::Unidentified(NativeKeyCode::MacOS(0x7f))),
            PhysicalKey::Unidentified
        );
    }

    #[test]
    fn left_and_right_modifier_keys_are_told_apart() {
        let code = |c| physical_key(&WinitPhysicalKey::Code(c));
        assert_ne!(
            code(WinitKeyCode::ShiftLeft),
            code(WinitKeyCode::ShiftRight)
        );
        assert_eq!(
            code(WinitKeyCode::SuperRight),
            PhysicalKey::Code(KeyCode::SuperRight)
        );
        // The logical key still does not name them: only the position does.
        assert_eq!(key(&WinitKey::Named(WinitNamedKey::Shift)), Key::Other);
    }

    #[test]
    fn modifier_keys_stay_other_because_modifiers_changed_reports_them() {
        assert_eq!(key(&WinitKey::Named(WinitNamedKey::Shift)), Key::Other);
        assert_eq!(key(&WinitKey::Named(WinitNamedKey::Control)), Key::Other);
    }

    #[test]
    fn winit_modifier_state_maps_to_each_modifier() {
        assert_eq!(modifiers(ModifiersState::empty()), Modifiers::default());
        let all = ModifiersState::SHIFT
            | ModifiersState::CONTROL
            | ModifiersState::ALT
            | ModifiersState::SUPER;
        assert_eq!(
            modifiers(all),
            Modifiers {
                shift: true,
                ctrl: true,
                alt: true,
                logo: true
            }
        );
        assert_eq!(
            modifiers(ModifiersState::SUPER),
            Modifiers {
                logo: true,
                ..Default::default()
            }
        );
    }
}
