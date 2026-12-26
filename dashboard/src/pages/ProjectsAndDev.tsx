import React, { useMemo, useState } from 'react';
import { ChevronRight, RefreshCw } from 'lucide-react';
import { CommonProps, fmtGB } from '../types';
import { useI18n } from '../i18n';
import { Badge, PathActions } from '../components/UiPrimitives';
import { Phase4DevPanels } from '../components/Phase4DevPanels';

function readUrlParam(key: string): string | null {
  if (typeof window === 'undefined') return null;
  return new URLSearchParams(window.location.search).get(key);
}

function writeUrlParam(key: string, value: string | null) {
  if (typeof window === 'undefined') return;
  const url = new URL(window.location.href);
  if (value === null || value === '' || value === 'all') {
    url.searchParams.delete(key);
  } else {
    url.searchParams.set(key, value);
  }
  window.history.replaceState({}, '', `${url.pathname}${url.search}${url.hash}`);
}

function ShowMoreButton({
  shown,
  total,
  step = 15,
  onShowMore,
}: {
  shown: number;
  total: number;
  step?: number;
  onShowMore: () => void;
}) {
  const { t } = useI18n();
  if (shown >= total) return null;
  const remaining = total - shown;
  return (
    <div className="pt-2">
      <button
        type="button"
        onClick={onShowMore}
        className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
      >
        {t('common.showMore')} ({Math.min(step, remaining)} / {remaining})
      </button>
    </div>
  );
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
    <section className="rounded-xl border border-slate-200/80 bg-white px-5 py-4">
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

/* ==================== 06. PROJECT OBSERVATORY ==================== */
export function ProjectObservatoryPage({ bundle, favorites, onToggleFavorite }: CommonProps) {
  const { t } = useI18n();
  const pro = bundle.projects || {};
  const sum = pro.summary || {};
  const assets = pro.assets_by_type || [];
  const caches = pro.project_caches || [];
  const [expandedExt, setExpandedExt] = useState<string | null>(null);
  const [assetsLimit, setAssetsLimit] = useState(12);
  const [cachesLimit, setCachesLimit] = useState(12);

  const visibleAssets = assets.slice(0, assetsLimit);
  const visibleCaches = caches.slice(0, cachesLimit);

  return (
    <div className="space-y-4">
      <p className="text-xs text-slate-600 tabular-nums">
        {(sum.total_protected_files || 0).toLocaleString()} {t('projects.kpiProtectedFiles').toLowerCase()}
        {' — '}
        <span className="font-mono font-medium text-slate-900" dir="ltr">{fmtGB(sum.total_protected_gb)}</span>
        {`, ${sum.total_asset_types || 0} ${t('projects.kpiFormats').toLowerCase()}`}
        {(sum.project_cache_gb || 0) > 0 && (
          <>
            {', '}
            <span className="font-mono font-medium text-amber-800" dir="ltr">{fmtGB(sum.project_cache_gb)}</span>{' '}
            {t('projects.kpiCaches').toLowerCase()}
          </>
        )}
      </p>

      <SectionShell title={t('projects.assetsTitle')}>
        {assets.length === 0 ? (
          <p className="text-xs text-slate-500">{t('projects.assetsEmpty')}</p>
        ) : (
          <>
            <div className="divide-y divide-slate-100">
              {visibleAssets.map((a: any) => {
                const open = expandedExt === a.ext;
                const samples = Array.isArray(a.samples) ? a.samples : [];
                return (
                  <div key={a.ext} className="py-2.5">
                    <button
                      type="button"
                      aria-expanded={open}
                      onClick={() => setExpandedExt(open ? null : a.ext)}
                      className="flex w-full items-center justify-between gap-3 rounded-lg px-1 py-1 text-start hover:bg-slate-50/80 cursor-pointer"
                    >
                      <div className="flex min-w-0 items-center gap-2.5">
                        <span className="text-xs font-medium text-slate-900">{a.tool}</span>
                        <span className="font-mono text-[11px] text-slate-500" dir="ltr">{a.ext}</span>
                        <span className="hidden sm:inline text-xs text-slate-500">
                          {t('projects.filesAcrossFolders', { files: (a.count || 0).toLocaleString(), folders: a.folder_count ?? 0 })}
                        </span>
                      </div>
                      <div className="flex shrink-0 items-center gap-2">
                        <span className="font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                          {fmtGB(a.gb)}
                        </span>
                        <ChevronRight
                          className={`h-4 w-4 text-slate-400 transition-transform rtl:rotate-180 ${open ? 'rotate-90 rtl:-rotate-90' : ''}`}
                          aria-hidden="true"
                        />
                      </div>
                    </button>
                    {open && (
                      <div className="mt-2 space-y-1.5 ps-3 pe-1">
                        <p className="text-[11px] text-slate-500 sm:hidden">
                          {t('projects.filesAcrossFolders', { files: (a.count || 0).toLocaleString(), folders: a.folder_count ?? 0 })}
                        </p>
                        {samples.length === 0 ? (
                          <p className="text-[11px] text-slate-500">{t('common.noData')}</p>
                        ) : (
                          <div className="divide-y divide-slate-100">
                            {samples.slice(0, 5).map((s: any) => (
                              <div key={s.path} className="flex items-center justify-between gap-2 py-1.5 text-[11px]">
                                <span className="min-w-0 flex-1 truncate font-mono text-slate-700" dir="ltr">{s.path}</span>
                                <PathActions path={s.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                              </div>
                            ))}
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
            <ShowMoreButton shown={visibleAssets.length} total={assets.length} onShowMore={() => setAssetsLimit((n) => n + 15)} />
          </>
        )}
      </SectionShell>

      {caches.length > 0 && (
        <SectionShell title={t('projects.cachesTitle')}>
          <div className="divide-y divide-slate-100">
            {visibleCaches.map((c: any) => (
              <div key={c.path} className="flex items-center justify-between gap-3 py-2.5 text-xs">
                <div className="min-w-0 flex-1">
                  <div className="truncate font-mono text-[11px] text-slate-800" dir="ltr">{c.path}</div>
                  {c.kind && <div className="text-[11px] text-slate-500">{c.kind}</div>}
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <span className="font-mono text-xs text-slate-800 tabular-nums" dir="ltr">
                    {(c.size_mb ?? 0) >= 1024 ? fmtGB((c.size_mb ?? 0) / 1024) : `${c.size_mb ?? 0} MB`}
                  </span>
                  <PathActions path={c.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
          <ShowMoreButton shown={visibleCaches.length} total={caches.length} onShowMore={() => setCachesLimit((n) => n + 15)} />
        </SectionShell>
      )}
    </div>
  );
}

/* ==================== 07. GIT REPOSITORIES ==================== */
type GitFilter = 'all' | 'dirty' | 'stale' | 'inactive';
const GIT_FILTERS: readonly GitFilter[] = ['all', 'dirty', 'stale', 'inactive'];

export function GitRepositoriesPage({ bundle, favorites, onToggleFavorite, onTriggerRescan }: CommonProps) {
  const { t } = useI18n();
  const git = bundle.git_repos || {};
  const sum = git.summary || {};
  const allRepos = git.repositories || [];
  const [filter, setFilter] = useState<GitFilter>(() => {
    const raw = readUrlParam('filter');
    return GIT_FILTERS.includes(raw as GitFilter) ? (raw as GitFilter) : 'all';
  });
  const [expandedPath, setExpandedPath] = useState<string | null>(null);
  const [limit, setLimit] = useState(20);

  const changeFilter = (next: GitFilter) => {
    setFilter(next);
    setLimit(20);
    writeUrlParam('filter', next);
  };

  const repos = useMemo(
    () =>
      allRepos.filter((r: any) => {
        if (filter === 'dirty') return r.uncommitted_changes > 0 || r.untracked_files > 0 || r.unpushed_commits > 0;
        if (filter === 'stale') return r.stale_branches_count > 0 || r.gone_upstream_count > 0;
        if (filter === 'inactive') return String(r.activity_status).toLowerCase().includes('inactive');
        return true;
      }),
    [allRepos, filter]
  );

  const visibleRepos = repos.slice(0, limit);
  const duplicateClones = git.duplicate_clones || [];

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-xs text-slate-600 tabular-nums">
          {sum.total_repositories || allRepos.length} {t('git.kpiTotal').toLowerCase()}
          {', '}
          <span className="font-mono font-medium text-slate-900" dir="ltr">{fmtGB(sum.total_storage_gb)}</span>
          {(sum.dirty_repositories || 0) > 0 && (
            <span className="text-rose-700">{`, ${sum.dirty_repositories} dirty`}</span>
          )}
          {(sum.total_stale_branches || 0) > 0 && (
            <span className="text-amber-800">{`, ${sum.total_stale_branches} stale branches`}</span>
          )}
        </p>

        <div className="flex flex-wrap items-center gap-1 border-b border-slate-200" role="tablist" aria-label={t('git.reposTitle')}>
          {[
            { id: 'all' as GitFilter, label: t('git.filterAll', { count: allRepos.length }) },
            { id: 'dirty' as GitFilter, label: t('git.filterDirty', { count: sum.dirty_repositories || 0 }) },
            { id: 'stale' as GitFilter, label: t('git.filterStale', { count: sum.total_stale_branches || 0 }) },
            { id: 'inactive' as GitFilter, label: t('git.filterInactive', { count: sum.inactive_repos_count || 0 }) },
          ].map((f) => {
            const active = filter === f.id;
            return (
              <button
                type="button"
                role="tab"
                key={f.id}
                aria-selected={active}
                onClick={() => changeFilter(f.id)}
                className={`-mb-px border-b-2 px-3 py-1.5 text-xs font-medium cursor-pointer transition-colors ${
                  active
                    ? 'border-blue-700 text-blue-700'
                    : 'border-transparent text-slate-600 hover:text-slate-900'
                }`}
              >
                {f.label}
              </button>
            );
          })}
        </div>
      </div>

      {duplicateClones.length > 0 && (
        <SectionShell title={t('git.clonesTitle')}>
          <div className="divide-y divide-slate-100">
            {duplicateClones.map((dc: any) => (
              <div key={dc.remote} className="py-2.5 text-xs">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-mono font-medium text-slate-900 break-all" dir="ltr">{dc.remote}</span>
                  <Badge tone="amber">{t('git.clonesCount', { count: dc.count })}</Badge>
                </div>
                <div className="mt-1 space-y-0.5">
                  {(dc.paths || []).map((p: string) => (
                    <div key={p} className="font-mono text-[11px] text-slate-600 break-all" dir="ltr">{p}</div>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </SectionShell>
      )}

      <SectionShell title={t('git.reposTitle')}>
        {repos.length === 0 ? (
          <div role="status" className="py-6 text-center space-y-2.5">
            <p className="text-xs text-slate-600">
              {filter !== 'all' ? t('git.emptyFilter') : t('git.emptyAll')}
            </p>
            <div className="flex flex-wrap justify-center gap-2">
              {filter !== 'all' ? (
                <button
                  type="button"
                  onClick={() => changeFilter('all')}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('files.resetFilters')}
                </button>
              ) : onTriggerRescan ? (
                <button
                  type="button"
                  onClick={() => onTriggerRescan('git')}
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
              {visibleRepos.map((r: any) => {
                const isDirty = (r.uncommitted_changes || 0) > 0 || (r.untracked_files || 0) > 0;
                const isUnpushed = (r.unpushed_commits || 0) > 0;
                const isStale = (r.stale_branches_count || 0) > 0;
                const isInactive = String(r.activity_status || '').toLowerCase().includes('inactive');
                const open = expandedPath === r.path;
                return (
                  <div key={r.path} className="py-2.5">
                    <button
                      type="button"
                      aria-expanded={open}
                      onClick={() => setExpandedPath(open ? null : r.path)}
                      className="flex w-full items-center justify-between gap-3 rounded-lg px-1 py-1 text-start hover:bg-slate-50/80 cursor-pointer"
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-xs font-medium text-slate-900 truncate" dir="ltr">{r.name}</span>
                          <span className="font-mono text-[11px] text-slate-500" dir="ltr">{r.current_branch}</span>
                          {isDirty && (
                            <Badge tone="coral">{t('git.modUntracked', { mod: r.uncommitted_changes, untracked: r.untracked_files })}</Badge>
                          )}
                          {isUnpushed && <Badge tone="amber">↑{r.unpushed_commits}</Badge>}
                          {isStale && <Badge tone="amber">{t('git.staleCount', { count: r.stale_branches_count })}</Badge>}
                          {isInactive && <Badge tone="amber">{r.activity_status}</Badge>}
                        </div>
                      </div>
                      <div className="flex shrink-0 items-center gap-3">
                        <span className="hidden sm:inline font-mono text-xs text-slate-600 tabular-nums" dir="ltr">
                          {(r.total_mb ?? 0) >= 1024 ? fmtGB((r.total_mb ?? 0) / 1024) : `${r.total_mb ?? 0} MB`}
                        </span>
                        <ChevronRight
                          className={`h-4 w-4 text-slate-400 transition-transform rtl:rotate-180 ${open ? 'rotate-90 rtl:-rotate-90' : ''}`}
                          aria-hidden="true"
                        />
                      </div>
                    </button>
                    {open && (
                      <div className="mt-2 flex flex-wrap items-center justify-between gap-2 ps-2 pe-1 text-xs">
                        <div className="min-w-0 flex-1 space-y-0.5">
                          <div className="font-mono text-[11px] text-slate-600 break-all" dir="ltr">{r.path}</div>
                          <div className="text-[11px] text-slate-500">
                            {t('git.colBranchesStale')}: {r.local_branches_count ?? 0}
                            {isInactive ? '' : r.activity_status ? `, ${r.activity_status}` : ''}
                            <span className="sm:hidden" dir="ltr">
                              {`, ${(r.total_mb ?? 0) >= 1024 ? fmtGB((r.total_mb ?? 0) / 1024) : `${r.total_mb ?? 0} MB`}`}
                            </span>
                          </div>
                        </div>
                        <PathActions path={r.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
            <ShowMoreButton shown={visibleRepos.length} total={repos.length} step={20} onShowMore={() => setLimit((n) => n + 20)} />
          </>
        )}
      </SectionShell>
    </div>
  );
}

/* ==================== 08. WORKTREE MANAGER ==================== */
export function WorktreeManagerPage({ bundle, favorites, onToggleFavorite, onTriggerRescan }: CommonProps) {
  const { t } = useI18n();
  const wt = bundle.worktrees || {};
  const sum = wt.summary || {};
  const list = wt.worktrees || [];
  const secondary = list.filter((w: any) => !w.is_primary);
  const [expandedPath, setExpandedPath] = useState<string | null>(null);
  const [limit, setLimit] = useState(15);
  const visible = secondary.slice(0, limit);

  return (
    <div className="space-y-4">
      {secondary.length > 0 && (
        <p className="text-xs text-slate-600 tabular-nums">
          {sum.secondary_worktrees ?? secondary.length} {t('worktrees.kpiSecondary').toLowerCase()}
          {(sum.dirty_secondary_worktrees || 0) > 0 && (
            <span className="text-rose-700">{`, ${sum.dirty_secondary_worktrees} dirty`}</span>
          )}
          {(sum.inactive_or_completed_worktrees || 0) > 0 && (
            <span className="text-amber-800">{`, ${sum.inactive_or_completed_worktrees} inactive`}</span>
          )}
        </p>
      )}

      <SectionShell title={t('worktrees.listTitle')}>
        {secondary.length === 0 ? (
          <div role="status" className="py-6 text-center space-y-2.5">
            <p className="text-xs text-slate-600">{t('worktrees.empty', { count: list.length })}</p>
            {onTriggerRescan && (
              <button
                type="button"
                onClick={() => onTriggerRescan('git')}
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
              {visible.map((w: any) => {
                const statusLower = String(w.status || '').toLowerCase();
                const isException =
                  statusLower.includes('dirty') ||
                  statusLower.includes('inactive') ||
                  statusLower.includes('stale') ||
                  statusLower.includes('completed');
                const open = expandedPath === w.path;
                return (
                  <div key={w.path} className="py-2.5">
                    <button
                      type="button"
                      aria-expanded={open}
                      title={w.recommendation || undefined}
                      onClick={() => setExpandedPath(open ? null : w.path)}
                      className="flex w-full items-center justify-between gap-3 rounded-lg px-1 py-1 text-start hover:bg-slate-50/80 cursor-pointer"
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-xs font-medium text-slate-900" dir="ltr">{w.repo_name}</span>
                          <span className="font-mono text-[11px] text-slate-500" dir="ltr">
                            {w.branch || t('worktrees.detached')}
                          </span>
                          {isException && (
                            <Badge tone={statusLower.includes('dirty') ? 'coral' : 'amber'}>{w.status}</Badge>
                          )}
                        </div>
                      </div>
                      <div className="flex shrink-0 items-center gap-3">
                        <span className="font-mono text-xs text-slate-700 tabular-nums" dir="ltr">
                          {w.size_mb ?? 0} MB
                        </span>
                        <ChevronRight
                          className={`h-4 w-4 text-slate-400 transition-transform rtl:rotate-180 ${open ? 'rotate-90 rtl:-rotate-90' : ''}`}
                          aria-hidden="true"
                        />
                      </div>
                    </button>
                    {open && (
                      <div className="mt-2 flex flex-wrap items-start justify-between gap-2 ps-2 pe-1 text-xs">
                        <div className="min-w-0 flex-1 space-y-1">
                          <div className="font-mono text-[11px] text-slate-600 break-all" dir="ltr">{w.path}</div>
                          {w.recommendation && (
                            <p className="text-[11px] text-slate-600">{w.recommendation}</p>
                          )}
                        </div>
                        <PathActions path={w.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
            <ShowMoreButton shown={visible.length} total={secondary.length} onShowMore={() => setLimit((n) => n + 15)} />
          </>
        )}
      </SectionShell>
    </div>
  );
}

/* ==================== 09. SCRATCH & AI WORKSPACES ==================== */
export function AiWorkspacesPage({ bundle, favorites, onToggleFavorite, onTriggerRescan }: CommonProps) {
  const { t } = useI18n();
  const ai = bundle.ai_workspaces || {};
  const dev = bundle.dev_dependencies || {};
  const ws = ai.workspaces || [];
  const scratch = ai.scratch_projects || [];
  const caches = dev.package_and_model_caches || [];
  const dockerSummary = dev.docker?.running ? dev.docker.summary || [] : [];
  const wslDistros = dev.wsl?.distros || [];
  const hasAny = ws.length > 0 || caches.length > 0 || scratch.length > 0 || dockerSummary.length > 0 || wslDistros.length > 0;

  const [wsLimit, setWsLimit] = useState(12);
  const [cacheLimit, setCacheLimit] = useState(12);
  const [scratchLimit, setScratchLimit] = useState(15);

  return (
    <div className="space-y-4">
      {!hasAny && (
        <div role="status" className="rounded-xl border border-slate-200/80 bg-white px-5 py-6 text-center space-y-2.5">
          <p className="text-xs text-slate-600">{t('ai.workspacesEmpty')}</p>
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
      )}

      {ws.length > 0 && (
        <SectionShell
          title={t('ai.workspacesTitle')}
          summary={<span className="font-mono" dir="ltr">{fmtGB(ai.total_ai_workspace_gb)}</span>}
        >
          <div className="divide-y divide-slate-100">
            {ws.slice(0, wsLimit).map((w: any) => (
              <div key={w.path} className="flex items-center justify-between gap-3 py-2.5 text-xs">
                <div className="min-w-0 flex-1">
                  <div className="font-medium text-slate-900">{w.name}</div>
                  <div className="truncate font-mono text-[11px] text-slate-500" dir="ltr">{w.path}</div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <span className="font-mono text-xs text-slate-800 tabular-nums" dir="ltr">{fmtGB(w.size_gb)}</span>
                  <PathActions path={w.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
          <ShowMoreButton shown={wsLimit} total={ws.length} onShowMore={() => setWsLimit((n) => n + 15)} />
        </SectionShell>
      )}

      {caches.length > 0 && (
        <SectionShell
          title={t('ai.cachesTitle')}
          summary={<span className="font-mono" dir="ltr">{fmtGB(dev.total_reproducible_caches_gb)}</span>}
        >
          <div className="divide-y divide-slate-100">
            {caches.slice(0, cacheLimit).map((c: any) => (
              <div key={c.path} className="flex items-center justify-between gap-3 py-2.5 text-xs">
                <div className="min-w-0 flex-1">
                  <div className="font-medium text-slate-900">{c.name}</div>
                  {c.reproducibility && <div className="text-[11px] text-slate-500">{c.reproducibility}</div>}
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <span className="font-mono text-xs text-slate-800 tabular-nums" dir="ltr">{fmtGB(c.size_gb)}</span>
                  <PathActions path={c.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
          <ShowMoreButton shown={cacheLimit} total={caches.length} onShowMore={() => setCacheLimit((n) => n + 15)} />
        </SectionShell>
      )}

      {scratch.length > 0 && (
        <SectionShell title={t('ai.scratchTitle')}>
          <div className="divide-y divide-slate-100">
            {scratch.slice(0, scratchLimit).map((p: any) => {
              const statusLower = String(p.status || '').toLowerCase();
              const isStale = statusLower.includes('inactive') || statusLower.includes('stale') || statusLower.includes('dirty');
              return (
                <div key={p.path} className="flex items-center justify-between gap-3 py-2.5 text-xs">
                  <div className="min-w-0 flex-1 flex flex-wrap items-center gap-2">
                    <span className="font-medium text-slate-900" dir="ltr">{p.name}</span>
                    <span className="text-[11px] text-slate-500">{t('common.daysAgo', { days: p.age_days })}</span>
                    {isStale && <Badge tone="amber">{p.status}</Badge>}
                  </div>
                  <div className="flex shrink-0 items-center gap-2">
                    <span className="font-mono text-xs text-slate-800 tabular-nums" dir="ltr">
                      {(p.size_mb ?? 0) >= 1024 ? fmtGB((p.size_mb ?? 0) / 1024) : `${p.size_mb ?? 0} MB`}
                    </span>
                    <PathActions path={p.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                  </div>
                </div>
              );
            })}
          </div>
          <ShowMoreButton shown={scratchLimit} total={scratch.length} onShowMore={() => setScratchLimit((n) => n + 15)} />
        </SectionShell>
      )}

      {(dockerSummary.length > 0 || wslDistros.length > 0) && (
        <SectionShell title={t('ai.dockerWslTitle')}>
          <div className="divide-y divide-slate-100 text-xs">
            {dockerSummary.map((d: any, i: number) => (
              <div key={`docker-${i}`} className="flex items-center justify-between gap-3 py-2">
                <span className="text-slate-700">{t('ai.docker')} {d.Type}</span>
                <span className="font-mono text-slate-900 tabular-nums" dir="ltr">
                  {d.Size} ({t('ai.dockerReclaimable', { size: d.Reclaimable })})
                </span>
              </div>
            ))}
            {wslDistros.map((w: any) => (
              <div key={w.name} className="flex items-center justify-between gap-3 py-2">
                <span className="font-medium text-slate-900" dir="ltr">{w.name}</span>
                <span className="text-xs text-slate-600">
                  <span className="font-mono" dir="ltr">WSL{w.version}</span> {w.state}
                </span>
              </div>
            ))}
          </div>
        </SectionShell>
      )}

      <Phase4DevPanels />
    </div>
  );
}
