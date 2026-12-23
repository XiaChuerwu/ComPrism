//! Human-first write coordination, interactive app guard, bounded FIFO
//! multi-agent task scheduling, and command execution/capture engine.

pub mod exec_runner;
pub mod interactive_guard;
pub mod queue;
pub mod state_machine;
pub mod write_coordinator;

pub use exec_runner::{
    build_shell_marker_wire_command, clean_raw_line_output, execute_command_on_coordinator,
    generate_marker_id, parse_shell_marker_output, prepare_shell_marker_command,
    raw_line_has_trailing_prompt, send_key_on_coordinator, validate_exec_request,
    validate_send_key_request, ExecMode, ExecRequest, ExecResponse, ExecStatus, SendKeyKind,
    SendKeyRequest, SendKeyResponse, ShellMarkerParseResult, RAW_LINE_PROMPT_SETTLE_DELAY,
};
pub use interactive_guard::{
    is_shell_prompt, strip_ansi_codes, InteractiveGuard, InteractiveSignal,
    FULL_SCREEN_REFRESH_WINDOW,
};
pub use queue::{
    AgentCompletion, AgentTaskOutcome, AgentTaskRequest, AgentWritePayload, CompletionPredicate,
    HumanActivePolicy, DEFAULT_MAX_QUEUE_DEPTH, MAX_AGENT_OUTPUT_BYTES,
};
pub use state_machine::{
    extract_command_word, HumanInputEffects, HumanInterventionState, HumanStateMachine,
    INTERACTIVE_EXIT_CONFIRM_DELAY, MAX_LINE_SHADOW_BYTES,
};
pub use write_coordinator::{
    BoxedSerialWriter, CoordinatorSnapshot, WriteCoordinator, CTRL_CHANNEL_CAPACITY,
    DEFAULT_SERIAL_WRITE_TIMEOUT, HUMAN_CHANNEL_CAPACITY, RX_OBS_BUFFER_MAX_BYTES,
};
