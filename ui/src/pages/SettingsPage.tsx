import { useEffect, useMemo, useState, type FormEvent } from "react";
import type {
  BoardViewDto,
  SettingsDto,
  ThemeMode,
  UpdateSettingsInput,
} from "../types/domain";
import {
  AppleStepper,
  AppleTokenField,
  IosSegmentedControl,
  IosSwitch,
  mergeKeywordTokens,
} from "../components/AppleControls";
import { GlassCard } from "../components/GlassCard";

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

// eslint-disable-next-line no-control-regex
const INVALID_KEYWORD_RE = /[\s\x00-\x1f\x7f]/;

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
  const [keywordDraft, setKeywordDraft] = useState("");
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
    setKeywordDraft("");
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
    const effectiveKeywords = mergeKeywordTokens(keywords, keywordDraft);
    if (effectiveKeywords.length !== settings.interactiveKeywords.length) return true;
    for (let i = 0; i < effectiveKeywords.length; i++) {
      if (effectiveKeywords[i] !== settings.interactiveKeywords[i]) return true;
    }
    return false;
  }, [
    autostart,
    theme,
    humanIdleSec,
    keywords,
    keywordDraft,
    logMaxLines,
    apiBindPort,
    settings,
  ]);

  const handleSelectTheme = (next: ThemeMode) => {
    setTheme(next);
    onPreviewTheme(next);
  };

  const handleReset = () => {
    setAutostart(settings.autostart);
    setTheme(settings.theme);
    setHumanIdleSec(Math.max(1, Math.round(settings.humanIdleTimeoutMs / 1000)));
    setKeywords(settings.interactiveKeywords);
    setKeywordDraft("");
    setLogMaxLines(settings.logMaxLines);
    setApiBindPort(settings.apiBindPort);
    setValidationError(null);
    onPreviewTheme(null);
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!Number.isFinite(humanIdleSec) || humanIdleSec < 1 || humanIdleSec > 300) {
      setValidationError("静默恢复时长需在 1 ~ 300 秒之间");
      return;
    }
    if (!Number.isInteger(logMaxLines) || logMaxLines < 100 || logMaxLines > 20000) {
      setValidationError("日志缓存上限需在 100 ~ 20000 行之间");
      return;
    }
    if (!Number.isInteger(apiBindPort) || apiBindPort < 1024 || apiBindPort > 65535) {
      setValidationError("本地服务端口需在 1024 ~ 65535 之间");
      return;
    }
    const conflict = boards.find((b) => b.tcpPort === apiBindPort);
    if (conflict) {
      setValidationError(`端口 ${apiBindPort} 与「${conflict.alias}」冲突`);
      return;
    }

    const finalKeywords = mergeKeywordTokens(keywords, keywordDraft);
    const badKeyword = finalKeywords.find(
      (kw) => kw.length === 0 || INVALID_KEYWORD_RE.test(kw),
    );
    if (badKeyword !== undefined) {
      setValidationError("强交互关键词不能包含空白或控制字符");
      return;
    }
    if (keywordDraft.length > 0) {
      setKeywords(finalKeywords);
      setKeywordDraft("");
    }

    setValidationError(null);
    setSaving(true);
    const ok = await onSaveSettings({
      apiBindPort,
      theme,
      autostart,
      humanIdleTimeoutMs: Math.round(humanIdleSec) * 1000,
      interactiveKeywords: finalKeywords,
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
      {/* Crisp Header — ZERO filler subtitle */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-3">
        <h1
          className="text-[20px] font-semibold leading-tight tracking-[-0.02em]"
          style={{ color: "var(--text-primary)" }}
        >
          设置
        </h1>

        <div className="flex items-center gap-2">
          {isDirty && (
            <button
              type="button"
              onClick={handleReset}
              className="apple-btn-secondary h-[30px] px-3 text-[12.5px]"
              style={{ color: "var(--text-secondary)" }}
            >
              还原
            </button>
          )}
          <button
            type="submit"
            disabled={saving || !isDirty}
            className="apple-btn-primary h-[30px] px-3.5 text-[12.5px]"
          >
            {saving ? "保存中..." : "保存"}
          </button>
        </div>
      </div>

      {validationError && (
        <div
          className="liquid-glass mt-3.5 shrink-0 rounded-[10px] px-3.5 py-2 text-[12.5px]"
          style={{ color: "var(--text-primary)" }}
        >
          <span
            className="font-semibold"
            style={{ color: "var(--status-red-text)" }}
          >
            错误：
          </span>
          {validationError}
        </div>
      )}

      {/* macOS / iOS System Settings Inset Grouped Lists */}
      <div className="apple-scroll mt-5 flex-1 overflow-y-auto pr-1 pb-3">
        <div className="flex flex-col gap-5">
          {/* Group 1: 通用 */}
          <section aria-label="通用">
            <div
              className="mb-2 px-1 text-[12.5px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              通用
            </div>
            <GlassCard padding="none">
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <span
                  className="text-[13.5px] font-medium"
                  style={{ color: "var(--text-primary)" }}
                >
                  外观
                </span>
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

              <div className="flex items-center justify-between gap-3 px-4 py-3">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    开机自启动
                  </div>
                  <div
                    className="mt-0.5 text-[11.5px]"
                    style={{ color: "var(--text-tertiary)" }}
                  >
                    登录时静默启动至托盘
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
            <div
              className="mb-2 px-1 text-[12.5px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              人工介入保护
            </div>
            <GlassCard padding="none">
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    静默恢复时长
                  </div>
                  <div
                    className="mt-0.5 text-[11.5px]"
                    style={{ color: "var(--text-tertiary)" }}
                  >
                    停止输入后自动恢复 AI 写入
                  </div>
                </div>
                <AppleStepper
                  ariaLabel="静默恢复时长"
                  value={humanIdleSec}
                  min={1}
                  max={300}
                  step={1}
                  unit="秒"
                  inputWidthClass="w-12"
                  onChange={setHumanIdleSec}
                />
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              <div className="flex flex-col gap-2.5 px-4 py-3">
                <div>
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    强交互关键词
                  </div>
                  <div
                    className="mt-0.5 text-[11.5px]"
                    style={{ color: "var(--text-tertiary)" }}
                  >
                    命中后持续锁定 AI，按 Enter 或逗号添加
                  </div>
                </div>

                <AppleTokenField
                  ariaLabel="强交互关键词"
                  tokens={keywords}
                  draft={keywordDraft}
                  onDraftChange={(next) => {
                    setKeywordDraft(next);
                    setValidationError(null);
                  }}
                  onChange={(next) => {
                    setKeywords(next);
                    setValidationError(null);
                  }}
                  placeholder="输入命令名（如 vim、top、gdb）"
                />
              </div>
            </GlassCard>
          </section>

          {/* Group 3: 服务与缓存 */}
          <section aria-label="服务与缓存">
            <div
              className="mb-2 px-1 text-[12.5px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              服务与缓存
            </div>
            <GlassCard padding="none">
              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <div className="min-w-0 flex-1">
                  <div
                    className="text-[13.5px] font-medium"
                    style={{ color: "var(--text-primary)" }}
                  >
                    单板日志缓存上限
                  </div>
                  <div
                    className="mt-0.5 text-[11.5px]"
                    style={{ color: "var(--text-tertiary)" }}
                  >
                    超出自动淘汰旧日志
                  </div>
                </div>
                <AppleStepper
                  ariaLabel="单板日志缓存上限"
                  value={logMaxLines}
                  min={100}
                  max={20000}
                  step={100}
                  unit="行"
                  inputWidthClass="w-16"
                  onChange={setLogMaxLines}
                />
              </div>

              <div
                className="ml-4"
                style={{ borderTop: "1px solid var(--hairline)" }}
              />

              <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
                <span
                  className="text-[13.5px] font-medium"
                  style={{ color: "var(--text-primary)" }}
                >
                  本地服务端口
                </span>
                <AppleStepper
                  ariaLabel="本地服务端口"
                  value={apiBindPort}
                  min={1024}
                  max={65535}
                  step={1}
                  prefix="127.0.0.1:"
                  inputWidthClass="w-14"
                  onChange={setApiBindPort}
                />
              </div>
            </GlassCard>
          </section>
        </div>
      </div>
    </form>
  );
}
