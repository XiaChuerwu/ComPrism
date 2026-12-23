import type { HTMLAttributes, ReactNode } from "react";

interface GlassCardProps extends HTMLAttributes<HTMLDivElement> {
  children: ReactNode;
  interactive?: boolean;
  padding?: "none" | "sm" | "md" | "lg";
}

const PADDING_MAP = {
  none: "",
  sm: "p-3.5",
  md: "p-4",
  lg: "p-5",
};

export function GlassCard({
  children,
  interactive = false,
  padding = "md",
  className = "",
  ...rest
}: GlassCardProps) {
  return (
    <div
      className={`liquid-glass ${interactive ? "liquid-glass-interactive" : ""} ${PADDING_MAP[padding]} ${className}`.trim()}
      {...rest}
    >
      {children}
    </div>
  );
}
