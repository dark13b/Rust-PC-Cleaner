import React, { useState } from 'react';
import { motion } from 'framer-motion';
import { Check, Copy, FolderOpen, Star, Clock, AlertTriangle, Info, BarChart2, Table2 } from 'lucide-react';
import { ChartPaletteId, RiskTier, copyToClipboard, fmtTime, normalizeRiskTier, openLocalFolder } from '../types';
import { useI18n } from '../i18n';
import { AnimatedNumber } from './DesignSpells';

export const CHART_PALETTES: Record<ChartPaletteId, readonly string[]> = {
  default: ['#3B82F6', '#7C3AED', '#F43F5E', '#F59E0B', '#0EA5E9', '#6366F1', '#FB7185', '#94A3B8'],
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
  const [spot, setSpot] = useState<{ x: number; y: number; show: boolean }>({ x: 0, y: 0, show: false });

  return (
    <motion.div
      initial={{ opacity: 0, y: 12 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ type: 'spring', stiffness: 320, damping: 28 }}
      onMouseMove={(e) => {
        const r = e.currentTarget.getBoundingClientRect();
        setSpot({ x: e.clientX - r.left, y: e.clientY - r.top, show: true });
      }}
      onMouseLeave={() => setSpot((s) => ({ ...s, show: false }))}
      className={`bento-card relative ${className.includes('overflow-visible') ? '' : 'overflow-hidden'} p-5 ${className}`}
    >
      {spot.show && (
        <div
          className="pointer-events-none absolute -inset-px rounded-[1.25rem] transition-opacity duration-300"
          style={{
            background: `radial-gradient(280px circle at ${spot.x}px ${spot.y}px, rgba(59, 130, 246, 0.065), transparent 70%)`,
          }}
        />
      )}
      <div className="relative z-10">
        {(title || action) && (
          <div className="mb-4 flex items-start justify-between gap-3">
            <div>
              {title && <h3 className="text-[15px] font-semibold tracking-tight text-slate-900">{title}</h3>}
              {subtitle && <p className="mt-0.5 text-xs text-slate-500">{subtitle}</p>}
            </div>
            {action && <div className="shrink-0">{action}</div>}
          </div>
        )}
        {children}
      </div>
    </motion.div>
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
    violet: 'bg-violet-50 text-violet-700 border-violet-200/80',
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
  const tone = tier === 'safe' ? 'blue' : tier === 'advanced' ? 'coral' : 'amber';
  const label = tier === 'safe' ? t('risk.safe') : tier === 'advanced' ? t('risk.advanced') : t('risk.moderate');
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
  return (
    <div
      role="group"
      aria-label={t('a11y.chartFallbackToggle')}
      className="inline-flex items-center rounded-xl border border-slate-200 bg-white p-0.5 text-[11px]"
    >
      <button
        type="button"
        onClick={() => onChange('chart')}
        aria-pressed={mode === 'chart'}
        className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition cursor-pointer ${
          mode === 'chart' ? 'bg-blue-600 text-white' : 'text-slate-600 hover:text-slate-900'
        }`}
      >
        <BarChart2 className="h-3 w-3" aria-hidden="true" />
        {t('a11y.viewChart')}
      </button>
      <button
        type="button"
        onClick={() => onChange('table')}
        aria-pressed={mode === 'table'}
        className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition cursor-pointer ${
          mode === 'table' ? 'bg-blue-600 text-white' : 'text-slate-600 hover:text-slate-900'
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
  const color = pct >= 80 ? '#3B82F6' : pct >= 60 ? '#7C3AED' : pct >= 45 ? '#F59E0B' : '#F43F5E';

  return (
    <div className="flex flex-col items-center gap-1.5">
      <div className="relative" style={{ width: size, height: size }}>
        <svg width={size} height={size} className="-rotate-90">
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
        <div className="absolute inset-0 flex flex-col items-center justify-center">
          <span className="text-xl font-bold tracking-tight text-slate-900">
            <AnimatedNumber value={pct} />
          </span>
          <span className="text-[10px] font-medium text-slate-400">/100</span>
        </div>
      </div>
      <span className="text-xs font-medium text-slate-600 text-center">{label}</span>
    </div>
  );
}

export function FreshnessBar({ timestamp, note }: { timestamp?: string; note?: string }) {
  const { t } = useI18n();
  return (
    <div className="mb-4 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-slate-200/70 bg-white px-3.5 py-2 text-xs text-slate-500">
      <div className="flex items-center gap-2">
        <Clock className="h-3.5 w-3.5 text-blue-500 shrink-0" />
        <span>{t('common.snapshotMeasured')} <strong className="font-medium text-slate-700" dir="ltr">{fmtTime(timestamp)}</strong></span>
      </div>
      {note && (
        <div className="flex items-center gap-1.5 text-slate-500">
          <Info className="h-3.5 w-3.5 text-violet-500 shrink-0" />
          <span>{note}</span>
        </div>
      )}
    </div>
  );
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
  const isFav = favorites.includes(path);

  return (
    <div className="inline-flex items-center gap-1">
      <button
        type="button"
        onClick={async (e) => {
          e.stopPropagation();
          await copyToClipboard(path);
          setCopied(true);
          setTimeout(() => setCopied(false), 1500);
        }}
        title={copied ? t('common.copied') : t('common.copyPath')}
        aria-label={copied ? t('common.copied') : t('common.copyPath')}
        className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-700 transition-colors cursor-pointer"
      >
        {copied ? <Check className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" /> : <Copy className="h-3.5 w-3.5" aria-hidden="true" />}
      </button>
      <button
        type="button"
        onClick={(e) => {
          e.stopPropagation();
          openLocalFolder(path);
        }}
        title={t('common.openFolder')}
        aria-label={t('common.openFolder')}
        className="rounded-lg p-1.5 text-slate-500 hover:bg-blue-50 hover:text-blue-600 transition-colors cursor-pointer"
      >
        <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
      </button>
      <button
        type="button"
        onClick={(e) => {
          e.stopPropagation();
          onToggleFavorite(path);
        }}
        title={t('common.pinFavorite')}
        aria-label={t('common.pinFavorite')}
        aria-pressed={isFav}
        className={`rounded-lg p-1.5 transition-colors cursor-pointer ${
          isFav ? 'text-amber-600 bg-amber-50' : 'text-slate-500 hover:bg-amber-50 hover:text-amber-600'
        }`}
      >
        <Star className={`h-3.5 w-3.5 ${isFav ? 'fill-amber-400' : ''}`} aria-hidden="true" />
      </button>
    </div>
  );
}

export function LimitationsBox({ items }: { items?: string[] }) {
  const { t } = useI18n();
  if (!items || !items.length) return null;
  return (
    <div className="mt-4 rounded-2xl border border-amber-200/80 bg-amber-50/60 p-4">
      <div className="flex items-center gap-2 text-xs font-semibold text-amber-900 mb-2">
        <AlertTriangle className="h-4 w-4 text-amber-600 shrink-0" />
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
