use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::BoardId;
use crate::coordinator::HumanInterventionState;
use crate::serial::PortLinkState;

/// Category of an entry stored in a board's bounded log ring buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogKind {
    /// Serial RX output line received from the physical board.
    RxData,
    /// Concise summary of a human command/action submitted from a TCP/Telnet client.
    HumanInput,
    /// Agent command dispatched onto the serial TX line.
    AgentCmdStart,
    /// Agent command completion/timeout/interruption summary.
    AgentCmdDone,
    /// Link or coordinator state transition event.
    StateChange,
}

/// Single timestamped, monotonically sequenced log record for a board session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Monotonically increasing per-board sequence number starting at `1`.
    pub seq: u64,
    /// Wall-clock Unix timestamp in milliseconds.
    pub timestamp_ms: u64,
    /// Semantic event kind.
    pub kind: LogKind,
    /// UTF-8 text payload (bounded to `BufferPolicy::max_single_line_bytes`).
    pub text: String,
}

/// Result returned when reading logs from a board's [`crate::session::BoundedRingBuffer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogReadResult {
    /// Returned log entries in ascending `seq` order.
    pub entries: Vec<LogEntry>,
    /// Latest sequence number ever assigned by this board's ring buffer (`0` if none yet).
    pub latest_seq: u64,
    /// `true` when `since_seq` predates the oldest retained entry (indicating eviction/clear).
    pub truncated: bool,
}

/// Real-time read-only status snapshot for a single board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardRuntimeStatus {
    pub board_id: BoardId,
    pub alias: String,
    pub port_name: String,
    pub friendly_name: Option<String>,
    pub tcp_port: u16,
    pub enabled: bool,
    pub link_state: PortLinkState,
    pub human_clients: usize,
    pub coordinator_state: HumanInterventionState,
    pub queue_depth: usize,
    pub last_human_cmd: Option<String>,
    pub last_human_activity_ago_ms: Option<u64>,
}

/// Real-time session events published for UI, HTTP/MCP, or headless consumers.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SessionEvent {
    StatusChanged(BoardRuntimeStatus),
    LogAppended { board_id: BoardId, entry: LogEntry },
}

/// Returns current wall-clock Unix timestamp in milliseconds (`0` if system clock
/// predates the Unix epoch; never panics).
#[must_use]
pub(crate) fn unix_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
