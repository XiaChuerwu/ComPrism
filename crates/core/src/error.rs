use std::path::PathBuf;

use thiserror::Error;

/// Unified domain error type for `comprism-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    /// File-system or I/O error while resolving, reading, or persisting configuration.
    #[error("config I/O error{}: {message}", format_optional_path(.path))]
    ConfigIo {
        path: Option<PathBuf>,
        message: String,
        #[source]
        source: Option<std::io::Error>,
    },

    /// Failed to parse JSON configuration content.
    #[error("failed to parse config file '{}': {source}", path.display())]
    ConfigParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// Configuration semantic validation failed.
    #[error("invalid configuration: {0}")]
    ConfigValidation(String),

    /// TCP port collision between boards or with the local API server port.
    #[error("port conflict on {port}: {detail}")]
    PortConflict { port: u16, detail: String },

    /// Requested domain resource (e.g. board, port) does not exist.
    #[error("not found: {0}")]
    NotFound(String),

    /// Invalid input or parameter supplied by caller.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// Failed to enumerate host serial ports via OS device APIs.
    #[error("failed to enumerate serial ports: {message}")]
    SerialEnumerate {
        message: String,
        #[source]
        source: Option<std::io::Error>,
    },

    /// Failed to open or configure a physical serial port.
    #[error("failed to open serial port '{port_name}': {message}")]
    SerialOpen {
        port_name: String,
        message: String,
        #[source]
        source: Option<std::io::Error>,
    },

    /// Runtime I/O failure on an active serial port.
    #[error("serial I/O error on '{port_name}': {message}")]
    SerialIo {
        port_name: String,
        message: String,
        #[source]
        source: Option<std::io::Error>,
    },

    /// Failed to initialize OS hotplug notification listener.
    #[error("failed to initialize hotplug watcher: {message}")]
    HotplugInit {
        message: String,
        #[source]
        source: Option<std::io::Error>,
    },

    /// Failed to bind a local loopback TCP gateway listener.
    #[error("failed to bind TCP gateway on 127.0.0.1:{port}: {message}")]
    TcpBind {
        port: u16,
        message: String,
        #[source]
        source: Option<std::io::Error>,
    },

    /// Failed to bind the local loopback HTTP/MCP API server listener.
    #[error("failed to bind local API server on 127.0.0.1:{port}: {message}")]
    ApiBind {
        port: u16,
        message: String,
        #[source]
        source: Option<std::io::Error>,
    },

    /// Runtime I/O failure in the TCP gateway.
    #[error("TCP gateway I/O error: {message}")]
    TcpIo {
        message: String,
        #[source]
        source: Option<std::io::Error>,
    },

    /// Agent command queue has reached its bounded capacity.
    #[error("agent command queue is full (capacity {capacity})")]
    QueueFull { capacity: usize },

    /// Requested board does not exist or is not currently active.
    #[error("board not found: {0}")]
    BoardNotFound(String),

    /// Board or underlying serial port is already running in a session.
    #[error("board is already running: {0}")]
    BoardAlreadyRunning(String),

    /// Write coordinator actor has already shut down.
    #[error("write coordinator is closed")]
    CoordinatorClosed,

    /// Physical serial port is currently offline / reconnecting.
    #[error("serial port '{0}' is offline")]
    PortOffline(String),
}

fn format_optional_path(path: &Option<PathBuf>) -> String {
    match path {
        Some(p) => format!(" ('{}')", p.display()),
        None => String::new(),
    }
}
