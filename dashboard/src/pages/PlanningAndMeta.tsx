import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Reorder } from 'framer-motion';
import { HorizontalBarChart } from '../components/Charts';
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  ChevronRight,
  Download,
  GripVertical,
  Monitor,
  Moon,
  Plus,
  RefreshCw,
  RotateCcw,
  ShieldCheck,
  SlidersHorizontal,
  Sun,
  Trash2,
  Upload,
} from 'lucide-react';
import { apiFetch } from '../api';
import {
  AtlasSettings,
  ChartPaletteId,
  CommonProps,
  DEFAULT_ATLAS_SETTINGS,
  RiskTier,
  ThemeMode,
  exportCSV,
  exportJSON,
  fmtGB,
  fmtTime,
  normalizeRiskTier,
  sanitizePortablePolicyForExport,
  validatePortablePolicyBeforeImport,
} from '../types';
import { formatActionableError, isValidLang, useI18n } from '../i18n';
import { Badge, CHART_PALETTES, ChartTableToggle, PathActions, RiskBadge } from '../components/UiPrimitives';
import { DeleteCollapse, useErrorShake, usePulseOnChange } from '../components/UxPrimitives';
import { ProfileTomlCard } from '../components/Phase5CorePanels';
import { ContextMenuLockInspectorRow } from '../components/Phase5SystemPanels';
import { exportAuditReport } from '../utils/exportReport';
import { LanguageSelector } from '../components/LanguageSelector';

function readUrlParam(key: string): string | null {
  if (typeof window === 'undefined') return null;
  return new URLSearchParams(window.location.search).get(key);
}

function writeUrlParam(key: string, value: string | null, defaultValue?: string) {
  if (typeof window === 'undefined') return;
  const url = new URL(window.location.href);
  if (!value || value === defaultValue) {
    url.searchParams.delete(key);
  } else {
    url.searchParams.set(key, value);
  }
  window.history.replaceState({}, '', `${url.pathname}${url.search}${url.hash}`);
}

function SectionShell({
  title,
  summary,
  action,
  children,
}: {
  title: string;
  summary?: React.ReactNode;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="rounded-xl border border-slate-200/80 bg-white px-5 py-4 min-w-0">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0">
          <h2 className="text-sm font-semibold text-slate-900">{title}</h2>
          {summary && <div className="mt-0.5 text-xs text-slate-600">{summary}</div>}
        </div>
        {action && <div className="flex flex-wrap items-center gap-2">{action}</div>}
      </div>
      {children}
    </section>
  );
}

/* ==================== 15. CLEANUP PLANNER ==================== */
const RISK_VALUES: readonly ('All' | RiskTier)[] = ['All', 'safe', 'moderate', 'advanced'];
const CONF_VALUES: readonly string[] = ['All', 'High', 'Medium'];

export function CleanupPlannerPage({ bundle, settings, onRequestRecycle, onNavigate, onTriggerRescan }: CommonProps) {
  const { t } = useI18n();
  const plan = bundle.cleanup_plan || {};
  const actions = plan.actions || [];
  const storageSum = bundle.storage?.summary || {};
  const [simView, setSimView] = useState<'chart' | 'table'>('chart');
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [limit, setLimit] = useState(15);

  // Only `safe` items are preselected by default.
  const [selected, setSelected] = useState<Record<string, boolean>>(() => {
    const init: Record<string, boolean> = {};
    actions.forEach((a: any) => {
      if (normalizeRiskTier(a.risk || a.risk_tier) === 'safe') init[a.id] = true;
    });
    return init;
  });

  const [riskFilter, setRiskFilter] = useState<'All' | RiskTier>(() => {
    const raw = readUrlParam('risk');
    return RISK_VALUES.includes(raw as 'All' | RiskTier) ? (raw as 'All' | RiskTier) : 'All';
  });
  const [confFilter, setConfFilter] = useState<string>(() => {
    const raw = readUrlParam('conf');
    return raw && CONF_VALUES.includes(raw) ? raw : 'All';
  });

  const updateRiskFilter = (next: 'All' | RiskTier) => {
    setRiskFilter(next);
    setLimit(15);
    writeUrlParam('risk', next, 'All');
  };

  const updateConfFilter = (next: string) => {
    setConfFilter(next);
    setLimit(15);
    writeUrlParam('conf', next, 'All');
  };

  const categories: string[] = useMemo(() => {
    const set = new Set<string>();
    actions.forEach((a: any) => set.add(a.category || 'General'));
    return Array.from(set);
  }, [actions]);

  const toggleCategory = (cat: string) => {
    const inCat = actions.filter((a: any) => (a.category || 'General') === cat);
    const allSel = inCat.length > 0 && inCat.every((a: any) => !!selected[a.id]);
    const next = { ...selected };
    inCat.forEach((a: any) => {
      next[a.id] = !allSel;
    });
    setSelected(next);
  };

  const selectSafeOnly = () => {
    const next: Record<string, boolean> = {};
    actions.forEach((a: any) => {
      if (normalizeRiskTier(a.risk || a.risk_tier) === 'safe') next[a.id] = true;
    });
    setSelected(next);
  };

  const filtered = actions.filter((a: any) => {
    const tier = normalizeRiskTier(a.risk || a.risk_tier);
    if (riskFilter !== 'All' && tier !== riskFilter) return false;
    if (confFilter !== 'All' && a.confidence !== confFilter) return false;
    return true;
  });
  const visible = filtered.slice(0, limit);

  const selectedActions = useMemo(
    () => actions.filter((a: any) => selected[a.id]),
    [actions, selected]
  );
  const plannerPulse = usePulseOnChange(selectedActions.length);

  const selectedActionPaths = useMemo(() => {
    const out: string[] = [];
    for (const a of selectedActions) {
      const list = a.paths || a.target_paths || a.sample_paths || (a.path ? [a.path] : []);
      if (Array.isArray(list)) {
        for (const p of list) {
          if (typeof p === 'string' && p.trim()) out.push(p.trim());
        }
      }
    }
    return Array.from(new Set(out));
  }, [selectedActions]);

  const selectedGB = useMemo(
    () => actions.reduce((acc: number, a: any) => (selected[a.id] ? acc + (a.recoverable_gb || 0) : acc), 0),
    [actions, selected]
  );

  const safeGb = plan.totals?.safe_gb ?? plan.totals?.low_risk_gb ?? 0;
  const moderateGb = plan.totals?.moderate_gb ?? plan.totals?.moderate_risk_gb ?? 0;
  const advancedGb = plan.totals?.advanced_gb ?? plan.totals?.archive_gb ?? 0;

  const usedBefore = storageSum.total_used_gb || 0;
  const freeBefore = storageSum.total_free_gb || 0;
  const simData = [
    { state: t('cleanup.beforeCleanup'), UsedGB: Number(usedBefore.toFixed(1)), FreeGB: Number(freeBefore.toFixed(1)) },
    {
      state: t('cleanup.afterPlan'),
      UsedGB: Number(Math.max(0, usedBefore - selectedGB).toFixed(1)),
      FreeGB: Number((freeBefore + selectedGB).toFixed(1)),
    },
  ];

  const riskOptions: { id: 'All' | RiskTier; label: string }[] = [
    { id: 'All', label: t('common.all') },
    { id: 'safe', label: t('risk.safe') },
    { id: 'moderate', label: t('risk.moderate') },
    { id: 'advanced', label: t('risk.advanced') },
  ];

  const exclusionsCount = settings?.exclusions?.length ?? 0;

  return (
    <div className="space-y-4">
      <section className="rounded-xl border border-slate-200/80 bg-white px-5 py-4">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="space-y-1">
            <div className="flex flex-wrap items-baseline gap-3">
              <span className="font-mono text-2xl font-semibold tracking-tight text-slate-900 tabular-nums" dir="ltr">
                {fmtGB(selectedGB)}
              </span>
              <span className="text-xs text-slate-600">
                {t('cleanup.selectedFrom', { size: fmtGB(plan.totals?.total_recoverable_gb) })}
              </span>
            </div>
            <p className="text-xs text-slate-500 tabular-nums">
              {t('risk.safe')}: <span className="font-mono text-slate-800" dir="ltr">{fmtGB(safeGb)}</span>
              {`, ${t('risk.moderate')}: `}
              <span className="font-mono text-slate-800" dir="ltr">{fmtGB(moderateGb)}</span>
              {`, ${t('risk.advanced')}: `}
              <span className="font-mono text-slate-800" dir="ltr">{fmtGB(advancedGb)}</span>
              {exclusionsCount > 0 && ` — ${t('prompt.excludedByRules', { count: exclusionsCount })}`}
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => onNavigate(settings?.advanced_mode ? 'cleaners' : 'command')}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <SlidersHorizontal className="h-3.5 w-3.5" aria-hidden="true" />
              {t('cleanup.openCleanersBtn')}
            </button>
            <button
              type="button"
              onClick={() => exportCSV(selectedActions, 'atlas_approved_cleanup_queue.csv')}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" />
              {t('cleanup.exportCsv')}
            </button>
            {selectedActionPaths.length > 0 && (
              <button
                type="button"
                onClick={() => onRequestRecycle(selectedActionPaths)}
                className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3.5 py-2 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
              >
                <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                {t('cleanup.previewCleanBtn', { count: selectedActionPaths.length })}
              </button>
            )}
          </div>
        </div>
      </section>

      <div className="flex flex-wrap items-center justify-between gap-3 text-xs">
        <div className="flex flex-wrap items-center gap-1 border-b border-slate-200">
          {riskOptions.map((r) => {
            const active = riskFilter === r.id;
            return (
              <button
                type="button"
                key={r.id}
                aria-pressed={active}
                onClick={() => updateRiskFilter(r.id)}
                className={`-mb-px border-b-2 px-3 py-1.5 text-xs font-medium cursor-pointer transition-colors ${
                  active ? 'border-blue-700 text-blue-700' : 'border-transparent text-slate-600 hover:text-slate-900'
                }`}
              >
                {r.label}
              </button>
            );
          })}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <label className="inline-flex items-center gap-1.5 text-slate-600">
            <span>{t('cleanup.confidenceLabel')}</span>
            <select
              value={confFilter}
              onChange={(e) => updateConfFilter(e.target.value)}
              className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs text-slate-800"
            >
              {CONF_VALUES.map((c) => (
                <option key={c} value={c}>
                  {c === 'All' ? t('common.all') : c}
                </option>
              ))}
            </select>
          </label>
          {categories.length > 0 && (
            <>
              <button
                type="button"
                onClick={selectSafeOnly}
                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                {t('prompt.selectSafeOnly')}
              </button>
              <button
                type="button"
                onClick={() => setSelected({})}
                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                {t('prompt.deselectAll')}
              </button>
            </>
          )}
        </div>
      </div>

      {categories.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 text-xs">
          {categories.map((cat) => {
            const inCat = actions.filter((a: any) => (a.category || 'General') === cat);
            const allSel = inCat.length > 0 && inCat.every((a: any) => !!selected[a.id]);
            return (
              <button
                type="button"
                key={cat}
                aria-pressed={allSel}
                aria-label={t('a11y.toggleCategory', { category: cat })}
                onClick={() => toggleCategory(cat)}
                className={`rounded-lg border px-2.5 py-1 text-[11px] font-medium cursor-pointer ${
                  allSel
                    ? 'border-blue-300 bg-blue-50 text-blue-700'
                    : 'border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                }`}
              >
                {cat} ({inCat.length})
              </button>
            );
          })}
        </div>
      )}

      <SectionShell title={t('cleanup.calcTitle')}>
        {filtered.length === 0 ? (
          <div role="status" className="py-6 text-center space-y-2.5">
            <p className="text-xs text-slate-600">
              {riskFilter !== 'All' || confFilter !== 'All' ? t('cleanup.emptyFiltered') : t('cleanup.emptyAll')}
            </p>
            <div className="flex flex-wrap justify-center gap-2">
              {riskFilter !== 'All' || confFilter !== 'All' ? (
                <button
                  type="button"
                  onClick={() => {
                    updateRiskFilter('All');
                    updateConfFilter('All');
                  }}
                  className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('files.resetFilters')}
                </button>
              ) : onTriggerRescan ? (
                <button
                  type="button"
                  onClick={() => onTriggerRescan('all')}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
                >
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('files.emptyScanCta')}
                </button>
              ) : null}
            </div>
          </div>
        ) : (
          <>
            <div className="divide-y divide-slate-100">
              {visible.map((a: any) => {
                const checked = !!selected[a.id];
                const cbId = `cleanup-action-${a.id}`;
                const tier = normalizeRiskTier(a.risk || a.risk_tier);
                const open = expandedId === a.id;
                return (
                  <div
                    key={a.id}
                    data-atlas-row=""
                    tabIndex={0}
                    className="py-2.5 rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500"
                  >
                    <div className="flex items-center justify-between gap-3">
                      <div className="flex min-w-0 flex-1 items-center gap-2.5">
                        <input
                          id={cbId}
                          type="checkbox"
                          checked={checked}
                          onChange={(e) => setSelected({ ...selected, [a.id]: e.target.checked })}
                          aria-label={t('a11y.selectItem', { name: a.title })}
                          className="h-4 w-4 rounded accent-blue-700 cursor-pointer shrink-0"
                        />
                        <button
                          type="button"
                          aria-expanded={open}
                          title={[a.timeline, a.confidence].filter(Boolean).join(', ') || undefined}
                          onClick={() => setExpandedId(open ? null : a.id)}
                          className="flex min-w-0 flex-1 items-center justify-between gap-3 rounded-lg py-1 text-start hover:bg-slate-50/70 cursor-pointer"
                        >
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-2">
                              <span className="text-xs font-medium text-slate-900">{a.title}</span>
                              {tier !== 'safe' && <RiskBadge risk={tier} />}
                              {a.timeline && <span className="text-[11px] text-slate-500">{a.timeline}</span>}
                            </div>
                          </div>
                          <div className="flex shrink-0 items-center gap-3">
                            <span className="font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                              {fmtGB(a.recoverable_gb)}
                            </span>
                            <ChevronRight
                              className={`h-4 w-4 text-slate-400 transition-transform rtl:rotate-180 ${open ? 'rotate-90 rtl:-rotate-90' : ''}`}
                              aria-hidden="true"
                            />
                          </div>
                        </button>
                      </div>
                    </div>
                    {open && (
                      <div className="mt-2 space-y-1 ps-7 pe-1 text-xs text-slate-600">
                        {a.what_changes && <p>{a.what_changes}</p>}
                        {a.evidence && <p className="font-mono text-[11px] text-slate-500">{a.evidence}</p>}
                        <div className="flex flex-wrap gap-x-4 gap-y-0.5 text-[11px] text-slate-500">
                          {a.confidence && <span>{t('cleanup.confidenceBadge', { level: a.confidence })}</span>}
                          {a.performance_benefit && <span>{a.performance_benefit}</span>}
                          {a.reversibility && <span>{a.reversibility}</span>}
                          {a.item_count && <span>{a.item_count}</span>}
                        </div>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
            {limit < filtered.length && (
              <div className="pt-2.5">
                <button
                  type="button"
                  onClick={() => setLimit((n) => n + 15)}
                  className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('common.showMore')} ({filtered.length - limit})
                </button>
              </div>
            )}
          </>
        )}
      </SectionShell>

      {(usedBefore > 0 || freeBefore > 0) && (
        <SectionShell
          title={t('cleanup.simTitle')}
          action={<ChartTableToggle mode={simView} onChange={setSimView} />}
        >
          {simView === 'chart' ? (
            <div className="h-48" dir="ltr" role="img" aria-label={t('cleanup.simTitle')}>
              <HorizontalBarChart
                data={simData}
                labelKey="state"
                labelWidth={120}
                unit="GB"
                showLegend
                bars={[
                  { dataKey: 'UsedGB', fill: '#475569', name: t('cleanup.usedGb') },
                  { dataKey: 'FreeGB', fill: '#1D4ED8', name: t('cleanup.freeGb') },
                ]}
              />
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-slate-200 text-slate-600">
                    <th className="py-2 pe-3">{t('common.status')}</th>
                    <th className="py-2 pe-3">{t('cleanup.usedGb')}</th>
                    <th className="py-2">{t('cleanup.freeGb')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-100">
                  {simData.map((row) => (
                    <tr key={row.state}>
                      <td className="py-2 pe-3 font-medium text-slate-800">{row.state}</td>
                      <td className="py-2 pe-3 font-mono" dir="ltr">{row.UsedGB} GB</td>
                      <td className="py-2 font-mono text-blue-700" dir="ltr">{row.FreeGB} GB</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </SectionShell>
      )}

      {selectedActions.length > 0 && (
        <div
          role="region"
          aria-label={t('cleanup.calcTitle')}
          className={`sticky bottom-4 z-20 rounded-xl border border-slate-200 bg-white/95 shadow-sm px-4 py-2.5 flex flex-wrap items-center justify-between gap-3 ${plannerPulse}`}
        >
          <span className="text-xs font-medium text-slate-900">
            {t('cleanup.stickySelected', { count: selectedActions.length, size: fmtGB(selectedGB) })}
          </span>
          <button
            type="button"
            onClick={() => setSelected({})}
            className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            {t('prompt.deselectAll')}
          </button>
        </div>
      )}
    </div>
  );
}

/* ==================== 16. SKILLS & TOOLS ==================== */
export function SkillsAndToolsPage({ bundle, onTriggerRescan }: CommonProps) {
  const { t } = useI18n();
  const reg = bundle.tools_registry || {};
  const list = reg.registry || [];
  const [expandedIdx, setExpandedIdx] = useState<number | null>(null);
  const [limit, setLimit] = useState(25);
  const visible = list.slice(0, limit);

  return (
    <div className="space-y-4">
      <SectionShell
        title={t('tools.title')}
        summary={list.length > 0 ? t('tools.freshnessNote', { count: reg.total_entries || list.length }) : undefined}
      >
        {list.length === 0 ? (
          <div role="status" className="py-6 text-center space-y-2.5">
            <p className="text-xs text-slate-600">{t('tools.empty')}</p>
            {onTriggerRescan && (
              <button
                type="button"
                onClick={() => onTriggerRescan('all')}
                className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
              >
                <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                {t('files.emptyScanCta')}
              </button>
            )}
          </div>
        ) : (
          <>
            <div className="divide-y divide-slate-100">
              {visible.map((tool: any, i: number) => {
                const statusStr = String(tool.status || '');
                const isIssue = /skipped|missing|not/i.test(statusStr);
                const open = expandedIdx === i;
                return (
                  <div key={`${tool.name}-${i}`} className="py-2">
                    <button
                      type="button"
                      aria-expanded={open}
                      onClick={() => setExpandedIdx(open ? null : i)}
                      className="flex w-full items-center justify-between gap-3 rounded-lg px-1 py-1 text-start hover:bg-slate-50/80 cursor-pointer"
                    >
                      <div className="min-w-0 flex-1 flex flex-wrap items-center gap-x-3 gap-y-0.5">
                        <span className="text-xs font-medium text-slate-900">{tool.name}</span>
                        {tool.category && <span className="text-[11px] text-slate-500">{tool.category}</span>}
                        {tool.version && <span className="font-mono text-[11px] text-slate-500" dir="ltr">{tool.version}</span>}
                        {isIssue ? (
                          <Badge tone="amber">{statusStr}</Badge>
                        ) : (
                          statusStr && <span className="text-[11px] text-slate-500">{statusStr}</span>
                        )}
                      </div>
                      <ChevronRight
                        className={`h-4 w-4 text-slate-400 transition-transform rtl:rotate-180 shrink-0 ${open ? 'rotate-90 rtl:-rotate-90' : ''}`}
                        aria-hidden="true"
                      />
                    </button>
                    {open && (
                      <div className="mt-1.5 space-y-0.5 ps-2 pe-1 text-[11px] text-slate-600">
                        {tool.location && <div className="font-mono break-all" dir="ltr">{tool.location}</div>}
                        {tool.security_verification && <div>{t('tools.colSecurity')}: {tool.security_verification}</div>}
                        {(tool.audit_tasks || []).length > 0 && (
                          <div>{t('tools.colUsedFor')}: {(tool.audit_tasks || []).join(', ')}</div>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
            {limit < list.length && (
              <div className="pt-2.5">
                <button
                  type="button"
                  onClick={() => setLimit((n) => n + 25)}
                  className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('common.showMore')} ({list.length - limit})
                </button>
              </div>
            )}
          </>
        )}
      </SectionShell>
    </div>
  );
}

/* ==================== 17. AUDIT HISTORY ==================== */
export function AuditHistoryPage({ bundle, onTriggerRescan, scanStatus }: CommonProps) {
  const { t } = useI18n();
  const hist = bundle.audit_history?.snapshots || [];
  const [scanScope, setScanScope] = useState<'all' | 'system' | 'storage' | 'git' | 'software'>('all');
  const [limit, setLimit] = useState(20);
  const visible = hist.slice(0, limit);

  return (
    <div className="space-y-4">
      <SectionShell
        title={t('history.snapshotsTitle')}
        action={
          onTriggerRescan && (
            <div className="flex items-center gap-2">
              <select
                value={scanScope}
                onChange={(e) => setScanScope(e.target.value as any)}
                aria-label={t('history.rescanTitle')}
                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-800"
              >
                <option value="all">{t('history.catAll')}</option>
                <option value="system">{t('history.catSystem')}</option>
                <option value="storage">{t('history.catStorage')}</option>
                <option value="git">{t('history.catGit')}</option>
                <option value="software">{t('history.catSoftware')}</option>
              </select>
              <button
                type="button"
                disabled={scanStatus?.running}
                onClick={() => onTriggerRescan(scanScope)}
                className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3 py-1.5 text-xs font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${scanStatus?.running ? 'animate-spin' : ''}`} aria-hidden="true" />
                {t('p4.scanBtn')}
              </button>
            </div>
          )
        }
      >
        {hist.length === 0 ? (
          <div role="status" className="py-6 text-center space-y-2.5">
            <p className="text-xs text-slate-600">{t('history.snapshotsEmpty')}</p>
          </div>
        ) : (
          <>
            <div className="overflow-x-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-slate-200 text-slate-500">
                    <th className="py-2 pe-3 font-medium">{t('history.colSnapshotId')}</th>
                    <th className="py-2 pe-3 font-medium">{t('history.colTimestamp')}</th>
                    <th className="py-2 pe-3 font-medium">{t('history.colOverallHealth')}</th>
                    <th className="py-2 pe-3 font-medium">{t('history.colUsedStorage')}</th>
                    <th className="py-2 pe-3 font-medium">{t('history.colRecoverable')}</th>
                    <th className="py-2 pe-3 font-medium">{t('history.colFilesInspected')}</th>
                    <th className="py-2 font-medium">{t('history.colCriticalIssues')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-100">
                  {visible.map((s: any, idx: number) => {
                    const prev = hist[idx + 1];
                    const deltaUsed = prev ? Number(((s.kpis?.total_used_gb || 0) - (prev.kpis?.total_used_gb || 0)).toFixed(2)) : null;
                    const criticalCount = s.kpis?.critical_issues_total || 0;
                    return (
                      <tr key={s.snapshot_id}>
                        <td className="py-2 pe-3 font-mono font-medium text-slate-900" dir="ltr">{s.snapshot_id}</td>
                        <td className="py-2 pe-3 text-slate-600" dir="ltr">{fmtTime(s.timestamp)}</td>
                        <td className="py-2 pe-3 font-mono text-slate-800 tabular-nums" dir="ltr">
                          {s.health_scores?.overall ?? '—'} / 100
                        </td>
                        <td className="py-2 pe-3 font-mono tabular-nums" dir="ltr">
                          {fmtGB(s.kpis?.total_used_gb)}
                          {deltaUsed !== null && deltaUsed !== 0 && (
                            <span className={`ms-1.5 text-[11px] ${deltaUsed > 0 ? 'text-rose-700' : 'text-blue-700'}`}>
                              ({deltaUsed > 0 ? '+' : ''}{deltaUsed} GB)
                            </span>
                          )}
                        </td>
                        <td className="py-2 pe-3 font-mono text-slate-800 tabular-nums" dir="ltr">
                          {fmtGB(s.kpis?.estimated_recoverable_gb)}
                        </td>
                        <td className="py-2 pe-3 tabular-nums">{(s.kpis?.files_inspected || 0).toLocaleString()}</td>
                        <td className="py-2">
                          {criticalCount > 0 ? (
                            <Badge tone="coral">{criticalCount}</Badge>
                          ) : (
                            <span className="font-mono text-slate-500">0</span>
                          )}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            {limit < hist.length && (
              <div className="pt-2.5">
                <button
                  type="button"
                  onClick={() => setLimit((n) => n + 20)}
                  className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('common.showMore')} ({hist.length - limit})
                </button>
              </div>
            )}
          </>
        )}
      </SectionShell>
    </div>
  );
}

/* ==================== 18. SETTINGS ==================== */
const TRUSTED_RELEASE_PREFIX = 'https://github.com/dark13b/Rust-PC-Cleaner/releases/';

interface UpdateCheckResult {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  release_url: string;
  published_at?: string;
  highlights?: string;
  sha256_sums?: Record<string, string>;
  authenticode_guidance?: string;
}

export function SettingsPage({
  bundle,
  favorites,
  onToggleFavorite,
  onReorderFavorites,
  settings = DEFAULT_ATLAS_SETTINGS,
  onSaveSettings,
  onSettingsImported,
  onSetLang,
  onUnignoreDuplicate,
  onToast,
}: CommonProps) {
  const { lang, setLang, t } = useI18n();
  const [newRule, setNewRule] = useState('');
  const [exclusionError, setExclusionError] = useState<string | null>(null);
  const exclusionShake = useErrorShake();
  const [removingRule, setRemovingRule] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmClearRule, setConfirmClearRule] = useState<string | null>(null);
  const [draftFontScale, setDraftFontScale] = useState<number>(settings.font_scale);
  const [draftProjectAge, setDraftProjectAge] = useState<string>(String(settings.min_project_age_days));
  const [draftThresholdGb, setDraftThresholdGb] = useState<string>(String(settings.tray_alert_threshold_gb ?? 5));
  const [draftIntervalHours, setDraftIntervalHours] = useState<string>(String(settings.tray_alert_interval_hours ?? 6));
  const [contextMenuStatus, setContextMenuStatus] = useState<{ registered?: boolean; supported?: boolean; note?: string } | null>(null);
  const [contextMenuBusy, setContextMenuBusy] = useState(false);
  const [growthCheckBusy, setGrowthCheckBusy] = useState(false);
  const [growthCheckNote, setGrowthCheckNote] = useState<string | null>(null);
  const [runtimeDataDir, setRuntimeDataDir] = useState<string | null>(null);
  const [policyBusy, setPolicyBusy] = useState(false);
  const [policyError, setPolicyError] = useState<string | null>(null);
  const [policySuccess, setPolicySuccess] = useState<string | null>(null);
  const [pendingPolicyImport, setPendingPolicyImport] = useState<Record<string, unknown> | null>(null);
  const policyFileInputRef = useRef<HTMLInputElement>(null);
  const [updateBusy, setUpdateBusy] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [updateResult, setUpdateResult] = useState<UpdateCheckResult | null>(null);

  const handleCheckUpdates = async () => {
    setUpdateBusy(true);
    setUpdateError(null);
    setUpdateResult(null);
    try {
      const res = await apiFetch('/api/system/update-check', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data: UpdateCheckResult = await res.json();
      if (typeof data.release_url === 'string' && !data.release_url.startsWith(TRUSTED_RELEASE_PREFIX)) {
        setUpdateError(t('settings.updateUntrustedUrl'));
        return;
      }
      setUpdateResult(data);
    } catch (e: any) {
      setUpdateError(formatActionableError(e, t('settings.updateError'), lang));
    } finally {
      setUpdateBusy(false);
    }
  };

  useEffect(() => {
    setDraftFontScale(settings.font_scale);
  }, [settings.font_scale]);

  useEffect(() => {
    setDraftProjectAge(String(settings.min_project_age_days));
  }, [settings.min_project_age_days]);

  useEffect(() => {
    setDraftThresholdGb(String(settings.tray_alert_threshold_gb ?? 5));
  }, [settings.tray_alert_threshold_gb]);

  useEffect(() => {
    setDraftIntervalHours(String(settings.tray_alert_interval_hours ?? 6));
  }, [settings.tray_alert_interval_hours]);

  const parseIntInRange = (raw: string, min: number, max: number): number | null => {
    const trimmed = raw.trim();
    if (!/^\d+$/.test(trimmed)) return null;
    const n = Number(trimmed);
    return Number.isSafeInteger(n) && n >= min && n <= max ? n : null;
  };
  const validProjectAge = parseIntInRange(draftProjectAge, 1, 365);
  const validThresholdGb = parseIntInRange(draftThresholdGb, 1, 500);
  const validIntervalHours = parseIntInRange(draftIntervalHours, 1, 168);

  useEffect(() => {
    let active = true;
    void apiFetch('/api/platform/context-menu')
      .then((res) => (res.ok ? res.json() : null))
      .then((data) => {
        if (active && data && typeof data === 'object') {
          setContextMenuStatus(data);
        }
      })
      .catch(() => {});

    void apiFetch('/api/platform/info')
      .then((res) => (res.ok ? res.json() : null))
      .then((data) => {
        if (active && data && typeof data === 'object') {
          const dir = data.data_dir || data.platform?.data_dir;
          if (typeof dir === 'string' && dir.trim()) {
            setRuntimeDataDir(dir.trim());
          }
        }
      })
      .catch(() => {});

    return () => {
      active = false;
    };
  }, []);

  const toggleContextMenu = async (enable: boolean) => {
    setContextMenuBusy(true);
    try {
      const res = await apiFetch('/api/platform/context-menu', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ enabled: enable, confirmed: true }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setContextMenuStatus(data);
      onToast?.(enable ? t('settings.contextMenuToastOn') : t('settings.contextMenuToastOff'), 'success');
    } catch (e: any) {
      onToast?.(formatActionableError(e, 'Failed to update Explorer context menu', lang), 'error');
    } finally {
      setContextMenuBusy(false);
    }
  };

  const runGrowthCheck = async () => {
    setGrowthCheckBusy(true);
    setGrowthCheckNote(null);
    try {
      const res = await apiFetch('/api/platform/growth-check', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ threshold_gb: validThresholdGb ?? (settings.tray_alert_threshold_gb ?? 5), notify: false }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      const msg = data.message || data.summary || t('settings.growthCheckOk');
      setGrowthCheckNote(String(msg));
      onToast?.(t('settings.growthCheckOk'), 'success');
    } catch (e: any) {
      onToast?.(formatActionableError(e, 'Growth check failed', lang), 'error');
    } finally {
      setGrowthCheckBusy(false);
    }
  };

  const commitSettings = async (
    next: AtlasSettings,
    extra?: { confirm_clear_exclusions?: boolean; confirm_danger_mode?: boolean }
  ) => {
    if (!onSaveSettings || saving) return false;
    setSaving(true);
    try {
      return (await onSaveSettings(extra ? ({ ...next, ...extra } as AtlasSettings) : next)) !== false;
    } finally {
      setSaving(false);
    }
  };

  const validateExclusion = (raw: string): string | null => {
    const trimmed = raw.trim();
    if (!trimmed) return t('settings.exclusionErrEmpty');
    if (/[<>"|\x00-\x1f]/.test(trimmed)) return t('settings.exclusionErrInvalid');
    if (settings.exclusions.some((r) => r.toLowerCase() === trimmed.toLowerCase())) {
      return t('settings.exclusionErrDuplicate');
    }
    return null;
  };

  const addExclusion = async () => {
    const err = validateExclusion(newRule);
    if (err) {
      setExclusionError(err);
      exclusionShake.triggerShake();
      return;
    }
    const trimmed = newRule.trim();
    setExclusionError(null);
    setConfirmClearRule(null);
    const saved = await commitSettings({ ...settings, exclusions: [...settings.exclusions, trimmed] });
    if (saved) setNewRule((value) => (value.trim() === trimmed ? '' : value));
  };

  const commitRemoveExclusion = async (rule: string, confirmedClear = false) => {
    const nextExclusions = settings.exclusions.filter((r) => r !== rule);
    setConfirmClearRule(null);
    setRemovingRule(null);
    await commitSettings(
      { ...settings, exclusions: nextExclusions },
      nextExclusions.length === 0 ? { confirm_clear_exclusions: true } : undefined
    );
  };

  const removeExclusion = async (rule: string, confirmedClear = false) => {
    const nextExclusions = settings.exclusions.filter((r) => r !== rule);
    if (nextExclusions.length === 0 && settings.exclusions.length > 0 && !confirmedClear) {
      setConfirmClearRule(rule);
      return;
    }
    if (confirmedClear) {
      await commitRemoveExclusion(rule, true);
      return;
    }
    setRemovingRule(rule);
  };

  const handleExportPolicy = async () => {
    setPolicyBusy(true);
    setPolicyError(null);
    setPolicySuccess(null);
    try {
      const res = await apiFetch('/api/settings/policy-export');
      const raw = await res.json().catch(() => null);
      if (!res.ok || !raw || typeof raw !== 'object') {
        throw new Error((raw && typeof (raw as any).error === 'string' && (raw as any).error) || `HTTP ${res.status}`);
      }
      const safeBundle = sanitizePortablePolicyForExport(raw);
      exportJSON(safeBundle, 'atlas-policy.json');
      setPolicySuccess(t('settings.policyExportOk'));
      onToast?.(t('settings.policyExportOk'), 'success');
    } catch (e: any) {
      const msg = e?.message || t('settings.policyImportError');
      setPolicyError(msg);
      onToast?.(msg, 'error');
    } finally {
      setPolicyBusy(false);
    }
  };

  const submitPolicyImport = async (policy: Record<string, unknown>, confirmClearExclusions = false) => {
    setPolicyBusy(true);
    setPolicyError(null);
    setPolicySuccess(null);
    try {
      const res = await apiFetch('/api/settings/policy-import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          policy,
          merge_exclusions: false,
          confirm_clear_exclusions: confirmClearExclusions,
        }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        if (data.code === 'EXCLUSIONS_CLEAR_CONFIRM_REQUIRED' && !confirmClearExclusions) {
          setPendingPolicyImport(policy);
          return;
        }
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setPendingPolicyImport(null);
      const saved = (data.settings && typeof data.settings === 'object' ? data.settings : null) as AtlasSettings | null;
      if (saved) {
        if (isValidLang(saved.language)) setLang(saved.language);
        onSettingsImported?.(saved);
      }
      setPolicySuccess(t('settings.policyImportOk'));
      onToast?.(t('settings.policyImportOk'), 'success');
    } catch (e: any) {
      const msg = e?.message || t('settings.policyImportError');
      setPolicyError(msg);
      onToast?.(msg, 'error');
    } finally {
      setPolicyBusy(false);
    }
  };

  const handlePolicyFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    setPolicyError(null);
    setPolicySuccess(null);
    setPendingPolicyImport(null);
    let parsed: unknown;
    try {
      parsed = JSON.parse(await file.text());
    } catch {
      const msg = t('settings.policyImportError');
      setPolicyError(msg);
      onToast?.(msg, 'error');
      return;
    }
    const validation = validatePortablePolicyBeforeImport(parsed);
    if (!validation.ok) {
      const msg =
        validation.code === 'FORBIDDEN_POLICY_FIELD'
          ? t('settings.policyForbiddenField', { field: validation.field || 'secret' })
          : validation.code === 'UNSUPPORTED_POLICY_SCHEMA'
          ? t('settings.policyUnsupportedSchema')
          : t('settings.policyImportError');
      setPolicyError(msg);
      onToast?.(msg, 'error');
      return;
    }
    await submitPolicyImport(validation.policy, false);
  };

  const themeOptions: { id: ThemeMode; label: string; icon: React.ComponentType<any> }[] = [
    { id: 'system', label: t('settings.themeSystem'), icon: Monitor },
    { id: 'light', label: t('settings.themeLight'), icon: Sun },
    { id: 'dark', label: t('settings.themeDark'), icon: Moon },
  ];
  const activeThemeIdx = settings.high_contrast
    ? -1
    : themeOptions.findIndex((o) => o.id === (settings.theme_mode || 'system'));

  const paletteOptions: { id: ChartPaletteId; label: string }[] = [
    { id: 'default', label: t('settings.paletteDefault') },
    { id: 'okabe-ito', label: 'Okabe-Ito' },
    { id: 'viridis', label: 'Viridis' },
    { id: 'cividis', label: 'Cividis' },
  ];
  const activePalIdx = Math.max(
    0,
    paletteOptions.findIndex((p) => p.id === (settings.chart_palette || 'default'))
  );

  return (
    <div className="max-w-3xl mx-auto divide-y divide-[#E6E4DF] rounded-lg border border-[#E6E4DF] bg-white px-6">
      {/* Mode */}
      <section className="py-5 flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-sm font-semibold text-slate-900" title={t('mode.settingsHint')}>
          {t('mode.settingsTitle')}
        </h2>
        <div
          role="group"
          aria-label={t('mode.toggleAria')}
          className="inline-flex rounded-lg border border-slate-200 bg-slate-50 p-0.5 shrink-0"
        >
          <button
            type="button"
            aria-pressed={!settings.advanced_mode}
            disabled={saving}
            onClick={() => commitSettings({ ...settings, advanced_mode: false })}
            className={`rounded-md px-3 py-1.5 text-xs font-medium cursor-pointer ${
              !settings.advanced_mode ? 'bg-white text-slate-900 shadow-2xs' : 'text-slate-600 hover:text-slate-900'
            }`}
          >
            {t('mode.simple')}
          </button>
          <button
            type="button"
            aria-pressed={!!settings.advanced_mode}
            disabled={saving}
            onClick={() => commitSettings({ ...settings, advanced_mode: true })}
            className={`rounded-md px-3 py-1.5 text-xs font-medium cursor-pointer ${
              settings.advanced_mode ? 'bg-white text-slate-900 shadow-2xs' : 'text-slate-600 hover:text-slate-900'
            }`}
          >
            {t('mode.advanced')}
          </button>
        </div>
      </section>

      {/* Appearance & Accessibility */}
      <section className="py-5 space-y-4">
        <h2 className="text-sm font-semibold text-slate-900">{t('settings.a11yTitle')}</h2>

        <div className="space-y-1.5">
          <div className="flex items-center justify-between text-xs">
            <label htmlFor="atlas-font-scale" className="font-medium text-slate-800" title={t('settings.a11ySub')}>
              {t('settings.fontScaleLabel')}
            </label>
            <span className="font-mono text-slate-700" dir="ltr">{draftFontScale}%</span>
          </div>
          <input
            id="atlas-font-scale"
            type="range"
            min={90}
            max={150}
            step={5}
            value={draftFontScale}
            onChange={(e) => setDraftFontScale(Number(e.target.value))}
            onPointerUp={() => {
              if (draftFontScale !== settings.font_scale) {
                void commitSettings({ ...settings, font_scale: draftFontScale });
              }
            }}
            onKeyUp={() => {
              if (draftFontScale !== settings.font_scale) {
                void commitSettings({ ...settings, font_scale: draftFontScale });
              }
            }}
            onBlur={() => {
              if (draftFontScale !== settings.font_scale) {
                void commitSettings({ ...settings, font_scale: draftFontScale });
              }
            }}
            className="w-full accent-blue-700 cursor-pointer"
          />
        </div>

        <label className="flex items-center gap-2.5 cursor-pointer text-xs" title={t('settings.reducedMotionHint')}>
          <input
            type="checkbox"
            checked={settings.reduced_motion}
            onChange={(e) => commitSettings({ ...settings, reduced_motion: e.target.checked })}
            className="h-4 w-4 rounded accent-blue-700 cursor-pointer shrink-0"
          />
          <span className="font-medium text-slate-800">{t('settings.reducedMotionLabel')}</span>
        </label>

        <div className="space-y-1.5">
          <div className="text-xs font-medium text-slate-800">{t('settings.themeTitle')}</div>
          <div
            role="radiogroup"
            aria-label={t('settings.themeTitle')}
            onKeyDown={(e) => {
              const keys = ['ArrowRight', 'ArrowDown', 'ArrowLeft', 'ArrowUp', 'Home', 'End'];
              if (!keys.includes(e.key)) return;
              e.preventDefault();
              const cur = activeThemeIdx >= 0 ? activeThemeIdx : 0;
              const nextIdx =
                e.key === 'Home'
                  ? 0
                  : e.key === 'End'
                  ? themeOptions.length - 1
                  : e.key === 'ArrowRight' || e.key === 'ArrowDown'
                  ? (cur + 1) % themeOptions.length
                  : (cur - 1 + themeOptions.length) % themeOptions.length;
              const buttons = e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]');
              buttons[nextIdx]?.focus();
              void commitSettings({ ...settings, theme_mode: themeOptions[nextIdx].id, high_contrast: false });
            }}
            className="inline-flex flex-wrap gap-2"
          >
            {themeOptions.map((opt, idx) => {
              const active = idx === activeThemeIdx;
              const Icon = opt.icon;
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  tabIndex={active || (activeThemeIdx < 0 && idx === 0) ? 0 : -1}
                  onClick={() => commitSettings({ ...settings, theme_mode: opt.id, high_contrast: false })}
                  className={`inline-flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-xs font-medium cursor-pointer ${
                    active ? 'border-blue-600 bg-blue-50 text-blue-800' : 'border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                  }`}
                >
                  <Icon className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{opt.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        <label className="flex items-center gap-2.5 cursor-pointer text-xs" title={t('settings.highContrastHint')}>
          <input
            type="checkbox"
            checked={!!settings.high_contrast}
            onChange={(e) => commitSettings({ ...settings, high_contrast: e.target.checked })}
            className="h-4 w-4 rounded accent-blue-700 cursor-pointer shrink-0"
          />
          <span className="font-medium text-slate-800">{t('settings.highContrastLabel')}</span>
        </label>

        <div className="space-y-1.5">
          <div className="text-xs font-medium text-slate-800">{t('settings.chartPaletteLabel')}</div>
          <div
            id="atlas-chart-palette"
            role="radiogroup"
            aria-label={t('settings.chartPaletteAria')}
            onKeyDown={(e) => {
              const keys = ['ArrowRight', 'ArrowDown', 'ArrowLeft', 'ArrowUp', 'Home', 'End'];
              if (!keys.includes(e.key)) return;
              e.preventDefault();
              const nextIdx =
                e.key === 'Home'
                  ? 0
                  : e.key === 'End'
                  ? paletteOptions.length - 1
                  : e.key === 'ArrowRight' || e.key === 'ArrowDown'
                  ? (activePalIdx + 1) % paletteOptions.length
                  : (activePalIdx - 1 + paletteOptions.length) % paletteOptions.length;
              const buttons = e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]');
              buttons[nextIdx]?.focus();
              void commitSettings({ ...settings, chart_palette: paletteOptions[nextIdx].id });
            }}
            className="inline-flex flex-wrap gap-2"
          >
            {paletteOptions.map((p, idx) => {
              const active = idx === activePalIdx;
              return (
                <button
                  key={p.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  tabIndex={active ? 0 : -1}
                  onClick={() => commitSettings({ ...settings, chart_palette: p.id })}
                  className={`inline-flex items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs font-medium cursor-pointer ${
                    active ? 'border-blue-600 bg-blue-50 text-blue-800' : 'border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                  }`}
                >
                  <span>{p.label}</span>
                  <span className="inline-flex gap-0.5" aria-hidden="true">
                    {CHART_PALETTES[p.id].slice(0, 4).map((hex) => (
                      <span key={hex} className="h-2.5 w-2.5 rounded-full" style={{ backgroundColor: hex }} />
                    ))}
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      </section>

      {/* Exclusions */}
      <section className="py-5 space-y-3">
        <label
          htmlFor="atlas-exclusion-input"
          className="block text-sm font-semibold text-slate-900"
          title={t('settings.exclusionsSub')}
        >
          {t('settings.exclusionsTitle')}
        </label>
        <div className="flex flex-col sm:flex-row gap-2">
          <input
            id="atlas-exclusion-input"
            type="text"
            aria-invalid={Boolean(exclusionError)}
            aria-describedby={exclusionError ? 'atlas-exclusion-error' : undefined}
            value={newRule}
            onChange={(e) => {
              const nextVal = e.target.value;
              setNewRule(nextVal);
              setExclusionError(nextVal.trim() ? validateExclusion(nextVal) : null);
            }}
            onKeyDown={(e) => e.key === 'Enter' && void addExclusion()}
            placeholder={t('settings.exclusionPlaceholder')}
            className={`flex-1 rounded-lg border bg-white px-3 py-1.5 text-xs font-mono text-slate-800 outline-none focus:ring-2 ${
              exclusionError
                ? `border-rose-400 focus:border-rose-500 focus:ring-rose-100 ${exclusionShake.shakeClass}`
                : 'border-slate-200 focus:border-blue-500 focus:ring-blue-100'
            }`}
            dir="ltr"
          />
          <button
            type="button"
            disabled={saving}
            onClick={() => void addExclusion()}
            className="inline-flex items-center justify-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer shrink-0"
          >
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            {t('settings.addExclusion')}
          </button>
        </div>
        {exclusionError && (
          <p id="atlas-exclusion-error" role="alert" className="text-xs text-rose-700">
            {exclusionError}
          </p>
        )}

        {confirmClearRule && (
          <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-amber-50 px-3 py-2 text-xs text-amber-950">
            <span>{t('settings.confirmClearPrompt', { rule: confirmClearRule })}</span>
            <div className="flex items-center gap-2">
              <button
                type="button"
                disabled={saving}
                onClick={() => removeExclusion(confirmClearRule, true)}
                className="rounded-lg bg-rose-600 px-3 py-1 font-medium text-white hover:bg-rose-700 cursor-pointer"
              >
                {t('settings.confirmClearBtn')}
              </button>
              <button
                type="button"
                onClick={() => setConfirmClearRule(null)}
                className="rounded-lg border border-slate-200 bg-white px-3 py-1 font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                {t('common.cancel')}
              </button>
            </div>
          </div>
        )}

        {settings.exclusions.length > 0 && (
          <ul className="divide-y divide-slate-100">
            {settings.exclusions.map((rule) => (
              <li key={rule}>
                <DeleteCollapse
                  collapsing={removingRule === rule}
                  onExited={() => {
                    if (removingRule === rule) void commitRemoveExclusion(rule, false);
                  }}
                >
                  <div className="flex items-center justify-between gap-2 py-2 text-xs">
                    <span className="font-mono text-slate-800 break-all" dir="ltr">{rule}</span>
                    <button
                      type="button"
                      disabled={saving || removingRule !== null}
                      onClick={() => void removeExclusion(rule)}
                      aria-label={t('settings.removeExclusion', { rule })}
                      className="rounded-lg p-1.5 text-slate-500 hover:bg-rose-50 hover:text-rose-700 cursor-pointer shrink-0"
                    >
                      <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                    </button>
                  </div>
                </DeleteCollapse>
              </li>
            ))}
          </ul>
        )}
      </section>

      {/* Project Age Guard */}
      <section className="py-5 space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <label
            htmlFor="atlas-project-age"
            className="text-xs font-medium text-slate-800"
            title={t('settings.projectAgeSub')}
          >
            {t('settings.projectAgeDays')}
          </label>
          <input
            id="atlas-project-age"
            type="number"
            min={1}
            max={365}
            value={draftProjectAge}
            aria-invalid={validProjectAge === null}
            aria-describedby={validProjectAge === null ? 'atlas-project-age-err' : undefined}
            onChange={(e) => setDraftProjectAge(e.target.value)}
            onBlur={() => {
              if (validProjectAge !== null && validProjectAge !== settings.min_project_age_days) {
                void commitSettings({ ...settings, min_project_age_days: validProjectAge });
              }
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && validProjectAge !== null && validProjectAge !== settings.min_project_age_days) {
                void commitSettings({ ...settings, min_project_age_days: validProjectAge });
              }
            }}
            className={`w-24 rounded-lg border bg-white px-3 py-1.5 text-xs font-mono text-slate-800 ${
              validProjectAge === null ? 'border-rose-400' : 'border-slate-200'
            }`}
            dir="ltr"
          />
        </div>
        {validProjectAge === null && (
          <p id="atlas-project-age-err" role="alert" className="text-xs text-rose-700">
            {t('settings.rangeError', { min: 1, max: 365 })}
          </p>
        )}
      </section>

      {/* Windows OS Integrations & Tray Alerts */}
      <section className="py-5 space-y-3">
        <h2 className="text-sm font-semibold text-slate-900">{t('settings.osIntegrationsTitle')}</h2>

        <div className="divide-y divide-slate-100">
          <div className="flex flex-wrap items-center justify-between gap-3 py-2.5 text-xs">
            <span className="font-medium text-slate-800" title={t('settings.contextMenuHint')}>
              {t('settings.contextMenuLabel')}
              {contextMenuStatus?.registered && (
                <span className="ms-2 text-[11px] text-slate-500">{t('settings.contextMenuRegistered')}</span>
              )}
            </span>
            <button
              type="button"
              disabled={contextMenuBusy}
              onClick={() => toggleContextMenu(!contextMenuStatus?.registered)}
              className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 cursor-pointer disabled:opacity-50"
            >
              {contextMenuStatus?.registered ? t('settings.contextMenuDisable') : t('settings.contextMenuEnable')}
            </button>
          </div>

          <ContextMenuLockInspectorRow onToast={onToast} />

          <div className="py-2.5 space-y-3">
            <label className="flex items-center gap-2.5 cursor-pointer text-xs" title={t('settings.trayAlertsHint')}>
              <input
                type="checkbox"
                checked={!!settings.tray_alerts_enabled}
                onChange={(e) => commitSettings({ ...settings, tray_alerts_enabled: e.target.checked })}
                className="h-4 w-4 rounded accent-blue-700 cursor-pointer shrink-0"
              />
              <span className="font-medium text-slate-800">{t('settings.trayAlertsLabel')}</span>
            </label>

            <div className="flex flex-wrap items-end gap-4 text-xs">
              <div>
                <label htmlFor="atlas-tray-threshold" className="block text-[11px] font-medium text-slate-700 mb-1">
                  {t('settings.trayThresholdLabel')}
                </label>
                <input
                  id="atlas-tray-threshold"
                  type="number"
                  min={1}
                  max={500}
                  value={draftThresholdGb}
                  aria-invalid={validThresholdGb === null}
                  aria-describedby={validThresholdGb === null ? 'atlas-tray-threshold-err' : undefined}
                  onChange={(e) => setDraftThresholdGb(e.target.value)}
                  onBlur={() => {
                    if (validThresholdGb !== null && validThresholdGb !== (settings.tray_alert_threshold_gb ?? 5)) {
                      void commitSettings({ ...settings, tray_alert_threshold_gb: validThresholdGb });
                    }
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && validThresholdGb !== null && validThresholdGb !== (settings.tray_alert_threshold_gb ?? 5)) {
                      void commitSettings({ ...settings, tray_alert_threshold_gb: validThresholdGb });
                    }
                  }}
                  className={`w-24 rounded-lg border bg-white px-3 py-1.5 text-xs font-mono text-slate-800 ${
                    validThresholdGb === null ? 'border-rose-400' : 'border-slate-200'
                  }`}
                  dir="ltr"
                />
                {validThresholdGb === null && (
                  <p id="atlas-tray-threshold-err" role="alert" className="mt-1 text-xs text-rose-700">
                    {t('settings.rangeError', { min: 1, max: 500 })}
                  </p>
                )}
              </div>

              <div>
                <label htmlFor="atlas-tray-interval" className="block text-[11px] font-medium text-slate-700 mb-1">
                  {t('settings.trayIntervalLabel')}
                </label>
                <input
                  id="atlas-tray-interval"
                  type="number"
                  min={1}
                  max={168}
                  value={draftIntervalHours}
                  aria-invalid={validIntervalHours === null}
                  aria-describedby={validIntervalHours === null ? 'atlas-tray-interval-err' : undefined}
                  onChange={(e) => setDraftIntervalHours(e.target.value)}
                  onBlur={() => {
                    if (validIntervalHours !== null && validIntervalHours !== (settings.tray_alert_interval_hours ?? 6)) {
                      void commitSettings({ ...settings, tray_alert_interval_hours: validIntervalHours });
                    }
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && validIntervalHours !== null && validIntervalHours !== (settings.tray_alert_interval_hours ?? 6)) {
                      void commitSettings({ ...settings, tray_alert_interval_hours: validIntervalHours });
                    }
                  }}
                  className={`w-24 rounded-lg border bg-white px-3 py-1.5 text-xs font-mono text-slate-800 ${
                    validIntervalHours === null ? 'border-rose-400' : 'border-slate-200'
                  }`}
                  dir="ltr"
                />
                {validIntervalHours === null && (
                  <p id="atlas-tray-interval-err" role="alert" className="mt-1 text-xs text-rose-700">
                    {t('settings.rangeError', { min: 1, max: 168 })}
                  </p>
                )}
              </div>

              <button
                type="button"
                disabled={growthCheckBusy}
                onClick={runGrowthCheck}
                className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${growthCheckBusy ? 'animate-spin' : ''}`} aria-hidden="true" />
                {growthCheckBusy ? t('settings.growthCheckRunning') : t('settings.growthCheckBtn')}
              </button>
            </div>
            {growthCheckNote && (
              <div role="status" className="text-xs text-slate-600">{growthCheckNote}</div>
            )}
          </div>
        </div>
      </section>

      {/* Ignored Duplicate Groups (hidden when empty) */}
      {settings.ignored_duplicate_groups.length > 0 && (
        <section className="py-5 space-y-2.5">
          <h2 className="text-sm font-semibold text-slate-900">{t('settings.ignoredDupsTitle')}</h2>
          <ul className="divide-y divide-slate-100">
            {settings.ignored_duplicate_groups.map((hash) => (
              <li key={hash} className="flex items-center justify-between gap-2 py-2 text-xs">
                <span className="font-mono text-slate-700 truncate" dir="ltr">{hash}</span>
                <button
                  type="button"
                  onClick={() => onUnignoreDuplicate?.(hash)}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer shrink-0"
                >
                  <RotateCcw className="h-3 w-3" aria-hidden="true" />
                  {t('settings.unignoreBtn')}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {/* Language */}
      <section className="py-5 space-y-3 overflow-visible">
        <h2 className="text-sm font-semibold text-slate-900">{t('settings.langTitle')}</h2>
        <LanguageSelector variant="full" onSelectLang={onSetLang} />
      </section>

      {/* Export & Portable Policy */}
      <section className="py-5 space-y-4">
        <h2 className="text-sm font-semibold text-slate-900">{t('settings.exportTitle')}</h2>
        <div className="flex flex-wrap gap-2">
          <button
            type="button"
            onClick={() => exportJSON(bundle, 'atlas_complete_audit_bundle.json')}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 cursor-pointer"
          >
            <Download className="h-3.5 w-3.5" aria-hidden="true" />
            {t('settings.exportJson')}
          </button>
          <button
            type="button"
            onClick={() => exportCSV(bundle.cleanup_plan?.actions || [], 'atlas_cleanup_plan.csv')}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 cursor-pointer"
          >
            <Download className="h-3.5 w-3.5" aria-hidden="true" />
            {t('settings.exportCsv')}
          </button>
          <button
            type="button"
            onClick={() => exportAuditReport(bundle, 'csv', settings.chart_palette)}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 cursor-pointer"
          >
            <Download className="h-3.5 w-3.5" aria-hidden="true" />
            {t('settings.exportWizTreeCsv')}
          </button>
          <button
            type="button"
            onClick={() => exportAuditReport(bundle, 'html', settings.chart_palette)}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 cursor-pointer"
          >
            <Download className="h-3.5 w-3.5" aria-hidden="true" />
            {t('settings.exportStandaloneHtml')}
          </button>
        </div>

        <div className="space-y-2.5 pt-2 border-t border-slate-100 text-xs">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-medium text-slate-800 me-2" title={t('settings.policySecurityNote')}>
              {t('settings.policyExportTitle')}
            </span>
            <button
              type="button"
              disabled={policyBusy}
              onClick={handleExportPolicy}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" />
              {t('settings.policyExportBtn')}
            </button>
            <input
              ref={policyFileInputRef}
              type="file"
              accept="application/json,.json"
              aria-label={t('settings.policyImportBtn')}
              onChange={handlePolicyFileChange}
              className="sr-only"
            />
            <button
              type="button"
              disabled={policyBusy}
              onClick={() => policyFileInputRef.current?.click()}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
            >
              <Upload className="h-3.5 w-3.5" aria-hidden="true" />
              {t('settings.policyImportBtn')}
            </button>
          </div>
          {pendingPolicyImport && (
            <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-amber-50 px-3 py-2 text-amber-950">
              <span>{t('settings.policyClearConfirmPrompt')}</span>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  disabled={policyBusy}
                  onClick={() => submitPolicyImport(pendingPolicyImport, true)}
                  className="rounded-lg bg-rose-600 px-3 py-1 font-medium text-white hover:bg-rose-700 cursor-pointer"
                >
                  {t('settings.policyClearConfirmBtn')}
                </button>
                <button
                  type="button"
                  onClick={() => setPendingPolicyImport(null)}
                  className="rounded-lg border border-slate-200 bg-white px-3 py-1 font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('common.cancel')}
                </button>
              </div>
            </div>
          )}
          {policyError && (
            <div role="alert" className="flex items-start gap-2 rounded-lg bg-rose-50 px-3 py-2 text-rose-800">
              <AlertTriangle className="h-4 w-4 text-rose-600 shrink-0 mt-0.5" aria-hidden="true" />
              <span>{policyError}</span>
            </div>
          )}
          {policySuccess && (
            <div role="status" className="rounded-lg bg-blue-50/70 px-3 py-2 text-blue-900">
              {policySuccess}
            </div>
          )}
        </div>
      </section>

      {/* Profile TOML */}
      <section className="py-5">
        <ProfileTomlCard onToast={onToast} onImported={onSettingsImported} />
      </section>

      {/* Favorites (hidden when empty) + #14 Drag-lift reorder with keyboard fallback */}
      {favorites.length > 0 && (
        <section className="py-5 space-y-2">
          <h2 className="text-sm font-semibold text-slate-900">{t('settings.favoritesTitle')}</h2>
          <Reorder.Group
            axis="y"
            values={favorites}
            onReorder={(next) => onReorderFavorites?.(next)}
            className="divide-y divide-slate-100"
          >
            {favorites.map((p, idx) => {
              const reduceDragMotion =
                settings.reduced_motion ||
                (typeof document !== 'undefined' && document.documentElement.classList.contains('reduce-motion')) ||
                (typeof window !== 'undefined' && !!window.matchMedia?.('(prefers-reduced-motion: reduce)').matches);
              return (
              <Reorder.Item
                key={p}
                value={p}
                whileDrag={reduceDragMotion ? undefined : { scale: 1.015, boxShadow: '0 10px 24px rgba(15, 23, 42, 0.14)', zIndex: 10 }}
                className="flex items-center justify-between gap-2 py-2 text-xs bg-white rounded-lg px-1"
              >
                <div className="flex items-center gap-2 min-w-0 flex-1">
                  <GripVertical className="h-3.5 w-3.5 text-slate-400 cursor-grab active:cursor-grabbing shrink-0" aria-hidden="true" />
                  <span className="font-mono text-slate-700 truncate pe-2" dir="ltr">{p}</span>
                </div>
                <div className="flex items-center gap-0.5 shrink-0">
                  {onReorderFavorites && favorites.length > 1 && (
                    <>
                      <button
                        type="button"
                        disabled={idx === 0}
                        aria-label={t('settings.moveFavUp', { path: p })}
                        onClick={() => {
                          const next = [...favorites];
                          [next[idx - 1], next[idx]] = [next[idx], next[idx - 1]];
                          onReorderFavorites(next);
                        }}
                        className="rounded-md p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700 disabled:opacity-30 cursor-pointer"
                      >
                        <ArrowUp className="h-3.5 w-3.5" aria-hidden="true" />
                      </button>
                      <button
                        type="button"
                        disabled={idx === favorites.length - 1}
                        aria-label={t('settings.moveFavDown', { path: p })}
                        onClick={() => {
                          const next = [...favorites];
                          [next[idx + 1], next[idx]] = [next[idx], next[idx + 1]];
                          onReorderFavorites(next);
                        }}
                        className="rounded-md p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700 disabled:opacity-30 cursor-pointer"
                      >
                        <ArrowDown className="h-3.5 w-3.5" aria-hidden="true" />
                      </button>
                    </>
                  )}
                  <PathActions path={p} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </Reorder.Item>
              );
            })}
          </Reorder.Group>
        </section>
      )}

      {/* Updates & Local Runtime */}
      <section className="py-5 space-y-3 text-xs">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 className="text-sm font-semibold text-slate-900">{t('settings.updateTitle')}</h2>
          <button
            type="button"
            disabled={updateBusy}
            onClick={() => void handleCheckUpdates()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${updateBusy ? 'animate-spin' : ''}`} aria-hidden="true" />
            {updateBusy ? t('settings.updateChecking') : t('settings.updateCheckBtn')}
          </button>
        </div>
        {updateError && (
          <div role="alert" className="rounded-lg bg-rose-50 px-3 py-2 text-rose-800">
            {updateError}
          </div>
        )}
        {updateResult && (
          <div role="status" className="space-y-2 rounded-lg bg-slate-50 px-3 py-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-medium text-slate-900">
                {updateResult.update_available
                  ? t('settings.updateAvailable', { latest: updateResult.latest_version, current: updateResult.current_version })
                  : t('settings.updateUpToDate', { current: updateResult.current_version })}
              </span>
              {updateResult.release_url?.startsWith(TRUSTED_RELEASE_PREFIX) && (
                <a
                  href={updateResult.release_url}
                  target="_blank"
                  rel="noreferrer noopener"
                  className="font-medium text-blue-700 underline hover:text-blue-800"
                >
                  {t('settings.updateReleaseLink')}
                </a>
              )}
            </div>
            {updateResult.highlights && <p className="text-[11px] text-slate-600">{updateResult.highlights}</p>}
            {updateResult.sha256_sums && Object.keys(updateResult.sha256_sums).length > 0 && (
              <div className="overflow-x-auto">
                <div className="text-[11px] font-medium text-slate-700 mb-1">{t('settings.updateShaTitle')}</div>
                <table className="w-full text-start text-[11px]">
                  <tbody className="divide-y divide-slate-200">
                    {Object.entries(updateResult.sha256_sums).map(([file, sha]) => (
                      <tr key={file}>
                        <td className="py-1 pe-3 font-mono text-slate-800" dir="ltr">{file}</td>
                        <td className="py-1 font-mono text-slate-600 break-all" dir="ltr">{sha}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            {updateResult.authenticode_guidance && (
              <p className="text-[11px] text-slate-500">{updateResult.authenticode_guidance}</p>
            )}
          </div>
        )}

        <div className="flex items-start gap-2 pt-2 border-t border-slate-100 text-slate-600">
          <ShieldCheck className="h-4 w-4 text-slate-500 shrink-0 mt-0.5" aria-hidden="true" />
          <p>
            {t('settings.privacyBody', {
              host: typeof window !== 'undefined' && window.location?.host ? window.location.host : '127.0.0.1:8742',
              db: runtimeDataDir
                ? `${runtimeDataDir}\\settings.json`
                : bundle.summary?.data_dir
                ? `${bundle.summary.data_dir}\\settings.json`
                : 'settings.json',
            })}
          </p>
        </div>
      </section>
    </div>
  );
}
