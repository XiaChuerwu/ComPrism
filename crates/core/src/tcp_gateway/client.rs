use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::tcp_gateway::telnet_iac::TelnetIacFilter;

/// Bounded per-read stack buffer size for incoming TCP client bytes.
const CLIENT_READ_BUF_BYTES: usize = 4096;

/// Human input payload forwarded from an individual TCP/Telnet client to the
/// serial write path (with Telnet IAC sequences already stripped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanInputChunk {
    /// Monotonically assigned client connection identifier.
    pub client_id: u64,
    /// Clean payload bytes ready for serial TX.
    pub data: Bytes,
}

/// Runs the full-duplex loop for a single connected TCP/Telnet client.
///
/// Guarantees:
/// - `TCP_NODELAY` enabled for zero-latency keystroke/Tab echo.
/// - Zero unsolicited Telnet IAC bytes emitted on connect.
/// - On `broadcast::error::RecvError::Lagged(n)`, logs a warning and continues
///   consuming the newest frames without ever backpressuring serial RX or peers.
/// - Bounded `write_timeout` prevents a permanently stalled peer from leaking
///   resources or hanging shutdown.
pub(crate) async fn run_client_session(
    client_id: u64,
    peer_addr: SocketAddr,
    stream: TcpStream,
    human_input_tx: mpsc::Sender<HumanInputChunk>,
    mut rx_broadcast_rx: broadcast::Receiver<Bytes>,
    write_timeout: Duration,
    cancel_token: CancellationToken,
) {
    if let Err(err) = stream.set_nodelay(true) {
        debug!(client_id, %peer_addr, error = %err, "failed to set TCP_NODELAY on client socket");
    }

    let (mut reader, mut writer) = stream.into_split();
    let mut read_buf = [0u8; CLIENT_READ_BUF_BYTES];
    let mut iac_filter = TelnetIacFilter::new();

    debug!(client_id, %peer_addr, "TCP gateway client connected");

    loop {
        if cancel_token.is_cancelled() {
            break;
        }

        tokio::select! {
            _ = cancel_token.cancelled() => {
                break;
            }
            read_res = reader.read(&mut read_buf) => {
                match read_res {
                    Ok(0) => {
                        debug!(client_id, %peer_addr, "TCP client closed connection");
                        break;
                    }
                    Ok(n) => {
                        let filtered = iac_filter.process_client_to_serial(&read_buf[..n]);

                        if !filtered.telnet_replies.is_empty() {
                            if let Err(reason) = write_all_cancellable(
                                &mut writer,
                                &filtered.telnet_replies,
                                write_timeout,
                                &cancel_token,
                            )
                            .await
                            {
                                warn!(client_id, %peer_addr, reason, "failed writing Telnet IAC reply; disconnecting client");
                                break;
                            }
                        }

                        if !filtered.data.is_empty() {
                            let chunk = HumanInputChunk {
                                client_id,
                                data: Bytes::from(filtered.data),
                            };
                            let send_ok = tokio::select! {
                                _ = cancel_token.cancelled() => false,
                                res = human_input_tx.send(chunk) => res.is_ok(),
                            };
                            if !send_ok {
                                debug!(client_id, %peer_addr, "human input channel closed or cancelled; disconnecting client");
                                break;
                            }
                        }
                    }
                    Err(err) => {
                        debug!(client_id, %peer_addr, error = %err, "TCP client read error; disconnecting");
                        break;
                    }
                }
            }
            rx_res = rx_broadcast_rx.recv() => {
                match rx_res {
                    Ok(frame) => {
                        if frame.is_empty() {
                            continue;
                        }
                        let encoded = iac_filter.encode_serial_to_client(&frame);
                        if let Err(reason) = write_all_cancellable(
                            &mut writer,
                            &encoded,
                            write_timeout,
                            &cancel_token,
                        )
                        .await
                        {
                            warn!(client_id, %peer_addr, reason, "slow or failed TCP client write; disconnecting");
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(
                            client_id,
                            %peer_addr,
                            skipped,
                            "TCP client lagged behind serial RX broadcast; dropping stale frames and continuing"
                        );
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        debug!(client_id, %peer_addr, "serial RX broadcast closed; disconnecting client");
                        break;
                    }
                }
            }
        }
    }

    let _ = writer.shutdown().await;
    debug!(client_id, %peer_addr, "TCP gateway client disconnected");
}

async fn write_all_cancellable(
    writer: &mut OwnedWriteHalf,
    data: &[u8],
    timeout: Duration,
    cancel_token: &CancellationToken,
) -> Result<(), &'static str> {
    tokio::select! {
        _ = cancel_token.cancelled() => Err("cancelled"),
        res = tokio::time::timeout(timeout, writer.write_all(data)) => {
            match res {
                Ok(Ok(())) => Ok(()),
                Ok(Err(_)) => Err("write I/O error"),
                Err(_) => Err("write timeout"),
            }
        }
    }
}
