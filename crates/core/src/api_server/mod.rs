//! Local loopback HTTP REST API (`/api/v1/*`) and built-in MCP Streamable
//! HTTP server (`/mcp`) with DNS-rebinding (`Host`) and CSRF (`Origin`) guards.

pub mod dto;
pub mod mcp;
pub mod routes;
pub mod server;

pub use dto::{
    ApiErrorBody, BoardStatusDto, HealthResponse, LogFilter, LogsQuery, LogsResponseDto,
    DEFAULT_LOG_LINES, MAX_QUERY_LOG_LINES,
};
pub use mcp::{MCP_PROTOCOL_VERSION, MCP_SESSION_ID_HEADER};
pub use routes::ApiState;
pub use server::{
    build_router, is_allowed_host, is_allowed_origin, start_api_server, ApiServerHandle,
    MAX_API_BODY_BYTES,
};
