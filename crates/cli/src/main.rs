mod client;
mod mcp_stdio;

use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

use client::{BoardStatusDto, ComPrismClient, ExecRequestDto, SendKeyRequestDto, DEFAULT_ADDR};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const EXIT_OK: u8 = 0;
const EXIT_ERROR: u8 = 1;
const EXIT_HUMAN_ACTIVE: u8 = 2;
const EXIT_TIMEOUT: u8 = 3;

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    McpStdio,
    List,
    Exec {
        target: String,
        cmd: String,
        mode: String,
        timeout_ms: Option<u64>,
        idle_ms: Option<u64>,
        wait: bool,
    },
    Read {
        target: String,
        lines: usize,
        since_seq: u64,
        events_only: bool,
    },
    Key {
        target: String,
        key: String,
        text: Option<String>,
        wait: bool,
    },
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedArgs {
    addr: String,
    json: bool,
    command: Command,
}

fn format_usage() -> String {
    format!(
        "cprism {VERSION}\n\
         ComPrism lightweight serial bridge CLI\n\n\
         USAGE:\n\
           cprism [--addr <url>] [--json] <command> [options]\n\
           cprism [--addr <url>] --mcp-stdio\n\n\
         GLOBAL OPTIONS:\n\
           --addr <url>          ComPrism API base URL (env: COMPRISM_ADDR, default: {DEFAULT_ADDR})\n\
           --json                Output raw JSON responses\n\
           -V, --version         Print version information\n\
           -h, --help            Print this help message\n\n\
         COMMANDS:\n\
           list                                     List configured boards and runtime status\n\
           exec <target> <cmd> [options]            Execute a command on a shared serial board\n\
                --mode shell_marker|raw_line        Capture mode (default: shell_marker)\n\
                --timeout <ms>                      Hard execution timeout in milliseconds\n\
                --idle <ms>                         Silence window for raw_line mode\n\
                --wait                              Wait if human is active instead of rejecting\n\
           read <target> [options]                  Read recent serial output logs (always non-blocking)\n\
                -n, --lines <N>                     Maximum lines to return (default: 50)\n\
                --since <seq>                       Return entries with seq > <seq>\n\
                --events                            Only show command/human/state events\n\
           key <target> <key> [text] [--wait]       Send control key (ctrl-c|ctrl_c|enter|esc|raw)\n\
           --mcp-stdio                              Bridge stdio JSON-RPC to <addr>/mcp\n\n\
         EXIT CODES:\n\
           0  Success (status == ok)\n\
           1  Usage / transport / service / execution error\n\
           2  Paused or interrupted by human activity\n\
           3  Command timed out"
    )
}

fn default_addr_from_env() -> String {
    env::var("COMPRISM_ADDR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_ADDR.to_string())
}

fn parse_args<I, S>(args: I, default_addr: String) -> Result<ParsedArgs, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw: Vec<String> = args
        .into_iter()
        .skip(1)
        .map(|s| s.as_ref().to_string())
        .collect();

    if raw.is_empty() {
        return Ok(ParsedArgs {
            addr: default_addr,
            json: false,
            command: Command::Help,
        });
    }

    let mut addr = default_addr;
    let mut json = false;
    let mut mcp_stdio = false;
    let mut remaining: Vec<String> = Vec::with_capacity(raw.len());

    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "--" => {
                // Stop global flag scanning at `--` so remote command/text flags
                // (e.g. `--help`, `--json`, `-V`) pass through verbatim.
                remaining.extend(raw[i..].iter().cloned());
                break;
            }
            "--addr" => {
                i += 1;
                let Some(val) = raw.get(i) else {
                    return Err("missing value for --addr".to_string());
                };
                addr = val.clone();
            }
            arg if arg.starts_with("--addr=") => {
                addr = arg.trim_start_matches("--addr=").to_string();
            }
            "--json" => {
                json = true;
            }
            "--mcp-stdio" => {
                mcp_stdio = true;
            }
            "-h" | "--help" => {
                return Ok(ParsedArgs {
                    addr,
                    json,
                    command: Command::Help,
                });
            }
            "-V" | "--version" => {
                return Ok(ParsedArgs {
                    addr,
                    json,
                    command: Command::Version,
                });
            }
            other => remaining.push(other.to_string()),
        }
        i += 1;
    }

    if mcp_stdio {
        if !remaining.is_empty() {
            return Err(format!(
                "unexpected arguments with --mcp-stdio: {}",
                remaining.join(" ")
            ));
        }
        return Ok(ParsedArgs {
            addr,
            json,
            command: Command::McpStdio,
        });
    }

    let Some(subcmd) = remaining.first().map(String::as_str) else {
        return Ok(ParsedArgs {
            addr,
            json,
            command: Command::Help,
        });
    };

    let sub_args = &remaining[1..];
    let command = match subcmd {
        "help" => Command::Help,
        "list" => {
            if !sub_args.is_empty() {
                return Err(format!(
                    "unexpected arguments for 'list': {}",
                    sub_args.join(" ")
                ));
            }
            Command::List
        }
        "exec" => parse_exec_args(sub_args)?,
        "read" => parse_read_args(sub_args)?,
        "key" => parse_key_args(sub_args)?,
        other => return Err(format!("unknown command '{other}'")),
    };

    Ok(ParsedArgs {
        addr,
        json,
        command,
    })
}

fn parse_exec_args(args: &[String]) -> Result<Command, String> {
    let mut mode = "shell_marker".to_string();
    let mut timeout_ms: Option<u64> = None;
    let mut idle_ms: Option<u64> = None;
    let mut wait = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--mode" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err("missing value for --mode".to_string());
                };
                validate_mode(val)?;
                mode = val.clone();
            }
            arg if arg.starts_with("--mode=") => {
                let val = arg.trim_start_matches("--mode=");
                validate_mode(val)?;
                mode = val.to_string();
            }
            "--timeout" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err("missing value for --timeout".to_string());
                };
                timeout_ms = Some(parse_positive_u64(val, "--timeout")?);
            }
            arg if arg.starts_with("--timeout=") => {
                let val = arg.trim_start_matches("--timeout=");
                timeout_ms = Some(parse_positive_u64(val, "--timeout")?);
            }
            "--idle" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err("missing value for --idle".to_string());
                };
                idle_ms = Some(parse_positive_u64(val, "--idle")?);
            }
            arg if arg.starts_with("--idle=") => {
                let val = arg.trim_start_matches("--idle=");
                idle_ms = Some(parse_positive_u64(val, "--idle")?);
            }
            "--wait" => {
                wait = true;
            }
            "--" => {
                positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            flag if flag.starts_with('-') && positional.len() < 2 => {
                return Err(format!("unknown flag for 'exec': {flag}"));
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    if positional.len() < 2 {
        return Err("usage: cprism exec <target> <cmd> [--mode shell_marker|raw_line] [--timeout <ms>] [--idle <ms>] [--wait]".to_string());
    }

    let target = positional[0].clone();
    let cmd = positional[1..].join(" ");
    Ok(Command::Exec {
        target,
        cmd,
        mode,
        timeout_ms,
        idle_ms,
        wait,
    })
}

fn parse_read_args(args: &[String]) -> Result<Command, String> {
    let mut lines: usize = 50;
    let mut since_seq: u64 = 0;
    let mut events_only = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-n" | "--lines" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err("missing value for --lines".to_string());
                };
                lines = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --lines value '{val}'"))?;
            }
            arg if arg.starts_with("--lines=") => {
                let val = arg.trim_start_matches("--lines=");
                lines = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --lines value '{val}'"))?;
            }
            "--since" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err("missing value for --since".to_string());
                };
                since_seq = val
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --since value '{val}'"))?;
            }
            arg if arg.starts_with("--since=") => {
                let val = arg.trim_start_matches("--since=");
                since_seq = val
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --since value '{val}'"))?;
            }
            "--events" => {
                events_only = true;
            }
            "--" => {
                positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown flag for 'read': {flag}"));
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    if positional.len() != 1 {
        return Err(
            "usage: cprism read <target> [-n|--lines <N>] [--since <seq>] [--events]".to_string(),
        );
    }

    Ok(Command::Read {
        target: positional[0].clone(),
        lines,
        since_seq,
        events_only,
    })
}

fn parse_key_args(args: &[String]) -> Result<Command, String> {
    let mut wait = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--wait" => {
                wait = true;
            }
            "--" => {
                positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            flag if flag.starts_with('-') && positional.len() < 2 => {
                return Err(format!("unknown flag for 'key': {flag}"));
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    if positional.len() < 2 {
        return Err(
            "usage: cprism key <target> <ctrl-c|ctrl_c|enter|esc|raw> [text] [--wait]".to_string(),
        );
    }

    let target = positional[0].clone();
    let normalized_key = match positional[1].to_ascii_lowercase().as_str() {
        "ctrl-c" | "ctrl_c" => "ctrl_c".to_string(),
        "enter" => "enter".to_string(),
        "esc" => "esc".to_string(),
        "raw" => "raw".to_string(),
        other => {
            return Err(format!(
                "invalid key '{other}' (expected ctrl-c, ctrl_c, enter, esc, or raw)"
            ));
        }
    };

    let text = if positional.len() > 2 {
        Some(positional[2..].join(" "))
    } else {
        None
    };

    if normalized_key == "raw" && text.as_deref().is_none_or(str::is_empty) {
        return Err("key 'raw' requires a non-empty [text] argument".to_string());
    }

    Ok(Command::Key {
        target,
        key: normalized_key,
        text,
        wait,
    })
}

fn validate_mode(mode: &str) -> Result<(), String> {
    match mode {
        "shell_marker" | "raw_line" => Ok(()),
        other => Err(format!(
            "invalid --mode '{other}' (expected 'shell_marker' or 'raw_line')"
        )),
    }
}

fn parse_positive_u64(raw: &str, flag: &str) -> Result<u64, String> {
    let val = raw
        .parse::<u64>()
        .map_err(|_| format!("invalid {flag} value '{raw}'"))?;
    if val == 0 {
        return Err(format!("{flag} must be > 0"));
    }
    Ok(val)
}

fn status_to_exit_code(status: &str) -> u8 {
    match status {
        "ok" => EXIT_OK,
        "paused_by_human" | "interrupted_by_human" => EXIT_HUMAN_ACTIVE,
        "timeout" => EXIT_TIMEOUT,
        _ => EXIT_ERROR,
    }
}

fn format_board_table(boards: &[BoardStatusDto]) -> String {
    if boards.is_empty() {
        return "No configured boards.".to_string();
    }

    let mut lines = Vec::with_capacity(boards.len() + 1);
    lines.push(format!(
        "{:<8} {:<20} {:<13} {:<6} {:<7} {}",
        "PORT", "ALIAS", "LINK", "TCP", "CLIENTS", "STATE"
    ));

    for b in boards {
        let state_col = if b.human_active {
            match &b.last_human_cmd {
                Some(cmd) => format!("{} ({cmd})", b.coordinator_state),
                None => b.coordinator_state.clone(),
            }
        } else if !b.enabled {
            "stopped".to_string()
        } else {
            b.coordinator_state.clone()
        };

        lines.push(format!(
            "{:<8} {:<20} {:<13} {:<6} {:<7} {}",
            b.port, b.alias, b.link_state, b.tcp_port, b.human_clients, state_col
        ));
    }

    lines.join("\n")
}

fn run() -> u8 {
    let parsed = match parse_args(env::args(), default_addr_from_env()) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("error: {msg}");
            return EXIT_ERROR;
        }
    };

    match parsed.command {
        Command::Help => {
            println!("{}", format_usage());
            EXIT_OK
        }
        Command::Version => {
            println!("cprism {VERSION}");
            EXIT_OK
        }
        Command::McpStdio => {
            let client = ComPrismClient::new(parsed.addr);
            mcp_stdio::run_mcp_stdio(&client)
        }
        Command::List => {
            let client = ComPrismClient::new(parsed.addr);
            match client.list_ports() {
                Ok((boards, raw_json)) => {
                    if parsed.json {
                        println!("{raw_json}");
                    } else {
                        println!("{}", format_board_table(&boards));
                    }
                    EXIT_OK
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    EXIT_ERROR
                }
            }
        }
        Command::Exec {
            target,
            cmd,
            mode,
            timeout_ms,
            idle_ms,
            wait,
        } => {
            let client = ComPrismClient::new(parsed.addr);
            let req = ExecRequestDto {
                cmd,
                mode,
                timeout_ms,
                idle_ms,
                if_human_active: if wait { "wait" } else { "reject" }.to_string(),
            };

            match client.exec_command(&target, &req) {
                Ok((resp, raw_json)) => {
                    if parsed.json {
                        println!("{raw_json}");
                    } else {
                        if !resp.output.is_empty() {
                            let mut out = io::stdout().lock();
                            let _ = out.write_all(resp.output.as_bytes());
                            if !resp.output.ends_with('\n') {
                                let _ = out.write_all(b"\n");
                            }
                            let _ = out.flush();
                        }

                        if resp.status != "ok" {
                            let mut detail = format!("status={}", resp.status);
                            if let Some(hs) = &resp.human_state {
                                detail.push_str(&format!(" human_state={hs}"));
                            }
                            if let Some(reason) = &resp.reason {
                                detail.push_str(&format!(": {reason}"));
                            }
                            eprintln!("{detail}");
                        }
                    }
                    status_to_exit_code(&resp.status)
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    EXIT_ERROR
                }
            }
        }
        Command::Read {
            target,
            lines,
            since_seq,
            events_only,
        } => {
            let client = ComPrismClient::new(parsed.addr);
            match client.read_logs(&target, lines, since_seq, events_only) {
                Ok((logs, raw_json)) => {
                    if parsed.json {
                        println!("{raw_json}");
                    } else {
                        for entry in &logs.entries {
                            println!("{}", entry.text);
                        }
                    }
                    EXIT_OK
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    EXIT_ERROR
                }
            }
        }
        Command::Key {
            target,
            key,
            text,
            wait,
        } => {
            let client = ComPrismClient::new(parsed.addr);
            let req = SendKeyRequestDto {
                key,
                text,
                if_human_active: if wait { "wait" } else { "reject" }.to_string(),
            };

            match client.send_key(&target, &req) {
                Ok((resp, raw_json)) => {
                    if parsed.json {
                        println!("{raw_json}");
                    } else if resp.status != "ok" {
                        let mut detail = format!("status={}", resp.status);
                        if let Some(hs) = &resp.human_state {
                            detail.push_str(&format!(" human_state={hs}"));
                        }
                        if let Some(reason) = &resp.reason {
                            detail.push_str(&format!(": {reason}"));
                        }
                        eprintln!("{detail}");
                    }
                    status_to_exit_code(&resp.status)
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    EXIT_ERROR
                }
            }
        }
    }
}

fn main() -> ExitCode {
    ExitCode::from(run())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_global_flags_and_subcommands() {
        let parsed = parse_args(
            [
                "cprism",
                "--addr",
                "http://127.0.0.1:4555",
                "exec",
                "RV1106-主板",
                "dmesg | tail -n 5",
                "--mode",
                "raw_line",
                "--timeout",
                "5000",
                "--idle",
                "400",
                "--wait",
                "--json",
            ],
            DEFAULT_ADDR.to_string(),
        )
        .expect("parse exec");

        assert_eq!(parsed.addr, "http://127.0.0.1:4555");
        assert!(parsed.json);
        assert_eq!(
            parsed.command,
            Command::Exec {
                target: "RV1106-主板".to_string(),
                cmd: "dmesg | tail -n 5".to_string(),
                mode: "raw_line".to_string(),
                timeout_ms: Some(5000),
                idle_ms: Some(400),
                wait: true,
            }
        );

        let read_cmd = parse_args(
            [
                "cprism", "read", "COM3", "-n", "80", "--since", "12", "--events",
            ],
            DEFAULT_ADDR.to_string(),
        )
        .expect("parse read");
        assert_eq!(
            read_cmd.command,
            Command::Read {
                target: "COM3".to_string(),
                lines: 80,
                since_seq: 12,
                events_only: true,
            }
        );

        let key_cmd = parse_args(
            ["cprism", "key", "COM3", "ctrl-c", "--wait"],
            DEFAULT_ADDR.to_string(),
        )
        .expect("parse key");
        assert_eq!(
            key_cmd.command,
            Command::Key {
                target: "COM3".to_string(),
                key: "ctrl_c".to_string(),
                text: None,
                wait: true,
            }
        );

        let mcp_cmd =
            parse_args(["cprism", "--mcp-stdio"], DEFAULT_ADDR.to_string()).expect("parse mcp");
        assert_eq!(mcp_cmd.command, Command::McpStdio);
    }

    #[test]
    fn double_dash_preserves_remote_flags_verbatim() {
        let exec_help = parse_args(
            ["cprism", "exec", "COM3", "--", "dmesg", "--help"],
            DEFAULT_ADDR.to_string(),
        )
        .expect("exec -- dmesg --help");
        assert!(!exec_help.json);
        assert_eq!(
            exec_help.command,
            Command::Exec {
                target: "COM3".to_string(),
                cmd: "dmesg --help".to_string(),
                mode: "shell_marker".to_string(),
                timeout_ms: None,
                idle_ms: None,
                wait: false,
            }
        );

        let exec_json_flag = parse_args(
            ["cprism", "exec", "COM3", "--", "app", "--json"],
            DEFAULT_ADDR.to_string(),
        )
        .expect("exec -- app --json");
        assert!(!exec_json_flag.json);
        assert_eq!(
            exec_json_flag.command,
            Command::Exec {
                target: "COM3".to_string(),
                cmd: "app --json".to_string(),
                mode: "shell_marker".to_string(),
                timeout_ms: None,
                idle_ms: None,
                wait: false,
            }
        );

        let key_ver = parse_args(
            ["cprism", "key", "COM3", "raw", "--", "-V"],
            DEFAULT_ADDR.to_string(),
        )
        .expect("key raw -- -V");
        assert_eq!(
            key_ver.command,
            Command::Key {
                target: "COM3".to_string(),
                key: "raw".to_string(),
                text: Some("-V".to_string()),
                wait: false,
            }
        );
    }

    #[test]
    fn maps_statuses_to_standard_exit_codes() {
        assert_eq!(status_to_exit_code("ok"), 0);
        assert_eq!(status_to_exit_code("paused_by_human"), 2);
        assert_eq!(status_to_exit_code("interrupted_by_human"), 2);
        assert_eq!(status_to_exit_code("timeout"), 3);
        assert_eq!(status_to_exit_code("port_offline"), 1);
        assert_eq!(status_to_exit_code("error"), 1);
    }
}
