use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use parking_lot::{Mutex, RwLock};
use tokio::io::AsyncReadExt;
use tokio::sync::{broadcast, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

use crate::config::{BoardConfig, BoardId, BufferPolicy, CoordinatorPolicy};
use crate::coordinator::{
    execute_command_on_coordinator, send_key_on_coordinator, AgentTaskOutcome, AgentTaskRequest,
    ExecRequest, ExecResponse, SendKeyRequest, SendKeyResponse, WriteCoordinator,
    DEFAULT_MAX_QUEUE_DEPTH,
};
use crate::error::CoreError;
use crate::serial::{
    HotplugWatcher, LinkTermination, PortLinkState, ReconnectPolicy, ReconnectSupervisor,
    SerialPortProvider, SerialTransport,
};
use crate::session::events::{BoardRuntimeStatus, LogEntry, LogKind, LogReadResult, SessionEvent};
use crate::session::ring_buffer::{BoundedRingBuffer, LineAssembler};
use crate::tcp_gateway::{start_tcp_gateway, TcpGatewayConfig, TcpGatewayHandle};

/// Bounded broadcast channel capacity for raw serial RX byte chunks.
pub const RX_BYTES_CHANNEL_CAPACITY: usize = 256;

/// Bounded broadcast channel capacity for structured log entries.
pub const LOG_EVENT_CHANNEL_CAPACITY: usize = 256;

/// Stack buffer size for each serial RX read call.
const RX_READ_BUF_BYTES: usize = 4096;

/// Idle flush interval for partial RX lines (so prompts & `top` frames without
/// trailing `\n` become visible promptly in `BoundedRingBuffer`).
pub const PARTIAL_LINE_FLUSH_DELAY: Duration = Duration::from_millis(150);

struct BoardSessionTasks {
    tcp_gateway: TcpGatewayHandle,
    supervisor_task: JoinHandle<()>,
    coordinator_task: JoinHandle<()>,
    status_task: JoinHandle<()>,
}

/// Per-board isolated runtime domain combining:
/// - `ReconnectSupervisor` (hotplug & anti-zombie serial handle management)
/// - `TcpGatewayHandle` (stays alive across serial hotplug reconnects!)
/// - `WriteCoordinator` (single-ownership TX + human-first state machine + FIFO queue)
/// - `BoundedRingBuffer` (strictly bounded, always-readable log buffer)
/// - Non-blocking RX fan-out (`rx_bytes_tx`, `log_event_tx`, coordinator observer)
pub struct BoardSession {
    id: BoardId,
    config: BoardConfig,
    coordinator_policy: RwLock<CoordinatorPolicy>,
    local_tcp_addr: SocketAddr,
    ring_buffer: Arc<RwLock<BoundedRingBuffer>>,
    rx_bytes_tx: broadcast::Sender<Bytes>,
    log_event_tx: broadcast::Sender<LogEntry>,
    coordinator: Arc<WriteCoordinator>,
    link_state_rx: watch::Receiver<PortLinkState>,
    human_clients_rx: watch::Receiver<usize>,
    status_rx: watch::Receiver<BoardRuntimeStatus>,
    cancel_token: CancellationToken,
    tasks: Mutex<Option<BoardSessionTasks>>,
}

impl BoardSession {
    /// Starts a standalone [`BoardSession`] with default [`ReconnectPolicy`] and
    /// default agent queue capacity (`64`).
    pub async fn start<P, H>(
        config: BoardConfig,
        coordinator_policy: CoordinatorPolicy,
        buffer_policy: BufferPolicy,
        provider: Arc<P>,
        hotplug: Arc<H>,
        parent_cancel: &CancellationToken,
    ) -> Result<Arc<Self>, CoreError>
    where
        P: SerialPortProvider,
        H: HotplugWatcher,
    {
        Self::start_with_options(
            config,
            coordinator_policy,
            buffer_policy,
            ReconnectPolicy::default(),
            DEFAULT_MAX_QUEUE_DEPTH,
            provider,
            hotplug,
            None,
            parent_cancel,
        )
        .await
    }

    /// Starts a [`BoardSession`] with explicit reconnect policy, queue depth,
    /// and optional parent [`SessionEvent`] fan-out channel.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_with_options<P, H>(
        config: BoardConfig,
        coordinator_policy: CoordinatorPolicy,
        buffer_policy: BufferPolicy,
        reconnect_policy: ReconnectPolicy,
        max_queue_depth: usize,
        provider: Arc<P>,
        hotplug: Arc<H>,
        session_events_tx: Option<broadcast::Sender<SessionEvent>>,
        parent_cancel: &CancellationToken,
    ) -> Result<Arc<Self>, CoreError>
    where
        P: SerialPortProvider,
        H: HotplugWatcher,
    {
        let board_cancel = parent_cancel.child_token();
        let ring_buffer = Arc::new(RwLock::new(BoundedRingBuffer::new(buffer_policy.clone())));
        let (rx_bytes_tx, _rx_bytes_rx) = broadcast::channel::<Bytes>(RX_BYTES_CHANNEL_CAPACITY);
        let (log_event_tx, _log_event_rx) =
            broadcast::channel::<LogEntry>(LOG_EVENT_CHANNEL_CAPACITY);

        let (coordinator, coordinator_task) = WriteCoordinator::spawn_with_queue_depth(
            config.id.clone(),
            coordinator_policy.clone(),
            max_queue_depth,
            Arc::clone(&ring_buffer),
            log_event_tx.clone(),
            board_cancel.child_token(),
        );

        let tcp_gateway = match start_tcp_gateway(
            TcpGatewayConfig::new(config.tcp_port),
            coordinator.human_tx(),
            rx_bytes_tx.clone(),
            board_cancel.child_token(),
        )
        .await
        {
            Ok(gw) => gw,
            Err(err) => {
                board_cancel.cancel();
                let _ = coordinator_task.await;
                return Err(err);
            }
        };

        let local_tcp_addr = tcp_gateway.local_addr();
        let human_clients_rx = tcp_gateway.client_count_rx();

        let supervisor = ReconnectSupervisor::new(
            provider,
            hotplug,
            config.port_name.clone(),
            config.serial,
            config.auto_reconnect,
            reconnect_policy,
        );
        let link_state_rx = supervisor.state_rx();
        // Capture initial link state & status_task receiver BEFORE spawning
        // `supervisor_task` so the first `Disconnected -> Connected` transition
        // can never race ahead of `status_task`.
        let initial_link_state = *link_state_rx.borrow();
        let mut status_link_rx = link_state_rx.clone();

        let initial_status = build_runtime_status(
            &config,
            local_tcp_addr.port(),
            initial_link_state,
            *human_clients_rx.borrow(),
            &coordinator.snapshot(),
        );
        let (status_tx, status_rx) = watch::channel(initial_status);

        // Spawn serial supervisor + RX pump task.
        let sup_cancel = board_cancel.child_token();
        let sup_coordinator = Arc::clone(&coordinator);
        let sup_rx_bytes_tx = rx_bytes_tx.clone();
        let sup_ring_buffer = Arc::clone(&ring_buffer);
        let sup_log_event_tx = log_event_tx.clone();
        let max_single_line_bytes = buffer_policy.max_single_line_bytes;

        let supervisor_task = tokio::spawn(async move {
            supervisor
                .run(sup_cancel, move |transport, link_cancel| {
                    let coordinator = Arc::clone(&sup_coordinator);
                    let rx_bytes_tx = sup_rx_bytes_tx.clone();
                    let ring_buffer = Arc::clone(&sup_ring_buffer);
                    let log_event_tx = sup_log_event_tx.clone();
                    async move {
                        run_connected_serial_io(
                            transport,
                            coordinator,
                            rx_bytes_tx,
                            ring_buffer,
                            log_event_tx,
                            max_single_line_bytes,
                            link_cancel,
                        )
                        .await
                    }
                })
                .await;
        });

        // Spawn status aggregator + optional SessionEvent broadcaster task.
        let status_cancel = board_cancel.child_token();
        let status_config = config.clone();
        let status_tcp_port = local_tcp_addr.port();
        let mut status_clients_rx = human_clients_rx.clone();
        let mut status_coord_rx = coordinator.snapshot_rx();
        let status_ring = Arc::clone(&ring_buffer);
        let status_log_tx = log_event_tx.clone();
        let mut status_log_rx = session_events_tx.as_ref().map(|_| log_event_tx.subscribe());

        let status_task = tokio::spawn(async move {
            let mut last_link_state = initial_link_state;
            loop {
                tokio::select! {
                    _ = status_cancel.cancelled() => break,
                    res = status_link_rx.changed() => {
                        if res.is_err() {
                            break;
                        }
                        let next_link = *status_link_rx.borrow_and_update();
                        if next_link != last_link_state {
                            last_link_state = next_link;
                            let entry = {
                                let mut ring = status_ring.write();
                                ring.push(
                                    LogKind::StateChange,
                                    format!("[System] {} link state -> {:?}", status_config.port_name, next_link),
                                )
                            };
                            let _ = status_log_tx.send(entry);
                        }
                    }
                    res = status_clients_rx.changed() => {
                        if res.is_err() {
                            break;
                        }
                        let _ = status_clients_rx.borrow_and_update();
                    }
                    res = status_coord_rx.changed() => {
                        if res.is_err() {
                            break;
                        }
                        let _ = status_coord_rx.borrow_and_update();
                    }
                    maybe_log = async {
                        match status_log_rx.as_mut() {
                            Some(rx) => rx.recv().await,
                            None => std::future::pending().await,
                        }
                    }, if status_log_rx.is_some() => {
                        match maybe_log {
                            Ok(entry) => {
                                if let Some(tx) = &session_events_tx {
                                    let _ = tx.send(SessionEvent::LogAppended {
                                        board_id: status_config.id.clone(),
                                        entry,
                                    });
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => {
                                status_log_rx = None;
                            }
                        }
                        continue;
                    }
                }

                let next_status = build_runtime_status(
                    &status_config,
                    status_tcp_port,
                    *status_link_rx.borrow(),
                    *status_clients_rx.borrow(),
                    &status_coord_rx.borrow(),
                );
                let modified = status_tx.send_if_modified(|current| {
                    if *current != next_status {
                        *current = next_status.clone();
                        true
                    } else {
                        false
                    }
                });
                if modified {
                    if let Some(tx) = &session_events_tx {
                        let _ = tx.send(SessionEvent::StatusChanged(next_status));
                    }
                }
            }
        });

        info!(
            board_id = %config.id,
            alias = %config.alias,
            port = %config.port_name,
            tcp_addr = %local_tcp_addr,
            "board session started"
        );

        Ok(Arc::new(Self {
            id: config.id.clone(),
            config,
            coordinator_policy: RwLock::new(coordinator_policy),
            local_tcp_addr,
            ring_buffer,
            rx_bytes_tx,
            log_event_tx,
            coordinator,
            link_state_rx,
            human_clients_rx,
            status_rx,
            cancel_token: board_cancel,
            tasks: Mutex::new(Some(BoardSessionTasks {
                tcp_gateway,
                supervisor_task,
                coordinator_task,
                status_task,
            })),
        }))
    }

    /// Returns this board's stable identifier.
    #[must_use]
    pub fn id(&self) -> &BoardId {
        &self.id
    }

    /// Returns this board's configuration snapshot.
    #[must_use]
    pub const fn config(&self) -> &BoardConfig {
        &self.config
    }

    /// Returns the actual bound loopback TCP gateway address (`127.0.0.1:<port>`).
    #[must_use]
    pub const fn local_tcp_addr(&self) -> SocketAddr {
        self.local_tcp_addr
    }

    /// Returns this board's [`WriteCoordinator`] handle.
    #[must_use]
    pub fn coordinator(&self) -> &Arc<WriteCoordinator> {
        &self.coordinator
    }

    /// Always-readable tail query on this board's bounded log ring buffer.
    /// Never blocks on human intervention or serial offline state.
    #[must_use]
    pub fn read_logs_tail(&self, limit: usize) -> LogReadResult {
        self.ring_buffer.read().read_tail(limit)
    }

    /// Always-readable filtered tail query (`events_only = true` excludes `RxData`).
    #[must_use]
    pub fn read_logs_tail_filtered(&self, limit: usize, events_only: bool) -> LogReadResult {
        self.ring_buffer
            .read()
            .read_tail_filtered(limit, events_only)
    }

    /// Always-readable incremental query returning entries with `seq > since_seq`.
    /// Never blocks on human intervention or serial offline state.
    #[must_use]
    pub fn read_logs_since(&self, since_seq: u64, limit: usize) -> LogReadResult {
        self.ring_buffer.read().read_since(since_seq, limit)
    }

    /// Always-readable filtered incremental query (`events_only = true` excludes `RxData`).
    #[must_use]
    pub fn read_logs_since_filtered(
        &self,
        since_seq: u64,
        limit: usize,
        events_only: bool,
    ) -> LogReadResult {
        self.ring_buffer
            .read()
            .read_since_filtered(since_seq, limit, events_only)
    }

    /// Clears retained entries in this board's ring buffer without resetting `seq`.
    pub fn clear_logs(&self) {
        self.ring_buffer.write().clear();
    }

    /// Returns the latest live [`BoardRuntimeStatus`] snapshot.
    /// Never blocks on human intervention or serial offline state.
    #[must_use]
    pub fn status(&self) -> BoardRuntimeStatus {
        let coord_snap = self.coordinator.snapshot();
        build_runtime_status(
            &self.config,
            self.local_tcp_addr.port(),
            *self.link_state_rx.borrow(),
            *self.human_clients_rx.borrow(),
            &coord_snap,
        )
    }

    /// Subscribes to live [`BoardRuntimeStatus`] updates.
    #[must_use]
    pub fn subscribe_status(&self) -> watch::Receiver<BoardRuntimeStatus> {
        self.status_rx.clone()
    }

    /// Subscribes to live structured [`LogEntry`] notifications.
    #[must_use]
    pub fn subscribe_logs(&self) -> broadcast::Receiver<LogEntry> {
        self.log_event_tx.subscribe()
    }

    /// Subscribes to raw serial RX byte stream fan-out.
    #[must_use]
    pub fn subscribe_rx_bytes(&self) -> broadcast::Receiver<Bytes> {
        self.rx_bytes_tx.subscribe()
    }

    /// Explicitly sets or clears `ManualPaused` on this board's write coordinator.
    pub async fn set_manual_pause(&self, paused: bool) -> Result<(), CoreError> {
        self.coordinator.set_manual_pause(paused).await
    }

    /// Updates this board's coordinator policy at runtime.
    pub async fn update_coordinator_policy(
        &self,
        policy: CoordinatorPolicy,
    ) -> Result<(), CoreError> {
        *self.coordinator_policy.write() = policy.clone();
        self.coordinator.update_policy(policy).await
    }

    /// Updates this board's bounded ring buffer policy at runtime.
    pub fn update_buffer_policy(&self, policy: BufferPolicy) {
        self.ring_buffer.write().update_policy(policy);
    }

    /// Submits an agent command/key write task to this board's FIFO coordinator.
    pub async fn submit_agent_task(
        &self,
        request: AgentTaskRequest,
    ) -> Result<AgentTaskOutcome, CoreError> {
        self.coordinator.submit_agent_task(request).await
    }

    /// Executes a command (`shell_marker` or `raw_line`) through this board's
    /// FIFO coordinator and output capture engine.
    pub async fn exec_command(&self, req: ExecRequest) -> Result<ExecResponse, CoreError> {
        let policy = self.coordinator_policy.read().clone();
        execute_command_on_coordinator(
            &self.coordinator,
            &self.config.port_name,
            &self.config.alias,
            &policy,
            req,
        )
        .await
    }

    /// Sends a control key (`ctrl_c`/`enter`/`esc`) or raw text payload through
    /// this board's human-first write coordinator.
    pub async fn send_key(&self, req: SendKeyRequest) -> Result<SendKeyResponse, CoreError> {
        let policy = self.coordinator_policy.read().clone();
        send_key_on_coordinator(
            &self.coordinator,
            &self.config.port_name,
            &self.config.alias,
            &policy,
            req,
        )
        .await
    }

    /// Gracefully stops this board session, deterministically awaiting all task
    /// teardowns so the physical serial handle and TCP listener port are released.
    pub async fn stop(&self) {
        self.cancel_token.cancel();
        let tasks = self.tasks.lock().take();
        if let Some(tasks) = tasks {
            tasks.tcp_gateway.shutdown().await;
            let _ = tasks.supervisor_task.await;
            let _ = tasks.coordinator_task.await;
            let _ = tasks.status_task.await;
            debug!(
                board_id = %self.id,
                port = %self.config.port_name,
                tcp_addr = %self.local_tcp_addr,
                "board session stopped cleanly"
            );
        }
    }
}

impl Drop for BoardSession {
    fn drop(&mut self) {
        self.cancel_token.cancel();
    }
}

fn build_runtime_status(
    config: &BoardConfig,
    tcp_port: u16,
    link_state: PortLinkState,
    human_clients: usize,
    coord: &crate::coordinator::CoordinatorSnapshot,
) -> BoardRuntimeStatus {
    let last_human_activity_ago_ms = coord
        .last_human_activity_at
        .map(|ts| u64::try_from(ts.elapsed().as_millis()).unwrap_or(u64::MAX));
    BoardRuntimeStatus {
        board_id: config.id.clone(),
        alias: config.alias.clone(),
        port_name: config.port_name.clone(),
        friendly_name: config.hardware_hint.clone(),
        tcp_port,
        enabled: config.enabled,
        link_state,
        human_clients,
        coordinator_state: coord.state.clone(),
        queue_depth: coord.queue_depth,
        last_human_cmd: coord.last_human_cmd.clone(),
        last_human_activity_ago_ms,
    }
}

/// Runs the active serial connection's RX read loop and coordinates deterministic
/// writer attach/detach so BOTH reader and writer handles are dropped BEFORE
/// `ReconnectSupervisor` transitions to `Reconnecting` or reopens the port.
async fn run_connected_serial_io<T: SerialTransport>(
    transport: T,
    coordinator: Arc<WriteCoordinator>,
    rx_bytes_tx: broadcast::Sender<Bytes>,
    ring_buffer: Arc<RwLock<BoundedRingBuffer>>,
    log_event_tx: broadcast::Sender<LogEntry>,
    max_single_line_bytes: usize,
    link_cancel: CancellationToken,
) -> LinkTermination {
    let (mut reader, writer) = transport.split();
    let (writer_err_tx, mut writer_err_rx) = oneshot::channel::<std::io::Error>();

    if coordinator
        .attach_writer(Box::new(writer), link_cancel.clone(), writer_err_tx)
        .await
        .is_err()
    {
        drop(reader);
        return LinkTermination::Cancelled;
    }

    let mut read_buf = [0u8; RX_READ_BUF_BYTES];
    let mut assembler = LineAssembler::new(max_single_line_bytes);
    let mut partial_flush_deadline: Option<Instant> = None;

    let termination = loop {
        let flush_deadline = partial_flush_deadline;
        let flush_sleep = async move {
            match flush_deadline {
                Some(dl) => tokio::time::sleep_until(dl).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(flush_sleep);

        tokio::select! {
            _ = link_cancel.cancelled() => {
                break LinkTermination::Cancelled;
            }
            writer_err = &mut writer_err_rx => {
                match writer_err {
                    Ok(err) => break LinkTermination::IoError(err),
                    Err(_) => {
                        // Writer detached externally or coordinator closed
                        if link_cancel.is_cancelled() {
                            break LinkTermination::Cancelled;
                        }
                        break LinkTermination::Eof;
                    }
                }
            }
            _ = &mut flush_sleep, if partial_flush_deadline.is_some() => {
                partial_flush_deadline = None;
                if let Some(line) = assembler.flush_partial() {
                    emit_rx_log(&ring_buffer, &log_event_tx, line);
                }
            }
            read_res = reader.read(&mut read_buf) => {
                match read_res {
                    Ok(0) => {
                        break LinkTermination::Eof;
                    }
                    Ok(n) => {
                        let chunk = Bytes::copy_from_slice(&read_buf[..n]);
                        // 1. Non-blocking fan-out to all TCP/Telnet clients & subscribers
                        let _ = rx_bytes_tx.send(chunk.clone());
                        // 2. Non-blocking bounded observation to WriteCoordinator
                        coordinator.try_observe_rx(chunk.clone());
                        // 3. Streaming line assembly -> BoundedRingBuffer + log broadcast
                        let completed_lines = assembler.push_bytes(&chunk);
                        if !completed_lines.is_empty() {
                            emit_rx_lines(&ring_buffer, &log_event_tx, completed_lines);
                        }
                        partial_flush_deadline = if assembler.has_partial() {
                            Some(Instant::now() + PARTIAL_LINE_FLUSH_DELAY)
                        } else {
                            None
                        };
                    }
                    Err(err) => {
                        break LinkTermination::IoError(err);
                    }
                }
            }
        }
    };

    if let Some(line) = assembler.flush_partial() {
        emit_rx_log(&ring_buffer, &log_event_tx, line);
    }

    // Drop reader explicitly and await writer drop in coordinator BEFORE returning!
    drop(reader);
    coordinator.detach_writer().await;

    termination
}

fn emit_rx_log(
    ring_buffer: &RwLock<BoundedRingBuffer>,
    log_event_tx: &broadcast::Sender<LogEntry>,
    line: String,
) {
    let entry = {
        let mut ring = ring_buffer.write();
        ring.push(LogKind::RxData, line)
    };
    let _ = log_event_tx.send(entry);
}

fn emit_rx_lines(
    ring_buffer: &RwLock<BoundedRingBuffer>,
    log_event_tx: &broadcast::Sender<LogEntry>,
    lines: Vec<String>,
) {
    let entries: Vec<LogEntry> = {
        let mut ring = ring_buffer.write();
        lines
            .into_iter()
            .map(|line| ring.push(LogKind::RxData, line))
            .collect()
    };
    for entry in entries {
        let _ = log_event_tx.send(entry);
    }
}
