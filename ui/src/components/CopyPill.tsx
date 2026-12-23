import { useCallback, useEffect, useRef, useState } from "react";
import { copyToClipboard } from "../api/tauri";
import { CheckIcon, CopyIcon } from "./Icons";

interface CopyPillProps {
  text: string;
  label?: string;
  copiedLabel?: string;
  tabular?: boolean;
  size?: "xs" | "sm" | "md";
  surface?: "card" | "block";
  className?: string;
  onError?: (err: unknown) => void;
}

export function CopyPill({
  text,
  label,
  copiedLabel = "已复制",
  tabular = false,
  size = "sm",
  surface = "card",
  className = "",
  onError,
}: CopyPillProps) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    };
  }, []);

  const handleCopy = useCallback(async () => {
    try {
      await copyToClipboard(text);
      setCopied(true);
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
      timerRef.current = window.setTimeout(() => {
        setCopied(false);
        timerRef.current = null;
      }, 1600);
    } catch (err) {
      onError?.(err);
    }
  }, [text, onError]);

  const sizeClass =
    size === "xs"
      ? "h-[28px] px-2.5 text-[12px]"
      : size === "sm"
        ? "h-[32px] px-3 text-[12.5px]"
        : "h-[36px] px-3.5 text-[13px]";

  const baseBg = surface === "block" ? "var(--surface-card)" : "var(--surface-block)";

  return (
    <button
      type="button"
      onClick={() => void handleCopy()}
      title={`点击复制：${text}`}
      className={`fl-btn-tonal ${sizeClass} ${tabular ? "tabular-nums" : ""} ${className}`.trim()}
      style={{
        background: copied ? "var(--ok-fill)" : baseBg,
        color: copied ? "var(--ok-ink)" : "var(--on-surface)",
      }}
    >
      <span className="truncate">{copied ? copiedLabel : (label ?? text)}</span>
      <span
        className="shrink-0"
        style={{
          color: copied ? "var(--ok-ink)" : "var(--on-surface-variant)",
        }}
      >
        {copied ? (
          <CheckIcon size={size === "xs" ? 12 : 13} />
        ) : (
          <CopyIcon size={size === "xs" ? 12 : 13} />
        )}
      </span>
    </button>
  );
}
