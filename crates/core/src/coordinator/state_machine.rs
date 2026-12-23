use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::config::CoordinatorPolicy;
use crate::coordinator::interactive_guard::InteractiveSignal;

/// Strictly bounded shadow line buffer cap (512 bytes).
pub const MAX_LINE_SHADOW_BYTES: usize = 512;

/// Maximum CSI escape sequence length parsed from human input before bailing safely.
const MAX_HUMAN_CSI_BYTES: usize = 32;

/// Post-exit quiet confirmation window after human exit-intent + shell prompt.
pub const INTERACTIVE_EXIT_CONFIRM_DELAY: Duration = Duration::from_millis(1_500);

/// Wrapper executables skipped when extracting the effective command word.
const COMMAND_WRAPPERS: &[&str] = &["sudo", "busybox", "time", "env", "nohup", "exec"];

/// `sudo` flags that consume the immediately following argument token.
const SUDO_VALUE_FLAGS: &[&str] = &["-u", "-g", "-C", "-h", "-p", "-r", "-t", "-U"];

/// Human-first intervention state machine states.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HumanInterventionState {
    /// Serial write path is idle; agents may dispatch immediately.
    Idle,
    /// An agent command is currently running on the board.
    AgentRunning {
        exec_id: u64,
        cmd_preview: String,
        started_at_ms: u64,
    },
    /// Human is actively typing on a TCP/Telnet terminal; queued agents are paused.
    HumanTyping {
        last_input_at_ms: u64,
        line_preview: String,
    },
    /// Human launched a strongly interactive app (`vi`/`top`/`htop`/`less`) or
    /// full-screen ANSI mode was detected; silence timeout will NOT auto-unlock.
    HumanInteractiveLock {
        trigger: String,
        reason: String,
        locked_at_ms: u64,
        last_input_at_ms: u64,
    },
    /// User explicitly paused all agent writes; top precedence until explicitly resumed.
    ManualPaused { paused_at_ms: u64 },
}

impl HumanInterventionState {
    /// Returns the concise snake_case state identifier used in API/MCP responses.
    #[must_use]
    pub const fn state_name(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::AgentRunning { .. } => "agent_running",
            Self::HumanTyping { .. } => "human_typing",
            Self::HumanInteractiveLock { .. } => "interactive_lock",
            Self::ManualPaused { .. } => "manual_paused",
        }
    }

    /// Returns `true` when agent writes must be blocked/paused.
    #[must_use]
    pub const fn is_human_blocking(&self) -> bool {
        matches!(
            self,
            Self::HumanTyping { .. }
                | Self::HumanInteractiveLock { .. }
                | Self::ManualPaused { .. }
        )
    }

    /// Returns a clear human-readable explanation suitable for Agent `PausedByHuman` payloads.
    #[must_use]
    pub fn blocking_reason(&self) -> String {
        match self {
            Self::Idle => "serial port is idle".to_string(),
            Self::AgentRunning { .. } => "another agent command is running".to_string(),
            Self::HumanTyping { .. } => {
                "human user is currently typing in a connected terminal; agent writes are paused until typing stops (read-only serial logs remain available)"
                    .to_string()
            }
            Self::HumanInteractiveLock { reason, .. } => reason.clone(),
            Self::ManualPaused { .. } => {
                "agent writes are manually paused by the user; read-only serial logs remain available"
                    .to_string()
            }
        }
    }
}

/// Side-effect summary produced by feeding human bytes into [`HumanStateMachine`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HumanInputEffects {
    /// `true` if an active `AgentRunning` task MUST be interrupted immediately
    /// (with `InterruptedByHuman` — NEVER by injecting `0x03`).
    pub interrupt_active_agent: bool,
    /// `true` if the state machine transitioned to a different state variant or trigger.
    pub state_changed: bool,
    /// Completed non-empty human command lines submitted via Enter.
    pub submitted_commands: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HumanEscState {
    Normal,
    EscSeen,
    Csi { len: usize },
    Ss3,
}

/// Core human-first state machine + bounded shadow line parser.
#[derive(Debug)]
pub struct HumanStateMachine {
    state: HumanInterventionState,
    policy: CoordinatorPolicy,
    line_shadow: String,
    esc_state: HumanEscState,
    prev_was_cr: bool,
    last_human_cmd: Option<String>,
    last_human_input_at: Option<Instant>,
    last_human_input_wall_ms: Option<u64>,
    exit_intent_seen: bool,
    exit_confirm_deadline: Option<Instant>,
}

impl HumanStateMachine {
    /// Creates a new state machine initialized in [`HumanInterventionState::Idle`].
    #[must_use]
    pub fn new(policy: CoordinatorPolicy) -> Self {
        Self {
            state: HumanInterventionState::Idle,
            policy,
            line_shadow: String::with_capacity(128),
            esc_state: HumanEscState::Normal,
            prev_was_cr: false,
            last_human_cmd: None,
            last_human_input_at: None,
            last_human_input_wall_ms: None,
            exit_intent_seen: false,
            exit_confirm_deadline: None,
        }
    }

    /// Returns the current [`HumanInterventionState`].
    #[must_use]
    pub const fn state(&self) -> &HumanInterventionState {
        &self.state
    }

    /// Returns the active [`CoordinatorPolicy`].
    #[must_use]
    pub const fn policy(&self) -> &CoordinatorPolicy {
        &self.policy
    }

    /// Updates the coordinator policy at runtime.
    pub fn update_policy(&mut self, policy: CoordinatorPolicy) {
        self.policy = policy;
    }

    /// Returns the most recently submitted non-empty human command, if any.
    #[must_use]
    pub fn last_human_cmd(&self) -> Option<&str> {
        self.last_human_cmd.as_deref()
    }

    /// Returns the monotonic instant of the last non-empty human activity.
    #[must_use]
    pub const fn last_human_input_at(&self) -> Option<Instant> {
        self.last_human_input_at
    }

    /// Returns elapsed milliseconds since the last human activity (`0` if none).
    #[must_use]
    pub fn last_human_activity_ago_ms(&self, now: Instant) -> u64 {
        self.last_human_input_at
            .map(|ts| {
                u64::try_from(now.saturating_duration_since(ts).as_millis()).unwrap_or(u64::MAX)
            })
            .unwrap_or(0)
    }

    /// Returns the current bounded shadow line buffer content.
    #[must_use]
    pub fn line_shadow(&self) -> &str {
        &self.line_shadow
    }

    /// Transitions from `Idle` into `AgentRunning`. Returns `false` if not `Idle`.
    pub fn enter_agent_running(
        &mut self,
        exec_id: u64,
        cmd_preview: String,
        started_at_ms: u64,
    ) -> bool {
        if !matches!(self.state, HumanInterventionState::Idle) {
            return false;
        }
        self.state = HumanInterventionState::AgentRunning {
            exec_id,
            cmd_preview,
            started_at_ms,
        };
        true
    }

    /// Transitions from `AgentRunning` back to `Idle`. Returns `true` if changed.
    pub fn finish_agent_running(&mut self) -> bool {
        if matches!(self.state, HumanInterventionState::AgentRunning { .. }) {
            self.state = HumanInterventionState::Idle;
            true
        } else {
            false
        }
    }

    /// Explicitly enables or disables `ManualPaused`.
    ///
    /// - `paused == true`: unconditionally enters `ManualPaused` (top precedence),
    ///   returning `true` in `interrupt_active_agent` if an agent was running.
    /// - `paused == false`: releases `ManualPaused` (and also clears
    ///   `HumanInteractiveLock` when invoked as manual "Resume Agent"), returning
    ///   to `Idle`.
    pub fn set_manual_pause(&mut self, paused: bool, now_wall_ms: u64) -> (bool, bool) {
        if paused {
            let was_agent_running =
                matches!(self.state, HumanInterventionState::AgentRunning { .. });
            let changed = !matches!(self.state, HumanInterventionState::ManualPaused { .. });
            self.state = HumanInterventionState::ManualPaused {
                paused_at_ms: now_wall_ms,
            };
            self.exit_intent_seen = false;
            self.exit_confirm_deadline = None;
            return (changed, was_agent_running);
        }

        if matches!(
            self.state,
            HumanInterventionState::ManualPaused { .. }
                | HumanInterventionState::HumanInteractiveLock { .. }
        ) {
            self.state = HumanInterventionState::Idle;
            self.line_shadow.clear();
            self.exit_intent_seen = false;
            self.exit_confirm_deadline = None;
            (true, false)
        } else {
            (false, false)
        }
    }

    /// Computes the next state-machine timer deadline (`HumanTyping` silence expiry
    /// or `HumanInteractiveLock` post-exit confirmation expiry).
    #[must_use]
    pub fn next_timer_deadline(&self) -> Option<Instant> {
        match &self.state {
            HumanInterventionState::HumanTyping { .. } => self
                .last_human_input_at
                .map(|ts| ts + Duration::from_millis(self.policy.human_idle_timeout_ms)),
            HumanInterventionState::HumanInteractiveLock { .. } => self.exit_confirm_deadline,
            _ => None,
        }
    }

    /// Advances state-machine timers at `now`. Returns `true` if state changed.
    pub fn on_timer(&mut self, now: Instant) -> bool {
        match &self.state {
            HumanInterventionState::HumanTyping { .. } => {
                if let Some(last) = self.last_human_input_at {
                    let silence_threshold =
                        Duration::from_millis(self.policy.human_idle_timeout_ms);
                    if now.saturating_duration_since(last) >= silence_threshold {
                        self.state = HumanInterventionState::Idle;
                        self.line_shadow.clear();
                        return true;
                    }
                }
            }
            HumanInterventionState::HumanInteractiveLock { .. } => {
                if let Some(deadline) = self.exit_confirm_deadline {
                    if now >= deadline {
                        self.state = HumanInterventionState::Idle;
                        self.line_shadow.clear();
                        self.exit_intent_seen = false;
                        self.exit_confirm_deadline = None;
                        return true;
                    }
                }
            }
            _ => {}
        }
        false
    }

    /// Processes an [`InteractiveSignal`] emitted by the passive RX ANSI/prompt observer.
    /// Returns `true` if the coordinator state changed.
    pub fn on_rx_signal(
        &mut self,
        signal: &InteractiveSignal,
        now: Instant,
        now_wall_ms: u64,
    ) -> bool {
        // `ManualPaused` strictly outranks automatic RX signals.
        if matches!(self.state, HumanInterventionState::ManualPaused { .. }) {
            return false;
        }

        match signal {
            InteractiveSignal::AltScreenEnter(trigger) => {
                if matches!(
                    self.state,
                    HumanInterventionState::HumanInteractiveLock { .. }
                ) {
                    // Still inside alt screen -> cancel any pending exit confirmation
                    self.exit_confirm_deadline = None;
                    return false;
                }
                if self.is_in_or_recently_left_human_typing(now) {
                    let last_ms = self.last_human_input_wall_ms.unwrap_or(now_wall_ms);
                    self.state = HumanInterventionState::HumanInteractiveLock {
                        trigger: (*trigger).to_string(),
                        reason: format!(
                            "human terminal entered full-screen interactive mode ({trigger}); agent writes are paused while read-only logs remain available"
                        ),
                        locked_at_ms: now_wall_ms,
                        last_input_at_ms: last_ms,
                    };
                    self.exit_intent_seen = false;
                    self.exit_confirm_deadline = None;
                    return true;
                }
                false
            }
            InteractiveSignal::AltScreenExit(_) => {
                if matches!(
                    self.state,
                    HumanInterventionState::HumanInteractiveLock { .. }
                ) {
                    self.state = HumanInterventionState::Idle;
                    self.line_shadow.clear();
                    self.exit_intent_seen = false;
                    self.exit_confirm_deadline = None;
                    return true;
                }
                false
            }
            InteractiveSignal::FullScreenRefresh => {
                if matches!(
                    self.state,
                    HumanInterventionState::HumanInteractiveLock { .. }
                ) {
                    // Still actively refreshing full-screen -> cancel pending exit timer
                    self.exit_confirm_deadline = None;
                    return false;
                }
                if self.is_in_or_recently_left_human_typing(now) {
                    let last_ms = self.last_human_input_wall_ms.unwrap_or(now_wall_ms);
                    self.state = HumanInterventionState::HumanInteractiveLock {
                        trigger: "ansi:fullscreen_refresh".to_string(),
                        reason: "full-screen terminal refresh detected (e.g. BusyBox top/vi); agent writes are paused while read-only logs remain available".to_string(),
                        locked_at_ms: now_wall_ms,
                        last_input_at_ms: last_ms,
                    };
                    self.exit_intent_seen = false;
                    self.exit_confirm_deadline = None;
                    return true;
                }
                false
            }
            InteractiveSignal::ShellPromptDetected(_) => {
                if matches!(
                    self.state,
                    HumanInterventionState::HumanInteractiveLock { .. }
                ) && self.exit_intent_seen
                    && self.exit_confirm_deadline.is_none()
                {
                    self.exit_confirm_deadline = Some(now + INTERACTIVE_EXIT_CONFIRM_DELAY);
                }
                false
            }
        }
    }

    /// Processes raw human bytes (already stripped of Telnet IAC) WITHOUT delaying
    /// serial TX passthrough, enforcing all 4 ironclad human-first rules.
    pub fn on_human_bytes(
        &mut self,
        bytes: &[u8],
        now: Instant,
        now_wall_ms: u64,
    ) -> HumanInputEffects {
        let mut effects = HumanInputEffects::default();
        let initial_tag = self.state_tag();

        for &b in bytes {
            self.process_human_byte(b, now, now_wall_ms, &mut effects);
        }

        if self.state_tag() != initial_tag {
            effects.state_changed = true;
        }
        effects
    }

    fn process_human_byte(
        &mut self,
        b: u8,
        now: Instant,
        now_wall_ms: u64,
        effects: &mut HumanInputEffects,
    ) {
        // Handle multi-byte ANSI escape sequences (CSI / SS3) first so arrow keys
        // count as non-empty human input without corrupting `line_shadow`.
        match self.esc_state {
            HumanEscState::EscSeen => {
                self.prev_was_cr = false;
                if b == b'[' {
                    self.esc_state = HumanEscState::Csi { len: 0 };
                    self.register_non_empty_activity(now, now_wall_ms, effects);
                    return;
                }
                if b == b'O' {
                    self.esc_state = HumanEscState::Ss3;
                    self.register_non_empty_activity(now, now_wall_ms, effects);
                    return;
                }
                // Standalone ESC followed by another key (e.g. `iabc<ESC>:x\r` or `<ESC>ZZ` in vi):
                // clear stale line shadow so the post-ESC command parses cleanly!
                self.esc_state = HumanEscState::Normal;
                self.line_shadow.clear();
            }
            HumanEscState::Csi { len } => {
                self.prev_was_cr = false;
                let next_len = len + 1;
                if (0x40..=0x7E).contains(&b) || next_len >= MAX_HUMAN_CSI_BYTES || b < 0x20 {
                    self.esc_state = HumanEscState::Normal;
                } else {
                    self.esc_state = HumanEscState::Csi { len: next_len };
                }
                self.register_non_empty_activity(now, now_wall_ms, effects);
                return;
            }
            HumanEscState::Ss3 => {
                self.prev_was_cr = false;
                self.esc_state = HumanEscState::Normal;
                self.register_non_empty_activity(now, now_wall_ms, effects);
                return;
            }
            HumanEscState::Normal => {}
        }

        // Collapse CRLF (`\r\n`) and Telnet NVT CR-NUL (`\r\0`) into a single Enter.
        if self.prev_was_cr && (b == b'\n' || b == 0x00) {
            self.prev_was_cr = false;
            return;
        }
        if b == b'\r' {
            self.prev_was_cr = true;
            self.handle_enter(now, now_wall_ms, effects);
            return;
        }
        self.prev_was_cr = false;
        if b == b'\n' {
            self.handle_enter(now, now_wall_ms, effects);
            return;
        }

        match b {
            0x1B => {
                self.esc_state = HumanEscState::EscSeen;
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Backspace / DEL
            0x08 | 0x7F => {
                self.line_shadow.pop();
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Ctrl+C
            0x03 => {
                self.line_shadow.clear();
                if matches!(
                    self.state,
                    HumanInterventionState::HumanInteractiveLock { .. }
                ) {
                    self.exit_intent_seen = true;
                }
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Ctrl+D
            0x04 => {
                self.line_shadow.clear();
                if matches!(
                    self.state,
                    HumanInterventionState::HumanInteractiveLock { .. }
                ) {
                    self.exit_intent_seen = true;
                }
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Ctrl+U (kill line)
            0x15 => {
                self.line_shadow.clear();
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Ctrl+W (delete previous word)
            0x17 => {
                delete_last_word(&mut self.line_shadow);
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Ctrl+Z (suspend interactive app back to shell)
            0x1A => {
                self.line_shadow.clear();
                if matches!(
                    self.state,
                    HumanInterventionState::HumanInteractiveLock { .. }
                ) {
                    self.exit_intent_seen = true;
                }
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Tab (0x09) counts as non-empty input without mutating shadow command prefix
            0x09 => {
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Ordinary printable ASCII
            0x20..=0x7E => {
                if self.line_shadow.len() < MAX_LINE_SHADOW_BYTES {
                    self.line_shadow.push(b as char);
                }
                if matches!(
                    self.state,
                    HumanInterventionState::HumanInteractiveLock { .. }
                ) && (b == b'q'
                    || b == b'Q'
                    || self.line_shadow == "ZZ"
                    || self.line_shadow == "ZQ")
                {
                    // Single-key exit in top / htop / less / man (`q`) or vi (`<ESC>ZZ` / `<ESC>ZQ`),
                    // like `j`/`k`/`M`), still gated by shell prompt + 1.5s quiet confirm.
                    self.exit_intent_seen = true;
                }
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            0x80..=0xFF => {
                // Non-ASCII bytes still count as non-empty human input
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
            // Other control characters
            _ => {
                self.register_non_empty_activity(now, now_wall_ms, effects);
            }
        }
    }

    fn register_non_empty_activity(
        &mut self,
        now: Instant,
        now_wall_ms: u64,
        effects: &mut HumanInputEffects,
    ) {
        self.last_human_input_at = Some(now);
        self.last_human_input_wall_ms = Some(now_wall_ms);

        match &mut self.state {
            HumanInterventionState::ManualPaused { .. } => {
                // ManualPaused keeps top precedence
            }
            HumanInterventionState::HumanInteractiveLock {
                last_input_at_ms, ..
            } => {
                *last_input_at_ms = now_wall_ms;
            }
            HumanInterventionState::AgentRunning { .. } => {
                effects.interrupt_active_agent = true;
                self.state = HumanInterventionState::HumanTyping {
                    last_input_at_ms: now_wall_ms,
                    line_preview: self.line_shadow.clone(),
                };
            }
            HumanInterventionState::Idle | HumanInterventionState::HumanTyping { .. } => {
                self.state = HumanInterventionState::HumanTyping {
                    last_input_at_ms: now_wall_ms,
                    line_preview: self.line_shadow.clone(),
                };
            }
        }
    }

    fn handle_enter(&mut self, now: Instant, now_wall_ms: u64, effects: &mut HumanInputEffects) {
        let submitted = self.line_shadow.trim().to_string();
        self.line_shadow.clear();

        if submitted.is_empty() {
            // Ironclad Rule 1: Empty Enter MUST NOT interrupt AgentRunning or enter/reset HumanTyping.
            if let HumanInterventionState::HumanInteractiveLock {
                last_input_at_ms, ..
            } = &mut self.state
            {
                *last_input_at_ms = now_wall_ms;
                self.last_human_input_at = Some(now);
                self.last_human_input_wall_ms = Some(now_wall_ms);
            }
            return;
        }

        self.last_human_cmd = Some(submitted.clone());
        self.last_human_input_at = Some(now);
        self.last_human_input_wall_ms = Some(now_wall_ms);
        effects.submitted_commands.push(submitted.clone());

        match &mut self.state {
            HumanInterventionState::ManualPaused { .. } => {}
            HumanInterventionState::HumanInteractiveLock {
                last_input_at_ms, ..
            } => {
                *last_input_at_ms = now_wall_ms;
                if is_interactive_exit_command(&submitted) {
                    self.exit_intent_seen = true;
                }
            }
            _ => {
                if let Some(cmd_word) = extract_command_word(&submitted) {
                    if self.matches_interactive_keyword(&cmd_word) {
                        self.state = HumanInterventionState::HumanInteractiveLock {
                            trigger: format!("command:{cmd_word}"),
                            reason: format!(
                                "human user launched interactive command ({cmd_word}); agent writes are paused while read-only logs remain available"
                            ),
                            locked_at_ms: now_wall_ms,
                            last_input_at_ms: now_wall_ms,
                        };
                        self.exit_intent_seen = false;
                        self.exit_confirm_deadline = None;
                        return;
                    }
                }

                self.state = HumanInterventionState::HumanTyping {
                    last_input_at_ms: now_wall_ms,
                    line_preview: String::new(),
                };
            }
        }
    }

    fn matches_interactive_keyword(&self, cmd_word: &str) -> bool {
        self.policy
            .interactive_keywords
            .iter()
            .any(|kw| kw.eq_ignore_ascii_case(cmd_word))
    }

    fn is_in_or_recently_left_human_typing(&self, now: Instant) -> bool {
        if matches!(self.state, HumanInterventionState::HumanTyping { .. }) {
            return true;
        }
        if matches!(self.state, HumanInterventionState::AgentRunning { .. }) {
            return false;
        }
        if let Some(last) = self.last_human_input_at {
            let recent_window = Duration::from_millis(self.policy.human_idle_timeout_ms)
                .saturating_add(Duration::from_secs(3));
            return now.saturating_duration_since(last) <= recent_window;
        }
        false
    }

    fn state_tag(&self) -> (&'static str, Option<String>) {
        match &self.state {
            HumanInterventionState::HumanInteractiveLock { trigger, .. } => {
                (self.state.state_name(), Some(trigger.clone()))
            }
            other => (other.state_name(), None),
        }
    }
}

/// Extracts the effective first command word from a submitted shell command line:
/// - Skips leading `VAR=val` environment variable assignments;
/// - Skips wrapper commands (`sudo`, `busybox`, `time`, `env`, `nohup`, `exec`)
///   and their leading `-flag` arguments;
/// - Strips any path prefix (e.g. `/usr/bin/top` -> `top`).
#[must_use]
pub fn extract_command_word(line: &str) -> Option<String> {
    let mut tokens = line.split_whitespace().peekable();

    loop {
        let token = tokens.next()?;

        // Skip leading `VAR=value` environment assignments
        if is_env_assignment(token) {
            continue;
        }

        let base = strip_path_prefix(token);
        if base.is_empty() {
            continue;
        }

        let lower = base.to_ascii_lowercase();
        if COMMAND_WRAPPERS.contains(&lower.as_str()) {
            // Skip wrapper flags (including value-taking `sudo` options like `-u root`)
            // and trailing `VAR=val` assignments for `env`/`sudo`.
            while let Some(&next) = tokens.peek() {
                if next.starts_with('-') {
                    tokens.next();
                    if lower == "sudo" && SUDO_VALUE_FLAGS.contains(&next) {
                        let _ = tokens.next();
                    }
                } else if (lower == "env" || lower == "sudo") && is_env_assignment(next) {
                    tokens.next();
                } else {
                    break;
                }
            }
            continue;
        }

        return Some(base.to_string());
    }
}

fn is_env_assignment(token: &str) -> bool {
    if let Some((name, _val)) = token.split_once('=') {
        !name.is_empty()
            && !name.starts_with('-')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    } else {
        false
    }
}

fn strip_path_prefix(token: &str) -> &str {
    token.rsplit(['/', '\\']).next().unwrap_or(token)
}

fn delete_last_word(buf: &mut String) {
    while buf.ends_with(char::is_whitespace) {
        buf.pop();
    }
    while let Some(ch) = buf.chars().last() {
        if ch.is_whitespace() {
            break;
        }
        buf.pop();
    }
}

fn is_interactive_exit_command(cmd: &str) -> bool {
    matches!(
        cmd.trim(),
        "q" | "Q" | ":q" | ":q!" | ":wq" | ":wq!" | ":x" | ":qa" | ":qa!" | "ZZ" | "ZQ" | "exit"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_command_word_skipping_env_wrappers_and_paths() {
        assert_eq!(extract_command_word("top"), Some("top".to_string()));
        assert_eq!(
            extract_command_word("TERM=xterm LANG=C /usr/bin/top -d 1"),
            Some("top".to_string())
        );
        assert_eq!(
            extract_command_word("sudo -E busybox vi /etc/hosts"),
            Some("vi".to_string())
        );
        assert_eq!(
            extract_command_word("sudo -u root top"),
            Some("top".to_string())
        );
        assert_eq!(
            extract_command_word("sudo -u root -g wheel -p prompt: /usr/bin/vim /tmp/a"),
            Some("vim".to_string())
        );
        assert_eq!(
            extract_command_word("env -i FOO=bar nohup /bin/htop"),
            Some("htop".to_string())
        );
        assert_eq!(
            extract_command_word("time exec less /var/log/messages"),
            Some("less".to_string())
        );
        assert_eq!(extract_command_word("   "), None);
    }

    #[tokio::test(start_paused = true)]
    async fn empty_enter_variants_do_not_interrupt_agent() {
        let mut sm = HumanStateMachine::new(CoordinatorPolicy::default());
        assert!(sm.enter_agent_running(1, "ls".to_string(), 1000));

        let now = Instant::now();
        for payload in [&b"\r"[..], &b"\n"[..], &b"\r\n"[..], &b"\r\0"[..]] {
            let eff = sm.on_human_bytes(payload, now, 1001);
            assert!(!eff.interrupt_active_agent);
            assert!(!eff.state_changed);
            assert!(matches!(
                sm.state(),
                HumanInterventionState::AgentRunning { exec_id: 1, .. }
            ));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn shadow_buffer_handles_backspace_ctrl_u_ctrl_w_and_arrow_keys() {
        let mut sm = HumanStateMachine::new(CoordinatorPolicy::default());
        let now = Instant::now();

        // Type "tpx" + backspace + backspace + "op" + arrow-up + Enter -> "top"
        sm.on_human_bytes(b"tpx\x7f\x08op\x1b[A\r", now, 1000);
        assert!(matches!(
            sm.state(),
            HumanInterventionState::HumanInteractiveLock { ref trigger, .. } if trigger == "command:top"
        ));

        // Reset via manual resume and test Ctrl+U / Ctrl+W
        sm.set_manual_pause(false, 2000);
        assert_eq!(sm.state(), &HumanInterventionState::Idle);

        sm.on_human_bytes(b"echo hello\x17world", now, 2100);
        assert_eq!(sm.line_shadow(), "echo world");

        sm.on_human_bytes(b"\x15ls", now, 2200);
        assert_eq!(sm.line_shadow(), "ls");
    }

    #[tokio::test(start_paused = true)]
    async fn manual_pause_outranks_human_input_and_rx_signals() {
        let mut sm = HumanStateMachine::new(CoordinatorPolicy::default());
        let now = Instant::now();

        let (changed, interrupted) = sm.set_manual_pause(true, 1000);
        assert!(changed);
        assert!(!interrupted);
        assert!(matches!(
            sm.state(),
            HumanInterventionState::ManualPaused { .. }
        ));

        sm.on_human_bytes(b"top\r", now, 1100);
        assert!(matches!(
            sm.state(),
            HumanInterventionState::ManualPaused { .. }
        ));

        sm.on_rx_signal(
            &InteractiveSignal::AltScreenEnter("ansi:alt_screen_1049"),
            now,
            1200,
        );
        assert!(matches!(
            sm.state(),
            HumanInterventionState::ManualPaused { .. }
        ));

        let (resumed, _) = sm.set_manual_pause(false, 2000);
        assert!(resumed);
        assert_eq!(sm.state(), &HumanInterventionState::Idle);
    }

    #[tokio::test(start_paused = true)]
    async fn standalone_esc_clears_line_shadow_for_vi_exit_sequences() {
        let mut sm = HumanStateMachine::new(CoordinatorPolicy::default());
        let t0 = Instant::now();

        // Enter vi -> HumanInteractiveLock
        sm.on_human_bytes(b"vi /tmp/test\r", t0, 1000);
        assert!(matches!(
            sm.state(),
            HumanInterventionState::HumanInteractiveLock { ref trigger, .. } if trigger == "command:vi"
        ));

        // Simulate typing `iabc<ESC>:x\r` inside BusyBox vi -> must arm exit_intent_seen!
        sm.on_human_bytes(b"iabc\x1b:x\r", t0, 1100);
        sm.on_rx_signal(
            &InteractiveSignal::ShellPromptDetected("root@rv1106:~# ".to_string()),
            t0,
            1200,
        );
        assert!(
            sm.next_timer_deadline().is_some(),
            "iabc<ESC>:x\\r followed by shell prompt must arm exit confirmation timer"
        );
        tokio::time::advance(INTERACTIVE_EXIT_CONFIRM_DELAY).await;
        assert!(sm.on_timer(Instant::now()));
        assert_eq!(sm.state(), &HumanInterventionState::Idle);

        // Repeat with `<ESC>ZZ` (no Enter)
        let t1 = Instant::now();
        sm.on_human_bytes(b"vi /tmp/test2\r", t1, 3000);
        assert!(matches!(
            sm.state(),
            HumanInterventionState::HumanInteractiveLock { .. }
        ));
        sm.on_human_bytes(b"ihello\x1bZZ", t1, 3100);
        sm.on_rx_signal(
            &InteractiveSignal::ShellPromptDetected("/ # ".to_string()),
            t1,
            3200,
        );
        assert!(
            sm.next_timer_deadline().is_some(),
            "ihello<ESC>ZZ followed by shell prompt must arm exit confirmation timer"
        );
        tokio::time::advance(INTERACTIVE_EXIT_CONFIRM_DELAY).await;
        assert!(sm.on_timer(Instant::now()));
        assert_eq!(sm.state(), &HumanInterventionState::Idle);
    }
}
