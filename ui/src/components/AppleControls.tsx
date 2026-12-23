import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import {
  AlertCircleIcon,
  CheckIcon,
  ChevronDownIcon,
  CloseIcon,
  InfoIcon,
  MinusIcon,
  PlusIcon,
  SearchIcon,
} from "./Icons";

/* -------------------------------------------------------------------------- */
/* FlSwitch — 1:1 Port of prism_ui/lib/switch.dart                             */
/* -------------------------------------------------------------------------- */

export interface FlSwitchProps {
  checked: boolean;
  disabled?: boolean;
  ariaLabel: string;
  onChange: (next: boolean) => void;
}

export function FlSwitch({
  checked,
  disabled = false,
  ariaLabel,
  onChange,
}: FlSwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      data-checked={checked ? "true" : "false"}
      onClick={() => onChange(!checked)}
      className="fl-switch"
    >
      <span className="fl-switch-thumb" />
    </button>
  );
}

/* -------------------------------------------------------------------------- */
/* FlSegmentedControl — 1:1 Port of prism_ui/lib/segmented_control.dart        */
/* -------------------------------------------------------------------------- */

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
}

export interface FlSegmentedControlProps<T extends string> {
  options: ReadonlyArray<SegmentedOption<T>>;
  value: T;
  onChange: (next: T) => void;
  ariaLabel?: string;
  surface?: "page" | "card";
  size?: "md" | "sm";
  className?: string;
}

export function FlSegmentedControl<T extends string>({
  options,
  value,
  onChange,
  ariaLabel,
  surface = "card",
  size = "md",
  className = "",
}: FlSegmentedControlProps<T>) {
  const trackRef = useRef<HTMLDivElement | null>(null);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const [thumb, setThumb] = useState<{ left: number; width: number; ready: boolean }>({
    left: 0,
    width: 0,
    ready: false,
  });

  const activeIndex = options.findIndex((opt) => opt.value === value);

  const measureThumb = useCallback(() => {
    if (activeIndex < 0) {
      setThumb((prev) => (prev.ready ? { ...prev, ready: false } : prev));
      return;
    }
    const btn = itemRefs.current[activeIndex];
    if (!btn) return;
    setThumb({
      left: btn.offsetLeft,
      width: btn.offsetWidth,
      ready: true,
    });
  }, [activeIndex]);

  useLayoutEffect(() => {
    measureThumb();
  }, [measureThumb, options]);

  useEffect(() => {
    const track = trackRef.current;
    if (!track || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => measureThumb());
    ro.observe(track);
    return () => ro.disconnect();
  }, [measureThumb]);

  return (
    <div
      ref={trackRef}
      role="tablist"
      aria-label={ariaLabel}
      data-surface={surface}
      data-size={size}
      className={`fl-segmented ${className}`.trim()}
    >
      {thumb.ready && (
        <span
          aria-hidden="true"
          className="fl-segmented-thumb"
          style={{
            width: `${thumb.width}px`,
            transform: `translateX(${thumb.left}px)`,
          }}
        />
      )}
      {options.map((opt, idx) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            ref={(el) => {
              itemRefs.current[idx] = el;
            }}
            type="button"
            role="tab"
            aria-selected={active}
            data-active={active ? "true" : "false"}
            onClick={() => onChange(opt.value)}
            className="fl-segmented-item"
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* FlSelect — 1:1 Port of prism_ui/lib/popup.dart + liquid_glass.dart:menu     */
/* -------------------------------------------------------------------------- */

export interface AppleSelectOption<T extends string> {
  value: T;
  label: string;
  caption?: string;
  disabled?: boolean;
}

export interface FlSelectProps<T extends string> {
  options: ReadonlyArray<AppleSelectOption<T>>;
  value: T | "";
  onChange: (next: T) => void;
  placeholder?: string;
  disabled?: boolean;
  ariaLabel?: string;
  surface?: "page" | "card";
  className?: string;
  tabular?: boolean;
}

interface MenuPosition {
  top?: number;
  bottom?: number;
  left: number;
  minWidth: number;
  maxHeight: number;
}

export function FlSelect<T extends string>({
  options,
  value,
  onChange,
  placeholder = "请选择",
  disabled = false,
  ariaLabel,
  surface = "card",
  className = "",
  tabular = false,
}: FlSelectProps<T>) {
  const [open, setOpen] = useState(false);
  const [highlightedIndex, setHighlightedIndex] = useState(-1);
  const [menuPos, setMenuPos] = useState<MenuPosition | null>(null);

  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const selectedOption = options.find((opt) => opt.value === value) ?? null;

  const findNextEnabledIndex = useCallback(
    (start: number, delta: 1 | -1): number => {
      if (options.length === 0) return -1;
      for (let step = 1; step <= options.length; step++) {
        const idx = (start + delta * step + options.length) % options.length;
        if (!options[idx]?.disabled) {
          return idx;
        }
      }
      return -1;
    },
    [options],
  );

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const gap = 6;
    const viewportMargin = 10;
    const preferredMaxH = 260;
    const spaceBelow = Math.max(
      0,
      window.innerHeight - rect.bottom - viewportMargin - gap,
    );
    const spaceAbove = Math.max(0, rect.top - viewportMargin - gap);
    const estimatedHeight = Math.min(preferredMaxH, options.length * 36 + 12);

    const openUpward = spaceBelow < estimatedHeight && spaceAbove > spaceBelow;
    const availableSpace = Math.max(0, openUpward ? spaceAbove : spaceBelow);
    const maxHeight = Math.max(
      44,
      Math.min(preferredMaxH, Math.floor(availableSpace)),
    );

    const minWidth = Math.max(rect.width, 148);
    const left = Math.min(
      Math.max(viewportMargin, rect.left),
      Math.max(viewportMargin, window.innerWidth - minWidth - viewportMargin),
    );

    if (openUpward) {
      const bottom = Math.max(
        viewportMargin,
        window.innerHeight - rect.top + gap,
      );
      setMenuPos({ bottom, left, minWidth, maxHeight });
    } else {
      const top = Math.max(viewportMargin, rect.bottom + gap);
      setMenuPos({ top, left, minWidth, maxHeight });
    }
  }, [options.length]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
  }, [open, updatePosition]);

  useEffect(() => {
    if (!open || highlightedIndex < 0) return;
    optionRefs.current[highlightedIndex]?.scrollIntoView({ block: "nearest" });
  }, [open, highlightedIndex]);

  useEffect(() => {
    if (!open) return;

    const handlePointerDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (triggerRef.current?.contains(target)) return;
      if (menuRef.current?.contains(target)) return;
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      } else if (e.key === "ArrowDown") {
        e.preventDefault();
        setHighlightedIndex((prev) => findNextEnabledIndex(prev, 1));
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setHighlightedIndex((prev) =>
          findNextEnabledIndex(prev < 0 ? 0 : prev, -1),
        );
      } else if (e.key === "Enter" && highlightedIndex >= 0) {
        const picked = options[highlightedIndex];
        if (picked && !picked.disabled) {
          e.preventDefault();
          onChange(picked.value);
          setOpen(false);
          triggerRef.current?.focus();
        }
      }
    };

    const handleScrollReposition = (e: Event) => {
      if (
        menuRef.current &&
        e.target instanceof Node &&
        menuRef.current.contains(e.target)
      ) {
        return;
      }
      updatePosition();
    };

    window.addEventListener("mousedown", handlePointerDown, true);
    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", handleScrollReposition, true);
    return () => {
      window.removeEventListener("mousedown", handlePointerDown, true);
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", handleScrollReposition, true);
    };
  }, [
    open,
    options,
    highlightedIndex,
    onChange,
    updatePosition,
    findNextEnabledIndex,
  ]);

  const handleToggle = () => {
    if (disabled || options.length === 0) return;
    setOpen((prev) => {
      const next = !prev;
      if (next) {
        const selectedIdx = options.findIndex(
          (o) => o.value === value && !o.disabled,
        );
        setHighlightedIndex(
          selectedIdx >= 0 ? selectedIdx : findNextEnabledIndex(-1, 1),
        );
      }
      return next;
    });
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={ariaLabel}
        data-surface={surface}
        disabled={disabled || options.length === 0}
        onClick={handleToggle}
        className={`fl-select-trigger ${tabular ? "tabular-nums" : ""} ${className}`.trim()}
      >
        <span className="flex min-w-0 items-center gap-1.5 truncate">
          {selectedOption ? (
            <>
              <span className="truncate font-medium">{selectedOption.label}</span>
              {selectedOption.caption && (
                <span
                  className="shrink-0 text-[12px] tabular-nums"
                  style={{ color: "var(--on-surface-muted)" }}
                >
                  {selectedOption.caption}
                </span>
              )}
            </>
          ) : (
            <span className="truncate" style={{ color: "var(--on-surface-muted)" }}>
              {placeholder}
            </span>
          )}
        </span>
        <ChevronDownIcon
          size={14}
          className={`shrink-0 transition-transform duration-150 ${open ? "rotate-180" : ""}`}
          style={{ color: "var(--on-surface-variant)" }}
        />
      </button>

      {open &&
        menuPos &&
        createPortal(
          <div
            ref={menuRef}
            role="listbox"
            aria-label={ariaLabel}
            className="fl-popup-menu apple-scroll fixed z-[80] overflow-y-auto"
            style={{
              top: menuPos.top !== undefined ? `${menuPos.top}px` : undefined,
              bottom:
                menuPos.bottom !== undefined ? `${menuPos.bottom}px` : undefined,
              left: `${menuPos.left}px`,
              minWidth: `${menuPos.minWidth}px`,
              maxWidth: "min(320px, calc(100vw - 20px))",
              maxHeight: `${menuPos.maxHeight}px`,
            }}
          >
            {options.map((opt, idx) => {
              const selected = opt.value === value;
              const highlighted = idx === highlightedIndex;
              return (
                <button
                  key={opt.value}
                  ref={(el) => {
                    optionRefs.current[idx] = el;
                  }}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  disabled={opt.disabled}
                  data-highlighted={highlighted ? "true" : "false"}
                  onMouseEnter={() => {
                    if (!opt.disabled) setHighlightedIndex(idx);
                  }}
                  onClick={() => {
                    if (opt.disabled) return;
                    onChange(opt.value);
                    setOpen(false);
                    triggerRef.current?.focus();
                  }}
                  className={`fl-select-option ${tabular ? "tabular-nums" : ""}`}
                >
                  <span
                    className="inline-flex w-4 shrink-0 items-center justify-center"
                    style={{ color: "var(--primary)" }}
                  >
                    {selected ? <CheckIcon size={14} strokeWidth={2.2} /> : null}
                  </span>
                  <span className="min-w-0 flex-1 truncate">{opt.label}</span>
                  {opt.caption && (
                    <span
                      className="shrink-0 text-[12px] tabular-nums"
                      style={{ color: "var(--on-surface-muted)" }}
                    >
                      {opt.caption}
                    </span>
                  )}
                </button>
              );
            })}
          </div>,
          document.body,
        )}
    </>
  );
}

/* -------------------------------------------------------------------------- */
/* AppleStepper — FlClash Filled Numeric Stepper (text + inputMode="numeric")  */
/* -------------------------------------------------------------------------- */

export interface AppleStepperProps {
  value: number;
  onChange: (next: number) => void;
  min: number;
  max: number;
  step?: number;
  unit?: string;
  prefix?: string;
  ariaLabel?: string;
  inputWidthClass?: string;
  className?: string;
  disabled?: boolean;
}

export function AppleStepper({
  value,
  onChange,
  min,
  max,
  step = 1,
  unit,
  prefix,
  ariaLabel,
  inputWidthClass = "w-16",
  className = "",
  disabled = false,
}: AppleStepperProps) {
  const [focused, setFocused] = useState(false);
  const [draft, setDraft] = useState(String(value));

  useEffect(() => {
    if (!focused) {
      setDraft(String(value));
    }
  }, [value, focused]);

  const clamp = (n: number) => Math.min(max, Math.max(min, n));

  const handleStep = (delta: number) => {
    if (disabled) return;
    const base = Number.isFinite(value) ? value : min;
    const next = clamp(base + delta);
    onChange(next);
    setDraft(String(next));
  };

  const handleInputChange = (raw: string) => {
    const cleaned = raw.replace(/[^\d]/g, "");
    setDraft(cleaned);
    if (cleaned !== "") {
      const parsed = Number.parseInt(cleaned, 10);
      if (Number.isFinite(parsed)) {
        onChange(parsed);
      }
    }
  };

  const handleBlur = () => {
    setFocused(false);
    if (draft === "") {
      setDraft(String(value));
      return;
    }
    const parsed = Number.parseInt(draft, 10);
    if (!Number.isFinite(parsed)) {
      setDraft(String(value));
      return;
    }
    onChange(parsed);
    setDraft(String(parsed));
  };

  const handleKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowUp") {
      e.preventDefault();
      handleStep(step);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      handleStep(-step);
    }
  };

  return (
    <div className={`fl-stepper ${className}`.trim()}>
      <div className="flex min-w-0 flex-1 items-center gap-1 px-3">
        {prefix && (
          <span
            className="shrink-0 text-[12.5px] tabular-nums"
            style={{ color: "var(--on-surface-muted)" }}
          >
            {prefix}
          </span>
        )}
        <input
          type="text"
          inputMode="numeric"
          aria-label={ariaLabel}
          disabled={disabled}
          value={focused ? draft : String(value)}
          onFocus={() => {
            setFocused(true);
            setDraft(String(value));
          }}
          onChange={(e) => handleInputChange(e.target.value)}
          onBlur={handleBlur}
          onKeyDown={handleKeyDown}
          className={`fl-stepper-input ${inputWidthClass} ${prefix ? "text-left" : "text-right"}`}
        />
        {unit && (
          <span
            className="shrink-0 text-[12.5px]"
            style={{ color: "var(--on-surface-muted)" }}
          >
            {unit}
          </span>
        )}
      </div>
      <button
        type="button"
        tabIndex={-1}
        disabled={disabled || value <= min}
        aria-label={ariaLabel ? `减少${ariaLabel}` : "减少"}
        onClick={() => handleStep(-step)}
        className="fl-stepper-btn"
      >
        <MinusIcon size={13} />
      </button>
      <button
        type="button"
        tabIndex={-1}
        disabled={disabled || value >= max}
        aria-label={ariaLabel ? `增加${ariaLabel}` : "增加"}
        onClick={() => handleStep(step)}
        className="fl-stepper-btn"
      >
        <PlusIcon size={13} />
      </button>
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* AppleSearchField — FlClash Full-Pill Search Bar                             */
/* -------------------------------------------------------------------------- */

export interface AppleSearchFieldProps {
  value: string;
  onChange: (next: string) => void;
  placeholder?: string;
  ariaLabel?: string;
  className?: string;
}

export function AppleSearchField({
  value,
  onChange,
  placeholder = "搜索",
  ariaLabel = "搜索",
  className = "",
}: AppleSearchFieldProps) {
  const inputRef = useRef<HTMLInputElement | null>(null);

  return (
    <div className={`fl-search ${className}`.trim()}>
      <SearchIcon
        size={14}
        className="pointer-events-none ml-3 shrink-0"
        style={{ color: "var(--on-surface-muted)" }}
      />
      <input
        ref={inputRef}
        type="text"
        aria-label={ariaLabel}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        className="fl-search-input px-2"
      />
      {value.length > 0 && (
        <button
          type="button"
          aria-label="清空搜索"
          onClick={() => {
            onChange("");
            inputRef.current?.focus();
          }}
          className="fl-search-clear mr-2.5"
        >
          <CloseIcon size={10.5} strokeWidth={2.2} />
        </button>
      )}
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* AppleTokenField — FlClash Filled Token Input                                */
/* -------------------------------------------------------------------------- */

// eslint-disable-next-line no-control-regex
const TOKEN_CONTROL_CHAR_RE = /[\x00-\x1f\x7f]/g;

export function parseKeywordTokens(raw: string): string[] {
  return raw
    .replace(TOKEN_CONTROL_CHAR_RE, " ")
    .split(/[\s,，]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export function mergeKeywordTokens(
  existing: ReadonlyArray<string>,
  raw: string,
): string[] {
  const parts = parseKeywordTokens(raw);
  if (parts.length === 0) return [...existing];
  const seenLower = new Set(existing.map((t) => t.toLowerCase()));
  const next = [...existing];
  for (const part of parts) {
    const lower = part.toLowerCase();
    if (!seenLower.has(lower)) {
      seenLower.add(lower);
      next.push(part);
    }
  }
  return next;
}

export interface AppleTokenFieldProps {
  tokens: string[];
  onChange: (next: string[]) => void;
  draft?: string;
  onDraftChange?: (nextDraft: string) => void;
  placeholder?: string;
  ariaLabel?: string;
}

export function AppleTokenField({
  tokens,
  onChange,
  draft: controlledDraft,
  onDraftChange,
  placeholder = "输入关键词后按 Enter",
  ariaLabel,
}: AppleTokenFieldProps) {
  const [uncontrolledDraft, setUncontrolledDraft] = useState("");
  const inputRef = useRef<HTMLInputElement | null>(null);

  const draft = controlledDraft !== undefined ? controlledDraft : uncontrolledDraft;
  const setDraftValue = (next: string) => {
    if (controlledDraft === undefined) {
      setUncontrolledDraft(next);
    }
    onDraftChange?.(next);
  };

  const commitText = (raw: string) => {
    const merged = mergeKeywordTokens(tokens, raw);
    if (merged.length !== tokens.length) {
      onChange(merged);
    }
    setDraftValue("");
  };

  const handleKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Enter" || e.key === "," || e.key === "，") {
      e.preventDefault();
      commitText(draft);
    } else if (e.key === "Backspace" && draft === "" && tokens.length > 0) {
      e.preventDefault();
      onChange(tokens.slice(0, -1));
    }
  };

  return (
    <div
      className="fl-token-well"
      onClick={() => inputRef.current?.focus()}
    >
      {tokens.map((token) => (
        <span key={token} className="fl-token-chip">
          <span>{token}</span>
          <button
            type="button"
            aria-label={`移除 ${token}`}
            onClick={(e) => {
              e.stopPropagation();
              onChange(tokens.filter((t) => t !== token));
            }}
            className="fl-token-remove"
          >
            <CloseIcon size={11} strokeWidth={2} />
          </button>
        </span>
      ))}
      <input
        ref={inputRef}
        type="text"
        aria-label={ariaLabel}
        value={draft}
        onChange={(e) => {
          const val = e.target.value;
          const composing =
            "isComposing" in e.nativeEvent && Boolean(e.nativeEvent.isComposing);
          if (!composing && /[,，\r\n]/.test(val)) {
            commitText(val);
            return;
          }
          setDraftValue(val);
        }}
        onKeyDown={handleKeyDown}
        onBlur={() => {
          if (draft.trim()) {
            commitText(draft);
          } else if (draft.length > 0) {
            setDraftValue("");
          }
        }}
        placeholder={tokens.length === 0 ? placeholder : "继续添加..."}
        className="fl-token-input"
      />
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* FlAlertDialog — 1:1 Port of prism_ui/lib/dialog.dart                        */
/* -------------------------------------------------------------------------- */

export interface FlAlertDialogProps {
  open: boolean;
  title: string;
  message: string;
  cancelLabel?: string;
  confirmLabel?: string;
  destructive?: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}

export function FlAlertDialog({
  open,
  title,
  message,
  cancelLabel = "取消",
  confirmLabel = "确认",
  destructive = false,
  onCancel,
  onConfirm,
}: FlAlertDialogProps) {
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onCancel]);

  if (!open) return null;

  return (
    <div
      className="fl-scrim fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        className="fl-alert-dialog"
      >
        <div className="px-[30px] pt-[21px] pb-[20px]">
          <div
            className="text-[17px] leading-[22px] font-semibold tracking-[-0.01em]"
            style={{ color: "var(--on-surface)" }}
          >
            {title}
          </div>
          <p
            className="mt-1.5 text-[14.5px] leading-[20px] tabular-nums"
            style={{ color: "var(--on-surface-variant)" }}
          >
            {message}
          </p>
        </div>

        <div className="flex items-center gap-2 px-4 pb-4">
          <button
            type="button"
            onClick={onCancel}
            className="fl-alert-action fl-alert-action-plain"
          >
            {cancelLabel}
          </button>
          <button
            type="button"
            onClick={onConfirm}
            className={`fl-alert-action ${
              destructive
                ? "fl-alert-action-destructive"
                : "fl-alert-action-default"
            }`}
          >
            {confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* FlBannerToast — 1:1 Port of LiquidGlassStyle.banner                         */
/* -------------------------------------------------------------------------- */

export interface FlBannerToastProps {
  toast: { id: number; text: string; kind: "info" | "success" | "error" } | null;
  onDismiss: () => void;
}

export function FlBannerToast({ toast, onDismiss }: FlBannerToastProps) {
  if (!toast) return null;

  const iconColor =
    toast.kind === "error"
      ? "var(--error-dot)"
      : toast.kind === "success"
        ? "var(--ok-dot)"
        : "var(--primary)";

  return (
    <div className="pointer-events-none fixed top-12 left-1/2 z-[90] -translate-x-1/2">
      <div
        role="status"
        className="fl-banner-toast pointer-events-auto flex max-w-[440px] items-center gap-2.5 py-2.5 pr-3 pl-4 text-[13px] font-medium"
      >
        <span className="shrink-0" style={{ color: iconColor }}>
          {toast.kind === "error" ? (
            <AlertCircleIcon size={15} />
          ) : toast.kind === "success" ? (
            <CheckIcon size={15} strokeWidth={2.2} />
          ) : (
            <InfoIcon size={15} />
          )}
        </span>
        <span className="truncate leading-snug">{toast.text}</span>
        <button
          type="button"
          onClick={onDismiss}
          aria-label="关闭提示"
          className="ml-0.5 inline-flex h-6 w-6 shrink-0 items-center justify-center cursor-pointer transition-opacity duration-150 hover:opacity-100"
          style={{
            color: "var(--on-surface-muted)",
            opacity: 0.8,
            borderRadius: "var(--radius-pill)",
          }}
        >
          <CloseIcon size={12.5} />
        </button>
      </div>
    </div>
  );
}

/* Compatibility aliases */
export const IosSwitch = FlSwitch;
export type IosSwitchProps = FlSwitchProps;
export const IosSegmentedControl = FlSegmentedControl;
export type IosSegmentedControlProps<T extends string> = FlSegmentedControlProps<T>;
export const AppleSelect = FlSelect;
export type AppleSelectProps<T extends string> = FlSelectProps<T>;
export const AppleAlertSheet = FlAlertDialog;
export type AppleAlertSheetProps = FlAlertDialogProps;
export const AppleHudToast = FlBannerToast;
export type AppleHudToastProps = FlBannerToastProps;
