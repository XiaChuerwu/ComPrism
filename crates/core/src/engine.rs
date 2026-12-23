use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use parking_lot::RwLock;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::api_server::{start_api_server, ApiServerHandle};
use crate::config::{AppConfig, BoardConfig, ConfigStore};
use crate::coordinator::DEFAULT_MAX_QUEUE_DEPTH;
use crate::error::CoreError;
use crate::serial::{DetectedPortInfo, HotplugWatcher, ReconnectPolicy, SerialPortProvider};
use crate::session::SessionManager;

/// Top-level headless orchestration engine combining configuration storage,
/// multi-board session lifecycle management, and the local HTTP REST + MCP server.
///
/// Designed for both standalone headless testing/operation and embedding inside
/// `crates/desktop` (Tauri v2 shell).
pub struct ComPrismEngine<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    config_store: ConfigStore,
    config: Arc<RwLock<AppConfig>>,
    sessions: Arc<SessionManager<P, H>>,
    provider: Arc<P>,
    hotplug: Arc<H>,
    api_server: AsyncMutex<Option<ApiServerHandle>>,
    api_addr: RwLock<SocketAddr>,
    mutate_lock: AsyncMutex<()>,
    root_cancel: CancellationToken,
}

impl<P, H> ComPrismEngine<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    /// Starts the engine using `config_store`, binding the local API server to
    /// `127.0.0.1:<config.api_bind_port>` and launching all enabled boards.
    pub async fn start(
        config_store: ConfigStore,
        provider: Arc<P>,
        hotplug: Arc<H>,
    ) -> Result<Self, CoreError> {
        Self::start_with_options(
            config_store,
            provider,
            hotplug,
            ReconnectPolicy::default(),
            None,
        )
        .await
    }

    /// Starts the engine with explicit reconnect timing and an optional API bind
    /// port override (e.g. `Some(0)` in automated tests for an ephemeral port).
    pub async fn start_with_options(
        config_store: ConfigStore,
        provider: Arc<P>,
        hotplug: Arc<H>,
        reconnect_policy: ReconnectPolicy,
        bind_port_override: Option<u16>,
    ) -> Result<Self, CoreError> {
        let loaded = config_store.load_or_default()?;
        let config = loaded.config;
        let root_cancel = CancellationToken::new();

        let sessions = Arc::new(SessionManager::with_policies(
            Arc::clone(&provider),
            Arc::clone(&hotplug),
            config.coordinator.clone(),
            config.buffer.clone(),
            reconnect_policy,
            DEFAULT_MAX_QUEUE_DEPTH,
        ));

        let bind_port = bind_port_override.unwrap_or(config.api_bind_port);
        let api_handle = start_api_server(bind_port, Arc::clone(&sessions), &root_cancel).await?;
        let api_addr = api_handle.local_addr();

        // Start configured boards with per-board failure isolation: a single
        // board port conflict or open issue must not abort engine startup.
        for board in &config.boards {
            if board.enabled {
                if let Err(err) = sessions.start_board(board.clone()).await {
                    warn!(
                        board_id = %board.id,
                        alias = %board.alias,
                        port = %board.port_name,
                        error = %err,
                        "failed to start configured board on engine boot; registering as stopped"
                    );
                    sessions.register_stopped_board(board.clone());
                }
            } else {
                sessions.register_stopped_board(board.clone());
            }
        }

        info!(
            api_addr = %api_addr,
            boards = config.boards.len(),
            "ComPrismEngine started"
        );

        Ok(Self {
            config_store,
            config: Arc::new(RwLock::new(config)),
            sessions,
            provider,
            hotplug,
            api_server: AsyncMutex::new(Some(api_handle)),
            api_addr: RwLock::new(api_addr),
            mutate_lock: AsyncMutex::new(()),
            root_cancel,
        })
    }

    /// Returns a cloned snapshot of the active [`AppConfig`].
    #[must_use]
    pub fn config(&self) -> AppConfig {
        self.config.read().clone()
    }

    /// Returns the shared [`SessionManager`] handle.
    #[must_use]
    pub fn session_manager(&self) -> &Arc<SessionManager<P, H>> {
        &self.sessions
    }

    /// Returns the configured [`SerialPortProvider`].
    #[must_use]
    pub fn provider(&self) -> &Arc<P> {
        &self.provider
    }

    /// Returns the configured [`HotplugWatcher`].
    #[must_use]
    pub fn hotplug(&self) -> &Arc<H> {
        &self.hotplug
    }

    /// Returns the actual bound loopback address of the local HTTP REST + MCP server.
    #[must_use]
    pub fn api_addr(&self) -> SocketAddr {
        *self.api_addr.read()
    }

    /// Enumerates currently attached host serial ports via the configured provider.
    pub fn scan_ports(&self) -> Result<Vec<DetectedPortInfo>, CoreError> {
        self.provider.list_ports()
    }

    /// Validates, persists, and live-applies a full [`AppConfig`] update,
    /// restarting the local API server cleanly when `api_bind_port` changes.
    pub async fn update_config(&self, next: AppConfig) -> Result<(), CoreError> {
        let _guard = self.mutate_lock.lock().await;
        if self.root_cancel.is_cancelled() {
            return Err(CoreError::CoordinatorClosed);
        }

        next.validate()?;
        let prev = self.config.read().clone();

        // If `api_bind_port` changed, bind the replacement listener BEFORE
        // saving so `AddrInUse` fails early, and only swap/shut down the old
        // listener AFTER `config_store.save(&next)` succeeds.
        let pending_api_handle = if next.api_bind_port != prev.api_bind_port {
            Some(
                start_api_server(
                    next.api_bind_port,
                    Arc::clone(&self.sessions),
                    &self.root_cancel,
                )
                .await?,
            )
        } else {
            None
        };

        if let Err(err) = self.config_store.save(&next) {
            if let Some(new_handle) = pending_api_handle {
                new_handle.shutdown().await;
            }
            return Err(err);
        }

        if let Some(new_handle) = pending_api_handle {
            let new_addr = new_handle.local_addr();
            let old_handle = {
                let mut slot = self.api_server.lock().await;
                slot.replace(new_handle)
            };
            *self.api_addr.write() = new_addr;
            if let Some(old) = old_handle {
                old.shutdown().await;
            }
        }

        *self.config.write() = next.clone();

        if next.coordinator != prev.coordinator {
            self.sessions
                .update_coordinator_policy(next.coordinator.clone())
                .await;
        }
        if next.buffer != prev.buffer {
            self.sessions.update_buffer_policy(next.buffer.clone());
        }

        if next.boards != prev.boards {
            self.reconcile_boards(&prev.boards, &next.boards).await;
        }

        Ok(())
    }

    /// Inserts a new board or updates an existing board (matched by `board.id`),
    /// validating port/alias uniqueness, persisting configuration, and syncing runtime state.
    pub async fn upsert_board(&self, board: BoardConfig) -> Result<BoardConfig, CoreError> {
        let _guard = self.mutate_lock.lock().await;
        if self.root_cancel.is_cancelled() {
            return Err(CoreError::CoordinatorClosed);
        }

        let prev = self.config.read().clone();
        let mut next = prev.clone();

        let existing_idx = next.boards.iter().position(|b| b.id == board.id);
        let prev_board = existing_idx.map(|idx| next.boards[idx].clone());
        if let Some(idx) = existing_idx {
            next.boards[idx] = board.clone();
        } else {
            next.boards.push(board.clone());
        }

        next.validate()?;

        // Stop previous session if this board already existed.
        if prev_board.is_some() {
            let _ = self.sessions.stop_board(&board.id).await;
        }

        // Apply runtime state before committing to disk so TCP bind errors fail cleanly.
        if board.enabled {
            if let Err(err) = self.sessions.start_board(board.clone()).await {
                // Restore previous board state if an edit failed to start.
                if let Some(old_board) = prev_board {
                    if old_board.enabled {
                        let _ = self.sessions.start_board(old_board).await;
                    } else {
                        self.sessions.register_stopped_board(old_board);
                    }
                }
                return Err(err);
            }
        } else {
            self.sessions.register_stopped_board(board.clone());
        }

        if let Err(err) = self.config_store.save(&next) {
            // Roll back runtime state if disk persistence fails.
            let _ = self.sessions.remove_board(&board.id).await;
            if let Some(old_board) = prev_board {
                if old_board.enabled {
                    let _ = self.sessions.start_board(old_board).await;
                } else {
                    self.sessions.register_stopped_board(old_board);
                }
            }
            return Err(err);
        }

        *self.config.write() = next;
        Ok(board)
    }

    /// Stops (if active) and deletes a configured board by ID, alias, or COM port name.
    pub async fn delete_board(&self, target: &str) -> Result<(), CoreError> {
        let _guard = self.mutate_lock.lock().await;
        if self.root_cancel.is_cancelled() {
            return Err(CoreError::CoordinatorClosed);
        }

        let mut next = self.config.read().clone();
        let idx = find_board_index(&next.boards, target)
            .ok_or_else(|| CoreError::BoardNotFound(target.to_string()))?;
        let removed = next.boards.remove(idx);

        self.config_store.save(&next)?;
        *self.config.write() = next;

        let _ = self.sessions.remove_board(&removed.id).await;
        Ok(())
    }

    /// Enables or disables sharing for a configured board and persists the updated state.
    pub async fn toggle_board(
        &self,
        target: &str,
        enabled: bool,
    ) -> Result<BoardConfig, CoreError> {
        let _guard = self.mutate_lock.lock().await;
        if self.root_cancel.is_cancelled() {
            return Err(CoreError::CoordinatorClosed);
        }

        let mut next = self.config.read().clone();
        let idx = find_board_index(&next.boards, target)
            .ok_or_else(|| CoreError::BoardNotFound(target.to_string()))?;

        let prev_board = next.boards[idx].clone();
        let prev_enabled = prev_board.enabled;
        next.boards[idx].enabled = enabled;
        let updated = next.boards[idx].clone();
        next.validate()?;

        let mut runtime_changed = false;
        if enabled {
            if !prev_enabled || self.sessions.get_session(&updated.id).is_err() {
                self.sessions.start_board(updated.clone()).await?;
                runtime_changed = true;
            }
        } else if prev_enabled || self.sessions.get_session(&updated.id).is_ok() {
            let _ = self.sessions.stop_board(&updated.id).await;
            self.sessions.register_stopped_board(updated.clone());
            runtime_changed = true;
        }

        if let Err(err) = self.config_store.save(&next) {
            if runtime_changed {
                if prev_enabled {
                    let _ = self.sessions.start_board(prev_board).await;
                } else {
                    let _ = self.sessions.stop_board(&prev_board.id).await;
                    self.sessions.register_stopped_board(prev_board);
                }
            }
            return Err(err);
        }

        *self.config.write() = next;
        Ok(updated)
    }

    /// Gracefully shuts down the local API server and all running board sessions.
    pub async fn shutdown(&self) {
        let _guard = self.mutate_lock.lock().await;
        self.root_cancel.cancel();

        let api_handle = self.api_server.lock().await.take();
        if let Some(handle) = api_handle {
            handle.shutdown().await;
        }
        self.sessions.shutdown_all().await;
        info!("ComPrismEngine shut down cleanly");
    }

    async fn reconcile_boards(&self, prev: &[BoardConfig], next: &[BoardConfig]) {
        let prev_map: HashMap<&str, &BoardConfig> =
            prev.iter().map(|b| (b.id.as_str(), b)).collect();
        let next_map: HashMap<&str, &BoardConfig> =
            next.iter().map(|b| (b.id.as_str(), b)).collect();

        // Remove boards deleted from config.
        for old in prev {
            if !next_map.contains_key(old.id.as_str()) {
                let _ = self.sessions.remove_board(&old.id).await;
            }
        }

        // Stop boards that changed or were disabled BEFORE starting updated/new ones
        // so TCP ports and COM ports being reassigned don't collide transiently.
        for new_board in next {
            if let Some(old_board) = prev_map.get(new_board.id.as_str()) {
                if *old_board != new_board {
                    let _ = self.sessions.stop_board(&new_board.id).await;
                }
            }
        }

        // Start enabled boards and register stopped ones.
        for new_board in next {
            let unchanged_and_running = prev_map
                .get(new_board.id.as_str())
                .is_some_and(|old| *old == new_board && new_board.enabled)
                && self.sessions.get_session(&new_board.id).is_ok();

            if unchanged_and_running {
                continue;
            }

            if new_board.enabled {
                if let Err(err) = self.sessions.start_board(new_board.clone()).await {
                    warn!(
                        board_id = %new_board.id,
                        alias = %new_board.alias,
                        error = %err,
                        "failed to start board during config reconciliation"
                    );
                    self.sessions.register_stopped_board(new_board.clone());
                }
            } else {
                self.sessions.register_stopped_board(new_board.clone());
            }
        }
    }
}

fn find_board_index(boards: &[BoardConfig], target: &str) -> Option<usize> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(idx) = boards.iter().position(|b| b.id == trimmed) {
        return Some(idx);
    }
    if let Some(idx) = boards
        .iter()
        .position(|b| b.port_name.eq_ignore_ascii_case(trimmed))
    {
        return Some(idx);
    }
    boards.iter().position(|b| b.alias == trimmed)
}
