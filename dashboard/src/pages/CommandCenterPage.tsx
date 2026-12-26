import React, { useMemo, useState } from 'react';
import { DonutChart } from '../components/Charts';
import { ChevronDown, ChevronRight, HardDrive, RefreshCw } from 'lucide-react';
import { CommonProps, PageId, fmtGB } from '../types';
import { useI18n } from '../i18n';
import {
  Badge, BentoCard, ChartTableToggle, LimitationsBox, getChartPalette, severityTone,
} from '../components/UiPrimitives';
import { RollingNumber } from '../components/UxPrimitives';
import { WhatGrewPanel } from '../components/WhatGrewPanel';
import { OllamaAuditorPanel, SpaceStoryCard } from '../components/Phase5CorePanels';

interface ReviewRow {
  id: string;
  title: string;
  detail: string;
  sizeLabel?: string;
  badge?: string;
  badgeTone?: 'coral' | 'amber' | 'blue' | 'neutral';
  page: PageId;
  path?: string;
}

const DEFAULT_REVIEW_CAP = 5;

export function CommandCenterPage({
  bundle,
  onNavigate,
  onInspectPath,
  onRequestRecycle,
  onTriggerRescan,
  scanStatus,
  settings,
}: CommonProps) {
  const { t } = useI18n();
  const palette = getChartPalette(settings?.chart_palette);
  const [classMixView, setClassMixView] = useState<'chart' | 'table'>('chart');
  const [showAllReview, setShowAllReview] = useState(false);
  const [showAllRecs, setShowAllRecs] = useState(false);

  const sum = bundle.summary || {};
  const hs = sum.health_scores || {};
  const k = sum.kpis || {};
  const drives = bundle.storage?.drives || [];
  const actions = bundle.cleanup_plan?.actions || [];
  const items = bundle.classification?.items || [];
  const criticals = items.filter((i: any) => i.classification === 'Critical Issue');
  const isFirstRun = (bundle.storage?.summary?.total_files_inspected || 0) === 0;
  const isScanning = !!scanStatus?.running;
  const latestScanLog = scanStatus?.log_tail?.[scanStatus.log_tail.length - 1];

  const totalCapacityGb = useMemo(
    () => drives.reduce((acc: number, d: any) => acc + Math.max(0, Number(d.total_gb || 0)), 0),
    [drives]
  );
  const totalUsedGb = useMemo(
    () => drives.reduce((acc: number, d: any) => acc + Math.max(0, Number(d.used_gb || 0)), 0),
    [drives]
  );
  const totalFreeGb = useMemo(
    () => drives.reduce((acc: number, d: any) => acc + Math.max(0, Number(d.free_gb || 0)), 0),
    [drives]
  );
  const reclaimableGb = Number(k.estimated_recoverable_gb || bundle.cleanup_plan?.totals?.total_recoverable_gb || 0);
  const dupGb = Number(bundle.duplicates?.summary?.total_recoverable_gb || 0);

  const capacitySegments = useMemo(() => {
    if (totalCapacityGb <= 0) return [];
    const safeDup = Math.min(dupGb, totalUsedGb);
    const safeClean = Math.min(Math.max(0, reclaimableGb - safeDup), Math.max(0, totalUsedGb - safeDup));
    const otherUsed = Math.max(0, totalUsedGb - safeClean - safeDup);
    return [
      { id: 'reclaim', label: 'Ready to clean', gb: safeClean, color: '#1D4ED8' },
      { id: 'dups', label: 'Duplicates', gb: safeDup, color: '#0D9488' },
      { id: 'used', label: 'Files & apps', gb: otherUsed, color: '#64748B' },
      { id: 'free', label: 'Free', gb: totalFreeGb, color: '#E6E4DF' },
    ].filter((seg) => seg.gb > 0);
  }, [totalCapacityGb, totalUsedGb, totalFreeGb, reclaimableGb, dupGb]);

  const reviewRows = useMemo<ReviewRow[]>(() => {
    const rows: ReviewRow[] = [];

    for (const c of criticals) {
      rows.push({
        id: `crit-${c.id}`,
        title: c.title || 'Critical issue',
        detail: c.recommended_action || '',
        badge: 'Needs check',
        badgeTone: 'coral',
        page: 'os_health',
      });
    }

    const repos: any[] = Array.isArray(bundle.git_repos?.repos) ? bundle.git_repos.repos : [];
    for (const r of repos) {
      const isDirty = Boolean(r.dirty || r.uncommitted_changes || Number(r.unpushed_commits || 0) > 0);
      if (isDirty) {
        rows.push({
          id: `git-${r.path || r.name}`,
          title: r.name || String(r.path || '').split('\\').pop() || 'Repository',
          detail: r.path || '',
          badge: 'dirty',
          badgeTone: 'amber',
          page: 'git',
          path: r.path,
        });
      }
    }

    const wtList: any[] = Array.isArray(bundle.worktrees?.worktrees) ? bundle.worktrees.worktrees : [];
    for (const w of wtList) {
      const status = String(w.status || '').toLowerCase();
      if (!w.is_primary && (status.includes('dirty') || status.includes('inactive'))) {
        rows.push({
          id: `wt-${w.path}`,
          title: w.repo_name || w.branch || 'Worktree',
          detail: w.branch ? `Branch ${w.branch}` : String(w.path || ''),
          sizeLabel: Number(w.size_mb || 0) > 0 ? fmtGB(Number(w.size_mb) / 1024) : undefined,
          badge: status.includes('dirty') ? 'dirty' : 'Needs check',
          badgeTone: 'amber',
          page: 'worktrees',
          path: w.path,
        });
      }
    }

    for (const a of actions) {
      if (rows.length >= 25) break;
      const tier = String(a.risk_tier || a.risk || '').toLowerCase();
      rows.push({
        id: `act-${a.id}`,
        title: a.title,
        detail: a.evidence || a.what_changes || '',
        sizeLabel: Number(a.recoverable_gb || 0) > 0 ? fmtGB(a.recoverable_gb) : undefined,
        badge: tier.includes('high') || tier.includes('adv') || tier.includes('mod') ? 'Needs check' : undefined,
        badgeTone: tier.includes('high') || tier.includes('adv') ? 'coral' : 'amber',
        page: String(a.id || '').toLowerCase().includes('dup') ? 'duplicates' : 'cleanup',
      });
    }

    return rows;
  }, [criticals, bundle.git_repos, bundle.worktrees, actions]);

  const riskChart = useMemo(() => {
    const counts: Record<string, number> = {};
    items.forEach((i: any) => {
      if (i.classification) {
        counts[i.classification] = (counts[i.classification] || 0) + 1;
      }
    });
    return Object.entries(counts).map(([name, value]) => ({ name, value }));
  }, [items]);

  const visibleReview = showAllReview ? reviewRows : reviewRows.slice(0, DEFAULT_REVIEW_CAP);
  const visibleRecs = showAllRecs ? actions : actions.slice(0, 5);

  return (
    <div className="space-y-8">
      {/* Dominant Above-the-Fold Anchor directly on canvas (Figcraft Option A) + #22 Capped Stagger */}
      <section className="atlas-stagger-item space-y-4" style={{ '--stagger-i': 0 } as React.CSSProperties}>
        {isFirstRun ? (
          <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4">
            <div className="space-y-1 max-w-2xl">
              <h2 className="text-3xl font-semibold tracking-tight text-slate-900">
                {t('command.firstRunTitle')}
              </h2>
              <p className="text-sm text-slate-600">{t('command.firstRunSubtitle')}</p>
              {isScanning && (
                <p role="status" className="font-mono text-xs text-slate-600 truncate pt-1" dir="ltr">
                  {latestScanLog || t('command.runningScanFallback', { category: scanStatus?.category || 'all' })}
                </p>
              )}
            </div>
            <button
              type="button"
              disabled={isScanning || !onTriggerRescan}
              onClick={() => onTriggerRescan?.('all')}
              className="inline-flex min-h-10 items-center justify-center gap-2 rounded-lg bg-blue-700 px-4 py-2 text-sm font-medium text-white hover:bg-blue-800 disabled:opacity-60 transition cursor-pointer shrink-0"
            >
              <RefreshCw className={`h-4 w-4 ${isScanning ? 'animate-spin' : ''}`} aria-hidden="true" />
              <span>{isScanning ? t('command.firstRunScanning') : t('command.firstRunCta')}</span>
            </button>
          </div>
        ) : (
          <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4">
            <h2 className="text-3xl font-semibold tracking-tight text-slate-900 tabular-nums" dir="ltr">
              {reclaimableGb > 0 ? (
                <>
                  <RollingNumber value={fmtGB(reclaimableGb)} numericValue={reclaimableGb} /> ready to clean
                </>
              ) : (
                'No urgent cleanup found'
              )}
            </h2>
            <button
              type="button"
              onClick={() => onNavigate('cleanup')}
              className="inline-flex min-h-9 items-center justify-center gap-2 rounded-lg bg-blue-700 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-800 transition cursor-pointer shrink-0"
            >
              {t('command.openCleanupPlanner')}
            </button>
          </div>
        )}

        {/* Flat Segmented Storage Capacity Bar — clean, zero legend clutter */}
        {capacitySegments.length > 0 && (
          <div
            className="flex h-2.5 w-full rounded bg-[#EAE8E2] overflow-hidden gap-0.5"
            role="img"
            aria-label="Storage capacity breakdown"
          >
            {capacitySegments.map((seg) => (
              <div
                key={seg.id}
                style={{
                  width: `${Math.max(0.5, (seg.gb / totalCapacityGb) * 100)}%`,
                  backgroundColor: seg.color,
                }}
                title={`${seg.label}: ${fmtGB(seg.gb)}`}
                className="h-full"
              />
            ))}
          </div>
        )}

        {/* Flat Hairline Clickable Drive Rows */}
        {drives.length > 0 && (
          <div className="rounded-lg border border-[#E6E4DF] bg-white overflow-hidden divide-y divide-[#E6E4DF]">
            {drives.map((d: any, idx: number) => {
              const rawPct = d.used_percent ?? d.percent_used ?? (d.total_gb ? (Number(d.used_gb || 0) / Number(d.total_gb)) * 100 : 0);
              const pct = Math.max(0, Math.min(100, Number(rawPct || 0)));
              const isLowSpace = pct >= 80;
              return (
                <button
                  key={d.drive}
                  type="button"
                  style={idx < 5 ? ({ '--stagger-i': idx + 1 } as React.CSSProperties) : undefined}
                  onClick={() => onNavigate('storage', d.drive)}
                  className={`group w-full flex flex-wrap sm:flex-nowrap items-center justify-between gap-4 px-5 py-3.5 text-start hover:bg-slate-50/70 transition-colors cursor-pointer ${
                    idx < 5 ? 'atlas-stagger-item' : ''
                  }`}
                >
                  <div className="flex items-center gap-4 min-w-0">
                    <span className="font-mono text-sm font-medium text-slate-900 shrink-0" dir="ltr">
                      {d.drive}
                    </span>
                    <span className="text-sm text-slate-600 tabular-nums" dir="ltr">
                      {fmtGB(d.used_gb)} of {fmtGB(d.total_gb)} used
                    </span>
                  </div>

                  <div className="flex items-center gap-3 shrink-0 ms-auto">
                    {isLowSpace && <Badge tone="amber">Low space</Badge>}
                    <span className="text-sm text-slate-600 tabular-nums text-end" dir="ltr">
                      {fmtGB(d.free_gb)} free
                    </span>
                    <ChevronRight
                      className="h-4 w-4 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                      aria-hidden="true"
                    />
                  </div>
                </button>
              );
            })}
          </div>
        )}
      </section>

      {/* Flat Single-Line Clickable Needs Review List (Figcraft Option A) */}
      {reviewRows.length > 0 && (
        <section className="atlas-stagger-item space-y-3" style={{ '--stagger-i': 2 } as React.CSSProperties}>
          <div className="flex items-center justify-between gap-3">
            <h2 className="text-sm font-semibold text-slate-900">Needs review</h2>
          </div>
          <div className="rounded-lg border border-[#E6E4DF] bg-white overflow-hidden divide-y divide-[#E6E4DF]">
            {visibleReview.map((row) => (
              <button
                key={row.id}
                type="button"
                title={row.detail || undefined}
                onClick={() => (row.path ? onInspectPath(row.path) : onNavigate(row.page))}
                className="group w-full flex items-center justify-between gap-3 px-5 py-3.5 text-start hover:bg-slate-50/70 transition cursor-pointer"
              >
                <div className="flex items-center gap-2.5 min-w-0 flex-1">
                  <span className="text-sm text-slate-900 truncate">{row.title}</span>
                  {row.badge && (
                    <Badge tone={row.badgeTone || 'amber'}>{row.badge}</Badge>
                  )}
                </div>
                <div className="flex items-center gap-4 shrink-0">
                  {row.sizeLabel && (
                    <span className="font-mono text-xs text-slate-900 tabular-nums" dir="ltr">
                      {row.sizeLabel}
                    </span>
                  )}
                  <ChevronRight
                    className="h-4 w-4 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                    aria-hidden="true"
                  />
                </div>
              </button>
            ))}
            {reviewRows.length > DEFAULT_REVIEW_CAP && (
              <button
                type="button"
                onClick={() => setShowAllReview((v) => !v)}
                className="w-full px-5 py-3 text-start text-xs font-medium text-slate-600 hover:bg-slate-50/70 hover:text-slate-900 cursor-pointer"
              >
                {showAllReview ? 'Show less' : `Show more (${reviewRows.length - DEFAULT_REVIEW_CAP})`}
              </button>
            )}
          </div>
        </section>
      )}

      {/* Classification Mix — only show when 2+ categories exist */}
      {riskChart.length >= 2 && (
        <BentoCard
          title={t('command.classMixTitle')}
          action={<ChartTableToggle mode={classMixView} onChange={setClassMixView} />}
        >
          {classMixView === 'chart' ? (
            <div className="grid grid-cols-1 md:grid-cols-2 gap-4 items-center">
              <div className="h-56" dir="ltr" role="img" aria-label={t('command.classMixTitle')}>
                <DonutChart data={riskChart} colors={palette} innerRadius={42} outerRadius={72} paddingAngle={2} />
              </div>
              <div className="divide-y divide-[#E6E4DF] text-xs">
                {riskChart.map((r, idx) => (
                  <div key={r.name} className="flex items-center justify-between gap-3 py-2">
                    <span className="inline-flex items-center gap-2 text-slate-700">
                      <span className="h-2.5 w-2.5 shrink-0" style={{ background: palette[idx % palette.length] }} />
                      {r.name}
                    </span>
                    <span className="font-mono font-medium text-slate-900 tabular-nums">{r.value}</span>
                  </div>
                ))}
              </div>
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-[#E6E4DF] text-slate-600">
                    <th className="py-2 pe-3 font-medium">{t('common.category')}</th>
                    <th className="py-2 text-end font-medium">{t('common.items', { count: '' }).trim()}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[#E6E4DF]">
                  {riskChart.map((r) => (
                    <tr key={r.name}>
                      <td className="py-2 pe-3 font-medium text-slate-800">{r.name}</td>
                      <td className="py-2 text-end font-mono font-medium text-slate-900 tabular-nums">{r.value}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </BentoCard>
      )}

      {/* Top Recommendations — hidden completely when empty */}
      {actions.length > 0 && (
        <section className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
          <div className="flex items-center justify-between gap-3 px-5 py-3.5 border-b border-[#E6E4DF]">
            <h2 className="text-sm font-semibold text-slate-900">{t('command.recoveryTitle')}</h2>
            <button
              type="button"
              onClick={() => onNavigate('cleanup')}
              className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              {t('command.openCleanupPlanner')}
            </button>
          </div>
          <div className="divide-y divide-[#E6E4DF]">
            {visibleRecs.map((a: any) => {
              const tier = String(a.risk_tier || a.risk || '').toLowerCase();
              const isException = tier.includes('high') || tier.includes('adv') || tier.includes('mod');
              return (
                <button
                  key={a.id}
                  type="button"
                  onClick={() => onNavigate('cleanup')}
                  className="group w-full flex items-center justify-between gap-3 px-5 py-3 text-start hover:bg-slate-50/70 transition cursor-pointer"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium text-slate-900">{a.title}</span>
                      {isException && (
                        <Badge tone={severityTone(a.risk_tier || a.risk)}>{a.risk_tier || a.risk}</Badge>
                      )}
                    </div>
                    {a.evidence && <p className="mt-0.5 text-xs text-slate-600 truncate">{a.evidence}</p>}
                  </div>
                  <div className="flex items-center gap-3 shrink-0">
                    <span className="font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                      {fmtGB(a.recoverable_gb)}
                    </span>
                    <ChevronRight
                      className="h-4 w-4 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                      aria-hidden="true"
                    />
                  </div>
                </button>
              );
            })}
          </div>
          {actions.length > 5 && (
            <div className="border-t border-[#E6E4DF] px-5 py-2.5">
              <button
                type="button"
                onClick={() => setShowAllRecs((v) => !v)}
                className="text-xs font-medium text-slate-700 hover:text-slate-900 cursor-pointer"
              >
                {showAllRecs ? 'Show less' : `Show more (${actions.length - 5})`}
              </button>
            </div>
          )}
        </section>
      )}

      {/* Space Story & Local Ollama Auditor */}
      <SpaceStoryCard onNavigate={onNavigate} onTriggerRescan={onTriggerRescan} />
      <OllamaAuditorPanel />

      {/* What Grew? Snapshot Diff */}
      <WhatGrewPanel
        onInspectPath={onInspectPath}
        onRequestRecycle={onRequestRecycle}
        onTriggerRescan={onTriggerRescan}
        isScanning={isScanning}
        scanTimestamp={bundle.storage?.generated_at}
      />

      <LimitationsBox items={hs.missing_data_notes} />
    </div>
  );
}
