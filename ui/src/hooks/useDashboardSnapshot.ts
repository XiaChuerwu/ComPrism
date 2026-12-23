import { useCallback, useEffect, useRef, useState } from "react";
import {
  addCliToUserPath,
  deleteBoard,
  formatErrorMessage,
  getDashboardSnapshot,
  getSettings,
  onBoardsUpdated,
  onThemeChanged,
  openCliDir,
  saveSettings,
  scanComPorts,
  setGlobalManualPause,
  setManualPause,
  toggleBoard,
  upsertBoard,
} from "../api/tauri";
import type {
  DashboardSnapshotDto,
  UpdateSettingsInput,
  UpsertBoardInput,
} from "../types/domain";

export interface ToastMessage {
  id: number;
  kind: "info" | "success" | "error";
  text: string;
}

export function useDashboardSnapshot() {
  const [snapshot, setSnapshot] = useState<DashboardSnapshotDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [scanningPorts, setScanningPorts] = useState(false);
  const [busyBoardIds, setBusyBoardIds] = useState<Record<string, boolean>>({});
  const [toast, setToast] = useState<ToastMessage | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const toastSeqRef = useRef(0);

  const dismissToast = useCallback(() => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
      toastTimerRef.current = null;
    }
    setToast(null);
  }, []);

  const showToast = useCallback((text: string, kind: ToastMessage["kind"] = "info") => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    const id = ++toastSeqRef.current;
    setToast({ id, kind, text });
    toastTimerRef.current = window.setTimeout(() => {
      setToast((curr) => (curr?.id === id ? null : curr));
      toastTimerRef.current = null;
    }, kind === "error" ? 4200 : 2400);
  }, []);

  const reloadSnapshot = useCallback(async () => {
    try {
      const next = await getDashboardSnapshot();
      setSnapshot(next);
    } catch (err) {
      showToast(`读取状态失败：${formatErrorMessage(err)}`, "error");
    } finally {
      setLoading(false);
    }
  }, [showToast]);

  // Initial snapshot load + Tauri backend push subscriptions
  useEffect(() => {
    let active = true;
    void reloadSnapshot();

    const unlistenFns: Array<() => void> = [];

    void onBoardsUpdated((boards) => {
      if (!active) return;
      setSnapshot((prev) => {
        if (!prev) return prev;
        const globalManualPaused =
          boards.length > 0 && boards.every((b) => !b.enabled || b.manualPaused);
        return {
          ...prev,
          boards,
          globalManualPaused:
            boards.some((b) => b.enabled) ? globalManualPaused : prev.globalManualPaused,
        };
      });
    }).then((fn) => {
      if (active) {
        unlistenFns.push(fn);
      } else {
        fn();
      }
    });

    void onThemeChanged((theme) => {
      if (!active) return;
      setSnapshot((prev) =>
        prev
          ? {
              ...prev,
              settings: { ...prev.settings, theme },
            }
          : prev,
      );
    }).then((fn) => {
      if (active) {
        unlistenFns.push(fn);
      } else {
        fn();
      }
    });

    return () => {
      active = false;
      for (const unlisten of unlistenFns) {
        unlisten();
      }
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
    };
  }, [reloadSnapshot]);

  const markBoardBusy = useCallback((boardId: string, busy: boolean) => {
    setBusyBoardIds((prev) => {
      if (busy) return { ...prev, [boardId]: true };
      const copy = { ...prev };
      delete copy[boardId];
      return copy;
    });
  }, []);

  const refreshPorts = useCallback(async () => {
    setScanningPorts(true);
    try {
      const detectedPorts = await scanComPorts();
      setSnapshot((prev) => (prev ? { ...prev, detectedPorts } : prev));
      showToast(`已扫描到 ${detectedPorts.length} 个物理串口`, "success");
    } catch (err) {
      showToast(`刷新串口失败：${formatErrorMessage(err)}`, "error");
    } finally {
      setScanningPorts(false);
    }
  }, [showToast]);

  const saveBoard = useCallback(
    async (input: UpsertBoardInput): Promise<boolean> => {
      try {
        const next = await upsertBoard(input);
        setSnapshot(next);
        showToast(input.id ? `已更新 ${input.alias}` : `已添加 ${input.alias}`, "success");
        return true;
      } catch (err) {
        showToast(`保存板卡失败：${formatErrorMessage(err)}`, "error");
        return false;
      }
    },
    [showToast],
  );

  const removeBoard = useCallback(
    async (boardId: string, alias: string): Promise<boolean> => {
      markBoardBusy(boardId, true);
      try {
        const next = await deleteBoard(boardId);
        setSnapshot(next);
        showToast(`已移除 ${alias}`, "info");
        return true;
      } catch (err) {
        showToast(`移除板卡失败：${formatErrorMessage(err)}`, "error");
        return false;
      } finally {
        markBoardBusy(boardId, false);
      }
    },
    [markBoardBusy, showToast],
  );

  const setBoardEnabled = useCallback(
    async (boardId: string, enabled: boolean) => {
      markBoardBusy(boardId, true);
      try {
        const next = await toggleBoard(boardId, enabled);
        setSnapshot(next);
      } catch (err) {
        showToast(`${enabled ? "开启" : "关闭"}共享失败：${formatErrorMessage(err)}`, "error");
      } finally {
        markBoardBusy(boardId, false);
      }
    },
    [markBoardBusy, showToast],
  );

  const setBoardManualPause = useCallback(
    async (boardId: string, paused: boolean) => {
      markBoardBusy(boardId, true);
      try {
        const next = await setManualPause(boardId, paused);
        setSnapshot(next);
        showToast(paused ? "已暂停该板卡 Agent 写入" : "已恢复该板卡 Agent 写入", "info");
      } catch (err) {
        showToast(`切换暂停状态失败：${formatErrorMessage(err)}`, "error");
      } finally {
        markBoardBusy(boardId, false);
      }
    },
    [markBoardBusy, showToast],
  );

  const setAllManualPause = useCallback(
    async (paused: boolean) => {
      try {
        const next = await setGlobalManualPause(paused);
        setSnapshot(next);
        showToast(paused ? "已全局暂停所有 Agent 写入" : "已全局恢复 Agent 写入", "info");
      } catch (err) {
        showToast(`切换全局暂停失败：${formatErrorMessage(err)}`, "error");
      }
    },
    [showToast],
  );

  const refreshSettings = useCallback(async () => {
    try {
      const latest = await getSettings();
      setSnapshot((prev) => {
        if (!prev) return prev;
        const same =
          prev.settings.apiBindPort === latest.apiBindPort &&
          prev.settings.theme === latest.theme &&
          prev.settings.autostart === latest.autostart &&
          prev.settings.humanIdleTimeoutMs === latest.humanIdleTimeoutMs &&
          prev.settings.logMaxLines === latest.logMaxLines &&
          prev.settings.logMaxBytes === latest.logMaxBytes &&
          prev.settings.interactiveKeywords.length === latest.interactiveKeywords.length &&
          prev.settings.interactiveKeywords.every(
            (kw, idx) => kw === latest.interactiveKeywords[idx],
          );
        if (same) return prev;
        return { ...prev, settings: latest };
      });
    } catch {
      // Non-fatal background sync on Settings tab mount
    }
  }, []);

  const updateSettings = useCallback(
    async (input: UpdateSettingsInput): Promise<boolean> => {
      try {
        const next = await saveSettings(input);
        setSnapshot(next);
        showToast("设置已保存生效", "success");
        return true;
      } catch (err) {
        showToast(`保存设置失败：${formatErrorMessage(err)}`, "error");
        return false;
      }
    },
    [showToast],
  );

  const openCliDirectory = useCallback(async () => {
    try {
      const path = await openCliDir();
      showToast(`已打开目录：${path}`, "info");
    } catch (err) {
      showToast(`打开 CLI 目录失败：${formatErrorMessage(err)}`, "error");
    }
  }, [showToast]);

  const addCliPath = useCallback(async () => {
    try {
      const apiService = await addCliToUserPath();
      setSnapshot((prev) => (prev ? { ...prev, apiService } : prev));
      showToast("已将 cprism 目录添加到当前用户 PATH（新终端生效）", "success");
    } catch (err) {
      showToast(`添加到 PATH 失败：${formatErrorMessage(err)}`, "error");
    }
  }, [showToast]);

  return {
    snapshot,
    loading,
    scanningPorts,
    busyBoardIds,
    toast,
    showToast,
    dismissToast,
    reloadSnapshot,
    refreshPorts,
    saveBoard,
    removeBoard,
    setBoardEnabled,
    setBoardManualPause,
    setAllManualPause,
    refreshSettings,
    updateSettings,
    openCliDirectory,
    addCliPath,
  };
}
