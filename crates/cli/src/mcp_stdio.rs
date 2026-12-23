use std::io::{self, BufRead, Write};

use serde_json::{json, Value};

use crate::client::ComPrismClient;

const JSONRPC_SERVICE_UNAVAILABLE: i32 = -32000;

/// Runs the MCP stdio-to-HTTP bridge reading JSON-RPC lines from `stdin` and
/// writing exact single-line JSON-RPC responses to `stdout`.
///
/// All diagnostics strictly go to `stderr` so `stdout` stays pure JSON-RPC.
pub fn run_mcp_stdio(client: &ComPrismClient) -> u8 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let stderr = io::stderr();
    run_mcp_stdio_io(client, stdin.lock(), stdout.lock(), stderr.lock())
}

pub fn run_mcp_stdio_io<R, W, E>(
    client: &ComPrismClient,
    reader: R,
    mut stdout: W,
    mut stderr: E,
) -> u8
where
    R: BufRead,
    W: Write,
    E: Write,
{
    let mut session_id: Option<String> = None;

    for line_res in reader.lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(err) => {
                let _ = writeln!(stderr, "[cprism --mcp-stdio] stdin read error: {err}");
                return 1;
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req_id = extract_jsonrpc_id(trimmed);

        match client.post_mcp(trimmed, session_id.as_deref()) {
            Ok(resp) => {
                if let Some(sid) = resp.session_id {
                    session_id = Some(sid);
                }

                // Notifications (202 Accepted / 204 No Content with empty body) produce no stdout line.
                if (resp.status == 202 || resp.status == 204) && resp.body.trim().is_empty() {
                    continue;
                }

                let body_trimmed = resp.body.trim();
                if resp.status >= 400 {
                    if is_valid_jsonrpc_response(body_trimmed) {
                        if req_id.is_some() {
                            let single_line = compact_single_line(body_trimmed);
                            if writeln!(stdout, "{single_line}").is_err() || stdout.flush().is_err()
                            {
                                return 0;
                            }
                        } else {
                            let _ = writeln!(
                                stderr,
                                "[cprism --mcp-stdio] HTTP {} for notification: {body_trimmed}",
                                resp.status
                            );
                        }
                    } else {
                        let _ = writeln!(
                            stderr,
                            "[cprism --mcp-stdio] HTTP {} from {}/mcp: {}",
                            resp.status,
                            client.base_addr(),
                            body_trimmed
                        );
                        if let Some(id) = req_id {
                            let detail = if body_trimmed.is_empty() {
                                format!(
                                    "ComPrism MCP endpoint at {} returned HTTP {}",
                                    client.base_addr(),
                                    resp.status
                                )
                            } else {
                                format!(
                                    "ComPrism MCP endpoint at {} returned HTTP {}: {}",
                                    client.base_addr(),
                                    resp.status,
                                    compact_single_line(body_trimmed)
                                )
                            };
                            if write_jsonrpc_error(&mut stdout, id, &detail).is_err() {
                                return 1;
                            }
                        }
                    }
                    continue;
                }

                if body_trimmed.is_empty() {
                    continue;
                }

                let single_line = compact_single_line(body_trimmed);
                if writeln!(stdout, "{single_line}").is_err() || stdout.flush().is_err() {
                    return 0;
                }
            }
            Err(err) => {
                let _ = writeln!(stderr, "[cprism --mcp-stdio] {err}");
                if let Some(id) = req_id {
                    let msg = format!(
                        "ComPrism service is not running or unreachable at {}: {err}",
                        client.base_addr()
                    );
                    if write_jsonrpc_error(&mut stdout, id, &msg).is_err() {
                        return 1;
                    }
                }
            }
        }
    }

    0
}

fn is_valid_jsonrpc_response(raw: &str) -> bool {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    let version_ok = map
        .get("jsonrpc")
        .and_then(Value::as_str)
        .is_some_and(|v| v == "2.0");
    version_ok && (map.contains_key("result") || map.contains_key("error"))
}

fn extract_jsonrpc_id(raw_line: &str) -> Option<Value> {
    let parsed: Value = serde_json::from_str(raw_line).ok()?;
    parsed.get("id").cloned()
}

fn compact_single_line(raw: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(raw) {
        if let Ok(compact) = serde_json::to_string(&val) {
            return compact;
        }
    }
    raw.replace(['\r', '\n'], " ")
}

fn write_jsonrpc_error<W: Write>(stdout: &mut W, id: Value, message: &str) -> io::Result<()> {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": JSONRPC_SERVICE_UNAVAILABLE,
            "message": message
        }
    });
    writeln!(stdout, "{payload}")?;
    stdout.flush()
}
