//! Serial device enumeration, Win32 event-driven hotplug detection, async
//! transport wrappers, and anti-zombie-handle reconnect supervision.

pub mod enumerator;
pub mod hotplug_win32;
pub mod reconnect;
pub mod traits;
pub mod transport_serial;

pub use enumerator::{
    clean_friendly_name, enumerate_com_ports, normalize_com_port_name, parse_com_port_number,
    parse_vid_pid, sort_and_dedup_ports,
};
pub use hotplug_win32::{Win32HotplugWatcher, HOTPLUG_CHANNEL_CAPACITY};
pub use reconnect::{
    is_disconnect_io_error, run_serial_link_loop, LinkTermination, PortLinkState, ReconnectPolicy,
    ReconnectSupervisor,
};
pub use traits::{
    DetectedPortInfo, HotplugEvent, HotplugWatcher, SerialPortProvider, SerialTransport,
};
pub use transport_serial::{
    normalize_windows_serial_port_name, Win32SerialProvider, Win32SerialTransport,
};
