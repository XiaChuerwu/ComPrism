import type { HTMLAttributes, ReactNode } from "react";

export type DashboardCardVariant = "dashboard" | "group" | "compact";

interface DashboardCardProps extends HTMLAttributes<HTMLDivElement> {
  children: ReactNode;
  variant?: DashboardCardVariant;
  padding?: "none" | "sm" | "md" | "lg";
}

const VARIANT_CLASS: Record<DashboardCardVariant, string> = {
  dashboard: "fl-card",
  group: "fl-card-group",
  compact: "fl-card-compact",
};

const PADDING_MAP = {
  none: "",
  sm: "px-4 py-3.5",
  md: "px-[22px] py-5",
  lg: "px-6 py-5",
};

export function DashboardCard({
  children,
  variant = "dashboard",
  padding = "md",
  className = "",
  ...rest
}: DashboardCardProps) {
  return (
    <div
      className={`${VARIANT_CLASS[variant]} ${PADDING_MAP[padding]} ${className}`.trim()}
      {...rest}
    >
      {children}
    </div>
  );
}

interface DashboardBlockProps extends HTMLAttributes<HTMLDivElement> {
  children: ReactNode;
}

export function DashboardBlock({
  children,
  className = "",
  ...rest
}: DashboardBlockProps) {
  return (
    <div className={`fl-block ${className}`.trim()} {...rest}>
      {children}
    </div>
  );
}

export type DashboardChipTone = "idle" | "ok" | "warn" | "error";

interface DashboardChipProps {
  label: string;
  tone?: DashboardChipTone;
  dot?: boolean;
  title?: string;
  className?: string;
}

export function DashboardChip({
  label,
  tone = "idle",
  dot = false,
  title,
  className = "",
}: DashboardChipProps) {
  return (
    <span
      data-tone={tone}
      title={title ?? label}
      className={`fl-chip ${className}`.trim()}
    >
      {dot && (
        <span
          className="fl-chip-dot"
          style={{ background: "currentColor" }}
        />
      )}
      <span className="truncate">{label}</span>
    </span>
  );
}

/* Alias preserved for backward compatibility */
export const GlassCard = DashboardCard;
