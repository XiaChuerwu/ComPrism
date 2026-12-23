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

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Crisp Page Header — ZERO filler subtitle */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-3">
        <h1
          className="text-[20px] font-semibold leading-tight tracking-[-0.02em]"
          style={{ color: "var(--text-primary)" }}
        >
          设备串口
        </h1>

        <div className="flex items-center gap-2">
          {boards.length > 0 && (
            <button
              type="button"
              onClick={() => onToggleGlobalPause(!globalManualPaused)}
              className="apple-btn-secondary h-[30px] px-2.5 text-[12.5px]"
              style={{
                color: globalManualPaused
                  ? "var(--status-orange-text)"
                  : "var(--text-secondary)",
              }}
              title={globalManualPaused ? "恢复全部 AI 写入" : "暂停全部 AI 写入"}
            >
              {globalManualPaused ? <PlayIcon size={12.5} /> : <PauseIcon size={12.5} />}
              <span>{globalManualPaused ? "恢复全部 AI" : "暂停全部 AI"}</span>
            </button>
          )}

          <button
            type="button"
            disabled={scanningPorts}
            onClick={onRefreshPorts}
            aria-label="刷新串口"
            title="刷新串口"
            className="apple-btn-secondary h-[30px] w-[30px] p-0"
          >
            <RefreshIcon
              size={14}
              className={scanningPorts ? "animate-spin" : ""}
            />
          </button>

          <button
            type="button"
            onClick={() => onOpenAddModal()}
            className="apple-btn-primary h-[30px] px-3 text-[12.5px]"
          >
            <PlusIcon size={14} />
            <span>添加</span>
          </button>
        </div>
      </div>

      {/* Main Scrollable Content */}
      <div className="apple-scroll mt-5 flex-1 overflow-y-auto pr-1 pb-3">
        <div className="flex flex-col gap-5">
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
            <GlassCard
              padding="lg"
              className="flex flex-wrap items-center justify-between gap-3"
            >
              <div>
                <div
                  className="text-[14.5px] font-semibold"
                  style={{ color: "var(--text-primary)" }}
                >
                  暂无设备串口
                </div>
                <p
                  className="mt-0.5 text-[12.5px]"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {detectedPorts.length > 0
                    ? "已在下方识别物理串口，可一键快速开启"
                    : "接入 USB 串口设备后刷新，或手动添加"}
                </p>
              </div>
              <button
                type="button"
                onClick={() => onOpenAddModal()}
                className="apple-btn-primary h-[32px] px-3.5 text-[12.5px]"
              >
                <PlusIcon size={14} />
                <span>添加串口</span>
              </button>
            </GlassCard>
          )}

          {/* Unconfigured detected ports — compact iOS Inset Grouped List */}
          {unconfiguredPorts.length > 0 && (
            <section aria-label="发现的新串口">
              <div className="mb-2 flex items-baseline justify-between px-1">
                <span
                  className="text-[12.5px] font-medium"
                  style={{ color: "var(--text-secondary)" }}
                >
                  发现的新串口
                </span>
                <span
                  className="text-[11.5px] tabular-nums"
                  style={{ color: "var(--text-tertiary)" }}
                >
                  {unconfiguredPorts.length}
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
                    <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                      <div className="flex min-w-0 flex-1 items-center gap-2.5">
                        <UsbPortIcon
                          size={15}
                          className="shrink-0"
                          style={{ color: "var(--text-secondary)" }}
                        />
                        <div className="min-w-0 flex-1">
                          <div
                            className="text-[13px] font-medium tabular-nums"
                            style={{ color: "var(--text-primary)" }}
                          >
                            {port.portName}
                          </div>
                          {(port.description || port.friendlyName) && (
                            <div
                              className="truncate text-[11.5px]"
                              style={{ color: "var(--text-secondary)" }}
                              title={port.friendlyName}
                            >
                              {port.description || port.friendlyName}
                            </div>
                          )}
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() => onQuickAddPort(port)}
                          className="apple-btn-primary h-[28px] px-2.5 text-[12px]"
                        >
                          快速开启
                        </button>
                        <button
                          type="button"
                          onClick={() => onOpenAddModal(port)}
                          className="apple-btn-secondary h-[28px] px-2.5 text-[12px]"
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

      {/* Slim translucent Liquid Glass Agent footer strip */}
      <footer className="liquid-glass mt-2 flex shrink-0 flex-wrap items-center justify-between gap-2.5 rounded-[11px] px-3.5 py-2">
        <div className="flex min-w-0 items-center gap-2 text-[12px]">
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
            Agent 服务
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
            copiedLabel="已复制"
            size="xs"
            onError={onCopyError}
          />
          <button
            type="button"
            onClick={onNavigateAgent}
            className="px-1.5 py-0.5 text-[12px] font-medium cursor-pointer transition-opacity duration-150 hover:opacity-75"
            style={{ color: "var(--accent)" }}
          >
            接入指南
          </button>
        </div>
      </footer>
    </div>
  );
}
