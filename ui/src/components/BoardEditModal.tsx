import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import type {
  BoardViewDto,
  DataBits,
  DetectedPortDto,
  FlowControl,
  Parity,
  StopBits,
  UpsertBoardInput,
} from "../types/domain";
import {
  COMMON_BAUD_RATES,
  DEFAULT_SERIAL_PARAMS,
  findUnconfiguredPorts,
  suggestBoardAlias,
  suggestNextTcpPort,
} from "../utils/format";
import {
  AppleStepper,
  FlSelect,
  FlSwitch,
  type AppleSelectOption,
} from "./AppleControls";
import { ChevronDownIcon, CloseIcon, UsbPortIcon } from "./Icons";

interface BoardEditModalProps {
  open: boolean;
  editingBoard: BoardViewDto | null;
  initialPort?: DetectedPortDto | null;
  existingBoards: BoardViewDto[];
  detectedPorts: DetectedPortDto[];
  apiBindPort: number;
  onClose: () => void;
  onSubmit: (input: UpsertBoardInput) => Promise<boolean>;
}

const DATA_BITS_OPTIONS: ReadonlyArray<AppleSelectOption<DataBits>> = [
  { value: "eight", label: "8 位" },
  { value: "seven", label: "7 位" },
  { value: "six", label: "6 位" },
  { value: "five", label: "5 位" },
];

const PARITY_OPTIONS: ReadonlyArray<AppleSelectOption<Parity>> = [
  { value: "none", label: "无校验", caption: "None" },
  { value: "odd", label: "奇校验", caption: "Odd" },
  { value: "even", label: "偶校验", caption: "Even" },
];

const STOP_BITS_OPTIONS: ReadonlyArray<AppleSelectOption<StopBits>> = [
  { value: "one", label: "1 位" },
  { value: "two", label: "2 位" },
];

const FLOW_CONTROL_OPTIONS: ReadonlyArray<AppleSelectOption<FlowControl>> = [
  { value: "none", label: "无流控", caption: "None" },
  { value: "software", label: "软件流控", caption: "XON/XOFF" },
  { value: "hardware", label: "硬件流控", caption: "RTS/CTS" },
];

export function BoardEditModal({
  open,
  editingBoard,
  initialPort,
  existingBoards,
  detectedPorts,
  apiBindPort,
  onClose,
  onSubmit,
}: BoardEditModalProps) {
  const unconfiguredPorts = useMemo(
    () => findUnconfiguredPorts(detectedPorts, existingBoards),
    [detectedPorts, existingBoards],
  );

  const [portName, setPortName] = useState("");
  const [alias, setAlias] = useState("");
  const [hardwareHint, setHardwareHint] = useState<string | null>(null);
  const [baudRate, setBaudRate] = useState<number>(DEFAULT_SERIAL_PARAMS.baudRate);
  const [dataBits, setDataBits] = useState<DataBits>(DEFAULT_SERIAL_PARAMS.dataBits);
  const [stopBits, setStopBits] = useState<StopBits>(DEFAULT_SERIAL_PARAMS.stopBits);
  const [parity, setParity] = useState<Parity>(DEFAULT_SERIAL_PARAMS.parity);
  const [flowControl, setFlowControl] = useState<FlowControl>(
    DEFAULT_SERIAL_PARAMS.flowControl,
  );
  const [tcpPort, setTcpPort] = useState<number>(4001);
  const [enabled, setEnabled] = useState<boolean>(true);
  const [autoReconnect, setAutoReconnect] = useState<boolean>(true);
  const [showAdvanced, setShowAdvanced] = useState<boolean>(false);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  const wasOpenRef = useRef(false);
  const lastSessionKeyRef = useRef<string | null>(null);
  const latestPropsRef = useRef({
    editingBoard,
    initialPort,
    existingBoards,
    detectedPorts,
    unconfiguredPorts,
    apiBindPort,
  });
  latestPropsRef.current = {
    editingBoard,
    initialPort,
    existingBoards,
    detectedPorts,
    unconfiguredPorts,
    apiBindPort,
  };

  const modalSessionKey = editingBoard
    ? `edit:${editingBoard.id}`
    : `add:${initialPort?.portName ?? ""}`;

  // Initialize form state ONLY on open: false -> true or modalSessionKey change
  useEffect(() => {
    if (!open) {
      wasOpenRef.current = false;
      lastSessionKeyRef.current = null;
      return;
    }

    const justOpened = !wasOpenRef.current;
    const sessionChanged = lastSessionKeyRef.current !== modalSessionKey;
    if (!justOpened && !sessionChanged) {
      return;
    }

    wasOpenRef.current = true;
    lastSessionKeyRef.current = modalSessionKey;

    const {
      editingBoard: currentEditingBoard,
      initialPort: currentInitialPort,
      existingBoards: currentExistingBoards,
      detectedPorts: currentDetectedPorts,
      unconfiguredPorts: currentUnconfiguredPorts,
      apiBindPort: currentApiBindPort,
    } = latestPropsRef.current;

    setError(null);
    setSubmitting(false);

    if (currentEditingBoard) {
      setPortName(currentEditingBoard.portName);
      setAlias(currentEditingBoard.alias);
      setHardwareHint(currentEditingBoard.hardwareHint);
      setBaudRate(currentEditingBoard.serial.baudRate);
      setDataBits(currentEditingBoard.serial.dataBits);
      setStopBits(currentEditingBoard.serial.stopBits);
      setParity(currentEditingBoard.serial.parity);
      setFlowControl(currentEditingBoard.serial.flowControl);
      setTcpPort(currentEditingBoard.tcpPort);
      setEnabled(currentEditingBoard.enabled);
      setAutoReconnect(currentEditingBoard.autoReconnect);
      setShowAdvanced(
        currentEditingBoard.serial.dataBits !== "eight" ||
          currentEditingBoard.serial.stopBits !== "one" ||
          currentEditingBoard.serial.parity !== "none" ||
          currentEditingBoard.serial.flowControl !== "none",
      );
      return;
    }

    const pickedPort =
      currentInitialPort ??
      currentUnconfiguredPorts[0] ??
      currentDetectedPorts[0] ??
      null;
    const defaultPortName = pickedPort?.portName ?? "";
    setPortName(defaultPortName);
    setAlias(
      defaultPortName
        ? suggestBoardAlias(pickedPort, defaultPortName, currentExistingBoards)
        : "",
    );
    setHardwareHint(pickedPort?.description ?? null);
    setBaudRate(DEFAULT_SERIAL_PARAMS.baudRate);
    setDataBits(DEFAULT_SERIAL_PARAMS.dataBits);
    setStopBits(DEFAULT_SERIAL_PARAMS.stopBits);
    setParity(DEFAULT_SERIAL_PARAMS.parity);
    setFlowControl(DEFAULT_SERIAL_PARAMS.flowControl);
    setTcpPort(suggestNextTcpPort(currentExistingBoards, currentApiBindPort, null));
    setEnabled(true);
    setAutoReconnect(true);
    setShowAdvanced(false);
  }, [open, modalSessionKey]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  const baudOptions = useMemo<AppleSelectOption<string>[]>(() => {
    const base: AppleSelectOption<string>[] = COMMON_BAUD_RATES.map((rate) => ({
      value: String(rate),
      label: String(rate),
    }));
    if (!COMMON_BAUD_RATES.includes(baudRate)) {
      base.push({
        value: String(baudRate),
        label: String(baudRate),
        caption: "自定义",
      });
    }
    return base;
  }, [baudRate]);

  if (!open) return null;

  const handleSelectDetectedPort = (port: DetectedPortDto) => {
    setPortName(port.portName);
    setHardwareHint(port.description || null);
    if (!editingBoard) {
      setAlias(suggestBoardAlias(port, port.portName, existingBoards));
    }
    setError(null);
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const cleanPort = portName.trim().toUpperCase();
    const cleanAlias = alias.trim();

    if (!cleanPort) {
      setError("请选择或输入物理串口号（例如 COM3）");
      return;
    }
    if (!cleanAlias) {
      setError("请输入板卡别名（例如 RV1106-主板）");
      return;
    }
    if (!Number.isInteger(baudRate) || baudRate < 300 || baudRate > 12000000) {
      setError("波特率需在 300 ~ 12000000 之间");
      return;
    }
    if (!Number.isInteger(tcpPort) || tcpPort < 1024 || tcpPort > 65535) {
      setError("本地 TCP 端口需在 1024 ~ 65535 之间");
      return;
    }
    if (tcpPort === apiBindPort) {
      setError(`端口 ${tcpPort} 与 Agent 服务端口冲突`);
      return;
    }
    const conflictBoard = existingBoards.find(
      (b) => b.id !== editingBoard?.id && b.tcpPort === tcpPort,
    );
    if (conflictBoard) {
      setError(`端口 ${tcpPort} 已被「${conflictBoard.alias}」占用`);
      return;
    }
    const conflictPort = existingBoards.find(
      (b) =>
        b.id !== editingBoard?.id &&
        b.portName.toUpperCase() === cleanPort,
    );
    if (conflictPort) {
      setError(`串口 ${cleanPort} 已绑定到「${conflictPort.alias}」`);
      return;
    }

    setError(null);
    setSubmitting(true);
    const ok = await onSubmit({
      id: editingBoard?.id ?? null,
      alias: cleanAlias,
      portName: cleanPort,
      hardwareHint,
      serial: {
        baudRate,
        dataBits,
        stopBits,
        parity,
        flowControl,
      },
      tcpPort,
      enabled,
      autoReconnect,
    });
    setSubmitting(false);
    if (ok) {
      onClose();
    }
  };

  return (
    <div
      className="fl-scrim fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.defaultPrevented) return;
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="board-modal-title"
        className="fl-dialog apple-scroll max-h-[calc(100vh-32px)] w-full max-w-[476px] overflow-y-auto p-6"
      >
        {/* Header: AppTextStyle.headline (17px semibold) + circular 32px close */}
        <div className="flex items-center justify-between gap-3">
          <div
            id="board-modal-title"
            className="text-[17px] leading-[22px] font-semibold tracking-[-0.01em]"
            style={{ color: "var(--on-surface)" }}
          >
            {editingBoard ? "编辑设备串口" : "添加设备串口"}
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭弹窗"
            className="fl-icon-btn"
          >
            <CloseIcon size={16} />
          </button>
        </div>

        <form onSubmit={(e) => void handleSubmit(e)} className="mt-5 flex flex-col gap-4">
          {/* Quick-pick detected unconfigured COM ports — crisp FlClash solid pill chips */}
          {!editingBoard && unconfiguredPorts.length > 0 && (
            <div>
              <div
                className="mb-2 text-[12.5px] font-medium"
                style={{ color: "var(--on-surface-variant)" }}
              >
                发现的物理串口
              </div>
              <div className="flex flex-wrap gap-2">
                {unconfiguredPorts.map((port) => {
                  const selected =
                    port.portName.toUpperCase() === portName.toUpperCase();
                  return (
                    <button
                      key={port.portName}
                      type="button"
                      onClick={() => handleSelectDetectedPort(port)}
                      className={
                        selected
                          ? "fl-btn-primary h-[32px] max-w-full px-3 text-[12.5px] tabular-nums"
                          : "fl-btn-tonal h-[32px] max-w-full px-3 text-[12.5px] tabular-nums"
                      }
                    >
                      <UsbPortIcon size={13.5} className="shrink-0" />
                      <span className="font-semibold">{port.portName}</span>
                      {port.description && (
                        <span
                          className="max-w-[150px] truncate"
                          style={{
                            color: selected
                              ? "rgba(255, 255, 255, 0.85)"
                              : "var(--on-surface-variant)",
                          }}
                        >
                          {port.description}
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {/* Port + Alias row */}
          <div className="grid grid-cols-2 gap-3">
            <label className="flex flex-col gap-1.5">
              <span
                className="text-[12.5px] font-medium"
                style={{ color: "var(--on-surface-variant)" }}
              >
                物理串口
              </span>
              <input
                type="text"
                list="comprism-detected-ports"
                value={portName}
                onChange={(e) => setPortName(e.target.value)}
                placeholder="COM3"
                className="fl-input tabular-nums"
              />
              <datalist id="comprism-detected-ports">
                {detectedPorts.map((p) => (
                  <option key={p.portName} value={p.portName}>
                    {p.friendlyName}
                  </option>
                ))}
              </datalist>
            </label>

            <label className="flex flex-col gap-1.5">
              <span
                className="text-[12.5px] font-medium"
                style={{ color: "var(--on-surface-variant)" }}
              >
                板卡别名
              </span>
              <input
                type="text"
                value={alias}
                onChange={(e) => setAlias(e.target.value)}
                placeholder="RV1106-主板"
                className="fl-input"
              />
            </label>
          </div>

          {/* BaudRate + TCP Port row */}
          <div className="grid grid-cols-2 gap-3">
            <div className="flex flex-col gap-1.5">
              <span
                className="text-[12.5px] font-medium"
                style={{ color: "var(--on-surface-variant)" }}
              >
                波特率
              </span>
              <FlSelect
                ariaLabel="波特率"
                options={baudOptions}
                value={String(baudRate)}
                onChange={(val) => {
                  const num = Number(val);
                  if (!Number.isNaN(num)) setBaudRate(num);
                }}
                tabular
                className="w-full"
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <span
                className="text-[12.5px] font-medium"
                style={{ color: "var(--on-surface-variant)" }}
              >
                本地 TCP 端口
              </span>
              <AppleStepper
                ariaLabel="本地 TCP 端口"
                value={tcpPort}
                min={1024}
                max={65535}
                step={1}
                onChange={setTcpPort}
                inputWidthClass="w-full"
                className="w-full"
              />
            </div>
          </div>

          {/* Collapsible advanced serial parameters */}
          <div
            className="pt-3.5"
            style={{ borderTop: "1px solid var(--outline-variant)" }}
          >
            <button
              type="button"
              onClick={() => setShowAdvanced((v) => !v)}
              className="inline-flex items-center gap-1.5 text-[13px] font-medium cursor-pointer transition-colors duration-150"
              style={{ color: "var(--on-surface-variant)" }}
            >
              <ChevronDownIcon
                size={14}
                className={`transition-transform duration-150 ${showAdvanced ? "rotate-180" : ""}`}
              />
              <span>高级参数</span>
              <span
                className="text-[12px] font-normal"
                style={{ color: "var(--on-surface-muted)" }}
              >
                8N1 · 无流控 · 热插拔重连
              </span>
            </button>

            {showAdvanced && (
              <div className="mt-3 grid grid-cols-2 gap-3">
                <div className="flex flex-col gap-1.5">
                  <span className="text-[12px]" style={{ color: "var(--on-surface-variant)" }}>
                    数据位
                  </span>
                  <FlSelect
                    ariaLabel="数据位"
                    options={DATA_BITS_OPTIONS}
                    value={dataBits}
                    onChange={setDataBits}
                    className="w-full"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <span className="text-[12px]" style={{ color: "var(--on-surface-variant)" }}>
                    校验位
                  </span>
                  <FlSelect
                    ariaLabel="校验位"
                    options={PARITY_OPTIONS}
                    value={parity}
                    onChange={setParity}
                    className="w-full"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <span className="text-[12px]" style={{ color: "var(--on-surface-variant)" }}>
                    停止位
                  </span>
                  <FlSelect
                    ariaLabel="停止位"
                    options={STOP_BITS_OPTIONS}
                    value={stopBits}
                    onChange={setStopBits}
                    className="w-full"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <span className="text-[12px]" style={{ color: "var(--on-surface-variant)" }}>
                    流控
                  </span>
                  <FlSelect
                    ariaLabel="流控"
                    options={FLOW_CONTROL_OPTIONS}
                    value={flowControl}
                    onChange={setFlowControl}
                    className="w-full"
                  />
                </div>

                <div className="col-span-2 flex items-center justify-between pt-1">
                  <span className="text-[13px]" style={{ color: "var(--on-surface)" }}>
                    USB 热插拔自动重连
                  </span>
                  <FlSwitch
                    checked={autoReconnect}
                    ariaLabel="USB 热插拔自动重连"
                    onChange={setAutoReconnect}
                  />
                </div>
              </div>
            )}
          </div>

          {/* Enable immediately row */}
          <div
            className="flex items-center justify-between gap-3 pt-3.5"
            style={{ borderTop: "1px solid var(--outline-variant)" }}
          >
            <div>
              <div
                className="text-[14px] font-medium"
                style={{ color: "var(--on-surface)" }}
              >
                保存后立即开启
              </div>
              <div
                className="mt-0.5 text-[12px] tabular-nums"
                style={{ color: "var(--on-surface-variant)" }}
              >
                127.0.0.1:{tcpPort}
              </div>
            </div>
            <FlSwitch
              checked={enabled}
              ariaLabel="保存后立即开启"
              onChange={setEnabled}
            />
          </div>

          {error && (
            <div
              className="rounded-[14px] px-3.5 py-2.5 text-[13px]"
              style={{
                background: "var(--error-fill)",
                color: "var(--error-ink)",
              }}
            >
              {error}
            </div>
          )}

          {/* FlClash 44px full-pill bottom actions (gap: 8px) */}
          <div className="mt-1 flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="fl-btn-tonal h-[44px] flex-1 text-[14.5px]"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={submitting}
              className="fl-btn-primary h-[44px] flex-1 text-[14.5px] font-semibold"
            >
              {submitting
                ? "保存中..."
                : editingBoard
                  ? "保存"
                  : enabled
                    ? "保存并开启"
                    : "添加"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
