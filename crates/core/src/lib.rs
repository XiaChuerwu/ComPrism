//! ComPrism core engine library.
//!
//! This crate is intentionally free of any GUI, WebView, or Tauri dependencies
//! so the entire serial multiplexing, coordination, and configuration core can
//! be tested and operated headlessly.

pub mod config;
pub mod error;
pub mod serial;
pub mod tcp_gateway;

pub use error::CoreError;
