# ComPrism

ComPrism is a Windows multi-serial sharing gateway built for embedded Linux engineers who use SecureCRT alongside AI coding agents (OpenCode, Claude Code, Codex, and custom scripts).

It replaces exclusive COM-port ownership with a per-board loopback TCP/Telnet gateway and a local HTTP/MCP control plane, while enforcing human-first write priority and keeping tray memory under 10 MB.

## Key Properties

- **Multi-board isolation**: Each configured board runs in an independent `BoardSession` with its own loopback TCP port (`127.0.0.1:<port>`), serial transport, write coordinator, and bounded log ring buffer (`3,000` lines / `512 KB` default).
- **Raw TCP and Telnet on one port**: Multiple SecureCRT windows can connect concurrently to the same board using either Raw TCP or Telnet. The RFC 854 IAC state machine strips Telnet control sequences before bytes reach the UART and sends zero unsolicited IAC bytes to Raw TCP clients.
- **Human-first write coordination**:
  - Human keystrokes pass directly to UART TX with zero buffering delay.
  - An empty Enter (`\r` / `\n`) never interrupts a running agent command.
  - Non-empty human typing immediately pauses queued agents and marks an active agent execution as `interrupted_by_human` without injecting `Ctrl+C`.
  - Interactive commands (`vi`, `vim`, `top`, `htop`, `less`) and ANSI alternate-screen / full-screen refresh patterns hold `interactive_lock` past the idle timeout (`5s` default).
  - Log reads (`serial_read` / `GET /api/v1/ports/{target}/logs`) are always non-blocking regardless of human lock or port state.
- **Hotplug recovery without dropping terminals**: Win32 `WM_DEVICECHANGE` watches COM arrival/removal with zero polling. On USB disconnect, the serial handle is dropped immediately while local TCP clients stay connected; re-plugging restores UART I/O automatically.
- **Sub-10 MB tray residency**: Closing the main window executes Destroy-on-Close (`window.destroy()`) so all `msedgewebview2.exe` child processes exit, then trims the process working set via Win32 `EmptyWorkingSet`. Re-opening from the tray recreates the window on demand and hydrates state from the Rust engine.
- **Loopback-only security**: All TCP gateways and the HTTP/MCP server bind strictly to `127.0.0.1`, with `Host` (DNS rebinding) and `Origin` (CSRF) header validation and a 64 KB API body limit.

## Architecture and Workspace Layout

```text
ComPrism/
├── Cargo.toml                  # Cargo workspace & release size/LTO profile
├── crates/
│   ├── core/                   # Pure Rust engine (zero Tauri/GUI dependencies)
│   │   ├── config/             # AppConfig schema, validation, atomic JSON store
│   │   ├── serial/             # Win32 SetupAPI enumeration, WM_DEVICECHANGE hotplug, tokio-serial
│   │   ├── session/            # SessionManager, per-board BoardSession, BoundedRingBuffer
│   │   ├── coordinator/        # Human-first state machine, ANSI guard, FIFO queue, shell_marker/raw_line runner
│   │   ├── tcp_gateway/        # Multi-client Raw TCP / Telnet server + RFC 854 IAC filter
│   │   └── api_server/         # Axum 127.0.0.1 HTTP REST (/api/v1/*) + MCP Streamable HTTP (/mcp)
│   ├── cli/                    # Thin sync CLI (cprism.exe, ureq; zero Tokio/Axum/Tauri/serial deps)
│   └── desktop/                # Tauri v2 shell: 2-thread Tokio runtime, tray, Destroy-on-Close, vibrancy, IPC
├── ui/                         # Stateless React 19 + TypeScript + Vite + Tailwind CSS presentation layer
└── scripts/
    ├── check.ps1               # Unified UI typecheck/build + cargo fmt/clippy/test gate
    └── package-release.ps1     # Release build, portable zip staging, optional NSIS bundle, SHA256SUMS.txt
```

## Quick Start

### Prerequisites

- Windows 10/11 (x64)
- Rust stable MSVC toolchain (`rustfmt` and `clippy` components)
- Node.js / npm (for `ui/`)
- Microsoft Edge WebView2 Runtime (preinstalled on Windows 11)

### Run All Verification Checks

```powershell
pwsh -NoProfile -File scripts/check.ps1
```

This runs `npm --prefix ui run typecheck`, `npm --prefix ui run build`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`.

### Launch Desktop App in Development Mode

```powershell
npm --prefix ui run tauri -- dev
```

### Build Release Portable Package

```powershell
pwsh -NoProfile -File scripts/package-release.ps1
```

Outputs are written under `target/release-dist/`:

- `target/release-dist/ComPrism-v<version>-win-x64-portable.zip` (contains `ComPrism.exe`, `cprism.exe`, `portable.flag`, `README.txt`)
- `target/release-dist/SHA256SUMS.txt`

Optional flags:

- `-SkipBuild`: re-stage the portable archive from existing `target/release/{comprism,cprism}.exe` binaries.
- `-IncludeNsis`: also run `npm --prefix ui run tauri -- build --bundles nsis` and copy `*-setup.exe` into `target/release-dist/`.

### Configuration Path Resolution

`ComPrism.exe` resolves `config.json` in this priority order:

1. `COMPRISM_CONFIG` environment variable (explicit file path)
2. `<exe_dir>/config.json` when `<exe_dir>/portable.flag` or `<exe_dir>/config.json` exists (portable mode)
3. `%APPDATA%\ComPrism\config.json`

Pass `--minimized` to start directly in the system tray without creating a WebView2 window.

## AI Agent Integration

The local control plane listens on `http://127.0.0.1:4000` by default (configurable via `api_bind_port` in `config.json` or the Settings page).

### HTTP REST API (`/api/v1/*`)

`{target}` matches case-insensitive COM port (`COM3`), board alias (URL-encoded UTF-8 supported), or board ID.

| Method & Path | Purpose |
|---|---|
| `GET /health` | Liveness check (`{"status":"ok"}`) |
| `GET /api/v1/ports` | List configured boards, link state, TCP port, client count, and coordinator state |
| `GET /api/v1/ports/{target}/status` | Detailed status snapshot for a single board |
| `GET /api/v1/ports/{target}/logs?lines=50&since_seq=0&filter=all` | Non-blocking ring buffer read (`filter=all\|events`) |
| `POST /api/v1/ports/{target}/exec` | Execute a command (`cmd`, optional `mode`: `shell_marker`\|`raw_line`, `timeout_ms`, `idle_ms`, `if_human_active`: `reject`\|`wait`) |
| `POST /api/v1/ports/{target}/send` | Send a control key (`key`: `ctrl_c`\|`enter`\|`esc`\|`raw`, optional `text`, `if_human_active`) |

### MCP Streamable HTTP (`/mcp`)

ComPrism exposes a built-in JSON-RPC 2.0 MCP server at `http://127.0.0.1:4000/mcp` with four tools:

- `serial_list`
- `serial_exec`
- `serial_read`
- `serial_send_key`

Example MCP client configuration (Streamable HTTP):

```json
{
  "mcpServers": {
    "comprism": {
      "type": "http",
      "url": "http://127.0.0.1:4000/mcp"
    }
  }
}
```

### MCP Stdio Bridge (`cprism --mcp-stdio`)

For MCP clients that only speak stdio, point them to `cprism.exe`:

```json
{
  "mcpServers": {
    "comprism": {
      "command": "C:\\path\\to\\cprism.exe",
      "args": ["--mcp-stdio"]
    }
  }
}
```

Use `--addr http://127.0.0.1:<port>` or the `COMPRISM_ADDR` environment variable if `api_bind_port` is changed from `4000`.

### `cprism` CLI Examples

```powershell
# List all configured boards
cprism list
cprism list --json

# Run a Linux shell command with exit-code and boundary capture
cprism exec COM3 "uname -a"

# Run a U-Boot / non-POSIX console command using prompt + idle window capture
cprism exec COM3 "printenv" --mode raw_line --timeout 5000 --idle 600

# Wait for human typing to become idle instead of rejecting immediately
cprism exec COM3 "dmesg | tail -n 20" --wait

# Read recent logs (always non-blocking, even during vi/top)
cprism read COM3 -n 80
cprism read COM3 --since 120 --events

# Send control keys
cprism key COM3 ctrl-c
cprism key COM3 enter
cprism key COM3 raw "boot"
```

`cprism` exit codes: `0` = command ok, `1` = usage/transport/execution error, `2` = paused or interrupted by human activity, `3` = command timed out.

## Real-Hardware Verification

### 1. Headless Core Bridge (`m1_bridge`)

Enumerate physical COM ports (Win32 SetupAPI) or bridge a single board directly from `crates/core`:

```powershell
cargo run -p comprism-core --example m1_bridge -- --list
cargo run -p comprism-core --example m1_bridge -- COM3 4001 115200
```

### 2. Dual SecureCRT (Raw TCP + Telnet)

1. Connect SecureCRT Window A to `127.0.0.1:4001` using protocol **Raw**.
2. Connect SecureCRT Window B to `127.0.0.1:4001` using protocol **Telnet**.
3. Type a partial command in Window A, press `Tab` and `Enter` in Window B, and verify both windows receive synchronized output with zero Telnet IAC garbage on the UART.

### 3. CH341A Hotplug Resilience

1. Keep both SecureCRT windows connected to `127.0.0.1:4001`.
2. Unplug the USB-UART adapter; verify board state transitions to `Reconnecting` while TCP connections stay open.
3. Re-plug the adapter; verify UART I/O resumes automatically within 3 seconds without reconnecting SecureCRT.

### 4. Tray Memory Residency Check (`< 10 MB`)

Close the ComPrism window to the tray (or start with `ComPrism.exe --minimized`), wait 6 seconds for both working-set trims, and run:

```powershell
Get-Process ComPrism, msedgewebview2 -ErrorAction SilentlyContinue |
  Select-Object ProcessName, Id,
    @{N='WorkingSetMB';E={[math]::Round($_.WorkingSet64/1MB,2)}},
    @{N='PrivateMB';E={[math]::Round($_.PrivateMemorySize64/1MB,2)}},
    @{N='Threads';E={$_.Threads.Count}}
```

Expected result: zero `msedgewebview2.exe` child processes owned by `ComPrism.exe`, and `ComPrism.exe` Working Set under `10.0 MB`.

## License

MIT
