import { useCallback, useMemo, useState } from "react";
import { formatErrorMessage } from "./api/tauri";
import { BoardEditModal } from "./components/BoardEditModal";
import { CloseIcon, SpinnerIcon } from "./components/Icons";
import { Sidebar } from "./components/Sidebar";
import { TitleBar } from "./components/TitleBar";
import { useDashboardSnapshot } from "./hooks/useDashboardSnapshot";
import { useTheme } from "./hooks/useTheme";
import { AgentServicePage } from "./pages/AgentServicePage";
import { DashboardPage } from "./pages/DashboardPage";
import { LiveLogPage } from "./pages/LiveLogPage";
import { SettingsPage } from "./pages/SettingsPage";
import type {
  BoardViewDto,
  DetectedPortDto,
  NavPage,
  ThemeMode,
} from "./types/domain";
import {
  DEFAULT_SERIAL_PARAMS,
  suggestBoardAlias,
  suggestNextTcpPort,
} from "./utils/format";

export function App() {
  const {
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
  } = useDashboardSnapshot();

  const [activePage, setActivePage] = useState<NavPage>("dashboard");
  const [selectedLogBoardId, setSelectedLogBoardId] = useState<string | null>(null);
  const [previewTheme, setPreviewTheme] = useState<ThemeMode | null>(null);

  // Add / Edit modal state
  const [modalOpen, setModalOpen] = useState(false);
  const [editingBoard, setEditingBoard] = useState<BoardViewDto | null>(null);
  const [modalInitialPort, setModalInitialPort] = useState<DetectedPortDto | null>(null);

  // Delete confirmation modal state
  const [pendingDeleteBoard, setPendingDeleteBoard] = useState<BoardViewDto | null>(null);

  const effectiveTheme: ThemeMode =
    previewTheme ?? snapshot?.settings.theme ?? "system";
  useTheme(effectiveTheme);

  const activeBoardsCount = useMemo(
    () => snapshot?.boards.filter((b) => b.enabled).length ?? 0,
    [snapshot?.boards],
  );

  const handleOpenAddModal = useCallback((port?: DetectedPortDto) => {
    setEditingBoard(null);
    setModalInitialPort(port ?? null);
    setModalOpen(true);
  }, []);

  const handleOpenEditModal = useCallback((board: BoardViewDto) => {
    setEditingBoard(board);
    setModalInitialPort(null);
    setModalOpen(true);
  }, []);

  const handleQuickAddPort = useCallback(
    (port: DetectedPortDto) => {
      if (!snapshot) return;
      const alias = suggestBoardAlias(port, port.portName, snapshot.boards);
      const tcpPort = suggestNextTcpPort(
        snapshot.boards,
        snapshot.settings.apiBindPort,
      );
      void saveBoard({
        id: null,
        alias,
        portName: port.portName,
        hardwareHint: port.description || null,
        serial: { ...DEFAULT_SERIAL_PARAMS },
        tcpPort,
        enabled: true,
        autoReconnect: true,
      });
    },
    [snapshot, saveBoard],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!pendingDeleteBoard) return;
    const target = pendingDeleteBoard;
    setPendingDeleteBoard(null);
    await removeBoard(target.id, target.alias);
  }, [pendingDeleteBoard, removeBoard]);

  const handleCopyError = useCallback(
    (err: unknown) => {
      showToast(`复制失败：${formatErrorMessage(err)}`, "error");
    },
    [showToast],
  );

  return (
    <div className="app-shell">
      <TitleBar />

      <div className="flex min-h-0 flex-1 overflow-hidden">
        <Sidebar
          activePage={activePage}
          onSelectPage={setActivePage}
          apiRunning={snapshot?.apiService.running ?? false}
          apiPort={snapshot?.apiService.port ?? 4000}
          activeBoardsCount={activeBoardsCount}
          totalBoardsCount={snapshot?.boards.length ?? 0}
          appVersion={snapshot?.appVersion ?? "0.1.0"}
        />

        <main className="relative flex min-w-0 flex-1 flex-col overflow-hidden px-7 py-6">
          {loading || !snapshot ? (
            <div className="flex h-full flex-col items-center justify-center gap-3">
              <SpinnerIcon
                size={22}
                className="animate-spin"
                style={{ color: "var(--accent)" }}
              />
              <div
                className="text-[13px]"
                style={{ color: "var(--text-secondary)" }}
              >
                正在从 Rust 内核同步设备状态...
              </div>
              {!loading && !snapshot && (
                <button
                  type="button"
                  onClick={() => void reloadSnapshot()}
                  className="apple-btn-secondary mt-1 px-4 py-1.5 text-[12.5px]"
                >
                  重新连接
                </button>
              )}
            </div>
          ) : (
            <>
              {activePage === "dashboard" && (
                <DashboardPage
                  boards={snapshot.boards}
                  detectedPorts={snapshot.detectedPorts}
                  apiService={snapshot.apiService}
                  globalManualPaused={snapshot.globalManualPaused}
                  scanningPorts={scanningPorts}
                  busyBoardIds={busyBoardIds}
                  onRefreshPorts={() => void refreshPorts()}
                  onOpenAddModal={handleOpenAddModal}
                  onQuickAddPort={handleQuickAddPort}
                  onEditBoard={handleOpenEditModal}
                  onDeleteBoard={setPendingDeleteBoard}
                  onToggleBoard={(id, enabled) => void setBoardEnabled(id, enabled)}
                  onToggleBoardPause={(id, paused) =>
                    void setBoardManualPause(id, paused)
                  }
                  onToggleGlobalPause={(paused) => void setAllManualPause(paused)}
                  onNavigateAgent={() => setActivePage("agent")}
                  onCopyError={handleCopyError}
                />
              )}

              {activePage === "logs" && (
                <LiveLogPage
                  boards={snapshot.boards}
                  logMaxLines={snapshot.settings.logMaxLines}
                  selectedBoardId={selectedLogBoardId}
                  onSelectBoardId={setSelectedLogBoardId}
                />
              )}

              {activePage === "agent" && (
                <AgentServicePage
                  apiService={snapshot.apiService}
                  boards={snapshot.boards}
                  onOpenCliDir={() => void openCliDirectory()}
                  onAddCliToPath={addCliPath}
                  onCopyError={handleCopyError}
                />
              )}

              {activePage === "settings" && (
                <SettingsPage
                  settings={snapshot.settings}
                  boards={snapshot.boards}
                  onRefreshSettings={refreshSettings}
                  onPreviewTheme={setPreviewTheme}
                  onSaveSettings={updateSettings}
                />
              )}
            </>
          )}
        </main>
      </div>

      {/* Add / Edit Board Modal */}
      {snapshot && (
        <BoardEditModal
          open={modalOpen}
          editingBoard={editingBoard}
          initialPort={modalInitialPort}
          existingBoards={snapshot.boards}
          detectedPorts={snapshot.detectedPorts}
          apiBindPort={snapshot.settings.apiBindPort}
          onClose={() => setModalOpen(false)}
          onSubmit={saveBoard}
        />
      )}

      {/* Delete Board Confirmation Modal */}
      {pendingDeleteBoard && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center p-4"
          style={{ background: "var(--modal-scrim)" }}
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setPendingDeleteBoard(null);
          }}
        >
          <div
            role="alertdialog"
            aria-modal="true"
            className="apple-modal w-full max-w-[380px] p-5"
          >
            <h2
              className="text-[15.5px] font-semibold tracking-[-0.01em]"
              style={{ color: "var(--text-primary)" }}
            >
              移除开发板「{pendingDeleteBoard.alias}」？
            </h2>
            <p
              className="mt-2 text-[13px] leading-relaxed tabular-nums"
              style={{ color: "var(--text-secondary)" }}
            >
              将停止 {pendingDeleteBoard.portName} 的串口共享并关闭本地 TCP 监听端口{" "}
              {pendingDeleteBoard.tcpPort}。随时可重新添加。
            </p>
            <div className="mt-5 flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setPendingDeleteBoard(null)}
                className="apple-btn-secondary px-3.5 py-1.5 text-[13px]"
              >
                取消
              </button>
              <button
                type="button"
                onClick={() => void handleConfirmDelete()}
                className="apple-btn-destructive px-3.5 py-1.5 text-[13px]"
              >
                确认移除
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Neutral Elevated Toast */}
      {toast && (
        <div className="pointer-events-none fixed bottom-5 right-5 z-50 flex justify-end">
          <div
            className="apple-modal pointer-events-auto flex max-w-[420px] items-center gap-2.5 rounded-[12px] px-3.5 py-2.5 text-[13px] font-medium"
            style={{ color: "var(--text-primary)" }}
          >
            <span
              className="status-dot"
              style={{
                background:
                  toast.kind === "error"
                    ? "var(--status-red)"
                    : toast.kind === "success"
                      ? "var(--status-green)"
                      : "var(--accent)",
              }}
            />
            <span className="leading-snug">{toast.text}</span>
            <button
              type="button"
              onClick={dismissToast}
              aria-label="关闭提示"
              className="apple-icon-btn h-6 w-6 shrink-0"
            >
              <CloseIcon size={13} />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

export default App;
