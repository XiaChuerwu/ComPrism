use std::path::Path;

#[cfg(windows)]
const AUTOSTART_RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(windows)]
const AUTOSTART_VALUE_NAME: &str = "ComPrism";
#[cfg(windows)]
const ENVIRONMENT_SUBKEY: &str = "Environment";
#[cfg(windows)]
const PATH_VALUE_NAME: &str = "Path";

/// Formats the Windows `HKCU\...\Run` command line used for silent tray autostart.
#[must_use]
pub fn format_autostart_command(exe_path: &Path) -> String {
    format!("\"{}\" --minimized", exe_path.display())
}

/// Normalizes a single Windows `PATH` entry for case-insensitive comparison.
#[must_use]
pub fn normalize_path_entry(entry: &str) -> String {
    let trimmed = entry.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim();

    if unquoted.is_empty() {
        return String::new();
    }

    let mut normalized = unquoted.replace('/', "\\");
    while normalized.ends_with('\\') && !is_drive_root(&normalized) && normalized.len() > 1 {
        normalized.pop();
    }
    normalized
}

fn is_drive_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

/// Returns `true` when `dir` is already present in a semicolon-delimited Windows `PATH` value.
#[must_use]
pub fn path_list_contains_dir(path_env: &str, dir: &Path) -> bool {
    let target = normalize_path_entry(&dir.to_string_lossy());
    if target.is_empty() {
        return false;
    }

    path_env.split(';').any(|segment| {
        let candidate = normalize_path_entry(segment);
        !candidate.is_empty() && candidate.eq_ignore_ascii_case(&target)
    })
}

/// Idempotently appends `dir` to a semicolon-delimited Windows `PATH` string.
///
/// Returns `(updated_path, changed)`. When `dir` is already present (case-insensitively),
/// returns the original string untouched with `changed = false`.
#[must_use]
pub fn append_dir_to_path_list(path_env: &str, dir: &Path) -> (String, bool) {
    let normalized_dir = normalize_path_entry(&dir.to_string_lossy());
    if normalized_dir.is_empty() {
        return (path_env.to_string(), false);
    }

    if path_list_contains_dir(path_env, dir) {
        return (path_env.to_string(), false);
    }

    let trimmed = path_env.trim();
    if trimmed.is_empty() {
        return (normalized_dir, true);
    }

    let base = trimmed.trim_end_matches(';');
    if base.is_empty() {
        (normalized_dir, true)
    } else {
        (format!("{base};{normalized_dir}"), true)
    }
}

/// Returns `true` if `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\ComPrism` exists.
#[cfg(windows)]
#[must_use]
pub fn is_autostart_enabled() -> bool {
    read_hkcu_string_value(AUTOSTART_RUN_SUBKEY, AUTOSTART_VALUE_NAME)
        .ok()
        .flatten()
        .is_some_and(|(val, _)| !val.trim().is_empty())
}

#[cfg(not(windows))]
#[must_use]
pub fn is_autostart_enabled() -> bool {
    false
}

/// Writes or removes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\ComPrism`
/// pointing to `"<current_exe>" --minimized`.
#[cfg(windows)]
pub fn sync_autostart(enabled: bool) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::REG_SZ;

    if enabled {
        let exe_path = std::env::current_exe()
            .map_err(|err| format!("failed to resolve current executable path: {err}"))?;
        let command = format_autostart_command(&exe_path);
        write_hkcu_string_value(AUTOSTART_RUN_SUBKEY, AUTOSTART_VALUE_NAME, &command, REG_SZ)
    } else {
        delete_hkcu_value(AUTOSTART_RUN_SUBKEY, AUTOSTART_VALUE_NAME)
    }
}

#[cfg(not(windows))]
pub fn sync_autostart(_enabled: bool) -> Result<(), String> {
    Ok(())
}

/// Returns `true` if `dir` is listed in `HKCU\Environment\Path`.
#[cfg(windows)]
#[must_use]
pub fn is_dir_in_user_path(dir: &Path) -> bool {
    read_hkcu_string_value(ENVIRONMENT_SUBKEY, PATH_VALUE_NAME)
        .ok()
        .flatten()
        .is_some_and(|(path_val, _)| path_list_contains_dir(&path_val, dir))
}

#[cfg(not(windows))]
#[must_use]
pub fn is_dir_in_user_path(_dir: &Path) -> bool {
    false
}

/// Idempotently adds `dir` to `HKCU\Environment\Path`, preserving `REG_EXPAND_SZ`/`REG_SZ`
/// and broadcasting `WM_SETTINGCHANGE` for `"Environment"`.
///
/// Returns `Ok(true)` if the registry value was modified, or `Ok(false)` if already present.
#[cfg(windows)]
pub fn add_dir_to_user_path(dir: &Path) -> Result<bool, String> {
    use windows_sys::Win32::System::Registry::{REG_EXPAND_SZ, REG_SZ};

    let existing = read_hkcu_string_value(ENVIRONMENT_SUBKEY, PATH_VALUE_NAME)?;
    let (current_path, reg_type) = match existing {
        Some((val, ty)) if ty == REG_SZ || ty == REG_EXPAND_SZ => (val, ty),
        Some((val, _)) => (val, REG_EXPAND_SZ),
        None => (String::new(), REG_EXPAND_SZ),
    };

    let (next_path, changed) = append_dir_to_path_list(&current_path, dir);
    if !changed {
        return Ok(false);
    }

    write_hkcu_string_value(ENVIRONMENT_SUBKEY, PATH_VALUE_NAME, &next_path, reg_type)?;
    broadcast_environment_change();
    Ok(true)
}

#[cfg(not(windows))]
pub fn add_dir_to_user_path(_dir: &Path) -> Result<bool, String> {
    Ok(false)
}

#[cfg(windows)]
fn read_hkcu_string_value(subkey: &str, value_name: &str) -> Result<Option<(String, u32)>, String> {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        REG_EXPAND_SZ, REG_SZ,
    };

    let subkey_w = wide_null(subkey);
    let value_w = wide_null(value_name);
    let mut hkey: HKEY = null_mut();

    // SAFETY: `subkey_w` is NUL-terminated UTF-16 and `hkey` is closed before returning.
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if open_status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if open_status != ERROR_SUCCESS {
        return Err(format!(
            "RegOpenKeyExW(HKCU\\{subkey}) failed with Win32 error {open_status}"
        ));
    }

    let mut reg_type: u32 = 0;
    let mut byte_len: u32 = 0;

    // SAFETY: Querying required buffer size with null data pointer.
    let size_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_w.as_ptr(),
            null_mut(),
            &mut reg_type,
            null_mut(),
            &mut byte_len,
        )
    };
    if size_status == ERROR_FILE_NOT_FOUND {
        unsafe {
            RegCloseKey(hkey);
        }
        return Ok(None);
    }
    if size_status != ERROR_SUCCESS {
        unsafe {
            RegCloseKey(hkey);
        }
        return Err(format!(
            "RegQueryValueExW(HKCU\\{subkey}\\{value_name}) size query failed with Win32 error {size_status}"
        ));
    }
    if reg_type != REG_SZ && reg_type != REG_EXPAND_SZ {
        unsafe {
            RegCloseKey(hkey);
        }
        return Ok(None);
    }

    let units = (byte_len as usize).div_ceil(2).max(1);
    let mut buf = vec![0u16; units];
    let mut actual_len = (buf.len() * 2) as u32;

    // SAFETY: `buf` has space for `actual_len` bytes.
    let read_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_w.as_ptr(),
            null_mut(),
            &mut reg_type,
            buf.as_mut_ptr().cast(),
            &mut actual_len,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }

    if read_status != ERROR_SUCCESS {
        return Err(format!(
            "RegQueryValueExW(HKCU\\{subkey}\\{value_name}) failed with Win32 error {read_status}"
        ));
    }

    let valid_units = ((actual_len as usize) / 2).min(buf.len());
    let slice = &buf[..valid_units];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    Ok(Some((String::from_utf16_lossy(&slice[..end]), reg_type)))
}

#[cfg(windows)]
fn write_hkcu_string_value(
    subkey: &str,
    value_name: &str,
    value: &str,
    reg_type: u32,
) -> Result<(), String> {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE,
    };

    let subkey_w = wide_null(subkey);
    let value_name_w = wide_null(value_name);
    let data_w = wide_null(value);
    let mut hkey: HKEY = null_mut();

    // SAFETY: `subkey_w` is NUL-terminated UTF-16 and `hkey` is closed before returning.
    let mut status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        // SAFETY: Creating missing HKCU subkey when absent.
        status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr(), &mut hkey) };
    }
    if status != ERROR_SUCCESS {
        return Err(format!(
            "failed to open or create HKCU\\{subkey} (Win32 error {status})"
        ));
    }

    let byte_len = (data_w.len() * std::mem::size_of::<u16>()) as u32;
    // SAFETY: `data_w` is a valid NUL-terminated UTF-16 buffer of `byte_len` bytes.
    let set_status = unsafe {
        RegSetValueExW(
            hkey,
            value_name_w.as_ptr(),
            0,
            reg_type,
            data_w.as_ptr().cast(),
            byte_len,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }

    if set_status != ERROR_SUCCESS {
        return Err(format!(
            "RegSetValueExW(HKCU\\{subkey}\\{value_name}) failed with Win32 error {set_status}"
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn delete_hkcu_value(subkey: &str, value_name: &str) -> Result<(), String> {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    };

    let subkey_w = wide_null(subkey);
    let value_name_w = wide_null(value_name);
    let mut hkey: HKEY = null_mut();

    // SAFETY: `subkey_w` is NUL-terminated UTF-16 and `hkey` is closed before returning.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if status != ERROR_SUCCESS {
        return Err(format!(
            "RegOpenKeyExW(HKCU\\{subkey}) failed with Win32 error {status}"
        ));
    }

    // SAFETY: `hkey` is open with `KEY_SET_VALUE` and `value_name_w` is NUL-terminated.
    let del_status = unsafe { RegDeleteValueW(hkey, value_name_w.as_ptr()) };
    unsafe {
        RegCloseKey(hkey);
    }

    if del_status == ERROR_SUCCESS || del_status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!(
            "RegDeleteValueW(HKCU\\{subkey}\\{value_name}) failed with Win32 error {del_status}"
        ))
    }
}

#[cfg(windows)]
fn broadcast_environment_change() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };

    let env_w = wide_null("Environment");
    let mut result: usize = 0;

    // SAFETY: `env_w` is a NUL-terminated UTF-16 string alive for the duration of
    // `SendMessageTimeoutW`, and `SMTO_ABORTIFHUNG` prevents hung windows from blocking.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env_w.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5_000,
            &mut result,
        );
    }
}

#[cfg(windows)]
fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn formats_autostart_command_with_quotes_and_minimized_flag() {
        let exe = PathBuf::from(r"C:\Program Files\ComPrism\comprism.exe");
        assert_eq!(
            format_autostart_command(&exe),
            r#""C:\Program Files\ComPrism\comprism.exe" --minimized"#
        );
    }

    #[test]
    fn normalizes_and_deduplicates_windows_path_entries() {
        assert_eq!(
            normalize_path_entry(r#" "C:\Tools\ComPrism\" "#),
            r"C:\Tools\ComPrism"
        );
        assert_eq!(normalize_path_entry(r"C:\"), r"C:\");
        assert_eq!(normalize_path_entry("   "), "");

        let existing = r#"C:\Windows\System32;"C:\Tools\ComPrism\";D:\Bin"#;
        assert!(path_list_contains_dir(
            existing,
            Path::new(r"c:\tools\comprism")
        ));
        assert!(path_list_contains_dir(
            existing,
            Path::new(r"C:/Tools/ComPrism/")
        ));
        assert!(!path_list_contains_dir(
            existing,
            Path::new(r"C:\Tools\ComPrism2")
        ));
    }

    #[test]
    fn appends_dir_to_path_idempotently() {
        let dir = Path::new(r"C:\Users\Dev\AppData\Local\ComPrism\");

        // Empty PATH
        assert_eq!(
            append_dir_to_path_list("", dir),
            (r"C:\Users\Dev\AppData\Local\ComPrism".to_string(), true)
        );

        // Trailing semicolon cleanup
        assert_eq!(
            append_dir_to_path_list(r"C:\Bin;", dir),
            (
                r"C:\Bin;C:\Users\Dev\AppData\Local\ComPrism".to_string(),
                true
            )
        );

        // Already present (case-insensitive) -> unchanged
        let already = r"C:\Bin;c:\users\dev\appdata\local\comprism;D:\Other";
        assert_eq!(
            append_dir_to_path_list(already, dir),
            (already.to_string(), false)
        );
    }
}
