import { useEffect, useMemo, useRef, useState } from "react";
import { useLiveLogStream } from "../hooks/useLiveLogStream";
import type { BoardViewDto, LogEntryDto, LogKind } from "../types/domain";
import { formatLogTime, stripAnsi } from "../utils/ansi";
import {
  ArrowDownIcon,
  ChevronDownIcon,
  CloseIcon,
  SearchIcon,
  TrashIcon,
} from "../components/Icons";
import { IosSegmentedControl } from "../components/IosControls";

interface LiveLogPageProps {
  boards: BoardViewDto[];
  logMaxLines: number;
  selectedBoardId: string | null;
  onSelectBoardId: (boardId: string | null) => void;
}

type LogFilterMode = "all" | "events";

const FILTER_OPTIONS = [
  { value: "all", label: "全部输出" },
  { value: "events", label: "仅事件" },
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
  tagColor: string;
  textColor: string;
} {
  switch (kind) {
    case "human_input":
      return {
        tag: "Human",
        tagColor: "var(--status-orange-text)",
        textColor: "var(--status-orange-text)",
      };
    case "agent_cmd_start":
      return {
        tag: "Agent",
        tagColor: "var(--accent)",
        textColor: "var(--text-primary)",
      };
    case "agent_cmd_done":
      return {
        tag: "Done",
        tagColor: "var(--status-green-text)",
        textColor: "var(--status-green-text)",
      };
    case "state_change":
      return {
        tag: "System",
        tagColor: "var(--status-orange-text)",
        textColor: "var(--text-secondary)",
      };
    case "rx_data":
    default:
      return {
        tag: "RX",
        tagColor: "var(--text-tertiary)",
        textColor: "var(--text-primary)",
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
      {/* Header */}
      <div className="flex shrink-0 flex-wrap items-baseline justify-between gap-3">
        <h1
          className="text-[22px] font-semibold leading-tight tracking-[-0.02em]"
          style={{ color: "var(--text-primary)" }}
        >
          实时日志
        </h1>
        <div
          className="text-[12px] tabular-nums"
          style={{ color: "var(--text-tertiary)" }}
        >
          {filteredRows.length} / {entries.length} 行 · 上限 {logMaxLines}
        </div>
      </div>

      {/* Calm Toolbar */}
      <div className="mt-4 flex shrink-0 flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-2.5">
          {/* Board selector */}
          <div className="relative">
            <select
              aria-label="选择开发板"
              disabled={boards.length === 0}
              value={selectedBoardId ?? ""}
              onChange={(e) => onSelectBoardId(e.target.value || null)}
              className="apple-input appearance-none py-1.5 pl-3 pr-8 text-[13px] font-medium tabular-nums cursor-pointer disabled:opacity-50"
            >
              {boards.length === 0 ? (
                <option value="">暂无已配置板卡</option>
              ) : (
                boards.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.alias} ({b.portName})
                    {b.enabled ? "" : " · 未开启"}
                  </option>
                ))
              )}
            </select>
            <ChevronDownIcon
              size={14}
              className="pointer-events-none absolute right-2.5 top-1/2 -translate-y-1/2"
              style={{ color: "var(--text-secondary)" }}
            />
          </div>

          {/* iOS Segmented Control for filter */}
          <IosSegmentedControl
            options={FILTER_OPTIONS}
            value={filterMode}
            onChange={setFilterMode}
            ariaLabel="日志过滤"
          />
        </div>

        <div className="flex flex-1 flex-wrap items-center justify-end gap-2">
          {/* Search box */}
          <div className="relative min-w-[180px] max-w-[260px] flex-1">
            <SearchIcon
              size={14}
              className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2"
              style={{ color: "var(--text-tertiary)" }}
            />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="搜索日志..."
              className="apple-input w-full py-1.5 pl-8 pr-7 text-[12.5px]"
            />
            {searchQuery && (
              <button
                type="button"
                onClick={() => setSearchQuery("")}
                aria-label="清空搜索"
                className="absolute right-2 top-1/2 -translate-y-1/2 cursor-pointer transition-opacity duration-150 hover:opacity-100"
                style={{ color: "var(--text-secondary)", opacity: 0.7 }}
              >
                <CloseIcon size={13} />
              </button>
            )}
          </div>

          {/* Auto-scroll toggle */}
          <button
            type="button"
            onClick={() => {
              if (!autoScroll) {
                jumpToBottom();
              } else {
                setAutoScroll(false);
              }
            }}
            className="apple-btn-secondary px-2.5 py-1.5 text-[12.5px]"
            style={{
              color: autoScroll ? "var(--accent)" : "var(--text-secondary)",
            }}
            title="锁定自动滚底"
          >
            <ArrowDownIcon size={13} />
            <span>{autoScroll ? "自动滚底" : "已暂停滚底"}</span>
          </button>

          {/* Clear button */}
          <button
            type="button"
            disabled={!selectedBoardId || entries.length === 0}
            onClick={() => void clearLogs()}
            className="apple-btn-secondary px-2.5 py-1.5 text-[12.5px]"
            style={{ color: "var(--text-secondary)" }}
          >
            <TrashIcon size={13} />
            <span>清屏</span>
          </button>
        </div>
      </div>

      {/* Border + border-radius + overflow-hidden on the SAME container */}
      <div
        className="relative mt-3.5 flex flex-1 flex-col overflow-hidden rounded-[12px]"
        style={{
          background: "var(--card-bg)",
          border: "1px solid var(--hairline)",
          boxShadow: "var(--card-shadow)",
        }}
      >
        {error && (
          <div
            className="shrink-0 px-3.5 py-2 text-[12px]"
            style={{
              background: "var(--control-bg)",
              color: "var(--text-primary)",
              borderBottom: "1px solid var(--hairline)",
            }}
          >
            <span
              className="font-semibold"
              style={{ color: "var(--status-red-text)" }}
            >
              读取日志失败：
            </span>
            {error}
          </div>
        )}

        <div
          ref={viewportRef}
          onScroll={handleScroll}
          className="apple-scroll code-surface selectable relative flex-1 overflow-y-auto overflow-x-auto text-[12.5px]"
          style={{ background: "var(--code-bg)" }}
        >
          {!selectedBoardId ? (
            <div
              className="flex h-full items-center justify-center p-6 text-[13px]"
              style={{
                color: "var(--text-secondary)",
                fontFamily: "var(--font-sans)",
              }}
            >
              请先在「仪表盘」添加并开启至少一块开发板串口。
            </div>
          ) : loading && entries.length === 0 ? (
            <div
              className="flex h-full items-center justify-center p-6 text-[13px]"
              style={{
                color: "var(--text-secondary)",
                fontFamily: "var(--font-sans)",
              }}
            >
              正在加载实时日志...
            </div>
          ) : filteredRows.length === 0 ? (
            <div
              className="flex h-full items-center justify-center p-6 text-[13px]"
              style={{
                color: "var(--text-secondary)",
                fontFamily: "var(--font-sans)",
              }}
            >
              {entries.length === 0
                ? "暂无日志输出，串口或 Agent 产生数据后将实时显示在这里。"
                : "没有匹配当前过滤条件的日志行。"}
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
                      className="log-row flex items-center gap-2.5 px-3.5"
                      style={{
                        height: `${ROW_HEIGHT}px`,
                        lineHeight: `${ROW_HEIGHT}px`,
                      }}
                    >
                      <span
                        className="shrink-0 text-[11.5px] tabular-nums"
                        style={{ color: "var(--text-tertiary)" }}
                      >
                        {row.timeText}
                      </span>
                      <span
                        className="inline-flex w-[48px] shrink-0 items-center justify-center rounded-[5px] text-[10.5px] font-medium"
                        style={{
                          height: "18px",
                          lineHeight: "18px",
                          background: "var(--control-bg)",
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

        {/* Floating "Back to bottom" control when user scrolled up */}
        {!autoScroll && filteredRows.length > 0 && (
          <button
            type="button"
            onClick={jumpToBottom}
            className="apple-btn-primary absolute bottom-3.5 right-4 px-3 py-1.5 text-[12px]"
          >
            <ArrowDownIcon size={13} />
            <span>回到底部</span>
          </button>
        )}
      </div>
    </div>
  );
}
