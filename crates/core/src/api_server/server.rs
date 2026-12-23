use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::api_server::dto::ApiErrorBody;
use crate::api_server::mcp::{mcp_delete_handler, mcp_get_handler, mcp_post_handler};
use crate::api_server::routes::{
    health_handler, list_ports_handler, port_exec_handler, port_logs_handler, port_send_handler,
    port_status_handler, ApiState,
};
use crate::error::CoreError;
use crate::serial::{HotplugWatcher, SerialPortProvider};
use crate::session::SessionManager;

/// Bounded maximum request body size for all HTTP API & MCP requests (`64 KB`).
pub const MAX_API_BODY_BYTES: usize = 64 * 1024;

/// Running local loopback HTTP REST + MCP Streamable HTTP server handle.
pub struct ApiServerHandle {
    local_addr: SocketAddr,
    cancel_token: CancellationToken,
    server_task: Option<JoinHandle<()>>,
}

impl ApiServerHandle {
    /// Returns the actual bound loopback address (`127.0.0.1:<port>`).
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Gracefully shuts down the local API server without cancelling its parent token.
    pub async fn shutdown(mut self) {
        self.cancel_token.cancel();
        if let Some(task) = self.server_task.take() {
            let _ = task.await;
        }
        debug!(addr = %self.local_addr, "local API server stopped cleanly");
    }
}

impl Drop for ApiServerHandle {
    fn drop(&mut self) {
        self.cancel_token.cancel();
    }
}

/// Builds the Axum router with all REST + MCP routes, bounded body limits, and
/// strict `Host` (DNS rebinding) & `Origin` (CSRF) security middleware.
pub fn build_router<P, H>(state: ApiState<P, H>) -> Router
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    Router::new()
        .route("/health", get(health_handler))
        .route("/api/v1/ports", get(list_ports_handler::<P, H>))
        .route(
            "/api/v1/ports/{target}/exec",
            post(port_exec_handler::<P, H>),
        )
        .route(
            "/api/v1/ports/{target}/logs",
            get(port_logs_handler::<P, H>),
        )
        .route(
            "/api/v1/ports/{target}/send",
            post(port_send_handler::<P, H>),
        )
        .route(
            "/api/v1/ports/{target}/status",
            get(port_status_handler::<P, H>),
        )
        .route(
            "/mcp",
            post(mcp_post_handler::<P, H>)
                .delete(mcp_delete_handler::<P, H>)
                .get(mcp_get_handler),
        )
        .layer(DefaultBodyLimit::max(MAX_API_BODY_BYTES))
        .layer(middleware::from_fn(validate_host_and_origin))
        .with_state(state)
}

/// Starts the local HTTP REST + MCP server strictly bound to `127.0.0.1:<port>`.
///
/// Pass `port = 0` in tests to bind an OS-assigned ephemeral loopback port.
/// Uses `parent_cancel.child_token()` so shutting down the server never cancels
/// the caller's parent token.
pub async fn start_api_server<P, H>(
    port: u16,
    sessions: Arc<SessionManager<P, H>>,
    parent_cancel: &CancellationToken,
) -> Result<ApiServerHandle, CoreError>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    let bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| CoreError::ApiBind {
            port,
            message: err.to_string(),
            source: Some(err),
        })?;
    let local_addr = listener.local_addr().map_err(|err| CoreError::ApiBind {
        port,
        message: format!("failed to query bound local address: {err}"),
        source: Some(err),
    })?;

    let router = build_router(ApiState::new(sessions));
    let cancel_token = parent_cancel.child_token();
    let shutdown_token = cancel_token.clone();

    let server_task = tokio::spawn(async move {
        let serve_res = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                shutdown_token.cancelled().await;
            })
            .await;

        if let Err(err) = serve_res {
            warn!(addr = %local_addr, error = %err, "local API server exited with error");
        }
    });

    info!(addr = %local_addr, "local HTTP REST + MCP server started");

    Ok(ApiServerHandle {
        local_addr,
        cancel_token,
        server_task: Some(server_task),
    })
}

async fn validate_host_and_origin(request: Request, next: Next) -> Response {
    let mut host_iter = request.headers().get_all(header::HOST).iter();
    let Some(first_host) = host_iter.next() else {
        return forbidden_response("invalid or disallowed Host header (loopback only)");
    };
    let all_hosts_valid = first_host.to_str().ok().is_some_and(is_allowed_host)
        && host_iter.all(|v| v.to_str().ok().is_some_and(is_allowed_host));

    if !all_hosts_valid {
        return forbidden_response("invalid or disallowed Host header (loopback only)");
    }

    for origin_val in request.headers().get_all(header::ORIGIN) {
        let origin_valid = origin_val.to_str().ok().is_some_and(is_allowed_origin);
        if !origin_valid {
            return forbidden_response("disallowed Origin header");
        }
    }

    next.run(request).await
}

fn forbidden_response(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(ApiErrorBody {
            error: "forbidden".to_string(),
            message: message.to_string(),
        }),
    )
        .into_response()
}

/// Validates HTTP `Host` header against loopback allowlist (DNS Rebinding defense).
#[must_use]
pub fn is_allowed_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }

    if let Some(rest) = trimmed.strip_prefix("[::1]") {
        return is_empty_or_valid_port(rest);
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("127.0.0.1") {
        return is_empty_or_valid_port(rest);
    }
    if let Some(rest) = lower.strip_prefix("localhost") {
        return is_empty_or_valid_port(rest);
    }

    false
}

/// Validates optional HTTP `Origin` header against local/Tauri allowlist (CSRF defense).
#[must_use]
pub fn is_allowed_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "http://tauri.localhost" | "https://tauri.localhost" | "tauri://localhost"
    ) {
        return true;
    }

    if let Some(rest) = lower.strip_prefix("http://127.0.0.1") {
        return is_empty_or_valid_port(rest);
    }
    if let Some(rest) = lower.strip_prefix("http://localhost") {
        return is_empty_or_valid_port(rest);
    }
    if let Some(rest) = lower.strip_prefix("http://[::1]") {
        return is_empty_or_valid_port(rest);
    }

    false
}

fn is_empty_or_valid_port(suffix: &str) -> bool {
    if suffix.is_empty() {
        return true;
    }
    let Some(port_str) = suffix.strip_prefix(':') else {
        return false;
    };
    !port_str.is_empty()
        && port_str.bytes().all(|b| b.is_ascii_digit())
        && port_str.parse::<u16>().is_ok_and(|port| port > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_header_validation_allows_loopback_and_rejects_rebinding() {
        for valid in [
            "127.0.0.1",
            "127.0.0.1:4000",
            "localhost",
            "LOCALHOST:4000",
            "[::1]",
            "[::1]:4000",
        ] {
            assert!(is_allowed_host(valid), "expected host '{valid}' to pass");
        }

        for invalid in [
            "",
            "evil.com",
            "evil.com:4000",
            "127.0.0.1.evil.com",
            "localhost.attacker.org:4000",
            "192.168.1.5:4000",
            "127.0.0.1:0",
            "127.0.0.1:99999",
            "127.0.0.1:",
            "[::1]:abc",
            "[::1]:0",
        ] {
            assert!(
                !is_allowed_host(invalid),
                "expected host '{invalid}' to be rejected"
            );
        }
    }

    #[test]
    fn origin_header_validation_allows_tauri_and_loopback_only() {
        for valid in [
            "http://tauri.localhost",
            "https://tauri.localhost",
            "tauri://localhost",
            "http://127.0.0.1",
            "http://127.0.0.1:1420",
            "http://localhost",
            "http://localhost:5173",
            "http://[::1]",
            "http://[::1]:4000",
            "HTTP://LOCALHOST:4000",
        ] {
            assert!(
                is_allowed_origin(valid),
                "expected origin '{valid}' to pass"
            );
        }

        for invalid in [
            "",
            "null",
            "https://evil.com",
            "http://evil.com:4000",
            "http://localhost.evil.com",
            "http://127.0.0.1.evil.com:4000",
            "http://127.0.0.1:0",
            "http://[::1]:0",
            "https://localhost:4000",
            "http://127.0.0.1:4000/path",
        ] {
            assert!(
                !is_allowed_origin(invalid),
                "expected origin '{invalid}' to be rejected"
            );
        }
    }
}
