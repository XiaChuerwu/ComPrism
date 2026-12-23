//! Multi-client loopback Raw TCP / Telnet gateway with RFC 854 IAC filtering.

pub mod client;
pub mod server;
pub mod telnet_iac;

pub use client::HumanInputChunk;
pub use server::{
    start_tcp_gateway, start_tcp_gateway_with_write_timeout, TcpGatewayConfig, TcpGatewayHandle,
    DEFAULT_CLIENT_WRITE_TIMEOUT, DEFAULT_MAX_TCP_CLIENTS,
};
pub use telnet_iac::{FilterOutput, ProtocolMode, TelnetIacFilter};
