use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use tracing::warn;

use crate::app::DesktopState;
use crate::ipc::{
    build_board_views_with_cache, compute_global_manual_paused, EVENT_BOARDS_UPDATED,
};
use crate::{autostart, window_lifecycle};

pub const TRAY_ID: &str = "comprism-tray";

const MENU_OPEN: &str = "open";
const MENU_TOGGLE_GLOBAL_PAUSE: &str = "toggle_global_pause";
const MENU_AUTOSTART: &str = "autostart";
const MENU_QUIT: &str = "quit";

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// Handles to dynamic tray menu items updated whenever config or board state changes.
pub struct TrayHandles {
    toggle_pause_item: MenuItem<tauri::Wry>,
    autostart_item: CheckMenuItem<tauri::Wry>,
}

/// Formats the dynamic system tray tooltip text.
#[must_use]
pub fn format_tray_tooltip(active_boards: usize, global_paused: bool) -> String {
    if global_paused {
        format!("ComPrism · {active_boards} 块板卡共享中（AI 已暂停）")
    } else {
        format!("ComPrism · {active_boards} 块板卡共享中")
    }
}

/// Returns the label for the global pause/resume tray menu item.
#[must_use]
pub const fn pause_menu_label(global_paused: bool) -> &'static str {
    if global_paused {
        "恢复全部 AI 写入"
    } else {
        "暂停全部 AI 写入"
    }
}

/// Registers the native system tray icon and context menu.
pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let state = app.state::<Arc<DesktopState>>();
    let config = state.engine.config();
    let active_boards = count_enabled_boards(&config);
    let global_paused = compute_global_manual_paused(&state);

    let open_item = MenuItem::with_id(app, MENU_OPEN, "打开主界面", true, None::<&str>)?;
    let toggle_pause_item = MenuItem::with_id(
        app,
        MENU_TOGGLE_GLOBAL_PAUSE,
        pause_menu_label(global_paused),
        true,
        None::<&str>,
    )?;
    let sep_1 = PredefinedMenuItem::separator(app)?;
    let autostart_item = CheckMenuItem::with_id(
        app,
        MENU_AUTOSTART,
        "开机自启动",
        true,
        config.ui.autostart,
        None::<&str>,
    )?;
    let sep_2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, "退出 ComPrism", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &open_item,
            &toggle_pause_item,
            &sep_1,
            &autostart_item,
            &sep_2,
            &quit_item,
        ],
    )?;

    *state.tray_handles.lock() = Some(TrayHandles {
        toggle_pause_item,
        autostart_item,
    });

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(format_tray_tooltip(active_boards, global_paused))
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                window_lifecycle::ensure_main_window(tray.app_handle());
            }
            _ => {}
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_OPEN => {
                window_lifecycle::ensure_main_window(app);
            }
            MENU_TOGGLE_GLOBAL_PAUSE => {
                handle_toggle_global_pause(app);
            }
            MENU_AUTOSTART => {
                handle_toggle_autostart(app);
            }
            MENU_QUIT => {
                handle_explicit_quit(app);
            }
            _ => {}
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

/// Synchronizes the system tray tooltip, global pause label, and autostart checkbox
/// with the latest [`DesktopState`].
pub fn refresh_tray_state(app: &AppHandle) {
    let state = app.state::<Arc<DesktopState>>();
    let config = state.engine.config();
    let active_boards = count_enabled_boards(&config);
    let global_paused = compute_global_manual_paused(&state);

    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(format_tray_tooltip(active_boards, global_paused)));
    }

    if let Some(handles) = state.tray_handles.lock().as_ref() {
        let _ = handles
            .toggle_pause_item
            .set_text(pause_menu_label(global_paused));
        let _ = handles.autostart_item.set_checked(config.ui.autostart);
    };
}

fn count_enabled_boards(config: &comprism_core::config::AppConfig) -> usize {
    config.boards.iter().filter(|b| b.enabled).count()
}

fn handle_toggle_global_pause(app: &AppHandle) {
    let state = Arc::clone(app.state::<Arc<DesktopState>>().inner());
    let app_handle = app.clone();
    let next_paused = !compute_global_manual_paused(&state);

    let runtime = state.runtime.clone();
    runtime.spawn(async move {
        if let Err(err) = state
            .engine
            .session_manager()
            .set_global_manual_pause(next_paused)
            .await
        {
            warn!(error = %err, paused = next_paused, "tray global pause toggle failed");
            return;
        }
        state
            .global_manual_paused
            .store(next_paused, Ordering::Release);
        refresh_tray_state(&app_handle);

        if state.is_ui_window_alive() {
            let boards = build_board_views_with_cache(&state);
            let _ = app_handle.emit(EVENT_BOARDS_UPDATED, &boards);
        }
    });
}

fn handle_toggle_autostart(app: &AppHandle) {
    let state = Arc::clone(app.state::<Arc<DesktopState>>().inner());
    let app_handle = app.clone();

    let runtime = state.runtime.clone();
    runtime.spawn(async move {
        let mut next_cfg = state.engine.config();
        let prev_enabled = next_cfg.ui.autostart;
        let next_enabled = !prev_enabled;
        next_cfg.ui.autostart = next_enabled;

        if let Err(err) = next_cfg.validate() {
            warn!(error = %err, "config validation failed when toggling autostart from tray");
            refresh_tray_state(&app_handle);
            return;
        }

        let reg_res = tokio::task::spawn_blocking(move || autostart::sync_autostart(next_enabled))
            .await
            .map_err(|err| format!("autostart registry task panicked: {err}"))
            .and_then(|res| res);
        if let Err(err) = reg_res {
            warn!(error = %err, enabled = next_enabled, "failed to update Windows autostart registry");
            refresh_tray_state(&app_handle);
            return;
        }

        if let Err(err) = state.engine.update_config(next_cfg).await {
            warn!(error = %err, "failed to persist autostart setting from tray; rolling back registry");
            let _ = tokio::task::spawn_blocking(move || autostart::sync_autostart(prev_enabled))
                .await;
        }
        refresh_tray_state(&app_handle);
    });
}

fn handle_explicit_quit(app: &AppHandle) {
    let state = Arc::clone(app.state::<Arc<DesktopState>>().inner());
    state.explicit_quit.store(true, Ordering::Release);
    state.set_ui_window_alive(false);
    state.bg_cancel.cancel();

    if let Some(window) = app.get_webview_window(window_lifecycle::MAIN_WINDOW_LABEL) {
        let _ = window.destroy();
    }

    let engine = Arc::clone(&state.engine);
    let _ = state
        .runtime
        .block_on(async move { tokio::time::timeout(SHUTDOWN_TIMEOUT, engine.shutdown()).await });

    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_tray_tooltip_and_pause_labels() {
        assert_eq!(format_tray_tooltip(0, false), "ComPrism · 0 块板卡共享中");
        assert_eq!(format_tray_tooltip(2, false), "ComPrism · 2 块板卡共享中");
        assert_eq!(
            format_tray_tooltip(2, true),
            "ComPrism · 2 块板卡共享中（AI 已暂停）"
        );
        assert_eq!(pause_menu_label(false), "暂停全部 AI 写入");
        assert_eq!(pause_menu_label(true), "恢复全部 AI 写入");
    }
}
