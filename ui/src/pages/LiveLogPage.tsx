import { useEffect, useMemo, useRef, useState } from "react";
import { useLiveLogStream } from "../hooks/useLiveLogStream";
import type { BoardViewDto, LogEntryDto, LogKind } from "../types/domain";
import { formatLogTime, stripAnsi } from "../utils/ansi";
import {
  AppleSearchField,
  FlSegmentedControl,
  FlSelect,
  type AppleSelectOption,
} from "../components/AppleControls";
import { DashboardCard } from "../components/GlassCard";
import { ArrowDownIcon, TrashIcon } from "../components/Icons";

interface LiveLogPageProps {
  boards: BoardViewDto[];
  logMaxLines: number;
  selectedBoardId: string | null;
  onSelectBoardId: (boardId: string | null) => void;
}

type LogFilterMode = "all" | "events";

const FILTER_OPTIONS = [
  { value: "all", label: "全部" },
  { value: "events", label: "事件" },
] as const;

const ROW_HEIGHT = 26;
const OVERSCAN = 16;

interface PreparedLogRow {
  entry: LogEntryDto;
  timeText: string;
  cleanText: string;
  tagLabel: string;
}

function getKindMeta(kind: LogKind): {
  tag: string;
  tagBg: string;
  tagColor: string;
  textColor: string;
} {
  switch (kind) {
    case "human_input":
      return {
        tag: "Human",
        tagBg: "var(--warn-fill)",
        tagColor: "var(--warn-ink)",
        textColor: "var(--warn-ink)",
      };
    case "agent_cmd_start":
      return {
        tag: "Agent",
        tagBg: "var(--primary-soft)",
        tagColor: "var(--primary)",
        textColor: "var(--on-surface)",
      };
    case "agent_cmd_done":
      return {
        tag: "Done",
        tagBg: "var(--ok-fill)",
        tagColor: "var(--ok-ink)",
        textColor: "var(--ok-ink)",
      };
    case "state_change":
      return {
        tag: "System",
        tagBg: "var(--warn-fill)",
        tagColor: "var(--warn-ink)",
        textColor: "var(--on-surface-variant)",
      };
    case "rx_data":
    default:
      return {
        tag: "RX",
        tagBg: "var(--surface-block)",
        tagColor: "var(--on-surface-variant)",
        textColor: "var(--on-surface)",
      };
  }
}

export function LiveLogPage({
  boards,
  logMaxLines,
  selectedBoardId,
  onSelectBoardId,
}: LiveLogPageProps) {
  const [filterMode, setFilterMode] = useState<LogFilterMode>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [autoScroll, setAutoScroll] = useState(true);

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(420);

  // Ensure a valid board is selected whenever board list changes
  useEffect(() => {
    if (boards.length === 0) {
      if (selectedBoardId !== null) onSelectBoardId(null);
      return;
    }
    if (!selectedBoardId || !boards.some((b) => b.id === selectedBoardId)) {
      const preferred = boards.find((b) => b.enabled) ?? boards[0];
      onSelectBoardId(preferred.id);
    }
  }, [boards, selectedBoardId, onSelectBoardId]);

  const boardOptions = useMemo<AppleSelectOption<string>[]>(
    () =>
      boards.map((b) => ({
        value: b.id,
        label: b.alias,
        caption: b.enabled ? b.portName : `${b.portName} · 关`,
      })),
    [boards],
  );

  const { entries, loading, error, clearLogs } = useLiveLogStream(
    selectedBoardId,
    logMaxLines,
  );

  // Pre-strip ANSI once per entry batch and apply filter/search
  const filteredRows = useMemo<PreparedLogRow[]>(() => {
    const q = searchQuery.trim().toLowerCase();
    const out: PreparedLogRow[] = [];
    for (let i = 0; i < entries.length; i++) {
      const entry = entries[i];
      if (filterMode === "events" && entry.kind === "rx_data") {
        continue;
      }
      const cleanText = stripAnsi(entry.text);
      const tagLabel = getKindMeta(entry.kind).tag;
      if (q) {
        if (
          !cleanText.toLowerCase().includes(q) &&
          !tagLabel.toLowerCase().includes(q)
        ) {
          continue;
        }
      }
      out.push({
        entry,
        timeText: formatLogTime(entry.timestampMs),
        cleanText,
        tagLabel,
      });
    }
    return out;
  }, [entries, filterMode, searchQuery]);

  // Measure virtual viewport height via ResizeObserver
  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    setViewportHeight(el.clientHeight || 420);

    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((items) => {
      for (const item of items) {
        if (item.contentRect.height > 0) {
          setViewportHeight(item.contentRect.height);
        }
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const totalHeight = filteredRows.length * ROW_HEIGHT;
  const maxScrollTop = Math.max(0, totalHeight - viewportHeight);
  const effectiveScrollTop = Math.min(scrollTop, maxScrollTop);

  // Reset scroll cleanly when switching boards or changing filter/search criteria
  useEffect(() => {
    const el = viewportRef.current;
    const height = el?.clientHeight || viewportHeight;
    const targetTop = autoScroll ? Math.max(0, totalHeight - height) : 0;
    if (el) {
      el.scrollTop = targetTop;
    }
    setScrollTop(targetTop);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedBoardId, filterMode, searchQuery]);

  // Keep DOM scrollTop & React scrollTop synchronized when totalHeight/viewportHeight changes
  useEffect(() => {
    const el = viewportRef.current;
    const height = el?.clientHeight || viewportHeight;
    const maxScroll = Math.max(0, totalHeight - height);

    if (autoScroll) {
      if (el) el.scrollTop = maxScroll;
      setScrollTop(maxScroll);
      return;
    }

    if (el && el.scrollTop > maxScroll) {
      el.scrollTop = maxScroll;
    }
    setScrollTop((prev) => (prev > maxScroll ? maxScroll : prev));
  }, [autoScroll, totalHeight, viewportHeight]);

  const handleScroll = () => {
    const el = viewportRef.current;
    if (!el) return;
    const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
    const nextTop = Math.min(Math.max(0, el.scrollTop), maxScroll);
    setScrollTop(nextTop);

    const distanceFromBottom = maxScroll - nextTop;
    if (maxScroll > 0 && distanceFromBottom > ROW_HEIGHT * 2 && autoScroll) {
      setAutoScroll(false);
    } else if (distanceFromBottom <= 8 && !autoScroll) {
      setAutoScroll(true);
    }
  };

  const jumpToBottom = () => {
    setAutoScroll(true);
    const el = viewportRef.current;
    if (!el) return;
    const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
    el.scrollTop = maxScroll;
    setScrollTop(maxScroll);
  };

  // Virtual window calculation: constant DOM node count regardless of 3000+ rows
  const startIndex = Math.max(
    0,
    Math.floor(effectiveScrollTop / ROW_HEIGHT) - OVERSCAN,
  );
  const visibleCount = Math.ceil(viewportHeight / ROW_HEIGHT) + OVERSCAN * 2;
  const endIndex = Math.min(filteredRows.length, startIndex + visibleCount);
  const visibleRows = filteredRows.slice(startIndex, endIndex);

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Single clean FlClash top toolbar */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2.5">
          <h1 className="fl-page-title">实时日志</h1>

          <FlSelect
            ariaLabel="选择开发板"
            surface="page"
            options={boardOptions}
            value={selectedBoardId ?? ""}
            onChange={(val) => onSelectBoardId(val || null)}
            placeholder="暂无板卡"
            disabled={boards.length === 0}
            className="h-[36px] min-w-[152px] max-w-[216px]"
          />

          <FlSegmentedControl
            options={FILTER_OPTIONS}
            value={filterMode}
            onChange={setFilterMode}
            surface="page"
            size="sm"
            ariaLabel="日志过滤"
          />
        </div>

        <div className="flex flex-1 flex-wrap items-center justify-end gap-2">
          <AppleSearchField
            value={searchQuery}
            onChange={setSearchQuery}
            placeholder="搜索日志"
            ariaLabel="搜索日志"
            className="min-w-[160px] max-w-[230px] flex-1"
          />

          <button
            type="button"
            data-active={autoScroll ? "true" : "false"}
            onClick={() => {
              if (!autoScroll) {
                jumpToBottom();
              } else {
                setAutoScroll(false);
              }
            }}
            className="fl-toolbar-icon-btn"
            aria-label={autoScroll ? "暂停锁底" : "开启锁底"}
            title={autoScroll ? "已开启自动滚底（点击暂停）" : "已暂停自动滚底（点击恢复）"}
          >
            <ArrowDownIcon size={16} />
          </button>

          <button
            type="button"
            disabled={!selectedBoardId || entries.length === 0}
            onClick={() => void clearLogs()}
            className="fl-toolbar-icon-btn"
            aria-label="清屏"
            title="清屏"
          >
            <TrashIcon size={16} />
          </button>
        </div>
      </div>

      {/* Crisp Opaque FlClash Card Log Viewport */}
      <DashboardCard
        variant="group"
        padding="none"
        className="relative mt-4 flex flex-1 flex-col overflow-hidden"
      >
        {error && (
          <div
            className="shrink-0 px-4 py-2.5 text-[12.5px]"
            style={{
              background: "var(--error-fill)",
              color: "var(--error-ink)",
            }}
          >
            读取失败：{error}
          </div>
        )}

        <div
          ref={viewportRef}
          onScroll={handleScroll}
          className="apple-scroll code-surface selectable relative flex-1 overflow-y-auto overflow-x-auto py-2 text-[12.5px]"
        >
          {!selectedBoardId ? (
            <div
              className="flex h-full items-center justify-center p-6 text-[13.5px]"
              style={{
                color: "var(--on-surface-variant)",
                fontFamily: "var(--font-sans)",
              }}
            >
              请先在「仪表盘」添加并开启串口
            </div>
          ) : loading && entries.length === 0 ? (
            <div
              className="flex h-full items-center justify-center p-6 text-[13.5px]"
              style={{
                color: "var(--on-surface-variant)",
                fontFamily: "var(--font-sans)",
              }}
            >
              正在加载日志...
            </div>
          ) : filteredRows.length === 0 ? (
            <div
              className="flex h-full items-center justify-center p-6 text-[13.5px]"
              style={{
                color: "var(--on-surface-variant)",
                fontFamily: "var(--font-sans)",
              }}
            >
              {entries.length === 0 ? "暂无日志输出" : "无匹配日志"}
            </div>
          ) : (
            <div
              style={{
                height: `${totalHeight}px`,
                position: "relative",
                minWidth: "100%",
              }}
            >
              <div
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  right: 0,
                  transform: `translateY(${startIndex * ROW_HEIGHT}px)`,
                }}
              >
                {visibleRows.map((row) => {
                  const meta = getKindMeta(row.entry.kind);
                  return (
                    <div
                      key={row.entry.seq}
                      className="log-row flex items-center gap-2.5 px-4"
                      style={{
                        height: `${ROW_HEIGHT}px`,
                        lineHeight: `${ROW_HEIGHT}px`,
                      }}
                    >
                      <span
                        className="shrink-0 text-[11.5px] tabular-nums"
                        style={{ color: "var(--on-surface-muted)" }}
                      >
                        {row.timeText}
                      </span>
                      <span
                        className="inline-flex w-[48px] shrink-0 items-center justify-center text-[10.5px] font-semibold"
                        style={{
                          height: "18px",
                          lineHeight: "18px",
                          borderRadius: "var(--radius-pill)",
                          background: meta.tagBg,
                          color: meta.tagColor,
                          fontFamily: "var(--font-sans)",
                        }}
                      >
                        {meta.tag}
                      </span>
                      <span
                        className="whitespace-pre text-[12.5px]"
                        style={{ color: meta.textColor }}
                      >
                        {row.cleanText}
                      </span>
                    </div>
                  );
                })}
              </div>
            </div>
          )}
        </div>

        {/* Quiet bottom count bar */}
        <div
          className="flex shrink-0 items-center justify-between px-4 py-2 text-[12px] tabular-nums"
          style={{
            borderTop: "1px solid var(--outline-variant)",
            color: "var(--on-surface-muted)",
          }}
        >
          <span>
            {filteredRows.length} / {entries.length} 行
          </span>
          <span>上限 {logMaxLines}</span>
        </div>

        {!autoScroll && filteredRows.length > 0 && (
          <button
            type="button"
            onClick={jumpToBottom}
            className="fl-btn-primary absolute right-4 bottom-12 h-[32px] px-3.5 text-[12.5px]"
          >
            <ArrowDownIcon size={13} />
            <span>回到底部</span>
          </button>
        )}
      </DashboardCard>
    </div>
  );
}
