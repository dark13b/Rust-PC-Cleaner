import React, { useEffect, useMemo, useRef, useState } from 'react';
import { HorizontalBarChart } from '../components/Charts';
import { Download, Upload, RefreshCw, ShieldCheck, Plus, Trash2, EyeOff, RotateCcw, Sparkles, Bell, FolderSearch, Sun, Moon, Monitor, AlertTriangle } from 'lucide-react';
import { apiFetch } from '../api';
import {
  AtlasSettings, ChartPaletteId, CommonProps, DEFAULT_ATLAS_SETTINGS, RiskTier, ThemeMode,
  exportCSV, exportJSON, fmtGB, fmtTime, normalizeRiskTier,
  sanitizePortablePolicyForExport, validatePortablePolicyBeforeImport,
} from '../types';
import { isValidLang, useI18n } from '../i18n';
import { Badge, BentoCard, CHART_PALETTES, ChartTableToggle, FreshnessBar, PathActions, RiskBadge } from '../components/UiPrimitives';
import { ProfileTomlCard } from '../components/Phase5CorePanels';
import { ContextMenuLockInspectorRow } from '../components/Phase5SystemPanels';
import { exportAuditReport } from '../utils/exportReport';
import { LanguageSelector } from '../components/LanguageSelector';

/* ==================== 15. CLEANUP PLANNER ==================== */
export function CleanupPlannerPage({ bundle, settings, onRequestRecycle, onNavigate }: CommonProps) {
  const { t } = useI18n();
  const plan = bundle.cleanup_plan || {};
  const actions = plan.actions || [];
  const storageSum = bundle.storage?.summary || {};
  const [simView, setSimView] = useState<'chart' | 'table'>('chart');

  // WS5: Only `safe` items are preselected by default.
  const [selected, setSelected] = useState<Record<string, boolean>>(() => {
    const init: Record<string, boolean> = {};
    actions.forEach((a: any) => {
      if (normalizeRiskTier(a.risk || a.risk_tier) === 'safe') init[a.id] = true;
    });
    return init;
  });
  const [riskFilter, setRiskFilter] = useState<'All' | RiskTier>('All');
  const [confFilter, setConfFilter] = useState<string>('All');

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

  const selectedActions = useMemo(
    () => actions.filter((a: any) => selected[a.id]),
    [actions, selected]
  );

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

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={plan.generated_at} note={t('cleanup.freshnessNote')} />

      {/* Interactive Calculator & Before/After Simulation */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        <BentoCard
          className="lg:col-span-5 bg-gradient-to-br from-white to-blue-50/40"
          title={t('cleanup.calcTitle')}
          subtitle={t('cleanup.calcSub')}
        >
          <div className="text-4xl font-extrabold tracking-tight text-blue-600" dir="ltr">{fmtGB(selectedGB)}</div>
          <p className="mt-1 text-xs text-slate-600">
            {t('cleanup.selectedFrom', { size: fmtGB(plan.totals?.total_recoverable_gb) })}
          </p>
          <div className="mt-2">
            <Badge tone={(settings?.exclusions?.length ?? 0) > 0 ? 'violet' : 'neutral'}>
              {t('prompt.excludedByRules', { count: settings?.exclusions?.length ?? 0 })}
            </Badge>
          </div>
          <div className="mt-4 grid grid-cols-3 gap-2 text-center text-xs">
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-500">{t('risk.safe')}</div>
              <div className="font-bold text-blue-600" dir="ltr">{fmtGB(safeGb)}</div>
            </div>
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-500">{t('risk.moderate')}</div>
              <div className="font-bold text-amber-700" dir="ltr">{fmtGB(moderateGb)}</div>
            </div>
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-500">{t('risk.advanced')}</div>
              <div className="font-bold text-rose-700" dir="ltr">{fmtGB(advancedGb)}</div>
            </div>
          </div>
          <div className="mt-4 flex flex-wrap gap-2">
            {selectedActionPaths.length > 0 && (
              <button
                type="button"
                onClick={() => onRequestRecycle(selectedActionPaths)}
                className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer"
              >
                <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />{' '}
                {t('cleanup.previewCleanBtn', { count: selectedActionPaths.length })}
              </button>
            )}
            <button
              type="button"
              onClick={() => onNavigate(settings?.advanced_mode ? 'cleaners' : 'command')}
              className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
            >
              <Sparkles className="h-3.5 w-3.5" aria-hidden="true" /> {t('cleanup.openCleanersBtn')}
            </button>
            <button
              type="button"
              onClick={() => {
                exportCSV(selectedActions, 'atlas_approved_cleanup_queue.csv');
              }}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" /> {t('cleanup.exportCsv')}
            </button>
          </div>
        </BentoCard>

        <BentoCard
          className="lg:col-span-7"
          title={t('cleanup.simTitle')}
          subtitle={t('cleanup.simSub')}
          action={<ChartTableToggle mode={simView} onChange={setSimView} />}
        >
          {simView === 'chart' ? (
            <div className="h-56" dir="ltr" role="img" aria-label={t('cleanup.simTitle')}>
              <HorizontalBarChart
                data={simData}
                labelKey="state"
                labelWidth={120}
                unit="GB"
                showLegend
                bars={[
                  { dataKey: 'UsedGB', fill: '#7C3AED', name: t('cleanup.usedGb') },
                  { dataKey: 'FreeGB', fill: '#3B82F6', name: t('cleanup.freeGb') },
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
                      <td className="py-2.5 pe-3 font-semibold text-slate-800">{row.state}</td>
                      <td className="py-2.5 pe-3 font-mono" dir="ltr">{row.UsedGB} GB</td>
                      <td className="py-2.5 font-mono text-blue-700" dir="ltr">{row.FreeGB} GB</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </BentoCard>
      </div>

      {/* Risk Filters + Category Toggles (WS12 #3) */}
      <div className="space-y-2.5">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs font-medium text-slate-600">{t('cleanup.riskLabel')}</span>
          {riskOptions.map((r) => (
            <button
              type="button"
              key={r.id}
              aria-pressed={riskFilter === r.id}
              onClick={() => setRiskFilter(r.id)}
              className={`rounded-xl px-3 py-1.5 text-xs font-medium cursor-pointer ${riskFilter === r.id ? 'bg-blue-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
            >
              {r.label}
            </button>
          ))}
          <span className="ms-3 text-xs font-medium text-slate-600">{t('cleanup.confidenceLabel')}</span>
          {['All', 'High', 'Medium'].map((c) => (
            <button
              type="button"
              key={c}
              aria-pressed={confFilter === c}
              onClick={() => setConfFilter(c)}
              className={`rounded-xl px-3 py-1.5 text-xs font-medium cursor-pointer ${confFilter === c ? 'bg-violet-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
            >
              {c === 'All' ? t('common.all') : c}
            </button>
          ))}
        </div>

        {categories.length > 0 && (
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="font-medium text-slate-600">{t('prompt.categoriesLabel')}</span>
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
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={selectSafeOnly}
                className="rounded-lg border border-blue-200 bg-blue-50 px-2.5 py-1 text-[11px] font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
              >
                {t('prompt.selectSafeOnly')}
              </button>
              <button
                type="button"
                onClick={() => setSelected({})}
                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-semibold text-slate-600 hover:bg-slate-50 cursor-pointer"
              >
                {t('prompt.deselectAll')}
              </button>
            </div>
          </div>
        )}
      </div>

      <div className="space-y-3">
        {filtered.map((a: any) => {
          const checked = !!selected[a.id];
          const cbId = `cleanup-action-${a.id}`;
          return (
            <div
              key={a.id}
              data-atlas-row=""
              tabIndex={0}
              className={`bento-card p-4 transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 ${checked ? 'border-blue-300 bg-blue-50/20' : ''}`}
            >
              <div className="flex items-start justify-between gap-3">
                <div className="flex items-start gap-3 min-w-0 flex-1">
                  <input
                    id={cbId}
                    type="checkbox"
                    checked={checked}
                    onChange={(e) => setSelected({ ...selected, [a.id]: e.target.checked })}
                    aria-label={t('a11y.selectItem', { name: a.title })}
                    className="mt-1 h-4 w-4 rounded accent-blue-600 cursor-pointer shrink-0"
                  />
                  <label htmlFor={cbId} className="cursor-pointer min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-bold text-slate-900">{a.title}</span>
                      <RiskBadge risk={a.risk || a.risk_tier} />
                      <Badge tone="neutral">{a.timeline}</Badge>
                      <Badge tone="violet">{t('cleanup.confidenceBadge', { level: a.confidence })}</Badge>
                    </div>
                    <p className="mt-1.5 text-xs text-slate-600"><strong>{t('cleanup.whatChanges')}</strong> {a.what_changes}</p>
                    <p className="mt-0.5 text-xs text-slate-600"><strong>{t('common.evidence')}</strong> {a.evidence}</p>
                    <div className="mt-1.5 flex flex-wrap gap-3 text-[11px] text-slate-600">
                      <span><strong>{t('cleanup.benefit')}</strong> {a.performance_benefit}</span>
                      <span><strong>{t('cleanup.reversibility')}</strong> {a.reversibility}</span>
                    </div>
                  </label>
                </div>
                <div className="text-end shrink-0">
                  <div className="text-lg font-extrabold text-blue-600" dir="ltr">{fmtGB(a.recoverable_gb)}</div>
                  <div className="text-[10px] text-slate-500">{a.item_count}</div>
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/* ==================== 16. SKILLS & TOOLS ==================== */
export function SkillsAndToolsPage({ bundle }: CommonProps) {
  const { t } = useI18n();
  const reg = bundle.tools_registry || {};
  const list = reg.registry || [];

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={reg.generated_at} note={t('tools.freshnessNote', { count: reg.total_entries || 0 })} />

      <BentoCard title={t('tools.title')} subtitle={t('tools.sub')}>
        <div className="overflow-x-auto">
          <table className="w-full text-start text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pe-3">{t('tools.colName')}</th>
                <th className="py-2 pe-3">{t('tools.colCategory')}</th>
                <th className="py-2 pe-3">{t('tools.colVersion')}</th>
                <th className="py-2 pe-3">{t('tools.colStatus')}</th>
                <th className="py-2 pe-3">{t('tools.colSecurity')}</th>
                <th className="py-2">{t('tools.colUsedFor')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {list.map((tool: any, i: number) => (
                <tr key={i} className="hover:bg-slate-50/70">
                  <td className="py-2.5 pe-3">
                    <div className="font-semibold text-slate-900">{tool.name}</div>
                    <div className="font-mono text-[10px] text-slate-400 truncate max-w-xs" dir="ltr">{tool.location}</div>
                  </td>
                  <td className="py-2.5 pe-3 text-slate-600">{tool.category}</td>
                  <td className="py-2.5 pe-3 font-mono text-[11px]" dir="ltr">{tool.version}</td>
                  <td className="py-2.5 pe-3"><Badge tone={String(tool.status || '').includes('Skipped') || String(tool.status || '').includes('Not') ? 'amber' : 'blue'}>{tool.status ?? '—'}</Badge></td>
                  <td className="py-2.5 pe-3 text-slate-600">{tool.security_verification}</td>
                  <td className="py-2.5 text-slate-600">{(tool.audit_tasks || []).join(', ')}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </BentoCard>
    </div>
  );
}

/* ==================== 17. AUDIT HISTORY ==================== */
export function AuditHistoryPage({ bundle, onTriggerRescan, scanStatus }: CommonProps) {
  const { t } = useI18n();
  const hist = bundle.audit_history?.snapshots || [];

  return (
    <div className="space-y-5">
      <BentoCard title={t('history.rescanTitle')} subtitle={t('history.rescanSub')}>
        <div className="flex flex-wrap gap-2">
          {[
            { id: 'all', label: t('history.catAll') },
            { id: 'system', label: t('history.catSystem') },
            { id: 'storage', label: t('history.catStorage') },
            { id: 'git', label: t('history.catGit') },
            { id: 'software', label: t('history.catSoftware') },
          ].map((c) => (
            <button
              key={c.id}
              disabled={scanStatus?.running}
              onClick={() => onTriggerRescan?.(c.id)}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:border-blue-300 hover:text-blue-600 disabled:opacity-50 cursor-pointer"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${scanStatus?.running ? 'animate-spin' : ''}`} /> {c.label}
            </button>
          ))}
        </div>
      </BentoCard>

      <BentoCard title={t('history.snapshotsTitle')} subtitle={t('history.snapshotsSub')}>
        <div className="overflow-x-auto">
          <table className="w-full text-start text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pe-3">{t('history.colSnapshotId')}</th>
                <th className="py-2 pe-3">{t('history.colTimestamp')}</th>
                <th className="py-2 pe-3">{t('history.colOverallHealth')}</th>
                <th className="py-2 pe-3">{t('history.colUsedStorage')}</th>
                <th className="py-2 pe-3">{t('history.colRecoverable')}</th>
                <th className="py-2 pe-3">{t('history.colFilesInspected')}</th>
                <th className="py-2">{t('history.colCriticalIssues')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {hist.map((s: any, idx: number) => {
                const prev = hist[idx + 1];
                const deltaUsed = prev ? Number(((s.kpis?.total_used_gb || 0) - (prev.kpis?.total_used_gb || 0)).toFixed(2)) : null;
                return (
                  <tr key={s.snapshot_id}>
                    <td className="py-2.5 pe-3 font-mono font-semibold text-slate-900" dir="ltr">{s.snapshot_id}</td>
                    <td className="py-2.5 pe-3 text-slate-600" dir="ltr">{fmtTime(s.timestamp)}</td>
                    <td className="py-2.5 pe-3"><Badge tone="blue"><span dir="ltr">{s.health_scores?.overall ?? '—'} / 100</span></Badge></td>
                    <td className="py-2.5 pe-3 font-mono" dir="ltr">
                      {fmtGB(s.kpis?.total_used_gb)}
                      {deltaUsed !== null && deltaUsed !== 0 && (
                        <span className={`ms-1.5 text-[10px] ${deltaUsed > 0 ? 'text-rose-600' : 'text-blue-600'}`}>
                          ({deltaUsed > 0 ? '+' : ''}{deltaUsed} GB)
                        </span>
                      )}
                    </td>
                    <td className="py-2.5 pe-3 font-mono text-blue-600" dir="ltr">{fmtGB(s.kpis?.estimated_recoverable_gb)}</td>
                    <td className="py-2.5 pe-3">{(s.kpis?.files_inspected || 0).toLocaleString()}</td>
                    <td className="py-2.5"><Badge tone={(s.kpis?.critical_issues_total || 0) > 0 ? 'coral' : 'blue'}>{s.kpis?.critical_issues_total || 0}</Badge></td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </BentoCard>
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
  settings = DEFAULT_ATLAS_SETTINGS,
  onSaveSettings,
  onSettingsImported,
  onSetLang,
  onUnignoreDuplicate,
  onToast,
}: CommonProps) {
  const { setLang, t } = useI18n();
  const [newRule, setNewRule] = useState('');
  const [saving, setSaving] = useState(false);
  const [confirmClearRule, setConfirmClearRule] = useState<string | null>(null);
  const [draftFontScale, setDraftFontScale] = useState<number>(settings.font_scale);
  const [draftProjectAge, setDraftProjectAge] = useState<number>(settings.min_project_age_days);
  const [draftThresholdGb, setDraftThresholdGb] = useState<number>(settings.tray_alert_threshold_gb ?? 5);
  const [draftIntervalHours, setDraftIntervalHours] = useState<number>(settings.tray_alert_interval_hours ?? 6);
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
      setUpdateError(e?.message || t('settings.updateError'));
    } finally {
      setUpdateBusy(false);
    }
  };

  useEffect(() => {
    setDraftFontScale(settings.font_scale);
  }, [settings.font_scale]);

  useEffect(() => {
    setDraftProjectAge(settings.min_project_age_days);
  }, [settings.min_project_age_days]);

  useEffect(() => {
    setDraftThresholdGb(settings.tray_alert_threshold_gb ?? 5);
  }, [settings.tray_alert_threshold_gb]);

  useEffect(() => {
    setDraftIntervalHours(settings.tray_alert_interval_hours ?? 6);
  }, [settings.tray_alert_interval_hours]);

  useEffect(() => {
    let active = true;
    void apiFetch('/api/platform/context-menu')
      .then((res) => (res.ok ? res.json() : null))
      .then((data) => {
        if (active && data && typeof data === 'object') {
          setContextMenuStatus(data);
        }
      })
      .catch(() => {
        // ignore if unavailable
      });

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
      .catch(() => {
        // ignore
      });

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
      onToast?.(e?.message || 'Failed to update Explorer context menu', 'error');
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
        body: JSON.stringify({ threshold_gb: draftThresholdGb, notify: false }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      const msg = data.message || data.summary || t('settings.growthCheckOk');
      setGrowthCheckNote(String(msg));
      onToast?.(t('settings.growthCheckOk'), 'success');
    } catch (e: any) {
      onToast?.(e?.message || 'Growth check failed', 'error');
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

  const addExclusion = async () => {
    const trimmed = newRule.trim();
    if (!trimmed) return;
    if (settings.exclusions.some((r) => r.toLowerCase() === trimmed.toLowerCase())) {
      setNewRule('');
      return;
    }
    setConfirmClearRule(null);
    const saved = await commitSettings({ ...settings, exclusions: [...settings.exclusions, trimmed] });
    if (saved) setNewRule(value => value.trim() === trimmed ? '' : value);
  };

  const removeExclusion = async (rule: string, confirmedClear = false) => {
    const nextExclusions = settings.exclusions.filter((r) => r !== rule);
    // API-02: clearing the final non-empty exclusion requires explicit confirmation
    if (nextExclusions.length === 0 && settings.exclusions.length > 0 && !confirmedClear) {
      setConfirmClearRule(rule);
      return;
    }
    setConfirmClearRule(null);
    await commitSettings(
      {
        ...settings,
        exclusions: nextExclusions,
      },
      nextExclusions.length === 0 ? { confirm_clear_exclusions: true } : undefined
    );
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
        if (isValidLang(saved.language)) {
          setLang(saved.language);
        }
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
      const text = await file.text();
      parsed = JSON.parse(text);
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

  return (
    <div className="space-y-5">
      {/* Interface Mode: Simple vs Advanced */}
      <BentoCard title={t('mode.settingsTitle')} subtitle={t('mode.settingsSub')}>
        <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3">
          <p className="text-xs text-slate-600 max-w-2xl">{t('mode.settingsHint')}</p>
          <div
            role="group"
            aria-label={t('mode.toggleAria')}
            className="inline-flex rounded-xl border border-slate-200 bg-slate-50 p-1 shrink-0"
          >
            <button
              type="button"
              aria-pressed={!settings.advanced_mode}
              disabled={saving}
              onClick={() => commitSettings({ ...settings, advanced_mode: false })}
              className={`rounded-lg px-3.5 py-1.5 text-xs font-semibold transition cursor-pointer ${
                !settings.advanced_mode
                  ? 'bg-blue-600 text-white shadow-2xs'
                  : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              {t('mode.simple')}
            </button>
            <button
              type="button"
              aria-pressed={!!settings.advanced_mode}
              disabled={saving}
              onClick={() => commitSettings({ ...settings, advanced_mode: true })}
              className={`rounded-lg px-3.5 py-1.5 text-xs font-semibold transition cursor-pointer ${
                settings.advanced_mode
                  ? 'bg-blue-600 text-white shadow-2xs'
                  : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              {t('mode.advanced')}
            </button>
          </div>
        </div>
      </BentoCard>

      {/* User Exclusions (WS5 + WS12 #3) */}
      <BentoCard title={t('settings.exclusionsTitle')} subtitle={t('settings.exclusionsSub')}>
        <div className="flex flex-col sm:flex-row gap-2">
          <input
            type="text"
            aria-label={t('settings.exclusionsTitle')}
            value={newRule}
            onChange={(e) => setNewRule(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && addExclusion()}
            placeholder={t('settings.exclusionPlaceholder')}
            className="flex-1 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-mono text-slate-800 outline-none focus:border-blue-400 focus:ring-2 focus:ring-blue-100"
            dir="ltr"
          />
          <button
            type="button"
            disabled={saving || !newRule.trim()}
            onClick={addExclusion}
            className="inline-flex items-center justify-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer shrink-0"
          >
            <Plus className="h-3.5 w-3.5" aria-hidden="true" /> {t('settings.addExclusion')}
          </button>
        </div>

        {confirmClearRule && (
          <div role="alert" className="mt-3 rounded-xl border border-amber-300 bg-amber-50 p-3 text-xs text-amber-950 flex flex-wrap items-center justify-between gap-2">
            <span>{t('settings.confirmClearPrompt', { rule: confirmClearRule })}</span>
            <div className="flex items-center gap-2">
              <button
                type="button"
                disabled={saving}
                onClick={() => removeExclusion(confirmClearRule, true)}
                className="rounded-lg bg-rose-600 px-3 py-1 font-semibold text-white hover:bg-rose-700 cursor-pointer"
              >
                {t('settings.confirmClearBtn')}
              </button>
              <button
                type="button"
                onClick={() => setConfirmClearRule(null)}
                className="rounded-lg border border-slate-300 bg-white px-3 py-1 font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                {t('common.cancel')}
              </button>
            </div>
          </div>
        )}

        {settings.exclusions.length === 0 ? (
          <p className="mt-3 text-xs text-slate-500">{t('settings.exclusionsEmpty')}</p>
        ) : (
          <ul className="mt-3 space-y-1.5">
            {settings.exclusions.map((rule) => (
              <li
                key={rule}
                className="flex items-center justify-between gap-2 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3 py-2 text-xs"
              >
                <span className="font-mono text-slate-800 break-all" dir="ltr">{rule}</span>
                <button
                  type="button"
                  disabled={saving}
                  onClick={() => removeExclusion(rule)}
                  aria-label={t('settings.removeExclusion', { rule })}
                  className="rounded-lg p-1.5 text-slate-500 hover:bg-rose-50 hover:text-rose-700 cursor-pointer shrink-0"
                >
                  <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                </button>
              </li>
            ))}
          </ul>
        )}
      </BentoCard>

      {/* HiDPI Scaling & Accessibility (WS12 #6) + Project Age Guard */}
      <div className="grid grid-cols-1 md:grid-cols-2 gap-5">
        <BentoCard title={t('settings.a11yTitle')} subtitle={t('settings.a11ySub')}>
          <div className="space-y-4">
            <div>
              <div className="flex items-center justify-between text-xs mb-1.5">
                <label htmlFor="atlas-font-scale" className="font-semibold text-slate-800">
                  {t('settings.fontScaleLabel')}
                </label>
                <span className="font-mono font-bold text-blue-700" dir="ltr">{draftFontScale}%</span>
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
                className="w-full accent-blue-600 cursor-pointer"
              />
              <div className="mt-2 flex flex-wrap gap-1.5">
                {[90, 100, 115, 125, 140, 150].map((pct) => (
                  <button
                    type="button"
                    key={pct}
                    aria-pressed={settings.font_scale === pct}
                    onClick={() => commitSettings({ ...settings, font_scale: pct })}
                    className={`rounded-lg border px-2.5 py-1 text-[11px] font-mono font-semibold cursor-pointer ${
                      settings.font_scale === pct
                        ? 'border-blue-600 bg-blue-600 text-white'
                        : 'border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                    }`}
                  >
                    {pct}%
                  </button>
                ))}
              </div>
            </div>

            <div className="pt-2 border-t border-slate-100">
              <label className="flex items-start gap-2.5 cursor-pointer text-xs">
                <input
                  type="checkbox"
                  checked={settings.reduced_motion}
                  onChange={(e) =>
                    commitSettings({ ...settings, reduced_motion: e.target.checked })
                  }
                  className="mt-0.5 h-4 w-4 rounded accent-blue-600 cursor-pointer shrink-0"
                />
                <span>
                  <span className="font-semibold text-slate-800 block">{t('settings.reducedMotionLabel')}</span>
                  <span className="text-[11px] text-slate-500">{t('settings.reducedMotionHint')}</span>
                </span>
              </label>
            </div>

            {/* Theme Mode (System / Warm Light / Dark) + WCAG AAA High-Contrast & Color-Blind Palettes */}
            <div className="pt-2 border-t border-slate-100 space-y-3">
              <div>
                <div className="block text-xs font-semibold text-slate-800 mb-1.5">
                  {t('settings.themeTitle')}
                </div>
                <div role="radiogroup" aria-label={t('settings.themeTitle')} className="grid grid-cols-3 gap-2">
                  {(
                    [
                      { id: 'system', label: t('settings.themeSystem'), icon: Monitor },
                      { id: 'light', label: t('settings.themeLight'), icon: Sun },
                      { id: 'dark', label: t('settings.themeDark'), icon: Moon },
                    ] as { id: ThemeMode; label: string; icon: React.ComponentType<any> }[]
                  ).map((opt) => {
                    const active = (settings.theme_mode || 'system') === opt.id && !settings.high_contrast;
                    const Icon = opt.icon;
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        onClick={() =>
                          commitSettings({ ...settings, theme_mode: opt.id, high_contrast: false })
                        }
                        className={`inline-flex items-center justify-center gap-1.5 rounded-xl border px-2.5 py-1.5 text-xs font-medium cursor-pointer ${
                          active
                            ? 'border-blue-600 bg-blue-50 text-blue-800 font-semibold'
                            : 'border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                        }`}
                      >
                        <Icon className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>{opt.label}</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <label className="flex items-start gap-2.5 cursor-pointer text-xs">
                <input
                  type="checkbox"
                  checked={!!settings.high_contrast}
                  onChange={(e) =>
                    commitSettings({ ...settings, high_contrast: e.target.checked })
                  }
                  className="mt-0.5 h-4 w-4 rounded accent-blue-600 cursor-pointer shrink-0"
                />
                <span>
                  <span className="font-semibold text-slate-800 block">{t('settings.highContrastLabel')}</span>
                  <span className="text-[11px] text-slate-500">
                    {t('settings.highContrastHint')}
                  </span>
                </span>
              </label>

              <div>
                <div className="block text-xs font-semibold text-slate-800 mb-1.5">
                  {t('settings.chartPaletteLabel')}
                </div>
                <div id="atlas-chart-palette" role="radiogroup" aria-label={t('settings.chartPaletteAria')} className="grid grid-cols-2 gap-2">
                  {(
                    [
                      { id: 'default', label: t('settings.paletteDefault') },
                      { id: 'okabe-ito', label: 'Okabe-Ito' },
                      { id: 'viridis', label: 'Viridis' },
                      { id: 'cividis', label: 'Cividis' },
                    ] as { id: ChartPaletteId; label: string }[]
                  ).map((p) => {
                    const active = (settings.chart_palette || 'default') === p.id;
                    return (
                      <button
                        key={p.id}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        onClick={() => commitSettings({ ...settings, chart_palette: p.id })}
                        className={`flex items-center justify-between gap-2 rounded-xl border px-2.5 py-1.5 text-xs font-medium cursor-pointer ${
                          active
                            ? 'border-blue-600 bg-blue-50 text-blue-800 font-semibold'
                            : 'border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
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
            </div>
          </div>
        </BentoCard>

        <BentoCard title={t('settings.projectAgeTitle')} subtitle={t('settings.projectAgeSub')}>
          <div className="flex items-center gap-3">
            <label htmlFor="atlas-project-age" className="text-xs font-semibold text-slate-700">
              {t('settings.projectAgeDays')}
            </label>
            <input
              id="atlas-project-age"
              type="number"
              min={1}
              max={365}
              value={draftProjectAge}
              onChange={(e) => {
                const v = Math.max(1, Math.min(365, Number(e.target.value) || 14));
                setDraftProjectAge(v);
              }}
              onBlur={() => {
                if (draftProjectAge !== settings.min_project_age_days) {
                  void commitSettings({ ...settings, min_project_age_days: draftProjectAge });
                }
              }}
              className="w-24 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono text-slate-800"
              dir="ltr"
            />
          </div>
        </BentoCard>
      </div>

      {/* Windows OS Integrations & Tray Growth Alerts (#13) */}
      <BentoCard title={t('settings.osIntegrationsTitle')} subtitle={t('settings.osIntegrationsSub')}>
        <div className="space-y-4">
          <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 pb-3 border-b border-slate-100">
            <div className="flex items-start gap-2.5">
              <FolderSearch className="h-4 w-4 text-blue-600 shrink-0 mt-0.5" aria-hidden="true" />
              <div className="text-xs">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-semibold text-slate-800">{t('settings.contextMenuLabel')}</span>
                  {contextMenuStatus && typeof contextMenuStatus.registered === 'boolean' && (
                    <Badge tone={contextMenuStatus.registered ? 'blue' : 'neutral'}>
                      {contextMenuStatus.registered
                        ? t('settings.contextMenuRegistered')
                        : t('settings.contextMenuNotRegistered')}
                    </Badge>
                  )}
                </div>
                <p className="text-[11px] text-slate-500 mt-0.5">{t('settings.contextMenuHint')}</p>
              </div>
            </div>
            <div className="flex items-center gap-2 shrink-0">
              <button
                type="button"
                disabled={contextMenuBusy}
                onClick={() => toggleContextMenu(!contextMenuStatus?.registered)}
                className={`rounded-xl px-3.5 py-2 text-xs font-semibold cursor-pointer disabled:opacity-50 ${
                  contextMenuStatus?.registered
                    ? 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                    : 'bg-blue-600 text-white hover:bg-blue-700'
                }`}
              >
                {contextMenuStatus?.registered
                  ? t('settings.contextMenuDisable')
                  : t('settings.contextMenuEnable')}
              </button>
            </div>
          </div>

          <ContextMenuLockInspectorRow onToast={onToast} />

          <div className="space-y-3">
            <label className="flex items-start gap-2.5 cursor-pointer text-xs">
              <input
                type="checkbox"
                checked={!!settings.tray_alerts_enabled}
                onChange={(e) =>
                  commitSettings({ ...settings, tray_alerts_enabled: e.target.checked })
                }
                className="mt-0.5 h-4 w-4 rounded accent-blue-600 cursor-pointer shrink-0"
              />
              <span>
                <span className="font-semibold text-slate-800 flex items-center gap-1.5">
                  <Bell className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />
                  {t('settings.trayAlertsLabel')}
                </span>
                <span className="text-[11px] text-slate-500 block mt-0.5">
                  {t('settings.trayAlertsHint')}
                </span>
              </span>
            </label>

            <div className="flex flex-wrap items-end gap-3 ps-6 text-xs">
              <div>
                <label htmlFor="atlas-tray-threshold" className="block text-[11px] font-semibold text-slate-700 mb-1">
                  {t('settings.trayThresholdLabel')}
                </label>
                <input
                  id="atlas-tray-threshold"
                  type="number"
                  min={1}
                  max={500}
                  value={draftThresholdGb}
                  onChange={(e) => setDraftThresholdGb(Math.max(1, Math.min(500, Number(e.target.value) || 5)))}
                  onBlur={() => {
                    if (draftThresholdGb !== (settings.tray_alert_threshold_gb ?? 5)) {
                      void commitSettings({ ...settings, tray_alert_threshold_gb: draftThresholdGb });
                    }
                  }}
                  className="w-24 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono text-slate-800"
                  dir="ltr"
                />
              </div>
              <div>
                <label htmlFor="atlas-tray-interval" className="block text-[11px] font-semibold text-slate-700 mb-1">
                  {t('settings.trayIntervalLabel')}
                </label>
                <input
                  id="atlas-tray-interval"
                  type="number"
                  min={1}
                  max={168}
                  value={draftIntervalHours}
                  onChange={(e) => setDraftIntervalHours(Math.max(1, Math.min(168, Number(e.target.value) || 6)))}
                  onBlur={() => {
                    if (draftIntervalHours !== (settings.tray_alert_interval_hours ?? 6)) {
                      void commitSettings({ ...settings, tray_alert_interval_hours: draftIntervalHours });
                    }
                  }}
                  className="w-24 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono text-slate-800"
                  dir="ltr"
                />
              </div>
              <button
                type="button"
                disabled={growthCheckBusy}
                onClick={runGrowthCheck}
                className="inline-flex items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${growthCheckBusy ? 'animate-spin' : ''}`} aria-hidden="true" />
                {growthCheckBusy ? t('settings.growthCheckRunning') : t('settings.growthCheckBtn')}
              </button>
            </div>
            {growthCheckNote && (
              <div role="status" className="ps-6 text-[11px] text-slate-600">
                {growthCheckNote}
              </div>
            )}
          </div>
        </div>
      </BentoCard>

      {/* Ignored Duplicate Groups (WS12 #5) */}
      <BentoCard
        title={t('settings.ignoredDupsTitle')}
        subtitle={t('settings.ignoredDupsSub', { count: settings.ignored_duplicate_groups.length })}
      >
        {settings.ignored_duplicate_groups.length === 0 ? (
          <p className="text-xs text-slate-500">{t('settings.ignoredDupsEmpty')}</p>
        ) : (
          <ul className="space-y-1.5">
            {settings.ignored_duplicate_groups.map((hash) => (
              <li
                key={hash}
                className="flex items-center justify-between gap-2 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3 py-2 text-xs"
              >
                <span className="flex items-center gap-2 font-mono text-slate-700 truncate" dir="ltr">
                  <EyeOff className="h-3.5 w-3.5 text-slate-400 shrink-0" aria-hidden="true" />
                  {hash}
                </span>
                <button
                  type="button"
                  onClick={() => onUnignoreDuplicate?.(hash)}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-semibold text-slate-700 hover:bg-blue-50 hover:text-blue-700 cursor-pointer shrink-0"
                >
                  <RotateCcw className="h-3 w-3" aria-hidden="true" /> {t('settings.unignoreBtn')}
                </button>
              </li>
            ))}
          </ul>
        )}
      </BentoCard>

      <div className="grid grid-cols-1 md:grid-cols-2 gap-5">
        <BentoCard title={t('settings.langTitle')} subtitle={t('settings.langSub')} className="overflow-visible">
          <LanguageSelector variant="full" onSelectLang={onSetLang} />
        </BentoCard>

        <BentoCard title={t('settings.exportTitle')} subtitle={t('settings.exportSub')}>
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              onClick={() => exportJSON(bundle, 'atlas_complete_audit_bundle.json')}
              className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" /> {t('settings.exportJson')}
            </button>
            <button
              type="button"
              onClick={() => exportCSV(bundle.cleanup_plan?.actions || [], 'atlas_cleanup_plan.csv')}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" /> {t('settings.exportCsv')}
            </button>
            <button
              type="button"
              onClick={() => exportAuditReport(bundle, 'csv', settings.chart_palette)}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" /> {t('settings.exportWizTreeCsv')}
            </button>
            <button
              type="button"
              onClick={() => exportAuditReport(bundle, 'html', settings.chart_palette)}
              className="inline-flex items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3.5 py-2 text-xs font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" /> {t('settings.exportStandaloneHtml')}
            </button>
          </div>
        </BentoCard>
      </div>

      <BentoCard title={t('settings.policyExportTitle')} subtitle={t('settings.policyExportSub')}>
        <div className="space-y-3 text-xs">
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              disabled={policyBusy}
              onClick={handleExportPolicy}
              className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" /> {t('settings.policyExportBtn')}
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
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
            >
              <Upload className="h-3.5 w-3.5" aria-hidden="true" /> {t('settings.policyImportBtn')}
            </button>
          </div>
          <p className="text-[11px] text-slate-500">{t('settings.policySecurityNote')}</p>
          {pendingPolicyImport && (
            <div role="alert" className="rounded-xl border border-amber-300 bg-amber-50 p-3 text-amber-950 flex flex-wrap items-center justify-between gap-2">
              <span>{t('settings.policyClearConfirmPrompt')}</span>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  disabled={policyBusy}
                  onClick={() => submitPolicyImport(pendingPolicyImport, true)}
                  className="rounded-lg bg-rose-600 px-3 py-1 font-semibold text-white hover:bg-rose-700 cursor-pointer"
                >
                  {t('settings.policyClearConfirmBtn')}
                </button>
                <button
                  type="button"
                  onClick={() => setPendingPolicyImport(null)}
                  className="rounded-lg border border-slate-300 bg-white px-3 py-1 font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('common.cancel')}
                </button>
              </div>
            </div>
          )}
          {policyError && (
            <div role="alert" className="rounded-xl border border-rose-200 bg-rose-50 p-3 text-rose-800 flex items-start gap-2">
              <AlertTriangle className="h-4 w-4 text-rose-600 shrink-0 mt-0.5" aria-hidden="true" />
              <span>{policyError}</span>
            </div>
          )}
          {policySuccess && (
            <div role="status" className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-blue-900">
              {policySuccess}
            </div>
          )}
        </div>
      </BentoCard>

      <ProfileTomlCard onToast={onToast} onImported={onSettingsImported} />

      <BentoCard title={t('settings.favoritesTitle')} subtitle={t('settings.favoritesSub', { count: favorites.length })}>
        {favorites.length === 0 ? (
          <p className="text-xs text-slate-500">{t('settings.favoritesEmpty')}</p>
        ) : (
          <div className="space-y-2">
            {favorites.map((p) => (
              <div key={p} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs">
                <span className="font-mono text-slate-700 truncate pe-2" dir="ltr">{p}</span>
                <PathActions path={p} favorites={favorites} onToggleFavorite={onToggleFavorite} />
              </div>
            ))}
          </div>
        )}
      </BentoCard>

      <BentoCard title={t('settings.updateTitle')} subtitle={t('settings.updateSub')}>
        <div className="space-y-3 text-xs">
          <button
            type="button"
            disabled={updateBusy}
            onClick={() => void handleCheckUpdates()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${updateBusy ? 'animate-spin' : ''}`} aria-hidden="true" />
            {updateBusy ? t('settings.updateChecking') : t('settings.updateCheckBtn')}
          </button>
          {updateError && (
            <div role="alert" className="rounded-xl border border-rose-200 bg-rose-50 p-3 text-rose-800">
              {updateError}
            </div>
          )}
          {updateResult && (
            <div role="status" className="space-y-2.5 rounded-xl border border-slate-200 bg-slate-50/70 p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-semibold text-slate-900">
                  {updateResult.update_available
                    ? t('settings.updateAvailable', { latest: updateResult.latest_version, current: updateResult.current_version })
                    : t('settings.updateUpToDate', { current: updateResult.current_version })}
                </span>
                {updateResult.release_url?.startsWith(TRUSTED_RELEASE_PREFIX) && (
                  <a
                    href={updateResult.release_url}
                    target="_blank"
                    rel="noreferrer noopener"
                    className="font-semibold text-blue-700 underline hover:text-blue-800"
                  >
                    {t('settings.updateReleaseLink')}
                  </a>
                )}
              </div>
              {updateResult.highlights && <p className="text-[11px] text-slate-600">{updateResult.highlights}</p>}
              {updateResult.sha256_sums && Object.keys(updateResult.sha256_sums).length > 0 && (
                <div className="overflow-x-auto">
                  <div className="text-[11px] font-semibold text-slate-700 mb-1">{t('settings.updateShaTitle')}</div>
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
        </div>
      </BentoCard>

      <BentoCard title={t('settings.privacyTitle')} subtitle={t('settings.privacySub')}>
        <div className="flex items-start gap-3 text-xs text-slate-600">
          <ShieldCheck className="h-5 w-5 text-blue-600 shrink-0 mt-0.5" aria-hidden="true" />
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
      </BentoCard>
    </div>
  );
}
