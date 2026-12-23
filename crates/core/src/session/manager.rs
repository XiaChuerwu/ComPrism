use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::config::{BoardConfig, BoardId, BufferPolicy, CoordinatorPolicy};
use crate::coordinator::{HumanInterventionState, DEFAULT_MAX_QUEUE_DEPTH};
use crate::error::CoreError;
use crate::serial::{HotplugWatcher, PortLinkState, ReconnectPolicy, SerialPortProvider};
use crate::session::board_session::BoardSession;
use crate::session::events::{BoardRuntimeStatus, SessionEvent};

/// Bounded broadcast channel capacity for global session events.
pub const SESSION_EVENT_CHANNEL_CAPACITY: usize = 256;

struct ManagedBoard {
    config: BoardConfig,
    session: Option<Arc<BoardSession>>,
}

/// Multi-board lifecycle manager providing strict per-board failure isolation,
/// conflict checks, target resolution (`COMx` case-insensitive -> exact alias -> board ID),
/// and clean shutdown.
pub struct SessionManager<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    provider: Arc<P>,
    hotplug: Arc<H>,
    coordinator_policy: RwLock<CoordinatorPolicy>,
    buffer_policy: RwLock<BufferPolicy>,
    reconnect_policy: ReconnectPolicy,
    max_queue_depth: usize,
    boards: RwLock<HashMap<BoardId, ManagedBoard>>,
    events_tx: broadcast::Sender<SessionEvent>,
    root_cancel: CancellationToken,
}

impl<P, H> SessionManager<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    /// Creates a new [`SessionManager`] with default [`ReconnectPolicy`].
    #[must_use]
    pub fn new(
        provider: Arc<P>,
        hotplug: Arc<H>,
        coordinator_policy: CoordinatorPolicy,
        buffer_policy: BufferPolicy,
    ) -> Self {
        Self::with_policies(
            provider,
            hotplug,
            coordinator_policy,
            buffer_policy,
            ReconnectPolicy::default(),
            DEFAULT_MAX_QUEUE_DEPTH,
        )
    }

    /// Creates a new [`SessionManager`] with explicit reconnect policy and queue depth.
    #[must_use]
    pub fn with_policies(
        provider: Arc<P>,
        hotplug: Arc<H>,
        coordinator_policy: CoordinatorPolicy,
        buffer_policy: BufferPolicy,
        reconnect_policy: ReconnectPolicy,
        max_queue_depth: usize,
    ) -> Self {
        let (events_tx, _events_rx) = broadcast::channel(SESSION_EVENT_CHANNEL_CAPACITY);
        Self {
            provider,
            hotplug,
            coordinator_policy: RwLock::new(coordinator_policy),
            buffer_policy: RwLock::new(buffer_policy),
            reconnect_policy,
            max_queue_depth: max_queue_depth.max(1),
            boards: RwLock::new(HashMap::new()),
            events_tx,
            root_cancel: CancellationToken::new(),
        }
    }

    /// Subscribes to aggregated [`SessionEvent`] notifications across all boards.
    #[must_use]
    pub fn subscribe_events(&self) -> broadcast::Receiver<SessionEvent> {
        self.events_tx.subscribe()
    }

    /// Starts a board session, checking for running ID / alias / serial port / TCP port collisions.
    pub async fn start_board(
        &self,
        mut config: BoardConfig,
    ) -> Result<Arc<BoardSession>, CoreError> {
        if self.root_cancel.is_cancelled() {
            return Err(CoreError::CoordinatorClosed);
        }

        config.enabled = true;

        // Pre-flight conflict check under short read lock (dropped before `.await`).
        let (coord_policy, buf_policy) = {
            let boards = self.boards.read();
            self.validate_start_conflicts(&boards, &config)?;
            (
                self.coordinator_policy.read().clone(),
                self.buffer_policy.read().clone(),
            )
        };

        let session = BoardSession::start_with_options(
            config.clone(),
            coord_policy,
            buf_policy,
            self.reconnect_policy,
            self.max_queue_depth,
            Arc::clone(&self.provider),
            Arc::clone(&self.hotplug),
            Some(self.events_tx.clone()),
            &self.root_cancel,
        )
        .await?;

        // Insert under short write lock; re-validate against concurrent `start_board` or `shutdown_all` races.
        let insert_res = {
            let mut boards = self.boards.write();
            if self.root_cancel.is_cancelled() {
                Err(CoreError::CoordinatorClosed)
            } else if let Err(err) = self.validate_start_conflicts(&boards, &config) {
                Err(err)
            } else {
                boards.insert(
                    config.id.clone(),
                    ManagedBoard {
                        config,
                        session: Some(Arc::clone(&session)),
                    },
                );
                Ok(())
            }
        };

        if let Err(err) = insert_res {
            session.stop().await;
            return Err(err);
        }

        let _ = self
            .events_tx
            .send(SessionEvent::StatusChanged(session.status()));

        Ok(session)
    }

    /// Stops an active board session (releasing its serial handle and TCP port)
    /// while retaining its board metadata in stopped state.
    pub async fn stop_board(&self, target: &str) -> Result<(), CoreError> {
        let (session_opt, stopped_status) = {
            let mut boards = self.boards.write();
            let board_id = resolve_board_id(&boards, target)?;
            let entry = boards
                .get_mut(&board_id)
                .ok_or_else(|| CoreError::BoardNotFound(target.to_string()))?;
            entry.config.enabled = false;
            let session_opt = entry.session.take();
            let stopped_status = stopped_board_status(&entry.config);
            (session_opt, stopped_status)
        };

        if let Some(session) = session_opt {
            session.stop().await;
        }

        let _ = self
            .events_tx
            .send(SessionEvent::StatusChanged(stopped_status));
        Ok(())
    }

    /// Stops (if running) and completely removes a board from the manager.
    pub async fn remove_board(&self, target: &str) -> Result<(), CoreError> {
        let session_opt = {
            let mut boards = self.boards.write();
            let board_id = resolve_board_id(&boards, target)?;
            boards.remove(&board_id).and_then(|entry| entry.session)
        };

        if let Some(session) = session_opt {
            session.stop().await;
        }
        Ok(())
    }

    /// Registers a disabled/stopped board configuration so it is visible in
    /// `list_statuses()` and `get_board_status()` without starting a session.
    /// Does not overwrite an already-running session for the same board ID.
    pub fn register_stopped_board(&self, mut config: BoardConfig) {
        config.enabled = false;
        let status = stopped_board_status(&config);
        {
            let mut boards = self.boards.write();
            if let Some(existing) = boards.get(&config.id) {
                if existing.session.is_some() {
                    return;
                }
            }
            boards.insert(
                config.id.clone(),
                ManagedBoard {
                    config,
                    session: None,
                },
            );
        }
        let _ = self.events_tx.send(SessionEvent::StatusChanged(status));
    }

    /// Resolves a board (running or stopped) by target:
    /// 1. Case-insensitive COM port name (`COM3` / `com3`)
    /// 2. Exact board alias (`RV1106-主板`)
    /// 3. Exact board ID
    pub fn resolve_board(
        &self,
        target: &str,
    ) -> Result<(BoardConfig, Option<Arc<BoardSession>>), CoreError> {
        let boards = self.boards.read();
        let board_id = resolve_board_id(&boards, target)?;
        let entry = boards
            .get(&board_id)
            .ok_or_else(|| CoreError::BoardNotFound(target.to_string()))?;
        Ok((entry.config.clone(), entry.session.clone()))
    }

    /// Returns a live or stopped [`BoardRuntimeStatus`] snapshot for a single board.
    pub fn get_board_status(&self, target: &str) -> Result<BoardRuntimeStatus, CoreError> {
        let (config, session) = self.resolve_board(target)?;
        Ok(match session {
            Some(sess) => sess.status(),
            None => stopped_board_status(&config),
        })
    }

    /// Resolves a running [`BoardSession`] by target:
    /// 1. Case-insensitive COM port name (`COM3` / `com3`)
    /// 2. Exact board alias (`RV1106-主板`)
    /// 3. Exact board ID
    pub fn get_session(&self, target: &str) -> Result<Arc<BoardSession>, CoreError> {
        let boards = self.boards.read();
        let board_id = resolve_board_id(&boards, target)?;
        boards
            .get(&board_id)
            .and_then(|entry| entry.session.clone())
            .ok_or_else(|| CoreError::BoardNotFound(target.to_string()))
    }

    /// Lists live [`BoardRuntimeStatus`] snapshots for all managed boards,
    /// deterministically sorted by alias then port name.
    #[must_use]
    pub fn list_statuses(&self) -> Vec<BoardRuntimeStatus> {
        let mut statuses: Vec<BoardRuntimeStatus> = {
            let boards = self.boards.read();
            boards
                .values()
                .map(|entry| match &entry.session {
                    Some(session) => session.status(),
                    None => stopped_board_status(&entry.config),
                })
                .collect()
        };
        statuses.sort_by(|a, b| {
            a.alias
                .cmp(&b.alias)
                .then_with(|| a.port_name.cmp(&b.port_name))
                .then_with(|| a.board_id.cmp(&b.board_id))
        });
        statuses
    }

    /// Explicitly sets or clears `ManualPaused` on a single running board.
    pub async fn set_manual_pause(&self, target: &str, paused: bool) -> Result<(), CoreError> {
        let session = self.get_session(target)?;
        session.set_manual_pause(paused).await
    }

    /// Explicitly sets or clears `ManualPaused` on all currently running boards.
    /// Tolerates `CoreError::CoordinatorClosed` from concurrently stopping sessions
    /// so remaining live boards still receive the update.
    pub async fn set_global_manual_pause(&self, paused: bool) -> Result<(), CoreError> {
        let sessions: Vec<Arc<BoardSession>> = {
            let boards = self.boards.read();
            boards
                .values()
                .filter_map(|entry| entry.session.clone())
                .collect()
        };

        for session in sessions {
            match session.set_manual_pause(paused).await {
                Ok(()) | Err(CoreError::CoordinatorClosed) => {}
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Updates default coordinator policy and propagates it to all running boards.
    pub async fn update_coordinator_policy(&self, policy: CoordinatorPolicy) {
        let sessions: Vec<Arc<BoardSession>> = {
            *self.coordinator_policy.write() = policy.clone();
            let boards = self.boards.read();
            boards
                .values()
                .filter_map(|entry| entry.session.clone())
                .collect()
        };
        for session in sessions {
            let _ = session.update_coordinator_policy(policy.clone()).await;
        }
    }

    /// Updates default ring buffer policy and propagates it to all running boards.
    pub fn update_buffer_policy(&self, policy: BufferPolicy) {
        let sessions: Vec<Arc<BoardSession>> = {
            *self.buffer_policy.write() = policy.clone();
            let boards = self.boards.read();
            boards
                .values()
                .filter_map(|entry| entry.session.clone())
                .collect()
        };
        for session in sessions {
            session.update_buffer_policy(policy.clone());
        }
    }

    /// Gracefully stops all active board sessions and releases all serial and TCP handles.
    pub async fn shutdown_all(&self) {
        self.root_cancel.cancel();
        let sessions: Vec<Arc<BoardSession>> = {
            let mut boards = self.boards.write();
            boards
                .values_mut()
                .filter_map(|entry| {
                    entry.config.enabled = false;
                    entry.session.take()
                })
                .collect()
        };

        for session in sessions {
            session.stop().await;
        }
    }

    fn validate_start_conflicts(
        &self,
        boards: &HashMap<BoardId, ManagedBoard>,
        config: &BoardConfig,
    ) -> Result<(), CoreError> {
        if let Some(existing) = boards.get(&config.id) {
            if existing.session.is_some() {
                return Err(CoreError::BoardAlreadyRunning(config.id.clone()));
            }
        }

        for (other_id, other) in boards {
            if other_id == &config.id || other.session.is_none() {
                continue;
            }
            if other
                .config
                .port_name
                .eq_ignore_ascii_case(&config.port_name)
            {
                return Err(CoreError::BoardAlreadyRunning(format!(
                    "serial port '{}' is already managed by board '{}'",
                    config.port_name, other.config.alias
                )));
            }
            if other.config.alias.eq_ignore_ascii_case(&config.alias) {
                return Err(CoreError::ConfigValidation(format!(
                    "duplicate board alias '{}' (conflicts with running board '{}')",
                    config.alias, other.config.alias
                )));
            }
            if config.tcp_port != 0 && other.config.tcp_port == config.tcp_port {
                return Err(CoreError::PortConflict {
                    port: config.tcp_port,
                    detail: format!(
                        "tcp_port {} is already in use by board '{}'",
                        config.tcp_port, other.config.alias
                    ),
                });
            }
        }
        Ok(())
    }
}

fn resolve_board_id(
    boards: &HashMap<BoardId, ManagedBoard>,
    target: &str,
) -> Result<BoardId, CoreError> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(CoreError::BoardNotFound(target.to_string()));
    }

    // Always prioritize active running boards over stopped entries so a stopped
    // board can never shadow a live board on the same COM port or alias.
    if let Some(id) = find_board_id_filtered(boards, trimmed, true) {
        return Ok(id);
    }
    if let Some(id) = find_board_id_filtered(boards, trimmed, false) {
        return Ok(id);
    }

    Err(CoreError::BoardNotFound(target.to_string()))
}

fn find_board_id_filtered(
    boards: &HashMap<BoardId, ManagedBoard>,
    trimmed: &str,
    active_only: bool,
) -> Option<BoardId> {
    let matches_state = |b: &ManagedBoard| b.session.is_some() == active_only;

    // 1. Case-insensitive COM port match
    if let Some((id, _)) = boards
        .iter()
        .find(|(_, b)| matches_state(b) && b.config.port_name.eq_ignore_ascii_case(trimmed))
    {
        return Some(id.clone());
    }

    // 2. Exact alias match
    if let Some((id, _)) = boards
        .iter()
        .find(|(_, b)| matches_state(b) && b.config.alias == trimmed)
    {
        return Some(id.clone());
    }

    // 3. Exact board ID match
    if let Some(entry) = boards.get(trimmed) {
        if matches_state(entry) {
            return Some(trimmed.to_string());
        }
    }

    None
}

fn stopped_board_status(config: &BoardConfig) -> BoardRuntimeStatus {
    BoardRuntimeStatus {
        board_id: config.id.clone(),
        alias: config.alias.clone(),
        port_name: config.port_name.clone(),
        friendly_name: config.hardware_hint.clone(),
        tcp_port: config.tcp_port,
        enabled: false,
        link_state: PortLinkState::Disconnected,
        human_clients: 0,
        coordinator_state: HumanInterventionState::Idle,
        queue_depth: 0,
        last_human_cmd: None,
        last_human_activity_ago_ms: None,
    }
}
