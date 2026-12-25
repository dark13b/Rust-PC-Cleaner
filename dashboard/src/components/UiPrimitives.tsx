import React, { useEffect, useRef, useState } from 'react';
import { Check, ChevronRight, Copy, FolderOpen, Star, AlertTriangle, Info, BarChart2, Table2 } from 'lucide-react';
import { ChartPaletteId, RiskTier, copyToClipboard, normalizeRiskTier, openLocalFolder } from '../types';
import { useI18n } from '../i18n';
import { IconSwap, Tooltip, usePulseOnChange } from './UxPrimitives';
import { useSlidingPill } from './SlidingPillGroup';

export const CHART_PALETTES: Record<ChartPaletteId, readonly string[]> = {
  default: ['#2563EB', '#0D9488', '#F43F5E', '#D97706', '#0284C7', '#475569', '#FB7185', '#64748B'],
  // Okabe-Ito colorblind-safe qualitative palette
  'okabe-ito': ['#0072B2', '#E69F00', '#009E73', '#D55E00', '#CC79A7', '#56B4E9', '#F0E442', '#332288'],
  // Viridis perceptually uniform sequential palette
  viridis: ['#440154', '#46327E', '#365C8D', '#277F8E', '#1FA187', '#4AC16D', '#A0DA39', '#FDE725'],
  // Cividis colorblind-optimized sequential palette
  cividis: ['#00224E', '#123570', '#3B496C', '#575D6D', '#707173', '#8A8678', '#A59C74', '#FDEA45'],
};

export const CHART_COLORS = CHART_PALETTES.default;

export function getChartPalette(palette?: ChartPaletteId): readonly string[] {
  if (palette && palette in CHART_PALETTES) {
    return CHART_PALETTES[palette];
  }
  return CHART_PALETTES.default;
}

export function InfoTooltip({
  text,
  label,
  className = '',
}: {
  text: string;
  label?: string;
  className?: string;
}) {
  if (!text) return null;
  return (
    <Tooltip content={text}>
      <span
        tabIndex={0}
        role="img"
        aria-label={label ?? text}
        className={`inline-flex items-center justify-center rounded-full p-0.5 text-slate-400 hover:text-slate-700 focus-visible:text-blue-700 cursor-help shrink-0 ${className}`}
      >
        <Info className="h-3.5 w-3.5" aria-hidden="true" />
      </span>
    </Tooltip>
  );
}

export function RowChevron({ className = '' }: { className?: string }) {
  return (
    <ChevronRight
      className={`h-4 w-4 shrink-0 text-slate-400 rtl:rotate-180 ${className}`}
      aria-hidden="true"
    />
  );
}

export function SplitPane({
  master,
  inspector,
  hasSelection = true,
  className = '',
}: {
  master: React.ReactNode;
  inspector: React.ReactNode;
  hasSelection?: boolean;
  className?: string;
}) {
  return (
    <div
      className={`grid grid-cols-1 gap-6 items-start lg:grid-cols-[minmax(0,1.35fr)_minmax(20rem,1fr)] ${className}`}
    >
      <div className="min-w-0">{master}</div>
      {hasSelection && (
        <aside
          aria-label="Details"
          className="atlas-scroll-pane min-w-0 border-t border-[#E6E4DF] pt-5 lg:sticky lg:top-20 lg:max-h-[calc(100dvh-6rem)] lg:overflow-y-auto lg:border-t-0 lg:border-s lg:pt-0 lg:ps-6"
        >
          {inspector}
        </aside>
      )}
    </div>
  );
}

export function BentoCard({
  title,
  subtitle,
  action,
  className = '',
  children,
}: {
  title?: string;
  subtitle?: string;
  action?: React.ReactNode;
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <div
      className={`bento-card relative ${className.includes('overflow-visible') ? '' : 'overflow-hidden'} p-5 ${className}`}
    >
      <div className="relative z-10">
        {(title || action) && (
          <div className="card-heading mb-4 flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0 flex-1 basis-56 flex items-center gap-1.5">
              {title && <h2 className="text-base font-semibold tracking-tight text-slate-900">{title}</h2>}
              {subtitle && <InfoTooltip text={subtitle} label={title ? `${title}: ${subtitle}` : subtitle} />}
            </div>
            {action && <div className="card-tools max-w-full min-w-0">{action}</div>}
          </div>
        )}
        {children}
      </div>
    </div>
  );
}

export function Badge({
  children,
  tone = 'neutral',
}: {
  children: React.ReactNode;
  tone?: 'blue' | 'violet' | 'coral' | 'amber' | 'neutral';
}) {
  const styles: Record<string, string> = {
    blue: 'bg-blue-50 text-blue-700 border-blue-200/80',
    violet: 'bg-slate-100 text-slate-700 border-slate-300/80',
    coral: 'bg-rose-50 text-rose-700 border-rose-200/80',
    amber: 'bg-amber-50 text-amber-800 border-amber-200/80',
    neutral: 'bg-slate-100 text-slate-700 border-slate-200/80',
  };
  return (
    <span className={`inline-flex items-center gap-1 rounded-full border px-2.5 py-0.5 text-[11px] font-medium ${styles[tone]}`}>
      {children}
    </span>
  );
}

export function severityTone(sev?: string): 'coral' | 'amber' | 'blue' | 'violet' | 'neutral' {
  const s = (sev || '').toLowerCase();
  if (s.includes('critical') || s.includes('high') || s.includes('dirty') || s.includes('missing') || s === 'advanced') return 'coral';
  if (s.includes('medium') || s.includes('moderate') || s.includes('review') || s.includes('warn') || s.includes('archive')) return 'amber';
  if (s.includes('protected')) return 'violet';
  if (s.includes('low') || s.includes('safe') || s.includes('active') || s.includes('healthy')) return 'blue';
  return 'neutral';
}

export function RiskBadge({ risk }: { risk?: string | null }) {
  const { t } = useI18n();
  const tier: RiskTier = normalizeRiskTier(risk);
  if (tier === 'safe') return null;
  const tone = tier === 'advanced' ? 'coral' : 'amber';
  const label = tier === 'advanced' ? t('risk.advanced') : t('risk.moderate');
  return <Badge tone={tone}>{label}</Badge>;
}

export function ChartTableToggle({
  mode,
  onChange,
}: {
  mode: 'chart' | 'table';
  onChange: (next: 'chart' | 'table') => void;
}) {
  const { t } = useI18n();
  const groupRef = useRef<HTMLDivElement>(null);
  const pillRef = useRef<HTMLSpanElement>(null);
  useSlidingPill(groupRef, pillRef, '[aria-pressed="true"]', mode);

  return (
    <div
      ref={groupRef}
      role="group"
      aria-label={t('a11y.chartFallbackToggle')}
      className="chart-switch atlas-toggle-track relative inline-flex max-w-full items-stretch bg-slate-100 text-xs"
    >
      <span
        ref={pillRef}
        aria-hidden="true"
        className="atlas-sliding-pill atlas-toggle-pill bg-white shadow-2xs"
      />
      <button
        type="button"
        onClick={() => onChange('chart')}
        aria-pressed={mode === 'chart'}
        className={`relative z-10 atlas-toggle-pill inline-flex items-center gap-1 px-2.5 py-1 font-medium transition-colors cursor-pointer ${
          mode === 'chart' ? 'text-slate-900' : 'text-slate-600 hover:text-slate-900'
        }`}
      >
        <BarChart2 className="h-3 w-3" aria-hidden="true" />
        {t('a11y.viewChart')}
      </button>
      <button
        type="button"
        onClick={() => onChange('table')}
        aria-pressed={mode === 'table'}
        className={`relative z-10 atlas-toggle-pill inline-flex items-center gap-1 px-2.5 py-1 font-medium transition-colors cursor-pointer ${
          mode === 'table' ? 'text-slate-900' : 'text-slate-600 hover:text-slate-900'
        }`}
      >
        <Table2 className="h-3 w-3" aria-hidden="true" />
        {t('a11y.viewTable')}
      </button>
    </div>
  );
}

export function ScoreRing({ score, label, size = 96 }: { score: number; label: string; size?: number }) {
  const stroke = 8;
  const r = (size - stroke) / 2;
  const circ = 2 * Math.PI * r;
  const pct = Math.max(0, Math.min(100, score));
  const offset = circ - (pct / 100) * circ;
  const color = pct >= 80 ? '#1D4ED8' : pct >= 60 ? '#0284C7' : pct >= 45 ? '#D97706' : '#E11D48';

  return (
    <div className="flex flex-col items-center gap-1.5">
      <div className="relative" style={{ width: size, height: size }}>
        <svg width={size} height={size} className="-rotate-90" aria-hidden="true">
          <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke="#F1EFEA" strokeWidth={stroke} />
          <circle
            cx={size / 2}
            cy={size / 2}
            r={r}
            fill="none"
            stroke={color}
            strokeWidth={stroke}
            strokeDasharray={circ}
            strokeDashoffset={offset}
            strokeLinecap="round"
            style={{ transition: 'stroke-dashoffset 600ms ease' }}
          />
        </svg>
        <div className="absolute inset-0 flex flex-col items-center justify-center" dir="ltr">
          <span className="text-xl font-bold tracking-tight text-slate-900">
            {Math.round(pct)}
          </span>
          <span className="text-[10px] font-medium text-slate-400" dir="ltr">/100</span>
        </div>
      </div>
      <span className="text-xs font-medium text-slate-600 text-center">{label}</span>
    </div>
  );
}

export function FreshnessBar(_props: { timestamp?: string; note?: string }) {
  return null;
}

export function PathActions({
  path,
  favorites,
  onToggleFavorite,
}: {
  path: string;
  favorites: string[];
  onToggleFavorite: (p: string) => void;
}) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  const isFav = favorites.includes(path);
  const favPulse = usePulseOnChange(isFav);

  useEffect(() => () => {
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
  }, []);

  return (
    <div className="path-actions inline-flex flex-wrap items-center gap-1">
      <Tooltip content={copied ? t('common.copied') : t('common.copyPath')}>
        <button
          type="button"
          onClick={async (e) => {
            e.stopPropagation();
            const ok = await copyToClipboard(path);
            setError(ok ? null : t('app.copyFailed'));
            setCopied(ok);
            if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
            copyTimerRef.current = window.setTimeout(() => {
              copyTimerRef.current = null;
              setCopied(false);
            }, 1500);
          }}
          aria-label={copied ? t('common.copied') : t('common.copyPath')}
          className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-700 transition-colors cursor-pointer"
        >
          <IconSwap activeKey={copied}>
            {copied ? <Check className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" /> : <Copy className="h-3.5 w-3.5" aria-hidden="true" />}
          </IconSwap>
        </button>
      </Tooltip>
      <Tooltip content={t('common.openFolder')}>
        <button
          type="button"
          onClick={async (e) => {
            e.stopPropagation();
            setError(await openLocalFolder(path) ? null : t('app.openFailed'));
          }}
          aria-label={t('common.openFolder')}
          className="rounded-lg p-1.5 text-slate-500 hover:bg-blue-50 hover:text-blue-600 transition-colors cursor-pointer"
        >
          <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      </Tooltip>
      <Tooltip content={t('common.pinFavorite')}>
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            onToggleFavorite(path);
          }}
          aria-label={t('common.pinFavorite')}
          aria-pressed={isFav}
          className={`rounded-lg p-1.5 transition-colors cursor-pointer ${favPulse} ${
            isFav ? 'text-amber-600 bg-amber-50' : 'text-slate-500 hover:bg-amber-50 hover:text-amber-600'
          }`}
        >
          <IconSwap activeKey={isFav}>
            <Star className={`h-3.5 w-3.5 ${isFav ? 'fill-amber-400' : ''}`} aria-hidden="true" />
          </IconSwap>
        </button>
      </Tooltip>
      {error && <span role="alert" className="w-full max-w-48 text-start text-xs text-rose-700">{error}</span>}
    </div>
  );
}

export function LimitationsBox({ items }: { items?: string[] }) {
  const { t } = useI18n();
  if (!items || !items.length) return null;
  return (
    <div className="mt-4 rounded-2xl border border-amber-200/80 bg-amber-50/60 p-4">
      <div className="flex items-center gap-2 text-xs font-semibold text-amber-900 mb-2">
        <AlertTriangle className="h-4 w-4 text-amber-600 shrink-0" aria-hidden="true" />
        <span>{t('common.limitationsTitle')}</span>
      </div>
      <ul className="space-y-1 text-xs text-amber-900/85 list-disc ps-5">
        {items.map((lim, i) => (
          <li key={i}>{lim}</li>
        ))}
      </ul>
    </div>
  );
}
