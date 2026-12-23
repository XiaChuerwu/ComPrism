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
import { ChevronDownIcon, CloseIcon, UsbPortIcon } from "./Icons";
import { IosSwitch } from "./IosControls";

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
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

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
      setError("本地共享 TCP 端口需在 1024 ~ 65535 之间");
      return;
    }
    if (tcpPort === apiBindPort) {
      setError(`TCP 端口 ${tcpPort} 与本地 Agent 服务端口冲突，请更换`);
      return;
    }
    const conflictBoard = existingBoards.find(
      (b) => b.id !== editingBoard?.id && b.tcpPort === tcpPort,
    );
    if (conflictBoard) {
      setError(`TCP 端口 ${tcpPort} 已被「${conflictBoard.alias}」占用`);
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
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "var(--modal-scrim)" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="board-modal-title"
        className="apple-modal apple-scroll max-h-[calc(100vh-32px)] w-full max-w-[480px] overflow-y-auto p-5"
      >
        {/* Header */}
        <div className="flex items-start justify-between gap-3">
          <div>
            <h2
              id="board-modal-title"
              className="text-[16px] font-semibold tracking-[-0.015em]"
              style={{ color: "var(--text-primary)" }}
            >
              {editingBoard ? "编辑设备串口" : "添加设备串口"}
            </h2>
            <p className="mt-1 text-[12px]" style={{ color: "var(--text-secondary)" }}>
              配置完成后通过本地 TCP 端口与 AI Agent 共享串口
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭弹窗"
            className="apple-icon-btn"
          >
            <CloseIcon size={16} />
          </button>
        </div>

        <form onSubmit={(e) => void handleSubmit(e)} className="mt-5 flex flex-col gap-4">
          {/* Quick-pick detected unconfigured COM ports */}
          {!editingBoard && unconfiguredPorts.length > 0 && (
            <div>
              <div
                className="mb-2 text-[12px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                发现的新串口
              </div>
              <div className="flex flex-wrap gap-1.5">
                {unconfiguredPorts.map((port) => {
                  const selected =
                    port.portName.toUpperCase() === portName.toUpperCase();
                  return (
                    <button
                      key={port.portName}
                      type="button"
                      onClick={() => handleSelectDetectedPort(port)}
                      className="apple-btn-secondary max-w-full px-2.5 py-1.5 text-[12px] tabular-nums"
                      style={{
                        borderColor: selected ? "var(--accent)" : undefined,
                        background: selected ? "var(--accent-soft)" : undefined,
                        color: selected ? "var(--accent)" : "var(--text-primary)",
                      }}
                    >
                      <UsbPortIcon size={13} />
                      <span className="font-semibold">{port.portName}</span>
                      {port.description && (
                        <span
                          className="max-w-[160px] truncate"
                          style={{ color: "var(--text-secondary)" }}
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
                className="text-[12px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                物理串口
              </span>
              <input
                type="text"
                list="comprism-detected-ports"
                value={portName}
                onChange={(e) => setPortName(e.target.value)}
                placeholder="例如 COM3"
                className="apple-input px-3 py-2 text-[13px] tabular-nums"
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
                className="text-[12px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                板卡别名
              </span>
              <input
                type="text"
                value={alias}
                onChange={(e) => setAlias(e.target.value)}
                placeholder="例如 RV1106-主板"
                className="apple-input px-3 py-2 text-[13px]"
              />
            </label>
          </div>

          {/* BaudRate + TCP Port row */}
          <div className="grid grid-cols-2 gap-3">
            <label className="flex flex-col gap-1.5">
              <span
                className="text-[12px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                波特率
              </span>
              <div className="relative">
                <select
                  value={
                    COMMON_BAUD_RATES.includes(baudRate) ? String(baudRate) : "custom"
                  }
                  onChange={(e) => {
                    const val = Number(e.target.value);
                    if (!Number.isNaN(val)) setBaudRate(val);
                  }}
                  className="apple-input w-full appearance-none px-3 py-2 pr-8 text-[13px] tabular-nums"
                >
                  {COMMON_BAUD_RATES.map((rate) => (
                    <option key={rate} value={rate}>
                      {rate}
                    </option>
                  ))}
                  {!COMMON_BAUD_RATES.includes(baudRate) && (
                    <option value="custom">{baudRate}（自定义）</option>
                  )}
                </select>
                <ChevronDownIcon
                  size={14}
                  className="pointer-events-none absolute right-2.5 top-1/2 -translate-y-1/2"
                  style={{ color: "var(--text-secondary)" }}
                />
              </div>
            </label>

            <label className="flex flex-col gap-1.5">
              <span
                className="text-[12px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                本地共享 TCP 端口
              </span>
              <input
                type="number"
                min={1024}
                max={65535}
                value={tcpPort}
                onChange={(e) => setTcpPort(Number(e.target.value))}
                className="apple-input px-3 py-2 text-[13px] tabular-nums"
              />
            </label>
          </div>

          {/* Collapsible advanced serial parameters (separated by hairline, no nested card) */}
          <div
            className="pt-3"
            style={{ borderTop: "1px solid var(--hairline)" }}
          >
            <button
              type="button"
              onClick={() => setShowAdvanced((v) => !v)}
              className="inline-flex items-center gap-1.5 text-[12.5px] font-medium cursor-pointer transition-colors duration-150"
              style={{ color: "var(--text-secondary)" }}
            >
              <ChevronDownIcon
                size={14}
                className={`transition-transform duration-150 ${showAdvanced ? "rotate-180" : ""}`}
              />
              <span>高级串口参数（默认 8N1 / 无流控 / 自动重连）</span>
            </button>

            {showAdvanced && (
              <div className="mt-3 grid grid-cols-2 gap-3">
                <label className="flex flex-col gap-1">
                  <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    数据位
                  </span>
                  <select
                    value={dataBits}
                    onChange={(e) => setDataBits(e.target.value as DataBits)}
                    className="apple-input px-2.5 py-1.5 text-[12.5px]"
                  >
                    <option value="eight">8</option>
                    <option value="seven">7</option>
                    <option value="six">6</option>
                    <option value="five">5</option>
                  </select>
                </label>

                <label className="flex flex-col gap-1">
                  <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    校验位
                  </span>
                  <select
                    value={parity}
                    onChange={(e) => setParity(e.target.value as Parity)}
                    className="apple-input px-2.5 py-1.5 text-[12.5px]"
                  >
                    <option value="none">None（无）</option>
                    <option value="odd">Odd（奇）</option>
                    <option value="even">Even（偶）</option>
                  </select>
                </label>

                <label className="flex flex-col gap-1">
                  <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    停止位
                  </span>
                  <select
                    value={stopBits}
                    onChange={(e) => setStopBits(e.target.value as StopBits)}
                    className="apple-input px-2.5 py-1.5 text-[12.5px]"
                  >
                    <option value="one">1</option>
                    <option value="two">2</option>
                  </select>
                </label>

                <label className="flex flex-col gap-1">
                  <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                    流控
                  </span>
                  <select
                    value={flowControl}
                    onChange={(e) => setFlowControl(e.target.value as FlowControl)}
                    className="apple-input px-2.5 py-1.5 text-[12.5px]"
                  >
                    <option value="none">None（无）</option>
                    <option value="software">Software (XON/XOFF)</option>
                    <option value="hardware">Hardware (RTS/CTS)</option>
                  </select>
                </label>

                <div className="col-span-2 flex items-center justify-between pt-1">
                  <span className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                    USB 热插拔自动重连（保持 TCP 不断线）
                  </span>
                  <IosSwitch
                    checked={autoReconnect}
                    ariaLabel="USB 热插拔自动重连"
                    onChange={setAutoReconnect}
                  />
                </div>
              </div>
            )}
          </div>

          {/* Enable immediately row (separated by hairline, no nested card) */}
          <div
            className="flex items-center justify-between gap-4 pt-3"
            style={{ borderTop: "1px solid var(--hairline)" }}
          >
            <div>
              <div
                className="text-[13.5px] font-medium"
                style={{ color: "var(--text-primary)" }}
              >
                保存后立即开启共享
              </div>
              <div
                className="mt-0.5 text-[12px] tabular-nums"
                style={{ color: "var(--text-secondary)" }}
              >
                监听 127.0.0.1:{tcpPort} 并向 AI Agent 暴露
              </div>
            </div>
            <IosSwitch
              checked={enabled}
              ariaLabel="保存后立即开启共享"
              onChange={setEnabled}
            />
          </div>

          {error && (
            <div
              className="rounded-[8px] px-3 py-2 text-[12.5px]"
              style={{
                background: "var(--control-bg)",
                border: "1px solid var(--hairline-strong)",
                color: "var(--text-primary)",
              }}
            >
              <span
                className="font-semibold"
                style={{ color: "var(--status-red-text)" }}
              >
                配置错误：
              </span>
              {error}
            </div>
          )}

          {/* Footer actions */}
          <div className="mt-1 flex items-center justify-end gap-2">
            <button
              type="button"
              onClick={onClose}
              className="apple-btn-secondary px-4 py-2 text-[13px]"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={submitting}
              className="apple-btn-primary px-4 py-2 text-[13px]"
            >
              {submitting
                ? "保存中..."
                : editingBoard
                  ? "保存修改"
                  : enabled
                    ? "保存并开启"
                    : "添加串口"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
