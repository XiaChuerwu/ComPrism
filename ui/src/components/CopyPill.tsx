import { useCallback, useEffect, useRef, useState } from "react";
import { copyToClipboard } from "../api/tauri";
import { CheckIcon, CopyIcon } from "./Icons";

interface CopyPillProps {
  text: string;
  label?: string;
  copiedLabel?: string;
  tabular?: boolean;
  size?: "xs" | "sm" | "md";
  className?: string;
  onError?: (err: unknown) => void;
}

export function CopyPill({
  text,
  label,
  copiedLabel = "已复制",
  tabular = false,
  size = "sm",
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
      ? "px-2 py-0.5 text-[11.5px] rounded-[6px]"
      : size === "sm"
        ? "px-2.5 py-1 text-[12px]"
        : "px-3 py-1.5 text-[12.5px]";

  return (
    <button
      type="button"
      onClick={() => void handleCopy()}
      title={`点击复制：${text}`}
      className={`apple-btn-secondary ${sizeClass} ${tabular ? "tabular-nums" : ""} ${className}`.trim()}
      style={{
        color: copied ? "var(--status-green-text)" : "var(--text-primary)",
      }}
    >
      <span className="truncate">{copied ? copiedLabel : (label ?? text)}</span>
      <span
        className="shrink-0"
        style={{
          color: copied ? "var(--status-green)" : "var(--text-tertiary)",
        }}
      >
        {copied ? (
          <CheckIcon size={size === "xs" ? 11.5 : 12.5} />
        ) : (
          <CopyIcon size={size === "xs" ? 11.5 : 12.5} />
        )}
      </span>
    </button>
  );
}
