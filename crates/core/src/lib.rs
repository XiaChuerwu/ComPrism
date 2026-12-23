//! ComPrism core engine library.
//!
//! This crate is intentionally free of any GUI, WebView, or Tauri dependencies
//! so the entire serial multiplexing, coordination, HTTP/MCP service, and
//! configuration core can be tested and operated headlessly.

pub mod api_server;
pub mod config;
pub mod coordinator;
pub mod engine;
pub mod error;
pub mod serial;
pub mod session;
pub mod tcp_gateway;

pub use engine::ComPrismEngine;
pub use error::CoreError;
