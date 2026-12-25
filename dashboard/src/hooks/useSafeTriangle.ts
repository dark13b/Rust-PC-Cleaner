import { useCallback, useEffect, useRef } from 'react';

export interface Point {
  x: number;
  y: number;
}

function cross(o: Point, a: Point, b: Point): number {
  return (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
}

/**
 * Pure geometric test for whether point `p` lies inside (or on the edge of)
 * the triangle formed by cursor anchor `a` and the near edge corners `b`, `c`
 * of a target submenu/popover panel. Works identically in LTR and RTL.
 */
export function isPointInSafeTriangle(p: Point, a: Point, b: Point, c: Point): boolean {
  const d1 = cross(p, a, b);
  const d2 = cross(p, b, c);
  const d3 = cross(p, c, a);
  const hasNeg = d1 < 0 || d2 < 0 || d3 < 0;
  const hasPos = d1 > 0 || d2 > 0 || d3 > 0;
  return !(hasNeg && hasPos);
}

export interface SafeTriangleOptions {
  /** Whether the guarded panel/submenu is currently open. */
  open: boolean;
  /** Invoked when the pointer exits the safe triangle corridor. */
  onClose: () => void;
  /** Grace period (ms) before closing once movement stops inside the corridor. */
  graceMs?: number;
  /** Mirror edge calculation for RTL layouts (defaults to reading `document.documentElement.dir`). */
  rtl?: boolean;
}

/**
 * Prevents hover popovers/submenus from closing abruptly as the user moves
 * diagonally from a trigger button toward the open menu panel.
 */
export function useSafeTriangle({ open, onClose, graceMs = 260, rtl }: SafeTriangleOptions) {
  const anchorRef = useRef<Point | null>(null);
  const panelRef = useRef<HTMLElement | null>(null);
  const timerRef = useRef<number | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const scheduleClose = useCallback(() => {
    clearTimer();
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      anchorRef.current = null;
      onCloseRef.current();
    }, graceMs);
  }, [clearTimer, graceMs]);

  const recordAnchor = useCallback(
    (e: { clientX: number; clientY: number }) => {
      clearTimer();
      anchorRef.current = { x: e.clientX, y: e.clientY };
    },
    [clearTimer]
  );

  const handlePanelEnter = useCallback(() => {
    clearTimer();
    anchorRef.current = null;
  }, [clearTimer]);

  const handleLeaveToPanel = useCallback(
    (e: { clientX: number; clientY: number }) => {
      if (!open) return;
      anchorRef.current = { x: e.clientX, y: e.clientY };
      scheduleClose();
    },
    [open, scheduleClose]
  );

  useEffect(() => {
    if (!open) {
      clearTimer();
      anchorRef.current = null;
      return;
    }

    const onPointerMove = (e: PointerEvent) => {
      const anchor = anchorRef.current;
      const panel = panelRef.current;
      if (!anchor || !panel) return;

      const rect = panel.getBoundingClientRect();
      if (rect.width === 0 && rect.height === 0) return;

      const cursor: Point = { x: e.clientX, y: e.clientY };
      // If pointer already arrived inside panel, cancel close immediately.
      if (
        cursor.x >= rect.left &&
        cursor.x <= rect.right &&
        cursor.y >= rect.top &&
        cursor.y <= rect.bottom
      ) {
        clearTimer();
        anchorRef.current = null;
        return;
      }

      const isRtl =
        rtl ?? (typeof document !== 'undefined' && document.documentElement.dir === 'rtl');
      const panelCenterY = rect.top + rect.height / 2;
      const isHorizontal = Math.abs(cursor.x - anchor.x) > Math.abs(cursor.y - anchor.y) * 0.4;

      let c1: Point;
      let c2: Point;
      if (Math.abs(anchor.y - rect.bottom) < Math.abs(anchor.y - rect.top) && anchor.y > rect.bottom) {
        // Panel sits above anchor (e.g. sidebar footer language menu)
        c1 = { x: rect.left - 4, y: rect.bottom };
        c2 = { x: rect.right + 4, y: rect.bottom };
      } else if (anchor.y < rect.top && !isHorizontal) {
        // Panel sits below anchor (dropdown menu)
        c1 = { x: rect.left - 4, y: rect.top };
        c2 = { x: rect.right + 4, y: rect.top };
      } else if (isRtl || anchor.x > rect.right) {
        // Panel sits to the left of anchor (RTL flyout or left submenu)
        c1 = { x: rect.right, y: rect.top - 4 };
        c2 = { x: rect.right, y: Math.max(rect.bottom + 4, panelCenterY) };
      } else {
        // Panel sits to the right of anchor (LTR flyout submenu)
        c1 = { x: rect.left, y: rect.top - 4 };
        c2 = { x: rect.left, y: rect.bottom + 4 };
      }

      if (isPointInSafeTriangle(cursor, anchor, c1, c2)) {
        scheduleClose();
      } else {
        clearTimer();
        anchorRef.current = null;
        onCloseRef.current();
      }
    };

    document.addEventListener('pointermove', onPointerMove, { passive: true });
    return () => {
      clearTimer();
      document.removeEventListener('pointermove', onPointerMove);
    };
  }, [open, rtl, clearTimer, scheduleClose]);

  return {
    panelRef,
    recordAnchor,
    handlePanelEnter,
    handleLeaveToPanel,
    cancelClose: clearTimer,
  };
}
