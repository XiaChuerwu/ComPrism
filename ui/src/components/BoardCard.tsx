import type { BoardViewDto } from "../types/domain";
import { cleanHardwareLabel } from "../utils/format";
import { CopyPill } from "./CopyPill";
import { GlassCard } from "./GlassCard";
import { EditIcon, PauseIcon, PlayIcon, TrashIcon } from "./Icons";
import { IosSwitch } from "./IosControls";

interface BoardCardProps {
  board: BoardViewDto;
  busy?: boolean;
  onToggleEnabled: (boardId: string, enabled: boolean) => void;
  onTogglePause: (boardId: string, paused: boolean) => void;
  onEdit: (board: BoardViewDto) => void;
  onDelete: (board: BoardViewDto) => void;
  onCopyError?: (err: unknown) => void;
}

interface StatusVisual {
  dotColor: string;
  summary: string;
  summaryColor: string;
}

function getBoardStatusVisual(board: BoardViewDto): StatusVisual {
  if (!board.enabled) {
    return {
      dotColor: "var(--status-gray)",
      summary: "未开启",
      summaryColor: "var(--text-tertiary)",
    };
  }

  if (board.linkState === "reconnecting") {
    return {
      dotColor: "var(--status-orange)",
      summary: "串口离线 · 重连中",
      summaryColor: "var(--status-orange-text)",
    };
  }

  if (board.linkState === "open_failed") {
    return {
      dotColor: "var(--status-red)",
      summary: board.coordinatorDetail
        ? `串口打开失败（${board.coordinatorDetail}）`
        : "串口打开失败",
      summaryColor: "var(--status-red-text)",
    };
  }

  if (board.linkState === "disconnected") {
    return {
      dotColor: "var(--status-orange)",
      summary: "正在连接串口",
      summaryColor: "var(--status-orange-text)",
    };
  }

  const clientText = `${board.humanClients} 个终端`;

  if (board.manualPaused || board.coordinatorState === "manual_paused") {
    return {
      dotColor: "var(--status-orange)",
      summary: `${clientText} · 已手动暂停 AI`,
      summaryColor: "var(--status-orange-text)",
    };
  }

  if (board.coordinatorState === "human_interactive_lock") {
    const cmd = board.lastHumanCmd || board.coordinatorDetail;
    return {
      dotColor: "var(--status-orange)",
      summary: cmd ? `人工操作中（${cmd}）` : "人工交互保护中",
      summaryColor: "var(--status-orange-text)",
    };
  }

  if (board.coordinatorState === "human_typing" || board.humanActive) {
    const cmd = board.lastHumanCmd || board.coordinatorDetail;
    return {
      dotColor: "var(--status-orange)",
      summary: cmd ? `人工输入中（${cmd}）` : "人工输入中",
      summaryColor: "var(--status-orange-text)",
    };
  }

  if (board.coordinatorState === "agent_running") {
    return {
      dotColor: "var(--status-green)",
      summary: `${clientText} · Agent 执行中`,
      summaryColor: "var(--status-green-text)",
    };
  }

  return {
    dotColor: "var(--status-green)",
    summary: `${clientText} · 空闲`,
    summaryColor: "var(--text-secondary)",
  };
}

export function BoardCard({
  board,
  busy = false,
  onToggleEnabled,
  onTogglePause,
  onEdit,
  onDelete,
  onCopyError,
}: BoardCardProps) {
  const status = getBoardStatusVisual(board);
  const hwLabel = cleanHardwareLabel(
    board.friendlyName,
    board.hardwareHint,
    board.portName,
  );
  const tcpAddress = `127.0.0.1:${board.tcpPort}`;
  const isPausedOrLocked =
    board.manualPaused ||
    board.coordinatorState === "manual_paused" ||
    board.coordinatorState === "human_interactive_lock";

  return (
    <GlassCard
      interactive
      padding="md"
      className="flex flex-col justify-between"
      style={{ opacity: board.enabled ? 1 : 0.85 }}
    >
      {/* Header: Flat 7px status dot + Board alias + Edit/Delete */}
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span
              className="status-dot"
              style={{ background: status.dotColor }}
            />
            <h3
              className="truncate text-[15px] font-semibold tracking-[-0.01em]"
              style={{ color: "var(--text-primary)" }}
              title={board.alias}
            >
              {board.alias}
            </h3>
          </div>
          <p
            className="mt-1 truncate text-[12px] tabular-nums"
            style={{ color: "var(--text-secondary)" }}
            title={`${board.portName} · ${hwLabel} · ${board.serial.baudRate}`}
          >
            <span>{board.portName}</span>
            <span className="mx-1.5" style={{ color: "var(--text-tertiary)" }}>
              ·
            </span>
            <span>{hwLabel}</span>
            <span className="mx-1.5" style={{ color: "var(--text-tertiary)" }}>
              ·
            </span>
            <span>{board.serial.baudRate}</span>
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          <button
            type="button"
            disabled={busy}
            onClick={() => onEdit(board)}
            title="编辑串口配置"
            aria-label={`编辑 ${board.alias}`}
            className="apple-icon-btn"
          >
            <EditIcon size={14} />
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => onDelete(board)}
            title="移除板卡"
            aria-label={`移除 ${board.alias}`}
            className="apple-icon-btn apple-icon-btn-danger"
          >
            <TrashIcon size={14} />
          </button>
        </div>
      </div>

      {/* Middle: TCP copy action + calm single-line status */}
      <div className="mt-3.5 flex flex-col gap-2">
        <div className="flex items-center">
          <CopyPill
            text={tcpAddress}
            label={`TCP ${tcpAddress}`}
            tabular
            onError={onCopyError}
            className="max-w-full"
          />
        </div>
        <div
          className="truncate text-[12.5px] font-medium"
          style={{ color: status.summaryColor }}
          title={status.summary}
        >
          {status.summary}
        </div>
      </div>

      {/* Footer: Pause/Resume AI + real iOS switch */}
      <div
        className="mt-4 flex items-center justify-between gap-2 pt-3"
        style={{ borderTop: "1px solid var(--hairline)" }}
      >
        {board.enabled ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => onTogglePause(board.id, !isPausedOrLocked)}
            className="apple-btn-secondary px-2.5 py-1.5 text-[12px]"
            style={{
              color: isPausedOrLocked
                ? "var(--status-orange-text)"
                : "var(--text-secondary)",
            }}
          >
            {isPausedOrLocked ? <PlayIcon size={12} /> : <PauseIcon size={12} />}
            <span>{isPausedOrLocked ? "恢复 AI" : "暂停 AI"}</span>
          </button>
        ) : (
          <button
            type="button"
            disabled={busy}
            onClick={() => onEdit(board)}
            className="apple-btn-secondary px-2.5 py-1.5 text-[12px]"
            style={{ color: "var(--text-secondary)" }}
          >
            <EditIcon size={12} />
            <span>配置参数</span>
          </button>
        )}

        <div className="flex items-center gap-2.5">
          <span
            className="text-[12px] font-medium"
            style={{
              color: board.enabled
                ? "var(--status-green-text)"
                : "var(--text-tertiary)",
            }}
          >
            {board.enabled ? "已开启" : "已关闭"}
          </span>
          <IosSwitch
            checked={board.enabled}
            disabled={busy}
            ariaLabel={`${board.enabled ? "关闭" : "开启"} ${board.alias} 串口共享`}
            onChange={(next) => onToggleEnabled(board.id, next)}
          />
        </div>
      </div>
    </GlassCard>
  );
}
