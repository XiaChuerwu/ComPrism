import type { BoardViewDto, DetectedPortDto, SerialParamsDto } from "../types/domain";

export const DEFAULT_SERIAL_PARAMS: SerialParamsDto = {
  baudRate: 115200,
  dataBits: "eight",
  stopBits: "one",
  parity: "none",
  flowControl: "none",
};

export const COMMON_BAUD_RATES = [
  9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1500000,
];

/** Clean redundant "(COMx)" suffix from Win32 friendly names for compact card display. */
export function cleanHardwareLabel(
  friendlyName: string | null,
  hardwareHint: string | null,
  portName: string,
): string {
  const raw = (friendlyName || hardwareHint || "").trim();
  if (!raw) return "物理串口";
  const escaped = portName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const cleaned = raw.replace(new RegExp(`\\s*\\(${escaped}\\)\\s*$`, "i"), "").trim();
  return cleaned || raw;
}

/** Suggest a friendly alias when adding a newly detected COM port. */
export function suggestBoardAlias(
  port: DetectedPortDto | null,
  portName: string,
  existingBoards: BoardViewDto[],
): string {
  const normalizedPort = portName.trim().toUpperCase();
  const base =
    port?.description && port.description.trim().length > 0
      ? shortenChipName(port.description.trim(), normalizedPort)
      : normalizedPort || "开发板";

  const used = new Set(existingBoards.map((b) => b.alias.toLowerCase()));
  if (!used.has(base.toLowerCase())) {
    return base;
  }
  for (let i = 2; i < 100; i++) {
    const candidate = `${base}-${i}`;
    if (!used.has(candidate.toLowerCase())) {
      return candidate;
    }
  }
  return `${normalizedPort}-Board`;
}

function shortenChipName(desc: string, portName: string): string {
  const upper = desc.toUpperCase();
  if (upper.includes("CH341") || upper.includes("CH340")) {
    return `CH341-${portName}`;
  }
  if (upper.includes("CP210")) {
    return `CP210x-${portName}`;
  }
  if (upper.includes("FTDI") || upper.includes("FT232")) {
    return `FTDI-${portName}`;
  }
  if (upper.includes("PL2303")) {
    return `PL2303-${portName}`;
  }
  return portName;
}

/** Compute next free TCP port starting at 4001, avoiding apiBindPort and existing boards. */
export function suggestNextTcpPort(
  existingBoards: BoardViewDto[],
  apiBindPort: number,
  excludeBoardId?: string | null,
): number {
  const used = new Set<number>([apiBindPort]);
  for (const board of existingBoards) {
    if (excludeBoardId && board.id === excludeBoardId) continue;
    used.add(board.tcpPort);
  }
  for (let port = 4001; port <= 65000; port++) {
    if (!used.has(port)) {
      return port;
    }
  }
  return 4001;
}

export function formatSerialCompact(serial: SerialParamsDto): string {
  const data =
    serial.dataBits === "five"
      ? "5"
      : serial.dataBits === "six"
        ? "6"
        : serial.dataBits === "seven"
          ? "7"
          : "8";
  const parity = serial.parity === "even" ? "E" : serial.parity === "odd" ? "O" : "N";
  const stop = serial.stopBits === "two" ? "2" : "1";
  return `${serial.baudRate} ${data}${parity}${stop}`;
}

export function findUnconfiguredPorts(
  detectedPorts: DetectedPortDto[],
  boards: BoardViewDto[],
): DetectedPortDto[] {
  const configured = new Set(boards.map((b) => b.portName.toUpperCase()));
  return detectedPorts.filter((p) => !configured.has(p.portName.toUpperCase()));
}
