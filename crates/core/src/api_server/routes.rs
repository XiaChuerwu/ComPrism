use std::collections::VecDeque;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use parking_lot::Mutex;

use crate::api_server::dto::{
    ApiErrorBody, BoardStatusDto, HealthResponse, LogFilter, LogsQuery, LogsResponseDto,
    MAX_QUERY_LOG_LINES,
};
use crate::coordinator::{
    validate_exec_request, validate_send_key_request, ExecRequest, ExecResponse, ExecStatus,
    SendKeyRequest, SendKeyResponse,
};
use crate::error::CoreError;
use crate::serial::{HotplugWatcher, SerialPortProvider};
use crate::session::SessionManager;

/// Maximum tracked MCP session IDs in memory (bounded FIFO eviction).
pub(crate) const MAX_MCP_SESSIONS: usize = 128;

/// Shared state mounted into the local Axum HTTP REST + MCP router.
pub struct ApiState<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    pub(crate) sessions: Arc<SessionManager<P, H>>,
    pub(crate) mcp_sessions: Arc<Mutex<VecDeque<String>>>,
}

impl<P, H> Clone for ApiState<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    fn clone(&self) -> Self {
        Self {
            sessions: Arc::clone(&self.sessions),
            mcp_sessions: Arc::clone(&self.mcp_sessions),
        }
    }
}

impl<P, H> ApiState<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    /// Creates a new [`ApiState`] backed by `sessions`.
    #[must_use]
    pub fn new(sessions: Arc<SessionManager<P, H>>) -> Self {
        Self {
            sessions,
            mcp_sessions: Arc::new(Mutex::new(VecDeque::with_capacity(16))),
        }
    }

    pub(crate) fn list_ports_dto(&self) -> Vec<BoardStatusDto> {
        self.sessions
            .list_statuses()
            .into_iter()
            .map(BoardStatusDto::from)
            .collect()
    }

    pub(crate) fn get_port_status_dto(&self, target: &str) -> Result<BoardStatusDto, CoreError> {
        self.sessions
            .get_board_status(target)
            .map(BoardStatusDto::from)
    }

    pub(crate) fn read_port_logs_dto(
        &self,
        target: &str,
        lines: usize,
        since_seq: u64,
        filter: LogFilter,
    ) -> Result<LogsResponseDto, CoreError> {
        let (config, maybe_session) = self.sessions.resolve_board(target)?;
        let limit = lines.min(MAX_QUERY_LOG_LINES);
        let events_only = filter == LogFilter::Events;

        let Some(session) = maybe_session else {
            return Ok(LogsResponseDto {
                port: config.port_name,
                alias: config.alias,
                latest_seq: 0,
                truncated: false,
                human_state: "idle".to_string(),
                entries: Vec::new(),
            });
        };

        // Always non-blocking read-only access regardless of human/offline state.
        let read_res = if since_seq > 0 {
            session.read_logs_since_filtered(since_seq, limit, events_only)
        } else {
            session.read_logs_tail_filtered(limit, events_only)
        };
        let human_state = session.coordinator().state().state_name().to_string();

        Ok(LogsResponseDto {
            port: config.port_name,
            alias: config.alias,
            latest_seq: read_res.latest_seq,
            truncated: read_res.truncated,
            human_state,
            entries: read_res.entries,
        })
    }

    pub(crate) async fn exec_port_command(
        &self,
        target: &str,
        req: ExecRequest,
    ) -> Result<ExecResponse, CoreError> {
        let (config, maybe_session) = self.sessions.resolve_board(target)?;
        let _ = validate_exec_request(&req)?;

        let Some(session) = maybe_session else {
            return Ok(ExecResponse {
                status: ExecStatus::PortOffline,
                port: config.port_name,
                alias: config.alias,
                exit_code: None,
                duration_ms: 0,
                output: String::new(),
                truncated: false,
                human_state: None,
                reason: Some("board sharing is currently stopped/disabled".to_string()),
                last_human_activity_ago_ms: None,
            });
        };

        session.exec_command(req).await
    }

    pub(crate) async fn send_port_key(
        &self,
        target: &str,
        req: SendKeyRequest,
    ) -> Result<SendKeyResponse, CoreError> {
        let (config, maybe_session) = self.sessions.resolve_board(target)?;
        let _ = validate_send_key_request(&req)?;

        let Some(session) = maybe_session else {
            return Ok(SendKeyResponse {
                status: ExecStatus::PortOffline,
                port: config.port_name,
                alias: config.alias,
                duration_ms: 0,
                human_state: None,
                reason: Some("board sharing is currently stopped/disabled".to_string()),
                last_human_activity_ago_ms: None,
            });
        };

        session.send_key(req).await
    }

    pub(crate) fn register_mcp_session(&self, session_id: String) {
        let mut sessions = self.mcp_sessions.lock();
        if sessions.len() >= MAX_MCP_SESSIONS {
            sessions.pop_front();
        }
        sessions.push_back(session_id);
    }

    pub(crate) fn remove_mcp_session(&self, session_id: &str) {
        let mut sessions = self.mcp_sessions.lock();
        sessions.retain(|id| id != session_id);
    }
}

/// Maps domain [`CoreError`] variants into structured HTTP responses.
pub(crate) struct ApiError(pub(crate) CoreError);

impl From<CoreError> for ApiError {
    fn from(err: CoreError) -> Self {
        Self(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = match &self.0 {
            CoreError::BoardNotFound(_) | CoreError::NotFound(_) => {
                (StatusCode::NOT_FOUND, "board_not_found")
            }
            CoreError::InvalidArgument(_) | CoreError::ConfigValidation(_) => {
                (StatusCode::BAD_REQUEST, "invalid_argument")
            }
            CoreError::QueueFull { .. } => (StatusCode::TOO_MANY_REQUESTS, "queue_full"),
            CoreError::PortOffline(_) | CoreError::CoordinatorClosed => {
                (StatusCode::SERVICE_UNAVAILABLE, "service_unavailable")
            }
            CoreError::PortConflict { .. } | CoreError::BoardAlreadyRunning(_) => {
                (StatusCode::CONFLICT, "conflict")
            }
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
        };

        let body = ApiErrorBody {
            error: code.to_string(),
            message: self.0.to_string(),
        };
        (status, Json(body)).into_response()
    }
}

/// `GET /health`
pub(crate) async fn health_handler() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

/// `GET /api/v1/ports`
pub(crate) async fn list_ports_handler<P, H>(
    State(state): State<ApiState<P, H>>,
) -> Json<Vec<BoardStatusDto>>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    Json(state.list_ports_dto())
}

/// `GET /api/v1/ports/{target}/status`
pub(crate) async fn port_status_handler<P, H>(
    State(state): State<ApiState<P, H>>,
    Path(target): Path<String>,
) -> Result<Json<BoardStatusDto>, ApiError>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    let dto = state.get_port_status_dto(&target)?;
    Ok(Json(dto))
}

/// `GET /api/v1/ports/{target}/logs`
pub(crate) async fn port_logs_handler<P, H>(
    State(state): State<ApiState<P, H>>,
    Path(target): Path<String>,
    Query(query): Query<LogsQuery>,
) -> Result<Json<LogsResponseDto>, ApiError>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    let dto = state.read_port_logs_dto(&target, query.lines, query.since_seq, query.filter)?;
    Ok(Json(dto))
}

/// `POST /api/v1/ports/{target}/exec`
pub(crate) async fn port_exec_handler<P, H>(
    State(state): State<ApiState<P, H>>,
    Path(target): Path<String>,
    Json(req): Json<ExecRequest>,
) -> Result<Json<ExecResponse>, ApiError>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    let resp = state.exec_port_command(&target, req).await?;
    Ok(Json(resp))
}

/// `POST /api/v1/ports/{target}/send`
pub(crate) async fn port_send_handler<P, H>(
    State(state): State<ApiState<P, H>>,
    Path(target): Path<String>,
    Json(req): Json<SendKeyRequest>,
) -> Result<Json<SendKeyResponse>, ApiError>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    let resp = state.send_port_key(&target, req).await?;
    Ok(Json(resp))
}
