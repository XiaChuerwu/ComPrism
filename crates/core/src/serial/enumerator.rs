use crate::error::CoreError;
use crate::serial::traits::DetectedPortInfo;

/// Standard Windows `GUID_DEVINTERFACE_COMPORT`:
/// `{86E0D1E0-8089-11D0-9CE4-08003E301F73}`.
#[cfg(windows)]
pub(crate) const GUID_DEVINTERFACE_COMPORT: windows_sys::core::GUID = windows_sys::core::GUID {
    data1: 0x86E0_D1E0,
    data2: 0x8089,
    data3: 0x11D0,
    data4: [0x9C, 0xE4, 0x08, 0x00, 0x3E, 0x30, 0x1F, 0x73],
};

/// Upper bound on any single registry/SetupAPI property buffer (64 KiB) to
/// prevent unbounded allocations on malformed driver responses.
#[cfg(windows)]
const MAX_WIN32_PROPERTY_BYTES: usize = 64 * 1024;

/// Enumerates currently present COM serial ports using OS device APIs.
///
/// On Windows this uses SetupAPI (`SetupDiGetClassDevsW` with
/// `GUID_DEVINTERFACE_COMPORT`) with zero polling and zero WMI overhead.
/// Results are filtered to valid `COM<n>` ports, deduplicated case-insensitively,
/// and sorted in natural numeric order (`COM3` before `COM10`).
#[cfg(windows)]
pub fn enumerate_com_ports() -> Result<Vec<DetectedPortInfo>, CoreError> {
    win32::enumerate_com_ports_win32()
}

/// Non-Windows stub returning an empty port list for cross-platform compilation readiness.
#[cfg(not(windows))]
pub fn enumerate_com_ports() -> Result<Vec<DetectedPortInfo>, CoreError> {
    Ok(Vec::new())
}

/// Parses a valid Windows COM port name (e.g. `"COM3"`, `"com12"`) into its
/// positive numeric index.
///
/// Rejects `LPT*`, pseudo ports, `"COM0"`, leading-zero strings like `"COM03"`,
/// and any non-digit suffixes.
#[must_use]
pub fn parse_com_port_number(port_name: &str) -> Option<u32> {
    let trimmed = port_name.trim();
    if trimmed.len() < 4 {
        return None;
    }
    let prefix = trimmed.get(..3)?;
    if !prefix.eq_ignore_ascii_case("COM") {
        return None;
    }
    let digits = trimmed.get(3..)?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok().filter(|&n| n > 0)
}

/// Normalizes a valid COM port string into canonical uppercase `"COM<n>"`.
#[must_use]
pub fn normalize_com_port_name(port_name: &str) -> Option<String> {
    parse_com_port_number(port_name).map(|num| format!("COM{num}"))
}

/// Strips a trailing `"(COMx)"` suffix (case-insensitive) from a Windows
/// `SPDRP_FRIENDLYNAME` string to produce a clean hardware description.
#[must_use]
pub fn clean_friendly_name(friendly: &str, port_name: &str) -> String {
    let trimmed = friendly.trim();
    let trimmed_port = port_name.trim();
    if trimmed.is_empty() || trimmed_port.is_empty() {
        return trimmed.to_string();
    }

    if let Some(without_close) = trimmed.strip_suffix(')') {
        if let Some(open_idx) = without_close.rfind('(') {
            let inside = without_close[open_idx + 1..].trim();
            if inside.eq_ignore_ascii_case(trimmed_port) {
                let prefix = without_close[..open_idx].trim();
                return prefix.to_string();
            }
        }
    }

    trimmed.to_string()
}

/// Parses 4-digit hex USB `VID_xxxx` and `PID_xxxx` values from a Windows
/// hardware ID or device instance ID string (case-insensitive).
#[must_use]
pub fn parse_vid_pid(hardware_id: &str) -> (Option<u16>, Option<u16>) {
    let vid = extract_hex_tag(hardware_id, "VID_");
    let pid = extract_hex_tag(hardware_id, "PID_");
    (vid, pid)
}

fn extract_hex_tag(input: &str, tag: &str) -> Option<u16> {
    let upper = input.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    let tag_bytes = tag.as_bytes();
    let tag_len = tag_bytes.len();
    if bytes.len() < tag_len + 4 {
        return None;
    }

    let mut search_from = 0usize;
    while let Some(rel_idx) = upper[search_from..].find(tag) {
        let start = search_from + rel_idx;
        let preceded_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let hex_start = start + tag_len;
        let hex_end = hex_start + 4;
        if preceded_ok && hex_end <= bytes.len() {
            let followed_ok = hex_end == bytes.len() || !bytes[hex_end].is_ascii_hexdigit();
            if followed_ok {
                if let Ok(val) = u16::from_str_radix(&upper[hex_start..hex_end], 16) {
                    return Some(val);
                }
            }
        }
        search_from = start + 1;
    }
    None
}

/// Sorts detected ports in natural numeric order (`COM3` before `COM10`) and
/// deduplicates entries by case-insensitive `port_name`.
pub fn sort_and_dedup_ports(ports: &mut Vec<DetectedPortInfo>) {
    ports.sort_by(|a, b| {
        let num_a = parse_com_port_number(&a.port_name).unwrap_or(u32::MAX);
        let num_b = parse_com_port_number(&b.port_name).unwrap_or(u32::MAX);
        num_a
            .cmp(&num_b)
            .then_with(|| {
                a.port_name
                    .to_ascii_uppercase()
                    .cmp(&b.port_name.to_ascii_uppercase())
            })
            .then_with(|| a.friendly_name.cmp(&b.friendly_name))
    });
    ports.dedup_by(|a, b| a.port_name.eq_ignore_ascii_case(&b.port_name));
}

#[cfg(windows)]
mod win32 {
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};

    use tracing::warn;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey,
        DICS_FLAG_GLOBAL, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, DIREG_DEV, HDEVINFO,
        SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME, SPDRP_HARDWAREID, SPDRP_LOCATION_INFORMATION,
        SP_DEVINFO_DATA,
    };
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegQueryValueExW, HKEY, KEY_READ, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ,
    };

    use super::{
        clean_friendly_name, normalize_com_port_name, parse_vid_pid, sort_and_dedup_ports,
        GUID_DEVINTERFACE_COMPORT, MAX_WIN32_PROPERTY_BYTES,
    };
    use crate::error::CoreError;
    use crate::serial::traits::DetectedPortInfo;

    /// RAII guard for Win32 `HDEVINFO` handle returned by `SetupDiGetClassDevsW`.
    struct DevInfoSet(HDEVINFO);

    impl Drop for DevInfoSet {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE as isize {
                // SAFETY: `self.0` is a valid handle returned by `SetupDiGetClassDevsW`
                // and is destroyed exactly once when this guard is dropped.
                unsafe {
                    SetupDiDestroyDeviceInfoList(self.0);
                }
            }
        }
    }

    /// RAII guard for Win32 `HKEY` handle returned by `SetupDiOpenDevRegKey`.
    struct RegKeyGuard(HKEY);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: `self.0` is a valid registry key handle opened via
                // `SetupDiOpenDevRegKey` and closed exactly once on drop.
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    pub(super) fn enumerate_com_ports_win32() -> Result<Vec<DetectedPortInfo>, CoreError> {
        // SAFETY: Passing a valid pointer to `GUID_DEVINTERFACE_COMPORT` with
        // null enumerator/hwnd and documented `DIGCF_*` flags.
        let raw_set = unsafe {
            SetupDiGetClassDevsW(
                &GUID_DEVINTERFACE_COMPORT,
                null(),
                null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };

        if raw_set == INVALID_HANDLE_VALUE as isize || raw_set == 0 {
            let err = io::Error::last_os_error();
            return Err(CoreError::SerialEnumerate {
                message: format!("SetupDiGetClassDevsW failed: {err}"),
                source: Some(err),
            });
        }
        let dev_info = DevInfoSet(raw_set);

        let mut ports = Vec::new();
        let mut index: u32 = 0;

        loop {
            // SAFETY: `SP_DEVINFO_DATA` is a plain Win32 struct initialized with its `cbSize`.
            let mut dev_data: SP_DEVINFO_DATA = unsafe { zeroed() };
            dev_data.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;

            // SAFETY: `dev_info.0` is valid and `dev_data` has `cbSize` set properly.
            let ok = unsafe { SetupDiEnumDeviceInfo(dev_info.0, index, &mut dev_data) };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                if code != ERROR_NO_MORE_ITEMS {
                    warn!(
                        win32_error = code,
                        index, "SetupDiEnumDeviceInfo stopped with unexpected error"
                    );
                }
                break;
            }
            index = index.saturating_add(1);

            let Some(raw_port_name) = read_port_name_from_dev_reg_key(dev_info.0, &dev_data) else {
                continue;
            };
            let Some(port_name) = normalize_com_port_name(&raw_port_name) else {
                continue;
            };

            let raw_friendly =
                read_device_property_strings(dev_info.0, &dev_data, SPDRP_FRIENDLYNAME)
                    .into_iter()
                    .next()
                    .filter(|s| !s.is_empty());
            let dev_desc = read_device_property_strings(dev_info.0, &dev_data, SPDRP_DEVICEDESC)
                .into_iter()
                .next()
                .filter(|s| !s.is_empty());
            let hardware_ids =
                read_device_property_strings(dev_info.0, &dev_data, SPDRP_HARDWAREID);
            let location_info =
                read_device_property_strings(dev_info.0, &dev_data, SPDRP_LOCATION_INFORMATION)
                    .into_iter()
                    .next()
                    .filter(|s| !s.is_empty());
            let instance_id = read_device_instance_id(dev_info.0, &dev_data);

            let friendly_name = match (&raw_friendly, &dev_desc) {
                (Some(f), _) => f.clone(),
                (None, Some(d)) => format!("{d} ({port_name})"),
                (None, None) => port_name.clone(),
            };

            let cleaned = clean_friendly_name(&friendly_name, &port_name);
            let description = if !cleaned.is_empty() {
                cleaned
            } else if let Some(d) = dev_desc {
                d
            } else {
                port_name.clone()
            };

            let mut vid = None;
            let mut pid = None;
            for hwid in &hardware_ids {
                let (v, p) = parse_vid_pid(hwid);
                if vid.is_none() {
                    vid = v;
                }
                if pid.is_none() {
                    pid = p;
                }
                if vid.is_some() && pid.is_some() {
                    break;
                }
            }
            if (vid.is_none() || pid.is_none()) && instance_id.is_some() {
                if let Some(inst) = &instance_id {
                    let (v, p) = parse_vid_pid(inst);
                    if vid.is_none() {
                        vid = v;
                    }
                    if pid.is_none() {
                        pid = p;
                    }
                }
            }

            let hardware_id = hardware_ids.into_iter().next().filter(|s| !s.is_empty());

            ports.push(DetectedPortInfo {
                port_name,
                friendly_name,
                description,
                vid,
                pid,
                hardware_id,
                instance_id,
                location_info,
            });
        }

        sort_and_dedup_ports(&mut ports);
        Ok(ports)
    }

    fn read_port_name_from_dev_reg_key(
        dev_info: HDEVINFO,
        dev_data: &SP_DEVINFO_DATA,
    ) -> Option<String> {
        // SAFETY: `dev_info` and `dev_data` are valid for the duration of enumeration.
        let hkey = unsafe {
            SetupDiOpenDevRegKey(dev_info, dev_data, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_READ)
        };
        if hkey == INVALID_HANDLE_VALUE || hkey.is_null() {
            return None;
        }
        let key_guard = RegKeyGuard(hkey);

        // UTF-16 null-terminated "PortName"
        const PORT_NAME_W: [u16; 9] = [
            b'P' as u16,
            b'o' as u16,
            b'r' as u16,
            b't' as u16,
            b'N' as u16,
            b'a' as u16,
            b'm' as u16,
            b'e' as u16,
            0,
        ];

        let mut value_type: u32 = 0;
        let mut byte_len: u32 = 0;

        // SAFETY: Query required size first with null output buffer.
        let status = unsafe {
            RegQueryValueExW(
                key_guard.0,
                PORT_NAME_W.as_ptr(),
                null_mut(),
                &mut value_type,
                null_mut(),
                &mut byte_len,
            )
        };
        if status != 0 || byte_len == 0 {
            return None;
        }
        if value_type != REG_SZ && value_type != REG_EXPAND_SZ {
            return None;
        }
        let alloc_bytes = (byte_len as usize).min(MAX_WIN32_PROPERTY_BYTES);
        let mut buf = vec![0u8; alloc_bytes];
        let mut read_len = alloc_bytes as u32;

        // SAFETY: `buf` has length `read_len` bytes.
        let status = unsafe {
            RegQueryValueExW(
                key_guard.0,
                PORT_NAME_W.as_ptr(),
                null_mut(),
                &mut value_type,
                buf.as_mut_ptr(),
                &mut read_len,
            )
        };
        if status != 0 {
            return None;
        }

        let used = (read_len as usize).min(buf.len());
        decode_utf16_single_string(&buf[..used])
    }

    fn read_device_property_strings(
        dev_info: HDEVINFO,
        dev_data: &SP_DEVINFO_DATA,
        property: u32,
    ) -> Vec<String> {
        let mut reg_type: u32 = 0;
        let mut required_bytes: u32 = 0;

        // SAFETY: First call queries required buffer size with null output pointer.
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                dev_info,
                dev_data,
                property,
                &mut reg_type,
                null_mut(),
                0,
                &mut required_bytes,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER {
                return Vec::new();
            }
        }
        if required_bytes == 0 || (required_bytes as usize) > MAX_WIN32_PROPERTY_BYTES {
            return Vec::new();
        }

        let mut buf = vec![0u8; required_bytes as usize];
        let mut out_bytes: u32 = 0;

        // SAFETY: `buf` is allocated with `required_bytes` capacity.
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                dev_info,
                dev_data,
                property,
                &mut reg_type,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut out_bytes,
            )
        };
        if ok == 0 {
            return Vec::new();
        }

        let used = (out_bytes as usize).min(buf.len());
        if reg_type == REG_MULTI_SZ {
            decode_utf16_multi_strings(&buf[..used])
        } else if reg_type == REG_SZ || reg_type == REG_EXPAND_SZ {
            decode_utf16_single_string(&buf[..used])
                .into_iter()
                .collect()
        } else {
            Vec::new()
        }
    }

    fn read_device_instance_id(dev_info: HDEVINFO, dev_data: &SP_DEVINFO_DATA) -> Option<String> {
        let mut required_chars: u32 = 0;

        // SAFETY: First call queries required UTF-16 code unit count.
        let ok = unsafe {
            SetupDiGetDeviceInstanceIdW(dev_info, dev_data, null_mut(), 0, &mut required_chars)
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER {
                return None;
            }
        }
        let max_chars = MAX_WIN32_PROPERTY_BYTES / 2;
        if required_chars == 0 || (required_chars as usize) > max_chars {
            return None;
        }

        let mut buf = vec![0u16; required_chars as usize];
        let mut out_chars: u32 = 0;

        // SAFETY: `buf` has `required_chars` UTF-16 code units.
        let ok = unsafe {
            SetupDiGetDeviceInstanceIdW(
                dev_info,
                dev_data,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut out_chars,
            )
        };
        if ok == 0 {
            return None;
        }

        let used = (out_chars as usize).min(buf.len());
        let nul_pos = buf[..used].iter().position(|&c| c == 0).unwrap_or(used);
        let s = String::from_utf16_lossy(&buf[..nul_pos]).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    fn bytes_to_u16_le(bytes: &[u8]) -> Vec<u16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect()
    }

    fn decode_utf16_single_string(bytes: &[u8]) -> Option<String> {
        let units = bytes_to_u16_le(bytes);
        let nul_pos = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        let s = String::from_utf16_lossy(&units[..nul_pos])
            .trim()
            .to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    pub(super) fn decode_utf16_multi_strings(bytes: &[u8]) -> Vec<String> {
        let units = bytes_to_u16_le(bytes);
        let mut result = Vec::new();
        for slice in units.split(|&c| c == 0) {
            if slice.is_empty() {
                break;
            }
            let s = String::from_utf16_lossy(slice).trim().to_string();
            if !s.is_empty() {
                result.push(s);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_port(port_name: &str, friendly_name: &str) -> DetectedPortInfo {
        DetectedPortInfo {
            port_name: port_name.to_string(),
            friendly_name: friendly_name.to_string(),
            description: clean_friendly_name(friendly_name, port_name),
            vid: None,
            pid: None,
            hardware_id: None,
            instance_id: None,
            location_info: None,
        }
    }

    #[test]
    fn parses_valid_com_ports_and_rejects_invalid_or_lpt() {
        assert_eq!(parse_com_port_number("COM1"), Some(1));
        assert_eq!(parse_com_port_number("com3"), Some(3));
        assert_eq!(parse_com_port_number(" COM12 "), Some(12));
        assert_eq!(parse_com_port_number("COM256"), Some(256));

        assert_eq!(normalize_com_port_name("com7"), Some("COM7".to_string()));

        assert_eq!(parse_com_port_number("LPT1"), None);
        assert_eq!(parse_com_port_number("COM0"), None);
        assert_eq!(parse_com_port_number("COM03"), None);
        assert_eq!(parse_com_port_number("COM"), None);
        assert_eq!(parse_com_port_number("COM3A"), None);
        assert_eq!(parse_com_port_number("ttyUSB0"), None);
        assert_eq!(parse_com_port_number(""), None);
    }

    #[test]
    fn cleans_trailing_com_suffix_from_friendly_name() {
        assert_eq!(
            clean_friendly_name("USB-SERIAL CH341A (COM3)", "COM3"),
            "USB-SERIAL CH341A"
        );
        assert_eq!(
            clean_friendly_name("Silicon Labs CP210x USB to UART Bridge (com10)", "COM10"),
            "Silicon Labs CP210x USB to UART Bridge"
        );
        assert_eq!(
            clean_friendly_name("USB Serial Device (Rev 2) (COM4)", "COM4"),
            "USB Serial Device (Rev 2)"
        );
        assert_eq!(
            clean_friendly_name("USB Serial Device", "COM5"),
            "USB Serial Device"
        );
        // Different port number in parentheses is preserved
        assert_eq!(
            clean_friendly_name("USB Serial Device (COM9)", "COM5"),
            "USB Serial Device (COM9)"
        );
    }

    #[test]
    fn parses_usb_vid_and_pid_hex() {
        assert_eq!(
            parse_vid_pid(r"USB\VID_1A86&PID_7523&REV_0264"),
            (Some(0x1A86), Some(0x7523))
        );
        assert_eq!(
            parse_vid_pid(r"usb\vid_10c4&pid_ea60"),
            (Some(0x10C4), Some(0xEA60))
        );
        assert_eq!(
            parse_vid_pid(r"FTDIBUS\VID_0403+PID_6001+A50285BIA\0000"),
            (Some(0x0403), Some(0x6001))
        );
        assert_eq!(parse_vid_pid(r"ACPI\PNP0501"), (None, None));
        assert_eq!(
            parse_vid_pid(r"USB\VID_1A86&PID_ZZZZ"),
            (Some(0x1A86), None)
        );
        assert_eq!(parse_vid_pid(r"XVID_1A86&PID_7523"), (None, Some(0x7523)));
    }

    #[test]
    fn sorts_naturally_and_dedups_case_insensitively() {
        let mut ports = vec![
            sample_port("COM10", "USB-SERIAL CH341A (COM10)"),
            sample_port("COM2", "FTDI (COM2)"),
            sample_port("com3", "CP2102 Lower (com3)"),
            sample_port("COM3", "CP2102 Upper (COM3)"),
            sample_port("COM1", "System Port (COM1)"),
            sample_port("COM20", "CH343 (COM20)"),
        ];

        sort_and_dedup_ports(&mut ports);

        let names: Vec<&str> = ports.iter().map(|p| p.port_name.as_str()).collect();
        assert_eq!(names, vec!["COM1", "COM2", "com3", "COM10", "COM20"]);
    }

    #[cfg(windows)]
    #[test]
    fn win32_enumerate_com_ports_succeeds_and_returns_valid_sorted_ports() {
        let ports = enumerate_com_ports().expect("Win32 SetupAPI enumeration should succeed");
        let mut prev_num = 0u32;
        for port in &ports {
            let num = parse_com_port_number(&port.port_name)
                .expect("every enumerated port must be a valid COM<n>");
            assert_eq!(port.port_name, format!("COM{num}"));
            assert!(
                num > prev_num,
                "enumerated ports must be strictly sorted and deduplicated"
            );
            prev_num = num;
            assert!(!port.friendly_name.is_empty());
            assert!(!port.description.is_empty());
        }
    }

    #[cfg(windows)]
    #[test]
    fn decode_utf16_multi_strings_stops_at_double_nul_terminator() {
        let raw_units: Vec<u16> =
            "USB\\VID_1A86&PID_7523\0USB\\VID_1A86&PID_7523&REV_0264\0\0TRAILING_JUNK\0"
                .encode_utf16()
                .collect();
        let raw_bytes: Vec<u8> = raw_units.into_iter().flat_map(u16::to_le_bytes).collect();

        let decoded = win32::decode_utf16_multi_strings(&raw_bytes);
        assert_eq!(
            decoded,
            vec![
                r"USB\VID_1A86&PID_7523".to_string(),
                r"USB\VID_1A86&PID_7523&REV_0264".to_string(),
            ]
        );
    }
}
