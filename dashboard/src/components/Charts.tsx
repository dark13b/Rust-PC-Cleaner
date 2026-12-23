import React, { useEffect, useMemo, useRef, useState } from 'react';
import { fmtGB } from '../types';

function useContainerSize(defaultWidth = 560, defaultHeight = 240) {
  const ref = useRef<HTMLDivElement | null>(null);
  const [size, setSize] = useState({ width: defaultWidth, height: defaultHeight });

  useEffect(() => {
    const el = ref.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const update = () => {
      const w = el.clientWidth;
      const h = el.clientHeight;
      if (w > 0 && h > 0) {
        setSize((prev) => (prev.width === w && prev.height === h ? prev : { width: w, height: h }));
      }
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  return { ref, ...size };
}

function niceTicks(maxVal: number, count = 4): number[] {
  if (maxVal <= 0 || !Number.isFinite(maxVal)) return [0];
  const rawStep = maxVal / count;
  const mag = Math.pow(10, Math.floor(Math.log10(rawStep)));
  const norm = rawStep / mag;
  const niceNorm = norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 5 ? 5 : 10;
  const step = niceNorm * mag;
  const ticks: number[] = [];
  for (let v = 0; v <= maxVal + step * 0.01; v += step) {
    ticks.push(Math.round(v * 1000) / 1000);
  }
  return ticks.length ? ticks : [0, maxVal];
}

function formatTick(v: number): string {
  if (Math.abs(v) >= 1000) return `${(v / 1000).toFixed(v % 1000 === 0 ? 0 : 1)}k`;
  return Number.isInteger(v) ? String(v) : v.toFixed(1);
}

function truncateLabel(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  return maxChars > 1 ? `${text.slice(0, maxChars - 1)}…` : text.slice(0, 1);
}

/* ==================== 1. DONUT / PIE CHART ==================== */
export interface DonutDatum {
  name: string;
  value: number;
}

export function DonutChart({
  data,
  colors,
  innerRadius = 42,
  outerRadius = 72,
  paddingAngle = 3,
}: {
  data: DonutDatum[];
  colors: readonly string[];
  innerRadius?: number;
  outerRadius?: number;
  paddingAngle?: number;
}) {
  const [hovered, setHovered] = useState<{ name: string; value: number; x: number; y: number } | null>(null);
  const filtered = data.filter((d) => (Number(d.value) || 0) > 0);
  const total = filtered.reduce((acc, d) => acc + d.value, 0);
  const cx = 100;
  const cy = 100;

  if (total <= 0) {
    return (
      <div className="relative h-full w-full flex items-center justify-center">
        <svg viewBox="0 0 200 200" className="h-full w-full max-w-[220px]">
          <circle cx={cx} cy={cy} r={(innerRadius + outerRadius) / 2} fill="none" stroke="var(--atlas-border, #E2E8F0)" strokeWidth={outerRadius - innerRadius} />
        </svg>
      </div>
    );
  }

  const polar = (r: number, deg: number) => {
    const rad = ((deg - 90) * Math.PI) / 180;
    return { x: cx + r * Math.cos(rad), y: cy + r * Math.sin(rad) };
  };

  const slices: { name: string; value: number; d: string; color: string; mid: { x: number; y: number } }[] = [];
  if (filtered.length === 1) {
    const item = filtered[0];
    const outer = `M ${cx} ${cy - outerRadius} A ${outerRadius} ${outerRadius} 0 1 1 ${cx - 0.01} ${cy - outerRadius} Z`;
    const inner = `M ${cx} ${cy - innerRadius} A ${innerRadius} ${innerRadius} 0 1 0 ${cx - 0.01} ${cy - innerRadius} Z`;
    slices.push({
      name: item.name,
      value: item.value,
      d: `${outer} ${inner}`,
      color: colors[0],
      mid: { x: cx, y: cy - (innerRadius + outerRadius) / 2 },
    });
  } else {
    let angle = 0;
    const pad = Math.min(paddingAngle, 360 / filtered.length / 3);
    filtered.forEach((item, idx) => {
      const sweep = (item.value / total) * 360;
      const start = angle + pad / 2;
      const end = angle + sweep - pad / 2;
      angle += sweep;
      if (end <= start) return;
      const p1 = polar(outerRadius, start);
      const p2 = polar(outerRadius, end);
      const p3 = polar(innerRadius, end);
      const p4 = polar(innerRadius, start);
      const largeArc = end - start > 180 ? 1 : 0;
      const d = [
        `M ${p1.x.toFixed(2)} ${p1.y.toFixed(2)}`,
        `A ${outerRadius} ${outerRadius} 0 ${largeArc} 1 ${p2.x.toFixed(2)} ${p2.y.toFixed(2)}`,
        `L ${p3.x.toFixed(2)} ${p3.y.toFixed(2)}`,
        `A ${innerRadius} ${innerRadius} 0 ${largeArc} 0 ${p4.x.toFixed(2)} ${p4.y.toFixed(2)}`,
        'Z',
      ].join(' ');
      const mid = polar((innerRadius + outerRadius) / 2, (start + end) / 2);
      slices.push({
        name: item.name,
        value: item.value,
        d,
        color: colors[idx % colors.length],
        mid,
      });
    });
  }

  return (
    <div className="relative h-full w-full flex items-center justify-center">
      <svg viewBox="0 0 200 200" className="h-full w-full max-w-[220px]">
        {slices.map((s, idx) => (
          <path
            key={`${s.name}-${idx}`}
            d={s.d}
            fill={s.color}
            fillRule="evenodd"
            role="img"
            tabIndex={0}
            aria-label={`${s.name}: ${s.value}`}
            className="transition-opacity duration-150 cursor-pointer hover:opacity-85"
            onMouseEnter={() => setHovered({ name: s.name, value: s.value, x: s.mid.x, y: s.mid.y })}
            onMouseLeave={() => setHovered(null)}
            onFocus={() => setHovered({ name: s.name, value: s.value, x: s.mid.x, y: s.mid.y })}
            onBlur={() => setHovered(null)}
          />
        ))}
      </svg>
      {hovered && (
        <div
          className="pointer-events-none absolute z-10 rounded-lg border border-slate-200 bg-white/95 px-2.5 py-1.5 text-xs shadow-md"
          style={{ left: '50%', top: '8px', transform: 'translateX(-50%)' }}
        >
          <span className="font-semibold text-slate-800">{hovered.name}:</span>{' '}
          <span className="font-mono text-slate-900">{hovered.value}</span>
        </div>
      )}
    </div>
  );
}

/* ==================== 2. HORIZONTAL BAR CHART (SINGLE OR STACKED) ==================== */
export interface BarSeries {
  dataKey: string;
  fill: string;
  name?: string;
}

export function HorizontalBarChart({
  data,
  labelKey,
  valueKey,
  bars,
  colors,
  fill = '#2563EB',
  labelWidth = 135,
  unit = '',
  tooltipLabel = '',
  showLegend = false,
}: {
  data: Record<string, any>[];
  labelKey: string;
  valueKey?: string;
  bars?: BarSeries[];
  colors?: readonly string[];
  fill?: string;
  labelWidth?: number;
  unit?: string;
  tooltipLabel?: string;
  showLegend?: boolean;
}) {
  const { ref, width, height } = useContainerSize(520, 260);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);

  const series: BarSeries[] = bars || (valueKey ? [{ dataKey: valueKey, fill }] : []);
  const legendH = showLegend ? 24 : 0;
  const padTop = 8;
  const padBottom = 24 + legendH;
  const padRight = 20;
  const padLeft = Math.min(labelWidth, Math.max(80, width * 0.36));
  const plotW = Math.max(40, width - padLeft - padRight);
  const plotH = Math.max(40, height - padTop - padBottom);

  const rowTotals = data.map((row) =>
    series.reduce((sum, s) => sum + (Number(row[s.dataKey]) || 0), 0)
  );
  const maxVal = Math.max(0, ...rowTotals);
  const ticks = niceTicks(maxVal, 4);
  const domainMax = Math.max(maxVal, ticks[ticks.length - 1] || 1, 1);

  const rowCount = Math.max(1, data.length);
  const rowStep = plotH / rowCount;
  const barH = Math.max(8, Math.min(28, rowStep * 0.62));
  const maxLabelChars = Math.max(8, Math.floor((padLeft - 10) / 6.5));

  return (
    <div ref={ref} className="relative h-full w-full select-none">
      <svg width="100%" height="100%" viewBox={`0 0 ${width} ${height}`}>
        {ticks.map((tk) => {
          const x = padLeft + (tk / domainMax) * plotW;
          return (
            <g key={tk}>
              <line x1={x} y1={padTop} x2={x} y2={padTop + plotH} stroke="var(--atlas-border, #E2E8F0)" strokeWidth={1} />
              <text x={x} y={padTop + plotH + 14} textAnchor="middle" fill="var(--atlas-muted, #475569)" fontSize={11}>
                {formatTick(tk)}
              </text>
            </g>
          );
        })}

        <line x1={padLeft} y1={padTop} x2={padLeft} y2={padTop + plotH} stroke="var(--atlas-border, #CBD5E1)" strokeWidth={1} />
        <line x1={padLeft} y1={padTop + plotH} x2={padLeft + plotW} y2={padTop + plotH} stroke="var(--atlas-border, #CBD5E1)" strokeWidth={1} />

        {data.map((row, idx) => {
          const yCenter = padTop + idx * rowStep + rowStep / 2;
          const yBar = yCenter - barH / 2;
          let accX = padLeft;
          const label = String(row[labelKey] ?? '');
          const ariaSummary = series
            .map((s) => `${s.name || tooltipLabel || s.dataKey} ${row[s.dataKey]}${unit ? ` ${unit}` : ''}`)
            .join(', ');

          return (
            <g
              key={`${label}-${idx}`}
              role="img"
              tabIndex={0}
              aria-label={`${label}: ${ariaSummary}`}
              onMouseEnter={() => setHoveredIdx(idx)}
              onMouseLeave={() => setHoveredIdx(null)}
              onFocus={() => setHoveredIdx(idx)}
              onBlur={() => setHoveredIdx(null)}
              className="cursor-pointer"
            >
              <rect x={0} y={padTop + idx * rowStep} width={width} height={rowStep} fill={hoveredIdx === idx ? 'var(--atlas-surface-alt, #F1F5F9)' : 'transparent'} />
              <text x={padLeft - 8} y={yCenter + 4} textAnchor="end" fill="var(--atlas-text, #1E293B)" fontSize={11}>
                {truncateLabel(label, maxLabelChars)}
              </text>
              {series.map((s) => {
                const val = Math.max(0, Number(row[s.dataKey]) || 0);
                const w = (val / domainMax) * plotW;
                const x = accX;
                accX += w;
                const barFill = bars ? s.fill : colors ? colors[idx % colors.length] : s.fill;
                return (
                  <rect
                    key={s.dataKey}
                    x={x}
                    y={yBar}
                    width={Math.max(0, w)}
                    height={barH}
                    rx={0}
                    ry={0}
                    fill={barFill}
                  />
                );
              })}
            </g>
          );
        })}
      </svg>

      {showLegend && series.length > 0 && (
        <div className="absolute bottom-0 inset-x-0 flex items-center justify-center gap-4 text-[11px] text-slate-600">
          {series.map((s) => (
            <span key={s.dataKey} className="inline-flex items-center gap-1.5">
              <span className="h-2.5 w-2.5 rounded-sm" style={{ background: s.fill }} />
              {s.name || s.dataKey}
            </span>
          ))}
        </div>
      )}

      {hoveredIdx !== null && data[hoveredIdx] && (
        <div className="pointer-events-none absolute top-1 end-2 z-10 rounded-lg border border-slate-200 bg-white/95 px-2.5 py-1.5 text-xs shadow-md">
          <div className="font-semibold text-slate-800">{String(data[hoveredIdx][labelKey] ?? '')}</div>
          {series.map((s) => (
            <div key={s.dataKey} className="flex items-center justify-between gap-3 text-slate-600">
              <span>{s.name || tooltipLabel || s.dataKey}:</span>
              <span className="font-mono font-semibold text-slate-900">
                {data[hoveredIdx][s.dataKey]}
                {unit ? ` ${unit}` : ''}
              </span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

/* ==================== 3. VERTICAL BAR CHART ==================== */
export function VerticalBarChart({
  data,
  labelKey,
  valueKey,
  colors,
  unit = '',
  tooltipLabel = '',
}: {
  data: Record<string, any>[];
  labelKey: string;
  valueKey: string;
  colors: readonly string[];
  unit?: string;
  tooltipLabel?: string;
}) {
  const { ref, width, height } = useContainerSize(560, 240);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);

  const padTop = 12;
  const padRight = 16;
  const padBottom = 30;
  const padLeft = 42;
  const plotW = Math.max(40, width - padLeft - padRight);
  const plotH = Math.max(40, height - padTop - padBottom);

  const maxVal = Math.max(0, ...data.map((d) => Number(d[valueKey]) || 0));
  const ticks = niceTicks(maxVal, 4);
  const domainMax = Math.max(maxVal, ticks[ticks.length - 1] || 1, 1);

  const colCount = Math.max(1, data.length);
  const colStep = plotW / colCount;
  const barW = Math.max(12, Math.min(54, colStep * 0.58));

  return (
    <div ref={ref} className="relative h-full w-full select-none">
      <svg width="100%" height="100%" viewBox={`0 0 ${width} ${height}`}>
        {ticks.map((tk) => {
          const y = padTop + plotH - (tk / domainMax) * plotH;
          return (
            <g key={tk}>
              <line x1={padLeft} y1={y} x2={padLeft + plotW} y2={y} stroke="var(--atlas-border, #E2E8F0)" strokeWidth={1} />
              <text x={padLeft - 6} y={y + 4} textAnchor="end" fill="var(--atlas-muted, #475569)" fontSize={11}>
                {formatTick(tk)}
              </text>
            </g>
          );
        })}

        <line x1={padLeft} y1={padTop} x2={padLeft} y2={padTop + plotH} stroke="var(--atlas-border, #CBD5E1)" strokeWidth={1} />
        <line x1={padLeft} y1={padTop + plotH} x2={padLeft + plotW} y2={padTop + plotH} stroke="var(--atlas-border, #CBD5E1)" strokeWidth={1} />

        {data.map((row, idx) => {
          const val = Math.max(0, Number(row[valueKey]) || 0);
          const h = (val / domainMax) * plotH;
          const xCenter = padLeft + idx * colStep + colStep / 2;
          const xBar = xCenter - barW / 2;
          const yBar = padTop + plotH - h;
          const label = String(row[labelKey] ?? '');

          return (
            <g
              key={`${label}-${idx}`}
              role="img"
              tabIndex={0}
              aria-label={`${label}: ${row[valueKey]}${unit ? ` ${unit}` : ''}`}
              onMouseEnter={() => setHoveredIdx(idx)}
              onMouseLeave={() => setHoveredIdx(null)}
              onFocus={() => setHoveredIdx(idx)}
              onBlur={() => setHoveredIdx(null)}
              className="cursor-pointer"
            >
              <rect
                x={padLeft + idx * colStep}
                y={padTop}
                width={colStep}
                height={plotH}
                fill={hoveredIdx === idx ? 'var(--atlas-surface-alt, #F1F5F9)' : 'transparent'}
              />
              <rect
                x={xBar}
                y={yBar}
                width={barW}
                height={Math.max(0, h)}
                rx={0}
                ry={0}
                fill={colors[idx % colors.length]}
              />
              <text x={xCenter} y={padTop + plotH + 16} textAnchor="middle" fill="var(--atlas-text, #1E293B)" fontSize={11}>
                {truncateLabel(label, Math.max(6, Math.floor(colStep / 7)))}
              </text>
            </g>
          );
        })}
      </svg>

      {hoveredIdx !== null && data[hoveredIdx] && (
        <div className="pointer-events-none absolute top-1 end-2 z-10 rounded-lg border border-slate-200 bg-white/95 px-2.5 py-1.5 text-xs shadow-md">
          <div className="font-semibold text-slate-800">{String(data[hoveredIdx][labelKey] ?? '')}</div>
          <div className="text-slate-600">
            {tooltipLabel || valueKey}:{' '}
            <span className="font-mono font-semibold text-slate-900">
              {data[hoveredIdx][valueKey]}
              {unit ? ` ${unit}` : ''}
            </span>
          </div>
        </div>
      )}
    </div>
  );
}

/* ==================== 4. MULTI-LINE CHART ==================== */
export interface LineSeries {
  dataKey: string;
  name: string;
  stroke: string;
  strokeWidth?: number;
  showDots?: boolean;
}

export function MultiLineChart({
  data,
  xKey,
  xTickFormatter,
  domain = [0, 100],
  series,
}: {
  data: Record<string, any>[];
  xKey: string;
  xTickFormatter?: (v: any) => string;
  domain?: [number, number];
  series: LineSeries[];
}) {
  const { ref, width, height } = useContainerSize(520, 240);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);

  const padTop = 12;
  const padRight = 16;
  const padBottom = 28;
  const padLeft = 36;
  const plotW = Math.max(40, width - padLeft - padRight);
  const plotH = Math.max(40, height - padTop - padBottom);
  const [minY, maxY] = domain;
  const spanY = Math.max(1, maxY - minY);
  const yTicks = [minY, minY + spanY * 0.25, minY + spanY * 0.5, minY + spanY * 0.75, maxY];

  const xPos = (i: number) =>
    data.length <= 1 ? padLeft + plotW / 2 : padLeft + (i / (data.length - 1)) * plotW;
  const yPos = (val: number) => {
    const clamped = Math.max(minY, Math.min(maxY, val));
    return padTop + plotH - ((clamped - minY) / spanY) * plotH;
  };

  const labelStep = Math.max(1, Math.ceil(data.length / 6));

  return (
    <div ref={ref} className="relative h-full w-full select-none">
      <svg width="100%" height="100%" viewBox={`0 0 ${width} ${height}`}>
        {yTicks.map((tk) => {
          const y = yPos(tk);
          return (
            <g key={tk}>
              <line x1={padLeft} y1={y} x2={padLeft + plotW} y2={y} stroke="var(--atlas-border, #E2E8F0)" strokeDasharray="3 3" strokeWidth={1} />
              <text x={padLeft - 6} y={y + 4} textAnchor="end" fill="var(--atlas-muted, #475569)" fontSize={11}>
                {formatTick(tk)}
              </text>
            </g>
          );
        })}

        <line x1={padLeft} y1={padTop} x2={padLeft} y2={padTop + plotH} stroke="var(--atlas-border, #CBD5E1)" strokeWidth={1} />
        <line x1={padLeft} y1={padTop + plotH} x2={padLeft + plotW} y2={padTop + plotH} stroke="var(--atlas-border, #CBD5E1)" strokeWidth={1} />

        {data.map((row, idx) => {
          if (idx % labelStep !== 0 && idx !== data.length - 1) return null;
          const raw = row[xKey];
          const label = xTickFormatter ? xTickFormatter(raw) : String(raw ?? '');
          return (
            <text key={idx} x={xPos(idx)} y={padTop + plotH + 16} textAnchor="middle" fill="var(--atlas-muted, #475569)" fontSize={11}>
              {label}
            </text>
          );
        })}

        {series.map((s) => {
          if (!data.length) return null;
          const pts = data.map((row, i) => `${xPos(i).toFixed(1)},${yPos(Number(row[s.dataKey]) || 0).toFixed(1)}`).join(' ');
          const showSquareMarkers = s.showDots || data.length === 1;
          return (
            <g key={s.dataKey}>
              {data.length > 1 && (
                <polyline
                  fill="none"
                  stroke={s.stroke}
                  strokeWidth={s.strokeWidth ?? 2}
                  points={pts}
                  strokeLinejoin="miter"
                  strokeLinecap="square"
                />
              )}
              {showSquareMarkers &&
                data.map((row, i) => {
                  const cx = xPos(i);
                  const cy = yPos(Number(row[s.dataKey]) || 0);
                  const size = hoveredIdx === i ? 8 : 6;
                  return (
                    <rect
                      key={i}
                      x={cx - size / 2}
                      y={cy - size / 2}
                      width={size}
                      height={size}
                      fill={s.stroke}
                    />
                  );
                })}
            </g>
          );
        })}

        {hoveredIdx !== null && data[hoveredIdx] && (
          <line x1={xPos(hoveredIdx)} y1={padTop} x2={xPos(hoveredIdx)} y2={padTop + plotH} stroke="var(--atlas-muted, #94A3B8)" strokeDasharray="2 2" strokeWidth={1} />
        )}

        {data.map((_, idx) => {
          const sliceW = data.length <= 1 ? plotW : plotW / data.length;
          return (
            <rect
              key={idx}
              x={Math.max(padLeft, xPos(idx) - sliceW / 2)}
              y={padTop}
              width={sliceW}
              height={plotH}
              fill="transparent"
              onMouseEnter={() => setHoveredIdx(idx)}
              onMouseLeave={() => setHoveredIdx(null)}
            />
          );
        })}
      </svg>

      {hoveredIdx !== null && data[hoveredIdx] && (
        <div className="pointer-events-none absolute top-1 end-2 z-10 rounded-lg border border-slate-200 bg-white/95 px-2.5 py-1.5 text-xs shadow-md">
          <div className="font-semibold text-slate-800 mb-0.5">
            {xTickFormatter ? xTickFormatter(data[hoveredIdx][xKey]) : String(data[hoveredIdx][xKey] ?? '')}
          </div>
          {series.map((s) => (
            <div key={s.dataKey} className="flex items-center justify-between gap-3">
              <span className="inline-flex items-center gap-1.5 text-slate-600">
                <span className="h-2 w-2" style={{ background: s.stroke }} />
                {s.name}
              </span>
              <span className="font-mono font-semibold text-slate-900">{data[hoveredIdx][s.dataKey]}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

/* ==================== 5. SQUARIFIED TREEMAP ==================== */
export interface TreemapItem {
  name: string;
  size: number;
  node?: any;
}

interface LayoutRect extends TreemapItem {
  x: number;
  y: number;
  width: number;
  height: number;
  index: number;
}

function layoutTreemap(items: TreemapItem[], width: number, height: number): LayoutRect[] {
  const positive = items
    .map((item, index) => ({ ...item, index, size: Math.max(0, Number(item.size) || 0) }))
    .filter((d) => d.size > 0)
    .sort((a, b) => b.size - a.size);
  const total = positive.reduce((s, d) => s + d.size, 0);
  if (!positive.length || total <= 0 || width <= 0 || height <= 0) return [];

  const areaScale = (width * height) / total;
  const scaled = positive.map((d) => ({ ...d, area: d.size * areaScale }));
  const out: LayoutRect[] = [];

  let rx = 0;
  let ry = 0;
  let rw = width;
  let rh = height;
  let i = 0;

  const worstAspect = (row: { area: number }[], shortSide: number) => {
    const sum = row.reduce((s, r) => s + r.area, 0);
    if (sum <= 0 || shortSide <= 0) return Infinity;
    const s2 = shortSide * shortSide;
    let maxA = 0;
    let minA = Infinity;
    for (const r of row) {
      if (r.area > maxA) maxA = r.area;
      if (r.area < minA) minA = r.area;
    }
    return Math.max((s2 * maxA) / (sum * sum), (sum * sum) / (s2 * minA));
  };

  while (i < scaled.length) {
    const horizontal = rw >= rh;
    const shortSide = Math.max(1, horizontal ? rh : rw);
    const row = [scaled[i++]];
    while (i < scaled.length) {
      const next = [...row, scaled[i]];
      if (worstAspect(next, shortSide) <= worstAspect(row, shortSide)) {
        row.push(scaled[i++]);
      } else {
        break;
      }
    }
    const rowArea = row.reduce((s, r) => s + r.area, 0);
    if (horizontal) {
      const stripW = rowArea / shortSide;
      let cy = ry;
      for (const r of row) {
        const h = r.area / Math.max(1e-6, stripW);
        out.push({ name: r.name, size: r.size, node: r.node, index: r.index, x: rx, y: cy, width: stripW, height: h });
        cy += h;
      }
      rx += stripW;
      rw = Math.max(0, rw - stripW);
    } else {
      const stripH = rowArea / shortSide;
      let cx = rx;
      for (const r of row) {
        const w = r.area / Math.max(1e-6, stripH);
        out.push({ name: r.name, size: r.size, node: r.node, index: r.index, x: cx, y: ry, width: w, height: stripH });
        cx += w;
      }
      ry += stripH;
      rh = Math.max(0, rh - stripH);
    }
  }

  return out;
}

export interface TreemapDelta {
  delta_bytes: number;
  percent_change?: number | null;
}

export function SquarifiedTreemap({
  data,
  colors,
  onTileClick,
  otherLabel = 'Other',
  filesLabel = 'files',
  drillDownHint = 'Click to drill down',
  deltaMap,
}: {
  data: TreemapItem[];
  colors: readonly string[];
  onTileClick?: (node: any) => void;
  otherLabel?: string;
  filesLabel?: string;
  drillDownHint?: string;
  deltaMap?: Record<string, TreemapDelta>;
}) {
  const { ref, width, height } = useContainerSize(800, 288);
  const [focusedKey, setFocusedKey] = useState<string | null>(null);
  const [hovered, setHovered] = useState<{
    name: string;
    size: number;
    pct: number;
    files?: number;
    hasChildren: boolean;
    delta?: TreemapDelta;
    x: number;
    y: number;
  } | null>(null);

  const { aggregated, totalSize } = useMemo(() => {
    const valid = data.filter((d) => (Number(d.size) || 0) > 0);
    const total = valid.reduce((s, d) => s + Number(d.size), 0);
    if (total <= 0) return { aggregated: [] as TreemapItem[], totalSize: 0 };

    const main: TreemapItem[] = [];
    const tail: TreemapItem[] = [];
    for (const item of valid) {
      if (Number(item.size) / total < 0.01) {
        tail.push(item);
      } else {
        main.push(item);
      }
    }
    if (tail.length >= 2) {
      const tailSize = tail.reduce((s, d) => s + Number(d.size), 0);
      const tailFiles = tail.reduce((s, d) => s + Number(d.node?.files || 0), 0);
      main.push({
        name: `${otherLabel} (${tail.length})`,
        size: Number(Math.max(0.0001, tailSize).toFixed(4)),
        node: { name: otherLabel, gb: tailSize, files: tailFiles, isOther: true },
      });
    } else {
      main.push(...tail);
    }
    return { aggregated: main, totalSize: total };
  }, [data, otherLabel]);

  const rects = layoutTreemap(aggregated, width, height);

  return (
    <div
      ref={ref}
      className="relative h-full w-full select-none"
      onMouseLeave={() => setHovered(null)}
    >
      <svg width="100%" height="100%" viewBox={`0 0 ${width} ${height}`}>
        {rects.map((r) => {
          if (r.width < 20 || r.height < 16) return null;
          const isOther = !!r.node?.isOther;
          const fill = isOther ? '#64748B' : colors[r.index % colors.length];
          const pct = totalSize > 0 ? (r.size / totalSize) * 100 : 0;
          const clickable = !!(r.node && !isOther && onTileClick);
          const showTitle = r.width >= 44 && r.height >= 24;
          const showSize = r.width >= 52 && r.height >= 40;
          const nodePath = String(r.node?.path || '').toLowerCase();
          const tileDelta = deltaMap && nodePath ? deltaMap[nodePath] : undefined;
          const deltaLabel = tileDelta
            ? `${tileDelta.delta_bytes >= 0 ? '+' : '-'}${(Math.abs(tileDelta.delta_bytes) / 1_048_576).toFixed(0)} MB${typeof tileDelta.percent_change === 'number' ? ` (${tileDelta.percent_change >= 0 ? '+' : ''}${tileDelta.percent_change.toFixed(0)}%)` : ''}`
            : null;
          const handleActivate = () => {
            if (clickable) onTileClick!(r.node);
          };
          const setTooltipFromRect = () => {
            setHovered({
              name: String(r.name || ''),
              size: r.size,
              pct,
              files: r.node?.files,
              hasChildren: !!(r.node?.children?.length),
              delta: tileDelta,
              x: Math.min(Math.max(r.x + r.width / 2, 110), Math.max(110, width - 110)),
              y: Math.max(8, r.y),
            });
          };

          const tileKey = `${r.name}-${r.index}`;
          const isFocused = focusedKey === tileKey;

          return (
            <g
              key={tileKey}
              role={clickable ? 'button' : undefined}
              tabIndex={clickable ? 0 : undefined}
              aria-label={`${r.name}: ${fmtGB(r.size)} (${pct.toFixed(1)}%)${deltaLabel ? ` ${deltaLabel}` : ''}`}
              onClick={handleActivate}
              onKeyDown={(e) => {
                if (clickable && (e.key === 'Enter' || e.key === ' ')) {
                  e.preventDefault();
                  handleActivate();
                }
              }}
              onMouseEnter={setTooltipFromRect}
              onFocus={() => {
                setFocusedKey(tileKey);
                setTooltipFromRect();
              }}
              onBlur={() => {
                setFocusedKey(null);
                setHovered(null);
              }}
              style={{ cursor: clickable ? 'pointer' : 'default' }}
            >
              <rect
                x={r.x}
                y={r.y}
                width={r.width}
                height={r.height}
                rx={2}
                ry={2}
                fill={fill}
                fillOpacity={hovered?.name === r.name || isFocused ? 1 : 0.9}
                stroke={isFocused ? 'var(--atlas-accent, #1D4ED8)' : 'var(--atlas-surface, #FFFFFF)'}
                strokeWidth={isFocused ? 3 : 2}
              />
              {showTitle && (
                <text x={r.x + 8} y={r.y + 18} fill="#FFFFFF" fontSize={11} fontWeight={600}>
                  {String(r.name || '').slice(0, Math.max(3, Math.floor((r.width - 12) / 6.8)))}
                </text>
              )}
              {showSize && (
                <text x={r.x + 8} y={r.y + 34} fill="#FFFFFF" fillOpacity={0.92} fontSize={10}>
                  {fmtGB(r.size)} {r.node?.children?.length ? '▸' : ''}
                </text>
              )}
              {deltaLabel && r.width >= 76 && r.height >= 54 && (
                <text x={r.x + 8} y={r.y + 49} fill="#FEF08A" fontSize={10} fontWeight={600}>
                  {deltaLabel}
                </text>
              )}
            </g>
          );
        })}
      </svg>

      {hovered && (
        <div
          role="tooltip"
          className="pointer-events-none absolute z-20 -translate-x-1/2 rounded-xl border border-slate-200 bg-slate-900/95 px-3 py-2 text-[11px] text-white shadow-lg max-w-[240px]"
          style={{ left: hovered.x, top: Math.max(4, hovered.y - 4) }}
        >
          <div className="font-semibold truncate" dir="ltr">{hovered.name}</div>
          <div className="mt-0.5 flex items-center gap-2.5 text-slate-200 font-mono" dir="ltr">
            <span>{fmtGB(hovered.size)}</span>
            <span>{hovered.pct.toFixed(1)}%</span>
          </div>
          {hovered.files !== undefined && hovered.files > 0 && (
            <div className="text-[10px] text-slate-300">
              {hovered.files.toLocaleString()} {filesLabel}
            </div>
          )}
          {hovered.delta && (
            <div className="text-[10px] font-mono text-amber-300 mt-0.5" dir="ltr">
              Δ {hovered.delta.delta_bytes >= 0 ? '+' : '-'}{(Math.abs(hovered.delta.delta_bytes) / 1_048_576).toFixed(1)} MB
              {typeof hovered.delta.percent_change === 'number' && ` (${hovered.delta.percent_change >= 0 ? '+' : ''}${hovered.delta.percent_change.toFixed(1)}%)`}
            </div>
          )}
          {hovered.hasChildren && (
            <div className="text-[10px] text-blue-300 mt-0.5">{drillDownHint}</div>
          )}
        </div>
      )}
    </div>
  );
}

/* ==================== 6. SUNBURST CHART (#148) ==================== */
interface SunburstArc {
  name: string;
  size: number;
  depth: number;
  d: string;
  fill: string;
  node?: any;
  pct: number;
}

function buildSunburstArcs(
  items: TreemapItem[],
  colors: readonly string[],
  cx: number,
  cy: number,
  rInner: number,
  ringW: number
): SunburstArc[] {
  const valid = items
    .map((d, i) => ({ ...d, size: Math.max(0, Number(d.size) || 0), idx: i }))
    .filter((d) => d.size > 0);
  const total = valid.reduce((s, d) => s + d.size, 0);
  if (total <= 0) return [];

  const polar = (r: number, angle: number) => {
    const rad = ((angle - 90) * Math.PI) / 180;
    return { x: cx + r * Math.cos(rad), y: cy + r * Math.sin(rad) };
  };
  const arcPath = (a0: number, a1: number, r0: number, r1: number) => {
    const end = Math.min(a1, a0 + 359.9);
    const p1 = polar(r1, a0);
    const p2 = polar(r1, end);
    const p3 = polar(r0, end);
    const p4 = polar(r0, a0);
    const large = end - a0 > 180 ? 1 : 0;
    return `M ${p1.x.toFixed(2)} ${p1.y.toFixed(2)} A ${r1} ${r1} 0 ${large} 1 ${p2.x.toFixed(2)} ${p2.y.toFixed(2)} L ${p3.x.toFixed(2)} ${p3.y.toFixed(2)} A ${r0} ${r0} 0 ${large} 0 ${p4.x.toFixed(2)} ${p4.y.toFixed(2)} Z`;
  };

  const out: SunburstArc[] = [];
  let angle = 0;
  for (const item of valid) {
    const sweep = (item.size / total) * 360;
    if (sweep < 1.2) {
      angle += sweep;
      continue;
    }
    const color = colors[item.idx % colors.length];
    out.push({
      name: item.name,
      size: item.size,
      depth: 0,
      d: arcPath(angle, angle + sweep - 0.5, rInner, rInner + ringW),
      fill: color,
      node: item.node,
      pct: (item.size / total) * 100,
    });
    const children: any[] = Array.isArray(item.node?.children)
      ? item.node.children.filter((c: any) => (Number(c.gb || 0) > 0 || Number(c.bytes || 0) > 0)).slice(0, 8)
      : [];
    const childSum = children.reduce(
      (s: number, c: any) => s + (Number(c.gb || 0) > 0 ? Number(c.gb) : Number(c.bytes || 0) / 1_073_741_824),
      0
    );
    if (childSum > 0) {
      let ca = angle;
      for (const ch of children) {
        const val = Number(ch.gb || 0) > 0 ? Number(ch.gb) : Number(ch.bytes || 0) / 1_073_741_824;
        const cSweep = (val / childSum) * sweep;
        if (cSweep >= 1.5) {
          out.push({
            name: String(ch.name || ''),
            size: val,
            depth: 1,
            d: arcPath(ca, ca + cSweep - 0.4, rInner + ringW + 3, rInner + ringW * 2 - 2),
            fill: color,
            node: ch,
            pct: (val / total) * 100,
          });
        }
        ca += cSweep;
      }
    }
    angle += sweep;
  }
  return out;
}

export function SunburstChart({
  data,
  colors,
  onTileClick,
}: {
  data: TreemapItem[];
  colors: readonly string[];
  onTileClick?: (node: any) => void;
}) {
  const [hovered, setHovered] = useState<SunburstArc | null>(null);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);
  const [focusedIdx, setFocusedIdx] = useState<number | null>(null);
  const arcs = useMemo(() => buildSunburstArcs(data, colors, 120, 120, 34, 38), [data, colors]);

  return (
    <div
      className="relative h-full w-full flex items-center justify-center select-none"
      onMouseLeave={() => {
        setHovered(null);
        setHoveredIdx(null);
      }}
    >
      <svg viewBox="0 0 240 240" className="h-full w-full max-w-[260px]">
        {arcs.map((a, idx) => {
          const clickable = !!(a.node && onTileClick);
          const isFocused = focusedIdx === idx;
          const isActive = hoveredIdx === idx || isFocused;
          return (
            <path
              key={`${a.depth}-${a.name}-${idx}`}
              d={a.d}
              fill={a.fill}
              fillOpacity={isActive ? 1 : a.depth === 0 ? 0.9 : 0.65}
              stroke={isFocused ? 'var(--atlas-accent, #1D4ED8)' : 'var(--atlas-surface, #FFFFFF)'}
              strokeWidth={isActive ? 2.5 : 1.5}
              className="transition-opacity duration-150"
              role={clickable ? 'button' : undefined}
              tabIndex={clickable ? 0 : undefined}
              aria-label={`${a.name}: ${fmtGB(a.size)} (${a.pct.toFixed(1)}%)`}
              onClick={() => clickable && onTileClick!(a.node)}
              onKeyDown={(e) => {
                if (clickable && (e.key === 'Enter' || e.key === ' ')) {
                  e.preventDefault();
                  onTileClick!(a.node);
                }
              }}
              onMouseEnter={() => {
                setHovered(a);
                setHoveredIdx(idx);
              }}
              onFocus={() => {
                setHovered(a);
                setFocusedIdx(idx);
              }}
              onBlur={() => {
                setHovered(null);
                setFocusedIdx(null);
              }}
              style={{ cursor: clickable ? 'pointer' : 'default' }}
            />
          );
        })}
      </svg>
      {hovered && (
        <div role="tooltip" className="pointer-events-none absolute top-2 inset-x-0 mx-auto w-fit max-w-[220px] rounded-xl bg-slate-900/95 px-3 py-1.5 text-[11px] text-white shadow-lg">
          <div className="font-semibold truncate" dir="ltr">{hovered.name}</div>
          <div className="font-mono text-slate-200 flex items-center gap-2" dir="ltr"><span>{fmtGB(hovered.size)}</span><span>{hovered.pct.toFixed(1)}%</span></div>
        </div>
      )}
    </div>
  );
}

/* ==================== 7. ICICLE CHART (#148) ==================== */
interface IcicleRect {
  name: string;
  size: number;
  x: number;
  y: number;
  w: number;
  h: number;
  fill: string;
  node?: any;
  pct: number;
}

export function IcicleChart({
  data,
  colors,
  onTileClick,
}: {
  data: TreemapItem[];
  colors: readonly string[];
  onTileClick?: (node: any) => void;
}) {
  const { ref, width, height } = useContainerSize(800, 260);
  const [hovered, setHovered] = useState<IcicleRect | null>(null);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);
  const [focusedIdx, setFocusedIdx] = useState<number | null>(null);

  const rects = useMemo<IcicleRect[]>(() => {
    const valid = data
      .map((d, i) => ({ ...d, size: Math.max(0, Number(d.size) || 0), idx: i }))
      .filter((d) => d.size > 0);
    const total = valid.reduce((s, d) => s + d.size, 0);
    if (total <= 0 || width <= 0 || height <= 0) return [];
    const bandH = Math.floor(height / 2);
    const out: IcicleRect[] = [];
    let x = 0;
    for (const item of valid) {
      const w = (item.size / total) * width;
      const fill = colors[item.idx % colors.length];
      out.push({ name: item.name, size: item.size, x, y: 0, w, h: bandH - 2, fill, node: item.node, pct: (item.size / total) * 100 });
      const children: any[] = Array.isArray(item.node?.children)
        ? item.node.children.filter((c: any) => (Number(c.gb || 0) > 0 || Number(c.bytes || 0) > 0)).slice(0, 8)
        : [];
      const childSum = children.reduce(
        (s: number, c: any) => s + (Number(c.gb || 0) > 0 ? Number(c.gb) : Number(c.bytes || 0) / 1_073_741_824),
        0
      );
      if (childSum > 0) {
        let cx = x;
        for (const ch of children) {
          const val = Number(ch.gb || 0) > 0 ? Number(ch.gb) : Number(ch.bytes || 0) / 1_073_741_824;
          const cw = (val / childSum) * w;
          if (cw >= 3) {
            out.push({ name: String(ch.name || ''), size: val, x: cx, y: bandH, w: cw, h: height - bandH, fill, node: ch, pct: (val / total) * 100 });
          }
          cx += cw;
        }
      }
      x += w;
    }
    return out;
  }, [data, colors, width, height]);

  return (
    <div
      ref={ref}
      className="relative h-full w-full select-none"
      onMouseLeave={() => {
        setHovered(null);
        setHoveredIdx(null);
      }}
    >
      <svg width="100%" height="100%" viewBox={`0 0 ${width} ${height}`}>
        {rects.map((r, idx) => {
          if (r.w < 2) return null;
          const clickable = !!(r.node && onTileClick);
          const isFocused = focusedIdx === idx;
          const isActive = hoveredIdx === idx || isFocused;
          return (
            <g
              key={`${r.y}-${r.name}-${idx}`}
              role={clickable ? 'button' : undefined}
              tabIndex={clickable ? 0 : undefined}
              aria-label={`${r.name}: ${fmtGB(r.size)} (${r.pct.toFixed(1)}%)`}
              onClick={() => clickable && onTileClick!(r.node)}
              onKeyDown={(e) => {
                if (clickable && (e.key === 'Enter' || e.key === ' ')) {
                  e.preventDefault();
                  onTileClick!(r.node);
                }
              }}
              onMouseEnter={() => {
                setHovered(r);
                setHoveredIdx(idx);
              }}
              onFocus={() => {
                setHovered(r);
                setFocusedIdx(idx);
              }}
              onBlur={() => {
                setHovered(null);
                setFocusedIdx(null);
              }}
              style={{ cursor: clickable ? 'pointer' : 'default' }}
            >
              <rect
                x={r.x}
                y={r.y}
                width={Math.max(1, r.w - 1)}
                height={Math.max(1, r.h - 1)}
                rx={4}
                fill={r.fill}
                fillOpacity={isActive ? 1 : r.y === 0 ? 0.9 : 0.65}
                stroke={isFocused ? 'var(--atlas-accent, #1D4ED8)' : 'var(--atlas-surface, #FFFFFF)'}
                strokeWidth={isActive ? 2.5 : 1.5}
                className="transition-opacity duration-150"
              />
              {r.w >= 48 && (
                <text x={r.x + 6} y={r.y + 18} fill="#FFFFFF" fontSize={11} fontWeight={600}>
                  {r.name.slice(0, Math.max(3, Math.floor((r.w - 10) / 6.8)))}
                </text>
              )}
              {r.w >= 58 && r.h >= 42 && (
                <text x={r.x + 6} y={r.y + 34} fill="#FFFFFF" fillOpacity={0.9} fontSize={10}>
                  {fmtGB(r.size)}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      {hovered && (
        <div role="tooltip" className="pointer-events-none absolute top-2 end-2 z-20 rounded-xl bg-slate-900/95 px-3 py-1.5 text-[11px] text-white shadow-lg max-w-[220px]">
          <div className="font-semibold truncate" dir="ltr">{hovered.name}</div>
          <div className="font-mono text-slate-200 flex items-center gap-2" dir="ltr"><span>{fmtGB(hovered.size)}</span><span>{hovered.pct.toFixed(1)}%</span></div>
        </div>
      )}
    </div>
  );
}

/* ==================== 8. FLAME GRAPH CHART ==================== */
interface FlameRect {
  name: string;
  size: number;
  x: number;
  y: number;
  w: number;
  h: number;
  depth: number;
  fill: string;
  node?: any;
  pct: number;
}

export function FlameGraphChart({
  data,
  colors,
  onTileClick,
  rootLabel = 'Root',
}: {
  data: TreemapItem[];
  colors: readonly string[];
  onTileClick?: (node: any) => void;
  rootLabel?: string;
}) {
  const { ref, width, height } = useContainerSize(800, 260);
  const [hovered, setHovered] = useState<FlameRect | null>(null);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);
  const [focusedIdx, setFocusedIdx] = useState<number | null>(null);

  const rects = useMemo<FlameRect[]>(() => {
    const valid = data
      .map((d, i) => ({ ...d, size: Math.max(0, Number(d.size) || 0), idx: i }))
      .filter((d) => d.size > 0);
    const total = valid.reduce((s, d) => s + d.size, 0);
    if (total <= 0 || width <= 0 || height <= 0) return [];

    // Determine up to 3 levels (root band at bottom, top-level items, children)
    const hasChildren = valid.some(
      (item) => Array.isArray(item.node?.children) && item.node.children.length > 0
    );
    const rows = hasChildren ? 3 : 2;
    const bandH = Math.floor(height / rows);
    const out: FlameRect[] = [
      {
        name: rootLabel,
        size: total,
        x: 0,
        y: height - bandH,
        w: width,
        h: bandH - 2,
        depth: 0,
        fill: '#334155',
        pct: 100,
      },
    ];

    let x = 0;
    for (const item of valid) {
      const w = (item.size / total) * width;
      const fill = colors[item.idx % colors.length];
      out.push({
        name: item.name,
        size: item.size,
        x,
        y: height - bandH * 2,
        w,
        h: bandH - 2,
        depth: 1,
        fill,
        node: item.node,
        pct: (item.size / total) * 100,
      });

      if (hasChildren) {
        const children: any[] = Array.isArray(item.node?.children)
          ? item.node.children
              .filter((c: any) => Number(c.gb || 0) > 0 || Number(c.bytes || 0) > 0)
              .slice(0, 10)
          : [];
        const childSum = children.reduce(
          (s: number, c: any) =>
            s + (Number(c.gb || 0) > 0 ? Number(c.gb) : Number(c.bytes || 0) / 1_073_741_824),
          0
        );
        if (childSum > 0) {
          let cx = x;
          for (const ch of children) {
            const val = Number(ch.gb || 0) > 0 ? Number(ch.gb) : Number(ch.bytes || 0) / 1_073_741_824;
            const cw = (val / childSum) * w;
            if (cw >= 3) {
              out.push({
                name: String(ch.name || ''),
                size: val,
                x: cx,
                y: height - bandH * 3,
                w: cw,
                h: bandH - 2,
                depth: 2,
                fill,
                node: ch,
                pct: (val / total) * 100,
              });
            }
            cx += cw;
          }
        }
      }
      x += w;
    }
    return out;
  }, [data, colors, width, height, rootLabel]);

  return (
    <div
      ref={ref}
      className="relative h-full w-full select-none"
      onMouseLeave={() => {
        setHovered(null);
        setHoveredIdx(null);
      }}
    >
      <svg width="100%" height="100%" viewBox={`0 0 ${width} ${height}`}>
        {rects.map((r, idx) => {
          if (r.w < 2) return null;
          const clickable = !!(r.node && onTileClick);
          const isFocused = focusedIdx === idx;
          const isActive = hoveredIdx === idx || isFocused;
          return (
            <g
              key={`${r.depth}-${r.name}-${idx}`}
              role={clickable ? 'button' : undefined}
              tabIndex={clickable ? 0 : undefined}
              aria-label={`${r.name}: ${fmtGB(r.size)} (${r.pct.toFixed(1)}%)`}
              onClick={() => clickable && onTileClick!(r.node)}
              onKeyDown={(e) => {
                if (clickable && (e.key === 'Enter' || e.key === ' ')) {
                  e.preventDefault();
                  onTileClick!(r.node);
                }
              }}
              onMouseEnter={() => {
                setHovered(r);
                setHoveredIdx(idx);
              }}
              onFocus={() => {
                setHovered(r);
                setFocusedIdx(idx);
              }}
              onBlur={() => {
                setHovered(null);
                setFocusedIdx(null);
              }}
              style={{ cursor: clickable ? 'pointer' : 'default' }}
            >
              <rect
                x={r.x}
                y={r.y}
                width={Math.max(1, r.w - 1)}
                height={Math.max(1, r.h - 1)}
                rx={3}
                fill={r.fill}
                fillOpacity={isActive ? 1 : r.depth === 0 ? 0.92 : r.depth === 1 ? 0.86 : 0.68}
                stroke={isFocused ? 'var(--atlas-accent, #1D4ED8)' : 'var(--atlas-surface, #FFFFFF)'}
                strokeWidth={isActive ? 2 : 1}
                className="transition-opacity duration-150"
              />
              {r.w >= 48 && r.h >= 24 && (
                <text x={r.x + 6} y={r.y + Math.min(20, r.h / 2 + 4)} fill="#FFFFFF" fontSize={11} fontWeight={600}>
                  {r.name.slice(0, Math.max(3, Math.floor((r.w - 10) / 6.8)))}
                </text>
              )}
              {r.w >= 72 && r.h >= 46 && (
                <text x={r.x + 6} y={r.y + Math.min(36, r.h / 2 + 18)} fill="#FFFFFF" fillOpacity={0.9} fontSize={10}>
                  {fmtGB(r.size)}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      {hovered && (
        <div role="tooltip" className="pointer-events-none absolute top-2 end-2 z-20 rounded-xl bg-slate-900/95 px-3 py-1.5 text-[11px] text-white shadow-lg max-w-[240px]">
          <div className="font-semibold truncate" dir="ltr">{hovered.name}</div>
          <div className="font-mono text-slate-200 tabular-nums flex items-center gap-2" dir="ltr"><span>{fmtGB(hovered.size)}</span><span>{hovered.pct.toFixed(1)}%</span></div>
        </div>
      )}
    </div>
  );
}
