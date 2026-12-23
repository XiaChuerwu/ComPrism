use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::error::CoreError;
use crate::tcp_gateway::client::{run_client_session, HumanInputChunk};

/// Default maximum simultaneous human TCP/Telnet clients per board.
pub const DEFAULT_MAX_TCP_CLIENTS: usize = 16;

/// Default bounded write timeout per client frame to isolate stalled peers.
pub const DEFAULT_CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Configuration for a single board's loopback Raw TCP / Telnet gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpGatewayConfig {
    /// Local loopback TCP port on `127.0.0.1`. Pass `0` in tests to bind an
    /// OS-assigned ephemeral port.
    pub port: u16,
    /// Upper bound on concurrent client connections (defaults to `16`).
    pub max_clients: usize,
}

impl Default for TcpGatewayConfig {
    fn default() -> Self {
        Self {
            port: 0,
            max_clients: DEFAULT_MAX_TCP_CLIENTS,
        }
    }
}

impl TcpGatewayConfig {
    /// Creates a gateway configuration for `127.0.0.1:<port>` with the default
    /// maximum client cap (`16`).
    #[must_use]
    pub const fn new(port: u16) -> Self {
        Self {
            port,
            max_clients: DEFAULT_MAX_TCP_CLIENTS,
        }
    }
}

/// Shared synchronized active client counter ensuring `client_count_rx` never
/// drifts from the actual count and every exit path decrements via RAII.
struct ClientCounter {
    count: Mutex<usize>,
    max_clients: usize,
    tx: watch::Sender<usize>,
}

impl ClientCounter {
    fn new(max_clients: usize) -> (Arc<Self>, watch::Receiver<usize>) {
        let (tx, rx) = watch::channel(0);
        let counter = Arc::new(Self {
            count: Mutex::new(0),
            max_clients,
            tx,
        });
        (counter, rx)
    }

    fn try_acquire(self: &Arc<Self>) -> Option<ClientCountGuard> {
        let mut count = self
            .count
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *count >= self.max_clients {
            return None;
        }
        *count += 1;
        let _ = self.tx.send(*count);
        Some(ClientCountGuard {
            counter: Arc::clone(self),
        })
    }
}

/// RAII guard guaranteeing client count decrements on every disconnect path.
struct ClientCountGuard {
    counter: Arc<ClientCounter>,
}

impl Drop for ClientCountGuard {
    fn drop(&mut self) {
        let mut count = self
            .counter
            .count
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *count = count.saturating_sub(1);
        let _ = self.counter.tx.send(*count);
    }
}

/// Running loopback TCP gateway handle exposing live metrics and graceful shutdown.
pub struct TcpGatewayHandle {
    local_addr: SocketAddr,
    client_count_rx: watch::Receiver<usize>,
    cancel_token: CancellationToken,
    accept_task: Option<JoinHandle<()>>,
}

impl TcpGatewayHandle {
    /// Returns the actual bound loopback address (`127.0.0.1:<port>`).
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Returns the current number of active connected TCP/Telnet clients.
    #[must_use]
    pub fn client_count(&self) -> usize {
        *self.client_count_rx.borrow()
    }

    /// Returns a cloned watch receiver tracking live connected client count.
    #[must_use]
    pub fn client_count_rx(&self) -> watch::Receiver<usize> {
        self.client_count_rx.clone()
    }

    /// Returns a clone of the gateway's [`CancellationToken`].
    #[must_use]
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel_token.clone()
    }

    /// Gracefully stops accepting new connections, closes active client tasks,
    /// and releases the bound TCP listener port.
    pub async fn shutdown(mut self) {
        self.cancel_token.cancel();
        if let Some(task) = self.accept_task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for TcpGatewayHandle {
    fn drop(&mut self) {
        self.cancel_token.cancel();
    }
}

/// Starts a multi-client loopback Raw TCP / Telnet gateway bound strictly to
/// `127.0.0.1:<config.port>`.
pub async fn start_tcp_gateway(
    config: TcpGatewayConfig,
    human_input_tx: mpsc::Sender<HumanInputChunk>,
    rx_broadcast_tx: broadcast::Sender<Bytes>,
    cancel_token: CancellationToken,
) -> Result<TcpGatewayHandle, CoreError> {
    start_tcp_gateway_with_write_timeout(
        config,
        DEFAULT_CLIENT_WRITE_TIMEOUT,
        human_input_tx,
        rx_broadcast_tx,
        cancel_token,
    )
    .await
}

/// Starts a multi-client loopback Raw TCP / Telnet gateway with an explicit
/// per-client write timeout (useful for deterministic stalled-client tests).
pub async fn start_tcp_gateway_with_write_timeout(
    config: TcpGatewayConfig,
    client_write_timeout: Duration,
    human_input_tx: mpsc::Sender<HumanInputChunk>,
    rx_broadcast_tx: broadcast::Sender<Bytes>,
    cancel_token: CancellationToken,
) -> Result<TcpGatewayHandle, CoreError> {
    if config.max_clients == 0 {
        return Err(CoreError::InvalidArgument(
            "tcp gateway max_clients must be > 0".to_string(),
        ));
    }

    let bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, config.port));
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| CoreError::TcpBind {
            port: config.port,
            message: err.to_string(),
            source: Some(err),
        })?;

    let local_addr = listener.local_addr().map_err(|err| CoreError::TcpBind {
        port: config.port,
        message: format!("failed to query bound local address: {err}"),
        source: Some(err),
    })?;

    info!(%local_addr, max_clients = config.max_clients, "loopback TCP gateway listening");

    let (counter, client_count_rx) = ClientCounter::new(config.max_clients);
    let gateway_cancel = cancel_token.child_token();
    let task_cancel = gateway_cancel.clone();

    let accept_task = tokio::spawn(async move {
        let next_client_id = AtomicU64::new(1);
        let mut client_tasks: JoinSet<()> = JoinSet::new();

        loop {
            tokio::select! {
                _ = task_cancel.cancelled() => {
                    break;
                }
                // Continuously reap finished client tasks so JoinSet stays bounded.
                Some(_) = client_tasks.join_next(), if !client_tasks.is_empty() => {}
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, peer_addr)) => {
                            let Some(guard) = counter.try_acquire() else {
                                warn!(
                                    %local_addr,
                                    %peer_addr,
                                    max_clients = counter.max_clients,
                                    "rejecting TCP client: max_clients limit reached"
                                );
                                drop(stream);
                                continue;
                            };

                            let client_id = next_client_id.fetch_add(1, Ordering::Relaxed);
                            let client_input_tx = human_input_tx.clone();
                            let client_rx = rx_broadcast_tx.subscribe();
                            let client_cancel = task_cancel.child_token();

                            client_tasks.spawn(async move {
                                let _guard = guard;
                                run_client_session(
                                    client_id,
                                    peer_addr,
                                    stream,
                                    client_input_tx,
                                    client_rx,
                                    client_write_timeout,
                                    client_cancel,
                                )
                                .await;
                            });
                        }
                        Err(err) => {
                            warn!(%local_addr, error = %err, "TCP listener accept error");
                            tokio::select! {
                                _ = task_cancel.cancelled() => break,
                                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                            }
                        }
                    }
                }
            }
        }

        // Drop the listener first so the TCP port is released immediately.
        drop(listener);

        // Wait for all active client sessions to finish cleanly.
        while client_tasks.join_next().await.is_some() {}
        debug!(%local_addr, "loopback TCP gateway stopped cleanly");
    });

    Ok(TcpGatewayHandle {
        local_addr,
        client_count_rx,
        cancel_token: gateway_cancel,
        accept_task: Some(accept_task),
    })
}
