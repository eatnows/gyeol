//! Describing a UI: [`div`] and [`text`] elements with a chainable style API.
//!
//! An [`Element<S>`] tree is rebuilt from the app state `S` every frame. Handlers such as
//! [`Element::on_click`] receive `&mut S`, so an interaction is just a change to the state; the next
//! frame's tree reflects it.
use std::hash::{Hash, Hasher};

use crate::{
    event::{Modifiers, MouseButton},
    icon::IconData,
    pointer::PointerKind,
    rich::Span,
    scene::{
        BackdropBlur, Capped, Color, Gradient, MAX_GRADIENT_LAYERS, MAX_SHADOWS, Path, Shadow,
    },
    shell::Cx,
};

/// A size along one axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// As big as the content (or the flex algorithm) says.
    Auto,
    /// Logical pixels.
    Px(f32),
    /// A fraction of the parent, `0.0..=1.0`.
    Fraction(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Row,
    Column,
}

/// Placement across the main axis' perpendicular ("cross axis").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
    Center,
    Stretch,
}

/// Placement along the main axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    End,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// What happens to content that does not fit inside an element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overflow {
    /// Drawn outside the element's box.
    #[default]
    Visible,
    /// Cut off at the element's box.
    Hidden,
    /// Cut off, and scrollable with the wheel or trackpad. Give the element an [`Element::id`] so its
    /// scroll position survives from frame to frame.
    Scroll,
}

impl Overflow {
    /// Clipping applies on both axes, so an axis left visible becomes hidden.
    fn max_hidden(self) -> Overflow {
        if self == Overflow::Visible {
            Overflow::Hidden
        } else {
            self
        }
    }
}

/// Identifies an element across frames (for scroll positions). Made from any hashable value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ElementId(pub u64);

impl ElementId {
    pub fn new(value: impl Hash) -> ElementId {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        value.hash(&mut hasher);
        ElementId(hasher.finish())
    }
}

/// The mouse cursor shown over an element.
///
/// `#[non_exhaustive]`: later versions may add cursors, so a `match` on it needs a wildcard arm.
/// [`Cursor::Default`] means "no opinion": an element left at it shows its parent's cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cursor {
    #[default]
    Default,
    Pointer,
    Text,
    /// East-west arrows, for dragging a vertical divider (CSS `col-resize`).
    ResizeHorizontal,
    /// North-south arrows, for dragging a horizontal divider (CSS `row-resize`).
    ResizeVertical,
    /// An open hand: something that can be dragged (CSS `grab`).
    Grab,
    /// A closed hand: something being dragged (CSS `grabbing`).
    Grabbing,
    /// A circle with a slash: the action is not available (CSS `not-allowed`).
    NotAllowed,
    /// No pointer at all (CSS `cursor: none`), for a canvas that draws its own. It lasts only while the
    /// mouse is over the element: the pointer comes back past its edge, over a child that asks for
    /// another cursor, over an [`Element::overlay`] that is not inside it, or when the window loses
    /// focus. It is re-checked after every frame, so an element that disappears or moves away under a
    /// still mouse gives the pointer back too.
    ///
    /// [`Cursor::Default`] only means "no opinion", so a plain child inside keeps the pointer hidden:
    /// give such a child (a toolbar, say) an explicit cursor such as [`Cursor::Pointer`], or put it
    /// outside this element. After the window regains focus the pointer stays visible until the mouse
    /// moves.
    None,
}

/// Everything about how an element is laid out and painted. Edges are `[top, right, bottom, left]`.
#[derive(Clone, Debug)]
pub struct Style {
    pub direction: Direction,
    pub wrap: bool,
    /// Taken out of the flow and placed by [`Style::inset`] relative to its parent.
    pub absolute: bool,
    /// Painted above everything else and not clipped by ancestors; see [`Element::overlay`].
    pub overlay: bool,
    /// Distances from the parent's edges when `absolute`: top, right, bottom, left.
    pub inset: [Option<f32>; 4],
    pub gap: f32,
    pub padding: [f32; 4],
    pub margin: [f32; 4],
    pub width: Length,
    pub height: Length,
    pub min_width: Option<f32>,
    pub min_height: Option<f32>,
    pub max_width: Option<f32>,
    pub max_height: Option<f32>,
    pub grow: f32,
    pub shrink: f32,
    /// The size along the main axis before free space is shared out; `Auto` means the content's size.
    pub basis: Length,
    pub align_items: Option<Align>,
    pub align_self: Option<Align>,
    pub justify: Option<Justify>,
    pub background: Option<Color>,
    /// Gradient layers over `background`, bottom first.
    pub gradients: Capped<Gradient, MAX_GRADIENT_LAYERS>,
    /// Outer shadows, bottom first.
    pub shadows: Capped<Shadow, MAX_SHADOWS>,
    /// Inset shadows, bottom first.
    pub inset_shadows: Capped<Shadow, MAX_SHADOWS>,
    pub backdrop_blur: Option<BackdropBlur>,
    pub border_width: f32,
    /// Per-side border widths `[top, right, bottom, left]`; when set they replace `border_width`.
    pub border_sides: Option<[f32; 4]>,
    pub border_color: Color,
    /// Corner radii: top-left, top-right, bottom-right, bottom-left.
    pub radii: [f32; 4],
    pub hover_background: Option<Color>,
    /// Multiplies the alpha of this element and everything below it; 1 is opaque. See [`Element::opacity`].
    pub opacity: f32,
    /// Paint overrides applied while the pointer is over the element or one of its descendants.
    pub hover: HoverStyle,
    /// Inherited by descendants that do not set their own.
    pub text_color: Option<Color>,
    pub text_size: Option<f32>,
    pub text_family: Option<&'static str>,
    /// CSS-style weight (400 regular, 700 bold); see [`Element::text_weight`].
    pub text_weight: Option<u16>,
    pub text_italic: Option<bool>,
    /// Line height as a multiple of the text size; see [`Element::line_height`].
    pub text_line_height: Option<f32>,
    /// Wrap this text element into several lines at the width layout gives it; see [`Element::wrap_text`].
    pub text_wrap: bool,
    pub cursor: Cursor,
    /// Clockwise rotation in degrees about the element's center; see [`Element::rotate`].
    pub rotate: f32,
    /// Uniform scale about the center, 1 for none; see [`Element::scale`].
    pub scale: f32,
    /// Shift of the painted element in pixels; see [`Element::translate`].
    pub translate: (f32, f32),
    /// Eases changes of the rotation, scale and translation over this long; see [`Element::transform_transition`].
    pub transform_transition: Option<std::time::Duration>,
    /// Multiplies the color saturation of this element's paint and its descendants'; see [`Element::saturate`].
    pub saturate: f32,
    /// Paint overrides while the pointer is pressed on the element (or a descendant) and still over it.
    pub pressed: HoverStyle,
    /// Paint overrides while the element has keyboard focus that was reached with the keyboard.
    pub focus_visible: HoverStyle,
    /// Ignores the pointer (and keyboard focus) for this element and its descendants.
    pub disabled: bool,
    /// A stop for Tab / Shift+Tab; see [`Element::focusable`].
    pub focusable: bool,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    /// Color of the scroll thumb drawn while the content overflows; none draws no thumb.
    pub scrollbar: Option<Color>,
    /// Keeps the wheel inside this scroll container; see [`Element::scroll_contain`].
    pub scroll_contain: bool,
}

impl Style {
    /// The border widths in effect: `[top, right, bottom, left]`.
    pub fn border_edges(&self) -> [f32; 4] {
        self.border_sides.unwrap_or([self.border_width; 4])
    }
}

impl Default for Style {
    fn default() -> Self {
        Style {
            direction: Direction::Column,
            wrap: false,
            absolute: false,
            overlay: false,
            inset: [None; 4],
            gap: 0.,
            padding: [0.; 4],
            margin: [0.; 4],
            width: Length::Auto,
            height: Length::Auto,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            grow: 0.,
            shrink: 0.,
            basis: Length::Auto,
            align_items: None,
            align_self: None,
            justify: None,
            background: None,
            gradients: Capped::default(),
            shadows: Capped::default(),
            inset_shadows: Capped::default(),
            backdrop_blur: None,
            border_width: 0.,
            border_sides: None,
            border_color: Color::TRANSPARENT,
            radii: [0.; 4],
            hover_background: None,
            opacity: 1.,
            hover: HoverStyle::default(),
            text_color: None,
            text_size: None,
            text_family: None,
            text_weight: None,
            text_italic: None,
            text_line_height: None,
            text_wrap: false,
            cursor: Cursor::Default,
            rotate: 0.,
            scale: 1.,
            translate: (0., 0.),
            transform_transition: None,
            saturate: 1.,
            pressed: HoverStyle::default(),
            focus_visible: HoverStyle::default(),
            disabled: false,
            focusable: false,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            scrollbar: None,
            scroll_contain: false,
        }
    }
}

/// Paint-affecting style that replaces the element's own while it is hovered (the pointer is over it
/// or a descendant, like CSS `:hover`). Everything unset keeps the normal style. Set through
/// [`Element::hover`].
///
/// Layer lists replace the normal ones whole, so `bg_layers([])` removes the gradients on hover
/// and `shadows([glow])` swaps the shadows for one glow.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HoverStyle {
    pub background: Option<Color>,
    pub gradients: Option<Capped<Gradient, MAX_GRADIENT_LAYERS>>,
    pub shadows: Option<Capped<Shadow, MAX_SHADOWS>>,
    pub inset_shadows: Option<Capped<Shadow, MAX_SHADOWS>>,
    pub border_color: Option<Color>,
    /// Replaces the element's own [`Element::opacity`] while hovered.
    pub opacity: Option<f32>,
    /// The text color of the element's text and icons, and of descendants that do not set their own.
    pub text_color: Option<Color>,
    /// Replaces the element's own [`Element::scale`].
    pub scale: Option<f32>,
    /// Replaces the element's own [`Element::translate`].
    pub translate: Option<(f32, f32)>,
}

impl HoverStyle {
    pub fn bg(mut self, color: Color) -> Self {
        self.background = Some(color);
        self
    }

    /// Replaces the gradient layers (bottom first); an empty list removes them.
    pub fn bg_layers(mut self, layers: impl IntoIterator<Item = Gradient>) -> Self {
        self.gradients = Some(layers.into_iter().collect());
        self
    }

    /// Replaces the outer shadows; an empty list removes them.
    pub fn shadows(mut self, shadows: impl IntoIterator<Item = Shadow>) -> Self {
        self.shadows = Some(shadows.into_iter().collect());
        self
    }

    /// Replaces the inset shadows; an empty list removes them.
    pub fn inset_shadows(mut self, shadows: impl IntoIterator<Item = Shadow>) -> Self {
        self.inset_shadows = Some(shadows.into_iter().collect());
        self
    }

    pub fn border_color(mut self, color: Color) -> Self {
        self.border_color = Some(color);
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = Some(opacity.clamp(0., 1.));
        self
    }

    pub fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Scales the element about its center while this style applies (CSS `transform: scale(..)`).
    pub fn scale(mut self, factor: f32) -> Self {
        self.scale = Some(factor);
        self
    }

    /// Shifts the painted element by `(x, y)` pixels while this style applies.
    pub fn translate(mut self, x: f32, y: f32) -> Self {
        self.translate = Some((x, y));
        self
    }
}

pub type Handler<S> = Box<dyn Fn(&mut S, &mut Cx)>;

/// A mouse press, move or release aimed at an element.
#[derive(Clone, Copy, Debug)]
pub struct MouseEvent {
    /// Position in the window, in logical pixels.
    pub pos: (f32, f32),
    /// Position relative to the element's top-left corner (scrolling included).
    pub local: (f32, f32),
    /// The element's size in logical pixels, so `local.0 / size.0` is how far across it the pointer
    /// is (a slider or scrub bar). While the pointer is captured by a drag this is the captured
    /// element's size, wherever the pointer is.
    pub size: (f32, f32),
    pub button: MouseButton,
    /// What is pointing: a mouse, a pen tip or a pen's eraser. See [`crate::pointer`] for platform support.
    pub pointer: PointerKind,
    /// 0 to 1. A mouse reports 1 while a button is down, 0 otherwise; a pen reports its pressure.
    pub pressure: f32,
    /// How far a pen leans (x and y, -1 to 1); `None` for a mouse or a pen that cannot tell. Every sample
    /// since the previous event is in [`Cx::pointer_samples`].
    pub tilt: Option<(f32, f32)>,
    /// 1 for a single click, 2 for a double click, and so on.
    pub click_count: u32,
    pub modifiers: Modifiers,
}

pub type MouseHandler<S> = Box<dyn Fn(&mut S, &mut Cx, MouseEvent)>;

/// Told the [`Span::id`] of the clicked span of a [`rich_text`].
pub type SpanHandler<S> = Box<dyn Fn(&mut S, &mut Cx, u64)>;

pub(crate) enum Kind<S> {
    Div(Vec<Element<S>>),
    Text(String),
    Rich(Vec<Span>, Option<SpanHandler<S>>),
    Paths(Vec<Path>),
    Icon(std::sync::Arc<IconData>),
    Image(crate::image::ImageBuffer, crate::image::ImageView),
}

/// A node of the UI tree. Build one with [`div`] or [`text`].
pub struct Element<S> {
    pub(crate) id: Option<ElementId>,
    pub(crate) style: Style,
    pub(crate) kind: Kind<S>,
    pub(crate) tooltip: Option<String>,
    pub(crate) on_click: Option<Handler<S>>,
    pub(crate) on_mouse_down: Option<MouseHandler<S>>,
    pub(crate) on_drag: Option<MouseHandler<S>>,
    pub(crate) on_mouse_up: Option<MouseHandler<S>>,
    pub(crate) on_mouse_down_outside: Option<Handler<S>>,
}

/// A container. Children stack vertically; call [`Element::row`] for a horizontal row.
pub fn div<S>() -> Element<S> {
    Element {
        id: None,
        style: Style::default(),
        tooltip: None,
        kind: Kind::Div(Vec::new()),
        on_click: None,
        on_mouse_down: None,
        on_drag: None,
        on_mouse_up: None,
        on_mouse_down_outside: None,
    }
}

/// Text in the size and color inherited from its parents: a single line, or one for each line break in
/// it, unless [`Element::wrap_text`] lets it wrap.
pub fn text<S>(content: impl Into<String>) -> Element<S> {
    Element {
        id: None,
        style: Style::default(),
        tooltip: None,
        kind: Kind::Text(content.into()),
        on_click: None,
        on_mouse_down: None,
        on_drag: None,
        on_mouse_up: None,
        on_mouse_down_outside: None,
    }
}

/// Text whose runs differ in weight, slant, family, color and decoration, in the size and color
/// inherited from its parents. It lays out, wraps ([`Element::wrap_text`]) and measures like one
/// [`text`]; make runs clickable with [`Span::id`] and [`Element::on_span_click`]. A span link is
/// a left mouse click only: it takes no keyboard focus and cannot be activated from the keyboard.
pub fn rich_text<S>(spans: impl IntoIterator<Item = Span>) -> Element<S> {
    Element {
        kind: Kind::Rich(spans.into_iter().collect(), None),
        ..text("")
    }
}

/// A layout element that paints stroked paths in its own local coordinate system.
///
/// Paths are moved to the element's top-left after layout, so they naturally participate in
/// absolute positioning, scrolling and clipping like any other element.
pub fn paths<S>(items: Vec<Path>) -> Element<S> {
    Element {
        id: None,
        style: Style::default(),
        tooltip: None,
        kind: Kind::Paths(items),
        on_click: None,
        on_mouse_down: None,
        on_drag: None,
        on_mouse_up: None,
        on_mouse_down_outside: None,
    }
}

/// A vector icon, drawn crisply at any size and device scale in the text color it inherits (SVG
/// `currentColor`). It is a normal layout box: `.size(16.)`, `.w()`/`.h()` set its size (the default is
/// the SVG's `viewBox` size), and `.text_color(c)` on it or an ancestor tints it. Needs the `svg` feature;
/// see [`IconData::parse`] for the SVG subset.
///
/// ```ignore
/// icon(include_str!("chevron-right.svg")).size(16.).text_color(Color::hex(0xffffff))
/// ```
#[cfg(feature = "svg")]
pub fn icon<S>(svg: &str) -> Element<S> {
    icon_from(IconData::cached(svg))
}

/// Like [`icon`], for an icon that is already parsed (or built by hand), without the `svg` feature.
pub fn icon_from<S>(data: std::sync::Arc<IconData>) -> Element<S> {
    let mut style = Style::default();
    style.width = Length::Px(data.view_box.w);
    style.height = Length::Px(data.view_box.h);
    Element {
        id: None,
        style,
        tooltip: None,
        kind: Kind::Icon(data),
        on_click: None,
        on_mouse_down: None,
        on_drag: None,
        on_mouse_up: None,
        on_mouse_down_outside: None,
    }
}

/// A pixel image the app owns, drawn with the zoom, pan and sampling of `view` and clipped to the
/// element's box. By default the element is as big as the image (`.w()`/`.h()`/`.grow()` resize it;
/// the image keeps its own pixel size times `view.zoom`). The pixels are read from `buffer` at paint time and
/// uploaded to the GPU only when its revision changed; see [`crate::image`].
///
/// ```ignore
/// image_surface(&self.canvas, self.view).w(600.).h(400.).on_drag(|s, _, e| { /* e.local -> pixel */ })
/// ```
pub fn image_surface<S>(
    buffer: &crate::image::ImageBuffer,
    view: crate::image::ImageView,
) -> Element<S> {
    let mut style = Style::default();
    let (w, h) = buffer.size();
    style.width = Length::Px(w as f32);
    style.height = Length::Px(h as f32);
    Element {
        id: None,
        style,
        tooltip: None,
        kind: Kind::Image(buffer.clone(), view),
        on_click: None,
        on_mouse_down: None,
        on_drag: None,
        on_mouse_up: None,
        on_mouse_down_outside: None,
    }
}

impl<S> Element<S> {
    /// Shows a short label near this element while the pointer hovers over it or its descendants.
    /// The label floats above other content, ignores ancestor clipping, and does not receive input.
    /// It appears below the element when there is room, otherwise above it.
    ///
    /// ```
    /// # use gyeol::{div, Element};
    /// let button: Element<()> = div().size(32.).tooltip("Grid");
    /// ```
    pub fn tooltip(mut self, label: impl Into<String>) -> Self {
        self.tooltip = Some(label.into());
        self
    }

    /// Names this element so state kept for it (its scroll position) survives from frame to frame.
    /// Ids must be unique among the elements that need one.
    pub fn id(mut self, id: impl Hash) -> Self {
        self.id = Some(ElementId::new(id));
        self
    }

    pub fn child(mut self, child: Element<S>) -> Self {
        if let Kind::Div(children) = &mut self.kind {
            children.push(child);
        }
        self
    }

    pub fn children(mut self, more: impl IntoIterator<Item = Element<S>>) -> Self {
        if let Kind::Div(children) = &mut self.kind {
            children.extend(more);
        }
        self
    }

    /// Called when the primary mouse button is pressed and released over this element (or a descendant
    /// without a handler of its own).
    /// Give the element an [`Element::id`] to identify it across layout changes during the click.
    pub fn on_click(mut self, handler: impl Fn(&mut S, &mut Cx) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self.style.cursor = Cursor::Pointer;
        self
    }

    /// Called when a mouse button goes down over this element (or a descendant without a handler of
    /// its own). If the element also has [`Element::on_drag`] or [`Element::on_mouse_up`], it then
    /// receives the mouse until the button is released, even outside its bounds. Such elements need
    /// an [`Element::id`] so the drag survives the tree being rebuilt each frame.
    pub fn on_mouse_down(
        mut self,
        handler: impl Fn(&mut S, &mut Cx, MouseEvent) + 'static,
    ) -> Self {
        self.on_mouse_down = Some(Box::new(handler));
        self
    }

    /// Called for every mouse move while a press that started on this element is held.
    pub fn on_drag(mut self, handler: impl Fn(&mut S, &mut Cx, MouseEvent) + 'static) -> Self {
        self.on_drag = Some(Box::new(handler));
        self
    }

    /// Called when the button of a press that started on this element is released.
    /// Runs when the mouse is pressed anywhere but on this element or one of its descendants, so a menu
    /// or popover can close itself. "On" means what the pointer would hit: a press inside this element's
    /// box that lands on an [`Element::overlay`] above it (which is not its descendant) counts as outside,
    /// and a press on a descendant that sticks out of the box does not. Fires for every mouse button, before
    /// the press is delivered to the element that was hit.
    pub fn on_mouse_down_outside(mut self, handler: impl Fn(&mut S, &mut Cx) + 'static) -> Self {
        self.on_mouse_down_outside = Some(Box::new(handler));
        self
    }

    pub fn on_mouse_up(mut self, handler: impl Fn(&mut S, &mut Cx, MouseEvent) + 'static) -> Self {
        self.on_mouse_up = Some(Box::new(handler));
        self
    }

    // ---- layout ----------------------------------------------------------------------------

    /// Takes this element out of its parent's flow and positions it with [`Element::top`],
    /// [`Element::left`], ... relative to the parent (for overlays, carets, popups). It paints above
    /// the siblings that come before it.
    pub fn absolute(mut self) -> Self {
        self.style.absolute = true;
        self
    }

    /// Makes this element a layer that floats over the whole window, for dropdown menus, popovers and
    /// tooltips:
    ///
    /// - it is positioned like an [`Element::absolute`] element, relative to its parent's box
    ///   (`.top()`, `.left()`, ... place it), and takes no room in the layout;
    /// - it and its subtree paint above everything that is not an overlay, wherever it sits in the tree,
    ///   and are **not** clipped by `overflow_hidden` or scrolling ancestors;
    /// - it gets pointer events before the elements underneath: they are neither hovered nor clicked
    ///   where the overlay covers them (even where it is transparent);
    /// - of several overlays, the one later in the tree is above the earlier ones, and an overlay inside
    ///   another is above it.
    ///
    /// Events still bubble to the overlay's ancestors in the tree, so a button that contains its own menu
    /// stays hovered while the menu is. Pair with [`Element::on_mouse_down_outside`] to close it.
    pub fn overlay(mut self) -> Self {
        self.style.overlay = true;
        self
    }

    pub fn top(mut self, px: f32) -> Self {
        self.style.inset[0] = Some(px);
        self
    }

    pub fn right(mut self, px: f32) -> Self {
        self.style.inset[1] = Some(px);
        self
    }

    pub fn bottom(mut self, px: f32) -> Self {
        self.style.inset[2] = Some(px);
        self
    }

    pub fn left(mut self, px: f32) -> Self {
        self.style.inset[3] = Some(px);
        self
    }

    /// Absolute, filling the parent (all four edges at `px`).
    pub fn inset(mut self, px: f32) -> Self {
        self.style.absolute = true;
        self.style.inset = [Some(px); 4];
        self
    }

    pub fn row(mut self) -> Self {
        self.style.direction = Direction::Row;
        self
    }

    pub fn col(mut self) -> Self {
        self.style.direction = Direction::Column;
        self
    }

    pub fn wrap(mut self) -> Self {
        self.style.wrap = true;
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.style.gap = gap;
        self
    }

    pub fn p(mut self, all: f32) -> Self {
        self.style.padding = [all; 4];
        self
    }

    pub fn px(mut self, x: f32) -> Self {
        self.style.padding[1] = x;
        self.style.padding[3] = x;
        self
    }

    pub fn py(mut self, y: f32) -> Self {
        self.style.padding[0] = y;
        self.style.padding[2] = y;
        self
    }

    pub fn pt(mut self, v: f32) -> Self {
        self.style.padding[0] = v;
        self
    }

    pub fn pb(mut self, v: f32) -> Self {
        self.style.padding[2] = v;
        self
    }

    pub fn pl(mut self, v: f32) -> Self {
        self.style.padding[3] = v;
        self
    }

    pub fn pr(mut self, v: f32) -> Self {
        self.style.padding[1] = v;
        self
    }

    pub fn m(mut self, all: f32) -> Self {
        self.style.margin = [all; 4];
        self
    }

    pub fn ml(mut self, v: f32) -> Self {
        self.style.margin[3] = v;
        self
    }

    pub fn mr(mut self, v: f32) -> Self {
        self.style.margin[1] = v;
        self
    }

    pub fn mt(mut self, v: f32) -> Self {
        self.style.margin[0] = v;
        self
    }

    pub fn mb(mut self, v: f32) -> Self {
        self.style.margin[2] = v;
        self
    }

    pub fn w(mut self, px: f32) -> Self {
        self.style.width = Length::Px(px);
        self
    }

    pub fn h(mut self, px: f32) -> Self {
        self.style.height = Length::Px(px);
        self
    }

    pub fn size(self, px: f32) -> Self {
        self.w(px).h(px)
    }

    /// Width as a fraction of the parent's width, `0.0..=1.0` (`w_frac(0.37)` is `width: 37%`). The parent
    /// needs a definite width for this to resolve.
    pub fn w_frac(mut self, fraction: f32) -> Self {
        self.style.width = Length::Fraction(fraction);
        self
    }

    /// Height as a fraction of the parent's height, `0.0..=1.0`.
    pub fn h_frac(mut self, fraction: f32) -> Self {
        self.style.height = Length::Fraction(fraction);
        self
    }

    pub fn w_full(mut self) -> Self {
        self.style.width = Length::Fraction(1.);
        self
    }

    pub fn h_full(mut self) -> Self {
        self.style.height = Length::Fraction(1.);
        self
    }

    pub fn min_w(mut self, px: f32) -> Self {
        self.style.min_width = Some(px);
        self
    }

    pub fn min_h(mut self, px: f32) -> Self {
        self.style.min_height = Some(px);
        self
    }

    pub fn max_w(mut self, px: f32) -> Self {
        self.style.max_width = Some(px);
        self
    }

    pub fn max_h(mut self, px: f32) -> Self {
        self.style.max_height = Some(px);
        self
    }

    /// Takes a share of the free space along the parent's main axis, starting from nothing (like CSS
    /// `flex: 1`), so its own content size does not push the others out.
    pub fn grow(self) -> Self {
        self.grow_by(1.)
    }

    /// Like [`Element::grow`] with a flex-grow factor: free space is shared out in proportion to the
    /// factors (`grow_by(2.)` takes twice what a `grow()` sibling does).
    pub fn grow_by(mut self, factor: f32) -> Self {
        self.style.grow = factor;
        self.style.shrink = 1.;
        self.style.basis = Length::Px(0.);
        self
    }

    /// Lets this element get smaller than its size when its parent runs out of room. Elements keep
    /// their size by default.
    pub fn shrink(mut self) -> Self {
        self.style.shrink = 1.;
        self
    }

    pub fn items(mut self, align: Align) -> Self {
        self.style.align_items = Some(align);
        self
    }

    pub fn items_center(self) -> Self {
        self.items(Align::Center)
    }

    pub fn align_self(mut self, align: Align) -> Self {
        self.style.align_self = Some(align);
        self
    }

    pub fn justify(mut self, justify: Justify) -> Self {
        self.style.justify = Some(justify);
        self
    }

    pub fn justify_center(self) -> Self {
        self.justify(Justify::Center)
    }

    pub fn justify_between(self) -> Self {
        self.justify(Justify::SpaceBetween)
    }

    pub fn justify_end(self) -> Self {
        self.justify(Justify::End)
    }

    // ---- overflow ----------------------------------------------------------------------------

    /// Cuts off content outside this element's box.
    pub fn overflow_hidden(mut self) -> Self {
        self.style.overflow_x = Overflow::Hidden;
        self.style.overflow_y = Overflow::Hidden;
        self
    }

    /// Scrolls vertically when the content is taller than the element. Also give it a fixed or
    /// bounded height and an [`Element::id`].
    pub fn overflow_y_scroll(mut self) -> Self {
        self.style.overflow_y = Overflow::Scroll;
        self.style.overflow_x = self.style.overflow_x.max_hidden();
        self
    }

    pub fn overflow_x_scroll(mut self) -> Self {
        self.style.overflow_x = Overflow::Scroll;
        self.style.overflow_y = self.style.overflow_y.max_hidden();
        self
    }

    /// Keeps the wheel over this scroll container to itself: once it cannot move any further, or when its content
    /// does not overflow at all, the rest of the wheel is dropped instead of scrolling the container around it.
    /// Without this a list that hit its end hands the wheel to the nearest scrolling ancestor.
    pub fn scroll_contain(mut self) -> Self {
        self.style.scroll_contain = true;
        self
    }

    /// Draws a scroll thumb in `color` while the content overflows.
    pub fn scrollbar(mut self, color: Color) -> Self {
        self.style.scrollbar = Some(color);
        self
    }

    // ---- painting --------------------------------------------------------------------------

    pub fn bg(mut self, color: Color) -> Self {
        self.style.background = Some(color);
        self
    }

    /// Fills with a two-stop linear gradient (CSS angle in degrees: 0 up, 90 right, 180 down) instead of
    /// the background color and any layers set so far. For stops, radial gradients or stacking use
    /// [`Element::bg_layer`] / [`Element::bg_layers`].
    pub fn bg_gradient(mut self, angle: f32, from: Color, to: Color) -> Self {
        self.style.background = None;
        self.style.gradients.clear();
        self.style
            .gradients
            .push(Gradient::linear(angle).stop(from).stop(to));
        self
    }

    /// Paints `gradient` over the background color and the layers added so far (CSS multiple
    /// backgrounds, but bottom first: CSS lists the top layer first). At most 4 layers are kept.
    pub fn bg_layer(mut self, gradient: Gradient) -> Self {
        self.style.gradients.push(gradient);
        self
    }

    /// Replaces the gradient layers, bottom first.
    pub fn bg_layers(mut self, layers: impl IntoIterator<Item = Gradient>) -> Self {
        self.style.gradients = layers.into_iter().collect();
        self
    }

    /// Sets the one blurred drop shadow (CSS `box-shadow: x y blur color`), replacing any set so far.
    /// For a spread or several shadows use [`Element::shadow_layer`] / [`Element::shadows`].
    pub fn shadow(mut self, x: f32, y: f32, blur: f32, color: Color) -> Self {
        self.style.shadows.clear();
        self.style.shadows.push(Shadow::new(x, y, blur, 0., color));
        self
    }

    /// Adds an outer shadow over the ones added so far (up to 4). CSS lists the top shadow first; here
    /// the first added is at the bottom.
    pub fn shadow_layer(mut self, shadow: Shadow) -> Self {
        self.style.shadows.push(shadow);
        self
    }

    /// Replaces the outer shadows, bottom first.
    pub fn shadows(mut self, shadows: impl IntoIterator<Item = Shadow>) -> Self {
        self.style.shadows = shadows.into_iter().collect();
        self
    }

    /// Sets the one inner shadow or highlight (CSS `box-shadow: inset x y blur color`), replacing any
    /// set so far. For a spread or several use [`Element::inset_shadow_layer`] / [`Element::inset_shadows`].
    pub fn inset_shadow(mut self, x: f32, y: f32, blur: f32, color: Color) -> Self {
        self.style.inset_shadows.clear();
        self.style
            .inset_shadows
            .push(Shadow::new(x, y, blur, 0., color));
        self
    }

    /// Adds an inset shadow over the ones added so far (up to 4).
    pub fn inset_shadow_layer(mut self, shadow: Shadow) -> Self {
        self.style.inset_shadows.push(shadow);
        self
    }

    /// Replaces the inset shadows, bottom first.
    pub fn inset_shadows(mut self, shadows: impl IntoIterator<Item = Shadow>) -> Self {
        self.style.inset_shadows = shadows.into_iter().collect();
        self
    }

    /// Blurs and saturates what is painted behind the element (CSS `backdrop-filter: blur(r) saturate(s)`),
    /// within its rounded shape, before its own background is drawn. `radius` is the gaussian's standard
    /// deviation in logical pixels.
    pub fn backdrop_blur(mut self, radius: f32, saturate: f32) -> Self {
        self.style.backdrop_blur = Some(BackdropBlur { radius, saturate });
        self
    }

    /// Fades this element and its whole subtree (CSS `opacity`): the alpha of backgrounds, gradients,
    /// shadows, borders, text, icons and paths is multiplied by `opacity` (`0.0..=1.0`), and by the
    /// opacity of every ancestor.
    ///
    /// This is a per-item approximation: each thing is faded on its own, so where two items inside the
    /// subtree overlap you see the lower one through the upper one, which a true group opacity (render the
    /// subtree, then fade the result) would hide. A backdrop blur is not faded.
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.style.opacity = opacity.clamp(0., 1.);
        self
    }

    /// Overrides paint while hovered: `div().hover(|h| h.bg_layers([glow]).shadows([halo]))`. The
    /// element repaints when the pointer enters and leaves. Works alongside [`Element::hover_bg`].
    pub fn hover(mut self, style: impl FnOnce(HoverStyle) -> HoverStyle) -> Self {
        self.style.hover = style(self.style.hover);
        self
    }

    pub fn hover_bg(mut self, color: Color) -> Self {
        self.style.hover_background = Some(color);
        self
    }

    pub fn border(mut self, width: f32, color: Color) -> Self {
        self.style.border_width = width;
        self.style.border_sides = None;
        self.style.border_color = color;
        self
    }

    /// A border with a width per side, `[top, right, bottom, left]` like CSS `border-width: 0 1.5px 1.5px 0`
    /// (a side of 0 has no border). Corners where a bordered side meets an unbordered one end square
    /// edges; rounded corners keep the larger neighbouring width.
    pub fn border_sides(mut self, widths: [f32; 4], color: Color) -> Self {
        self.style.border_sides = Some(widths);
        self.style.border_color = color;
        self
    }

    pub fn rounded(mut self, radius: f32) -> Self {
        self.style.radii = [radius; 4];
        self
    }

    /// Sets each corner's radius: top-left, top-right, bottom-right, bottom-left.
    pub fn rounded_corners(mut self, radii: [f32; 4]) -> Self {
        self.style.radii = radii;
        self
    }

    /// Rounds only the top corners (e.g. a header inside a rounded box).
    pub fn rounded_top(mut self, radius: f32) -> Self {
        self.style.radii[0] = radius;
        self.style.radii[1] = radius;
        self
    }

    /// Rounds only the bottom corners.
    pub fn rounded_bottom(mut self, radius: f32) -> Self {
        self.style.radii[2] = radius;
        self.style.radii[3] = radius;
        self
    }

    pub fn text_color(mut self, color: Color) -> Self {
        self.style.text_color = Some(color);
        self
    }

    /// Lets a [`text`] element wrap onto several lines instead of running on in one: at spaces, or
    /// between characters when a single word is wider than the line (unspaced Korean and CJK break
    /// anywhere). It wraps at the width available to it (a fixed `.w()`, the parent's width when it
    /// stretches, or the parent's `max_width`) and its height grows with the line count; `\n` always
    /// starts a new line. Off by default: only `\n` starts a new line. Has no effect on other elements.
    pub fn wrap_text(mut self) -> Self {
        self.style.text_wrap = true;
        self
    }

    /// Calls `handler` with the [`Span::id`] when a click lands on a span of a [`rich_text`] that has
    /// one (the pointer turns into a hand over it). Clicks elsewhere in the text go on to
    /// [`Element::on_click`] and the elements around it as usual. Has no effect on other elements.
    pub fn on_span_click(mut self, handler: impl Fn(&mut S, &mut Cx, u64) + 'static) -> Self {
        if let Kind::Rich(_, slot) = &mut self.kind {
            *slot = Some(Box::new(handler));
        }
        self
    }

    pub fn text_size(mut self, size: f32) -> Self {
        self.style.text_size = Some(size);
        self
    }

    /// Sets the font family (by name) for this element's text and its descendants'.
    pub fn text_family(mut self, family: &'static str) -> Self {
        self.style.text_family = Some(family);
        self
    }

    pub fn text_bold(self) -> Self {
        self.text_weight(700)
    }

    /// CSS `font-weight` as a number (`500` medium, `600` semibold, `700` bold; `1..=1000`), inherited
    /// by descendants. Variable fonts render the exact weight, others their nearest one.
    pub fn text_weight(mut self, weight: u16) -> Self {
        self.style.text_weight = Some(weight.clamp(1, 1000));
        self
    }

    /// CSS `line-height` as a number: each line of text is `times` the text size tall (rounded to whole
    /// pixels), with the glyphs in the middle of it. Inherited by descendants; 1.4 when never set, and for
    /// a number that is not positive and finite.
    ///
    /// A [`text_input`](crate::text_input) takes
    /// [`InputStyle::line_height`](crate::InputStyle::line_height) instead. Give both the same number and
    /// text keeps its place when it turns into a field.
    ///
    /// ```
    /// use gyeol::{Element, div, text};
    /// let note: Element<()> = div().line_height(1.9).child(text("two\nlines").wrap_text());
    /// ```
    pub fn line_height(mut self, times: f32) -> Self {
        self.style.text_line_height = Some(times);
        self
    }

    pub fn text_italic(mut self) -> Self {
        self.style.text_italic = Some(true);
        self
    }

    pub fn cursor(mut self, cursor: Cursor) -> Self {
        self.style.cursor = cursor;
        self
    }

    /// Turns the element clockwise by `degrees` about its center (CSS `transform: rotate(..)`). Layout
    /// is unaffected: the element keeps its size and place in the flow, and only its paint and hit
    /// area turn. Everything inside turns with it (text, icons, images, paths, borders, shadows), and
    /// nested rotations add up. Pointer events and hover use the turned shape.
    ///
    /// Limits: clipping stays axis-aligned, so a turned element's own `overflow` is not applied to its
    /// content; a backdrop blur is not applied to turned quads. Layout queries report the unturned box.
    pub fn rotate(mut self, degrees: f32) -> Self {
        self.style.rotate = degrees;
        self
    }

    /// Eases changes of [`Element::rotate`] over `duration` instead of jumping (CSS
    /// `transition: transform .15s`), smoothly from wherever the turn currently is. Needs
    /// [`Element::id`] so the element is recognised from frame to frame; without an id the turn changes
    /// at once. Frames are requested on their own while it moves.
    pub fn rotate_transition(self, duration: std::time::Duration) -> Self {
        self.transform_transition(duration)
    }

    /// Scales the element's paint about its center by `factor` (CSS `transform: scale(..)`); layout is
    /// unaffected. Composes with [`Element::rotate`] and [`Element::translate`], and has the same limits
    /// as rotation (axis-aligned clipping, no backdrop blur). The style given to
    /// [`Element::hover`], [`Element::pressed`] or [`Element::focus_visible`] may override it.
    pub fn scale(mut self, factor: f32) -> Self {
        self.style.scale = factor;
        self
    }

    /// Shifts the element's paint by `(x, y)` pixels (CSS `translate`), in the parent's units, so it is
    /// not scaled by this element's own [`Element::scale`]. Layout and the flow are unaffected.
    pub fn translate(mut self, x: f32, y: f32) -> Self {
        self.style.translate = (x, y);
        self
    }

    /// Eases changes of rotation, scale and translation (from [`Element::rotate`], [`Element::scale`],
    /// [`Element::translate`] or a state style such as [`Element::pressed`]) over `duration`, smoothly
    /// from wherever they currently are (CSS `transition: transform .08s`). Needs [`Element::id`] so the
    /// element is recognised from frame to frame; without an id the change is instant. Frames are
    /// requested on their own while it moves.
    pub fn transform_transition(mut self, duration: std::time::Duration) -> Self {
        self.style.transform_transition = Some(duration);
        self
    }

    /// Multiplies the color saturation of everything this element and its descendants paint (CSS
    /// `filter: saturate(..)`): 1 changes nothing, 0 is grayscale. Applied to each color (backgrounds,
    /// gradients, borders, shadows, text, icons, paths) rather than to the rendered result, which looks
    /// the same for saturations up to 1 except that **images are not affected**. Nested values multiply.
    pub fn saturate(mut self, amount: f32) -> Self {
        self.style.saturate = amount.max(0.);
        self
    }

    /// Paint overrides while a mouse button is pressed on this element (or a descendant) and the
    /// pointer is still over it (CSS `:active`). They win over [`Element::hover`] and
    /// [`Element::focus_visible`]; release the button or move off the element and they end.
    pub fn pressed(mut self, style: impl FnOnce(HoverStyle) -> HoverStyle) -> Self {
        self.style.pressed = style(self.style.pressed);
        self
    }

    /// Paint overrides while this element has keyboard focus that Tab or Shift+Tab moved there (CSS
    /// `:focus-visible`: clicking with the mouse does not show them). They win over [`Element::hover`].
    /// Needs [`Element::focusable`].
    pub fn focus_visible(mut self, style: impl FnOnce(HoverStyle) -> HoverStyle) -> Self {
        self.style.focus_visible = style(self.style.focus_visible);
        self
    }

    /// Makes the element a Tab / Shift+Tab stop, in tree order. While it has focus that Tab moved there,
    /// Enter and Space call its [`Element::on_click`]. Clicking it only makes Tab continue from it: it
    /// does not show [`Element::focus_visible`], and Enter and Space do not press it again. Clicking
    /// anything else clears focus. Focus is remembered by [`Element::id`] (without one, by the
    /// element's position among the focusable ones), so give stops ids when the tree changes. Key events
    /// still reach [`View::event`](crate::View::event), so an app that also has text fields decides
    /// for itself who owns Tab.
    pub fn focusable(mut self) -> Self {
        self.style.focusable = true;
        self
    }

    /// Ignores the pointer and keyboard focus on this element and its descendants while `disabled`
    /// (CSS `pointer-events: none`): no hover, pressed, click, press, drag, scroll or cursor, and no
    /// Tab stop. The pointer sees what is behind it instead. The element still paints, so style the
    /// disabled look yourself (for example with [`Element::opacity`] and [`Element::saturate`]).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.style.disabled = disabled;
        self
    }
}
