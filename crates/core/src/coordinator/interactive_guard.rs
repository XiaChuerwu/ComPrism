use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

/// Maximum internal CSI/OSC escape buffer size (strictly bounded).
const MAX_ESC_BUF_BYTES: usize = 64;

/// Maximum visible characters retained on the current line for prompt detection.
const MAX_LINE_BYTES: usize = 256;

/// Sliding window for BusyBox full-screen refresh heuristic (3 seconds).
pub const FULL_SCREEN_REFRESH_WINDOW: Duration = Duration::from_secs(3);

/// Maximum gap between cursor-home (`\x1b[H`) and erase (`\x1b[J`/`\x1b[2J`/`\x1b[K`)
/// to count as a paired full-screen refresh frame.
const PAIR_MAX_GAP: Duration = Duration::from_millis(500);

/// Maximum timestamps retained in the refresh sliding window.
const MAX_REFRESH_TIMESTAMPS: usize = 16;

/// Number of paired full-screen refreshes within [`FULL_SCREEN_REFRESH_WINDOW`]
/// required to trigger [`InteractiveSignal::FullScreenRefresh`].
const FULL_SCREEN_REFRESH_THRESHOLD: usize = 2;

/// Signals emitted by [`InteractiveGuard`] while passively observing serial RX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InteractiveSignal {
    /// Terminal switched to an alternate screen buffer (`\x1b[?1049h`, `\x1b[?47h`, `\x1b[?1047h`).
    AltScreenEnter(&'static str),
    /// Terminal exited the alternate screen buffer (`\x1b[?1049l`, `\x1b[?47l`, `\x1b[?1047l`).
    AltScreenExit(&'static str),
    /// BusyBox-style full-screen refresh loop detected (`>= 2` cursor-home + erase pairs within 3s).
    FullScreenRefresh,
    /// A normal shell/bootloader prompt line was observed after ANSI stripping.
    ShellPromptDetected(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RxEscState {
    Normal,
    EscSeen,
    Csi,
    Osc,
    OscEsc,
}

/// Streaming serial RX ANSI & prompt observer.
///
/// Handles escape sequences arbitrarily split across TCP/serial read chunks
/// using strictly bounded internal buffers.
#[derive(Debug)]
pub struct InteractiveGuard {
    esc_state: RxEscState,
    csi_buf: Vec<u8>,
    osc_len: usize,
    current_line: String,
    saw_cursor_home_at: Option<Instant>,
    saw_erase_at: Option<Instant>,
    refresh_timestamps: VecDeque<Instant>,
}

impl Default for InteractiveGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl InteractiveGuard {
    /// Creates a fresh streaming RX observer.
    #[must_use]
    pub fn new() -> Self {
        Self {
            esc_state: RxEscState::Normal,
            csi_buf: Vec::with_capacity(MAX_ESC_BUF_BYTES),
            osc_len: 0,
            current_line: String::with_capacity(MAX_LINE_BYTES),
            saw_cursor_home_at: None,
            saw_erase_at: None,
            refresh_timestamps: VecDeque::with_capacity(MAX_REFRESH_TIMESTAMPS),
        }
    }

    /// Resets transient full-screen refresh counters (e.g. on serial reconnect or unlock).
    pub fn reset(&mut self) {
        self.reset_escape_state();
        self.saw_cursor_home_at = None;
        self.saw_erase_at = None;
        self.refresh_timestamps.clear();
    }

    /// Resets only the partial escape-sequence and line parser state (used when
    /// the coalescing RX observer dropped stale bytes under extreme burst lag).
    pub fn reset_escape_state(&mut self) {
        self.esc_state = RxEscState::Normal;
        self.csi_buf.clear();
        self.osc_len = 0;
        self.current_line.clear();
    }

    /// Feeds raw serial RX bytes observed at `now` and returns any detected signals.
    pub fn feed(&mut self, bytes: &[u8], now: Instant) -> Vec<InteractiveSignal> {
        let mut signals = Vec::new();
        let mut saw_visible_data = false;

        for &b in bytes {
            match self.esc_state {
                RxEscState::Normal => match b {
                    0x1B => {
                        self.esc_state = RxEscState::EscSeen;
                    }
                    b'\r' | b'\n' => {
                        self.current_line.clear();
                    }
                    0x08 => {
                        self.current_line.pop();
                    }
                    0x20..=0x7E => {
                        saw_visible_data = true;
                        if self.current_line.len() < MAX_LINE_BYTES {
                            self.current_line.push(b as char);
                        }
                    }
                    _ => {}
                },
                RxEscState::EscSeen => match b {
                    b'[' => {
                        self.csi_buf.clear();
                        self.esc_state = RxEscState::Csi;
                    }
                    b']' => {
                        self.osc_len = 0;
                        self.esc_state = RxEscState::Osc;
                    }
                    b'O' => {
                        // SS3 single-char sequence: ignore via 1-byte CSI-like skip or drop
                        self.esc_state = RxEscState::Normal;
                    }
                    _ => {
                        self.esc_state = RxEscState::Normal;
                    }
                },
                RxEscState::Csi => {
                    if self.csi_buf.len() < MAX_ESC_BUF_BYTES {
                        self.csi_buf.push(b);
                    }
                    // Final CSI byte is in 0x40..=0x7E
                    if (0x40..=0x7E).contains(&b) {
                        self.handle_csi_sequence(now, &mut signals);
                        self.csi_buf.clear();
                        self.esc_state = RxEscState::Normal;
                    } else if self.csi_buf.len() >= MAX_ESC_BUF_BYTES || b < 0x20 {
                        // Malformed / oversized CSI -> bail safely
                        self.csi_buf.clear();
                        self.esc_state = RxEscState::Normal;
                    }
                }
                RxEscState::Osc => {
                    self.osc_len = self.osc_len.saturating_add(1);
                    if b == 0x07 || self.osc_len > 256 {
                        self.esc_state = RxEscState::Normal;
                    } else if b == 0x1B {
                        self.esc_state = RxEscState::OscEsc;
                    }
                }
                RxEscState::OscEsc => {
                    // ST is ESC \
                    self.esc_state = RxEscState::Normal;
                }
            }
        }

        if saw_visible_data && is_shell_prompt(&self.current_line) {
            signals.push(InteractiveSignal::ShellPromptDetected(
                self.current_line.clone(),
            ));
        }

        signals
    }

    fn handle_csi_sequence(&mut self, now: Instant, signals: &mut Vec<InteractiveSignal>) {
        // Check alternate screen buffer transitions
        match self.csi_buf.as_slice() {
            b"?1049h" => {
                signals.push(InteractiveSignal::AltScreenEnter("ansi:alt_screen_1049"));
                return;
            }
            b"?47h" => {
                signals.push(InteractiveSignal::AltScreenEnter("ansi:alt_screen_47"));
                return;
            }
            b"?1047h" => {
                signals.push(InteractiveSignal::AltScreenEnter("ansi:alt_screen_1047"));
                return;
            }
            b"?1049l" => {
                signals.push(InteractiveSignal::AltScreenExit("ansi:alt_screen_1049"));
                return;
            }
            b"?47l" => {
                signals.push(InteractiveSignal::AltScreenExit("ansi:alt_screen_47"));
                return;
            }
            b"?1047l" => {
                signals.push(InteractiveSignal::AltScreenExit("ansi:alt_screen_1047"));
                return;
            }
            _ => {}
        }

        // Cursor positioning (`H`/`f`) or full-display erase (`J`) starts a fresh row
        if matches!(self.csi_buf.last(), Some(b'H' | b'f' | b'J')) {
            self.current_line.clear();
        }

        // Check BusyBox full-screen refresh pairs: cursor home + erase display/line
        let is_cursor_home = matches!(
            self.csi_buf.as_slice(),
            b"H" | b"1;1H" | b";H" | b"1;H" | b";1H" | b"f" | b"1;1f"
        );
        let is_erase = matches!(
            self.csi_buf.as_slice(),
            b"J" | b"0J" | b"2J" | b"K" | b"0K" | b"2K"
        );

        if is_cursor_home {
            if let Some(erase_at) = self.saw_erase_at {
                if now.saturating_duration_since(erase_at) <= PAIR_MAX_GAP {
                    self.saw_erase_at = None;
                    self.saw_cursor_home_at = None;
                    self.record_fullscreen_refresh(now, signals);
                    return;
                }
            }
            self.saw_cursor_home_at = Some(now);
        } else if is_erase {
            if let Some(home_at) = self.saw_cursor_home_at {
                if now.saturating_duration_since(home_at) <= PAIR_MAX_GAP {
                    self.saw_cursor_home_at = None;
                    self.saw_erase_at = None;
                    self.record_fullscreen_refresh(now, signals);
                    return;
                }
            }
            // Only full-screen erase (`\x1b[J`, `\x1b[0J`, `\x1b[2J`) starts a reverse pair
            // so routine single-line `\x1b[K` edits don't falsely arm reverse pairing.
            if matches!(self.csi_buf.as_slice(), b"J" | b"0J" | b"2J") {
                self.saw_erase_at = Some(now);
            }
        }
    }

    fn record_fullscreen_refresh(&mut self, now: Instant, signals: &mut Vec<InteractiveSignal>) {
        while let Some(&oldest) = self.refresh_timestamps.front() {
            if now.saturating_duration_since(oldest) > FULL_SCREEN_REFRESH_WINDOW {
                self.refresh_timestamps.pop_front();
            } else {
                break;
            }
        }

        if self.refresh_timestamps.len() >= MAX_REFRESH_TIMESTAMPS {
            self.refresh_timestamps.pop_front();
        }
        self.refresh_timestamps.push_back(now);

        if self.refresh_timestamps.len() >= FULL_SCREEN_REFRESH_THRESHOLD {
            signals.push(InteractiveSignal::FullScreenRefresh);
        }
    }
}

/// Strips ANSI CSI and OSC escape sequences from `input`, returning visible text.
#[must_use]
pub fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut bytes = input.as_bytes().iter().copied().peekable();

    while let Some(b) = bytes.next() {
        if b == 0x1B {
            match bytes.peek().copied() {
                Some(b'[') => {
                    bytes.next();
                    for c in bytes.by_ref() {
                        if (0x40..=0x7E).contains(&c) {
                            break;
                        }
                    }
                }
                Some(b']') => {
                    bytes.next();
                    while let Some(c) = bytes.next() {
                        if c == 0x07 {
                            break;
                        }
                        if c == 0x1B && bytes.peek() == Some(&b'\\') {
                            bytes.next();
                            break;
                        }
                    }
                }
                Some(b'O') => {
                    bytes.next();
                    let _ = bytes.next();
                }
                _ => {}
            }
        } else if b.is_ascii() {
            out.push(b as char);
        } else {
            // Preserve valid UTF-8 non-ASCII content by falling back to char-level stripping
            return strip_ansi_codes_utf8(input);
        }
    }

    out
}

fn strip_ansi_codes_utf8(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some('O') => {
                    chars.next();
                    let _ = chars.next();
                }
                _ => {}
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Returns `true` if `line` (after stripping ANSI escape sequences) looks like
/// an interactive Linux shell, BusyBox, or U-Boot prompt (e.g. `root@rv1106:~# `,
/// `/ # `, `$ `, `=> `, `> `).
#[must_use]
pub fn is_shell_prompt(line: &str) -> bool {
    let clean = strip_ansi_codes(line);
    let trimmed_start = clean.trim_start_matches(['\r', '\n']);
    if trimmed_start.is_empty() || trimmed_start.len() > 128 {
        return false;
    }

    if trimmed_start.ends_with("# ")
        || trimmed_start.ends_with("$ ")
        || trimmed_start.ends_with("=> ")
        || trimmed_start.ends_with("> ")
    {
        // Reject lines that are overly wide tabular/log lines accidentally ending with "> "
        // unless they look concise like a prompt.
        let prefix = trimmed_start[..trimmed_start.len() - 2].trim();
        // Empty prefix (e.g. "# ", "$ ", "=> ", "> ") or concise single-line prompt
        if prefix.is_empty() {
            return true;
        }
        // Standard shell prompt prefixes rarely contain more than 3 whitespace-separated tokens
        return prefix.split_whitespace().count() <= 3;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn detects_split_alt_screen_enter_and_exit() {
        let mut guard = InteractiveGuard::new();
        let now = Instant::now();

        assert!(guard.feed(b"\x1b[?10", now).is_empty());
        assert_eq!(
            guard.feed(b"49h", now),
            vec![InteractiveSignal::AltScreenEnter("ansi:alt_screen_1049")]
        );

        assert!(guard.feed(b"some vi screen", now).is_empty());
        assert!(guard.feed(b"\x1b[?", now).is_empty());
        assert_eq!(
            guard.feed(b"1049l", now),
            vec![InteractiveSignal::AltScreenExit("ansi:alt_screen_1049")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn detects_busybox_fullscreen_refresh_within_3s_window() {
        let mut guard = InteractiveGuard::new();
        let t0 = Instant::now();

        // First refresh: only 1 -> does not trigger yet
        assert!(guard.feed(b"\x1b[H\x1b[JMem: 42M", t0).is_empty());

        // Second refresh 1s later -> triggers FullScreenRefresh
        tokio::time::advance(Duration::from_secs(1)).await;
        let t1 = Instant::now();
        assert_eq!(
            guard.feed(b"\x1b[1;1H\x1b[2JMem: 43M", t1),
            vec![InteractiveSignal::FullScreenRefresh]
        );

        // After > 3s gap, sliding window resets
        tokio::time::advance(Duration::from_secs(4)).await;
        let t2 = Instant::now();
        assert!(guard.feed(b"\x1b[2J\x1b[HMem: 44M", t2).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn detects_shell_prompts_with_ansi_colors() {
        let mut guard = InteractiveGuard::new();
        let now = Instant::now();

        let signals = guard.feed(b"\x1b[32mroot@rv1106\x1b[0m:~# ", now);
        assert_eq!(
            signals,
            vec![InteractiveSignal::ShellPromptDetected(
                "root@rv1106:~# ".to_string()
            )]
        );
        assert!(is_shell_prompt("=> "));
        assert!(is_shell_prompt("/ # "));
        assert!(is_shell_prompt("user@host:~$ "));
        assert!(!is_shell_prompt("# just a comment line"));
    }
}
