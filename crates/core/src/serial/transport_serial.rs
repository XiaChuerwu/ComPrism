use tokio::io::{ReadHalf, WriteHalf};
use tokio_serial::SerialStream;

use crate::config::{DataBits, FlowControl, Parity, SerialParams, StopBits};
use crate::error::CoreError;
use crate::serial::enumerator::{enumerate_com_ports, parse_com_port_number};
use crate::serial::traits::{DetectedPortInfo, SerialPortProvider, SerialTransport};

/// Production serial transport backed by `tokio_serial::SerialStream`.
pub struct Win32SerialTransport {
    stream: SerialStream,
}

impl Win32SerialTransport {
    /// Wraps an already-opened [`SerialStream`].
    #[must_use]
    pub fn new(stream: SerialStream) -> Self {
        Self { stream }
    }
}

impl SerialTransport for Win32SerialTransport {
    type Reader = ReadHalf<SerialStream>;
    type Writer = WriteHalf<SerialStream>;

    fn split(self) -> (Self::Reader, Self::Writer) {
        tokio::io::split(self.stream)
    }
}

/// Production Windows serial port provider using Win32 SetupAPI enumeration
/// and `tokio-serial` overlapped I/O streams.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32SerialProvider;

impl Win32SerialProvider {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SerialPortProvider for Win32SerialProvider {
    type Transport = Win32SerialTransport;

    fn list_ports(&self) -> Result<Vec<DetectedPortInfo>, CoreError> {
        enumerate_com_ports()
    }

    fn open(&self, port_name: &str, params: &SerialParams) -> Result<Self::Transport, CoreError> {
        let normalized_port = normalize_windows_serial_port_name(port_name);
        if normalized_port.is_empty() {
            return Err(CoreError::InvalidArgument(
                "serial port_name must not be empty".to_string(),
            ));
        }

        let builder = tokio_serial::new(normalized_port, params.baud_rate)
            .data_bits(map_data_bits(params.data_bits))
            .stop_bits(map_stop_bits(params.stop_bits))
            .parity(map_parity(params.parity))
            .flow_control(map_flow_control(params.flow_control));

        let stream = SerialStream::open(&builder).map_err(|err| {
            let io_err = std::io::Error::from(err);
            CoreError::SerialOpen {
                port_name: port_name.to_string(),
                message: io_err.to_string(),
                source: Some(io_err),
            }
        })?;

        Ok(Win32SerialTransport::new(stream))
    }
}

/// Normalizes a Windows COM port identifier to bare canonical `"COM<n>"`
/// (stripping any leading `\\.\` or `\\?\` Win32 device namespace prefix).
///
/// Both `serialport` and `mio-serial` prepend `\\.\` internally when opening
/// Windows COM ports (including `COM10+`); passing a bare `"COM<n>"` name
/// prevents double-prefixing (`\\.\\\.\COMx`) while preserving non-COM device
/// paths unchanged.
#[must_use]
pub fn normalize_windows_serial_port_name(port_name: &str) -> String {
    let trimmed = port_name.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = trimmed
        .strip_prefix(r"\\.\")
        .or_else(|| trimmed.strip_prefix(r"\\?\"))
        .unwrap_or(trimmed);
    if let Some(num) = parse_com_port_number(stripped) {
        return format!("COM{num}");
    }
    trimmed.to_string()
}

fn map_data_bits(bits: DataBits) -> tokio_serial::DataBits {
    match bits {
        DataBits::Five => tokio_serial::DataBits::Five,
        DataBits::Six => tokio_serial::DataBits::Six,
        DataBits::Seven => tokio_serial::DataBits::Seven,
        DataBits::Eight => tokio_serial::DataBits::Eight,
    }
}

fn map_stop_bits(bits: StopBits) -> tokio_serial::StopBits {
    match bits {
        StopBits::One => tokio_serial::StopBits::One,
        StopBits::Two => tokio_serial::StopBits::Two,
    }
}

fn map_parity(parity: Parity) -> tokio_serial::Parity {
    match parity {
        Parity::None => tokio_serial::Parity::None,
        Parity::Odd => tokio_serial::Parity::Odd,
        Parity::Even => tokio_serial::Parity::Even,
    }
}

fn map_flow_control(flow: FlowControl) -> tokio_serial::FlowControl {
    match flow {
        FlowControl::None => tokio_serial::FlowControl::None,
        FlowControl::Software => tokio_serial::FlowControl::Software,
        FlowControl::Hardware => tokio_serial::FlowControl::Hardware,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_com_port_names_without_double_device_prefix() {
        assert_eq!(normalize_windows_serial_port_name("COM3"), "COM3");
        assert_eq!(normalize_windows_serial_port_name("com10"), "COM10");
        assert_eq!(normalize_windows_serial_port_name(" COM24 "), "COM24");
        assert_eq!(normalize_windows_serial_port_name(r"\\.\COM12"), "COM12");
        assert_eq!(normalize_windows_serial_port_name(r"\\?\COM15"), "COM15");
        assert_eq!(normalize_windows_serial_port_name(r"\\.\com4"), "COM4");
        assert_eq!(
            normalize_windows_serial_port_name("/dev/ttyUSB0"),
            "/dev/ttyUSB0"
        );
        assert_eq!(normalize_windows_serial_port_name("   "), "");
    }
}
