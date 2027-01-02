//! The high-level way to write an app: implement [`View`] for your state and call [`run_view`].
use crate::{
    element::{Cursor, Element, MouseEvent},
    error::Result,
    event::{Event, Key, MouseButton, NamedKey, ScrollDelta},
    layout::{self, Capture, Laid, ScrollStore},
    list::ScrollInfo,
    scene::{Color, Scene},
    shell::{App, Cx, WindowOptions, run_with},
};

/// How far one notch of a mouse wheel scrolls, in logical pixels.
const LINE_SCROLL: f32 = 40.;

/// An app whose whole UI is a function of its state.
pub trait View: Sized + 'static {
    /// Describes the UI for the current state. Called once per frame.
    fn view(&self, cx: &mut Cx) -> Element<Self>;

    /// Called for every input event after the elements' own handlers have had their say. This is
    /// where keyboard and input-method events arrive; the app decides which widget they belong to.
    fn event(&mut self, _event: &Event, _cx: &mut Cx) {}

    /// Called at the start of every frame, right before [`View::view`], with the frame's time. Advance
    /// time-based state here (an animation, a playing clip) and call
    /// [`cx.request_redraw_after`](Cx::request_redraw_after) to be called again; nothing redraws on its
    /// own while no event arrives and no request is pending. Does nothing by default.
    fn tick(&mut self, _now: std::time::Instant, _cx: &mut Cx) {}

    /// Called on the UI thread after the [`Cx::waker`] was woken, typically by a background thread that
    /// has sent something over a channel. Receive it here, not in [`View::tick`] or [`View::view`]: those
    /// run only when a frame is drawn, and a covered or minimized window or a locked screen draws none.
    /// A frame is asked for afterwards; a hidden window draws the newest state once it is visible again.
    /// Does nothing by default.
    ///
    /// While the window is hidden, [`Cx::waker`] and [`Cx::scroll_to_end`] work as usual,
    /// [`Cx::request_redraw_after`] draws nothing and so calls no `tick` (have the background thread wake
    /// again instead), sizes and scroll positions are those of the last drawn frame, and dialogs such as
    /// [`Cx::pick_file`] are not held back: they open and block the UI thread.
    fn woken(&mut self, _cx: &mut Cx) {}

    /// Called when the user asks to close the window: its close button, or Cmd+Q and the Dock's Quit
    /// on macOS. Return `true` to allow it (the default) or `false` to keep the window open, for
    /// example while showing a "save changes?" prompt; close later with [`Cx::request_close`].
    fn close_requested(&mut self, _cx: &mut Cx) -> bool {
        true
    }

    /// The window's background color, behind everything.
    fn background(&self) -> Color {
        Color::hex(0xffffff)
    }
}

/// Opens a window titled `title` showing `state`'s [`View`] until it is closed.
pub fn run_view<S: View>(title: &str, state: S) -> Result<()> {
    run_view_with(WindowOptions::new(title), state)
}

/// Like [`run_view`], with control over the window's size.
pub fn run_view_with<S: View>(options: WindowOptions, state: S) -> Result<()> {
    run_with(options, Host::new(state))
}

pub(crate) struct Host<S: View> {
    pub state: S,
    /// The last frame's layout, which mouse events are resolved against.
    laid: Option<Laid<S>>,
    mouse: (f32, f32),
    /// Whether the last cursor sent to the window was [`Cursor::None`]. Only then is it worth looking again
    /// after a frame: the layout may have moved the hidden element away from a mouse that did not move.
    cursor_hidden: bool,
    scroll: ScrollStore,
    /// Containers asked for their end since the last frame was laid out.
    ended: Vec<crate::element::ElementId>,
    /// Reveal requests whose container was not in the layout they were made against.
    reveals: Vec<(crate::element::ElementId, crate::scene::Rect)>,
    /// Rotations that are easing towards a new angle.
    rotations: layout::TransformStore,
    /// Where the left button went down, while it is held.
    press: Option<(f32, f32)>,
    /// The Tab stop with keyboard focus, and whether the keyboard (not the mouse) put it there.
    focus: Option<crate::element::ElementId>,
    focus_visible: bool,
    /// The element a click started on. Anonymous elements fall back to their bounds.
    pressed: Option<ClickTarget>,
    /// The span (its element and index in it) a click started on, if it has an id.
    pressed_span: Option<(ClickTarget, usize)>,
    /// The element a mouse press is being dragged from.
    captured: Option<(Capture, MouseButton, u32)>,
}

#[derive(Clone, Copy, PartialEq)]
enum ClickTarget {
    Id(crate::element::ElementId),
    Bounds(crate::scene::Rect),
}

fn click_target<S>(laid: &Laid<S>, index: usize) -> ClickTarget {
    match laid.key_of(index) {
        Capture::Id(id) => ClickTarget::Id(id),
        Capture::Index(..) => ClickTarget::Bounds(laid.bounds_of(index)),
    }
}

impl<S: View> Host<S> {
    /// Scroll positions and viewport sizes, for the app to build only what is visible and to reveal things.
    fn scroll_snapshot(&self) -> std::collections::HashMap<crate::element::ElementId, ScrollInfo> {
        let Some(laid) = &self.laid else {
            return Default::default();
        };
        laid.viewports()
            .map(|(id, viewport)| {
                (
                    id,
                    ScrollInfo {
                        offset: self.scroll_offset(id),
                        viewport: (viewport.w, viewport.h),
                        exact_width: laid.exact_width(id).unwrap_or(viewport.w),
                        max: laid.scroll_limits(id).map_or((0., 0.), |(_, max)| max),
                        origin: (viewport.x, viewport.y),
                    },
                )
            })
            .collect()
    }

    pub fn scroll_offset(&self, id: crate::element::ElementId) -> (f32, f32) {
        let stored = self.scroll.get(&id).copied().unwrap_or_default();
        // A container asked to follow its end is at infinity until layout finds where that is.
        let max = self
            .laid
            .as_ref()
            .and_then(|laid| laid.scroll_limits(id))
            .map_or((0., 0.), |(_, max)| max);
        (
            if stored.0.is_finite() {
                stored.0
            } else {
                max.0
            },
            if stored.1.is_finite() {
                stored.1
            } else {
                max.1
            },
        )
    }

    /// Takes the scroll requests the app made through `cx`: follow-the-end ones are recorded for the
    /// next layout to resolve (they need no layout of their own), reveals wait for [`Self::apply_reveals`].
    fn take_scroll_requests(&mut self, cx: &mut Cx) {
        for id in std::mem::take(&mut cx.scroll_ends) {
            self.scroll.entry(id).or_insert((0., 0.)).1 = f32::INFINITY;
            // A hidden window lays nothing out, so this is not emptied between calls of `woken`.
            if !self.ended.contains(&id) {
                self.ended.push(id);
            }
        }
        self.reveals.append(&mut cx.reveals);
    }

    /// Scrolls containers so the regions the app asked to reveal are visible, as far as the latest
    /// layout knows their container; a request for any other stays queued. Says whether anything was
    /// applied.
    fn apply_reveals(&mut self) -> bool {
        let Some(laid) = &self.laid else {
            return false;
        };
        let mut applied = false;
        for (id, region) in std::mem::take(&mut self.reveals) {
            let Some((viewport, max)) = laid.scroll_limits(id) else {
                self.reveals.push((id, region));
                continue;
            };
            applied = true;
            let entry = self.scroll.entry(id).or_insert((0., 0.));
            let reveal = |offset: f32, start: f32, len: f32, view: f32, max: f32| {
                let target = if start < offset {
                    start
                } else if start + len > offset + view {
                    start + len - view
                } else {
                    offset
                };
                // Not clamped to the old layout's end: content that grew this event (typing at the end of
                // a text field) is not laid out yet, and layout clamps the offset again anyway.
                let _ = max;
                target.max(0.)
            };
            entry.0 = reveal(entry.0, region.x, region.w, viewport.0, max.0);
            // A container asked for its end stays there vertically: the end wins over a reveal.
            if !self.ended.contains(&id) {
                entry.1 = reveal(entry.1, region.y, region.h, viewport.1, max.1);
            }
        }
        applied
    }

    #[cfg(test)]
    pub(crate) fn queued_reveals(&self) -> usize {
        self.reveals.len()
    }

    pub fn new(state: S) -> Self {
        Host {
            reveals: Vec::new(),
            ended: Vec::new(),
            state,
            laid: None,
            mouse: (0., 0.),
            cursor_hidden: false,
            scroll: ScrollStore::new(),
            rotations: layout::TransformStore::new(),
            press: None,
            focus: None,
            focus_visible: false,
            pressed: None,
            pressed_span: None,
            captured: None,
        }
    }
}

impl<S: View> App for Host<S> {
    fn event(&mut self, event: Event, cx: &mut Cx) {
        cx.scroll_info = self.scroll_snapshot();
        self.route(&event, cx);
        // Element routing may have moved a scroll container. Views that react to this event (for
        // example an infinite list loading near its end) need the post-scroll position, not the
        // previous frame's snapshot.
        cx.scroll_info = self.scroll_snapshot();
        self.state.event(&event, cx);
        self.take_scroll_requests(cx);
        self.apply_reveals();
    }

    fn close_requested(&mut self, cx: &mut Cx) -> bool {
        self.state.close_requested(cx)
    }

    fn woken(&mut self, cx: &mut Cx) {
        cx.scroll_info = self.scroll_snapshot();
        self.state.woken(cx);
        self.take_scroll_requests(cx);
        self.apply_reveals();
        // Reveals for containers not laid out yet wait for a frame, which a hidden window does not
        // draw: keep only the newest for each.
        let mut newest: Vec<(crate::element::ElementId, crate::scene::Rect)> = Vec::new();
        for (id, region) in self.reveals.drain(..) {
            newest.retain(|(other, _)| *other != id);
            newest.push((id, region));
        }
        self.reveals = newest;
    }

    fn scene(&mut self, cx: &mut Cx) -> Scene {
        cx.scroll_info = self.scroll_snapshot();
        let now = cx.now();
        self.state.tick(now, cx);
        let root = self.state.view(cx);
        // Scroll requests made while ticking or building the view apply to this frame's layout, which
        // clamps them to the content it now has (a log that grew in `tick` follows its end).
        self.take_scroll_requests(cx);
        self.apply_reveals();
        let (laid, scene, animating) = layout::layout_and_paint_at(
            root,
            cx.size(),
            layout::Interaction {
                mouse: self.mouse,
                press: self.press,
                focus_ring: self.focus.filter(|_| self.focus_visible),
            },
            self.state.background(),
            cx.shaper,
            &mut self.scroll,
            &mut self.rotations,
            now,
        );
        if animating {
            cx.request_redraw_after(std::time::Duration::from_millis(16));
        }
        // A view built against the width a container had in the previous layout is out of date when this
        // layout gave it another one (the first frame, a resize): draw once more with the new width.
        for (id, width) in std::mem::take(&mut cx.built_widths) {
            let now = laid.exact_width(id);
            let changed = match (now, width) {
                (Some(now), Some(then)) => (now - then).abs() > 0.01,
                (None, None) => false,
                _ => true,
            };
            if changed {
                cx.request_redraw_after(std::time::Duration::ZERO);
            }
        }
        // The mouse has not moved but the layout under it may have changed (a screen switch, a popup, a
        // scroll): a pointer that was hidden must not stay hidden over something that does not hide it.
        if self.cursor_hidden {
            let cursor = cursor_at(&laid, self.mouse, cx.shaper);
            if cursor != Cursor::None {
                self.cursor_hidden = false;
                cx.set_cursor(cursor);
            }
        }
        self.laid = Some(laid);
        // Followers of an end that this layout did not contain are not waiting for anything.
        self.scroll.retain(|_, offset| offset.1.is_finite());
        // A reveal for a container that only exists since this layout (it could not be placed before)
        // moves it now and gets its own frame; whatever still finds no container is dropped.
        if self.apply_reveals() {
            cx.request_redraw_after(std::time::Duration::ZERO);
        }
        self.reveals.clear();
        self.ended.clear();
        scene
    }
}

impl<S: View> Host<S> {
    /// Sends mouse and wheel events to the elements they are aimed at.
    fn route(&mut self, event: &Event, cx: &mut Cx) {
        let event = event.clone();
        let Some(laid) = &self.laid else { return };
        let modifiers = cx.modifiers;
        let (pointer, pointer_pressure, tilt) = cx.pointer_state(true);
        let (_, released_pressure, _) = cx.pointer_state(false);
        // `pressed`: whether a button is down at this event (a mouse reports 1 then, a pen its own pressure).
        let mouse_event =
            |i: usize, pos: (f32, f32), button: MouseButton, click_count: u32, pressed: bool| {
                let b = laid.bounds_of(i);
                let pressure = if pressed {
                    pointer_pressure
                } else {
                    released_pressure
                };
                MouseEvent {
                    pos,
                    local: (pos.0 - b.x, pos.1 - b.y),
                    size: (b.w, b.h),
                    button,
                    pointer,
                    pressure,
                    tilt,
                    click_count,
                    modifiers,
                }
            };
        match event {
            Event::MouseMoved { pos } => {
                self.mouse = pos;
                let cursor = cursor_at(laid, pos, cx.shaper);
                self.cursor_hidden = cursor == Cursor::None;
                cx.set_cursor(cursor);
                if let Some((capture, button, click_count)) = self.captured {
                    if let Some(i) = laid.resolve(capture) {
                        if let Some(handler) = laid.on_drag(i) {
                            handler(
                                &mut self.state,
                                cx,
                                mouse_event(i, pos, button, click_count, true),
                            );
                        }
                    }
                }
            }
            Event::MousePressed {
                button,
                pos,
                click_count,
            } => {
                for handler in laid.outside_handlers(pos) {
                    handler(&mut self.state, cx);
                }
                if button == MouseButton::Left {
                    self.pressed = laid.click_target(pos).map(|i| click_target(laid, i));
                    self.pressed_span = laid
                        .span_at(pos, cx.shaper)
                        .map(|(i, span, _)| (click_target(laid, i), span));
                    self.press = Some(pos);
                    // A click focuses the Tab stop under it (without the keyboard ring), or nothing.
                    self.focus = laid.focus_target(pos);
                    self.focus_visible = false;
                }
                if let Some(i) = laid.press_target(pos) {
                    if let Some(handler) = laid.on_mouse_down(i) {
                        handler(
                            &mut self.state,
                            cx,
                            mouse_event(i, pos, button, click_count, true),
                        );
                    }
                    if laid.captures(i) {
                        self.captured = Some((laid.key_of(i), button, click_count));
                    }
                }
            }
            Event::MouseReleased { button, pos } => {
                if let Some((capture, _, click_count)) =
                    self.captured.filter(|(_, b, _)| *b == button)
                {
                    self.captured = None;
                    if let Some(i) = laid.resolve(capture) {
                        if let Some(handler) = laid.on_mouse_up(i) {
                            handler(
                                &mut self.state,
                                cx,
                                mouse_event(i, pos, button, click_count, false),
                            );
                        }
                    }
                }
                if button == MouseButton::Left {
                    let span = laid.span_at(pos, cx.shaper);
                    let same_span = span.is_some_and(|(i, s, _)| {
                        Some((click_target(laid, i), s)) == self.pressed_span
                    });
                    let target = laid.click_target(pos);
                    // A click on a span is the span's, not the card or button around it.
                    if let Some((i, _, id)) = span.filter(|_| same_span)
                        && let Some(handler) = laid.on_span_click(i)
                    {
                        handler(&mut self.state, cx, id);
                    // A press that started on a span and ended elsewhere clicks nothing.
                    } else if self.pressed_span.is_none()
                        && target.is_some()
                        && target.map(|i| click_target(laid, i)) == self.pressed
                        && let Some(handler) = target.and_then(|i| laid.handler(i))
                    {
                        handler(&mut self.state, cx);
                    }
                    self.pressed = None;
                    self.pressed_span = None;
                    self.press = None;
                }
            }
            Event::KeyDown {
                key: Key::Named(NamedKey::Tab),
                ..
            } => {
                let order = laid.focus_order();
                let at = self.focus.and_then(|f| order.iter().position(|k| *k == f));
                let back = cx.modifiers.shift;
                let next = match (at, back) {
                    (Some(i), false) => (i + 1) % order.len(),
                    (Some(i), true) => (i + order.len() - 1) % order.len(),
                    (None, false) => 0,
                    (None, true) => order.len().saturating_sub(1),
                };
                if let Some(key) = order.get(next) {
                    self.focus = Some(*key);
                    self.focus_visible = true;
                }
            }
            Event::KeyDown {
                key, repeat: false, ..
            } if matches!(key, Key::Named(NamedKey::Enter)) || key == Key::Char(" ".into()) => {
                // A button the mouse focused shows no ring, so a key must not press it again unseen.
                let focus = self.focus.filter(|_| self.focus_visible);
                if let Some(handler) = focus.and_then(|f| laid.focus_click(f)) {
                    handler(&mut self.state, cx);
                }
            }
            // A hidden pointer must not outlive the focus: nothing else would show it again until the next move.
            Event::FocusChanged(false) => {
                self.cursor_hidden = false;
                cx.set_cursor(Cursor::Default);
            }
            Event::Scroll { delta, pos } => {
                let (dx, dy) = match delta {
                    ScrollDelta::Lines(x, y) => (x * LINE_SCROLL, y * LINE_SCROLL),
                    ScrollDelta::Pixels(x, y) => (x, y),
                };
                laid.scroll_by(pos, (dx, dy), &mut self.scroll);
            }
            _ => {}
        }
    }
}

/// The cursor at `pos`: the innermost element's, or the link's over a span that is clickable.
fn cursor_at<S>(laid: &Laid<S>, pos: (f32, f32), shaper: &mut crate::shaper::Shaper) -> Cursor {
    let cursor = laid.cursor_at(pos);
    let span = laid
        .span_at(pos, shaper)
        .filter(|_| cursor == Cursor::Default);
    match span {
        Some((element, span, _)) => laid.span_cursor(element, span),
        None => cursor,
    }
}

/// The window cursor that shows `c`.
pub(crate) fn cursor_icon(c: Cursor) -> winit::window::CursorIcon {
    match c {
        Cursor::Default => winit::window::CursorIcon::Default,
        Cursor::Pointer => winit::window::CursorIcon::Pointer,
        Cursor::Text => winit::window::CursorIcon::Text,
        Cursor::ResizeHorizontal => winit::window::CursorIcon::ColResize,
        Cursor::ResizeVertical => winit::window::CursorIcon::RowResize,
        Cursor::Grab => winit::window::CursorIcon::Grab,
        Cursor::Grabbing => winit::window::CursorIcon::Grabbing,
        Cursor::NotAllowed => winit::window::CursorIcon::NotAllowed,
        // Hidden through the window's cursor visibility, not an icon; this is only what stays under it.
        Cursor::None => winit::window::CursorIcon::Default,
    }
}
