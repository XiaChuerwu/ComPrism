import { useMemo, useState } from "react";
import type { ApiServiceInfoDto, BoardViewDto } from "../types/domain";
import { CopyPill } from "../components/CopyPill";
import { GlassCard } from "../components/GlassCard";
import { CheckIcon, FolderIcon, TerminalPathIcon } from "../components/Icons";
import { IosSegmentedControl } from "../components/IosControls";

interface AgentServicePageProps {
  apiService: ApiServiceInfoDto;
  boards: BoardViewDto[];
  onOpenCliDir: () => void;
  onAddCliToPath: () => Promise<void>;
  onCopyError: (err: unknown) => void;
}

type ClientTab = "opencode" | "claude" | "codex";
type TransportMode = "http" | "stdio";

const CLIENT_OPTIONS = [
  { value: "opencode", label: "OpenCode" },
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
] as const;

const TRANSPORT_OPTIONS = [
  { value: "http", label: "Streamable HTTP" },
  { value: "stdio", label: "Stdio 桥接" },
] as const;

function buildSnippets(mcpUrl: string, httpBaseUrl: string) {
  const opencodeHttp = JSON.stringify(
    {
      mcp: {
        comprism: {
          type: "remote",
          url: mcpUrl,
          enabled: true,
        },
      },
    },
    null,
    2,
  );

  const opencodeStdio = JSON.stringify(
    {
      mcp: {
        comprism: {
          type: "local",
          command: ["cprism", "--mcp-stdio"],
          environment: {
            COMPRISM_ADDR: httpBaseUrl,
          },
          enabled: true,
        },
      },
    },
    null,
    2,
  );

  const claudeHttp = JSON.stringify(
    {
      mcpServers: {
        comprism: {
          type: "http",
          url: mcpUrl,
        },
      },
    },
    null,
    2,
  );

  const claudeStdio = JSON.stringify(
    {
      mcpServers: {
        comprism: {
          command: "cprism",
          args: ["--mcp-stdio"],
          env: {
            COMPRISM_ADDR: httpBaseUrl,
          },
        },
      },
    },
    null,
    2,
  );

  const claudeCliCmd = `claude mcp add --transport http comprism ${mcpUrl}`;

  const codexHttp = `[mcp_servers.comprism]
url = "${mcpUrl}"`;

  const codexStdio = `[mcp_servers.comprism]
command = "cprism"
args = ["--mcp-stdio"]

[mcp_servers.comprism.env]
COMPRISM_ADDR = "${httpBaseUrl}"`;

  return {
    opencodeHttp,
    opencodeStdio,
    claudeHttp,
    claudeStdio,
    claudeCliCmd,
    codexHttp,
    codexStdio,
  };
}

export function AgentServicePage({
  apiService,
  boards,
  onOpenCliDir,
  onAddCliToPath,
  onCopyError,
}: AgentServicePageProps) {
  const [clientTab, setClientTab] = useState<ClientTab>("opencode");
  const [transport, setTransport] = useState<TransportMode>("http");
  const [addingPath, setAddingPath] = useState(false);

  const sampleTarget = boards[0]?.portName ?? "COM3";
  const sampleAlias = boards[0]?.alias ?? "RV1106-主板";

  const snippets = useMemo(
    () => buildSnippets(apiService.mcpUrl, apiService.httpBaseUrl),
    [apiService.mcpUrl, apiService.httpBaseUrl],
  );

  const activeSnippet = useMemo(() => {
    if (clientTab === "opencode") {
      return {
        fileHint: "opencode.json",
        code: transport === "http" ? snippets.opencodeHttp : snippets.opencodeStdio,
      };
    }
    if (clientTab === "claude") {
      return {
        fileHint: ".mcp.json",
        code: transport === "http" ? snippets.claudeHttp : snippets.claudeStdio,
      };
    }
    return {
      fileHint: "~/.codex/config.toml",
      code: transport === "http" ? snippets.codexHttp : snippets.codexStdio,
    };
  }, [clientTab, transport, snippets]);

  const cliCommands = useMemo(
    () => [
      {
        label: "列出所有共享板卡及状态",
        cmd: "cprism list",
      },
      {
        label: "按 COM 口执行命令并获取退出码",
        cmd: `cprism exec ${sampleTarget} "dmesg | tail -n 20"`,
      },
      {
        label: "按板卡别名执行命令",
        cmd: `cprism exec "${sampleAlias}" "uname -a"`,
      },
      {
        label: "只读获取最新串口输出（人工操作中同样可用）",
        cmd: `cprism read ${sampleTarget} -n 80`,
      },
      {
        label: "发送控制按键（打断 U-Boot 或中止前台进程）",
        cmd: `cprism key ${sampleTarget} ctrl-c`,
      },
      {
        label: "作为 Stdio MCP 桥接启动",
        cmd: "cprism --mcp-stdio",
      },
    ],
    [sampleTarget, sampleAlias],
  );

  const handleAddPath = async () => {
    setAddingPath(true);
    try {
      await onAddCliToPath();
    } finally {
      setAddingPath(false);
    }
  };

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Page Header */}
      <div className="shrink-0">
        <h1
          className="text-[22px] font-semibold leading-tight tracking-[-0.02em]"
          style={{ color: "var(--text-primary)" }}
        >
          Agent 服务
        </h1>
        <p
          className="mt-1 text-[13px]"
          style={{ color: "var(--text-secondary)" }}
        >
          仅监听本机 127.0.0.1，提供 HTTP API、MCP Streamable HTTP 与 cprism CLI
        </p>
      </div>

      {/* Scrollable Sections */}
      <div className="apple-scroll mt-6 flex-1 overflow-y-auto pr-1 pb-4">
        <div className="flex flex-col gap-6">
          {/* Section 1: Endpoint Summary (iOS Inset Grouped List) */}
          <section aria-label="本地服务端点">
            <h2
              className="mb-2 px-1 text-[13px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              本地服务端点
            </h2>
            <GlassCard padding="none">
              {/* Row 1: Running state */}
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <div className="flex items-center gap-2">
                  <span
                    className="status-dot"
                    style={{
                      background: apiService.running
                        ? "var(--status-green)"
                        : "var(--status-red)",
                    }}
                  />
                  <span
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    {apiService.running ? "服务运行中" : "服务已停止"}
                  </span>
                </div>
                <span
                  className="text-[12px]"
                  style={{ color: "var(--text-secondary)" }}
                >
                  MCP 工具：serial_list · serial_exec · serial_read · serial_send_key
                </span>
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              {/* Row 2: HTTP API URL */}
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <div className="min-w-0">
                  <div
                    className="text-[12px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    HTTP API 地址
                  </div>
                  <div
                    className="mt-0.5 truncate text-[13.5px] font-medium tabular-nums selectable"
                    style={{ color: "var(--text-primary)" }}
                  >
                    {apiService.httpBaseUrl}
                  </div>
                </div>
                <CopyPill
                  text={apiService.httpBaseUrl}
                  label="复制"
                  onError={onCopyError}
                />
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              {/* Row 3: MCP URL */}
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <div className="min-w-0">
                  <div
                    className="text-[12px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    MCP Streamable HTTP 端点
                  </div>
                  <div
                    className="mt-0.5 truncate text-[13.5px] font-medium tabular-nums selectable"
                    style={{ color: "var(--text-primary)" }}
                  >
                    {apiService.mcpUrl}
                  </div>
                </div>
                <CopyPill
                  text={apiService.mcpUrl}
                  label="复制"
                  onError={onCopyError}
                />
              </div>
            </GlassCard>
          </section>

          {/* Section 2: MCP Client Config */}
          <section aria-label="MCP 客户端配置">
            <div className="mb-2.5 flex flex-wrap items-center justify-between gap-3 px-1">
              <h2
                className="text-[13px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                MCP 客户端配置
              </h2>
              <IosSegmentedControl
                options={CLIENT_OPTIONS}
                value={clientTab}
                onChange={setClientTab}
                ariaLabel="选择 MCP 客户端"
              />
            </div>

            <GlassCard padding="none">
              {/* Sub-header: Transport toggle + File hint + Copy */}
              <div
                className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5"
                style={{ borderBottom: "1px solid var(--hairline)" }}
              >
                <div className="flex flex-wrap items-center gap-3">
                  <IosSegmentedControl
                    options={TRANSPORT_OPTIONS}
                    value={transport}
                    onChange={setTransport}
                    ariaLabel="选择 MCP 传输模式"
                  />
                  <span
                    className="text-[12px]"
                    style={{ color: "var(--text-tertiary)" }}
                  >
                    {activeSnippet.fileHint}
                  </span>
                </div>
                <CopyPill
                  text={activeSnippet.code}
                  label="复制配置"
                  onError={onCopyError}
                />
              </div>

              {/* Claude Code HTTP quick CLI row */}
              {clientTab === "claude" && transport === "http" && (
                <div
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5"
                  style={{ borderBottom: "1px solid var(--hairline)" }}
                >
                  <div className="min-w-0 flex-1">
                    <div
                      className="text-[11.5px]"
                      style={{ color: "var(--text-secondary)" }}
                    >
                      快捷命令行添加（推荐）
                    </div>
                    <code
                      className="mt-0.5 block truncate text-[12.5px] selectable"
                      style={{ color: "var(--text-primary)" }}
                    >
                      {snippets.claudeCliCmd}
                    </code>
                  </div>
                  <CopyPill
                    text={snippets.claudeCliCmd}
                    label="复制命令"
                    onError={onCopyError}
                  />
                </div>
              )}

              {/* Code snippet surface (inner radius 13px = 14px card - 1px border) */}
              <pre
                className="apple-scroll code-surface selectable m-0 overflow-x-auto rounded-b-[13px] p-4 text-[12.5px] leading-relaxed"
                style={{
                  background: "var(--code-bg)",
                  color: "var(--text-primary)",
                }}
              >
                <code>{activeSnippet.code}</code>
              </pre>
            </GlassCard>
          </section>

          {/* Section 3: cprism CLI Tools & Quick Commands (iOS Inset Grouped List) */}
          <section aria-label="cprism 命令行工具">
            <div className="mb-2 flex items-baseline justify-between px-1">
              <h2
                className="text-[13px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                cprism 命令行工具
              </h2>
              {apiService.cliInPath && (
                <span
                  className="inline-flex items-center gap-1 text-[12px] font-medium"
                  style={{ color: "var(--status-green-text)" }}
                >
                  <CheckIcon size={12} />
                  已在用户 PATH 中
                </span>
              )}
            </div>

            <GlassCard padding="none">
              {/* CLI Path & Actions Row */}
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    本地 CLI 程序路径
                  </div>
                  <div
                    className="mt-0.5 truncate text-[12px] tabular-nums selectable"
                    style={{ color: "var(--text-secondary)" }}
                    title={apiService.cliPath ?? "未检测到 cprism.exe 路径"}
                  >
                    {apiService.cliPath ?? "与主程序同目录随附 cprism.exe"}
                  </div>
                </div>

                <div className="flex shrink-0 flex-wrap items-center gap-2">
                  <button
                    type="button"
                    onClick={onOpenCliDir}
                    className="apple-btn-secondary px-3 py-1.5 text-[12.5px]"
                  >
                    <FolderIcon size={14} />
                    <span>打开 CLI 目录</span>
                  </button>

                  <button
                    type="button"
                    disabled={addingPath || apiService.cliInPath}
                    onClick={() => void handleAddPath()}
                    className={
                      apiService.cliInPath
                        ? "apple-btn-secondary px-3 py-1.5 text-[12.5px]"
                        : "apple-btn-primary px-3 py-1.5 text-[12.5px]"
                    }
                    style={
                      apiService.cliInPath
                        ? { color: "var(--status-green-text)" }
                        : undefined
                    }
                  >
                    {apiService.cliInPath ? (
                      <CheckIcon size={14} />
                    ) : (
                      <TerminalPathIcon size={14} />
                    )}
                    <span>
                      {addingPath
                        ? "配置中..."
                        : apiService.cliInPath
                          ? "已添加到 PATH"
                          : "添加到 PATH"}
                    </span>
                  </button>
                </div>
              </div>

              {/* CLI Quick Commands separated by inset hairlines */}
              {cliCommands.map((item) => (
                <div key={item.cmd}>
                  <div
                    className="ml-4"
                    style={{ borderTop: "1px solid var(--hairline)" }}
                  />
                  <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                    <div className="min-w-0 flex-1">
                      <div
                        className="text-[12px]"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        {item.label}
                      </div>
                      <code
                        className="mt-0.5 block truncate text-[12.5px] selectable"
                        style={{ color: "var(--text-primary)" }}
                      >
                        {item.cmd}
                      </code>
                    </div>
                    <CopyPill
                      text={item.cmd}
                      label="复制"
                      onError={onCopyError}
                    />
                  </div>
                </div>
              ))}
            </GlassCard>
          </section>
        </div>
      </div>
    </div>
  );
}
