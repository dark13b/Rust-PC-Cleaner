import React, { useState } from 'react';
import { ShieldCheck } from 'lucide-react';
import { AtlasBundle, PageId, fmtGB, fmtTime } from '../types';
import { useI18n } from '../i18n';
import { Badge, BentoCard, FreshnessBar, PathActions, severityTone } from '../components/UiPrimitives';

interface CommonProps {
  bundle: AtlasBundle;
  favorites: string[];
  onToggleFavorite: (p: string) => void;
  onNavigate: (p: PageId) => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
}

/* ==================== 06. PROJECT OBSERVATORY ==================== */
export function ProjectObservatoryPage({ bundle, favorites, onToggleFavorite }: CommonProps) {
  const { t } = useI18n();
  const pro = bundle.projects || {};
  const sum = pro.summary || {};
  const assets = pro.assets_by_type || [];
  const caches = pro.project_caches || [];

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={pro.generated_at} note={t('projects.freshnessNote')} />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('projects.kpiProtectedFiles')}</div>
          <div className="mt-1 text-2xl font-bold text-violet-700">{(sum.total_protected_files || 0).toLocaleString()}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('projects.kpiProtectedVol')}</div>
          <div className="mt-1 text-2xl font-bold text-blue-600" dir="ltr">{fmtGB(sum.total_protected_gb)}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('projects.kpiFormats')}</div>
          <div className="mt-1 text-2xl font-bold text-slate-900">{sum.total_asset_types || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('projects.kpiCaches')}</div>
          <div className="mt-1 text-2xl font-bold text-amber-600" dir="ltr">{fmtGB(sum.project_cache_gb)}</div>
        </BentoCard>
      </div>

      <BentoCard title={t('projects.assetsTitle')} subtitle={t('projects.assetsSub')}>
        {assets.length === 0 ? (
          <p className="text-xs text-slate-500">{t('projects.assetsEmpty')}</p>
        ) : (
          <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
            {assets.map((a: any) => (
              <div key={a.ext} className="rounded-xl border border-violet-100 bg-violet-50/30 p-4">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <ShieldCheck className="h-4 w-4 text-violet-600 shrink-0" />
                    <span className="text-xs font-bold text-slate-900">{a.tool}</span>
                    <span className="font-mono text-[11px] text-violet-700" dir="ltr">{a.ext}</span>
                  </div>
                  <Badge tone="violet">{t('projects.protectedBadge', { size: fmtGB(a.gb) })}</Badge>
                </div>
                <div className="mt-2 flex items-center justify-between text-[11px] text-slate-500 gap-2">
                  <span>{t('projects.filesAcrossFolders', { files: (a.count || 0).toLocaleString(), folders: a.folder_count ?? 0 })}</span>
                  <span>{t('projects.latest', { time: fmtTime(a.latest_mtime) })}</span>
                </div>
                {a.samples?.slice(0, 2).map((s: any) => (
                  <div key={s.path} className="mt-2 flex items-center justify-between rounded-lg bg-white px-2.5 py-1.5 border border-slate-100 text-[11px]">
                    <span className="font-mono text-slate-700 truncate pe-2" dir="ltr">{s.path}</span>
                    <PathActions path={s.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                  </div>
                ))}
              </div>
            ))}
          </div>
        )}
      </BentoCard>

      {caches.length > 0 && (
        <BentoCard title={t('projects.cachesTitle')} subtitle={t('projects.cachesSub')}>
          <div className="space-y-2 max-h-72 overflow-y-auto">
            {caches.map((c: any) => (
              <div key={c.path} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs">
                <div className="min-w-0 pe-2">
                  <div className="font-mono text-[11px] text-slate-800 truncate" dir="ltr">{c.path}</div>
                  <div className="text-[10px] text-slate-400">{c.kind}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <Badge tone="amber">
                    <span dir="ltr">{(c.size_mb ?? 0) >= 1024 ? fmtGB((c.size_mb ?? 0) / 1024) : `${c.size_mb ?? 0} MB`}</span>
                  </Badge>
                  <PathActions path={c.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      )}
    </div>
  );
}

/* ==================== 07. GIT REPOSITORIES ==================== */
export function GitRepositoriesPage({ bundle, favorites, onToggleFavorite }: CommonProps) {
  const { t } = useI18n();
  const git = bundle.git_repos || {};
  const sum = git.summary || {};
  const [filter, setFilter] = useState<'all' | 'dirty' | 'stale' | 'inactive'>('all');

  const repos = (git.repositories || []).filter((r: any) => {
    if (filter === 'dirty') return r.uncommitted_changes > 0 || r.untracked_files > 0 || r.unpushed_commits > 0;
    if (filter === 'stale') return r.stale_branches_count > 0 || r.gone_upstream_count > 0;
    if (filter === 'inactive') return String(r.activity_status).includes('Inactive');
    return true;
  });

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={git.generated_at} note={t('git.freshnessNote')} />

      <div className="grid grid-cols-2 md:grid-cols-5 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('git.kpiTotal')}</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.total_repositories || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('git.kpiDirty')}</div>
          <div className="mt-1 text-2xl font-bold text-rose-600" dir="ltr">{sum.dirty_repositories || 0} / {sum.unpushed_repositories || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('git.kpiStale')}</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{sum.total_stale_branches || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('git.kpiClones')}</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.duplicate_clones_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('git.kpiStorage')}</div>
          <div className="mt-1 text-2xl font-bold text-slate-900" dir="ltr">{fmtGB(sum.total_storage_gb)}</div>
        </BentoCard>
      </div>

      <div className="flex flex-wrap gap-2">
        {[
          { id: 'all', label: t('git.filterAll', { count: (git.repositories || []).length }) },
          { id: 'dirty', label: t('git.filterDirty', { count: sum.dirty_repositories || 0 }) },
          { id: 'stale', label: t('git.filterStale', { count: sum.total_stale_branches || 0 }) },
          { id: 'inactive', label: t('git.filterInactive', { count: sum.inactive_repos_count || 0 }) },
        ].map((f: any) => (
          <button
            key={f.id}
            onClick={() => setFilter(f.id)}
            className={`rounded-xl px-3.5 py-1.5 text-xs font-medium cursor-pointer ${
              filter === f.id ? 'bg-blue-600 text-white' : 'bg-white border border-slate-200 text-slate-700'
            }`}
          >
            {f.label}
          </button>
        ))}
      </div>

      {(git.duplicate_clones || []).length > 0 && (
        <BentoCard title={t('git.clonesTitle')} subtitle={t('git.clonesSub')}>
          <div className="space-y-2">
            {git.duplicate_clones.map((dc: any) => (
              <div key={dc.remote} className="rounded-xl border border-amber-100 bg-amber-50/40 p-3 text-xs">
                <div className="font-mono font-semibold text-slate-800" dir="ltr">
                  {dc.remote} <span className="font-sans">{t('git.clonesCount', { count: dc.count })}</span>
                </div>
                <div className="mt-1 space-y-1">
                  {dc.paths.map((p: string) => (
                    <div key={p} className="font-mono text-[11px] text-slate-600" dir="ltr">• {p}</div>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      <BentoCard title={t('git.reposTitle')} subtitle={t('git.reposSub')}>
        <div className="overflow-x-auto">
          <table className="w-full text-start text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pe-3">{t('git.colRepo')}</th>
                <th className="py-2 pe-3">{t('git.colBranch')}</th>
                <th className="py-2 pe-3">{t('git.colChanges')}</th>
                <th className="py-2 pe-3">{t('git.colBranchesStale')}</th>
                <th className="py-2 pe-3">{t('common.size')}</th>
                <th className="py-2 pe-3">{t('common.status')}</th>
                <th className="py-2 text-end">{t('common.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {repos.map((r: any) => (
                <tr key={r.path} className="hover:bg-slate-50/70">
                  <td className="py-2.5 pe-3 max-w-xs">
                    <div className="font-semibold text-slate-900 truncate" dir="ltr">{r.name}</div>
                    <div className="font-mono text-[10px] text-slate-400 truncate" dir="ltr">{r.path}</div>
                  </td>
                  <td className="py-2.5 pe-3 font-mono text-[11px] text-violet-700" dir="ltr">{r.current_branch}</td>
                  <td className="py-2.5 pe-3">
                    {r.uncommitted_changes > 0 || r.untracked_files > 0 ? (
                      <Badge tone="coral">{t('git.modUntracked', { mod: r.uncommitted_changes, untracked: r.untracked_files })}</Badge>
                    ) : (
                      <Badge tone="blue">{t('common.clean')}</Badge>
                    )}
                    {r.unpushed_commits > 0 && <span className="ms-1"><Badge tone="amber">↑{r.unpushed_commits}</Badge></span>}
                  </td>
                  <td className="py-2.5 pe-3 text-slate-600">
                    {r.local_branches_count}{' '}
                    {r.stale_branches_count > 0 && (
                      <span className="text-amber-600">{t('git.staleCount', { count: r.stale_branches_count })}</span>
                    )}
                  </td>
                  <td className="py-2.5 pe-3 font-mono" dir="ltr">
                    {(r.total_mb ?? 0) >= 1024 ? fmtGB((r.total_mb ?? 0) / 1024) : `${r.total_mb ?? 0} MB`}
                  </td>
                  <td className="py-2.5 pe-3"><Badge tone={severityTone(r.activity_status)}>{r.activity_status}</Badge></td>
                  <td className="py-2.5 text-end">
                    <PathActions path={r.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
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

/* ==================== 08. WORKTREE MANAGER ==================== */
export function WorktreeManagerPage({ bundle, favorites, onToggleFavorite }: CommonProps) {
  const { t } = useI18n();
  const wt = bundle.worktrees || {};
  const sum = wt.summary || {};
  const list = wt.worktrees || [];
  const secondary = list.filter((w: any) => !w.is_primary);

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={wt.generated_at} note={t('worktrees.freshnessNote')} />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('worktrees.kpiTotal')}</div>
          <div className="mt-1 text-2xl font-bold text-slate-900">{sum.total_worktrees || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('worktrees.kpiSecondary')}</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.secondary_worktrees || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('worktrees.kpiInactive')}</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{sum.inactive_or_completed_worktrees || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('worktrees.kpiDirty')}</div>
          <div className="mt-1 text-2xl font-bold text-rose-600">{sum.dirty_secondary_worktrees || 0}</div>
        </BentoCard>
      </div>

      <BentoCard
        title={t('worktrees.listTitle')}
        subtitle={secondary.length ? t('worktrees.listSub') : t('worktrees.listSubEmpty')}
      >
        {secondary.length === 0 ? (
          <p className="text-xs text-slate-500">{t('worktrees.empty', { count: list.length })}</p>
        ) : (
          <div className="space-y-3">
            {secondary.map((w: any) => (
              <div key={w.path} className="rounded-xl border border-slate-100 bg-slate-50/60 p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="text-xs font-bold text-slate-900">
                      <span dir="ltr">{w.repo_name}</span> ·{' '}
                      <span className="font-mono text-violet-700" dir="ltr">{w.branch || t('worktrees.detached')}</span>
                    </div>
                    <div className="font-mono text-[11px] text-slate-500" dir="ltr">{w.path}</div>
                  </div>
                  <div className="flex items-center gap-2">
                    <Badge tone={severityTone(w.status)}>{w.status}</Badge>
                    <Badge tone="neutral"><span dir="ltr">{w.size_mb ?? 0} MB</span></Badge>
                    <PathActions path={w.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                  </div>
                </div>
                <p className="mt-2 text-xs text-slate-600"><strong>{t('common.guidance')}</strong> {w.recommendation}</p>
              </div>
            ))}
          </div>
        )}
      </BentoCard>
    </div>
  );
}

/* ==================== 09. SCRATCH & AI WORKSPACES ==================== */
export function AiWorkspacesPage({ bundle, favorites, onToggleFavorite }: CommonProps) {
  const { t } = useI18n();
  const ai = bundle.ai_workspaces || {};
  const dev = bundle.dev_dependencies || {};
  const ws = ai.workspaces || [];
  const scratch = ai.scratch_projects || [];
  const caches = dev.package_and_model_caches || [];

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={ai.generated_at} note={t('ai.freshnessNote')} />

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard title={t('ai.workspacesTitle')} subtitle={t('ai.workspacesSub', { size: fmtGB(ai.total_ai_workspace_gb) })}>
          <div className="space-y-2.5">
            {ws.map((w: any) => (
              <div key={w.path} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3.5 py-2.5 text-xs">
                <div className="min-w-0 pe-2">
                  <div className="font-semibold text-slate-900">{w.name}</div>
                  <div className="font-mono text-[10px] text-slate-400 truncate" dir="ltr">{w.path}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <Badge tone="violet"><span dir="ltr">{fmtGB(w.size_gb)}</span></Badge>
                  <PathActions path={w.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
        </BentoCard>

        <BentoCard title={t('ai.cachesTitle')} subtitle={t('ai.cachesSub', { size: fmtGB(dev.total_reproducible_caches_gb) })}>
          <div className="space-y-2.5 max-h-80 overflow-y-auto pe-1">
            {caches.map((c: any) => (
              <div key={c.path} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3.5 py-2.5 text-xs">
                <div className="min-w-0 pe-2">
                  <div className="font-semibold text-slate-900">{c.name}</div>
                  <div className="text-[10px] text-slate-500">{c.reproducibility}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <Badge tone="blue"><span dir="ltr">{fmtGB(c.size_gb)}</span></Badge>
                  <PathActions path={c.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      </div>

      {/* Scratch Projects + Docker & WSL */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        <BentoCard className="lg:col-span-8" title={t('ai.scratchTitle')} subtitle={t('ai.scratchSub')}>
          <div className="overflow-x-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-500">
                  <th className="py-2 pe-3">{t('ai.colProject')}</th>
                  <th className="py-2 pe-3">{t('common.size')}</th>
                  <th className="py-2 pe-3">{t('common.age')}</th>
                  <th className="py-2 pe-3">{t('common.status')}</th>
                  <th className="py-2 text-end">{t('common.actions')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {scratch.map((p: any) => (
                  <tr key={p.path}>
                    <td className="py-2 pe-3 font-medium text-slate-900" dir="ltr">{p.name}</td>
                    <td className="py-2 pe-3 font-mono" dir="ltr">
                      {(p.size_mb ?? 0) >= 1024 ? fmtGB((p.size_mb ?? 0) / 1024) : `${p.size_mb ?? 0} MB`}
                    </td>
                    <td className="py-2 pe-3 text-slate-500">{t('common.daysAgo', { days: p.age_days })}</td>
                    <td className="py-2 pe-3"><Badge tone={severityTone(p.status)}>{p.status}</Badge></td>
                    <td className="py-2 text-end"><PathActions path={p.path} favorites={favorites} onToggleFavorite={onToggleFavorite} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </BentoCard>

        <BentoCard className="lg:col-span-4" title={t('ai.dockerWslTitle')} subtitle={t('ai.dockerWslSub')}>
          <div className="space-y-3 text-xs">
            <div className="rounded-xl border border-slate-100 bg-slate-50/60 p-3">
              <div className="font-semibold text-slate-800 mb-1">{t('ai.docker')}</div>
              {dev.docker?.running ? (
                dev.docker.summary.map((d: any, i: number) => (
                  <div key={i} className="flex justify-between text-[11px] py-0.5">
                    <span className="text-slate-600">{d.Type}</span>
                    <span className="font-mono text-slate-900">
                      <span dir="ltr">{d.Size}</span> ({t('ai.dockerReclaimable', { size: d.Reclaimable })})
                    </span>
                  </div>
                ))
              ) : (
                <p className="text-[11px] text-slate-500">{dev.docker?.note || t('ai.dockerNotRunning')}</p>
              )}
            </div>
            <div className="rounded-xl border border-slate-100 bg-slate-50/60 p-3">
              <div className="font-semibold text-slate-800 mb-1">{t('ai.wslDistros')}</div>
              {(dev.wsl?.distros || []).length === 0 ? (
                <p className="text-[11px] text-slate-500">{t('ai.wslEmpty')}</p>
              ) : (
                dev.wsl.distros.map((w: any) => (
                  <div key={w.name} className="flex justify-between text-[11px] py-0.5">
                    <span className="font-medium text-slate-800" dir="ltr">{w.name}</span>
                    <Badge tone="blue"><span dir="ltr">WSL{w.version}</span> · {w.state}</Badge>
                  </div>
                ))
              )}
            </div>
          </div>
        </BentoCard>
      </div>
    </div>
  );
}
