//! What gyeol does on an operating system that has no module of its own: nothing beyond what winit gives.
//!
//! This is also the list of what an operating system module has to provide. What is marked
//! "Not implemented" is **missing** on such a system (see `os` in `lib.rs`).

use std::path::PathBuf;

use winit::{
    event::Touch,
    window::{Window, WindowAttributes},
};

use crate::{
    event::Modifiers,
    pointer::PointerSample,
    shell::{UserEvent, WindowOptions},
};

/// The name of the system's sans-serif font. Not implemented: whatever cosmic-text sets.
pub(crate) const SANS_SERIF: Option<&str> = None;

/// A fixed-width font for tests.
#[cfg(test)]
pub(crate) const MONOSPACE: &str = "DejaVu Sans Mono";

/// Whether winit reports touches and pens as touch events that have to be turned into mouse events here.
/// Not implemented: touches are ignored.
pub(crate) const TOUCH_AS_MOUSE: bool = false;

/// The shortcut modifier is Ctrl.
pub(crate) fn command(mods: Modifiers) -> bool {
    mods.ctrl
}

/// The modifier that makes caret movement and deletion go by words is Ctrl.
pub(crate) fn word(mods: Modifiers) -> bool {
    mods.ctrl
}

/// Whether going right by words stops at the start of the next word instead of the end of this one: no.
pub(crate) const TO_NEXT_WORD: bool = false;

/// Whether the arrow and Backspace keys go to the end of the line with `mods` held (Ctrl, before going by words).
pub(crate) fn line(mods: Modifiers) -> bool {
    mods.ctrl
}

/// How to reach the GPU for a window: wgpu's defaults.
pub(crate) fn gpu_instance(_transparent: bool) -> wgpu::InstanceDescriptor {
    wgpu::InstanceDescriptor::new_without_display_handle()
}

/// Not implemented: the options that need the operating system are ignored.
pub(crate) fn window_attributes(
    attributes: WindowAttributes,
    _options: &WindowOptions,
) -> WindowAttributes {
    attributes
}

/// Not implemented: the options that need the operating system are ignored.
pub(crate) fn window_created(_window: &Window, _options: &WindowOptions) {}

/// Nothing to do after a resize.
pub(crate) fn window_resized(_window: &Window, _options: &WindowOptions) {}

/// Not implemented: no [`UserEvent`] is ever sent.
pub(crate) struct SystemEvents;

impl SystemEvents {
    pub fn install(_notify: impl Fn(UserEvent) + Clone + Send + 'static) -> SystemEvents {
        SystemEvents
    }
}

/// Not implemented: always off.
pub(crate) fn reduce_transparency() -> bool {
    false
}

/// Not implemented: always off.
pub(crate) fn reduce_motion() -> bool {
    false
}

/// Not implemented: every dialog counts as cancelled.
pub(crate) fn pick_file(_window: &Window, _filters: &[(&str, &[&str])]) -> Option<PathBuf> {
    None
}

/// Not implemented: every dialog counts as cancelled.
pub(crate) fn pick_path(_window: &Window, _filters: &[(&str, &[&str])]) -> Option<PathBuf> {
    None
}

/// Not implemented: every dialog counts as cancelled.
pub(crate) fn pick_folder(_window: &Window) -> Option<PathBuf> {
    None
}

/// Not implemented: every dialog counts as cancelled.
pub(crate) fn pick_save_path(
    _window: &Window,
    _default_name: &str,
    _filters: &[(&str, &[&str])],
) -> Option<PathBuf> {
    None
}

/// Not implemented: nothing is reported, which the app sees as a mouse.
pub(crate) struct PenInput;

impl PenInput {
    pub fn install(_window: &Window, _raw_mouse_samples: bool) -> PenInput {
        PenInput
    }

    pub fn take(&mut self, _pos: (f32, f32)) -> (Vec<PointerSample>, Option<PointerSample>) {
        (Vec::new(), None)
    }

    pub fn touch(&mut self, _touch: &Touch, _pos: (f32, f32)) -> Option<PointerSample> {
        None
    }
}
