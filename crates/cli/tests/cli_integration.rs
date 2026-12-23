use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

const CPRISM_BIN: &str = env!("CARGO_BIN_EXE_cprism");

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

struct MockApiServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockApiServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        listener
            .set_nonblocking(true)
            .expect("set nonblocking listener");
        let addr = listener.local_addr().expect("local addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let req_store = Arc::clone(&requests);
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        if let Some(req) = read_http_request(&mut stream) {
                            let (status, extra_headers, body) = dispatch_mock_request(&req);
                            req_store.lock().unwrap().push(req);
                            write_http_response(&mut stream, status, &extra_headers, &body);
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            addr,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockApiServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end;
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_header_end(&raw) {
            header_end = pos;
            break;
        }
    }

    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    let mut body_bytes = raw[header_end + 4..].to_vec();
    while body_bytes.len() < content_len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&chunk[..n]);
    }
    body_bytes.truncate(content_len);

    Some(RecordedRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body_bytes).to_string(),
    })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    extra_headers: &[(&str, &str)],
    body: &str,
) {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Error",
    };
    let mut resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        resp.push_str(&format!("{k}: {v}\r\n"));
    }
    resp.push_str("\r\n");
    resp.push_str(body);
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn dispatch_mock_request(
    req: &RecordedRequest,
) -> (u16, Vec<(&'static str, &'static str)>, String) {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/v1/ports") => {
            let body = json!([
                {
                    "id": "board-1",
                    "port": "COM3",
                    "alias": "RV1106-主板",
                    "friendly_name": "USB-SERIAL CH341A",
                    "enabled": true,
                    "link_state": "connected",
                    "tcp_port": 4001,
                    "human_clients": 2,
                    "coordinator_state": "idle",
                    "human_active": false,
                    "queue_depth": 0
                }
            ])
            .to_string();
            (200, vec![], body)
        }
        ("POST", "/api/v1/ports/RV1106-%E4%B8%BB%E6%9D%BF/exec") => {
            let v: Value = serde_json::from_str(&req.body).unwrap_or(json!({}));
            let cmd = v["cmd"].as_str().unwrap_or("");
            let resp = match cmd {
                "echo ok" => json!({
                    "status": "ok",
                    "port": "COM3",
                    "alias": "RV1106-主板",
                    "exit_code": 0,
                    "duration_ms": 12,
                    "output": "ok_from_board",
                    "truncated": false
                }),
                "paused_cmd" => json!({
                    "status": "paused_by_human",
                    "port": "COM3",
                    "alias": "RV1106-主板",
                    "exit_code": null,
                    "duration_ms": 0,
                    "output": "",
                    "truncated": false,
                    "human_state": "interactive_lock",
                    "reason": "human running top"
                }),
                "timeout_cmd" => json!({
                    "status": "timeout",
                    "port": "COM3",
                    "alias": "RV1106-主板",
                    "exit_code": null,
                    "duration_ms": 500,
                    "output": "partial_line",
                    "truncated": false,
                    "reason": "command timed out"
                }),
                _ => json!({
                    "status": "error",
                    "port": "COM3",
                    "alias": "RV1106-主板",
                    "exit_code": null,
                    "duration_ms": 5,
                    "output": "",
                    "truncated": false,
                    "reason": "console rejected printf"
                }),
            };
            (200, vec![], resp.to_string())
        }
        ("GET", p) if p.starts_with("/api/v1/ports/COM3/logs") => {
            let body = json!({
                "port": "COM3",
                "alias": "RV1106-主板",
                "latest_seq": 42,
                "truncated": false,
                "human_state": "idle",
                "entries": [
                    { "seq": 41, "timestamp_ms": 1000, "kind": "state_change", "text": "[State] idle" },
                    { "seq": 42, "timestamp_ms": 1001, "kind": "rx_data", "text": "kernel booted" }
                ]
            })
            .to_string();
            (200, vec![], body)
        }
        ("POST", "/api/v1/ports/COM3/exec") => {
            let v: Value = serde_json::from_str(&req.body).unwrap_or(json!({}));
            let cmd = v["cmd"].as_str().unwrap_or("");
            let resp = json!({
                "status": "ok",
                "port": "COM3",
                "alias": "RV1106-主板",
                "exit_code": 0,
                "duration_ms": 5,
                "output": format!("verbatim:{cmd}"),
                "truncated": false
            });
            (200, vec![], resp.to_string())
        }
        ("POST", "/api/v1/ports/COM3/send") => {
            let body = json!({
                "status": "ok",
                "port": "COM3",
                "alias": "RV1106-主板",
                "duration_ms": 2
            })
            .to_string();
            (200, vec![], body)
        }
        ("POST", "/mcp") => {
            let v: Value = serde_json::from_str(&req.body).unwrap_or(json!({}));
            let method = v["method"].as_str().unwrap_or("");
            if v.get("id").is_none() {
                return (202, vec![("Mcp-Session-Id", "sess-cli-123")], String::new());
            }
            let id = v["id"].clone();
            match method {
                "initialize" => (
                    200,
                    vec![("Mcp-Session-Id", "sess-cli-123")],
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2025-03-26",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "comprism", "version": "0.1.0" }
                        }
                    })
                    .to_string(),
                ),
                "tools/list" => (
                    200,
                    vec![("Mcp-Session-Id", "sess-cli-123")],
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [
                                { "name": "serial_list" },
                                { "name": "serial_exec" },
                                { "name": "serial_read" },
                                { "name": "serial_send_key" }
                            ]
                        }
                    })
                    .to_string(),
                ),
                "tools/call" => {
                    let received_sid = req
                        .headers
                        .get("mcp-session-id")
                        .cloned()
                        .unwrap_or_default();
                    (
                        200,
                        vec![("Mcp-Session-Id", "sess-cli-123")],
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [
                                    { "type": "text", "text": format!("sid={received_sid}") }
                                ],
                                "isError": false
                            }
                        })
                        .to_string(),
                    )
                }
                "trigger_403" => (
                    403,
                    vec![],
                    json!({ "error": "forbidden", "message": "disallowed Host header" })
                        .to_string(),
                ),
                "trigger_500_text" => (
                    500,
                    vec![],
                    "Internal Server Error\nsecond line".to_string(),
                ),
                _ => (
                    200,
                    vec![],
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": "method not found" }
                    })
                    .to_string(),
                ),
            }
        }
        _ => (
            404,
            vec![],
            json!({ "error": "board_not_found", "message": "not found" }).to_string(),
        ),
    }
}

#[test]
fn cli_list_exec_read_key_and_exit_codes() {
    let server = MockApiServer::start();
    let addr = server.base_url();

    // 1. list (formatted table + --json)
    let out_list = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "list"])
        .output()
        .expect("run cprism list");
    assert_eq!(out_list.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out_list.stdout);
    assert!(stdout.contains("COM3"));
    assert!(stdout.contains("RV1106-主板"));

    let out_list_json = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "list", "--json"])
        .output()
        .expect("run cprism list --json");
    assert_eq!(out_list_json.status.code(), Some(0));
    let parsed_list: Value = serde_json::from_slice(&out_list_json.stdout).expect("valid json");
    assert_eq!(parsed_list[0]["port"], "COM3");

    // 2. exec with Chinese alias -> exit 0
    let out_ok = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "exec", "RV1106-主板", "echo ok"])
        .output()
        .expect("run cprism exec ok");
    assert_eq!(out_ok.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out_ok.stdout).trim(),
        "ok_from_board"
    );

    // 3. exec paused_by_human -> exit 2 + reason on stderr
    let out_paused = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "exec", "RV1106-主板", "paused_cmd"])
        .output()
        .expect("run cprism exec paused");
    assert_eq!(out_paused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out_paused.stderr).contains("paused_by_human"));

    // 4. exec timeout -> exit 3 + partial output on stdout + detail on stderr
    let out_timeout = Command::new(CPRISM_BIN)
        .args([
            "--addr",
            &addr,
            "exec",
            "RV1106-主板",
            "timeout_cmd",
            "--timeout",
            "500",
        ])
        .output()
        .expect("run cprism exec timeout");
    assert_eq!(out_timeout.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&out_timeout.stdout).trim(),
        "partial_line"
    );
    assert!(String::from_utf8_lossy(&out_timeout.stderr).contains("timeout"));

    // 5. exec error -> exit 1
    let out_err = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "exec", "RV1106-主板", "bad_cmd"])
        .output()
        .expect("run cprism exec error");
    assert_eq!(out_err.status.code(), Some(1));

    // 6. read -> exit 0, passes query params
    let out_read = Command::new(CPRISM_BIN)
        .args([
            "--addr", &addr, "read", "COM3", "-n", "25", "--since", "10", "--events",
        ])
        .output()
        .expect("run cprism read");
    assert_eq!(out_read.status.code(), Some(0));
    let read_stdout = String::from_utf8_lossy(&out_read.stdout);
    assert!(read_stdout.contains("[State] idle"));
    assert!(read_stdout.contains("kernel booted"));

    // 7. key -> exit 0, normalizes ctrl-c -> ctrl_c
    let out_key = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "key", "COM3", "ctrl-c", "--wait"])
        .output()
        .expect("run cprism key");
    assert_eq!(out_key.status.code(), Some(0));

    // Verify exact URL encoding & payload on mock server
    let recorded = server.recorded();
    assert!(recorded
        .iter()
        .any(|r| r.path == "/api/v1/ports/RV1106-%E4%B8%BB%E6%9D%BF/exec"));
    assert!(recorded
        .iter()
        .any(|r| r.path == "/api/v1/ports/COM3/logs?lines=25&since_seq=10&filter=events"));
    let key_req = recorded
        .iter()
        .find(|r| r.path == "/api/v1/ports/COM3/send")
        .expect("key request recorded");
    let key_json: Value = serde_json::from_str(&key_req.body).expect("key json");
    assert_eq!(key_json["key"], "ctrl_c");
    assert_eq!(key_json["if_human_active"], "wait");
}

#[test]
fn cli_mcp_stdio_forwards_session_skips_notifications_and_handles_unreachable() {
    let server = MockApiServer::start();
    let addr = server.base_url();

    // 1. Live MCP stdio session: initialize -> notifications/initialized -> tools/list -> tools/call
    let mut child = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "--mcp-stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn cprism --mcp-stdio");

    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
        )
        .unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list"}}"#).unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"serial_list","arguments":{{}}}}}}"#
        )
        .unwrap();
    }

    let output = child.wait_with_output().expect("wait mcp-stdio");
    assert_eq!(output.status.code(), Some(0));
    assert!(
        output.stderr.is_empty(),
        "expected empty stderr on clean mcp-stdio, got: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout_str.lines().collect();
    // 4 inputs minus 1 notification (202 empty) = exactly 3 JSON-RPC response lines!
    assert_eq!(
        lines.len(),
        3,
        "expected 3 stdout lines (skipping notification), got: {lines:?}"
    );

    let r1: Value = serde_json::from_str(lines[0]).expect("line 1 json");
    assert_eq!(r1["id"], 1);
    assert_eq!(r1["result"]["protocolVersion"], "2025-03-26");

    let r2: Value = serde_json::from_str(lines[1]).expect("line 2 json");
    assert_eq!(r2["id"], 2);
    assert_eq!(r2["result"]["tools"].as_array().unwrap().len(), 4);

    let r3: Value = serde_json::from_str(lines[2]).expect("line 3 json");
    assert_eq!(r3["id"], 3);
    assert_eq!(
        r3["result"]["content"][0]["text"], "sid=sess-cli-123",
        "Mcp-Session-Id must be preserved across stdio requests"
    );

    // 2. Unreachable service -> valid JSON-RPC error matching request `id` on stdout, diagnostics on stderr
    let dead_listener = TcpListener::bind("127.0.0.1:0").expect("bind dead port");
    let dead_port = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);
    let dead_addr = format!("http://127.0.0.1:{dead_port}");

    let mut dead_child = Command::new(CPRISM_BIN)
        .args(["--addr", &dead_addr, "--mcp-stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn unreachable mcp-stdio");

    {
        let stdin = dead_child.stdin.as_mut().expect("stdin");
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":"req-99","method":"initialize","params":{{}}}}"#
        )
        .unwrap();
    }

    let dead_out = dead_child.wait_with_output().expect("wait dead mcp-stdio");
    assert_eq!(dead_out.status.code(), Some(0));
    let dead_stdout = String::from_utf8_lossy(&dead_out.stdout);
    let dead_lines: Vec<&str> = dead_stdout.lines().collect();
    assert_eq!(dead_lines.len(), 1);
    let err_json: Value = serde_json::from_str(dead_lines[0]).expect("valid json-rpc error");
    assert_eq!(err_json["jsonrpc"], "2.0");
    assert_eq!(err_json["id"], "req-99");
    assert!(err_json["error"]["message"]
        .as_str()
        .unwrap()
        .contains(&dead_addr));
    assert!(!dead_out.stderr.is_empty());
}

#[test]
fn cli_double_dash_and_mcp_stdio_non_jsonrpc_http_errors() {
    let server = MockApiServer::start();
    let addr = server.base_url();

    // 1. [MAJOR-4] `--` stops global flag pre-scan so remote `--help`, `--json`, `-V` pass verbatim
    let out_help_cmd = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "exec", "COM3", "--", "dmesg", "--help"])
        .output()
        .expect("exec -- dmesg --help");
    assert_eq!(out_help_cmd.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out_help_cmd.stdout).trim(),
        "verbatim:dmesg --help"
    );

    let out_json_cmd = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "exec", "COM3", "--", "app", "--json"])
        .output()
        .expect("exec -- app --json");
    assert_eq!(out_json_cmd.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out_json_cmd.stdout).trim(),
        "verbatim:app --json"
    );

    let out_key_ver = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "key", "COM3", "raw", "--", "-V"])
        .output()
        .expect("key raw -- -V");
    assert_eq!(out_key_ver.status.code(), Some(0));

    let recorded = server.recorded();
    let raw_key_req = recorded
        .iter()
        .find(|r| r.path == "/api/v1/ports/COM3/send")
        .expect("raw key request recorded");
    let raw_key_json: Value = serde_json::from_str(&raw_key_req.body).expect("raw key json");
    assert_eq!(raw_key_json["key"], "raw");
    assert_eq!(raw_key_json["text"], "-V");

    // 2. [MAJOR-6] HTTP 403 ApiErrorBody and HTTP 500 plain-text must become valid single-line JSON-RPC errors
    let mut child = Command::new(CPRISM_BIN)
        .args(["--addr", &addr, "--mcp-stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mcp-stdio for http errors");

    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":403,"method":"trigger_403"}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":"err-500","method":"trigger_500_text"}}"#
        )
        .unwrap();
    }

    let err_out = child.wait_with_output().expect("wait mcp-stdio http err");
    assert_eq!(err_out.status.code(), Some(0));
    let stdout_str = String::from_utf8_lossy(&err_out.stdout);
    let lines: Vec<&str> = stdout_str.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "expected exactly 2 single-line JSON-RPC error responses, got: {lines:?}"
    );

    let e403: Value = serde_json::from_str(lines[0]).expect("valid json-rpc for 403");
    assert_eq!(e403["jsonrpc"], "2.0");
    assert_eq!(e403["id"], 403);
    assert!(e403["error"]["message"].as_str().unwrap().contains("403"));

    let e500: Value = serde_json::from_str(lines[1]).expect("valid json-rpc for 500");
    assert_eq!(e500["jsonrpc"], "2.0");
    assert_eq!(e500["id"], "err-500");
    assert!(e500["error"]["message"].as_str().unwrap().contains("500"));

    let stderr_str = String::from_utf8_lossy(&err_out.stderr);
    assert!(stderr_str.contains("HTTP 403"));
    assert!(stderr_str.contains("HTTP 500"));
}
