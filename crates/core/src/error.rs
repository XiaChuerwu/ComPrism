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
}

fn format_optional_path(path: &Option<PathBuf>) -> String {
    match path {
        Some(p) => format!(" ('{}')", p.display()),
        None => String::new(),
    }
}
