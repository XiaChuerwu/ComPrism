import { useMemo } from "react";
import type {
  ApiServiceInfoDto,
  BoardViewDto,
  DetectedPortDto,
} from "../types/domain";
import { findUnconfiguredPorts } from "../utils/format";
import { BoardCard } from "../components/BoardCard";
import { CopyPill } from "../components/CopyPill";
import {
  DashboardBlock,
  DashboardCard,
  DashboardChip,
} from "../components/GlassCard";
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

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Crisp FlClash Page Header */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-3">
        <h1 className="fl-page-title">设备串口</h1>

        <div className="flex items-center gap-2.5">
          {boards.length > 0 && (
            <button
              type="button"
              onClick={() => onToggleGlobalPause(!globalManualPaused)}
              className="fl-btn-surface h-[36px] px-3.5 text-[13px]"
              style={{
                background: globalManualPaused
                  ? "var(--warn-fill)"
                  : "var(--surface-card)",
                color: globalManualPaused
                  ? "var(--warn-ink)"
                  : "var(--on-surface-variant)",
              }}
              title={globalManualPaused ? "恢复全部 AI 写入" : "暂停全部 AI 写入"}
            >
              {globalManualPaused ? <PlayIcon size={13.5} /> : <PauseIcon size={13.5} />}
              <span>{globalManualPaused ? "恢复全部 AI" : "暂停全部 AI"}</span>
            </button>
          )}

          <button
            type="button"
            disabled={scanningPorts}
            onClick={onRefreshPorts}
            aria-label="刷新串口"
            title="刷新串口"
            className="fl-toolbar-icon-btn"
          >
            <RefreshIcon
              size={16}
              className={scanningPorts ? "animate-spin" : ""}
            />
          </button>

          <button
            type="button"
            onClick={() => onOpenAddModal()}
            className="fl-btn-primary h-[36px] px-4 text-[13.5px]"
          >
            <PlusIcon size={15} />
            <span>添加</span>
          </button>
        </div>
      </div>

      {/* Main Scrollable Content */}
      <div className="apple-scroll mt-5 flex-1 overflow-y-auto pr-1 pb-4">
        <div className="flex flex-col gap-5">
          {/* Configured Board Cards (2-column FlClash dashboard grid) */}
          {boards.length > 0 && (
            <section aria-label="已配置开发板">
              <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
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
          )}

          {/* Unconfigured detected physical ports — clean FlClash DashboardCard + DashboardBlock rows */}
          {unconfiguredPorts.length > 0 && (
            <section aria-label="发现的物理串口">
              <DashboardCard variant="dashboard" padding="md">
                <div className="mb-3.5 flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <UsbPortIcon
                      size={18}
                      style={{ color: "var(--on-surface-variant)" }}
                    />
                    <span
                      className="text-[14px] font-semibold"
                      style={{ color: "var(--on-surface)" }}
                    >
                      发现的物理串口
                    </span>
                  </div>
                  <DashboardChip
                    label={`${unconfiguredPorts.length} 个可用`}
                    tone="idle"
                  />
                </div>

                <div className="flex flex-col gap-2.5">
                  {unconfiguredPorts.map((port) => (
                    <DashboardBlock
                      key={port.portName}
                      className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
                    >
                      <div className="min-w-0 flex-1">
                        <div
                          className="text-[14px] leading-[19px] font-semibold tabular-nums"
                          style={{ color: "var(--on-surface)" }}
                        >
                          {port.portName}
                        </div>
                        {(port.description || port.friendlyName) && (
                          <div
                            className="mt-0.5 truncate text-[12.5px] leading-[17px]"
                            style={{ color: "var(--on-surface-variant)" }}
                            title={port.friendlyName}
                          >
                            {port.description || port.friendlyName}
                          </div>
                        )}
                      </div>

                      <div className="flex shrink-0 items-center gap-2">
                        <button
                          type="button"
                          onClick={() => onQuickAddPort(port)}
                          className="fl-btn-primary h-[32px] px-3.5 text-[12.5px]"
                        >
                          快速开启
                        </button>
                        <button
                          type="button"
                          onClick={() => onOpenAddModal(port)}
                          className="fl-btn-tonal h-[32px] px-3.5 text-[12.5px]"
                          style={{ background: "var(--surface-card)" }}
                        >
                          配置
                        </button>
                      </div>
                    </DashboardBlock>
                  ))}
                </div>
              </DashboardCard>
            </section>
          )}

          {/* Calm empty state ONLY when BOTH configured boards and detected ports are empty */}
          {boards.length === 0 && unconfiguredPorts.length === 0 && (
            <DashboardCard
              variant="dashboard"
              padding="lg"
              className="flex flex-col items-center justify-center py-10 text-center"
            >
              <UsbPortIcon
                size={28}
                style={{ color: "var(--on-surface-muted)" }}
              />
              <div
                className="mt-3 text-[15px] font-semibold"
                style={{ color: "var(--on-surface)" }}
              >
                未发现设备串口
              </div>
              <p
                className="mt-1 text-[13px]"
                style={{ color: "var(--on-surface-variant)" }}
              >
                接入 USB 串口设备后点击右上角刷新，或手动添加配置
              </p>
            </DashboardCard>
          )}
        </div>
      </div>

      {/* Pinned compact FlClash Agent Service strip */}
      <DashboardCard
        variant="compact"
        padding="none"
        className="mt-2 flex shrink-0 flex-wrap items-center justify-between gap-3 px-4 py-2.5"
      >
        <div className="flex min-w-0 items-center gap-2.5 text-[13px]">
          <span
            className="status-dot"
            style={{
              background: apiService.running ? "var(--ok-dot)" : "var(--idle-dot)",
            }}
          />
          <span
            className="font-semibold"
            style={{ color: "var(--on-surface)" }}
          >
            Agent 服务
          </span>
          <span style={{ color: "var(--on-surface-muted)" }}>·</span>
          <span
            className="tabular-nums selectable"
            style={{ color: "var(--on-surface-variant)" }}
          >
            {apiService.bindHost}:{apiService.port}
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-2.5">
          <CopyPill
            text={apiService.mcpUrl}
            label="复制 MCP"
            copiedLabel="已复制"
            size="xs"
            onError={onCopyError}
          />
          <button
            type="button"
            onClick={onNavigateAgent}
            className="px-1.5 py-1 text-[13px] font-medium cursor-pointer transition-opacity duration-150 hover:opacity-75"
            style={{ color: "var(--primary)" }}
          >
            接入指南
          </button>
        </div>
      </DashboardCard>
    </div>
  );
}
