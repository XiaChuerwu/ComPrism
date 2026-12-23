import type { ReactNode } from "react";
import type { NavPage } from "../types/domain";
import { AgentIcon, DashboardIcon, LogsIcon, SettingsIcon } from "./Icons";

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
  { id: "dashboard", label: "仪表盘", icon: <DashboardIcon size={16} /> },
  { id: "logs", label: "实时日志", icon: <LogsIcon size={16} /> },
  { id: "agent", label: "Agent 服务", icon: <AgentIcon size={16} /> },
  { id: "settings", label: "设置", icon: <SettingsIcon size={16} /> },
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
    <aside
      className="flex shrink-0 flex-col justify-between px-3 py-4"
      style={{
        width: "var(--sidebar-width)",
        background: "var(--sidebar-bg)",
        borderRight: "1px solid var(--hairline)",
      }}
    >
      <div>
        <div className="mb-4 px-2.5">
          <div
            className="truncate text-[14px] font-semibold tracking-[-0.015em]"
            style={{ color: "var(--text-primary)" }}
          >
            棱镜串口
          </div>
          <div
            className="mt-0.5 truncate text-[11.5px]"
            style={{ color: "var(--text-tertiary)" }}
          >
            本地串口共享网关
          </div>
        </div>

        <nav className="flex flex-col gap-0.5" aria-label="主导航">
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
                <span
                  className="truncate"
                  style={{
                    color: active ? "var(--accent)" : undefined,
                  }}
                >
                  {item.label}
                </span>
                {item.id === "dashboard" && totalBoardsCount > 0 && (
                  <span
                    className="ml-auto text-[12px] tabular-nums"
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

      {/* Quiet bottom status separated by a hairline — no nested card or pills */}
      <div
        className="px-2 pt-3"
        style={{ borderTop: "1px solid var(--hairline)" }}
      >
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <span
              className="status-dot"
              style={{
                background: apiRunning
                  ? "var(--status-green)"
                  : "var(--status-gray)",
              }}
            />
            <span
              className="truncate text-[12px] font-medium tabular-nums"
              style={{ color: "var(--text-secondary)" }}
            >
              {apiRunning ? `API :${apiPort}` : "API 未就绪"}
            </span>
          </div>
          <span
            className="shrink-0 text-[11.5px] tabular-nums"
            style={{ color: "var(--text-tertiary)" }}
          >
            v{appVersion}
          </span>
        </div>
        <div
          className="mt-1 text-[11.5px] leading-snug"
          style={{ color: "var(--text-tertiary)" }}
        >
          关闭窗口自动缩入托盘
        </div>
      </div>
    </aside>
  );
}
