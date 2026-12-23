//! Configuration schema, semantic validation, and atomic persistence.

pub mod model;
pub mod store;

pub use model::{
    AppConfig, BoardConfig, BoardId, BufferPolicy, CoordinatorPolicy, DataBits, FlowControl,
    Parity, SerialParams, StopBits, ThemeMode, UiConfig, WindowBounds, DEFAULT_API_BIND_HOST,
    DEFAULT_API_BIND_PORT, MIN_USER_PORT, SCHEMA_VERSION,
};
pub use store::{
    resolve_config_path_with, resolve_default_config_path, ConfigLoadResult, ConfigLoadSource,
    ConfigStore, APP_DIR_NAME, CONFIG_ENV_VAR, CONFIG_FILE_NAME, PORTABLE_FLAG_NAME,
};
