import React, { useMemo, useState } from 'react';
import {
  BarChart, Bar, XAxis, YAxis, Tooltip, ResponsiveContainer, PieChart, Pie, Cell, Treemap,
} from 'recharts';
import {
  HardDrive, ShieldAlert, Sparkles, GitBranch, FolderTree, ChevronRight,
  ChevronDown, ArrowLeft, Layers, Files, CopyCheck, Clock, Download,
  Trash2, CheckCircle2, RefreshCw, Eye, Search, ArrowUpDown,
} from 'lucide-react';
import { AtlasBundle, Lang, PageId, exportCSV, fmtGB, fmtTime } from '../types';
import { UI_TEXT } from '../i18n';
import {
  Badge, BentoCard, CHART_COLORS, FreshnessBar, LimitationsBox, PathActions, ScoreRing, severityTone,
} from '../components/UiPrimitives';
import { LiquidDriveCard, OrbitalDriveSystem, StorageGravityUniverse } from '../components/DesignSpells';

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
}

/* ==================== 01. COMMAND CENTER ==================== */
export function CommandCenterPage({
  bundle,
  onNavigate,
  onInspectPath,
  lang = 'en',
  onTriggerRescan,
  scanStatus,
}: CommonProps) {
  const sum = bundle.summary || {};
  const hs = sum.health_scores || {};
  const k = sum.kpis || {};
  const drives = bundle.storage?.drives || [];
  const actions = bundle.cleanup_plan?.actions || [];
  const items = bundle.classification?.items || [];
  const criticals = items.filter((i: any) => i.classification === 'Critical Issue');
  const isFirstRun = (bundle.storage?.summary?.total_files_inspected || 0) === 0;
  const t = UI_TEXT[lang] || UI_TEXT.en;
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
            title: dupGb > 0 ? `Reclaim ${fmtGB(dupGb)} Exact Duplicates` : `Review ${dupFiles.toLocaleString()} Duplicate Copies`,
            desc: `Move ${dupFiles.toLocaleString()} verified BLAKE3 redundant copies across ${dupGroups.toLocaleString()} groups to Recycle Bin.`,
            impact: `${fmtGB(dupGb)} · Low Risk`,
            page: 'duplicates' as PageId,
            tone: 'blue' as const,
          }
        : {
            step: '01',
            title: 'No Exact Duplicates Detected',
            desc: 'Run a full scan or open Duplicate Finder to verify BLAKE3 file hashes.',
            impact: '0.00 GB · Ready',
            page: 'duplicates' as PageId,
            tone: 'blue' as const,
          };

    // Step 02: Caches & Temp (from cleanup_plan low-risk non-duplicate actions, fallback to dev_dependencies caches)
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
            title: `Clear Caches & Temp (${fmtGB(cacheGb)})`,
            desc:
              nonDupLowRiskActions.length > 0
                ? `Review ${nonDupLowRiskActions.length} low-risk cache & temp action(s) in Cleanup Planner.`
                : 'Prune reproducible AppData, Shader, and package manager caches.',
            impact: `${fmtGB(cacheGb)} · Low Risk`,
            page: 'cleanup' as PageId,
            tone: 'violet' as const,
          }
        : {
            step: '02',
            title: 'Caches & Temp Ready',
            desc: 'No reproducible cache or temp cleanup actions queued yet.',
            impact: '0.00 GB · Ready',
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
                ? `Trim ${inactiveWt} Inactive Worktree${inactiveWt === 1 ? '' : 's'}`
                : `Review ${secondaryWt} Secondary Worktree${secondaryWt === 1 ? '' : 's'}`,
            desc:
              dirtyWt > 0
                ? `Clean inactive Git worktrees while protecting ${dirtyWt} dirty one${dirtyWt === 1 ? '' : 's'}.`
                : 'Inspect secondary Git worktrees for safe cleanup.',
            impact: wtReclaimGb >= 0.01 ? `${fmtGB(wtReclaimGb)} · Clean Dev` : 'Clean Dev',
            page: 'worktrees' as PageId,
            tone: 'amber' as const,
          }
        : {
            step: '03',
            title: 'Git Worktrees Clean',
            desc: 'No inactive secondary Git worktrees detected on this machine.',
            impact: '0 Pending · Ready',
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
            title: 'Check Battery & Idle RAM',
            desc: `Battery at ${battHealthNum.toFixed(1)}% health${ramPct ? `; avg RAM at ${ramPct}%` : ''}. Review sensors & SMART disks.`,
            impact: battHealthNum < 60 ? `${battHealthNum.toFixed(0)}% Health · Check` : `${battHealthNum.toFixed(0)}% Health`,
            page: 'hardware' as PageId,
            tone: battHealthNum < 60 ? ('coral' as const) : ('blue' as const),
          }
        : hwIssuesCount > 0
        ? {
            step: '04',
            title: `Review ${hwIssuesCount} Hardware Alert${hwIssuesCount === 1 ? '' : 's'}`,
            desc: 'Inspect physical disks, GPU telemetry, and hardware diagnostics.',
            impact: `${hwIssuesCount} Alert${hwIssuesCount === 1 ? '' : 's'}`,
            page: 'hardware' as PageId,
            tone: 'coral' as const,
          }
        : {
            step: '04',
            title: 'Check Hardware & Idle RAM',
            desc: ramPct
              ? `Avg RAM at ${ramPct}%. Inspect CPU, GPU, SMART disks, and live telemetry.`
              : 'Inspect CPU, GPU, SMART disks, and live hardware telemetry.',
            impact: 'Hardware & Speed',
            page: 'hardware' as PageId,
            tone: 'blue' as const,
          };

    return [step1, step2, step3, step4];
  }, [bundle, actions]);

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

      {/* First-Run Welcome CTA Banner (shown before first deep storage scan) */}
      {isFirstRun && (
        <div className="rounded-2xl border border-blue-200/90 bg-gradient-to-br from-blue-600 via-indigo-600 to-violet-600 p-5 sm:p-6 text-white shadow-md">
          <div className="flex flex-col lg:flex-row lg:items-center lg:justify-between gap-4">
            <div className="space-y-1.5 max-w-2xl">
              <div className="inline-flex items-center gap-1.5 rounded-full bg-white/15 px-3 py-0.5 text-[11px] font-semibold backdrop-blur-xs">
                <Sparkles className="h-3.5 w-3.5" />
                <span>{t.firstRunBadge}</span>
              </div>
              <h2 className="text-lg sm:text-xl font-extrabold tracking-tight">{t.firstRunTitle}</h2>
              <p className="text-xs sm:text-sm text-blue-50/90 leading-relaxed">{t.firstRunSubtitle}</p>
            </div>
            <div className="flex flex-col items-stretch sm:items-end gap-2 shrink-0">
              <button
                disabled={isScanning || !onTriggerRescan}
                onClick={() => onTriggerRescan?.('all')}
                className="inline-flex items-center justify-center gap-2 rounded-xl bg-white px-5 py-3 text-xs sm:text-sm font-bold text-blue-700 shadow-sm hover:bg-blue-50 disabled:opacity-75 transition cursor-pointer"
              >
                <RefreshCw className={`h-4 w-4 ${isScanning ? 'animate-spin' : ''}`} />
                <span>{isScanning ? t.firstRunScanning : t.firstRunCta}</span>
              </button>
              {isScanning && (
                <div className="rounded-xl bg-white/15 px-3 py-1.5 text-[11px] font-mono text-blue-50 max-w-xs truncate">
                  {latestScanLog || `Running ${scanStatus?.category || 'all'} scan...`}
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Hero Bento Row: Overall Score + Domain Rings */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        <BentoCard
          className="lg:col-span-5 bg-gradient-to-br from-white via-white to-blue-50/40"
          title="Overall Computer Health"
          subtitle="Weighted score across 6 verified audit domains"
          action={<Badge tone="blue">Non-Destructive Audit</Badge>}
        >
          <div className="flex flex-col sm:flex-row items-center gap-6">
            <ScoreRing score={hs.overall ?? 0} label="ATLAS Health Index" size={126} />
            <div className="flex-1 space-y-2.5 text-xs">
              <div className="flex justify-between py-1 border-b border-slate-100">
                <span className="text-slate-500">Recoverable Storage</span>
                <span className="font-bold text-blue-600">{fmtGB(k.estimated_recoverable_gb)}</span>
              </div>
              <div className="flex justify-between py-1 border-b border-slate-100">
                <span className="text-slate-500">Critical Issues</span>
                <span className="font-bold text-rose-600">{k.critical_issues_total ?? 0}</span>
              </div>
              <div className="flex justify-between py-1 border-b border-slate-100">
                <span className="text-slate-500">Files Inspected</span>
                <span className="font-semibold text-slate-800">{(k.files_inspected || 0).toLocaleString()}</span>
              </div>
              <div className="flex justify-between py-1">
                <span className="text-slate-500">Audit Coverage</span>
                <span className="font-semibold text-slate-800">
                  {k.drives_scanned || 0} drives · {sum.audit_coverage?.admin_elevated ? 'Admin' : 'Standard User'}
                </span>
              </div>
            </div>
          </div>
          {hs.methodology && (
            <p className="mt-4 rounded-xl bg-slate-50 p-2.5 text-[11px] leading-relaxed text-slate-500">
              <strong className="text-slate-700">Calculation:</strong> {hs.methodology}
            </p>
          )}
        </BentoCard>

        <BentoCard className="lg:col-span-7" title="Domain Health Breakdown" subtitle="Click any domain metric to investigate">
          <div className="grid grid-cols-2 sm:grid-cols-3 gap-4 py-1">
            <button onClick={() => onNavigate('storage')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
              <ScoreRing score={hs.storage ?? 0} label="Storage Health" size={82} />
            </button>
            <button onClick={() => onNavigate('hardware')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
              <ScoreRing score={hs.hardware ?? 0} label="Hardware Health" size={82} />
            </button>
            <button onClick={() => onNavigate('os_health')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
              <ScoreRing score={hs.os_software ?? 0} label="OS & Software" size={82} />
            </button>
            <button onClick={() => onNavigate('security')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
              <ScoreRing score={hs.security ?? 0} label="Security Posture" size={82} />
            </button>
            <button onClick={() => onNavigate('performance')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
              <ScoreRing score={hs.performance ?? 0} label="RAM & Performance" size={82} />
            </button>
            <button onClick={() => onNavigate('git')} className="rounded-2xl p-2 hover:bg-slate-50 transition cursor-pointer">
              <ScoreRing score={hs.dev_environment ?? 0} label="Dev Environment" size={82} />
            </button>
          </div>
        </BentoCard>
      </div>

      {/* KPI Bento Strip */}
      <div className="grid grid-cols-2 md:grid-cols-4 xl:grid-cols-6 gap-4">
        {[
          { label: 'Total Recoverable', value: fmtGB(k.estimated_recoverable_gb), sub: `Low-risk: ${fmtGB(k.low_risk_recoverable_gb)}`, color: 'text-blue-600', page: 'cleanup' as PageId },
          { label: 'Verified Duplicates', value: (k.verified_duplicate_files || 0).toLocaleString(), sub: `${k.verified_duplicate_groups || 0} BLAKE3 groups`, color: 'text-violet-600', page: 'duplicates' as PageId },
          { label: 'Git Repos / Stale', value: `${k.git_repos_total || 0} / ${k.stale_branches || 0}`, sub: `${k.inactive_worktrees || 0} inactive worktrees`, color: 'text-indigo-600', page: 'git' as PageId },
          { label: 'Protected Pro Assets', value: (k.protected_pro_files || 0).toLocaleString(), sub: 'CAD, BIM, 3D, Creative', color: 'text-violet-700', page: 'projects' as PageId },
          { label: 'Abandoned Candidates', value: (k.abandoned_projects || 0).toLocaleString(), sub: 'Inactive repos & scratch', color: 'text-amber-600', page: 'ai_workspaces' as PageId },
          { label: 'RAM / CPU (3-sample)', value: `${k.avg_ram_percent || 0}% / ${k.avg_cpu_percent || 0}%`, sub: `${k.installed_apps || 0} installed apps`, color: 'text-rose-600', page: 'performance' as PageId },
        ].map((tile) => (
          <button
            key={tile.label}
            onClick={() => onNavigate(tile.page)}
            className="bento-card p-4 text-left hover:border-blue-200 cursor-pointer"
          >
            <div className="text-[11px] font-medium text-slate-500">{tile.label}</div>
            <div className={`mt-1 text-2xl font-bold tracking-tight ${tile.color}`}>{tile.value}</div>
            <div className="mt-1 text-[11px] text-slate-400 truncate">{tile.sub}</div>
          </button>
        ))}
      </div>

      {/* Drives + Critical Issues + Classification Distribution */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        <BentoCard className="lg:col-span-5" title="Local Drives Overview (3D Interactive)" subtitle="Hover for 3D tilt · Click any drive to explore">
          {drives.length === 0 ? (
            <p className="text-xs text-slate-500 py-6 text-center">No drives scanned yet. Start a full PC scan to map local storage.</p>
          ) : (
            <div className="space-y-3">
              {drives.map((d: any) => (
                <LiquidDriveCard key={d.drive} drive={d} onClick={() => onNavigate('storage')} />
              ))}
            </div>
          )}
        </BentoCard>

        <BentoCard
          className="lg:col-span-4"
          title="Priority Issues & Alerts"
          subtitle={`${criticals.length} critical item(s) requiring attention`}
          action={<Badge tone="coral">{criticals.length} Critical</Badge>}
        >
          <div className="space-y-2.5 max-h-72 overflow-y-auto pr-1">
            {criticals.length === 0 ? (
              <p className="text-xs text-slate-500">No critical issues detected in verified checks.</p>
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

        <BentoCard className="lg:col-span-3" title="Classification Mix" subtitle="Actionable items by tier">
          <div className="h-56">
            <ResponsiveContainer width="100%" height="100%">
              <PieChart>
                <Pie data={riskChart} dataKey="value" nameKey="name" innerRadius={42} outerRadius={72} paddingAngle={3}>
                  {riskChart.map((_, idx) => (
                    <Cell key={idx} fill={CHART_COLORS[idx % CHART_COLORS.length]} />
                  ))}
                </Pie>
                <Tooltip />
              </PieChart>
            </ResponsiveContainer>
          </div>
          <div className="flex flex-wrap gap-1.5 justify-center">
            {riskChart.map((r, idx) => (
              <span key={r.name} className="inline-flex items-center gap-1 text-[10px] text-slate-600">
                <span className="h-2 w-2 rounded-full" style={{ background: CHART_COLORS[idx % CHART_COLORS.length] }} />
                {r.name} ({r.value})
              </span>
            ))}
          </div>
        </BentoCard>
      </div>

      {/* Interactive 2D Physics Storage Gravity Universe + Orbital Drive Solar System */}
      <div className="grid grid-cols-1 xl:grid-cols-12 gap-5">
        <BentoCard
          className="xl:col-span-7"
          title="Storage Gravity Universe (Interactive Physics Playground)"
          subtitle="Drag, toss, shake, toggle Zero-G, or click any folder orb to inspect live"
          action={<Badge tone="violet">Physics Canvas</Badge>}
        >
          <StorageGravityUniverse
            folders={(bundle.storage?.largest_dirs || []).slice(0, 14)}
            onInspectPath={onInspectPath}
          />
        </BentoCard>

        <BentoCard
          className="xl:col-span-5"
          title="Orbital Drive Solar System"
          subtitle="Live orbiting capacity map — click any planet to inspect that drive"
          action={<Badge tone="blue">Interactive Map</Badge>}
        >
          <OrbitalDriveSystem drives={drives} onSelectDrive={onInspectPath} />
        </BentoCard>
      </div>

      {/* Guided Action Roadmap: Where to Start First */}
      <BentoCard
        title="Guided Action Roadmap — Recommended Starting Sequence"
        subtitle="Dynamically computed from your latest audit — prioritized by safety and immediate relief"
        action={<Badge tone="blue">4-Step Plan</Badge>}
      >
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3">
          {roadmapSteps.map((item) => (
            <button
              key={item.step}
              onClick={() => onNavigate(item.page)}
              className="rounded-2xl border border-slate-100 bg-slate-50/70 p-3.5 text-left hover:border-blue-300 hover:bg-blue-50/30 transition cursor-pointer group"
            >
              <div className="flex items-center justify-between mb-1.5">
                <span className="font-mono text-xs font-extrabold text-blue-600">STEP {item.step}</span>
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
        title="Top Recovery Opportunities (Disjoint — No Double-Counting)"
        subtitle="Preview only — select and plan inside Cleanup Planner"
        action={
          <button
            onClick={() => onNavigate('cleanup')}
            className="rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-blue-700 cursor-pointer"
          >
            Open Cleanup Planner →
          </button>
        }
      >
        {actions.length === 0 ? (
          <p className="text-xs text-slate-500">No recovery opportunities queued yet. Run a full scan to analyze recoverable storage.</p>
        ) : (
          <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
            {actions.slice(0, 6).map((a: any) => (
              <div key={a.id} className="rounded-xl border border-slate-100 bg-slate-50/50 p-3.5">
                <div className="flex items-center justify-between gap-2 mb-1">
                  <Badge tone={severityTone(a.risk_tier)}>{a.risk_tier}</Badge>
                  <span className="text-sm font-bold text-blue-600">{fmtGB(a.recoverable_gb)}</span>
                </div>
                <div className="text-xs font-semibold text-slate-900">{a.title}</div>
                <p className="mt-1 text-[11px] text-slate-500 line-clamp-2">{a.evidence}</p>
              </div>
            ))}
          </div>
        )}
      </BentoCard>

      <LimitationsBox items={hs.missing_data_notes} />
    </div>
  );
}

function TreemapTile(props: any) {
  const { x, y, width, height, name, size, index, onTileClick, node } = props;
  if (!width || !height || width < 42 || height < 26) return <g />;
  const fill = CHART_COLORS[(index || 0) % CHART_COLORS.length];
  return (
    <g
      onClick={() => node && onTileClick && onTileClick(node)}
      style={{ cursor: node ? 'pointer' : 'default' }}
    >
      <rect x={x} y={y} width={width} height={height} rx={8} ry={8} fill={fill} fillOpacity={0.88} stroke="#FFFFFF" strokeWidth={2} />
      <text x={x + 8} y={y + 18} fill="#FFFFFF" fontSize={11} fontWeight={600}>
        {String(name || '').slice(0, Math.floor(width / 7))}
      </text>
      {height > 40 && (
        <text x={x + 8} y={y + 34} fill="#FFFFFF" fillOpacity={0.9} fontSize={10}>
          {size} GB {node?.children?.length ? '▸' : ''}
        </text>
      )}
    </g>
  );
}

/* ==================== 02. STORAGE EXPLORER ==================== */
export function StorageExplorerPage({ bundle, favorites, onToggleFavorite, onInspectPath }: CommonProps) {
  const st = bundle.storage || {};
  const hierarchy = st.hierarchy || [];
  const [trail, setTrail] = useState<any[]>([]);
  const activeRoot = trail.length > 0 ? trail[trail.length - 1] : null;
  const currentNodes = activeRoot ? (activeRoot.children || []) : hierarchy;

  const treemapData = useMemo(() => {
    return currentNodes
      .filter((n: any) => (n.gb || 0) > 0.05)
      .slice(0, 20)
      .map((n: any, idx: number) => ({
        name: n.name,
        size: Number((n.gb || 0).toFixed(2)),
        path: n.path,
        fill: CHART_COLORS[idx % CHART_COLORS.length],
        node: n,
      }));
  }, [currentNodes]);

  const byCat = (st.by_category || []).slice(0, 10);

  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={st.generated_at}
        note={`Hardlinks deduped: ${(st.summary?.hardlinks_deduplicated || 0).toLocaleString()} · Cloud-only skipped: ${(st.summary?.cloud_only_files_skipped || 0).toLocaleString()} · Reparse skipped: ${(st.summary?.reparse_points_skipped || 0).toLocaleString()}`}
      />

      {/* Interactive Treemap + Drill-down */}
      <BentoCard
        title="Interactive Storage Map (Treemap)"
        subtitle="Click any folder card below to drill down into subdirectories"
        action={
          trail.length > 0 ? (
            <button
              onClick={() => setTrail(trail.slice(0, -1))}
              className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <ArrowLeft className="h-3.5 w-3.5" /> Up one level
            </button>
          ) : (
            <Badge tone="blue">All Local Drives</Badge>
          )
        }
      >
        <div className="mb-3 flex flex-wrap items-center gap-1 text-xs text-slate-500">
          <button onClick={() => setTrail([])} className="font-medium text-blue-600 hover:underline cursor-pointer">
            Computer
          </button>
          {trail.map((t, i) => (
            <React.Fragment key={t.path}>
              <ChevronRight className="h-3.5 w-3.5 text-slate-400" />
              <button
                onClick={() => setTrail(trail.slice(0, i + 1))}
                className="font-medium text-slate-700 hover:text-blue-600 cursor-pointer"
              >
                {t.name}
              </button>
            </React.Fragment>
          ))}
        </div>

        <div className="h-72 w-full">
          <ResponsiveContainer width="100%" height="100%">
            <Treemap
              data={treemapData}
              dataKey="size"
              nameKey="name"
              stroke="#FFFFFF"
              fill="#3B82F6"
              content={
                <TreemapTile
                  onTileClick={(node: any) => {
                    if (node.children && node.children.length > 0) {
                      setTrail([...trail, node]);
                    } else if (node.path) {
                      onInspectPath(node.path);
                    }
                  }}
                />
              }
            />
          </ResponsiveContainer>
        </div>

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
              <div className="min-w-0 pr-2">
                <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-800 truncate">
                  <FolderTree className="h-3.5 w-3.5 text-blue-500 shrink-0" />
                  <span className="truncate">{n.name}</span>
                  {n.children?.length > 0 && <ChevronRight className="h-3.5 w-3.5 text-slate-400 shrink-0" />}
                </div>
                <div className="text-[11px] text-slate-400 truncate font-mono">{n.path}</div>
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <div className="text-right">
                  <div className="text-xs font-bold text-slate-900">{fmtGB(n.gb)}</div>
                  <div className="text-[10px] text-slate-400">{(n.files || 0).toLocaleString()} files</div>
                </div>
                <button
                  onClick={(e) => {
                    e.stopPropagation();
                    onInspectPath(n.path);
                  }}
                  title="Live Inspect Folder"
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

      {/* Distribution by File Type + Special Buckets */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard title="Storage by File Category (GB)" subtitle="Actual non-double-counted allocated file bytes">
          <div className="h-72">
            <ResponsiveContainer width="100%" height="100%">
              <BarChart data={byCat} layout="vertical" margin={{ left: 20, right: 20 }}>
                <XAxis type="number" tick={{ fontSize: 11 }} />
                <YAxis type="category" dataKey="category" width={145} tick={{ fontSize: 11 }} />
                <Tooltip formatter={(v: any) => [`${v} GB`, 'Size']} />
                <Bar dataKey="gb" radius={[0, 8, 8, 0]}>
                  {byCat.map((_: any, i: number) => (
                    <Cell key={i} fill={CHART_COLORS[i % CHART_COLORS.length]} />
                  ))}
                </Bar>
              </BarChart>
            </ResponsiveContainer>
          </div>
        </BentoCard>

        <BentoCard title="Special Storage Buckets" subtitle="Disjoint buckets (Caches, Games, AI Models, Dev, Downloads)">
          <div className="space-y-2 max-h-72 overflow-y-auto pr-1">
            {(st.special_buckets || []).map((b: any) => (
              <div key={b.bucket} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs">
                <div>
                  <div className="font-semibold text-slate-800">{b.bucket}</div>
                  <div className="text-[11px] text-slate-400">{(b.count || 0).toLocaleString()} files</div>
                </div>
                <Badge tone={b.gb >= 20 ? 'coral' : b.gb >= 5 ? 'amber' : 'blue'}>{fmtGB(b.gb)}</Badge>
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
      const r = await fetch('/api/verify-paths', {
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
      <FreshnessBar timestamp={st.generated_at} note={`${st.scanner_engine || 'Rust Parallel Scanner'} · Zero Recycle Bin / deleted files`} />

      {/* Unnecessary Clutter Summary */}
      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        {Object.entries(unnec.categories || {}).map(([k, v]: [string, any]) => (
          <BentoCard key={k} className="p-4">
            <div className="text-[11px] font-medium text-slate-500 capitalize">{k.replace(/_/g, ' ')}</div>
            <div className="mt-1 text-xl font-bold text-slate-900">{v.gb !== undefined ? fmtGB(v.gb) : `${(v.count || 0).toLocaleString()}`}</div>
            <div className="text-[11px] text-slate-400">{(v.count || 0).toLocaleString()} item(s)</div>
          </BentoCard>
        ))}
      </div>

      {/* Largest Files Table */}
      <BentoCard
        title="Largest Active Files Across All Drives"
        subtitle="Click any row to open the Live Disk Inspector · Verify live existence anytime"
        action={
          <div className="flex flex-wrap items-center gap-2">
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search filename or path..."
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs outline-none focus:border-blue-400"
            />
            <select
              value={catFilter}
              onChange={(e) => setCatFilter(e.target.value)}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-700"
            >
              {cats.map((c: any) => <option key={c} value={c}>{c}</option>)}
            </select>
            <select
              value={sortBy}
              onChange={(e) => setSortBy(e.target.value as any)}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-700"
            >
              <option value="size">Sort: Size</option>
              <option value="mtime">Sort: Modified</option>
              <option value="name">Sort: Name</option>
            </select>
            <button
              onClick={verifyLive}
              disabled={verifying}
              className="inline-flex items-center gap-1 rounded-xl border border-blue-200 bg-blue-50 px-2.5 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${verifying ? 'animate-spin' : ''}`} /> Verify Live
            </button>
            <button
              onClick={() => exportCSV(filtered, 'atlas_largest_files.csv')}
              className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" /> CSV
            </button>
          </div>
        }
      >
        <div className="overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pr-3 font-medium">File</th>
                <th className="py-2 pr-3 font-medium">Category</th>
                <th className="py-2 pr-3 font-medium">Size</th>
                <th className="py-2 pr-3 font-medium">Modified</th>
                <th className="py-2 font-medium text-right">Actions</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {filtered.slice(0, 80).map((f: any) => (
                <tr key={f.path} onClick={() => onInspectPath(f.path)} className="hover:bg-blue-50/40 cursor-pointer transition-colors">
                  <td className="py-2.5 pr-3 max-w-md">
                    <div className="font-medium text-slate-900 truncate flex items-center gap-1.5">
                      {liveExists[f.path] === true && <CheckCircle2 className="h-3.5 w-3.5 text-blue-500 shrink-0" />}
                      <span className="truncate">{f.name}</span>
                    </div>
                    <div className="font-mono text-[10px] text-slate-400 truncate">{f.path}</div>
                  </td>
                  <td className="py-2.5 pr-3"><Badge tone="violet">{f.category}</Badge></td>
                  <td className="py-2.5 pr-3 font-mono font-semibold text-slate-900">{fmtGB(f.gb)}</td>
                  <td className="py-2.5 pr-3 text-slate-500">{fmtTime(f.mtime)}</td>
                  <td className="py-2.5 text-right" onClick={(e) => e.stopPropagation()}>
                    <div className="inline-flex items-center gap-1">
                      <button
                        onClick={() => onRequestRecycle([f.path])}
                        title="Move to Recycle Bin"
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
export function DuplicateFinderPage({ bundle, favorites, onToggleFavorite, onInspectPath, onRequestRecycle }: CommonProps) {
  const dups = bundle.duplicates || {};
  const sum = dups.summary || {};
  const [tab, setTab] = useState<'verified' | 'near'>('verified');
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [selectedCopies, setSelectedCopies] = useState<Record<string, boolean>>({});
  const [liveExists, setLiveExists] = useState<Record<string, boolean>>({});
  const [verifying, setVerifying] = useState(false);

  const selectedList = Object.entries(selectedCopies).filter(([, v]) => v).map(([k]) => k);

  const verifyAllVisible = async () => {
    setVerifying(true);
    try {
      const paths: string[] = [];
      (dups.verified_groups || []).slice(0, 40).forEach((g: any) => {
        (g.files || []).forEach((f: any) => paths.push(f.path));
      });
      const r = await fetch('/api/verify-paths', {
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

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={dups.generated_at} note="Verified via Rust parallel BLAKE3 cryptographic hash · Select redundant copies to safely move to Recycle Bin" />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Verified Duplicate Groups</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.verified_groups_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Redundant Copies</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.verified_redundant_files || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Recoverable Storage</div>
          <div className="mt-1 text-2xl font-bold text-rose-600">{fmtGB(sum.total_recoverable_gb)}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Selected for Recycle Bin</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{selectedList.length}</div>
        </BentoCard>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex gap-2">
          <button
            onClick={() => setTab('verified')}
            className={`rounded-xl px-4 py-2 text-xs font-semibold cursor-pointer ${tab === 'verified' ? 'bg-blue-600 text-white' : 'bg-white border border-slate-200 text-slate-700'}`}
          >
            Verified BLAKE3 Duplicates ({(dups.verified_groups || []).length})
          </button>
          <button
            onClick={verifyAllVisible}
            disabled={verifying}
            className="inline-flex items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3.5 py-2 text-xs font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${verifying ? 'animate-spin' : ''}`} /> Verify Live on Disk
          </button>
        </div>

        {selectedList.length > 0 && (
          <button
            onClick={() => onRequestRecycle(selectedList)}
            className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer shadow-sm"
          >
            <Trash2 className="h-3.5 w-3.5" /> Move {selectedList.length} Selected to Recycle Bin
          </button>
        )}
      </div>

      <div className="space-y-3">
        {(dups.verified_groups || []).slice(0, 80).map((g: any) => {
          const isOpen = !!expanded[g.hash_sha256];
          return (
            <div key={g.hash_sha256} className="bento-card overflow-hidden">
              <button
                onClick={() => setExpanded({ ...expanded, [g.hash_sha256]: !isOpen })}
                className="w-full flex items-center justify-between gap-3 p-4 text-left hover:bg-slate-50/70 cursor-pointer"
              >
                <div className="flex items-center gap-3 min-w-0">
                  {isOpen ? <ChevronDown className="h-4 w-4 text-slate-400" /> : <ChevronRight className="h-4 w-4 text-slate-400" />}
                  <div className="min-w-0">
                    <div className="text-xs font-semibold text-slate-900 truncate">
                      {g.files?.[0]?.name || 'Duplicate Group'} <span className="font-normal text-slate-400">({g.copies} identical copies)</span>
                    </div>
                    <div className="text-[11px] text-slate-500 mt-0.5">
                      BLAKE3: <span className="font-mono">{g.hash_sha256}…</span> · Retain reason: {g.reason}
                    </div>
                  </div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <Badge tone="violet">{g.category}</Badge>
                  <Badge tone="coral">Save {(g.recoverable_mb ?? 0) >= 1024 ? fmtGB((g.recoverable_mb ?? 0) / 1024) : `${g.recoverable_mb ?? 0} MB`}</Badge>
                </div>
              </button>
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
                              className="h-4 w-4 rounded accent-rose-600 cursor-pointer"
                            />
                          )}
                          <div className="min-w-0 cursor-pointer" onClick={() => onInspectPath(f.path)}>
                            <div className="flex items-center gap-2">
                              <Badge tone={gone ? 'neutral' : f.is_recommended_keep ? 'blue' : 'amber'}>
                                {gone ? 'Already Deleted' : f.is_recommended_keep ? 'Recommended Keep' : 'Redundant Copy'}
                              </Badge>
                              <span className="font-mono text-[11px] text-slate-700 truncate hover:text-blue-600">{f.path}</span>
                            </div>
                            <div className="mt-1 text-[10px] text-slate-400">Modified: {fmtTime(f.mtime)}</div>
                          </div>
                        </div>
                        <div className="flex items-center gap-1 shrink-0">
                          <button
                            onClick={() => onInspectPath(f.path)}
                            title="Inspect Live"
                            className="rounded-lg p-1.5 text-slate-400 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                          >
                            <Eye className="h-3.5 w-3.5" />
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
    </div>
  );
}

/* ==================== 05. FORGOTTEN FILES ==================== */
export function ForgottenFilesPage({ bundle, favorites, onToggleFavorite, onInspectPath, onRequestRecycle }: CommonProps) {
  const fg = bundle.forgotten_files || {};
  const buckets = fg.age_buckets || {};
  const chartData = Object.entries(buckets).map(([k, v]: [string, any]) => ({
    bucket: k.replace(/_/g, ' '),
    gb: v.gb || 0,
    count: v.count || 0,
  }));

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={fg.generated_at} note="Based on reliable NTFS LastWriteTime — Click any row to live-inspect on disk" />

      <BentoCard title="File Age Distribution (Non-System Files)" subtitle="Storage volume (GB) by time since last modification">
        <div className="h-64">
          <ResponsiveContainer width="100%" height="100%">
            <BarChart data={chartData}>
              <XAxis dataKey="bucket" tick={{ fontSize: 11 }} />
              <YAxis tick={{ fontSize: 11 }} />
              <Tooltip formatter={(v: any) => [`${v} GB`, 'Storage']} />
              <Bar dataKey="gb" radius={[8, 8, 0, 0]}>
                {chartData.map((_, i) => (
                  <Cell key={i} fill={CHART_COLORS[i % CHART_COLORS.length]} />
                ))}
              </Bar>
            </BarChart>
          </ResponsiveContainer>
        </div>
      </BentoCard>

      <BentoCard title="Large Inactive Files (>180 Days)" subtitle="Protected engineering/creative assets are clearly flagged · Click row to inspect live">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pr-3">File</th>
                <th className="py-2 pr-3">Age</th>
                <th className="py-2 pr-3">Size</th>
                <th className="py-2 pr-3">Classification</th>
                <th className="py-2 text-right">Actions</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {(fg.large_forgotten_files || []).slice(0, 80).map((f: any) => (
                <tr key={f.path} onClick={() => onInspectPath(f.path)} className="hover:bg-blue-50/40 cursor-pointer transition-colors">
                  <td className="py-2.5 pr-3 max-w-md">
                    <div className="font-medium text-slate-900 truncate">{f.name}</div>
                    <div className="font-mono text-[10px] text-slate-400 truncate">{f.path}</div>
                  </td>
                  <td className="py-2.5 pr-3 text-slate-600">{f.age_days} days</td>
                  <td className="py-2.5 pr-3 font-mono font-semibold">{(f.mb ?? 0) >= 1024 ? fmtGB((f.mb ?? 0) / 1024) : `${f.mb ?? 0} MB`}</td>
                  <td className="py-2.5 pr-3">
                    <Badge tone={severityTone(f.classification)}>{f.classification}</Badge>
                  </td>
                  <td className="py-2.5 text-right" onClick={(e) => e.stopPropagation()}>
                    <div className="inline-flex items-center gap-1">
                      {!String(f.classification).includes('Protected') && (
                        <button
                          onClick={() => onRequestRecycle([f.path])}
                          title="Move to Recycle Bin"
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
