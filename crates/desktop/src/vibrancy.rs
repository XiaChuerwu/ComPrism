use comprism_core::config::ThemeMode;
use tauri::WebviewWindow;
use tracing::{debug, warn};

/// Minimum Windows build number corresponding to Windows 11 (21H2+).
pub const WIN11_MIN_BUILD: u32 = 22_000;

/// Parses a Windows registry `CurrentBuildNumber` string into an integer build.
#[must_use]
pub fn parse_build_number(raw: &str) -> Option<u32> {
    raw.trim().parse::<u32>().ok()
}

/// Returns `true` when the Windows build number supports Windows 11 Mica.
#[must_use]
pub const fn is_windows_11_build(build_number: u32) -> bool {
    build_number >= WIN11_MIN_BUILD
}

/// Resolves whether dark mode should be used for a given [`ThemeMode`] and
/// current OS dark-mode preference.
#[must_use]
pub const fn resolve_is_dark(theme: ThemeMode, system_uses_dark: bool) -> bool {
    match theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => system_uses_dark,
    }
}

/// Light-mode Acrylic RGBA tint for Windows 10 and Windows 11 Mica fallback
/// (bright, clean translucent backdrop behind sidebar/header).
pub const ACRYLIC_TINT_LIGHT: (u8, u8, u8, u8) = (243, 243, 247, 210);

/// Dark-mode Acrylic RGBA tint for Windows 10 and Windows 11 Mica fallback.
pub const ACRYLIC_TINT_DARK: (u8, u8, u8, u8) = (22, 22, 26, 215);

/// Returns the Acrylic RGBA tint for the resolved light/dark mode.
#[must_use]
pub const fn acrylic_tint(is_dark: bool) -> (u8, u8, u8, u8) {
    if is_dark {
        ACRYLIC_TINT_DARK
    } else {
        ACRYLIC_TINT_LIGHT
    }
}

/// Applies native Windows Mica on Windows 11 (`build >= 22000`, falling back to
/// Acrylic if Mica fails) and Acrylic on Windows 10 (`build < 22000`).
/// Always degrades cleanly without panicking when DWM transparency is disabled.
#[cfg(windows)]
pub fn apply_window_material(window: &WebviewWindow, theme: ThemeMode) {
    let is_dark = resolve_is_dark(theme, detect_system_dark_mode());
    let build = detect_windows_build_number();
    let tint = acrylic_tint(is_dark);

    // Synchronize the native Win32 DWM immersive dark-mode attribute first so
    // Windows 11 dark/light backdrop switches cleanly at runtime.
    let target_theme = if is_dark {
        tauri::Theme::Dark
    } else {
        tauri::Theme::Light
    };
    if let Err(err) = window.set_theme(Some(target_theme)) {
        debug!(
            ?build,
            is_dark,
            error = %err,
            "failed to update native window theme before applying backdrop material"
        );
    }

    if build.is_some_and(is_windows_11_build) {
        match window_vibrancy::apply_mica(window, Some(is_dark)) {
            Ok(()) => {
                debug!(?build, is_dark, "applied Windows 11 Mica material");
                return;
            }
            Err(err) => {
                warn!(
                    ?build,
                    is_dark,
                    error = %err,
                    "apply_mica failed on Windows 11; falling back to Acrylic material"
                );
            }
        }
    }

    match window_vibrancy::apply_acrylic(window, Some(tint)) {
        Ok(()) => {
            debug!(?build, is_dark, ?tint, "applied Windows Acrylic material");
        }
        Err(err) => {
            warn!(
                ?build,
                is_dark,
                ?tint,
                error = %err,
                "apply_acrylic unavailable (e.g. DWM transparency disabled); continuing with CSS fallback"
            );
        }
    }
}

#[cfg(not(windows))]
pub fn apply_window_material(_window: &WebviewWindow, _theme: ThemeMode) {}

#[cfg(windows)]
fn detect_windows_build_number() -> Option<u32> {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE,
        REG_SZ,
    };

    let subkey = wide_null("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let value_name = wide_null("CurrentBuildNumber");
    let mut hkey: HKEY = null_mut();

    // SAFETY: `subkey` is a valid NUL-terminated UTF-16 string and `hkey` receives
    // an open registry handle closed before returning.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }

    let mut reg_type: u32 = 0;
    let mut buf = [0u16; 32];
    let mut byte_len = std::mem::size_of_val(&buf) as u32;

    // SAFETY: `hkey` is valid; `buf` holds `byte_len` bytes of writable memory.
    let query_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            &mut reg_type,
            buf.as_mut_ptr().cast(),
            &mut byte_len,
        )
    };

    // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
    unsafe {
        RegCloseKey(hkey);
    }

    if query_status != ERROR_SUCCESS || reg_type != REG_SZ {
        return None;
    }

    let units = (byte_len as usize) / 2;
    let slice = &buf[..units.min(buf.len())];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let text = String::from_utf16_lossy(&slice[..end]);
    parse_build_number(&text)
}

#[cfg(windows)]
fn detect_system_dark_mode() -> bool {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        REG_DWORD,
    };

    let subkey = wide_null("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value_name = wide_null("AppsUseLightTheme");
    let mut hkey: HKEY = null_mut();

    // SAFETY: `subkey` is NUL-terminated UTF-16 and `hkey` is closed before returning.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if status != ERROR_SUCCESS {
        return false;
    }

    let mut reg_type: u32 = 0;
    let mut value: u32 = 1;
    let mut byte_len = std::mem::size_of::<u32>() as u32;

    // SAFETY: `value` is a valid 4-byte buffer matching `byte_len`.
    let query_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            &mut reg_type,
            (&mut value as *mut u32).cast(),
            &mut byte_len,
        )
    };

    // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
    unsafe {
        RegCloseKey(hkey);
    }

    query_status == ERROR_SUCCESS && reg_type == REG_DWORD && value == 0
}

#[cfg(windows)]
fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_build_numbers_and_classifies_win11() {
        assert_eq!(parse_build_number("22631"), Some(22_631));
        assert_eq!(parse_build_number("  19045 \r\n"), Some(19_045));
        assert_eq!(parse_build_number(""), None);
        assert_eq!(parse_build_number("not-a-number"), None);

        assert!(!is_windows_11_build(19_045));
        assert!(!is_windows_11_build(21_999));
        assert!(is_windows_11_build(22_000));
        assert!(is_windows_11_build(26_100));
    }

    #[test]
    fn resolves_dark_mode_for_all_theme_modes() {
        assert!(resolve_is_dark(ThemeMode::Dark, false));
        assert!(resolve_is_dark(ThemeMode::Dark, true));
        assert!(!resolve_is_dark(ThemeMode::Light, false));
        assert!(!resolve_is_dark(ThemeMode::Light, true));
        assert!(!resolve_is_dark(ThemeMode::System, false));
        assert!(resolve_is_dark(ThemeMode::System, true));
    }

    #[test]
    fn returns_clean_acrylic_tints_for_light_and_dark() {
        assert_eq!(acrylic_tint(false), (243, 243, 247, 210));
        assert_eq!(acrylic_tint(true), (22, 22, 26, 215));
    }
}
