//! macOS: window chrome that winit does not expose (traffic-light placement, window vibrancy), dialogs,
//! display options, quit requests and [`pen`] input.
mod dialog;
mod display;
mod pen;
mod quit;

pub(crate) use dialog::{pick_file, pick_folder, pick_path, pick_save_path};
pub(crate) use display::{reduce_motion, reduce_transparency};
pub(crate) use pen::PenInput;

use crate::{
    event::Modifiers,
    shell::{Appearance, Material, UserEvent, WindowOptions},
};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowButton, NSWindowOrderingMode,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
use winit::{
    platform::macos::WindowAttributesExtMacOS,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Window, WindowAttributes},
};

/// The system font (San Francisco) is a queryable face with this name.
pub(crate) const SANS_SERIF: Option<&str> = Some("System Font");

/// A fixed-width font every system of this kind has, for tests.
#[cfg(test)]
pub(crate) const MONOSPACE: &str = "Menlo";

/// Whether winit reports touches and pens as touch events that have to be turned into mouse events here.
/// No: a pen moves the mouse pointer.
pub(crate) const TOUCH_AS_MOUSE: bool = false;

/// The shortcut modifier is Cmd.
pub(crate) fn command(mods: Modifiers) -> bool {
    mods.logo
}

/// The modifier that makes caret movement and deletion go by words is Option.
pub(crate) fn word(mods: Modifiers) -> bool {
    mods.alt
}

/// Whether going right by words stops at the start of the next word instead of the end of this one: no.
pub(crate) const TO_NEXT_WORD: bool = false;

/// Whether the arrow and Backspace keys go to the end of the line with `mods` held (Cmd).
pub(crate) fn line(mods: Modifiers) -> bool {
    mods.logo
}

/// How to reach the GPU for a window: wgpu's defaults also give a transparent surface.
pub(crate) fn gpu_instance(_transparent: bool) -> wgpu::InstanceDescriptor {
    wgpu::InstanceDescriptor::new_without_display_handle()
}

/// Adds what `options` asks for that has to be known when the window is created.
pub(crate) fn window_attributes(
    attributes: WindowAttributes,
    options: &WindowOptions,
) -> WindowAttributes {
    if !options.transparent_titlebar {
        return attributes;
    }
    attributes
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_fullsize_content_view(true)
}

/// Applies the rest of `options` to the new window.
pub(crate) fn window_created(window: &Window, options: &WindowOptions) {
    // Appearance first: the vibrancy material is tinted by the window's appearance.
    set_appearance(window, options.appearance);
    if options.vibrancy {
        add_vibrancy(window, options.vibrancy_material);
    }
    window_resized(window, options);
}

/// AppKit resets the traffic lights on resize, so they are placed again.
pub(crate) fn window_resized(window: &Window, options: &WindowOptions) {
    if let Some(at) = options.traffic_lights {
        place_traffic_lights(window, at);
    }
}

/// Keeps the subscriptions to system events alive for as long as the shell runs.
pub(crate) struct SystemEvents {
    _display: display::DisplayOptionsObserver,
}

impl SystemEvents {
    /// Reports changed display options and quit requests to `notify`, which should only hand them to the
    /// event loop.
    pub fn install(notify: impl Fn(UserEvent) + Clone + Send + 'static) -> SystemEvents {
        let quit = notify.clone();
        // Without the hook, quitting ends the app without asking it.
        quit::install(move || quit(UserEvent::QuitRequested));
        SystemEvents {
            _display: display::DisplayOptionsObserver::new(move || {
                notify(UserEvent::DisplayOptionsChanged)
            }),
        }
    }
}

fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: winit hands out the live NSView of this window; we only borrow it for the call.
    let view: Retained<NSView> = unsafe { Retained::retain(handle.ns_view.as_ptr().cast())? };
    view.window()
}

/// Puts the close/minimize/zoom buttons `x` points from the window's left edge and `y` points from its
/// top, by growing the titlebar to `button height + 2 * y` and centering the buttons in it. AppKit
/// resets the layout on resize, so call this again after resizes.
fn place_traffic_lights(window: &Window, (x, y): (f32, f32)) {
    let Some(ns) = ns_window(window) else { return };
    let button = |b| ns.standardWindowButton(b);
    let (Some(close), Some(mini), Some(zoom)) = (
        button(NSWindowButton::NSWindowCloseButton),
        button(NSWindowButton::NSWindowMiniaturizeButton),
        button(NSWindowButton::NSWindowZoomButton),
    ) else {
        return;
    };
    let Some(titlebar) = (unsafe { close.superview() }) else {
        return;
    };
    let spacing = mini.frame().origin.x - close.frame().origin.x;
    let height = close.frame().size.height + 2. * y as f64;
    let window_h = ns.frame().size.height;
    let bar = NSRect::new(
        NSPoint::new(0., window_h - height),
        NSSize::new(titlebar.frame().size.width, height),
    );
    // The titlebar view sits in a container that spans the same strip; resize both.
    if let Some(container) = unsafe { titlebar.superview() } {
        unsafe { container.setFrame(bar) };
    }
    unsafe { titlebar.setFrame(NSRect::new(NSPoint::new(0., 0.), bar.size)) };
    for (i, b) in [close, mini, zoom].into_iter().enumerate() {
        let at = NSPoint::new(
            x as f64 + i as f64 * spacing,
            (height - b.frame().size.height) / 2.,
        );
        unsafe { b.setFrameOrigin(at) };
    }
}

fn ns_material(material: Material) -> NSVisualEffectMaterial {
    match material {
        Material::UnderWindowBackground => NSVisualEffectMaterial::UnderWindowBackground,
        Material::HudWindow => NSVisualEffectMaterial::HUDWindow,
        Material::Sidebar => NSVisualEffectMaterial::Sidebar,
        Material::Popover => NSVisualEffectMaterial::Popover,
        Material::Menu => NSVisualEffectMaterial::Menu,
        Material::FullScreenUI => NSVisualEffectMaterial::FullScreenUI,
        Material::UnderPageBackground => NSVisualEffectMaterial::UnderPageBackground,
        Material::Titlebar => NSVisualEffectMaterial::Titlebar,
    }
}

/// Forces the window to the dark or light Aqua appearance; `System` leaves it following the system.
fn set_appearance(window: &Window, appearance: Appearance) {
    let Some(ns) = ns_window(window) else { return };
    // SAFETY: the appearance names are AppKit's own statics, and setAppearance is a plain setter.
    let named = unsafe {
        match appearance {
            Appearance::System => return,
            Appearance::Dark => NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua),
            Appearance::Light => NSAppearance::appearanceNamed(NSAppearanceNameAqua),
        }
    };
    unsafe { ns.setAppearance(named.as_deref()) };
}

/// Puts a behind-window blur (an NSVisualEffectView) under the content view. Needs a transparent window.
fn add_vibrancy(window: &Window, material: Material) {
    let (Some(ns), Some(mtm)) = (ns_window(window), MainThreadMarker::new()) else {
        return;
    };
    let Some(content) = ns.contentView() else {
        return;
    };
    let Some(frame_view) = (unsafe { content.superview() }) else {
        return;
    };
    // SAFETY: plain AppKit setters on a view we just created, on the main thread (checked via `mtm`).
    unsafe {
        let effect = NSVisualEffectView::new(mtm);
        effect.setMaterial(ns_material(material));
        effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        // Active, not FollowsWindowActiveState: the glass must not go flat gray when the window loses focus.
        effect.setState(NSVisualEffectState::Active);
        effect.setEmphasized(false);
        effect.setFrame(content.frame());
        effect.setAutoresizingMask(
            NSAutoresizingMaskOptions::NSViewWidthSizable
                | NSAutoresizingMaskOptions::NSViewHeightSizable,
        );
        frame_view.addSubview_positioned_relativeTo(
            &effect,
            NSWindowOrderingMode::NSWindowBelow,
            Some(&content),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_material_maps_to_its_own_appkit_material() {
        use Material::*;
        let all = [
            UnderWindowBackground,
            HudWindow,
            Sidebar,
            Popover,
            Menu,
            FullScreenUI,
            UnderPageBackground,
            Titlebar,
        ];
        let mapped: Vec<isize> = all.iter().map(|m| ns_material(*m).0).collect();
        assert_eq!(mapped, [21, 13, 7, 6, 5, 15, 22, 3], "AppKit's raw values");
        assert_eq!(
            Material::default(),
            UnderWindowBackground,
            "the default keeps the old look"
        );
        assert_eq!(Appearance::default(), Appearance::System);
    }
}
