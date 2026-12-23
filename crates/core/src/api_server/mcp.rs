use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::api_server::dto::{LogFilter, DEFAULT_LOG_LINES};
use crate::api_server::routes::ApiState;
use crate::coordinator::{
    ExecMode, ExecRequest, ExecStatus, HumanActivePolicy, SendKeyKind, SendKeyRequest,
};
use crate::serial::{HotplugWatcher, SerialPortProvider};

/// Supported MCP Streamable HTTP protocol version.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// HTTP header carrying the MCP session identifier.
pub const MCP_SESSION_ID_HEADER: &str = "Mcp-Session-Id";

const JSONRPC_PARSE_ERROR: i32 = -32700;
const JSONRPC_INVALID_REQUEST: i32 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i32 = -32601;
const JSONRPC_INVALID_PARAMS: i32 = -32602;

#[derive(Debug, Serialize)]
struct JsonRpcErrorObject {
    code: i32,
    message: String,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcErrorObject>,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcErrorObject {
                code,
                message: message.into(),
            }),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Debug, Deserialize)]
struct SerialExecArgs {
    target: String,
    cmd: String,
    #[serde(default)]
    mode: ExecMode,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    idle_ms: Option<u64>,
    #[serde(default)]
    if_human_active: HumanActivePolicy,
}

#[derive(Debug, Deserialize)]
struct SerialReadArgs {
    target: String,
    #[serde(default = "default_mcp_read_lines")]
    lines: usize,
    #[serde(default)]
    since_seq: u64,
    #[serde(default)]
    filter: LogFilter,
}

#[derive(Debug, Deserialize)]
struct SerialSendKeyArgs {
    target: String,
    key: SendKeyKind,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    if_human_active: HumanActivePolicy,
}

const fn default_mcp_read_lines() -> usize {
    DEFAULT_LOG_LINES
}

/// `GET /mcp` -> `405 Method Not Allowed` (Streamable HTTP SSE stream not required).
pub(crate) async fn mcp_get_handler() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST, DELETE")],
    )
        .into_response()
}

/// `DELETE /mcp` -> `204 No Content` session teardown.
pub(crate) async fn mcp_delete_handler<P, H>(
    State(state): State<ApiState<P, H>>,
    headers: HeaderMap,
) -> StatusCode
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    if let Some(session_id) = headers
        .get(MCP_SESSION_ID_HEADER)
        .and_then(|v| v.to_str().ok())
    {
        state.remove_mcp_session(session_id);
    }
    StatusCode::NO_CONTENT
}

/// `POST /mcp` -> JSON-RPC 2.0 MCP Streamable HTTP endpoint.
pub(crate) async fn mcp_post_handler<P, H>(
    State(state): State<ApiState<P, H>>,
    headers: HeaderMap,
    body: String,
) -> Response
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    let incoming_session_id = headers
        .get(MCP_SESSION_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);

    // 1. Parse raw JSON syntax first (`-32700` Parse Error on malformed JSON).
    let raw_value: Value = match serde_json::from_str(&body) {
        Ok(parsed) => parsed,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(JsonRpcResponse::err(
                    Value::Null,
                    JSONRPC_PARSE_ERROR,
                    format!("invalid JSON syntax: {err}"),
                )),
            )
                .into_response();
        }
    };

    // 2. Validate JSON-RPC 2.0 object structure (`-32600` Invalid Request).
    let Some(map) = raw_value.as_object() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(JsonRpcResponse::err(
                Value::Null,
                JSONRPC_INVALID_REQUEST,
                "JSON-RPC request must be a JSON object",
            )),
        )
            .into_response();
    };

    let has_id_key = map.contains_key("id");
    let raw_id = map.get("id").cloned();
    let echo_id = match &raw_id {
        Some(v @ (Value::String(_) | Value::Number(_))) => v.clone(),
        _ => Value::Null,
    };

    let jsonrpc_valid = map
        .get("jsonrpc")
        .and_then(Value::as_str)
        .is_some_and(|v| v == "2.0");
    if !jsonrpc_valid {
        return (
            StatusCode::BAD_REQUEST,
            Json(JsonRpcResponse::err(
                echo_id,
                JSONRPC_INVALID_REQUEST,
                "missing or invalid 'jsonrpc' version (expected \"2.0\")",
            )),
        )
            .into_response();
    }

    let Some(method) = map
        .get("method")
        .and_then(Value::as_str)
        .filter(|m| !m.trim().is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(JsonRpcResponse::err(
                echo_id,
                JSONRPC_INVALID_REQUEST,
                "missing or invalid 'method' string",
            )),
        )
            .into_response();
    };

    // Only requests with an ABSENT `"id"` field are JSON-RPC notifications (202 Accepted).
    // An explicit `"id": null` or non-string/non-number `"id"` is an Invalid Request (`-32600`).
    if !has_id_key {
        return StatusCode::ACCEPTED.into_response();
    }

    let id = match raw_id {
        Some(v @ (Value::String(_) | Value::Number(_))) => v,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(JsonRpcResponse::err(
                    Value::Null,
                    JSONRPC_INVALID_REQUEST,
                    "invalid 'id' field (must be a non-null string or number)",
                )),
            )
                .into_response();
        }
    };

    let params = map.get("params").cloned();

    match method {
        "initialize" => {
            let session_id = Uuid::new_v4().to_string();
            state.register_mcp_session(session_id.clone());

            let payload = JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "comprism",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            );
            json_rpc_response_with_session(payload, Some(session_id))
        }
        "ping" => {
            json_rpc_response_with_session(JsonRpcResponse::ok(id, json!({})), incoming_session_id)
        }
        "tools/list" => json_rpc_response_with_session(
            JsonRpcResponse::ok(id, json!({ "tools": tool_definitions() })),
            incoming_session_id,
        ),
        "tools/call" => {
            let rpc_resp = handle_tool_call(&state, id, params).await;
            json_rpc_response_with_session(rpc_resp, incoming_session_id)
        }
        other => json_rpc_response_with_session(
            JsonRpcResponse::err(
                id,
                JSONRPC_METHOD_NOT_FOUND,
                format!("method not found: {other}"),
            ),
            incoming_session_id,
        ),
    }
}

fn json_rpc_response_with_session(
    payload: JsonRpcResponse,
    session_id: Option<String>,
) -> Response {
    let mut resp = (StatusCode::OK, Json(payload)).into_response();
    if let Some(sid) = session_id {
        if let Ok(val) = HeaderValue::from_str(&sid) {
            resp.headers_mut()
                .insert(HeaderName::from_static("mcp-session-id"), val);
        }
    }
    resp
}

async fn handle_tool_call<P, H>(
    state: &ApiState<P, H>,
    id: Value,
    params: Option<Value>,
) -> JsonRpcResponse
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    let Some(raw_params) = params else {
        return JsonRpcResponse::err(id, JSONRPC_INVALID_PARAMS, "missing params for tools/call");
    };

    let call: ToolCallParams = match serde_json::from_value(raw_params) {
        Ok(parsed) => parsed,
        Err(err) => {
            return JsonRpcResponse::err(
                id,
                JSONRPC_INVALID_PARAMS,
                format!("invalid tools/call params: {err}"),
            );
        }
    };

    let args = if call.arguments.is_null() {
        json!({})
    } else {
        call.arguments
    };

    match call.name.as_str() {
        "serial_list" => {
            let boards = state.list_ports_dto();
            let text = serde_json::to_string_pretty(&boards).unwrap_or_else(|_| "[]".to_string());
            JsonRpcResponse::ok(id, mcp_tool_result(text, false))
        }
        "serial_exec" => {
            let parsed: SerialExecArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(err) => {
                    return JsonRpcResponse::err(
                        id,
                        JSONRPC_INVALID_PARAMS,
                        format!("invalid serial_exec arguments: {err}"),
                    );
                }
            };

            let req = ExecRequest {
                cmd: parsed.cmd,
                mode: parsed.mode,
                timeout_ms: parsed.timeout_ms,
                idle_ms: parsed.idle_ms,
                if_human_active: parsed.if_human_active,
            };

            match state.exec_port_command(&parsed.target, req).await {
                Ok(mut resp) => {
                    if resp.status == ExecStatus::PausedByHuman {
                        let human_state = resp
                            .human_state
                            .as_deref()
                            .unwrap_or("human_active")
                            .to_string();
                        let base_reason = resp.reason.clone().unwrap_or_else(|| {
                            "human user is actively operating the serial terminal".to_string()
                        });
                        resp.reason = Some(format!(
                            "{base_reason} (human_state={human_state}). You can still call `serial_read` to inspect live serial output without blocking."
                        ));
                    }

                    let is_error = matches!(
                        resp.status,
                        ExecStatus::Error | ExecStatus::PortOffline | ExecStatus::Timeout
                    );
                    let text =
                        serde_json::to_string_pretty(&resp).unwrap_or_else(|_| "{}".to_string());
                    JsonRpcResponse::ok(id, mcp_tool_result(text, is_error))
                }
                Err(err) => JsonRpcResponse::ok(
                    id,
                    mcp_tool_result(
                        json!({
                            "status": "error",
                            "reason": err.to_string()
                        })
                        .to_string(),
                        true,
                    ),
                ),
            }
        }
        "serial_read" => {
            let parsed: SerialReadArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(err) => {
                    return JsonRpcResponse::err(
                        id,
                        JSONRPC_INVALID_PARAMS,
                        format!("invalid serial_read arguments: {err}"),
                    );
                }
            };

            match state.read_port_logs_dto(
                &parsed.target,
                parsed.lines,
                parsed.since_seq,
                parsed.filter,
            ) {
                Ok(logs) => {
                    let text =
                        serde_json::to_string_pretty(&logs).unwrap_or_else(|_| "{}".to_string());
                    JsonRpcResponse::ok(id, mcp_tool_result(text, false))
                }
                Err(err) => JsonRpcResponse::ok(
                    id,
                    mcp_tool_result(
                        json!({
                            "status": "error",
                            "reason": err.to_string()
                        })
                        .to_string(),
                        true,
                    ),
                ),
            }
        }
        "serial_send_key" => {
            let parsed: SerialSendKeyArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(err) => {
                    return JsonRpcResponse::err(
                        id,
                        JSONRPC_INVALID_PARAMS,
                        format!("invalid serial_send_key arguments: {err}"),
                    );
                }
            };

            let req = SendKeyRequest {
                key: parsed.key,
                text: parsed.text,
                if_human_active: parsed.if_human_active,
            };

            match state.send_port_key(&parsed.target, req).await {
                Ok(mut resp) => {
                    if resp.status == ExecStatus::PausedByHuman {
                        let human_state = resp
                            .human_state
                            .as_deref()
                            .unwrap_or("human_active")
                            .to_string();
                        let base_reason = resp.reason.clone().unwrap_or_else(|| {
                            "human user is actively operating the serial terminal".to_string()
                        });
                        resp.reason = Some(format!(
                            "{base_reason} (human_state={human_state}). You can still call `serial_read` to inspect live serial output without blocking."
                        ));
                    }

                    let is_error = matches!(
                        resp.status,
                        ExecStatus::Error | ExecStatus::PortOffline | ExecStatus::Timeout
                    );
                    let text =
                        serde_json::to_string_pretty(&resp).unwrap_or_else(|_| "{}".to_string());
                    JsonRpcResponse::ok(id, mcp_tool_result(text, is_error))
                }
                Err(err) => JsonRpcResponse::ok(
                    id,
                    mcp_tool_result(
                        json!({
                            "status": "error",
                            "reason": err.to_string()
                        })
                        .to_string(),
                        true,
                    ),
                ),
            }
        }
        unknown => JsonRpcResponse::err(
            id,
            JSONRPC_INVALID_PARAMS,
            format!("unknown MCP tool: {unknown}"),
        ),
    }
}

fn mcp_tool_result(text: String, is_error: bool) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": is_error
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "serial_list",
            "description": "List all configured and running ComPrism serial boards with COM port, alias, link state, TCP port, and human intervention status.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "serial_exec",
            "description": "Execute a single command on a shared serial board (by COM port, alias, or board ID) and return captured output and exit code. Respects human-first terminal activity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Board selector: COM port (e.g. 'COM3'), alias (e.g. 'RV1106-主板'), or board ID."
                    },
                    "cmd": {
                        "type": "string",
                        "description": "Command string to execute on the target board."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["shell_marker", "raw_line"],
                        "default": "shell_marker",
                        "description": "Capture strategy: 'shell_marker' (POSIX shells, exact exit code) or 'raw_line' (U-Boot / non-POSIX consoles)."
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximum execution timeout in milliseconds."
                    },
                    "idle_ms": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional output silence window in milliseconds for raw_line mode."
                    },
                    "if_human_active": {
                        "type": "string",
                        "enum": ["reject", "wait"],
                        "default": "reject",
                        "description": "Policy when a human is active on the serial terminal: 'reject' immediately or 'wait' until idle."
                    }
                },
                "required": ["target", "cmd"],
                "additionalProperties": false
            }
        },
        {
            "name": "serial_read",
            "description": "Read recent serial output logs from a board's bounded ring buffer. Always non-blocking and readable even while a human is running interactive tools such as top or vi.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Board selector: COM port (e.g. 'COM3'), alias, or board ID."
                    },
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "default": 50,
                        "description": "Maximum number of log lines to return (default 50)."
                    },
                    "since_seq": {
                        "type": "integer",
                        "minimum": 0,
                        "default": 0,
                        "description": "Return entries with seq > since_seq when > 0; 0 returns the latest tail lines."
                    },
                    "filter": {
                        "type": "string",
                        "enum": ["all", "events"],
                        "default": "all",
                        "description": "Filter log entries: 'all' or 'events' (excludes raw serial RxData)."
                    }
                },
                "required": ["target"],
                "additionalProperties": false
            }
        },
        {
            "name": "serial_send_key",
            "description": "Send a control key (ctrl_c, enter, esc) or raw text to a shared serial board, protected by the human-first write coordinator.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Board selector: COM port (e.g. 'COM3'), alias, or board ID."
                    },
                    "key": {
                        "type": "string",
                        "enum": ["ctrl_c", "enter", "esc", "raw"],
                        "description": "Key kind to transmit."
                    },
                    "text": {
                        "type": "string",
                        "description": "Raw text payload (required when key is 'raw')."
                    },
                    "if_human_active": {
                        "type": "string",
                        "enum": ["reject", "wait"],
                        "default": "reject",
                        "description": "Policy when a human is active on the serial terminal."
                    }
                },
                "required": ["target", "key"],
                "additionalProperties": false
            }
        }
    ])
}
