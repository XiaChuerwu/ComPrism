import { useMemo } from "react";
import type {
  ApiServiceInfoDto,
  BoardViewDto,
  DetectedPortDto,
} from "../types/domain";
import { findUnconfiguredPorts } from "../utils/format";
import { BoardCard } from "../components/BoardCard";
import { CopyPill } from "../components/CopyPill";
import { GlassCard } from "../components/GlassCard";
import {
  PauseIcon,
  PlayIcon,
  PlusIcon,
  RefreshIcon,
  UsbPortIcon,
} from "../components/Icons";

interface DashboardPageProps {
  boards: BoardViewDto[];
  detectedPorts: DetectedPortDto[];
  apiService: ApiServiceInfoDto;
  globalManualPaused: boolean;
  scanningPorts: boolean;
  busyBoardIds: Record<string, boolean>;
  onRefreshPorts: () => void;
  onOpenAddModal: (port?: DetectedPortDto) => void;
  onQuickAddPort: (port: DetectedPortDto) => void;
  onEditBoard: (board: BoardViewDto) => void;
  onDeleteBoard: (board: BoardViewDto) => void;
  onToggleBoard: (boardId: string, enabled: boolean) => void;
  onToggleBoardPause: (boardId: string, paused: boolean) => void;
  onToggleGlobalPause: (paused: boolean) => void;
  onNavigateAgent: () => void;
  onCopyError: (err: unknown) => void;
}

export function DashboardPage({
  boards,
  detectedPorts,
  apiService,
  globalManualPaused,
  scanningPorts,
  busyBoardIds,
  onRefreshPorts,
  onOpenAddModal,
  onQuickAddPort,
  onEditBoard,
  onDeleteBoard,
  onToggleBoard,
  onToggleBoardPause,
  onToggleGlobalPause,
  onNavigateAgent,
  onCopyError,
}: DashboardPageProps) {
  const unconfiguredPorts = useMemo(
    () => findUnconfiguredPorts(detectedPorts, boards),
    [detectedPorts, boards],
  );
  const enabledCount = useMemo(
    () => boards.filter((b) => b.enabled).length,
    [boards],
  );

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Page Header */}
      <div className="flex shrink-0 flex-wrap items-start justify-between gap-3">
        <div>
          <h1
            className="text-[22px] font-semibold leading-tight tracking-[-0.02em]"
            style={{ color: "var(--text-primary)" }}
          >
            设备串口
          </h1>
          <p
            className="mt-1 text-[13px]"
            style={{ color: "var(--text-secondary)" }}
          >
            一次配置长期复用，多路终端与 AI Agent 并行共享
          </p>
        </div>

        <div className="flex items-center gap-2">
          {enabledCount > 0 && (
            <button
              type="button"
              onClick={() => onToggleGlobalPause(!globalManualPaused)}
              className="apple-btn-secondary px-3 py-1.5 text-[13px]"
              style={{
                color: globalManualPaused
                  ? "var(--status-orange-text)"
                  : "var(--text-secondary)",
              }}
              title={
                globalManualPaused
                  ? "恢复全部板卡的 AI 写入"
                  : "临时暂停全部板卡的 AI 写入"
              }
            >
              {globalManualPaused ? <PlayIcon size={13} /> : <PauseIcon size={13} />}
              <span>{globalManualPaused ? "全局恢复 AI" : "全局暂停 AI"}</span>
            </button>
          )}

          <button
            type="button"
            disabled={scanningPorts}
            onClick={onRefreshPorts}
            className="apple-btn-secondary px-3 py-1.5 text-[13px]"
          >
            <RefreshIcon
              size={14}
              className={scanningPorts ? "animate-spin" : ""}
            />
            <span>{scanningPorts ? "扫描中" : "刷新"}</span>
          </button>

          <button
            type="button"
            onClick={() => onOpenAddModal()}
            className="apple-btn-primary px-3.5 py-1.5 text-[13px]"
          >
            <PlusIcon size={14} />
            <span>添加串口</span>
          </button>
        </div>
      </div>

      {/* Main Scrollable Content */}
      <div className="apple-scroll mt-6 flex-1 overflow-y-auto pr-1 pb-4">
        <div className="flex flex-col gap-6">
          {boards.length > 0 ? (
            <section aria-label="已配置开发板">
              <div className="grid grid-cols-1 gap-3.5 lg:grid-cols-2">
                {boards.map((board) => (
                  <BoardCard
                    key={board.id}
                    board={board}
                    busy={Boolean(busyBoardIds[board.id])}
                    onToggleEnabled={onToggleBoard}
                    onTogglePause={onToggleBoardPause}
                    onEdit={onEditBoard}
                    onDelete={onDeleteBoard}
                    onCopyError={onCopyError}
                  />
                ))}
              </div>
            </section>
          ) : (
            <GlassCard padding="lg" className="flex flex-wrap items-center justify-between gap-4">
              <div>
                <h2
                  className="text-[15px] font-semibold"
                  style={{ color: "var(--text-primary)" }}
                >
                  尚未配置开发板串口
                </h2>
                <p
                  className="mt-1 text-[13px]"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {detectedPorts.length > 0
                    ? "已在下方识别到接入的物理串口，可直接配置或一键开启共享。"
                    : "插入 USB 转串口设备后点击「刷新」，或手动添加串口配置。"}
                </p>
              </div>
              <button
                type="button"
                onClick={() => onOpenAddModal()}
                className="apple-btn-primary px-3.5 py-2 text-[13px]"
              >
                <PlusIcon size={14} />
                <span>手动添加串口</span>
              </button>
            </GlassCard>
          )}

          {/* Unconfigured detected ports — clean iOS Inset Grouped List */}
          {unconfiguredPorts.length > 0 && (
            <section aria-label="发现的新串口">
              <div className="mb-2 flex items-baseline justify-between px-1">
                <h2
                  className="text-[13px] font-medium"
                  style={{ color: "var(--text-secondary)" }}
                >
                  发现的新串口
                </h2>
                <span
                  className="text-[12px] tabular-nums"
                  style={{ color: "var(--text-tertiary)" }}
                >
                  {unconfiguredPorts.length} 个未配置
                </span>
              </div>

              <GlassCard padding="none">
                {unconfiguredPorts.map((port, idx) => (
                  <div key={port.portName}>
                    {idx > 0 && (
                      <div
                        className="ml-4"
                        style={{ borderTop: "1px solid var(--hairline)" }}
                      />
                    )}
                    <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                      <div className="flex min-w-0 flex-1 items-center gap-3">
                        <UsbPortIcon
                          size={16}
                          className="shrink-0"
                          style={{ color: "var(--text-secondary)" }}
                        />
                        <div className="min-w-0 flex-1">
                          <div
                            className="text-[13.5px] font-medium tabular-nums"
                            style={{ color: "var(--text-primary)" }}
                          >
                            {port.portName}
                          </div>
                          {(port.description || port.friendlyName) && (
                            <div
                              className="mt-0.5 truncate text-[12px]"
                              style={{ color: "var(--text-secondary)" }}
                              title={port.friendlyName}
                            >
                              {port.description || port.friendlyName}
                            </div>
                          )}
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-2">
                        <button
                          type="button"
                          onClick={() => onQuickAddPort(port)}
                          className="apple-btn-primary px-3 py-1.5 text-[12px]"
                        >
                          一键开启
                        </button>
                        <button
                          type="button"
                          onClick={() => onOpenAddModal(port)}
                          className="apple-btn-secondary px-3 py-1.5 text-[12px]"
                        >
                          配置
                        </button>
                      </div>
                    </div>
                  </div>
                ))}
              </GlassCard>
            </section>
          )}
        </div>
      </div>

      {/* Understated bottom Agent service bar */}
      <footer
        className="mt-2 flex shrink-0 flex-wrap items-center justify-between gap-3 pt-3.5"
        style={{ borderTop: "1px solid var(--hairline)" }}
      >
        <div className="flex min-w-0 items-center gap-2 text-[12.5px]">
          <span
            className="status-dot"
            style={{
              background: apiService.running
                ? "var(--status-green)"
                : "var(--status-gray)",
            }}
          />
          <span
            className="font-medium"
            style={{ color: "var(--text-primary)" }}
          >
            {apiService.running ? "Agent 服务" : "Agent 服务未启动"}
          </span>
          <span style={{ color: "var(--text-tertiary)" }}>·</span>
          <span
            className="tabular-nums selectable"
            style={{ color: "var(--text-secondary)" }}
          >
            {apiService.bindHost}:{apiService.port}
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <CopyPill
            text={apiService.mcpUrl}
            label="复制 MCP"
            copiedLabel="已复制 MCP"
            onError={onCopyError}
          />
          <button
            type="button"
            onClick={onNavigateAgent}
            className="px-2 py-1 text-[12.5px] font-medium cursor-pointer transition-opacity duration-150 hover:opacity-75"
            style={{ color: "var(--accent)" }}
          >
            接入指南
          </button>
        </div>
      </footer>
    </div>
  );
}
