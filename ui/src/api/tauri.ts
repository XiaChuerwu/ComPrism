import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ApiServiceInfoDto,
  BoardViewDto,
  DashboardSnapshotDto,
  DetectedPortDto,
  LogBatchEventPayload,
  LogEntryDto,
  LogReadDto,
  SettingsDto,
  ThemeMode,
  UpdateSettingsInput,
  UpsertBoardInput,
} from "../types/domain";

export const EVENT_BOARDS_UPDATED = "comprism://boards-updated";
export const EVENT_LOG_BATCH = "comprism://log-batch";
export const EVENT_THEME_CHANGED = "comprism://theme-changed";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function formatErrorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  if (err && typeof err === "object" && "message" in err) {
    const msg = (err as { message?: unknown }).message;
    if (typeof msg === "string") return msg;
  }
  return "操作失败，请稍后重试";
}

// ---------------------------------------------------------------------------
// In-memory browser preview fallback (strictly non-persistent, dev-only)
// ---------------------------------------------------------------------------
let previewSnapshot: DashboardSnapshotDto | null = null;
let previewLogs = new Map<string, LogEntryDto[]>();
let previewCounter = 100;

function ensurePreviewState(): DashboardSnapshotDto {
  if (previewSnapshot) return previewSnapshot;
  const now = Date.now();
  previewSnapshot = {
    boards: [
      {
        id: "board-rv1106-main",
        alias: "RV1106-主板",
        portName: "COM3",
        hardwareHint: "USB-SERIAL CH341A",
        friendlyName: "USB-SERIAL CH341A (COM3)",
        serial: {
          baudRate: 115200,
          dataBits: "eight",
          stopBits: "one",
          parity: "none",
          flowControl: "none",
        },
        tcpPort: 4001,
        enabled: true,
        autoReconnect: true,
        linkState: "connected",
        humanClients: 2,
        coordinatorState: "idle",
        coordinatorDetail: null,
        humanActive: false,
        manualPaused: false,
        queueDepth: 0,
        lastHumanCmd: null,
        lastHumanActivityAgoMs: null,
      },
      {
        id: "board-rv1106-sub",
        alias: "RV1106-副板",
        portName: "COM5",
        hardwareHint: "USB-SERIAL CH341A",
        friendlyName: "USB-SERIAL CH341A (COM5)",
        serial: {
          baudRate: 115200,
          dataBits: "eight",
          stopBits: "one",
          parity: "none",
          flowControl: "none",
        },
        tcpPort: 4002,
        enabled: false,
        autoReconnect: true,
        linkState: "disconnected",
        humanClients: 0,
        coordinatorState: "idle",
        coordinatorDetail: null,
        humanActive: false,
        manualPaused: false,
        queueDepth: 0,
        lastHumanCmd: null,
        lastHumanActivityAgoMs: null,
      },
    ],
    detectedPorts: [
      {
        portName: "COM3",
        friendlyName: "USB-SERIAL CH341A (COM3)",
        description: "USB-SERIAL CH341A",
        vid: 0x1a86,
        pid: 0x7523,
        hardwareId: "USB\\VID_1A86&PID_7523",
        instanceId: null,
        locationInfo: "Port_#0001.Hub_#0002",
      },
      {
        portName: "COM5",
        friendlyName: "USB-SERIAL CH341A (COM5)",
        description: "USB-SERIAL CH341A",
        vid: 0x1a86,
        pid: 0x7523,
        hardwareId: "USB\\VID_1A86&PID_7523",
        instanceId: null,
        locationInfo: "Port_#0002.Hub_#0002",
      },
      {
        portName: "COM7",
        friendlyName: "Silicon Labs CP210x USB to UART Bridge (COM7)",
        description: "Silicon Labs CP210x USB to UART Bridge",
        vid: 0x10c4,
        pid: 0xea60,
        hardwareId: "USB\\VID_10C4&PID_EA60",
        instanceId: null,
        locationInfo: "Port_#0004.Hub_#0002",
      },
    ],
    settings: {
      apiBindPort: 4000,
      theme: "system",
      autostart: false,
      humanIdleTimeoutMs: 5000,
      interactiveKeywords: ["vi", "vim", "top", "htop", "less"],
      defaultExecTimeoutMs: 10000,
      rawLineIdleMs: 600,
      logMaxLines: 3000,
      logMaxBytes: 524288,
    },
    apiService: {
      running: true,
      bindHost: "127.0.0.1",
      port: 4000,
      httpBaseUrl: "http://127.0.0.1:4000",
      mcpUrl: "http://127.0.0.1:4000/mcp",
      cliPath: "D:\\ComPrism\\cprism.exe",
      cliInPath: false,
    },
    globalManualPaused: false,
    appVersion: "0.1.0-preview",
  };

  previewLogs = new Map<string, LogEntryDto[]>([
    [
      "board-rv1106-main",
      [
        {
          seq: 1,
          timestampMs: now - 12000,
          kind: "state_change",
          text: "COM3 已连接 (115200 8N1)，TCP 共享监听 127.0.0.1:4001",
        },
        {
          seq: 2,
          timestampMs: now - 9000,
          kind: "agent_cmd_start",
          text: "dmesg | tail -n 5",
        },
        {
          seq: 3,
          timestampMs: now - 8600,
          kind: "rx_data",
          text: "[  124.512] rkisp0: stream on success",
        },
        {
          seq: 4,
          timestampMs: now - 8500,
          kind: "rx_data",
          text: "[  124.830] rv1106-venc: chn0 fps=30 bitrate=2048kbps",
        },
        {
          seq: 5,
          timestampMs: now - 8200,
          kind: "agent_cmd_done",
          text: "完成 (380ms, rc=0)",
        },
        {
          seq: 6,
          timestampMs: now - 4000,
          kind: "human_input",
          text: "top (已暂停 Agent 写入 · 只读共享)",
        },
        {
          seq: 7,
          timestampMs: now - 3500,
          kind: "rx_data",
          text: "Mem: 42100K used, 85320K free, 0K shrd, 2140K buff, 18920K cached",
        },
      ],
    ],
  ]);

  return previewSnapshot;
}

function cloneSnapshot(snap: DashboardSnapshotDto): DashboardSnapshotDto {
  return JSON.parse(JSON.stringify(snap)) as DashboardSnapshotDto;
}

// ---------------------------------------------------------------------------
// Typed Tauri IPC Commands
// ---------------------------------------------------------------------------

export async function getDashboardSnapshot(): Promise<DashboardSnapshotDto> {
  if (isTauriRuntime()) {
    return invoke<DashboardSnapshotDto>("get_dashboard_snapshot");
  }
  return cloneSnapshot(ensurePreviewState());
}

export async function scanComPorts(): Promise<DetectedPortDto[]> {
  if (isTauriRuntime()) {
    return invoke<DetectedPortDto[]>("scan_com_ports");
  }
  return cloneSnapshot(ensurePreviewState()).detectedPorts;
}

export async function upsertBoard(input: UpsertBoardInput): Promise<DashboardSnapshotDto> {
  if (isTauriRuntime()) {
    return invoke<DashboardSnapshotDto>("upsert_board", { input });
  }
  const snap = ensurePreviewState();
  const portMatch = snap.detectedPorts.find(
    (p) => p.portName.toUpperCase() === input.portName.toUpperCase(),
  );
  const id = input.id ?? `board-${++previewCounter}`;
  const existingIdx = snap.boards.findIndex((b) => b.id === id);
  const nextBoard: BoardViewDto = {
    id,
    alias: input.alias,
    portName: input.portName.toUpperCase(),
    hardwareHint: input.hardwareHint ?? portMatch?.description ?? null,
    friendlyName: portMatch?.friendlyName ?? null,
    serial: { ...input.serial },
    tcpPort: input.tcpPort,
    enabled: input.enabled,
    autoReconnect: input.autoReconnect,
    linkState: input.enabled ? "connected" : "disconnected",
    humanClients: existingIdx >= 0 ? snap.boards[existingIdx].humanClients : 0,
    coordinatorState: "idle",
    coordinatorDetail: null,
    humanActive: false,
    manualPaused: false,
    queueDepth: 0,
    lastHumanCmd: null,
    lastHumanActivityAgoMs: null,
  };
  if (existingIdx >= 0) {
    snap.boards[existingIdx] = nextBoard;
  } else {
    snap.boards.push(nextBoard);
  }
  return cloneSnapshot(snap);
}

export async function deleteBoard(boardId: string): Promise<DashboardSnapshotDto> {
  if (isTauriRuntime()) {
    return invoke<DashboardSnapshotDto>("delete_board", { boardId });
  }
  const snap = ensurePreviewState();
  snap.boards = snap.boards.filter((b) => b.id !== boardId);
  previewLogs.delete(boardId);
  return cloneSnapshot(snap);
}

export async function toggleBoard(
  boardId: string,
  enabled: boolean,
): Promise<DashboardSnapshotDto> {
  if (isTauriRuntime()) {
    return invoke<DashboardSnapshotDto>("toggle_board", { boardId, enabled });
  }
  const snap = ensurePreviewState();
  const board = snap.boards.find((b) => b.id === boardId);
  if (board) {
    board.enabled = enabled;
    board.linkState = enabled ? "connected" : "disconnected";
    if (!enabled) {
      board.manualPaused = false;
      board.coordinatorState = "idle";
      board.humanClients = 0;
    }
  }
  return cloneSnapshot(snap);
}

export async function setManualPause(
  boardId: string,
  paused: boolean,
): Promise<DashboardSnapshotDto> {
  if (isTauriRuntime()) {
    return invoke<DashboardSnapshotDto>("set_manual_pause", { boardId, paused });
  }
  const snap = ensurePreviewState();
  const board = snap.boards.find((b) => b.id === boardId);
  if (board) {
    board.manualPaused = paused;
    board.coordinatorState = paused ? "manual_paused" : "idle";
    if (!paused) {
      board.humanActive = false;
    }
  }
  return cloneSnapshot(snap);
}

export async function setGlobalManualPause(
  paused: boolean,
): Promise<DashboardSnapshotDto> {
  if (isTauriRuntime()) {
    return invoke<DashboardSnapshotDto>("set_global_manual_pause", { paused });
  }
  const snap = ensurePreviewState();
  snap.globalManualPaused = paused;
  for (const board of snap.boards) {
    if (board.enabled) {
      board.manualPaused = paused;
      board.coordinatorState = paused ? "manual_paused" : "idle";
    }
  }
  return cloneSnapshot(snap);
}

export async function getBoardLogs(
  boardId: string,
  lines?: number,
  sinceSeq?: number,
): Promise<LogReadDto> {
  if (isTauriRuntime()) {
    return invoke<LogReadDto>("get_board_logs", { boardId, lines, sinceSeq });
  }
  const snap = ensurePreviewState();
  const board = snap.boards.find((b) => b.id === boardId);
  let entries = [...(previewLogs.get(boardId) ?? [])];
  if (sinceSeq !== undefined) {
    entries = entries.filter((e) => e.seq > sinceSeq);
  }
  if (lines !== undefined && entries.length > lines) {
    entries = entries.slice(entries.length - lines);
  }
  const latestSeq = entries.length > 0 ? entries[entries.length - 1].seq : (sinceSeq ?? 0);
  return {
    boardId,
    portName: board?.portName ?? "",
    alias: board?.alias ?? "",
    latestSeq,
    truncated: false,
    entries,
  };
}

export async function clearBoardLogs(boardId: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke<void>("clear_board_logs", { boardId });
    return;
  }
  previewLogs.set(boardId, []);
}

export async function getSettings(): Promise<SettingsDto> {
  if (isTauriRuntime()) {
    return invoke<SettingsDto>("get_settings");
  }
  return cloneSnapshot(ensurePreviewState()).settings;
}

export async function saveSettings(
  input: UpdateSettingsInput,
): Promise<DashboardSnapshotDto> {
  if (isTauriRuntime()) {
    return invoke<DashboardSnapshotDto>("save_settings", { input });
  }
  const snap = ensurePreviewState();
  snap.settings = {
    ...snap.settings,
    ...input,
  };
  snap.apiService = {
    ...snap.apiService,
    port: input.apiBindPort,
    httpBaseUrl: `http://${snap.apiService.bindHost}:${input.apiBindPort}`,
    mcpUrl: `http://${snap.apiService.bindHost}:${input.apiBindPort}/mcp`,
  };
  return cloneSnapshot(snap);
}

export async function openCliDir(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("open_cli_dir");
  }
  return ensurePreviewState().apiService.cliPath ?? "D:\\ComPrism";
}

export async function addCliToUserPath(): Promise<ApiServiceInfoDto> {
  if (isTauriRuntime()) {
    return invoke<ApiServiceInfoDto>("add_cli_to_user_path");
  }
  const snap = ensurePreviewState();
  snap.apiService.cliInPath = true;
  return { ...snap.apiService };
}

export async function copyToClipboard(text: string): Promise<void> {
  if (isTauriRuntime()) {
    try {
      await invoke<void>("copy_to_clipboard", { text });
      return;
    } catch {
      // Fallback to Web Clipboard API if needed
    }
  }
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }
  throw new Error("当前环境不支持剪贴板写入");
}

// ---------------------------------------------------------------------------
// Typed Tauri Event Subscriptions
// ---------------------------------------------------------------------------

export async function onBoardsUpdated(
  handler: (boards: BoardViewDto[]) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<BoardViewDto[]>(EVENT_BOARDS_UPDATED, (event) => {
    handler(event.payload);
  });
}

export async function onLogBatch(
  handler: (payload: LogBatchEventPayload) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<LogBatchEventPayload>(EVENT_LOG_BATCH, (event) => {
    handler(event.payload);
  });
}

export async function onThemeChanged(
  handler: (theme: ThemeMode) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ThemeMode>(EVENT_THEME_CHANGED, (event) => {
    handler(event.payload);
  });
}
