import React, { useState } from 'react';
import { BarChart, Bar, XAxis, YAxis, Tooltip, ResponsiveContainer, Cell } from 'recharts';
import { ShieldCheck, GitBranch, FolderGit2, Cpu, Layers } from 'lucide-react';
import { AtlasBundle, PageId, fmtGB, fmtTime } from '../types';
import { Badge, BentoCard, CHART_COLORS, FreshnessBar, PathActions, severityTone } from '../components/UiPrimitives';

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
  const pro = bundle.projects || {};
  const sum = pro.summary || {};
  const assets = pro.assets_by_type || [];
  const caches = pro.project_caches || [];

  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={pro.generated_at}
        note="Professional CAD, BIM, Structural, 3D, Unreal, Adobe & Creative source files are strictly PROTECTED"
      />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Protected Source Files</div>
          <div className="mt-1 text-2xl font-bold text-violet-700">{(sum.total_protected_files || 0).toLocaleString()}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Protected Asset Volume</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{fmtGB(sum.total_protected_gb)}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Recognized Formats</div>
          <div className="mt-1 text-2xl font-bold text-slate-900">{sum.total_asset_types || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Reproducible Project Caches</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{fmtGB(sum.project_cache_gb)}</div>
        </BentoCard>
      </div>

      <BentoCard title="Protected Engineering, BIM, 3D & Creative Source Assets" subtitle="Never classified as safe to delete regardless of age">
        {assets.length === 0 ? (
          <p className="text-xs text-slate-500">No recognized CAD/BIM/3D/Creative source files detected on accessible drives.</p>
        ) : (
          <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
            {assets.map((a: any) => (
              <div key={a.ext} className="rounded-xl border border-violet-100 bg-violet-50/30 p-4">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <ShieldCheck className="h-4 w-4 text-violet-600" />
                    <span className="text-xs font-bold text-slate-900">{a.tool}</span>
                    <span className="font-mono text-[11px] text-violet-700">{a.ext}</span>
                  </div>
                  <Badge tone="violet">Protected · {fmtGB(a.gb)}</Badge>
                </div>
                <div className="mt-2 flex items-center justify-between text-[11px] text-slate-500">
                  <span>{(a.count || 0).toLocaleString()} files across {a.folder_count ?? 0} folder(s)</span>
                  <span>Latest: {fmtTime(a.latest_mtime)}</span>
                </div>
                {a.samples?.slice(0, 2).map((s: any) => (
                  <div key={s.path} className="mt-2 flex items-center justify-between rounded-lg bg-white px-2.5 py-1.5 border border-slate-100 text-[11px]">
                    <span className="font-mono text-slate-700 truncate pr-2">{s.path}</span>
                    <PathActions path={s.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                  </div>
                ))}
              </div>
            ))}
          </div>
        )}
      </BentoCard>

      {caches.length > 0 && (
        <BentoCard title="Generated Project Caches & Autosaves (Separate from Source Assets)" subtitle="Intermediate, DerivedDataCache, Media Cache, Saved folders">
          <div className="space-y-2 max-h-72 overflow-y-auto">
            {caches.map((c: any) => (
              <div key={c.path} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs">
                <div className="min-w-0 pr-2">
                  <div className="font-mono text-[11px] text-slate-800 truncate">{c.path}</div>
                  <div className="text-[10px] text-slate-400">{c.kind}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <Badge tone="amber">{(c.size_mb ?? 0) >= 1024 ? fmtGB((c.size_mb ?? 0) / 1024) : `${c.size_mb ?? 0} MB`}</Badge>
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
      <FreshnessBar timestamp={git.generated_at} note="Read-only Git audit — credentials redacted, zero mutations performed" />

      <div className="grid grid-cols-2 md:grid-cols-5 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Total Repositories</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.total_repositories || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Dirty / Unpushed</div>
          <div className="mt-1 text-2xl font-bold text-rose-600">{sum.dirty_repositories || 0} / {sum.unpushed_repositories || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Stale Branches</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{sum.total_stale_branches || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Duplicate Clones</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.duplicate_clones_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Total Repo Storage</div>
          <div className="mt-1 text-2xl font-bold text-slate-900">{fmtGB(sum.total_storage_gb)}</div>
        </BentoCard>
      </div>

      <div className="flex flex-wrap gap-2">
        {[
          { id: 'all', label: `All (${(git.repositories || []).length})` },
          { id: 'dirty', label: `Dirty / Unpushed (${sum.dirty_repositories || 0})` },
          { id: 'stale', label: `Stale Branches (${sum.total_stale_branches || 0})` },
          { id: 'inactive', label: `Inactive (${sum.inactive_repos_count || 0})` },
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
        <BentoCard title="Duplicate Repository Clones Detected" subtitle="Multiple local checkouts pointing to the same remote">
          <div className="space-y-2">
            {git.duplicate_clones.map((dc: any) => (
              <div key={dc.remote} className="rounded-xl border border-amber-100 bg-amber-50/40 p-3 text-xs">
                <div className="font-mono font-semibold text-slate-800">{dc.remote} ({dc.count} clones)</div>
                <div className="mt-1 space-y-1">
                  {dc.paths.map((p: string) => (
                    <div key={p} className="font-mono text-[11px] text-slate-600">• {p}</div>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      <BentoCard title="Discovered Git Repositories" subtitle="Branch status, working tree cleanliness, stashes & storage">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pr-3">Repository</th>
                <th className="py-2 pr-3">Branch</th>
                <th className="py-2 pr-3">Changes / Unpushed</th>
                <th className="py-2 pr-3">Branches (Stale)</th>
                <th className="py-2 pr-3">Size</th>
                <th className="py-2 pr-3">Status</th>
                <th className="py-2 text-right">Actions</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {repos.map((r: any) => (
                <tr key={r.path} className="hover:bg-slate-50/70">
                  <td className="py-2.5 pr-3 max-w-xs">
                    <div className="font-semibold text-slate-900 truncate">{r.name}</div>
                    <div className="font-mono text-[10px] text-slate-400 truncate">{r.path}</div>
                  </td>
                  <td className="py-2.5 pr-3 font-mono text-[11px] text-violet-700">{r.current_branch}</td>
                  <td className="py-2.5 pr-3">
                    {r.uncommitted_changes > 0 || r.untracked_files > 0 ? (
                      <Badge tone="coral">{r.uncommitted_changes} mod · {r.untracked_files} untracked</Badge>
                    ) : (
                      <Badge tone="blue">Clean</Badge>
                    )}
                    {r.unpushed_commits > 0 && <span className="ml-1"><Badge tone="amber">↑{r.unpushed_commits}</Badge></span>}
                  </td>
                  <td className="py-2.5 pr-3 text-slate-600">
                    {r.local_branches_count} {r.stale_branches_count > 0 && <span className="text-amber-600">({r.stale_branches_count} stale)</span>}
                  </td>
                  <td className="py-2.5 pr-3 font-mono">{(r.total_mb ?? 0) >= 1024 ? fmtGB((r.total_mb ?? 0) / 1024) : `${r.total_mb ?? 0} MB`}</td>
                  <td className="py-2.5 pr-3"><Badge tone={severityTone(r.activity_status)}>{r.activity_status}</Badge></td>
                  <td className="py-2.5 text-right">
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
  const wt = bundle.worktrees || {};
  const sum = wt.summary || {};
  const list = wt.worktrees || [];
  const secondary = list.filter((w: any) => !w.is_primary);

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={wt.generated_at} note="Dedicated Git worktree safety audit — never removes dirty or unpushed worktrees" />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Total Worktrees</div>
          <div className="mt-1 text-2xl font-bold text-slate-900">{sum.total_worktrees || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Secondary Worktrees</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.secondary_worktrees || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Inactive / Merged</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{sum.inactive_or_completed_worktrees || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Dirty Secondary Worktrees</div>
          <div className="mt-1 text-2xl font-bold text-rose-600">{sum.dirty_secondary_worktrees || 0}</div>
        </BentoCard>
      </div>

      <BentoCard
        title="Secondary Git Worktrees"
        subtitle={secondary.length ? 'Verified merge status, dirty checks, and safe retention/removal guidance' : 'No secondary Git worktrees found on this machine'}
      >
        {secondary.length === 0 ? (
          <p className="text-xs text-slate-500">All {list.length} discovered repositories currently use only their primary working tree.</p>
        ) : (
          <div className="space-y-3">
            {secondary.map((w: any) => (
              <div key={w.path} className="rounded-xl border border-slate-100 bg-slate-50/60 p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="text-xs font-bold text-slate-900">{w.repo_name} · <span className="font-mono text-violet-700">{w.branch || 'detached'}</span></div>
                    <div className="font-mono text-[11px] text-slate-500">{w.path}</div>
                  </div>
                  <div className="flex items-center gap-2">
                    <Badge tone={severityTone(w.status)}>{w.status}</Badge>
                    <Badge tone="neutral">{w.size_mb ?? 0} MB</Badge>
                    <PathActions path={w.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                  </div>
                </div>
                <p className="mt-2 text-xs text-slate-600"><strong>Guidance:</strong> {w.recommendation}</p>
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
  const ai = bundle.ai_workspaces || {};
  const dev = bundle.dev_dependencies || {};
  const ws = ai.workspaces || [];
  const scratch = ai.scratch_projects || [];
  const caches = dev.package_and_model_caches || [];

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={ai.generated_at} note="Claude, Gemini, Antigravity, Codex, Cursor, VS Code & Dev Caches" />

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard title="AI Agent & IDE Workspaces" subtitle={`Combined size: ${fmtGB(ai.total_ai_workspace_gb)}`}>
          <div className="space-y-2.5">
            {ws.map((w: any) => (
              <div key={w.path} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3.5 py-2.5 text-xs">
                <div className="min-w-0 pr-2">
                  <div className="font-semibold text-slate-900">{w.name}</div>
                  <div className="font-mono text-[10px] text-slate-400 truncate">{w.path}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <Badge tone="violet">{fmtGB(w.size_gb)}</Badge>
                  <PathActions path={w.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
        </BentoCard>

        <BentoCard title="Reproducible Package & AI Model Caches" subtitle={`Total reproducible caches: ${fmtGB(dev.total_reproducible_caches_gb)}`}>
          <div className="space-y-2.5 max-h-80 overflow-y-auto pr-1">
            {caches.map((c: any) => (
              <div key={c.path} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3.5 py-2.5 text-xs">
                <div className="min-w-0 pr-2">
                  <div className="font-semibold text-slate-900">{c.name}</div>
                  <div className="text-[10px] text-slate-500">{c.reproducibility}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <Badge tone="blue">{fmtGB(c.size_gb)}</Badge>
                  <PathActions path={c.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      </div>

      {/* Scratch Projects + Docker & WSL */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        <BentoCard className="lg:col-span-8" title="Scratch & Experimental Projects" subtitle="Projects inside .gemini/antigravity/scratch">
          <div className="overflow-x-auto">
            <table className="w-full text-left text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-500">
                  <th className="py-2 pr-3">Project</th>
                  <th className="py-2 pr-3">Size</th>
                  <th className="py-2 pr-3">Age</th>
                  <th className="py-2 pr-3">Status</th>
                  <th className="py-2 text-right">Actions</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {scratch.map((p: any) => (
                  <tr key={p.path}>
                    <td className="py-2 pr-3 font-medium text-slate-900">{p.name}</td>
                    <td className="py-2 pr-3 font-mono">{(p.size_mb ?? 0) >= 1024 ? fmtGB((p.size_mb ?? 0) / 1024) : `${p.size_mb ?? 0} MB`}</td>
                    <td className="py-2 pr-3 text-slate-500">{p.age_days}d ago</td>
                    <td className="py-2 pr-3"><Badge tone={severityTone(p.status)}>{p.status}</Badge></td>
                    <td className="py-2 text-right"><PathActions path={p.path} favorites={favorites} onToggleFavorite={onToggleFavorite} /></td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </BentoCard>

        <BentoCard className="lg:col-span-4" title="Docker & WSL Storage" subtitle="Container and Linux subsystem footprint">
          <div className="space-y-3 text-xs">
            <div className="rounded-xl border border-slate-100 bg-slate-50/60 p-3">
              <div className="font-semibold text-slate-800 mb-1">Docker</div>
              {dev.docker?.running ? (
                dev.docker.summary.map((d: any, i: number) => (
                  <div key={i} className="flex justify-between text-[11px] py-0.5">
                    <span className="text-slate-600">{d.Type}</span>
                    <span className="font-mono text-slate-900">{d.Size} (Reclaimable: {d.Reclaimable})</span>
                  </div>
                ))
              ) : (
                <p className="text-[11px] text-slate-500">{dev.docker?.note || 'Docker daemon not running'}</p>
              )}
            </div>
            <div className="rounded-xl border border-slate-100 bg-slate-50/60 p-3">
              <div className="font-semibold text-slate-800 mb-1">WSL Distributions</div>
              {(dev.wsl?.distros || []).length === 0 ? (
                <p className="text-[11px] text-slate-500">No WSL distributions registered or WSL unavailable.</p>
              ) : (
                dev.wsl.distros.map((w: any) => (
                  <div key={w.name} className="flex justify-between text-[11px] py-0.5">
                    <span className="font-medium text-slate-800">{w.name}</span>
                    <Badge tone="blue">WSL{w.version} · {w.state}</Badge>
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
