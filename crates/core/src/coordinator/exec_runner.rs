use std::time::Duration;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::CoordinatorPolicy;
use crate::coordinator::interactive_guard::{is_shell_prompt, strip_ansi_codes};
use crate::coordinator::queue::{AgentTaskOutcome, AgentTaskRequest, HumanActivePolicy};
use crate::coordinator::write_coordinator::WriteCoordinator;
use crate::error::CoreError;

/// Brief stability settle window after a `raw_line` prompt line is detected
/// before declaring the command complete.
pub const RAW_LINE_PROMPT_SETTLE_DELAY: Duration = Duration::from_millis(80);

/// Command execution and output capture strategy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecMode {
    /// Default POSIX shell mode: wraps command with randomized start/end markers
    /// to cleanly strip echo, isolate output, and extract exact exit code.
    #[default]
    ShellMarker,
    /// Raw line mode for U-Boot or non-POSIX consoles: sends `<cmd>\r` and
    /// converges on prompt detection (`~80ms` settle), output silence window
    /// (`idle_ms`, default `600ms`), or hard `timeout_ms`.
    ///
    /// Note on local-echo consoles: any received RX bytes (including the echoed
    /// command line) arm the `idle_ms` silence timer so both echo-on and
    /// echo-off consoles converge deterministically. For slow `raw_line`
    /// commands that pause longer than `600ms` after echoing before printing
    /// output, callers should increase `idle_ms`.
    RawLine,
}

/// Request payload for executing a single command on a shared serial board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecRequest {
    pub cmd: String,
    #[serde(default)]
    pub mode: ExecMode,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub idle_ms: Option<u64>,
    #[serde(default)]
    pub if_human_active: HumanActivePolicy,
}

/// Execution / key-injection status returned to HTTP, MCP, and CLI callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecStatus {
    Ok,
    Timeout,
    PausedByHuman,
    InterruptedByHuman,
    PortOffline,
    Error,
}

/// Structured result of executing a command on a serial board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecResponse {
    pub status: ExecStatus,
    pub port: String,
    pub alias: String,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub output: String,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_human_activity_ago_ms: Option<u64>,
}

/// Supported control keys and raw input kinds for [`SendKeyRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendKeyKind {
    CtrlC,
    Enter,
    Esc,
    Raw,
}

/// Request payload for injecting a control key or raw text on a board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendKeyRequest {
    pub key: SendKeyKind,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub if_human_active: HumanActivePolicy,
}

/// Structured result of sending a control key or raw text to a serial board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendKeyResponse {
    pub status: ExecStatus,
    pub port: String,
    pub alias: String,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_human_activity_ago_ms: Option<u64>,
}

/// Parsed outcome of a `shell_marker` capture buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellMarkerParseResult {
    Complete { output: String, exit_code: i32 },
    NonPosixConsole { output: String, reason: String },
    Incomplete { partial_output: String },
}

/// Validates an [`ExecRequest`] and returns the outer-trimmed command string.
pub fn validate_exec_request(req: &ExecRequest) -> Result<String, CoreError> {
    if req.cmd.contains('\0') {
        return Err(CoreError::InvalidArgument(
            "command must not contain NUL bytes".to_string(),
        ));
    }

    let trimmed = req.cmd.trim_matches(['\r', '\n']).trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidArgument(
            "command must not be empty or whitespace-only".to_string(),
        ));
    }

    if req.timeout_ms == Some(0) {
        return Err(CoreError::InvalidArgument(
            "timeout_ms must be > 0".to_string(),
        ));
    }
    if req.idle_ms == Some(0) {
        return Err(CoreError::InvalidArgument(
            "idle_ms must be > 0".to_string(),
        ));
    }

    Ok(trimmed.to_string())
}

/// Preprocesses a user command for POSIX `shell_marker` wrapping:
/// - Trims outer `\r`/`\n`/whitespace;
/// - Strips trailing `;` characters to prevent `;;` syntax errors;
/// - Wraps multi-line commands or commands containing `#` comments in
///   `{ <cmd>\n }` so the trailing `; printf ...` end-marker always executes on
///   a fresh line and `$?` captures the command's exit code.
pub fn prepare_shell_marker_command(cmd: &str) -> Result<String, CoreError> {
    if cmd.contains('\0') {
        return Err(CoreError::InvalidArgument(
            "command must not contain NUL bytes".to_string(),
        ));
    }

    let mut prepared = cmd.trim_matches(['\r', '\n']).trim();
    while let Some(stripped) = prepared.strip_suffix(';') {
        prepared = stripped.trim_end();
    }

    if prepared.is_empty() {
        return Err(CoreError::InvalidArgument(
            "command must not be empty".to_string(),
        ));
    }

    if prepared.contains('\n') || prepared.contains('\r') || prepared.contains('#') {
        let normalized = prepared.replace("\r\n", "\n").replace('\r', "\n");
        Ok(format!("{{ {normalized}\n }}"))
    } else {
        Ok(prepared.to_string())
    }
}

/// Generates an 8-hex-character random marker ID via UUID v4.
#[must_use]
pub fn generate_marker_id() -> String {
    let hex = Uuid::new_v4().simple().to_string();
    hex[..8].to_string()
}

/// Builds the exact `shell_marker` wire payload sent to the physical serial TX line.
#[must_use]
pub fn build_shell_marker_wire_command(prepared_cmd: &str, marker_id: &str) -> String {
    format!(
        "printf '\\n__CP_S_{marker_id}__\\n'; {prepared_cmd}; printf '\\n__CP_E_{marker_id}:%d__\\n' $?\r"
    )
}

/// Validates a [`SendKeyRequest`] and resolves its `(log_label, raw_bytes)`.
pub fn validate_send_key_request(req: &SendKeyRequest) -> Result<(&'static str, Bytes), CoreError> {
    match req.key {
        SendKeyKind::CtrlC => Ok(("key:ctrl_c", Bytes::from_static(b"\x03"))),
        SendKeyKind::Enter => Ok(("key:enter", Bytes::from_static(b"\r"))),
        SendKeyKind::Esc => Ok(("key:esc", Bytes::from_static(b"\x1b"))),
        SendKeyKind::Raw => {
            let Some(text) = req.text.as_deref() else {
                return Err(CoreError::InvalidArgument(
                    "text is required when key is 'raw'".to_string(),
                ));
            };
            if text.is_empty() {
                return Err(CoreError::InvalidArgument(
                    "text must not be empty when key is 'raw'".to_string(),
                ));
            }
            if text.contains('\0') {
                return Err(CoreError::InvalidArgument(
                    "text must not contain NUL bytes".to_string(),
                ));
            }
            Ok(("key:raw", Bytes::copy_from_slice(text.as_bytes())))
        }
    }
}

/// Executes an [`ExecRequest`] against a board's [`WriteCoordinator`].
pub async fn execute_command_on_coordinator(
    coordinator: &WriteCoordinator,
    port: &str,
    alias: &str,
    policy: &CoordinatorPolicy,
    req: ExecRequest,
) -> Result<ExecResponse, CoreError> {
    let trimmed_cmd = validate_exec_request(&req)?;
    let timeout = Duration::from_millis(req.timeout_ms.unwrap_or(policy.default_exec_timeout_ms));

    match req.mode {
        ExecMode::ShellMarker => {
            let prepared = prepare_shell_marker_command(&trimmed_cmd)?;
            let marker_id = generate_marker_id();
            let wire = build_shell_marker_wire_command(&prepared, &marker_id);
            let start_marker = format!("__CP_S_{marker_id}__");
            let end_prefix = format!("__CP_E_{marker_id}:");

            let mut saw_start = false;
            let predicate = move |decoded: &str| -> bool {
                let normalized = normalize_newlines(decoded);
                // Check standalone `__CP_E_<id>:<i32>__` unconditionally first:
                // it can never match the echoed `printf '...%d...'` wrapper, and
                // handles >256 KB single-burst outputs that evicted `__CP_S_<id>__`.
                if find_end_marker_line(&normalized, &end_prefix, None).is_some() {
                    return true;
                }
                if !saw_start {
                    if find_start_marker_line(&normalized, &start_marker).is_some() {
                        saw_start = true;
                    } else {
                        return detect_non_posix_printf_error(&normalized);
                    }
                }
                false
            };

            let task = AgentTaskRequest::command_with_predicate(
                trimmed_cmd.clone(),
                Bytes::from(wire),
                predicate,
                None,
                timeout,
                req.if_human_active,
            );

            let outcome = coordinator.submit_agent_task(task).await?;
            Ok(build_shell_marker_response(
                port, alias, &marker_id, outcome,
            ))
        }
        ExecMode::RawLine => {
            let idle_window = Duration::from_millis(req.idle_ms.unwrap_or(policy.raw_line_idle_ms));
            let settle_window = RAW_LINE_PROMPT_SETTLE_DELAY.min(idle_window);
            let wire = format!("{trimmed_cmd}\r");

            let cmd_for_pred = trimmed_cmd.clone();
            let prompt_predicate = move |decoded: &str| -> bool {
                raw_line_has_trailing_prompt(decoded, &cmd_for_pred)
            };

            let task = AgentTaskRequest::command_with_prompt_or_idle(
                trimmed_cmd.clone(),
                Bytes::from(wire),
                prompt_predicate,
                settle_window,
                idle_window,
                timeout,
                req.if_human_active,
            );

            let outcome = coordinator.submit_agent_task(task).await?;
            Ok(build_raw_line_response(port, alias, &trimmed_cmd, outcome))
        }
    }
}

/// Sends a control key or raw text payload via a board's [`WriteCoordinator`].
pub async fn send_key_on_coordinator(
    coordinator: &WriteCoordinator,
    port: &str,
    alias: &str,
    policy: &CoordinatorPolicy,
    req: SendKeyRequest,
) -> Result<SendKeyResponse, CoreError> {
    let (label, bytes) = validate_send_key_request(&req)?;
    let timeout = Duration::from_millis(policy.default_exec_timeout_ms);
    let task = AgentTaskRequest::send_key(label, bytes, timeout, req.if_human_active);

    let outcome = coordinator.submit_agent_task(task).await?;
    Ok(match outcome {
        AgentTaskOutcome::Completed { duration_ms, .. } => SendKeyResponse {
            status: ExecStatus::Ok,
            port: port.to_string(),
            alias: alias.to_string(),
            duration_ms,
            human_state: None,
            reason: None,
            last_human_activity_ago_ms: None,
        },
        AgentTaskOutcome::Timeout { duration_ms, .. } => SendKeyResponse {
            status: ExecStatus::Timeout,
            port: port.to_string(),
            alias: alias.to_string(),
            duration_ms,
            human_state: None,
            reason: Some("timed out waiting to send key while board was busy".to_string()),
            last_human_activity_ago_ms: None,
        },
        AgentTaskOutcome::PausedByHuman {
            human_state,
            reason,
            last_human_activity_ago_ms,
            ..
        } => SendKeyResponse {
            status: ExecStatus::PausedByHuman,
            port: port.to_string(),
            alias: alias.to_string(),
            duration_ms: 0,
            human_state: Some(human_state),
            reason: Some(reason),
            last_human_activity_ago_ms: Some(last_human_activity_ago_ms),
        },
        AgentTaskOutcome::InterruptedByHuman { duration_ms, .. } => SendKeyResponse {
            status: ExecStatus::InterruptedByHuman,
            port: port.to_string(),
            alias: alias.to_string(),
            duration_ms,
            human_state: Some("human_typing".to_string()),
            reason: Some("key injection interrupted by human terminal activity".to_string()),
            last_human_activity_ago_ms: Some(0),
        },
        AgentTaskOutcome::PortOffline => SendKeyResponse {
            status: ExecStatus::PortOffline,
            port: port.to_string(),
            alias: alias.to_string(),
            duration_ms: 0,
            human_state: None,
            reason: Some(format!("serial port '{port}' is offline or reconnecting")),
            last_human_activity_ago_ms: None,
        },
        AgentTaskOutcome::Error(msg) => SendKeyResponse {
            status: ExecStatus::Error,
            port: port.to_string(),
            alias: alias.to_string(),
            duration_ms: 0,
            human_state: None,
            reason: Some(msg),
            last_human_activity_ago_ms: None,
        },
    })
}

/// Parses captured RX output from a `shell_marker` execution, extracting clean
/// stdout strictly between standalone `__CP_S_<id>__` and `__CP_E_<id>:<rc>__` lines.
#[must_use]
pub fn parse_shell_marker_output(
    raw: &str,
    marker_id: &str,
    truncated: bool,
) -> ShellMarkerParseResult {
    let normalized = normalize_newlines(raw);
    let lines: Vec<&str> = normalized.split('\n').collect();
    let start_marker = format!("__CP_S_{marker_id}__");
    let end_prefix = format!("__CP_E_{marker_id}:");

    let start_idx = lines
        .iter()
        .position(|line| strip_ansi_codes(line) == start_marker);

    if let Some(s_idx) = start_idx {
        if let Some((e_idx, exit_code)) = find_end_marker_in_lines(&lines, s_idx + 1, &end_prefix) {
            let mut body: Vec<&str> = lines[s_idx + 1..e_idx].to_vec();
            // `printf '\n__CP_E_<id>:%d__\n'` always emits one leading `\n` before the end marker.
            if body.last() == Some(&"") {
                body.pop();
            }
            return ShellMarkerParseResult::Complete {
                output: body.join("\n"),
                exit_code,
            };
        }

        // Timed out or interrupted AFTER start marker arrived: return clean post-marker output.
        let partial = lines[s_idx + 1..].join("\n");
        return ShellMarkerParseResult::Incomplete {
            partial_output: partial,
        };
    }

    // If >256 KB output evicted the start marker from the sliding tail, the end marker
    // still unambiguously terminates the command and carries the exact exit code.
    if truncated {
        if let Some((e_idx, exit_code)) = find_end_marker_in_lines(&lines, 0, &end_prefix) {
            let mut body: Vec<&str> = lines[..e_idx].to_vec();
            if body.last() == Some(&"") {
                body.pop();
            }
            return ShellMarkerParseResult::Complete {
                output: body.join("\n"),
                exit_code,
            };
        }
    }

    if detect_non_posix_printf_error(&normalized) {
        let cleaned = strip_echoed_wrapper_lines(&lines, marker_id);
        return ShellMarkerParseResult::NonPosixConsole {
            output: cleaned,
            reason: "target console rejected POSIX 'printf' (e.g. U-Boot or custom bootloader); retry with mode: \"raw_line\"".to_string(),
        };
    }

    ShellMarkerParseResult::Incomplete {
        partial_output: strip_echoed_wrapper_lines(&lines, marker_id),
    }
}

/// Cleans captured `raw_line` output by stripping the echoed command first line
/// and any trailing prompt line.
#[must_use]
pub fn clean_raw_line_output(raw: &str, trimmed_cmd: &str) -> String {
    let normalized = normalize_newlines(raw);
    let mut lines: Vec<&str> = normalized.split('\n').collect();

    if let Some(&first) = lines.first() {
        let clean_first = strip_ansi_codes(first);
        let first_trimmed = clean_first.trim();
        let is_echo = first_trimmed == trimmed_cmd
            || first_trimmed
                .strip_suffix(trimmed_cmd)
                .is_some_and(|prefix| !prefix.is_empty() && is_shell_prompt(prefix));
        if is_echo {
            lines.remove(0);
        }
    }

    // Drop trailing prompt line (and any empty lines left immediately before it).
    if let Some(&last) = lines.last() {
        if is_shell_prompt(last) {
            lines.pop();
            while lines.last().is_some_and(|l| l.is_empty()) {
                lines.pop();
            }
        }
    }

    lines.join("\n").trim_end_matches('\n').to_string()
}

/// Returns `true` when `raw` contains at least one newline (meaning the echoed
/// command line has already ended) and the trailing line matches a console prompt.
#[must_use]
pub fn raw_line_has_trailing_prompt(raw: &str, trimmed_cmd: &str) -> bool {
    let normalized = normalize_newlines(raw);
    let Some((_before, last_line)) = normalized.rsplit_once('\n') else {
        return false;
    };
    if last_line.is_empty() {
        return false;
    }
    let clean_last = strip_ansi_codes(last_line);
    if clean_last.trim() == trimmed_cmd {
        return false;
    }
    is_shell_prompt(&clean_last)
}

fn build_shell_marker_response(
    port: &str,
    alias: &str,
    marker_id: &str,
    outcome: AgentTaskOutcome,
) -> ExecResponse {
    match outcome {
        AgentTaskOutcome::Completed {
            output,
            duration_ms,
            truncated,
        } => match parse_shell_marker_output(&output, marker_id, truncated) {
            ShellMarkerParseResult::Complete { output, exit_code } => ExecResponse {
                status: ExecStatus::Ok,
                port: port.to_string(),
                alias: alias.to_string(),
                exit_code: Some(exit_code),
                duration_ms,
                output,
                truncated,
                human_state: None,
                reason: None,
                last_human_activity_ago_ms: None,
            },
            ShellMarkerParseResult::NonPosixConsole { output, reason } => ExecResponse {
                status: ExecStatus::Error,
                port: port.to_string(),
                alias: alias.to_string(),
                exit_code: None,
                duration_ms,
                output,
                truncated,
                human_state: None,
                reason: Some(reason),
                last_human_activity_ago_ms: None,
            },
            ShellMarkerParseResult::Incomplete { partial_output } => ExecResponse {
                status: ExecStatus::Error,
                port: port.to_string(),
                alias: alias.to_string(),
                exit_code: None,
                duration_ms,
                output: partial_output,
                truncated,
                human_state: None,
                reason: Some(
                    "shell_marker completion marker was missing from captured output".to_string(),
                ),
                last_human_activity_ago_ms: None,
            },
        },
        AgentTaskOutcome::Timeout {
            partial_output,
            duration_ms,
            truncated,
        } => {
            let output = match parse_shell_marker_output(&partial_output, marker_id, truncated) {
                ShellMarkerParseResult::Complete { output, .. }
                | ShellMarkerParseResult::NonPosixConsole { output, .. } => output,
                ShellMarkerParseResult::Incomplete { partial_output } => partial_output,
            };
            ExecResponse {
                status: ExecStatus::Timeout,
                port: port.to_string(),
                alias: alias.to_string(),
                exit_code: None,
                duration_ms,
                output,
                truncated,
                human_state: None,
                reason: Some(
                    "command timed out before completion marker arrived; partial output returned and queue lock released"
                        .to_string(),
                ),
                last_human_activity_ago_ms: None,
            }
        }
        AgentTaskOutcome::PausedByHuman {
            human_state,
            reason,
            last_human_activity_ago_ms,
            ..
        } => ExecResponse {
            status: ExecStatus::PausedByHuman,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms: 0,
            output: String::new(),
            truncated: false,
            human_state: Some(human_state),
            reason: Some(reason),
            last_human_activity_ago_ms: Some(last_human_activity_ago_ms),
        },
        AgentTaskOutcome::InterruptedByHuman {
            partial_output,
            duration_ms,
            truncated,
        } => {
            let output = match parse_shell_marker_output(&partial_output, marker_id, truncated) {
                ShellMarkerParseResult::Complete { output, .. }
                | ShellMarkerParseResult::NonPosixConsole { output, .. } => output,
                ShellMarkerParseResult::Incomplete { partial_output } => partial_output,
            };
            ExecResponse {
                status: ExecStatus::InterruptedByHuman,
                port: port.to_string(),
                alias: alias.to_string(),
                exit_code: None,
                duration_ms,
                output,
                truncated,
                human_state: Some("human_typing".to_string()),
                reason: Some(
                    "command wait aborted because human user began typing in a connected terminal"
                        .to_string(),
                ),
                last_human_activity_ago_ms: Some(0),
            }
        }
        AgentTaskOutcome::PortOffline => ExecResponse {
            status: ExecStatus::PortOffline,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms: 0,
            output: String::new(),
            truncated: false,
            human_state: None,
            reason: Some(format!("serial port '{port}' is offline or reconnecting")),
            last_human_activity_ago_ms: None,
        },
        AgentTaskOutcome::Error(msg) => ExecResponse {
            status: ExecStatus::Error,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms: 0,
            output: String::new(),
            truncated: false,
            human_state: None,
            reason: Some(msg),
            last_human_activity_ago_ms: None,
        },
    }
}

fn build_raw_line_response(
    port: &str,
    alias: &str,
    trimmed_cmd: &str,
    outcome: AgentTaskOutcome,
) -> ExecResponse {
    match outcome {
        AgentTaskOutcome::Completed {
            output,
            duration_ms,
            truncated,
        } => ExecResponse {
            status: ExecStatus::Ok,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms,
            output: clean_raw_line_output(&output, trimmed_cmd),
            truncated,
            human_state: None,
            reason: None,
            last_human_activity_ago_ms: None,
        },
        AgentTaskOutcome::Timeout {
            partial_output,
            duration_ms,
            truncated,
        } => ExecResponse {
            status: ExecStatus::Timeout,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms,
            output: clean_raw_line_output(&partial_output, trimmed_cmd),
            truncated,
            human_state: None,
            reason: Some(
                "raw_line command reached hard timeout; partial output returned and queue lock released"
                    .to_string(),
            ),
            last_human_activity_ago_ms: None,
        },
        AgentTaskOutcome::PausedByHuman {
            human_state,
            reason,
            last_human_activity_ago_ms,
            ..
        } => ExecResponse {
            status: ExecStatus::PausedByHuman,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms: 0,
            output: String::new(),
            truncated: false,
            human_state: Some(human_state),
            reason: Some(reason),
            last_human_activity_ago_ms: Some(last_human_activity_ago_ms),
        },
        AgentTaskOutcome::InterruptedByHuman {
            partial_output,
            duration_ms,
            truncated,
        } => ExecResponse {
            status: ExecStatus::InterruptedByHuman,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms,
            output: clean_raw_line_output(&partial_output, trimmed_cmd),
            truncated,
            human_state: Some("human_typing".to_string()),
            reason: Some(
                "command wait aborted because human user began typing in a connected terminal"
                    .to_string(),
            ),
            last_human_activity_ago_ms: Some(0),
        },
        AgentTaskOutcome::PortOffline => ExecResponse {
            status: ExecStatus::PortOffline,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms: 0,
            output: String::new(),
            truncated: false,
            human_state: None,
            reason: Some(format!("serial port '{port}' is offline or reconnecting")),
            last_human_activity_ago_ms: None,
        },
        AgentTaskOutcome::Error(msg) => ExecResponse {
            status: ExecStatus::Error,
            port: port.to_string(),
            alias: alias.to_string(),
            exit_code: None,
            duration_ms: 0,
            output: String::new(),
            truncated: false,
            human_state: None,
            reason: Some(msg),
            last_human_activity_ago_ms: None,
        },
    }
}

fn normalize_newlines(input: &str) -> String {
    input.replace("\r\n", "\n").replace('\r', "")
}

fn find_start_marker_line(normalized: &str, start_marker: &str) -> Option<usize> {
    normalized
        .split('\n')
        .position(|line| strip_ansi_codes(line) == start_marker)
}

fn find_end_marker_line(
    normalized: &str,
    end_prefix: &str,
    after_start_marker: Option<&str>,
) -> Option<(usize, i32)> {
    let lines: Vec<&str> = normalized.split('\n').collect();
    let search_from = match after_start_marker {
        Some(start_marker) => lines
            .iter()
            .position(|line| strip_ansi_codes(line) == start_marker)?
            .saturating_add(1),
        None => 0,
    };
    find_end_marker_in_lines(&lines, search_from, end_prefix)
}

fn find_end_marker_in_lines(
    lines: &[&str],
    search_from: usize,
    end_prefix: &str,
) -> Option<(usize, i32)> {
    for (idx, line) in lines.iter().enumerate().skip(search_from) {
        let clean = strip_ansi_codes(line);
        if let Some(rest) = clean.strip_prefix(end_prefix) {
            if let Some(rc_str) = rest.strip_suffix("__") {
                if let Ok(rc) = rc_str.parse::<i32>() {
                    return Some((idx, rc));
                }
            }
        }
    }
    None
}

fn detect_non_posix_printf_error(normalized: &str) -> bool {
    normalized.split('\n').any(|line| {
        let clean = strip_ansi_codes(line);
        if clean.contains("__CP_S_") || clean.contains("__CP_E_") {
            return false;
        }
        let lower = clean.to_ascii_lowercase();
        lower.contains("unknown command 'printf'") || lower.contains("unknown command \"printf\"")
    })
}

fn strip_echoed_wrapper_lines(lines: &[&str], marker_id: &str) -> String {
    let s_needle = format!("__CP_S_{marker_id}__");
    let e_needle = format!("__CP_E_{marker_id}:");
    let filtered: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| {
            let clean = strip_ansi_codes(line);
            !clean.contains(&s_needle) && !clean.contains(&e_needle)
        })
        .collect();
    filtered.join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_exec_and_send_key_requests() {
        let empty = ExecRequest {
            cmd: "   \r\n  ".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: None,
            idle_ms: None,
            if_human_active: HumanActivePolicy::Reject,
        };
        assert!(matches!(
            validate_exec_request(&empty),
            Err(CoreError::InvalidArgument(_))
        ));

        let nul = ExecRequest {
            cmd: "echo hi\0there".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: None,
            idle_ms: None,
            if_human_active: HumanActivePolicy::Reject,
        };
        assert!(matches!(
            validate_exec_request(&nul),
            Err(CoreError::InvalidArgument(_))
        ));

        let semicolon_only = prepare_shell_marker_command(" ; ; ");
        assert!(matches!(semicolon_only, Err(CoreError::InvalidArgument(_))));

        assert_eq!(
            prepare_shell_marker_command("  echo hi;  \r\n").expect("prepared"),
            "echo hi"
        );
        assert_eq!(
            prepare_shell_marker_command("echo a\necho b;").expect("multiline"),
            "{ echo a\necho b\n }"
        );
        assert_eq!(
            prepare_shell_marker_command("echo hi # trailing comment").expect("comment"),
            "{ echo hi # trailing comment\n }"
        );

        let missing_raw = SendKeyRequest {
            key: SendKeyKind::Raw,
            text: None,
            if_human_active: HumanActivePolicy::Reject,
        };
        assert!(matches!(
            validate_send_key_request(&missing_raw),
            Err(CoreError::InvalidArgument(_))
        ));

        let empty_raw = SendKeyRequest {
            key: SendKeyKind::Raw,
            text: Some(String::new()),
            if_human_active: HumanActivePolicy::Reject,
        };
        assert!(matches!(
            validate_send_key_request(&empty_raw),
            Err(CoreError::InvalidArgument(_))
        ));

        let nul_raw = SendKeyRequest {
            key: SendKeyKind::Raw,
            text: Some("abc\0def".to_string()),
            if_human_active: HumanActivePolicy::Reject,
        };
        assert!(matches!(
            validate_send_key_request(&nul_raw),
            Err(CoreError::InvalidArgument(_))
        ));
    }

    #[test]
    fn parses_shell_marker_output_cleanly_skipping_echo_and_printk() {
        let id = "a1b2c3d4";
        let raw = format!(
            "root@rv1106:~# printf '\\n__CP_S_{id}__\\n'; echo hello; printf '\\n__CP_E_{id}:%d__\\n' $?\r\n\
             [ 10.123] printk before\r\n\
             \x1b[0m__CP_S_{id}__\x1b[0m\r\n\
             hello\r\n\
             [ 10.456] printk during\r\n\
             \r\n\
             __CP_E_{id}:0__\r\n\
             root@rv1106:~# "
        );

        assert_eq!(
            parse_shell_marker_output(&raw, id, false),
            ShellMarkerParseResult::Complete {
                output: "hello\n[ 10.456] printk during".to_string(),
                exit_code: 0,
            }
        );

        // Non-zero exit code with no trailing newline from command
        let raw_nz = format!("__CP_S_{id}__\r\nnot found\r\n__CP_E_{id}:127__\r\n");
        assert_eq!(
            parse_shell_marker_output(&raw_nz, id, false),
            ShellMarkerParseResult::Complete {
                output: "not found".to_string(),
                exit_code: 127,
            }
        );
    }

    #[test]
    fn detects_uboot_unknown_printf_fast_fail() {
        let id = "deadbeef";
        let raw = format!(
            "=> printf '\\n__CP_S_{id}__\\n'; version; printf '\\n__CP_E_{id}:%d__\\n' $?\r\n\
             Unknown command 'printf' - try 'help'\r\n\
             => "
        );
        match parse_shell_marker_output(&raw, id, false) {
            ShellMarkerParseResult::NonPosixConsole { output, reason } => {
                assert!(output.contains("Unknown command 'printf'"));
                assert!(reason.contains("raw_line"));
            }
            other => panic!("expected NonPosixConsole, got {other:?}"),
        }
    }

    #[test]
    fn cleans_raw_line_echo_and_trailing_prompt() {
        let raw = "version\r\nU-Boot 2023.04 (RV1106)\r\narm-linux-gcc\r\n=> ";
        assert_eq!(
            clean_raw_line_output(raw, "version"),
            "U-Boot 2023.04 (RV1106)\narm-linux-gcc"
        );
        assert!(raw_line_has_trailing_prompt(raw, "version"));
        assert!(!raw_line_has_trailing_prompt("version", "version"));
    }
}
