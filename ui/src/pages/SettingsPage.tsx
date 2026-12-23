import { useEffect, useMemo, useState, type FormEvent } from "react";
import type {
  BoardViewDto,
  SettingsDto,
  ThemeMode,
  UpdateSettingsInput,
} from "../types/domain";
import { GlassCard } from "../components/GlassCard";
import { CloseIcon, PlusIcon } from "../components/Icons";
import { IosSegmentedControl, IosSwitch } from "../components/IosControls";

interface SettingsPageProps {
  settings: SettingsDto;
  boards: BoardViewDto[];
  onRefreshSettings: () => void | Promise<void>;
  onPreviewTheme: (theme: ThemeMode | null) => void;
  onSaveSettings: (input: UpdateSettingsInput) => Promise<boolean>;
}

const THEME_OPTIONS = [
  { value: "system", label: "跟随系统" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
] as const;

export function SettingsPage({
  settings,
  boards,
  onRefreshSettings,
  onPreviewTheme,
  onSaveSettings,
}: SettingsPageProps) {
  const [autostart, setAutostart] = useState(settings.autostart);
  const [theme, setTheme] = useState<ThemeMode>(settings.theme);
  const [humanIdleSec, setHumanIdleSec] = useState(
    Math.max(1, Math.round(settings.humanIdleTimeoutMs / 1000)),
  );
  const [keywords, setKeywords] = useState<string[]>(settings.interactiveKeywords);
  const [newKeyword, setNewKeyword] = useState("");
  const [logMaxLines, setLogMaxLines] = useState(settings.logMaxLines);
  const [apiBindPort, setApiBindPort] = useState(settings.apiBindPort);
  const [saving, setSaving] = useState(false);
  const [validationError, setValidationError] = useState<string | null>(null);

  // Refresh latest backend settings on mount (e.g., autostart toggled from tray menu)
  useEffect(() => {
    void onRefreshSettings();
  }, [onRefreshSettings]);

  // Sync form state whenever backend settings change
  useEffect(() => {
    setAutostart(settings.autostart);
    setTheme(settings.theme);
    setHumanIdleSec(Math.max(1, Math.round(settings.humanIdleTimeoutMs / 1000)));
    setKeywords(settings.interactiveKeywords);
    setLogMaxLines(settings.logMaxLines);
    setApiBindPort(settings.apiBindPort);
    setValidationError(null);
    onPreviewTheme(null);
  }, [settings, onPreviewTheme]);

  // Clear live theme preview when leaving settings page without saving
  useEffect(() => {
    return () => {
      onPreviewTheme(null);
    };
  }, [onPreviewTheme]);

  const isDirty = useMemo(() => {
    if (autostart !== settings.autostart) return true;
    if (theme !== settings.theme) return true;
    if (humanIdleSec * 1000 !== settings.humanIdleTimeoutMs) return true;
    if (logMaxLines !== settings.logMaxLines) return true;
    if (apiBindPort !== settings.apiBindPort) return true;
    if (keywords.length !== settings.interactiveKeywords.length) return true;
    for (let i = 0; i < keywords.length; i++) {
      if (keywords[i] !== settings.interactiveKeywords[i]) return true;
    }
    return false;
  }, [autostart, theme, humanIdleSec, keywords, logMaxLines, apiBindPort, settings]);

  const handleSelectTheme = (next: ThemeMode) => {
    setTheme(next);
    onPreviewTheme(next);
  };

  const handleAddKeyword = () => {
    const cleaned = newKeyword.trim();
    if (!cleaned) return;
    if (keywords.some((k) => k.toLowerCase() === cleaned.toLowerCase())) {
      setNewKeyword("");
      return;
    }
    setKeywords((prev) => [...prev, cleaned]);
    setNewKeyword("");
    setValidationError(null);
  };

  const handleRemoveKeyword = (target: string) => {
    setKeywords((prev) => prev.filter((k) => k !== target));
  };

  const handleReset = () => {
    setAutostart(settings.autostart);
    setTheme(settings.theme);
    setHumanIdleSec(Math.max(1, Math.round(settings.humanIdleTimeoutMs / 1000)));
    setKeywords(settings.interactiveKeywords);
    setNewKeyword("");
    setLogMaxLines(settings.logMaxLines);
    setApiBindPort(settings.apiBindPort);
    setValidationError(null);
    onPreviewTheme(null);
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!Number.isFinite(humanIdleSec) || humanIdleSec < 1 || humanIdleSec > 300) {
      setValidationError("人工静默恢复时长需设置在 1 ~ 300 秒之间");
      return;
    }
    if (!Number.isInteger(logMaxLines) || logMaxLines < 100 || logMaxLines > 20000) {
      setValidationError("单板内存日志缓存上限需在 100 ~ 20000 行之间");
      return;
    }
    if (!Number.isInteger(apiBindPort) || apiBindPort < 1024 || apiBindPort > 65535) {
      setValidationError("本地 Agent 服务端口需在 1024 ~ 65535 之间");
      return;
    }
    const conflict = boards.find((b) => b.tcpPort === apiBindPort);
    if (conflict) {
      setValidationError(
        `Agent 服务端口 ${apiBindPort} 与板卡「${conflict.alias}」的 TCP 共享端口冲突`,
      );
      return;
    }

    setValidationError(null);
    setSaving(true);
    const ok = await onSaveSettings({
      apiBindPort,
      theme,
      autostart,
      humanIdleTimeoutMs: Math.round(humanIdleSec) * 1000,
      interactiveKeywords: keywords,
      logMaxLines,
    });
    setSaving(false);
    if (ok) {
      onPreviewTheme(null);
    }
  };

  return (
    <form
      onSubmit={(e) => void handleSubmit(e)}
      className="flex h-full flex-col overflow-hidden"
    >
      {/* Header */}
      <div className="flex shrink-0 flex-wrap items-start justify-between gap-3">
        <div>
          <h1
            className="text-[22px] font-semibold leading-tight tracking-[-0.02em]"
            style={{ color: "var(--text-primary)" }}
          >
            设置
          </h1>
          <p
            className="mt-1 text-[13px]"
            style={{ color: "var(--text-secondary)" }}
          >
            配置由 Rust 核心持久化管理，关闭窗口缩入托盘后状态保持不变
          </p>
        </div>

        <div className="flex items-center gap-2">
          {isDirty && (
            <button
              type="button"
              onClick={handleReset}
              className="apple-btn-secondary px-3 py-1.5 text-[13px]"
              style={{ color: "var(--text-secondary)" }}
            >
              还原修改
            </button>
          )}
          <button
            type="submit"
            disabled={saving || !isDirty}
            className="apple-btn-primary px-4 py-1.5 text-[13px]"
          >
            {saving ? "保存中..." : isDirty ? "保存设置" : "已保存"}
          </button>
        </div>
      </div>

      {validationError && (
        <div
          className="mt-4 shrink-0 rounded-[10px] px-4 py-2.5 text-[12.5px]"
          style={{
            background: "var(--card-bg)",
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
          {validationError}
        </div>
      )}

      {/* Apple System Settings Inset Grouped Lists */}
      <div className="apple-scroll mt-6 flex-1 overflow-y-auto pr-1 pb-4">
        <div className="flex flex-col gap-6">
          {/* Group 1: 外观与启动 */}
          <section aria-label="外观与启动">
            <h2
              className="mb-2 px-1 text-[13px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              外观与启动
            </h2>
            <GlassCard padding="none">
              {/* Row: Appearance segmented control */}
              <div className="flex flex-wrap items-center justify-between gap-4 px-4 py-3.5">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    外观
                  </div>
                  <div
                    className="mt-0.5 text-[12px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    配合 Windows 11 Mica 材质切换浅色或深色界面
                  </div>
                </div>
                <IosSegmentedControl
                  options={THEME_OPTIONS}
                  value={theme}
                  onChange={handleSelectTheme}
                  ariaLabel="外观主题"
                />
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              {/* Row: Autostart toggle */}
              <div className="flex items-center justify-between gap-4 px-4 py-3.5">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    开机自启动
                  </div>
                  <div
                    className="mt-0.5 text-[12px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    登录 Windows 时静默启动到系统托盘（--minimized）
                  </div>
                </div>
                <IosSwitch
                  checked={autostart}
                  ariaLabel="开机自启动"
                  onChange={setAutostart}
                />
              </div>
            </GlassCard>
          </section>

          {/* Group 2: 人工介入保护 */}
          <section aria-label="人工介入保护">
            <h2
              className="mb-2 px-1 text-[13px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              人工介入保护
            </h2>
            <GlassCard padding="none">
              {/* Row: Idle timeout */}
              <div className="flex flex-wrap items-center justify-between gap-4 px-4 py-3.5">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    人工静默恢复时长
                  </div>
                  <div
                    className="mt-0.5 text-[12px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    终端停止输入超过该时长后，自动恢复待发送的 Agent 命令（默认 5 秒）
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <input
                    type="number"
                    min={1}
                    max={300}
                    value={humanIdleSec}
                    onChange={(e) => setHumanIdleSec(Number(e.target.value))}
                    className="apple-input w-20 px-2.5 py-1.5 text-right text-[13px] tabular-nums"
                  />
                  <span
                    className="text-[12.5px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    秒
                  </span>
                </div>
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              {/* Row: Interactive keywords */}
              <div className="flex flex-col gap-3 px-4 py-3.5">
                <div>
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    强交互保护关键词
                  </div>
                  <div
                    className="mt-0.5 text-[12px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    人工输入命中以下程序名时持续锁定 AI 写入，不因短暂静默释放
                  </div>
                </div>

                <div className="flex flex-wrap gap-1.5">
                  {keywords.map((kw) => (
                    <span
                      key={kw}
                      className="inline-flex items-center gap-1 rounded-[6px] px-2.5 py-1 text-[12.5px] font-medium"
                      style={{
                        background: "var(--control-bg)",
                        border: "1px solid var(--hairline)",
                        color: "var(--text-primary)",
                      }}
                    >
                      <span>{kw}</span>
                      <button
                        type="button"
                        onClick={() => handleRemoveKeyword(kw)}
                        aria-label={`移除关键词 ${kw}`}
                        className="ml-0.5 inline-flex items-center justify-center rounded-[4px] p-0.5 cursor-pointer transition-opacity duration-150 hover:opacity-100"
                        style={{ color: "var(--text-secondary)", opacity: 0.7 }}
                      >
                        <CloseIcon size={11} />
                      </button>
                    </span>
                  ))}
                  {keywords.length === 0 && (
                    <span
                      className="text-[12px]"
                      style={{ color: "var(--text-tertiary)" }}
                    >
                      暂无关键词（仅依赖全屏 ANSI 切屏检测）
                    </span>
                  )}
                </div>

                <div className="flex items-center gap-2">
                  <input
                    type="text"
                    value={newKeyword}
                    onChange={(e) => setNewKeyword(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        handleAddKeyword();
                      }
                    }}
                    placeholder="输入命令名（如 nano、gdb、menuconfig）后回车"
                    className="apple-input max-w-[340px] flex-1 px-3 py-1.5 text-[12.5px]"
                  />
                  <button
                    type="button"
                    onClick={handleAddKeyword}
                    className="apple-btn-secondary px-3 py-1.5 text-[12.5px]"
                  >
                    <PlusIcon size={13} />
                    <span>添加</span>
                  </button>
                </div>
              </div>
            </GlassCard>
          </section>

          {/* Group 3: 日志与本地服务 */}
          <section aria-label="日志与本地服务">
            <h2
              className="mb-2 px-1 text-[13px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              日志与本地服务
            </h2>
            <GlassCard padding="none">
              {/* Row: Log ring buffer max lines */}
              <div className="flex flex-wrap items-center justify-between gap-4 px-4 py-3.5">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    单板内存日志缓存上限
                  </div>
                  <div
                    className="mt-0.5 text-[12px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    有界环形缓存，超出自动淘汰旧行，保持长时间运行内存稳定（默认 3000 行）
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <input
                    type="number"
                    min={100}
                    max={20000}
                    step={100}
                    value={logMaxLines}
                    onChange={(e) => setLogMaxLines(Number(e.target.value))}
                    className="apple-input w-24 px-2.5 py-1.5 text-right text-[13px] tabular-nums"
                  />
                  <span
                    className="text-[12.5px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    行
                  </span>
                </div>
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              {/* Row: Local Agent API port */}
              <div className="flex flex-wrap items-center justify-between gap-4 px-4 py-3.5">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    本地 Agent 服务端口
                  </div>
                  <div
                    className="mt-0.5 text-[12px]"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    HTTP API 与 MCP 端点统一监听在 127.0.0.1（默认 4000，保存后平滑重启）
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <span
                    className="text-[12.5px] tabular-nums"
                    style={{ color: "var(--text-tertiary)" }}
                  >
                    127.0.0.1:
                  </span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    value={apiBindPort}
                    onChange={(e) => setApiBindPort(Number(e.target.value))}
                    className="apple-input w-24 px-2.5 py-1.5 text-right text-[13px] tabular-nums"
                  />
                </div>
              </div>
            </GlassCard>
          </section>
        </div>
      </div>
    </form>
  );
}
