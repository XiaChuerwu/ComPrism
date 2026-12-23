use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::watch;
use tracing::debug;

/// Generation counter used to coalesce rapid window destroy/recreate sequences
/// so only the latest trim schedule runs.
static TRIM_GENERATION: AtomicU64 = AtomicU64::new(0);

/// First trim delay after window destruction / minimized startup (`T + 1.5s`).
const FIRST_TRIM_DELAY: Duration = Duration::from_millis(1_500);

/// Second trim delay (`T + 4.0s` total) to reclaim delayed WebView2 COM/GPU
/// teardown pages.
const SECOND_TRIM_EXTRA_DELAY: Duration = Duration::from_millis(2_500);

/// Requests Windows to trim cold pages from the current process's working set.
///
/// Returns `true` if the Win32 working-set trim call succeeded.
#[cfg(windows)]
pub fn trim_working_set() -> bool {
    use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
    use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // SAFETY: `GetCurrentProcess` returns a pseudo-handle valid for the lifetime
    // of the process; `K32EmptyWorkingSet` and `SetProcessWorkingSetSizeEx`
    // safely hint the Windows memory manager to trim idle pages.
    let (empty_ok, ws_ok) = unsafe {
        let process = GetCurrentProcess();
        let empty = K32EmptyWorkingSet(process) != 0;
        let ws = SetProcessWorkingSetSizeEx(process, usize::MAX, usize::MAX, 0) != 0;
        (empty, ws)
    };
    debug!(
        empty_working_set_ok = empty_ok,
        set_ws_size_ok = ws_ok,
        "executed Win32 working set trim"
    );
    empty_ok || ws_ok
}

#[cfg(not(windows))]
pub fn trim_working_set() -> bool {
    false
}

/// Schedules a two-stage working set trim (`T + 1.5s` and `T + 4.0s`) on the
/// provided Tokio runtime handle, aborting immediately if the main UI window
/// is recreated in the meantime.
pub fn schedule_working_set_trim(
    runtime: &tokio::runtime::Handle,
    mut ui_alive_rx: watch::Receiver<bool>,
) {
    let generation = TRIM_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    runtime.spawn(async move {
        if !sleep_while_ui_dead(FIRST_TRIM_DELAY, &mut ui_alive_rx, generation).await {
            return;
        }
        let _ = trim_working_set();

        if !sleep_while_ui_dead(SECOND_TRIM_EXTRA_DELAY, &mut ui_alive_rx, generation).await {
            return;
        }
        let _ = trim_working_set();
    });
}

async fn sleep_while_ui_dead(
    delay: Duration,
    ui_alive_rx: &mut watch::Receiver<bool>,
    generation: u64,
) -> bool {
    if *ui_alive_rx.borrow() || TRIM_GENERATION.load(Ordering::Acquire) != generation {
        return false;
    }

    let timed_out = tokio::select! {
        _ = tokio::time::sleep(delay) => true,
        _ = ui_alive_rx.wait_for(|alive| *alive) => false,
    };
    timed_out && TRIM_GENERATION.load(Ordering::Acquire) == generation && !*ui_alive_rx.borrow()
}
