//! M1 real-hardware bridge example for ComPrism (`crates/core`).
//!
//! Usage:
//!   cargo run -p comprism-core --example m1_bridge
//!   cargo run -p comprism-core --example m1_bridge -- --list
//!   cargo run -p comprism-core --example m1_bridge -- COM3 4001 [baud]

use std::env;
use std::process::ExitCode;
use std::sync::Arc;

use comprism_core::config::{BoardConfig, BufferPolicy, CoordinatorPolicy};
use comprism_core::serial::{enumerate_com_ports, Win32HotplugWatcher, Win32SerialProvider};
use comprism_core::session::BoardSession;
use tokio_util::sync::CancellationToken;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.is_empty() || args[0] == "--list" || args[0] == "-l" {
        return print_ports();
    }

    if args[0] == "--help" || args[0] == "-h" {
        print_usage();
        return ExitCode::SUCCESS;
    }

    if args.len() < 2 {
        eprintln!("Error: expected <COMx> <tcp_port> [baud_rate]\n");
        print_usage();
        return ExitCode::from(2);
    }

    let port_name = args[0].clone();
    let tcp_port: u16 = match args[1].parse() {
        Ok(port) if port > 0 => port,
        _ => {
            eprintln!("Error: invalid tcp_port '{}'", args[1]);
            return ExitCode::from(2);
        }
    };

    let baud_rate: u32 = if let Some(raw_baud) = args.get(2) {
        match raw_baud.parse() {
            Ok(b) if b > 0 => b,
            _ => {
                eprintln!("Error: invalid baud_rate '{raw_baud}'");
                return ExitCode::from(2);
            }
        }
    } else {
        115_200
    };

    let provider = Arc::new(Win32SerialProvider::new());
    let hotplug = match Win32HotplugWatcher::start() {
        Ok(watcher) => Arc::new(watcher),
        Err(err) => {
            eprintln!("Failed to start Win32 hotplug watcher: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut config = BoardConfig::new(format!("M1-{port_name}"), port_name.clone(), tcp_port);
    config.serial.baud_rate = baud_rate;

    let cancel = CancellationToken::new();
    let session = match BoardSession::start(
        config,
        CoordinatorPolicy::default(),
        BufferPolicy::default(),
        provider,
        hotplug,
        &cancel,
    )
    .await
    {
        Ok(session) => session,
        Err(err) => {
            eprintln!("Failed to start board session: {err}");
            return ExitCode::FAILURE;
        }
    };

    println!(
        "ComPrism M1 bridge active: {} ({} 8N1) <-> tcp://{} (Raw TCP / Telnet)",
        port_name,
        baud_rate,
        session.local_tcp_addr()
    );
    println!("Press Ctrl+C to stop...\n");

    let mut status_rx = session.subscribe_status();
    let initial = status_rx.borrow().clone();
    println!(
        "[status] link={:?} | coordinator={} | clients={}",
        initial.link_state,
        initial.coordinator_state.state_name(),
        initial.human_clients
    );

    let mut last_link = initial.link_state;
    let mut last_coord = initial.coordinator_state;
    let mut last_clients = initial.human_clients;

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                println!("\nCtrl+C received, shutting down bridge...");
                break;
            }
            changed = status_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                let current = status_rx.borrow_and_update().clone();
                if current.link_state != last_link
                    || current.coordinator_state != last_coord
                    || current.human_clients != last_clients
                {
                    println!(
                        "[status] link={:?} | coordinator={} ({:?}) | clients={}",
                        current.link_state,
                        current.coordinator_state.state_name(),
                        current.coordinator_state,
                        current.human_clients
                    );
                    last_link = current.link_state;
                    last_coord = current.coordinator_state;
                    last_clients = current.human_clients;
                }
            }
        }
    }

    session.stop().await;
    println!("Bridge stopped cleanly.");
    ExitCode::SUCCESS
}

fn print_ports() -> ExitCode {
    match enumerate_com_ports() {
        Ok(ports) if ports.is_empty() => {
            println!("No COM ports detected.");
            ExitCode::SUCCESS
        }
        Ok(ports) => {
            println!("Detected COM ports:");
            for port in ports {
                let vid_pid = match (port.vid, port.pid) {
                    (Some(v), Some(p)) => format!("{v:04X}:{p:04X}"),
                    _ => "N/A".to_string(),
                };
                println!(
                    "  {} · {} · VID:PID={}",
                    port.port_name, port.friendly_name, vid_pid
                );
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("Failed to enumerate COM ports: {err}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!("ComPrism M1 Bridge Example");
    println!("  m1_bridge --list");
    println!("  m1_bridge <COMx> <tcp_port> [baud_rate]");
}
