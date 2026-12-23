use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use parking_lot::{Mutex, RwLock};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc, oneshot, watch, Notify};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::config::{BoardId, CoordinatorPolicy};
use crate::coordinator::interactive_guard::InteractiveGuard;
use crate::coordinator::queue::{
    AgentCompletion, AgentTaskOutcome, AgentTaskRequest, BoundedAgentQueue, CompletionPredicate,
    HumanActivePolicy, QueuedAgentTask, DEFAULT_MAX_QUEUE_DEPTH, MAX_AGENT_OUTPUT_BYTES,
};
use crate::coordinator::state_machine::{HumanInterventionState, HumanStateMachine};
use crate::error::CoreError;
use crate::session::events::{unix_timestamp_ms, LogEntry, LogKind};
use crate::session::ring_buffer::BoundedRingBuffer;
use crate::tcp_gateway::HumanInputChunk;

/// Bounded human input channel capacity (`TCP clients -> WriteCoordinator`).
pub const HUMAN_CHANNEL_CAPACITY: usize = 256;

/// Bounded byte capacity for the coalescing RX observer buffer (`512 KB`).
/// Under extreme UART bursts, oldest bytes are dropped so newest completion
/// markers and prompts are always preserved without ever blocking Serial RX.
pub const RX_OBS_BUFFER_MAX_BYTES: usize = 512 * 1024;

/// Bounded control channel capacity (`BoardSession/SessionManager -> WriteCoordinator`).
pub const CTRL_CHANNEL_CAPACITY: usize = 32;

/// Default per-write TX timeout preventing hung USB-UART drivers from stalling
/// or deadlocking `BoardSession::stop()` / `DetachWriter`.
pub const DEFAULT_SERIAL_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Single-ownership type-erased serial writer held exclusively by the
/// [`WriteCoordinator`] actor task (never wrapped in `Arc<Mutex<...>>`).
pub type BoxedSerialWriter = Box<dyn AsyncWrite + Unpin + Send + 'static>;

/// Live snapshot published by [`WriteCoordinator`] on every state/queue update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinatorSnapshot {
    pub state: HumanInterventionState,
    pub queue_depth: usize,
    pub last_human_cmd: Option<String>,
    pub last_human_activity_at: Option<Instant>,
}

impl Default for CoordinatorSnapshot {
    fn default() -> Self {
        Self {
            state: HumanInterventionState::Idle,
            queue_depth: 0,
            last_human_cmd: None,
            last_human_activity_at: None,
        }
    }
}

/// Strictly byte-bounded coalescing RX observer buffer shared between the
/// Serial RX task (producer) and [`WriteCoordinatorActor`] (consumer).
/// Locks are held only for microsecond in-memory copies and NEVER across `.await`.
struct RxObsBuffer {
    bytes: VecDeque<u8>,
    lagged: bool,
}

impl RxObsBuffer {
    fn new() -> Self {
        Self {
            bytes: VecDeque::new(),
            lagged: false,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        if chunk.len() >= RX_OBS_BUFFER_MAX_BYTES {
            let dropped = !self.bytes.is_empty() || chunk.len() > RX_OBS_BUFFER_MAX_BYTES;
            self.bytes.clear();
            let tail_start = chunk.len() - RX_OBS_BUFFER_MAX_BYTES;
            self.bytes.extend(chunk[tail_start..].iter().copied());
            if dropped {
                self.lagged = true;
            }
            return;
        }

        let overflow = (self.bytes.len() + chunk.len()).saturating_sub(RX_OBS_BUFFER_MAX_BYTES);
        if overflow > 0 {
            self.bytes.drain(..overflow);
            self.lagged = true;
        }
        self.bytes.extend(chunk.iter().copied());
    }

    fn drain_all(&mut self) -> (Vec<u8>, bool) {
        let lagged = self.lagged;
        self.lagged = false;
        let drained: Vec<u8> = self.bytes.drain(..).collect();
        (drained, lagged)
    }

    fn is_empty(&self) -> bool {
        self.bytes.is_empty() && !self.lagged
    }
}

enum CoordinatorCtrl {
    AttachWriter {
        writer: BoxedSerialWriter,
        link_cancel: CancellationToken,
        writer_error_tx: oneshot::Sender<std::io::Error>,
    },
    DetachWriter {
        ack_tx: oneshot::Sender<()>,
    },
    SetManualPause {
        paused: bool,
        ack_tx: oneshot::Sender<()>,
    },
    UpdatePolicy {
        policy: CoordinatorPolicy,
    },
}

struct SubmittedAgentMsg {
    request: AgentTaskRequest,
    reply_tx: oneshot::Sender<Result<AgentTaskOutcome, CoreError>>,
}

struct ActiveAgent {
    preview: String,
    started_at: Instant,
    deadline: Instant,
    idle_window: Option<Duration>,
    idle_deadline: Option<Instant>,
    predicate: Option<CompletionPredicate>,
    prompt_predicate: Option<CompletionPredicate>,
    prompt_settle_window: Option<Duration>,
    /// Sliding-tail raw byte buffer capped at [`MAX_AGENT_OUTPUT_BYTES`].
    /// Keeps the most recent bytes so trailing markers always match even on >256 KB output
    /// and multi-byte UTF-8 sequences split across USB packets decode cleanly.
    raw_output: VecDeque<u8>,
    output_truncated: bool,
    reply_tx: oneshot::Sender<Result<AgentTaskOutcome, CoreError>>,
}

impl ActiveAgent {
    fn append_rx(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        if chunk.len() >= MAX_AGENT_OUTPUT_BYTES {
            let dropped = !self.raw_output.is_empty() || chunk.len() > MAX_AGENT_OUTPUT_BYTES;
            self.raw_output.clear();
            let tail_start = chunk.len() - MAX_AGENT_OUTPUT_BYTES;
            self.raw_output.extend(chunk[tail_start..].iter().copied());
            if dropped {
                self.output_truncated = true;
            }
            return;
        }

        let overflow = (self.raw_output.len() + chunk.len()).saturating_sub(MAX_AGENT_OUTPUT_BYTES);
        if overflow > 0 {
            self.raw_output.drain(..overflow);
            self.output_truncated = true;
        }
        self.raw_output.extend(chunk.iter().copied());
    }

    fn decode_output(&mut self) -> String {
        let contiguous = self.raw_output.make_contiguous();
        decode_utf8_sliding_tail(contiguous, self.output_truncated)
    }

    fn elapsed_ms(&self, now: Instant) -> u64 {
        u64::try_from(now.saturating_duration_since(self.started_at).as_millis())
            .unwrap_or(u64::MAX)
    }

    fn earliest_deadline(&self) -> Instant {
        match self.idle_deadline {
            Some(idle) => idle.min(self.deadline),
            None => self.deadline,
        }
    }
}

/// Decodes raw bytes from a sliding-tail capture buffer into UTF-8.
///
/// When `truncated` is `true`, skips up to 3 leading UTF-8 continuation bytes
/// (`10xxxxxx`) left behind if tail-trimming cut across a multi-byte character,
/// preventing spurious leading `U+FFFD` replacement characters.
fn decode_utf8_sliding_tail(bytes: &[u8], truncated: bool) -> String {
    let slice = if truncated {
        let mut start = 0usize;
        while start < bytes.len() && start < 3 && (bytes[start] & 0xC0) == 0x80 {
            start += 1;
        }
        &bytes[start..]
    } else {
        bytes
    };

    match std::str::from_utf8(slice) {
        Ok(valid) => valid.to_string(),
        Err(_) => String::from_utf8_lossy(slice).into_owned(),
    }
}

enum SerialWriteFailure {
    Cancelled,
    Io(std::io::Error),
}

/// Handle to a board's single-ownership write coordinator actor.
pub struct WriteCoordinator {
    human_tx: mpsc::Sender<HumanInputChunk>,
    rx_obs_buf: Arc<Mutex<RxObsBuffer>>,
    rx_obs_notify: Arc<Notify>,
    agent_tx: mpsc::Sender<SubmittedAgentMsg>,
    ctrl_tx: mpsc::Sender<CoordinatorCtrl>,
    state_rx: watch::Receiver<HumanInterventionState>,
    snapshot_rx: watch::Receiver<CoordinatorSnapshot>,
    max_queue_depth: usize,
}

impl WriteCoordinator {
    /// Spawns the single-ownership coordinator actor with default queue depth (`64`)
    /// and default serial TX write timeout (`2s`).
    #[must_use]
    pub fn spawn(
        board_id: BoardId,
        policy: CoordinatorPolicy,
        ring_buffer: Arc<RwLock<BoundedRingBuffer>>,
        log_event_tx: broadcast::Sender<LogEntry>,
        cancel_token: CancellationToken,
    ) -> (Arc<Self>, JoinHandle<()>) {
        Self::spawn_with_options(
            board_id,
            policy,
            DEFAULT_MAX_QUEUE_DEPTH,
            DEFAULT_SERIAL_WRITE_TIMEOUT,
            ring_buffer,
            log_event_tx,
            cancel_token,
        )
    }

    /// Spawns the single-ownership coordinator actor with an explicit bounded
    /// FIFO queue depth and default serial TX write timeout (`2s`).
    #[must_use]
    pub fn spawn_with_queue_depth(
        board_id: BoardId,
        policy: CoordinatorPolicy,
        max_queue_depth: usize,
        ring_buffer: Arc<RwLock<BoundedRingBuffer>>,
        log_event_tx: broadcast::Sender<LogEntry>,
        cancel_token: CancellationToken,
    ) -> (Arc<Self>, JoinHandle<()>) {
        Self::spawn_with_options(
            board_id,
            policy,
            max_queue_depth,
            DEFAULT_SERIAL_WRITE_TIMEOUT,
            ring_buffer,
            log_event_tx,
            cancel_token,
        )
    }

    /// Spawns the single-ownership coordinator actor with explicit bounded queue
    /// depth and serial TX write timeout (useful for deterministic timeout tests).
    #[must_use]
    pub fn spawn_with_options(
        board_id: BoardId,
        policy: CoordinatorPolicy,
        max_queue_depth: usize,
        serial_write_timeout: Duration,
        ring_buffer: Arc<RwLock<BoundedRingBuffer>>,
        log_event_tx: broadcast::Sender<LogEntry>,
        cancel_token: CancellationToken,
    ) -> (Arc<Self>, JoinHandle<()>) {
        let queue_cap = max_queue_depth.max(1);
        let (human_tx, human_rx) = mpsc::channel(HUMAN_CHANNEL_CAPACITY);
        let rx_obs_buf = Arc::new(Mutex::new(RxObsBuffer::new()));
        let rx_obs_notify = Arc::new(Notify::new());
        // Size submission ingress channel slightly above `queue_cap` so `BoundedAgentQueue`
        // enforces the exact capacity without spurious `TrySendError::Full` races on idle boards.
        let (agent_tx, agent_rx) = mpsc::channel(queue_cap.saturating_add(16));
        let (ctrl_tx, ctrl_rx) = mpsc::channel(CTRL_CHANNEL_CAPACITY);
        let (state_tx, state_rx) = watch::channel(HumanInterventionState::Idle);
        let (snapshot_tx, snapshot_rx) = watch::channel(CoordinatorSnapshot::default());

        let actor = WriteCoordinatorActor {
            board_id,
            state_machine: HumanStateMachine::new(policy),
            interactive_guard: InteractiveGuard::new(),
            queue: BoundedAgentQueue::new(queue_cap),
            active_agent: None,
            next_exec_id: 1,
            writer: None,
            writer_link_cancel: None,
            writer_error_tx: None,
            serial_write_timeout,
            ring_buffer,
            log_event_tx,
            state_tx,
            snapshot_tx,
            human_rx,
            rx_obs_buf: Arc::clone(&rx_obs_buf),
            rx_obs_notify: Arc::clone(&rx_obs_notify),
            agent_rx,
            ctrl_rx,
            cancel_token,
        };

        let task = tokio::spawn(actor.run());

        let handle = Arc::new(Self {
            human_tx,
            rx_obs_buf,
            rx_obs_notify,
            agent_tx,
            ctrl_tx,
            state_rx,
            snapshot_rx,
            max_queue_depth: queue_cap,
        });

        (handle, task)
    }

    /// Clones the bounded human input sender (`TCP gateway -> WriteCoordinator`).
    #[must_use]
    pub fn human_tx(&self) -> mpsc::Sender<HumanInputChunk> {
        self.human_tx.clone()
    }

    /// Non-blocking submission of serial RX bytes into the byte-bounded coalescing
    /// observer buffer. Never blocks Serial RX or TCP broadcast; drops oldest bytes
    /// on overflow to preserve trailing completion markers and prompts.
    pub fn try_observe_rx(&self, bytes: Bytes) {
        if bytes.is_empty() {
            return;
        }
        {
            let mut buf = self.rx_obs_buf.lock();
            buf.push(&bytes);
        }
        self.rx_obs_notify.notify_one();
    }

    /// Attaches a newly opened serial writer and its per-link cancellation token
    /// to the coordinator actor.
    pub async fn attach_writer(
        &self,
        writer: BoxedSerialWriter,
        link_cancel: CancellationToken,
        writer_error_tx: oneshot::Sender<std::io::Error>,
    ) -> Result<(), CoreError> {
        self.ctrl_tx
            .send(CoordinatorCtrl::AttachWriter {
                writer,
                link_cancel,
                writer_error_tx,
            })
            .await
            .map_err(|_| CoreError::CoordinatorClosed)
    }

    /// Detaches and drops the currently owned serial writer handle, waiting for
    /// acknowledgement so the OS handle is guaranteed closed before reopen.
    pub async fn detach_writer(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .ctrl_tx
            .send(CoordinatorCtrl::DetachWriter { ack_tx })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Explicitly sets or clears [`HumanInterventionState::ManualPaused`].
    pub async fn set_manual_pause(&self, paused: bool) -> Result<(), CoreError> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.ctrl_tx
            .send(CoordinatorCtrl::SetManualPause { paused, ack_tx })
            .await
            .map_err(|_| CoreError::CoordinatorClosed)?;
        ack_rx.await.map_err(|_| CoreError::CoordinatorClosed)
    }

    /// Updates the coordinator policy dynamically at runtime.
    pub async fn update_policy(&self, policy: CoordinatorPolicy) -> Result<(), CoreError> {
        self.ctrl_tx
            .send(CoordinatorCtrl::UpdatePolicy { policy })
            .await
            .map_err(|_| CoreError::CoordinatorClosed)
    }

    /// Submits an agent write/exec task to the FIFO coordinator and awaits its outcome.
    pub async fn submit_agent_task(
        &self,
        request: AgentTaskRequest,
    ) -> Result<AgentTaskOutcome, CoreError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let msg = SubmittedAgentMsg { request, reply_tx };

        match self.agent_tx.try_send(msg) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                return Err(CoreError::QueueFull {
                    capacity: self.max_queue_depth,
                });
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                return Err(CoreError::CoordinatorClosed);
            }
        }

        reply_rx.await.map_err(|_| CoreError::CoordinatorClosed)?
    }

    /// Returns the latest [`HumanInterventionState`].
    #[must_use]
    pub fn state(&self) -> HumanInterventionState {
        self.state_rx.borrow().clone()
    }

    /// Subscribes to live [`HumanInterventionState`] transitions.
    #[must_use]
    pub fn state_rx(&self) -> watch::Receiver<HumanInterventionState> {
        self.state_rx.clone()
    }

    /// Returns the latest [`CoordinatorSnapshot`].
    #[must_use]
    pub fn snapshot(&self) -> CoordinatorSnapshot {
        self.snapshot_rx.borrow().clone()
    }

    /// Subscribes to live [`CoordinatorSnapshot`] changes.
    #[must_use]
    pub fn snapshot_rx(&self) -> watch::Receiver<CoordinatorSnapshot> {
        self.snapshot_rx.clone()
    }

    /// Computes live milliseconds since last human input (`None` if no human activity yet).
    #[must_use]
    pub fn last_human_activity_ago_ms(&self) -> Option<u64> {
        self.snapshot_rx
            .borrow()
            .last_human_activity_at
            .map(|ts| u64::try_from(ts.elapsed().as_millis()).unwrap_or(u64::MAX))
    }
}

struct WriteCoordinatorActor {
    board_id: BoardId,
    state_machine: HumanStateMachine,
    interactive_guard: InteractiveGuard,
    queue: BoundedAgentQueue,
    active_agent: Option<ActiveAgent>,
    next_exec_id: u64,
    writer: Option<BoxedSerialWriter>,
    writer_link_cancel: Option<CancellationToken>,
    writer_error_tx: Option<oneshot::Sender<std::io::Error>>,
    serial_write_timeout: Duration,
    ring_buffer: Arc<RwLock<BoundedRingBuffer>>,
    log_event_tx: broadcast::Sender<LogEntry>,
    state_tx: watch::Sender<HumanInterventionState>,
    snapshot_tx: watch::Sender<CoordinatorSnapshot>,
    human_rx: mpsc::Receiver<HumanInputChunk>,
    rx_obs_buf: Arc<Mutex<RxObsBuffer>>,
    rx_obs_notify: Arc<Notify>,
    agent_rx: mpsc::Receiver<SubmittedAgentMsg>,
    ctrl_rx: mpsc::Receiver<CoordinatorCtrl>,
    cancel_token: CancellationToken,
}

impl WriteCoordinatorActor {
    async fn run(mut self) {
        loop {
            if self.cancel_token.is_cancelled() {
                break;
            }

            let next_deadline = self.earliest_deadline();
            if let Some(deadline) = next_deadline {
                if deadline <= Instant::now() {
                    self.handle_timers().await;
                    continue;
                }
            }

            let rx_notify = Arc::clone(&self.rx_obs_notify);
            let rx_notified = rx_notify.notified();
            tokio::pin!(rx_notified);
            let rx_ready = !self.rx_obs_buf.lock().is_empty();

            let sleep_fut = async move {
                match next_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::pin!(sleep_fut);

            tokio::select! {
                biased;

                _ = self.cancel_token.cancelled() => {
                    break;
                }
                maybe_ctrl = self.ctrl_rx.recv() => {
                    match maybe_ctrl {
                        Some(ctrl) => self.handle_ctrl(ctrl).await,
                        None => break,
                    }
                }
                maybe_human = self.human_rx.recv() => {
                    match maybe_human {
                        Some(chunk) => self.handle_human_chunk(chunk).await,
                        None => break,
                    }
                }
                _ = async {
                    if !rx_ready {
                        rx_notified.await;
                    }
                } => {
                    let (bytes, lagged) = self.rx_obs_buf.lock().drain_all();
                    if !bytes.is_empty() || lagged {
                        self.handle_rx_obs(bytes, lagged).await;
                    }
                }
                _ = &mut sleep_fut, if next_deadline.is_some() => {
                    self.handle_timers().await;
                }
                maybe_agent = self.agent_rx.recv() => {
                    if let Some(msg) = maybe_agent {
                        self.handle_agent_submit(msg).await;
                    }
                }
            }
        }

        // Teardown: drop writer immediately and notify any in-flight/queued callers.
        self.writer = None;
        self.writer_link_cancel = None;
        self.writer_error_tx = None;
        if let Some(active) = self.active_agent.take() {
            let _ = active.reply_tx.send(Err(CoreError::CoordinatorClosed));
        }
        self.queue.fail_all(|| Err(CoreError::CoordinatorClosed));
        self.publish_snapshot();
        debug!(board_id = %self.board_id, "write coordinator actor stopped cleanly");
    }

    fn earliest_deadline(&self) -> Option<Instant> {
        let mut earliest = self.state_machine.next_timer_deadline();
        if let Some(active) = &self.active_agent {
            let active_dl = active.earliest_deadline();
            earliest = Some(match earliest {
                Some(cur) => cur.min(active_dl),
                None => active_dl,
            });
        }
        if let Some(queue_dl) = self.queue.next_deadline() {
            earliest = Some(match earliest {
                Some(cur) => cur.min(queue_dl),
                None => queue_dl,
            });
        }
        earliest
    }

    async fn handle_ctrl(&mut self, ctrl: CoordinatorCtrl) {
        match ctrl {
            CoordinatorCtrl::AttachWriter {
                writer,
                link_cancel,
                writer_error_tx,
            } => {
                self.writer = Some(writer);
                self.writer_link_cancel = Some(link_cancel);
                self.writer_error_tx = Some(writer_error_tx);
                self.interactive_guard.reset();
                self.try_dispatch_next_agent().await;
                self.publish_snapshot();
            }
            CoordinatorCtrl::DetachWriter { ack_tx } => {
                self.drop_writer_and_fail_port_offline(None);
                self.publish_snapshot();
                let _ = ack_tx.send(());
            }
            CoordinatorCtrl::SetManualPause { paused, ack_tx } => {
                let now = Instant::now();
                let now_wall = unix_timestamp_ms();
                let (changed, was_agent_running) =
                    self.state_machine.set_manual_pause(paused, now_wall);

                if was_agent_running {
                    if let Some(mut active) = self.active_agent.take() {
                        let duration_ms = active.elapsed_ms(now);
                        let partial_output = active.decode_output();
                        let truncated = active.output_truncated;
                        self.log_entry(
                            LogKind::AgentCmdDone,
                            format!(
                                "[Agent !] interrupted by manual pause ({}ms): {}",
                                duration_ms, active.preview
                            ),
                        );
                        let _ = active
                            .reply_tx
                            .send(Ok(AgentTaskOutcome::InterruptedByHuman {
                                partial_output,
                                duration_ms,
                                truncated,
                            }));
                    }
                }

                if paused {
                    self.reject_queued_reject_policy_tasks(now);
                }

                if changed {
                    let msg = if paused {
                        "[State] manual pause enabled — agent writes paused"
                    } else {
                        "[State] manual pause cleared — agent writes resumed"
                    };
                    self.log_entry(LogKind::StateChange, msg);
                }

                if !paused {
                    self.try_dispatch_next_agent().await;
                }

                self.publish_snapshot();
                let _ = ack_tx.send(());
            }
            CoordinatorCtrl::UpdatePolicy { policy } => {
                self.state_machine.update_policy(policy);
                self.publish_snapshot();
            }
        }
    }

    async fn handle_human_chunk(&mut self, chunk: HumanInputChunk) {
        if chunk.data.is_empty() {
            return;
        }

        let now = Instant::now();
        let now_wall = unix_timestamp_ms();
        let prev_state_name = self.state_machine.state().state_name();

        let effects = self
            .state_machine
            .on_human_bytes(&chunk.data, now, now_wall);

        // Rule 2 & Rule 3: Interrupt active agent immediately WITHOUT ever injecting `0x03`.
        if effects.interrupt_active_agent {
            if let Some(mut active) = self.active_agent.take() {
                let duration_ms = active.elapsed_ms(now);
                let partial_output = active.decode_output();
                let truncated = active.output_truncated;
                self.log_entry(
                    LogKind::AgentCmdDone,
                    format!(
                        "[Agent !] interrupted by human ({}ms): {}",
                        duration_ms, active.preview
                    ),
                );
                let _ = active
                    .reply_tx
                    .send(Ok(AgentTaskOutcome::InterruptedByHuman {
                        partial_output,
                        duration_ms,
                        truncated,
                    }));
            }
        }

        if self.state_machine.state().is_human_blocking() {
            self.reject_queued_reject_policy_tasks(now);
        }

        // Immediate 0ms passthrough of exact human bytes to serial TX (when online).
        match self.write_to_serial(&chunk.data).await {
            Ok(()) => {}
            Err(SerialWriteFailure::Cancelled) => {
                debug!(
                    board_id = %self.board_id,
                    client_id = chunk.client_id,
                    "serial TX write cancelled during human passthrough; dropping writer"
                );
                self.drop_writer_and_fail_port_offline(None);
            }
            Err(SerialWriteFailure::Io(err)) => {
                warn!(
                    board_id = %self.board_id,
                    client_id = chunk.client_id,
                    error = %err,
                    "serial TX write failed during human passthrough; dropping writer"
                );
                self.drop_writer_and_fail_port_offline(Some(err));
            }
        }

        for cmd in effects.submitted_commands {
            self.log_entry(LogKind::HumanInput, format!("[Human] {cmd}"));
        }

        if effects.state_changed {
            let next_state_name = self.state_machine.state().state_name();
            self.log_entry(
                LogKind::StateChange,
                format!("[State] {prev_state_name} -> {next_state_name}"),
            );
        }

        self.publish_snapshot();
    }

    async fn handle_rx_obs(&mut self, bytes: Vec<u8>, lagged: bool) {
        let now = Instant::now();
        let now_wall = unix_timestamp_ms();

        // Snapshot whether an agent was running BEFORE Step 1 completes it so the
        // agent's own final RX chunk can never falsely elevate `HumanInteractiveLock`.
        let was_agent_running = self.active_agent.is_some();

        // 1. Feed active agent sliding-tail raw-byte capture (capped at MAX_AGENT_OUTPUT_BYTES).
        let mut completed_output: Option<String> = None;
        if let Some(active) = self.active_agent.as_mut() {
            if lagged {
                active.output_truncated = true;
            }
            if !bytes.is_empty() {
                active.append_rx(&bytes);
                if let Some(idle_window) = active.idle_window {
                    active.idle_deadline = Some(now + idle_window);
                }
            }
            if active.predicate.is_some() || active.prompt_predicate.is_some() {
                let decoded = active.decode_output();
                if let Some(pred) = active.predicate.as_mut() {
                    if pred(&decoded) {
                        completed_output = Some(decoded);
                    }
                } else if let Some(prompt_pred) = active.prompt_predicate.as_mut() {
                    if prompt_pred(&decoded) {
                        if let Some(settle) = active.prompt_settle_window {
                            active.idle_deadline = Some(now + settle);
                        } else {
                            completed_output = Some(decoded);
                        }
                    }
                }
            }
        }

        if let Some(output) = completed_output {
            if let Some(active) = self.active_agent.take() {
                let duration_ms = active.elapsed_ms(now);
                let truncated = active.output_truncated;
                self.state_machine.finish_agent_running();
                self.log_entry(
                    LogKind::AgentCmdDone,
                    format!("[Agent ok] {} ({}ms)", active.preview, duration_ms),
                );
                let _ = active.reply_tx.send(Ok(AgentTaskOutcome::Completed {
                    output,
                    duration_ms,
                    truncated,
                }));
                self.try_dispatch_next_agent().await;
            }
        }

        // 2. Feed passive ANSI/prompt interactive guard (resetting partial escape state on lag).
        if lagged {
            self.interactive_guard.reset_escape_state();
        }
        let signals = self.interactive_guard.feed(&bytes, now);

        if !was_agent_running {
            let mut state_changed = false;
            let prev_name = self.state_machine.state().state_name();
            for signal in &signals {
                if self.state_machine.on_rx_signal(signal, now, now_wall) {
                    state_changed = true;
                }
            }

            if state_changed {
                let next_name = self.state_machine.state().state_name();
                self.log_entry(
                    LogKind::StateChange,
                    format!("[State] {prev_name} -> {next_name}"),
                );
                if self.state_machine.state().is_human_blocking() {
                    self.reject_queued_reject_policy_tasks(now);
                } else {
                    self.try_dispatch_next_agent().await;
                }
            }
        }

        self.publish_snapshot();
    }

    async fn handle_timers(&mut self) {
        let now = Instant::now();
        let mut changed = false;

        // 1. Active agent hard timeout or idle-window completion.
        let active_action = self.active_agent.as_ref().and_then(|active| {
            if now >= active.deadline {
                Some(ActiveTimerOutcome::Timeout)
            } else if active.idle_deadline.is_some_and(|dl| now >= dl) {
                Some(ActiveTimerOutcome::IdleCompleted)
            } else {
                None
            }
        });

        if let Some(action) = active_action {
            if let Some(mut active) = self.active_agent.take() {
                let duration_ms = active.elapsed_ms(now);
                let output = active.decode_output();
                let truncated = active.output_truncated;
                self.state_machine.finish_agent_running();
                match action {
                    ActiveTimerOutcome::Timeout => {
                        self.log_entry(
                            LogKind::AgentCmdDone,
                            format!("[Agent timeout] {} ({}ms)", active.preview, duration_ms),
                        );
                        let _ = active.reply_tx.send(Ok(AgentTaskOutcome::Timeout {
                            partial_output: output,
                            duration_ms,
                            truncated,
                        }));
                    }
                    ActiveTimerOutcome::IdleCompleted => {
                        self.log_entry(
                            LogKind::AgentCmdDone,
                            format!("[Agent ok] {} ({}ms)", active.preview, duration_ms),
                        );
                        let _ = active.reply_tx.send(Ok(AgentTaskOutcome::Completed {
                            output,
                            duration_ms,
                            truncated,
                        }));
                    }
                }
                changed = true;
            }
        }

        // 2. State machine silence / interactive exit-confirm timers.
        let prev_name = self.state_machine.state().state_name();
        if self.state_machine.on_timer(now) {
            let next_name = self.state_machine.state().state_name();
            self.log_entry(
                LogKind::StateChange,
                format!("[State] {prev_name} -> {next_name}"),
            );
            changed = true;
        }

        // 3. Expire queued Wait tasks whose deadlines elapsed.
        if self.queue.drain_expired(now) > 0 {
            changed = true;
        }

        // 4. Dispatch next queued agent if now Idle.
        if matches!(self.state_machine.state(), HumanInterventionState::Idle)
            && self.active_agent.is_none()
        {
            self.try_dispatch_next_agent().await;
        }

        if changed {
            self.publish_snapshot();
        }
    }

    async fn handle_agent_submit(&mut self, msg: SubmittedAgentMsg) {
        let now = Instant::now();

        if msg.reply_tx.is_closed() {
            return;
        }

        // Port offline check
        if self.writer.is_none() {
            let _ = msg.reply_tx.send(Ok(AgentTaskOutcome::PortOffline));
            return;
        }

        // Human-active immediate rejection for `HumanActivePolicy::Reject`
        if self.state_machine.state().is_human_blocking()
            && msg.request.if_human_active == HumanActivePolicy::Reject
        {
            let outcome = self.make_paused_by_human_outcome(now);
            let _ = msg.reply_tx.send(Ok(outcome));
            return;
        }

        let exec_id = self.next_exec_id;
        self.next_exec_id = self.next_exec_id.saturating_add(1);

        let task = QueuedAgentTask {
            id: exec_id,
            deadline: now + msg.request.timeout,
            enqueued_at: now,
            request: msg.request,
            reply_tx: msg.reply_tx,
        };

        if let Err(boxed) = self.queue.push(task) {
            let (rejected_task, err) = *boxed;
            let _ = rejected_task.reply_tx.send(Err(err));
            return;
        }

        self.try_dispatch_next_agent().await;
        self.publish_snapshot();
    }

    async fn try_dispatch_next_agent(&mut self) {
        while matches!(self.state_machine.state(), HumanInterventionState::Idle)
            && self.active_agent.is_none()
        {
            let Some(task) = self.queue.pop_next_live() else {
                break;
            };

            let now = Instant::now();
            if self.writer.is_none() {
                let _ = task.reply_tx.send(Ok(AgentTaskOutcome::PortOffline));
                continue;
            }

            if task.deadline <= now {
                let duration_ms =
                    u64::try_from(now.saturating_duration_since(task.enqueued_at).as_millis())
                        .unwrap_or(u64::MAX);
                let _ = task.reply_tx.send(Ok(AgentTaskOutcome::Timeout {
                    partial_output: String::new(),
                    duration_ms,
                    truncated: false,
                }));
                continue;
            }

            let preview = task.request.payload.preview().to_string();
            let payload_bytes = task.request.payload.as_bytes().to_vec();

            match self.write_to_serial(&payload_bytes).await {
                Ok(()) => {}
                Err(SerialWriteFailure::Cancelled) => {
                    debug!(
                        board_id = %self.board_id,
                        exec_id = task.id,
                        "serial TX write cancelled while dispatching agent task; dropping writer"
                    );
                    let _ = task.reply_tx.send(Ok(AgentTaskOutcome::PortOffline));
                    self.drop_writer_and_fail_port_offline(None);
                    break;
                }
                Err(SerialWriteFailure::Io(err)) => {
                    warn!(
                        board_id = %self.board_id,
                        exec_id = task.id,
                        error = %err,
                        "serial TX write failed while dispatching agent task; dropping writer"
                    );
                    let _ = task.reply_tx.send(Ok(AgentTaskOutcome::PortOffline));
                    self.drop_writer_and_fail_port_offline(Some(err));
                    break;
                }
            }

            self.log_entry(LogKind::AgentCmdStart, format!("[Agent >] {preview}"));

            match task.request.completion {
                AgentCompletion::Immediate => {
                    let duration_ms =
                        u64::try_from(Instant::now().saturating_duration_since(now).as_millis())
                            .unwrap_or(u64::MAX);
                    self.log_entry(
                        LogKind::AgentCmdDone,
                        format!("[Agent ok] {preview} ({duration_ms}ms)"),
                    );
                    let _ = task.reply_tx.send(Ok(AgentTaskOutcome::Completed {
                        output: String::new(),
                        duration_ms,
                        truncated: false,
                    }));
                }
                AgentCompletion::Capture {
                    idle_window,
                    predicate,
                    prompt_predicate,
                    prompt_settle_window,
                } => {
                    let started_at = Instant::now();
                    let started_wall_ms = unix_timestamp_ms();
                    self.state_machine.enter_agent_running(
                        task.id,
                        preview.clone(),
                        started_wall_ms,
                    );
                    self.active_agent = Some(ActiveAgent {
                        preview,
                        started_at,
                        deadline: task.deadline,
                        idle_window,
                        idle_deadline: None,
                        predicate,
                        prompt_predicate,
                        prompt_settle_window,
                        raw_output: VecDeque::new(),
                        output_truncated: false,
                        reply_tx: task.reply_tx,
                    });
                    break;
                }
            }
        }
    }

    async fn write_to_serial(&mut self, bytes: &[u8]) -> Result<(), SerialWriteFailure> {
        let Some(writer) = self.writer.as_mut() else {
            return Ok(());
        };
        let cancel = self.cancel_token.clone();
        let link_cancel = self.writer_link_cancel.clone();
        let write_timeout = self.serial_write_timeout;

        let link_cancelled = async {
            match &link_cancel {
                Some(tok) => tok.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };

        let write_fut = async {
            writer.write_all(bytes).await?;
            writer.flush().await?;
            Ok::<(), std::io::Error>(())
        };

        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(SerialWriteFailure::Cancelled),
            _ = link_cancelled => Err(SerialWriteFailure::Cancelled),
            res = tokio::time::timeout(write_timeout, write_fut) => match res {
                Ok(Ok(())) => Ok(()),
                Ok(Err(err)) => Err(SerialWriteFailure::Io(err)),
                Err(_) => Err(SerialWriteFailure::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "serial TX write timed out",
                ))),
            },
        }
    }

    fn drop_writer_and_fail_port_offline(&mut self, write_error: Option<std::io::Error>) {
        // Drop serial writer handle immediately (anti-zombie-handle discipline).
        self.writer = None;
        self.writer_link_cancel = None;
        if let Some(err) = write_error {
            if let Some(tx) = self.writer_error_tx.take() {
                let _ = tx.send(err);
            }
        } else {
            self.writer_error_tx = None;
        }

        if let Some(active) = self.active_agent.take() {
            self.state_machine.finish_agent_running();
            self.log_entry(
                LogKind::AgentCmdDone,
                format!("[Agent offline] {}", active.preview),
            );
            let _ = active.reply_tx.send(Ok(AgentTaskOutcome::PortOffline));
        }

        self.queue.fail_all(|| Ok(AgentTaskOutcome::PortOffline));
    }

    fn reject_queued_reject_policy_tasks(&mut self, now: Instant) {
        let outcome = self.make_paused_by_human_outcome(now);
        self.queue.reject_reject_policy_tasks(|| outcome.clone());
    }

    fn make_paused_by_human_outcome(&self, now: Instant) -> AgentTaskOutcome {
        let state = self.state_machine.state();
        AgentTaskOutcome::PausedByHuman {
            human_state: state.state_name().to_string(),
            reason: state.blocking_reason(),
            last_human_activity_ago_ms: self.state_machine.last_human_activity_ago_ms(now),
            last_human_cmd: self.state_machine.last_human_cmd().map(ToOwned::to_owned),
        }
    }

    fn log_entry(&self, kind: LogKind, text: impl AsRef<str>) {
        let entry = {
            let mut ring = self.ring_buffer.write();
            ring.push(kind, text)
        };
        let _ = self.log_event_tx.send(entry);
    }

    fn publish_snapshot(&mut self) {
        self.queue.prune_closed();
        let next_state = self.state_machine.state().clone();
        self.state_tx.send_if_modified(|current| {
            if *current != next_state {
                *current = next_state.clone();
                true
            } else {
                false
            }
        });

        let next_snapshot = CoordinatorSnapshot {
            state: next_state,
            queue_depth: self.queue.len(),
            last_human_cmd: self.state_machine.last_human_cmd().map(ToOwned::to_owned),
            last_human_activity_at: self.state_machine.last_human_input_at(),
        };
        self.snapshot_tx.send_if_modified(|current| {
            if *current != next_snapshot {
                *current = next_snapshot;
                true
            } else {
                false
            }
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTimerOutcome {
    Timeout,
    IdleCompleted,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rx_obs_buffer_keeps_newest_bytes_and_marks_lagged_on_overflow() {
        let mut buf = RxObsBuffer::new();
        let first = vec![b'A'; RX_OBS_BUFFER_MAX_BYTES];
        buf.push(&first);
        assert!(!buf.lagged);
        assert_eq!(buf.bytes.len(), RX_OBS_BUFFER_MAX_BYTES);

        buf.push(b"__END__");
        let (drained, lagged) = buf.drain_all();
        assert!(lagged);
        assert_eq!(drained.len(), RX_OBS_BUFFER_MAX_BYTES);
        assert!(drained.ends_with(b"__END__"));
        assert!(buf.is_empty());
    }

    #[test]
    fn decode_utf8_sliding_tail_skips_orphaned_leading_continuation_bytes() {
        // "棱镜" = [0xE6, 0xA3, 0xB1, 0xE9, 0x95, 0x9C]
        // Tail-trimming cuts off 0xE6 leaving [0xA3, 0xB1, 0xE9, 0x95, 0x9C]
        let cut = &[0xA3, 0xB1, 0xE9, 0x95, 0x9C, b'!', b'\n'];
        let decoded = decode_utf8_sliding_tail(cut, true);
        assert_eq!(decoded, "镜!\n");
        assert!(!decoded.contains('\u{FFFD}'));
    }
}
