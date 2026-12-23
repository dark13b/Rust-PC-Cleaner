import React, { useCallback, useState } from 'react';
import { AlertTriangle, Check, Copy, RefreshCw } from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { copyToClipboard } from '../types';
import { Badge, RiskBadge } from './UiPrimitives';

function fmtBytes(bytes?: number | null): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  const sign = bytes < 0 ? '-' : '';
  const abs = Math.abs(bytes);
  if (abs >= 1_073_741_824) return `${sign}${(abs / 1_073_741_824).toFixed(2)} GB`;
  if (abs >= 1_048_576) return `${sign}${(abs / 1_048_576).toFixed(1)} MB`;
  if (abs >= 1024) return `${sign}${(abs / 1024).toFixed(0)} KB`;
  return `${sign}${abs} B`;
}

function PanelShell({
  title,
  action,
  children,
}: {
  title: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="rounded-xl border border-slate-200/80 bg-white px-5 py-4 min-w-0">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-sm font-semibold text-slate-900">{title}</h2>
        {action && <div className="flex flex-wrap items-center gap-2">{action}</div>}
      </div>
      {children}
    </section>
  );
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
      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer shrink-0"
    >
      {copied ? <Check className="h-3 w-3 text-emerald-600" aria-hidden="true" /> : <Copy className="h-3 w-3" aria-hidden="true" />}
      {copied ? t('p4.copied') : t('p4.copyCmd')}
    </button>
  );
}

function CommandLineRow({ cmd }: { cmd: string }) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-slate-50 px-2.5 py-1.5 min-w-0">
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
  const [limit, setLimit] = useState(12);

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
  const visible = models.slice(0, limit);

  return (
    <PanelShell
      title={t('p4.aiHubTitle')}
      action={
        <button
          type="button"
          onClick={load}
          disabled={loading}
          title={t('p4.aiHubSub')}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p4.scanBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className="mb-3 flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="break-all">{error}</span>
        </div>
      )}
      {!data && !loading && !error && <p className="text-xs text-slate-500">{t('p4.aiHubUsageHint')}</p>}
      {loading && !data && (
        <div role="status" className="flex items-center gap-2 py-3 text-xs text-slate-500">
          <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
          {t('p4.loading')}
        </div>
      )}
      {data && (
        <div className="space-y-3 text-xs">
          <p className="text-xs text-slate-600 tabular-nums">
            <span className="font-mono font-medium text-slate-900" dir="ltr">{fmtBytes(data.total_bytes)}</span>
            {`, ${models.length} ${t('p4.aiHubKpiModels').toLowerCase()}`}
            {data.duplicate_waste_bytes > 0 && (
              <span className="text-amber-800">
                {`, `}
                <span className="font-mono font-medium" dir="ltr">{fmtBytes(data.duplicate_waste_bytes)}</span>{' '}
                {t('p4.aiHubKpiDupWaste').toLowerCase()}
              </span>
            )}
          </p>

          {models.length === 0 ? (
            <p className="text-xs text-slate-500">{t('p4.aiHubEmpty')}</p>
          ) : (
            <>
              <div className="divide-y divide-slate-100">
                {visible.map((m) => (
                  <div key={m.id || m.path} className="space-y-1.5 py-2.5 min-w-0">
                    <div className="flex flex-wrap items-start justify-between gap-2 min-w-0">
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <div className="flex flex-wrap items-center gap-2 min-w-0">
                          <span className="font-medium text-slate-900 break-all" dir="ltr">{m.name}</span>
                          <span className="text-[11px] text-slate-500">{m.runtime}</span>
                          <span className="text-[11px] text-slate-500">{m.category}</span>
                          {m.quantization && m.quantization !== 'unknown' && (
                            <span className="font-mono text-[11px] text-slate-600" dir="ltr">{m.quantization}</span>
                          )}
                          {m.duplicate_group && <Badge tone="amber">{t('p4.duplicateBadge')}</Badge>}
                          {m.manifest_managed ? (
                            <span className="text-[11px] text-slate-500">{t('p4.manifestManaged')}</span>
                          ) : (
                            <RiskBadge risk={m.risk} />
                          )}
                        </div>
                        <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{m.path}</div>
                        {m.last_used && (
                          <div className="text-[11px] text-slate-500">{t('p4.lastUsed', { date: m.last_used })}</div>
                        )}
                      </div>
                      <span className="font-mono text-xs font-medium text-slate-900 shrink-0 tabular-nums" dir="ltr">
                        {fmtBytes(m.size_bytes)}
                      </span>
                    </div>
                    {m.remove_command && <CommandLineRow cmd={m.remove_command} />}
                  </div>
                ))}
              </div>
              {visible.length < models.length && (
                <button
                  type="button"
                  onClick={() => setLimit((n) => n + 15)}
                  className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('common.showMore')} ({models.length - visible.length})
                </button>
              )}
            </>
          )}
        </div>
      )}
    </PanelShell>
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
    <PanelShell
      title={t('p4.containersTitle')}
      action={
        <button
          type="button"
          onClick={load}
          disabled={loading}
          title={t('p4.containersSub')}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p4.scanBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className="mb-3 flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="break-all">{error}</span>
        </div>
      )}
      {!data && !loading && !error && <p className="text-xs text-slate-500">{t('p4.containersHint')}</p>}
      {loading && !data && (
        <div role="status" className="flex items-center gap-2 py-3 text-xs text-slate-500">
          <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
          {t('p4.loading')}
        </div>
      )}
      {data && (
        <div className="divide-y divide-slate-100 text-xs">
          {runtimes.length === 0 ? (
            <p className="text-xs text-slate-500">{t('p4.containersEmpty')}</p>
          ) : (
            runtimes.map((r) => (
              <div key={r.runtime} className="space-y-2 py-3 min-w-0">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-semibold text-slate-900 capitalize">{r.runtime}</span>
                  {r.daemon_running ? (
                    <span className="text-[11px] font-medium text-slate-600">{t('p4.daemonRunning')}</span>
                  ) : (
                    <Badge tone="amber">{t('p4.daemonNotRunning')}</Badge>
                  )}
                </div>

                {!r.daemon_running ? (
                  r.status_note && <p className="text-[11px] text-slate-600 break-words">{r.status_note}</p>
                ) : (
                  <>
                    <div className="grid grid-cols-2 sm:grid-cols-4 gap-3 py-1">
                      {[
                        { label: t('p4.metricImages'), total: r.images_total_bytes, rec: r.images_reclaimable_bytes },
                        { label: t('p4.metricContainers'), total: r.containers_total_bytes, rec: r.containers_reclaimable_bytes },
                        { label: t('p4.metricBuildCache'), total: r.build_cache_total_bytes, rec: r.build_cache_reclaimable_bytes },
                        { label: t('p4.metricVolumes'), total: r.volumes_total_bytes, rec: r.volumes_reclaimable_bytes },
                      ].map((m) => (
                        <div key={m.label} className="min-w-0">
                          <div className="text-[11px] text-slate-500">{m.label}</div>
                          <div className="font-mono font-medium text-slate-900 tabular-nums" dir="ltr">{fmtBytes(m.total)}</div>
                          <div className="text-[11px] text-amber-800" dir="ltr">
                            {t('p4.reclaimableLabel', { size: fmtBytes(m.rec) })}
                          </div>
                        </div>
                      ))}
                    </div>

                    {r.volume_warning && (
                      <div className="flex items-start gap-2 rounded-lg bg-amber-50/80 px-2.5 py-1.5 text-[11px] text-amber-900">
                        <AlertTriangle className="h-3.5 w-3.5 shrink-0 mt-0.5" aria-hidden="true" />
                        <span className="break-words min-w-0">{r.volume_warning}</span>
                      </div>
                    )}

                    {Array.isArray(r.safe_prune_commands) && r.safe_prune_commands.length > 0 && (
                      <div className="space-y-1.5">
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
    </PanelShell>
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

  const hasMobile = Boolean(mobile && (mobile.items?.length > 0 || mobile.ios_backups_bytes > 0 || mobile.avd_bytes > 0));
  const hasRust = Boolean(rust && (rust.toolchains?.length > 0 || rust.dormant_targets?.length > 0 || rust.sccache_bytes > 0));
  const hasNode = Boolean(node && (node.total_node_modules_bytes > 0 || node.stores?.length > 0));
  const hasAny = hasMobile || hasRust || hasNode || vdisks.length > 0 || dbs.length > 0 || gitMaint.length > 0 || ideBloat.length > 0 || pyMl.length > 0;

  return (
    <PanelShell
      title={t('p4.auditTitle')}
      action={
        <button
          type="button"
          onClick={load}
          disabled={loading}
          title={t('p4.auditSub')}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p4.scanBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className="mb-3 flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="break-all">{error}</span>
        </div>
      )}
      {!data && !loading && !error && <p className="text-xs text-slate-500">{t('p4.auditHint')}</p>}
      {loading && !data && (
        <div role="status" className="flex items-center gap-2 py-3 text-xs text-slate-500">
          <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
          {t('p4.loading')}
        </div>
      )}

      {data && !hasAny && <p className="text-xs text-slate-500">{t('p4.auditEmpty')}</p>}

      {data && hasAny && (
        <div className="divide-y divide-slate-200/80 text-xs">
          {hasMobile && mobile && (
            <div className="space-y-2 py-3">
              <div className="flex flex-wrap items-baseline justify-between gap-2">
                <h3 className="font-semibold text-slate-900">{t('p4.mobileSdkTitle')}</h3>
                <span className="text-[11px] text-slate-600 font-mono" dir="ltr">
                  AVD {fmtBytes(mobile.avd_bytes)} / Gradle {fmtBytes(mobile.stale_gradle_dists_bytes)} / NDK {fmtBytes(mobile.stale_ndk_bytes)} / {t('p4.iosBackups')} {fmtBytes(mobile.ios_backups_bytes)}
                </span>
              </div>
              <div className="divide-y divide-slate-100">
                {(mobile.items || []).slice(0, 8).map((it) => (
                  <div key={it.path} className="py-1.5 space-y-0.5 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-slate-800 break-all">{it.label}</span>
                        <RiskBadge risk={it.risk} />
                      </div>
                      <span className="font-mono font-medium text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{it.path}</div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {hasRust && rust && (
            <div className="space-y-2 py-3">
              <div className="flex flex-wrap items-baseline justify-between gap-2">
                <h3 className="font-semibold text-slate-900">{t('p4.rustEcosystemTitle')}</h3>
                <span className="text-[11px] text-slate-600 font-mono" dir="ltr">
                  sccache {fmtBytes(rust.sccache_bytes)} / registry {fmtBytes(rust.cargo_registry_src_bytes)}
                </span>
              </div>
              <div className="divide-y divide-slate-100">
                {(rust.toolchains || []).slice(0, 6).map((tc) => (
                  <div key={tc.name} className="py-1.5 space-y-1 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-mono text-[11px] font-medium text-slate-900 break-all" dir="ltr">{tc.name}</span>
                        {tc.is_default && <span className="text-[11px] text-slate-500">{t('p4.activeDefault')}</span>}
                      </div>
                      <span className="font-mono font-medium text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(tc.size_bytes)}</span>
                    </div>
                    {tc.uninstall_cmd && !tc.is_default && <CommandLineRow cmd={tc.uninstall_cmd} />}
                  </div>
                ))}
                {(rust.dormant_targets || []).slice(0, 5).map((dt) => (
                  <div key={dt.path} className="flex flex-wrap items-center justify-between gap-2 py-1.5 min-w-0">
                    <span className="font-mono text-[11px] text-slate-700 break-all min-w-0 flex-1" dir="ltr">{dt.path}</span>
                    <span className="font-mono text-[11px] text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(dt.size_bytes)}</span>
                  </div>
                ))}
              </div>
            </div>
          )}

          {hasNode && node && (
            <div className="space-y-2 py-3">
              <div className="flex flex-wrap items-baseline justify-between gap-2">
                <h3 className="font-semibold text-slate-900">{t('p4.nodeEcosystemTitle')}</h3>
                <span className="text-[11px] text-slate-600 font-mono" dir="ltr">
                  node_modules {fmtBytes(node.total_node_modules_bytes)} ({t('p4.pnpmSavings')} {fmtBytes(node.estimated_pnpm_savings_bytes)})
                </span>
              </div>
              <div className="divide-y divide-slate-100">
                {(node.stores || []).slice(0, 5).map((s) => (
                  <div key={s.path} className="py-1.5 space-y-1 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-medium text-slate-800">{s.manager}</span>
                      <span className="font-mono text-slate-900 tabular-nums" dir="ltr">{fmtBytes(s.size_bytes)}</span>
                    </div>
                    {s.prune_cmd && <CommandLineRow cmd={s.prune_cmd} />}
                  </div>
                ))}
                {(node.top_node_modules || []).slice(0, 5).map((nm) => (
                  <div key={nm.path} className="flex flex-wrap items-center justify-between gap-2 py-1.5 min-w-0">
                    <div className="flex flex-wrap items-center gap-2 min-w-0 flex-1">
                      <span className="font-mono text-[11px] text-slate-700 break-all" dir="ltr">{nm.path}</span>
                      {nm.uses_pnpm_links && <span className="text-[11px] text-slate-500">{t('p4.pnpmLinksBadge')}</span>}
                    </div>
                    <span className="font-mono text-[11px] text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(nm.size_bytes)}</span>
                  </div>
                ))}
              </div>
            </div>
          )}

          {vdisks.length > 0 && (
            <div className="space-y-2 py-3">
              <h3 className="font-semibold text-slate-900">{t('p4.virtualDisksTitle')}</h3>
              <div className="divide-y divide-slate-100">
                {vdisks.slice(0, 8).map((vd) => (
                  <div key={vd.path} className="py-1.5 space-y-0.5 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-slate-900">{vd.provider}</span>
                        <span className="font-mono text-[11px] text-slate-500" dir="ltr">.{vd.format}</span>
                        {!vd.attached && <Badge tone="amber">{t('p4.detachedBadge')}</Badge>}
                      </div>
                      <span className="font-mono font-medium text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(vd.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{vd.path}</div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {dbs.length > 0 && (
            <div className="space-y-2 py-3">
              <h3 className="font-semibold text-slate-900">{t('p4.databasesTitle')}</h3>
              <div className="divide-y divide-slate-100">
                {dbs.slice(0, 6).map((db) => (
                  <div key={db.path} className="py-1.5 space-y-0.5 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-slate-900">{db.engine}</span>
                        {db.reclaimable_freelist_bytes > 0 && (
                          <span className="text-[11px] text-amber-800" dir="ltr">
                            {t('p4.freelistLabel')} {fmtBytes(db.reclaimable_freelist_bytes)}
                          </span>
                        )}
                      </div>
                      <span className="font-mono font-medium text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(db.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{db.path}</div>
                    {db.advice && <div className="text-[11px] text-slate-600 break-words">{db.advice}</div>}
                  </div>
                ))}
              </div>
            </div>
          )}

          {gitMaint.length > 0 && (
            <div className="space-y-2 py-3">
              <h3 className="font-semibold text-slate-900">{t('p4.gitMaintTitle')}</h3>
              <div className="divide-y divide-slate-100">
                {gitMaint.slice(0, 6).map((g) => (
                  <div key={g.repo_path} className="py-1.5 space-y-1 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-mono text-[11px] font-medium text-slate-900 break-all min-w-0 flex-1" dir="ltr">{g.repo_path}</span>
                      <span className="font-mono font-medium text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(g.git_dir_bytes)}</span>
                    </div>
                    <div className="flex flex-wrap gap-3 text-[11px] text-slate-500">
                      <span>pack <span className="font-mono" dir="ltr">{fmtBytes(g.pack_bytes)}</span></span>
                      <span>LFS <span className="font-mono" dir="ltr">{fmtBytes(g.lfs_bytes)}</span></span>
                      <span>{t('p4.looseObjects', { count: g.loose_objects })}</span>
                    </div>
                    {(g.recommended_cmds || []).slice(0, 2).map((cmd) => (
                      <CommandLineRow key={cmd} cmd={cmd} />
                    ))}
                  </div>
                ))}
              </div>
            </div>
          )}

          {ideBloat.length > 0 && (
            <div className="space-y-2 py-3">
              <h3 className="font-semibold text-slate-900">{t('p4.ideBloatTitle')}</h3>
              <div className="divide-y divide-slate-100">
                {ideBloat.slice(0, 8).map((item) => (
                  <div key={item.path} className="py-1.5 space-y-0.5 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-slate-800">{item.ide}</span>
                        <span className="text-[11px] text-slate-500">{item.subcategory}</span>
                        <RiskBadge risk={item.risk} />
                      </div>
                      <span className="font-mono font-medium text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(item.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{item.path}</div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {pyMl.length > 0 && (
            <div className="space-y-2 py-3">
              <h3 className="font-semibold text-slate-900">{t('p4.pythonMlTitle')}</h3>
              <div className="divide-y divide-slate-100">
                {pyMl.slice(0, 8).map((item) => (
                  <div key={item.path} className="py-1.5 space-y-1 min-w-0">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-slate-800">{item.tool}</span>
                        <RiskBadge risk={item.risk} />
                      </div>
                      <span className="font-mono font-medium text-slate-900 shrink-0 tabular-nums" dir="ltr">{fmtBytes(item.size_bytes)}</span>
                    </div>
                    <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{item.path}</div>
                    {item.command_preview && <CommandLineRow cmd={item.command_preview} />}
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </PanelShell>
  );
}

export function Phase4DevPanels() {
  return (
    <div className="space-y-4 min-w-0">
      <LocalAiHubPanel />
      <ContainerRuntimeCard />
      <DevEcosystemAuditPanels />
    </div>
  );
}
