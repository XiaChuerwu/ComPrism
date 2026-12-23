use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::error::CoreError;

/// Default maximum bounded depth for the per-board FIFO agent command queue.
pub const DEFAULT_MAX_QUEUE_DEPTH: usize = 64;

/// Maximum captured RX output size for a single agent task (256 KB).
pub const MAX_AGENT_OUTPUT_BYTES: usize = 256 * 1024;

/// Policy when an agent submits a write task while a human is active or paused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanActivePolicy {
    /// Default: immediately return [`AgentTaskOutcome::PausedByHuman`] with context.
    #[default]
    Reject,
    /// Stay queued until human state returns to `Idle` (still bounded by `timeout`).
    Wait,
}

/// Payload written to the physical serial TX line by an agent task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentWritePayload {
    /// Command execution payload (Phase 1B raw/captured commands, Phase 2 `shell_marker` / `raw_line`).
    Command {
        /// Human-readable preview recorded in status/logs.
        preview: String,
        /// Exact bytes written to serial TX.
        bytes: Bytes,
    },
    /// Control key or raw byte injection (`ctrl_c`, `enter`, `esc`, `raw`).
    SendKey {
        /// Human-readable key label recorded in logs.
        label: String,
        /// Exact bytes written to serial TX.
        bytes: Bytes,
    },
}

impl AgentWritePayload {
    /// Returns the raw byte slice to transmit on serial TX.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Command { bytes, .. } | Self::SendKey { bytes, .. } => bytes.as_ref(),
        }
    }

    /// Returns a concise human-readable preview for status and log entries.
    #[must_use]
    pub fn preview(&self) -> &str {
        match self {
            Self::Command { preview, .. } => preview.as_str(),
            Self::SendKey { label, .. } => label.as_str(),
        }
    }
}

/// Predicate evaluated on accumulated RX output to decide whether an active
/// agent command has completed (used by Phase 2 `shell_marker` and `raw_line`).
pub type CompletionPredicate = Box<dyn FnMut(&str) -> bool + Send + 'static>;

/// Strategy controlling how an active agent task completes after its payload is
/// written to serial TX.
pub enum AgentCompletion {
    /// Complete immediately once payload bytes are flushed to serial TX (e.g. `SendKey`).
    Immediate,
    /// Collect RX output (capped at [`MAX_AGENT_OUTPUT_BYTES`]) until:
    /// - `predicate` returns `true` (immediate completion),
    /// - `prompt_predicate` returns `true` and RX stays quiet for `prompt_settle_window`,
    /// - RX stays quiet for `idle_window`, or
    /// - hard `timeout` elapses.
    Capture {
        idle_window: Option<Duration>,
        predicate: Option<CompletionPredicate>,
        prompt_predicate: Option<CompletionPredicate>,
        prompt_settle_window: Option<Duration>,
    },
}

impl fmt::Debug for AgentCompletion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Immediate => f.write_str("Immediate"),
            Self::Capture {
                idle_window,
                predicate,
                prompt_predicate,
                prompt_settle_window,
            } => f
                .debug_struct("Capture")
                .field("idle_window", idle_window)
                .field("has_predicate", &predicate.is_some())
                .field("has_prompt_predicate", &prompt_predicate.is_some())
                .field("prompt_settle_window", prompt_settle_window)
                .finish(),
        }
    }
}

/// Request submitted by an AI Agent (via HTTP, MCP, or direct core API) to a
/// board's [`crate::coordinator::WriteCoordinator`].
#[derive(Debug)]
pub struct AgentTaskRequest {
    pub payload: AgentWritePayload,
    pub timeout: Duration,
    pub if_human_active: HumanActivePolicy,
    pub completion: AgentCompletion,
}

impl AgentTaskRequest {
    /// Convenience constructor for a command that captures RX output until
    /// `idle_window` of quiet time or `timeout`.
    #[must_use]
    pub fn command_with_idle(
        preview: impl Into<String>,
        bytes: impl Into<Bytes>,
        idle_window: Duration,
        timeout: Duration,
        if_human_active: HumanActivePolicy,
    ) -> Self {
        Self {
            payload: AgentWritePayload::Command {
                preview: preview.into(),
                bytes: bytes.into(),
            },
            timeout,
            if_human_active,
            completion: AgentCompletion::Capture {
                idle_window: Some(idle_window),
                predicate: None,
                prompt_predicate: None,
                prompt_settle_window: None,
            },
        }
    }

    /// Convenience constructor for a command whose completion is detected by a
    /// custom predicate on accumulated RX output (with optional fallback `idle_window`).
    #[must_use]
    pub fn command_with_predicate<F>(
        preview: impl Into<String>,
        bytes: impl Into<Bytes>,
        predicate: F,
        idle_window: Option<Duration>,
        timeout: Duration,
        if_human_active: HumanActivePolicy,
    ) -> Self
    where
        F: FnMut(&str) -> bool + Send + 'static,
    {
        Self {
            payload: AgentWritePayload::Command {
                preview: preview.into(),
                bytes: bytes.into(),
            },
            timeout,
            if_human_active,
            completion: AgentCompletion::Capture {
                idle_window,
                predicate: Some(Box::new(predicate)),
                prompt_predicate: None,
                prompt_settle_window: None,
            },
        }
    }

    /// Convenience constructor for `raw_line` commands that converge cleanly on
    /// either a prompt line + brief `prompt_settle_window` (e.g. `80ms`), a
    /// fallback silence `idle_window` (e.g. `600ms`), or hard `timeout`.
    #[must_use]
    pub fn command_with_prompt_or_idle<F>(
        preview: impl Into<String>,
        bytes: impl Into<Bytes>,
        prompt_predicate: F,
        prompt_settle_window: Duration,
        idle_window: Duration,
        timeout: Duration,
        if_human_active: HumanActivePolicy,
    ) -> Self
    where
        F: FnMut(&str) -> bool + Send + 'static,
    {
        Self {
            payload: AgentWritePayload::Command {
                preview: preview.into(),
                bytes: bytes.into(),
            },
            timeout,
            if_human_active,
            completion: AgentCompletion::Capture {
                idle_window: Some(idle_window),
                predicate: None,
                prompt_predicate: Some(Box::new(prompt_predicate)),
                prompt_settle_window: Some(prompt_settle_window),
            },
        }
    }

    /// Convenience constructor for a fire-and-flush control key / raw write (`SendKey`).
    #[must_use]
    pub fn send_key(
        label: impl Into<String>,
        bytes: impl Into<Bytes>,
        timeout: Duration,
        if_human_active: HumanActivePolicy,
    ) -> Self {
        Self {
            payload: AgentWritePayload::SendKey {
                label: label.into(),
                bytes: bytes.into(),
            },
            timeout,
            if_human_active,
            completion: AgentCompletion::Immediate,
        }
    }
}

/// Terminal outcome of an agent write/exec request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AgentTaskOutcome {
    Completed {
        output: String,
        duration_ms: u64,
        truncated: bool,
    },
    Timeout {
        partial_output: String,
        duration_ms: u64,
        truncated: bool,
    },
    PausedByHuman {
        human_state: String,
        reason: String,
        last_human_activity_ago_ms: u64,
        last_human_cmd: Option<String>,
    },
    InterruptedByHuman {
        partial_output: String,
        duration_ms: u64,
        truncated: bool,
    },
    PortOffline,
    Error(String),
}

/// Internal FIFO queue entry waiting for exclusive serial TX access.
pub(crate) struct QueuedAgentTask {
    pub(crate) id: u64,
    pub(crate) request: AgentTaskRequest,
    pub(crate) enqueued_at: Instant,
    pub(crate) deadline: Instant,
    pub(crate) reply_tx: oneshot::Sender<Result<AgentTaskOutcome, CoreError>>,
}

/// Strictly bounded FIFO queue for agent tasks with automatic dead-caller skipping.
pub(crate) struct BoundedAgentQueue {
    items: VecDeque<QueuedAgentTask>,
    max_depth: usize,
}

impl BoundedAgentQueue {
    pub(crate) fn new(max_depth: usize) -> Self {
        let cap = max_depth.max(1);
        Self {
            items: VecDeque::with_capacity(cap.min(DEFAULT_MAX_QUEUE_DEPTH)),
            max_depth: cap,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// Removes cancelled callers (`reply_tx.is_closed()`) before checking capacity
    /// and pushes `task` to the back of the FIFO queue.
    pub(crate) fn push(
        &mut self,
        task: QueuedAgentTask,
    ) -> Result<(), Box<(QueuedAgentTask, CoreError)>> {
        self.prune_closed();
        if self.items.len() >= self.max_depth {
            let cap = self.max_depth;
            return Err(Box::new((task, CoreError::QueueFull { capacity: cap })));
        }
        self.items.push_back(task);
        Ok(())
    }

    /// Pops the oldest queued task whose caller is still awaiting a response.
    pub(crate) fn pop_next_live(&mut self) -> Option<QueuedAgentTask> {
        while let Some(task) = self.items.pop_front() {
            if !task.reply_tx.is_closed() {
                return Some(task);
            }
        }
        None
    }

    /// Removes any queued tasks whose callers dropped their response channel.
    pub(crate) fn prune_closed(&mut self) {
        self.items.retain(|task| !task.reply_tx.is_closed());
    }

    /// Returns the earliest hard deadline among all currently queued tasks.
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.items
            .iter()
            .filter(|task| !task.reply_tx.is_closed())
            .map(|task| task.deadline)
            .min()
    }

    /// Fails any queued task whose deadline has elapsed at `now` with `Timeout`.
    pub(crate) fn drain_expired(&mut self, now: Instant) -> usize {
        let mut expired = 0usize;
        let mut remaining = VecDeque::with_capacity(self.items.len());
        while let Some(task) = self.items.pop_front() {
            if task.reply_tx.is_closed() {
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
                expired += 1;
            } else {
                remaining.push_back(task);
            }
        }
        self.items = remaining;
        expired
    }

    /// Rejects all queued tasks configured with [`HumanActivePolicy::Reject`]
    /// while leaving [`HumanActivePolicy::Wait`] tasks queued in strict FIFO order.
    pub(crate) fn reject_reject_policy_tasks<F>(&mut self, mut make_outcome: F) -> usize
    where
        F: FnMut() -> AgentTaskOutcome,
    {
        let mut rejected = 0usize;
        let mut remaining = VecDeque::with_capacity(self.items.len());
        while let Some(task) = self.items.pop_front() {
            if task.reply_tx.is_closed() {
                continue;
            }
            if task.request.if_human_active == HumanActivePolicy::Reject {
                let _ = task.reply_tx.send(Ok(make_outcome()));
                rejected += 1;
            } else {
                remaining.push_back(task);
            }
        }
        self.items = remaining;
        rejected
    }

    /// Fails all currently queued tasks with `outcome_fn()`.
    pub(crate) fn fail_all<F>(&mut self, mut make_outcome: F)
    where
        F: FnMut() -> Result<AgentTaskOutcome, CoreError>,
    {
        while let Some(task) = self.items.pop_front() {
            if !task.reply_tx.is_closed() {
                let _ = task.reply_tx.send(make_outcome());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_task(
        id: u64,
        policy: HumanActivePolicy,
        timeout: Duration,
    ) -> (
        QueuedAgentTask,
        oneshot::Receiver<Result<AgentTaskOutcome, CoreError>>,
    ) {
        let (tx, rx) = oneshot::channel();
        let now = Instant::now();
        let task = QueuedAgentTask {
            id,
            request: AgentTaskRequest::send_key(
                format!("cmd-{id}"),
                Bytes::from_static(b"\r"),
                timeout,
                policy,
            ),
            enqueued_at: now,
            deadline: now + timeout,
            reply_tx: tx,
        };
        (task, rx)
    }

    #[tokio::test(start_paused = true)]
    async fn enforces_capacity_and_skips_closed_callers() {
        let mut queue = BoundedAgentQueue::new(2);
        let (t1, rx1) = make_task(1, HumanActivePolicy::Reject, Duration::from_secs(5));
        let (t2, _rx2) = make_task(2, HumanActivePolicy::Wait, Duration::from_secs(5));
        let (t3, _rx3) = make_task(3, HumanActivePolicy::Reject, Duration::from_secs(5));

        assert!(queue.push(t1).is_ok());
        assert!(queue.push(t2).is_ok());
        match queue.push(t3) {
            Err(boxed) => assert!(matches!(boxed.1, CoreError::QueueFull { capacity: 2 })),
            Ok(()) => panic!("expected QueueFull"),
        }

        // Dropping rx1 cancels task 1; popping skips it and returns task 2!
        drop(rx1);
        let next = queue.pop_next_live().expect("task 2 should be live");
        assert_eq!(next.id, 2);
        assert!(queue.pop_next_live().is_none());
    }
}
