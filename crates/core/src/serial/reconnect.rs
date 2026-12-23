use std::future::Future;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::config::SerialParams;
use crate::serial::traits::{HotplugEvent, HotplugWatcher, SerialPortProvider};

/// Hardware link lifecycle state for a single serial port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortLinkState {
    /// Link is intentionally stopped / inactive.
    Disconnected,
    /// Physical serial port is open and actively streaming.
    Connected,
    /// Physical port detached or encountered an I/O failure; attempting hotplug
    /// and bounded exponential backoff recovery while external TCP stays alive.
    Reconnecting,
    /// Opening the port failed (e.g. missing device or occupied by another app).
    OpenFailed,
}

/// Timing policy governing hotplug settle delay and bounded exponential backoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Delay after a `DeviceArrived` hotplug event so the USB-UART driver can
    /// finish initializing its device node before opening.
    pub arrival_settle_delay: Duration,
    /// Initial retry backoff after a failed reopen attempt.
    pub initial_backoff: Duration,
    /// Upper bound for exponential retry backoff.
    pub max_backoff: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            arrival_settle_delay: Duration::from_millis(150),
            initial_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_millis(2_000),
        }
    }
}

impl ReconnectPolicy {
    /// Computes the next bounded backoff duration (`min(current * 2, max_backoff)`).
    #[must_use]
    pub fn next_backoff(&self, current: Duration) -> Duration {
        let floor = self.initial_backoff.min(self.max_backoff);
        let base = if current.is_zero() { floor } else { current };
        base.saturating_mul(2).min(self.max_backoff)
    }
}

/// Reason an active serial transport session ended.
#[derive(Debug)]
pub enum LinkTermination {
    /// Graceful stop triggered via cancellation token.
    Cancelled,
    /// Underlying serial stream encountered an I/O error.
    IoError(std::io::Error),
    /// Underlying serial stream reached EOF.
    Eof,
    /// OS hotplug event reported this serial port was removed.
    DeviceRemoved,
}

/// Win32 raw error codes indicating a serial device was disconnected, removed,
/// or invalidated (e.g. USB-UART unplug on CH341SER / CP210x / FTDI).
const WIN32_DISCONNECT_CODES: &[i32] = &[
    2,    // ERROR_FILE_NOT_FOUND
    5,    // ERROR_ACCESS_DENIED (CH341SER returns this on surprise removal)
    6,    // ERROR_INVALID_HANDLE
    22,   // ERROR_BAD_COMMAND
    31,   // ERROR_GEN_FAILURE
    995,  // ERROR_OPERATION_ABORTED
    1167, // ERROR_DEVICE_NOT_CONNECTED
];

/// Returns `true` if the I/O error indicates the serial link has been lost and
/// the OS handle must be dropped immediately before attempting recovery.
#[must_use]
pub fn is_disconnect_io_error(err: &std::io::Error) -> bool {
    if let Some(code) = err.raw_os_error() {
        if WIN32_DISCONNECT_CODES.contains(&code) {
            return true;
        }
    }
    matches!(
        err.kind(),
        ErrorKind::BrokenPipe
            | ErrorKind::UnexpectedEof
            | ErrorKind::NotConnected
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
    )
}

/// Coordinates opening, running, dropping, and hotplug-reconnecting a single
/// serial port while emitting [`PortLinkState`] transitions.
pub struct ReconnectSupervisor<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    provider: Arc<P>,
    hotplug: Arc<H>,
    port_name: String,
    serial_params: SerialParams,
    auto_reconnect: bool,
    policy: ReconnectPolicy,
    state_tx: watch::Sender<PortLinkState>,
}

impl<P, H> ReconnectSupervisor<P, H>
where
    P: SerialPortProvider,
    H: HotplugWatcher,
{
    /// Creates a new supervisor initialized in [`PortLinkState::Disconnected`].
    #[must_use]
    pub fn new(
        provider: Arc<P>,
        hotplug: Arc<H>,
        port_name: impl Into<String>,
        serial_params: SerialParams,
        auto_reconnect: bool,
        policy: ReconnectPolicy,
    ) -> Self {
        let (state_tx, _state_rx) = watch::channel(PortLinkState::Disconnected);
        Self {
            provider,
            hotplug,
            port_name: port_name.into(),
            serial_params,
            auto_reconnect,
            policy,
            state_tx,
        }
    }

    /// Subscribes to live [`PortLinkState`] transitions for this serial port.
    #[must_use]
    pub fn state_rx(&self) -> watch::Receiver<PortLinkState> {
        self.state_tx.subscribe()
    }

    /// Runs the serial link lifecycle loop until `cancel_token` is cancelled
    /// (or until initial/runtime failure when `auto_reconnect` is `false`).
    pub async fn run<F, Fut>(self, cancel_token: CancellationToken, on_connected: F)
    where
        F: FnMut(P::Transport, CancellationToken) -> Fut,
        Fut: Future<Output = LinkTermination>,
    {
        run_serial_link_loop(
            self.provider,
            self.hotplug,
            self.port_name,
            self.serial_params,
            self.auto_reconnect,
            self.policy,
            self.state_tx,
            cancel_token,
            on_connected,
        )
        .await;
    }
}

/// Core serial link supervision loop.
///
/// Safety invariant (anti-zombie-handle discipline for CH341A / USB-UART):
/// Whenever the active `on_connected` future exits or a matching `DeviceRemoved`
/// event fires, the active transport future is driven to completion and dropped
/// **before** transitioning to [`PortLinkState::Reconnecting`] or calling
/// `provider.open(...)` again.
#[allow(clippy::too_many_arguments)]
pub async fn run_serial_link_loop<P, H, F, Fut>(
    provider: Arc<P>,
    hotplug: Arc<H>,
    port_name: String,
    serial_params: SerialParams,
    auto_reconnect: bool,
    policy: ReconnectPolicy,
    state_tx: watch::Sender<PortLinkState>,
    cancel_token: CancellationToken,
    mut on_connected: F,
) where
    P: SerialPortProvider,
    H: HotplugWatcher,
    F: FnMut(P::Transport, CancellationToken) -> Fut,
    Fut: Future<Output = LinkTermination>,
{
    let mut hotplug_rx = hotplug.subscribe();
    let mut hotplug_closed = false;
    let mut has_connected_once = false;
    let mut current_backoff = policy.initial_backoff.min(policy.max_backoff);

    loop {
        if cancel_token.is_cancelled() {
            publish_state(&state_tx, PortLinkState::Disconnected);
            return;
        }

        match provider.open(&port_name, &serial_params) {
            Ok(transport) => {
                has_connected_once = true;
                current_backoff = policy.initial_backoff.min(policy.max_backoff);
                publish_state(&state_tx, PortLinkState::Connected);
                info!(port = %port_name, baud = serial_params.baud_rate, "serial link connected");

                let link_cancel = cancel_token.child_token();
                let termination = {
                    let mut link_fut = Box::pin(on_connected(transport, link_cancel.clone()));
                    let outcome = tokio::select! {
                        term = &mut link_fut => term,
                        removed = wait_for_matching_removal(&mut hotplug_rx, &port_name), if !hotplug_closed => {
                            if removed {
                                warn!(port = %port_name, "hotplug reported device removal; dropping active serial handle immediately");
                                link_cancel.cancel();
                                let _ = (&mut link_fut).await;
                                LinkTermination::DeviceRemoved
                            } else {
                                hotplug_closed = true;
                                (&mut link_fut).await
                            }
                        }
                    };
                    // Explicit drop guarantees the active `P::Transport` owned by
                    // `link_fut` is closed BEFORE any state transition or reopen.
                    drop(link_fut);
                    outcome
                };

                if cancel_token.is_cancelled() {
                    publish_state(&state_tx, PortLinkState::Disconnected);
                    return;
                }

                match termination {
                    LinkTermination::Cancelled => {
                        publish_state(&state_tx, PortLinkState::Disconnected);
                        return;
                    }
                    LinkTermination::IoError(err) => {
                        let disconnect = is_disconnect_io_error(&err);
                        warn!(
                            port = %port_name,
                            error = %err,
                            raw_os_error = ?err.raw_os_error(),
                            is_disconnect = disconnect,
                            "serial link ended with I/O error; handle dropped"
                        );
                    }
                    LinkTermination::Eof => {
                        warn!(port = %port_name, "serial link reached EOF; handle dropped");
                    }
                    LinkTermination::DeviceRemoved => {
                        info!(port = %port_name, "serial link detached via hotplug; handle dropped");
                    }
                }

                if !auto_reconnect {
                    publish_state(&state_tx, PortLinkState::Disconnected);
                    return;
                }

                publish_state(&state_tx, PortLinkState::Reconnecting);
            }
            Err(err) => {
                warn!(port = %port_name, error = %err, "failed to open serial port");
                if !auto_reconnect {
                    publish_state(&state_tx, PortLinkState::OpenFailed);
                    return;
                }

                if has_connected_once {
                    publish_state(&state_tx, PortLinkState::Reconnecting);
                } else {
                    publish_state(&state_tx, PortLinkState::OpenFailed);
                }
            }
        }

        // Wait for either cancellation, a matching `DeviceArrived` hotplug event,
        // or the bounded exponential backoff timer.
        let wait_delay = current_backoff;
        let retry_trigger = wait_for_reconnect_trigger(
            &cancel_token,
            &mut hotplug_rx,
            &mut hotplug_closed,
            &port_name,
            wait_delay,
            policy.arrival_settle_delay,
        )
        .await;

        match retry_trigger {
            RetryTrigger::Cancelled => {
                publish_state(&state_tx, PortLinkState::Disconnected);
                return;
            }
            RetryTrigger::HotplugArrived => {
                debug!(port = %port_name, "hotplug arrival settled; resetting backoff and retrying open");
                current_backoff = policy.initial_backoff.min(policy.max_backoff);
            }
            RetryTrigger::BackoffElapsed => {
                current_backoff = policy.next_backoff(current_backoff);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetryTrigger {
    Cancelled,
    HotplugArrived,
    BackoffElapsed,
}

fn publish_state(tx: &watch::Sender<PortLinkState>, next: PortLinkState) {
    tx.send_if_modified(|current| {
        if *current != next {
            *current = next;
            true
        } else {
            false
        }
    });
}

fn port_matches(candidate: Option<&str>, target_port: &str) -> bool {
    match candidate {
        Some(port) => port.eq_ignore_ascii_case(target_port),
        None => true,
    }
}

/// Waits for a `DeviceRemoved` event matching `target_port` (ignoring arrivals
/// and unrelated ports). Returns `true` on matching removal, `false` if the
/// broadcast channel closed.
async fn wait_for_matching_removal(
    hotplug_rx: &mut broadcast::Receiver<HotplugEvent>,
    target_port: &str,
) -> bool {
    loop {
        match hotplug_rx.recv().await {
            Ok(HotplugEvent::DeviceRemoved {
                port_name: Some(port),
            }) if port.eq_ignore_ascii_case(target_port) => {
                return true;
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                debug!(
                    port = %target_port,
                    skipped,
                    "hotplug receiver lagged while connected; continuing"
                );
            }
            Err(broadcast::error::RecvError::Closed) => return false,
        }
    }
}

/// Waits for a `DeviceArrived` event matching `target_port` or `None` (unknown
/// port fallback). Returns `true` on matching arrival, `false` if channel closed.
async fn wait_for_matching_arrival(
    hotplug_rx: &mut broadcast::Receiver<HotplugEvent>,
    target_port: &str,
) -> bool {
    loop {
        match hotplug_rx.recv().await {
            Ok(HotplugEvent::DeviceArrived { port_name })
                if port_matches(port_name.as_deref(), target_port) =>
            {
                return true;
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                debug!(
                    port = %target_port,
                    skipped,
                    "hotplug receiver lagged while reconnecting; continuing"
                );
            }
            Err(broadcast::error::RecvError::Closed) => return false,
        }
    }
}

async fn wait_for_reconnect_trigger(
    cancel_token: &CancellationToken,
    hotplug_rx: &mut broadcast::Receiver<HotplugEvent>,
    hotplug_closed: &mut bool,
    target_port: &str,
    backoff_delay: Duration,
    arrival_settle_delay: Duration,
) -> RetryTrigger {
    let sleep = tokio::time::sleep(backoff_delay);
    tokio::pin!(sleep);

    loop {
        tokio::select! {
            _ = cancel_token.cancelled() => return RetryTrigger::Cancelled,
            _ = &mut sleep => return RetryTrigger::BackoffElapsed,
            arrived = wait_for_matching_arrival(hotplug_rx, target_port), if !*hotplug_closed => {
                if !arrived {
                    *hotplug_closed = true;
                    continue;
                }
                if !arrival_settle_delay.is_zero() {
                    tokio::select! {
                        _ = cancel_token.cancelled() => return RetryTrigger::Cancelled,
                        _ = tokio::time::sleep(arrival_settle_delay) => {}
                    }
                }
                return RetryTrigger::HotplugArrived;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use tokio::io::{AsyncReadExt, DuplexStream, ReadHalf, WriteHalf};

    use super::*;
    use crate::error::CoreError;
    use crate::serial::traits::{DetectedPortInfo, SerialTransport};

    struct TrackedReader {
        inner: ReadHalf<DuplexStream>,
        _guard: Arc<HandleDropGuard>,
    }

    struct TrackedWriter {
        inner: WriteHalf<DuplexStream>,
        _guard: Arc<HandleDropGuard>,
    }

    struct HandleDropGuard {
        active_handles: Arc<AtomicUsize>,
    }

    impl Drop for HandleDropGuard {
        fn drop(&mut self) {
            self.active_handles.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl tokio::io::AsyncRead for TrackedReader {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl tokio::io::AsyncWrite for TrackedWriter {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
        }

        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_flush(cx)
        }

        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    struct SplitMockTransport {
        stream: DuplexStream,
        guard: Arc<HandleDropGuard>,
    }

    impl SerialTransport for SplitMockTransport {
        type Reader = TrackedReader;
        type Writer = TrackedWriter;

        fn split(self) -> (Self::Reader, Self::Writer) {
            let (r, w) = tokio::io::split(self.stream);
            (
                TrackedReader {
                    inner: r,
                    _guard: Arc::clone(&self.guard),
                },
                TrackedWriter {
                    inner: w,
                    _guard: self.guard,
                },
            )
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

    struct MockSerialProvider {
        active_handles: Arc<AtomicUsize>,
        open_calls: AtomicUsize,
        active_during_open: Mutex<Vec<usize>>,
        open_timestamps: Mutex<Vec<tokio::time::Instant>>,
        open_plan: Mutex<VecDeque<Result<(), String>>>,
        peer_streams: Mutex<Vec<DuplexStream>>,
    }

    impl MockSerialProvider {
        fn new(plan: Vec<Result<(), String>>) -> Self {
            Self {
                active_handles: Arc::new(AtomicUsize::new(0)),
                open_calls: AtomicUsize::new(0),
                active_during_open: Mutex::new(Vec::new()),
                open_timestamps: Mutex::new(Vec::new()),
                open_plan: Mutex::new(VecDeque::from(plan)),
                peer_streams: Mutex::new(Vec::new()),
            }
        }
    }

    impl SerialPortProvider for MockSerialProvider {
        type Transport = SplitMockTransport;

        fn list_ports(&self) -> Result<Vec<DetectedPortInfo>, CoreError> {
            Ok(Vec::new())
        }

        fn open(
            &self,
            port_name: &str,
            _params: &SerialParams,
        ) -> Result<Self::Transport, CoreError> {
            self.open_calls.fetch_add(1, Ordering::SeqCst);
            let current_active = self.active_handles.load(Ordering::SeqCst);
            self.active_during_open.lock().unwrap().push(current_active);
            self.open_timestamps
                .lock()
                .unwrap()
                .push(tokio::time::Instant::now());

            let next = self.open_plan.lock().unwrap().pop_front().unwrap_or(Ok(()));
            if let Err(msg) = next {
                return Err(CoreError::SerialOpen {
                    port_name: port_name.to_string(),
                    message: msg,
                    source: None,
                });
            }

            let (local, peer) = tokio::io::duplex(1024);
            self.peer_streams.lock().unwrap().push(peer);
            self.active_handles.fetch_add(1, Ordering::SeqCst);
            Ok(SplitMockTransport {
                stream: local,
                guard: Arc::new(HandleDropGuard {
                    active_handles: Arc::clone(&self.active_handles),
                }),
            })
        }
    }

    #[test]
    fn recognizes_win32_and_std_disconnect_errors() {
        for &code in WIN32_DISCONNECT_CODES {
            let err = std::io::Error::from_raw_os_error(code);
            assert!(
                is_disconnect_io_error(&err),
                "expected OS error {code} to be treated as disconnect"
            );
        }
        assert!(is_disconnect_io_error(&std::io::Error::from(
            ErrorKind::BrokenPipe
        )));
        assert!(is_disconnect_io_error(&std::io::Error::from(
            ErrorKind::UnexpectedEof
        )));
        assert!(is_disconnect_io_error(&std::io::Error::from(
            ErrorKind::NotConnected
        )));
        assert!(!is_disconnect_io_error(&std::io::Error::from(
            ErrorKind::TimedOut
        )));
    }

    #[tokio::test]
    async fn disconnect_io_error_drops_active_handle_before_reopen() {
        let provider = Arc::new(MockSerialProvider::new(vec![Ok(()), Ok(())]));
        let hotplug = Arc::new(MockHotplugWatcher::new());
        let policy = ReconnectPolicy {
            arrival_settle_delay: Duration::from_millis(10),
            initial_backoff: Duration::from_millis(25),
            max_backoff: Duration::from_millis(100),
        };
        let supervisor = ReconnectSupervisor::new(
            Arc::clone(&provider),
            Arc::clone(&hotplug),
            "COM3",
            SerialParams::default(),
            true,
            policy,
        );
        let mut state_rx = supervisor.state_rx();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let active_handles = Arc::clone(&provider.active_handles);

        let attempt = Arc::new(AtomicUsize::new(0));
        let attempt_clone = Arc::clone(&attempt);
        let task = tokio::spawn(async move {
            supervisor
                .run(cancel_clone, move |transport, link_cancel| {
                    let attempt_num = attempt_clone.fetch_add(1, Ordering::SeqCst) + 1;
                    let active_check = Arc::clone(&active_handles);
                    async move {
                        let (mut reader, _writer) = transport.split();
                        assert_eq!(active_check.load(Ordering::SeqCst), 1);
                        if attempt_num == 1 {
                            return LinkTermination::IoError(std::io::Error::from_raw_os_error(31));
                        }
                        let mut buf = [0u8; 16];
                        tokio::select! {
                            _ = link_cancel.cancelled() => LinkTermination::Cancelled,
                            _ = reader.read(&mut buf) => LinkTermination::Eof,
                        }
                    }
                })
                .await;
        });

        // Wait until second open succeeds (Reconnected)
        tokio::time::timeout(Duration::from_secs(2), async {
            while provider.open_calls.load(Ordering::SeqCst) < 2 {
                let _ = state_rx.changed().await;
            }
            while *state_rx.borrow() != PortLinkState::Connected {
                let _ = state_rx.changed().await;
            }
        })
        .await
        .expect("should reconnect after disconnect I/O error");

        // Verify handle count was strictly 0 during every single open() call!
        let recorded = provider.active_during_open.lock().unwrap().clone();
        assert_eq!(recorded, vec![0, 0]);

        cancel.cancel();
        task.await.unwrap();
        assert_eq!(provider.active_handles.load(Ordering::SeqCst), 0);
        assert_eq!(*state_rx.borrow(), PortLinkState::Disconnected);
    }

    #[tokio::test]
    async fn device_removed_drops_handle_immediately_and_device_arrived_reconnects_fast() {
        let provider = Arc::new(MockSerialProvider::new(vec![Ok(()), Ok(())]));
        let hotplug = Arc::new(MockHotplugWatcher::new());
        let policy = ReconnectPolicy {
            arrival_settle_delay: Duration::from_millis(30),
            initial_backoff: Duration::from_secs(10), // Large backoff ensures hotplug triggers recovery
            max_backoff: Duration::from_secs(10),
        };
        let supervisor = ReconnectSupervisor::new(
            Arc::clone(&provider),
            Arc::clone(&hotplug),
            "COM5",
            SerialParams::default(),
            true,
            policy,
        );
        let mut state_rx = supervisor.state_rx();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();

        let task = tokio::spawn(async move {
            supervisor
                .run(cancel_clone, |transport, link_cancel| async move {
                    let (mut reader, _writer) = transport.split();
                    let mut buf = [0u8; 16];
                    tokio::select! {
                        _ = link_cancel.cancelled() => LinkTermination::Cancelled,
                        _ = reader.read(&mut buf) => LinkTermination::Eof,
                    }
                })
                .await;
        });

        // Wait for initial Connected
        tokio::time::timeout(Duration::from_secs(2), async {
            while *state_rx.borrow() != PortLinkState::Connected {
                state_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("should connect initially");
        assert_eq!(provider.active_handles.load(Ordering::SeqCst), 1);

        // Emit DeviceRemoved -> must drop handle immediately and enter Reconnecting
        hotplug.emit(HotplugEvent::DeviceRemoved {
            port_name: Some("com5".to_string()),
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while *state_rx.borrow() != PortLinkState::Reconnecting {
                state_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("should transition to Reconnecting");
        assert_eq!(provider.active_handles.load(Ordering::SeqCst), 0);

        // Emit DeviceArrived -> must reconnect in < 500ms despite 10s backoff!
        let arrival_started = tokio::time::Instant::now();
        hotplug.emit(HotplugEvent::DeviceArrived {
            port_name: Some("COM5".to_string()),
        });
        tokio::time::timeout(Duration::from_millis(500), async {
            while *state_rx.borrow() != PortLinkState::Connected {
                state_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("should reconnect within 500ms after DeviceArrived");

        assert!(arrival_started.elapsed() < Duration::from_millis(500));
        assert_eq!(
            provider.active_during_open.lock().unwrap().as_slice(),
            &[0, 0]
        );

        cancel.cancel();
        task.await.unwrap();
        assert_eq!(provider.active_handles.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn backoff_caps_at_max_backoff_and_cancels_cleanly() {
        let provider = Arc::new(MockSerialProvider::new(vec![
            Err("absent 1".to_string()),
            Err("absent 2".to_string()),
            Err("absent 3".to_string()),
            Err("absent 4".to_string()),
            Err("absent 5".to_string()),
        ]));
        let hotplug = Arc::new(MockHotplugWatcher::new());
        let policy = ReconnectPolicy {
            arrival_settle_delay: Duration::from_millis(150),
            initial_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_millis(2_000),
        };
        let supervisor = ReconnectSupervisor::new(
            Arc::clone(&provider),
            Arc::clone(&hotplug),
            "COM9",
            SerialParams::default(),
            true,
            policy,
        );
        let state_rx = supervisor.state_rx();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();

        let task = tokio::spawn(async move {
            supervisor
                .run(cancel_clone, |_transport, link_cancel| async move {
                    link_cancel.cancelled().await;
                    LinkTermination::Cancelled
                })
                .await;
        });

        // Advance virtual time step-by-step past 500ms + 1000ms + 2000ms + 2000ms
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 1);

        tokio::time::advance(Duration::from_millis(500)).await;
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 2);

        tokio::time::advance(Duration::from_millis(1_000)).await;
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 3);

        tokio::time::advance(Duration::from_millis(2_000)).await;
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 4);

        // Next backoff must be capped at 2_000ms (not 4_000ms)
        tokio::time::advance(Duration::from_millis(2_000)).await;
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 5);

        let timestamps = provider.open_timestamps.lock().unwrap().clone();
        assert_eq!(timestamps.len(), 5);
        assert_eq!(timestamps[1] - timestamps[0], Duration::from_millis(500));
        assert_eq!(timestamps[2] - timestamps[1], Duration::from_millis(1_000));
        assert_eq!(timestamps[3] - timestamps[2], Duration::from_millis(2_000));
        assert_eq!(timestamps[4] - timestamps[3], Duration::from_millis(2_000));

        cancel.cancel();
        task.await.unwrap();
        assert_eq!(*state_rx.borrow(), PortLinkState::Disconnected);
    }

    #[tokio::test]
    async fn auto_reconnect_false_transitions_to_open_failed_and_exits_without_retrying() {
        let provider = Arc::new(MockSerialProvider::new(vec![
            Err("port occupied".to_string()),
            Ok(()),
        ]));
        let hotplug = Arc::new(MockHotplugWatcher::new());
        let supervisor = ReconnectSupervisor::new(
            Arc::clone(&provider),
            Arc::clone(&hotplug),
            "COM4",
            SerialParams::default(),
            false,
            ReconnectPolicy::default(),
        );
        let state_rx = supervisor.state_rx();
        let cancel = CancellationToken::new();

        supervisor
            .run(cancel, |_transport, link_cancel| async move {
                link_cancel.cancelled().await;
                LinkTermination::Cancelled
            })
            .await;

        assert_eq!(*state_rx.borrow(), PortLinkState::OpenFailed);
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn hotplug_lagged_does_not_abort_or_spin_loop() {
        let provider = Arc::new(MockSerialProvider::new(vec![Ok(()), Ok(())]));
        let hotplug = Arc::new(MockHotplugWatcher::new());
        let policy = ReconnectPolicy {
            arrival_settle_delay: Duration::from_millis(20),
            initial_backoff: Duration::from_secs(10),
            max_backoff: Duration::from_secs(10),
        };
        let supervisor = ReconnectSupervisor::new(
            Arc::clone(&provider),
            Arc::clone(&hotplug),
            "COM7",
            SerialParams::default(),
            true,
            policy,
        );
        let mut state_rx = supervisor.state_rx();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();

        let task = tokio::spawn(async move {
            supervisor
                .run(cancel_clone, |transport, link_cancel| async move {
                    let (mut reader, _writer) = transport.split();
                    let mut buf = [0u8; 16];
                    tokio::select! {
                        _ = link_cancel.cancelled() => LinkTermination::Cancelled,
                        _ = reader.read(&mut buf) => LinkTermination::Eof,
                    }
                })
                .await;
        });

        tokio::time::timeout(Duration::from_secs(2), async {
            while *state_rx.borrow() != PortLinkState::Connected {
                state_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("should connect initially");

        // Overflow the 64-slot broadcast buffer with unrelated port events to force RecvError::Lagged
        for idx in 0..128 {
            hotplug.emit(HotplugEvent::DeviceArrived {
                port_name: Some(format!("COM{}", 100 + idx)),
            });
        }
        // Then send a matching DeviceRemoved for COM7; supervisor must recover from Lagged and process it
        hotplug.emit(HotplugEvent::DeviceRemoved {
            port_name: Some("COM7".to_string()),
        });

        tokio::time::timeout(Duration::from_secs(2), async {
            while *state_rx.borrow() != PortLinkState::Reconnecting {
                state_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("should handle Lagged and transition to Reconnecting");

        // Overflow again while in Reconnecting, then emit matching DeviceArrived
        for idx in 0..128 {
            hotplug.emit(HotplugEvent::DeviceRemoved {
                port_name: Some(format!("COM{}", 200 + idx)),
            });
        }
        hotplug.emit(HotplugEvent::DeviceArrived {
            port_name: Some("COM7".to_string()),
        });

        tokio::time::timeout(Duration::from_secs(2), async {
            while *state_rx.borrow() != PortLinkState::Connected {
                state_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("should handle Lagged in Reconnecting and reconnect cleanly");

        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 2);
        cancel.cancel();
        task.await.unwrap();
    }

    struct ClosableHotplugWatcher {
        tx: Mutex<Option<broadcast::Sender<HotplugEvent>>>,
    }

    impl ClosableHotplugWatcher {
        fn new() -> Self {
            let (tx, _rx) = broadcast::channel(16);
            Self {
                tx: Mutex::new(Some(tx)),
            }
        }

        fn close(&self) {
            let _ = self.tx.lock().unwrap().take();
        }
    }

    impl HotplugWatcher for ClosableHotplugWatcher {
        fn subscribe(&self) -> broadcast::Receiver<HotplugEvent> {
            self.tx
                .lock()
                .unwrap()
                .as_ref()
                .expect("subscribe before closing")
                .subscribe()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn hotplug_closed_falls_back_to_backoff_without_spinning() {
        let provider = Arc::new(MockSerialProvider::new(vec![
            Err("offline 1".to_string()),
            Err("offline 2".to_string()),
            Err("offline 3".to_string()),
        ]));
        let hotplug = Arc::new(ClosableHotplugWatcher::new());
        let policy = ReconnectPolicy {
            arrival_settle_delay: Duration::from_millis(100),
            initial_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_millis(2_000),
        };
        let supervisor = ReconnectSupervisor::new(
            Arc::clone(&provider),
            Arc::clone(&hotplug),
            "COM8",
            SerialParams::default(),
            true,
            policy,
        );
        let state_rx = supervisor.state_rx();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();

        let task = tokio::spawn(async move {
            supervisor
                .run(cancel_clone, |_transport, link_cancel| async move {
                    link_cancel.cancelled().await;
                    LinkTermination::Cancelled
                })
                .await;
        });

        // Initial open attempt runs and enters wait; now close the hotplug broadcast channel
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 1);
        hotplug.close();

        // Advance less than initial_backoff -> must NOT spin or retry early
        tokio::time::advance(Duration::from_millis(250)).await;
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 1);

        // Advance remaining 250ms (total 500ms) -> exactly 2nd open attempt
        tokio::time::advance(Duration::from_millis(250)).await;
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 2);

        // Advance 1000ms -> exactly 3rd open attempt
        tokio::time::advance(Duration::from_millis(1_000)).await;
        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 3);

        cancel.cancel();
        task.await.unwrap();
        assert_eq!(*state_rx.borrow(), PortLinkState::Disconnected);
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_during_arrival_settle_delay_exits_immediately_without_opening() {
        let provider = Arc::new(MockSerialProvider::new(vec![
            Err("detached".to_string()),
            Ok(()),
        ]));
        let hotplug = Arc::new(MockHotplugWatcher::new());
        let policy = ReconnectPolicy {
            arrival_settle_delay: Duration::from_millis(500),
            initial_backoff: Duration::from_secs(10),
            max_backoff: Duration::from_secs(10),
        };
        let supervisor = ReconnectSupervisor::new(
            Arc::clone(&provider),
            Arc::clone(&hotplug),
            "COM6",
            SerialParams::default(),
            true,
            policy,
        );
        let state_rx = supervisor.state_rx();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();

        let task = tokio::spawn(async move {
            supervisor
                .run(cancel_clone, |_transport, link_cancel| async move {
                    link_cancel.cancelled().await;
                    LinkTermination::Cancelled
                })
                .await;
        });

        tokio::task::yield_now().await;
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 1);

        // Trigger DeviceArrived so supervisor enters the 500ms arrival_settle_delay
        hotplug.emit(HotplugEvent::DeviceArrived {
            port_name: Some("COM6".to_string()),
        });
        tokio::time::advance(Duration::from_millis(50)).await;
        tokio::task::yield_now().await;

        // Cancel mid-settle-delay -> must exit immediately WITHOUT calling open() again
        let cancel_at = tokio::time::Instant::now();
        cancel.cancel();
        task.await.unwrap();

        assert_eq!(cancel_at.elapsed(), Duration::ZERO);
        assert_eq!(provider.open_calls.load(Ordering::SeqCst), 1);
        assert_eq!(*state_rx.borrow(), PortLinkState::Disconnected);
    }
}
