import React, { useMemo, useState } from 'react';
import { BarChart, Bar, XAxis, YAxis, Tooltip, ResponsiveContainer, Legend } from 'recharts';
import { CheckSquare, Square, Download, RefreshCw, ShieldCheck, Sparkles } from 'lucide-react';
import { AtlasBundle, Lang, PageId, exportCSV, exportJSON, fmtGB, fmtTime } from '../types';
import { useI18n } from '../i18n';
import { Badge, BentoCard, FreshnessBar, PathActions, severityTone } from '../components/UiPrimitives';
import { fireConfettiBurst } from '../components/DesignSpells';
import { LanguageSelector } from '../components/LanguageSelector';

interface CommonProps {
  bundle: AtlasBundle;
  favorites: string[];
  onToggleFavorite: (p: string) => void;
  onNavigate: (p: PageId) => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
  lang: Lang;
  onSetLang: (l: Lang) => void;
  onTriggerRescan: (cat: string) => void;
  scanStatus: any;
}

/* ==================== 15. CLEANUP PLANNER ==================== */
export function CleanupPlannerPage({ bundle }: CommonProps) {
  const { t } = useI18n();
  const plan = bundle.cleanup_plan || {};
  const actions = plan.actions || [];
  const storageSum = bundle.storage?.summary || {};
  const [selected, setSelected] = useState<Record<string, boolean>>(() => {
    const init: Record<string, boolean> = {};
    actions.forEach((a: any) => {
      if (a.risk_tier === 'Low-Risk') init[a.id] = true;
    });
    return init;
  });
  const [riskFilter, setRiskFilter] = useState<string>('All');
  const [confFilter, setConfFilter] = useState<string>('All');

  const filtered = actions.filter((a: any) => {
    if (riskFilter !== 'All' && a.risk_tier !== riskFilter) return false;
    if (confFilter !== 'All' && a.confidence !== confFilter) return false;
    return true;
  });

  const selectedGB = useMemo(
    () => actions.reduce((acc: number, a: any) => (selected[a.id] ? acc + (a.recoverable_gb || 0) : acc), 0),
    [actions, selected]
  );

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

  const riskOptions = [
    { id: 'All', label: t('common.all') },
    { id: 'Low-Risk', label: t('cleanup.lowRisk') },
    { id: 'Moderate-Risk', label: t('cleanup.moderate') },
    { id: 'Archive', label: t('cleanup.archive') },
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
          <p className="mt-1 text-xs text-slate-500">
            {t('cleanup.selectedFrom', { size: fmtGB(plan.totals?.total_recoverable_gb) })}
          </p>
          <div className="mt-4 grid grid-cols-3 gap-2 text-center text-xs">
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-400">{t('cleanup.lowRisk')}</div>
              <div className="font-bold text-blue-600" dir="ltr">{fmtGB(plan.totals?.low_risk_gb)}</div>
            </div>
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-400">{t('cleanup.moderate')}</div>
              <div className="font-bold text-amber-600" dir="ltr">{fmtGB(plan.totals?.moderate_risk_gb)}</div>
            </div>
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-400">{t('cleanup.archive')}</div>
              <div className="font-bold text-violet-600" dir="ltr">{fmtGB(plan.totals?.archive_gb)}</div>
            </div>
          </div>
          <div className="mt-4 flex flex-wrap gap-2">
            <button
              onClick={() => {
                fireConfettiBurst();
                exportCSV(actions.filter((a: any) => selected[a.id]), 'atlas_approved_cleanup_queue.csv');
              }}
              className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" /> {t('cleanup.exportCsv')}
            </button>
            <button
              onClick={() => fireConfettiBurst()}
              className="inline-flex items-center gap-1.5 rounded-xl border border-violet-200 bg-violet-50 px-3 py-2 text-xs font-semibold text-violet-700 hover:bg-violet-100 cursor-pointer"
            >
              <Sparkles className="h-3.5 w-3.5" /> {t('cleanup.previewCelebration')}
            </button>
          </div>
        </BentoCard>

        <BentoCard className="lg:col-span-7" title={t('cleanup.simTitle')} subtitle={t('cleanup.simSub')}>
          <div className="h-56" dir="ltr">
            <ResponsiveContainer width="100%" height="100%">
              <BarChart data={simData} layout="vertical" margin={{ left: 30, right: 20 }}>
                <XAxis type="number" tick={{ fontSize: 11 }} />
                <YAxis type="category" dataKey="state" width={120} tick={{ fontSize: 11 }} />
                <Tooltip formatter={(v: any) => [`${v} GB`]} />
                <Legend />
                <Bar dataKey="UsedGB" stackId="a" fill="#7C3AED" name={t('cleanup.usedGb')} radius={[0, 0, 0, 0]} />
                <Bar dataKey="FreeGB" stackId="a" fill="#3B82F6" name={t('cleanup.freeGb')} radius={[0, 8, 8, 0]} />
              </BarChart>
            </ResponsiveContainer>
          </div>
        </BentoCard>
      </div>

      {/* Filters + Action Cards */}
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-xs font-medium text-slate-500">{t('cleanup.riskLabel')}</span>
        {riskOptions.map((r) => (
          <button
            key={r.id}
            onClick={() => setRiskFilter(r.id)}
            className={`rounded-xl px-3 py-1.5 text-xs font-medium cursor-pointer ${riskFilter === r.id ? 'bg-blue-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
          >
            {r.label}
          </button>
        ))}
        <span className="ms-3 text-xs font-medium text-slate-500">{t('cleanup.confidenceLabel')}</span>
        {['All', 'High', 'Medium'].map((c) => (
          <button
            key={c}
            onClick={() => setConfFilter(c)}
            className={`rounded-xl px-3 py-1.5 text-xs font-medium cursor-pointer ${confFilter === c ? 'bg-violet-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
          >
            {c === 'All' ? t('common.all') : c}
          </button>
        ))}
      </div>

      <div className="space-y-3">
        {filtered.map((a: any) => {
          const checked = !!selected[a.id];
          return (
            <div
              key={a.id}
              onClick={() => setSelected({ ...selected, [a.id]: !checked })}
              className={`bento-card p-4 cursor-pointer transition ${checked ? 'border-blue-300 bg-blue-50/20' : ''}`}
            >
              <div className="flex items-start justify-between gap-3">
                <div className="flex items-start gap-3">
                  <div className="mt-0.5 text-blue-600 shrink-0">
                    {checked ? <CheckSquare className="h-5 w-5" /> : <Square className="h-5 w-5 text-slate-300" />}
                  </div>
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-bold text-slate-900">{a.title}</span>
                      <Badge tone={severityTone(a.risk_tier)}>{a.risk_tier}</Badge>
                      <Badge tone="neutral">{a.timeline}</Badge>
                      <Badge tone="violet">{t('cleanup.confidenceBadge', { level: a.confidence })}</Badge>
                    </div>
                    <p className="mt-1.5 text-xs text-slate-600"><strong>{t('cleanup.whatChanges')}</strong> {a.what_changes}</p>
                    <p className="mt-0.5 text-xs text-slate-500"><strong>{t('common.evidence')}</strong> {a.evidence}</p>
                    <div className="mt-1.5 flex flex-wrap gap-3 text-[11px] text-slate-500">
                      <span><strong>{t('cleanup.benefit')}</strong> {a.performance_benefit}</span>
                      <span><strong>{t('cleanup.reversibility')}</strong> {a.reversibility}</span>
                    </div>
                  </div>
                </div>
                <div className="text-end shrink-0">
                  <div className="text-lg font-extrabold text-blue-600" dir="ltr">{fmtGB(a.recoverable_gb)}</div>
                  <div className="text-[10px] text-slate-400">{a.item_count}</div>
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
              onClick={() => onTriggerRescan(c.id)}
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
export function SettingsPage({ bundle, favorites, onToggleFavorite }: CommonProps) {
  const { t } = useI18n();

  return (
    <div className="space-y-5">
      <div className="grid grid-cols-1 md:grid-cols-2 gap-5">
        <BentoCard title={t('settings.langTitle')} subtitle={t('settings.langSub')} className="overflow-visible">
          <LanguageSelector variant="full" />
        </BentoCard>

        <BentoCard title={t('settings.exportTitle')} subtitle={t('settings.exportSub')}>
          <div className="flex flex-wrap gap-2">
            <button
              onClick={() => exportJSON(bundle, 'atlas_complete_audit_bundle.json')}
              className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" /> {t('settings.exportJson')}
            </button>
            <button
              onClick={() => exportCSV(bundle.cleanup_plan?.actions || [], 'atlas_cleanup_plan.csv')}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" /> {t('settings.exportCsv')}
            </button>
          </div>
        </BentoCard>
      </div>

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

      <BentoCard title={t('settings.privacyTitle')} subtitle={t('settings.privacySub')}>
        <div className="flex items-start gap-3 text-xs text-slate-600">
          <ShieldCheck className="h-5 w-5 text-blue-600 shrink-0 mt-0.5" />
          <p>{t('settings.privacyBody', { host: '127.0.0.1:8742', db: 'data/atlas.db' })}</p>
        </div>
      </BentoCard>
    </div>
  );
}
