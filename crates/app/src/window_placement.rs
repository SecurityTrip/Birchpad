//! Main-window placement belongs to local UI state, not the document session file.

use birchpad_cli::CommandLine;
use birchpad_config::WindowPlacement;
use gpui_kit::{
    App, Bounds, Context, Pixels, Window, WindowBounds, WindowOptions, point, px, size,
};

use crate::workspace::Workspace;

fn dimensions(bounds: Bounds<Pixels>, maximized: bool) -> WindowPlacement {
    WindowPlacement {
        x: f32::from(bounds.origin.x).round() as i32,
        y: f32::from(bounds.origin.y).round() as i32,
        width: f32::from(bounds.size.width).round() as u32,
        height: f32::from(bounds.size.height).round() as u32,
        maximized,
    }
}

pub(crate) fn startup_options(
    saved: Option<WindowPlacement>,
    command_line: &CommandLine,
    cx: &App,
) -> WindowOptions {
    let saved = saved.filter(|p| p.width > 0 && p.height > 0);
    let primary = cx.primary_display();
    let mut display_id = primary.as_ref().map(|display| display.id());
    let mut bounds = Bounds::centered(display_id, size(px(1100.), px(760.)), cx);
    let mut maximized = false;
    if let Some(saved) = saved {
        let desired = Bounds::new(
            point(px(saved.x as f32), px(saved.y as f32)),
            size(px(saved.width as f32), px(saved.height as f32)),
        );
        let intersecting = if cfg!(target_os = "macos") {
            // GPUI's AppKit coordinates are screen-local, not comparable across displays.
            primary
                .clone()
                .filter(|display| display.bounds().contains(&desired.origin))
        } else {
            let displays = cx.displays();
            displays
                .iter()
                .find(|display| display.bounds().contains(&desired.origin))
                .or_else(|| {
                    displays
                        .iter()
                        .find(|display| display.bounds().intersects(&desired))
                })
                .cloned()
        };
        let had_display = intersecting.is_some();
        if let Some(display) = intersecting.or(primary) {
            let area = display.visible_bounds();
            let width = desired.size.width.min(area.size.width);
            let height = desired.size.height.min(area.size.height);
            let origin = if had_display {
                point(
                    desired.origin.x.clamp(area.left(), area.right() - width),
                    desired.origin.y.clamp(area.top(), area.bottom() - height),
                )
            } else {
                // A disconnected or rearranged monitor should not hide the window.
                point(area.center().x - width / 2., area.center().y - height / 2.)
            };
            bounds = Bounds::new(origin, size(width, height));
            display_id = Some(display.id());
        } else {
            // Headless platforms do not provide a display; avoid using arbitrary saved bounds.
            bounds.size = desired.size.min(&bounds.size);
        }
        maximized = saved.maximized;
    }
    // Explicit placement opens a normal window; a maximized window would ignore the position.
    if let Some(x) = command_line.x {
        bounds.origin.x = px(x as f32);
        maximized = false;
    }
    if let Some(y) = command_line.y {
        bounds.origin.y = px(y as f32);
        maximized = false;
    }
    let window_bounds = if maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        // Linux desktops match it to the .desktop file and its icon.
        app_id: Some(crate::APP_ID.to_owned()),
        ..WindowOptions::default()
    }
}

impl Workspace {
    pub(crate) fn track_window_placement(
        &mut self,
        initial: WindowBounds,
        window: &mut Window,
        cx: &Context<Self>,
    ) {
        self.window_placement = Some(dimensions(
            initial.get_bounds(),
            matches!(initial, WindowBounds::Maximized(_)),
        ));
        // Cache transient resize/move notifications. Only actual quit writes the state file.
        cx.observe_window_bounds(window, |this, window, _| {
            this.capture_window_placement(window);
        })
        .detach();
    }

    pub(crate) fn capture_window_placement(&mut self, window: &Window) {
        let Some(last) = self.window_placement.as_mut() else {
            return;
        };
        // Windows reports normal (not maximized) placement for an iconic window. In the
        // tray or minimized, retain the last visible placement so quitting doesn't reset it.
        if !is_restorable(window) || window.is_fullscreen() || window.is_simple_fullscreen() {
            return;
        }
        let placement = window.window_bounds();
        let maximized = matches!(placement, WindowBounds::Maximized(_)) || window.is_maximized();
        // Windows supplies the native restored bounds even while maximized. Other platforms
        // can report the current zoomed frame, so keep the last normal bounds there.
        if !cfg!(windows) && maximized {
            last.maximized = true;
        } else {
            let bounds = placement.get_bounds();
            // AppKit creates its window with a content rect, but reports its outer frame.
            #[cfg(target_os = "macos")]
            let bounds = Bounds::new(bounds.origin, window.viewport_size());
            let next = dimensions(bounds, maximized);
            if next.width > 0 && next.height > 0 {
                *last = next;
            }
        }
    }
}

#[cfg(windows)]
fn is_restorable(window: &Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return false;
    };
    // SAFETY: GPUI lends the live HWND for the duration of this call. Both APIs query
    // top-level window state without mutating it. GPUI's cached visibility may not yet
    // reflect a minimize currently delivering a move/resize event.
    #[allow(unsafe_code)]
    unsafe {
        let hwnd = handle.hwnd.get() as _;
        IsIconic(hwnd) == 0 && IsWindowVisible(hwnd) != 0
    }
}

#[cfg(not(windows))]
fn is_restorable(_window: &Window) -> bool {
    true
}
