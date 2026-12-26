import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  AlertTriangle, Check, Cloud, Copy, Eye, FileArchive, HardDrive,
  Link2, RefreshCw, Search, ShieldAlert, Trash2, Usb, X, Battery, Cpu, Clock,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { SnapshotDiffResponse, copyToClipboard, fmtGB, fmtTime, openLocalFolder } from '../types';
import { Badge, BentoCard } from './UiPrimitives';
import { useModalFocusTrap } from './InteractiveModals';
import { IconSwap } from './UxPrimitives';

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
      <IconSwap activeKey={copied}>
        {copied ? <Check className="h-3 w-3 text-emerald-600" aria-hidden="true" /> : <Copy className="h-3 w-3" aria-hidden="true" />}
      </IconSwap>
      {copied ? t('common.copied') : t('p3.copyCmd')}
    </button>
  );
}

/* ==================== #103 SPACE OVERHEAD ==================== */
export function SpaceOverheadCard({ drive = 'C:' }: { drive?: string }) {
  const { t } = useI18n();
  const [data, setData] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch(`/api/scanner/space-overhead?drive=${encodeURIComponent(drive)}`);
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  }, [drive, t]);

  return (
    <BentoCard
      title={t('p3.overheadTitle')}
      action={
        <button type="button" onClick={load} disabled={loading} className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer">
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p3.analyzeBtn')}
        </button>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {!data && !error && <p className="text-xs text-slate-500">{t('p3.clickToAnalyze')}</p>}
      {data && (
        <div className="space-y-3 text-xs">
          <div className="grid grid-cols-2 sm:grid-cols-4 gap-3 border-b border-[#E6E4DF] pb-3">
            <div>
              <div className="text-[11px] text-slate-500">{t('p3.visibleBytes')}</div>
              <div className="font-mono font-medium text-slate-900" dir="ltr">{fmtBytes(data.visible_bytes)}</div>
            </div>
            <div>
              <div className="text-[11px] text-slate-500">{t('p3.vssUsed')}</div>
              <div className="font-mono font-medium text-amber-700" dir="ltr">
                {data.vss_used_bytes != null ? fmtBytes(data.vss_used_bytes) : (data.vss_requires_elevation ? t('common.adminRequired') : '—')}
              </div>
            </div>
            <div>
              <div className="text-[11px] text-slate-500">{t('p3.sparseSaved')}</div>
              <div className="font-mono font-medium text-slate-900" dir="ltr">{fmtBytes(data.sparse_saved_bytes)}</div>
            </div>
            <div>
              <div className="text-[11px] text-slate-500">{t('p3.adsTotal')}</div>
              <div className="font-mono font-medium text-slate-900" dir="ltr">{fmtBytes(data.ads_total_bytes)}</div>
            </div>
          </div>
          {Array.isArray(data.top_ads_streams) && data.top_ads_streams.length > 0 && (
            <div className="divide-y divide-[#E6E4DF]">
              {data.top_ads_streams.slice(0, 6).map((s: any, i: number) => (
                <div key={i} className="flex flex-wrap items-center justify-between gap-2 py-1.5 min-w-0">
                  <span className="font-mono text-[11px] text-slate-700 truncate min-w-0 flex-1" dir="ltr">{s.path}{s.stream_name}</span>
                  <span className="font-mono text-[11px] font-medium text-slate-900 shrink-0" dir="ltr">{fmtBytes(s.size_bytes)}</span>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #106 TIME-TRAVEL TREEMAP DIFF ==================== */
export function TimeTravelDiffPanel({
  onInspectPath,
  onDiffChange,
}: {
  onInspectPath: (p: string) => void;
  onDiffChange?: (diff: SnapshotDiffResponse | null) => void;
}) {
  const { t } = useI18n();
  const [snapshots, setSnapshots] = useState<{ id: string; created_at: string; total_bytes: number; folder_count: number }[]>([]);
  const [baseId, setBaseId] = useState('last_scan');
  const [targetId, setTargetId] = useState('latest');
  const [diff, setDiff] = useState<SnapshotDiffResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const loadList = useCallback(async () => {
    try {
      const res = await apiFetch('/api/snapshots/list');
      if (!res.ok) return;
      const json = await res.json();
      if (Array.isArray(json?.snapshots)) setSnapshots(json.snapshots);
    } catch { /* graceful fallback */ }
  }, []);

  useEffect(() => { void loadList(); }, [loadList]);

  const compare = async () => {
    setLoading(true); setError(null);
    try {
      const qs = new URLSearchParams({ base: baseId, target: targetId });
      const res = await apiFetch(`/api/snapshots/compare?${qs}`);
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const next = await res.json();
      setDiff(next);
      onDiffChange?.(next);
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.timeTravelTitle')}
      action={
        <div className="flex flex-wrap items-center gap-2 min-w-0">
          <select aria-label={t('p3.baseSnapshot')} value={baseId} onChange={(e) => setBaseId(e.target.value)} className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs min-w-0">
            <option value="last_scan">{t('diff.baselineLastScan')}</option>
            <option value="last_week">{t('diff.baselineLastWeek')}</option>
            {snapshots.map((s) => (
              <option key={s.id} value={s.id}>{s.id} ({fmtTime(s.created_at)})</option>
            ))}
          </select>
          <select aria-label={t('p3.targetSnapshot')} value={targetId} onChange={(e) => setTargetId(e.target.value)} className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs min-w-0">
            <option value="latest">{t('p3.latestSnapshot')}</option>
            {snapshots.map((s) => (
              <option key={s.id} value={s.id}>{s.id} ({fmtTime(s.created_at)})</option>
            ))}
          </select>
          <button type="button" onClick={compare} disabled={loading} className="inline-flex items-center gap-1 rounded-lg bg-blue-700 px-3 py-1.5 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer shrink-0">
            <Clock className="h-3.5 w-3.5" aria-hidden="true" />
            {t('p3.compareBtn')}
          </button>
        </div>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {diff && (
        <div className="space-y-2.5 text-xs">
          <div className="flex flex-wrap items-center gap-2 pb-2 border-b border-[#E6E4DF]">
            <Badge tone={diff.total_delta_bytes > 0 ? 'coral' : 'blue'}>
              <span dir="ltr">{diff.total_delta_bytes >= 0 ? '+' : ''}{fmtBytes(diff.total_delta_bytes)}</span>
            </Badge>
            <span className="text-slate-600">{t('p3.deltaFoldersCount', { count: diff.entries?.length || 0 })}</span>
          </div>
          <div className="max-h-56 overflow-y-auto divide-y divide-[#E6E4DF]">
            {(diff.entries || []).slice(0, 100).map((e) => (
              <div key={e.path} className="flex flex-wrap items-center justify-between gap-2 py-1.5 min-w-0">
                <button type="button" onClick={() => onInspectPath(e.path)} className="font-mono text-[11px] text-slate-800 hover:text-blue-700 truncate min-w-0 flex-1 text-start cursor-pointer" dir="ltr">
                  {e.path}
                </button>
                <span className={`font-mono text-[11px] font-medium ${e.delta_bytes > 0 ? 'text-rose-700' : e.delta_bytes < 0 ? 'text-blue-700' : 'text-slate-600'}`} dir="ltr">
                  {e.delta_bytes >= 0 ? '+' : ''}{fmtBytes(e.delta_bytes)}
                </span>
              </div>
            ))}
          </div>
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #109 REPARSE TOPOLOGY ==================== */
export function ReparseTopologyCard({ drive = 'C:' }: { drive?: string }) {
  const { t } = useI18n();
  const [links, setLinks] = useState<any[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = async () => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch(`/api/scanner/reparse-topology?drive=${encodeURIComponent(drive)}`);
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setLinks(Array.isArray(json?.links) ? json.links : []);
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.reparseTitle')}
      subtitle={t('p3.reparseSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
          <Link2 className="h-3.5 w-3.5" aria-hidden="true" />
          {t('p3.scanBtn')}
        </button>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {links === null && !error && <p className="text-xs text-slate-500">{t('p3.clickToScan')}</p>}
      {links !== null && links.length === 0 && <p className="text-xs text-slate-500">{t('p3.reparseEmpty')}</p>}
      {links !== null && links.length > 0 && (
        <div className="max-h-56 overflow-y-auto space-y-1.5 text-xs">
          {links.map((lk, i) => (
            <div key={i} className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-100 bg-slate-50/60 px-2.5 py-1.5 min-w-0">
              <div className="min-w-0 flex-1">
                <div className="font-mono text-[11px] text-slate-800 truncate" dir="ltr">{lk.path} → {lk.target}</div>
              </div>
              <div className="flex flex-wrap items-center gap-1 shrink-0">
                <Badge tone="neutral">{lk.kind}</Badge>
                <Badge tone={lk.status === 'healthy' ? 'blue' : 'coral'}>{lk.status}</Badge>
              </div>
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #110 EXTERNAL VOLUMES (READ-ONLY) ==================== */
export function ExternalVolumesCard() {
  const { t } = useI18n();
  const [volumes, setVolumes] = useState<any[] | null>(null);
  const [report, setReport] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const loadVolumes = async () => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/scanner/external-volumes');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setVolumes(Array.isArray(json?.volumes) ? json.volumes : []);
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  const analyze = async (root: string) => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/scanner/external-analyze', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ root }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setReport(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.externalTitle')}
      subtitle={t('p3.externalSub')}
      action={
        <button type="button" onClick={loadVolumes} disabled={loading} className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
          <Usb className="h-3.5 w-3.5" aria-hidden="true" />
          {t('p3.detectDrivesBtn')}
        </button>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {volumes !== null && volumes.length === 0 && <p className="text-xs text-slate-500">{t('p3.externalEmpty')}</p>}
      {volumes !== null && volumes.length > 0 && (
        <div className="space-y-2 text-xs">
          {volumes.map((v) => (
            <div key={v.root} className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-slate-100 bg-slate-50/60 px-3 py-2 min-w-0">
              <div className="min-w-0 flex flex-wrap items-center gap-2">
                <span className="font-mono font-semibold text-slate-900" dir="ltr">{v.root}</span>
                <span className="text-[11px] text-slate-600">{v.drive_type}</span>
                <span className="font-mono text-[11px] text-slate-500" dir="ltr">{v.fs_name}</span>
                <span className="font-mono text-[11px] text-slate-500" dir="ltr">{fmtBytes(v.free_bytes)} free / {fmtBytes(v.total_bytes)}</span>
              </div>
              <button type="button" onClick={() => analyze(v.root)} disabled={loading} className="rounded-lg border border-blue-200 bg-blue-50 px-2.5 py-1 text-[11px] font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer shrink-0">
                {t('p3.analyzeBtn')}
              </button>
            </div>
          ))}
        </div>
      )}
      {report && (
        <div className="mt-3 rounded-xl border border-amber-200 bg-amber-50/70 p-3 text-xs space-y-1.5">
          <div className="flex flex-wrap items-center gap-2 font-semibold text-amber-900">
            <ShieldAlert className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{t('p3.externalReadOnlyBanner', { root: report.root })}</span>
          </div>
          <div className="text-[11px] text-slate-700">
            {t('p3.externalSummary', { folders: report.folders?.length || 0, files: report.largest_files?.length || 0 })}
          </div>
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #107 CLOUD FOOTPRINT & DEHYDRATE ==================== */
export function CloudFootprintCard() {
  const { t } = useI18n();
  const [providers, setProviders] = useState<any[] | null>(null);
  const [preview, setPreview] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = async () => {
    setLoading(true); setError(null); setPreview(null);
    try {
      const res = await apiFetch('/api/scanner/cloud-footprint');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setProviders(Array.isArray(json?.providers) ? json.providers : []);
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  const dehydrate = async (paths: string[], dryRun: boolean) => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/scanner/cloud-dehydrate', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ paths, dry_run: dryRun, confirmed: !dryRun }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setPreview({ ...json, paths });
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.cloudTitle')}
      subtitle={t('p3.cloudSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
          <Cloud className="h-3.5 w-3.5" aria-hidden="true" />
          {t('p3.scanBtn')}
        </button>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {providers !== null && providers.length === 0 && <p className="text-xs text-slate-500">{t('p3.cloudEmpty')}</p>}
      {providers !== null && providers.length > 0 && (
        <div className="space-y-2.5 text-xs">
          {providers.map((p) => {
            const cands = (p.dehydratable_candidates || []).map((c: any) => c.path);
            return (
              <div key={p.root} className="rounded-xl border border-slate-200 bg-slate-50/60 p-3 space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-2 min-w-0">
                  <div className="min-w-0">
                    <span className="font-bold text-slate-900">{p.name}</span>{' '}
                    <span className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{p.root}</span>
                  </div>
                  {cands.length > 0 && (
                    <button type="button" onClick={() => dehydrate(cands, true)} disabled={loading} className="rounded-lg border border-blue-200 bg-blue-50 px-2.5 py-1 text-[11px] font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer shrink-0">
                      {t('p3.cloudPreviewBtn', { count: cands.length })}
                    </button>
                  )}
                </div>
                <div className="flex flex-wrap gap-3 text-[11px] text-slate-600">
                  <span>{t('p3.cloudPinned')}: <strong className="font-mono" dir="ltr">{fmtBytes(p.pinned_local_bytes)}</strong></span>
                  <span>{t('p3.cloudHydrated')}: <strong className="font-mono" dir="ltr">{fmtBytes(p.hydrated_cache_bytes)}</strong></span>
                  <span>{t('p3.cloudOnlineOnly')}: <strong className="font-mono" dir="ltr">{fmtBytes(p.online_only_logical_bytes)}</strong></span>
                </div>
              </div>
            );
          })}
        </div>
      )}
      {preview && (
        <div className="mt-3 rounded-xl border border-blue-200 bg-blue-50/60 p-3 text-xs space-y-2">
          <div className="font-semibold text-blue-900 flex flex-wrap items-center gap-2">
            <span>{preview.dry_run ? t('p3.cloudDryRunReady') : t('p3.cloudDone')}</span>
            <span className="font-mono text-xs">{preview.affected_count}</span>
            <span className="font-mono text-xs" dir="ltr">{fmtBytes(preview.estimated_reclaim_bytes)}</span>
          </div>
          {preview.command_preview && (
            <div className="flex flex-wrap items-center gap-2 min-w-0">
              <code className="rounded bg-slate-900 px-2 py-1 font-mono text-[10px] text-slate-100 break-all min-w-0 flex-1" dir="ltr">{preview.command_preview}</code>
              <CopyCmdButton cmd={preview.command_preview} />
            </div>
          )}
          {preview.dry_run && preview.paths?.length > 0 && (
            <button type="button" onClick={() => dehydrate(preview.paths, false)} disabled={loading} className="rounded-lg bg-blue-600 px-3 py-1.5 text-[11px] font-semibold text-white hover:bg-blue-700 cursor-pointer">
              {t('p3.cloudConfirmBtn')}
            </button>
          )}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #112 FORENSICS (LOGS & MAGIC MISMATCH) ==================== */
export function ForensicsCard({ onInspectPath }: { onInspectPath: (p: string) => void }) {
  const { t } = useI18n();
  const [data, setData] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = async () => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/scanner/forensics');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.forensicsTitle')}
      subtitle={t('p3.forensicsSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
          <Search className="h-3.5 w-3.5" aria-hidden="true" />
          {t('p3.scanBtn')}
        </button>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {data && (
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3 text-xs">
          <div className="space-y-1.5">
            <div className="font-semibold text-slate-800">{t('p3.runawayLogs')} ({data.runaway_logs?.length || 0})</div>
            {(data.runaway_logs || []).slice(0, 10).map((r: any) => (
              <button key={r.path} type="button" onClick={() => onInspectPath(r.path)} className="w-full flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-100 bg-slate-50/60 px-2.5 py-1.5 text-start hover:bg-blue-50/50 cursor-pointer min-w-0">
                <span className="font-mono text-[11px] truncate min-w-0 flex-1" dir="ltr">{r.path}</span>
                <Badge tone="amber"><span dir="ltr">{fmtBytes(r.size_bytes)}</span></Badge>
              </button>
            ))}
          </div>
          <div className="space-y-1.5">
            <div className="font-semibold text-slate-800">{t('p3.magicMismatch')} ({data.magic_mismatches?.length || 0})</div>
            {(data.magic_mismatches || []).slice(0, 10).map((m: any) => (
              <button key={m.path} type="button" onClick={() => onInspectPath(m.path)} className="w-full flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-100 bg-slate-50/60 px-2.5 py-1.5 text-start hover:bg-blue-50/50 cursor-pointer min-w-0">
                <span className="font-mono text-[11px] truncate min-w-0 flex-1" dir="ltr">{m.path}</span>
                <Badge tone="coral"><span dir="ltr">{m.declared_ext} ≠ {m.detected_magic}</span></Badge>
              </button>
            ))}
          </div>
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #111 ARCHIVE PEEK (INSPECTOR DRAWER) ==================== */
export const ARCHIVE_EXT_RE = /\.(zip|tar|tgz|tar\.gz|7z|iso)$/i;

export function ArchivePeekSection({ path }: { path: string }) {
  const { t } = useI18n();
  const [data, setData] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const peek = async () => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/scanner/archive-peek', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="rounded-xl border border-slate-200 bg-slate-50/70 p-3 space-y-2 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1.5 font-semibold text-slate-800">
          <FileArchive className="h-3.5 w-3.5 text-violet-600 shrink-0" aria-hidden="true" />
          {t('p3.archivePeekTitle')}
        </span>
        <button type="button" onClick={peek} disabled={loading} className="rounded-lg border border-violet-200 bg-white px-2.5 py-1 text-[11px] font-semibold text-violet-700 hover:bg-violet-50 cursor-pointer">
          {loading ? t('globalFiles.loading') : t('p3.archivePeekBtn')}
        </button>
      </div>
      {error && <div role="alert" className="text-rose-700">{error}</div>}
      {data && (
        <div className="space-y-1.5">
          <div className="flex flex-wrap gap-2">
            <Badge tone="violet">{data.format}</Badge>
            <Badge tone="neutral">{data.entry_count} entries</Badge>
            <Badge tone="blue"><span dir="ltr">{fmtBytes(data.compressed_bytes)} → {fmtBytes(data.uncompressed_bytes)}</span></Badge>
            {data.suspicious_ratio && <Badge tone="coral">{t('p3.zipBombWarning')}</Badge>}
          </div>
          {data.duplicate_unpacked_dir && (
            <div className="text-[11px] text-amber-800 break-all" dir="ltr">
              {t('p3.unpackedDuplicate')}: {data.duplicate_unpacked_dir}
            </div>
          )}
          <ul className="max-h-32 overflow-y-auto space-y-0.5 font-mono text-[10px] text-slate-700">
            {(data.top_entries || []).slice(0, 15).map((e: any, i: number) => (
              <li key={i} className="flex justify-between gap-2 min-w-0">
                <span className="truncate min-w-0" dir="ltr">{e.name}</span>
                <span className="shrink-0" dir="ltr">{fmtBytes(e.uncompressed_bytes)}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

/* ==================== #108 NEAR-DUPLICATES TAB ==================== */
export function NearDuplicatesTab({
  onRequestRecycle,
}: {
  onRequestRecycle: (paths: string[]) => void;
}) {
  const { t } = useI18n();
  const [data, setData] = useState<{ doc_groups: any[]; audio_groups: any[] } | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const scan = async () => {
    setLoading(true); setError(null); setSelected(new Set());
    try {
      const res = await apiFetch('/api/duplicates/near-scan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({}),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setData({ doc_groups: json.doc_groups || [], audio_groups: json.audio_groups || [] });
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  const toggle = (path: string, groupItems: any[]) => {
    const next = new Set(selected);
    if (next.has(path)) {
      next.delete(path);
    } else {
      // Safety invariant: always keep at least 1 item unselected per group.
      const remaining = groupItems.filter((it) => it.path !== path && !next.has(it.path));
      if (remaining.length > 0) next.add(path);
    }
    setSelected(next);
  };

  return (
    <BentoCard
      title={t('p3.nearDupTitle')}
      subtitle={t('p3.nearDupSub')}
      action={
        <div className="flex flex-wrap items-center gap-2">
          {selected.size > 0 && (
            <button type="button" onClick={() => onRequestRecycle(Array.from(selected))} className="inline-flex items-center gap-1 rounded-xl bg-rose-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer">
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
              {t('duplicates.moveSelected', { count: selected.size })}
            </button>
          )}
          <button type="button" onClick={scan} disabled={loading} className="inline-flex items-center gap-1 rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer">
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
            {t('p3.nearDupScanBtn')}
          </button>
        </div>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {!data && !error && <p className="text-xs text-slate-500">{t('p3.nearDupHint')}</p>}
      {data && (
        <div className="space-y-4 text-xs">
          {[
            { title: t('p3.nearDupDocs'), groups: data.doc_groups, kind: 'doc' },
            { title: t('p3.nearDupAudio'), groups: data.audio_groups, kind: 'audio' },
          ].map((sec) => (
            <div key={sec.kind} className="space-y-2">
              <div className="font-semibold text-slate-800">{sec.title} ({sec.groups.length})</div>
              {sec.groups.map((g: any) => (
                <div key={g.group_id} className="rounded-xl border border-slate-200 bg-slate-50/60 p-3 space-y-1.5">
                  {(g.items || []).map((it: any) => {
                    const checked = selected.has(it.path);
                    return (
                      <label key={it.path} className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-white border border-slate-100 px-2.5 py-1.5 min-w-0 cursor-pointer">
                        <div className="flex items-center gap-2 min-w-0 flex-1">
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={!!it.recommended_keep}
                            onChange={() => toggle(it.path, g.items || [])}
                            className="h-4 w-4 rounded accent-rose-600 shrink-0"
                          />
                          <span className="font-mono text-[11px] truncate min-w-0" dir="ltr">{it.path}</span>
                          {it.recommended_keep && <Badge tone="blue">{t('duplicates.recommendedKeep')}</Badge>}
                        </div>
                        <div className="flex flex-wrap items-center gap-2 shrink-0 font-mono text-[10px] text-slate-600" dir="ltr">
                          {sec.kind === 'audio' ? (
                            <>
                              <span>{it.format}</span>
                              <span>{it.bitrate_kbps} kbps</span>
                              <span>{it.sample_rate_hz} Hz</span>
                            </>
                          ) : (it.page_count ? <span>{it.page_count}p</span> : null)}
                          <span>{fmtBytes(it.size_bytes)}</span>
                        </div>
                      </label>
                    );
                  })}
                </div>
              ))}
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #153 PHOTO / EXIF SIDE-BY-SIDE MODAL ==================== */
export function PhotoCompareModal({
  paths,
  onClose,
  onRequestRecycle,
}: {
  paths: string[] | null;
  onClose: () => void;
  onRequestRecycle: (paths: string[]) => void;
}) {
  const { t } = useI18n();
  const dialogRef = useRef<HTMLDivElement>(null);
  const [exifMap, setExifMap] = useState<Record<string, any>>({});
  const [thumbUrls, setThumbUrls] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  useModalFocusTrap(!!paths?.length, dialogRef, onClose);

  useEffect(() => {
    if (!paths || paths.length === 0) return;
    setExifMap({}); setThumbUrls({}); setError(null);
    const abort = new AbortController();
    const createdUrls: string[] = [];
    const limited = paths.slice(0, 4);
    void (async () => {
      try {
        const res = await apiFetch('/api/preview/exif', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ paths: limited }),
          signal: abort.signal,
        });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const json = await res.json();
        if (abort.signal.aborted) return;
        const map: Record<string, any> = {};
        for (const it of json?.items || []) map[it.path] = it;
        setExifMap(map);
      } catch (e: any) {
        if (!abort.signal.aborted) setError(e?.message || t('p3.unavailable'));
      }
    })();
    void Promise.all(
      limited.map(async (p) => {
        try {
          const res = await apiFetch(`/api/preview/thumb?path=${encodeURIComponent(p)}`, {
            signal: abort.signal,
          });
          if (!res.ok || abort.signal.aborted) return;
          const blob = await res.blob();
          if (abort.signal.aborted || typeof URL.createObjectURL !== 'function') return;
          const url = URL.createObjectURL(blob);
          createdUrls.push(url);
          setThumbUrls((prev) => ({ ...prev, [p]: url }));
        } catch {
          // Graceful fallback when thumbnail is unavailable
        }
      }),
    );
    return () => {
      abort.abort();
      for (const u of createdUrls) {
        if (typeof URL.revokeObjectURL === 'function') URL.revokeObjectURL(u);
      }
    };
  }, [paths, t]);

  if (!paths || paths.length === 0) return null;

  return (
    <div role="dialog" aria-modal="true" aria-labelledby="p3-photo-cmp-title" className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4" onClick={onClose}>
      <div ref={dialogRef} tabIndex={-1} onClick={(e) => e.stopPropagation()} className="w-full max-w-4xl max-h-[88vh] overflow-y-auto rounded-2xl border border-slate-200 bg-white shadow-2xl p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="p3-photo-cmp-title" className="text-sm font-bold text-slate-900">{t('p3.photoCompareTitle')}</h2>
          <button type="button" onClick={onClose} aria-label={t('a11y.closeDialog')} className="rounded-xl p-1.5 text-slate-500 hover:bg-slate-100 cursor-pointer">
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>
        {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
          {paths.slice(0, 4).map((p) => {
            const ex = exifMap[p];
            return (
              <div key={p} className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-2 text-xs min-w-0">
                {thumbUrls[p] ? (
                  <img
                    src={thumbUrls[p]}
                    alt={p}
                    className="h-44 w-full object-contain rounded-lg bg-slate-100"
                  />
                ) : (
                  <div className="h-44 w-full rounded-lg bg-slate-100 flex items-center justify-center text-[11px] text-slate-400">
                    {t('p3.unavailable')}
                  </div>
                )}
                <div className="font-mono text-[10px] text-slate-700 break-all" dir="ltr">{p}</div>
                {ex && (
                  <div className="grid grid-cols-2 gap-1 text-[11px] text-slate-600">
                    <span>{ex.width} × {ex.height}</span>
                    <span className="font-mono" dir="ltr">{fmtBytes(ex.size_bytes)}</span>
                    {ex.camera_model && <span>{ex.camera_make} {ex.camera_model}</span>}
                    {ex.date_taken && <span dir="ltr">{ex.date_taken}</span>}
                  </div>
                )}
                <button type="button" onClick={() => onRequestRecycle([p])} className="inline-flex items-center gap-1 rounded-lg border border-rose-200 bg-rose-50 px-2.5 py-1 text-[11px] font-semibold text-rose-700 hover:bg-rose-100 cursor-pointer">
                  <Trash2 className="h-3 w-3" aria-hidden="true" />
                  {t('common.moveToRecycleBin')}
                </button>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}

/* ==================== #130 WINDOWS INSTALLER AUDIT ==================== */
export function InstallerAuditCard() {
  const { t } = useI18n();
  const [data, setData] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = async () => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/windows/installer-audit');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.installerAuditTitle')}
      subtitle={t('p3.installerAuditSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer">
          {t('p3.analyzeBtn')}
        </button>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {data && (
        <div className="space-y-2 text-xs">
          <div className="flex flex-wrap gap-3">
            <span>{t('p3.referencedLabel')}: <strong>{data.referenced_count}</strong> ({fmtBytes(data.referenced_bytes)})</span>
            <span>{t('p3.orphanedLabel')}: <strong className="text-amber-700">{data.orphaned_count}</strong> ({fmtBytes(data.orphaned_bytes)})</span>
          </div>
          {(data.orphans || []).slice(0, 8).map((o: any) => (
            <div key={o.path} className="flex flex-wrap justify-between gap-2 rounded-lg bg-slate-50 border border-slate-100 px-2.5 py-1 min-w-0">
              <span className="font-mono text-[10px] truncate min-w-0 flex-1" dir="ltr">{o.path}</span>
              <span className="font-mono text-[10px] shrink-0" dir="ltr">{fmtBytes(o.size_bytes)}</span>
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #137 COMPONENT STORE (WINSXS) ==================== */
export function ComponentStoreCard() {
  const { t } = useI18n();
  const [data, setData] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = async (runDism: boolean) => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/windows/component-store', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ run_dism: runDism }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.componentStoreTitle')}
      subtitle={t('p3.componentStoreSub')}
      action={
        <div className="flex flex-wrap items-center gap-2">
          <button type="button" onClick={() => load(false)} disabled={loading} className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
            {t('p3.quickCheckBtn')}
          </button>
          <button type="button" onClick={() => load(true)} disabled={loading} className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer">
            {t('p3.runDismBtn')}
          </button>
        </div>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {data && (
        <div className="space-y-2.5 text-xs">
          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2">
            <div className="rounded-lg bg-slate-50 p-2"><div className="text-[10px] text-slate-500">hiberfil.sys</div><div className="font-mono font-bold" dir="ltr">{fmtBytes(data.hiberfil_bytes)}</div></div>
            <div className="rounded-lg bg-slate-50 p-2"><div className="text-[10px] text-slate-500">pagefile.sys</div><div className="font-mono font-bold" dir="ltr">{fmtBytes(data.pagefile_bytes)}</div></div>
            <div className="rounded-lg bg-slate-50 p-2"><div className="text-[10px] text-slate-500">WinSxS</div><div className="font-mono font-bold" dir="ltr">{data.winsxs_actual_bytes != null ? fmtBytes(data.winsxs_actual_bytes) : '—'}</div></div>
            <div className="rounded-lg bg-slate-50 p-2"><div className="text-[10px] text-slate-500">{t('p3.reclaimableLabel')}</div><div className="font-mono font-bold text-blue-700" dir="ltr">{data.winsxs_reclaimable_bytes != null ? fmtBytes(data.winsxs_reclaimable_bytes) : '—'}</div></div>
          </div>
          {data.dism_note && <p className="text-[11px] text-slate-600">{data.dism_note}</p>}
          {(data.guided_commands || []).map((cmd: string) => (
            <div key={cmd} className="flex flex-wrap items-center gap-2 min-w-0">
              <code className="rounded bg-slate-900 px-2 py-1 font-mono text-[10px] text-slate-100 break-all min-w-0 flex-1" dir="ltr">{cmd}</code>
              <CopyCmdButton cmd={cmd} />
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #131 SUPERSEDED INSTALLERS ==================== */
export function SupersededInstallersCard({ onRequestRecycle }: { onRequestRecycle: (paths: string[]) => void }) {
  const { t } = useI18n();
  const [groups, setGroups] = useState<any[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = async () => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/cleaners/superseded-installers');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setGroups(Array.isArray(json?.groups) ? json.groups : []);
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.supersededTitle')}
      subtitle={t('p3.supersededSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
          {t('p3.scanBtn')}
        </button>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700">{error}</div>}
      {groups !== null && groups.length === 0 && <p className="text-xs text-slate-500">{t('p3.supersededEmpty')}</p>}
      {groups !== null && groups.length > 0 && (
        <div className="space-y-2.5 text-xs">
          {groups.map((g) => (
            <div key={g.stem} className="rounded-xl border border-slate-200 bg-slate-50/50 p-3 space-y-1.5">
              <div className="font-semibold text-slate-900">{g.stem} {g.installed_version && <Badge tone="blue">{g.installed_version}</Badge>}</div>
              {(g.items || []).map((it: any) => (
                <div key={it.path} className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-white border border-slate-100 px-2.5 py-1.5 min-w-0">
                  <div className="min-w-0 flex-1">
                    <span className="font-mono text-[11px] truncate block" dir="ltr">{it.path}</span>
                    <div className="flex items-center gap-2 text-[10px] text-slate-500" dir="ltr">
                      <span>v{it.version}</span>
                      <span>{fmtBytes(it.size_bytes)}</span>
                    </div>
                  </div>
                  {it.recommended_keep ? (
                    <Badge tone="blue">{t('duplicates.recommendedKeep')}</Badge>
                  ) : (
                    <button type="button" onClick={() => onRequestRecycle([it.path])} className="inline-flex items-center gap-1 rounded-lg border border-rose-200 bg-rose-50 px-2 py-1 text-[10px] font-semibold text-rose-700 hover:bg-rose-100 cursor-pointer shrink-0">
                      <Trash2 className="h-3 w-3" aria-hidden="true" />
                      {t('common.moveToRecycleBin')}
                    </button>
                  )}
                </div>
              ))}
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #136 BOOT TIMELINE ==================== */
export function BootTimelineCard() {
  const { t } = useI18n();
  const [data, setData] = useState<any>(null);
  const [loading, setLoading] = useState(false);

  const load = async () => {
    setLoading(true);
    try {
      const res = await apiFetch('/api/startup/boot-timeline');
      if (res.ok) setData(await res.json());
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      className="lg:col-span-12"
      title={t('p3.bootTimelineTitle')}
      subtitle={t('p3.bootTimelineSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
          {t('p3.loadBtn')}
        </button>
      }
    >
      {data && (
        <div className="space-y-3 text-xs">
          <div className="flex flex-wrap gap-1.5 items-end h-16">
            {(data.boots || []).slice(-20).map((b: any, i: number) => {
              const maxMs = Math.max(1000, ...(data.boots || []).map((x: any) => Number(x.total_ms) || 0));
              const pct = Math.max(8, Math.round(((Number(b.total_ms) || 0) / maxMs) * 100));
              return (
                <div key={i} title={`${fmtTime(b.timestamp)}: ${(b.total_ms / 1000).toFixed(1)}s`} className="flex-1 min-w-[8px] rounded-t bg-blue-500/80" style={{ height: `${pct}%` }} />
              );
            })}
          </div>
          {(data.degraders || []).length > 0 && (
            <div className="space-y-1">
              {data.degraders.slice(0, 6).map((d: any, i: number) => (
                <div key={i} className="flex flex-wrap justify-between gap-2 rounded-lg bg-amber-50/70 border border-amber-200 px-2.5 py-1">
                  <span className="font-semibold text-slate-800">{d.friendly_name || d.name}</span>
                  <Badge tone="amber"><span dir="ltr">+{d.degradation_ms} ms (ID {d.event_id})</span></Badge>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #134 AUTORUNS AUDIT ==================== */
export function AutorunsAuditCard() {
  const { t } = useI18n();
  const [entries, setEntries] = useState<any[] | null>(null);
  const [loading, setLoading] = useState(false);

  const load = async () => {
    setLoading(true);
    try {
      const res = await apiFetch('/api/system/autoruns-audit');
      if (res.ok) {
        const json = await res.json();
        setEntries(Array.isArray(json?.entries) ? json.entries : []);
      }
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.autorunsTitle')}
      subtitle={t('p3.autorunsSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer">
          {t('p3.scanBtn')}
        </button>
      }
    >
      {entries && (
        <div className="max-h-60 overflow-y-auto space-y-1.5 text-xs">
          {entries.slice(0, 40).map((e, i) => (
            <div key={i} className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-100 bg-slate-50/60 px-2.5 py-1.5 min-w-0">
              <div className="min-w-0 flex-1">
                <span className="font-semibold text-slate-900">{e.name}</span>{' '}
                <span className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{e.binary_path}</span>
              </div>
              <div className="flex flex-wrap gap-1 shrink-0">
                <Badge tone="neutral">{e.category}</Badge>
                {!e.exists && <Badge tone="coral">{t('p3.missingBinary')}</Badge>}
                {e.exists && <Badge tone={e.authenticode_trusted ? 'blue' : 'amber'}>{e.authenticode_trusted ? t('p3.signedBadge') : t('p3.unsignedBadge')}</Badge>}
              </div>
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #135 SMART / NVME HEALTH ==================== */
export function SmartNvmeCard() {
  const { t } = useI18n();
  const [drives, setDrives] = useState<any[] | null>(null);
  const [loading, setLoading] = useState(false);

  const load = async () => {
    setLoading(true);
    try {
      const res = await apiFetch('/api/hardware/smart');
      if (res.ok) {
        const json = await res.json();
        setDrives(Array.isArray(json?.drives) ? json.drives : []);
      }
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.smartTitle')}
      subtitle={t('p3.smartSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
          <HardDrive className="h-3.5 w-3.5" aria-hidden="true" />
          {t('p3.loadBtn')}
        </button>
      }
    >
      {drives && (
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3 text-xs">
          {drives.map((d, i) => (
            <div key={i} className={`rounded-xl border p-3 space-y-1 ${d.backup_soon_alert ? 'border-rose-300 bg-rose-50/60' : 'border-slate-100 bg-slate-50/60'}`}>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-semibold text-slate-900" dir="ltr">{d.model || d.device}</span>
                <Badge tone={d.backup_soon_alert ? 'coral' : d.available ? 'blue' : 'neutral'}>
                  {d.backup_soon_alert ? t('p3.backupSoonAlert') : d.available ? d.protocol : t('p3.unavailable')}
                </Badge>
              </div>
              {d.available ? (
                <div className="grid grid-cols-2 gap-1 text-[11px] text-slate-600">
                  <span>{t('hardware.temp')} <strong dir="ltr">{d.temperature_c ?? '—'}°C</strong></span>
                  <span>{t('hardware.wear')} <strong dir="ltr">{d.wear_used_pct ?? '—'}%</strong></span>
                  <span>{t('p3.spareLabel')} <strong dir="ltr">{d.available_spare_pct ?? '—'}%</strong></span>
                  <span>{t('p3.tbwLabel')} <strong dir="ltr">{d.tbw_bytes != null ? fmtBytes(d.tbw_bytes) : '—'}</strong></span>
                </div>
              ) : (
                <p className="text-[11px] text-slate-500">{d.unavailable_reason || t('common.adminRequired')}</p>
              )}
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #138 BATTERY HEALTH ==================== */
export function BatteryHealthCard() {
  const { t } = useI18n();
  const [data, setData] = useState<any>(null);
  const [loading, setLoading] = useState(false);

  const load = async () => {
    setLoading(true);
    try {
      const res = await apiFetch('/api/hardware/battery');
      if (res.ok) setData(await res.json());
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.batteryTitle')}
      subtitle={t('p3.batterySub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer">
          <Battery className="h-3.5 w-3.5" aria-hidden="true" />
          {t('p3.loadBtn')}
        </button>
      }
    >
      {data && (
        data.ac_only_desktop || !data.has_battery ? (
          <p className="text-xs text-slate-600">{t('p3.batteryAcOnly')}</p>
        ) : (
          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5 text-xs">
            <div className="rounded-lg bg-slate-50 p-2"><div className="text-[10px] text-slate-500">{t('p3.chargeLabel')}</div><div className="font-mono font-bold" dir="ltr">{data.charge_pct ?? '—'}%</div></div>
            <div className="rounded-lg bg-slate-50 p-2"><div className="text-[10px] text-slate-500">{t('hardware.batteryHealth')}</div><div className="font-mono font-bold text-blue-700" dir="ltr">{data.health_pct != null ? `${data.health_pct.toFixed(1)}%` : '—'}</div></div>
            <div className="rounded-lg bg-slate-50 p-2"><div className="text-[10px] text-slate-500">{t('p3.wearPctLabel')}</div><div className="font-mono font-bold text-amber-700" dir="ltr">{data.wear_pct != null ? `${data.wear_pct.toFixed(1)}%` : '—'}</div></div>
            <div className="rounded-lg bg-slate-50 p-2"><div className="text-[10px] text-slate-500">{t('p3.cyclesLabel')}</div><div className="font-mono font-bold" dir="ltr">{data.cycle_count ?? '—'}</div></div>
          </div>
        )
      )}
    </BentoCard>
  );
}

/* ==================== #140 APPX / UWP PACKAGES ==================== */
export function AppxPackagesCard() {
  const { t } = useI18n();
  const [packages, setPackages] = useState<any[] | null>(null);
  const [loading, setLoading] = useState(false);

  const load = async () => {
    setLoading(true);
    try {
      const res = await apiFetch('/api/system/appx-packages');
      if (res.ok) {
        const json = await res.json();
        setPackages(Array.isArray(json?.packages) ? json.packages : []);
      }
    } finally {
      setLoading(false);
    }
  };

  return (
    <BentoCard
      title={t('p3.appxTitle')}
      subtitle={t('p3.appxSub')}
      action={
        <button type="button" onClick={load} disabled={loading} className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer">
          <Cpu className="h-3.5 w-3.5" aria-hidden="true" />
          {t('p3.loadBtn')}
        </button>
      }
    >
      {packages && (
        <div className="max-h-60 overflow-y-auto space-y-1.5 text-xs">
          {packages.map((p) => (
            <div key={p.package_full_name} className="rounded-lg border border-slate-100 bg-slate-50/60 p-2.5 space-y-1">
              <div className="flex flex-wrap items-center justify-between gap-2 min-w-0">
                <span className="font-semibold text-slate-900">{p.name}</span>
                <div className="flex items-center gap-2 font-mono text-[10px] text-slate-500" dir="ltr">
                  <span>{p.version}</span>
                  <span>{fmtBytes(p.size_bytes)}</span>
                </div>
              </div>
              {p.removal_preview_cmd && (
                <div className="flex flex-wrap items-center gap-2 min-w-0">
                  <code className="rounded bg-slate-900 px-2 py-0.5 font-mono text-[10px] text-slate-100 break-all min-w-0 flex-1" dir="ltr">{p.removal_preview_cmd}</code>
                  <CopyCmdButton cmd={p.removal_preview_cmd} />
                </div>
              )}
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

export { AlertTriangle, Eye, openLocalFolder };
