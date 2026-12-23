use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::broadcast;

use crate::config::SerialParams;
use crate::error::CoreError;

/// Metadata describing an OS-enumerated serial port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DetectedPortInfo {
    /// Canonical uppercase port identifier (e.g. `"COM3"`).
    pub port_name: String,
    /// Full OS-provided friendly name (e.g. `"USB-SERIAL CH341A (COM3)"`).
    pub friendly_name: String,
    /// Cleaned human-readable description without trailing `"(COMx)"` suffix.
    pub description: String,
    /// USB Vendor ID parsed from hardware ID, when available.
    pub vid: Option<u16>,
    /// USB Product ID parsed from hardware ID, when available.
    pub pid: Option<u16>,
    /// Primary hardware ID string (e.g. `"USB\\VID_1A86&PID_7523&REV_0264"`).
    pub hardware_id: Option<String>,
    /// OS device instance identifier.
    pub instance_id: Option<String>,
    /// Physical USB hub/port location description, when reported by the driver.
    pub location_info: Option<String>,
}

/// Device hotplug notification event emitted by a [`HotplugWatcher`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotplugEvent {
    /// A serial port device arrived. `port_name` is `None` if the specific COM
    /// number could not be determined from the arrival diff.
    DeviceArrived { port_name: Option<String> },
    /// A serial port device was removed. `port_name` is `None` if the specific
    /// COM number could not be determined from the removal diff.
    DeviceRemoved { port_name: Option<String> },
}

/// Async serial stream abstraction supporting independent read/write halves.
pub trait SerialTransport: Send + 'static {
    type Reader: AsyncRead + Unpin + Send + 'static;
    type Writer: AsyncWrite + Unpin + Send + 'static;

    /// Splits this serial transport into decoupled async reader and writer halves.
    fn split(self) -> (Self::Reader, Self::Writer);
}

/// Abstraction over OS serial port discovery and opening (mockable in tests).
pub trait SerialPortProvider: Send + Sync + 'static {
    type Transport: SerialTransport;

    /// Enumerates currently present serial ports on the host.
    fn list_ports(&self) -> Result<Vec<DetectedPortInfo>, CoreError>;

    /// Opens and configures a serial port with the requested line parameters.
    fn open(&self, port_name: &str, params: &SerialParams) -> Result<Self::Transport, CoreError>;
}

/// Pure event-driven hotplug notification stream (zero polling).
pub trait HotplugWatcher: Send + Sync + 'static {
    /// Subscribes to a bounded broadcast stream of serial hotplug events.
    fn subscribe(&self) -> broadcast::Receiver<HotplugEvent>;
}
