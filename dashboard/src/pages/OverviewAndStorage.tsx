import React, { useEffect, useMemo, useState } from 'react';
import { DonutChart, HorizontalBarChart, SquarifiedTreemap, VerticalBarChart } from '../components/Charts';
import {
  Sparkles, FolderTree, ChevronRight, ChevronDown, ArrowLeft, Download,
  Trash2, CheckCircle2, RefreshCw, Eye, EyeOff, FolderOpen, ArrowUpDown, CheckSquare,
  Radio, Wand2, FileCode2, SlidersHorizontal, HardDrive,
} from 'lucide-react';
import { apiFetch } from '../api';
import {
  AtlasBundle, AtlasSettings, DuplicateFolderGroup, Lang, PageId, StorageDeltaEvent,
  exportCSV, fmtGB, fmtTime, openLocalFolder,
} from '../types';
import { useI18n } from '../i18n';
import {
  Badge, BentoCard, ChartTableToggle, FreshnessBar, LimitationsBox, PathActions, ScoreRing,
  getChartPalette, severityTone,
} from '../components/UiPrimitives';
import { DriveUsageCard } from '../components/DriveUsageCard';
import { WhatGrewPanel } from '../components/WhatGrewPanel';
import {
  EMPTY_PRECISION_FILTER, PrecisionFilterBar, PrecisionFilterItem, PrecisionFilterState,
} from '../components/PrecisionFilterBar';
import { exportAuditReport } from '../utils/exportReport';
import {
  SmartDuplicateRule, applySmartDuplicateRule, canToggleDuplicateFolder,
} from '../utils/duplicateRules';
import { StreamConnectionState, subscribeStorageStream } from '../utils/storageStream';

interface CommonProps {
  bundle: AtlasBundle;
  favorites: string[];
  onToggleFavorite: (p: string) => void;
  onNavigate: (p: PageId) => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
  lang?: Lang;
  onTriggerRescan?: (cat: string) => void;
  scanStatus?: any;
  settings?: AtlasSettings;
  onIgnoreDuplicate?: (hash: string) => Promise<void>;
  onToast?: (msg: string) => void;
}

/* ==================== 01. COMMAND CENTER ==================== */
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
        <div className="rounded-2xl border border-blue-200/90 bg-gradient-to-br from-blue-600 via-indigo-600 to-violet-600 p-5 sm:p-6 text-white shadow-md">
          <div className="flex flex-col lg:flex-row lg:items-center lg:justify-between gap-4">
            <div className="space-y-1.5 max-w-2xl">
              <div className="inline-flex items-center gap-1.5 rounded-full bg-white/15 px-3 py-0.5 text-[11px] font-semibold backdrop-blur-xs">
                <Sparkles className="h-3.5 w-3.5" />
                <span>{t('command.firstRunBadge')}</span>
              </div>
              <h2 className="text-lg sm:text-xl font-extrabold tracking-tight">{t('command.firstRunTitle')}</h2>
              <p className="text-xs sm:text-sm text-blue-50/90 leading-relaxed">{t('command.firstRunSubtitle')}</p>
            </div>
            <div className="flex flex-col items-stretch sm:items-end gap-2 shrink-0">
              <button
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
            key={tile.label}
            onClick={() => onNavigate(tile.page)}
            className="bento-card p-4 text-start hover:border-blue-200 cursor-pointer"
          >
            <div className="text-[11px] font-medium text-slate-500">{tile.label}</div>
            <div className={`mt-1 text-2xl font-bold tracking-tight ${tile.color}`} dir="ltr">{tile.value}</div>
            <div className="mt-1 text-[11px] text-slate-400 truncate">{tile.sub}</div>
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
                <DriveUsageCard key={d.drive} drive={d} onClick={() => onNavigate('storage')} />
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
            <ChevronDown className="h-4 w-4 text-slate-400 shrink-0" aria-hidden="true" />
          ) : (
            <ChevronRight className="h-4 w-4 text-slate-400 shrink-0 rtl:rotate-180" aria-hidden="true" />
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

/* ==================== 02. STORAGE EXPLORER ==================== */
export function StorageExplorerPage({
  bundle,
  favorites,
  onToggleFavorite,
  onInspectPath,
  onRequestRecycle,
  settings,
  onToast,
}: CommonProps) {
  const { t } = useI18n();
  const palette = getChartPalette(settings?.chart_palette);
  const isAdvanced = !!settings?.advanced_mode;
  const st = bundle.storage || {};
  const hierarchy = st.hierarchy || [];
  const largestDirs = (st.largest_dirs || []).slice(0, 10);

  const defaultDriveNode = useMemo(() => {
    const populated = hierarchy.filter((n: any) => Array.isArray(n.children) && n.children.length > 0);
    if (populated.length === 0) return null;
    return [...populated].sort((a: any, b: any) => (Number(b.gb) || 0) - (Number(a.gb) || 0))[0];
  }, [hierarchy]);

  const [trail, setTrail] = useState<any[]>(() => (defaultDriveNode ? [defaultDriveNode] : []));
  const [userNavigatedRoot, setUserNavigatedRoot] = useState(false);
  const [showFilterExport, setShowFilterExport] = useState(false);
  const [treemapView, setTreemapView] = useState<'chart' | 'table'>('chart');
  const [catChartView, setCatChartView] = useState<'chart' | 'table'>('chart');
  const [streamState, setStreamState] = useState<StreamConnectionState>('connecting');
  const [liveDeltas, setLiveDeltas] = useState<Record<string, number>>({});
  const [deltaCount, setDeltaCount] = useState(0);
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);
  const [selectedStorageFiles, setSelectedStorageFiles] = useState<Set<string>>(new Set());

  // Auto-drill into largest populated drive once hierarchy loads if user has not navigated
  useEffect(() => {
    if (!userNavigatedRoot && trail.length === 0 && defaultDriveNode) {
      setTrail([defaultDriveNode]);
    }
  }, [defaultDriveNode, trail.length, userNavigatedRoot]);

  // #26: Token-safe SSE live storage delta stream via fetch() + ReadableStream
  useEffect(() => {
    const unsubscribe = subscribeStorageStream({
      onStateChange: setStreamState,
      onDelta: (ev: StorageDeltaEvent) => {
        const target = (ev.folder_path || ev.path || '').toLowerCase();
        const deltaBytes = Number(ev.delta_bytes || 0);
        if (target && deltaBytes !== 0) {
          setLiveDeltas((prev) => ({ ...prev, [target]: (prev[target] || 0) + deltaBytes }));
          setDeltaCount((c) => c + 1);
        }
      },
    });
    return unsubscribe;
  }, []);

  const activeRoot = trail.length > 0 ? trail[trail.length - 1] : null;
  const currentNodes = activeRoot ? (activeRoot.children || []) : hierarchy;

  const treemapData = useMemo(() => {
    return currentNodes
      .filter((n: any) => (n.gb || 0) > 0.05)
      .slice(0, 20)
      .map((n: any, idx: number) => {
        const key = String(n.path || '').toLowerCase();
        const extraGb = (liveDeltas[key] || 0) / 1_073_741_824;
        const effectiveGb = Math.max(0.01, (n.gb || 0) + extraGb);
        return {
          name: n.name,
          size: Number(effectiveGb.toFixed(2)),
          path: n.path,
          fill: palette[idx % palette.length],
          node: n,
        };
      });
  }, [currentNodes, liveDeltas, palette]);

  const byCat = (st.by_category || []).slice(0, 10);

  const storagePrecisionItems: PrecisionFilterItem[] = useMemo(() => {
    const now = Date.now();
    return (st.largest_files || []).map((f: any) => {
      const mtimeMs = f.mtime ? Date.parse(f.mtime) : NaN;
      const ageDays = Number.isFinite(mtimeMs) ? Math.max(0, Math.floor((now - mtimeMs) / 86_400_000)) : null;
      return {
        id: String(f.path),
        path: String(f.path),
        name: f.name,
        sizeBytes: Number(f.bytes ?? Math.round((f.gb || 0) * 1_073_741_824)),
        ageDays,
      };
    });
  }, [st.largest_files]);

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex-1 min-w-[240px]">
          <FreshnessBar
            timestamp={st.generated_at}
            note={t('storage.freshnessNote', {
              hardlinks: (st.summary?.hardlinks_deduplicated || 0).toLocaleString(),
              cloud: (st.summary?.cloud_only_files_skipped || 0).toLocaleString(),
              reparse: (st.summary?.reparse_points_skipped || 0).toLocaleString(),
            })}
          />
        </div>
        <div className="flex flex-wrap items-center gap-2 mb-4">
          <Badge tone={streamState === 'live' ? 'blue' : streamState === 'reconnecting' ? 'amber' : 'neutral'}>
            <Radio className={`h-3 w-3 ${streamState === 'live' ? 'animate-pulse' : ''}`} aria-hidden="true" />
            {streamState === 'live'
              ? `Live USN (${deltaCount} deltas)`
              : streamState === 'reconnecting'
              ? 'Reconnecting stream...'
              : 'Manual refresh mode'}
          </Badge>
          {!isAdvanced && (
            <button
              type="button"
              aria-expanded={showFilterExport}
              onClick={() => setShowFilterExport((v) => !v)}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <SlidersHorizontal className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />
              {t('mode.filterAndExport')}
            </button>
          )}
          {(isAdvanced || showFilterExport) && (
            <>
              <button
                type="button"
                onClick={() => {
                  exportAuditReport(bundle, 'csv', settings?.chart_palette);
                  onToast?.('Exported WizTree-compatible CSV audit report');
                }}
                className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <Download className="h-3.5 w-3.5" aria-hidden="true" /> CSV
              </button>
              <button
                type="button"
                onClick={() => {
                  exportAuditReport(bundle, 'json', settings?.chart_palette);
                  onToast?.('Exported JSON storage audit snapshot');
                }}
                className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <Download className="h-3.5 w-3.5" aria-hidden="true" /> JSON
              </button>
              <button
                type="button"
                onClick={() => {
                  exportAuditReport(bundle, 'html', settings?.chart_palette);
                  onToast?.('Exported standalone offline HTML audit report');
                }}
                className="inline-flex items-center gap-1 rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
              >
                <FileCode2 className="h-3.5 w-3.5" aria-hidden="true" /> HTML Report
              </button>
            </>
          )}
        </div>
      </div>

      {/* #65 Precision Filter & Selection Builder for Storage */}
      {storagePrecisionItems.length > 0 && (isAdvanced || showFilterExport) && (
        <div className="space-y-2">
          <PrecisionFilterBar
            title="Storage Precision Filter & Selection Builder"
            items={storagePrecisionItems}
            selectedIds={selectedStorageFiles}
            filter={precisionFilter}
            onChangeFilter={setPrecisionFilter}
            onSelectMatching={(ids) => {
              const next = new Set(selectedStorageFiles);
              ids.forEach((id) => next.add(id));
              setSelectedStorageFiles(next);
            }}
            onDeselectMatching={(ids) => {
              const next = new Set(selectedStorageFiles);
              ids.forEach((id) => next.delete(id));
              setSelectedStorageFiles(next);
            }}
          />
          {selectedStorageFiles.size > 0 && (
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => onRequestRecycle(Array.from(selectedStorageFiles))}
                className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer"
              >
                <Trash2 className="h-3.5 w-3.5" aria-hidden="true" /> Move {selectedStorageFiles.size} Selected to Recycle Bin
              </button>
            </div>
          )}
        </div>
      )}

      {/* Interactive Treemap + Drill-down */}
      <BentoCard
        title={t('storage.treemapTitle')}
        subtitle={t('storage.treemapSub')}
        action={
          <div className="flex flex-wrap items-center gap-2">
            <ChartTableToggle mode={treemapView} onChange={setTreemapView} />
            {trail.length > 0 ? (
              <button
                type="button"
                onClick={() => setTrail(trail.slice(0, -1))}
                className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <ArrowLeft className="h-3.5 w-3.5 rtl:rotate-180" aria-hidden="true" /> {t('storage.upOneLevel')}
              </button>
            ) : (
              <Badge tone="blue">{t('storage.allLocalDrives')}</Badge>
            )}
          </div>
        }
      >
        {/* Drive Selector Pill Bar */}
        {hierarchy.length > 0 && (
          <div className="mb-3 flex flex-wrap items-center gap-1.5" role="group" aria-label={t('storage.allLocalDrives')}>
            {hierarchy.map((drv: any) => {
              const isSelected = trail.length > 0 && trail[0]?.path === drv.path;
              return (
                <button
                  key={drv.path || drv.name}
                  type="button"
                  aria-pressed={isSelected}
                  onClick={() => {
                    setUserNavigatedRoot(false);
                    setTrail(drv.children?.length ? [drv] : []);
                  }}
                  className={`inline-flex items-center gap-1.5 rounded-xl px-3 py-1.5 text-xs font-semibold transition cursor-pointer ${
                    isSelected
                      ? 'bg-blue-600 text-white shadow-2xs'
                      : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                  }`}
                >
                  <HardDrive className="h-3.5 w-3.5" aria-hidden="true" />
                  <span dir="ltr">{drv.name}</span>
                  <span className={`font-mono text-[11px] ${isSelected ? 'text-blue-100' : 'text-slate-500'}`} dir="ltr">
                    {fmtGB(drv.gb)}
                  </span>
                </button>
              );
            })}
            <button
              type="button"
              aria-pressed={trail.length === 0}
              onClick={() => {
                setUserNavigatedRoot(true);
                setTrail([]);
              }}
              className={`rounded-xl px-3 py-1.5 text-xs font-semibold transition cursor-pointer ${
                trail.length === 0
                  ? 'bg-blue-600 text-white shadow-2xs'
                  : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
              }`}
            >
              {t('storage.allLocalDrives')}
            </button>
          </div>
        )}

        <nav aria-label={t('storage.treemapTitle')} className="mb-3 flex flex-wrap items-center gap-1 text-xs text-slate-600">
          <button
            type="button"
            onClick={() => {
              setUserNavigatedRoot(true);
              setTrail([]);
            }}
            className="font-medium text-blue-600 hover:underline cursor-pointer"
          >
            {t('storage.computer')}
          </button>
          {trail.map((trItem, i) => (
            <React.Fragment key={trItem.path}>
              <ChevronRight className="h-3.5 w-3.5 text-slate-400 rtl:rotate-180" aria-hidden="true" />
              <button
                type="button"
                onClick={() => setTrail(trail.slice(0, i + 1))}
                className="font-medium text-slate-700 hover:text-blue-600 cursor-pointer"
                dir="ltr"
              >
                {trItem.name}
              </button>
            </React.Fragment>
          ))}
        </nav>

        {treemapView === 'chart' ? (
          <div className="h-72 w-full" dir="ltr" role="img" aria-label={t('storage.treemapTitle')}>
            <SquarifiedTreemap
              data={treemapData}
              colors={palette}
              otherLabel={t('storage.otherTail')}
              onTileClick={(node: any) => {
                if (node.children && node.children.length > 0) {
                  setUserNavigatedRoot(false);
                  setTrail([...trail, node]);
                } else if (node.path) {
                  onInspectPath(node.path);
                }
              }}
            />
          </div>
        ) : (
          <div className="overflow-x-auto max-h-72 overflow-y-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-600">
                  <th className="py-2 pe-3">{t('common.folder')}</th>
                  <th className="py-2 pe-3">{t('common.size')}</th>
                  <th className="py-2 pe-3">{t('common.files', { count: '' }).trim()}</th>
                  <th className="py-2 text-end">{t('common.actions')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {currentNodes.map((n: any) => (
                  <tr key={n.path} className="hover:bg-slate-50/70">
                    <td className="py-2 pe-3">
                      {n.children?.length > 0 ? (
                        <button
                          type="button"
                          onClick={() => setTrail([...trail, n])}
                          className="font-semibold text-blue-700 hover:underline cursor-pointer text-start"
                          dir="ltr"
                        >
                          {n.name}
                        </button>
                      ) : (
                        <span className="font-semibold text-slate-800" dir="ltr">{n.name}</span>
                      )}
                      <div className="font-mono text-[10px] text-slate-500 truncate max-w-md" dir="ltr">{n.path}</div>
                    </td>
                    <td className="py-2 pe-3 font-mono font-semibold text-slate-900" dir="ltr">{fmtGB(n.gb)}</td>
                    <td className="py-2 pe-3 font-mono text-slate-600">{(n.files || 0).toLocaleString()}</td>
                    <td className="py-2 text-end">
                      <button
                        type="button"
                        onClick={() => onInspectPath(n.path)}
                        aria-label={`${t('common.liveInspect')}: ${n.name}`}
                        className="rounded-lg p-1.5 text-slate-500 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                      >
                        <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {/* Drill-down Folder List */}
        <div className="mt-4 grid grid-cols-1 md:grid-cols-2 gap-2.5">
          {currentNodes.map((n: any) => (
            <div
              key={n.path}
              onClick={() => n.children && n.children.length > 0 && setTrail([...trail, n])}
              className={`flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/60 px-3.5 py-2.5 ${
                n.children?.length ? 'cursor-pointer hover:border-blue-200 hover:bg-blue-50/30' : ''
              }`}
            >
              <div className="min-w-0 pe-2">
                <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-800 truncate">
                  <FolderTree className="h-3.5 w-3.5 text-blue-500 shrink-0" />
                  <span className="truncate" dir="ltr">{n.name}</span>
                  {n.children?.length > 0 && <ChevronRight className="h-3.5 w-3.5 text-slate-400 shrink-0 rtl:rotate-180" />}
                </div>
                <div className="text-[11px] text-slate-400 truncate font-mono" dir="ltr">{n.path}</div>
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <div className="text-end">
                  <div className="text-xs font-bold text-slate-900" dir="ltr">{fmtGB(n.gb)}</div>
                  <div className="text-[10px] text-slate-400">{t('common.files', { count: (n.files || 0).toLocaleString() })}</div>
                </div>
                <button
                  onClick={(e) => {
                    e.stopPropagation();
                    onInspectPath(n.path);
                  }}
                  title={t('common.liveInspect')}
                  className="rounded-lg p-1.5 text-slate-400 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                >
                  <Eye className="h-3.5 w-3.5" />
                </button>
                <PathActions path={n.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
              </div>
            </div>
          ))}
        </div>
      </BentoCard>

      {/* Top 10 Space Hogs across all drives */}
      {largestDirs.length > 0 && (
        <BentoCard title={t('storage.topHogsTitle')} subtitle={t('storage.topHogsSub')}>
          <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
            {largestDirs.map((dir: any, idx: number) => (
              <div
                key={dir.path || `${dir.name}-${idx}`}
                className="flex items-center justify-between gap-2 rounded-xl border border-slate-100 bg-slate-50/60 px-3.5 py-2.5 hover:border-blue-200 transition"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-800 truncate">
                    <span className="font-mono text-[10px] text-slate-400" dir="ltr">#{idx + 1}</span>
                    <span className="truncate" dir="ltr">{dir.name}</span>
                  </div>
                  <div className="text-[11px] font-mono text-slate-400 truncate" dir="ltr">{dir.path}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <span className="text-xs font-bold text-slate-900 font-mono" dir="ltr">{fmtGB(dir.gb)}</span>
                  <button
                    type="button"
                    onClick={() => onInspectPath(dir.path)}
                    title={t('common.liveInspect')}
                    aria-label={`${t('common.liveInspect')}: ${dir.name}`}
                    className="rounded-lg p-1.5 text-slate-500 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                  >
                    <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                  <PathActions path={dir.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      {/* Distribution by File Type + Special Buckets */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard
          title={t('storage.byCategoryTitle')}
          subtitle={t('storage.byCategorySub')}
          action={<ChartTableToggle mode={catChartView} onChange={setCatChartView} />}
        >
          {catChartView === 'chart' ? (
            <div className="h-72" dir="ltr" role="img" aria-label={t('storage.byCategoryTitle')}>
              <HorizontalBarChart
                data={byCat}
                labelKey="category"
                valueKey="gb"
                colors={palette}
                labelWidth={145}
                unit="GB"
                tooltipLabel={t('common.size')}
              />
            </div>
          ) : (
            <div className="overflow-x-auto max-h-72 overflow-y-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-slate-200 text-slate-600">
                    <th className="py-2 pe-3">{t('common.category')}</th>
                    <th className="py-2 text-end">{t('common.size')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-100">
                  {byCat.map((c: any) => (
                    <tr key={c.category}>
                      <td className="py-2 pe-3 font-medium text-slate-800">{c.category}</td>
                      <td className="py-2 text-end font-mono font-semibold text-slate-900" dir="ltr">{fmtGB(c.gb)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </BentoCard>

        <BentoCard title={t('storage.specialBucketsTitle')} subtitle={t('storage.specialBucketsSub')}>
          <div className="space-y-2 max-h-72 overflow-y-auto pe-1">
            {(st.special_buckets || []).map((b: any) => (
              <div key={b.bucket} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs">
                <div>
                  <div className="font-semibold text-slate-800">{b.bucket}</div>
                  <div className="text-[11px] text-slate-400">{t('common.files', { count: (b.count || 0).toLocaleString() })}</div>
                </div>
                <Badge tone={b.gb >= 20 ? 'coral' : b.gb >= 5 ? 'amber' : 'blue'}><span dir="ltr">{fmtGB(b.gb)}</span></Badge>
              </div>
            ))}
          </div>
        </BentoCard>
      </div>
    </div>
  );
}

/* ==================== 03. FILE INTELLIGENCE ==================== */
export function FileIntelligencePage({ bundle, favorites, onToggleFavorite, onInspectPath, onRequestRecycle }: CommonProps) {
  const { t } = useI18n();
  const st = bundle.storage || {};
  const unnec = bundle.unnecessary_files || {};
  const [catFilter, setCatFilter] = useState('All');
  const [query, setQuery] = useState('');
  const [sortBy, setSortBy] = useState<'size' | 'mtime' | 'name'>('size');
  const [liveExists, setLiveExists] = useState<Record<string, boolean>>({});
  const [verifying, setVerifying] = useState(false);

  const files = st.largest_files || [];
  const cats = ['All', ...Array.from(new Set(files.map((f: any) => f.category)))];
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = files.filter((f: any) => {
      if (catFilter !== 'All' && f.category !== catFilter) return false;
      if (liveExists[f.path] === false) return false;
      if (q && !String(f.name || '').toLowerCase().includes(q) && !String(f.path || '').toLowerCase().includes(q)) return false;
      return true;
    });
    return [...list].sort((a: any, b: any) => {
      if (sortBy === 'name') return String(a.name || '').localeCompare(String(b.name || ''));
      if (sortBy === 'mtime') return String(b.mtime).localeCompare(String(a.mtime));
      return (b.bytes || 0) - (a.bytes || 0);
    });
  }, [files, catFilter, query, sortBy, liveExists]);

  const verifyLive = async () => {
    setVerifying(true);
    try {
      const r = await apiFetch('/api/verify-paths', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ paths: files.slice(0, 150).map((f: any) => f.path) }),
      });
      const d = await r.json();
      setLiveExists(d.exists || {});
    } finally {
      setVerifying(false);
    }
  };

  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={st.generated_at}
        note={t('files.freshnessNote', { engine: st.scanner_engine || 'Rust Parallel Scanner' })}
      />

      {/* Unnecessary Clutter Summary */}
      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        {Object.entries(unnec.categories || {}).map(([k, v]: [string, any]) => (
          <BentoCard key={k} className="p-4">
            <div className="text-[11px] font-medium text-slate-500 capitalize">{k.replace(/_/g, ' ')}</div>
            <div className="mt-1 text-xl font-bold text-slate-900" dir="ltr">
              {v.gb !== undefined ? fmtGB(v.gb) : `${(v.count || 0).toLocaleString()}`}
            </div>
            <div className="text-[11px] text-slate-400">{t('common.items', { count: (v.count || 0).toLocaleString() })}</div>
          </BentoCard>
        ))}
      </div>

      {/* Largest Files Table */}
      <BentoCard
        title={t('files.tableTitle')}
        subtitle={t('files.tableSub')}
        action={
          <div className="flex flex-wrap items-center gap-2">
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t('files.searchPlaceholder')}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs outline-none focus:border-blue-400"
            />
            <select
              aria-label={t('common.category')}
              value={catFilter}
              onChange={(e) => setCatFilter(e.target.value)}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-700"
            >
              {cats.map((c: any) => (
                <option key={c} value={c}>{c === 'All' ? t('common.all') : c}</option>
              ))}
            </select>
            <select
              aria-label={t('duplicates.sortBy')}
              value={sortBy}
              onChange={(e) => setSortBy(e.target.value as any)}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-700"
            >
              <option value="size">{t('files.sortSize')}</option>
              <option value="mtime">{t('files.sortModified')}</option>
              <option value="name">{t('files.sortName')}</option>
            </select>
            <button
              onClick={verifyLive}
              disabled={verifying}
              className="inline-flex items-center gap-1 rounded-xl border border-blue-200 bg-blue-50 px-2.5 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${verifying ? 'animate-spin' : ''}`} /> {t('common.verifyLive')}
            </button>
            <button
              onClick={() => exportCSV(filtered, 'atlas_largest_files.csv')}
              className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" /> {t('common.csv')}
            </button>
          </div>
        }
      >
        <div className="overflow-x-auto">
          <table className="w-full text-start text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pe-3 font-medium">{t('common.file')}</th>
                <th className="py-2 pe-3 font-medium">{t('common.category')}</th>
                <th className="py-2 pe-3 font-medium">{t('common.size')}</th>
                <th className="py-2 pe-3 font-medium">{t('common.modified')}</th>
                <th className="py-2 font-medium text-end">{t('common.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {filtered.slice(0, 80).map((f: any) => (
                <tr key={f.path} onClick={() => onInspectPath(f.path)} className="hover:bg-blue-50/40 cursor-pointer transition-colors">
                  <td className="py-2.5 pe-3 max-w-md">
                    <div className="font-medium text-slate-900 truncate flex items-center gap-1.5">
                      {liveExists[f.path] === true && <CheckCircle2 className="h-3.5 w-3.5 text-blue-500 shrink-0" />}
                      <span className="truncate" dir="ltr">{f.name}</span>
                    </div>
                    <div className="font-mono text-[10px] text-slate-400 truncate" dir="ltr">{f.path}</div>
                  </td>
                  <td className="py-2.5 pe-3"><Badge tone="violet">{f.category}</Badge></td>
                  <td className="py-2.5 pe-3 font-mono font-semibold text-slate-900" dir="ltr">{fmtGB(f.gb)}</td>
                  <td className="py-2.5 pe-3 text-slate-500" dir="ltr">{fmtTime(f.mtime)}</td>
                  <td className="py-2.5 text-end" onClick={(e) => e.stopPropagation()}>
                    <div className="inline-flex items-center gap-1">
                      <button
                        onClick={() => onRequestRecycle([f.path])}
                        title={t('common.moveToRecycleBin')}
                        className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600 cursor-pointer"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                      <PathActions path={f.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </BentoCard>
    </div>
  );
}

/* ==================== 04. DUPLICATE FINDER ==================== */
function parentFolderOf(p: string): string {
  const normalized = (p || '').replace(/\//g, '\\');
  const idx = normalized.lastIndexOf('\\');
  return idx > 0 ? normalized.slice(0, idx) : normalized;
}

export function DuplicateFinderPage({
  bundle,
  favorites,
  onToggleFavorite,
  onNavigate,
  onInspectPath,
  onRequestRecycle,
  settings,
  onIgnoreDuplicate,
  onToast,
}: CommonProps) {
  const { t } = useI18n();
  const isAdvanced = !!settings?.advanced_mode;
  const dups = bundle.duplicates || {};
  const sum = dups.summary || {};
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [selectedCopies, setSelectedCopies] = useState<Record<string, boolean>>({});
  const [liveExists, setLiveExists] = useState<Record<string, boolean>>({});
  const [verifying, setVerifying] = useState(false);
  const [sortBy, setSortBy] = useState<'size' | 'count' | 'path'>('size');
  const [sortDir, setSortDir] = useState<'desc' | 'asc'>('desc');
  const [folderPick, setFolderPick] = useState('');
  const [activeTab, setActiveTab] = useState<'files' | 'folders'>('files');
  const [selectedDupFolders, setSelectedDupFolders] = useState<Record<string, boolean>>({});
  const [activeSmartRule, setActiveSmartRule] = useState<SmartDuplicateRule | null>(null);
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);
  const [showAdvancedFilter, setShowAdvancedFilter] = useState(false);

  const dupFolderGroups: DuplicateFolderGroup[] = dups.duplicate_folders || [];

  const ignoredSet = useMemo(
    () => new Set((settings?.ignored_duplicate_groups || []).map((h) => h.toLowerCase())),
    [settings?.ignored_duplicate_groups]
  );

  const visibleGroups = useMemo(() => {
    const raw = (dups.verified_groups || []).filter(
      (g: any) => !ignoredSet.has(String(g.hash_sha256 || '').toLowerCase())
    );
    const sorted = [...raw].sort((a: any, b: any) => {
      let cmp = 0;
      if (sortBy === 'size') {
        cmp = (a.recoverable_mb || 0) - (b.recoverable_mb || 0);
      } else if (sortBy === 'count') {
        cmp = (a.copies || 0) - (b.copies || 0);
      } else {
        const pa = String(a.files?.[0]?.path || '').toLowerCase();
        const pb = String(b.files?.[0]?.path || '').toLowerCase();
        cmp = pa.localeCompare(pb);
      }
      return sortDir === 'desc' ? -cmp : cmp;
    });
    return sorted;
  }, [dups.verified_groups, ignoredSet, sortBy, sortDir]);

  // Unique folders containing at least one redundant (non-recommended-keep) copy
  const duplicateFolders = useMemo(() => {
    const counts = new Map<string, number>();
    visibleGroups.forEach((g: any) => {
      (g.files || []).forEach((f: any) => {
        if (!f.is_recommended_keep && f.path) {
          const dir = parentFolderOf(f.path);
          counts.set(dir, (counts.get(dir) || 0) + 1);
        }
      });
    });
    return Array.from(counts.entries())
      .sort((a, b) => b[1] - a[1])
      .slice(0, 60);
  }, [visibleGroups]);

  const selectAllInFolder = () => {
    if (!folderPick) return;
    const prefix = folderPick.toLowerCase();
    const next = { ...selectedCopies };
    let added = 0;
    visibleGroups.forEach((g: any) => {
      const files = g.files || [];
      // Safety invariant: always leave at least one copy unselected per group
      const candidates = files.filter((f: any) => {
        const fDir = parentFolderOf(f.path || '').toLowerCase();
        return (
          !f.is_recommended_keep &&
          liveExists[f.path] !== false &&
          (fDir === prefix || fDir.startsWith(`${prefix}\\`))
        );
      });
      candidates.forEach((f: any) => {
        if (!next[f.path]) {
          next[f.path] = true;
          added += 1;
        }
      });
    });
    setSelectedCopies(next);
    onToast?.(t('duplicates.selectFolderToast', { count: added, folder: folderPick }));
  };

  const selectedList = Object.entries(selectedCopies).filter(([, v]) => v).map(([k]) => k);
  const selectedFolderList = Object.entries(selectedDupFolders).filter(([, v]) => v).map(([k]) => k);

  const applySmartPreset = (rule: SmartDuplicateRule) => {
    const res = applySmartDuplicateRule(visibleGroups, rule, {
      preferredFolder: folderPick || undefined,
      liveExists,
    });
    setActiveSmartRule(rule);
    setSelectedCopies(res.selectedPaths);
    onToast?.(
      `Smart rule "${rule.replace(/_/g, ' ')}" selected ${res.totalSelected} redundant copy/copies (~${res.totalRecoverableMb} MB); at least 1 copy kept per group.`
    );
  };

  const dupPrecisionItems: PrecisionFilterItem[] = useMemo(() => {
    const now = Date.now();
    const list: PrecisionFilterItem[] = [];
    visibleGroups.forEach((g: any) => {
      (g.files || []).forEach((f: any) => {
        if (!f.is_recommended_keep && f.path && liveExists[f.path] !== false) {
          const mtimeMs = f.mtime ? Date.parse(f.mtime) : NaN;
          const ageDays = Number.isFinite(mtimeMs) ? Math.max(0, Math.floor((now - mtimeMs) / 86_400_000)) : null;
          list.push({
            id: f.path,
            path: f.path,
            name: f.name,
            sizeBytes: Number(f.size_bytes ?? Math.round(((g.recoverable_mb || 0) / Math.max(1, (g.copies || 2) - 1)) * 1_048_576)),
            ageDays,
          });
        }
      });
    });
    return list;
  }, [visibleGroups, liveExists]);

  const selectedCopiesSet = useMemo(() => new Set(selectedList), [selectedList]);

  const verifyAllVisible = async () => {
    setVerifying(true);
    try {
      const paths: string[] = [];
      visibleGroups.slice(0, 40).forEach((g: any) => {
        (g.files || []).forEach((f: any) => paths.push(f.path));
      });
      const r = await apiFetch('/api/verify-paths', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ paths: paths.slice(0, 200) }),
      });
      const d = await r.json();
      setLiveExists(d.exists || {});
    } finally {
      setVerifying(false);
    }
  };

  const ignoredCount = (dups.verified_groups || []).length - visibleGroups.length;

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={dups.generated_at} note={t('duplicates.freshnessNote')} />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-600">{t('duplicates.kpiGroups')}</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{visibleGroups.length}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-600">{t('duplicates.kpiCopies')}</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.verified_redundant_files || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-600">{t('duplicates.kpiRecoverable')}</div>
          <div className="mt-1 text-2xl font-bold text-rose-600" dir="ltr">{fmtGB(sum.total_recoverable_gb)}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-600">{t('duplicates.kpiSelected')}</div>
          <div className="mt-1 text-2xl font-bold text-amber-700">{selectedList.length}</div>
        </BentoCard>
      </div>

      {/* WS12 #5: Recycle Bin Only Notice + Ignored Groups Banner */}
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-blue-200/80 bg-blue-50/50 px-3.5 py-2 text-xs text-blue-900">
        <span>{t('duplicates.recycleOnlyNotice')}</span>
        {ignoredCount > 0 && (
          <div className="flex items-center gap-2">
            <Badge tone="neutral">{t('duplicates.ignoredBanner', { count: ignoredCount })}</Badge>
            <button
              type="button"
              onClick={() => onNavigate('settings')}
              className="font-semibold text-blue-700 hover:underline cursor-pointer"
            >
              {t('duplicates.manageIgnored')}
            </button>
          </div>
        )}
      </div>

      {/* #25 Tabs: Duplicate Files vs Duplicate Folders */}
      <div role="tablist" aria-label="Duplicate view mode" className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'files'}
          onClick={() => setActiveTab('files')}
          className={`rounded-xl px-3.5 py-2 text-xs font-semibold cursor-pointer ${
            activeTab === 'files'
              ? 'bg-blue-600 text-white'
              : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
          }`}
        >
          Duplicate Files ({visibleGroups.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'folders'}
          onClick={() => setActiveTab('folders')}
          className={`rounded-xl px-3.5 py-2 text-xs font-semibold cursor-pointer ${
            activeTab === 'folders'
              ? 'bg-blue-600 text-white'
              : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
          }`}
        >
          Duplicate Folders ({dupFolderGroups.length})
        </button>
      </div>

      {activeTab === 'folders' ? (
        <div className="space-y-3">
          {selectedFolderList.length > 0 && (
            <div className="flex justify-end">
              <button
                type="button"
                onClick={() => onRequestRecycle(selectedFolderList)}
                className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer shadow-sm"
              >
                <Trash2 className="h-3.5 w-3.5" aria-hidden="true" /> Move {selectedFolderList.length} Duplicate Folder(s) to Recycle Bin
              </button>
            </div>
          )}
          {dupFolderGroups.length === 0 ? (
            <BentoCard>
              <p className="text-xs text-slate-500 py-4 text-center">
                No identical Merkle-verified duplicate folders detected in the latest storage scan.
              </p>
            </BentoCard>
          ) : (
            dupFolderGroups.map((fg) => (
              <BentoCard key={fg.merkle_hash} className="p-4 space-y-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="text-xs font-bold text-slate-900">
                      {fg.folders.length} identical folder trees · {fg.file_count.toLocaleString()} files each
                    </div>
                    <div className="font-mono text-[11px] text-slate-500" dir="ltr">
                      Merkle BLAKE3: {fg.merkle_hash.slice(0, 16)}…
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <Badge tone="blue">{fmtGB(fg.total_bytes / 1_073_741_824)} each</Badge>
                    <Badge tone="coral">Save {fmtGB(fg.recoverable_bytes / 1_073_741_824)}</Badge>
                  </div>
                </div>
                <div className="space-y-1.5">
                  {fg.folders.map((dirPath, idx) => {
                    const checked = !!selectedDupFolders[dirPath];
                    const canCheck = canToggleDuplicateFolder(fg, dirPath, selectedDupFolders, true);
                    return (
                      <div
                        key={dirPath}
                        className="flex items-center justify-between gap-2 rounded-xl border border-slate-100 bg-slate-50/60 px-3 py-2 text-xs"
                      >
                        <div className="flex items-center gap-2.5 min-w-0">
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={!checked && !canCheck}
                            onChange={(e) => {
                              const nextChecked = e.target.checked;
                              if (!canToggleDuplicateFolder(fg, dirPath, selectedDupFolders, nextChecked)) {
                                return;
                              }
                              setSelectedDupFolders({ ...selectedDupFolders, [dirPath]: nextChecked });
                            }}
                            aria-label={`Select duplicate folder ${dirPath}`}
                            className="h-4 w-4 rounded accent-rose-600 cursor-pointer shrink-0"
                          />
                          <Badge tone={idx === 0 ? 'blue' : 'amber'}>
                            {idx === 0 ? 'Primary Copy' : 'Duplicate Tree'}
                          </Badge>
                          <span className="font-mono text-[11px] text-slate-800 truncate" dir="ltr">
                            {dirPath}
                          </span>
                        </div>
                        <button
                          type="button"
                          onClick={() => onInspectPath(dirPath)}
                          aria-label={`Inspect ${dirPath}`}
                          className="rounded-lg p-1.5 text-slate-500 hover:bg-violet-50 hover:text-violet-600 cursor-pointer shrink-0"
                        >
                          <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                        </button>
                      </div>
                    );
                  })}
                </div>
              </BentoCard>
            ))
          )}
        </div>
      ) : (
      <>
      {/* #53 Smart Auto-Select Presets Toolbar */}
      <div className="bento-card p-3.5 space-y-2.5">
        <div className="flex flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-1 text-xs font-semibold text-slate-700">
            <Wand2 className="h-3.5 w-3.5 text-violet-600" aria-hidden="true" /> Smart Auto-Select:
          </span>
          {(
            [
              { id: 'keep_newest', label: 'Keep Newest' },
              { id: 'keep_oldest', label: 'Keep Oldest' },
              { id: 'keep_shortest_path', label: 'Keep Shortest Path' },
              { id: 'keep_highest_resolution', label: 'Keep Highest Resolution' },
              { id: 'prefer_folder', label: 'Prefer Folder Priority' },
            ] as const
          ).map((preset) => (
            <button
              key={preset.id}
              type="button"
              aria-pressed={activeSmartRule === preset.id}
              disabled={preset.id === 'prefer_folder' && !folderPick}
              onClick={() => applySmartPreset(preset.id)}
              className={`rounded-xl px-2.5 py-1.5 text-[11px] font-semibold cursor-pointer disabled:opacity-50 ${
                activeSmartRule === preset.id
                  ? 'bg-violet-600 text-white'
                  : 'border border-violet-200 bg-violet-50/70 text-violet-800 hover:bg-violet-100'
              }`}
            >
              {preset.label}
            </button>
          ))}
          {selectedList.length > 0 && (
            <button
              type="button"
              onClick={() => {
                setSelectedCopies({});
                setActiveSmartRule(null);
              }}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-medium text-slate-600 hover:bg-slate-50 cursor-pointer"
            >
              Clear Selection
            </button>
          )}
        </div>
      </div>

      {/* #65 Precision Filter for Duplicate Copies */}
      {dupPrecisionItems.length > 0 && (
        <div className="space-y-2">
          {!isAdvanced && (
            <div className="flex justify-end">
              <button
                type="button"
                aria-expanded={showAdvancedFilter}
                onClick={() => setShowAdvancedFilter((v) => !v)}
                className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <SlidersHorizontal className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />
                {t('mode.advancedFilter')}
              </button>
            </div>
          )}
          {(isAdvanced || showAdvancedFilter) && (
            <PrecisionFilterBar
              title="Precision Duplicate Filter"
              items={dupPrecisionItems}
              selectedIds={selectedCopiesSet}
              filter={precisionFilter}
              onChangeFilter={setPrecisionFilter}
              onSelectMatching={(ids) => {
                const next = { ...selectedCopies };
                ids.forEach((id) => {
                  next[id] = true;
                });
                setSelectedCopies(next);
              }}
              onDeselectMatching={(ids) => {
                const next = { ...selectedCopies };
                ids.forEach((id) => {
                  delete next[id];
                });
                setSelectedCopies(next);
              }}
            />
          )}
        </div>
      )}

      {/* WS12 #5: Sort + Select-by-Folder Toolbar */}
      <div className="bento-card p-3.5 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-xs font-semibold text-slate-600">{t('duplicates.sortBy')}</span>
            {(
              [
                { id: 'size', label: t('duplicates.sortSize') },
                { id: 'count', label: t('duplicates.sortCount') },
                { id: 'path', label: t('duplicates.sortPath') },
              ] as const
            ).map((opt) => (
              <button
                type="button"
                key={opt.id}
                aria-pressed={sortBy === opt.id}
                onClick={() => setSortBy(opt.id)}
                className={`rounded-xl px-3 py-1.5 text-xs font-semibold cursor-pointer ${
                  sortBy === opt.id
                    ? 'bg-blue-600 text-white'
                    : 'bg-white border border-slate-200 text-slate-700 hover:bg-slate-50'
                }`}
              >
                {opt.label}
              </button>
            ))}
            <button
              type="button"
              onClick={() => setSortDir((d) => (d === 'desc' ? 'asc' : 'desc'))}
              aria-label={sortDir === 'desc' ? t('duplicates.sortDesc') : t('duplicates.sortAsc')}
              className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <ArrowUpDown className="h-3.5 w-3.5" aria-hidden="true" />
              {sortDir === 'desc' ? t('duplicates.sortDesc') : t('duplicates.sortAsc')}
            </button>
            <button
              type="button"
              onClick={verifyAllVisible}
              disabled={verifying}
              className="inline-flex items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${verifying ? 'animate-spin' : ''}`} aria-hidden="true" /> {t('common.verifyLiveDisk')}
            </button>
          </div>

          {selectedList.length > 0 && (
            <button
              type="button"
              onClick={() => onRequestRecycle(selectedList)}
              className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer shadow-sm"
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" /> {t('duplicates.moveSelected', { count: selectedList.length })}
            </button>
          )}
        </div>

        {/* Select all duplicates inside folder X */}
        {duplicateFolders.length > 0 && (
          <div className="flex flex-wrap items-center gap-2 pt-2 border-t border-slate-100">
            <label htmlFor="dup-folder-select" className="text-xs font-semibold text-slate-600">
              {t('duplicates.selectFolderLabel')}
            </label>
            <select
              id="dup-folder-select"
              value={folderPick}
              onChange={(e) => setFolderPick(e.target.value)}
              className="flex-1 min-w-[200px] rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono text-slate-800"
              dir="ltr"
            >
              <option value="">{t('duplicates.selectFolderPlaceholder')}</option>
              {duplicateFolders.map(([dir, cnt]) => (
                <option key={dir} value={dir}>
                  {dir} ({cnt})
                </option>
              ))}
            </select>
            <button
              type="button"
              disabled={!folderPick}
              onClick={selectAllInFolder}
              className="inline-flex items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
            >
              <CheckSquare className="h-3.5 w-3.5" aria-hidden="true" /> {t('duplicates.selectFolderBtn')}
            </button>
          </div>
        )}
      </div>

      <div className="space-y-3">
        {visibleGroups.slice(0, 80).map((g: any) => {
          const isOpen = !!expanded[g.hash_sha256];
          const saveDisplay = (g.recoverable_mb ?? 0) >= 1024 ? fmtGB((g.recoverable_mb ?? 0) / 1024) : `${g.recoverable_mb ?? 0} MB`;
          return (
            <div key={g.hash_sha256} className="bento-card overflow-hidden">
              <div className="flex items-center justify-between gap-2 p-4 hover:bg-slate-50/70">
                <button
                  type="button"
                  aria-expanded={isOpen}
                  onClick={() => setExpanded({ ...expanded, [g.hash_sha256]: !isOpen })}
                  className="flex-1 flex items-center justify-between gap-3 text-start cursor-pointer min-w-0"
                >
                  <div className="flex items-center gap-3 min-w-0">
                    {isOpen ? (
                      <ChevronDown className="h-4 w-4 text-slate-500 shrink-0" aria-hidden="true" />
                    ) : (
                      <ChevronRight className="h-4 w-4 text-slate-500 shrink-0 rtl:rotate-180" aria-hidden="true" />
                    )}
                    <div className="min-w-0">
                      <div className="text-xs font-semibold text-slate-900 truncate">
                        <span dir="ltr">{g.files?.[0]?.name || t('duplicates.groupFallback')}</span>{' '}
                        <span className="font-normal text-slate-500">{t('duplicates.identicalCopies', { count: g.copies })}</span>
                      </div>
                      <div className="text-[11px] text-slate-600 mt-0.5">
                        <span dir="ltr">BLAKE3: <span className="font-mono">{g.hash_sha256}…</span></span> · {t('duplicates.retainReason')} {g.reason}
                      </div>
                    </div>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    <Badge tone="violet">{g.category}</Badge>
                    <Badge tone="coral">{t('duplicates.saveBadge', { size: saveDisplay })}</Badge>
                  </div>
                </button>
                <button
                  type="button"
                  onClick={() => onIgnoreDuplicate?.(g.hash_sha256)}
                  title={t('duplicates.ignoreForever')}
                  aria-label={`${t('duplicates.ignoreForever')}: ${g.files?.[0]?.name || g.hash_sha256}`}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-medium text-slate-600 hover:bg-slate-100 hover:text-slate-900 cursor-pointer shrink-0"
                >
                  <EyeOff className="h-3.5 w-3.5" aria-hidden="true" />
                  <span className="hidden sm:inline">{t('duplicates.ignoreForever')}</span>
                </button>
              </div>
              {isOpen && (
                <div className="border-t border-slate-100 bg-slate-50/40 p-4 space-y-2">
                  {g.files.map((f: any) => {
                    const gone = liveExists[f.path] === false;
                    return (
                      <div
                        key={f.path}
                        className={`flex items-center justify-between gap-2 rounded-xl bg-white border border-slate-100 px-3 py-2 text-xs ${gone ? 'opacity-45 line-through' : ''}`}
                      >
                        <div className="flex items-center gap-2.5 min-w-0">
                          {!f.is_recommended_keep && !gone && (
                            <input
                              type="checkbox"
                              checked={!!selectedCopies[f.path]}
                              onChange={(e) => setSelectedCopies({ ...selectedCopies, [f.path]: e.target.checked })}
                              aria-label={t('a11y.selectItem', { name: f.path })}
                              className="h-4 w-4 rounded accent-rose-600 cursor-pointer shrink-0"
                            />
                          )}
                          <div className="min-w-0">
                            <div className="flex items-center gap-2">
                              <Badge tone={gone ? 'neutral' : f.is_recommended_keep ? 'blue' : 'amber'}>
                                {gone ? t('duplicates.alreadyDeleted') : f.is_recommended_keep ? t('duplicates.recommendedKeep') : t('duplicates.redundantCopy')}
                              </Badge>
                              <button
                                type="button"
                                onClick={() => onInspectPath(f.path)}
                                className="font-mono text-[11px] text-slate-700 truncate hover:text-blue-600 cursor-pointer text-start"
                                dir="ltr"
                              >
                                {f.path}
                              </button>
                            </div>
                            <div className="mt-1 text-[10px] text-slate-500">
                              {t('common.modified')}: <span dir="ltr">{fmtTime(f.mtime)}</span>
                            </div>
                          </div>
                        </div>
                        <div className="flex items-center gap-1 shrink-0">
                          <button
                            type="button"
                            onClick={() => openLocalFolder(f.path)}
                            title={t('common.openFolderShort')}
                            aria-label={`${t('common.openFolderShort')}: ${f.name || f.path}`}
                            className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-700 hover:bg-blue-50 hover:text-blue-700 cursor-pointer"
                          >
                            <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                            <span className="hidden md:inline">{t('common.openFolderShort')}</span>
                          </button>
                          <button
                            type="button"
                            onClick={() => onInspectPath(f.path)}
                            title={t('common.inspectLive')}
                            aria-label={`${t('common.inspectLive')}: ${f.name || f.path}`}
                            className="rounded-lg p-1.5 text-slate-500 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                          >
                            <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                          </button>
                          <PathActions path={f.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })}
      </div>
      </>
      )}
    </div>
  );
}

/* ==================== 05. FORGOTTEN FILES ==================== */
export function ForgottenFilesPage({ bundle, favorites, onToggleFavorite, onInspectPath, onRequestRecycle, settings }: CommonProps) {
  const { t } = useI18n();
  const palette = getChartPalette(settings?.chart_palette);
  const [ageChartView, setAgeChartView] = useState<'chart' | 'table'>('chart');
  const fg = bundle.forgotten_files || {};
  const buckets = fg.age_buckets || {};
  const chartData = Object.entries(buckets).map(([k, v]: [string, any]) => ({
    bucket: k.replace(/_/g, ' '),
    gb: v.gb || 0,
    count: v.count || 0,
  }));

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={fg.generated_at} note={t('forgotten.freshnessNote')} />

      <BentoCard
        title={t('forgotten.ageTitle')}
        subtitle={t('forgotten.ageSub')}
        action={<ChartTableToggle mode={ageChartView} onChange={setAgeChartView} />}
      >
        {ageChartView === 'chart' ? (
          <div className="h-64" dir="ltr" role="img" aria-label={t('forgotten.ageTitle')}>
            <VerticalBarChart
              data={chartData}
              labelKey="bucket"
              valueKey="gb"
              colors={palette}
              unit="GB"
              tooltipLabel={t('common.storage')}
            />
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-600">
                  <th className="py-2 pe-3">{t('common.age')}</th>
                  <th className="py-2 pe-3">{t('common.size')}</th>
                  <th className="py-2 text-end">{t('common.files', { count: '' }).trim()}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {chartData.map((row) => (
                  <tr key={row.bucket}>
                    <td className="py-2 pe-3 font-medium text-slate-800">{row.bucket}</td>
                    <td className="py-2 pe-3 font-mono font-semibold text-slate-900" dir="ltr">{fmtGB(row.gb)}</td>
                    <td className="py-2 text-end font-mono text-slate-600">{row.count.toLocaleString()}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </BentoCard>

      <BentoCard title={t('forgotten.inactiveTitle')} subtitle={t('forgotten.inactiveSub')}>
        <div className="overflow-x-auto">
          <table className="w-full text-start text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pe-3">{t('common.file')}</th>
                <th className="py-2 pe-3">{t('common.age')}</th>
                <th className="py-2 pe-3">{t('common.size')}</th>
                <th className="py-2 pe-3">{t('forgotten.colClassification')}</th>
                <th className="py-2 text-end">{t('common.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {(fg.large_forgotten_files || []).slice(0, 80).map((f: any) => (
                <tr key={f.path} onClick={() => onInspectPath(f.path)} className="hover:bg-blue-50/40 cursor-pointer transition-colors">
                  <td className="py-2.5 pe-3 max-w-md">
                    <div className="font-medium text-slate-900 truncate" dir="ltr">{f.name}</div>
                    <div className="font-mono text-[10px] text-slate-400 truncate" dir="ltr">{f.path}</div>
                  </td>
                  <td className="py-2.5 pe-3 text-slate-600">{t('common.days', { days: f.age_days })}</td>
                  <td className="py-2.5 pe-3 font-mono font-semibold" dir="ltr">
                    {(f.mb ?? 0) >= 1024 ? fmtGB((f.mb ?? 0) / 1024) : `${f.mb ?? 0} MB`}
                  </td>
                  <td className="py-2.5 pe-3">
                    <Badge tone={severityTone(f.classification)}>{f.classification}</Badge>
                  </td>
                  <td className="py-2.5 text-end" onClick={(e) => e.stopPropagation()}>
                    <div className="inline-flex items-center gap-1">
                      {!String(f.classification).includes('Protected') && (
                        <button
                          onClick={() => onRequestRecycle([f.path])}
                          title={t('common.moveToRecycleBin')}
                          className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600 cursor-pointer"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      )}
                      <PathActions path={f.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </BentoCard>
    </div>
  );
}
