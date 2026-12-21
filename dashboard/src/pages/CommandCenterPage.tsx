import React, { useMemo, useState } from 'react';
import { DonutChart } from '../components/Charts';
import { Sparkles, ChevronRight, ChevronDown, RefreshCw } from 'lucide-react';
import { CommonProps, PageId, fmtGB } from '../types';
import { useI18n } from '../i18n';
import {
  Badge, BentoCard, ChartTableToggle, FreshnessBar, LimitationsBox, ScoreRing,
  getChartPalette, severityTone,
} from '../components/UiPrimitives';
import { DriveUsageCard } from '../components/DriveUsageCard';
import { WhatGrewPanel } from '../components/WhatGrewPanel';
import { OllamaAuditorPanel, SpaceStoryCard } from '../components/Phase5CorePanels';

export function CommandCenterPage({
  bundle,
  onNavigate,
  onInspectPath,
  onRequestRecycle,
  onTriggerRescan,
  scanStatus,
  settings,
}: CommonProps) {
  const { t, lang } = useI18n();
  const palette = getChartPalette(settings?.chart_palette);
  const [classMixView, setClassMixView] = useState<'chart' | 'table'>('chart');
  const [showHealthDetails, setShowHealthDetails] = useState(false);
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

  const roadmapSteps = useMemo(() => {
    // Step 01: Exact Duplicates (BLAKE3)
    const dupSum = bundle.duplicates?.summary || {};
    const dupGb = Number(dupSum.total_recoverable_gb || 0);
    const dupFiles = Number(dupSum.verified_redundant_files || 0);
    const dupGroups = Number(dupSum.verified_groups_count || 0);
    const step1 =
      dupGb > 0 || dupFiles > 0
        ? {
            step: '01',
            title:
              dupGb > 0
                ? t('command.step1TitleGb', { size: fmtGB(dupGb) })
                : t('command.step1TitleFiles', { count: dupFiles.toLocaleString() }),
            desc: t('command.step1Desc', {
              files: dupFiles.toLocaleString(),
              groups: dupGroups.toLocaleString(),
            }),
            impact: t('command.step1Impact', { size: fmtGB(dupGb) }),
            page: 'duplicates' as PageId,
            tone: 'blue' as const,
          }
        : {
            step: '01',
            title: t('command.step1EmptyTitle'),
            desc: t('command.step1EmptyDesc'),
            impact: t('command.step1EmptyImpact'),
            page: 'duplicates' as PageId,
            tone: 'blue' as const,
          };

    // Step 02: Caches & Temp
    const nonDupLowRiskActions = actions.filter(
      (a: any) =>
        a.risk_tier === 'Low-Risk' &&
        !String(a.id || '').toLowerCase().includes('dup') &&
        !String(a.title || '').toLowerCase().includes('duplicate')
    );
    const nonDupLowRiskGb = nonDupLowRiskActions.reduce(
      (acc: number, a: any) => acc + Number(a.recoverable_gb || 0),
      0
    );
    const devCacheGb = Number(bundle.dev_dependencies?.total_reproducible_caches_gb || 0);
    const cacheGb = nonDupLowRiskGb > 0 ? nonDupLowRiskGb : devCacheGb;
    const step2 =
      cacheGb > 0
        ? {
            step: '02',
            title: t('command.step2Title', { size: fmtGB(cacheGb) }),
            desc:
              nonDupLowRiskActions.length > 0
                ? t('command.step2DescActions', { count: nonDupLowRiskActions.length })
                : t('command.step2DescDefault'),
            impact: t('command.step1Impact', { size: fmtGB(cacheGb) }),
            page: 'cleanup' as PageId,
            tone: 'violet' as const,
          }
        : {
            step: '02',
            title: t('command.step2EmptyTitle'),
            desc: t('command.step2EmptyDesc'),
            impact: t('command.step1EmptyImpact'),
            page: 'cleanup' as PageId,
            tone: 'violet' as const,
          };

    // Step 03: Git Worktrees
    const wtSum = bundle.worktrees?.summary || {};
    const wtList = bundle.worktrees?.worktrees || [];
    const inactiveWt = Number(wtSum.inactive_or_completed_worktrees || 0);
    const dirtyWt = Number(wtSum.dirty_secondary_worktrees || 0);
    const secondaryWt = Number(wtSum.secondary_worktrees || 0);
    const wtReclaimMb = wtList
      .filter((w: any) => !w.is_primary && !String(w.status || '').toLowerCase().includes('dirty'))
      .reduce((acc: number, w: any) => acc + Number(w.size_mb || 0), 0);
    const wtReclaimGb = wtReclaimMb / 1024;
    const step3 =
      inactiveWt > 0 || secondaryWt > 0
        ? {
            step: '03',
            title:
              inactiveWt > 0
                ? t('command.step3TitleInactive', { count: inactiveWt })
                : t('command.step3TitleSecondary', { count: secondaryWt }),
            desc:
              dirtyWt > 0
                ? t('command.step3DescDirty', { count: dirtyWt })
                : t('command.step3DescDefault'),
            impact:
              wtReclaimGb >= 0.01
                ? t('command.step3ImpactGb', { size: fmtGB(wtReclaimGb) })
                : t('command.step3ImpactDefault'),
            page: 'worktrees' as PageId,
            tone: 'amber' as const,
          }
        : {
            step: '03',
            title: t('command.step3EmptyTitle'),
            desc: t('command.step3EmptyDesc'),
            impact: t('command.step3EmptyImpact'),
            page: 'worktrees' as PageId,
            tone: 'amber' as const,
          };

    // Step 04: Hardware Health & RAM
    const hw = bundle.hardware_health || {};
    const batt = hw.battery?.batteries?.[0];
    const battHealth = batt?.health_percent;
    const battHealthNum = battHealth !== undefined && battHealth !== null && battHealth !== '' ? Number(battHealth) : NaN;
    const hasBattHealth = Number.isFinite(battHealthNum);
    const hwIssuesCount = (hw.issues || []).length;
    const ramPct = bundle.performance?.averages?.ram_percent;
    const step4 =
      hasBattHealth
        ? {
            step: '04',
            title: t('command.step4BattTitle'),
            desc: ramPct
              ? t('command.step4BattDescRam', { health: battHealthNum.toFixed(1), ram: ramPct })
              : t('command.step4BattDesc', { health: battHealthNum.toFixed(1) }),
            impact:
              battHealthNum < 60
                ? t('command.step4BattImpactCheck', { health: battHealthNum.toFixed(0) })
                : t('command.step4BattImpactOk', { health: battHealthNum.toFixed(0) }),
            page: 'hardware' as PageId,
            tone: battHealthNum < 60 ? ('coral' as const) : ('blue' as const),
          }
        : hwIssuesCount > 0
        ? {
            step: '04',
            title: t('command.step4AlertsTitle', { count: hwIssuesCount }),
            desc: t('command.step4AlertsDesc'),
            impact: t('command.step4AlertsImpact', { count: hwIssuesCount }),
            page: 'hardware' as PageId,
            tone: 'coral' as const,
          }
        : {
            step: '04',
            title: t('command.step4DefaultTitle'),
            desc: ramPct
              ? t('command.step4DefaultDescRam', { ram: ramPct })
              : t('command.step4DefaultDesc'),
            impact: t('command.step4DefaultImpact'),
            page: 'hardware' as PageId,
            tone: 'blue' as const,
          };

    return [step1, step2, step3, step4];
  }, [bundle, actions, lang]);

  const riskChart = useMemo(() => {
    const counts: Record<string, number> = {};
    items.forEach((i: any) => {
      counts[i.classification] = (counts[i.classification] || 0) + 1;
    });
    return Object.entries(counts).map(([name, value]) => ({ name, value }));
  }, [items]);

  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={sum.generated_at}
        note={[sum.machine_name || 'PC', sum.machine_model, sum.os_caption].filter(Boolean).join(' · ')}
      />

      {/* First-Run Welcome CTA Banner */}
      {isFirstRun && (
        <div className="rounded-2xl bg-blue-700 p-5 sm:p-6 text-white">
          <div className="flex flex-col lg:flex-row lg:items-center lg:justify-between gap-4">
            <div className="space-y-1.5 max-w-2xl">
              <div className="inline-flex items-center gap-1.5 text-xs font-medium text-blue-100">
                <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('command.firstRunBadge')}</span>
              </div>
              <h2 className="text-lg sm:text-xl font-bold tracking-tight">{t('command.firstRunTitle')}</h2>
              <p className="text-xs sm:text-sm text-blue-50 leading-relaxed">{t('command.firstRunSubtitle')}</p>
            </div>
            <div className="flex flex-col items-stretch sm:items-end gap-2 shrink-0">
              <button
                type="button"
                disabled={isScanning || !onTriggerRescan}
                onClick={() => onTriggerRescan?.('all')}
                className="inline-flex items-center justify-center gap-2 rounded-xl bg-white px-5 py-3 text-xs sm:text-sm font-bold text-blue-700 shadow-sm hover:bg-blue-50 disabled:opacity-75 transition cursor-pointer"
              >
                <RefreshCw className={`h-4 w-4 ${isScanning ? 'animate-spin' : ''}`} />
                <span>{isScanning ? t('command.firstRunScanning') : t('command.firstRunCta')}</span>
              </button>
              {isScanning && (
                <div className="rounded-xl bg-white/15 px-3 py-1.5 text-[11px] font-mono text-blue-50 max-w-xs truncate" dir="ltr">
                  {latestScanLog || t('command.runningScanFallback', { category: scanStatus?.category || 'all' })}
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* KPI Bento Strip */}
      <div className="grid grid-cols-2 md:grid-cols-4 xl:grid-cols-6 gap-4">
        {[
          { label: t('command.kpiRecoverable'), value: fmtGB(k.estimated_recoverable_gb), sub: t('command.kpiRecoverableSub', { size: fmtGB(k.low_risk_recoverable_gb) }), color: 'text-blue-600', page: 'cleanup' as PageId },
          { label: t('command.kpiDuplicates'), value: (k.verified_duplicate_files || 0).toLocaleString(), sub: t('command.kpiDuplicatesSub', { count: k.verified_duplicate_groups || 0 }), color: 'text-violet-600', page: 'duplicates' as PageId },
          { label: t('command.kpiGit'), value: `${k.git_repos_total || 0} / ${k.stale_branches || 0}`, sub: t('command.kpiGitSub', { count: k.inactive_worktrees || 0 }), color: 'text-indigo-600', page: 'git' as PageId },
          { label: t('command.kpiProtected'), value: (k.protected_pro_files || 0).toLocaleString(), sub: t('command.kpiProtectedSub'), color: 'text-violet-700', page: 'projects' as PageId },
          { label: t('command.kpiAbandoned'), value: (k.abandoned_projects || 0).toLocaleString(), sub: t('command.kpiAbandonedSub'), color: 'text-amber-600', page: 'ai_workspaces' as PageId },
          { label: t('command.kpiRamCpu'), value: `${k.avg_ram_percent || 0}% / ${k.avg_cpu_percent || 0}%`, sub: t('command.kpiRamCpuSub', { count: k.installed_apps || 0 }), color: 'text-rose-600', page: 'performance' as PageId },
        ].map((tile) => (
          <button
            type="button"
            key={tile.label}
            onClick={() => onNavigate(tile.page)}
            className="bento-card p-4 text-start hover:border-blue-200 cursor-pointer min-w-0 overflow-hidden"
          >
            <div className="text-[11px] font-medium text-slate-500">{tile.label}</div>
            <div className={`mt-1 text-2xl font-bold tracking-tight ${tile.color}`} dir="ltr">{tile.value}</div>
            <div className="mt-1 text-[11px] text-slate-600 truncate">{tile.sub}</div>
          </button>
        ))}
      </div>

      {/* Drives + Critical Issues + Classification Distribution */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        <BentoCard className="lg:col-span-5" title={t('command.drivesTitle')} subtitle={t('command.drivesSub')}>
          {drives.length === 0 ? (
            <p className="text-xs text-slate-500 py-6 text-center">{t('command.drivesEmpty')}</p>
          ) : (
            <div className="space-y-3">
              {drives.map((d: any) => (
                <DriveUsageCard key={d.drive} drive={d} onClick={() => onNavigate('storage', d.drive)} />
              ))}
            </div>
          )}
        </BentoCard>

        <BentoCard
          className="lg:col-span-4"
          title={t('command.issuesTitle')}
          subtitle={t('command.issuesSub', { count: criticals.length })}
          action={<Badge tone="coral">{t('command.issuesBadge', { count: criticals.length })}</Badge>}
        >
          <div className="space-y-2.5 max-h-72 overflow-y-auto pe-1">
            {criticals.length === 0 ? (
              <p className="text-xs text-slate-500">{t('command.issuesEmpty')}</p>
            ) : (
              criticals.map((c: any) => (
                <div key={c.id} className="rounded-xl border border-rose-100 bg-rose-50/40 p-3">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-xs font-semibold text-slate-900">{c.title}</span>
                    <Badge tone="coral">{c.severity}</Badge>
                  </div>
                  <p className="mt-1 text-[11px] text-slate-600 line-clamp-2">{c.recommended_action}</p>
                </div>
              ))
            )}
          </div>
        </BentoCard>

        <BentoCard
          className="lg:col-span-3"
          title={t('command.classMixTitle')}
          subtitle={t('command.classMixSub')}
          action={<ChartTableToggle mode={classMixView} onChange={setClassMixView} />}
        >
          {classMixView === 'chart' ? (
            <>
              <div className="h-56" dir="ltr" role="img" aria-label={t('command.classMixTitle')}>
                <DonutChart data={riskChart} colors={palette} innerRadius={42} outerRadius={72} paddingAngle={3} />
              </div>
              <div className="flex flex-wrap gap-1.5 justify-center">
                {riskChart.map((r, idx) => (
                  <span key={r.name} className="inline-flex items-center gap-1 text-[10px] text-slate-600">
                    <span className="h-2 w-2 rounded-full" style={{ background: palette[idx % palette.length] }} />
                    {r.name} ({r.value})
                  </span>
                ))}
              </div>
            </>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-slate-200 text-slate-600">
                    <th className="py-1.5 pe-2">{t('common.category')}</th>
                    <th className="py-1.5 text-end">{t('common.items', { count: '' }).trim()}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-100">
                  {riskChart.map((r) => (
                    <tr key={r.name}>
                      <td className="py-1.5 pe-2 font-medium text-slate-800">{r.name}</td>
                      <td className="py-1.5 text-end font-mono font-semibold text-slate-900">{r.value}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </BentoCard>
      </div>

      {/* Plain-Language Space Story + Local Offline Ollama Auditor (Phase 5) */}
      <SpaceStoryCard onNavigate={onNavigate} />
      <OllamaAuditorPanel />

      {/* What Grew? Snapshot Diff Panel (WS10) */}
      <WhatGrewPanel
        onInspectPath={onInspectPath}
        onRequestRecycle={onRequestRecycle}
        onTriggerRescan={onTriggerRescan}
        isScanning={isScanning}
        scanTimestamp={bundle.storage?.generated_at}
      />

      {/* Guided Action Roadmap */}
      <BentoCard
        title={t('command.roadmapTitle')}
        subtitle={t('command.roadmapSub')}
        action={<Badge tone="blue">{t('command.roadmapBadge')}</Badge>}
      >
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
          {roadmapSteps.map((item) => (
            <button
              type="button"
              key={item.step}
              onClick={() => onNavigate(item.page)}
              className="rounded-2xl border border-slate-100 bg-slate-50/70 p-3.5 text-start hover:border-blue-300 hover:bg-blue-50/30 transition cursor-pointer group"
            >
              <div className="flex items-center justify-between gap-2 mb-1.5">
                <span className="font-mono text-xs font-extrabold text-blue-600">{t('command.stepLabel', { step: item.step })}</span>
                <Badge tone={item.tone}>{item.impact}</Badge>
              </div>
              <div className="text-xs font-bold text-slate-900 group-hover:text-blue-700">{item.title}</div>
              <p className="mt-1 text-[11px] text-slate-500">{item.desc}</p>
            </button>
          ))}
        </div>
      </BentoCard>

      {/* Top High-Priority Recommendations */}
      <BentoCard
        title={t('command.recoveryTitle')}
        subtitle={t('command.recoverySub')}
        action={
          <button
            type="button"
            onClick={() => onNavigate('cleanup')}
            className="rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-blue-700 cursor-pointer"
          >
            {t('command.openCleanupPlanner')}
          </button>
        }
      >
        {actions.length === 0 ? (
          <p className="text-xs text-slate-500">{t('command.recoveryEmpty')}</p>
        ) : (
          <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
            {actions.slice(0, 6).map((a: any) => (
              <div key={a.id} className="rounded-xl border border-slate-100 bg-slate-50/50 p-3.5">
                <div className="flex items-center justify-between gap-2 mb-1">
                  <Badge tone={severityTone(a.risk_tier)}>{a.risk_tier}</Badge>
                  <span className="text-sm font-bold text-blue-600" dir="ltr">{fmtGB(a.recoverable_gb)}</span>
                </div>
                <div className="text-xs font-semibold text-slate-900">{a.title}</div>
                <p className="mt-1 text-[11px] text-slate-500 line-clamp-2">{a.evidence}</p>
              </div>
            ))}
          </div>
        )}
      </BentoCard>

      {/* Demoted Collapsible Health Score Summary (Advanced Mode) */}
      <div className="rounded-2xl border border-[#ECEAE4] bg-white overflow-hidden">
        <button
          type="button"
          aria-expanded={showHealthDetails}
          onClick={() => setShowHealthDetails((v) => !v)}
          className="w-full flex items-center justify-between gap-3 px-5 py-3.5 text-start hover:bg-slate-50/70 transition cursor-pointer"
        >
          <div className="flex items-center gap-3 min-w-0">
            <span className="text-sm font-semibold text-slate-900">{t('command.overallTitle')}</span>
            <Badge tone="neutral">
              <span dir="ltr">{Math.round(hs.overall ?? 0)} / 100</span>
            </Badge>
            <span className="hidden sm:inline text-xs text-slate-500 truncate">
              {t('command.drivesCoverage', {
                count: k.drives_scanned || 0,
                privilege: sum.audit_coverage?.admin_elevated ? t('command.privilegeAdmin') : t('command.privilegeStandard'),
              })}
            </span>
          </div>
          {showHealthDetails ? (
            <ChevronDown className="h-4 w-4 text-slate-600 shrink-0" aria-hidden="true" />
          ) : (
            <ChevronRight className="h-4 w-4 text-slate-600 shrink-0 rtl:rotate-180" aria-hidden="true" />
          )}
        </button>
        {showHealthDetails && (
          <div className="border-t border-slate-100 p-5 space-y-4">
            <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
              <div className="lg:col-span-5 flex flex-col sm:flex-row items-center gap-5">
                <ScoreRing score={hs.overall ?? 0} label={t('command.healthIndex')} size={110} />
                <div className="flex-1 space-y-2 text-xs w-full">
                  <div className="flex justify-between py-1 border-b border-slate-100">
                    <span className="text-slate-500">{t('command.recoverableStorage')}</span>
                    <span className="font-bold text-blue-600" dir="ltr">{fmtGB(k.estimated_recoverable_gb)}</span>
                  </div>
                  <div className="flex justify-between py-1 border-b border-slate-100">
                    <span className="text-slate-500">{t('command.criticalIssues')}</span>
                    <span className="font-bold text-rose-600">{k.critical_issues_total ?? 0}</span>
                  </div>
                  <div className="flex justify-between py-1">
                    <span className="text-slate-500">{t('command.filesInspected')}</span>
                    <span className="font-semibold text-slate-800">{(k.files_inspected || 0).toLocaleString()}</span>
                  </div>
                </div>
              </div>
              <div className="lg:col-span-7 grid grid-cols-2 sm:grid-cols-3 gap-3">
                <button type="button" onClick={() => onNavigate('storage')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
                  <ScoreRing score={hs.storage ?? 0} label={t('command.domainStorage')} size={76} />
                </button>
                <button type="button" onClick={() => onNavigate('hardware')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
                  <ScoreRing score={hs.hardware ?? 0} label={t('command.domainHardware')} size={76} />
                </button>
                <button type="button" onClick={() => onNavigate('os_health')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
                  <ScoreRing score={hs.os_software ?? 0} label={t('command.domainOs')} size={76} />
                </button>
                <button type="button" onClick={() => onNavigate('security')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
                  <ScoreRing score={hs.security ?? 0} label={t('command.domainSecurity')} size={76} />
                </button>
                <button type="button" onClick={() => onNavigate('performance')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
                  <ScoreRing score={hs.performance ?? 0} label={t('command.domainPerf')} size={76} />
                </button>
                <button type="button" onClick={() => onNavigate('git')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
                  <ScoreRing score={hs.dev_environment ?? 0} label={t('command.domainDev')} size={76} />
                </button>
              </div>
            </div>
            <p className="rounded-xl bg-slate-50 p-2.5 text-[11px] leading-relaxed text-slate-500">
              <strong className="text-slate-700">{t('command.calculation')}</strong> {t('command.methodologyText')}
            </p>
          </div>
        )}
      </div>

      <LimitationsBox items={hs.missing_data_notes} />
    </div>
  );
}
