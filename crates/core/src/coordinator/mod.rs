//! Human-first write coordination, interactive app guard, and bounded FIFO
//! multi-agent task scheduling.

pub mod interactive_guard;
pub mod queue;
pub mod state_machine;
pub mod write_coordinator;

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
