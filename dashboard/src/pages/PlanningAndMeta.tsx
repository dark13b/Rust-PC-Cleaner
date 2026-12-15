import React, { useMemo, useState } from 'react';
import { motion } from 'framer-motion';
import { BarChart, Bar, XAxis, YAxis, Tooltip, ResponsiveContainer, Legend } from 'recharts';
import { CheckSquare, Square, Download, RefreshCw, Star, ShieldCheck, Globe, Sparkles } from 'lucide-react';
import { AtlasBundle, Lang, PageId, exportCSV, exportJSON, fmtGB, fmtTime } from '../types';
import { Badge, BentoCard, FreshnessBar, PathActions, severityTone } from '../components/UiPrimitives';
import { fireConfettiBurst, playSpellSound } from '../components/DesignSpells';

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
    { state: 'Before Cleanup', UsedGB: Number(usedBefore.toFixed(1)), FreeGB: Number(freeBefore.toFixed(1)) },
    {
      state: 'After Selected Plan',
      UsedGB: Number(Math.max(0, usedBefore - selectedGB).toFixed(1)),
      FreeGB: Number((freeBefore + selectedGB).toFixed(1)),
    },
  ];

  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={plan.generated_at}
        note="Approval Queue Preview Only — Zero files are deleted automatically. Disjoint calculations prevent double-counting."
      />

      {/* Interactive Calculator & Before/After Simulation */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        <BentoCard
          className="lg:col-span-5 bg-gradient-to-br from-white to-blue-50/40"
          title="Interactive Recovery Calculator"
          subtitle="Toggle cleanup actions below to simulate storage recovery"
        >
          <div className="text-4xl font-extrabold tracking-tight text-blue-600">{fmtGB(selectedGB)}</div>
          <p className="mt-1 text-xs text-slate-500">
            Selected from {fmtGB(plan.totals?.total_recoverable_gb)} total estimated recoverable storage
          </p>
          <div className="mt-4 grid grid-cols-3 gap-2 text-center text-xs">
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-400">Low-Risk</div>
              <div className="font-bold text-blue-600">{fmtGB(plan.totals?.low_risk_gb)}</div>
            </div>
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-400">Moderate</div>
              <div className="font-bold text-amber-600">{fmtGB(plan.totals?.moderate_risk_gb)}</div>
            </div>
            <div className="rounded-xl bg-white border border-slate-100 p-2.5">
              <div className="text-[10px] text-slate-400">Archive</div>
              <div className="font-bold text-violet-600">{fmtGB(plan.totals?.archive_gb)}</div>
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
              <Download className="h-3.5 w-3.5" /> Export Approval Queue (CSV)
            </button>
            <button
              onClick={() => fireConfettiBurst()}
              className="inline-flex items-center gap-1.5 rounded-xl border border-violet-200 bg-violet-50 px-3 py-2 text-xs font-semibold text-violet-700 hover:bg-violet-100 cursor-pointer"
            >
              <Sparkles className="h-3.5 w-3.5" /> Preview Celebration
            </button>
          </div>
        </BentoCard>

        <BentoCard className="lg:col-span-7" title="Before vs. After Storage Simulation" subtitle="Projected total local storage impact of your selected actions">
          <div className="h-56">
            <ResponsiveContainer width="100%" height="100%">
              <BarChart data={simData} layout="vertical" margin={{ left: 30, right: 20 }}>
                <XAxis type="number" tick={{ fontSize: 11 }} />
                <YAxis type="category" dataKey="state" width={120} tick={{ fontSize: 11 }} />
                <Tooltip formatter={(v: any) => [`${v} GB`]} />
                <Legend />
                <Bar dataKey="UsedGB" stackId="a" fill="#7C3AED" name="Used (GB)" radius={[0, 0, 0, 0]} />
                <Bar dataKey="FreeGB" stackId="a" fill="#3B82F6" name="Free (GB)" radius={[0, 8, 8, 0]} />
              </BarChart>
            </ResponsiveContainer>
          </div>
        </BentoCard>
      </div>

      {/* Filters + Action Cards */}
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-xs font-medium text-slate-500">Risk:</span>
        {['All', 'Low-Risk', 'Moderate-Risk', 'Archive'].map((r) => (
          <button
            key={r}
            onClick={() => setRiskFilter(r)}
            className={`rounded-xl px-3 py-1.5 text-xs font-medium cursor-pointer ${riskFilter === r ? 'bg-blue-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
          >
            {r}
          </button>
        ))}
        <span className="ml-3 text-xs font-medium text-slate-500">Confidence:</span>
        {['All', 'High', 'Medium'].map((c) => (
          <button
            key={c}
            onClick={() => setConfFilter(c)}
            className={`rounded-xl px-3 py-1.5 text-xs font-medium cursor-pointer ${confFilter === c ? 'bg-violet-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
          >
            {c}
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
                  <div className="mt-0.5 text-blue-600">
                    {checked ? <CheckSquare className="h-5 w-5" /> : <Square className="h-5 w-5 text-slate-300" />}
                  </div>
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-bold text-slate-900">{a.title}</span>
                      <Badge tone={severityTone(a.risk_tier)}>{a.risk_tier}</Badge>
                      <Badge tone="neutral">{a.timeline}</Badge>
                      <Badge tone="violet">Confidence: {a.confidence}</Badge>
                    </div>
                    <p className="mt-1.5 text-xs text-slate-600"><strong>What changes:</strong> {a.what_changes}</p>
                    <p className="mt-0.5 text-xs text-slate-500"><strong>Evidence:</strong> {a.evidence}</p>
                    <div className="mt-1.5 flex flex-wrap gap-3 text-[11px] text-slate-500">
                      <span><strong>Benefit:</strong> {a.performance_benefit}</span>
                      <span><strong>Reversibility:</strong> {a.reversibility}</span>
                    </div>
                  </div>
                </div>
                <div className="text-right shrink-0">
                  <div className="text-lg font-extrabold text-blue-600">{fmtGB(a.recoverable_gb)}</div>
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
  const reg = bundle.tools_registry || {};
  const list = reg.registry || [];

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={reg.generated_at} note={`${reg.total_entries || 0} audited tools, runtimes, libraries, and skills`} />

      <BentoCard title="Audit Tools & Skills Registry" subtitle="Complete provenance, version, location, and security verification status">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pr-3">Name</th>
                <th className="py-2 pr-3">Category</th>
                <th className="py-2 pr-3">Version</th>
                <th className="py-2 pr-3">Status</th>
                <th className="py-2 pr-3">Security Verification</th>
                <th className="py-2">Used For</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {list.map((t: any, i: number) => (
                <tr key={i} className="hover:bg-slate-50/70">
                  <td className="py-2.5 pr-3">
                    <div className="font-semibold text-slate-900">{t.name}</div>
                    <div className="font-mono text-[10px] text-slate-400 truncate max-w-xs">{t.location}</div>
                  </td>
                  <td className="py-2.5 pr-3 text-slate-600">{t.category}</td>
                  <td className="py-2.5 pr-3 font-mono text-[11px]">{t.version}</td>
                  <td className="py-2.5 pr-3"><Badge tone={String(t.status || '').includes('Skipped') || String(t.status || '').includes('Not') ? 'amber' : 'blue'}>{t.status ?? '—'}</Badge></td>
                  <td className="py-2.5 pr-3 text-slate-600">{t.security_verification}</td>
                  <td className="py-2.5 text-slate-600">{(t.audit_tasks || []).join(', ')}</td>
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
  const hist = bundle.audit_history?.snapshots || [];

  return (
    <div className="space-y-5">
      <BentoCard
        title="Rescan Individual Audit Categories"
        subtitle="Runs read-only collectors locally and appends a new snapshot to atlas.db"
      >
        <div className="flex flex-wrap gap-2">
          {[
            { id: 'all', label: 'Full PC Rescan' },
            { id: 'system', label: 'System & Hardware' },
            { id: 'storage', label: 'Storage & Duplicates' },
            { id: 'git', label: 'Git & Worktrees' },
            { id: 'software', label: 'Software, OS & Security' },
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

      <BentoCard title="Recorded Audit Snapshots" subtitle="Compare health scores, used storage, and recoverable space across scans">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pr-3">Snapshot ID</th>
                <th className="py-2 pr-3">Timestamp</th>
                <th className="py-2 pr-3">Overall Health</th>
                <th className="py-2 pr-3">Used Storage</th>
                <th className="py-2 pr-3">Recoverable</th>
                <th className="py-2 pr-3">Files Inspected</th>
                <th className="py-2">Critical Issues</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {hist.map((s: any, idx: number) => {
                const prev = hist[idx + 1];
                const deltaUsed = prev ? Number(((s.kpis?.total_used_gb || 0) - (prev.kpis?.total_used_gb || 0)).toFixed(2)) : null;
                return (
                  <tr key={s.snapshot_id}>
                    <td className="py-2.5 pr-3 font-mono font-semibold text-slate-900">{s.snapshot_id}</td>
                    <td className="py-2.5 pr-3 text-slate-600">{fmtTime(s.timestamp)}</td>
                    <td className="py-2.5 pr-3"><Badge tone="blue">{s.health_scores?.overall ?? '—'} / 100</Badge></td>
                    <td className="py-2.5 pr-3 font-mono">
                      {fmtGB(s.kpis?.total_used_gb)}
                      {deltaUsed !== null && deltaUsed !== 0 && (
                        <span className={`ml-1.5 text-[10px] ${deltaUsed > 0 ? 'text-rose-600' : 'text-blue-600'}`}>
                          ({deltaUsed > 0 ? '+' : ''}{deltaUsed} GB)
                        </span>
                      )}
                    </td>
                    <td className="py-2.5 pr-3 font-mono text-blue-600">{fmtGB(s.kpis?.estimated_recoverable_gb)}</td>
                    <td className="py-2.5 pr-3">{(s.kpis?.files_inspected || 0).toLocaleString()}</td>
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
export function SettingsPage({ bundle, favorites, onToggleFavorite, lang, onSetLang }: CommonProps) {
  return (
    <div className="space-y-5">
      <div className="grid grid-cols-1 md:grid-cols-2 gap-5">
        <BentoCard title="Language & Localization" subtitle="Switch between English and Arabic (RTL)">
          <div className="flex gap-2">
            <button
              onClick={() => onSetLang('en')}
              className={`inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold cursor-pointer ${lang === 'en' ? 'bg-blue-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
            >
              <Globe className="h-3.5 w-3.5" /> English
            </button>
            <button
              onClick={() => onSetLang('ar')}
              className={`inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold cursor-pointer ${lang === 'ar' ? 'bg-blue-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
            >
              <Globe className="h-3.5 w-3.5" /> العربية (Arabic)
            </button>
          </div>
        </BentoCard>

        <BentoCard title="Export Local Audit Data" subtitle="Download complete structured JSON or CSV reports">
          <div className="flex flex-wrap gap-2">
            <button
              onClick={() => exportJSON(bundle, 'atlas_complete_audit_bundle.json')}
              className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" /> Export Full Bundle (JSON)
            </button>
            <button
              onClick={() => exportCSV(bundle.cleanup_plan?.actions || [], 'atlas_cleanup_plan.csv')}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" /> Cleanup Plan (CSV)
            </button>
          </div>
        </BentoCard>
      </div>

      <BentoCard title="Pinned Favorites" subtitle={`${favorites.length} pinned path(s) stored locally in your browser`}>
        {favorites.length === 0 ? (
          <p className="text-xs text-slate-500">Click the star icon next to any folder, file, or repository to pin it here.</p>
        ) : (
          <div className="space-y-2">
            {favorites.map((p) => (
              <div key={p} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs">
                <span className="font-mono text-slate-700 truncate pr-2">{p}</span>
                <PathActions path={p} favorites={favorites} onToggleFavorite={onToggleFavorite} />
              </div>
            ))}
          </div>
        )}
      </BentoCard>

      <BentoCard title="Privacy & Safety Architecture" subtitle="Localhost-only guarantee">
        <div className="flex items-start gap-3 text-xs text-slate-600">
          <ShieldCheck className="h-5 w-5 text-blue-600 shrink-0 mt-0.5" />
          <p>
            ATLAS binds exclusively to <code className="font-mono text-slate-900">127.0.0.1:8742</code>. All audit data is stored locally in JSON and SQLite (<code className="font-mono text-slate-900">data/atlas.db</code>). Zero personal files, credentials, or telemetry are ever uploaded externally, and no cleanup action executes without explicit user approval.
          </p>
        </div>
      </BentoCard>
    </div>
  );
}
