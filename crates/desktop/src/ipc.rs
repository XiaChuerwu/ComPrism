use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use comprism_core::config::{
    AppConfig, BoardConfig, DataBits, FlowControl, Parity, SerialParams, StopBits, ThemeMode,
    DEFAULT_API_BIND_HOST,
};
use comprism_core::coordinator::HumanInterventionState;
use comprism_core::serial::{DetectedPortInfo, PortLinkState};
use comprism_core::session::{BoardRuntimeStatus, LogEntry, LogKind, SessionEvent};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;

use crate::app::{DesktopEngine, DesktopState};
use crate::{autostart, tray, vibrancy, window_lifecycle};

/// Event emitted with 50ms coalesced log batches while the main window is alive.
pub const EVENT_LOG_BATCH: &str = "comprism://log-batch";

/// Event emitted when board statuses change while the main window is alive.
pub const EVENT_BOARDS_UPDATED: &str = "comprism://boards-updated";

/// Event emitted when the application theme changes while the main window is alive.
pub const EVENT_THEME_CHANGED: &str = "comprism://theme-changed";

const DEFAULT_LOG_LINES: usize = 200;
const MAX_LOG_LINES_QUERY: usize = 10_000;
const LOG_BATCH_INTERVAL: Duration = Duration::from_millis(50);
const MAX_COALESCED_LOGS_PER_BOARD: usize = 512;

/// Coordinator state discriminator matching `ui/src/types/domain.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinatorStateKind {
    Idle,
    AgentRunning,
    HumanTyping,
    HumanInteractiveLock,
    ManualPaused,
}

/// Serial UART line parameters DTO (`camelCase` fields, `snake_case` enum values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialParamsDto {
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub stop_bits: StopBits,
    pub parity: Parity,
    pub flow_control: FlowControl,
}

impl Default for SerialParamsDto {
    fn default() -> Self {
        Self::from(SerialParams::default())
    }
}

impl From<SerialParams> for SerialParamsDto {
    fn from(value: SerialParams) -> Self {
        Self {
            baud_rate: value.baud_rate,
            data_bits: value.data_bits,
            stop_bits: value.stop_bits,
            parity: value.parity,
            flow_control: value.flow_control,
        }
    }
}

impl From<SerialParamsDto> for SerialParams {
    fn from(value: SerialParamsDto) -> Self {
        Self {
            baud_rate: value.baud_rate,
            data_bits: value.data_bits,
            stop_bits: value.stop_bits,
            parity: value.parity,
            flow_control: value.flow_control,
        }
    }
}

/// Read-only board projection DTO matching `BoardViewDto` in `ui/src/types/domain.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardViewDto {
    pub id: String,
    pub alias: String,
    pub port_name: String,
    pub hardware_hint: Option<String>,
    pub friendly_name: Option<String>,
    pub serial: SerialParamsDto,
    pub tcp_port: u16,
    pub enabled: bool,
    pub auto_reconnect: bool,
    pub link_state: PortLinkState,
    pub human_clients: usize,
    pub coordinator_state: CoordinatorStateKind,
    pub coordinator_detail: Option<String>,
    pub human_active: bool,
    pub manual_paused: bool,
    pub queue_depth: usize,
    pub last_human_cmd: Option<String>,
    pub last_human_activity_ago_ms: Option<u64>,
}

/// Detected physical serial port DTO matching `DetectedPortDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedPortDto {
    pub port_name: String,
    pub friendly_name: String,
    pub description: String,
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub hardware_id: Option<String>,
    pub instance_id: Option<String>,
    pub location_info: Option<String>,
}

impl From<DetectedPortInfo> for DetectedPortDto {
    fn from(info: DetectedPortInfo) -> Self {
        Self {
            port_name: info.port_name,
            friendly_name: info.friendly_name,
            description: info.description,
            vid: info.vid,
            pid: info.pid,
            hardware_id: info.hardware_id,
            instance_id: info.instance_id,
            location_info: info.location_info,
        }
    }
}

/// Structured log entry DTO matching `LogEntryDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntryDto {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub kind: LogKind,
    pub text: String,
}

impl From<LogEntry> for LogEntryDto {
    fn from(entry: LogEntry) -> Self {
        Self {
            seq: entry.seq,
            timestamp_ms: entry.timestamp_ms,
            kind: entry.kind,
            text: entry.text,
        }
    }
}

/// Log query result DTO matching `LogReadDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogReadDto {
    pub board_id: String,
    pub port_name: String,
    pub alias: String,
    pub latest_seq: u64,
    pub truncated: bool,
    pub entries: Vec<LogEntryDto>,
}

/// Settings view DTO matching `SettingsDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsDto {
    pub api_bind_port: u16,
    pub theme: ThemeMode,
    pub autostart: bool,
    pub human_idle_timeout_ms: u64,
    pub interactive_keywords: Vec<String>,
    pub default_exec_timeout_ms: u64,
    pub raw_line_idle_ms: u64,
    pub log_max_lines: usize,
    pub log_max_bytes: usize,
}

impl From<&AppConfig> for SettingsDto {
    fn from(cfg: &AppConfig) -> Self {
        Self {
            api_bind_port: cfg.api_bind_port,
            theme: cfg.ui.theme,
            autostart: cfg.ui.autostart,
            human_idle_timeout_ms: cfg.coordinator.human_idle_timeout_ms,
            interactive_keywords: cfg.coordinator.interactive_keywords.clone(),
            default_exec_timeout_ms: cfg.coordinator.default_exec_timeout_ms,
            raw_line_idle_ms: cfg.coordinator.raw_line_idle_ms,
            log_max_lines: cfg.buffer.max_lines,
            log_max_bytes: cfg.buffer.max_bytes,
        }
    }
}

/// Local HTTP/MCP API service & `cprism` CLI discovery DTO matching `ApiServiceInfoDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiServiceInfoDto {
    pub running: bool,
    pub bind_host: String,
    pub port: u16,
    pub http_base_url: String,
    pub mcp_url: String,
    pub cli_path: String,
    pub cli_in_path: bool,
}

/// Complete authoritative snapshot DTO matching `DashboardSnapshotDto`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardSnapshotDto {
    pub boards: Vec<BoardViewDto>,
    pub detected_ports: Vec<DetectedPortDto>,
    pub settings: SettingsDto,
    pub api_service: ApiServiceInfoDto,
    pub global_manual_paused: bool,
    pub app_version: String,
}

/// Input payload for `upsert_board`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertBoardInput {
    #[serde(default)]
    pub id: Option<String>,
    pub alias: String,
    pub port_name: String,
    #[serde(default)]
    pub hardware_hint: Option<String>,
    #[serde(default)]
    pub serial: SerialParamsDto,
    pub tcp_port: u16,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub auto_reconnect: bool,
}

/// Input payload for `save_settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsInput {
    pub api_bind_port: u16,
    pub theme: ThemeMode,
    pub autostart: bool,
    pub human_idle_timeout_ms: u64,
    pub interactive_keywords: Vec<String>,
    pub log_max_lines: usize,
}

/// Coalesced log batch event payload for `"comprism://log-batch"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogBatchEventDto {
    pub board_id: String,
    pub entries: Vec<LogEntryDto>,
}

const fn default_true() -> bool {
    true
}

/// Maps a core [`HumanInterventionState`] to `(CoordinatorStateKind, Option<String>)`.
#[must_use]
pub fn map_coordinator_state(
    state: &HumanInterventionState,
) -> (CoordinatorStateKind, Option<String>) {
    match state {
        HumanInterventionState::Idle => (CoordinatorStateKind::Idle, None),
        HumanInterventionState::AgentRunning { cmd_preview, .. } => {
            let detail = (!cmd_preview.trim().is_empty()).then(|| cmd_preview.clone());
            (CoordinatorStateKind::AgentRunning, detail)
        }
        HumanInterventionState::HumanTyping { line_preview, .. } => {
            let detail = (!line_preview.trim().is_empty()).then(|| line_preview.clone());
            (CoordinatorStateKind::HumanTyping, detail)
        }
        HumanInterventionState::HumanInteractiveLock { trigger, .. } => {
            let clean = trigger
                .strip_prefix("command:")
                .unwrap_or(trigger.as_str())
                .to_string();
            let detail = (!clean.is_empty()).then_some(clean);
            (CoordinatorStateKind::HumanInteractiveLock, detail)
        }
        HumanInterventionState::ManualPaused { .. } => (CoordinatorStateKind::ManualPaused, None),
    }
}

/// Merges a persisted [`BoardConfig`] with its live [`BoardRuntimeStatus`] and
/// optional OS-detected friendly description into a [`BoardViewDto`].
#[must_use]
pub fn build_board_view(
    config: &BoardConfig,
    status: Option<&BoardRuntimeStatus>,
    detected_friendly: Option<&str>,
) -> BoardViewDto {
    let friendly_name = config
        .hardware_hint
        .clone()
        .or_else(|| status.and_then(|s| s.friendly_name.clone()))
        .or_else(|| detected_friendly.map(str::to_string));

    match status {
        Some(live) => {
            let (coordinator_state, coordinator_detail) =
                map_coordinator_state(&live.coordinator_state);
            let manual_paused = matches!(
                live.coordinator_state,
                HumanInterventionState::ManualPaused { .. }
            );
            BoardViewDto {
                id: config.id.clone(),
                alias: config.alias.clone(),
                port_name: config.port_name.clone(),
                hardware_hint: config.hardware_hint.clone(),
                friendly_name,
                serial: SerialParamsDto::from(config.serial),
                tcp_port: if live.tcp_port != 0 {
                    live.tcp_port
                } else {
                    config.tcp_port
                },
                enabled: config.enabled,
                auto_reconnect: config.auto_reconnect,
                link_state: live.link_state,
                human_clients: live.human_clients,
                coordinator_state,
                coordinator_detail,
                human_active: live.coordinator_state.is_human_blocking(),
                manual_paused,
                queue_depth: live.queue_depth,
                last_human_cmd: live.last_human_cmd.clone(),
                last_human_activity_ago_ms: live.last_human_activity_ago_ms,
            }
        }
        None => BoardViewDto {
            id: config.id.clone(),
            alias: config.alias.clone(),
            port_name: config.port_name.clone(),
            hardware_hint: config.hardware_hint.clone(),
            friendly_name,
            serial: SerialParamsDto::from(config.serial),
            tcp_port: config.tcp_port,
            enabled: config.enabled,
            auto_reconnect: config.auto_reconnect,
            link_state: PortLinkState::Disconnected,
            human_clients: 0,
            coordinator_state: CoordinatorStateKind::Idle,
            coordinator_detail: None,
            human_active: false,
            manual_paused: false,
            queue_depth: 0,
            last_human_cmd: None,
            last_human_activity_ago_ms: None,
        },
    }
}

/// Converts [`UpsertBoardInput`] into a validated [`BoardConfig`] shape (generating
/// a fresh UUID v4 when `id` is absent or blank).
#[must_use]
pub fn board_config_from_input(input: UpsertBoardInput) -> BoardConfig {
    let id = input
        .id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let hardware_hint = input
        .hardware_hint
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    BoardConfig {
        id,
        alias: input.alias.trim().to_string(),
        port_name: input.port_name.trim().to_ascii_uppercase(),
        hardware_hint,
        serial: SerialParams::from(input.serial),
        tcp_port: input.tcp_port,
        enabled: input.enabled,
        auto_reconnect: input.auto_reconnect,
    }
}

/// Applies [`UpdateSettingsInput`] onto an existing [`AppConfig`], preserving
/// unrelated fields (`boards`, `window_bounds`, timeouts, buffer byte limits).
#[must_use]
pub fn apply_settings_update(current: &AppConfig, input: UpdateSettingsInput) -> AppConfig {
    let mut next = current.clone();
    next.api_bind_port = input.api_bind_port;
    next.ui.theme = input.theme;
    next.ui.autostart = input.autostart;
    next.coordinator.human_idle_timeout_ms = input.human_idle_timeout_ms;
    next.coordinator.interactive_keywords = input
        .interactive_keywords
        .into_iter()
        .map(|kw| kw.trim().to_string())
        .filter(|kw| !kw.is_empty())
        .collect();
    next.buffer.max_lines = input.log_max_lines;
    next
}

/// Builds the full list of [`BoardViewDto`]s from the engine's current config and
/// live session statuses.
#[must_use]
pub fn build_board_views(
    engine: &DesktopEngine,
    detected_ports: Option<&[DetectedPortDto]>,
) -> Vec<BoardViewDto> {
    let config = engine.config();
    let statuses = engine.session_manager().list_statuses();
    let status_by_id: HashMap<&str, &BoardRuntimeStatus> =
        statuses.iter().map(|s| (s.board_id.as_str(), s)).collect();

    let detected_by_port: HashMap<String, &str> = detected_ports
        .unwrap_or(&[])
        .iter()
        .map(|p| {
            let label = if p.description.is_empty() {
                p.friendly_name.as_str()
            } else {
                p.description.as_str()
            };
            (p.port_name.to_ascii_uppercase(), label)
        })
        .collect();

    config
        .boards
        .iter()
        .map(|board| {
            let live = status_by_id.get(board.id.as_str()).copied();
            let detected_desc = detected_by_port
                .get(&board.port_name.to_ascii_uppercase())
                .copied();
            build_board_view(board, live, detected_desc)
        })
        .collect()
}

/// Builds the full list of [`BoardViewDto`]s using the engine's current config,
/// live session statuses, and the cached detected COM ports stored in [`DesktopState`].
#[must_use]
pub fn build_board_views_with_cache(state: &DesktopState) -> Vec<BoardViewDto> {
    let cached_ports = state.cached_detected_ports.read().clone();
    build_board_views(&state.engine, Some(&cached_ports))
}

/// Computes whether global manual pause is currently engaged across active boards.
#[must_use]
pub fn compute_global_manual_paused(state: &DesktopState) -> bool {
    let statuses = state.engine.session_manager().list_statuses();
    let enabled_statuses: Vec<&BoardRuntimeStatus> =
        statuses.iter().filter(|s| s.enabled).collect();
    if enabled_statuses.is_empty() {
        return state.global_manual_paused.load(Ordering::Acquire);
    }
    enabled_statuses.iter().all(|s| {
        matches!(
            s.coordinator_state,
            HumanInterventionState::ManualPaused { .. }
        )
    })
}

fn resolve_cli_dir_and_exe() -> (PathBuf, PathBuf) {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let cli_exe = dir.join(if cfg!(windows) {
        "cprism.exe"
    } else {
        "cprism"
    });
    (dir, cli_exe)
}

fn build_api_service_info(engine: &DesktopEngine) -> ApiServiceInfoDto {
    let addr = engine.api_addr();
    let port = addr.port();
    let (cli_dir, cli_exe) = resolve_cli_dir_and_exe();
    let cli_in_path = autostart::is_dir_in_user_path(&cli_dir);

    ApiServiceInfoDto {
        running: port != 0,
        bind_host: DEFAULT_API_BIND_HOST.to_string(),
        port,
        http_base_url: format!("http://{DEFAULT_API_BIND_HOST}:{port}"),
        mcp_url: format!("http://{DEFAULT_API_BIND_HOST}:{port}/mcp"),
        cli_path: cli_exe.to_string_lossy().into_owned(),
        cli_in_path,
    }
}

fn build_dashboard_snapshot(state: &DesktopState) -> DashboardSnapshotDto {
    let detected_ports: Vec<DetectedPortDto> = match state.engine.scan_ports() {
        Ok(ports) => {
            let dtos: Vec<DetectedPortDto> = ports.into_iter().map(DetectedPortDto::from).collect();
            *state.cached_detected_ports.write() = dtos.clone();
            dtos
        }
        Err(err) => {
            warn!(error = %err, "failed to enumerate COM ports during dashboard snapshot");
            state.cached_detected_ports.read().clone()
        }
    };
    let boards = build_board_views(&state.engine, Some(&detected_ports));
    let config = state.engine.config();
    let settings = SettingsDto::from(&config);
    let api_service = build_api_service_info(&state.engine);
    let global_manual_paused = compute_global_manual_paused(state);

    DashboardSnapshotDto {
        boards,
        detected_ports,
        settings,
        api_service,
        global_manual_paused,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

// ============================================================================
// 14 Tauri IPC Commands (thin shell proxies delegating 100% to ComPrismEngine)
// ============================================================================

#[tauri::command]
pub async fn get_dashboard_snapshot(
    state: State<'_, Arc<DesktopState>>,
) -> Result<DashboardSnapshotDto, String> {
    Ok(build_dashboard_snapshot(&state))
}

#[tauri::command]
pub async fn scan_com_ports(
    state: State<'_, Arc<DesktopState>>,
) -> Result<Vec<DetectedPortDto>, String> {
    let dtos: Vec<DetectedPortDto> = state
        .engine
        .scan_ports()
        .map(|ports| ports.into_iter().map(DetectedPortDto::from).collect())
        .map_err(|err| err.to_string())?;
    *state.cached_detected_ports.write() = dtos.clone();
    Ok(dtos)
}

#[tauri::command]
pub async fn upsert_board(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    input: UpsertBoardInput,
) -> Result<DashboardSnapshotDto, String> {
    let board = board_config_from_input(input);
    state
        .engine
        .upsert_board(board)
        .await
        .map_err(|err| err.to_string())?;
    tray::refresh_tray_state(&app);
    Ok(build_dashboard_snapshot(&state))
}

#[tauri::command]
pub async fn delete_board(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    board_id: String,
) -> Result<DashboardSnapshotDto, String> {
    state
        .engine
        .delete_board(&board_id)
        .await
        .map_err(|err| err.to_string())?;
    tray::refresh_tray_state(&app);
    Ok(build_dashboard_snapshot(&state))
}

#[tauri::command]
pub async fn toggle_board(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    board_id: String,
    enabled: bool,
) -> Result<DashboardSnapshotDto, String> {
    state
        .engine
        .toggle_board(&board_id, enabled)
        .await
        .map_err(|err| err.to_string())?;
    tray::refresh_tray_state(&app);
    Ok(build_dashboard_snapshot(&state))
}

#[tauri::command]
pub async fn set_manual_pause(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    board_id: String,
    paused: bool,
) -> Result<DashboardSnapshotDto, String> {
    state
        .engine
        .session_manager()
        .set_manual_pause(&board_id, paused)
        .await
        .map_err(|err| err.to_string())?;
    if !paused {
        state.global_manual_paused.store(false, Ordering::Release);
    }
    tray::refresh_tray_state(&app);
    Ok(build_dashboard_snapshot(&state))
}

#[tauri::command]
pub async fn set_global_manual_pause(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    paused: bool,
) -> Result<DashboardSnapshotDto, String> {
    state
        .engine
        .session_manager()
        .set_global_manual_pause(paused)
        .await
        .map_err(|err| err.to_string())?;
    state.global_manual_paused.store(paused, Ordering::Release);
    tray::refresh_tray_state(&app);
    Ok(build_dashboard_snapshot(&state))
}

#[tauri::command]
pub async fn get_board_logs(
    state: State<'_, Arc<DesktopState>>,
    board_id: String,
    lines: Option<usize>,
    since_seq: Option<u64>,
) -> Result<LogReadDto, String> {
    let limit = lines
        .unwrap_or(DEFAULT_LOG_LINES)
        .clamp(1, MAX_LOG_LINES_QUERY);

    let (config, session_opt) = state
        .engine
        .session_manager()
        .resolve_board(&board_id)
        .map_err(|err| err.to_string())?;

    let Some(session) = session_opt else {
        return Ok(LogReadDto {
            board_id: config.id,
            port_name: config.port_name,
            alias: config.alias,
            latest_seq: 0,
            truncated: false,
            entries: Vec::new(),
        });
    };

    let result = match since_seq {
        Some(seq) if seq > 0 => session.read_logs_since(seq, limit),
        _ => session.read_logs_tail(limit),
    };

    Ok(LogReadDto {
        board_id: config.id,
        port_name: config.port_name,
        alias: config.alias,
        latest_seq: result.latest_seq,
        truncated: result.truncated,
        entries: result.entries.into_iter().map(LogEntryDto::from).collect(),
    })
}

#[tauri::command]
pub async fn clear_board_logs(
    state: State<'_, Arc<DesktopState>>,
    board_id: String,
) -> Result<(), String> {
    let (_config, session_opt) = state
        .engine
        .session_manager()
        .resolve_board(&board_id)
        .map_err(|err| err.to_string())?;

    if let Some(session) = session_opt {
        session.clear_logs();
    }
    Ok(())
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<DesktopState>>) -> Result<SettingsDto, String> {
    let cfg = state.engine.config();
    Ok(SettingsDto::from(&cfg))
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    input: UpdateSettingsInput,
) -> Result<DashboardSnapshotDto, String> {
    let current = state.engine.config();
    let prev_autostart = current.ui.autostart;
    let prev_theme = current.ui.theme;
    let next = apply_settings_update(&current, input);

    // 1. Validate config BEFORE touching the Windows Registry or disk.
    next.validate().map_err(|err| err.to_string())?;

    // 2. Sync Windows autostart registry on a blocking thread BEFORE persisting
    //    config so registry failure prevents disk divergence, and roll back if
    //    `engine.update_config` subsequently fails.
    let autostart_changed = next.ui.autostart != prev_autostart;
    if autostart_changed {
        let target_autostart = next.ui.autostart;
        tokio::task::spawn_blocking(move || autostart::sync_autostart(target_autostart))
            .await
            .map_err(|err| format!("autostart registry task panicked: {err}"))?
            .map_err(|err| {
                warn!(error = %err, "failed to sync Windows autostart registry");
                err
            })?;
    }

    if let Err(err) = state.engine.update_config(next.clone()).await {
        if autostart_changed {
            let _ = tokio::task::spawn_blocking(move || autostart::sync_autostart(prev_autostart))
                .await;
        }
        return Err(err.to_string());
    }

    if let Some(window) = app.get_webview_window(window_lifecycle::MAIN_WINDOW_LABEL) {
        if next.ui.theme != prev_theme {
            vibrancy::apply_window_material(&window, next.ui.theme);
        }
    }

    if state.is_ui_window_alive() {
        let _ = app.emit(EVENT_THEME_CHANGED, next.ui.theme);
    }

    tray::refresh_tray_state(&app);
    Ok(build_dashboard_snapshot(&state))
}

#[tauri::command]
pub async fn open_cli_dir() -> Result<String, String> {
    let (cli_dir, _cli_exe) = resolve_cli_dir_and_exe();
    let dir_str = cli_dir.to_string_lossy().into_owned();

    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(&cli_dir)
            .spawn()
            .map_err(|err| format!("failed to launch Windows Explorer: {err}"))?;
    }

    Ok(dir_str)
}

#[tauri::command]
pub async fn add_cli_to_user_path(
    state: State<'_, Arc<DesktopState>>,
) -> Result<ApiServiceInfoDto, String> {
    let (cli_dir, _cli_exe) = resolve_cli_dir_and_exe();
    // Offload `SendMessageTimeoutW` (up to 5s broadcast) off the 2-worker Tokio runtime.
    tokio::task::spawn_blocking(move || autostart::add_dir_to_user_path(&cli_dir))
        .await
        .map_err(|err| format!("user PATH update task panicked: {err}"))??;
    Ok(build_api_service_info(&state.engine))
}

#[tauri::command]
pub async fn copy_to_clipboard(text: String) -> Result<(), String> {
    // Offload clipboard retries (`std::thread::sleep`) off the 2-worker Tokio runtime.
    tokio::task::spawn_blocking(move || write_clipboard_text(&text))
        .await
        .map_err(|err| format!("clipboard task panicked: {err}"))?
}

// ============================================================================
// Native Win32 Unicode Clipboard (zero extra Tauri plugin bloat)
// ============================================================================

#[cfg(windows)]
fn write_clipboard_text(text: &str) -> Result<(), String> {
    use std::ptr::{copy_nonoverlapping, null_mut};

    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    const CF_UNICODETEXT: u32 = 13;
    const OPEN_RETRIES: usize = 5;

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    let mut opened = false;
    for attempt in 0..OPEN_RETRIES {
        // SAFETY: `OpenClipboard(null_mut())` opens the clipboard associated with the current task.
        if unsafe { OpenClipboard(null_mut()) } != 0 {
            opened = true;
            break;
        }
        if attempt + 1 < OPEN_RETRIES {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if !opened {
        return Err("failed to open Windows clipboard (busy in another process)".to_string());
    }

    let result = (|| -> Result<(), String> {
        // SAFETY: Clipboard is currently open by this thread.
        if unsafe { EmptyClipboard() } == 0 {
            return Err("EmptyClipboard failed".to_string());
        }

        // SAFETY: Allocating moveable global memory block of exact UTF-16 byte length.
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) };
        if hmem.is_null() {
            return Err("GlobalAlloc failed for clipboard payload".to_string());
        }

        // SAFETY: `hmem` is a valid non-null handle from `GlobalAlloc`.
        let locked = unsafe { GlobalLock(hmem) };
        if locked.is_null() {
            unsafe {
                GlobalFree(hmem);
            }
            return Err("GlobalLock failed for clipboard payload".to_string());
        }

        // SAFETY: `locked` points to `byte_len` writable bytes matching `wide`.
        unsafe {
            copy_nonoverlapping(wide.as_ptr(), locked.cast::<u16>(), wide.len());
            GlobalUnlock(hmem);
        }

        // SAFETY: Passing ownership of `hmem` to the Windows clipboard on success.
        // If `SetClipboardData` fails, we must free `hmem` ourselves to avoid leaking.
        let set_res = unsafe { SetClipboardData(CF_UNICODETEXT, hmem) };
        if set_res.is_null() {
            unsafe {
                GlobalFree(hmem);
            }
            return Err("SetClipboardData(CF_UNICODETEXT) failed".to_string());
        }

        Ok(())
    })();

    // SAFETY: Clipboard was successfully opened above and must always be closed.
    unsafe {
        CloseClipboard();
    }

    result
}

#[cfg(not(windows))]
fn write_clipboard_text(_text: &str) -> Result<(), String> {
    Err("native Win32 clipboard is only available on Windows".to_string())
}

// ============================================================================
// Zero-Overhead UI Event Forwarder (50ms log coalescing, 0 work when destroyed)
// ============================================================================

/// Waits until `ui_alive_rx` observes `true`, returning `false` if cancelled
/// or the watch sender is dropped.
///
/// Uses `watch::Receiver::wait_for`, which inspects the latest value before
/// suspending — mathematically immune to lost wakeups when `send(true)` runs
/// before the consumer enters its wait.
async fn wait_until_ui_alive(
    ui_alive_rx: &mut watch::Receiver<bool>,
    cancel: &CancellationToken,
) -> bool {
    if cancel.is_cancelled() {
        return false;
    }
    tokio::select! {
        _ = cancel.cancelled() => false,
        res = ui_alive_rx.wait_for(|alive| *alive) => res.is_ok(),
    }
}

/// Spawns the background UI event pump on `state.runtime`.
///
/// **Hard zero-overhead invariant**: whenever `ui_alive_tx` is `false`,
/// the pump drops its broadcast subscription, cancels its 50ms coalescing timer,
/// frees all pending batch buffers, and parks cleanly on `watch::Receiver::wait_for`
/// with ZERO IPC serialization, ZERO `app.emit` calls, and 0% idle CPU wakeups.
pub fn spawn_ui_event_pump(app_handle: AppHandle, state: Arc<DesktopState>) {
    let runtime = state.runtime.clone();
    runtime.spawn(async move {
        let cancel = state.bg_cancel.clone();
        let mut ui_alive_rx = state.subscribe_ui_alive();

        'outer: loop {
            if !wait_until_ui_alive(&mut ui_alive_rx, &cancel).await {
                break 'outer;
            }

            // Main window is alive -> subscribe and coalesce events in a 50ms window.
            let mut rx = state.engine.session_manager().subscribe_events();
            let mut pending_logs: HashMap<String, Vec<LogEntryDto>> = HashMap::new();
            let mut boards_dirty = false;
            let mut flush_tick = tokio::time::interval(LOG_BATCH_INTERVAL);
            flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                if cancel.is_cancelled() || !*ui_alive_rx.borrow() {
                    break;
                }

                tokio::select! {
                    _ = cancel.cancelled() => break 'outer,
                    res = ui_alive_rx.wait_for(|alive| !*alive) => {
                        if res.is_err() {
                            break 'outer;
                        }
                        break;
                    }
                    event = rx.recv() => {
                        match event {
                            Ok(SessionEvent::LogAppended { board_id, entry }) => {
                                let bucket = pending_logs.entry(board_id).or_default();
                                if bucket.len() < MAX_COALESCED_LOGS_PER_BOARD {
                                    bucket.push(LogEntryDto::from(entry));
                                }
                            }
                            Ok(SessionEvent::StatusChanged(_)) => {
                                boards_dirty = true;
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                boards_dirty = true;
                            }
                            Err(broadcast::error::RecvError::Closed) => break 'outer,
                        }
                    }
                    _ = flush_tick.tick() => {
                        if !state.is_ui_window_alive() {
                            break;
                        }
                        if boards_dirty {
                            boards_dirty = false;
                            let boards = build_board_views_with_cache(&state);
                            let _ = app_handle.emit(EVENT_BOARDS_UPDATED, &boards);
                            tray::refresh_tray_state(&app_handle);
                        }
                        if !pending_logs.is_empty() {
                            for (board_id, entries) in pending_logs.drain() {
                                if !entries.is_empty() {
                                    let payload = LogBatchEventDto { board_id, entries };
                                    let _ = app_handle.emit(EVENT_LOG_BATCH, &payload);
                                }
                            }
                        }
                    }
                }
            }
            // Dropping `rx`, `pending_logs`, and `flush_tick` here ensures zero
            // memory or timer overhead in tray mode.
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_coordinator_states_to_exact_ui_strings() {
        let cases = [
            (
                HumanInterventionState::Idle,
                CoordinatorStateKind::Idle,
                None,
                "\"idle\"",
            ),
            (
                HumanInterventionState::AgentRunning {
                    exec_id: 1,
                    cmd_preview: "uname -a".to_string(),
                    started_at_ms: 100,
                },
                CoordinatorStateKind::AgentRunning,
                Some("uname -a".to_string()),
                "\"agent_running\"",
            ),
            (
                HumanInterventionState::HumanTyping {
                    last_input_at_ms: 200,
                    line_preview: "dmes".to_string(),
                },
                CoordinatorStateKind::HumanTyping,
                Some("dmes".to_string()),
                "\"human_typing\"",
            ),
            (
                HumanInterventionState::HumanInteractiveLock {
                    trigger: "command:top".to_string(),
                    reason: "interactive".to_string(),
                    locked_at_ms: 300,
                    last_input_at_ms: 300,
                },
                CoordinatorStateKind::HumanInteractiveLock,
                Some("top".to_string()),
                "\"human_interactive_lock\"",
            ),
            (
                HumanInterventionState::ManualPaused { paused_at_ms: 400 },
                CoordinatorStateKind::ManualPaused,
                None,
                "\"manual_paused\"",
            ),
        ];

        for (raw, expected_kind, expected_detail, expected_json) in cases {
            let (kind, detail) = map_coordinator_state(&raw);
            assert_eq!(kind, expected_kind);
            assert_eq!(detail, expected_detail);
            assert_eq!(serde_json::to_string(&kind).unwrap(), expected_json);
        }
    }

    #[test]
    fn board_view_dto_serializes_with_exact_camel_case_contract() {
        let cfg = BoardConfig::new("RV1106-Main", "COM3", 4001);
        let status = BoardRuntimeStatus {
            board_id: cfg.id.clone(),
            alias: cfg.alias.clone(),
            port_name: cfg.port_name.clone(),
            friendly_name: None,
            tcp_port: 4001,
            enabled: true,
            link_state: PortLinkState::Connected,
            human_clients: 2,
            coordinator_state: HumanInterventionState::HumanInteractiveLock {
                trigger: "command:vi".to_string(),
                reason: "vi active".to_string(),
                locked_at_ms: 1_000,
                last_input_at_ms: 1_500,
            },
            queue_depth: 1,
            last_human_cmd: Some("vi /etc/hosts".to_string()),
            last_human_activity_ago_ms: Some(320),
        };

        let dto = build_board_view(&cfg, Some(&status), Some("USB-SERIAL CH341A"));
        let json = serde_json::to_value(&dto).expect("serialize BoardViewDto");

        assert_eq!(json["alias"], "RV1106-Main");
        assert_eq!(json["portName"], "COM3");
        assert_eq!(json["friendlyName"], "USB-SERIAL CH341A");
        assert_eq!(json["tcpPort"], 4001);
        assert_eq!(json["autoReconnect"], true);
        assert_eq!(json["linkState"], "connected");
        assert_eq!(json["humanClients"], 2);
        assert_eq!(json["coordinatorState"], "human_interactive_lock");
        assert_eq!(json["coordinatorDetail"], "vi");
        assert_eq!(json["humanActive"], true);
        assert_eq!(json["manualPaused"], false);
        assert_eq!(json["queueDepth"], 1);
        assert_eq!(json["lastHumanCmd"], "vi /etc/hosts");
        assert_eq!(json["lastHumanActivityAgoMs"], 320);
        assert_eq!(json["serial"]["baudRate"], 115200);
        assert_eq!(json["serial"]["dataBits"], "eight");
        assert_eq!(json["serial"]["stopBits"], "one");
        assert_eq!(json["serial"]["parity"], "none");
        assert_eq!(json["serial"]["flowControl"], "none");
    }

    #[test]
    fn upsert_board_input_normalizes_port_and_generates_uuid() {
        let input = UpsertBoardInput {
            id: Some("   ".to_string()),
            alias: "  ESP32-S3  ".to_string(),
            port_name: " com7 ".to_string(),
            hardware_hint: Some("  CP2102  ".to_string()),
            serial: SerialParamsDto::default(),
            tcp_port: 4002,
            enabled: true,
            auto_reconnect: true,
        };

        let cfg = board_config_from_input(input);
        assert!(!cfg.id.is_empty());
        assert_eq!(cfg.alias, "ESP32-S3");
        assert_eq!(cfg.port_name, "COM7");
        assert_eq!(cfg.hardware_hint.as_deref(), Some("CP2102"));
    }

    #[test]
    fn apply_settings_update_preserves_boards_and_window_bounds() {
        let mut current = AppConfig::default();
        current
            .boards
            .push(BoardConfig::new("Board-1", "COM3", 4001));
        current.ui.window_bounds = Some(comprism_core::config::WindowBounds {
            x: 100,
            y: 100,
            width: 1200,
            height: 800,
        });

        let updated = apply_settings_update(
            &current,
            UpdateSettingsInput {
                api_bind_port: 4050,
                theme: ThemeMode::Dark,
                autostart: true,
                human_idle_timeout_ms: 8_000,
                interactive_keywords: vec![" vi ".to_string(), "".to_string(), "top".to_string()],
                log_max_lines: 5_000,
            },
        );

        assert_eq!(updated.api_bind_port, 4050);
        assert_eq!(updated.ui.theme, ThemeMode::Dark);
        assert!(updated.ui.autostart);
        assert_eq!(updated.ui.window_bounds, current.ui.window_bounds);
        assert_eq!(updated.boards, current.boards);
        assert_eq!(updated.coordinator.human_idle_timeout_ms, 8_000);
        assert_eq!(
            updated.coordinator.interactive_keywords,
            vec!["vi".to_string(), "top".to_string()]
        );
        assert_eq!(updated.buffer.max_lines, 5_000);
        assert_eq!(updated.buffer.max_bytes, current.buffer.max_bytes);
    }

    #[tokio::test]
    async fn watch_ui_alive_never_loses_wakeup_before_wait() {
        let (tx, mut rx) = watch::channel(false);
        let cancel = CancellationToken::new();

        // Simulate cold-start race: main window becomes alive BEFORE the pump
        // task is first polled and enters `wait_until_ui_alive`.
        tx.send(true).expect("send alive=true");
        let woke_early = tokio::time::timeout(
            Duration::from_millis(100),
            wait_until_ui_alive(&mut rx, &cancel),
        )
        .await
        .expect("must not deadlock on pre-wait wakeup");
        assert!(woke_early);

        // Simulate Destroy-on-Close followed by On-Demand Recreate from another task.
        tx.send(false).expect("send alive=false");
        let tx_clone = tx.clone();
        let reopen_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            let _ = tx_clone.send(true);
        });
        let woke_reopen = tokio::time::timeout(
            Duration::from_millis(500),
            wait_until_ui_alive(&mut rx, &cancel),
        )
        .await
        .expect("must wake on tray reopen");
        assert!(woke_reopen);
        reopen_task.await.expect("join reopen_task");

        // Cancellation exits cleanly even while UI is dead.
        tx.send(false).expect("send alive=false");
        cancel.cancel();
        assert!(!wait_until_ui_alive(&mut rx, &cancel).await);
    }
}
