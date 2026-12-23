import { useCallback, useMemo, useState } from "react";
import { formatErrorMessage } from "./api/tauri";
import { AppleAlertSheet, AppleHudToast } from "./components/AppleControls";
import { BoardEditModal } from "./components/BoardEditModal";
import { SpinnerIcon } from "./components/Icons";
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

  // Delete confirmation alert sheet state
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
      {/* Full-height FlClash / macOS translucent sidebar */}
      <Sidebar
        activePage={activePage}
        onSelectPage={setActivePage}
        apiRunning={snapshot?.apiService.running ?? false}
        apiPort={snapshot?.apiService.port ?? 4000}
        activeBoardsCount={activeBoardsCount}
        totalBoardsCount={snapshot?.boards.length ?? 0}
        appVersion={snapshot?.appVersion ?? "0.1.0"}
      />

      {/* Right content column with quiet top drag bar + standard 3 Windows buttons */}
      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <TitleBar />

        <main className="relative flex min-h-0 flex-1 flex-col overflow-hidden px-6 pt-1 pb-5">
          {loading || !snapshot ? (
            <div className="flex h-full flex-col items-center justify-center gap-3">
              <SpinnerIcon
                size={20}
                className="animate-spin"
                style={{ color: "var(--accent)" }}
              />
              <div
                className="text-[13px]"
                style={{ color: "var(--text-secondary)" }}
              >
                正在同步设备状态...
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

      {/* Compact macOS/iOS Frosted Alert Sheet for Board Deletion */}
      <AppleAlertSheet
        open={Boolean(pendingDeleteBoard)}
        title={
          pendingDeleteBoard
            ? `删除「${pendingDeleteBoard.alias}」？`
            : ""
        }
        message={
          pendingDeleteBoard
            ? `将停止 ${pendingDeleteBoard.portName} 共享并关闭端口 ${pendingDeleteBoard.tcpPort}`
            : ""
        }
        cancelLabel="取消"
        confirmLabel="删除"
        destructive
        onCancel={() => setPendingDeleteBoard(null)}
        onConfirm={() => void handleConfirmDelete()}
      />

      {/* Top-Center Floating Frosted Glass HUD Toast */}
      <AppleHudToast toast={toast} onDismiss={dismissToast} />
    </div>
  );
}

export default App;
