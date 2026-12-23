use std::collections::HashMap;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use comprism_core::api_server::{
    start_api_server, BoardStatusDto, LogsResponseDto, MCP_PROTOCOL_VERSION,
};
use comprism_core::config::{
    AppConfig, BoardConfig, BufferPolicy, ConfigStore, CoordinatorPolicy, SerialParams,
};
use comprism_core::coordinator::{
    ExecMode, ExecRequest, ExecResponse, ExecStatus, SendKeyResponse,
};
use comprism_core::serial::{
    DetectedPortInfo, HotplugEvent, HotplugWatcher, PortLinkState, ReconnectPolicy,
    SerialPortProvider, SerialTransport,
};
use comprism_core::session::{LogKind, SessionManager};
use comprism_core::{ComPrismEngine, CoreError};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, Notify};
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// Reusable Mock Serial Infrastructure
// ---------------------------------------------------------------------------

struct DuplexReader(tokio::io::ReadHalf<DuplexStream>);
impl AsyncRead for DuplexReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

struct DuplexWriter(tokio::io::WriteHalf<DuplexStream>);
impl AsyncWrite for DuplexWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

struct MockTransport(DuplexStream);
impl SerialTransport for MockTransport {
    type Reader = DuplexReader;
    type Writer = DuplexWriter;

    fn split(self) -> (Self::Reader, Self::Writer) {
        let (r, w) = tokio::io::split(self.0);
        (DuplexReader(r), DuplexWriter(w))
    }
}

struct MockProvider {
    peers: Mutex<Vec<(String, DuplexStream)>>,
    peer_notify: Notify,
    detected: Mutex<Vec<DetectedPortInfo>>,
}

impl MockProvider {
    fn new() -> Self {
        Self {
            peers: Mutex::new(Vec::new()),
            peer_notify: Notify::new(),
            detected: Mutex::new(Vec::new()),
        }
    }

    async fn take_peer(&self, port: &str) -> DuplexStream {
        loop {
            {
                let mut guard = self.peers.lock();
                if let Some(pos) = guard.iter().position(|(p, _)| p.eq_ignore_ascii_case(port)) {
                    return guard.remove(pos).1;
                }
            }
            self.peer_notify.notified().await;
        }
    }
}

impl SerialPortProvider for MockProvider {
    type Transport = MockTransport;

    fn list_ports(&self) -> Result<Vec<DetectedPortInfo>, CoreError> {
        Ok(self.detected.lock().clone())
    }

    fn open(&self, port_name: &str, _params: &SerialParams) -> Result<Self::Transport, CoreError> {
        let (host_end, board_end) = tokio::io::duplex(64 * 1024);
        self.peers.lock().push((port_name.to_string(), board_end));
        self.peer_notify.notify_waiters();
        Ok(MockTransport(host_end))
    }
}

struct MockHotplug {
    tx: broadcast::Sender<HotplugEvent>,
}

impl MockHotplug {
    fn new() -> Self {
        let (tx, _) = broadcast::channel(16);
        Self { tx }
    }
}

impl HotplugWatcher for MockHotplug {
    fn subscribe(&self) -> broadcast::Receiver<HotplugEvent> {
        self.tx.subscribe()
    }
}

// ---------------------------------------------------------------------------
// Minimal Raw HTTP/1.1 Test Client (supports custom Host / Origin headers)
// ---------------------------------------------------------------------------

struct RawHttpResponse {
    status: u16,
    headers: HashMap<String, String>,
    body: String,
}

async fn send_raw_http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&str>,
) -> RawHttpResponse {
    let mut stream = TcpStream::connect(addr).await.expect("connect api server");
    let has_host = extra_headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("host"));
    let body_bytes = body.map(str::as_bytes).unwrap_or(&[]);

    let mut req = format!("{method} {path} HTTP/1.1\r\n");
    if !has_host {
        req.push_str(&format!("Host: 127.0.0.1:{}\r\n", addr.port()));
    }
    req.push_str("Connection: close\r\n");
    if body.is_some() {
        req.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    }
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .expect("write http headers");
    if !body_bytes.is_empty() {
        stream.write_all(body_bytes).await.expect("write http body");
    }
    stream.flush().await.expect("flush http request");

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .expect("read http response");
    let text = String::from_utf8(raw).expect("valid utf8 http response");
    let (head, body_part) = text
        .split_once("\r\n\r\n")
        .expect("http header/body separator");

    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("numeric status");

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let decoded_body = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        decode_chunked_body(body_part)
    } else {
        body_part.to_string()
    };

    RawHttpResponse {
        status,
        headers,
        body: decoded_body,
    }
}

fn decode_chunked_body(mut input: &str) -> String {
    let mut out = String::new();
    while let Some((size_hex, rest)) = input.split_once("\r\n") {
        let size = usize::from_str_radix(size_hex.trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        if rest.len() < size {
            out.push_str(rest);
            break;
        }
        out.push_str(&rest[..size]);
        input = rest[size..].strip_prefix("\r\n").unwrap_or(&rest[size..]);
    }
    out
}

async fn wait_for_connected(session: &comprism_core::session::BoardSession, timeout: Duration) {
    let deadline = tokio::time::Instant::now() + timeout;
    while session.status().link_state != PortLinkState::Connected {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for board session to connect"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------------------------------------------------------------------------
// Simulated Embedded Linux Shell Peer (handles shell_marker, delays, printk, top)
// ---------------------------------------------------------------------------

fn spawn_mock_linux_shell(
    mut peer: DuplexStream,
    recorded_tx: Arc<Mutex<Vec<u8>>>,
    stop: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        let mut line_buf = String::new();
        let mut in_top = false;
        let mut top_interval = tokio::time::interval(Duration::from_millis(80));
        let mut top_tick: u32 = 0;

        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = top_interval.tick(), if in_top => {
                    top_tick += 1;
                    let frame = format!(
                        "\x1b[H\x1b[JMem: {}K used, 85320K free\r\nPID  PPID USER STAT COMMAND\r\n  1     0 root S    /sbin/init\r\n",
                        42000 + top_tick * 10
                    );
                    if peer.write_all(frame.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = peer.flush().await;
                }
                read_res = peer.read(&mut buf) => {
                    let Ok(n) = read_res else { break };
                    if n == 0 {
                        break;
                    }
                    let chunk = &buf[..n];
                    recorded_tx.lock().extend_from_slice(chunk);

                    if in_top {
                        if chunk.contains(&b'q') || chunk.contains(&0x03) {
                            in_top = false;
                            let _ = peer.write_all(b"\r\nroot@rv1106:~# ").await;
                            let _ = peer.flush().await;
                        }
                        continue;
                    }

                    for &b in chunk {
                        if b == b'\r' {
                            let cmd = line_buf.trim().to_string();
                            line_buf.clear();
                            if cmd.is_empty() {
                                let _ = peer.write_all(b"\r\nroot@rv1106:~# ").await;
                                let _ = peer.flush().await;
                                continue;
                            }

                            if cmd == "top" {
                                in_top = true;
                                let _ = peer.write_all(b"top\r\n\x1b[H\x1b[JMem: 42000K used, 85320K free\r\n").await;
                                let _ = peer.flush().await;
                                continue;
                            }

                            // Echo the full received command line just like a real UART TTY
                            let echo = format!("root@rv1106:~# {cmd}\r\n");
                            let _ = peer.write_all(echo.as_bytes()).await;

                            if let Some((marker_id, inner_cmd)) = parse_wrapped_cmd(&cmd) {
                                let (out, rc, delay_ms, pre_printk, post_printk) =
                                    simulate_linux_command(&inner_cmd);
                                if pre_printk {
                                    let _ = peer
                                        .write_all(b"[ 10.100] printk: irq before marker\r\n")
                                        .await;
                                }
                                let start_str = format!("\r\n__CP_S_{marker_id}__\r\n");
                                let _ = peer.write_all(start_str.as_bytes()).await;
                                let _ = peer.flush().await;

                                if delay_ms > 0 {
                                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                                }

                                if !out.is_empty() {
                                    let _ = peer.write_all(out.as_bytes()).await;
                                }
                                let end_str = format!("\r\n__CP_E_{marker_id}:{rc}__\r\n");
                                let _ = peer.write_all(end_str.as_bytes()).await;
                                if post_printk {
                                    let _ = peer
                                        .write_all(b"[ 10.900] printk: irq after marker\r\n")
                                        .await;
                                }
                                let _ = peer.write_all(b"root@rv1106:~# ").await;
                                let _ = peer.flush().await;
                            } else {
                                let resp = format!("raw_ok:{cmd}\r\nroot@rv1106:~# ");
                                let _ = peer.write_all(resp.as_bytes()).await;
                                let _ = peer.flush().await;
                            }
                        } else if b != 0x03 {
                            line_buf.push(b as char);
                        }
                    }
                }
            }
        }
    })
}

fn parse_wrapped_cmd(cmd: &str) -> Option<(String, String)> {
    let prefix = "printf '\\n__CP_S_";
    let rest = cmd.strip_prefix(prefix)?;
    let (marker_id, after_id) = rest.split_once("__\\n'; ")?;
    let end_suffix = format!("; printf '\\n__CP_E_{marker_id}:%d__\\n' $?");
    let inner = after_id.strip_suffix(&end_suffix)?;
    Some((marker_id.to_string(), inner.to_string()))
}

fn simulate_linux_command(inner: &str) -> (String, i32, u64, bool, bool) {
    let trimmed = inner.trim();
    if trimmed == "false" {
        return (String::new(), 1, 0, false, false);
    }
    if trimmed == "not_a_cmd" {
        return (
            "sh: not_a_cmd: not found\r\n".to_string(),
            127,
            0,
            false,
            false,
        );
    }
    if trimmed == "printk_test" {
        return (
            "cmd_line_1\r\n[ 10.500] printk: mid-exec\r\ncmd_line_2\r\n".to_string(),
            0,
            5,
            true,
            true,
        );
    }
    if let Some(rest) = trimmed.strip_prefix("sleep_echo ") {
        let mut parts = rest.splitn(2, ' ');
        let delay: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(10);
        let msg = parts.next().unwrap_or("");
        return (format!("{msg}\r\n"), 0, delay, false, false);
    }
    if let Some(rest) = trimmed.strip_prefix("fail_code ") {
        let mut parts = rest.splitn(2, ' ');
        let rc: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
        let msg = parts.next().unwrap_or("");
        return (format!("{msg}\r\n"), rc, 5, false, false);
    }
    if let Some(rest) = trimmed.strip_prefix("echo ") {
        if let Some((left, right)) = rest.split_once(" | tr a-z A-Z") {
            let _ = right;
            return (
                format!("{}\r\n", left.trim().to_ascii_uppercase()),
                0,
                0,
                false,
                false,
            );
        }
        return (format!("{}\r\n", rest.trim()), 0, 0, false, false);
    }
    if trimmed.starts_with("{ ") && trimmed.ends_with('}') {
        let inner_block = trimmed
            .trim_start_matches("{ ")
            .trim_end_matches('}')
            .trim();
        let mut out = String::new();
        for line in inner_block.lines() {
            // Strip POSIX `#` comments just like sh/ash/bash
            let code_part = line.split('#').next().unwrap_or("").trim();
            if let Some(val) = code_part.strip_prefix("echo ") {
                out.push_str(val.trim());
                out.push_str("\r\n");
            }
        }
        return (out, 0, 0, false, false);
    }
    (format!("exec:{trimmed}\r\n"), 0, 0, false, false)
}

// ---------------------------------------------------------------------------
// Test 1: shell_marker mode (rc=0, rc=127, printk, trailing ;, pipe, multiline, U-Boot fast fail)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn shell_marker_cases_and_uboot_fast_fail() {
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());
    let manager = Arc::new(SessionManager::with_policies(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        ReconnectPolicy::default(),
        64,
    ));

    let board_linux = BoardConfig::new("RV1106-主板", "COM3", 0);
    let sess_linux = manager
        .start_board(board_linux)
        .await
        .expect("start linux board");
    let peer_linux = provider.take_peer("COM3").await;
    wait_for_connected(&sess_linux, Duration::from_secs(2)).await;

    let stop = CancellationToken::new();
    let recorded_tx = Arc::new(Mutex::new(Vec::new()));
    let _shell = spawn_mock_linux_shell(peer_linux, Arc::clone(&recorded_tx), stop.clone());

    // 1. rc=0
    let r0 = sess_linux
        .exec_command(ExecRequest {
            cmd: "echo hello".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(3000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec rc=0");
    assert_eq!(r0.status, ExecStatus::Ok);
    assert_eq!(r0.exit_code, Some(0));
    assert_eq!(r0.output, "hello");

    // 2. non-zero rc=127
    let r127 = sess_linux
        .exec_command(ExecRequest {
            cmd: "not_a_cmd".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(3000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec rc=127");
    assert_eq!(r127.status, ExecStatus::Ok);
    assert_eq!(r127.exit_code, Some(127));
    assert_eq!(r127.output, "sh: not_a_cmd: not found");

    // 3. interleaved printk (before/after excluded, mid-exec preserved cleanly)
    let r_printk = sess_linux
        .exec_command(ExecRequest {
            cmd: "printk_test".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(3000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec printk");
    assert_eq!(r_printk.status, ExecStatus::Ok);
    assert_eq!(r_printk.exit_code, Some(0));
    assert!(!r_printk.output.contains("irq before marker"));
    assert!(!r_printk.output.contains("irq after marker"));
    assert!(r_printk.output.contains("cmd_line_1"));
    assert!(r_printk.output.contains("printk: mid-exec"));
    assert!(r_printk.output.contains("cmd_line_2"));

    // 4. trailing semicolon stripped cleanly
    let r_semi = sess_linux
        .exec_command(ExecRequest {
            cmd: "echo trail_ok;  ".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(3000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec trailing semicolon");
    assert_eq!(r_semi.status, ExecStatus::Ok);
    assert_eq!(r_semi.exit_code, Some(0));
    assert_eq!(r_semi.output, "trail_ok");

    // 5. piped command
    let r_pipe = sess_linux
        .exec_command(ExecRequest {
            cmd: "echo alpha | tr a-z A-Z".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(3000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec pipe");
    assert_eq!(r_pipe.status, ExecStatus::Ok);
    assert_eq!(r_pipe.output, "ALPHA");

    // 6. multi-line command
    let r_multi = sess_linux
        .exec_command(ExecRequest {
            cmd: "echo line_one\necho line_two;".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(3000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec multiline");
    assert_eq!(r_multi.status, ExecStatus::Ok);
    assert_eq!(r_multi.exit_code, Some(0));
    assert_eq!(r_multi.output, "line_one\nline_two");

    // 6b. single-line command containing `#` comment (must wrap in `{ ...\n }` so end marker runs!)
    let r_comment = sess_linux
        .exec_command(ExecRequest {
            cmd: "echo hi # trailing shell comment".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(3000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec trailing comment");
    assert_eq!(r_comment.status, ExecStatus::Ok);
    assert_eq!(r_comment.exit_code, Some(0));
    assert_eq!(r_comment.output, "hi");

    // 7. U-Boot `Unknown command 'printf'` fast fail (must NOT wait full 8000ms timeout!)
    let board_uboot = BoardConfig::new("UBoot-Board", "COM4", 0);
    let sess_uboot = manager
        .start_board(board_uboot)
        .await
        .expect("start uboot board");
    let mut peer_uboot = provider.take_peer("COM4").await;
    wait_for_connected(&sess_uboot, Duration::from_secs(2)).await;

    let uboot_stop = stop.clone();
    let uboot_task = tokio::spawn(async move {
        let mut b = [0u8; 2048];
        let mut acc = String::new();
        loop {
            tokio::select! {
                _ = uboot_stop.cancelled() => break,
                res = peer_uboot.read(&mut b) => {
                    let Ok(n) = res else { break };
                    if n == 0 {
                        break;
                    }
                    acc.push_str(&String::from_utf8_lossy(&b[..n]));
                    if acc.contains('\r') {
                        let line = acc.trim().to_string();
                        acc.clear();
                        let resp = format!("=> {line}\r\nUnknown command 'printf' - try 'help'\r\n=> ");
                        let _ = peer_uboot.write_all(resp.as_bytes()).await;
                        let _ = peer_uboot.flush().await;
                    }
                }
            }
        }
    });

    let started = tokio::time::Instant::now();
    let r_uboot = sess_uboot
        .exec_command(ExecRequest {
            cmd: "version".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(8000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec uboot fast fail");
    let elapsed = started.elapsed();

    assert_eq!(r_uboot.status, ExecStatus::Error);
    assert_eq!(r_uboot.exit_code, None);
    assert!(
        r_uboot.reason.as_deref().unwrap_or("").contains("raw_line"),
        "expected raw_line recommendation in reason, got {:?}",
        r_uboot.reason
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "expected fast fail well before 8s timeout, took {elapsed:?}"
    );

    stop.cancel();
    let _ = uboot_task.await;
    manager.shutdown_all().await;
}

// ---------------------------------------------------------------------------
// Test 2: raw_line mode (prompt convergence, idle convergence, echo strip, timeout no-0x03)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn raw_line_prompt_idle_and_timeout_without_ctrl_c() {
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());
    let manager = Arc::new(SessionManager::new(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
    ));

    let board = BoardConfig::new("UBoot-Raw", "COM5", 0);
    let session = manager.start_board(board).await.expect("start board");
    let mut peer = provider.take_peer("COM5").await;
    wait_for_connected(&session, Duration::from_secs(2)).await;

    let tx_log = Arc::new(Mutex::new(Vec::<u8>::new()));
    let tx_log_clone = Arc::clone(&tx_log);
    let stop = CancellationToken::new();
    let stop_clone = stop.clone();

    let peer_task = tokio::spawn(async move {
        let mut buf = [0u8; 1024];
        let mut line = String::new();
        loop {
            tokio::select! {
                _ = stop_clone.cancelled() => break,
                res = peer.read(&mut buf) => {
                    let Ok(n) = res else { break };
                    if n == 0 {
                        break;
                    }
                    tx_log_clone.lock().extend_from_slice(&buf[..n]);
                    for &b in &buf[..n] {
                        if b == b'\r' {
                            let cmd = line.trim().to_string();
                            line.clear();
                            match cmd.as_str() {
                                "version" => {
                                    let _ = peer
                                        .write_all(b"version\r\nU-Boot 2023.04 (RV1106)\r\n=> ")
                                        .await;
                                    let _ = peer.flush().await;
                                }
                                "custom_no_prompt" => {
                                    let _ = peer
                                        .write_all(b"custom_no_prompt\r\nstatus: OK (no prompt)")
                                        .await;
                                    let _ = peer.flush().await;
                                }
                                "forever_stream" => {
                                    let _ = peer
                                        .write_all(b"forever_stream\r\nstreaming line 1\r\n")
                                        .await;
                                    let _ = peer.flush().await;
                                    for i in 2..=6 {
                                        tokio::time::sleep(Duration::from_millis(60)).await;
                                        let msg = format!("streaming line {i}\r\n");
                                        let _ = peer.write_all(msg.as_bytes()).await;
                                        let _ = peer.flush().await;
                                    }
                                }
                                "after_timeout" => {
                                    let _ = peer
                                        .write_all(b"after_timeout\r\nrecovered_raw\r\n=> ")
                                        .await;
                                    let _ = peer.flush().await;
                                }
                                _ => {}
                            }
                        } else {
                            line.push(b as char);
                        }
                    }
                }
            }
        }
    });

    // 1. Prompt convergence (`=> `) settles quickly even with large `idle_ms`
    let t0 = tokio::time::Instant::now();
    let r_prompt = session
        .exec_command(ExecRequest {
            cmd: "version".to_string(),
            mode: ExecMode::RawLine,
            timeout_ms: Some(5000),
            idle_ms: Some(1500),
            if_human_active: Default::default(),
        })
        .await
        .expect("raw_line prompt");
    assert_eq!(r_prompt.status, ExecStatus::Ok);
    assert_eq!(r_prompt.exit_code, None);
    assert_eq!(r_prompt.output, "U-Boot 2023.04 (RV1106)");
    assert!(
        t0.elapsed() < Duration::from_millis(800),
        "expected fast prompt settle (~80ms), took {:?}",
        t0.elapsed()
    );

    // 2. Idle-window convergence when console prints no prompt
    let r_idle = session
        .exec_command(ExecRequest {
            cmd: "custom_no_prompt".to_string(),
            mode: ExecMode::RawLine,
            timeout_ms: Some(3000),
            idle_ms: Some(180),
            if_human_active: Default::default(),
        })
        .await
        .expect("raw_line idle");
    assert_eq!(r_idle.status, ExecStatus::Ok);
    assert_eq!(r_idle.output, "status: OK (no prompt)");

    // 3. Hard timeout returns partial output, NEVER injects 0x03, and releases queue lock
    let r_timeout = session
        .exec_command(ExecRequest {
            cmd: "forever_stream".to_string(),
            mode: ExecMode::RawLine,
            timeout_ms: Some(180),
            idle_ms: Some(500),
            if_human_active: Default::default(),
        })
        .await
        .expect("raw_line timeout");
    assert_eq!(r_timeout.status, ExecStatus::Timeout);
    assert!(r_timeout.output.contains("streaming line 1"));
    assert!(
        !tx_log.lock().contains(&0x03),
        "timeout MUST NEVER inject Ctrl+C (0x03)"
    );

    // Wait briefly for mock loop to finish writing and verify queue lock is released
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r_next = session
        .exec_command(ExecRequest {
            cmd: "after_timeout".to_string(),
            mode: ExecMode::RawLine,
            timeout_ms: Some(3000),
            idle_ms: Some(500),
            if_human_active: Default::default(),
        })
        .await
        .expect("exec after timeout");
    assert_eq!(r_next.status, ExecStatus::Ok);
    assert_eq!(r_next.output, "recovered_raw");

    stop.cancel();
    let _ = peer_task.await;
    manager.shutdown_all().await;
}

// ---------------------------------------------------------------------------
// Test 3: All 5 HTTP API endpoints + Chinese alias + Host/Origin 403 + 404/400
// ---------------------------------------------------------------------------

#[tokio::test]
async fn http_api_endpoints_chinese_alias_and_security_middleware() {
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());
    let manager = Arc::new(SessionManager::new(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
    ));

    let mut board = BoardConfig::new("RV1106-主板", "COM3", 0);
    board.hardware_hint = Some("USB-SERIAL CH341A".to_string());
    let session = manager.start_board(board).await.expect("start board");
    let peer = provider.take_peer("COM3").await;
    wait_for_connected(&session, Duration::from_secs(2)).await;

    // Also register a stopped board so GET /api/v1/ports lists both running & stopped.
    let mut stopped_board = BoardConfig::new("RV1106-副板", "COM8", 4008);
    stopped_board.enabled = false;
    manager.register_stopped_board(stopped_board);

    let stop = CancellationToken::new();
    let recorded_tx = Arc::new(Mutex::new(Vec::new()));
    let _shell = spawn_mock_linux_shell(peer, Arc::clone(&recorded_tx), stop.clone());

    let api_parent = CancellationToken::new();
    let api_handle = start_api_server(0, Arc::clone(&manager), &api_parent)
        .await
        .expect("start api server");
    let addr = api_handle.local_addr();

    // 1. GET /health
    let health = send_raw_http(addr, "GET", "/health", &[], None).await;
    assert_eq!(health.status, 200);
    let health_json: Value = serde_json::from_str(&health.body).expect("health json");
    assert_eq!(health_json["status"], "ok");
    assert_eq!(health_json["version"], env!("CARGO_PKG_VERSION"));

    // 2. Host DNS-rebinding rejection (403)
    let bad_host = send_raw_http(
        addr,
        "GET",
        "/health",
        &[("Host", "attacker.evil.com:4000")],
        None,
    )
    .await;
    assert_eq!(bad_host.status, 403);

    let trick_host = send_raw_http(
        addr,
        "GET",
        "/health",
        &[("Host", "127.0.0.1.evil.com")],
        None,
    )
    .await;
    assert_eq!(trick_host.status, 403);

    // 3. Cross-site Origin rejection (403) vs Tauri allowlisted Origin (200)
    let bad_origin = send_raw_http(
        addr,
        "GET",
        "/api/v1/ports",
        &[("Origin", "https://evil.example")],
        None,
    )
    .await;
    assert_eq!(bad_origin.status, 403);

    let tauri_origin = send_raw_http(
        addr,
        "GET",
        "/api/v1/ports",
        &[("Origin", "http://tauri.localhost")],
        None,
    )
    .await;
    assert_eq!(tauri_origin.status, 200);
    let ports: Vec<BoardStatusDto> = serde_json::from_str(&tauri_origin.body).expect("ports dto");
    assert_eq!(ports.len(), 2);
    let main_board = ports
        .iter()
        .find(|p| p.port == "COM3")
        .expect("COM3 present");
    assert_eq!(main_board.alias, "RV1106-主板");
    assert_eq!(
        main_board.friendly_name.as_deref(),
        Some("USB-SERIAL CH341A")
    );
    assert!(main_board.enabled);
    assert_eq!(main_board.link_state, PortLinkState::Connected);

    // 4. POST /api/v1/ports/{target}/exec with Chinese URL-encoded alias (`RV1106-主板`)
    let encoded_alias = "RV1106-%E4%B8%BB%E6%9D%BF";
    let exec_resp = send_raw_http(
        addr,
        "POST",
        &format!("/api/v1/ports/{encoded_alias}/exec"),
        &[("Content-Type", "application/json")],
        Some(r#"{"cmd":"echo chinese_alias_ok","mode":"shell_marker"}"#),
    )
    .await;
    assert_eq!(exec_resp.status, 200);
    let exec_dto: ExecResponse = serde_json::from_str(&exec_resp.body).expect("exec dto");
    assert_eq!(exec_dto.status, ExecStatus::Ok);
    assert_eq!(exec_dto.port, "COM3");
    assert_eq!(exec_dto.alias, "RV1106-主板");
    assert_eq!(exec_dto.exit_code, Some(0));
    assert_eq!(exec_dto.output, "chinese_alias_ok");

    // 5. GET /api/v1/ports/{target}/status (case-insensitive `com3`)
    let status_resp = send_raw_http(addr, "GET", "/api/v1/ports/com3/status", &[], None).await;
    assert_eq!(status_resp.status, 200);
    let status_dto: BoardStatusDto = serde_json::from_str(&status_resp.body).expect("status dto");
    assert_eq!(status_dto.port, "COM3");
    assert_eq!(status_dto.coordinator_state, "idle");
    assert!(!status_dto.human_active);

    // 6. GET /api/v1/ports/{target}/logs (all vs events + since_seq)
    let logs_all = send_raw_http(
        addr,
        "GET",
        &format!("/api/v1/ports/{encoded_alias}/logs?lines=50&since_seq=0&filter=all"),
        &[],
        None,
    )
    .await;
    assert_eq!(logs_all.status, 200);
    let logs_all_dto: LogsResponseDto = serde_json::from_str(&logs_all.body).expect("logs all");
    assert!(!logs_all_dto.entries.is_empty());
    assert!(logs_all_dto
        .entries
        .iter()
        .any(|e| e.kind == LogKind::RxData));

    let logs_events = send_raw_http(
        addr,
        "GET",
        &format!("/api/v1/ports/{encoded_alias}/logs?lines=50&filter=events"),
        &[],
        None,
    )
    .await;
    assert_eq!(logs_events.status, 200);
    let logs_events_dto: LogsResponseDto =
        serde_json::from_str(&logs_events.body).expect("logs events");
    assert!(!logs_events_dto.entries.is_empty());
    assert!(
        logs_events_dto
            .entries
            .iter()
            .all(|e| e.kind != LogKind::RxData),
        "filter=events must exclude RxData entries"
    );

    // 7. POST /api/v1/ports/{target}/send (ctrl_c + raw)
    recorded_tx.lock().clear();
    let send_ctrl_c = send_raw_http(
        addr,
        "POST",
        "/api/v1/ports/COM3/send",
        &[("Content-Type", "application/json")],
        Some(r#"{"key":"ctrl_c"}"#),
    )
    .await;
    assert_eq!(send_ctrl_c.status, 200);
    let send_dto: SendKeyResponse = serde_json::from_str(&send_ctrl_c.body).expect("send dto");
    assert_eq!(send_dto.status, ExecStatus::Ok);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(recorded_tx.lock().contains(&0x03));

    // 8. 404 & 400 validation checks
    let not_found = send_raw_http(addr, "GET", "/api/v1/ports/COM99/status", &[], None).await;
    assert_eq!(not_found.status, 404);

    let bad_exec = send_raw_http(
        addr,
        "POST",
        "/api/v1/ports/COM3/exec",
        &[("Content-Type", "application/json")],
        Some(r#"{"cmd":"   "}"#),
    )
    .await;
    assert_eq!(bad_exec.status, 400);

    let bad_send = send_raw_http(
        addr,
        "POST",
        "/api/v1/ports/COM3/send",
        &[("Content-Type", "application/json")],
        Some(r#"{"key":"raw"}"#),
    )
    .await;
    assert_eq!(bad_send.status, 400);

    // Verify shutting down ApiServerHandle does NOT cancel parent token
    api_handle.shutdown().await;
    assert!(!api_parent.is_cancelled());
    stop.cancel();
    manager.shutdown_all().await;
}

// ---------------------------------------------------------------------------
// Test 4: MCP Streamable HTTP Lifecycle + All 4 Tools
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mcp_streamable_http_lifecycle_and_all_four_tools() {
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());
    let manager = Arc::new(SessionManager::new(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
    ));

    let board = BoardConfig::new("RV1106-主板", "COM3", 0);
    let session = manager.start_board(board).await.expect("start board");
    let peer = provider.take_peer("COM3").await;
    wait_for_connected(&session, Duration::from_secs(2)).await;

    let stop = CancellationToken::new();
    let recorded_tx = Arc::new(Mutex::new(Vec::new()));
    let _shell = spawn_mock_linux_shell(peer, Arc::clone(&recorded_tx), stop.clone());

    let parent = CancellationToken::new();
    let api_handle = start_api_server(0, Arc::clone(&manager), &parent)
        .await
        .expect("start api");
    let addr = api_handle.local_addr();

    // GET /mcp -> 405 Method Not Allowed
    let get_mcp = send_raw_http(addr, "GET", "/mcp", &[], None).await;
    assert_eq!(get_mcp.status, 405);

    // 1. initialize
    let init_resp = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json")],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#),
    )
    .await;
    assert_eq!(init_resp.status, 200);
    let session_id = init_resp
        .headers
        .get("mcp-session-id")
        .cloned()
        .expect("Mcp-Session-Id header");
    let init_json: Value = serde_json::from_str(&init_resp.body).expect("init json");
    assert_eq!(init_json["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
    assert_eq!(init_json["result"]["serverInfo"]["name"], "comprism");

    // 2. notifications/initialized -> 202 Accepted empty body
    let notif_resp = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
        ],
        Some(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
    )
    .await;
    assert_eq!(notif_resp.status, 202);
    assert!(notif_resp.body.is_empty());

    // 3. ping
    let ping_resp = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
        ],
        Some(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#),
    )
    .await;
    assert_eq!(ping_resp.status, 200);
    let ping_json: Value = serde_json::from_str(&ping_resp.body).expect("ping json");
    assert_eq!(ping_json["result"], json!({}));

    // 4. tools/list -> 4 tools
    let list_tools_resp = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
        ],
        Some(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#),
    )
    .await;
    assert_eq!(list_tools_resp.status, 200);
    let tools_json: Value = serde_json::from_str(&list_tools_resp.body).expect("tools json");
    let tool_names: Vec<&str> = tools_json["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        tool_names,
        vec![
            "serial_list",
            "serial_exec",
            "serial_read",
            "serial_send_key"
        ]
    );

    // 5. tools/call: serial_list
    let call_list = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
        ],
        Some(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"serial_list","arguments":{}}}"#,
        ),
    )
    .await;
    assert_eq!(call_list.status, 200);
    let call_list_json: Value = serde_json::from_str(&call_list.body).expect("serial_list json");
    assert_eq!(call_list_json["result"]["isError"], false);
    let list_text = call_list_json["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(list_text.contains("RV1106-主板"));

    // 6. tools/call: serial_exec
    let call_exec = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
        ],
        Some(
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"serial_exec","arguments":{"target":"RV1106-主板","cmd":"echo mcp_hello"}}}"#,
        ),
    )
    .await;
    assert_eq!(call_exec.status, 200);
    let call_exec_json: Value = serde_json::from_str(&call_exec.body).expect("serial_exec json");
    assert_eq!(call_exec_json["result"]["isError"], false);
    let exec_payload: ExecResponse = serde_json::from_str(
        call_exec_json["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .expect("embedded ExecResponse");
    assert_eq!(exec_payload.status, ExecStatus::Ok);
    assert_eq!(exec_payload.exit_code, Some(0));
    assert_eq!(exec_payload.output, "mcp_hello");

    // 7. tools/call: serial_read
    let call_read = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
        ],
        Some(
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"serial_read","arguments":{"target":"COM3","lines":20}}}"#,
        ),
    )
    .await;
    assert_eq!(call_read.status, 200);
    let call_read_json: Value = serde_json::from_str(&call_read.body).expect("serial_read json");
    assert_eq!(call_read_json["result"]["isError"], false);
    let read_payload: LogsResponseDto = serde_json::from_str(
        call_read_json["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .expect("embedded LogsResponseDto");
    assert!(read_payload.latest_seq > 0);
    assert!(read_payload
        .entries
        .iter()
        .any(|e| e.text.contains("mcp_hello")));

    // 8. tools/call: serial_send_key
    let call_key = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &session_id),
        ],
        Some(
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"serial_send_key","arguments":{"target":"COM3","key":"enter"}}}"#,
        ),
    )
    .await;
    assert_eq!(call_key.status, 200);
    let call_key_json: Value = serde_json::from_str(&call_key.body).expect("serial_send_key json");
    assert_eq!(call_key_json["result"]["isError"], false);

    // 9. DELETE /mcp -> 204 No Content
    let del_resp = send_raw_http(
        addr,
        "DELETE",
        "/mcp",
        &[("Mcp-Session-Id", &session_id)],
        None,
    )
    .await;
    assert_eq!(del_resp.status, 204);

    api_handle.shutdown().await;
    stop.cancel();
    manager.shutdown_all().await;
}

// ---------------------------------------------------------------------------
// Test 5: Multi-Agent Concurrent Stress Test (3 workers x 10 = 30 mixed cmds, 0 cross-talk)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn multi_agent_concurrent_stress_30_commands_zero_crosstalk() {
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());
    let manager = Arc::new(SessionManager::new(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
    ));

    let board = BoardConfig::new("RV1106-Stress", "COM3", 0);
    let session = manager.start_board(board).await.expect("start board");
    let peer = provider.take_peer("COM3").await;
    wait_for_connected(&session, Duration::from_secs(2)).await;

    let stop = CancellationToken::new();
    let recorded_tx = Arc::new(Mutex::new(Vec::new()));
    let _shell = spawn_mock_linux_shell(peer, Arc::clone(&recorded_tx), stop.clone());

    let parent = CancellationToken::new();
    let api_handle = start_api_server(0, Arc::clone(&manager), &parent)
        .await
        .expect("start api");
    let addr = api_handle.local_addr();

    let mut handles = Vec::new();
    for worker_id in 0..3u32 {
        handles.push(tokio::spawn(async move {
            for seq in 0..10u32 {
                let token = format!("W{worker_id}_CMD{seq}_OK");
                let (cmd, expected_rc) = if seq % 3 == 0 {
                    let rc = (worker_id * 10 + seq + 1) as i32;
                    (format!("fail_code {rc} {token}"), rc)
                } else {
                    let delay = ((worker_id + seq) % 3) * 5 + 2;
                    (format!("sleep_echo {delay} {token}"), 0)
                };

                // Alternate HTTP REST and MCP Streamable HTTP across workers
                let resp: ExecResponse = if (worker_id + seq) % 2 == 0 {
                    let body = json!({
                        "cmd": cmd,
                        "mode": "shell_marker",
                        "timeout_ms": 15000
                    })
                    .to_string();
                    let raw = send_raw_http(
                        addr,
                        "POST",
                        "/api/v1/ports/COM3/exec",
                        &[("Content-Type", "application/json")],
                        Some(&body),
                    )
                    .await;
                    assert_eq!(raw.status, 200);
                    serde_json::from_str(&raw.body).expect("http exec dto")
                } else {
                    let rpc = json!({
                        "jsonrpc": "2.0",
                        "id": worker_id * 100 + seq,
                        "method": "tools/call",
                        "params": {
                            "name": "serial_exec",
                            "arguments": {
                                "target": "RV1106-Stress",
                                "cmd": cmd,
                                "timeout_ms": 15000
                            }
                        }
                    })
                    .to_string();
                    let raw = send_raw_http(
                        addr,
                        "POST",
                        "/mcp",
                        &[("Content-Type", "application/json")],
                        Some(&rpc),
                    )
                    .await;
                    assert_eq!(raw.status, 200);
                    let v: Value = serde_json::from_str(&raw.body).expect("mcp json");
                    assert_eq!(v["result"]["isError"], false);
                    let text = v["result"]["content"][0]["text"].as_str().unwrap();
                    serde_json::from_str(text).expect("mcp exec dto")
                };

                assert_eq!(resp.status, ExecStatus::Ok, "worker {worker_id} seq {seq}");
                assert_eq!(
                    resp.exit_code,
                    Some(expected_rc),
                    "exit_code mismatch for worker {worker_id} seq {seq}"
                );
                assert_eq!(
                    resp.output, token,
                    "output cross-talk detected for worker {worker_id} seq {seq}"
                );
            }
        }));
    }

    for h in handles {
        h.await.expect("worker task succeeded");
    }

    api_handle.shutdown().await;
    stop.cancel();
    manager.shutdown_all().await;
}

// ---------------------------------------------------------------------------
// Test 6: Human `top` Interactive Lock + Non-Blocking `serial_read` + Recovery
// ---------------------------------------------------------------------------

#[tokio::test]
async fn human_top_interactive_lock_blocks_exec_allows_read_and_recovers() {
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());
    let manager = Arc::new(SessionManager::new(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
    ));

    let board = BoardConfig::new("RV1106-TopTest", "COM3", 0);
    let session = manager.start_board(board).await.expect("start board");
    let peer = provider.take_peer("COM3").await;
    wait_for_connected(&session, Duration::from_secs(2)).await;

    let stop = CancellationToken::new();
    let recorded_tx = Arc::new(Mutex::new(Vec::new()));
    let _shell = spawn_mock_linux_shell(peer, Arc::clone(&recorded_tx), stop.clone());

    let parent = CancellationToken::new();
    let api_handle = start_api_server(0, Arc::clone(&manager), &parent)
        .await
        .expect("start api");
    let addr = api_handle.local_addr();

    // 1. Connect human TCP terminal and run `top\r`
    let mut human = TcpStream::connect(session.local_tcp_addr())
        .await
        .expect("connect human tcp");
    human.write_all(b"top\r").await.expect("human types top");
    human.flush().await.expect("flush top");

    // Wait for interactive_lock state + live top frames in ring buffer
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let st = session.status();
        if st.coordinator_state.state_name() == "interactive_lock"
            && session
                .read_logs_tail(20)
                .entries
                .iter()
                .any(|e| e.text.contains("Mem:"))
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected interactive_lock and top output"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // Snapshot TX byte count to assert ZERO bytes injected by agent while locked
    let tx_len_before_agent = recorded_tx.lock().len();

    // 2. Agent calls MCP `serial_exec` -> returns paused_by_human (`interactive_lock`), ZERO bytes injected
    let mcp_exec = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json")],
        Some(
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"serial_exec","arguments":{"target":"COM3","cmd":"ls"}}}"#,
        ),
    )
    .await;
    assert_eq!(mcp_exec.status, 200);
    let mcp_exec_json: Value = serde_json::from_str(&mcp_exec.body).expect("mcp exec json");
    assert_eq!(
        mcp_exec_json["result"]["isError"], false,
        "paused_by_human should NOT set isError=true"
    );
    let exec_dto: ExecResponse = serde_json::from_str(
        mcp_exec_json["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .expect("ExecResponse");
    assert_eq!(exec_dto.status, ExecStatus::PausedByHuman);
    assert_eq!(exec_dto.human_state.as_deref(), Some("interactive_lock"));
    assert!(
        exec_dto
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("serial_read"),
        "expected serial_read reminder in MCP reason: {:?}",
        exec_dto.reason
    );
    assert_eq!(
        recorded_tx.lock().len(),
        tx_len_before_agent,
        "ZERO bytes may be injected into serial TX while human is in top"
    );

    // 3. Agent calls MCP `serial_read` -> non-blocking returns latest `top` output
    let mcp_read = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json")],
        Some(
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"serial_read","arguments":{"target":"COM3","lines":30}}}"#,
        ),
    )
    .await;
    assert_eq!(mcp_read.status, 200);
    let mcp_read_json: Value = serde_json::from_str(&mcp_read.body).expect("mcp read json");
    assert_eq!(mcp_read_json["result"]["isError"], false);
    let logs_dto: LogsResponseDto = serde_json::from_str(
        mcp_read_json["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .expect("LogsResponseDto");
    assert_eq!(logs_dto.human_state, "interactive_lock");
    assert!(logs_dto.entries.iter().any(|e| e.text.contains("Mem:")));

    // 4. Human presses `q` -> shell prompt returns -> lock releases after 1.5s confirm
    human.write_all(b"q").await.expect("human presses q");
    human.flush().await.expect("flush q");

    let recover_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while session.status().coordinator_state.state_name() != "idle" {
        assert!(
            tokio::time::Instant::now() < recover_deadline,
            "expected interactive_lock to recover back to idle"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 5. Agent `serial_exec` recovers to `ok` (`rc=0`)
    let recovered = send_raw_http(
        addr,
        "POST",
        "/api/v1/ports/COM3/exec",
        &[("Content-Type", "application/json")],
        Some(r#"{"cmd":"echo recovered"}"#),
    )
    .await;
    assert_eq!(recovered.status, 200);
    let rec_dto: ExecResponse = serde_json::from_str(&recovered.body).expect("recovered dto");
    assert_eq!(rec_dto.status, ExecStatus::Ok);
    assert_eq!(rec_dto.exit_code, Some(0));
    assert_eq!(rec_dto.output, "recovered");

    drop(human);
    api_handle.shutdown().await;
    stop.cancel();
    manager.shutdown_all().await;
}

// ---------------------------------------------------------------------------
// Test 7: ComPrismEngine Headless Lifecycle (config, upsert, toggle, port restart, shutdown)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn comprism_engine_headless_lifecycle_and_api_port_rebind() {
    let dir = TempDir::new().expect("tempdir");
    let store = ConfigStore::new(dir.path().join("config.json"));
    let provider = Arc::new(MockProvider::new());
    provider.detected.lock().push(DetectedPortInfo {
        port_name: "COM7".to_string(),
        friendly_name: "USB-SERIAL CH341A (COM7)".to_string(),
        description: "USB-SERIAL CH341A".to_string(),
        vid: Some(0x1A86),
        pid: Some(0x7523),
        hardware_id: None,
        instance_id: None,
        location_info: None,
    });
    let hotplug = Arc::new(MockHotplug::new());

    let engine = ComPrismEngine::start_with_options(
        store.clone(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        ReconnectPolicy::default(),
        Some(0),
    )
    .await
    .expect("start engine");

    assert_eq!(engine.scan_ports().expect("scan").len(), 1);

    let initial_addr = engine.api_addr();
    let health = send_raw_http(initial_addr, "GET", "/health", &[], None).await;
    assert_eq!(health.status, 200);

    // Upsert an enabled board (pick an ephemeral-free high port by binding/releasing or fixed test port)
    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("probe tcp");
    let board_tcp_port = probe.local_addr().unwrap().port();
    drop(probe);

    let board = BoardConfig::new("Engine-Board", "COM7", board_tcp_port);
    let board_id = board.id.clone();
    engine.upsert_board(board).await.expect("upsert board");
    assert_eq!(engine.config().boards.len(), 1);

    // Toggle disabled -> still listed, enabled=false
    let toggled = engine
        .toggle_board(&board_id, false)
        .await
        .expect("toggle off");
    assert!(!toggled.enabled);
    assert!(!engine.session_manager().list_statuses()[0].enabled);

    // Rebind API server to a fresh port via `update_config`
    let probe_api = std::net::TcpListener::bind("127.0.0.1:0").expect("probe api");
    let new_api_port = probe_api.local_addr().unwrap().port();
    drop(probe_api);

    let mut next_cfg: AppConfig = engine.config();
    next_cfg.api_bind_port = new_api_port;
    engine
        .update_config(next_cfg)
        .await
        .expect("update config with new api port");

    assert_eq!(engine.api_addr().port(), new_api_port);
    let new_health = send_raw_http(engine.api_addr(), "GET", "/health", &[], None).await;
    assert_eq!(new_health.status, 200);

    // Delete board & verify persistence
    engine.delete_board(&board_id).await.expect("delete board");
    assert!(engine.config().boards.is_empty());
    assert!(store
        .load_or_default()
        .expect("reload")
        .config
        .boards
        .is_empty());

    engine.shutdown().await;
}

// ---------------------------------------------------------------------------
// Test 8: [BLOCKER-2] shell_marker >256 KB single-burst start-marker eviction
// ---------------------------------------------------------------------------

#[tokio::test]
async fn shell_marker_over_256kb_single_burst_evicts_start_marker_and_succeeds() {
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());
    let manager = Arc::new(SessionManager::new(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
    ));

    let board = BoardConfig::new("Burst-Board", "COM6", 0);
    let session = manager.start_board(board).await.expect("start board");
    let mut peer = provider.take_peer("COM6").await;
    wait_for_connected(&session, Duration::from_secs(2)).await;

    let stop = CancellationToken::new();
    let peer_stop = stop.clone();
    let peer_task = tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        let mut acc = String::new();
        loop {
            tokio::select! {
                _ = peer_stop.cancelled() => break,
                res = peer.read(&mut buf) => {
                    let Ok(n) = res else { break };
                    if n == 0 {
                        break;
                    }
                    acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if acc.contains('\r') {
                        let line = acc.trim().to_string();
                        acc.clear();
                        if let Some((marker_id, _)) = parse_wrapped_cmd(&line) {
                            // Single >256 KB burst evicting `__CP_S_<id>__` before predicate sees it
                            let mut burst = String::with_capacity(310 * 1024);
                            burst.push_str(&format!("\r\n__CP_S_{marker_id}__\r\n"));
                            for _ in 0..300 {
                                burst.push_str(&"X".repeat(1020));
                                burst.push_str("\r\n");
                            }
                            burst.push_str("BURST_TAIL_MARKER\r\n");
                            burst.push_str(&format!("\r\n__CP_E_{marker_id}:42__\r\n"));
                            let _ = peer.write_all(burst.as_bytes()).await;
                            let _ = peer.flush().await;
                        }
                    }
                }
            }
        }
    });

    let resp = session
        .exec_command(ExecRequest {
            cmd: "big_dump".to_string(),
            mode: ExecMode::ShellMarker,
            timeout_ms: Some(5000),
            idle_ms: None,
            if_human_active: Default::default(),
        })
        .await
        .expect("exec >256KB burst");

    assert_eq!(resp.status, ExecStatus::Ok);
    assert_eq!(resp.exit_code, Some(42));
    assert!(
        resp.truncated,
        "expected truncated=true after >256KB burst eviction"
    );
    assert!(resp.output.ends_with("BURST_TAIL_MARKER"));

    stop.cancel();
    let _ = peer_task.await;
    manager.shutdown_all().await;
}

// ---------------------------------------------------------------------------
// Test 9: [MAJOR-3] ComPrismEngine atomic rollback on config_store.save() failure
// ---------------------------------------------------------------------------

#[tokio::test]
async fn comprism_engine_rolls_back_on_config_save_failure() {
    let dir = TempDir::new().expect("tempdir");
    let cfg_path = dir.path().join("config.json");
    let store = ConfigStore::new(&cfg_path);
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());

    let engine = ComPrismEngine::start_with_options(
        store,
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        ReconnectPolicy::default(),
        Some(0),
    )
    .await
    .expect("start engine");

    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("probe tcp");
    let board_tcp_port = probe.local_addr().unwrap().port();
    drop(probe);

    let board = BoardConfig::new("Rollback-Board", "COM9", board_tcp_port);
    let board_id = board.id.clone();
    engine.upsert_board(board).await.expect("upsert board");
    assert!(engine.session_manager().get_session(&board_id).is_ok());

    let original_addr = engine.api_addr();
    let original_cfg = engine.config();

    // Sabotage `cfg_path` by replacing it with a directory so `ConfigStore::save()` deterministically fails
    std::fs::remove_file(&cfg_path).expect("remove config.json");
    std::fs::create_dir(&cfg_path).expect("create blocking directory at config.json");

    // 1. `update_config` with a new `api_bind_port` must fail and roll back cleanly
    let probe_api = std::net::TcpListener::bind("127.0.0.1:0").expect("probe api");
    let candidate_port = probe_api.local_addr().unwrap().port();
    drop(probe_api);

    let mut next_cfg = original_cfg.clone();
    next_cfg.api_bind_port = candidate_port;
    let update_err = engine
        .update_config(next_cfg)
        .await
        .expect_err("update_config must fail when save fails");
    assert!(matches!(update_err, CoreError::ConfigIo { .. }));

    // Old API server & config remain completely untouched, and candidate port was released!
    assert_eq!(engine.api_addr(), original_addr);
    assert_eq!(engine.config(), original_cfg);
    let old_health = send_raw_http(original_addr, "GET", "/health", &[], None).await;
    assert_eq!(old_health.status, 200);
    let rebind_check = std::net::TcpListener::bind(("127.0.0.1", candidate_port));
    assert!(
        rebind_check.is_ok(),
        "failed update_config must shut down candidate API listener"
    );
    drop(rebind_check);

    // 2. `toggle_board(&board_id, false)` must fail and roll back board session to running!
    let toggle_err = engine
        .toggle_board(&board_id, false)
        .await
        .expect_err("toggle_board must fail when save fails");
    assert!(matches!(toggle_err, CoreError::ConfigIo { .. }));
    assert!(
        engine.session_manager().get_session(&board_id).is_ok(),
        "failed toggle_board must restore previous running board session"
    );
    assert!(engine.config().boards[0].enabled);

    engine.shutdown().await;
}

// ---------------------------------------------------------------------------
// Test 10: [MAJOR-5] & [MINOR-8] JSON-RPC -32700/-32600/id:null & multi-Origin 403
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mcp_jsonrpc_error_codes_and_multi_origin_rejection() {
    let provider = Arc::new(MockProvider::new());
    let hotplug = Arc::new(MockHotplug::new());
    let manager = Arc::new(SessionManager::new(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
    ));

    let parent = CancellationToken::new();
    let api_handle = start_api_server(0, Arc::clone(&manager), &parent)
        .await
        .expect("start api");
    let addr = api_handle.local_addr();

    // 1. Malformed JSON syntax -> -32700 Parse Error
    let parse_err = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json")],
        Some("{not valid json"),
    )
    .await;
    assert_eq!(parse_err.status, 400);
    let parse_json: Value = serde_json::from_str(&parse_err.body).expect("parse err json");
    assert_eq!(parse_json["error"]["code"], -32700);

    // 2. Empty object `{}` -> -32600 Invalid Request (NOT 202 notification!)
    let empty_obj = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json")],
        Some("{}"),
    )
    .await;
    assert_eq!(empty_obj.status, 400);
    let empty_json: Value = serde_json::from_str(&empty_obj.body).expect("empty obj json");
    assert_eq!(empty_json["error"]["code"], -32600);

    // 3. Non-object `[]` -> -32600 Invalid Request
    let array_req = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json")],
        Some("[]"),
    )
    .await;
    assert_eq!(array_req.status, 400);
    let array_json: Value = serde_json::from_str(&array_req.body).expect("array req json");
    assert_eq!(array_json["error"]["code"], -32600);

    // 4. Explicit `"id": null` -> -32600 Invalid Request (NOT 202 notification!)
    let null_id = send_raw_http(
        addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json")],
        Some(r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#),
    )
    .await;
    assert_eq!(null_id.status, 400);
    let null_id_json: Value = serde_json::from_str(&null_id.body).expect("null id json");
    assert_eq!(null_id_json["error"]["code"], -32600);

    // 5. Multiple Origin headers (one valid + one malicious) -> 403 Forbidden
    let multi_origin = send_raw_http(
        addr,
        "GET",
        "/health",
        &[
            ("Origin", "http://tauri.localhost"),
            ("Origin", "https://evil.example"),
        ],
        None,
    )
    .await;
    assert_eq!(multi_origin.status, 403);

    // 6. IPv6 loopback Origin `http://[::1]:4000` -> 200 OK
    let ipv6_origin = send_raw_http(
        addr,
        "GET",
        "/health",
        &[("Origin", "http://[::1]:4000")],
        None,
    )
    .await;
    assert_eq!(ipv6_origin.status, 200);

    api_handle.shutdown().await;
    manager.shutdown_all().await;
}
