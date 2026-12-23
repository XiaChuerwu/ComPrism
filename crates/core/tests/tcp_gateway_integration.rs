use std::time::Duration;

use bytes::Bytes;
use comprism_core::tcp_gateway::telnet_iac::{DO, IAC, OPT_ECHO, OPT_SGA, SB, SE, WILL};
use comprism_core::tcp_gateway::{
    start_tcp_gateway, start_tcp_gateway_with_write_timeout, HumanInputChunk, TcpGatewayConfig,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

async fn read_exact_with_timeout(stream: &mut TcpStream, len: usize, timeout: Duration) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    tokio::time::timeout(timeout, stream.read_exact(&mut buf))
        .await
        .expect("timed out reading expected bytes")
        .expect("read_exact failed");
    buf
}

async fn wait_for_client_count(
    rx: &mut tokio::sync::watch::Receiver<usize>,
    expected: usize,
    timeout: Duration,
) {
    tokio::time::timeout(timeout, async {
        while *rx.borrow() != expected {
            rx.changed().await.expect("client_count watch closed");
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "timed out waiting for client_count == {expected}, current = {}",
            *rx.borrow()
        )
    });
}

#[tokio::test]
async fn dual_raw_tcp_and_telnet_clients_interleave_cleanly_and_receive_broadcast() {
    let (human_tx, mut human_rx) = mpsc::channel::<HumanInputChunk>(64);
    let (rx_tx, _rx_rx) = broadcast::channel::<Bytes>(64);
    let cancel = CancellationToken::new();

    let handle = start_tcp_gateway(
        TcpGatewayConfig {
            port: 0,
            max_clients: 16,
        },
        human_tx,
        rx_tx.clone(),
        cancel,
    )
    .await
    .expect("gateway should start");

    let addr = handle.local_addr();
    assert_eq!(addr.ip(), std::net::Ipv4Addr::LOCALHOST);
    let mut count_rx = handle.client_count_rx();

    // Connect Client A (Raw TCP) and Client B (Telnet)
    let mut raw_client = TcpStream::connect(addr).await.expect("raw connect");
    let mut telnet_client = TcpStream::connect(addr).await.expect("telnet connect");
    wait_for_client_count(&mut count_rx, 2, Duration::from_secs(2)).await;

    // Verify ZERO unsolicited IAC bytes sent on connect to Raw TCP client
    let mut probe = [0u8; 16];
    let probe_res =
        tokio::time::timeout(Duration::from_millis(60), raw_client.read(&mut probe)).await;
    assert!(
        probe_res.is_err(),
        "Raw TCP client must receive zero unsolicited bytes on connect"
    );

    // Client B sends Telnet negotiation (DO SGA + DO ECHO + subnegotiation)
    let telnet_handshake = [
        IAC, DO, OPT_SGA, // -> WILL SGA
        IAC, DO, OPT_ECHO, // -> WILL ECHO
        IAC, SB, 24, 0, b'v', b't', b'1', b'0', b'0', IAC, SE,
    ];
    telnet_client
        .write_all(&telnet_handshake)
        .await
        .expect("write handshake");

    let replies = read_exact_with_timeout(&mut telnet_client, 6, Duration::from_secs(2)).await;
    assert_eq!(replies, vec![IAC, WILL, OPT_SGA, IAC, WILL, OPT_ECHO]);

    // Interleave keystrokes: Raw client types "dmes", Telnet client sends "\t\r\0"
    raw_client.write_all(b"dmes").await.expect("raw write");
    let c1 = tokio::time::timeout(Duration::from_secs(2), human_rx.recv())
        .await
        .expect("recv c1 timeout")
        .expect("recv c1");
    assert_eq!(c1.data.as_ref(), b"dmes");

    telnet_client
        .write_all(b"\t\r\0")
        .await
        .expect("telnet write");
    let c2 = tokio::time::timeout(Duration::from_secs(2), human_rx.recv())
        .await
        .expect("recv c2 timeout")
        .expect("recv c2");
    // Telnet NVT \r\0 is normalized to \r and zero IAC bytes leak to serial!
    assert_eq!(c2.data.as_ref(), b"\t\r");
    assert_ne!(c1.client_id, c2.client_id);

    // Broadcast serial RX frame containing a literal 0xFF byte:
    // - Raw TCP client receives unmodified bytes [b'O', b'K', 0xFF, b'\n']
    // - Telnet client receives IAC-escaped bytes [b'O', b'K', 0xFF, 0xFF, b'\n']
    let serial_frame = Bytes::from_static(&[b'O', b'K', IAC, b'\n']);
    rx_tx.send(serial_frame).expect("broadcast send");

    let raw_got = read_exact_with_timeout(&mut raw_client, 4, Duration::from_secs(2)).await;
    assert_eq!(raw_got, vec![b'O', b'K', IAC, b'\n']);

    let telnet_got = read_exact_with_timeout(&mut telnet_client, 5, Duration::from_secs(2)).await;
    assert_eq!(telnet_got, vec![b'O', b'K', IAC, IAC, b'\n']);

    drop(raw_client);
    drop(telnet_client);
    wait_for_client_count(&mut count_rx, 0, Duration::from_secs(2)).await;

    handle.shutdown().await;
}

#[tokio::test]
async fn slow_or_stalled_client_triggers_lagged_without_blocking_healthy_client() {
    let (human_tx, _human_rx) = mpsc::channel::<HumanInputChunk>(32);
    // Deliberately tiny broadcast capacity (4) so a non-reading peer lags quickly.
    let (rx_tx, _rx_rx) = broadcast::channel::<Bytes>(4);
    let cancel = CancellationToken::new();

    let handle = start_tcp_gateway_with_write_timeout(
        TcpGatewayConfig {
            port: 0,
            max_clients: 8,
        },
        Duration::from_millis(250),
        human_tx,
        rx_tx.clone(),
        cancel,
    )
    .await
    .expect("gateway should start");

    let addr = handle.local_addr();
    let mut count_rx = handle.client_count_rx();

    let mut healthy = TcpStream::connect(addr).await.expect("healthy connect");
    let _stalled = TcpStream::connect(addr).await.expect("stalled connect");
    wait_for_client_count(&mut count_rx, 2, Duration::from_secs(2)).await;

    // Blast enough large frames to saturate _stalled's OS TCP receive buffer and
    // trigger both RecvError::Lagged and write timeout isolation on _stalled,
    // while `healthy` continuously drains every frame.
    let frame_payload = Bytes::from(vec![b'X'; 32 * 1024]);
    let frames_to_send = 64usize;

    let reader_task = tokio::spawn(async move {
        let mut received = 0usize;
        let mut buf = [0u8; 8192];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while received < frames_to_send * 32 * 1024 && tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(200), healthy.read(&mut buf)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => received += n,
                Ok(Err(_)) => break,
                Err(_) => break,
            }
        }
        (healthy, received)
    });

    for _ in 0..frames_to_send {
        let _ = rx_tx.send(frame_payload.clone());
        tokio::task::yield_now().await;
    }

    // Send a final sentinel frame and verify `healthy` still works smoothly
    let sentinel = Bytes::from_static(b"END_SENTINEL");
    let _ = rx_tx.send(sentinel);

    let (mut healthy, bytes_read) = reader_task.await.expect("reader task");
    assert!(
        bytes_read > 0,
        "healthy client must receive data unimpeded by stalled peer"
    );

    // Confirm healthy client remains connected and responsive to new frames
    let _ = rx_tx.send(Bytes::from_static(b"PING"));
    let mut ping_buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let got_ping = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let n = healthy.read(&mut tmp).await.expect("healthy read");
            assert!(n > 0, "healthy client should stay connected");
            ping_buf.extend_from_slice(&tmp[..n]);
            if ping_buf.windows(4).any(|w| w == b"PING") {
                return true;
            }
        }
    })
    .await
    .expect("healthy client should still receive PING after slow peer lagged");
    assert!(got_ping);

    // Keep flooding briefly if needed so the permanently stalled peer's OS send
    // buffer definitely blocks and trips the 250ms write timeout, dropping its
    // task and decrementing client_count back to 1 (healthy client only).
    let flood = Bytes::from(vec![b'Y'; 64 * 1024]);
    let disconnect_check = tokio::time::timeout(Duration::from_secs(3), async {
        while *count_rx.borrow() > 1 {
            let _ = rx_tx.send(flood.clone());
            // Drain healthy so healthy never stalls
            while let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_millis(5), healthy.read(&mut tmp)).await
            {
                if n == 0 {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        disconnect_check.is_ok(),
        "stalled client should disconnect cleanly on write timeout; count = {}",
        *count_rx.borrow()
    );
    assert_eq!(handle.client_count(), 1);

    handle.shutdown().await;
}

#[tokio::test]
async fn enforces_max_clients_and_decrements_count_on_disconnect() {
    let (human_tx, _human_rx) = mpsc::channel::<HumanInputChunk>(16);
    let (rx_tx, _rx_rx) = broadcast::channel::<Bytes>(16);
    let cancel = CancellationToken::new();

    let handle = start_tcp_gateway(
        TcpGatewayConfig {
            port: 0,
            max_clients: 2,
        },
        human_tx,
        rx_tx,
        cancel,
    )
    .await
    .expect("gateway should start");

    let addr = handle.local_addr();
    let mut count_rx = handle.client_count_rx();

    let c1 = TcpStream::connect(addr).await.expect("c1 connect");
    let c2 = TcpStream::connect(addr).await.expect("c2 connect");
    wait_for_client_count(&mut count_rx, 2, Duration::from_secs(2)).await;
    assert_eq!(handle.client_count(), 2);

    // 3rd client exceeds max_clients=2 -> gateway drops it immediately (EOF)
    let mut c3 = TcpStream::connect(addr).await.expect("c3 connect");
    let mut buf = [0u8; 8];
    let c3_res = tokio::time::timeout(Duration::from_secs(2), c3.read(&mut buf))
        .await
        .expect("c3 should be closed promptly");
    match c3_res {
        Ok(0) => {}  // clean EOF
        Err(_) => {} // reset by peer on Windows is also expected on immediate drop
        Ok(n) => panic!("rejected client unexpectedly received {n} bytes"),
    }
    assert_eq!(handle.client_count(), 2);

    // Disconnect c1 -> count drops to 1, allowing a new client to connect
    drop(c1);
    wait_for_client_count(&mut count_rx, 1, Duration::from_secs(2)).await;

    let c4 = TcpStream::connect(addr).await.expect("c4 connect");
    wait_for_client_count(&mut count_rx, 2, Duration::from_secs(2)).await;

    drop(c2);
    drop(c4);
    wait_for_client_count(&mut count_rx, 0, Duration::from_secs(2)).await;
    assert_eq!(handle.client_count(), 0);

    handle.shutdown().await;
}

#[tokio::test]
async fn graceful_shutdown_releases_bound_tcp_port_cleanly_without_cancelling_parent_token() {
    let (human_tx, _human_rx) = mpsc::channel::<HumanInputChunk>(16);
    let (rx_tx, _rx_rx) = broadcast::channel::<Bytes>(16);
    let parent_cancel = CancellationToken::new();

    let handle = start_tcp_gateway(
        TcpGatewayConfig {
            port: 0,
            max_clients: 4,
        },
        human_tx,
        rx_tx,
        parent_cancel.clone(),
    )
    .await
    .expect("gateway should start");

    let bound_addr = handle.local_addr();
    let mut client = TcpStream::connect(bound_addr).await.expect("connect");
    let mut count_rx = handle.client_count_rx();
    wait_for_client_count(&mut count_rx, 1, Duration::from_secs(2)).await;

    // Shutdown must stop listener & active client sessions and release the port
    // WITHOUT cancelling the caller's parent CancellationToken.
    handle.shutdown().await;
    assert!(
        !parent_cancel.is_cancelled(),
        "gateway shutdown must not cancel caller's parent CancellationToken"
    );

    // Connected client must see EOF / disconnect promptly.
    let mut buf = [0u8; 8];
    let read_res = tokio::time::timeout(Duration::from_secs(2), client.read(&mut buf))
        .await
        .expect("client should observe disconnect after shutdown");
    assert!(matches!(read_res, Ok(0) | Err(_)));
    drop(client);

    // Rebinding the exact same port must succeed immediately.
    let rebound = TcpListener::bind(bound_addr)
        .await
        .expect("port should be cleanly released after gateway shutdown");
    assert_eq!(rebound.local_addr().unwrap(), bound_addr);
}

#[tokio::test]
async fn cancelling_parent_token_cascades_shutdown_to_gateway() {
    let (human_tx, _human_rx) = mpsc::channel::<HumanInputChunk>(16);
    let (rx_tx, _rx_rx) = broadcast::channel::<Bytes>(16);
    let parent_cancel = CancellationToken::new();

    let handle = start_tcp_gateway(
        TcpGatewayConfig {
            port: 0,
            max_clients: 4,
        },
        human_tx,
        rx_tx,
        parent_cancel.clone(),
    )
    .await
    .expect("gateway should start");

    let bound_addr = handle.local_addr();
    let mut client = TcpStream::connect(bound_addr).await.expect("connect");
    let mut count_rx = handle.client_count_rx();
    wait_for_client_count(&mut count_rx, 1, Duration::from_secs(2)).await;

    // Cancelling the parent token must cascade to the gateway child token.
    parent_cancel.cancel();
    assert!(handle.cancel_token().is_cancelled());

    let mut buf = [0u8; 8];
    let read_res = tokio::time::timeout(Duration::from_secs(2), client.read(&mut buf))
        .await
        .expect("client should disconnect when parent token is cancelled");
    assert!(matches!(read_res, Ok(0) | Err(_)));
    wait_for_client_count(&mut count_rx, 0, Duration::from_secs(2)).await;

    handle.shutdown().await;

    let rebound = TcpListener::bind(bound_addr)
        .await
        .expect("port should be released after parent cancellation");
    assert_eq!(rebound.local_addr().unwrap(), bound_addr);
}
