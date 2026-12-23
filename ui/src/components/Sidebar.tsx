import type { ReactNode } from "react";
import type { NavPage } from "../types/domain";
import {
  AgentIcon,
  DashboardIcon,
  LogsIcon,
  PrismLogoIcon,
  SettingsIcon,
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
  { id: "dashboard", label: "仪表盘", icon: <DashboardIcon size={15.5} /> },
  { id: "logs", label: "实时日志", icon: <LogsIcon size={15.5} /> },
  { id: "agent", label: "Agent 服务", icon: <AgentIcon size={15.5} /> },
  { id: "settings", label: "设置", icon: <SettingsIcon size={15.5} /> },
];

export function Sidebar({
  activePage,
  onSelectPage,
  apiRunning,
  apiPort,
  activeBoardsCount,
  totalBoardsCount,
  appVersion,
}: SidebarProps) {
  return (
    <aside className="liquid-sidebar flex h-full shrink-0 flex-col justify-between select-none">
      <div>
        {/* Top 38px brand bar & window drag region */}
        <div
          data-tauri-drag-region
          className="flex items-center px-4"
          style={{ height: "var(--titlebar-height)" }}
        >
          <div
            data-tauri-drag-region
            className="pointer-events-none flex items-center gap-2"
          >
            <PrismLogoIcon size={16} style={{ color: "var(--accent)" }} />
            <span
              className="text-[13.5px] font-semibold tracking-[-0.015em]"
              style={{ color: "var(--text-primary)" }}
            >
              ComPrism
            </span>
          </div>
        </div>

        <nav className="mt-2.5 flex flex-col gap-1 px-2.5" aria-label="主导航">
          {NAV_ITEMS.map((item) => {
            const active = activePage === item.id;
            return (
              <button
                key={item.id}
                type="button"
                data-active={active ? "true" : "false"}
                onClick={() => onSelectPage(item.id)}
                className="sidebar-nav-item"
              >
                <span
                  className="shrink-0"
                  style={{
                    color: active ? "var(--accent)" : "var(--text-secondary)",
                  }}
                >
                  {item.icon}
                </span>
                <span className="truncate">{item.label}</span>
                {item.id === "dashboard" && totalBoardsCount > 0 && (
                  <span
                    className="ml-auto text-[11.5px] font-medium tabular-nums"
                    style={{
                      color: active ? "var(--accent)" : "var(--text-tertiary)",
                    }}
                  >
                    {activeBoardsCount}/{totalBoardsCount}
                  </span>
                )}
              </button>
            );
          })}
        </nav>
      </div>

      {/* Quiet bottom status separated by a razor-thin hairline */}
      <div
        className="mx-3 mb-3 flex items-center justify-between gap-2 pt-3"
        style={{ borderTop: "1px solid var(--hairline)" }}
      >
        <div className="flex min-w-0 items-center gap-1.5">
          <span
            className="status-dot"
            style={{
              background: apiRunning
                ? "var(--status-green)"
                : "var(--status-gray)",
            }}
          />
          <span
            className="truncate text-[11.5px] font-medium tabular-nums"
            style={{ color: "var(--text-secondary)" }}
            title={apiRunning ? `127.0.0.1:${apiPort}` : "服务未启动"}
          >
            {apiRunning ? `127.0.0.1:${apiPort}` : "未启动"}
          </span>
        </div>
        <span
          className="shrink-0 text-[11px] tabular-nums"
          style={{ color: "var(--text-tertiary)" }}
        >
          v{appVersion}
        </span>
      </div>
    </aside>
  );
}
