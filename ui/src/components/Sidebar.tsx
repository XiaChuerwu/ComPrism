import { useState, type ReactNode } from "react";
import type { NavPage } from "../types/domain";
import {
  AgentIcon,
  DashboardIcon,
  LogsIcon,
  PrismLogoIcon,
  SettingsIcon,
  SidebarToggleIcon,
} from "./Icons";

interface SidebarProps {
  activePage: NavPage;
  onSelectPage: (page: NavPage) => void;
  apiRunning: boolean;
  apiPort: number;
  activeBoardsCount: number;
  totalBoardsCount: number;
  appVersion: string;
}

const NAV_ITEMS: Array<{ id: NavPage; label: string; icon: ReactNode }> = [
  { id: "dashboard", label: "仪表盘", icon: <DashboardIcon size={20} /> },
  { id: "logs", label: "实时日志", icon: <LogsIcon size={20} /> },
  { id: "agent", label: "Agent 服务", icon: <AgentIcon size={20} /> },
  { id: "settings", label: "设置", icon: <SettingsIcon size={20} /> },
];

// Exact prism_ui/lib/sidebar.dart geometry: 40px row + 4px gap = 44px stride;
// 16px indicator centered vertically inside each 40px row => offset = (40 - 16) / 2 = 12px.
const ITEM_STRIDE = 44;
const INDICATOR_TOP_OFFSET = 12;

export function Sidebar({
  activePage,
  onSelectPage,
  apiRunning,
  apiPort,
  activeBoardsCount,
  totalBoardsCount,
  appVersion,
}: SidebarProps) {
  const [expanded, setExpanded] = useState(true);

  const selectedIndex = Math.max(
    0,
    NAV_ITEMS.findIndex((item) => item.id === activePage),
  );
  const indicatorY = selectedIndex * ITEM_STRIDE + INDICATOR_TOP_OFFSET;

  return (
    <aside
      className="fl-sidebar"
      style={{
        width: expanded
          ? "var(--sidebar-width-expanded)"
          : "var(--sidebar-width-compact)",
      }}
    >
      {/* Top toggle + brand + navigation destinations */}
      <div className="flex flex-col pt-2">
        {/* FlClash sidebar collapse/expand button + brand title when expanded */}
        <div className="flex items-center px-2">
          <button
            type="button"
            onClick={() => setExpanded((prev) => !prev)}
            aria-label={expanded ? "收起侧边栏" : "展开侧边栏"}
            title={expanded ? "收起侧边栏" : "展开侧边栏"}
            className="fl-sidebar-toggle"
          >
            <SidebarToggleIcon size={19} />
          </button>

          <div
            className="ml-2 flex min-w-0 items-center gap-2 overflow-hidden transition-opacity duration-200"
            style={{
              opacity: expanded ? 1 : 0,
              pointerEvents: expanded ? "auto" : "none",
            }}
          >
            <PrismLogoIcon
              size={16}
              className="shrink-0"
              style={{ color: "var(--primary)" }}
            />
            <span
              className="truncate text-[15px] font-semibold tracking-[-0.015em]"
              style={{ color: "var(--on-surface)" }}
            >
              ComPrism
            </span>
          </div>
        </div>

        {/* Navigation rows with FlClash animated left-edge 3x16 indicator */}
        <nav
          className="relative mt-2 flex flex-col gap-1 px-2"
          aria-label="主导航"
        >
          {NAV_ITEMS.map((item) => {
            const active = activePage === item.id;
            return (
              <button
                key={item.id}
                type="button"
                data-active={active ? "true" : "false"}
                aria-current={active ? "page" : undefined}
                title={expanded ? undefined : item.label}
                onClick={() => onSelectPage(item.id)}
                className="fl-sidebar-nav-item"
              >
                {/* Fixed 40px icon column so compact/expanded transitions never shift icons */}
                <span
                  className="inline-flex h-[40px] w-[40px] shrink-0 items-center justify-center"
                  style={{
                    color: active
                      ? "var(--on-surface)"
                      : "var(--on-surface-variant)",
                  }}
                >
                  {item.icon}
                </span>

                <span
                  className="flex min-w-0 flex-1 items-center pr-3 transition-opacity duration-200"
                  style={{ opacity: expanded ? 1 : 0 }}
                >
                  <span className="truncate">{item.label}</span>
                  {item.id === "dashboard" && totalBoardsCount > 0 && (
                    <span
                      className="ml-auto pl-2 text-[12px] font-medium tabular-nums"
                      style={{
                        color: active
                          ? "var(--primary)"
                          : "var(--on-surface-muted)",
                      }}
                    >
                      {activeBoardsCount}/{totalBoardsCount}
                    </span>
                  )}
                </span>
              </button>
            );
          })}

          {/* Signature FlClash animated left-edge vertical 3x16 primary pill */}
          <span
            aria-hidden="true"
            className="fl-sidebar-indicator"
            style={{ transform: `translateY(${indicatorY}px)` }}
          />
        </nav>
      </div>

      {/* Quiet bottom status footer */}
      <div
        className="mx-2 mb-3 flex h-[34px] items-center pt-2"
        style={{ borderTop: "1px solid var(--outline-variant)" }}
      >
        {expanded ? (
          <div className="flex w-full min-w-0 items-center justify-between gap-2 px-2">
            <div className="flex min-w-0 items-center gap-2">
              <span
                className="status-dot"
                style={{
                  background: apiRunning ? "var(--ok-dot)" : "var(--idle-dot)",
                }}
              />
              <span
                className="truncate text-[12px] font-medium tabular-nums"
                style={{ color: "var(--on-surface-variant)" }}
                title={apiRunning ? `127.0.0.1:${apiPort}` : "服务未启动"}
              >
                {apiRunning ? `127.0.0.1:${apiPort}` : "未启动"}
              </span>
            </div>
            <span
              className="shrink-0 text-[11px] tabular-nums"
              style={{ color: "var(--on-surface-muted)" }}
            >
              v{appVersion}
            </span>
          </div>
        ) : (
          <div
            className="flex w-full items-center justify-center"
            title={
              apiRunning
                ? `Agent 服务运行中 · 127.0.0.1:${apiPort} · v${appVersion}`
                : `Agent 服务未启动 · v${appVersion}`
            }
          >
            <span
              className="status-dot"
              style={{
                background: apiRunning ? "var(--ok-dot)" : "var(--idle-dot)",
              }}
            />
          </div>
        )}
      </div>
    </aside>
  );
}
