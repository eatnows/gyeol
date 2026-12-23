//! **gyeol** (결): a native UI toolkit for Rust, written from scratch on winit, wgpu and cosmic-text.
//!
//! Early days: a renderer-agnostic [`Scene`], a wgpu [`Renderer`], a [`Shaper`] for measuring text,
//! input [`Event`]s (including input-method composition for Korean and friends), and a [`shell`]
//! that opens a window and runs an [`App`].

pub mod element;
mod error;
pub mod event;
mod gpu;
pub mod icon;
#[cfg(feature = "svg")]
mod icon_render;
pub mod image;
mod image_render;
pub mod input;
mod layout;
pub mod list;
pub mod pointer;
pub mod renderer;
pub mod rich;
pub mod scene;
pub mod shaper;
pub mod shell;
pub mod snapshot;
pub mod testing;
mod text;
pub mod view;

// Everything that depends on the operating system goes through `crate::os`, chosen here and nowhere else.
// Each system has a module of its own; `unsupported` lists what one has to provide and stands in for the
// systems without one. To add a system, add its module and its line here, and name it in the two
// `cfg`s of `unsupported`.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as os;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as os;

// Also compiled on Windows, which takes from it what it does not implement yet.
#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use unsupported as os;

#[cfg(feature = "svg")]
pub use element::icon;
pub use element::{
    Align, Cursor, Direction, Element, ElementId, HoverStyle, Justify, Length, MouseEvent,
    Overflow, Style, div, icon_from, image_surface, paths, rich_text, text,
};
pub use error::{Error, Result};
pub use event::{
    Event, Ime, Key, KeyCode, Modifiers, MouseButton, NamedKey, PhysicalKey, ScrollDelta,
    SystemTheme,
};
pub use icon::{
    FillRule, Icon, IconCommand, IconData, IconFill, IconShape, IconStroke, LineCap, LineJoin,
};
pub use image::{Checkerboard, ImageBuffer, ImageDraw, ImageFilter, ImageView, PixelRect};
pub use input::{EnterKey, InputChange, InputStyle, TextInput, cycle_focus, text_input};
pub use list::{list_rows, uniform_list};
pub use pointer::{PointerKind, PointerSample};
pub use renderer::{Acquired, Renderer};
pub use rich::{Decoration, Span};
pub use scene::{
    BackdropBlur, Capped, Color, Gradient, GradientKind, GradientStop, MAX_GRADIENT_LAYERS,
    MAX_GRADIENT_STOPS, MAX_SHADOWS, Path, PathCommand, Quad, RadialSize, Rect, Scene, Shadow,
    Text, Transform,
};
pub use shaper::{Shaper, SpanRun, TextStyle};
pub use shell::{App, Appearance, Cx, Material, Platform, WindowOptions, run, run_with};
pub use view::{View, run_view, run_view_with};
