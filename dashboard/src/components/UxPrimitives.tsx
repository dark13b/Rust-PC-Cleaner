import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { createPortal } from 'react-dom';

/* ==================== #25 INSTANT TOOLTIPS (WARMUP -> 0ms SWITCH) ==================== */

interface TooltipContextValue {
  activeId: string | null;
  warmUntilRef: React.MutableRefObject<number>;
  openImmediate: (id: string) => void;
  closeTip: (id: string) => void;
}

const TooltipContext = createContext<TooltipContextValue | null>(null);

const TOOLTIP_WARMUP_MS = 400;
const TOOLTIP_COOLDOWN_MS = 300;

export function TooltipProvider({ children }: { children: React.ReactNode }) {
  const [activeId, setActiveId] = useState<string | null>(null);
  const warmUntilRef = useRef<number>(0);

  const openImmediate = useCallback((id: string) => {
    warmUntilRef.current = Date.now() + TOOLTIP_COOLDOWN_MS;
    setActiveId(id);
  }, []);

  const closeTip = useCallback((id: string) => {
    setActiveId((cur) => {
      if (cur === id) {
        warmUntilRef.current = Date.now() + TOOLTIP_COOLDOWN_MS;
        return null;
      }
      return cur;
    });
  }, []);

  useEffect(() => {
    if (!activeId) return;
    const onResizeOrScroll = () => setActiveId(null);
    window.addEventListener('resize', onResizeOrScroll, { passive: true });
    window.addEventListener('scroll', onResizeOrScroll, { passive: true, capture: true });
    return () => {
      window.removeEventListener('resize', onResizeOrScroll);
      window.removeEventListener('scroll', onResizeOrScroll, true);
    };
  }, [activeId]);

  return (
    <TooltipContext.Provider value={{ activeId, warmUntilRef, openImmediate, closeTip }}>
      {children}
    </TooltipContext.Provider>
  );
}

export function Tooltip({
  content,
  placement = 'bottom',
  disabled = false,
  children,
}: {
  content?: string | null;
  placement?: 'top' | 'bottom';
  disabled?: boolean;
  children: React.ReactElement;
}) {
  const ctx = useContext(TooltipContext);
  const tipId = useId();
  const timerRef = useRef<number | null>(null);
  const triggerRef = useRef<HTMLElement | null>(null);
  const tipRef = useRef<HTMLDivElement | null>(null);
  const [localOpen, setLocalOpen] = useState(false);
  const [coords, setCoords] = useState<{ top: number; left: number; ready: boolean }>({
    top: 0,
    left: 0,
    ready: false,
  });

  const isOpen = Boolean(content) && !disabled && (ctx ? ctx.activeId === tipId : localOpen);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const show = useCallback(
    (instant = false) => {
      if (!content || disabled) return;
      clearTimer();
      const warm = ctx ? ctx.activeId !== null || Date.now() < ctx.warmUntilRef.current : false;
      const delay = instant || warm ? 0 : TOOLTIP_WARMUP_MS;
      if (delay === 0) {
        if (ctx) ctx.openImmediate(tipId);
        else setLocalOpen(true);
      } else {
        timerRef.current = window.setTimeout(() => {
          timerRef.current = null;
          if (ctx) ctx.openImmediate(tipId);
          else setLocalOpen(true);
        }, delay);
      }
    },
    [content, disabled, clearTimer, ctx, tipId]
  );

  const hide = useCallback(() => {
    clearTimer();
    if (ctx) ctx.closeTip(tipId);
    else setLocalOpen(false);
  }, [clearTimer, ctx, tipId]);

  useEffect(() => () => clearTimer(), [clearTimer]);

  useEffect(() => {
    if (!isOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        hide();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [isOpen, hide]);

  useLayoutEffect(() => {
    if (!isOpen || !triggerRef.current) {
      setCoords((prev) => (prev.ready ? { top: 0, left: 0, ready: false } : prev));
      return;
    }
    // Single batched read before write (no layout thrashing).
    const rect = triggerRef.current.getBoundingClientRect();
    const tipWidth = tipRef.current?.offsetWidth || 120;
    const tipHeight = tipRef.current?.offsetHeight || 28;
    const vw = typeof window !== 'undefined' ? window.innerWidth : 1024;
    const vh = typeof window !== 'undefined' ? window.innerHeight : 768;
    const center = rect.left + rect.width / 2;
    const left = Math.max(8, Math.min(vw - tipWidth - 8, center - tipWidth / 2));
    const preferTop = placement === 'top';
    let top = preferTop ? rect.top - tipHeight - 6 : rect.bottom + 6;
    if (preferTop && top < 8) top = rect.bottom + 6;
    if (!preferTop && top + tipHeight > vh - 8) top = Math.max(8, rect.top - tipHeight - 6);
    setCoords({ top, left, ready: true });
  }, [isOpen, placement, content]);

  if (!content || disabled) return children;

  const childProps = children.props as Record<string, any>;
  const existingDescribedBy = childProps['aria-describedby'];
  const describedBy = isOpen
    ? [existingDescribedBy, tipId].filter(Boolean).join(' ')
    : existingDescribedBy;

  const cloned = React.cloneElement(children, {
    ref: (node: HTMLElement | null) => {
      triggerRef.current = node;
      const origRef = (children as any).ref;
      if (typeof origRef === 'function') origRef(node);
      else if (origRef && typeof origRef === 'object') origRef.current = node;
    },
    'aria-describedby': describedBy,
    onPointerEnter: (e: React.PointerEvent) => {
      childProps.onPointerEnter?.(e);
      if (e.pointerType !== 'touch') show(false);
    },
    onPointerLeave: (e: React.PointerEvent) => {
      childProps.onPointerLeave?.(e);
      hide();
    },
    onFocus: (e: React.FocusEvent) => {
      childProps.onFocus?.(e);
      show(true);
    },
    onBlur: (e: React.FocusEvent) => {
      childProps.onBlur?.(e);
      hide();
    },
    onClick: (e: React.MouseEvent) => {
      hide();
      childProps.onClick?.(e);
    },
  });

  const tipNode = isOpen ? (
    <div
      ref={tipRef}
      id={tipId}
      role="tooltip"
      data-placement={placement}
      style={{ top: coords.top, left: coords.left }}
      className={`atlas-tooltip ${coords.ready ? 'is-ready' : ''}`}
    >
      {content}
    </div>
  ) : null;

  return (
    <>
      {cloned}
      {tipNode && typeof document !== 'undefined' ? createPortal(tipNode, document.body) : tipNode}
    </>
  );
}

/* ==================== #2 HOLD TO CONFIRM BUTTON (2s HOLD, 200ms DRAIN) ==================== */

export interface HoldToConfirmButtonProps {
  onConfirm: () => void;
  holdMs?: number;
  disabled?: boolean;
  className?: string;
  fillClassName?: string;
  children: React.ReactNode;
  holdHint?: string;
  ariaLabel?: string;
  title?: string;
  'aria-describedby'?: string;
  onPointerEnter?: React.PointerEventHandler<HTMLButtonElement>;
  onPointerLeave?: React.PointerEventHandler<HTMLButtonElement>;
  onFocus?: React.FocusEventHandler<HTMLButtonElement>;
  onBlur?: React.FocusEventHandler<HTMLButtonElement>;
  onClick?: React.MouseEventHandler<HTMLButtonElement>;
}

export const HoldToConfirmButton = React.forwardRef<HTMLButtonElement, HoldToConfirmButtonProps>(
  function HoldToConfirmButton(
    {
      onConfirm,
      holdMs = 2000,
      disabled = false,
      className = '',
      fillClassName = 'bg-rose-800/35',
      children,
      holdHint,
      ariaLabel,
      title,
      'aria-describedby': ariaDescribedBy,
      onPointerEnter,
      onPointerLeave,
      onFocus,
      onBlur,
      onClick,
    },
    ref
  ) {
    const [progress, setProgress] = useState(0);
    const [holding, setHolding] = useState(false);
    const rafRef = useRef<number | null>(null);
    const startRef = useRef<number>(0);
    const firedRef = useRef<boolean>(false);
    const activeKeyRef = useRef<boolean>(false);
    const onConfirmRef = useRef(onConfirm);
    onConfirmRef.current = onConfirm;
    const hintId = useId();

    const stopRaf = useCallback(() => {
      if (rafRef.current !== null) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    }, []);

    const cancelHold = useCallback(() => {
      stopRaf();
      activeKeyRef.current = false;
      setHolding(false);
      setProgress(0);
    }, [stopRaf]);

    const beginHold = useCallback(() => {
      if (disabled || rafRef.current !== null) return;
      firedRef.current = false;
      startRef.current = performance.now();
      setHolding(true);

      const tick = (now: number) => {
        const elapsed = now - startRef.current;
        const pct = Math.min(1, elapsed / holdMs);
        setProgress(pct);
        if (pct >= 1) {
          rafRef.current = null;
          if (!firedRef.current) {
            firedRef.current = true;
            activeKeyRef.current = false;
            setHolding(false);
            setProgress(0);
            onConfirmRef.current();
          }
          return;
        }
        rafRef.current = requestAnimationFrame(tick);
      };
      rafRef.current = requestAnimationFrame(tick);
    }, [disabled, holdMs]);

    useEffect(() => {
      if (disabled) cancelHold();
    }, [disabled, cancelHold]);

    useEffect(() => () => stopRaf(), [stopRaf]);

    const mergedDescribedBy = [ariaDescribedBy, holdHint ? hintId : undefined].filter(Boolean).join(' ') || undefined;

    return (
      <>
        <button
          ref={ref}
          type="button"
          disabled={disabled}
          aria-label={ariaLabel}
          aria-describedby={mergedDescribedBy}
          title={title}
          data-holding={holding ? 'true' : undefined}
          onPointerEnter={onPointerEnter}
          onPointerDown={(e) => {
            if (e.button !== 0 && e.pointerType === 'mouse') return;
            beginHold();
          }}
          onPointerUp={cancelHold}
          onPointerLeave={(e) => {
            cancelHold();
            onPointerLeave?.(e);
          }}
          onPointerCancel={cancelHold}
          onFocus={onFocus}
          onBlur={(e) => {
            cancelHold();
            onBlur?.(e);
          }}
          onClick={onClick}
          onContextMenu={(e) => e.preventDefault()}
          onKeyDown={(e) => {
            if (e.repeat) return;
            if (e.key === ' ' || e.key === 'Enter') {
              e.preventDefault();
              activeKeyRef.current = true;
              beginHold();
            } else if (e.key === 'Escape' && holding) {
              e.preventDefault();
              cancelHold();
            }
          }}
          onKeyUp={(e) => {
            if (activeKeyRef.current && (e.key === ' ' || e.key === 'Enter')) {
              e.preventDefault();
              cancelHold();
            }
          }}
          className={`atlas-hold-btn relative overflow-hidden touch-none select-none ${className}`}
        >
          <span
            aria-hidden="true"
            className={`atlas-hold-fill pointer-events-none absolute inset-0 ${holding ? 'is-holding' : 'is-draining'} ${fillClassName}`}
            style={{ transform: `scaleX(${progress})` }}
          />
          <span className="relative z-10 inline-flex items-center justify-center gap-1.5">
            {children}
            {holding && progress > 0.05 && (
              <span className="font-mono text-[10px] opacity-90 tabular-nums" dir="ltr">
                {Math.round(progress * 100)}%
              </span>
            )}
          </span>
        </button>
        {holdHint && (
          <span id={hintId} className="sr-only">
            {holdHint}
          </span>
        )}
      </>
    );
  }
);

/* ==================== #8 BLURRED ICON SWAP ==================== */

export function IconSwap({
  activeKey,
  className = '',
  children,
}: {
  activeKey: string | number | boolean;
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <span className={`atlas-icon-swap inline-flex items-center justify-center shrink-0 ${className}`}>
      <span key={String(activeKey)} className="atlas-icon-swap-item inline-flex items-center justify-center">
        {children}
      </span>
    </span>
  );
}

/* ==================== #12 ROLLING NUMBERS (ODOMETER, CLEAN TEXT CONTENT) ==================== */

export function useRollDirection(numericValue: number) {
  const prevNumRef = useRef<number>(numericValue);
  const [dir, setDir] = useState<'up' | 'down' | null>(null);
  const [rev, setRev] = useState(0);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    const prev = prevNumRef.current;
    if (numericValue !== prev) {
      setDir(numericValue > prev ? 'up' : 'down');
      setRev((r) => r + 1);
      prevNumRef.current = numericValue;
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        setDir(null);
      }, 220);
    }
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [numericValue]);

  return { dir, rev };
}

export function RollingNumber({
  value,
  numericValue,
  className = '',
}: {
  /** Pre-formatted display string (e.g. "3.00 GB", "12"). */
  value: string;
  /** Numeric value used solely to pick roll direction (UP when rising, DOWN when dropping). */
  numericValue: number;
  className?: string;
}) {
  const { dir, rev } = useRollDirection(numericValue);

  return (
    <span
      dir="ltr"
      data-roll-dir={dir ?? undefined}
      className={`atlas-rolling tabular-nums ${dir ? 'is-rolling-' + dir : ''} ${className}`}
    >
      <span key={rev} className={dir ? `atlas-rolling-value roll-${dir}` : undefined}>
        {value}
      </span>
    </span>
  );
}

/* ==================== #18 CHECKMARK DRAW (SVG STROKE-DASHOFFSET) ==================== */

export function CheckmarkDraw({
  size = 18,
  className = 'text-emerald-600',
}: {
  size?: number;
  className?: string;
}) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2.2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={`atlas-check-draw shrink-0 ${className}`}
    >
      <circle className="atlas-check-circle" cx="12" cy="12" r="9.5" />
      <path className="atlas-check-mark" d="M8.2 12.3l2.6 2.7 5.2-5.4" />
    </svg>
  );
}

/* ==================== #24 ERROR SHAKE HOOK ==================== */

export function useErrorShake() {
  const [shaking, setShaking] = useState(false);
  const timerRef = useRef<number | null>(null);
  const rafRef = useRef<number | null>(null);

  const triggerShake = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    if (rafRef.current !== null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    setShaking(false);
    // Re-trigger CSS keyframe on next frame so consecutive invalid submits shake reliably.
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = null;
      setShaking(true);
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        setShaking(false);
      }, 300);
    });
  }, []);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    };
  }, []);

  return {
    shaking,
    triggerShake,
    shakeClass: shaking ? 'atlas-error-shake' : '',
  };
}

/* ==================== #6 PULSE TO CONFIRM HOOK ==================== */

export function usePulseOnChange(value: string | number | boolean, skipInitial = true) {
  const [pulsing, setPulsing] = useState(false);
  const prevRef = useRef(value);
  const didMountRef = useRef(false);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    if (!didMountRef.current) {
      didMountRef.current = true;
      prevRef.current = value;
      if (skipInitial) return;
    }
    if (prevRef.current === value) return;
    prevRef.current = value;
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    setPulsing(false);
    const raf = requestAnimationFrame(() => {
      setPulsing(true);
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        setPulsing(false);
      }, 380);
    });
    return () => {
      cancelAnimationFrame(raf);
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [value, skipInitial]);

  return pulsing ? 'atlas-pulse-ring' : '';
}

/* ==================== #20 DELETE COLLAPSE (NON-VIRTUALIZED ROWS ONLY) ==================== */

export function DeleteCollapse({
  collapsing,
  onExited,
  className = '',
  children,
}: {
  collapsing: boolean;
  onExited?: () => void;
  className?: string;
  children: React.ReactNode;
}) {
  const onExitedRef = useRef(onExited);
  onExitedRef.current = onExited;

  useEffect(() => {
    if (!collapsing) return;
    const reduced =
      document.documentElement.classList.contains('reduce-motion') ||
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (reduced) {
      onExitedRef.current?.();
      return;
    }
    const timer = window.setTimeout(() => onExitedRef.current?.(), 340);
    return () => window.clearTimeout(timer);
  }, [collapsing]);

  return (
    <div
      data-collapsing={collapsing ? 'true' : undefined}
      className={`atlas-delete-collapse ${collapsing ? 'is-collapsing' : ''} ${className}`}
    >
      <div className="atlas-delete-collapse-inner">{children}</div>
    </div>
  );
}

/* ==================== #13 SCRAMBLE HEX (TECHNICAL LTR HASHES ONLY) ==================== */

const HEX_CHARS = '0123456789abcdef';

export function ScrambleHash({
  hash,
  length = 12,
  className = '',
}: {
  hash: string;
  length?: number;
  className?: string;
}) {
  const target = String(hash || '').slice(0, length);
  const [display, setDisplay] = useState(target);
  const rafRef = useRef<number | null>(null);

  useEffect(() => {
    if (!target || !/^[0-9a-fA-F]+$/.test(target)) {
      setDisplay(target);
      return;
    }
    const reduced =
      document.documentElement.classList.contains('reduce-motion') ||
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (reduced) {
      setDisplay(target);
      return;
    }

    const start = performance.now();
    const dur = 200;
    const step = (now: number) => {
      const p = Math.min(1, (now - start) / dur);
      if (p >= 1) {
        rafRef.current = null;
        setDisplay(target);
        return;
      }
      const locked = Math.floor(p * target.length);
      let out = target.slice(0, locked);
      for (let i = locked; i < target.length; i++) {
        out += HEX_CHARS[(i * 7 + Math.floor(now / 28)) % 16];
      }
      setDisplay(out);
      rafRef.current = requestAnimationFrame(step);
    };
    rafRef.current = requestAnimationFrame(step);
    return () => {
      if (rafRef.current !== null) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    };
  }, [target]);

  return (
    <code
      dir="ltr"
      aria-label={target}
      className={`font-mono tabular-nums ${className}`}
    >
      {display}
    </code>
  );
}

/* ==================== #15 STACKED CHIPS FAN-OUT ==================== */

export function StackedChips({
  chips,
  maxVisible = 4,
  interactive = true,
  className = '',
}: {
  chips: { id: string; label: string; title?: string; tone?: 'neutral' | 'amber' | 'blue' }[];
  maxVisible?: number;
  interactive?: boolean;
  className?: string;
}) {
  const [expanded, setExpanded] = useState(false);
  if (chips.length === 0) return null;
  const shown = chips.slice(0, maxVisible);
  const extra = Math.max(0, chips.length - shown.length);

  const toneCls = (tone?: 'neutral' | 'amber' | 'blue') => {
    if (tone === 'amber') return 'bg-amber-50 text-amber-900 border-amber-200';
    if (tone === 'blue') return 'bg-blue-50 text-blue-800 border-blue-200';
    return 'bg-slate-100 text-slate-700 border-slate-200';
  };

  const inner = (
    <>
      {shown.map((chip, idx) => (
        <span
          key={chip.id}
          title={chip.title ?? chip.label}
          className={`atlas-chip-item inline-flex items-center rounded-full border px-2 py-0.5 text-[11px] font-mono font-medium shrink-0 ${
            idx > 0 ? 'atlas-chip-overlap' : ''
          } ${toneCls(chip.tone)}`}
          dir="ltr"
        >
          {chip.label}
        </span>
      ))}
      {extra > 0 && (
        <span
          className="atlas-chip-item atlas-chip-overlap inline-flex items-center rounded-full border border-slate-200 bg-white px-1.5 py-0.5 text-[10px] font-mono font-medium text-slate-600 shrink-0"
          dir="ltr"
        >
          +{extra}
        </span>
      )}
    </>
  );

  if (!interactive || chips.length <= 1) {
    return (
      <span className={`atlas-chip-stack inline-flex items-center max-w-full ${className}`}>
        {inner}
      </span>
    );
  }

  return (
    <button
      type="button"
      aria-expanded={expanded}
      data-expanded={expanded ? 'true' : undefined}
      onClick={(e) => {
        e.stopPropagation();
        setExpanded((v) => !v);
      }}
      className={`atlas-chip-stack inline-flex items-center max-w-full cursor-pointer rounded-full focus-visible:outline-2 focus-visible:outline-offset-2 ${className}`}
    >
      {inner}
    </button>
  );
}
