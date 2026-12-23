export type ThemeMode = "system" | "light" | "dark";
export type PortLinkState = "disconnected" | "connected" | "reconnecting" | "open_failed";
export type CoordinatorStateKind =
  | "idle"
  | "agent_running"
  | "human_typing"
  | "human_interactive_lock"
  | "manual_paused";
export type LogKind =
  | "rx_data"
  | "human_input"
  | "agent_cmd_start"
  | "agent_cmd_done"
  | "state_change";
export type DataBits = "five" | "six" | "seven" | "eight";
export type StopBits = "one" | "two";
export type Parity = "none" | "odd" | "even";
export type FlowControl = "none" | "software" | "hardware";

export interface SerialParamsDto {
  baudRate: number;
  dataBits: DataBits;
  stopBits: StopBits;
  parity: Parity;
  flowControl: FlowControl;
}

export interface BoardViewDto {
  id: string;
  alias: string;
  portName: string;
  hardwareHint: string | null;
  friendlyName: string | null;
  serial: SerialParamsDto;
  tcpPort: number;
  enabled: boolean;
  autoReconnect: boolean;
  linkState: PortLinkState;
  humanClients: number;
  coordinatorState: CoordinatorStateKind;
  coordinatorDetail: string | null;
  humanActive: boolean;
  manualPaused: boolean;
  queueDepth: number;
  lastHumanCmd: string | null;
  lastHumanActivityAgoMs: number | null;
}

export interface DetectedPortDto {
  portName: string;
  friendlyName: string;
  description: string;
  vid: number | null;
  pid: number | null;
  hardwareId: string | null;
  instanceId: string | null;
  locationInfo: string | null;
}

export interface LogEntryDto {
  seq: number;
  timestampMs: number;
  kind: LogKind;
  text: string;
}

export interface LogReadDto {
  boardId: string;
  portName: string;
  alias: string;
  latestSeq: number;
  truncated: boolean;
  entries: LogEntryDto[];
}

export interface SettingsDto {
  apiBindPort: number;
  theme: ThemeMode;
  autostart: boolean;
  humanIdleTimeoutMs: number;
  interactiveKeywords: string[];
  defaultExecTimeoutMs: number;
  rawLineIdleMs: number;
  logMaxLines: number;
  logMaxBytes: number;
}

export interface ApiServiceInfoDto {
  running: boolean;
  bindHost: string;
  port: number;
  httpBaseUrl: string;
  mcpUrl: string;
  cliPath: string | null;
  cliInPath: boolean;
}

export interface DashboardSnapshotDto {
  boards: BoardViewDto[];
  detectedPorts: DetectedPortDto[];
  settings: SettingsDto;
  apiService: ApiServiceInfoDto;
  globalManualPaused: boolean;
  appVersion: string;
}

export interface UpsertBoardInput {
  id?: string | null;
  alias: string;
  portName: string;
  hardwareHint?: string | null;
  serial: SerialParamsDto;
  tcpPort: number;
  enabled: boolean;
  autoReconnect: boolean;
}

export interface UpdateSettingsInput {
  apiBindPort: number;
  theme: ThemeMode;
  autostart: boolean;
  humanIdleTimeoutMs: number;
  interactiveKeywords: string[];
  logMaxLines: number;
}

export interface LogBatchEventPayload {
  boardId: string;
  entries: LogEntryDto[];
}

export type NavPage = "dashboard" | "logs" | "agent" | "settings";
