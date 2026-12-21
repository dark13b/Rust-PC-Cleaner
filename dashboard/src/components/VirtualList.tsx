import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';

export const VIRTUAL_DEFAULT_VIEWPORT = 640;

export interface VirtualRowsOptions {
  count: number;
  rowHeight: number;
  overscan?: number;
  viewportHeightFallback?: number;
}

export interface VirtualRowsState {
  containerRef: React.RefObject<HTMLDivElement>;
  onScroll: (e: React.UIEvent<HTMLDivElement>) => void;
  startIndex: number;
  endIndex: number;
  totalHeight: number;
  topSpacer: number;
  bottomSpacer: number;
  visibleIndices: number[];
}

export function useVirtualRows({
  count,
  rowHeight,
  overscan = 6,
  viewportHeightFallback = VIRTUAL_DEFAULT_VIEWPORT,
}: VirtualRowsOptions): VirtualRowsState {
  const containerRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(viewportHeightFallback);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const sync = () => {
      // jsdom reports clientHeight === 0; keep fallback so rows still render in tests.
      setViewportHeight(el.clientHeight || viewportHeightFallback);
    };
    sync();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(sync);
    ro.observe(el);
    return () => ro.disconnect();
  }, [viewportHeightFallback]);

  const onScroll = useCallback((e: React.UIEvent<HTMLDivElement>) => {
    setScrollTop(e.currentTarget.scrollTop);
  }, []);

  const safeRowHeight = Math.max(1, rowHeight);
  const totalHeight = Math.max(0, count * safeRowHeight);
  const clampedScroll = Math.min(Math.max(0, scrollTop), Math.max(0, totalHeight - viewportHeight));
  const rawStart = Math.floor(clampedScroll / safeRowHeight);
  const visibleCount = Math.ceil(viewportHeight / safeRowHeight);
  const startIndex = count > 0 ? Math.max(0, rawStart - overscan) : 0;
  const endIndex = count > 0 ? Math.min(count, rawStart + visibleCount + overscan) : 0;
  const topSpacer = startIndex * safeRowHeight;
  const bottomSpacer = Math.max(0, (count - endIndex) * safeRowHeight);

  const visibleIndices = useMemo(() => {
    const out: number[] = [];
    for (let i = startIndex; i < endIndex; i++) out.push(i);
    return out;
  }, [startIndex, endIndex]);

  return { containerRef, onScroll, startIndex, endIndex, totalHeight, topSpacer, bottomSpacer, visibleIndices };
}

export function VirtualList<T>({
  items,
  rowHeight = 56,
  overscan = 6,
  maxHeightClass = 'max-h-[600px]',
  ariaLabel,
  getKey,
  renderRow,
}: {
  items: T[];
  rowHeight?: number;
  overscan?: number;
  maxHeightClass?: string;
  ariaLabel?: string;
  getKey: (item: T, index: number) => React.Key;
  renderRow: (item: T, index: number) => React.ReactNode;
}) {
  const v = useVirtualRows({ count: items.length, rowHeight, overscan });
  return (
    <div
      ref={v.containerRef}
      onScroll={v.onScroll}
      role="list"
      aria-label={ariaLabel}
      aria-rowcount={items.length}
      className={`overflow-y-auto ${maxHeightClass}`}
    >
      {v.topSpacer > 0 && <div style={{ height: v.topSpacer }} aria-hidden="true" />}
      {v.visibleIndices.map((idx) => (
        <div key={getKey(items[idx], idx)} role="listitem" aria-rowindex={idx + 1}>
          {renderRow(items[idx], idx)}
        </div>
      ))}
      {v.bottomSpacer > 0 && <div style={{ height: v.bottomSpacer }} aria-hidden="true" />}
    </div>
  );
}

// Narrow file rows wrap into cards of different heights. Page those records
// progressively and keep the virtual table for uniform desktop rows.
export function useFileTableRows(count: number) {
  const [compact, setCompact] = useState(false);
  const [limit, setLimit] = useState(80);
  const [height, setHeight] = useState(76);
  const table = useVirtualRows({ count, rowHeight: height });
  const { containerRef } = table;
  useEffect(() => {
    const node = containerRef.current;
    if (!node || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => {
      const rem = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
      setCompact(node.clientWidth <= 58 * rem);
      setHeight(Math.round(4.75 * rem));
    });
    observer.observe(node);
    observer.observe(document.documentElement);
    return () => observer.disconnect();
  }, [containerRef]);
  const progressive = compact || count <= 80;
  const indices = useMemo(() => progressive
    ? Array.from({ length: Math.min(count, limit) }, (_, index) => index)
    : table.visibleIndices, [count, limit, progressive, table.visibleIndices]);
  return {
    ...table,
    onScroll: progressive ? undefined : table.onScroll,
    topSpacer: progressive ? 0 : table.topSpacer,
    bottomSpacer: progressive ? 0 : table.bottomSpacer,
    visibleIndices: indices,
    showMore: progressive && count > limit ? () => setLimit(n => n + 80) : undefined,
    virtual: !progressive,
  };
}
