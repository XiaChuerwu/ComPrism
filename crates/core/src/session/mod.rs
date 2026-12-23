//! Per-board isolated sessions, bounded log ring buffers, streaming line
//! assembly, and multi-board lifecycle management.

pub mod board_session;
pub mod events;
pub mod manager;
pub mod ring_buffer;

pub use board_session::{
    BoardSession, LOG_EVENT_CHANNEL_CAPACITY, PARTIAL_LINE_FLUSH_DELAY, RX_BYTES_CHANNEL_CAPACITY,
};
pub use events::{BoardRuntimeStatus, LogEntry, LogKind, LogReadResult, SessionEvent};
pub use manager::{SessionManager, SESSION_EVENT_CHANNEL_CAPACITY};
pub use ring_buffer::{truncate_utf8_bytes, BoundedRingBuffer, LineAssembler};
