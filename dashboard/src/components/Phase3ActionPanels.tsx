import React, { useCallback, useEffect, useState } from 'react';
import {
  AlertTriangle, Archive, CheckCircle2, Gamepad2, RefreshCw, RotateCcw, ShieldCheck, Trash2,
} from 'lucide-react';
import { apiFetch } from '../api';
import { formatActionableError, useI18n } from '../i18n';
import { ToastVariant, fmtTime } from '../types';
import { Badge, BentoCard } from './UiPrimitives';

function fmtBytes(bytes?: number | null): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  if (bytes >= 1_073_741_824) return `${(bytes / 1_073_741_824).toFixed(2)} GB`;
  if (bytes >= 1_048_576) return `${(bytes / 1_048_576).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${bytes} B`;
}

/* ==================== #105 TWO-PHASE COLD ARCHIVE ==================== */
export function ColdArchivePanel({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [sourcesText, setSourcesText] = useState('');
  const [destRoot, setDestRoot] = useState('');
  const [ticket, setTicket] = useState<any>(null);
  const [recycled, setRecycled] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const runCopyVerify = async () => {
    const sources = sourcesText.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
    if (!sources.length || !destRoot.trim()) return;
    setBusy(true); setError(null); setTicket(null); setRecycled(false);
    try {
      const res = await apiFetch('/api/archive/copy-verify', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ sources, destination_root: destRoot.trim() }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setTicket(json);
      onToast?.(t('p3.archiveVerifiedToast'), 'success');
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  const runRecycleSource = async () => {
    if (!ticket?.archive_ticket_id) return;
    setBusy(true); setError(null);
    try {
      const res = await apiFetch('/api/archive/recycle-source', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ archive_ticket_id: ticket.archive_ticket_id, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setRecycled(true);
      onToast?.(t('p3.archiveRecycledToast'), 'success');
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <BentoCard title={t('p3.coldArchiveTitle')}>
      <div className="space-y-3 text-xs">
        <textarea
          rows={2}
          value={sourcesText}
          onChange={(e) => { setSourcesText(e.target.value); setTicket(null); }}
          aria-label={t('p3.archiveSourcesAria')}
          placeholder={t('p3.archiveSourcesPlaceholder')}
          className="w-full rounded-lg border border-slate-200 bg-white px-3 py-2 font-mono text-[11px]"
          dir="ltr"
        />
        <div className="flex flex-wrap gap-2 min-w-0">
          <input
            type="text"
            value={destRoot}
            onChange={(e) => { setDestRoot(e.target.value); setTicket(null); }}
            aria-label={t('p3.archiveDestAria')}
            placeholder="E:\Archive"
            className="flex-1 min-w-[180px] rounded-lg border border-slate-200 bg-white px-3 py-2 font-mono text-[11px]"
            dir="ltr"
          />
          <button
            type="button"
            disabled={busy || !sourcesText.trim() || !destRoot.trim()}
            onClick={runCopyVerify}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3.5 py-2 font-medium disabled:opacity-50 cursor-pointer shrink-0 ${
              ticket
                ? 'border border-slate-300 bg-white text-slate-700 hover:bg-slate-50'
                : 'bg-[#1D4ED8] text-white hover:bg-blue-800'
            }`}
          >
            <Archive className="h-3.5 w-3.5" aria-hidden="true" />
            {t('p3.copyVerifyBtn')}
          </button>
        </div>
        {error && (
          <div role="alert" className="flex items-center gap-1.5 text-rose-700">
            <AlertTriangle className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            {error}
          </div>
        )}
        {ticket && (
          <div className="border-t border-[#E6E4DF] pt-3 space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="inline-flex items-center gap-1.5 font-medium text-slate-900">
                <CheckCircle2 className="h-4 w-4 text-blue-700 shrink-0" aria-hidden="true" />
                {t('p3.archiveTicketReady', { count: ticket.verified_files, size: fmtBytes(ticket.verified_bytes) })}
              </span>
              {!recycled && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={runRecycleSource}
                  className="inline-flex items-center gap-1 rounded-lg bg-[#1D4ED8] px-3 py-1.5 font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer shrink-0"
                >
                  <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('p3.recycleSourceBtn')}
                </button>
              )}
            </div>
            {ticket.manifest_path && (
              <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">
                {ticket.manifest_path}
              </div>
            )}
            {recycled && <span className="text-xs font-medium text-blue-700">{t('p3.archiveRecycledBadge')}</span>}
          </div>
        )}
      </div>
    </BentoCard>
  );
}

/* ==================== #124 PER-GAME LZX COMPRESSION ==================== */
export function GameCompressPanel({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { lang, t } = useI18n();
  const [games, setGames] = useState<any[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [busyDir, setBusyDir] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [algo, setAlgo] = useState<'XPRESS4K' | 'XPRESS8K' | 'XPRESS16K' | 'LZX'>('LZX');
  const [entropyByDir, setEntropyByDir] = useState<Record<string, { bits: number; ratio: number; rec: string }>>({});
  const [limit, setLimit] = useState(20);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/gaming/libraries');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setGames(Array.isArray(json?.games) ? json.games : []);
    } catch (e: any) {
      setError(formatActionableError(e, t('p3.unavailable'), lang));
    } finally {
      setLoading(false);
    }
  }, [t, lang]);

  useEffect(() => { void load(); }, [load]);

  const run = async (installDir: string, undo: boolean) => {
    setBusyDir(installDir); setError(null);
    try {
      const res = await apiFetch('/api/phase5/compress/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          path: installDir,
          algorithm: algo,
          is_game: true,
          undo,
          confirmed: true,
        }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      onToast?.(t(undo ? 'compress.toastRestored' : 'compress.toastCompressed'), 'success');
      await load();
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setBusyDir(null);
    }
  };

  const checkEntropy = async (installDir: string) => {
    try {
      const res = await apiFetch('/api/phase5/compress/entropy-preview', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: installDir, algorithm: algo }),
      });
      if (!res.ok) return;
      const ent = await res.json();
      if (typeof ent.entropy_bits_per_byte === 'number') {
        setEntropyByDir((prev) => ({
          ...prev,
          [installDir]: {
            bits: ent.entropy_bits_per_byte,
            ratio: Number(ent.predicted_ratio || 1),
            rec: String(ent.recommended_algo || algo),
          },
        }));
      }
    } catch { /* ignore */ }
  };

  const list = games || [];

  return (
    <BentoCard
      title={t('p3.gamesTitle')}
      action={
        <div className="flex flex-wrap items-center gap-2">
          <select
            aria-label={t('p5.algoLabel')}
            value={algo}
            onChange={(e) => setAlgo(e.target.value as any)}
            className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-mono"
            dir="ltr"
          >
            <option value="XPRESS4K">XPRESS4K</option>
            <option value="XPRESS8K">XPRESS8K</option>
            <option value="XPRESS16K">XPRESS16K</option>
            <option value="LZX">LZX</option>
          </select>
          <button
            type="button"
            onClick={load}
            className="inline-flex items-center gap-1 rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
            {t('p3.refreshBtn')}
          </button>
        </div>
      }
    >
      {error && <div role="alert" className="text-xs text-rose-700 mb-2">{error}</div>}
      {games === null && loading && !error && (
        <div role="status" aria-label={t('p5.loading')} className="divide-y divide-[#E6E4DF]">
          {[72, 58].map((w) => (
            <div key={w} className="atlas-skeleton flex items-center justify-between gap-3 py-3" aria-hidden="true">
              <div className="flex-1 space-y-1.5">
                <div className="h-3 rounded bg-slate-200 w-1/3" />
                <div className="h-2.5 rounded bg-slate-100" style={{ width: `${w}%` }} />
              </div>
              <div className="h-7 w-20 rounded-lg bg-slate-200 shrink-0" />
            </div>
          ))}
        </div>
      )}
      {games !== null && list.length === 0 && <p className="text-xs text-slate-500">{t('p3.gamesEmpty')}</p>}
      <div className="divide-y divide-[#E6E4DF] text-xs">
        {list.slice(0, limit).map((g) => (
          <div key={g.id} className="py-3 flex flex-wrap items-center justify-between gap-3 min-w-0">
            <div className="min-w-0 flex-1 space-y-0.5">
              <div className="flex flex-wrap items-center gap-2">
                <Gamepad2 className="h-3.5 w-3.5 text-slate-500 shrink-0" aria-hidden="true" />
                <span className="font-medium text-slate-900">{g.name}</span>
                <span className="text-[11px] text-slate-500">{g.launcher}</span>
                <span className="font-mono text-[11px] text-blue-700 tabular-nums" dir="ltr">
                  {t('p3.gamesEstSave', { size: fmtBytes(g.estimated_lzx_saved_bytes) })}
                </span>
                {entropyByDir[g.install_dir] && (
                  <span className="font-mono text-[11px] text-slate-600 tabular-nums" dir="ltr">
                    {t('p5.entropyBadge', {
                      bits: entropyByDir[g.install_dir].bits.toFixed(2),
                      ratio: entropyByDir[g.install_dir].ratio.toFixed(2),
                      algo: entropyByDir[g.install_dir].rec,
                    })}
                  </span>
                )}
              </div>
              <div className="font-mono text-[11px] text-slate-500 truncate" dir="ltr">{g.install_dir}</div>
              {Array.isArray(g.excluded_anticheat_dirs) && g.excluded_anticheat_dirs.length > 0 && (
                <div className="text-[11px] text-amber-800">
                  {t('p3.anticheatSkipped', { count: g.excluded_anticheat_dirs.length })}
                </div>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={() => void checkEntropy(g.install_dir)}
                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                {t('p5.entropyCheckBtn')}
              </button>
              <button
                type="button"
                disabled={busyDir === g.install_dir}
                onClick={() => run(g.install_dir, false)}
                className="rounded-lg border border-blue-300 bg-blue-50 px-2.5 py-1.5 text-[11px] font-medium text-blue-800 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
              >
                {t('compress.executeBtn')}
              </button>
              <button
                type="button"
                disabled={busyDir === g.install_dir}
                onClick={() => run(g.install_dir, true)}
                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
              >
                {t('compress.undoBtn')}
              </button>
            </div>
          </div>
        ))}
      </div>
      {list.length > limit && (
        <div className="pt-3 border-t border-[#E6E4DF]">
          <button
            type="button"
            onClick={() => setLimit((n) => n + 20)}
            className="text-xs font-medium text-blue-700 hover:underline cursor-pointer"
          >
            {t('duplicates.showMore')} ({limit}/{list.length})
          </button>
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #133 BULK UNINSTALL SNAPSHOT DIFF ==================== */
export function BulkUninstallPanel() {
  const { t } = useI18n();
  const [appNames, setAppNames] = useState('');
  const [snapshotId, setSnapshotId] = useState<string | null>(null);
  const [orphans, setOrphans] = useState<any[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const runSnapshot = async (phase: 'pre' | 'post') => {
    setBusy(true); setError(null);
    try {
      const names = appNames.split(',').map((s) => s.trim()).filter(Boolean);
      const res = await apiFetch('/api/apps/bulk-uninstall/snapshot', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          phase,
          ...(phase === 'post' && snapshotId ? { snapshot_id: snapshotId } : {}),
          app_names: names,
        }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      if (phase === 'pre') {
        setSnapshotId(json.snapshot_id);
        setOrphans(null);
      } else {
        setOrphans(Array.isArray(json.newly_orphaned_paths) ? json.newly_orphaned_paths : []);
      }
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <BentoCard className="lg:col-span-12" title={t('p3.bulkTitle')}>
      <div className="space-y-3 text-xs">
        <div className="flex flex-wrap gap-2 min-w-0">
          <input
            type="text"
            value={appNames}
            onChange={(e) => setAppNames(e.target.value)}
            aria-label={t('p3.bulkAppsAria')}
            placeholder={t('p3.bulkAppsPlaceholder')}
            className="flex-1 min-w-[200px] rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs"
          />
          <button
            type="button"
            disabled={busy}
            onClick={() => runSnapshot('pre')}
            className={`rounded-lg px-3 py-1.5 font-medium cursor-pointer shrink-0 ${
              snapshotId
                ? 'border border-slate-300 bg-white text-slate-700 hover:bg-slate-50'
                : 'border border-blue-300 bg-blue-50 text-blue-800 hover:bg-blue-100'
            }`}
          >
            {t('p3.bulkPreBtn')}
          </button>
          <button
            type="button"
            disabled={busy || !snapshotId}
            title={!snapshotId ? t('p3.bulkPostDisabledHint') : undefined}
            onClick={() => runSnapshot('post')}
            className="rounded-lg bg-[#1D4ED8] px-3 py-1.5 font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer shrink-0"
          >
            {t('p3.bulkPostBtn')}
          </button>
        </div>
        {snapshotId && <Badge tone="blue">{t('p3.bulkSnapshotActive', { id: snapshotId })}</Badge>}
        {error && <div role="alert" className="text-rose-700">{error}</div>}
        {orphans !== null && (
          <div className="divide-y divide-[#E6E4DF]">
            {orphans.length === 0 ? (
              <p className="text-slate-500 py-2">{t('p3.bulkNoOrphans')}</p>
            ) : orphans.map((o) => (
              <div key={o.path} className="flex flex-wrap justify-between gap-2 py-2 min-w-0">
                <span className="font-mono text-[11px] truncate min-w-0 flex-1" dir="ltr">{o.path}</span>
                <span className="flex items-center gap-2 font-mono text-[11px] text-slate-600 shrink-0 tabular-nums" dir="ltr">
                  <span>{o.matched_app}</span>
                  <span className="font-medium text-slate-900">{fmtBytes(o.size_bytes)}</span>
                </span>
              </div>
            ))}
          </div>
        )}
      </div>
    </BentoCard>
  );
}

/* ==================== #151 RECOVERY CENTER ==================== */
export function RecoveryCenterPanel({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [data, setData] = useState<any>(null);
  const [loading, setLoading] = useState(true);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [itemLimit, setItemLimit] = useState(20);

  const load = useCallback(async () => {
    setLoading(true); setError(null);
    try {
      const res = await apiFetch('/api/recovery/overview');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => { void load(); }, [load]);

  const reconcile = async (operationId: string) => {
    setBusyId(operationId); setError(null);
    try {
      const res = await apiFetch('/api/recovery/reconcile-receipt', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ operation_id: operationId, confirmed: true }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      onToast?.(t('p3.reconciledToast'), 'success');
      await load();
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setBusyId(null);
    }
  };

  const items = Array.isArray(data?.items) ? data.items : [];
  const receipts = Array.isArray(data?.active_receipts) ? data.active_receipts : [];

  return (
    <div className="space-y-4">
      <BentoCard
        title={t('p3.recoveryTitle')}
        action={
          <button
            type="button"
            onClick={load}
            disabled={loading}
            className="inline-flex items-center gap-1 rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
            {t('p3.refreshBtn')}
          </button>
        }
      >
        {error && <div role="alert" className="text-xs text-rose-700 mb-2">{error}</div>}
        {data && (
          <div className="space-y-5 text-xs">
            {(data.drives || []).length > 0 && (
              <div className="grid grid-cols-1 sm:grid-cols-3 gap-4 pb-4 border-b border-[#E6E4DF]">
                {(data.drives || []).map((d: any) => (
                  <div key={d.drive} className="space-y-0.5">
                    <div className="font-mono font-semibold text-slate-900" dir="ltr">{d.drive}</div>
                    <div className="font-mono text-sm font-medium text-slate-900 tabular-nums" dir="ltr">
                      {fmtBytes(d.used_bytes)}
                    </div>
                    <div className="text-[11px] text-slate-500">
                      {d.item_count} items{d.max_quota_bytes != null ? ` / ${fmtBytes(d.max_quota_bytes)}` : ''}
                    </div>
                  </div>
                ))}
              </div>
            )}

            {receipts.length > 0 && (
              <div className="space-y-1">
                <div className="font-semibold text-slate-900">
                  {t('p3.activeReceiptsTitle')} ({receipts.length})
                </div>
                <div className="divide-y divide-[#E6E4DF]">
                  {receipts.map((r: any, idx: number) => (
                    <div key={r.operation_id} className="flex flex-wrap items-center justify-between gap-2 py-2.5 min-w-0">
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-mono text-[11px] font-medium text-slate-900" dir="ltr">
                            {r.operation_id}
                          </span>
                          <Badge tone="amber">{r.state}</Badge>
                        </div>
                        <div className="flex flex-wrap items-center gap-3 text-[11px] text-slate-500">
                          <span>{r.operation_kind}</span>
                          <span dir="ltr">{fmtTime(r.updated_at)}</span>
                        </div>
                        {r.error && <div className="text-[11px] text-rose-700">{r.error}</div>}
                      </div>
                      <button
                        type="button"
                        disabled={busyId === r.operation_id}
                        onClick={() => reconcile(r.operation_id)}
                        className={`inline-flex items-center gap-1 rounded-lg px-3 py-1.5 text-[11px] font-medium disabled:opacity-50 cursor-pointer shrink-0 ${
                          idx === 0
                            ? 'bg-[#1D4ED8] text-white hover:bg-blue-800'
                            : 'border border-slate-300 bg-white text-slate-700 hover:bg-slate-50'
                        }`}
                      >
                        <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                        {t('p3.reconcileBtn')}
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            )}

            <div className="space-y-1">
              <div className="font-semibold text-slate-900">
                {t('p3.recycleItemsTitle')} ({items.length})
              </div>
              {items.length === 0 ? (
                <p className="text-slate-500 py-2">{t('p3.noActiveReceipts')}</p>
              ) : (
                <div className="divide-y divide-[#E6E4DF]">
                  {items.slice(0, itemLimit).map((it: any, i: number) => (
                    <div key={`${it.original_path}-${i}`} className="flex flex-wrap items-center justify-between gap-2 py-2 min-w-0">
                      <div className="min-w-0 flex-1">
                        <div className="font-mono text-[11px] text-slate-800 truncate" dir="ltr">
                          {it.original_path || it.name}
                        </div>
                        <div className="text-[11px] text-slate-500" dir="ltr">{fmtTime(it.deleted_at)}</div>
                      </div>
                      <span className="font-mono text-[11px] text-slate-700 tabular-nums shrink-0" dir="ltr">
                        {fmtBytes(it.size_bytes)}
                      </span>
                    </div>
                  ))}
                </div>
              )}
              {items.length > itemLimit && (
                <button
                  type="button"
                  onClick={() => setItemLimit((n) => n + 20)}
                  className="pt-2 text-xs font-medium text-blue-700 hover:underline cursor-pointer"
                >
                  {t('duplicates.showMore')} ({itemLimit}/{items.length})
                </button>
              )}
            </div>
          </div>
        )}
      </BentoCard>
    </div>
  );
}

export { RotateCcw };
