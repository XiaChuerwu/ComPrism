use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use comprism_core::config::ConfigStore;
use comprism_core::serial::{
    HotplugEvent, HotplugWatcher, Win32HotplugWatcher, Win32SerialProvider,
};
use comprism_core::ComPrismEngine;
use parking_lot::{Mutex, RwLock};
use tauri::RunEvent;
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::{autostart, ipc, memory_trim, tray, window_lifecycle};

/// Hotplug watcher wrapper providing graceful degradation if Win32 device
/// notification initialization fails.
pub enum DesktopHotplugWatcher {
    Win32(Win32HotplugWatcher),
    Disabled(broadcast::Sender<HotplugEvent>),
}

impl DesktopHotplugWatcher {
    #[must_use]
    pub fn start_with_fallback() -> Self {
        match Win32HotplugWatcher::start() {
            Ok(watcher) => Self::Win32(watcher),
            Err(err) => {
                warn!(
                    error = %err,
                    "Win32HotplugWatcher failed to initialize; continuing with hotplug disabled"
                );
                let (tx, _rx) = broadcast::channel(8);
                Self::Disabled(tx)
            }
        }
    }
}

impl HotplugWatcher for DesktopHotplugWatcher {
    fn subscribe(&self) -> broadcast::Receiver<HotplugEvent> {
        match self {
            Self::Win32(watcher) => watcher.subscribe(),
            Self::Disabled(tx) => tx.subscribe(),
        }
    }
}

/// Concrete core engine type hosted by the desktop shell.
pub type DesktopEngine = ComPrismEngine<Win32SerialProvider, DesktopHotplugWatcher>;

/// Shared thin-shell state managed by Tauri.
///
/// Contains ZERO serial/protocol/coordinator business logic — 100% of business
/// state and operations are delegated to [`DesktopEngine`].
pub struct DesktopState {
    pub engine: Arc<DesktopEngine>,
    pub runtime: tokio::runtime::Handle,
    pub ui_alive_tx: watch::Sender<bool>,
    pub explicit_quit: Arc<AtomicBool>,
    pub global_manual_paused: Arc<AtomicBool>,
    pub bg_cancel: CancellationToken,
    pub tray_handles: Mutex<Option<tray::TrayHandles>>,
    pub cached_detected_ports: RwLock<Vec<ipc::DetectedPortDto>>,
}

impl DesktopState {
    #[must_use]
    pub fn is_ui_window_alive(&self) -> bool {
        *self.ui_alive_tx.borrow()
    }

    pub fn set_ui_window_alive(&self, alive: bool) {
        self.ui_alive_tx.send_if_modified(|current| {
            if *current != alive {
                *current = alive;
                true
            } else {
                false
            }
        });
    }

    #[must_use]
    pub fn subscribe_ui_alive(&self) -> watch::Receiver<bool> {
        self.ui_alive_tx.subscribe()
    }
}

/// Starts the 2-thread Tokio runtime, launches [`ComPrismEngine`], wires the
/// Tauri v2 tray/window/IPC shell, and runs the desktop event loop.
pub fn run(start_minimized: bool) -> Result<(), String> {
    // Strictly bounded 2-thread Tokio runtime to crush the < 10 MB tray budget.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .thread_name("comprism-rt")
        .enable_all()
        .build()
        .map_err(|err| format!("failed to build 2-thread Tokio runtime: {err}"))?;

    // Share our exact 2-thread Tokio runtime with Tauri so Tauri does not spawn
    // a second default-sized multi-thread runtime.
    tauri::async_runtime::set(runtime.handle().clone());

    let store = ConfigStore::from_default_path()
        .map_err(|err| format!("failed to resolve ComPrism config path: {err}"))?;
    let provider = Arc::new(Win32SerialProvider::new());
    let hotplug = Arc::new(DesktopHotplugWatcher::start_with_fallback());

    let engine = runtime
        .block_on(ComPrismEngine::start(store, provider, hotplug))
        .map_err(|err| format!("failed to start ComPrismEngine: {err}"))?;
    let engine = Arc::new(engine);

    // Sync Windows autostart registry entry on startup (skipped when running
    // with an explicit COMPRISM_CONFIG test/override file so tests never touch
    // the user's real Run registry key).
    if std::env::var_os(comprism_core::config::CONFIG_ENV_VAR).is_none() {
        let want_autostart = engine.config().ui.autostart;
        if want_autostart || autostart::is_autostart_enabled() {
            if let Err(err) = autostart::sync_autostart(want_autostart) {
                warn!(error = %err, "failed to sync Windows autostart registry on boot");
            }
        }
    }

    let initial_detected_ports: Vec<ipc::DetectedPortDto> = match engine.scan_ports() {
        Ok(ports) => ports.into_iter().map(ipc::DetectedPortDto::from).collect(),
        Err(err) => {
            warn!(error = %err, "initial COM port scan failed; continuing with empty port cache");
            Vec::new()
        }
    };

    let (ui_alive_tx, _ui_alive_rx) = watch::channel(false);
    let state = Arc::new(DesktopState {
        engine: Arc::clone(&engine),
        runtime: runtime.handle().clone(),
        ui_alive_tx,
        explicit_quit: Arc::new(AtomicBool::new(false)),
        global_manual_paused: Arc::new(AtomicBool::new(false)),
        bg_cancel: CancellationToken::new(),
        tray_handles: Mutex::new(None),
        cached_detected_ports: RwLock::new(initial_detected_ports),
    });

    let setup_state = Arc::clone(&state);
    let run_state = Arc::clone(&state);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if !argv.iter().any(|arg| arg == "--minimized") {
                window_lifecycle::ensure_main_window(app);
            }
        }))
        .manage(Arc::clone(&state))
        .setup(move |app| {
            tray::setup_tray(app.handle())?;
            ipc::spawn_ui_event_pump(app.handle().clone(), Arc::clone(&setup_state));

            if start_minimized {
                info!("ComPrism started silently in tray mode (--minimized)");
                memory_trim::schedule_working_set_trim(
                    &setup_state.runtime,
                    setup_state.subscribe_ui_alive(),
                );
            } else {
                window_lifecycle::ensure_main_window(app.handle());
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ipc::get_dashboard_snapshot,
            ipc::scan_com_ports,
            ipc::upsert_board,
            ipc::delete_board,
            ipc::toggle_board,
            ipc::set_manual_pause,
            ipc::set_global_manual_pause,
            ipc::get_board_logs,
            ipc::clear_board_logs,
            ipc::get_settings,
            ipc::save_settings,
            ipc::open_cli_dir,
            ipc::add_cli_to_user_path,
            ipc::copy_to_clipboard,
        ])
        .build(tauri::generate_context!())
        .map_err(|err| format!("failed to build Tauri desktop shell: {err}"))?;

    app.run(move |_app_handle, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            if !run_state.explicit_quit.load(Ordering::Acquire) {
                // Keep pure Rust tray daemon alive when the main window is destroyed.
                api.prevent_exit();
            } else {
                run_state.bg_cancel.cancel();
            }
        }
    });

    // Ensure graceful shutdown if event loop exits via OS signal or explicit quit.
    state.bg_cancel.cancel();
    runtime.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(2), engine.shutdown()).await;
    });
    runtime.shutdown_timeout(Duration::from_secs(2));

    Ok(())
}
