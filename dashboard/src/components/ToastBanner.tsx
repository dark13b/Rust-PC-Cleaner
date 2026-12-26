import React, { useEffect, useState } from 'react';
import { Transition } from './Transition';
import { AlertCircle, AlertTriangle, CheckCircle2, Info, X } from 'lucide-react';
import type { ToastVariant } from '../types';
import { useI18n } from '../i18n';

export interface ToastAction {
  label: string;
  onClick: () => void;
}

export interface ToastItem {
  id: string;
  message: string;
  variant: ToastVariant;
  action?: ToastAction;
}

/**
 * Single-toast API kept 100% backwards-compatible for existing callers & unit tests.
 */
export function ToastBanner({
  message,
  variant = 'success',
  action,
  onDismiss,
}: {
  message: string | null;
  variant?: ToastVariant;
  action?: ToastAction;
  onDismiss?: () => void;
}) {
  const { t } = useI18n();
  const Icon =
    variant === 'error'
      ? AlertCircle
      : variant === 'warning'
      ? AlertTriangle
      : variant === 'success'
      ? CheckCircle2
      : Info;

  return (
    <Transition show={!!message} duration="--toast-close">
      {(state) => (
        <div
          key={message}
          role={variant === 'error' ? 'alert' : 'status'}
          aria-live={variant === 'error' ? 'assertive' : 'polite'}
          data-toast-variant={variant}
          className={'t-toast atlas-toast notice ' + state + ' ' + variant}
        >
          <Icon aria-hidden="true" />
          <span>{message}</span>
          {action && (
            <button
              type="button"
              onClick={action.onClick}
              className="rounded-lg border border-current/35 px-2.5 py-1 min-h-8 text-xs font-semibold hover:bg-black/10 transition-colors cursor-pointer"
            >
              {action.label}
            </button>
          )}
          {onDismiss && (
            <button
              type="button"
              className="grid place-items-center size-9 rounded-lg hover:bg-black/5 cursor-pointer"
              onClick={onDismiss}
              aria-label={t('common.close')}
            >
              <X className="size-4" aria-hidden="true" />
            </button>
          )}
        </div>
      )}
    </Transition>
  );
}

/**
 * #16 Sonner-style stacked toast deck (up to 3 visible cards).
 * Uses persistent keyed DOM nodes so hover/focus fan-out transitions smoothly
 * via GPU-composited `transform` and `opacity`.
 */
export function ToastStack({
  items,
  onDismiss,
  onPauseChange,
}: {
  items: ToastItem[];
  onDismiss: (id: string) => void;
  onPauseChange?: (paused: boolean) => void;
}) {
  const { t } = useI18n();
  const [expanded, setExpanded] = useState(false);

  useEffect(() => {
    if (items.length === 0) {
      setExpanded(false);
      onPauseChange?.(false);
    }
  }, [items.length, onPauseChange]);

  if (items.length === 0) return null;

  const setHovered = (next: boolean) => {
    setExpanded(next);
    onPauseChange?.(next);
  };

  // Newest toast sits at index 0 visually (front of the deck).
  const ordered = [...items].reverse().slice(0, 3);

  return (
    <div
      className="atlas-toast-stack"
      data-expanded={expanded ? 'true' : undefined}
      onPointerEnter={() => setHovered(true)}
      onPointerLeave={() => setHovered(false)}
      onFocus={() => setHovered(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
          setHovered(false);
        }
      }}
      onKeyDown={(e) => {
        if (e.key === 'Escape' && ordered[0]) {
          e.stopPropagation();
          onDismiss(ordered[0].id);
        }
      }}
    >
      {ordered.map((item, idx) => {
        const Icon =
          item.variant === 'error'
            ? AlertCircle
            : item.variant === 'warning'
            ? AlertTriangle
            : item.variant === 'success'
            ? CheckCircle2
            : Info;
        const offsetY = expanded ? -(idx * 64) : -(idx * 10);
        const scale = expanded ? 1 : Math.max(0.9, 1 - idx * 0.045);
        const opacity = expanded ? 1 : Math.max(0.72, 1 - idx * 0.14);

        return (
          <div
            key={item.id}
            role={item.variant === 'error' ? 'alert' : 'status'}
            aria-live={item.variant === 'error' ? 'assertive' : 'polite'}
            data-toast-variant={item.variant}
            data-toast-index={idx}
            style={{
              transform: `translate3d(0, ${offsetY}px, 0) scale(${scale})`,
              opacity,
              zIndex: 63 - idx,
            }}
            className={`atlas-toast-card atlas-toast notice is-open ${item.variant}`}
          >
            <Icon aria-hidden="true" />
            <span>{item.message}</span>
            {item.action && (
              <button
                type="button"
                onClick={item.action.onClick}
                className="rounded-lg border border-current/35 px-2.5 py-1 min-h-8 text-xs font-semibold hover:bg-black/10 transition-colors cursor-pointer"
              >
                {item.action.label}
              </button>
            )}
            <button
              type="button"
              className="grid place-items-center size-9 rounded-lg hover:bg-black/5 cursor-pointer"
              onClick={() => onDismiss(item.id)}
              aria-label={t('common.close')}
            >
              <X className="size-4" aria-hidden="true" />
            </button>
          </div>
        );
      })}
    </div>
  );
}
