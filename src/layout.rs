//! Turns an [`Element`] tree into positions (via taffy's flexbox) and a [`Scene`].
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use taffy::{TaffyTree, prelude::*, tree::LayoutOutput};

use crate::{
    element::{
        Align, Cursor, Direction, Element, ElementId, Handler, HoverStyle, Justify, Kind, Length,
        MouseHandler, Overflow, SpanHandler, Style,
    },
    rich::Span,
    scene::{
        BackdropBlur, Capped, Color, Gradient, MAX_GRADIENT_LAYERS, MAX_SHADOWS, Path, Quad, Rect,
        Scene, Shadow, Text, Transform,
    },
    shaper::{Font, LINE_HEIGHT, Shaper, TextStyle},
};

/// Text properties that flow down from ancestors to the text inside them.
#[derive(Clone, Copy)]
struct Inherited {
    color: Color,
    style: TextStyle,
    line_height: Option<f32>,
}

impl Default for Inherited {
    fn default() -> Self {
        Inherited {
            color: Color::hex(0x000000),
            style: TextStyle::new(14.),
            line_height: None,
        }
    }
}

const THUMB_WIDTH: f32 = 6.;
const THUMB_MIN: f32 = 24.;

/// Scroll positions of the elements that scroll, kept across frames.
pub(crate) type ScrollStore = HashMap<ElementId, (f32, f32)>;

/// The width text wraps at in a box laid out `width` wide: a hair more, so a line measured to exactly
/// that width is not pushed over by rounding. Measuring, drawing and hit testing must all wrap here,
/// with the box's width from before layout rounds it to whole pixels, or they disagree on the lines.
pub(crate) fn wrap_width(width: f32) -> f32 {
    width + 0.5
}

struct TextLeaf {
    content: String,
    /// Runs of a rich text (empty for plain text); `content` is their texts joined.
    spans: Vec<Span>,
    style: Font,
    wrap: bool,
}

impl TextLeaf {
    /// The size of its lines wrapped at `wrap` (none: only at line breaks).
    fn size(&self, shaper: &mut Shaper, wrap: Option<f32>) -> (f32, f32) {
        shaper.measure(&self.content, &self.spans, self.style, wrap)
    }

    fn first_line_width(&self, shaper: &mut Shaper) -> f32 {
        let (buffer, _) =
            shaper.buffer_and_fonts_wrapped(&self.content, &self.spans, self.style, None);
        buffer.layout_runs().next().map_or(0., |run| run.line_w)
    }
}

/// What turns, scales and shifts an element: `[rotation in degrees, scale, translate x, translate y]`.
type Pose = [f32; 4];

/// An eased change of an element's pose in flight.
pub(crate) struct TransformAnim {
    from: Pose,
    to: Pose,
    start: Instant,
}

/// Poses being eased, kept across frames by element id.
pub(crate) type TransformStore = HashMap<ElementId, TransformAnim>;

impl TransformAnim {
    fn value(&self, now: Instant, duration: Duration) -> Pose {
        let t = (now.saturating_duration_since(self.start).as_secs_f32()
            / duration.as_secs_f32().max(f32::EPSILON))
        .min(1.);
        let eased = t * t * (3. - 2. * t); // smoothstep: eases in and out
        std::array::from_fn(|k| self.from[k] + (self.to[k] - self.from[k]) * eased)
    }
}

/// The transform of an element with this pose and layout box: scale and turn about the center, then shift.
fn pose_transform([angle, scale, tx, ty]: Pose, bounds: Rect) -> Transform {
    let pivot = (bounds.x + bounds.w / 2., bounds.y + bounds.h / 2.);
    Transform::translation(tx, ty).then_after(&Transform::about(angle, scale, pivot))
}

/// What the pointer and keyboard are doing, for the states an element can be in.
#[derive(Clone, Copy, Default)]
pub(crate) struct Interaction {
    pub mouse: (f32, f32),
    /// Where the left button went down, while it is still down.
    pub press: Option<(f32, f32)>,
    /// The element whose `focus_visible` style applies.
    pub focus_ring: Option<ElementId>,
}

/// The state styles that apply to `node`, most important first: pressed, keyboard focus, hover.
fn layers<S>(node: &Node<S>, [pressed, focused, hovered]: [bool; 3]) -> [Option<&HoverStyle>; 3] {
    [
        pressed.then_some(&node.pressed),
        focused.then_some(&node.focus_visible),
        hovered.then_some(&node.hover),
    ]
}

/// The first of `layers` (most important first) that sets a value.
fn first<T>(layers: &[Option<&HoverStyle>], pick: impl Fn(&HoverStyle) -> Option<T>) -> Option<T> {
    layers.iter().flatten().find_map(|h| pick(h))
}

/// One laid-out element, in paint order (parents before their children).
pub(crate) struct Node<S> {
    pub bounds: Rect,
    parent: Option<usize>,
    background: Option<Color>,
    hover_background: Option<Color>,
    hover: HoverStyle,
    opacity: f32,
    /// Whether `text_color` was set on this element itself (descendants inherit it).
    explicit_text_color: bool,
    gradients: Capped<Gradient, MAX_GRADIENT_LAYERS>,
    shadows: Capped<Shadow, MAX_SHADOWS>,
    inset_shadows: Capped<Shadow, MAX_SHADOWS>,
    backdrop_blur: Option<BackdropBlur>,
    border_widths: [f32; 4],
    border_color: Color,
    radii: [f32; 4],
    rotate: f32,
    scale: f32,
    translate: (f32, f32),
    transform_transition: Option<Duration>,
    saturate: f32,
    pressed: HoverStyle,
    focus_visible: HoverStyle,
    /// This element or an ancestor is disabled.
    disabled: bool,
    /// Tab stop identity, for focusable elements that are not disabled.
    focus_key: Option<ElementId>,
    focusable: bool,
    /// How this element and its ancestors turn it, from layout space to the screen.
    transform: Transform,
    text: Option<(String, Font, Color)>,
    /// The runs of a rich text; `text` holds their joined content.
    spans: Vec<Span>,
    on_span_click: Option<SpanHandler<S>>,
    tooltip: Option<String>,
    text_wrap: bool,
    /// The width layout gave the element before rounding it to whole pixels; `bounds` has the rounded
    /// one.
    exact_width: f32,
    paths: Vec<Path>,
    /// A vector icon and the tint it inherited.
    icon: Option<(std::sync::Arc<crate::icon::IconData>, Color)>,
    /// A pixel image and how it is placed.
    image: Option<(crate::image::ImageBuffer, crate::image::ImageView)>,
    cursor: Cursor,
    on_click: Option<Handler<S>>,
    on_mouse_down: Option<MouseHandler<S>>,
    on_drag: Option<MouseHandler<S>>,
    on_mouse_up: Option<MouseHandler<S>>,
    on_mouse_down_outside: Option<Handler<S>>,
    overlay: bool,
    taffy_id: NodeId,
    // ---- overflow and scrolling
    id: Option<ElementId>,
    overflow: (Overflow, Overflow),
    /// Whether the wheel stops here instead of passing to the container around.
    scroll_contain: bool,
    scrollbar: Option<Color>,
    /// How far the content is scrolled, and the furthest it can go.
    scroll_offset: (f32, f32),
    scroll_max: (f32, f32),
    /// The area this element itself may paint in (set by ancestors that cut off their content).
    clip: Option<Rect>,
    /// Where children are positioned from (this element's top-left, moved by the scroll offset).
    content_origin: (f32, f32),
    /// The area children may paint in.
    child_clip: Option<Rect>,
}

impl<S> Node<S> {
    fn clips(&self) -> bool {
        self.overflow.0 != Overflow::Visible || self.overflow.1 != Overflow::Visible
    }

    fn scrolls(&self) -> (bool, bool) {
        (
            self.overflow.0 == Overflow::Scroll,
            self.overflow.1 == Overflow::Scroll,
        )
    }
}

/// A reference to an element that outlives one frame's layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Capture {
    Id(ElementId),
    /// Position in the arena, valid only while the tree keeps the same size.
    Index(usize, usize),
}

/// The result of laying out one frame: kept until the next frame so mouse input can be resolved
/// against what the user actually sees.
pub(crate) struct Laid<S> {
    nodes: Vec<Node<S>>,
    /// Node indices from the back to the front of the window: normal elements in tree order, then each
    /// overlay's subtree (overlays in tree order). Painting walks it forwards, hit-testing backwards.
    order: Vec<usize>,
}

impl<S> Laid<S> {
    /// The frontmost visible element under `pos` (content cut off by a scroll container does not count).
    fn topmost_at(&self, pos: (f32, f32)) -> Option<usize> {
        self.order.iter().rev().copied().find(|&i| {
            let n = &self.nodes[i];
            // Bounds are in layout space, so look where a turned element's point came from; clips are on screen.
            !n.disabled
                && n.bounds.contains(n.transform.unapply(pos))
                && n.clip.is_none_or(|c| c.contains(pos))
        })
    }

    /// The Tab stops in tree order.
    pub fn focus_order(&self) -> Vec<ElementId> {
        self.nodes.iter().filter_map(|n| n.focus_key).collect()
    }

    /// The Tab stop a press at `pos` lands on: the frontmost focusable element under it or an ancestor.
    pub fn focus_target(&self, pos: (f32, f32)) -> Option<ElementId> {
        self.chain(self.topmost_at(pos))
            .find_map(|i| self.nodes[i].focus_key)
    }

    /// The click handler of the Tab stop `key`, if it is in this frame and has one.
    pub fn focus_click(&self, key: ElementId) -> Option<&Handler<S>> {
        self.nodes
            .iter()
            .find(|n| n.focus_key == Some(key))
            .and_then(|n| n.on_click.as_ref())
    }

    /// `index` and all its ancestors.
    fn chain(&self, index: Option<usize>) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(index, |&i| self.nodes[i].parent)
    }

    /// The element that would receive a click at `pos`: the frontmost one with a handler, looking up
    /// through its ancestors.
    pub fn click_target(&self, pos: (f32, f32)) -> Option<usize> {
        self.chain(self.topmost_at(pos))
            .find(|&i| self.nodes[i].on_click.is_some())
    }

    /// The span with an id under `pos` in a rich text that wants span clicks: the element's index, the
    /// span's index in it and the span's id.
    pub fn span_at(&self, pos: (f32, f32), shaper: &mut Shaper) -> Option<(usize, usize, u64)> {
        let i = self.topmost_at(pos)?;
        let node = &self.nodes[i];
        node.on_span_click.as_ref()?;
        let (_, style, _) = node.text.as_ref()?;
        let at = node.transform.unapply(pos);
        let local = (at.0 - node.bounds.x, at.1 - node.bounds.y);
        let wrap = node.text_wrap.then(|| wrap_width(node.exact_width));
        shaper
            .span_runs_at(&node.spans, *style, wrap)
            .into_iter()
            .filter(|run| run.rect.contains(local))
            .find_map(|run| node.spans[run.span].id.map(|id| (i, run.span, id)))
    }

    /// The cursor over span `span` of element `index`.
    pub fn span_cursor(&self, index: usize, span: usize) -> Cursor {
        self.nodes[index].spans[span]
            .cursor
            .unwrap_or(Cursor::Pointer)
    }

    pub fn on_span_click(&self, index: usize) -> Option<&SpanHandler<S>> {
        self.nodes[index].on_span_click.as_ref()
    }

    pub fn handler(&self, index: usize) -> Option<&Handler<S>> {
        self.nodes[index].on_click.as_ref()
    }

    /// The element a press at `pos` goes to: the frontmost one with a mouse-down handler, looking up
    /// through its ancestors.
    pub fn press_target(&self, pos: (f32, f32)) -> Option<usize> {
        self.chain(self.topmost_at(pos))
            .find(|&i| self.nodes[i].on_mouse_down.is_some())
    }

    pub fn on_mouse_down(&self, index: usize) -> Option<&MouseHandler<S>> {
        self.nodes[index].on_mouse_down.as_ref()
    }

    pub fn on_drag(&self, index: usize) -> Option<&MouseHandler<S>> {
        self.nodes[index].on_drag.as_ref()
    }

    pub fn on_mouse_up(&self, index: usize) -> Option<&MouseHandler<S>> {
        self.nodes[index].on_mouse_up.as_ref()
    }

    /// Whether a press on `index` should keep receiving mouse moves and the release.
    pub fn captures(&self, index: usize) -> bool {
        self.nodes[index].on_drag.is_some() || self.nodes[index].on_mouse_up.is_some()
    }

    /// How to find `index` again next frame: by its id when it has one, by position otherwise.
    pub fn key_of(&self, index: usize) -> Capture {
        self.nodes[index]
            .id
            .map_or(Capture::Index(index, self.nodes.len()), Capture::Id)
    }

    /// The element a capture refers to in this frame, if it still exists.
    pub fn resolve(&self, capture: Capture) -> Option<usize> {
        match capture {
            Capture::Id(id) => self.nodes.iter().position(|n| n.id == Some(id)),
            Capture::Index(i, len) => (len == self.nodes.len()).then_some(i),
        }
    }

    pub fn bounds_of(&self, index: usize) -> Rect {
        self.nodes[index].bounds
    }

    /// The handlers of the elements a press at `pos` is outside of: not on them or their descendants.
    pub fn outside_handlers(&self, pos: (f32, f32)) -> Vec<&Handler<S>> {
        let hit: Vec<usize> = self.chain(self.topmost_at(pos)).collect();
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| !hit.contains(i))
            .filter_map(|(_, n)| n.on_mouse_down_outside.as_ref())
            .collect()
    }

    /// The cursor to show at `pos`: that of the innermost element that asks for one.
    pub fn cursor_at(&self, pos: (f32, f32)) -> Cursor {
        self.chain(self.topmost_at(pos))
            .map(|i| self.nodes[i].cursor)
            .find(|c| *c != Cursor::Default)
            .unwrap_or_default()
    }

    /// The viewport (position and size) of every scroll container in this frame.
    pub fn viewports(&self) -> impl Iterator<Item = (ElementId, Rect)> + '_ {
        self.nodes.iter().filter_map(|n| {
            n.id.filter(|_| n.scrolls() != (false, false))
                .map(|id| (id, n.bounds))
        })
    }

    /// The viewport size and furthest scroll offsets of the container `id` in this frame.
    pub fn scroll_limits(&self, id: ElementId) -> Option<((f32, f32), (f32, f32))> {
        self.nodes
            .iter()
            .find(|n| n.id == Some(id))
            .map(|n| ((n.bounds.w, n.bounds.h), n.scroll_max))
    }

    /// The width of the container `id` in this frame, before layout rounded it to whole pixels.
    pub fn exact_width(&self, id: ElementId) -> Option<f32> {
        self.nodes
            .iter()
            .find(|n| n.id == Some(id))
            .map(|n| n.exact_width)
    }

    /// Scrolls whatever is under `pos` by `delta` logical pixels (positive scrolls towards the start).
    /// Each axis goes to the innermost scroll container that can still move that way, so a list that
    /// hit its end hands the rest to the container around it.
    pub fn scroll_by(&self, pos: (f32, f32), delta: (f32, f32), store: &mut ScrollStore) {
        for axis in 0..2 {
            let d = if axis == 0 { delta.0 } else { delta.1 };
            if d == 0. {
                continue;
            }
            for i in self.chain(self.topmost_at(pos)) {
                let node = &self.nodes[i];
                let scrollable = if axis == 0 {
                    node.scrolls().0
                } else {
                    node.scrolls().1
                };
                if !scrollable {
                    continue;
                }
                let Some(id) = node.id else {
                    continue;
                };
                let (cur, max) = if axis == 0 {
                    (node.scroll_offset.0, node.scroll_max.0)
                } else {
                    (node.scroll_offset.1, node.scroll_max.1)
                };
                let next = (cur - d).clamp(0., max);
                if next != cur {
                    let entry = store.entry(id).or_insert(node.scroll_offset);
                    if axis == 0 {
                        entry.0 = next
                    } else {
                        entry.1 = next
                    }
                    break;
                }
                if node.scroll_contain {
                    break;
                }
            }
        }
    }
}

/// [`layout_and_paint_at`] without eased rotations: a frame with nothing animating.
#[cfg(test)]
pub(crate) fn layout_and_paint<S>(
    root: Element<S>,
    size: (f32, f32),
    mouse: (f32, f32),
    background: Color,
    shaper: &mut Shaper,
    scroll: &mut ScrollStore,
) -> (Laid<S>, Scene) {
    let (laid, scene, _) = layout_and_paint_at(
        root,
        size,
        Interaction {
            mouse,
            ..Default::default()
        },
        background,
        shaper,
        scroll,
        &mut TransformStore::new(),
        Instant::now(),
    );
    (laid, scene)
}

/// Lays `root` out in a `size` window and paints it at time `now`, marking elements under `mouse` as
/// hovered. Also says whether an eased transform is still moving, so another frame is due.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_and_paint_at<S>(
    root: Element<S>,
    size: (f32, f32),
    interaction: Interaction,
    background: Color,
    shaper: &mut Shaper,
    scroll: &mut ScrollStore,
    rotations: &mut TransformStore,
    now: Instant,
) -> (Laid<S>, Scene, bool) {
    let Interaction {
        mouse,
        press,
        focus_ring,
    } = interaction;
    let mut animating = false;
    let mut seen: Vec<ElementId> = Vec::new();
    let mut tree: TaffyTree<TextLeaf> = TaffyTree::new();
    let mut nodes: Vec<Node<S>> = Vec::new();

    let mut root = root;
    root.style.width = Length::Px(size.0);
    root.style.height = Length::Px(size.1);
    let root_id = build(root, None, Inherited::default(), &mut tree, &mut nodes);

    let available = taffy::Size {
        width: AvailableSpace::Definite(size.0),
        height: AvailableSpace::Definite(size.1),
    };
    let _ = tree.compute_layout_with_measure(root_id, available, |input, _, leaf, _| {
        let (w, h) = match leaf {
            Some(leaf) if leaf.wrap => {
                // The width this text may use: a decided one, else what the parent offers. Under a
                // min/max-content probe there is none, so it measures unwrapped.
                let limit = input
                    .known_dimensions
                    .width
                    .or(match input.available_space.width {
                        AvailableSpace::Definite(w) => Some(w),
                        _ => None,
                    });
                match limit {
                    Some(limit) => {
                        let (w, h) = leaf.size(shaper, Some(wrap_width(limit)));
                        // The slack is for wrapping only: the box is not wider than offered.
                        (w.min(limit), h)
                    }
                    None => {
                        let (w, h) = leaf.size(shaper, None);
                        // Flexbox does not shrink an item below its min-content width. A longer later
                        // line can wrap, so it must not keep the text from shrinking: the first does.
                        if input.available_space.width == AvailableSpace::MinContent {
                            (leaf.first_line_width(shaper), h)
                        } else {
                            (w, h)
                        }
                    }
                }
            }
            Some(leaf) => leaf.size(shaper, None),
            None => (0., 0.),
        };
        LayoutOutput::from_outer_size(taffy::Size {
            width: input.known_dimensions.width.unwrap_or(w),
            height: input.known_dimensions.height.unwrap_or(h),
        })
    });

    // Absolute positions. A node's layout is relative to its parent, whose content may be scrolled.
    for i in 0..nodes.len() {
        let layout = tree.layout(nodes[i].taffy_id).expect("node exists");
        nodes[i].exact_width = tree.unrounded_layout(nodes[i].taffy_id).size.width;
        let (origin, parent_clip) = nodes[i].parent.map_or(((0., 0.), None), |p| {
            (nodes[p].content_origin, nodes[p].child_clip)
        });
        // An overlay floats above its ancestors' clips.
        let parent_clip = if nodes[i].overlay { None } else { parent_clip };
        let bounds = Rect::new(
            origin.0 + layout.location.x,
            origin.1 + layout.location.y,
            layout.size.width,
            layout.size.height,
        );

        let (scroll_x, scroll_y) = nodes[i].scrolls();
        let max = (
            if scroll_x { layout.scroll_width() } else { 0. },
            if scroll_y { layout.scroll_height() } else { 0. },
        );
        // A scroll container without an id still scrolls, but its position is lost when the tree changes.
        let key = (scroll_x || scroll_y).then(|| {
            nodes[i]
                .id
                .unwrap_or(ElementId::new(("gyeol-anonymous-scroll", i)))
        });
        let offset = key.map_or((0., 0.), |k| {
            let stored = scroll.get(&k).copied().unwrap_or((0., 0.));
            let clamped = (stored.0.clamp(0., max.0), stored.1.clamp(0., max.1));
            scroll.insert(k, clamped);
            clamped
        });
        // The element's own turn, scale and shift as styled; hover, pressed and animation refine it below,
        // once the pointer's target is known.
        let own = pose_transform(
            [
                nodes[i].rotate,
                nodes[i].scale,
                nodes[i].translate.0,
                nodes[i].translate.1,
            ],
            bounds,
        );
        let transform = nodes[i]
            .parent
            .map_or(own, |p| nodes[p].transform.then_after(&own));
        let [bt, br, bb, bl] = nodes[i].border_widths;
        let inner = Rect::new(
            bounds.x + bl,
            bounds.y + bt,
            (bounds.w - bl - br).max(0.),
            (bounds.h - bt - bb).max(0.),
        );

        let node = &mut nodes[i];
        node.id = key.or(node.id);
        node.bounds = bounds;
        node.transform = transform;
        node.clip = parent_clip;
        node.scroll_offset = offset;
        node.scroll_max = max;
        node.content_origin = (bounds.x - offset.0, bounds.y - offset.1);
        // A turned element cannot clip with an axis-aligned rectangle, so its content is not cut off.
        node.child_clip = if node.clips() && node.transform.is_identity() {
            Some(parent_clip.map_or(inner, |c| c.intersect(&inner)))
        } else {
            parent_clip
        };
    }

    // Where each element's subtree ends, so scroll thumbs can be painted on top of it.
    let mut end: Vec<usize> = (0..nodes.len()).map(|i| i + 1).collect();
    for i in (0..nodes.len()).rev() {
        if let Some(p) = nodes[i].parent {
            end[p] = end[p].max(end[i]);
        }
    }

    // The layer each node paints in: 0 for normal elements, otherwise the index of its innermost overlay
    // ancestor-or-self. Sorting by it (stably) keeps tree order within a layer and puts overlays last.
    let mut layer = vec![0usize; nodes.len()];
    for i in 0..nodes.len() {
        layer[i] = if nodes[i].overlay {
            i
        } else {
            nodes[i].parent.map_or(0, |p| layer[p])
        };
    }
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    order.sort_by_key(|&i| layer[i]);
    // Tab stops: elements that are not disabled; without an id, the n-th stop stands for itself.
    for (stop, node) in nodes
        .iter_mut()
        .filter(|n| n.focusable && !n.disabled)
        .enumerate()
    {
        node.focus_key = Some(node.id.unwrap_or(ElementId::new(("gyeol-focusable", stop))));
    }
    let mut laid = Laid { nodes, order };
    let hovered: Vec<usize> = laid.chain(laid.topmost_at(mouse)).collect();
    // Pressed: the press landed on this element or a descendant, and the pointer is still over it.
    let pressed: Vec<usize> = press
        .map(|p| {
            laid.chain(laid.topmost_at(p))
                .filter(|i| hovered.contains(i))
                .collect()
        })
        .unwrap_or_default();
    // Which states each element is in: pressed, keyboard-focused, hovered.
    let states: Vec<[bool; 3]> = (0..laid.nodes.len())
        .map(|i| {
            [
                pressed.contains(&i),
                focus_ring.is_some() && laid.nodes[i].focus_key == focus_ring,
                hovered.contains(&i),
            ]
        })
        .collect();
    // The poses the states ask for, eased when the element has an id and a transition.
    let poses: Vec<Pose> = laid
        .nodes
        .iter()
        .zip(&states)
        .map(|(node, st)| {
            let l = layers(node, *st);
            let translate = first(&l, |h| h.translate).unwrap_or(node.translate);
            [
                node.rotate,
                first(&l, |h| h.scale).unwrap_or(node.scale),
                translate.0,
                translate.1,
            ]
        })
        .collect();
    for (i, mut pose) in poses.into_iter().enumerate() {
        if let (Some(duration), Some(id)) = (laid.nodes[i].transform_transition, laid.nodes[i].id) {
            seen.push(id);
            let anim = rotations.entry(id).or_insert(TransformAnim {
                from: pose,
                to: pose,
                start: now,
            });
            if anim.to != pose {
                *anim = TransformAnim {
                    from: anim.value(now, duration),
                    to: pose,
                    start: now,
                };
            }
            pose = anim.value(now, duration);
            animating |= now < anim.start + duration && anim.from != anim.to;
        }
        let own = pose_transform(pose, laid.nodes[i].bounds);
        laid.nodes[i].transform = laid.nodes[i]
            .parent
            .map_or(own, |p| laid.nodes[p].transform.then_after(&own));
    }
    rotations.retain(|id, _| seen.contains(id));
    let laid = laid;
    // The text color of node `i`: the nearest ancestor-or-self whose state overrides it, unless an
    // element between them sets its own color; otherwise the color it inherited when built.
    let text_color = |i: usize, inherited: Color| {
        for a in laid.chain(Some(i)) {
            if let Some(color) = first(&layers(&laid.nodes[a], states[a]), |h| h.text_color) {
                return color;
            }
            if laid.nodes[a].explicit_text_color {
                break;
            }
        }
        inherited
    };
    // Each element's opacity and saturation times its ancestors' (parents come first), honoring state overrides.
    let mut fade = vec![1f32; laid.nodes.len()];
    let mut sat = vec![1f32; laid.nodes.len()];
    for (i, node) in laid.nodes.iter().enumerate() {
        let own = first(&layers(node, states[i]), |h| h.opacity).unwrap_or(node.opacity);
        fade[i] = node.parent.map_or(1., |p| fade[p]) * own;
        sat[i] = node.parent.map_or(1., |p| sat[p]) * node.saturate;
    }
    let mut scene = Scene {
        background: Some(background),
        ..Default::default()
    };
    let mut thumbs: Vec<(usize, Quad)> = Vec::new();
    let mut current_layer = 0;
    for &i in &laid.order {
        let node = &laid.nodes[i];
        if layer[i] != current_layer {
            // Moving on to an overlay: finish the scroll thumbs of the layer below it.
            while let Some((_, thumb)) = thumbs.pop() {
                scene.push_quad(thumb);
            }
            current_layer = layer[i];
        }
        while thumbs.last().is_some_and(|(at, _)| *at <= i) {
            scene.push_quad(thumbs.pop().expect("checked").1);
        }
        // State overrides (pressed, keyboard focus, hover) replace the normal paint, most important first.
        let l = layers(node, states[i]);
        let fill = first(&l, |h| h.background)
            .or(states[i][2].then_some(node.hover_background).flatten())
            .or(node.background);
        let gradients = first(&l, |h| h.gradients).unwrap_or(node.gradients);
        let shadows = first(&l, |h| h.shadows).unwrap_or(node.shadows);
        let inset_shadows = first(&l, |h| h.inset_shadows).unwrap_or(node.inset_shadows);
        let border_color = first(&l, |h| h.border_color).unwrap_or(node.border_color);
        let s = sat[i];
        if fill.is_some()
            || !gradients.is_empty()
            || !shadows.is_empty()
            || !inset_shadows.is_empty()
            || node.backdrop_blur.is_some()
            || node.border_widths.iter().any(|&w| w > 0.)
        {
            let f = fade[i];
            let mut quad = Quad::new(
                node.bounds,
                fill.unwrap_or(Color::TRANSPARENT).saturated(s).faded(f),
            )
            .rounded_corners(node.radii)
            .clipped(node.clip)
            .transformed(node.transform);
            if f < 1. || s != 1. {
                // Fade and desaturate every paint that has color.
                quad.gradients = gradients.iter().map(|g| g.faded(f).saturated(s)).collect();
                quad.shadows = shadows.iter().map(|sh| sh.faded(f).saturated(s)).collect();
                quad.inset_shadows = inset_shadows
                    .iter()
                    .map(|sh| sh.faded(f).saturated(s))
                    .collect();
            } else {
                quad.gradients = gradients;
                quad.shadows = shadows;
                quad.inset_shadows = inset_shadows;
            }
            quad.backdrop_blur = node.backdrop_blur;
            if node.border_widths.iter().any(|&w| w > 0.) {
                quad = quad.bordered_sides(node.border_widths, border_color.saturated(s).faded(f));
            }
            scene.push_quad(quad);
        }
        if let Some((content, size, color)) = &node.text {
            let wrap = node.text_wrap.then(|| wrap_width(node.exact_width));
            let base = text_color(i, *color).saturated(s).faded(fade[i]);
            let origin = (node.bounds.x, node.bounds.y);
            if node.spans.is_empty() {
                let mut text = Text::new(origin, content.clone(), size.style, base)
                    .clipped(node.clip)
                    .wrapped(wrap)
                    .transformed(node.transform);
                text.line_height = size.line_height;
                scene.push_text(text);
            } else {
                let tint = |c: Color| c.saturated(s).faded(fade[i]);
                let spans = node
                    .spans
                    .iter()
                    .map(|span| Span {
                        color: span.color.map(tint),
                        background: span.background.map(tint),
                        ..span.clone()
                    })
                    .collect();
                let mut text = Text::rich(origin, spans, size.style, base)
                    .clipped(node.clip)
                    .wrapped(wrap)
                    .transformed(node.transform);
                text.line_height = size.line_height;
                push_rich_text(&mut scene, shaper, text);
            }
        }
        for path in &node.paths {
            let mut path = path
                .clone()
                .translated(node.bounds.x, node.bounds.y)
                .clipped(node.clip)
                .transformed(node.transform);
            path.color = path.color.saturated(s).faded(fade[i]);
            scene.push_path(path);
        }
        if let Some((data, color)) = &node.icon {
            scene.push_icon(
                crate::icon::Icon::new(
                    data.clone(),
                    node.bounds,
                    text_color(i, *color).saturated(s).faded(fade[i]),
                )
                .clipped(node.clip)
                .transformed(node.transform),
            );
        }
        if let Some((buffer, view)) = &node.image {
            // The image never paints outside its element.
            let clip = if node.transform.is_identity() {
                Some(node.clip.map_or(node.bounds, |c| c.intersect(&node.bounds)))
            } else {
                node.clip
            };
            scene.push_image(crate::image::ImageDraw {
                buffer: buffer.clone(),
                origin: (node.bounds.x + view.pan.0, node.bounds.y + view.pan.1),
                zoom: view.zoom,
                filter: view.filter,
                checkerboard: view.checkerboard,
                opacity: fade[i],
                clip,
                transform: node.transform,
            });
        }
        if let (Some(color), true) = (node.scrollbar, node.scroll_max.1 > 0.) {
            let (view_h, content_h) = (node.bounds.h, node.bounds.h + node.scroll_max.1);
            let thumb_h = (view_h * view_h / content_h).max(THUMB_MIN).min(view_h);
            let y = node.bounds.y + (node.scroll_offset.1 / node.scroll_max.1) * (view_h - thumb_h);
            let x = node.bounds.x + node.bounds.w - THUMB_WIDTH - 2.;
            let thumb = Quad::new(
                Rect::new(x, y, THUMB_WIDTH, thumb_h),
                color.saturated(s).faded(fade[i]),
            )
            .rounded(THUMB_WIDTH / 2.)
            .clipped(node.clip)
            .transformed(node.transform);
            thumbs.push((end[i], thumb));
            thumbs.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        }
    }
    while let Some((_, thumb)) = thumbs.pop() {
        scene.push_quad(thumb);
    }
    // The deepest hovered label wins. Paint it last without adding a hit-testable node.
    if let Some(node) = hovered
        .iter()
        .map(|&i| &laid.nodes[i])
        .find(|n| n.tooltip.is_some())
    {
        let label = node.tooltip.as_deref().expect("checked");
        let style = TextStyle::new(12.);
        let (width, height) = shaper.measure(label, &[], style, None);
        let (width, height) = (width + 16., height + 8.);
        let (left, top) = node.transform.apply((node.bounds.x, node.bounds.y));
        let (_, bottom) = node
            .transform
            .apply((node.bounds.x, node.bounds.y + node.bounds.h));
        let x = (left + (node.bounds.w - width) / 2.).clamp(0., (size.0 - width).max(0.));
        let y = if bottom + 6. + height <= size.1 {
            bottom + 6.
        } else {
            (top - 6. - height).max(0.)
        };
        scene
            .push_quad(Quad::new(Rect::new(x, y, width, height), Color::hex(0x252525)).rounded(4.));
        scene.push_text(Text::new(
            (x + 8., y + 4.),
            label.to_owned(),
            style,
            Color::hex(0xffffff),
        ));
    }
    (laid, scene, animating)
}

/// Adds `text` (made of spans) to `scene` with what its spans ask for around the glyphs: backgrounds
/// beneath them, underlines and strikethroughs over them.
fn push_rich_text(scene: &mut Scene, shaper: &mut Shaper, text: Text) {
    let runs = shaper.span_runs_at(&text.spans, text.font(), text.wrap_width);
    let size = text.style.size;
    let (clip, transform) = (text.clip, text.transform);
    let quad =
        |rect: Rect, color: Color| Quad::new(rect, color).clipped(clip).transformed(transform);
    let (x, y) = text.origin;
    for run in &runs {
        if let Some(color) = text.spans[run.span].background {
            // Shorter than the line by default, so the chips of wrapped lines do not touch.
            let height = text.spans[run.span].decoration.background_height * size;
            let inset = ((run.rect.h - height) / 2.).max(0.);
            let rect = Rect::new(
                x + run.rect.x,
                y + run.rect.y + inset,
                run.rect.w,
                run.rect.h - 2. * inset,
            );
            scene.push_quad(quad(rect, color));
        }
    }
    let lines: Vec<(Rect, Color)> = runs
        .iter()
        .flat_map(|run| {
            let span = &text.spans[run.span];
            let color = span.color.unwrap_or(text.color);
            let d = span.decoration;
            let thickness = (size * d.thickness).max(1.);
            let at =
                |dy: f32| Rect::new(x + run.rect.x, y + run.baseline + dy, run.rect.w, thickness);
            [
                span.underline
                    .then(|| (at(size * d.underline_offset), color)),
                span.strike.then(|| (at(-size * d.strike_offset), color)),
            ]
        })
        .flatten()
        .collect();
    scene.push_text(text);
    for (rect, color) in lines {
        scene.push_quad(quad(rect, color));
    }
}

fn build<S>(
    el: Element<S>,
    parent: Option<usize>,
    inherited: Inherited,
    tree: &mut TaffyTree<TextLeaf>,
    nodes: &mut Vec<Node<S>>,
) -> NodeId {
    let Element {
        id,
        style,
        kind,
        tooltip,
        on_click,
        on_mouse_down,
        on_drag,
        on_mouse_up,
        on_mouse_down_outside,
    } = el;
    let mut text_style = inherited.style;
    text_style.size = style.text_size.unwrap_or(text_style.size);
    text_style.family = style.text_family.or(text_style.family);
    text_style.weight = style.text_weight.unwrap_or(text_style.weight);
    text_style.italic = style.text_italic.unwrap_or(text_style.italic);
    // The default is kept as `None`, so asking for it is the same as not asking.
    let line_height = style
        .text_line_height
        .map_or(inherited.line_height, |times| {
            (times != LINE_HEIGHT).then_some(times)
        });
    let font = Font {
        style: text_style,
        line_height,
    };
    let text_color = style.text_color.unwrap_or(inherited.color);
    let below = Inherited {
        color: text_color,
        style: text_style,
        line_height,
    };
    let index = nodes.len();
    let taffy_style = to_taffy(&style);

    // The arena slot is reserved first so children can point at their parent; the taffy id is filled in below.
    nodes.push(Node {
        bounds: Rect::default(),
        parent,
        background: style.background,
        hover_background: style.hover_background,
        hover: style.hover,
        opacity: style.opacity,
        explicit_text_color: style.text_color.is_some(),
        gradients: style.gradients,
        shadows: style.shadows,
        inset_shadows: style.inset_shadows,
        backdrop_blur: style.backdrop_blur,
        border_widths: style.border_edges(),
        border_color: style.border_color,
        radii: style.radii,
        rotate: style.rotate,
        scale: style.scale,
        translate: style.translate,
        transform_transition: style.transform_transition,
        saturate: style.saturate,
        pressed: style.pressed,
        focus_visible: style.focus_visible,
        disabled: style.disabled || parent.is_some_and(|p| nodes[p].disabled),
        focus_key: None,
        focusable: style.focusable,
        transform: Transform::IDENTITY,
        text: None,
        spans: Vec::new(),
        on_span_click: None,
        tooltip,
        text_wrap: false,
        exact_width: 0.,
        paths: Vec::new(),
        icon: None,
        image: None,
        cursor: style.cursor,
        on_click,
        on_mouse_down,
        on_drag,
        on_mouse_up,
        on_mouse_down_outside,
        overlay: style.overlay,
        taffy_id: NodeId::new(0),
        id,
        overflow: (style.overflow_x, style.overflow_y),
        scroll_contain: style.scroll_contain,
        scrollbar: style.scrollbar,
        scroll_offset: (0., 0.),
        scroll_max: (0., 0.),
        clip: None,
        content_origin: (0., 0.),
        child_clip: None,
    });

    let taffy_id = match kind {
        Kind::Text(content) => {
            nodes[index].text = Some((content.clone(), font, text_color));
            nodes[index].text_wrap = style.text_wrap;
            tree.new_leaf_with_context(
                taffy_style,
                TextLeaf {
                    content,
                    spans: Vec::new(),
                    style: font,
                    wrap: style.text_wrap,
                },
            )
            .expect("leaf")
        }
        Kind::Rich(spans, on_span_click) => {
            let content = crate::rich::concat(&spans);
            nodes[index].text = Some((content.clone(), font, text_color));
            nodes[index].text_wrap = style.text_wrap;
            nodes[index].spans = spans.clone();
            nodes[index].on_span_click = on_span_click;
            tree.new_leaf_with_context(
                taffy_style,
                TextLeaf {
                    content,
                    spans,
                    style: font,
                    wrap: style.text_wrap,
                },
            )
            .expect("leaf")
        }
        Kind::Div(children) => {
            let ids: Vec<NodeId> = children
                .into_iter()
                .map(|c| build(c, Some(index), below, tree, nodes))
                .collect();
            tree.new_with_children(taffy_style, &ids)
                .expect("container")
        }
        Kind::Paths(paths) => {
            nodes[index].paths = paths;
            tree.new_leaf(taffy_style).expect("path leaf")
        }
        Kind::Icon(data) => {
            nodes[index].icon = Some((data, text_color));
            tree.new_leaf(taffy_style).expect("icon leaf")
        }
        Kind::Image(buffer, view) => {
            nodes[index].image = Some((buffer, view));
            tree.new_leaf(taffy_style).expect("image leaf")
        }
    };
    nodes[index].taffy_id = taffy_id;
    taffy_id
}

fn to_taffy(s: &Style) -> taffy::Style {
    let dimension = |l: Length| match l {
        Length::Auto => Dimension::auto(),
        Length::Px(v) => Dimension::length(v),
        Length::Fraction(f) => Dimension::percent(f),
    };
    let bound =
        |v: Option<f32>| v.map_or(LengthPercentageAuto::auto(), LengthPercentageAuto::length);
    let edges = |e: [f32; 4]| taffy::Rect {
        top: LengthPercentage::length(e[0]),
        right: LengthPercentage::length(e[1]),
        bottom: LengthPercentage::length(e[2]),
        left: LengthPercentage::length(e[3]),
    };

    let overflow = |o: Overflow| match o {
        Overflow::Visible => taffy::Overflow::Visible,
        Overflow::Hidden => taffy::Overflow::Hidden,
        Overflow::Scroll => taffy::Overflow::Scroll,
    };

    let mut t = taffy::Style::default();
    t.display = Display::Flex;
    t.overflow = taffy::Point {
        x: overflow(s.overflow_x),
        y: overflow(s.overflow_y),
    };
    t.scrollbar_width = 0.;
    t.flex_direction = match s.direction {
        Direction::Row => FlexDirection::Row,
        Direction::Column => FlexDirection::Column,
    };
    if s.absolute || s.overlay {
        t.position = Position::Absolute;
    }
    let inset =
        |v: Option<f32>| v.map_or(LengthPercentageAuto::auto(), LengthPercentageAuto::length);
    t.inset = taffy::Rect {
        top: inset(s.inset[0]),
        right: inset(s.inset[1]),
        bottom: inset(s.inset[2]),
        left: inset(s.inset[3]),
    };
    t.flex_wrap = if s.wrap {
        FlexWrap::Wrap
    } else {
        FlexWrap::NoWrap
    };
    t.gap = taffy::Size {
        width: LengthPercentage::length(s.gap),
        height: LengthPercentage::length(s.gap),
    };
    t.padding = edges(s.padding);
    t.border = taffy::Rect {
        top: LengthPercentage::length(s.border_edges()[0]),
        right: LengthPercentage::length(s.border_edges()[1]),
        bottom: LengthPercentage::length(s.border_edges()[2]),
        left: LengthPercentage::length(s.border_edges()[3]),
    };
    t.margin = taffy::Rect {
        top: LengthPercentageAuto::length(s.margin[0]),
        right: LengthPercentageAuto::length(s.margin[1]),
        bottom: LengthPercentageAuto::length(s.margin[2]),
        left: LengthPercentageAuto::length(s.margin[3]),
    };
    t.size = taffy::Size {
        width: dimension(s.width),
        height: dimension(s.height),
    };
    t.min_size = taffy::Size {
        width: bound(s.min_width),
        height: bound(s.min_height),
    };
    t.max_size = taffy::Size {
        width: bound(s.max_width),
        height: bound(s.max_height),
    };
    t.flex_grow = s.grow;
    t.flex_shrink = s.shrink;
    t.flex_basis = dimension(s.basis);
    let align = |a: Align| match a {
        Align::Start => AlignItems::FLEX_START,
        Align::End => AlignItems::FLEX_END,
        Align::Center => AlignItems::CENTER,
        Align::Stretch => AlignItems::STRETCH,
    };
    t.align_items = s.align_items.map(align);
    t.align_self = s.align_self.map(align);
    t.justify_content = s.justify.map(|j| match j {
        Justify::Start => JustifyContent::FLEX_START,
        Justify::End => JustifyContent::FLEX_END,
        Justify::Center => JustifyContent::CENTER,
        Justify::SpaceBetween => JustifyContent::SPACE_BETWEEN,
        Justify::SpaceAround => JustifyContent::SPACE_AROUND,
        Justify::SpaceEvenly => JustifyContent::SPACE_EVENLY,
    });
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::element::{div, text};

    const SIZE: (f32, f32) = (400., 300.);
    const NOWHERE: (f32, f32) = (-1., -1.);

    fn lay(root: Element<()>, shaper: &mut Shaper) -> (Laid<()>, Scene) {
        layout_and_paint(
            root,
            SIZE,
            NOWHERE,
            Color::hex(0xffffff),
            shaper,
            &mut ScrollStore::new(),
        )
    }

    fn b(laid: &Laid<()>, i: usize) -> (f32, f32, f32, f32) {
        let r = laid.nodes[i].bounds;
        (r.x, r.y, r.w, r.h)
    }

    #[test]
    fn per_side_borders_take_room_per_side_and_reach_the_scene() {
        let mut shaper = Shaper::new();
        let root = div()
            .border_sides([0., 2., 3., 0.], Color::hex(0xff0000))
            .child(div().w_full().h_full());
        let (laid, scene) = lay(root, &mut shaper);
        assert_eq!(
            b(&laid, 1),
            (0., 0., 398., 297.),
            "only the right and bottom sides take room"
        );
        let quad = scene.quads().next().expect("the bordered root");
        assert_eq!(
            (quad.border_widths, quad.border_width),
            ([0., 2., 3., 0.], 3.)
        );
        assert_eq!(
            div::<()>().border(2., Color::hex(0)).style.border_edges(),
            [2.; 4],
            "border() stays uniform"
        );
        assert_eq!(
            div::<()>()
                .border_sides([1., 0., 0., 0.], Color::hex(0))
                .border(2., Color::hex(0))
                .style
                .border_edges(),
            [2.; 4],
            "and wins when set last"
        );
    }

    fn at(el: Element<()>, mouse: (f32, f32), press: Option<(f32, f32)>) -> (Laid<()>, Scene) {
        let (laid, scene, _) = layout_and_paint_at(
            el,
            SIZE,
            Interaction {
                mouse,
                press,
                focus_ring: None,
            },
            Color::hex(0xffffff),
            &mut Shaper::new(),
            &mut ScrollStore::new(),
            &mut TransformStore::new(),
            Instant::now(),
        );
        (laid, scene)
    }

    fn button() -> Element<()> {
        div().child(
            div()
                .w(100.)
                .h(50.)
                .bg(Color::hex(0x111111))
                .hover(|h| h.bg(Color::hex(0x222222)))
                .pressed(|p| p.bg(Color::hex(0x333333)).scale(0.9).translate(0., 2.))
                .child(div().size(10.)),
        )
    }

    fn fill(scene: &Scene) -> u32 {
        (scene.quads().next().expect("the button").background.r * 255.).round() as u32
    }

    #[test]
    fn pressed_beats_hover_and_ends_when_the_pointer_leaves_or_the_button_is_released() {
        assert_eq!(fill(&at(button(), (5., 5.), None).1), 0x22, "hovered");
        assert_eq!(
            fill(&at(button(), (5., 5.), Some((5., 5.))).1),
            0x33,
            "pressed wins over hover"
        );
        assert_eq!(
            fill(&at(button(), (5., 5.), Some((90., 40.))).1),
            0x33,
            "pressed from another spot on the same element"
        );
        assert_eq!(
            fill(&at(button(), (300., 200.), Some((5., 5.))).1),
            0x11,
            "pointer dragged off: neither hovered nor pressed"
        );
        assert_eq!(
            fill(&at(button(), (5., 5.), Some((300., 200.))).1),
            0x22,
            "pressed elsewhere: this one is only hovered"
        );
    }

    #[test]
    fn scale_and_translate_compose_with_rotation_and_state_styles_override_them() {
        let el = || -> Element<()> {
            div().child(
                div()
                    .w(40.)
                    .h(20.)
                    .bg(Color::hex(0xff0000))
                    .scale(0.5)
                    .translate(3., 4.)
                    .pressed(|p| p.scale(2.).translate(0., 1.)),
            )
        };
        let q = |scene: &Scene| scene.quads().next().expect("box").transform;
        let t = q(&at(el(), NOWHERE, None).1);
        assert_eq!(t.scale_factor(), 0.5);
        assert_eq!(
            t.apply((20., 10.)),
            (23., 14.),
            "the center stays put and the shift is not scaled"
        );
        assert_eq!(
            t.apply((0., 0.)),
            (23. - 10., 14. - 5.),
            "corners move towards the center"
        );
        let pressed = q(&at(el(), (23., 14.), Some((23., 14.))).1);
        assert_eq!(
            (pressed.scale_factor(), pressed.apply((20., 10.))),
            (2., (20., 11.))
        );
        // With a turn on top, scale and turn multiply into one transform.
        let both = div().child(
            div()
                .w(40.)
                .h(20.)
                .bg(Color::hex(0xff0000))
                .rotate(90.)
                .scale(2.),
        );
        let t = q(&at(both, NOWHERE, None).1);
        assert!(
            (t.scale_factor() - 2.).abs() < 1e-5 && (t.apply((40., 10.)).0 - 20.).abs() < 1e-3,
            "right edge midpoint goes down: x stays at the center, y +40"
        );
        assert!((t.apply((40., 10.)).1 - 50.).abs() < 1e-3);
        assert!(
            at(
                div().child(div().w(5.).h(5.).bg(Color::hex(1))),
                NOWHERE,
                None
            )
            .1
            .quads()
            .all(|q| q.transform.is_identity())
        );
    }

    #[test]
    fn a_pressed_pose_eases_in_when_the_element_has_an_id_and_a_transition() {
        let el = || -> Element<()> {
            div().child(
                div()
                    .id(ElementId::new("b"))
                    .w(40.)
                    .h(20.)
                    .bg(Color::hex(0xff0000))
                    .scale(1.)
                    .pressed(|p| p.scale(0.5))
                    .transform_transition(Duration::from_millis(100)),
            )
        };
        let (start, mut store, mut shaper) = (Instant::now(), TransformStore::new(), Shaper::new());
        let mut frame = |press: Option<(f32, f32)>, ms: u64| {
            let (_, scene, moving) = layout_and_paint_at(
                el(),
                SIZE,
                Interaction {
                    mouse: (5., 5.),
                    press,
                    focus_ring: None,
                },
                Color::hex(0xffffff),
                &mut shaper,
                &mut ScrollStore::new(),
                &mut store,
                start + Duration::from_millis(ms),
            );
            (
                scene.quads().next().expect("box").transform.scale_factor(),
                moving,
            )
        };
        assert_eq!(frame(None, 0), (1., false));
        assert_eq!(
            frame(Some((5., 5.)), 50),
            (1., true),
            "the change starts from where it was"
        );
        let (s, moving) = frame(Some((5., 5.)), 100);
        assert!(moving && s < 1. && s > 0.5, "partway: {s}");
        let (s, moving) = frame(Some((5., 5.)), 400);
        assert!((s - 0.5).abs() < 1e-3 && !moving, "arrived: {s}");
        let (s, moving) = frame(None, 410);
        assert!(
            moving && s < 0.6,
            "release eases back from where it is: {s}"
        );
    }

    #[test]
    fn saturate_multiplies_into_every_color_of_the_subtree_and_one_changes_nothing() {
        let c = |scene: &Scene| scene.quads().map(|q| q.background).collect::<Vec<_>>();
        let red = Color::hex(0xff0000);
        let plain = at(div().child(div().w(10.).h(10.).bg(red)), NOWHERE, None).1;
        let gray = at(
            div().child(div().w(10.).h(10.).bg(red).saturate(0.)),
            NOWHERE,
            None,
        )
        .1;
        assert_eq!(c(&plain)[0], red);
        let g = c(&gray)[0];
        assert!(
            (g.r - g.g).abs() < 1e-5 && (g.g - g.b).abs() < 1e-5 && g.r > 0.1 && g.r < 0.4,
            "red turns to its luminance gray: {g:?}"
        );
        // Descendants inherit, nested amounts multiply, text and borders follow.
        let nested = div().saturate(0.5).child(
            div().saturate(0.).child(
                div()
                    .w(10.)
                    .h(10.)
                    .bg(red)
                    .border(1., red)
                    .child(text("x").text_color(red)),
            ),
        );
        let scene = at(nested, NOWHERE, None).1;
        let (q, t) = (
            scene.quads().last().expect("box"),
            scene.texts().next().expect("text"),
        );
        assert!(
            (q.background.r - q.background.g).abs() < 1e-5
                && (q.border_color.r - q.border_color.b).abs() < 1e-5
                && (t.color.r - t.color.g).abs() < 1e-5
        );
        let half = at(
            div().child(div().w(10.).h(10.).bg(red).saturate(0.5)),
            NOWHERE,
            None,
        )
        .1;
        let h = c(&half)[0];
        assert!(h.r > h.g && h.g > 0.1, "half way keeps some color: {h:?}");
        assert_eq!(
            Color::hex(0x336699).with_alpha(0.5).saturated(0.).a,
            0.5,
            "alpha is untouched"
        );
    }

    #[test]
    fn a_disabled_element_and_its_descendants_ignore_the_pointer() {
        let el = |off: bool| -> Element<()> {
            div().child(
                div()
                    .w(100.)
                    .h(50.)
                    .bg(Color::hex(0x111111))
                    .hover(|h| h.bg(Color::hex(0x222222)))
                    .pressed(|p| p.bg(Color::hex(0x333333)))
                    .cursor(Cursor::Pointer)
                    .on_click(|_, _| {})
                    .disabled(off)
                    .child(div().size(10.).on_click(|_, _| {})),
            )
        };
        let (laid, scene) = at(el(true), (5., 5.), Some((5., 5.)));
        assert_eq!(fill(&scene), 0x11, "no hover or pressed");
        assert!(
            laid.click_target((5., 5.)).is_none() && laid.press_target((5., 5.)).is_none(),
            "the child is disabled too"
        );
        assert_eq!(laid.cursor_at((5., 5.)), Cursor::Default);
        let (laid, scene) = at(el(false), (5., 5.), Some((5., 5.)));
        assert_eq!(fill(&scene), 0x33);
        assert!(
            laid.click_target((5., 5.)).is_some() && laid.cursor_at((5., 5.)) == Cursor::Pointer
        );
        // The pointer sees what is behind: an enabled ancestor gets the click.
        let behind = div().on_click(|_, _| {}).child(el(true));
        assert!(
            at(behind, (5., 5.), None)
                .0
                .click_target((5., 5.))
                .is_some()
        );
    }

    #[test]
    fn per_side_padding_sets_one_edge() {
        let mut shaper = Shaper::new();
        let root = div()
            .pl(7.)
            .pr(3.)
            .pt(5.)
            .pb(1.)
            .child(div().h_full().w_full());
        let (laid, _) = lay(root, &mut shaper);
        assert_eq!(b(&laid, 1), (7., 5., 390., 294.));
    }

    #[test]
    fn rich_text_keeps_its_chip_and_underline_with_the_text_on_a_taller_line() {
        use crate::{element::rich_text, rich::Span};
        let red = Color::hex(0xff0000);
        let drawn = |times: f32| {
            let mut span = Span::new("chip").underline();
            span.background = Some(red);
            let root: Element<()> = div()
                .text_size(16.)
                .line_height(times)
                .child(rich_text([span]));
            let (_, scene) = lay(root, &mut Shaper::new());
            let quads: Vec<Rect> = scene.quads().map(|q| q.bounds).collect();
            assert_eq!(quads.len(), 2, "the chip and the underline");
            quads
        };
        let (usual, tall) = (drawn(1.4), drawn(2.));
        // Lines of 22 and 32 px: everything is 5 px further down, and no bigger.
        for (usual, tall) in usual.iter().zip(&tall) {
            assert_eq!((tall.y - usual.y, tall.h), (5., usual.h));
        }
    }

    #[test]
    fn text_weight_is_inherited_and_overridable() {
        let mut shaper = Shaper::new();
        let root = div()
            .text_weight(600)
            .child(text("a"))
            .child(text("b").text_weight(400))
            .child(text("c").text_bold());
        let (_, scene) = lay(root, &mut shaper);
        let weights: Vec<u16> = scene.texts().map(|t| t.style.weight).collect();
        assert_eq!(weights, [600, 400, 700]);
    }

    fn turned() -> Element<()> {
        // A 100x20 bar turned a quarter: it now covers 40..60 wide and -30..70 tall around its center (50, 10).
        div().child(
            div()
                .id(ElementId::new("bar"))
                .w(100.)
                .h(20.)
                .bg(Color::hex(0xff0000))
                .rotate(90.)
                .on_click(|_, _| {})
                .child(text("hi")),
        )
    }

    #[test]
    fn rotation_keeps_layout_and_turns_every_kind_of_paint_and_the_hit_area() {
        let mut shaper = Shaper::new();
        let (laid, scene) = lay(turned(), &mut shaper);
        assert_eq!(
            b(&laid, 1),
            (0., 0., 100., 20.),
            "layout size and place are unchanged"
        );
        let quad = scene
            .quads()
            .find(|q| q.background.r == 1.)
            .expect("the bar");
        assert!(!quad.transform.is_identity());
        assert_eq!(
            quad.transform.apply((50., 10.)),
            (50., 10.),
            "turns about the center"
        );
        assert_eq!(
            scene.texts().next().expect("child text").transform,
            quad.transform,
            "children turn with it"
        );
        let at = |pos| laid.click_target(pos).is_some();
        assert!(
            at((50., 50.)),
            "inside the turned bar, below the unturned one"
        );
        assert!(
            !at((5., 10.)),
            "inside the unturned box but outside the turned shape"
        );
        let unturned = lay(
            div().child(div().w(100.).h(20.).on_click(|_, _| {})),
            &mut shaper,
        )
        .0;
        assert!(
            unturned.click_target((5., 10.)).is_some()
                && unturned.click_target((50., 50.)).is_none()
        );
    }

    #[test]
    fn nested_rotations_add_up_and_zero_is_identity() {
        let mut shaper = Shaper::new();
        let root = div().child(
            div()
                .w(40.)
                .h(40.)
                .rotate(30.)
                .child(div().w(20.).h(20.).rotate(-30.).bg(Color::hex(0x00ff00)))
                .child(div().w(10.).h(10.).bg(Color::hex(0x0000ff))),
        );
        let (_, scene) = lay(root, &mut shaper);
        let green = scene
            .quads()
            .find(|q| q.background.g == 1.)
            .expect("inner")
            .transform;
        let blue = scene
            .quads()
            .find(|q| q.background.b == 1.)
            .expect("sibling")
            .transform;
        assert!(
            (green.a - 1.).abs() < 1e-5 && green.b.abs() < 1e-5,
            "30 and -30 cancel to a pure shift of the pivot"
        );
        assert!(
            !blue.is_identity(),
            "a plain child still follows its turned parent"
        );
        assert!(
            lay(
                div().child(div().w(5.).h(5.).bg(Color::hex(0xff0000))),
                &mut shaper
            )
            .1
            .quads()
            .all(|q| q.transform.is_identity())
        );
    }

    #[test]
    fn a_rotation_eases_between_angles_only_with_an_id_and_a_transition() {
        let mut shaper = Shaper::new();
        let el = |deg: f32, id: bool| -> Element<()> {
            let bar = div()
                .w(10.)
                .h(10.)
                .bg(Color::hex(0xff0000))
                .rotate(deg)
                .rotate_transition(Duration::from_millis(100));
            div().child(if id {
                bar.id(ElementId::new("chevron"))
            } else {
                bar
            })
        };
        let start = Instant::now();
        let mut store = TransformStore::new();
        let mut frame = |deg: f32, id: bool, ms: u64| {
            let (_, scene, moving) = layout_and_paint_at(
                el(deg, id),
                SIZE,
                Interaction {
                    mouse: NOWHERE,
                    ..Default::default()
                },
                Color::hex(0xffffff),
                &mut shaper,
                &mut ScrollStore::new(),
                &mut store,
                start + Duration::from_millis(ms),
            );
            let t = scene
                .quads()
                .find(|q| q.background.r == 1.)
                .expect("bar")
                .transform;
            (t.b.atan2(t.a).to_degrees(), moving)
        };
        assert_eq!(frame(0., true, 0), (0., false));
        let (begin, moving) = frame(90., true, 10);
        assert!(
            moving && begin.abs() < 1.,
            "a change starts from where it was: {begin}"
        );
        let (mid, moving) = frame(90., true, 60);
        assert!(moving && mid > 20. && mid < 80., "partway: {mid}");
        let (end, moving) = frame(90., true, 200);
        assert!((end - 90.).abs() < 0.01 && !moving, "arrived: {end}");
        let (back, _) = frame(0., true, 210);
        assert!(
            back > 80.,
            "reversing starts from the current angle: {back}"
        );
        let (jump, moving) = frame(45., false, 220);
        assert!((jump - 45.).abs() < 0.01 && !moving, "no id: instant");
    }

    #[test]
    fn a_column_stacks_children_inside_padding_with_gaps() {
        let mut shaper = Shaper::new();
        let root = div()
            .p(10.)
            .gap(5.)
            .child(div().h(20.).w_full())
            .child(div().h(30.));
        let (laid, _) = lay(root, &mut shaper);
        assert_eq!(
            b(&laid, 0),
            (0., 0., 400., 300.),
            "the root fills the window"
        );
        assert_eq!(b(&laid, 1), (10., 10., 380., 20.));
        assert_eq!(
            b(&laid, 2),
            (10., 35., 380., 30.),
            "stretched across, below the first plus the gap"
        );
    }

    #[test]
    fn grow_takes_the_free_space_of_a_row() {
        let mut shaper = Shaper::new();
        let root = div()
            .row()
            .gap(10.)
            .child(div().w(100.))
            .child(div().grow());
        let (laid, _) = lay(root, &mut shaper);
        assert_eq!(b(&laid, 1).2, 100.);
        assert_eq!(b(&laid, 2), (110., 0., 290., 300.));
    }

    #[test]
    fn centering_on_both_axes() {
        let mut shaper = Shaper::new();
        let root = div()
            .items_center()
            .justify_center()
            .child(div().w(50.).h(20.));
        let (laid, _) = lay(root, &mut shaper);
        assert_eq!(b(&laid, 1), (175., 140., 50., 20.));
    }

    #[test]
    fn justify_between_pushes_children_apart() {
        let mut shaper = Shaper::new();
        let root = div()
            .row()
            .justify_between()
            .child(div().w(40.).h(10.))
            .child(div().w(40.).h(10.));
        let (laid, _) = lay(root, &mut shaper);
        assert_eq!(b(&laid, 1).0, 0.);
        assert_eq!(b(&laid, 2).0, 360.);
    }

    #[test]
    fn a_border_pushes_content_inward() {
        let mut shaper = Shaper::new();
        let root = div().border(2., Color::hex(0)).child(div().h(10.));
        let (laid, scene) = lay(root, &mut shaper);
        assert_eq!(b(&laid, 1), (2., 2., 396., 10.));
        assert_eq!(
            scene.quads().count(),
            1,
            "only the bordered element paints a quad"
        );
        assert_eq!(scene.quads().next().unwrap().border_width, 2.);
    }

    #[test]
    fn rich_text_paints_backgrounds_under_and_lines_over_the_glyphs() {
        use crate::{element::rich_text, rich::Span, scene::Item};
        let (chip, link, red) = (
            Color::hex(0xeeeeee),
            Color::hex(0x0000ff),
            Color::hex(0xff0000),
        );
        let spans = vec![
            Span::new("Run "),
            Span::new("cargo 한글").family("Menlo").background(chip),
            Span::new(" or ").strike(),
            Span::new("this").color(link).underline().id(7),
        ];
        let mut shaper = Shaper::new();
        let root = div()
            .text_size(16.)
            .text_color(red)
            .child(rich_text(spans.clone()));
        let (_, scene) = lay(root, &mut shaper);
        let runs = shaper.span_runs(&spans, 16., None);
        let [
            Item::Quad(bg),
            Item::Text(text),
            Item::Quad(strike),
            Item::Quad(underline),
        ] = scene.items.as_slice()
        else {
            panic!(
                "expected chip, text, strike, underline; got {} items",
                scene.items.len()
            );
        };
        assert_eq!(text.content, "Run cargo 한글 or this");
        assert_eq!(text.spans.len(), 4);
        assert_eq!(text.color, red);
        assert_eq!(bg.background, chip);
        assert!(
            (bg.bounds.x - runs[1].rect.x).abs() < 0.01
                && (bg.bounds.w - runs[1].rect.w).abs() < 0.01
        );
        assert!(bg.bounds.h <= Shaper::line_height(16.));
        assert_eq!(strike.background, red, "a line takes the text color");
        assert!((strike.bounds.x - runs[2].rect.x).abs() < 0.01);
        assert_eq!(underline.background, link, "or the span's own");
        assert!((underline.bounds.x - runs[3].rect.x).abs() < 0.01);
        assert!(
            strike.bounds.y < underline.bounds.y,
            "a strikethrough runs through the letters, an underline sits below them"
        );
    }

    #[test]
    fn a_spans_decoration_moves_and_resizes_its_lines_and_background() {
        use crate::{
            element::rich_text,
            rich::{Decoration, Span},
            scene::Item,
        };
        let rects = |decoration: Decoration| {
            let spans = vec![
                Span::new("chip")
                    .background(Color::hex(0xeeeeee))
                    .underline()
                    .strike()
                    .decoration(decoration),
            ];
            let (_, scene) = lay(
                div().text_size(16.).child(rich_text(spans)),
                &mut Shaper::new(),
            );
            let quads: Vec<_> = scene
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Quad(q) => Some(q.bounds),
                    _ => None,
                })
                .collect();
            let [bg, strike, underline] = quads[..] else {
                panic!("expected chip, strike, underline; got {}", quads.len());
            };
            (bg, strike, underline)
        };
        let (bg, strike, underline) = rects(Decoration::default());
        let (bg2, strike2, underline2) = rects(Decoration {
            thickness: 0.25,
            underline_offset: 0.3,
            strike_offset: 0.1,
            background_height: 1.,
        });
        assert!(
            underline2.h > underline.h && strike2.h > strike.h,
            "thicker"
        );
        assert!(underline2.y > underline.y, "the underline sits lower");
        assert!(strike2.y > strike.y, "the strikethrough sits lower");
        assert!(bg2.h < bg.h, "a shorter chip");
    }

    #[test]
    fn rich_text_wraps_and_measures_like_text() {
        use crate::{element::rich_text, rich::Span};
        let content = "가나다라마바사아자차카타파하 abc def";
        let mut shaper = Shaper::new();
        let plain = div().child(div().w(80.).child(text(content).wrap_text()));
        let rich = div().child(
            div().w(80.).child(
                rich_text([
                    Span::new("가나다라마바사아자차카타파하 "),
                    Span::new("abc def"),
                ])
                .wrap_text(),
            ),
        );
        let (laid, _) = lay(plain, &mut shaper);
        let (_, _, _, plain_h) = b(&laid, 2);
        let (laid, _) = lay(rich, &mut shaper);
        let (_, _, _, rich_h) = b(&laid, 2);
        assert!(
            rich_h > Shaper::line_height(14.),
            "it wrapped: {rich_h} {plain_h}"
        );
        assert_eq!(rich_h, plain_h);
    }

    /// Lays `child` out in a `width` wide box at `x`: the box the text got, and the text as drawn.
    fn wrapped_in(child: Element<()>, (x, width): (f32, f32), shaper: &mut Shaper) -> (Rect, Text) {
        let root = div().child(div().absolute().left(x).top(0.).w(width).child(child));
        let (laid, scene) = lay(root, shaper);
        (laid.nodes[2].bounds, scene.texts().next().unwrap().clone())
    }

    #[test]
    fn wrapped_text_is_as_tall_as_the_lines_it_is_drawn_in() {
        use crate::{element::rich_text, rich::Span};
        let content = "The quick brown fox 다람쥐 헌 쳇바퀴에 jumps";
        let spans = [
            Span::new("The quick brown "),
            Span::new("fox 다람쥐 헌").bold(),
            Span::new(" 쳇바퀴에 jumps"),
        ];
        let mut shaper = Shaper::new();
        // Widths and positions between whole pixels too: layout rounds the box but not what it measured.
        for x in [0., 0.3, 0.5, 0.8] {
            for step in 0..400 {
                let width = 60. + step as f32 * 0.7;
                let (bounds, drawn) =
                    wrapped_in(text(content).wrap_text(), (x, width), &mut shaper);
                let lines = shaper.wrapped_size(content, 14., drawn.wrap_width.unwrap());
                assert_eq!(bounds.h, lines.1, "{width} wide at {x}");

                let (bounds, drawn) = wrapped_in(
                    rich_text(spans.clone()).wrap_text(),
                    (x, width),
                    &mut shaper,
                );
                let lines = shaper.rich_wrapped_size(&spans, 14., drawn.wrap_width.unwrap());
                assert_eq!(bounds.h, lines.1, "rich, {width} wide at {x}");
            }
        }
    }

    #[test]
    fn a_box_that_shrinks_to_its_wrapped_text_keeps_the_lines_it_measured() {
        let content = "The quick brown fox 다람쥐 헌 쳇바퀴에 jumps";
        let mut shaper = Shaper::new();
        for step in 0..400 {
            let max = 60. + step as f32 * 0.7;
            let bubble = div().row().child(
                div()
                    .max_w(max)
                    .items(Align::Start)
                    .child(text(content).wrap_text()),
            );
            let (laid, scene) = lay(div().child(bubble), &mut shaper);
            let bounds = laid.nodes[3].bounds;
            let wrap = scene.texts().next().unwrap().wrap_width.unwrap();
            let width = laid.nodes[3].exact_width;
            assert!(width <= max + 0.001, "{width} in {max}");
            assert_eq!(
                bounds.h,
                shaper.wrapped_size(content, 14., wrap).1,
                "at most {max} wide"
            );
        }
    }

    #[test]
    fn a_longer_later_line_widens_the_box_instead_of_wrapping() {
        let mut shaper = Shaper::new();
        let long = shaper.width("a much longer line", 14.);
        let root = div().child(
            div()
                .row()
                .child(text("short\na much longer line").wrap_text()),
        );
        let (laid, _) = lay(root, &mut shaper);
        let (_, _, w, h) = b(&laid, 2);
        assert!((w - long).abs() <= 1., "{w} for a line of {long}");
        assert_eq!(h, 2. * Shaper::line_height(14.));
    }

    #[test]
    fn a_longer_later_line_still_wraps_where_there_is_no_room_for_it() {
        let content = "Hi\na much longer line that goes on and on past the edge of the box";
        let mut shaper = Shaper::new();
        let (_, whole) = shaper.wrapped_size(content, 14., 1000.);
        let icon = || div().w(20.).h(20.);
        let nested = div().grow().child(text(content).wrap_text());
        for (child, at) in [(nested, 4), (text(content).wrap_text().shrink(), 3)] {
            let root = div().child(div().w(200.).row().child(icon()).child(child));
            let (laid, _) = lay(root, &mut shaper);
            let (x, _, w, h) = b(&laid, at);
            assert!(x + w <= 200., "{w} wide at {x}");
            assert!(w > 150. && h > whole, "it uses the room: {w} x {h}");
        }
    }

    #[test]
    fn a_wrapped_span_is_clicked_where_it_is_drawn_between_whole_pixels_too() {
        use crate::{element::rich_text, rich::Span};
        let spans = [
            Span::new("The quick brown fox 다람쥐 헌 "),
            Span::new("쳇바퀴에").id(7),
            Span::new(" jumps over it"),
        ];
        let mut shaper = Shaper::new();
        for step in 0..400 {
            let width = 60. + step as f32 * 0.7;
            let rich = rich_text(spans.clone())
                .wrap_text()
                .on_span_click(|_: &mut (), _, _| {});
            let root = div().child(div().w(width).child(rich));
            let (laid, scene) = lay(root, &mut shaper);
            let wrap = scene.texts().next().unwrap().wrap_width;
            for run in shaper.span_runs(&spans, 14., wrap) {
                let at = (run.rect.x + run.rect.w / 2., run.rect.y + run.rect.h / 2.);
                let hit = laid.span_at(at, &mut shaper).map(|(_, span, _)| span);
                assert_eq!(hit, (run.span == 1).then_some(1), "{width} wide, {run:?}");
            }
        }
    }

    #[test]
    fn unwrapped_text_is_as_tall_as_the_lines_its_breaks_make() {
        use crate::{element::rich_text, rich::Span};
        let mut shaper = Shaper::new();
        // The empty line after a final break counts in plain text; rich text is shaped without it.
        for (content, plain, rich) in [
            ("", 1., 1.),
            ("one line", 1., 1.),
            ("a long title that was cut sho…", 1., 1.),
            ("one\ntwo", 2., 2.),
            ("one\r\ntwo", 2., 2.),
            ("one\n\nthree", 3., 3.),
            ("one\n", 2., 1.),
            ("one\r\n", 2., 1.),
        ] {
            let half = content.len() / 2;
            let spans = [Span::new(&content[..half]), Span::new(&content[half..])];
            for (child, lines, kind) in [
                (text(content), plain, "plain"),
                (rich_text(spans), rich, "rich"),
            ] {
                let root = div().child(child).child(div().h(10.));
                let (laid, _) = lay(root, &mut shaper);
                let expected = lines * Shaper::line_height(14.);
                assert_eq!(b(&laid, 1).3, expected, "{kind} {content:?}");
                assert_eq!(b(&laid, 2).1, expected, "what follows {kind} {content:?}");
            }
        }
    }

    #[test]
    fn a_box_with_a_height_of_its_own_keeps_it_whatever_its_text() {
        let mut shaper = Shaper::new();
        for content in ["Open", "a long title that was cut sho…", "one\ntwo\nthree"] {
            let button = div().row().items_center().h(28.).child(text(content));
            let root = div().child(button).child(div().h(10.));
            let (laid, _) = lay(root, &mut shaper);
            assert_eq!(b(&laid, 1).3, 28., "{content:?}");
            assert_eq!(b(&laid, 3).1, 28., "what follows {content:?}");
        }
    }

    #[test]
    fn a_tooltip_covers_every_line_of_its_label() {
        let mut shaper = Shaper::new();
        let size = |label: &str, shaper: &mut Shaper| {
            let root: Element<()> = div().child(div().w(40.).h(20.).tooltip(label));
            let (_, scene) = layout_and_paint(
                root,
                SIZE,
                (10., 10.),
                Color::hex(0xffffff),
                shaper,
                &mut ScrollStore::new(),
            );
            let label = scene.quads().last().unwrap().bounds;
            (label.w, label.h)
        };
        let line = Shaper::line_height(12.);
        let (w, h) = size("a longer line", &mut shaper);
        assert_eq!(h, line + 8.);
        assert_eq!(size("one\na longer line", &mut shaper), (w, 2. * line + 8.));
    }

    #[test]
    fn text_is_as_big_as_the_shaper_says() {
        let mut shaper = Shaper::new();
        let root = div()
            .row()
            .items_center()
            .text_size(20.)
            .child(text("Hello 결"));
        let (laid, scene) = lay(root, &mut shaper);
        let (_, _, w, h) = b(&laid, 1);
        assert!(
            (w - shaper.width("Hello 결", 20.)).abs() <= 1.,
            "layout rounds to whole pixels: {w}"
        );
        assert_eq!(h, Shaper::line_height(20.));
        assert_eq!(scene.texts().count(), 1);
        assert_eq!(
            scene.texts().next().unwrap().style.size,
            20.,
            "size is inherited from the container"
        );
    }

    #[test]
    fn text_color_is_inherited_and_can_be_overridden() {
        let mut shaper = Shaper::new();
        let red = Color::hex(0xff0000);
        let blue = Color::hex(0x0000ff);
        let root = div()
            .text_color(red)
            .child(text("a"))
            .child(text("b").text_color(blue));
        let (_, scene) = lay(root, &mut shaper);
        let colors: Vec<Color> = scene.texts().map(|t| t.color).collect();
        assert_eq!(colors, vec![red, blue]);
    }

    #[test]
    fn hover_changes_paint_and_clicks_go_to_the_frontmost_handler() {
        let mut shaper = Shaper::new();
        let idle = Color::hex(0xeeeeee);
        let hot = Color::hex(0xff8800);
        let build = || -> Element<()> {
            div()
                .row()
                .child(
                    div()
                        .w(100.)
                        .h(50.)
                        .bg(idle)
                        .hover_bg(hot)
                        .on_click(|_, _| {})
                        .child(div().size(10.)),
                )
                .child(div().w(100.).h(50.).bg(idle).hover_bg(hot))
        };

        let (laid, scene) = layout_and_paint(
            build(),
            SIZE,
            (50., 25.),
            Color::hex(0xffffff),
            &mut shaper,
            &mut ScrollStore::new(),
        );
        let quads: Vec<&Quad> = scene.quads().collect();
        assert_eq!(quads.len(), 2);
        assert_eq!(
            quads[0].background, hot,
            "the pointer is over the first box"
        );
        assert_eq!(quads[1].background, idle);
        assert_eq!(
            laid.click_target((5., 5.)),
            Some(1),
            "a click on the inner child bubbles up to the handler"
        );
        assert_eq!(
            laid.click_target((150., 25.)),
            None,
            "the second box has no handler"
        );
        assert_eq!(laid.cursor_at((50., 25.)), Cursor::Pointer);
        assert_eq!(laid.cursor_at((150., 25.)), Cursor::Default);

        let (_, away) = layout_and_paint(
            build(),
            SIZE,
            (350., 200.),
            Color::hex(0xffffff),
            &mut shaper,
            &mut ScrollStore::new(),
        );
        assert_eq!(
            away.quads().next().unwrap().background,
            idle,
            "no hover when the pointer is elsewhere"
        );
    }

    #[test]
    fn a_gradient_background_reaches_the_painted_quad() {
        let mut shaper = Shaper::new();
        let (a, b) = (Color::hex(0xffffff), Color::hex(0x000000));
        let (_, scene) = lay(div().w(50.).h(50.).bg_gradient(140., a, b), &mut shaper);
        assert_eq!(
            scene.quads().next().unwrap().gradients.as_slice(),
            &[Gradient::linear(140.).stop(a).stop(b)]
        );
    }

    #[test]
    fn a_shadow_reaches_the_painted_quad_even_without_a_fill() {
        let mut shaper = Shaper::new();
        let color = Color::hex(0x000000).with_alpha(0.25);
        let (_, scene) = lay(div().w(50.).h(50.).shadow(0., 4., 12., color), &mut shaper);
        let quad = scene
            .quads()
            .next()
            .expect("a shadow alone still paints a quad");
        assert_eq!(
            quad.shadows.as_slice(),
            &[Shadow::new(0., 4., 12., 0., color)]
        );
    }

    #[test]
    fn an_inset_shadow_reaches_the_painted_quad() {
        let mut shaper = Shaper::new();
        let white = Color::hex(0xffffff).with_alpha(0.6);
        let (_, scene) = lay(
            div()
                .w(50.)
                .h(50.)
                .bg(Color::hex(0x336699))
                .inset_shadow(0., 1., 0., white),
            &mut shaper,
        );
        let quad = scene.quads().next().unwrap();
        assert_eq!(
            quad.inset_shadows.as_slice(),
            &[Shadow::new(0., 1., 0., 0., white)]
        );
        assert!(quad.shadows.is_empty());
    }

    #[test]
    fn a_backdrop_blur_reaches_the_painted_quad_after_what_is_behind_it() {
        let mut shaper = Shaper::new();
        let root = div()
            .child(div().w(100.).h(100.).bg(Color::hex(0xff0000)))
            .child(
                div()
                    .w(50.)
                    .h(50.)
                    .bg(Color::hex(0xffffff).with_alpha(0.3))
                    .backdrop_blur(24., 1.9),
            );
        let (_, scene) = lay(root, &mut shaper);
        let quads: Vec<&Quad> = scene.quads().collect();
        assert_eq!(quads[0].backdrop_blur, None);
        assert_eq!(
            quads[1].backdrop_blur,
            Some(BackdropBlur {
                radius: 24.,
                saturate: 1.9
            }),
            "later items blur earlier ones"
        );
    }

    #[test]
    fn background_layers_stack_in_the_order_given_over_the_background_color() {
        let mut shaper = Shaper::new();
        let glow = Gradient::radial((0.1, 0.1), crate::scene::RadialSize::Ellipse(500., 360.))
            .stop(Color::hex(0xff00ff))
            .stop_at(Color::TRANSPARENT, 0.7);
        let base = Gradient::linear(160.)
            .stop(Color::hex(0x111122))
            .stop(Color::hex(0x221133));
        let el = div()
            .w(50.)
            .h(50.)
            .bg(Color::hex(0x000000))
            .bg_layer(base)
            .bg_layer(glow);
        let (_, scene) = lay(el, &mut shaper);
        let quad = scene.quads().next().unwrap();
        assert_eq!(quad.background, Color::hex(0x000000));
        assert_eq!(quad.gradients.as_slice(), &[base, glow]);

        let (_, scene) = lay(
            div()
                .w(50.)
                .h(50.)
                .bg(Color::hex(0))
                .bg_layer(base)
                .bg_layers([glow]),
            &mut shaper,
        );
        assert_eq!(
            scene.quads().next().unwrap().gradients.as_slice(),
            &[glow],
            "bg_layers replaces"
        );
        let (_, scene) = lay(
            div()
                .w(50.)
                .h(50.)
                .bg(Color::hex(0))
                .bg_gradient(90., Color::hex(1), Color::hex(2)),
            &mut shaper,
        );
        let quad = scene.quads().next().unwrap();
        assert_eq!(
            (quad.background, quad.gradients.len()),
            (Color::TRANSPARENT, 1),
            "bg_gradient replaces the color"
        );
    }

    #[test]
    fn several_shadows_with_spreads_reach_the_quad_in_order() {
        let mut shaper = Shaper::new();
        let (a, b) = (
            Shadow::new(0., 2., 4., 0., Color::hex(0)),
            Shadow::new(0., 30., 80., -10., Color::hex(0x111111)),
        );
        let inner = Shadow::new(0., 1., 0., 0., Color::hex(0xffffff));
        let el = div()
            .w(50.)
            .h(50.)
            .shadow_layer(a)
            .shadow_layer(b)
            .inset_shadows([inner, inner]);
        let (_, scene) = lay(el, &mut shaper);
        let quad = scene.quads().next().unwrap();
        assert_eq!(quad.shadows.as_slice(), &[a, b]);
        assert_eq!(quad.inset_shadows.len(), 2);
        let (_, scene) = lay(
            div()
                .w(50.)
                .h(50.)
                .shadow_layer(a)
                .shadow(1., 1., 1., Color::hex(0)),
            &mut shaper,
        );
        assert_eq!(
            scene.quads().next().unwrap().shadows.len(),
            1,
            "the old call replaces"
        );
    }

    fn square_icon(size: f32) -> std::sync::Arc<crate::icon::IconData> {
        use crate::icon::{IconCommand, IconData, IconShape, IconStroke, LineCap, LineJoin};
        let stroke = IconStroke {
            width: 2.,
            cap: LineCap::Round,
            join: LineJoin::Round,
            miter_limit: 4.,
            opacity: 1.,
        };
        let shape = IconShape {
            commands: vec![
                IconCommand::MoveTo(2., 2.),
                IconCommand::LineTo(size - 2., size - 2.),
            ],
            transform: [1., 0., 0., 1., 0., 0.],
            fill: None,
            stroke: Some(stroke),
        };
        std::sync::Arc::new(IconData::new(Rect::new(0., 0., size, size), vec![shape]))
    }

    #[test]
    fn an_icon_is_a_layout_box_sized_by_its_view_box_or_size_and_tinted_by_the_inherited_color() {
        use crate::element::icon_from;
        let mut shaper = Shaper::new();
        let red = Color::hex(0xff0000);
        let blue = Color::hex(0x0000ff);
        let root = div()
            .row()
            .gap(10.)
            .text_color(red)
            .child(icon_from(square_icon(24.)))
            .child(icon_from(square_icon(24.)).size(16.).text_color(blue))
            .child(div().w(30.).h(30.));
        let (laid, scene) = lay(root, &mut shaper);
        assert_eq!(
            b(&laid, 1),
            (0., 0., 24., 24.),
            "defaults to the viewBox size"
        );
        assert_eq!(
            b(&laid, 2),
            (34., 0., 16., 16.),
            ".size() overrides it and the box takes part in the flex layout"
        );
        assert_eq!(b(&laid, 3), (60., 0., 30., 30.));
        let icons: Vec<_> = scene.icons().collect();
        assert_eq!(icons.len(), 2);
        assert_eq!(
            (icons[0].bounds, icons[0].color),
            (Rect::new(0., 0., 24., 24.), red),
            "inherits the text color"
        );
        assert_eq!(
            (icons[1].bounds, icons[1].color),
            (Rect::new(34., 0., 16., 16.), blue),
            "its own color wins"
        );
    }

    #[test]
    fn icons_are_clipped_scrolled_and_hit_like_any_box() {
        use crate::element::icon_from;
        let mut shaper = Shaper::new();
        let mut store = ScrollStore::new();
        let row = |i: usize| {
            icon_from(square_icon(24.)).on_click(move |_, _| {
                let _ = i;
            })
        };
        let root: Element<()> = div().child(
            div()
                .id("s")
                .h(40.)
                .overflow_y_scroll()
                .child(row(0))
                .child(row(1))
                .child(row(2)),
        );
        let (laid, scene) = layout_and_paint(
            root,
            SIZE,
            NOWHERE,
            Color::hex(0xffffff),
            &mut shaper,
            &mut store,
        );
        let clips: Vec<_> = scene.icons().map(|i| i.clip).collect();
        assert_eq!(clips.len(), 3);
        assert!(
            clips
                .iter()
                .all(|c| *c == Some(Rect::new(0., 0., 400., 40.))),
            "cut off at the container: {clips:?}"
        );
        assert_eq!(
            laid.click_target((5., 5.)),
            Some(2),
            "an icon can be a click target (the first icon is node 2)"
        );
    }

    #[test]
    fn a_hover_style_replaces_gradients_shadows_and_borders_only_while_hovered() {
        let mut shaper = Shaper::new();
        let (idle_line, glow) = (Color::hex(0x333333), Color::hex(0xff8800));
        let accent = Gradient::linear(90.)
            .stop(Color::TRANSPARENT)
            .stop(glow)
            .stop(Color::TRANSPARENT);
        let halo = Shadow::new(0., 0., 12., 2., glow.with_alpha(0.6));
        let build = || -> Element<()> {
            div().col().child(
                div()
                    .h(2.)
                    .bg(idle_line)
                    .border(1., idle_line)
                    .shadow_layer(Shadow::new(0., 1., 2., 0., Color::hex(0)))
                    .hover(|h| {
                        h.bg_layers([accent])
                            .shadows([halo])
                            .inset_shadows([halo])
                            .border_color(glow)
                            .bg(Color::hex(0x111111))
                    }),
            )
        };
        let paint = |mouse| {
            layout_and_paint(
                build(),
                SIZE,
                mouse,
                Color::hex(0xffffff),
                &mut Shaper::new(),
                &mut ScrollStore::new(),
            )
            .1
        };
        let _ = &mut shaper;

        let idle = paint(NOWHERE);
        let q = idle.quads().next().unwrap();
        assert_eq!((q.background, q.border_color), (idle_line, idle_line));
        assert!(q.gradients.is_empty() && q.shadows.len() == 1 && q.inset_shadows.is_empty());

        let hot = paint((50., 1.));
        let q = hot.quads().next().unwrap();
        assert_eq!(q.gradients.as_slice(), &[accent]);
        assert_eq!(q.shadows.as_slice(), &[halo], "replaced, not added to");
        assert_eq!(q.inset_shadows.as_slice(), &[halo]);
        assert_eq!((q.background, q.border_color), (Color::hex(0x111111), glow));
    }

    #[test]
    fn an_empty_hover_list_removes_the_layers_and_hover_bg_keeps_working() {
        let el = || -> Element<()> {
            div().child(
                div()
                    .h(10.)
                    .bg(Color::hex(0x222222))
                    .hover_bg(Color::hex(0x444444))
                    .bg_layer(Gradient::linear(0.).stop(Color::hex(1)).stop(Color::hex(2)))
                    .hover(|h| h.bg_layers([])),
            )
        };
        let paint = |mouse| {
            layout_and_paint(
                el(),
                SIZE,
                mouse,
                Color::hex(0xffffff),
                &mut Shaper::new(),
                &mut ScrollStore::new(),
            )
            .1
        };
        assert_eq!(paint(NOWHERE).quads().next().unwrap().gradients.len(), 1);
        let hot = paint((5., 5.));
        let q = hot.quads().next().unwrap();
        assert!(q.gradients.is_empty());
        assert_eq!(
            q.background,
            Color::hex(0x444444),
            "hover_bg still applies without a hover background override"
        );

        // A background in the hover style wins over hover_bg.
        let both = || -> Element<()> {
            div().child(
                div()
                    .h(10.)
                    .bg(Color::hex(0x222222))
                    .hover_bg(Color::hex(0x444444))
                    .hover(|h| h.bg(Color::hex(0x666666))),
            )
        };
        let scene = layout_and_paint(
            both(),
            SIZE,
            (5., 5.),
            Color::hex(0xffffff),
            &mut Shaper::new(),
            &mut ScrollStore::new(),
        )
        .1;
        assert_eq!(
            scene.quads().next().unwrap().background,
            Color::hex(0x666666)
        );
    }

    #[test]
    fn a_hover_text_color_reaches_text_and_icons_below_unless_they_set_their_own() {
        let (idle, hot, own) = (
            Color::hex(0x888888),
            Color::hex(0xffffff),
            Color::hex(0x00ff00),
        );
        let el = || -> Element<()> {
            div().child(
                div()
                    .h(60.)
                    .text_color(idle)
                    .hover(|h| h.text_color(hot))
                    .child(text("inherits"))
                    .child(crate::element::icon_from(square_icon(16.)))
                    .child(text("own").text_color(own)),
            )
        };
        let colors = |mouse| {
            let scene = layout_and_paint(
                el(),
                SIZE,
                mouse,
                Color::hex(0xffffff),
                &mut Shaper::new(),
                &mut ScrollStore::new(),
            )
            .1;
            (
                scene.texts().map(|t| t.color).collect::<Vec<_>>(),
                scene.icons().map(|i| i.color).collect::<Vec<_>>(),
            )
        };
        assert_eq!(colors(NOWHERE), (vec![idle, own], vec![idle]));
        assert_eq!(
            colors((5., 5.)),
            (vec![hot, own], vec![hot]),
            "text and icon follow the hover color, the explicit one keeps its own"
        );
    }

    fn alpha_close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn opacity_multiplies_the_alpha_of_every_kind_of_item_in_the_subtree() {
        use crate::element::{icon_from, paths};
        let red = Color::hex(0xff0000);
        let glow = Color::hex(0x00ff00).with_alpha(0.8);
        let el = || -> Element<()> {
            div().child(
                div()
                    .opacity(0.5)
                    .col()
                    .child(
                        div()
                            .w(50.)
                            .h(20.)
                            .bg(red.with_alpha(0.6))
                            .border(1., red)
                            .bg_layer(Gradient::linear(90.).stop(red).stop(Color::TRANSPARENT))
                            .shadow_layer(Shadow::new(0., 2., 4., 0., glow))
                            .inset_shadow_layer(Shadow::new(0., 1., 0., 0., glow))
                            .opacity(0.5), // nested: 0.5 * 0.5
                    )
                    .child(text("hi").text_color(red))
                    .child(icon_from(square_icon(16.)).text_color(red))
                    .child(paths(vec![
                        Path::stroke(red, 2.).move_to(0., 0.).line_to(10., 10.),
                    ])),
            )
        };
        let scene = layout_and_paint(
            el(),
            SIZE,
            NOWHERE,
            Color::hex(0xffffff),
            &mut Shaper::new(),
            &mut ScrollStore::new(),
        )
        .1;
        let q = scene.quads().next().unwrap();
        assert!(
            alpha_close(q.background.a, 0.6 * 0.25),
            "bg: {}",
            q.background.a
        );
        assert!(alpha_close(q.border_color.a, 0.25));
        let stop_alphas: Vec<f32> = q
            .gradients
            .iter()
            .flat_map(|g| g.stops.iter().map(|s| s.color.a))
            .collect();
        assert!(
            stop_alphas
                .iter()
                .zip([0.25, 0.])
                .all(|(a, b)| alpha_close(*a, b)),
            "{stop_alphas:?}"
        );
        assert!(
            alpha_close(q.shadows.as_slice()[0].color.a, 0.8 * 0.25)
                && alpha_close(q.inset_shadows.as_slice()[0].color.a, 0.8 * 0.25)
        );
        assert!(
            alpha_close(scene.texts().next().unwrap().color.a, 0.5),
            "text takes the parent's 0.5"
        );
        assert!(alpha_close(scene.icons().next().unwrap().color.a, 0.5));
        assert!(alpha_close(scene.paths().next().unwrap().color.a, 0.5));
        // Colors keep their hue, only alpha changes.
        assert_eq!((q.border_color.r, q.border_color.g), (1., 0.));
    }

    #[test]
    fn full_opacity_changes_nothing_and_zero_hides_everything_and_hover_can_fade_in() {
        let build = |o: f32| -> Element<()> {
            div().child(
                div()
                    .w(30.)
                    .h(30.)
                    .bg(Color::hex(0xff0000))
                    .opacity(o)
                    .child(text("x")),
            )
        };
        let paint = |el, mouse| {
            layout_and_paint(
                el,
                SIZE,
                mouse,
                Color::hex(0xffffff),
                &mut Shaper::new(),
                &mut ScrollStore::new(),
            )
            .1
        };
        let full = paint(build(1.), NOWHERE);
        assert_eq!(
            (
                full.quads().next().unwrap().background.a,
                full.texts().next().unwrap().color.a
            ),
            (1., 1.)
        );
        let none = paint(build(0.), NOWHERE);
        assert_eq!(
            (
                none.quads().next().unwrap().background.a,
                none.texts().next().unwrap().color.a
            ),
            (0., 0.)
        );
        assert_eq!(
            paint(build(7.), NOWHERE)
                .quads()
                .next()
                .unwrap()
                .background
                .a,
            1.,
            "clamped to 1"
        );

        // A dim element that brightens while hovered.
        let el = || -> Element<()> {
            div().child(
                div()
                    .w(30.)
                    .h(30.)
                    .bg(Color::hex(0xff0000))
                    .opacity(0.4)
                    .hover(|h| h.opacity(1.)),
            )
        };
        assert!(alpha_close(
            paint(el(), NOWHERE).quads().next().unwrap().background.a,
            0.4
        ));
        assert_eq!(
            paint(el(), (5., 5.)).quads().next().unwrap().background.a,
            1.
        );
    }

    #[test]
    fn fractions_resolve_against_the_parent_and_margins_and_grow_factors_shift_the_layout() {
        let mut shaper = Shaper::new();
        // A 200x40 track with a fill that is 37% wide and half as tall.
        let root = div().col().child(
            div()
                .w(200.)
                .h(40.)
                .child(div().w_frac(0.37).h_frac(0.5).bg(Color::hex(0xff0000))),
        );
        let (laid, _) = lay(root, &mut shaper);
        assert_eq!(b(&laid, 2), (0., 0., 74., 20.));

        // A row of three: a fixed box with margins, then flex children sharing the rest 1 : 2.
        let root = div()
            .row()
            .child(div().w(40.).h(10.).ml(5.).mr(15.))
            .child(div().h(10.).grow())
            .child(div().h(10.).grow_by(2.));
        let (laid, _) = lay(root, &mut shaper);
        assert_eq!(b(&laid, 1), (5., 0., 40., 10.), "ml pushes it right");
        // 400 - (5 + 40 + 15) = 340 shared 1 : 2, starting after the right margin.
        let (second, third) = (b(&laid, 2), b(&laid, 3));
        assert_eq!(second.0, 60.);
        assert!(
            (second.2 - 340. / 3.).abs() <= 1. && (third.2 - 680. / 3.).abs() <= 1.,
            "{second:?} {third:?}"
        );
        assert!((third.0 - (60. + second.2)).abs() <= 1.);
    }

    /// A 100x50 clipped container holding a quad and a menu overlay that sticks out of it, followed by
    /// a sibling that is painted later in the tree.
    fn with_menu() -> Element<()> {
        div()
            .col()
            .child(
                div()
                    .w(100.)
                    .h(50.)
                    .overflow_hidden()
                    .child(div().w(100.).h(50.).bg(Color::hex(0x111111)))
                    .child(
                        div()
                            .overlay()
                            .left(60.)
                            .top(30.)
                            .w(100.)
                            .h(80.)
                            .bg(Color::hex(0xff0000))
                            .on_click(|_, _| {})
                            .child(div().w(20.).h(20.).bg(Color::hex(0x00ff00))),
                    ),
            )
            .child(
                div()
                    .w(200.)
                    .h(200.)
                    .bg(Color::hex(0x2222ff))
                    .hover_bg(Color::hex(0x8888ff))
                    .on_click(|_, _| {}),
            )
    }

    #[test]
    fn an_overlay_paints_last_is_positioned_like_an_absolute_element_and_is_not_clipped() {
        let mut shaper = Shaper::new();
        let (laid, scene) = lay(with_menu(), &mut shaper);
        let colors: Vec<Color> = scene.quads().map(|q| q.background).collect();
        let hex = Color::hex;
        assert_eq!(
            colors,
            vec![hex(0x111111), hex(0x2222ff), hex(0xff0000), hex(0x00ff00)],
            "the overlay and its child come after the later sibling"
        );
        let quads: Vec<&Quad> = scene.quads().collect();
        assert_eq!(
            quads[0].clip,
            Some(Rect::new(0., 0., 100., 50.)),
            "normal children are cut off at the container"
        );
        assert_eq!(
            quads[2].clip, None,
            "an overlay ignores its ancestors' clips"
        );
        assert_eq!(quads[3].clip, None, "and so do its descendants");
        assert_eq!(
            quads[2].bounds,
            Rect::new(60., 30., 100., 80.),
            "left/top relative to the parent, extending past it"
        );
        assert_eq!(
            b(&laid, 5),
            (0., 50., 200., 200.),
            "the overlay takes no room in the flow: the sibling sits right below the container"
        );
    }

    #[test]
    fn an_overlay_gets_hit_testing_priority_and_blocks_hover_and_clicks_underneath() {
        let mut shaper = Shaper::new();
        let paint = |mouse| {
            layout_and_paint(
                with_menu(),
                SIZE,
                mouse,
                Color::hex(0xffffff),
                &mut Shaper::new(),
                &mut ScrollStore::new(),
            )
        };
        let _ = &mut shaper;
        // (80, 70) is outside the 100x50 container, over the sibling, and inside the overlay.
        let (laid, scene) = paint((80., 70.));
        let overlay = laid
            .click_target((80., 70.))
            .expect("something is clickable there");
        assert_eq!(
            laid.bounds_of(overlay),
            Rect::new(60., 30., 100., 80.),
            "the overlay, not the sibling below it"
        );
        let sibling = scene.quads().find(|q| q.bounds.w == 200.).unwrap();
        assert_eq!(
            sibling.background,
            Color::hex(0x2222ff),
            "the covered sibling is not hovered"
        );
        // Where the overlay does not reach, the sibling is clickable and hovers as usual.
        let (laid, scene) = paint((10., 120.));
        assert_eq!(
            laid.bounds_of(laid.click_target((10., 120.)).unwrap()),
            Rect::new(0., 50., 200., 200.)
        );
        assert_eq!(
            scene
                .quads()
                .find(|q| q.bounds.w == 200.)
                .unwrap()
                .background,
            Color::hex(0x8888ff)
        );
    }

    #[test]
    fn later_overlays_are_above_earlier_ones_and_nested_overlays_above_their_parent() {
        let mut shaper = Shaper::new();
        let tile = |c: u32| {
            div()
                .overlay()
                .left(0.)
                .top(0.)
                .w(50.)
                .h(50.)
                .bg(Color::hex(c))
                .on_click(|_, _| {})
        };
        let root = div()
            .child(tile(0xaa0000))
            .child(div().w(10.).h(10.).bg(Color::hex(0x00aa00)))
            .child(
                tile(0x0000aa).child(
                    div()
                        .w(30.)
                        .h(30.)
                        .bg(Color::hex(0x00aaaa))
                        .child(tile(0xaaaa00)),
                ),
            );
        let (laid, scene) = lay(root, &mut shaper);
        let colors: Vec<Color> = scene.quads().map(|q| q.background).collect();
        let hex = Color::hex;
        assert_eq!(
            colors,
            vec![
                hex(0x00aa00),
                hex(0xaa0000),
                hex(0x0000aa),
                hex(0x00aaaa),
                hex(0xaaaa00)
            ]
        );
        let top = laid.click_target((5., 5.)).unwrap();
        assert_eq!(laid.bounds_of(top), Rect::new(0., 0., 50., 50.));
        assert_eq!(
            laid.bounds_of(top),
            laid.bounds_of(laid.click_target((5., 5.)).unwrap())
        );
    }

    fn list(rows: usize) -> Element<()> {
        let mut inner = div().id("list").h(100.).overflow_y_scroll();
        for _ in 0..rows {
            inner = inner.child(div().h(30.).on_click(|_, _| {}));
        }
        div().child(inner)
    }

    #[test]
    fn a_scroll_container_knows_its_range_clips_children_and_moves_them() {
        let mut shaper = Shaper::new();
        let mut store = ScrollStore::new();
        let (laid, _) = layout_and_paint(
            list(10),
            SIZE,
            NOWHERE,
            Color::hex(0xffffff),
            &mut shaper,
            &mut store,
        );
        assert_eq!(b(&laid, 1), (0., 0., 400., 100.));
        assert_eq!(
            laid.nodes[1].scroll_max,
            (0., 200.),
            "10 rows of 30 in a 100 tall viewport"
        );
        assert_eq!(
            laid.nodes[2].clip,
            Some(Rect::new(0., 0., 400., 100.)),
            "children are cut off at the container"
        );
        assert_eq!(b(&laid, 3).1, 30.);

        store.insert(ElementId::new("list"), (0., 50.));
        let (laid, _) = layout_and_paint(
            list(10),
            SIZE,
            NOWHERE,
            Color::hex(0xffffff),
            &mut shaper,
            &mut store,
        );
        assert_eq!(b(&laid, 2).1, -50., "scrolled by 50");
        assert_eq!(b(&laid, 3).1, -20.);

        store.insert(ElementId::new("list"), (0., 9999.));
        let (laid, _) = layout_and_paint(
            list(10),
            SIZE,
            NOWHERE,
            Color::hex(0xffffff),
            &mut shaper,
            &mut store,
        );
        assert_eq!(
            store[&ElementId::new("list")],
            (0., 200.),
            "an out-of-range position is clamped"
        );
        assert_eq!(
            b(&laid, 11).1,
            70.,
            "the last row ends at the bottom of the viewport"
        );
    }

    #[test]
    fn content_scrolled_out_of_view_cannot_be_clicked() {
        let mut shaper = Shaper::new();
        let (laid, _) = layout_and_paint(
            list(10),
            SIZE,
            NOWHERE,
            Color::hex(0xffffff),
            &mut shaper,
            &mut ScrollStore::new(),
        );
        assert_eq!(
            laid.click_target((10., 50.)),
            Some(3),
            "y=50 falls in the second row (30..60)"
        );
        assert_eq!(
            laid.click_target((10., 280.)),
            None,
            "the ninth row lies below the viewport, cut off"
        );
    }

    #[test]
    fn wheel_goes_to_the_innermost_container_that_can_move_then_to_the_outer_one() {
        let mut shaper = Shaper::new();
        let mut store = ScrollStore::new();
        let build = || -> Element<()> {
            let mut inner = div().id("inner").h(50.).overflow_y_scroll();
            for _ in 0..4 {
                inner = inner.child(div().h(30.));
            }
            let mut outer = div().id("outer").h(150.).overflow_y_scroll().child(inner);
            for _ in 0..6 {
                outer = outer.child(div().h(40.));
            }
            div().child(outer)
        };
        let at = (10., 20.);
        let (laid, _) = layout_and_paint(
            build(),
            SIZE,
            at,
            Color::hex(0xffffff),
            &mut shaper,
            &mut store,
        );
        laid.scroll_by(at, (0., -30.), &mut store);
        assert_eq!(store[&ElementId::new("inner")], (0., 30.));
        assert!(
            store
                .get(&ElementId::new("outer"))
                .is_none_or(|o| o.1 == 0.),
            "the inner list took it"
        );

        let (laid, _) = layout_and_paint(
            build(),
            SIZE,
            at,
            Color::hex(0xffffff),
            &mut shaper,
            &mut store,
        );
        laid.scroll_by(at, (0., -100.), &mut store);
        assert_eq!(
            store[&ElementId::new("inner")],
            (0., 70.),
            "the inner list scrolls to its end"
        );
        let (laid, _) = layout_and_paint(
            build(),
            SIZE,
            at,
            Color::hex(0xffffff),
            &mut shaper,
            &mut store,
        );
        laid.scroll_by(at, (0., -30.), &mut store);
        assert_eq!(
            store[&ElementId::new("outer")],
            (0., 30.),
            "at its end, the inner list passes the wheel outward"
        );
    }

    #[test]
    fn a_contained_list_keeps_the_wheel_at_its_end_and_when_it_cannot_move() {
        let mut shaper = Shaper::new();
        let mut store = ScrollStore::new();
        let build = |rows: usize, contain: bool| -> Element<()> {
            let mut inner = div().id("inner").h(50.).overflow_y_scroll();
            if contain {
                inner = inner.scroll_contain();
            }
            for _ in 0..rows {
                inner = inner.child(div().h(30.));
            }
            let mut outer = div().id("outer").h(150.).overflow_y_scroll().child(inner);
            for _ in 0..6 {
                outer = outer.child(div().h(40.));
            }
            div().child(outer)
        };
        let at = (10., 20.);
        let mut wheel = |rows, contain, dy, store: &mut ScrollStore| {
            let (laid, _) = layout_and_paint(
                build(rows, contain),
                SIZE,
                at,
                Color::hex(0xffffff),
                &mut shaper,
                store,
            );
            laid.scroll_by(at, (0., dy), store);
        };
        let outer = |store: &ScrollStore| store.get(&ElementId::new("outer")).map_or(0., |o| o.1);
        // at its end the list keeps the wheel
        wheel(4, true, -500., &mut store);
        wheel(4, true, -30., &mut store);
        assert_eq!(store[&ElementId::new("inner")], (0., 70.));
        assert_eq!(
            outer(&store),
            0.,
            "the contained list does not pass the wheel on"
        );
        // and so does one with nothing to scroll
        wheel(1, true, -30., &mut store);
        assert_eq!(outer(&store), 0., "a list that fits still keeps the wheel");
        // the default still hands it on
        wheel(1, false, -30., &mut store);
        assert_eq!(
            outer(&store),
            30.,
            "without the option the wheel goes outward"
        );
    }

    #[test]
    fn a_thumb_is_painted_on_top_only_when_asked_for_and_needed() {
        let mut shaper = Shaper::new();
        let thumb = Color::hex(0x123456);
        let build = |rows: usize, bar: bool| -> Element<()> {
            let mut inner = div().id("t").h(100.).overflow_y_scroll();
            if bar {
                inner = inner.scrollbar(thumb);
            }
            for _ in 0..rows {
                inner = inner.child(div().h(30.).bg(Color::hex(0xffffff)));
            }
            div().child(inner)
        };
        let mut count = |rows, bar| {
            let (_, scene) = layout_and_paint(
                build(rows, bar),
                SIZE,
                NOWHERE,
                Color::hex(0xffffff),
                &mut shaper,
                &mut ScrollStore::new(),
            );
            let last_is_thumb = scene.quads().last().is_some_and(|q| q.background == thumb);
            (
                scene.quads().filter(|q| q.background == thumb).count(),
                last_is_thumb,
            )
        };
        assert_eq!(
            count(10, true),
            (1, true),
            "drawn after the rows it overlaps"
        );
        assert_eq!(count(2, true), (0, false), "nothing to scroll: no thumb");
        assert_eq!(count(10, false), (0, false), "not asked for");
    }

    #[test]
    fn absolute_elements_leave_the_flow_and_sit_relative_to_their_parent() {
        let mut shaper = Shaper::new();
        let root = div()
            .p(10.)
            .child(
                div()
                    .w(200.)
                    .h(100.)
                    .child(div().w(50.).h(20.))
                    .child(div().absolute().left(10.).top(20.).w(30.).h(40.))
                    .child(div().absolute().right(5.).bottom(5.).w(30.).h(40.))
                    .child(div().inset(0.)),
            )
            .child(div().h(10.));
        let (laid, _) = lay(root, &mut shaper);
        assert_eq!(b(&laid, 1), (10., 10., 200., 100.));
        assert_eq!(
            b(&laid, 2),
            (10., 10., 50., 20.),
            "in-flow children ignore the absolute ones"
        );
        assert_eq!(
            b(&laid, 3),
            (20., 30., 30., 40.),
            "left/top from the parent's corner"
        );
        assert_eq!(
            b(&laid, 4),
            (175., 65., 30., 40.),
            "right/bottom from the parent's far corner"
        );
        assert_eq!(
            b(&laid, 5),
            (10., 10., 200., 100.),
            "inset(0) fills the parent"
        );
        assert_eq!(
            b(&laid, 6),
            (10., 110., 380., 10.),
            "the next sibling sits right below the parent"
        );
    }

    #[test]
    fn an_image_surface_is_sized_by_its_buffer_placed_by_its_view_and_clipped_to_its_box() {
        use crate::{
            element::image_surface,
            image::{ImageBuffer, ImageView},
        };
        let buffer = ImageBuffer::new(40, 30);
        let view = ImageView::new().zoom(2.).pan(-10., 5.);
        let root: Element<()> = div()
            .p(10.)
            .child(image_surface(&buffer, view))
            .child(image_surface(&buffer, view).w(50.).h(20.).opacity(0.5));
        let (_, scene) = layout_and_paint(
            root,
            (200., 200.),
            (0., 0.),
            Color::hex(0xffffff),
            &mut Shaper::new(),
            &mut ScrollStore::new(),
        );
        let images: Vec<_> = scene.images().collect();
        assert_eq!(images.len(), 2);
        // First: 40x30 at (10, 10); the image's corner is at pan from there.
        assert_eq!(
            (images[0].origin, images[0].zoom, images[0].clip),
            ((0., 15.), 2., Some(Rect::new(10., 10., 40., 30.)))
        );
        // Second: resized by the style, below the first; the clip is its own box, not the image's.
        assert_eq!(
            (images[1].origin, images[1].clip),
            ((0., 45.), Some(Rect::new(10., 40., 50., 20.)))
        );
        assert!(images[1].opacity < 0.6 && images[0].opacity == 1.);
        assert_eq!(
            images[0].buffer.id(),
            buffer.id(),
            "the element shares the app's buffer"
        );
    }
}
