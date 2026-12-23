use std::sync::Arc;

use comprism_core::config::WindowBounds;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tracing::{debug, warn};

use crate::app::DesktopState;
use crate::{memory_trim, vibrancy};

/// Label of the sole main UI window (destroyed on close, recreated on demand).
pub const MAIN_WINDOW_LABEL: &str = "main";

pub const DEFAULT_WINDOW_WIDTH: u32 = 1080;
pub const DEFAULT_WINDOW_HEIGHT: u32 = 700;
pub const MIN_WINDOW_WIDTH: u32 = 880;
pub const MIN_WINDOW_HEIGHT: u32 = 560;
pub const MAX_WINDOW_WIDTH: u32 = 3840;
pub const MAX_WINDOW_HEIGHT: u32 = 2160;
const MAX_ABS_COORD: i32 = 16_000;

/// Sanitized logical window bounds used when constructing the `"main"` window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedWindowBounds {
    pub position: Option<(i32, i32)>,
    pub width: u32,
    pub height: u32,
}

/// Clamps persisted window bounds to sane logical dimensions and discards
/// sentinel/off-screen coordinates (such as Win32 minimized `-32000`).
#[must_use]
pub fn sanitize_window_bounds(bounds: Option<WindowBounds>) -> ResolvedWindowBounds {
    let Some(b) = bounds else {
        return ResolvedWindowBounds {
            position: None,
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
        };
    };

    let width = b.width.clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH);
    let height = b.height.clamp(MIN_WINDOW_HEIGHT, MAX_WINDOW_HEIGHT);
    let position = if (-MAX_ABS_COORD..=MAX_ABS_COORD).contains(&b.x)
        && (-MAX_ABS_COORD..=MAX_ABS_COORD).contains(&b.y)
    {
        Some((b.x, b.y))
    } else {
        None
    };

    ResolvedWindowBounds {
        position,
        width,
        height,
    }
}

/// Focuses the existing `"main"` window or recreates it on demand with saved
/// bounds, native Mica/Acrylic vibrancy, and a Destroy-on-Close hook.
pub fn ensure_main_window(app: &AppHandle) {
    let state = app.state::<Arc<DesktopState>>();

    if let Some(existing) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        state.set_ui_window_alive(true);
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return;
    }

    let ui_cfg = state.engine.config().ui;
    let bounds = sanitize_window_bounds(ui_cfg.window_bounds);

    let mut builder =
        WebviewWindowBuilder::new(app, MAIN_WINDOW_LABEL, WebviewUrl::App("index.html".into()))
            .title("ComPrism")
            .transparent(true)
            .background_color(tauri::window::Color(0, 0, 0, 0))
            .decorations(false)
            .resizable(true)
            .min_inner_size(f64::from(MIN_WINDOW_WIDTH), f64::from(MIN_WINDOW_HEIGHT))
            .inner_size(f64::from(bounds.width), f64::from(bounds.height));

    builder = match bounds.position {
        Some((x, y)) => builder.position(f64::from(x), f64::from(y)),
        None => builder.center(),
    };

    let window = match builder.build() {
        Ok(win) => win,
        Err(err) => {
            // Handle concurrent tray double-click racing window creation cleanly.
            if let Some(existing) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                state.set_ui_window_alive(true);
                let _ = existing.unminimize();
                let _ = existing.show();
                let _ = existing.set_focus();
                return;
            }
            warn!(error = %err, "failed to create main WebviewWindow");
            return;
        }
    };

    vibrancy::apply_window_material(&window, ui_cfg.theme);
    state.set_ui_window_alive(true);

    // IMPORTANT: Do NOT capture `WebviewWindow` inside this closure! Holding a
    // strong `WebviewWindow` reference in an event callback can delay or block
    // WebView2 controller teardown after `destroy()`.
    let app_handle = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            let state = app_handle.state::<Arc<DesktopState>>();

            // 1. Best-effort capture & persist current logical window bounds.
            if let Some(win) = app_handle.get_webview_window(MAIN_WINDOW_LABEL) {
                if let Some(captured) = capture_window_bounds(&win) {
                    persist_window_bounds_async(&state, captured);
                }

                // 2. Prevent default close (which would exit) and mark UI dead.
                api.prevent_close();
                state.set_ui_window_alive(false);

                // 3. Destroy-on-Close: NEVER call `hide()`! Destroying tears down
                //    the entire WebView2 renderer/GPU process tree.
                if let Err(err) = win.destroy() {
                    warn!(error = %err, "failed to destroy main WebviewWindow on close");
                }
            } else {
                api.prevent_close();
                state.set_ui_window_alive(false);
            }

            // 4. Schedule two-stage Win32 working-set trim (`T+1.5s`, `T+4.0s`).
            memory_trim::schedule_working_set_trim(&state.runtime, state.subscribe_ui_alive());
            debug!("main window destroyed on close; entering low-memory tray mode");
        }
        WindowEvent::Destroyed => {
            let state = app_handle.state::<Arc<DesktopState>>();
            state.set_ui_window_alive(false);
            memory_trim::schedule_working_set_trim(&state.runtime, state.subscribe_ui_alive());
        }
        _ => {}
    });

    let _ = window.set_focus();
}

fn capture_window_bounds(win: &tauri::WebviewWindow) -> Option<WindowBounds> {
    if win.is_minimized().unwrap_or(false) || win.is_maximized().unwrap_or(false) {
        return None;
    }
    let scale = win.scale_factor().ok().filter(|s| *s > 0.0).unwrap_or(1.0);
    let pos = win.outer_position().ok()?;
    let size = win.inner_size().ok()?;

    let logical_x = (f64::from(pos.x) / scale).round() as i32;
    let logical_y = (f64::from(pos.y) / scale).round() as i32;
    let logical_w = (f64::from(size.width) / scale).round().max(1.0) as u32;
    let logical_h = (f64::from(size.height) / scale).round().max(1.0) as u32;

    if !(-MAX_ABS_COORD..=MAX_ABS_COORD).contains(&logical_x)
        || !(-MAX_ABS_COORD..=MAX_ABS_COORD).contains(&logical_y)
    {
        return None;
    }

    Some(WindowBounds {
        x: logical_x,
        y: logical_y,
        width: logical_w.clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH),
        height: logical_h.clamp(MIN_WINDOW_HEIGHT, MAX_WINDOW_HEIGHT),
    })
}

fn persist_window_bounds_async(state: &Arc<DesktopState>, bounds: WindowBounds) {
    let engine = Arc::clone(&state.engine);
    state.runtime.spawn(async move {
        let mut cfg = engine.config();
        if cfg.ui.window_bounds == Some(bounds) {
            return;
        }
        cfg.ui.window_bounds = Some(bounds);
        if let Err(err) = engine.update_config(cfg).await {
            warn!(error = %err, "failed to persist window bounds on close");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_centered_1080x700_when_bounds_missing() {
        assert_eq!(
            sanitize_window_bounds(None),
            ResolvedWindowBounds {
                position: None,
                width: DEFAULT_WINDOW_WIDTH,
                height: DEFAULT_WINDOW_HEIGHT,
            }
        );
    }

    #[test]
    fn clamps_undersized_oversized_and_minimized_sentinel_bounds() {
        let tiny_minimized = WindowBounds {
            x: -32_000,
            y: -32_000,
            width: 300,
            height: 200,
        };
        assert_eq!(
            sanitize_window_bounds(Some(tiny_minimized)),
            ResolvedWindowBounds {
                position: None,
                width: MIN_WINDOW_WIDTH,
                height: MIN_WINDOW_HEIGHT,
            }
        );

        let huge = WindowBounds {
            x: 120,
            y: 90,
            width: 9_999,
            height: 8_888,
        };
        assert_eq!(
            sanitize_window_bounds(Some(huge)),
            ResolvedWindowBounds {
                position: Some((120, 90)),
                width: MAX_WINDOW_WIDTH,
                height: MAX_WINDOW_HEIGHT,
            }
        );
    }
}
