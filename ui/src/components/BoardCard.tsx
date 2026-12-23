import type { BoardViewDto } from "../types/domain";
import { cleanHardwareLabel } from "../utils/format";
import { IosSwitch } from "./AppleControls";
import { CopyPill } from "./CopyPill";
import { GlassCard } from "./GlassCard";
import { EditIcon, PauseIcon, PlayIcon, TrashIcon } from "./Icons";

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
      summary: "已关闭",
      summaryColor: "var(--text-tertiary)",
    };
  }

  if (board.linkState === "reconnecting") {
    return {
      dotColor: "var(--status-orange)",
      summary: "重连中",
      summaryColor: "var(--status-orange-text)",
    };
  }

  if (board.linkState === "open_failed") {
    return {
      dotColor: "var(--status-red)",
      summary: board.coordinatorDetail
        ? `打开失败 · ${board.coordinatorDetail}`
        : "打开失败",
      summaryColor: "var(--status-red-text)",
    };
  }

  if (board.linkState === "disconnected") {
    return {
      dotColor: "var(--status-orange)",
      summary: "连接中",
      summaryColor: "var(--status-orange-text)",
    };
  }

  const clientText = `${board.humanClients} 终端`;

  if (board.manualPaused || board.coordinatorState === "manual_paused") {
    return {
      dotColor: "var(--status-orange)",
      summary: `${clientText} · 已暂停 AI`,
      summaryColor: "var(--status-orange-text)",
    };
  }

  if (board.coordinatorState === "human_interactive_lock") {
    const cmd = board.lastHumanCmd || board.coordinatorDetail;
    return {
      dotColor: "var(--status-orange)",
      summary: cmd ? `人工 · ${cmd}` : "人工保护中",
      summaryColor: "var(--status-orange-text)",
    };
  }

  if (board.coordinatorState === "human_typing" || board.humanActive) {
    const cmd = board.lastHumanCmd || board.coordinatorDetail;
    return {
      dotColor: "var(--status-orange)",
      summary: cmd ? `人工 · ${cmd}` : "人工输入中",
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
      style={{ opacity: board.enabled ? 1 : 0.78 }}
    >
      {/* Row 1: Flat 7px status dot + Alias + right-aligned IosSwitch */}
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <span
            className="status-dot"
            style={{ background: status.dotColor }}
          />
          <h3
            className="truncate text-[15px] font-semibold tracking-[-0.015em]"
            style={{ color: "var(--text-primary)" }}
            title={board.alias}
          >
            {board.alias}
          </h3>
        </div>
        <IosSwitch
          checked={board.enabled}
          disabled={busy}
          ariaLabel={`${board.enabled ? "关闭" : "开启"} ${board.alias}`}
          onChange={(next) => onToggleEnabled(board.id, next)}
        />
      </div>

      {/* Row 2: Quiet hardware metadata */}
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

      {/* Row 3: Interactive glass address tag + right-aligned concise state */}
      <div className="mt-3 flex items-center justify-between gap-2.5">
        <CopyPill
          text={tcpAddress}
          label={tcpAddress}
          size="xs"
          tabular
          onError={onCopyError}
          className="shrink-0"
        />
        <span
          className="min-w-0 truncate text-right text-[12px] font-medium tabular-nums"
          style={{ color: status.summaryColor }}
          title={status.summary}
        >
          {status.summary}
        </span>
      </div>

      {/* Row 4: Hairline-separated quiet footer actions */}
      <div
        className="mt-3 flex items-center justify-between gap-2 pt-2.5"
        style={{ borderTop: "1px solid var(--hairline)" }}
      >
        {board.enabled ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => onTogglePause(board.id, !isPausedOrLocked)}
            className="apple-ghost-action"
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
            className="apple-ghost-action"
          >
            <span>配置参数</span>
          </button>
        )}

        <div className="flex shrink-0 items-center gap-0.5">
          <button
            type="button"
            disabled={busy}
            onClick={() => onEdit(board)}
            title="编辑"
            aria-label={`编辑 ${board.alias}`}
            className="apple-icon-btn h-[26px] w-[26px]"
          >
            <EditIcon size={13.5} />
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => onDelete(board)}
            title="删除"
            aria-label={`删除 ${board.alias}`}
            className="apple-icon-btn apple-icon-btn-danger h-[26px] w-[26px]"
          >
            <TrashIcon size={13.5} />
          </button>
        </div>
      </div>
    </GlassCard>
  );
}
