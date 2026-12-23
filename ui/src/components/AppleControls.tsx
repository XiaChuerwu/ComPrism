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
/* IosSwitch                                                                   */
/* -------------------------------------------------------------------------- */

export interface IosSwitchProps {
  checked: boolean;
  disabled?: boolean;
  ariaLabel: string;
  onChange: (next: boolean) => void;
}

export function IosSwitch({
  checked,
  disabled = false,
  ariaLabel,
  onChange,
}: IosSwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      data-checked={checked ? "true" : "false"}
      onClick={() => onChange(!checked)}
      className="ios-switch"
    >
      <span className="ios-switch-knob" />
    </button>
  );
}

/* -------------------------------------------------------------------------- */
/* IosSegmentedControl                                                         */
/* -------------------------------------------------------------------------- */

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
}

export interface IosSegmentedControlProps<T extends string> {
  options: ReadonlyArray<SegmentedOption<T>>;
  value: T;
  onChange: (next: T) => void;
  ariaLabel?: string;
  className?: string;
}

export function IosSegmentedControl<T extends string>({
  options,
  value,
  onChange,
  ariaLabel,
  className = "",
}: IosSegmentedControlProps<T>) {
  return (
    <div
      role="tablist"
      aria-label={ariaLabel}
      className={`ios-segmented ${className}`.trim()}
    >
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            role="tab"
            aria-selected={active}
            data-active={active ? "true" : "false"}
            onClick={() => onChange(opt.value)}
            className="ios-segmented-item"
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* AppleSelect — Custom macOS Liquid Glass Popover Select                      */
/* -------------------------------------------------------------------------- */

export interface AppleSelectOption<T extends string> {
  value: T;
  label: string;
  caption?: string;
  disabled?: boolean;
}

export interface AppleSelectProps<T extends string> {
  options: ReadonlyArray<AppleSelectOption<T>>;
  value: T | "";
  onChange: (next: T) => void;
  placeholder?: string;
  disabled?: boolean;
  ariaLabel?: string;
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

export function AppleSelect<T extends string>({
  options,
  value,
  onChange,
  placeholder = "请选择",
  disabled = false,
  ariaLabel,
  className = "",
  tabular = false,
}: AppleSelectProps<T>) {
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
    const preferredMaxH = 240;
    const spaceBelow = Math.max(
      0,
      window.innerHeight - rect.bottom - viewportMargin - gap,
    );
    const spaceAbove = Math.max(0, rect.top - viewportMargin - gap);
    const estimatedHeight = Math.min(preferredMaxH, options.length * 32 + 12);

    const openUpward = spaceBelow < estimatedHeight && spaceAbove > spaceBelow;
    const availableSpace = Math.max(0, openUpward ? spaceAbove : spaceBelow);
    const maxHeight = Math.max(
      40,
      Math.min(preferredMaxH, Math.floor(availableSpace)),
    );

    const minWidth = Math.max(rect.width, 136);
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
        disabled={disabled || options.length === 0}
        onClick={handleToggle}
        className={`apple-select-trigger ${tabular ? "tabular-nums" : ""} ${className}`.trim()}
      >
        <span className="flex min-w-0 items-center gap-1.5 truncate">
          {selectedOption ? (
            <>
              <span className="truncate font-medium">{selectedOption.label}</span>
              {selectedOption.caption && (
                <span
                  className="shrink-0 text-[11.5px] tabular-nums"
                  style={{ color: "var(--text-tertiary)" }}
                >
                  {selectedOption.caption}
                </span>
              )}
            </>
          ) : (
            <span className="truncate" style={{ color: "var(--text-tertiary)" }}>
              {placeholder}
            </span>
          )}
        </span>
        <ChevronDownIcon
          size={13}
          className={`shrink-0 transition-transform duration-150 ${open ? "rotate-180" : ""}`}
          style={{ color: "var(--text-secondary)" }}
        />
      </button>

      {open &&
        menuPos &&
        createPortal(
          <div
            ref={menuRef}
            role="listbox"
            aria-label={ariaLabel}
            className="liquid-popover apple-scroll fixed z-[80] overflow-y-auto rounded-[10px] p-1"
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
                  className={`apple-select-option ${tabular ? "tabular-nums" : ""}`}
                >
                  <span
                    className="inline-flex w-3.5 shrink-0 items-center justify-center"
                    style={{ color: "var(--accent)" }}
                  >
                    {selected ? <CheckIcon size={13} strokeWidth={2.2} /> : null}
                  </span>
                  <span className="min-w-0 flex-1 truncate font-medium">
                    {opt.label}
                  </span>
                  {opt.caption && (
                    <span
                      className="shrink-0 text-[11.5px] tabular-nums"
                      style={{
                        color: highlighted
                          ? "var(--accent)"
                          : "var(--text-tertiary)",
                      }}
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
/* AppleStepper — Custom macOS/iOS Translucent Numeric Stepper                 */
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
    <div className={`apple-stepper ${className}`.trim()}>
      <div className="flex min-w-0 flex-1 items-center gap-1 px-2.5">
        {prefix && (
          <span
            className="shrink-0 text-[12px] tabular-nums"
            style={{ color: "var(--text-tertiary)" }}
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
          className={`apple-stepper-input ${inputWidthClass} ${prefix ? "text-left" : "text-right"}`}
        />
        {unit && (
          <span
            className="shrink-0 text-[12px]"
            style={{ color: "var(--text-tertiary)" }}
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
        className="apple-stepper-btn"
      >
        <MinusIcon size={12} />
      </button>
      <button
        type="button"
        tabIndex={-1}
        disabled={disabled || value >= max}
        aria-label={ariaLabel ? `增加${ariaLabel}` : "增加"}
        onClick={() => handleStep(step)}
        className="apple-stepper-btn"
      >
        <PlusIcon size={12} />
      </button>
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* AppleSearchField — macOS/iOS Translucent Search Bar                         */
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
    <div className={`apple-search ${className}`.trim()}>
      <SearchIcon
        size={13.5}
        className="pointer-events-none ml-2.5 shrink-0"
        style={{ color: "var(--text-tertiary)" }}
      />
      <input
        ref={inputRef}
        type="text"
        aria-label={ariaLabel}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        className="apple-search-input px-2"
      />
      {value.length > 0 && (
        <button
          type="button"
          aria-label="清空搜索"
          onClick={() => {
            onChange("");
            inputRef.current?.focus();
          }}
          className="apple-search-clear mr-2"
        >
          <CloseIcon size={10} strokeWidth={2.2} />
        </button>
      )}
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* AppleTokenField — macOS NSTokenField                                        */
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
      className="apple-token-well"
      onClick={() => inputRef.current?.focus()}
    >
      {tokens.map((token) => (
        <span key={token} className="apple-token-chip">
          <span>{token}</span>
          <button
            type="button"
            aria-label={`移除 ${token}`}
            onClick={(e) => {
              e.stopPropagation();
              onChange(tokens.filter((t) => t !== token));
            }}
            className="apple-token-remove"
          >
            <CloseIcon size={10.5} strokeWidth={2} />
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
        className="apple-token-input"
      />
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* AppleAlertSheet — Compact macOS/iOS Frosted Alert Sheet                     */
/* -------------------------------------------------------------------------- */

export interface AppleAlertSheetProps {
  open: boolean;
  title: string;
  message: string;
  cancelLabel?: string;
  confirmLabel?: string;
  destructive?: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}

export function AppleAlertSheet({
  open,
  title,
  message,
  cancelLabel = "取消",
  confirmLabel = "确认",
  destructive = false,
  onCancel,
  onConfirm,
}: AppleAlertSheetProps) {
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
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ background: "var(--modal-scrim)" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        className="liquid-popover w-[320px] overflow-hidden rounded-[16px]"
      >
        <div className="px-5 pt-5 pb-4 text-center">
          <div
            className="text-[15px] font-semibold tracking-[-0.01em]"
            style={{ color: "var(--text-primary)" }}
          >
            {title}
          </div>
          <p
            className="mt-1.5 text-[12.5px] leading-relaxed tabular-nums"
            style={{ color: "var(--text-secondary)" }}
          >
            {message}
          </p>
        </div>

        <div
          className="flex items-stretch"
          style={{ borderTop: "1px solid var(--hairline)" }}
        >
          <button
            type="button"
            onClick={onCancel}
            className="apple-alert-btn font-normal"
            style={{
              color: "var(--text-primary)",
              borderRight: "1px solid var(--hairline)",
            }}
          >
            {cancelLabel}
          </button>
          <button
            type="button"
            onClick={onConfirm}
            className="apple-alert-btn font-semibold"
            style={{
              color: destructive ? "var(--status-red-text)" : "var(--accent)",
            }}
          >
            {confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* AppleHudToast — Top-Center Floating Frosted Glass HUD Capsule               */
/* -------------------------------------------------------------------------- */

export interface AppleHudToastProps {
  toast: { id: number; text: string; kind: "info" | "success" | "error" } | null;
  onDismiss: () => void;
}

export function AppleHudToast({ toast, onDismiss }: AppleHudToastProps) {
  if (!toast) return null;

  const iconColor =
    toast.kind === "error"
      ? "var(--status-red)"
      : toast.kind === "success"
        ? "var(--status-green)"
        : "var(--accent)";

  return (
    <div className="pointer-events-none fixed top-11 left-1/2 z-50 -translate-x-1/2">
      <div
        role="status"
        className="liquid-popover pointer-events-auto flex max-w-[420px] items-center gap-2 rounded-[18px] px-3.5 py-2 text-[12.5px] font-medium"
        style={{ color: "var(--text-primary)" }}
      >
        <span className="shrink-0" style={{ color: iconColor }}>
          {toast.kind === "error" ? (
            <AlertCircleIcon size={14} />
          ) : toast.kind === "success" ? (
            <CheckIcon size={14} strokeWidth={2.2} />
          ) : (
            <InfoIcon size={14} />
          )}
        </span>
        <span className="truncate leading-snug">{toast.text}</span>
        <button
          type="button"
          onClick={onDismiss}
          aria-label="关闭提示"
          className="ml-0.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-[6px] cursor-pointer transition-opacity duration-150 hover:opacity-100"
          style={{ color: "var(--text-tertiary)", opacity: 0.75 }}
        >
          <CloseIcon size={12} />
        </button>
      </div>
    </div>
  );
}
