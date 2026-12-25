/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The native window and its rendering contexts (ported from servoshell's `HeadedWindow::new`).

use std::rc::Rc;

use friebrogz_core::session::WindowGeometry;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};
use servo::{OffscreenRenderingContext, RenderingContext, WindowRenderingContext};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};
#[cfg(target_os = "linux")]
use winit::platform::wayland::WindowAttributesExtWayland;
#[cfg(target_os = "macos")]
use winit::platform::macos::WindowAttributesExtMacOS;
#[cfg(target_os = "macos")]
use {
    objc2_app_kit::{NSColorSpace, NSView},
    objc2_foundation::MainThreadMarker,
};

pub const TITLE: &str = "Friebrogz";
pub const DEFAULT_SIZE: (u32, u32) = (1280, 800);
const MIN_SIZE: (f64, f64) = (480.0, 320.0);

/// Height (points) kept free at the top of the sidebar for the native window buttons.
#[cfg(target_os = "macos")]
pub const TOP_INSET: f32 = 28.0;
#[cfg(not(target_os = "macos"))]
pub const TOP_INSET: f32 = 0.0;

pub struct NativeWindow {
    pub window: Rc<Window>,
    pub window_context: Rc<WindowRenderingContext>,
    /// The context all tab WebViews share (the active one is shown, the others hidden).
    pub tab_context: Rc<OffscreenRenderingContext>,
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn window_icon() -> Option<winit::window::Icon> {
    let bytes = include_bytes!("../../../packaging/icons/friebrogz-256.png");
    let image = match image::load_from_memory(bytes) {
        Ok(image) => image.into_rgba8(),
        Err(err) => {
            log::warn!("window icon: {err}");
            return None;
        },
    };
    let (width, height) = image.dimensions();
    winit::window::Icon::from_rgba(image.into_raw(), width, height).ok()
}

/// A saved geometry is used only when it describes a usable window.
fn usable(geometry: &WindowGeometry) -> bool {
    (320..=16384).contains(&geometry.width) && (240..=16384).contains(&geometry.height)
}

fn on_a_monitor(event_loop: &ActiveEventLoop, x: i32, y: i32) -> bool {
    event_loop.available_monitors().any(|monitor| {
        let origin = monitor.position();
        let size = monitor.size();
        x >= origin.x && y >= origin.y && x < origin.x + size.width as i32 && y < origin.y + size.height as i32
    })
}

fn attributes(event_loop: &ActiveEventLoop, saved: Option<&WindowGeometry>) -> WindowAttributes {
    let mut attrs = Window::default_attributes()
        .with_title(TITLE)
        .with_min_inner_size(LogicalSize::new(MIN_SIZE.0, MIN_SIZE.1))
        // Shown after the GL context and egui exist.
        .with_visible(false);

    match saved.filter(|g| usable(g)) {
        Some(g) => {
            attrs = attrs.with_inner_size(PhysicalSize::new(g.width, g.height)).with_maximized(g.maximized);
            // The title bar must stay reachable, so only restore a position that is on a monitor.
            if on_a_monitor(event_loop, g.x + 16, g.y + 16) {
                attrs = attrs.with_position(PhysicalPosition::new(g.x, g.y));
            }
        },
        None => attrs = attrs.with_inner_size(PhysicalSize::new(DEFAULT_SIZE.0, DEFAULT_SIZE.1)),
    }

    #[cfg(target_os = "linux")]
    {
        attrs = attrs.with_name("friebrogz", "Friebrogz");
    }
    #[cfg(target_os = "macos")]
    {
        attrs = attrs.with_titlebar_transparent(true).with_fullsize_content_view(true).with_title_hidden(true);
    }
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        attrs = attrs.with_window_icon(window_icon());
    }
    attrs
}

#[cfg_attr(not(target_os = "macos"), expect(unused_variables))]
fn force_srgb_color_space(window_handle: RawWindowHandle) {
    #[cfg(target_os = "macos")]
    {
        if let RawWindowHandle::AppKit(handle) = window_handle {
            assert!(MainThreadMarker::new().is_some());
            // SAFETY: the handle comes from a live winit window on the main thread.
            unsafe {
                let view = handle.ns_view.cast::<NSView>().as_ref();
                if let Some(window) = view.window() {
                    window.setColorSpace(Some(&NSColorSpace::sRGBColorSpace()));
                }
            }
        }
    }
}

pub fn create(event_loop: &ActiveEventLoop, saved: Option<&WindowGeometry>) -> Result<NativeWindow, String> {
    let window = event_loop
        .create_window(attributes(event_loop, saved))
        .map_err(|err| format!("cannot create the window: {err}"))?;

    let window_handle = window.window_handle().map_err(|err| format!("no window handle: {err}"))?;
    force_srgb_color_space(window_handle.as_raw());
    let display_handle = event_loop.display_handle().map_err(|err| format!("no display handle: {err}"))?;

    let size = window.inner_size();
    let size = PhysicalSize::new(size.width.max(1), size.height.max(1));
    let window_context = Rc::new(
        WindowRenderingContext::new(display_handle, window_handle, size)
            .map_err(|err| format!("cannot create the rendering context: {err:?}"))?,
    );
    window_context.make_current().map_err(|err| format!("cannot make the GL context current: {err:?}"))?;
    let tab_context = Rc::new(window_context.offscreen_context(size));

    Ok(NativeWindow { window: Rc::new(window), window_context, tab_context })
}

/// Geometry to persist. `None` while the window is minimized or fullscreen.
pub fn geometry_of(window: &Window) -> Option<WindowGeometry> {
    if window.is_minimized().unwrap_or(false) || window.fullscreen().is_some() {
        return None;
    }
    let size = window.inner_size();
    let position = window.outer_position().unwrap_or_default();
    Some(WindowGeometry {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
        maximized: window.is_maximized(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(width: u32, height: u32) -> WindowGeometry {
        WindowGeometry { x: 0, y: 0, width, height, maximized: false }
    }

    #[test]
    fn tiny_or_huge_geometry_is_rejected() {
        assert!(usable(&geometry(1280, 800)));
        assert!(!usable(&geometry(0, 0)));
        assert!(!usable(&geometry(100, 100)));
        assert!(!usable(&geometry(100_000, 800)));
    }
}
