use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::warn;
use uuid::Uuid;

use crate::config::model::AppConfig;
use crate::error::CoreError;

/// Environment variable overriding the configuration file path.
pub const CONFIG_ENV_VAR: &str = "COMPRISM_CONFIG";

/// Default configuration file name.
pub const CONFIG_FILE_NAME: &str = "config.json";

/// Marker file next to the executable enabling portable mode.
pub const PORTABLE_FLAG_NAME: &str = "portable.flag";

/// Application subdirectory name inside `%APPDATA%`.
pub const APP_DIR_NAME: &str = "ComPrism";

/// Origin of a loaded configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigLoadSource {
    /// Loaded and validated cleanly from disk.
    Loaded,
    /// Config file did not exist yet; default configuration returned.
    DefaultNew,
    /// Existing config file was corrupt or invalid; backed up and replaced in-memory with defaults.
    RecoveredFromCorrupt {
        backup_path: Option<PathBuf>,
        reason: String,
    },
}

/// Result returned by [`ConfigStore::load_or_default`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLoadResult {
    pub config: AppConfig,
    pub source: ConfigLoadSource,
}

/// Pure, testable configuration path resolver.
///
/// Resolution priority:
/// 1. `COMPRISM_CONFIG` environment variable override (when non-empty after trimming).
/// 2. `<exe_dir>/config.json` when `<exe_dir>/portable.flag` OR `<exe_dir>/config.json` exists.
/// 3. `<appdata_dir>/ComPrism/config.json`.
pub fn resolve_config_path_with(
    env_override: Option<&OsStr>,
    exe_dir: Option<&Path>,
    appdata_dir: Option<&Path>,
) -> Result<PathBuf, CoreError> {
    if let Some(raw_override) = env_override {
        if let Some(utf8) = raw_override.to_str() {
            let trimmed = utf8.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed));
            }
        } else if !raw_override.is_empty() {
            return Ok(PathBuf::from(raw_override));
        }
    }

    if let Some(dir) = exe_dir {
        if is_non_blank_path(dir) {
            let portable_flag = dir.join(PORTABLE_FLAG_NAME);
            let local_config = dir.join(CONFIG_FILE_NAME);
            if portable_flag.exists() || local_config.exists() {
                return Ok(local_config);
            }
        }
    }

    if let Some(dir) = appdata_dir {
        if is_non_blank_path(dir) {
            return Ok(dir.join(APP_DIR_NAME).join(CONFIG_FILE_NAME));
        }
    }

    Err(CoreError::ConfigIo {
        path: None,
        message: "unable to resolve configuration path (no COMPRISM_CONFIG, portable directory, or APPDATA directory available)".to_string(),
        source: None,
    })
}

fn is_non_blank_path(path: &Path) -> bool {
    match path.to_str() {
        Some(s) => !s.trim().is_empty(),
        None => !path.as_os_str().is_empty(),
    }
}

/// Resolves the default runtime configuration path using the process environment.
pub fn resolve_default_config_path() -> Result<PathBuf, CoreError> {
    let env_override = std::env::var_os(CONFIG_ENV_VAR);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let appdata_dir = resolve_os_config_base_dir();

    resolve_config_path_with(
        env_override.as_deref(),
        exe_dir.as_deref(),
        appdata_dir.as_deref(),
    )
}

#[cfg(windows)]
fn resolve_os_config_base_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(not(windows))]
fn resolve_os_config_base_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config"))
}

/// Atomic JSON configuration store backed by a single file path.
#[derive(Debug, Clone)]
pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    /// Creates a store targeting an explicit file path.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Creates a store using the default ComPrism path resolution priority.
    pub fn from_default_path() -> Result<Self, CoreError> {
        let path = resolve_default_config_path()?;
        Ok(Self { path })
    }

    /// Returns the underlying configuration file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads and validates the configuration from disk.
    ///
    /// - If the file does not exist, returns [`ConfigLoadSource::DefaultNew`] with defaults.
    /// - If the file contains invalid JSON or fails semantic validation, backs it up to
    ///   `<filename>.corrupt.<timestamp>.bak` and returns defaults with
    ///   [`ConfigLoadSource::RecoveredFromCorrupt`].
    pub fn load_or_default(&self) -> Result<ConfigLoadResult, CoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(content) => content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(ConfigLoadResult {
                    config: AppConfig::default(),
                    source: ConfigLoadSource::DefaultNew,
                });
            }
            Err(err) => {
                return Err(CoreError::ConfigIo {
                    path: Some(self.path.clone()),
                    message: "failed to read config file".to_string(),
                    source: Some(err),
                });
            }
        };

        let raw = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(err) => {
                return Ok(recover_from_corrupt(
                    &self.path,
                    format!("config file is not valid UTF-8: {err}"),
                ));
            }
        };

        let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw);

        let parse_and_validate = serde_json::from_str::<AppConfig>(content)
            .map_err(|err| CoreError::ConfigParse {
                path: self.path.clone(),
                source: err,
            })
            .and_then(|cfg| {
                cfg.validate()?;
                Ok(cfg)
            });

        match parse_and_validate {
            Ok(config) => Ok(ConfigLoadResult {
                config,
                source: ConfigLoadSource::Loaded,
            }),
            Err(err) => Ok(recover_from_corrupt(&self.path, err.to_string())),
        }
    }

    /// Validates and atomically persists the configuration to disk.
    ///
    /// Writes pretty JSON into a unique temporary file in the same directory, flushes and
    /// fsyncs it (`sync_all`), closes the file handle, and atomically replaces the target
    /// file (`MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` on Windows).
    pub fn save(&self, config: &AppConfig) -> Result<(), CoreError> {
        config.validate()?;
        ensure_parent_dir(&self.path)?;

        let mut payload =
            serde_json::to_string_pretty(config).map_err(|err| CoreError::ConfigIo {
                path: Some(self.path.clone()),
                message: format!("failed to serialize config: {err}"),
                source: None,
            })?;
        payload.push('\n');

        let tmp_path = build_temp_path(&self.path);
        let mut temp_guard = TempFileGuard::new(tmp_path.clone());

        {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
                .map_err(|err| CoreError::ConfigIo {
                    path: Some(tmp_path.clone()),
                    message: "failed to create temporary config file".to_string(),
                    source: Some(err),
                })?;

            file.write_all(payload.as_bytes())
                .map_err(|err| CoreError::ConfigIo {
                    path: Some(tmp_path.clone()),
                    message: "failed to write temporary config file".to_string(),
                    source: Some(err),
                })?;

            file.flush().map_err(|err| CoreError::ConfigIo {
                path: Some(tmp_path.clone()),
                message: "failed to flush temporary config file".to_string(),
                source: Some(err),
            })?;

            file.sync_all().map_err(|err| CoreError::ConfigIo {
                path: Some(tmp_path.clone()),
                message: "failed to sync temporary config file to disk".to_string(),
                source: Some(err),
            })?;
        }

        atomic_replace_file(&tmp_path, &self.path).map_err(|err| CoreError::ConfigIo {
            path: Some(self.path.clone()),
            message: "failed to atomically replace config file".to_string(),
            source: Some(err),
        })?;

        temp_guard.disarm();
        Ok(())
    }
}

fn ensure_parent_dir(path: &Path) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| CoreError::ConfigIo {
                path: Some(parent.to_path_buf()),
                message: "failed to create config parent directory".to_string(),
                source: Some(err),
            })?;
        }
    }
    Ok(())
}

fn recover_from_corrupt(path: &Path, reason: String) -> ConfigLoadResult {
    let backup_path = backup_corrupt_file(path);
    warn!(
        path = %path.display(),
        backup_path = ?backup_path,
        reason = %reason,
        "recovered from invalid or corrupt configuration file"
    );
    ConfigLoadResult {
        config: AppConfig::default(),
        source: ConfigLoadSource::RecoveredFromCorrupt {
            backup_path,
            reason,
        },
    }
}

fn build_temp_path(target: &Path) -> PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(CONFIG_FILE_NAME);
    let pid = std::process::id();
    let nonce = Uuid::new_v4().simple();
    parent.join(format!("{file_name}.tmp.{pid}.{nonce}"))
}

fn backup_corrupt_file(path: &Path) -> Option<PathBuf> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(CONFIG_FILE_NAME);
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);

    let candidate = parent.join(format!("{file_name}.corrupt.{timestamp_ms}.bak"));
    let backup_path = if candidate.exists() {
        let nonce = Uuid::new_v4().simple();
        parent.join(format!("{file_name}.corrupt.{timestamp_ms}.{nonce}.bak"))
    } else {
        candidate
    };

    if fs::rename(path, &backup_path).is_ok() {
        return Some(backup_path);
    }

    if fs::copy(path, &backup_path).is_ok() {
        let _ = fs::remove_file(path);
        return Some(backup_path);
    }

    None
}

#[cfg(windows)]
fn atomic_replace_file(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;

    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    const MAX_ATTEMPTS: usize = 3;
    const RETRY_DELAY: Duration = Duration::from_millis(15);
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;

    let src_wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_wide: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    for attempt in 0..MAX_ATTEMPTS {
        // SAFETY: `src_wide` and `dst_wide` are valid, NUL-terminated UTF-16 buffers that remain
        // alive for the entire duration of the `MoveFileExW` call.
        let result = unsafe {
            MoveFileExW(
                src_wide.as_ptr(),
                dst_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };

        if result != 0 {
            return Ok(());
        }

        let err = io::Error::last_os_error();
        let is_transient_lock = err.kind() == io::ErrorKind::PermissionDenied
            || matches!(
                err.raw_os_error(),
                Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
            );
        if is_transient_lock && attempt + 1 < MAX_ATTEMPTS {
            std::thread::sleep(RETRY_DELAY);
            continue;
        }
        return Err(err);
    }

    Err(io::Error::other("atomic replace retry loop exhausted"))
}

#[cfg(not(windows))]
fn atomic_replace_file(src: &Path, dst: &Path) -> io::Result<()> {
    fs::rename(src, dst)
}

struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;
    use crate::config::model::{BoardConfig, ThemeMode, WindowBounds, SCHEMA_VERSION};

    fn make_valid_board(alias: &str, port_name: &str, tcp_port: u16) -> BoardConfig {
        BoardConfig::new(alias, port_name, tcp_port)
    }

    #[test]
    fn default_config_is_valid_and_round_trips() {
        let dir = TempDir::new().expect("create tempdir");
        let cfg_path = dir.path().join("nested").join("config.json");
        let store = ConfigStore::new(&cfg_path);

        let initial = store.load_or_default().expect("load missing config");
        assert_eq!(initial.source, ConfigLoadSource::DefaultNew);
        assert_eq!(initial.config, AppConfig::default());
        assert_eq!(initial.config.schema_version, SCHEMA_VERSION);
        assert_eq!(initial.config.api_bind_port, 4000);
        assert_eq!(initial.config.api_bind_addr(), "127.0.0.1:4000");

        let mut updated = initial.config;
        updated.ui.theme = ThemeMode::Dark;
        updated.ui.autostart = true;
        updated.ui.window_bounds = Some(WindowBounds {
            x: 120,
            y: 80,
            width: 1080,
            height: 700,
        });
        updated
            .boards
            .push(make_valid_board("RV1106-Main", "COM3", 4001));

        store.save(&updated).expect("save valid config");

        let reloaded = store.load_or_default().expect("reload saved config");
        assert_eq!(reloaded.source, ConfigLoadSource::Loaded);
        assert_eq!(reloaded.config, updated);
    }

    #[test]
    fn path_resolution_priority_env_portable_appdata() {
        let dir = TempDir::new().expect("create tempdir");
        let exe_dir = dir.path().join("bin");
        let appdata_dir = dir.path().join("appdata");
        fs::create_dir_all(&exe_dir).expect("create exe_dir");
        fs::create_dir_all(&appdata_dir).expect("create appdata_dir");

        // 1. Default falls back to <appdata>/ComPrism/config.json
        let resolved =
            resolve_config_path_with(None, Some(&exe_dir), Some(&appdata_dir)).expect("appdata");
        assert_eq!(resolved, appdata_dir.join("ComPrism").join("config.json"));

        // Blank env override is ignored and still falls back properly.
        let resolved =
            resolve_config_path_with(Some(OsStr::new("   ")), Some(&exe_dir), Some(&appdata_dir))
                .expect("blank env fallback");
        assert_eq!(resolved, appdata_dir.join("ComPrism").join("config.json"));

        // 2a. portable.flag next to exe selects <exe_dir>/config.json
        fs::write(exe_dir.join(PORTABLE_FLAG_NAME), b"").expect("write portable.flag");
        let resolved =
            resolve_config_path_with(None, Some(&exe_dir), Some(&appdata_dir)).expect("portable");
        assert_eq!(resolved, exe_dir.join(CONFIG_FILE_NAME));
        fs::remove_file(exe_dir.join(PORTABLE_FLAG_NAME)).expect("remove portable.flag");

        // 2b. Existing config.json next to exe also selects <exe_dir>/config.json
        fs::write(exe_dir.join(CONFIG_FILE_NAME), b"{}").expect("write local config.json");
        let resolved =
            resolve_config_path_with(None, Some(&exe_dir), Some(&appdata_dir)).expect("local cfg");
        assert_eq!(resolved, exe_dir.join(CONFIG_FILE_NAME));

        // 3. COMPRISM_CONFIG env override beats portable/local config and appdata
        // Surrounding spaces are trimmed when valid UTF-8.
        let override_path = dir.path().join("custom").join("override.json");
        let padded_override = format!("  {}  ", override_path.display());
        let resolved = resolve_config_path_with(
            Some(OsStr::new(&padded_override)),
            Some(&exe_dir),
            Some(&appdata_dir),
        )
        .expect("env override");
        assert_eq!(resolved, override_path);

        // 4. Whitespace-only appdata_dir is rejected consistently
        let err = resolve_config_path_with(None, None, Some(Path::new("   ")))
            .expect_err("whitespace-only appdata_dir must error");
        assert!(matches!(err, CoreError::ConfigIo { .. }));

        // 5. Error when nothing can resolve a path
        let err = resolve_config_path_with(None, None, None).expect_err("must error");
        assert!(matches!(err, CoreError::ConfigIo { .. }));
    }

    #[test]
    fn atomic_save_overwrites_existing_with_zero_leftover_temp_files() {
        let dir = TempDir::new().expect("create tempdir");
        let cfg_path = dir.path().join("config.json");
        let store = ConfigStore::new(&cfg_path);

        let mut v1 = AppConfig::default();
        v1.boards.push(make_valid_board("Board-A", "COM3", 4001));
        store.save(&v1).expect("save v1");

        let mut v2 = v1.clone();
        v2.api_bind_port = 4100;
        v2.boards.push(make_valid_board("Board-B", "COM4", 4002));
        store.save(&v2).expect("overwrite with v2");

        let loaded = store.load_or_default().expect("reload v2");
        assert_eq!(loaded.source, ConfigLoadSource::Loaded);
        assert_eq!(loaded.config, v2);

        let entries: Vec<PathBuf> = fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        assert_eq!(entries, vec![cfg_path]);
    }

    #[test]
    fn corrupt_json_is_backed_up_and_recovers_to_default() {
        let dir = TempDir::new().expect("create tempdir");
        let cfg_path = dir.path().join("config.json");
        fs::write(&cfg_path, "{ not valid json !!!").expect("write corrupt file");

        let store = ConfigStore::new(&cfg_path);
        let result = store
            .load_or_default()
            .expect("recover gracefully from corrupt json");
        assert_eq!(result.config, AppConfig::default());

        match result.source {
            ConfigLoadSource::RecoveredFromCorrupt {
                backup_path,
                reason,
            } => {
                assert!(!reason.is_empty());
                let backup = backup_path.expect("backup path created");
                assert!(backup.exists());
                let backup_name = backup
                    .file_name()
                    .and_then(|n| n.to_str())
                    .expect("utf8 backup name");
                assert!(backup_name.starts_with("config.json.corrupt."));
                assert!(backup_name.ends_with(".bak"));
                assert_eq!(
                    fs::read_to_string(&backup).expect("read backup"),
                    "{ not valid json !!!"
                );
            }
            other => panic!("expected RecoveredFromCorrupt, got {other:?}"),
        }
    }

    #[test]
    fn semantically_invalid_config_on_disk_is_backed_up_and_recovers() {
        let dir = TempDir::new().expect("create tempdir");
        let cfg_path = dir.path().join("config.json");

        let invalid = AppConfig {
            api_bind_port: 80, // invalid (< 1024)
            ..AppConfig::default()
        };
        let serialized = serde_json::to_string_pretty(&invalid).expect("serialize");
        fs::write(&cfg_path, &serialized).expect("write invalid config");

        let store = ConfigStore::new(&cfg_path);
        let result = store
            .load_or_default()
            .expect("recover gracefully from invalid config");
        assert_eq!(result.config, AppConfig::default());

        match result.source {
            ConfigLoadSource::RecoveredFromCorrupt {
                backup_path,
                reason,
            } => {
                assert!(reason.contains("api_bind_port"));
                let backup = backup_path.expect("backup created");
                assert!(backup.exists());
            }
            other => panic!("expected RecoveredFromCorrupt, got {other:?}"),
        }
    }

    #[test]
    fn validation_rejects_every_invalid_rule() {
        // 1. schema_version == 0 and > SCHEMA_VERSION
        let mut cfg = AppConfig {
            schema_version: 0,
            ..AppConfig::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        cfg.schema_version = SCHEMA_VERSION + 1;
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 2. api_bind_port < 1024
        let mut cfg = AppConfig {
            api_bind_port: 1023,
            ..AppConfig::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 3. buffer policy checks
        cfg = AppConfig::default();
        cfg.buffer.max_lines = 0;
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        cfg = AppConfig::default();
        cfg.buffer.max_bytes = 0;
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        cfg = AppConfig::default();
        cfg.buffer.max_single_line_bytes = 0;
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        cfg = AppConfig::default();
        cfg.buffer.max_bytes = 1024;
        cfg.buffer.max_single_line_bytes = 2048;
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 4. coordinator policy checks
        cfg = AppConfig::default();
        cfg.coordinator.human_idle_timeout_ms = 0;
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        cfg = AppConfig::default();
        cfg.coordinator.default_exec_timeout_ms = 0;
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        cfg = AppConfig::default();
        cfg.coordinator.raw_line_idle_ms = 0;
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 5. window_bounds zero width and zero height
        cfg = AppConfig::default();
        cfg.ui.window_bounds = Some(WindowBounds {
            x: 0,
            y: 0,
            width: 0,
            height: 600,
        });
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        cfg = AppConfig::default();
        cfg.ui.window_bounds = Some(WindowBounds {
            x: 0,
            y: 0,
            width: 800,
            height: 0,
        });
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 6. Board empty, untrimmed, or control-char id
        for bad_id in ["", "   ", " board-1", "board-1 ", "board\n1", "board\0id"] {
            cfg = AppConfig::default();
            let mut b = make_valid_board("Board-1", "COM3", 4001);
            b.id = bad_id.to_string();
            cfg.boards.push(b);
            assert!(
                matches!(cfg.validate(), Err(CoreError::ConfigValidation(_))),
                "expected id '{bad_id:?}' to fail validation"
            );
        }

        // 7. Board duplicate id
        cfg = AppConfig::default();
        let b1 = make_valid_board("Board-1", "COM3", 4001);
        let mut b2 = make_valid_board("Board-2", "COM4", 4002);
        b2.id = b1.id.clone();
        cfg.boards.push(b1);
        cfg.boards.push(b2);
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 8. Board empty, untrimmed, control-char, or slash-containing alias
        for bad_alias in [
            "",
            "   ",
            " Board-1",
            "Board-1 ",
            "Board\t1",
            "Board\n1",
            "RV1106/Main",
            "RV1106\\Main",
        ] {
            cfg = AppConfig::default();
            cfg.boards.push(make_valid_board(bad_alias, "COM3", 4001));
            assert!(
                matches!(cfg.validate(), Err(CoreError::ConfigValidation(_))),
                "expected alias '{bad_alias:?}' to fail validation"
            );
        }

        // 9. Board duplicate alias (case-insensitive)
        cfg = AppConfig::default();
        cfg.boards
            .push(make_valid_board("RV1106-Main", "COM3", 4001));
        cfg.boards
            .push(make_valid_board("rv1106-main", "COM4", 4002));
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 10. Board empty, untrimmed, or control-char port_name
        for bad_port in ["", "  ", " COM3", "COM3 ", "COM3\r", "COM\x073"] {
            cfg = AppConfig::default();
            cfg.boards.push(make_valid_board("Board-1", bad_port, 4001));
            assert!(
                matches!(cfg.validate(), Err(CoreError::ConfigValidation(_))),
                "expected port_name '{bad_port:?}' to fail validation"
            );
        }

        // 11. Board duplicate port_name (case-insensitive)
        cfg = AppConfig::default();
        cfg.boards.push(make_valid_board("Board-1", "COM3", 4001));
        cfg.boards.push(make_valid_board("Board-2", "com3", 4002));
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 12. Board baud_rate == 0
        cfg = AppConfig::default();
        let mut b = make_valid_board("Board-1", "COM3", 4001);
        b.serial.baud_rate = 0;
        cfg.boards.push(b);
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 13. Board tcp_port < 1024
        cfg = AppConfig::default();
        cfg.boards.push(make_valid_board("Board-1", "COM3", 80));
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::ConfigValidation(_))
        ));

        // 14. Board tcp_port conflicts with api_bind_port
        cfg = AppConfig::default();
        cfg.boards
            .push(make_valid_board("Board-1", "COM3", cfg.api_bind_port));
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::PortConflict { port: 4000, .. })
        ));

        // 15. Duplicate tcp_port across boards
        cfg = AppConfig::default();
        cfg.boards.push(make_valid_board("Board-1", "COM3", 4001));
        cfg.boards.push(make_valid_board("Board-2", "COM4", 4001));
        assert!(matches!(
            cfg.validate(),
            Err(CoreError::PortConflict { port: 4001, .. })
        ));
    }

    #[test]
    fn save_refuses_invalid_config_without_writing_file() {
        let dir = TempDir::new().expect("create tempdir");
        let cfg_path = dir.path().join("config.json");
        let store = ConfigStore::new(&cfg_path);

        let mut invalid = AppConfig::default();
        invalid
            .boards
            .push(make_valid_board("Board-1", "COM3", 4000));
        let err = store.save(&invalid).expect_err("save must reject invalid");
        assert!(matches!(err, CoreError::PortConflict { port: 4000, .. }));
        assert!(!cfg_path.exists());
    }

    #[test]
    fn non_utf8_corrupt_file_is_backed_up_and_recovers_to_default() {
        let dir = TempDir::new().expect("create tempdir");
        let cfg_path = dir.path().join("config.json");
        let invalid_bytes: &[u8] = &[0xFF, 0xFE, 0x00, 0x80, 0xC0, 0xAF];
        fs::write(&cfg_path, invalid_bytes).expect("write invalid utf8 bytes");

        let store = ConfigStore::new(&cfg_path);
        let result = store
            .load_or_default()
            .expect("recover gracefully from non-utf8 bytes");
        assert_eq!(result.config, AppConfig::default());

        match result.source {
            ConfigLoadSource::RecoveredFromCorrupt {
                backup_path,
                reason,
            } => {
                assert!(reason.contains("UTF-8"));
                let backup = backup_path.expect("backup path created");
                assert!(backup.exists());
                assert_eq!(fs::read(&backup).expect("read backup bytes"), invalid_bytes);
            }
            other => panic!("expected RecoveredFromCorrupt, got {other:?}"),
        }
    }

    #[test]
    fn valid_utf8_bom_config_loads_cleanly() {
        let dir = TempDir::new().expect("create tempdir");
        let cfg_path = dir.path().join("config.json");

        let expected = AppConfig {
            api_bind_port: 4050,
            boards: vec![make_valid_board("RV1106-BOM", "COM5", 4051)],
            ..AppConfig::default()
        };

        let json = serde_json::to_string_pretty(&expected).expect("serialize");
        let mut with_bom = Vec::with_capacity(3 + json.len());
        with_bom.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        with_bom.extend_from_slice(json.as_bytes());
        fs::write(&cfg_path, with_bom).expect("write bom config");

        let store = ConfigStore::new(&cfg_path);
        let loaded = store
            .load_or_default()
            .expect("load valid UTF-8 BOM config");
        assert_eq!(loaded.source, ConfigLoadSource::Loaded);
        assert_eq!(loaded.config, expected);
    }

    #[test]
    fn coordinator_interactive_keywords_validation_rejects_invalid_entries() {
        let invalid_lists: &[&[&str]] = &[
            &[""],
            &[" vi"],
            &["vi "],
            &["vi top"],
            &["top\t"],
            &["top\n"],
            &["less\x00"],
            &["vi", "VI"],
            &["top", "Top"],
        ];

        for keywords in invalid_lists {
            let mut cfg = AppConfig::default();
            cfg.coordinator.interactive_keywords =
                keywords.iter().map(|s| (*s).to_string()).collect();
            assert!(
                matches!(cfg.validate(), Err(CoreError::ConfigValidation(_))),
                "expected interactive_keywords {keywords:?} to fail validation"
            );
        }
    }

    #[test]
    fn bare_relative_filename_parent_guard_and_temp_path_are_safe() {
        let bare = Path::new("bare_config.json");
        assert_eq!(bare.parent(), Some(Path::new("")));
        ensure_parent_dir(bare).expect("empty parent should be a no-op");

        let tmp = build_temp_path(bare);
        assert_eq!(tmp.parent(), Some(Path::new("")));
        let tmp_name = tmp
            .file_name()
            .and_then(|n| n.to_str())
            .expect("utf8 temp filename");
        assert!(tmp_name.starts_with("bare_config.json.tmp."));
    }
}
