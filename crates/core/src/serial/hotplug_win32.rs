use std::collections::HashSet;

use crate::serial::enumerator::parse_com_port_number;
use crate::serial::traits::HotplugEvent;

/// Bounded broadcast channel capacity for hotplug notifications.
pub const HOTPLUG_CHANNEL_CAPACITY: usize = 64;

/// Pure diff helper mapping previous and current COM port sets into ordered
/// [`HotplugEvent`]s, falling back to `port_name: None` when the diff is empty.
pub(crate) fn diff_com_port_sets(
    previous: &HashSet<String>,
    current: &HashSet<String>,
    is_arrival: bool,
) -> Vec<HotplugEvent> {
    if is_arrival {
        let mut added: Vec<String> = current.difference(previous).cloned().collect();
        sort_port_names_naturally(&mut added);
        if added.is_empty() {
            vec![HotplugEvent::DeviceArrived { port_name: None }]
        } else {
            added
                .into_iter()
                .map(|port_name| HotplugEvent::DeviceArrived {
                    port_name: Some(port_name),
                })
                .collect()
        }
    } else {
        let mut removed: Vec<String> = previous.difference(current).cloned().collect();
        sort_port_names_naturally(&mut removed);
        if removed.is_empty() {
            vec![HotplugEvent::DeviceRemoved { port_name: None }]
        } else {
            removed
                .into_iter()
                .map(|port_name| HotplugEvent::DeviceRemoved {
                    port_name: Some(port_name),
                })
                .collect()
        }
    }
}

fn sort_port_names_naturally(ports: &mut [String]) {
    ports.sort_by(|a, b| {
        let na = parse_com_port_number(a).unwrap_or(u32::MAX);
        let nb = parse_com_port_number(b).unwrap_or(u32::MAX);
        na.cmp(&nb).then_with(|| a.cmp(b))
    });
}

#[cfg(windows)]
mod imp {
    use std::collections::HashSet;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread::{self, JoinHandle};

    use tokio::sync::broadcast;
    use tracing::{debug, warn};
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetWindowLongPtrW, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassExW,
        RegisterDeviceNotificationW, SetWindowLongPtrW, TranslateMessage,
        UnregisterDeviceNotification, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
        DBT_DEVTYP_DEVICEINTERFACE, DEVICE_NOTIFY_WINDOW_HANDLE, DEV_BROADCAST_DEVICEINTERFACE_W,
        DEV_BROADCAST_HDR, GWLP_USERDATA, HDEVNOTIFY, HWND_MESSAGE, MSG, WM_CLOSE, WM_DESTROY,
        WM_DEVICECHANGE, WM_QUIT, WNDCLASSEXW,
    };

    use super::{diff_com_port_sets, HOTPLUG_CHANNEL_CAPACITY};
    use crate::error::CoreError;
    use crate::serial::enumerator::{enumerate_com_ports, GUID_DEVINTERFACE_COMPORT};
    use crate::serial::traits::{HotplugEvent, HotplugWatcher};

    const WINDOW_CLASS_NAME: &[u16] = &[
        b'C' as u16,
        b'o' as u16,
        b'm' as u16,
        b'P' as u16,
        b'r' as u16,
        b'i' as u16,
        b's' as u16,
        b'm' as u16,
        b'H' as u16,
        b'o' as u16,
        b't' as u16,
        b'p' as u16,
        b'l' as u16,
        b'u' as u16,
        b'g' as u16,
        b'W' as u16,
        b'n' as u16,
        b'd' as u16,
        0,
    ];

    /// Heap-owned context stored in `GWLP_USERDATA` via `Box::into_raw` and
    /// reclaimed exactly once via `Box::from_raw` either in `WM_DESTROY` or
    /// in post-loop fallback cleanup on the owning OS thread.
    struct WindowContext {
        tx: broadcast::Sender<HotplugEvent>,
        known_ports: HashSet<String>,
        hdevnotify: HDEVNOTIFY,
        live_hwnd: Arc<AtomicIsize>,
        window_destroyed: Arc<AtomicBool>,
    }

    /// Event-driven Windows COM port hotplug watcher using a dedicated
    /// `HWND_MESSAGE` thread and `RegisterDeviceNotificationW` (zero polling).
    pub struct Win32HotplugWatcher {
        tx: broadcast::Sender<HotplugEvent>,
        live_hwnd: Arc<AtomicIsize>,
        thread_id: u32,
        thread: Option<JoinHandle<()>>,
    }

    impl Win32HotplugWatcher {
        /// Starts the background `comprism-hotplug` OS thread and waits
        /// synchronously until the message-only window and device notification
        /// registration succeed (or fail).
        pub fn start() -> Result<Self, CoreError> {
            let (tx, _rx) = broadcast::channel(HOTPLUG_CHANNEL_CAPACITY);
            let thread_tx = tx.clone();
            let live_hwnd = Arc::new(AtomicIsize::new(0));
            let thread_live_hwnd = Arc::clone(&live_hwnd);
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, CoreError>>(1);

            let handle = thread::Builder::new()
                .name("comprism-hotplug".to_string())
                .spawn(move || {
                    run_message_loop(thread_tx, thread_live_hwnd, ready_tx);
                })
                .map_err(|err| CoreError::HotplugInit {
                    message: format!("failed to spawn comprism-hotplug thread: {err}"),
                    source: Some(err),
                })?;

            match ready_rx.recv() {
                Ok(Ok(thread_id)) => Ok(Self {
                    tx,
                    live_hwnd,
                    thread_id,
                    thread: Some(handle),
                }),
                Ok(Err(err)) => {
                    let _ = handle.join();
                    Err(err)
                }
                Err(_) => {
                    let _ = handle.join();
                    Err(CoreError::HotplugInit {
                        message: "hotplug thread terminated unexpectedly during initialization"
                            .to_string(),
                        source: None,
                    })
                }
            }
        }
    }

    impl HotplugWatcher for Win32HotplugWatcher {
        fn subscribe(&self) -> broadcast::Receiver<HotplugEvent> {
            self.tx.subscribe()
        }
    }

    impl Drop for Win32HotplugWatcher {
        fn drop(&mut self) {
            let raw_hwnd = self.live_hwnd.swap(0, Ordering::AcqRel);
            if raw_hwnd != 0 {
                let hwnd = raw_hwnd as HWND;
                // SAFETY: `hwnd` was atomically claimed from `live_hwnd` before
                // `WM_DESTROY` cleared it. Posting `WM_CLOSE` wakes `GetMessageW`
                // on the hotplug thread so it destroys the window and posts `WM_QUIT`.
                let posted = unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
                if posted == 0 {
                    let post_err = io::Error::last_os_error();
                    warn!(
                        error = %post_err,
                        thread_id = self.thread_id,
                        "PostMessageW(WM_CLOSE) failed during hotplug shutdown; falling back to PostThreadMessageW(WM_QUIT)"
                    );
                    if self.thread_id != 0 {
                        // SAFETY: `self.thread_id` is the OS thread ID of our
                        // still-unjoined `comprism-hotplug` thread.
                        let quit_posted =
                            unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
                        if quit_posted == 0 {
                            let quit_err = io::Error::last_os_error();
                            warn!(
                                error = %quit_err,
                                thread_id = self.thread_id,
                                "PostThreadMessageW(WM_QUIT) also failed during hotplug shutdown"
                            );
                        }
                    }
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    fn snapshot_current_ports() -> Result<HashSet<String>, CoreError> {
        enumerate_com_ports().map(|ports| ports.into_iter().map(|p| p.port_name).collect())
    }

    /// Reclaims `WindowContext` and destroys `hwnd` if the message loop exited
    /// before `WM_DESTROY` ran (for example due to `GetMessageW` error or
    /// `PostThreadMessageW(WM_QUIT)`). Guaranteed single-free and never touches
    /// `hwnd` once `window_destroyed` is `true`.
    fn cleanup_window_if_still_alive(
        hwnd: HWND,
        live_hwnd: &AtomicIsize,
        window_destroyed: &AtomicBool,
    ) {
        live_hwnd.swap(0, Ordering::AcqRel);
        if window_destroyed.load(Ordering::Acquire) {
            return;
        }

        // SAFETY: `window_destroyed` is `false` and we are on the thread that
        // owns `hwnd`, so `hwnd` is still valid. Zeroing `GWLP_USERDATA` before
        // `DestroyWindow` guarantees `WM_DESTROY` will not double-free `ctx`.
        let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut WindowContext;
        if !ptr.is_null() {
            // SAFETY: `ptr` was allocated via `Box::into_raw` and we atomically
            // removed it from `GWLP_USERDATA` on the owning thread.
            let mut ctx = unsafe { Box::from_raw(ptr) };
            if !ctx.hdevnotify.is_null() {
                // SAFETY: `ctx.hdevnotify` is a valid handle from `RegisterDeviceNotificationW`.
                unsafe {
                    UnregisterDeviceNotification(ctx.hdevnotify);
                }
                ctx.hdevnotify = null_mut();
            }
            drop(ctx);
        }

        // SAFETY: `hwnd` is still live and owned by this thread.
        unsafe {
            DestroyWindow(hwnd);
        }
        window_destroyed.store(true, Ordering::Release);
    }

    fn run_message_loop(
        tx: broadcast::Sender<HotplugEvent>,
        live_hwnd: Arc<AtomicIsize>,
        ready_tx: mpsc::SyncSender<Result<u32, CoreError>>,
    ) {
        // SAFETY: `GetCurrentThreadId` has no preconditions.
        let thread_id = unsafe { GetCurrentThreadId() };

        // SAFETY: Passing null returns the current module's `HMODULE`.
        let hinstance = unsafe { GetModuleHandleW(null()) };
        if hinstance.is_null() {
            let err = io::Error::last_os_error();
            let _ = ready_tx.send(Err(CoreError::HotplugInit {
                message: format!("GetModuleHandleW failed: {err}"),
                source: Some(err),
            }));
            return;
        }

        // SAFETY: `WNDCLASSEXW` is a plain Win32 struct initialized with `cbSize`.
        let mut wc: WNDCLASSEXW = unsafe { zeroed() };
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinstance;
        wc.lpszClassName = WINDOW_CLASS_NAME.as_ptr();

        // SAFETY: Registering our static window class name with our `wnd_proc`.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            let code = unsafe { GetLastError() };
            if code != ERROR_CLASS_ALREADY_EXISTS {
                let err = io::Error::from_raw_os_error(code as i32);
                let _ = ready_tx.send(Err(CoreError::HotplugInit {
                    message: format!("RegisterClassExW failed: {err}"),
                    source: Some(err),
                }));
                return;
            }
        }

        // SAFETY: Creating a message-only window (`HWND_MESSAGE`) owned by this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                WINDOW_CLASS_NAME.as_ptr(),
                WINDOW_CLASS_NAME.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                hinstance,
                null(),
            )
        };
        if hwnd.is_null() {
            let err = io::Error::last_os_error();
            let _ = ready_tx.send(Err(CoreError::HotplugInit {
                message: format!("CreateWindowExW(HWND_MESSAGE) failed: {err}"),
                source: Some(err),
            }));
            return;
        }

        let initial_ports = match snapshot_current_ports() {
            Ok(ports) => ports,
            Err(err) => {
                warn!(
                    error = %err,
                    "initial COM port snapshot failed; starting hotplug watcher with empty baseline"
                );
                HashSet::new()
            }
        };

        // SAFETY: `DEV_BROADCAST_DEVICEINTERFACE_W` is a plain Win32 struct.
        let mut filter: DEV_BROADCAST_DEVICEINTERFACE_W = unsafe { zeroed() };
        filter.dbcc_size = size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32;
        filter.dbcc_devicetype = DBT_DEVTYP_DEVICEINTERFACE;
        filter.dbcc_classguid = GUID_DEVINTERFACE_COMPORT;

        // SAFETY: `hwnd` is a valid window handle and `filter` is properly sized.
        let hdevnotify = unsafe {
            RegisterDeviceNotificationW(
                hwnd,
                (&filter as *const DEV_BROADCAST_DEVICEINTERFACE_W).cast(),
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        };
        if hdevnotify.is_null() {
            let err = io::Error::last_os_error();
            // SAFETY: Clean up created window before returning startup error.
            unsafe {
                DestroyWindow(hwnd);
            }
            let _ = ready_tx.send(Err(CoreError::HotplugInit {
                message: format!("RegisterDeviceNotificationW failed: {err}"),
                source: Some(err),
            }));
            return;
        }

        let window_destroyed = Arc::new(AtomicBool::new(false));
        let ctx_ptr = Box::into_raw(Box::new(WindowContext {
            tx,
            known_ports: initial_ports,
            hdevnotify,
            live_hwnd: Arc::clone(&live_hwnd),
            window_destroyed: Arc::clone(&window_destroyed),
        }));

        // SAFETY: `hwnd` is owned by this thread and `ctx_ptr` is heap-allocated
        // via `Box::into_raw`, to be reclaimed exactly once in `WM_DESTROY` or
        // `cleanup_window_if_still_alive`.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
        }
        live_hwnd.store(hwnd as isize, Ordering::Release);

        if ready_tx.send(Ok(thread_id)).is_err() {
            cleanup_window_if_still_alive(hwnd, &live_hwnd, &window_destroyed);
            return;
        }

        debug!(thread_id, "Win32 COM port hotplug message loop started");

        // SAFETY: Standard blocking Win32 message loop (`GetMessageW` yields 0% idle CPU).
        let mut msg: MSG = unsafe { zeroed() };
        loop {
            let res = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if res <= 0 {
                if res < 0 {
                    let err = io::Error::last_os_error();
                    warn!(error = %err, "GetMessageW returned error; exiting hotplug loop");
                }
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        cleanup_window_if_still_alive(hwnd, &live_hwnd, &window_destroyed);
        debug!(
            thread_id,
            "Win32 COM port hotplug message loop exited cleanly"
        );
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_DEVICECHANGE => {
                let event_type = wparam as u32;
                if event_type == DBT_DEVICEARRIVAL || event_type == DBT_DEVICEREMOVECOMPLETE {
                    let should_dispatch = if lparam != 0 {
                        let hdr = lparam as *const DEV_BROADCAST_HDR;
                        // SAFETY: For `DBT_DEVICEARRIVAL` / `DBT_DEVICEREMOVECOMPLETE`
                        // with non-zero `lparam`, Win32 passes a pointer to a
                        // `DEV_BROADCAST_HDR`-prefixed struct valid during `wnd_proc`.
                        let hdr_ref = &*hdr;
                        (hdr_ref.dbch_size as usize) >= size_of::<DEV_BROADCAST_HDR>()
                            && hdr_ref.dbch_devicetype == DBT_DEVTYP_DEVICEINTERFACE
                    } else {
                        true
                    };

                    if should_dispatch {
                        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowContext;
                        if !ptr.is_null() {
                            let is_arrival = event_type == DBT_DEVICEARRIVAL;
                            let _ = catch_unwind(AssertUnwindSafe(|| {
                                // SAFETY: `ptr` was stored via `Box::into_raw` and is
                                // only reclaimed on this exact thread after zeroing
                                // `GWLP_USERDATA`.
                                let ctx = &mut *ptr;
                                handle_device_change(ctx, is_arrival);
                            }));
                        }
                    }
                }
                1
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut WindowContext;
                if !ptr.is_null() {
                    // SAFETY: `ptr` was created with `Box::into_raw` and has just been
                    // removed from `GWLP_USERDATA` on the owning thread; reclaiming it
                    // here guarantees a single drop with no aliasing or UAF.
                    let mut ctx = Box::from_raw(ptr);
                    ctx.live_hwnd.swap(0, Ordering::AcqRel);
                    ctx.window_destroyed.store(true, Ordering::Release);
                    if !ctx.hdevnotify.is_null() {
                        UnregisterDeviceNotification(ctx.hdevnotify);
                        ctx.hdevnotify = null_mut();
                    }
                    drop(ctx);
                }
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn handle_device_change(ctx: &mut WindowContext, is_arrival: bool) {
        match snapshot_current_ports() {
            Ok(current_ports) => {
                let events = diff_com_port_sets(&ctx.known_ports, &current_ports, is_arrival);
                ctx.known_ports = current_ports;
                for event in events {
                    debug!(?event, "emitting Win32 hotplug event");
                    let _ = ctx.tx.send(event);
                }
            }
            Err(err) => {
                warn!(
                    error = %err,
                    is_arrival,
                    "COM port enumeration failed during WM_DEVICECHANGE; emitting fallback event"
                );
                let fallback = if is_arrival {
                    HotplugEvent::DeviceArrived { port_name: None }
                } else {
                    HotplugEvent::DeviceRemoved { port_name: None }
                };
                let _ = ctx.tx.send(fallback);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use tokio::sync::broadcast;

    use super::HOTPLUG_CHANNEL_CAPACITY;
    use crate::error::CoreError;
    use crate::serial::traits::{HotplugEvent, HotplugWatcher};

    /// Non-Windows stub hotplug watcher for cross-platform compilation readiness.
    pub struct Win32HotplugWatcher {
        tx: broadcast::Sender<HotplugEvent>,
    }

    impl Win32HotplugWatcher {
        pub fn start() -> Result<Self, CoreError> {
            let (tx, _rx) = broadcast::channel(HOTPLUG_CHANNEL_CAPACITY);
            Ok(Self { tx })
        }
    }

    impl HotplugWatcher for Win32HotplugWatcher {
        fn subscribe(&self) -> broadcast::Receiver<HotplugEvent> {
            self.tx.subscribe()
        }
    }
}

pub use imp::Win32HotplugWatcher;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use crate::serial::traits::HotplugWatcher;

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn diff_emits_arrived_ports_in_natural_order() {
        let prev = set(&["COM1"]);
        let curr = set(&["COM1", "COM10", "COM3"]);
        let events = diff_com_port_sets(&prev, &curr, true);
        assert_eq!(
            events,
            vec![
                HotplugEvent::DeviceArrived {
                    port_name: Some("COM3".to_string()),
                },
                HotplugEvent::DeviceArrived {
                    port_name: Some("COM10".to_string()),
                },
            ]
        );
    }

    #[test]
    fn diff_emits_removed_ports_and_none_fallback_when_unchanged() {
        let prev = set(&["COM3", "COM7"]);
        let curr = set(&["COM3"]);
        assert_eq!(
            diff_com_port_sets(&prev, &curr, false),
            vec![HotplugEvent::DeviceRemoved {
                port_name: Some("COM7".to_string()),
            }]
        );

        assert_eq!(
            diff_com_port_sets(&curr, &curr, true),
            vec![HotplugEvent::DeviceArrived { port_name: None }]
        );
        assert_eq!(
            diff_com_port_sets(&curr, &curr, false),
            vec![HotplugEvent::DeviceRemoved { port_name: None }]
        );
    }

    #[cfg(windows)]
    #[test]
    fn win32_hotplug_watcher_starts_and_shuts_down_cleanly_twice() {
        let first = Win32HotplugWatcher::start().expect("first watcher should start");
        let _rx1 = first.subscribe();
        drop(first);

        // Second instance verifies `ERROR_CLASS_ALREADY_EXISTS` handling and clean drop.
        let second = Win32HotplugWatcher::start().expect("second watcher should start");
        let _rx2 = second.subscribe();
        drop(second);
    }
}
