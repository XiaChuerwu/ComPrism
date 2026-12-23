use serde::{Deserialize, Serialize};

use crate::serial::PortLinkState;
use crate::session::{BoardRuntimeStatus, LogEntry};

/// Default maximum log lines returned when `lines` query parameter is omitted.
pub const DEFAULT_LOG_LINES: usize = 50;

/// Hard upper cap on `lines` requested in a single HTTP/MCP log query.
pub const MAX_QUERY_LOG_LINES: usize = 10_000;

/// Response body for `GET /health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}

/// Structured error body returned for 4xx / 5xx REST API responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub error: String,
    pub message: String,
}

/// Public HTTP / MCP DTO representing a configured or running board's status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardStatusDto {
    pub id: String,
    pub port: String,
    pub alias: String,
    #[serde(default)]
    pub friendly_name: Option<String>,
    pub enabled: bool,
    pub link_state: PortLinkState,
    pub tcp_port: u16,
    pub human_clients: usize,
    pub coordinator_state: String,
    pub human_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_reason: Option<String>,
    pub queue_depth: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_human_cmd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_ago_ms: Option<u64>,
}

impl From<BoardRuntimeStatus> for BoardStatusDto {
    fn from(status: BoardRuntimeStatus) -> Self {
        let human_active = status.coordinator_state.is_human_blocking();
        let human_reason = if human_active {
            Some(status.coordinator_state.blocking_reason())
        } else {
            None
        };

        Self {
            id: status.board_id,
            port: status.port_name,
            alias: status.alias,
            friendly_name: status.friendly_name,
            enabled: status.enabled,
            link_state: status.link_state,
            tcp_port: status.tcp_port,
            human_clients: status.human_clients,
            coordinator_state: status.coordinator_state.state_name().to_string(),
            human_active,
            human_reason,
            queue_depth: status.queue_depth,
            last_human_cmd: status.last_human_cmd,
            last_activity_ago_ms: status.last_human_activity_ago_ms,
        }
    }
}

/// Log stream filter mode for `GET /api/v1/ports/{target}/logs`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogFilter {
    /// Return all log entries including serial RX output.
    #[default]
    All,
    /// Return only command, human input, and state-change events (excludes `RxData`).
    Events,
}

/// Query parameters for `GET /api/v1/ports/{target}/logs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct LogsQuery {
    #[serde(default = "default_log_lines")]
    pub lines: usize,
    #[serde(default)]
    pub since_seq: u64,
    #[serde(default)]
    pub filter: LogFilter,
}

impl Default for LogsQuery {
    fn default() -> Self {
        Self {
            lines: DEFAULT_LOG_LINES,
            since_seq: 0,
            filter: LogFilter::All,
        }
    }
}

/// Response body for `GET /api/v1/ports/{target}/logs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogsResponseDto {
    pub port: String,
    pub alias: String,
    pub latest_seq: u64,
    pub truncated: bool,
    pub human_state: String,
    pub entries: Vec<LogEntry>,
}

const fn default_log_lines() -> usize {
    DEFAULT_LOG_LINES
}
