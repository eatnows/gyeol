//! Windows: transparent windows, a forced light or dark window, file dialogs, display options, shortcuts and
//! the system font.
//!
//! What is re-exported from `unsupported` below is not implemented on Windows yet.
mod dialog;
mod display;

pub(crate) use dialog::{pick_file, pick_folder, pick_path, pick_save_path};
pub(crate) use display::{SystemEvents, reduce_motion, reduce_transparency};
use winit::{
    platform::windows::WindowAttributesExtWindows,
    window::{Theme, Window, WindowAttributes},
};

pub(crate) use crate::unsupported::PenInput;
use crate::{
    event::Modifiers,
    shell::{Appearance, WindowOptions},
};

/// The system font. Korean and other scripts it lacks come from cosmic-text's Windows fallback list.
pub(crate) const SANS_SERIF: Option<&str> = Some("Segoe UI");

/// A fixed-width font every system of this kind has, for tests.
#[cfg(test)]
pub(crate) const MONOSPACE: &str = "Consolas";

/// Whether winit reports touches and pens as touch events that have to be turned into mouse events here.
/// Yes: winit takes them before the system can make mouse messages of them.
pub(crate) const TOUCH_AS_MOUSE: bool = true;

/// The shortcut modifier is Ctrl.
pub(crate) fn command(mods: Modifiers) -> bool {
    mods.ctrl
}

/// The modifier that makes caret movement and deletion go by words is Ctrl.
pub(crate) fn word(mods: Modifiers) -> bool {
    mods.ctrl
}

/// Whether going right by words stops at the start of the next word instead of the end of this one: yes.
pub(crate) const TO_NEXT_WORD: bool = true;

/// Whether the arrow and Backspace keys go to the end of the line with `mods` held: never, Home and End do
/// that and Ctrl goes by words.
pub(crate) fn line(_mods: Modifiers) -> bool {
    false
}

/// How to reach the GPU for a window. A swapchain made from the window handle is always opaque, so a
/// transparent window needs one that goes through DirectComposition, which only DX12 offers.
pub(crate) fn gpu_instance(transparent: bool) -> wgpu::InstanceDescriptor {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    if transparent {
        descriptor.backends = wgpu::Backends::DX12;
        descriptor.backend_options.dx12.presentation_system =
            wgpu::Dx12SwapchainKind::DxgiFromVisual;
    }
    descriptor
}

/// Adds what `options` asks for that has to be known when the window is created.
pub(crate) fn window_attributes(
    attributes: WindowAttributes,
    options: &WindowOptions,
) -> WindowAttributes {
    attributes
        .with_theme(theme(options.appearance))
        // The window's own bitmap would sit behind the composed content and hide the desktop.
        .with_no_redirection_bitmap(options.transparent)
}

fn theme(appearance: Appearance) -> Option<Theme> {
    match appearance {
        Appearance::System => None,
        Appearance::Dark => Some(Theme::Dark),
        Appearance::Light => Some(Theme::Light),
    }
}

/// Everything supported here is set when the window is created.
pub(crate) fn window_created(_window: &Window, _options: &WindowOptions) {}

/// Nothing to do after a resize.
pub(crate) fn window_resized(_window: &Window, _options: &WindowOptions) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_transparent_window_goes_through_directcomposition() {
        let kind = |transparent| {
            gpu_instance(transparent)
                .backend_options
                .dx12
                .presentation_system
        };
        assert_eq!(kind(true), wgpu::Dx12SwapchainKind::DxgiFromVisual);
        assert_eq!(kind(false), wgpu::Dx12SwapchainKind::DxgiFromHwnd);
        assert_eq!(gpu_instance(true).backends, wgpu::Backends::DX12);
    }

    #[test]
    fn the_appearance_option_forces_the_windows_theme() {
        let attributes = |appearance| {
            let options = WindowOptions::new("t").appearance(appearance);
            window_attributes(WindowAttributes::default(), &options).preferred_theme
        };
        assert_eq!(attributes(Appearance::System), None);
        assert_eq!(attributes(Appearance::Dark), Some(Theme::Dark));
        assert_eq!(attributes(Appearance::Light), Some(Theme::Light));
    }
}
