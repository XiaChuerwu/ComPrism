import type { BoardViewDto } from "../types/domain";
import { cleanHardwareLabel } from "../utils/format";
import { FlSwitch } from "./AppleControls";
import { CopyPill } from "./CopyPill";
import {
  DashboardBlock,
  DashboardCard,
  DashboardChip,
  type DashboardChipTone,
} from "./GlassCard";
import { EditIcon, PauseIcon, PlayIcon, TrashIcon, UsbPortIcon } from "./Icons";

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
  tone: DashboardChipTone;
  label: string;
}

function getBoardStatusVisual(board: BoardViewDto): StatusVisual {
  if (!board.enabled) {
    return { tone: "idle", label: "已关闭" };
  }

  if (board.linkState === "reconnecting") {
    return { tone: "warn", label: "重连中" };
  }

  if (board.linkState === "open_failed") {
    return {
      tone: "error",
      label: board.coordinatorDetail
        ? `打开失败 · ${board.coordinatorDetail}`
        : "打开失败",
    };
  }

  if (board.linkState === "disconnected") {
    return { tone: "warn", label: "连接中" };
  }

  if (board.manualPaused || board.coordinatorState === "manual_paused") {
    return { tone: "warn", label: "已暂停 AI" };
  }

  if (board.coordinatorState === "human_interactive_lock") {
    const cmd = board.lastHumanCmd || board.coordinatorDetail;
    return {
      tone: "warn",
      label: cmd ? `人工 · ${cmd}` : "人工保护中",
    };
  }

  if (board.coordinatorState === "human_typing" || board.humanActive) {
    const cmd = board.lastHumanCmd || board.coordinatorDetail;
    return {
      tone: "warn",
      label: cmd ? `人工 · ${cmd}` : "人工输入中",
    };
  }

  if (board.coordinatorState === "agent_running") {
    return { tone: "ok", label: "Agent 执行中" };
  }

  return { tone: "ok", label: "空闲" };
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

  const showClients = board.enabled && board.linkState === "connected";

  return (
    <DashboardCard
      variant="dashboard"
      padding="md"
      className="flex flex-col justify-between gap-3.5"
      style={{ opacity: board.enabled ? 1 : 0.78 }}
    >
      {/* Row 1: DashboardCardHeader — icon + alias + DashboardChip + FlSwitch */}
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <UsbPortIcon
            size={18}
            className="shrink-0"
            style={{ color: "var(--on-surface-variant)" }}
          />
          <h3
            className="m-0 truncate text-[15px] leading-[20px] font-semibold tracking-[-0.01em]"
            style={{ color: "var(--on-surface)" }}
            title={board.alias}
          >
            {board.alias}
          </h3>
          <DashboardChip
            label={status.label}
            tone={status.tone}
            dot
            className="shrink-0"
          />
        </div>

        <FlSwitch
          checked={board.enabled}
          disabled={busy}
          ariaLabel={`${board.enabled ? "关闭" : "开启"} ${board.alias}`}
          onChange={(next) => onToggleEnabled(board.id, next)}
        />
      </div>

      {/* Row 2: Inner DashboardBlock (18px radius, tonal surface-block, ZERO borders) */}
      <DashboardBlock className="flex items-center justify-between gap-3 px-3.5 py-3">
        <div className="min-w-0 flex-1">
          <div
            className="truncate text-[13.5px] leading-[18px] font-semibold tabular-nums"
            style={{ color: "var(--on-surface)" }}
            title={`${board.portName} · ${board.serial.baudRate}`}
          >
            <span>{board.portName}</span>
            <span className="mx-1.5" style={{ color: "var(--on-surface-muted)" }}>
              ·
            </span>
            <span>{board.serial.baudRate}</span>
          </div>
          <div
            className="mt-0.5 truncate text-[12px] leading-[16px] tabular-nums"
            style={{ color: "var(--on-surface-variant)" }}
            title={showClients ? `${hwLabel} · ${board.humanClients} 终端` : hwLabel}
          >
            <span>{hwLabel}</span>
            {showClients && (
              <>
                <span className="mx-1.5" style={{ color: "var(--on-surface-muted)" }}>
                  ·
                </span>
                <span>{board.humanClients} 终端</span>
              </>
            )}
          </div>
        </div>

        <CopyPill
          text={tcpAddress}
          label={tcpAddress}
          size="xs"
          surface="block"
          tabular
          onError={onCopyError}
          className="shrink-0"
        />
      </DashboardBlock>

      {/* Row 3: Footer — subtle pause/resume pill on left, circular 32px icon buttons on right */}
      <div className="flex items-center justify-between gap-2">
        {board.enabled ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => onTogglePause(board.id, !isPausedOrLocked)}
            className="fl-btn-tonal h-[30px] px-3 text-[12.5px]"
            style={{
              background: isPausedOrLocked
                ? "var(--warn-fill)"
                : "var(--surface-block)",
              color: isPausedOrLocked
                ? "var(--warn-ink)"
                : "var(--on-surface-variant)",
            }}
          >
            {isPausedOrLocked ? <PlayIcon size={12.5} /> : <PauseIcon size={12.5} />}
            <span>{isPausedOrLocked ? "恢复 AI" : "暂停 AI"}</span>
          </button>
        ) : (
          <button
            type="button"
            disabled={busy}
            onClick={() => onEdit(board)}
            className="fl-btn-tonal h-[30px] px-3 text-[12.5px]"
            style={{ color: "var(--on-surface-variant)" }}
          >
            <span>配置参数</span>
          </button>
        )}

        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            disabled={busy}
            onClick={() => onEdit(board)}
            title="编辑"
            aria-label={`编辑 ${board.alias}`}
            className="fl-icon-btn"
          >
            <EditIcon size={16} />
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => onDelete(board)}
            title="删除"
            aria-label={`删除 ${board.alias}`}
            className="fl-icon-btn fl-icon-btn-danger"
          >
            <TrashIcon size={16} />
          </button>
        </div>
      </div>
    </DashboardCard>
  );
}
