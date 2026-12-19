import React, { useCallback, useState } from 'react';
import {
  AlertTriangle, Box, Check, Copy, Cpu, Database, FolderGit2,
  HardDrive, Layers, RefreshCw, Smartphone, Terminal, Wrench,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { copyToClipboard } from '../types';
import { Badge, BentoCard, RiskBadge } from './UiPrimitives';

function fmtBytes(bytes?: number | null): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  const sign = bytes < 0 ? '-' : '';
  const abs = Math.abs(bytes);
  if (abs >= 1_073_741_824) return `${sign}${(abs / 1_073_741_824).toFixed(2)} GB`;
  if (abs >= 1_048_576) return `${sign}${(abs / 1_048_576).toFixed(1)} MB`;
  if (abs >= 1024) return `${sign}${(abs / 1024).toFixed(0)} KB`;
  return `${sign}${abs} B`;
}

function CopyCmdButton({ cmd }: { cmd: string }) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      onClick={async () => {
        if (await copyToClipboard(cmd)) {
          setCopied(true);
          setTimeout(() => setCopied(false), 1500);
        }
      }}
      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer shrink-0"
    >
      {copied ? <Check className="h-3 w-3 text-emerald-600" aria-hidden="true" /> : <Copy className="h-3 w-3" aria-hidden="true" />}
      {copied ? t('p4.copied') : t('p4.copyCmd')}
    </button>
  );
}

function CommandLineRow({ cmd }: { cmd: string }) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1.5 min-w-0">
      <code className="font-mono text-[11px] text-slate-800 break-all min-w-0 flex-1" dir="ltr">
        {cmd}
      </code>
      <CopyCmdButton cmd={cmd} />
    </div>
  );
}

/* ==================== #114 LOCAL AI MODEL HUB ==================== */
export interface AiHubModel {
  id: string;
  runtime: string;
  category: string;
  name: string;
  quantization: string;
  path: string;
  size_bytes: number;
  last_used?: string | null;
  duplicate_group?: string | null;
  risk: string;
  manifest_managed: boolean;
  remove_command?: string | null;
}

export interface AiHubResponse {
  total_bytes: number;
  duplicate_waste_bytes: number;
  models: AiHubModel[];
}

export function LocalAiHubPanel({ initialData = null }: { initialData?: AiHubResponse | null }) {
  const { t } = useI18n();
  const [data, setData] = useState<AiHubResponse | null>(initialData);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/ai/hub');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p4.unavailable'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  const models = Array.isArray(data?.models) ? data.models : [];

  return (
    <BentoCard
      title={t('p4.aiHubTitle')}
      subtitle={t('p4.aiHubSub')}
      action={
        <button
          type="button"
          onClick={load}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p4.scanBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className="mb-3 flex items-center gap-2 rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="break-all">{error}</span>
        </div>
      )}
      {!data && !loading && !error && <p className="text-xs text-slate-500">{t('p4.aiHubUsageHint')}</p>}
      {loading && !data && (
        <div role="status" className="flex items-center gap-2 py-4 text-xs text-slate-500">
          <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
          {t('p4.loading')}
        </div>
      )}
      {data && (
        <div className="space-y-3 text-xs">
          <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
            <div className="rounded-xl border border-slate-100 bg-slate-50 p-3 min-w-0">
              <div className="text-[11px] text-slate-500">{t('p4.aiHubKpiTotal')}</div>
              <div className="mt-0.5 font-mono text-base font-bold text-slate-900" dir="ltr">{fmtBytes(data.total_bytes)}</div>
            </div>
            <div className="rounded-xl border border-amber-100 bg-amber-50/60 p-3 min-w-0">
              <div className="text-[11px] text-slate-600">{t('p4.aiHubKpiDupWaste')}</div>
              <div className="mt-0.5 font-mono text-base font-bold text-amber-800" dir="ltr">{fmtBytes(data.duplicate_waste_bytes)}</div>
            </div>
            <div className="rounded-xl border border-violet-100 bg-violet-50/60 p-3 min-w-0">
              <div className="text-[11px] text-slate-600">{t('p4.aiHubKpiModels')}</div>
              <div className="mt-0.5 font-mono text-base font-bold text-violet-800" dir="ltr">{models.length}</div>
            </div>
          </div>

          {models.length === 0 ? (
            <p className="text-xs text-slate-500">{t('p4.aiHubEmpty')}</p>
          ) : (
            <div className="space-y-2 max-h-96 overflow-y-auto pe-1">
              {models.map((m) => (
                <div key={m.id || m.path} className="rounded-xl border border-slate-200/80 bg-white p-3 space-y-2 min-w-0">
                  <div className="flex flex-wrap items-start justify-between gap-2 min-w-0">
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                        <Cpu className="h-3.5 w-3.5 text-violet-600 shrink-0" aria-hidden="true" />
                        <span className="font-semibold text-slate-900 break-all" dir="ltr">{m.name}</span>
                        <Badge tone="blue">{m.runtime}</Badge>
                        <Badge tone="neutral">{m.category}</Badge>
                        {m.quantization && m.quantization !== 'unknown' && (
                          <Badge tone="violet"><span dir="ltr">{m.quantization}</span></Badge>
                        )}
                        {m.duplicate_group && <Badge tone="amber">{t('p4.duplicateBadge')}</Badge>}
                        {m.manifest_managed ? (
                          <Badge tone="neutral">{t('p4.manifestManaged')}</Badge>
                        ) : (
                          <RiskBadge risk={m.risk} />
                        )}
                      </div>
                      <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{m.path}</div>
                      {m.last_used && (
                        <div className="text-[11px] text-slate-500">{t('p4.lastUsed', { date: m.last_used })}</div>
                      )}
                    </div>
                    <span className="font-mono text-xs font-bold text-slate-900 shrink-0" dir="ltr">
                      {fmtBytes(m.size_bytes)}
                    </span>
                  </div>
                  {m.remove_command && <CommandLineRow cmd={m.remove_command} />}
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #113 CONTAINER RUNTIMES ==================== */
export interface ContainerRuntimeInfo {
  runtime: string;
  daemon_running: boolean;
  status_note: string;
  images_total_bytes: number;
  images_reclaimable_bytes: number;
  containers_total_bytes: number;
  containers_reclaimable_bytes: number;
  build_cache_total_bytes: number;
  build_cache_reclaimable_bytes: number;
  volumes_total_bytes: number;
  volumes_reclaimable_bytes: number;
  safe_prune_commands: string[];
  volume_warning?: string;
}

export interface ContainersResponse {
  runtimes: ContainerRuntimeInfo[];
}

export function ContainerRuntimeCard({ initialData = null }: { initialData?: ContainersResponse | null }) {
  const { t } = useI18n();
  const [data, setData] = useState<ContainersResponse | null>(initialData);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/dev/containers');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p4.unavailable'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  const runtimes = Array.isArray(data?.runtimes) ? data.runtimes : [];

  return (
    <BentoCard
      title={t('p4.containersTitle')}
      subtitle={t('p4.containersSub')}
      action={
        <button
          type="button"
          onClick={load}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p4.scanBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className="mb-3 flex items-center gap-2 rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="break-all">{error}</span>
        </div>
      )}
      {!data && !loading && !error && <p className="text-xs text-slate-500">{t('p4.containersHint')}</p>}
      {loading && !data && (
        <div role="status" className="flex items-center gap-2 py-4 text-xs text-slate-500">
          <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
          {t('p4.loading')}
        </div>
      )}
      {data && (
        <div className="space-y-3 text-xs">
          {runtimes.length === 0 ? (
            <p className="text-xs text-slate-500">{t('p4.containersEmpty')}</p>
          ) : (
            runtimes.map((r) => (
              <div key={r.runtime} className="rounded-xl border border-slate-200 bg-slate-50/60 p-3.5 space-y-2.5 min-w-0">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <Box className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
                    <span className="font-bold text-slate-900 capitalize">{r.runtime}</span>
                  </div>
                  <Badge tone={r.daemon_running ? 'blue' : 'amber'}>
                    {r.daemon_running ? t('p4.daemonRunning') : t('p4.daemonNotRunning')}
                  </Badge>
                </div>

                {!r.daemon_running ? (
                  <p className="text-[11px] text-slate-600 break-words">{r.status_note || t('p4.daemonNotRunning')}</p>
                ) : (
                  <>
                    <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
                      {[
                        { label: t('p4.metricImages'), total: r.images_total_bytes, rec: r.images_reclaimable_bytes },
                        { label: t('p4.metricContainers'), total: r.containers_total_bytes, rec: r.containers_reclaimable_bytes },
                        { label: t('p4.metricBuildCache'), total: r.build_cache_total_bytes, rec: r.build_cache_reclaimable_bytes },
                        { label: t('p4.metricVolumes'), total: r.volumes_total_bytes, rec: r.volumes_reclaimable_bytes },
                      ].map((m) => (
                        <div key={m.label} className="rounded-lg border border-slate-200 bg-white p-2 min-w-0">
                          <div className="text-[10px] text-slate-500">{m.label}</div>
                          <div className="font-mono font-bold text-slate-900" dir="ltr">{fmtBytes(m.total)}</div>
                          <div className="text-[10px] text-amber-700" dir="ltr">
                            {t('p4.reclaimableLabel', { size: fmtBytes(m.rec) })}
                          </div>
                        </div>
                      ))}
                    </div>

                    {r.volume_warning && (
                      <div className="flex items-start gap-2 rounded-lg border border-amber-200 bg-amber-50 px-2.5 py-2 text-[11px] text-amber-900">
                        <AlertTriangle className="h-3.5 w-3.5 shrink-0 mt-0.5" aria-hidden="true" />
                        <span className="break-words min-w-0">{r.volume_warning}</span>
                      </div>
                    )}

                    {Array.isArray(r.safe_prune_commands) && r.safe_prune_commands.length > 0 && (
                      <div className="space-y-1.5">
                        <div className="text-[11px] font-semibold text-slate-700">{t('p4.safePruneCommands')}</div>
                        {r.safe_prune_commands.map((cmd) => (
                          <CommandLineRow key={cmd} cmd={cmd} />
                        ))}
                      </div>
                    )}
                  </>
                )}
              </div>
            ))
          )}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #115..#122 DEV ECOSYSTEM AUDIT ==================== */
export interface DevAuditResponse {
  mobile_sdk?: {
    avd_bytes: number;
    stale_gradle_dists_bytes: number;
    stale_ndk_bytes: number;
    ios_backups_bytes: number;
    items: { kind: string; label: string; path: string; size_bytes: number; read_only: boolean; risk: string }[];
  };
  rust_ecosystem?: {
    active_toolchain?: string | null;
    toolchains: { name: string; path: string; size_bytes: number; is_default: boolean; uninstall_cmd?: string | null }[];
    sccache_bytes: number;
    cargo_registry_src_bytes: number;
    dormant_targets: { path: string; size_bytes: number; age_days: number }[];
  };
  node_ecosystem?: {
    total_node_modules_bytes: number;
    estimated_pnpm_savings_bytes: number;
    stores: { manager: string; path: string; size_bytes: number; prune_cmd: string }[];
    top_node_modules: { path: string; size_bytes: number; age_days: number; uses_pnpm_links: boolean }[];
  };
  virtual_disks?: { path: string; format: string; provider: string; size_bytes: number; attached: boolean; read_only: boolean }[];
  databases?: { path: string; engine: string; size_bytes: number; reclaimable_freelist_bytes: number; advice: string }[];
  git_maintenance?: { repo_path: string; git_dir_bytes: number; pack_bytes: number; loose_objects: number; lfs_bytes: number; recommended_cmds: string[] }[];
  ide_bloat?: { ide: string; subcategory: string; path: string; size_bytes: number; risk: string }[];
  python_ml?: { tool: string; path: string; size_bytes: number; risk: string; command_preview?: string | null }[];
}

export function DevEcosystemAuditPanels({ initialData = null }: { initialData?: DevAuditResponse | null }) {
  const { t } = useI18n();
  const [data, setData] = useState<DevAuditResponse | null>(initialData);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/dev/audit');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p4.unavailable'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  const mobile = data?.mobile_sdk;
  const rust = data?.rust_ecosystem;
  const node = data?.node_ecosystem;
  const vdisks = Array.isArray(data?.virtual_disks) ? data.virtual_disks : [];
  const dbs = Array.isArray(data?.databases) ? data.databases : [];
  const gitMaint = Array.isArray(data?.git_maintenance) ? data.git_maintenance : [];
  const ideBloat = Array.isArray(data?.ide_bloat) ? data.ide_bloat : [];
  const pyMl = Array.isArray(data?.python_ml) ? data.python_ml : [];

  return (
    <BentoCard
      title={t('p4.auditTitle')}
      subtitle={t('p4.auditSub')}
      action={
        <button
          type="button"
          onClick={load}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p4.scanBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className="mb-3 flex items-center gap-2 rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="break-all">{error}</span>
        </div>
      )}
      {!data && !loading && !error && <p className="text-xs text-slate-500">{t('p4.auditHint')}</p>}
      {loading && !data && (
        <div role="status" className="flex items-center gap-2 py-4 text-xs text-slate-500">
          <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
          {t('p4.loading')}
        </div>
      )}

      {data && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-3 text-xs">
          {/* #115 Mobile SDK */}
          <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 font-bold text-slate-900">
              <Smartphone className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
              <span>{t('p4.mobileSdkTitle')}</span>
            </div>
            {mobile && (mobile.items?.length > 0 || mobile.ios_backups_bytes > 0 || mobile.avd_bytes > 0) ? (
              <div className="space-y-1.5">
                <div className="flex flex-wrap gap-1.5 text-[11px]">
                  <Badge tone="neutral">AVD <span dir="ltr">{fmtBytes(mobile.avd_bytes)}</span></Badge>
                  <Badge tone="neutral">Gradle <span dir="ltr">{fmtBytes(mobile.stale_gradle_dists_bytes)}</span></Badge>
                  <Badge tone="neutral">NDK <span dir="ltr">{fmtBytes(mobile.stale_ndk_bytes)}</span></Badge>
                  <Badge tone="violet">{t('p4.iosBackups')} <span dir="ltr">{fmtBytes(mobile.ios_backups_bytes)}</span></Badge>
                </div>
                {(mobile.items || []).slice(0, 5).map((it) => (
                  <div key={it.path} className="rounded-lg bg-white border border-slate-100 p-2 min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-1.5">
                      <span className="font-medium text-slate-800 break-all">{it.label}</span>
                      <div className="flex flex-wrap items-center gap-1 shrink-0">
                        {it.read_only && <Badge tone="violet">{t('p4.readOnlyBadge')}</Badge>}
                        <RiskBadge risk={it.risk} />
                        <span className="font-mono font-semibold" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                      </div>
                    </div>
                    <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{it.path}</div>
                  </div>
                ))}
              </div>
            ) : <p className="text-[11px] text-slate-500">{t('p4.auditEmpty')}</p>}
          </div>

          {/* #116 Rust Ecosystem */}
          <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 font-bold text-slate-900">
              <Wrench className="h-4 w-4 text-amber-600 shrink-0" aria-hidden="true" />
              <span>{t('p4.rustEcosystemTitle')}</span>
            </div>
            {rust && (rust.toolchains?.length > 0 || rust.dormant_targets?.length > 0 || rust.sccache_bytes > 0) ? (
              <div className="space-y-1.5">
                <div className="flex flex-wrap gap-1.5 text-[11px]">
                  <Badge tone="neutral">sccache <span dir="ltr">{fmtBytes(rust.sccache_bytes)}</span></Badge>
                  <Badge tone="neutral">registry <span dir="ltr">{fmtBytes(rust.cargo_registry_src_bytes)}</span></Badge>
                </div>
                {(rust.toolchains || []).slice(0, 4).map((tc) => (
                  <div key={tc.name} className="rounded-lg bg-white border border-slate-100 p-2 min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-1.5">
                      <span className="font-mono text-[11px] font-semibold break-all" dir="ltr">{tc.name}</span>
                      <div className="flex flex-wrap items-center gap-1 shrink-0">
                        {tc.is_default && <Badge tone="blue">{t('p4.activeDefault')}</Badge>}
                        <span className="font-mono font-semibold" dir="ltr">{fmtBytes(tc.size_bytes)}</span>
                      </div>
                    </div>
                    {tc.uninstall_cmd && !tc.is_default && <CommandLineRow cmd={tc.uninstall_cmd} />}
                  </div>
                ))}
                {(rust.dormant_targets || []).length > 0 && (
                  <div className="text-[11px] font-semibold text-slate-700 pt-1">{t('p4.dormantTargets')}</div>
                )}
                {(rust.dormant_targets || []).slice(0, 3).map((dt) => (
                  <div key={dt.path} className="flex flex-wrap items-center justify-between gap-1.5 rounded-lg bg-white border border-slate-100 px-2 py-1 min-w-0">
                    <span className="font-mono text-[10px] text-slate-700 break-all min-w-0 flex-1" dir="ltr">{dt.path}</span>
                    <span className="font-mono text-[11px] shrink-0" dir="ltr">{fmtBytes(dt.size_bytes)}</span>
                  </div>
                ))}
              </div>
            ) : <p className="text-[11px] text-slate-500">{t('p4.auditEmpty')}</p>}
          </div>

          {/* #117 Node / pnpm */}
          <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 font-bold text-slate-900">
              <Layers className="h-4 w-4 text-emerald-600 shrink-0" aria-hidden="true" />
              <span>{t('p4.nodeEcosystemTitle')}</span>
            </div>
            {node && (node.total_node_modules_bytes > 0 || node.stores?.length > 0) ? (
              <div className="space-y-1.5">
                <div className="flex flex-wrap gap-1.5 text-[11px]">
                  <Badge tone="neutral">node_modules <span dir="ltr">{fmtBytes(node.total_node_modules_bytes)}</span></Badge>
                  <Badge tone="blue">{t('p4.pnpmSavings')} <span dir="ltr">{fmtBytes(node.estimated_pnpm_savings_bytes)}</span></Badge>
                </div>
                {(node.stores || []).slice(0, 3).map((s) => (
                  <div key={s.path} className="rounded-lg bg-white border border-slate-100 p-2 space-y-1 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-1.5">
                      <span className="font-semibold text-slate-800">{s.manager}</span>
                      <span className="font-mono" dir="ltr">{fmtBytes(s.size_bytes)}</span>
                    </div>
                    {s.prune_cmd && <CommandLineRow cmd={s.prune_cmd} />}
                  </div>
                ))}
                {(node.top_node_modules || []).slice(0, 3).map((nm) => (
                  <div key={nm.path} className="flex flex-wrap items-center justify-between gap-1.5 rounded-lg bg-white border border-slate-100 px-2 py-1 min-w-0">
                    <span className="font-mono text-[10px] text-slate-700 break-all min-w-0 flex-1" dir="ltr">{nm.path}</span>
                    <div className="flex items-center gap-1 shrink-0">
                      {nm.uses_pnpm_links && <Badge tone="blue">{t('p4.pnpmLinksBadge')}</Badge>}
                      <span className="font-mono text-[11px]" dir="ltr">{fmtBytes(nm.size_bytes)}</span>
                    </div>
                  </div>
                ))}
              </div>
            ) : <p className="text-[11px] text-slate-500">{t('p4.auditEmpty')}</p>}
          </div>

          {/* #118 Virtual Disks */}
          <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 font-bold text-slate-900">
              <HardDrive className="h-4 w-4 text-violet-600 shrink-0" aria-hidden="true" />
              <span>{t('p4.virtualDisksTitle')}</span>
            </div>
            {vdisks.length === 0 ? <p className="text-[11px] text-slate-500">{t('p4.auditEmpty')}</p> : (
              <div className="space-y-1.5">
                {vdisks.slice(0, 5).map((vd) => (
                  <div key={vd.path} className="rounded-lg bg-white border border-slate-100 p-2 min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-1.5">
                      <div className="flex flex-wrap items-center gap-1">
                        <Badge tone="neutral"><span dir="ltr">.{vd.format}</span></Badge>
                        <Badge tone="blue">{vd.provider}</Badge>
                        <Badge tone={vd.attached ? 'violet' : 'amber'}>
                          {vd.attached ? t('p4.attachedBadge') : t('p4.detachedBadge')}
                        </Badge>
                        <Badge tone="violet">{t('p4.readOnlyBadge')}</Badge>
                      </div>
                      <span className="font-mono font-semibold shrink-0" dir="ltr">{fmtBytes(vd.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{vd.path}</div>
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* #119 Databases */}
          <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 font-bold text-slate-900">
              <Database className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
              <span>{t('p4.databasesTitle')}</span>
            </div>
            {dbs.length === 0 ? <p className="text-[11px] text-slate-500">{t('p4.auditEmpty')}</p> : (
              <div className="space-y-1.5">
                {dbs.slice(0, 4).map((db) => (
                  <div key={db.path} className="rounded-lg bg-white border border-slate-100 p-2 min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-1.5">
                      <div className="flex flex-wrap items-center gap-1">
                        <Badge tone="neutral">{db.engine}</Badge>
                        <Badge tone="amber">{t('p4.freelistLabel')} <span dir="ltr">{fmtBytes(db.reclaimable_freelist_bytes)}</span></Badge>
                      </div>
                      <span className="font-mono font-semibold shrink-0" dir="ltr">{fmtBytes(db.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{db.path}</div>
                    {db.advice && <div className="text-[11px] text-slate-600 break-words">{db.advice}</div>}
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* #120 Git Maintenance */}
          <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 font-bold text-slate-900">
              <FolderGit2 className="h-4 w-4 text-rose-600 shrink-0" aria-hidden="true" />
              <span>{t('p4.gitMaintTitle')}</span>
            </div>
            {gitMaint.length === 0 ? <p className="text-[11px] text-slate-500">{t('p4.auditEmpty')}</p> : (
              <div className="space-y-1.5">
                {gitMaint.slice(0, 4).map((g) => (
                  <div key={g.repo_path} className="rounded-lg bg-white border border-slate-100 p-2 min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-1.5">
                      <span className="font-mono text-[10px] font-semibold text-slate-800 break-all min-w-0 flex-1" dir="ltr">{g.repo_path}</span>
                      <span className="font-mono shrink-0" dir="ltr">{fmtBytes(g.git_dir_bytes)}</span>
                    </div>
                    <div className="flex flex-wrap gap-1.5 text-[10px] text-slate-600">
                      <span>pack: <span dir="ltr">{fmtBytes(g.pack_bytes)}</span></span>
                      <span>LFS: <span dir="ltr">{fmtBytes(g.lfs_bytes)}</span></span>
                      <span>{t('p4.looseObjects', { count: g.loose_objects })}</span>
                    </div>
                    {(g.recommended_cmds || []).slice(0, 2).map((cmd) => (
                      <CommandLineRow key={cmd} cmd={cmd} />
                    ))}
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* #121 IDE Bloat */}
          <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 font-bold text-slate-900">
              <Terminal className="h-4 w-4 text-slate-700 shrink-0" aria-hidden="true" />
              <span>{t('p4.ideBloatTitle')}</span>
            </div>
            {ideBloat.length === 0 ? <p className="text-[11px] text-slate-500">{t('p4.auditEmpty')}</p> : (
              <div className="space-y-1.5">
                {ideBloat.slice(0, 5).map((item) => (
                  <div key={item.path} className="rounded-lg bg-white border border-slate-100 p-2 min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-1.5">
                      <div className="flex flex-wrap items-center gap-1">
                        <span className="font-semibold text-slate-800">{item.ide}</span>
                        <Badge tone="neutral">{item.subcategory}</Badge>
                        <RiskBadge risk={item.risk} />
                      </div>
                      <span className="font-mono font-semibold shrink-0" dir="ltr">{fmtBytes(item.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{item.path}</div>
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* #122 Python / ML */}
          <div className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 min-w-0">
            <div className="flex flex-wrap items-center gap-1.5 font-bold text-slate-900">
              <Cpu className="h-4 w-4 text-violet-600 shrink-0" aria-hidden="true" />
              <span>{t('p4.pythonMlTitle')}</span>
            </div>
            {pyMl.length === 0 ? <p className="text-[11px] text-slate-500">{t('p4.auditEmpty')}</p> : (
              <div className="space-y-1.5">
                {pyMl.slice(0, 5).map((item) => (
                  <div key={item.path} className="rounded-lg bg-white border border-slate-100 p-2 min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-1.5">
                      <div className="flex flex-wrap items-center gap-1">
                        <span className="font-semibold text-slate-800">{item.tool}</span>
                        <RiskBadge risk={item.risk} />
                      </div>
                      <span className="font-mono font-semibold shrink-0" dir="ltr">{fmtBytes(item.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{item.path}</div>
                    {item.command_preview && <CommandLineRow cmd={item.command_preview} />}
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      )}
    </BentoCard>
  );
}

export function Phase4DevPanels() {
  return (
    <div className="space-y-5 min-w-0">
      <LocalAiHubPanel />
      <ContainerRuntimeCard />
      <DevEcosystemAuditPanels />
    </div>
  );
}
