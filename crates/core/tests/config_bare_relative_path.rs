use std::fs;
use std::path::{Path, PathBuf};

use comprism_core::config::{AppConfig, ConfigLoadSource, ConfigStore};
use tempfile::TempDir;

struct CwdGuard(PathBuf);

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

/// Runs in its own isolated integration test binary so mutating process CWD
/// cannot race with any other unit or integration test.
#[test]
fn bare_relative_filename_save_and_reload_succeeds_in_isolated_process() {
    let dir = TempDir::new().expect("create tempdir");
    let original_cwd = std::env::current_dir().expect("capture cwd");

    std::env::set_current_dir(dir.path()).expect("switch cwd to tempdir");
    // Declared after `dir` so CWD is restored before `TempDir::drop` deletes the directory.
    let _cwd_guard = CwdGuard(original_cwd);

    let bare_path = PathBuf::from("bare_config.json");
    assert_eq!(bare_path.parent(), Some(Path::new("")));

    let store = ConfigStore::new(&bare_path);
    let initial = AppConfig::default();
    store
        .save(&initial)
        .expect("save initial config to bare relative filename");

    let updated = AppConfig {
        api_bind_port: 4042,
        ..AppConfig::default()
    };
    store
        .save(&updated)
        .expect("atomically overwrite bare relative filename");

    let loaded = store
        .load_or_default()
        .expect("reload bare relative filename");
    assert_eq!(loaded.source, ConfigLoadSource::Loaded);
    assert_eq!(loaded.config, updated);

    let entries: Vec<PathBuf> = fs::read_dir(dir.path())
        .expect("read tempdir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    assert_eq!(entries, vec![dir.path().join(&bare_path)]);
}
