import { useMemo, useState } from "react";
import type { ApiServiceInfoDto, BoardViewDto } from "../types/domain";
import { IosSegmentedControl } from "../components/AppleControls";
import { CopyPill } from "../components/CopyPill";
import { GlassCard } from "../components/GlassCard";
import { CheckIcon, FolderIcon, TerminalPathIcon } from "../components/Icons";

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
  { value: "stdio", label: "Stdio" },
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
      { label: "列出板卡", cmd: "cprism list" },
      { label: "按串口执行", cmd: `cprism exec ${sampleTarget} "dmesg | tail -n 20"` },
      { label: "按别名执行", cmd: `cprism exec "${sampleAlias}" "uname -a"` },
      { label: "只读输出", cmd: `cprism read ${sampleTarget} -n 80` },
      { label: "发送按键", cmd: `cprism key ${sampleTarget} ctrl-c` },
      { label: "Stdio 桥接", cmd: "cprism --mcp-stdio" },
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
      {/* Crisp Heading — ZERO lecturing subtitle */}
      <div className="shrink-0">
        <h1
          className="text-[20px] font-semibold leading-tight tracking-[-0.02em]"
          style={{ color: "var(--text-primary)" }}
        >
          Agent 服务
        </h1>
      </div>

      {/* Scrollable Sections */}
      <div className="apple-scroll mt-5 flex-1 overflow-y-auto pr-1 pb-3">
        <div className="flex flex-col gap-5">
          {/* Section 1: Endpoints */}
          <section aria-label="本地端点">
            <div
              className="mb-2 px-1 text-[12.5px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              本地端点
            </div>
            <GlassCard padding="none">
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
                    className="text-[13px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    {apiService.running ? "运行中" : "已停止"}
                  </span>
                </div>
                <span
                  className="text-[12px]"
                  style={{ color: "var(--text-tertiary)" }}
                >
                  serial_list · serial_exec · serial_read · serial_send_key
                </span>
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                <div className="min-w-0">
                  <div
                    className="text-[11.5px]"
                    style={{ color: "var(--text-tertiary)" }}
                  >
                    HTTP API
                  </div>
                  <div
                    className="mt-0.5 truncate text-[13px] font-medium tabular-nums selectable"
                    style={{ color: "var(--text-primary)" }}
                  >
                    {apiService.httpBaseUrl}
                  </div>
                </div>
                <CopyPill
                  text={apiService.httpBaseUrl}
                  label="复制"
                  size="xs"
                  onError={onCopyError}
                />
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                <div className="min-w-0">
                  <div
                    className="text-[11.5px]"
                    style={{ color: "var(--text-tertiary)" }}
                  >
                    MCP Streamable HTTP
                  </div>
                  <div
                    className="mt-0.5 truncate text-[13px] font-medium tabular-nums selectable"
                    style={{ color: "var(--text-primary)" }}
                  >
                    {apiService.mcpUrl}
                  </div>
                </div>
                <CopyPill
                  text={apiService.mcpUrl}
                  label="复制"
                  size="xs"
                  onError={onCopyError}
                />
              </div>
            </GlassCard>
          </section>

          {/* Section 2: MCP Config */}
          <section aria-label="MCP 客户端配置">
            <div className="mb-2 flex flex-wrap items-center justify-between gap-2.5 px-1">
              <span
                className="text-[12.5px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                MCP 配置
              </span>
              <IosSegmentedControl
                options={CLIENT_OPTIONS}
                value={clientTab}
                onChange={setClientTab}
                ariaLabel="选择 MCP 客户端"
              />
            </div>

            <GlassCard padding="none">
              <div
                className="flex flex-wrap items-center justify-between gap-2.5 px-4 py-2.5"
                style={{ borderBottom: "1px solid var(--hairline)" }}
              >
                <div className="flex flex-wrap items-center gap-2.5">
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
                  size="xs"
                  onError={onCopyError}
                />
              </div>

              {clientTab === "claude" && transport === "http" && (
                <div
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5"
                  style={{ borderBottom: "1px solid var(--hairline)" }}
                >
                  <div className="min-w-0 flex-1">
                    <div
                      className="text-[11.5px]"
                      style={{ color: "var(--text-tertiary)" }}
                    >
                      命令行快捷添加
                    </div>
                    <code
                      className="mt-0.5 block truncate text-[12px] selectable"
                      style={{ color: "var(--text-primary)" }}
                    >
                      {snippets.claudeCliCmd}
                    </code>
                  </div>
                  <CopyPill
                    text={snippets.claudeCliCmd}
                    label="复制"
                    size="xs"
                    onError={onCopyError}
                  />
                </div>
              )}

              <pre
                className="apple-scroll code-surface selectable m-0 overflow-x-auto rounded-b-[13px] p-3.5 text-[12px] leading-relaxed"
                style={{
                  background: "var(--code-bg)",
                  color: "var(--text-primary)",
                }}
              >
                <code>{activeSnippet.code}</code>
              </pre>
            </GlassCard>
          </section>

          {/* Section 3: cprism CLI */}
          <section aria-label="cprism CLI">
            <div className="mb-2 flex items-baseline justify-between px-1">
              <span
                className="text-[12.5px] font-medium"
                style={{ color: "var(--text-secondary)" }}
              >
                cprism CLI
              </span>
              {apiService.cliInPath && (
                <span
                  className="inline-flex items-center gap-1 text-[11.5px] font-medium"
                  style={{ color: "var(--status-green-text)" }}
                >
                  <CheckIcon size={12} />
                  已在 PATH 中
                </span>
              )}
            </div>

            <GlassCard padding="none">
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    可执行文件路径
                  </div>
                  <div
                    className="mt-0.5 truncate text-[11.5px] tabular-nums selectable"
                    style={{ color: "var(--text-secondary)" }}
                    title={apiService.cliPath ?? "与主程序同目录"}
                  >
                    {apiService.cliPath ?? "与主程序同目录"}
                  </div>
                </div>

                <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    onClick={onOpenCliDir}
                    className="apple-btn-secondary h-[28px] px-2.5 text-[12px]"
                  >
                    <FolderIcon size={13} />
                    <span>打开目录</span>
                  </button>

                  <button
                    type="button"
                    disabled={addingPath || apiService.cliInPath}
                    onClick={() => void handleAddPath()}
                    className={
                      apiService.cliInPath
                        ? "apple-btn-secondary h-[28px] px-2.5 text-[12px]"
                        : "apple-btn-primary h-[28px] px-2.5 text-[12px]"
                    }
                    style={
                      apiService.cliInPath
                        ? { color: "var(--status-green-text)" }
                        : undefined
                    }
                  >
                    {apiService.cliInPath ? (
                      <CheckIcon size={13} />
                    ) : (
                      <TerminalPathIcon size={13} />
                    )}
                    <span>
                      {addingPath
                        ? "配置中..."
                        : apiService.cliInPath
                          ? "已加入 PATH"
                          : "加入 PATH"}
                    </span>
                  </button>
                </div>
              </div>

              {cliCommands.map((item) => (
                <div key={item.cmd}>
                  <div
                    className="ml-4"
                    style={{ borderTop: "1px solid var(--hairline)" }}
                  />
                  <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                    <div className="min-w-0 flex-1">
                      <div
                        className="text-[11.5px]"
                        style={{ color: "var(--text-tertiary)" }}
                      >
                        {item.label}
                      </div>
                      <code
                        className="mt-0.5 block truncate text-[12px] selectable"
                        style={{ color: "var(--text-primary)" }}
                      >
                        {item.cmd}
                      </code>
                    </div>
                    <CopyPill
                      text={item.cmd}
                      label="复制"
                      size="xs"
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
