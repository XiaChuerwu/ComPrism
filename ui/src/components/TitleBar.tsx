import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useState } from "react";
import { isTauriRuntime } from "../api/tauri";
import {
  PrismLogoIcon,
  WinCloseIcon,
  WinMaximizeIcon,
  WinMinimizeIcon,
  WinRestoreIcon,
} from "./Icons";

export function TitleBar() {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const win = getCurrentWindow();
    let active = true;

    void win
      .isMaximized()
      .then((val) => {
        if (active) setMaximized(val);
      })
      .catch(() => {});

    let unlisten: (() => void) | null = null;
    void win
      .onResized(() => {
        void win
          .isMaximized()
          .then((val) => {
            if (active) setMaximized(val);
          })
          .catch(() => {});
      })
      .then((fn) => {
        if (active) {
          unlisten = fn;
        } else {
          fn();
        }
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const handleMinimize = useCallback(() => {
    if (!isTauriRuntime()) return;
    void getCurrentWindow().minimize();
  }, []);

  const handleToggleMaximize = useCallback(() => {
    if (!isTauriRuntime()) {
      setMaximized((prev) => !prev);
      return;
    }
    const win = getCurrentWindow();
    void win.toggleMaximize().then(() =>
      win.isMaximized().then((val) => setMaximized(val)),
    );
  }, []);

  const handleClose = useCallback(() => {
    if (!isTauriRuntime()) return;
    void getCurrentWindow().close();
  }, []);

  return (
    <header
      className="flex shrink-0 items-center justify-between select-none"
      style={{
        height: "var(--titlebar-height)",
        background: "var(--titlebar-bg)",
        borderBottom: "1px solid var(--hairline)",
      }}
    >
      {/* Clean draggable window title region */}
      <div
        data-tauri-drag-region
        onDoubleClick={isTauriRuntime() ? undefined : handleToggleMaximize}
        className="flex h-full flex-1 items-center pl-4 pr-3"
      >
        <div
          data-tauri-drag-region
          className="flex items-center gap-2 pointer-events-none"
        >
          <PrismLogoIcon size={15} style={{ color: "var(--accent)" }} />
          <span
            className="text-[13px] font-medium tracking-[-0.01em]"
            style={{ color: "var(--text-primary)" }}
          >
            ComPrism
          </span>
        </div>
      </div>

      {/* Standard Windows top-right 3 controls ONLY (Min / Max-Restore / Close) */}
      <div className="flex h-full shrink-0 items-stretch">
        <button
          type="button"
          onClick={handleMinimize}
          aria-label="最小化"
          title="最小化"
          className="win-ctrl-btn"
        >
          <WinMinimizeIcon />
        </button>
        <button
          type="button"
          onClick={handleToggleMaximize}
          aria-label={maximized ? "还原" : "最大化"}
          title={maximized ? "还原" : "最大化"}
          className="win-ctrl-btn"
        >
          {maximized ? <WinRestoreIcon /> : <WinMaximizeIcon />}
        </button>
        <button
          type="button"
          onClick={handleClose}
          aria-label="关闭到托盘"
          title="关闭（缩入系统托盘后台运行）"
          className="win-ctrl-btn win-ctrl-btn-close"
        >
          <WinCloseIcon />
        </button>
      </div>
    </header>
  );
}
