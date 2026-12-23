use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::CoreError;

/// Stable identifier for a configured board (UUID v4 string).
pub type BoardId = String;

/// Current configuration schema version.
pub const SCHEMA_VERSION: u32 = 1;

/// Hardcoded loopback bind host for all local HTTP/MCP and TCP services.
/// Never configurable to `0.0.0.0` or LAN interfaces.
pub const DEFAULT_API_BIND_HOST: &str = "127.0.0.1";

/// Default local HTTP API & MCP Server port.
pub const DEFAULT_API_BIND_PORT: u16 = 4000;

/// Minimum allowed non-privileged TCP port.
pub const MIN_USER_PORT: u16 = 1024;

/// Top-level persisted application configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    pub schema_version: u32,
    #[serde(default = "default_api_bind_port")]
    pub api_bind_port: u16,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub coordinator: CoordinatorPolicy,
    #[serde(default)]
    pub buffer: BufferPolicy,
    #[serde(default)]
    pub boards: Vec<BoardConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            api_bind_port: DEFAULT_API_BIND_PORT,
            ui: UiConfig::default(),
            coordinator: CoordinatorPolicy::default(),
            buffer: BufferPolicy::default(),
            boards: Vec::new(),
        }
    }
}

impl AppConfig {
    /// Returns the loopback socket address string for the local HTTP/MCP server.
    #[must_use]
    pub fn api_bind_addr(&self) -> String {
        format!("{DEFAULT_API_BIND_HOST}:{}", self.api_bind_port)
    }

    /// Validates all schema, policy, port, and uniqueness constraints.
    pub fn validate(&self) -> Result<(), CoreError> {
        if !(1..=SCHEMA_VERSION).contains(&self.schema_version) {
            return Err(CoreError::ConfigValidation(format!(
                "unsupported schema_version {} (supported: 1..={SCHEMA_VERSION})",
                self.schema_version
            )));
        }

        if self.api_bind_port < MIN_USER_PORT {
            return Err(CoreError::ConfigValidation(format!(
                "api_bind_port must be >= {MIN_USER_PORT}, got {}",
                self.api_bind_port
            )));
        }

        if let Some(bounds) = &self.ui.window_bounds {
            if bounds.width == 0 || bounds.height == 0 {
                return Err(CoreError::ConfigValidation(
                    "ui.window_bounds width and height must be > 0".to_string(),
                ));
            }
        }

        self.buffer.validate()?;
        self.coordinator.validate()?;

        let mut seen_ids = HashSet::with_capacity(self.boards.len());
        let mut seen_aliases = HashMap::with_capacity(self.boards.len());
        let mut seen_ports = HashMap::with_capacity(self.boards.len());
        let mut seen_tcp_ports = HashMap::with_capacity(self.boards.len());

        for (idx, board) in self.boards.iter().enumerate() {
            validate_clean_identifier(&board.id, &format!("boards[{idx}].id"))?;
            if !seen_ids.insert(board.id.clone()) {
                return Err(CoreError::ConfigValidation(format!(
                    "duplicate board id '{}'",
                    board.id
                )));
            }

            validate_clean_identifier(
                &board.alias,
                &format!("boards[{idx}] ('{}').alias", board.id),
            )?;
            if board.alias.contains('/') || board.alias.contains('\\') {
                return Err(CoreError::ConfigValidation(format!(
                    "boards[{idx}] ('{}'): alias '{}' must not contain '/' or '\\'",
                    board.id, board.alias
                )));
            }
            let alias_key = board.alias.to_lowercase();
            if let Some(prev_alias) = seen_aliases.insert(alias_key, board.alias.clone()) {
                return Err(CoreError::ConfigValidation(format!(
                    "duplicate board alias '{}' (conflicts with '{prev_alias}')",
                    board.alias
                )));
            }

            validate_clean_identifier(
                &board.port_name,
                &format!("boards[{idx}] ('{}').port_name", board.alias),
            )?;
            let port_key = board.port_name.to_lowercase();
            if let Some(prev_port) = seen_ports.insert(port_key, board.port_name.clone()) {
                return Err(CoreError::ConfigValidation(format!(
                    "duplicate serial port_name '{}' (conflicts with '{prev_port}')",
                    board.port_name
                )));
            }

            if board.serial.baud_rate == 0 {
                return Err(CoreError::ConfigValidation(format!(
                    "board '{}': serial.baud_rate must be > 0",
                    board.alias
                )));
            }

            if board.tcp_port < MIN_USER_PORT {
                return Err(CoreError::ConfigValidation(format!(
                    "board '{}': tcp_port must be >= {MIN_USER_PORT}, got {}",
                    board.alias, board.tcp_port
                )));
            }

            if board.tcp_port == self.api_bind_port {
                return Err(CoreError::PortConflict {
                    port: board.tcp_port,
                    detail: format!(
                        "board '{}' tcp_port conflicts with api_bind_port",
                        board.alias
                    ),
                });
            }

            if let Some(other_alias) = seen_tcp_ports.insert(board.tcp_port, board.alias.clone()) {
                return Err(CoreError::PortConflict {
                    port: board.tcp_port,
                    detail: format!(
                        "board '{}' tcp_port conflicts with board '{other_alias}'",
                        board.alias
                    ),
                });
            }
        }

        Ok(())
    }
}

/// UI appearance and shell preferences.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub window_bounds: Option<WindowBounds>,
}

/// Application color theme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Last remembered desktop window position and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Human-first write coordinator and command execution policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorPolicy {
    #[serde(default = "default_human_idle_timeout_ms")]
    pub human_idle_timeout_ms: u64,
    #[serde(default = "default_interactive_keywords")]
    pub interactive_keywords: Vec<String>,
    #[serde(default = "default_exec_timeout_ms")]
    pub default_exec_timeout_ms: u64,
    #[serde(default = "default_raw_line_idle_ms")]
    pub raw_line_idle_ms: u64,
}

impl Default for CoordinatorPolicy {
    fn default() -> Self {
        Self {
            human_idle_timeout_ms: default_human_idle_timeout_ms(),
            interactive_keywords: default_interactive_keywords(),
            default_exec_timeout_ms: default_exec_timeout_ms(),
            raw_line_idle_ms: default_raw_line_idle_ms(),
        }
    }
}

impl CoordinatorPolicy {
    fn validate(&self) -> Result<(), CoreError> {
        if self.human_idle_timeout_ms == 0 {
            return Err(CoreError::ConfigValidation(
                "coordinator.human_idle_timeout_ms must be > 0".to_string(),
            ));
        }
        if self.default_exec_timeout_ms == 0 {
            return Err(CoreError::ConfigValidation(
                "coordinator.default_exec_timeout_ms must be > 0".to_string(),
            ));
        }
        if self.raw_line_idle_ms == 0 {
            return Err(CoreError::ConfigValidation(
                "coordinator.raw_line_idle_ms must be > 0".to_string(),
            ));
        }

        let mut seen_keywords = HashSet::with_capacity(self.interactive_keywords.len());
        for (idx, kw) in self.interactive_keywords.iter().enumerate() {
            if kw.is_empty() {
                return Err(CoreError::ConfigValidation(format!(
                    "coordinator.interactive_keywords[{idx}] must not be empty"
                )));
            }
            if kw != kw.trim() {
                return Err(CoreError::ConfigValidation(format!(
                    "coordinator.interactive_keywords[{idx}] ('{kw}') must not have leading or trailing whitespace"
                )));
            }
            if kw.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(CoreError::ConfigValidation(format!(
                    "coordinator.interactive_keywords[{idx}] ('{kw}') must not contain whitespace or control characters"
                )));
            }
            let key = kw.to_lowercase();
            if !seen_keywords.insert(key) {
                return Err(CoreError::ConfigValidation(format!(
                    "duplicate coordinator.interactive_keywords entry '{kw}'"
                )));
            }
        }

        Ok(())
    }
}

fn validate_clean_identifier(value: &str, field: &str) -> Result<(), CoreError> {
    if value.is_empty() {
        return Err(CoreError::ConfigValidation(format!(
            "{field} must not be empty"
        )));
    }
    if value != value.trim() {
        return Err(CoreError::ConfigValidation(format!(
            "{field} must not have leading or trailing whitespace"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(CoreError::ConfigValidation(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(())
}

/// Strict bounded memory policy for each board's log ring buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BufferPolicy {
    #[serde(default = "default_buffer_max_lines")]
    pub max_lines: usize,
    #[serde(default = "default_buffer_max_bytes")]
    pub max_bytes: usize,
    #[serde(default = "default_buffer_max_single_line_bytes")]
    pub max_single_line_bytes: usize,
}

impl Default for BufferPolicy {
    fn default() -> Self {
        Self {
            max_lines: default_buffer_max_lines(),
            max_bytes: default_buffer_max_bytes(),
            max_single_line_bytes: default_buffer_max_single_line_bytes(),
        }
    }
}

impl BufferPolicy {
    fn validate(&self) -> Result<(), CoreError> {
        if self.max_lines == 0 {
            return Err(CoreError::ConfigValidation(
                "buffer.max_lines must be > 0".to_string(),
            ));
        }
        if self.max_bytes == 0 {
            return Err(CoreError::ConfigValidation(
                "buffer.max_bytes must be > 0".to_string(),
            ));
        }
        if self.max_single_line_bytes == 0 {
            return Err(CoreError::ConfigValidation(
                "buffer.max_single_line_bytes must be > 0".to_string(),
            ));
        }
        if self.max_single_line_bytes > self.max_bytes {
            return Err(CoreError::ConfigValidation(format!(
                "buffer.max_single_line_bytes ({}) must be <= buffer.max_bytes ({})",
                self.max_single_line_bytes, self.max_bytes
            )));
        }
        Ok(())
    }
}

/// Configuration for a single shared serial development board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardConfig {
    pub id: BoardId,
    pub alias: String,
    pub port_name: String,
    #[serde(default)]
    pub hardware_hint: Option<String>,
    #[serde(default)]
    pub serial: SerialParams,
    pub tcp_port: u16,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub auto_reconnect: bool,
}

impl BoardConfig {
    /// Creates a new board configuration with a fresh UUID v4 identifier and standard defaults.
    #[must_use]
    pub fn new(alias: impl Into<String>, port_name: impl Into<String>, tcp_port: u16) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            alias: alias.into(),
            port_name: port_name.into(),
            hardware_hint: None,
            serial: SerialParams::default(),
            tcp_port,
            enabled: true,
            auto_reconnect: true,
        }
    }
}

/// Physical UART serial line parameters (defaults to 115200 8N1, no flow control).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerialParams {
    #[serde(default = "default_baud_rate")]
    pub baud_rate: u32,
    #[serde(default)]
    pub data_bits: DataBits,
    #[serde(default)]
    pub stop_bits: StopBits,
    #[serde(default)]
    pub parity: Parity,
    #[serde(default)]
    pub flow_control: FlowControl,
}

impl Default for SerialParams {
    fn default() -> Self {
        Self {
            baud_rate: default_baud_rate(),
            data_bits: DataBits::default(),
            stop_bits: StopBits::default(),
            parity: Parity::default(),
            flow_control: FlowControl::default(),
        }
    }
}

/// Serial data bits per frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataBits {
    Five,
    Six,
    Seven,
    #[default]
    Eight,
}

/// Serial stop bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopBits {
    #[default]
    One,
    Two,
}

/// Serial parity checking mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Parity {
    #[default]
    None,
    Odd,
    Even,
}

/// Serial flow control mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowControl {
    #[default]
    None,
    Software,
    Hardware,
}

const fn default_api_bind_port() -> u16 {
    DEFAULT_API_BIND_PORT
}

const fn default_human_idle_timeout_ms() -> u64 {
    5_000
}

fn default_interactive_keywords() -> Vec<String> {
    vec![
        "vi".to_string(),
        "vim".to_string(),
        "top".to_string(),
        "htop".to_string(),
        "less".to_string(),
    ]
}

const fn default_exec_timeout_ms() -> u64 {
    10_000
}

const fn default_raw_line_idle_ms() -> u64 {
    600
}

const fn default_buffer_max_lines() -> usize {
    3_000
}

const fn default_buffer_max_bytes() -> usize {
    524_288
}

const fn default_buffer_max_single_line_bytes() -> usize {
    4_096
}

const fn default_baud_rate() -> u32 {
    115_200
}

const fn default_true() -> bool {
    true
}
