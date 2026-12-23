use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ureq::Agent;

/// Default ComPrism local HTTP API + MCP endpoint.
pub const DEFAULT_ADDR: &str = "http://127.0.0.1:4000";

/// Bounded maximum HTTP response body size accepted by the CLI (`4 MiB`).
const MAX_HTTP_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

/// Default HTTP request timeout for fast read/list/key endpoints.
const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Generous default HTTP timeout for command execution (`120s`) so
/// server-configured `default_exec_timeout_ms > 25s` never aborts prematurely.
const DEFAULT_EXEC_HTTP_TIMEOUT_MS: u64 = 120_000;

/// Extra headroom added on top of explicit `timeout_ms` so the server-side
/// timeout always fires before the CLI HTTP socket times out.
const EXEC_HTTP_TIMEOUT_HEADROOM_MS: u64 = 15_000;

/// Default minimum HTTP timeout for MCP JSON-RPC tool calls (`120s`).
const DEFAULT_MCP_HTTP_TIMEOUT_MS: u64 = 120_000;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BoardStatusDto {
    pub id: String,
    pub port: String,
    pub alias: String,
    #[serde(default)]
    pub friendly_name: Option<String>,
    pub enabled: bool,
    pub link_state: String,
    pub tcp_port: u16,
    pub human_clients: usize,
    pub coordinator_state: String,
    pub human_active: bool,
    #[serde(default)]
    pub human_reason: Option<String>,
    pub queue_depth: usize,
    #[serde(default)]
    pub last_human_cmd: Option<String>,
    #[serde(default)]
    pub last_activity_ago_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExecRequestDto {
    pub cmd: String,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_ms: Option<u64>,
    pub if_human_active: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExecResponseDto {
    pub status: String,
    pub port: String,
    pub alias: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub human_state: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub last_human_activity_ago_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LogEntryDto {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LogsResponseDto {
    pub port: String,
    pub alias: String,
    pub latest_seq: u64,
    pub truncated: bool,
    pub human_state: String,
    pub entries: Vec<LogEntryDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SendKeyRequestDto {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub if_human_active: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SendKeyResponseDto {
    pub status: String,
    pub port: String,
    pub alias: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub human_state: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub last_human_activity_ago_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ApiErrorDto {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct McpHttpResponse {
    pub status: u16,
    pub session_id: Option<String>,
    pub body: String,
}

#[derive(Debug)]
pub enum CliError {
    Transport(String),
    Http { status: u16, message: String },
    Parse(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(msg) => write!(f, "{msg}"),
            Self::Http { status, message } => write!(f, "HTTP {status}: {message}"),
            Self::Parse(msg) => write!(f, "invalid server response: {msg}"),
        }
    }
}

/// Percent-encodes a single URL path segment per RFC 3986 (safe for UTF-8
/// Chinese aliases such as `RV1106-主板`, spaces, `%`, `#`, `?`, and `/`).
#[must_use]
pub fn percent_encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// Minimal synchronous loopback HTTP client for `cprism.exe`.
#[derive(Debug, Clone)]
pub struct ComPrismClient {
    base_addr: String,
}

impl ComPrismClient {
    #[must_use]
    pub fn new(base_addr: impl Into<String>) -> Self {
        let raw = base_addr.into();
        let trimmed = raw.trim().trim_end_matches('/');
        let base_addr = if trimmed.is_empty() {
            DEFAULT_ADDR.to_string()
        } else {
            trimmed.to_string()
        };
        Self { base_addr }
    }

    #[must_use]
    pub fn base_addr(&self) -> &str {
        &self.base_addr
    }

    pub fn list_ports(&self) -> Result<(Vec<BoardStatusDto>, String), CliError> {
        let url = format!("{}/api/v1/ports", self.base_addr);
        let agent = build_agent(DEFAULT_HTTP_TIMEOUT);
        let mut resp = agent
            .get(&url)
            .call()
            .map_err(|err| map_transport_err(&self.base_addr, err))?;

        let status = resp.status().as_u16();
        let body = read_bounded_body(&mut resp)?;
        if status >= 400 {
            return Err(parse_http_error(status, &body));
        }

        let parsed: Vec<BoardStatusDto> =
            serde_json::from_str(&body).map_err(|err| CliError::Parse(err.to_string()))?;
        Ok((parsed, body))
    }

    pub fn exec_command(
        &self,
        target: &str,
        req: &ExecRequestDto,
    ) -> Result<(ExecResponseDto, String), CliError> {
        let encoded = percent_encode_path_segment(target);
        let url = format!("{}/api/v1/ports/{encoded}/exec", self.base_addr);
        let http_timeout_ms = req.timeout_ms.map_or(DEFAULT_EXEC_HTTP_TIMEOUT_MS, |ms| {
            ms.saturating_add(EXEC_HTTP_TIMEOUT_HEADROOM_MS)
                .max(DEFAULT_EXEC_HTTP_TIMEOUT_MS)
        });
        let agent = build_agent(Duration::from_millis(http_timeout_ms));
        let payload = serde_json::to_string(req).map_err(|err| CliError::Parse(err.to_string()))?;

        let mut resp = agent
            .post(&url)
            .header("Content-Type", "application/json")
            .send(payload.as_bytes())
            .map_err(|err| map_transport_err(&self.base_addr, err))?;

        let status = resp.status().as_u16();
        let body = read_bounded_body(&mut resp)?;
        if status >= 400 {
            return Err(parse_http_error(status, &body));
        }

        let parsed: ExecResponseDto =
            serde_json::from_str(&body).map_err(|err| CliError::Parse(err.to_string()))?;
        Ok((parsed, body))
    }

    pub fn read_logs(
        &self,
        target: &str,
        lines: usize,
        since_seq: u64,
        events_only: bool,
    ) -> Result<(LogsResponseDto, String), CliError> {
        let encoded = percent_encode_path_segment(target);
        let filter = if events_only { "events" } else { "all" };
        let url = format!(
            "{}/api/v1/ports/{encoded}/logs?lines={lines}&since_seq={since_seq}&filter={filter}",
            self.base_addr
        );
        let agent = build_agent(DEFAULT_HTTP_TIMEOUT);
        let mut resp = agent
            .get(&url)
            .call()
            .map_err(|err| map_transport_err(&self.base_addr, err))?;

        let status = resp.status().as_u16();
        let body = read_bounded_body(&mut resp)?;
        if status >= 400 {
            return Err(parse_http_error(status, &body));
        }

        let parsed: LogsResponseDto =
            serde_json::from_str(&body).map_err(|err| CliError::Parse(err.to_string()))?;
        Ok((parsed, body))
    }

    pub fn send_key(
        &self,
        target: &str,
        req: &SendKeyRequestDto,
    ) -> Result<(SendKeyResponseDto, String), CliError> {
        let encoded = percent_encode_path_segment(target);
        let url = format!("{}/api/v1/ports/{encoded}/send", self.base_addr);
        let timeout = if req.if_human_active == "wait" {
            Duration::from_secs(60)
        } else {
            DEFAULT_HTTP_TIMEOUT
        };
        let agent = build_agent(timeout);
        let payload = serde_json::to_string(req).map_err(|err| CliError::Parse(err.to_string()))?;

        let mut resp = agent
            .post(&url)
            .header("Content-Type", "application/json")
            .send(payload.as_bytes())
            .map_err(|err| map_transport_err(&self.base_addr, err))?;

        let status = resp.status().as_u16();
        let body = read_bounded_body(&mut resp)?;
        if status >= 400 {
            return Err(parse_http_error(status, &body));
        }

        let parsed: SendKeyResponseDto =
            serde_json::from_str(&body).map_err(|err| CliError::Parse(err.to_string()))?;
        Ok((parsed, body))
    }

    pub fn post_mcp(
        &self,
        raw_json: &str,
        session_id: Option<&str>,
    ) -> Result<McpHttpResponse, CliError> {
        let url = format!("{}/mcp", self.base_addr);
        let timeout_ms =
            extract_mcp_timeout_ms(raw_json).map_or(DEFAULT_MCP_HTTP_TIMEOUT_MS, |ms| {
                ms.saturating_add(EXEC_HTTP_TIMEOUT_HEADROOM_MS)
                    .max(DEFAULT_MCP_HTTP_TIMEOUT_MS)
            });
        let agent = build_agent(Duration::from_millis(timeout_ms));

        let mut req = agent
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json");
        if let Some(sid) = session_id {
            req = req.header("Mcp-Session-Id", sid);
        }

        let mut resp = req
            .send(raw_json.as_bytes())
            .map_err(|err| map_transport_err(&self.base_addr, err))?;

        let status = resp.status().as_u16();
        let next_session_id = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let body = read_bounded_body(&mut resp)?;

        Ok(McpHttpResponse {
            status,
            session_id: next_session_id,
            body,
        })
    }
}

fn extract_mcp_timeout_ms(raw_json: &str) -> Option<u64> {
    let val: serde_json::Value = serde_json::from_str(raw_json).ok()?;
    val.pointer("/params/arguments/timeout_ms")
        .and_then(serde_json::Value::as_u64)
}

fn build_agent(timeout: Duration) -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn read_bounded_body(resp: &mut ureq::http::Response<ureq::Body>) -> Result<String, CliError> {
    resp.body_mut()
        .with_config()
        .limit(MAX_HTTP_RESPONSE_BYTES)
        .read_to_string()
        .map_err(|err| CliError::Transport(format!("failed to read HTTP response body: {err}")))
}

fn map_transport_err(base_addr: &str, err: ureq::Error) -> CliError {
    CliError::Transport(format!(
        "failed to reach ComPrism service at {base_addr}: {err}"
    ))
}

fn parse_http_error(status: u16, body: &str) -> CliError {
    if let Ok(parsed) = serde_json::from_str::<ApiErrorDto>(body) {
        let message = match (parsed.error, parsed.message) {
            (Some(code), Some(msg)) => format!("{code}: {msg}"),
            (None, Some(msg)) => msg,
            (Some(code), None) => code,
            (None, None) => body.trim().to_string(),
        };
        return CliError::Http { status, message };
    }
    let trimmed = body.trim();
    let message = if trimmed.is_empty() {
        "request failed".to_string()
    } else {
        trimmed.to_string()
    };
    CliError::Http { status, message }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encodes_chinese_aliases_spaces_and_special_chars() {
        assert_eq!(percent_encode_path_segment("COM3"), "COM3");
        assert_eq!(
            percent_encode_path_segment("RV1106-主板"),
            "RV1106-%E4%B8%BB%E6%9D%BF"
        );
        assert_eq!(
            percent_encode_path_segment("Board #1 / main?"),
            "Board%20%231%20%2F%20main%3F"
        );
    }
}
