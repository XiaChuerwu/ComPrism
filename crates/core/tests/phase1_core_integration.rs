use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use comprism_core::config::{BoardConfig, BufferPolicy, CoordinatorPolicy, SerialParams};
use comprism_core::coordinator::{
    AgentTaskOutcome, AgentTaskRequest, HumanActivePolicy, HumanInterventionState,
    MAX_AGENT_OUTPUT_BYTES,
};
use comprism_core::serial::{
    DetectedPortInfo, HotplugEvent, HotplugWatcher, PortLinkState, ReconnectPolicy,
    SerialPortProvider, SerialTransport,
};
use comprism_core::session::{BoardSession, BoundedRingBuffer, LogKind, SessionManager};
use comprism_core::CoreError;
use parking_lot::Mutex;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// Reusable Mock Serial Infrastructure (Handle-Tracked + Fault-Injectable)
// ---------------------------------------------------------------------------

struct HandleDropGuard {
    active_handles: Arc<AtomicUsize>,
}

impl Drop for HandleDropGuard {
    fn drop(&mut self) {
        self.active_handles.fetch_sub(1, Ordering::SeqCst);
    }
}

struct MockSerialReader {
    inner: tokio::io::ReadHalf<DuplexStream>,
    fail_with_disconnect: Arc<AtomicBool>,
    _guard: Arc<HandleDropGuard>,
}

impl AsyncRead for MockSerialReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.fail_with_disconnect.load(Ordering::SeqCst) {
            return Poll::Ready(Err(std::io::Error::from_raw_os_error(31)));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

struct MockSerialWriter {
    inner: tokio::io::WriteHalf<DuplexStream>,
    fail_with_disconnect: Arc<AtomicBool>,
    fail_tx_only: Arc<AtomicBool>,
    stall_tx: Arc<AtomicBool>,
    _guard: Arc<HandleDropGuard>,
}

impl AsyncWrite for MockSerialWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if self.fail_with_disconnect.load(Ordering::SeqCst)
            || self.fail_tx_only.load(Ordering::SeqCst)
        {
            return Poll::Ready(Err(std::io::Error::from_raw_os_error(31)));
        }
        if self.stall_tx.load(Ordering::SeqCst) {
            return Poll::Pending;
        }
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.fail_with_disconnect.load(Ordering::SeqCst)
            || self.fail_tx_only.load(Ordering::SeqCst)
        {
            return Poll::Ready(Err(std::io::Error::from_raw_os_error(31)));
        }
        if self.stall_tx.load(Ordering::SeqCst) {
            return Poll::Pending;
        }
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

struct MockSerialTransport {
    stream: DuplexStream,
    fail_with_disconnect: Arc<AtomicBool>,
    fail_tx_only: Arc<AtomicBool>,
    stall_tx: Arc<AtomicBool>,
    guard: Arc<HandleDropGuard>,
}

impl SerialTransport for MockSerialTransport {
    type Reader = MockSerialReader;
    type Writer = MockSerialWriter;

    fn split(self) -> (Self::Reader, Self::Writer) {
        let (r, w) = tokio::io::split(self.stream);
        (
            MockSerialReader {
                inner: r,
                fail_with_disconnect: Arc::clone(&self.fail_with_disconnect),
                _guard: Arc::clone(&self.guard),
            },
            MockSerialWriter {
                inner: w,
                fail_with_disconnect: self.fail_with_disconnect,
                fail_tx_only: self.fail_tx_only,
                stall_tx: self.stall_tx,
                _guard: self.guard,
            },
        )
    }
}

struct MockPeerHandle {
    stream: DuplexStream,
    fail_flag: Arc<AtomicBool>,
    fail_tx_only: Arc<AtomicBool>,
    stall_tx: Arc<AtomicBool>,
}

struct MockSerialProvider {
    active_handles: Arc<AtomicUsize>,
    active_during_open: Mutex<Vec<usize>>,
    open_plan: Mutex<VecDeque<Result<(), String>>>,
    peers: Mutex<VecDeque<(String, MockPeerHandle)>>,
    peer_notify: tokio::sync::Notify,
}

impl MockSerialProvider {
    fn new() -> Self {
        Self {
            active_handles: Arc::new(AtomicUsize::new(0)),
            active_during_open: Mutex::new(Vec::new()),
            open_plan: Mutex::new(VecDeque::new()),
            peers: Mutex::new(VecDeque::new()),
            peer_notify: tokio::sync::Notify::new(),
        }
    }

    fn with_open_plan(plan: Vec<Result<(), String>>) -> Self {
        let provider = Self::new();
        *provider.open_plan.lock() = VecDeque::from(plan);
        provider
    }

    async fn take_next_peer(&self) -> (String, MockPeerHandle) {
        loop {
            if let Some(peer) = self.peers.lock().pop_front() {
                return peer;
            }
            self.peer_notify.notified().await;
        }
    }
}

impl SerialPortProvider for MockSerialProvider {
    type Transport = MockSerialTransport;

    fn list_ports(&self) -> Result<Vec<DetectedPortInfo>, CoreError> {
        Ok(Vec::new())
    }

    fn open(&self, port_name: &str, _params: &SerialParams) -> Result<Self::Transport, CoreError> {
        let current_active = self.active_handles.load(Ordering::SeqCst);
        self.active_during_open.lock().push(current_active);

        if let Some(Err(msg)) = self.open_plan.lock().pop_front() {
            return Err(CoreError::SerialOpen {
                port_name: port_name.to_string(),
                message: msg,
                source: None,
            });
        }

        let (local, peer) = tokio::io::duplex(64 * 1024);
        let fail_flag = Arc::new(AtomicBool::new(false));
        let fail_tx_only = Arc::new(AtomicBool::new(false));
        let stall_tx = Arc::new(AtomicBool::new(false));
        self.active_handles.fetch_add(1, Ordering::SeqCst);
        self.peers.lock().push_back((
            port_name.to_string(),
            MockPeerHandle {
                stream: peer,
                fail_flag: Arc::clone(&fail_flag),
                fail_tx_only: Arc::clone(&fail_tx_only),
                stall_tx: Arc::clone(&stall_tx),
            },
        ));
        self.peer_notify.notify_waiters();

        Ok(MockSerialTransport {
            stream: local,
            fail_with_disconnect: fail_flag,
            fail_tx_only,
            stall_tx,
            guard: Arc::new(HandleDropGuard {
                active_handles: Arc::clone(&self.active_handles),
            }),
        })
    }
}

struct MockHotplugWatcher {
    tx: broadcast::Sender<HotplugEvent>,
}

impl MockHotplugWatcher {
    fn new() -> Self {
        let (tx, _rx) = broadcast::channel(64);
        Self { tx }
    }

    fn emit(&self, event: HotplugEvent) {
        let _ = self.tx.send(event);
    }
}

impl HotplugWatcher for MockHotplugWatcher {
    fn subscribe(&self) -> broadcast::Receiver<HotplugEvent> {
        self.tx.subscribe()
    }
}

async fn read_exact_timeout<R: AsyncRead + Unpin>(reader: &mut R, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    tokio::time::timeout(Duration::from_secs(3), reader.read_exact(&mut buf))
        .await
        .expect("timed out reading expected bytes")
        .expect("I/O error reading expected bytes");
    buf
}

async fn wait_link_state(session: &BoardSession, target: PortLinkState) {
    let mut rx = session.subscribe_status();
    tokio::time::timeout(Duration::from_secs(3), async {
        while session.status().link_state != target {
            if rx.changed().await.is_err() {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for link state {target:?}"));
    assert_eq!(session.status().link_state, target);
}

async fn wait_client_count(session: &BoardSession, expected: usize) {
    let mut rx = session.subscribe_status();
    tokio::time::timeout(Duration::from_secs(3), async {
        while session.status().human_clients != expected {
            if rx.changed().await.is_err() {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for human_clients == {expected}"));
}

async fn wait_coordinator_state<F>(session: &BoardSession, mut pred: F)
where
    F: FnMut(&HumanInterventionState) -> bool,
{
    let mut rx = session.coordinator().state_rx();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !pred(&session.coordinator().state()) {
            if rx.changed().await.is_err() {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for expected coordinator state");
}

// ---------------------------------------------------------------------------
// Test 1: Telnet IAC fragmentation + Raw TCP passthrough (end-to-end)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_iac_fragmentation_and_raw_passthrough() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let board = BoardConfig::new("RV1106-IAC", "COM3", 0);
    let session = BoardSession::start(
        board,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        &cancel,
    )
    .await
    .expect("session should start");

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer) = provider.take_next_peer().await;

    let addr = session.local_tcp_addr();
    let mut raw_client = TcpStream::connect(addr).await.unwrap();
    let mut telnet_client = TcpStream::connect(addr).await.unwrap();
    wait_client_count(&session, 2).await;

    // Raw TCP client must receive ZERO unsolicited IAC bytes on connect.
    let mut probe = [0u8; 16];
    let no_unsolicited =
        tokio::time::timeout(Duration::from_millis(80), raw_client.read(&mut probe)).await;
    assert!(
        no_unsolicited.is_err(),
        "Raw TCP client must not receive unsolicited IAC negotiation bytes"
    );

    // Send fragmented Telnet IAC (DO SGA, DO ECHO, SB NAWS ... SE), escaped 0xFF 0xFF,
    // plain text, and NVT CR-NUL (`\r\0`) one byte at a time!
    let fragmented_telnet: &[u8] = &[
        0xFF, 0xFD, 0x03, // IAC DO SGA -> server replies IAC WILL SGA
        0xFF, 0xFD, 0x01, // IAC DO ECHO -> server replies IAC WILL ECHO
        b'h', b'i', 0xFF, 0xFA, 0x1F, 0x00, 0x50, 0x00, 0x18, 0xFF, 0xF0, // SB NAWS .. SE
        0xFF, 0xFF, // escaped 0xFF data byte
        b'\r', 0x00, // Telnet NVT CR-NUL -> normalized to '\r'
    ];
    for &byte in fragmented_telnet {
        telnet_client.write_all(&[byte]).await.unwrap();
    }

    // Serial TX must receive ONLY `hi`, single `0xFF`, and `\r` (zero IAC control leakage).
    let tx_received = read_exact_timeout(&mut peer.stream, 4).await;
    assert_eq!(tx_received, b"hi\xff\r");

    // Telnet client must receive WILL SGA + WILL ECHO replies.
    let telnet_replies = read_exact_timeout(&mut telnet_client, 6).await;
    assert_eq!(telnet_replies, &[0xFF, 0xFB, 0x03, 0xFF, 0xFB, 0x01]);

    // Serial RX emits payload containing a literal 0xFF byte:
    // - Raw TCP client receives raw unescaped bytes
    // - Telnet client receives 0xFF escaped as 0xFF 0xFF
    peer.stream.write_all(&[b'A', 0xFF, b'B']).await.unwrap();

    let raw_rx = read_exact_timeout(&mut raw_client, 3).await;
    assert_eq!(raw_rx, &[b'A', 0xFF, b'B']);

    let telnet_rx = read_exact_timeout(&mut telnet_client, 4).await;
    assert_eq!(telnet_rx, &[b'A', 0xFF, 0xFF, b'B']);

    session.stop().await;
    assert_eq!(provider.active_handles.load(Ordering::SeqCst), 0);
}

// ---------------------------------------------------------------------------
// Test 2: Dual TCP clients concurrent typing (zero serialwrap lockouts)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_dual_tcp_clients_concurrent_typing() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let board = BoardConfig::new("RV1106-Dual", "COM3", 0);
    let session = BoardSession::start(
        board,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer) = provider.take_next_peer().await;

    let addr = session.local_tcp_addr();
    let mut client_a = TcpStream::connect(addr).await.unwrap();
    let mut client_b = TcpStream::connect(addr).await.unwrap();
    wait_client_count(&session, 2).await;

    // Activate Telnet mode on Client B via IAC DO SGA
    client_b.write_all(&[0xFF, 0xFD, 0x03]).await.unwrap();
    let _reply = read_exact_timeout(&mut client_b, 3).await;

    // Interleave keystrokes across Raw Client A and Telnet Client B
    client_a.write_all(b"dmes").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 4).await, b"dmes");

    client_b.write_all(b"\tg\r\0").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 3).await, b"\tg\r");

    client_b.write_all(b"echo ").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 5).await, b"echo ");

    client_a.write_all(b"dual\r").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 5).await, b"dual\r");

    // Board RX output broadcasts identically to BOTH clients
    let board_out = b"[ 12.345] rv1106 dual ok\r\n";
    peer.stream.write_all(board_out).await.unwrap();

    assert_eq!(
        read_exact_timeout(&mut client_a, board_out.len()).await,
        board_out
    );
    assert_eq!(
        read_exact_timeout(&mut client_b, board_out.len()).await,
        board_out
    );

    session.stop().await;
}

// ---------------------------------------------------------------------------
// Test 3: Empty Enter (\r, \r\n, \r\0) MUST NOT interrupt running agent
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_empty_enter_does_not_interrupt_agent() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let board = BoardConfig::new("RV1106-Enter", "COM3", 0);
    let session = BoardSession::start(
        board,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer) = provider.take_next_peer().await;

    let mut client = TcpStream::connect(session.local_tcp_addr()).await.unwrap();
    wait_client_count(&session, 1).await;

    // Start an agent command waiting for marker "DONE\n"
    let session_agent = Arc::clone(&session);
    let agent_handle = tokio::spawn(async move {
        let req = AgentTaskRequest::command_with_predicate(
            "long_cmd",
            Bytes::from_static(b"long_cmd\r"),
            |out| out.contains("DONE"),
            None,
            Duration::from_secs(5),
            HumanActivePolicy::Reject,
        );
        session_agent.submit_agent_task(req).await
    });

    // Verify agent command arrived on serial TX and state is AgentRunning
    assert_eq!(read_exact_timeout(&mut peer.stream, 9).await, b"long_cmd\r");
    wait_coordinator_state(&session, |s| {
        matches!(s, HumanInterventionState::AgentRunning { .. })
    })
    .await;

    // Human presses empty Enter variants: `\r`, `\r\n`, `\r\0`
    client.write_all(b"\r").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 1).await, b"\r");

    client.write_all(b"\r\n").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 2).await, b"\r\n");

    client.write_all(b"\r\0").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 2).await, b"\r\0");

    // Coordinator MUST still be in AgentRunning!
    assert!(matches!(
        session.coordinator().state(),
        HumanInterventionState::AgentRunning { .. }
    ));

    // Board finishes command output -> agent succeeds cleanly!
    peer.stream
        .write_all(b"result ok\r\nDONE\r\n")
        .await
        .unwrap();

    let outcome = agent_handle
        .await
        .unwrap()
        .expect("agent call should not error");
    match outcome {
        AgentTaskOutcome::Completed { output, .. } => {
            assert!(output.contains("result ok"));
            assert!(output.contains("DONE"));
        }
        other => panic!("expected Completed, got {other:?}"),
    }

    assert_eq!(session.coordinator().state(), HumanInterventionState::Idle);
    session.stop().await;
}

// ---------------------------------------------------------------------------
// Test 4: Human typing interrupts running agent WITHOUT injecting Ctrl+C (0x03)
//         + queued Reject gets PausedByHuman, queued Wait resumes after silence
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_human_typing_interrupts_without_ctrl_c() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let policy = CoordinatorPolicy {
        human_idle_timeout_ms: 250,
        ..CoordinatorPolicy::default()
    };

    let board = BoardConfig::new("RV1106-NoCtrlC", "COM3", 0);
    let session = BoardSession::start(
        board,
        policy,
        BufferPolicy::default(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer) = provider.take_next_peer().await;

    let mut client = TcpStream::connect(session.local_tcp_addr()).await.unwrap();
    wait_client_count(&session, 1).await;

    // Agent 1: running
    let s1 = Arc::clone(&session);
    let agent1 = tokio::spawn(async move {
        s1.submit_agent_task(AgentTaskRequest::command_with_predicate(
            "cmd1",
            Bytes::from_static(b"cmd1\r"),
            |out| out.contains("END1"),
            None,
            Duration::from_secs(5),
            HumanActivePolicy::Reject,
        ))
        .await
    });

    assert_eq!(read_exact_timeout(&mut peer.stream, 5).await, b"cmd1\r");
    peer.stream.write_all(b"partial_1\n").await.unwrap();
    wait_coordinator_state(&session, |s| {
        matches!(s, HumanInterventionState::AgentRunning { .. })
    })
    .await;

    // Agent 2: queued with Reject policy
    let s2 = Arc::clone(&session);
    let agent2_reject = tokio::spawn(async move {
        s2.submit_agent_task(AgentTaskRequest::command_with_predicate(
            "cmd2_reject",
            Bytes::from_static(b"cmd2\r"),
            |out| out.contains("END2"),
            None,
            Duration::from_secs(5),
            HumanActivePolicy::Reject,
        ))
        .await
    });

    // Agent 3: queued with Wait policy
    let s3 = Arc::clone(&session);
    let agent3_wait = tokio::spawn(async move {
        s3.submit_agent_task(AgentTaskRequest::command_with_predicate(
            "cmd3_wait",
            Bytes::from_static(b"cmd3\r"),
            |out| out.contains("END3"),
            None,
            Duration::from_secs(5),
            HumanActivePolicy::Wait,
        ))
        .await
    });

    // Wait until both queued agents are in the coordinator queue (queue_depth == 2)
    tokio::time::timeout(Duration::from_secs(2), async {
        while session.status().queue_depth < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("both queued agents should enter queue");

    // Human types "ls"
    client.write_all(b"ls").await.unwrap();

    // Serial TX MUST receive exact "ls" with ZERO 0x03 (Ctrl+C)!
    let tx_after_human = read_exact_timeout(&mut peer.stream, 2).await;
    assert_eq!(tx_after_human, b"ls");
    assert!(
        !tx_after_human.contains(&0x03),
        "Coordinator MUST NEVER inject Ctrl+C (0x03) on human takeover"
    );

    // Agent 1 immediately gets InterruptedByHuman
    let out1 = agent1.await.unwrap().unwrap();
    assert!(
        matches!(out1, AgentTaskOutcome::InterruptedByHuman { .. }),
        "expected InterruptedByHuman for running agent, got {out1:?}"
    );

    // Agent 2 (Reject) immediately gets PausedByHuman
    let out2 = agent2_reject.await.unwrap().unwrap();
    match out2 {
        AgentTaskOutcome::PausedByHuman { human_state, .. } => {
            assert_eq!(human_state, "human_typing");
        }
        other => panic!("expected PausedByHuman for queued Reject agent, got {other:?}"),
    }

    // After silence timeout (250ms), state returns to Idle and Agent 3 (Wait) dispatches!
    let tx_cmd3 = read_exact_timeout(&mut peer.stream, 5).await;
    assert_eq!(tx_cmd3, b"cmd3\r");
    peer.stream.write_all(b"ok3\nEND3\n").await.unwrap();

    let out3 = agent3_wait.await.unwrap().unwrap();
    match out3 {
        AgentTaskOutcome::Completed { output, .. } => {
            assert!(output.contains("END3"));
        }
        other => panic!("expected Completed for queued Wait agent after silence, got {other:?}"),
    }

    session.stop().await;
}

// ---------------------------------------------------------------------------
// Test 5: vi/top interactive lock (keyword + BusyBox ANSI heuristic) persists
//         past silence timeout, logs remain readable, q + prompt recovers,
//         and ManualPaused blocks until explicit resume
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_vi_top_lock_persists_past_silence_timeout() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let policy = CoordinatorPolicy {
        human_idle_timeout_ms: 5_000,
        ..CoordinatorPolicy::default()
    };

    let board = BoardConfig::new("RV1106-Top", "COM3", 0);
    let session = BoardSession::start(
        board,
        policy,
        BufferPolicy::default(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer) = provider.take_next_peer().await;

    let mut client = TcpStream::connect(session.local_tcp_addr()).await.unwrap();
    wait_client_count(&session, 1).await;

    // Pause tokio clock AFTER real loopback TCP sockets are established!
    tokio::time::pause();

    // --- Part A: Keyword trigger (`top\r`) ---
    client.write_all(b"top\r").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 4).await, b"top\r");

    wait_coordinator_state(&session, |s| {
        matches!(
            s,
            HumanInterventionState::HumanInteractiveLock { trigger, .. } if trigger == "command:top"
        )
    })
    .await;

    // Advance virtual clock > 10s (double the 5s silence timeout) -> MUST stay locked!
    tokio::time::advance(Duration::from_secs(11)).await;
    tokio::task::yield_now().await;
    assert!(
        matches!(
            session.coordinator().state(),
            HumanInterventionState::HumanInteractiveLock { .. }
        ),
        "HumanInteractiveLock must persist past silence timeout"
    );

    // Agent in Reject mode must immediately receive PausedByHuman (interactive_lock)
    let paused_res = session
        .submit_agent_task(AgentTaskRequest::send_key(
            "ls",
            Bytes::from_static(b"ls\r"),
            Duration::from_secs(2),
            HumanActivePolicy::Reject,
        ))
        .await
        .unwrap();
    match paused_res {
        AgentTaskOutcome::PausedByHuman { human_state, .. } => {
            assert_eq!(human_state, "interactive_lock");
        }
        other => panic!("expected PausedByHuman(interactive_lock), got {other:?}"),
    }

    // Read-only logs MUST remain immediately readable during interactive lock!
    peer.stream
        .write_all(b"Mem: 42100K used, 85320K free\r\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let logs = session.read_logs_tail(20);
            if logs
                .entries
                .iter()
                .any(|e| e.kind == LogKind::RxData && e.text.contains("42100K used"))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("read_logs_tail must return live RX output during HumanInteractiveLock");

    // Human presses `q` and board emits shell prompt -> auto-recovers after 1.5s
    client.write_all(b"q").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 1).await, b"q");
    peer.stream.write_all(b"root@rv1106:~# ").await.unwrap();

    // Let RX observer process prompt, then advance 1.6s to confirm quiet recovery
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_millis(1_600)).await;
    wait_coordinator_state(&session, |s| matches!(s, HumanInterventionState::Idle)).await;

    // --- Part B: BusyBox full-screen refresh heuristic WITHOUT keyword ---
    client.write_all(b"my_monitor\r").await.unwrap();
    assert_eq!(
        read_exact_timeout(&mut peer.stream, 11).await,
        b"my_monitor\r"
    );
    wait_coordinator_state(&session, |s| {
        matches!(s, HumanInterventionState::HumanTyping { .. })
    })
    .await;

    // Board emits two BusyBox-style `\x1b[H\x1b[J` full-screen refreshes within 3s
    peer.stream
        .write_all(b"\x1b[H\x1b[JCPU: 12% Mem: 40M")
        .await
        .unwrap();
    tokio::time::advance(Duration::from_millis(500)).await;
    peer.stream
        .write_all(b"\x1b[H\x1b[JCPU: 15% Mem: 41M")
        .await
        .unwrap();

    wait_coordinator_state(&session, |s| {
        matches!(
            s,
            HumanInterventionState::HumanInteractiveLock { trigger, .. }
                if trigger == "ansi:fullscreen_refresh"
        )
    })
    .await;

    // Advance clock > 10s -> STILL locked!
    tokio::time::advance(Duration::from_secs(11)).await;
    tokio::task::yield_now().await;
    assert!(matches!(
        session.coordinator().state(),
        HumanInterventionState::HumanInteractiveLock { .. }
    ));

    // Exit with `q` + prompt -> auto-recovers to Idle
    client.write_all(b"q").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 1).await, b"q");
    peer.stream.write_all(b"\r\n/ # ").await.unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_millis(1_600)).await;
    wait_coordinator_state(&session, |s| matches!(s, HumanInterventionState::Idle)).await;

    // --- Part C: ManualPaused blocks agents until explicit resume ---
    session.set_manual_pause(true).await.unwrap();
    assert!(matches!(
        session.coordinator().state(),
        HumanInterventionState::ManualPaused { .. }
    ));

    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::task::yield_now().await;
    let manual_res = session
        .submit_agent_task(AgentTaskRequest::send_key(
            "enter",
            Bytes::from_static(b"\r"),
            Duration::from_secs(2),
            HumanActivePolicy::Reject,
        ))
        .await
        .unwrap();
    match manual_res {
        AgentTaskOutcome::PausedByHuman { human_state, .. } => {
            assert_eq!(human_state, "manual_paused");
        }
        other => panic!("expected PausedByHuman(manual_paused), got {other:?}"),
    }

    session.set_manual_pause(false).await.unwrap();
    assert_eq!(session.coordinator().state(), HumanInterventionState::Idle);
    let ok_res = session
        .submit_agent_task(AgentTaskRequest::send_key(
            "enter",
            Bytes::from_static(b"\r"),
            Duration::from_secs(2),
            HumanActivePolicy::Reject,
        ))
        .await
        .unwrap();
    assert!(matches!(ok_res, AgentTaskOutcome::Completed { .. }));
    assert_eq!(read_exact_timeout(&mut peer.stream, 1).await, b"\r");

    session.stop().await;
}

// ---------------------------------------------------------------------------
// Test 6: Hotplug disconnect + reconnect keeps TCP client alive and drops old handle
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_hotplug_disconnect_reconnect_keeps_tcp_alive() {
    let provider = Arc::new(MockSerialProvider::with_open_plan(vec![
        Ok(()),
        Err("USB device unplugged".to_string()),
        Ok(()),
    ]));
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let reconnect_policy = ReconnectPolicy {
        arrival_settle_delay: Duration::from_millis(30),
        initial_backoff: Duration::from_secs(10),
        max_backoff: Duration::from_secs(10),
    };

    let board = BoardConfig::new("RV1106-Hotplug", "COM3", 0);
    let session = BoardSession::start_with_options(
        board,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        reconnect_policy,
        64,
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        None,
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer1) = provider.take_next_peer().await;
    assert_eq!(provider.active_handles.load(Ordering::SeqCst), 1);

    // Connect TCP client and verify initial bidirectional I/O
    let mut tcp_client = TcpStream::connect(session.local_tcp_addr()).await.unwrap();
    wait_client_count(&session, 1).await;

    tcp_client.write_all(b"ping1\r").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer1.stream, 6).await, b"ping1\r");
    peer1.stream.write_all(b"pong1\r\n").await.unwrap();
    assert_eq!(read_exact_timeout(&mut tcp_client, 7).await, b"pong1\r\n");

    // Trigger serial I/O error + hotplug DeviceRemoved!
    peer1.fail_flag.store(true, Ordering::SeqCst);
    hotplug.emit(HotplugEvent::DeviceRemoved {
        port_name: Some("COM3".to_string()),
    });

    wait_link_state(&session, PortLinkState::Reconnecting).await;

    // Anti-zombie invariant: old serial handle MUST already be dropped!
    assert_eq!(
        provider.active_handles.load(Ordering::SeqCst),
        0,
        "old serial handle must be dropped immediately on disconnect"
    );

    // TCP client stays connected while serial is reconnecting!
    assert_eq!(session.status().human_clients, 1);

    // Agent submission while offline returns PortOffline cleanly
    let offline_outcome = session
        .submit_agent_task(AgentTaskRequest::send_key(
            "ls",
            Bytes::from_static(b"ls\r"),
            Duration::from_secs(1),
            HumanActivePolicy::Reject,
        ))
        .await
        .unwrap();
    assert_eq!(offline_outcome, AgentTaskOutcome::PortOffline);

    // First arrival hits our planned transient open failure; second arrival succeeds!
    hotplug.emit(HotplugEvent::DeviceArrived {
        port_name: Some("COM3".to_string()),
    });
    tokio::time::sleep(Duration::from_millis(80)).await;

    hotplug.emit(HotplugEvent::DeviceArrived {
        port_name: Some("COM3".to_string()),
    });

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port2, mut peer2) = provider.take_next_peer().await;
    assert_eq!(provider.active_handles.load(Ordering::SeqCst), 1);

    // Verify ZERO zombie handles existed during EVERY single provider.open() call!
    let recorded = provider.active_during_open.lock().clone();
    assert!(
        recorded.iter().all(|&n| n == 0),
        "expected 0 active handles during every open(), got {recorded:?}"
    );

    // The EXACT SAME TCP client resumes bidirectional I/O seamlessly without reconnecting!
    assert_eq!(session.status().human_clients, 1);
    tcp_client.write_all(b"ping2\r").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer2.stream, 6).await, b"ping2\r");
    peer2.stream.write_all(b"pong2\r\n").await.unwrap();
    assert_eq!(read_exact_timeout(&mut tcp_client, 7).await, b"pong2\r\n");

    session.stop().await;
    assert_eq!(provider.active_handles.load(Ordering::SeqCst), 0);
}

// ---------------------------------------------------------------------------
// Test 7: BoundedRingBuffer 100,000-line stress test
// ---------------------------------------------------------------------------

#[test]
fn test_bounded_ring_buffer_stress_100k_lines() {
    let policy = BufferPolicy::default(); // max_lines=3000, max_bytes=512KB, max_single_line=4096
    let mut ring = BoundedRingBuffer::new(policy.clone());

    let oversized_utf8 = "棱镜串口_".repeat(500); // > 4096 bytes
    for i in 1..=100_000u64 {
        let entry = if i % 100 == 0 {
            ring.push(LogKind::RxData, &oversized_utf8)
        } else {
            ring.push(
                LogKind::RxData,
                format!("line-{i:06}: [ 123.456] rkisp0 frame={i} status=ok"),
            )
        };
        assert_eq!(entry.seq, i);
        assert!(entry.text.len() <= policy.max_single_line_bytes);
    }

    assert!(ring.len() <= policy.max_lines);
    assert!(ring.total_bytes() <= policy.max_bytes);
    assert_eq!(ring.latest_seq(), 100_000);

    // Verify strictly monotonic sequences in retained window
    let all_retained = ring.read_tail(policy.max_lines);
    assert_eq!(all_retained.entries.len(), ring.len());
    for pair in all_retained.entries.windows(2) {
        assert_eq!(pair[1].seq, pair[0].seq + 1);
    }

    let oldest_seq = all_retained.entries.first().unwrap().seq;
    assert!(oldest_seq > 1);

    // `since_seq` before oldest -> truncated = true
    let truncated_res = ring.read_since(1, 50);
    assert!(truncated_res.truncated);
    assert_eq!(truncated_res.entries.len(), 50);
    assert_eq!(truncated_res.entries[0].seq, oldest_seq);

    // `since_seq` right before oldest -> truncated = false
    let exact_res = ring.read_since(oldest_seq - 1, 50);
    assert!(!exact_res.truncated);
    assert_eq!(exact_res.entries.len(), 50);
    assert_eq!(exact_res.entries[0].seq, oldest_seq);
}

// ---------------------------------------------------------------------------
// Test 8: 10-concurrent-agent strict FIFO ordering + QueueFull test
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_ten_concurrent_agents_strict_fifo_and_queue_full() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let board = BoardConfig::new("RV1106-FIFO", "COM3", 0);
    let session = BoardSession::start(
        board,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer) = provider.take_next_peer().await;

    // Mock board task: reads each command line (`cmd_N\r`) and replies `OUT_N\n`
    let executed_order = Arc::new(Mutex::new(Vec::<usize>::new()));
    let executed_order_clone = Arc::clone(&executed_order);
    let board_task = tokio::spawn(async move {
        let mut line = Vec::new();
        let mut buf = [0u8; 64];
        while let Ok(n) = peer.stream.read(&mut buf).await {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\r' {
                    let cmd = String::from_utf8_lossy(&line).to_string();
                    line.clear();
                    if let Some(num_str) = cmd.strip_prefix("cmd_") {
                        let idx: usize = num_str.parse().unwrap();
                        executed_order_clone.lock().push(idx);
                        let reply = format!("OUT_{idx}\n");
                        peer.stream.write_all(reply.as_bytes()).await.unwrap();
                    }
                } else {
                    line.push(b);
                }
            }
        }
    });

    // Submit 10 agents sequentially into the coordinator's FIFO queue before awaiting completion
    let mut handles = Vec::with_capacity(10);
    for i in 0..10usize {
        let s = Arc::clone(&session);
        let expected_marker = format!("OUT_{i}\n");
        let payload = Bytes::from(format!("cmd_{i}\r"));
        let handle = tokio::spawn(async move {
            s.submit_agent_task(AgentTaskRequest::command_with_predicate(
                format!("cmd_{i}"),
                payload,
                move |out| out.contains(&expected_marker),
                None,
                Duration::from_secs(5),
                HumanActivePolicy::Wait,
            ))
            .await
        });
        handles.push((i, handle));
        // Yield briefly so spawn order deterministically enters FIFO order 0..9
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    for (i, handle) in handles {
        let outcome = handle.await.unwrap().unwrap();
        match outcome {
            AgentTaskOutcome::Completed { output, .. } => {
                assert_eq!(output, format!("OUT_{i}\n"));
            }
            other => panic!("agent {i} expected Completed, got {other:?}"),
        }
    }

    assert_eq!(
        *executed_order.lock(),
        (0..10).collect::<Vec<usize>>(),
        "10 concurrent agents must execute in strict FIFO order without interleaving"
    );

    session.stop().await;
    board_task.abort();

    // --- QueueFull test with max_queue_depth = 2 ---
    let provider2 = Arc::new(MockSerialProvider::new());
    let hotplug2 = Arc::new(MockHotplugWatcher::new());
    let cancel2 = CancellationToken::new();
    let board2 = BoardConfig::new("RV1106-SmallQ", "COM4", 0);
    let session2 = BoardSession::start_with_options(
        board2,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        ReconnectPolicy::default(),
        2, // max_queue_depth = 2
        Arc::clone(&provider2),
        Arc::clone(&hotplug2),
        None,
        &cancel2,
    )
    .await
    .unwrap();

    wait_link_state(&session2, PortLinkState::Connected).await;
    let (_p2, mut peer2) = provider2.take_next_peer().await;

    // 1 active task + 2 queued tasks = full!
    let active_s = Arc::clone(&session2);
    let _active = tokio::spawn(async move {
        active_s
            .submit_agent_task(AgentTaskRequest::command_with_predicate(
                "block_active",
                Bytes::from_static(b"a\r"),
                |out| out.contains("NEVER"),
                None,
                Duration::from_secs(10),
                HumanActivePolicy::Wait,
            ))
            .await
    });
    assert_eq!(read_exact_timeout(&mut peer2.stream, 2).await, b"a\r");

    let q1_s = Arc::clone(&session2);
    let _q1 = tokio::spawn(async move {
        q1_s.submit_agent_task(AgentTaskRequest::send_key(
            "q1",
            Bytes::from_static(b"1"),
            Duration::from_secs(10),
            HumanActivePolicy::Wait,
        ))
        .await
    });
    let q2_s = Arc::clone(&session2);
    let _q2 = tokio::spawn(async move {
        q2_s.submit_agent_task(AgentTaskRequest::send_key(
            "q2",
            Bytes::from_static(b"2"),
            Duration::from_secs(10),
            HumanActivePolicy::Wait,
        ))
        .await
    });

    tokio::time::timeout(Duration::from_secs(2), async {
        while session2.status().queue_depth < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("queue depth should reach 2");

    // 4th task MUST be rejected with CoreError::QueueFull { capacity: 2 }
    let overflow = session2
        .submit_agent_task(AgentTaskRequest::send_key(
            "q3",
            Bytes::from_static(b"3"),
            Duration::from_secs(10),
            HumanActivePolicy::Wait,
        ))
        .await;
    assert!(
        matches!(overflow, Err(CoreError::QueueFull { capacity: 2 })),
        "expected QueueFull(2), got {overflow:?}"
    );

    session2.stop().await;
}

// ---------------------------------------------------------------------------
// Test 9: SessionManager multi-board isolation & lifecycle management
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_session_manager_multi_board_isolation() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let manager = SessionManager::new(
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
    );

    let cfg1 = BoardConfig::new("RV1106-主板", "COM3", 0);
    let cfg2 = BoardConfig::new("RV1106-副板", "COM5", 0);
    let id1 = cfg1.id.clone();

    let s1 = manager.start_board(cfg1.clone()).await.unwrap();
    let s2 = manager.start_board(cfg2.clone()).await.unwrap();

    wait_link_state(&s1, PortLinkState::Connected).await;
    wait_link_state(&s2, PortLinkState::Connected).await;

    // Collect mock serial peers by port name
    let (p_a, peer_a) = provider.take_next_peer().await;
    let (_p_b, peer_b) = provider.take_next_peer().await;
    let (mut peer_com3, mut peer_com5) = if p_a == "COM3" {
        (peer_a, peer_b)
    } else {
        (peer_b, peer_a)
    };

    // Target resolution order: case-insensitive COM -> exact alias -> board ID
    assert_eq!(manager.get_session("com3").unwrap().id(), &id1);
    assert_eq!(manager.get_session("RV1106-主板").unwrap().id(), &id1);
    assert_eq!(manager.get_session(&id1).unwrap().id(), &id1);
    assert!(matches!(
        manager.get_session("COM99"),
        Err(CoreError::BoardNotFound(_))
    ));

    // Duplicate port start is rejected cleanly
    let dup = BoardConfig::new("Other", "com3", 0);
    assert!(matches!(
        manager.start_board(dup).await,
        Err(CoreError::BoardAlreadyRunning(_))
    ));

    // Case-insensitive duplicate alias across active boards is rejected cleanly
    let dup_alias = BoardConfig::new("rv1106-主板", "COM9", 0);
    assert!(matches!(
        manager.start_board(dup_alias).await,
        Err(CoreError::ConfigValidation(_))
    ));

    // Pause board 1 (COM3) -> board 2 (COM5) MUST remain completely unaffected!
    manager.set_manual_pause("com3", true).await.unwrap();
    let res1 = s1
        .submit_agent_task(AgentTaskRequest::send_key(
            "k1",
            Bytes::from_static(b"x"),
            Duration::from_secs(2),
            HumanActivePolicy::Reject,
        ))
        .await
        .unwrap();
    assert!(matches!(res1, AgentTaskOutcome::PausedByHuman { .. }));

    let res2 = s2
        .submit_agent_task(AgentTaskRequest::send_key(
            "k2",
            Bytes::from_static(b"ok5\r"),
            Duration::from_secs(2),
            HumanActivePolicy::Reject,
        ))
        .await
        .unwrap();
    assert!(matches!(res2, AgentTaskOutcome::Completed { .. }));
    assert_eq!(read_exact_timeout(&mut peer_com5.stream, 4).await, b"ok5\r");

    // Verify zero cross-talk: COM3 serial peer received nothing from COM5
    let mut probe = [0u8; 8];
    assert!(
        tokio::time::timeout(Duration::from_millis(50), peer_com3.stream.read(&mut probe))
            .await
            .is_err()
    );

    // Global manual pause affects all running boards
    manager.set_global_manual_pause(true).await.unwrap();
    assert!(matches!(
        s2.coordinator().state(),
        HumanInterventionState::ManualPaused { .. }
    ));

    manager.set_global_manual_pause(false).await.unwrap();
    assert_eq!(s1.coordinator().state(), HumanInterventionState::Idle);
    assert_eq!(s2.coordinator().state(), HumanInterventionState::Idle);

    // `stop_board` stops session & keeps stopped metadata; `remove_board` removes it
    manager.stop_board("COM3").await.unwrap();
    assert!(matches!(
        manager.get_session("COM3"),
        Err(CoreError::BoardNotFound(_))
    ));
    let statuses = manager.list_statuses();
    assert_eq!(statuses.len(), 2);
    assert!(
        !statuses
            .iter()
            .find(|s| s.port_name == "COM3")
            .unwrap()
            .enabled
    );

    // Stopped board MUST NOT shadow a new running board on the same COM port or alias!
    let replacement_cfg = BoardConfig::new("RV1106-主板", "COM3", 0);
    let replacement_id = replacement_cfg.id.clone();
    let replacement_session = manager.start_board(replacement_cfg).await.unwrap();
    wait_link_state(&replacement_session, PortLinkState::Connected).await;
    assert_eq!(manager.get_session("COM3").unwrap().id(), &replacement_id);
    assert_eq!(
        manager.get_session("RV1106-主板").unwrap().id(),
        &replacement_id
    );

    manager.remove_board(&replacement_id).await.unwrap();
    manager.remove_board("RV1106-主板").await.unwrap();
    assert_eq!(manager.list_statuses().len(), 1);

    manager.shutdown_all().await;
    assert_eq!(provider.active_handles.load(Ordering::SeqCst), 0);

    // Starting a new board after `shutdown_all()` is cleanly rejected
    let after_shutdown = BoardConfig::new("AfterShutdown", "COM8", 0);
    assert!(matches!(
        manager.start_board(after_shutdown).await,
        Err(CoreError::CoordinatorClosed)
    ));
}

// ---------------------------------------------------------------------------
// Test 10: TX-only disconnect propagation + stalled TX cancellation (M-1 / M-3)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_tx_only_disconnect_propagates_and_recovers() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let reconnect_policy = ReconnectPolicy {
        arrival_settle_delay: Duration::from_millis(10),
        initial_backoff: Duration::from_millis(40),
        max_backoff: Duration::from_millis(80),
    };

    let board = BoardConfig::new("RV1106-TxFail", "COM6", 0);
    let session = BoardSession::start_with_options(
        board,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        reconnect_policy,
        64,
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        None,
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_p1, peer1) = provider.take_next_peer().await;
    assert_eq!(provider.active_handles.load(Ordering::SeqCst), 1);

    // Inject TX-ONLY disconnect error while RX stays completely idle and NO hotplug fires!
    peer1.fail_tx_only.store(true, Ordering::SeqCst);

    let outcome = session
        .submit_agent_task(AgentTaskRequest::send_key(
            "probe",
            Bytes::from_static(b"ls\r"),
            Duration::from_secs(2),
            HumanActivePolicy::Reject,
        ))
        .await
        .unwrap();
    assert_eq!(outcome, AgentTaskOutcome::PortOffline);

    // Supervisor must observe TX error, drop active handle to 0, transition to Reconnecting,
    // and automatically recover via backoff to Connected!
    let (_p2, mut peer2) = tokio::time::timeout(Duration::from_secs(3), provider.take_next_peer())
        .await
        .expect("supervisor must reconnect after TX-only disconnect");
    wait_link_state(&session, PortLinkState::Connected).await;

    // Anti-zombie check: EVERY open() observed 0 active handles
    let recorded = provider.active_during_open.lock().clone();
    assert_eq!(recorded, vec![0, 0]);

    // Recovered connection works normally
    let ok = session
        .submit_agent_task(AgentTaskRequest::send_key(
            "after_recover",
            Bytes::from_static(b"ok\r"),
            Duration::from_secs(2),
            HumanActivePolicy::Reject,
        ))
        .await
        .unwrap();
    assert!(matches!(ok, AgentTaskOutcome::Completed { .. }));
    assert_eq!(read_exact_timeout(&mut peer2.stream, 3).await, b"ok\r");

    // Verify stalled TX write is cancellable and NEVER deadlocks `session.stop()`!
    peer2.stall_tx.store(true, Ordering::SeqCst);
    let session_tx = Arc::clone(&session);
    let stalled_agent = tokio::spawn(async move {
        session_tx
            .submit_agent_task(AgentTaskRequest::send_key(
                "stalled",
                Bytes::from_static(b"stuck\r"),
                Duration::from_secs(10),
                HumanActivePolicy::Reject,
            ))
            .await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;

    tokio::time::timeout(Duration::from_secs(2), session.stop())
        .await
        .expect("BoardSession::stop() must not deadlock while serial TX write is stalled");
    assert_eq!(provider.active_handles.load(Ordering::SeqCst), 0);
    let _ = stalled_agent.await;
}

// ---------------------------------------------------------------------------
// Test 11: HumanActivePolicy::Wait expires cleanly at timeout_ms (M-3)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_wait_policy_expires_at_timeout_when_human_locked_or_paused() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let board = BoardConfig::new("RV1106-WaitTimeout", "COM7", 0);
    let session = BoardSession::start(
        board,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer) = provider.take_next_peer().await;

    let mut client = TcpStream::connect(session.local_tcp_addr()).await.unwrap();
    wait_client_count(&session, 1).await;

    // 1. Lock in HumanInteractiveLock (`top\r`) -> Wait task must time out instead of hanging!
    client.write_all(b"top\r").await.unwrap();
    assert_eq!(read_exact_timeout(&mut peer.stream, 4).await, b"top\r");
    wait_coordinator_state(&session, |s| {
        matches!(s, HumanInterventionState::HumanInteractiveLock { .. })
    })
    .await;

    let wait_res = tokio::time::timeout(
        Duration::from_secs(2),
        session.submit_agent_task(AgentTaskRequest::send_key(
            "wait_in_lock",
            Bytes::from_static(b"ls\r"),
            Duration::from_millis(120),
            HumanActivePolicy::Wait,
        )),
    )
    .await
    .expect("Wait task must not hang forever during HumanInteractiveLock")
    .unwrap();
    assert!(
        matches!(
            wait_res,
            AgentTaskOutcome::Timeout {
                ref partial_output,
                truncated: false,
                ..
            } if partial_output.is_empty()
        ),
        "expected Timeout while in HumanInteractiveLock, got {wait_res:?}"
    );

    // 2. Also verify in ManualPaused -> Wait task times out cleanly!
    session.set_manual_pause(true).await.unwrap();
    let wait_paused = tokio::time::timeout(
        Duration::from_secs(2),
        session.submit_agent_task(AgentTaskRequest::send_key(
            "wait_in_manual_pause",
            Bytes::from_static(b"ls\r"),
            Duration::from_millis(120),
            HumanActivePolicy::Wait,
        )),
    )
    .await
    .expect("Wait task must not hang forever during ManualPaused")
    .unwrap();
    assert!(
        matches!(wait_paused, AgentTaskOutcome::Timeout { .. }),
        "expected Timeout while in ManualPaused, got {wait_paused:?}"
    );

    session.stop().await;
}

// ---------------------------------------------------------------------------
// Test 12: High-throughput RX burst (>500 32-byte chunks) + >256KB sliding-tail
//          capture + trailing completion marker + split multi-byte UTF-8 (B-1 / M-3)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_high_throughput_rx_burst_tail_truncation_and_split_utf8() {
    let provider = Arc::new(MockSerialProvider::new());
    let hotplug = Arc::new(MockHotplugWatcher::new());
    let cancel = CancellationToken::new();

    let board = BoardConfig::new("RV1106-Burst", "COM8", 0);
    let session = BoardSession::start(
        board,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        Arc::clone(&provider),
        Arc::clone(&hotplug),
        &cancel,
    )
    .await
    .unwrap();

    wait_link_state(&session, PortLinkState::Connected).await;
    let (_port, mut peer) = provider.take_next_peer().await;

    let marker = "__CP_E_deadbeef:0__";
    let session_agent = Arc::clone(&session);
    let agent_handle = tokio::spawn(async move {
        session_agent
            .submit_agent_task(AgentTaskRequest::command_with_predicate(
                "burst_cmd",
                Bytes::from_static(b"burst_cmd\r"),
                move |out| out.contains(marker),
                None,
                Duration::from_secs(10),
                HumanActivePolicy::Reject,
            ))
            .await
    });

    assert_eq!(
        read_exact_timeout(&mut peer.stream, 10).await,
        b"burst_cmd\r"
    );

    // Build > 288 KB payload of multi-byte UTF-8 ("棱镜串口_" = 13 bytes, NOT a divisor of 32,
    // so nearly every 32-byte chunk splits a multi-byte UTF-8 character across chunk boundaries!)
    // followed by the trailing marker. Total chunks > 9,000 (>> 500)!
    let mut payload = Vec::with_capacity(300 * 1024);
    let unit = "棱镜串口_".as_bytes();
    while payload.len() < MAX_AGENT_OUTPUT_BYTES + 36 * 1024 {
        payload.extend_from_slice(unit);
    }
    payload.extend_from_slice(b"\n__CP_E_deadbeef:0__\n");

    let chunk_count = payload.chunks(32).count();
    assert!(chunk_count > 500, "expected >500 32-byte chunks");

    for chunk in payload.chunks(32) {
        peer.stream.write_all(chunk).await.unwrap();
    }
    peer.stream.flush().await.unwrap();

    let outcome = tokio::time::timeout(Duration::from_secs(10), agent_handle)
        .await
        .expect("high-throughput burst command must complete without timing out")
        .unwrap()
        .unwrap();

    match outcome {
        AgentTaskOutcome::Completed {
            output, truncated, ..
        } => {
            assert!(
                truncated,
                "output exceeding 256 KB must report truncated = true"
            );
            assert!(
                output.len() <= MAX_AGENT_OUTPUT_BYTES,
                "output length {} must not exceed MAX_AGENT_OUTPUT_BYTES ({})",
                output.len(),
                MAX_AGENT_OUTPUT_BYTES
            );
            assert!(
                output.contains(marker),
                "sliding-tail output must retain trailing completion marker"
            );
            assert!(
                !output.contains('\u{FFFD}'),
                "split multi-byte UTF-8 across 32-byte chunks and tail trim must decode cleanly with zero U+FFFD"
            );
            assert!(
                output.contains("棱镜串口_"),
                "valid UTF-8 payload content must be preserved"
            );
        }
        other => panic!("expected Completed, got {other:?}"),
    }

    session.stop().await;
}
