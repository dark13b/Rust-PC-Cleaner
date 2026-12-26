import React, { useCallback, useEffect, useState } from 'react';
import {
  AlertTriangle, CheckCircle2, Database, Download, FileWarning,
  Package, RefreshCw, RotateCcw, ShieldCheck, Smartphone,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { ToastVariant, fmtTime } from '../types';
import { Badge } from './UiPrimitives';
import { CheckmarkDraw, useErrorShake } from './UxPrimitives';

function fmtBytes(bytes?: number | null): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  const sign = bytes < 0 ? '-' : '';
  const abs = Math.abs(bytes);
  if (abs >= 1_073_741_824) return `${sign}${(abs / 1_073_741_824).toFixed(2)} GB`;
  if (abs >= 1_048_576) return `${sign}${(abs / 1_048_576).toFixed(1)} MB`;
  if (abs >= 1024) return `${sign}${(abs / 1024).toFixed(0)} KB`;
  return `${sign}${abs} B`;
}

function downloadJsonFile(obj: unknown, filename: string) {
  const blob = new Blob([JSON.stringify(obj, null, 2)], { type: 'application/json;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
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

/* ==================== 3. BROKEN FILES & BAD EXTENSIONS ==================== */
interface CorruptFileItem {
  path: string;
  name: string;
  size_bytes: number;
  issue_kind: 'corrupt_header' | 'truncated' | 'extension_mismatch';
  claimed_ext: string;
  detected_format?: string;
  suggested_ext?: string;
  reason: string;
  deletable: boolean;
}

export function CorruptFilesPanel() {
  const { t } = useI18n();
  const [items, setItems] = useState<CorruptFileItem[] | null>(null);
  const [scanned, setScanned] = useState(0);
  const [totalBytes, setTotalBytes] = useState(0);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [limit, setLimit] = useState(25);

  const scan = async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/hygiene/corrupt-scan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ roots: [], min_age_days: 0 }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setItems(Array.isArray(json.items) ? json.items : []);
      setScanned(Number(json.scanned_files || 0));
      setTotalBytes(Number(json.total_bytes || 0));
      setLimit(25);
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <PanelShell
      title={t('p5.corruptTitle')}
      action={
        <button
          type="button"
          disabled={loading}
          title={t('p5.corruptSub')}
          onClick={() => void scan()}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <FileWarning className="h-3.5 w-3.5" aria-hidden="true" />
          {loading ? t('p5.scanning') : t('p5.scanBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className="mb-2 flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      {items === null && !loading && !error && <p className="text-xs text-slate-500">{t('p5.corruptHint')}</p>}
      {items !== null && items.length === 0 && (
        <p className="text-xs text-slate-500">{t('p5.corruptEmpty', { count: scanned })}</p>
      )}
      {items !== null && items.length > 0 && (
        <div className="space-y-2 text-xs">
          <div className="text-slate-600 tabular-nums">
            {t('p5.corruptSummary', { count: items.length, scanned, size: fmtBytes(totalBytes) })}
          </div>
          <div className="divide-y divide-slate-100">
            {items.slice(0, limit).map((it) => (
              <div key={it.path} className="flex flex-wrap items-center justify-between gap-2 py-2">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-medium text-slate-900 break-all" dir="ltr">{it.name}</span>
                    <Badge tone={it.issue_kind === 'extension_mismatch' ? 'amber' : 'coral'}>
                      {it.issue_kind.replace(/_/g, ' ')}
                    </Badge>
                    {it.suggested_ext && (
                      <span className="font-mono text-[11px] text-blue-700" dir="ltr">→ .{it.suggested_ext}</span>
                    )}
                  </div>
                  <div className="font-mono text-[11px] text-slate-500 truncate" dir="ltr">{it.path}</div>
                  <div className="text-[11px] text-slate-600">{it.reason}</div>
                </div>
                <span className="font-mono font-medium text-slate-900 tabular-nums shrink-0" dir="ltr">
                  {fmtBytes(it.size_bytes)}
                </span>
              </div>
            ))}
          </div>
          {limit < items.length && (
            <button
              type="button"
              onClick={() => setLimit((n) => n + 25)}
              className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              {t('common.showMore')} ({items.length - limit})
            </button>
          )}
        </div>
      )}
    </PanelShell>
  );
}

/* ==================== 7. SAFE SQLITE VACUUM ==================== */
interface SqliteDbItem {
  path: string;
  app: string;
  name: string;
  size_bytes: number;
  freelist_bytes: number;
  locked: boolean;
  locked_by: string[];
}

export function SqliteVacuumPanel({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [items, setItems] = useState<SqliteDbItem[] | null>(null);
  const [estReclaim, setEstReclaim] = useState(0);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [resultMsg, setResultMsg] = useState<string | null>(null);

  const scan = async () => {
    setLoading(true);
    setError(null);
    setResultMsg(null);
    setSelected(new Set());
    try {
      const res = await apiFetch('/api/phase5/cleaners/sqlite-vacuum/scan');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setItems(Array.isArray(json.items) ? json.items : []);
      setEstReclaim(Number(json.estimated_reclaimable_bytes || 0));
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  const execute = async () => {
    if (selected.size === 0) return;
    setBusy(true);
    setError(null);
    setResultMsg(null);
    try {
      const res = await apiFetch('/api/phase5/cleaners/sqlite-vacuum/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ paths: Array.from(selected), dry_run: false, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      const vacuumed = Number(json.vacuumed_count || 0);
      const rawItems: any[] = Array.isArray(json.items) ? json.items : [];
      const failedItems: any[] = rawItems.length > 0
        ? rawItems.filter(
            (i: any) =>
              i?.ok === false ||
              Boolean(i?.error) ||
              (typeof i?.status === 'string' && i.status !== 'vacuumed' && i.status !== 'ok')
          )
        : Array.isArray(json.failed)
          ? json.failed
          : [];
      const succeededPaths = new Set<string>(
        rawItems
          .filter(
            (i: any) =>
              i?.ok === true ||
              (i?.ok !== false && !i?.error && (i?.status === 'vacuumed' || i?.status === 'ok'))
          )
          .map((i: any) => String(i?.path || '').toLowerCase())
          .filter(Boolean)
      );
      if (succeededPaths.size > 0) {
        setSelected((prev) => {
          const next = new Set<string>();
          for (const p of prev) {
            if (!succeededPaths.has(p.toLowerCase())) next.add(p);
          }
          return next;
        });
      }
      const failedCount = Number(json.failed_count ?? failedItems.length);
      const firstErr = failedItems[0]?.error || failedItems[0]?.reason || failedItems[0]?.message || null;
      if (vacuumed === 0 && (failedCount > 0 || json.ok === false)) {
        const errMsg = firstErr
          ? `SQLite VACUUM failed (${failedCount || selected.size} failed): ${firstErr}`
          : `SQLite VACUUM failed (${failedCount || selected.size} databases could not be vacuumed).`;
        setError(errMsg);
        onToast?.(errMsg, 'error');
      } else {
        const base = t('p5.sqliteDoneToast', {
          count: vacuumed,
          size: fmtBytes(Number(json.reclaimed_bytes || 0)),
        });
        const msg = failedCount > 0
          ? `${base} (${failedCount} failed${firstErr ? `: ${firstErr}` : ''})`
          : base;
        setResultMsg(msg);
        onToast?.(msg, failedCount > 0 || vacuumed === 0 ? 'warning' : 'success');
      }
      await scan();
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  const toggle = (path: string, locked: boolean) => {
    if (locked) return;
    const next = new Set(selected);
    if (next.has(path)) next.delete(path);
    else next.add(path);
    setSelected(next);
  };

  return (
    <PanelShell
      title={t('p5.sqliteTitle')}
      action={
        <>
          {selected.size > 0 && (
            <button
              type="button"
              disabled={busy}
              onClick={() => void execute()}
              className="rounded-lg bg-blue-700 px-3 py-1.5 text-xs font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
            >
              {busy ? t('p5.loading') : t('p5.sqliteRunBtn', { count: selected.size })}
            </button>
          )}
          <button
            type="button"
            disabled={loading}
            title={t('p5.sqliteSub')}
            onClick={() => void scan()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            <Database className="h-3.5 w-3.5" aria-hidden="true" />
            {loading ? t('p5.scanning') : t('p5.scanBtn')}
          </button>
        </>
      }
    >
      {error && (
        <div role="alert" className="mb-2 flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      {resultMsg && (
        <div role="status" className="mb-2 flex items-center gap-2 rounded-lg bg-blue-50/70 px-3 py-2 text-xs text-blue-900">
          <CheckmarkDraw size={16} className="text-blue-700" />
          <span>{resultMsg}</span>
        </div>
      )}
      {items === null && !loading && !error && <p className="text-xs text-slate-500">{t('p5.sqliteHint')}</p>}
      {items !== null && items.length === 0 && <p className="text-xs text-slate-500">{t('p5.sqliteEmpty')}</p>}
      {items !== null && items.length > 0 && (
        <div className="space-y-2 text-xs">
          <div className="text-slate-600 tabular-nums">
            {t('p5.sqliteSummary', { count: items.length, size: fmtBytes(estReclaim) })}
          </div>
          <div className="divide-y divide-slate-100">
            {items.map((it) => (
              <label
                key={it.path}
                className={`flex flex-wrap items-center justify-between gap-2 py-2 ${it.locked ? 'opacity-70' : 'cursor-pointer hover:bg-slate-50/80'}`}
              >
                <div className="flex items-center gap-2.5 min-w-0 flex-1">
                  <input
                    type="checkbox"
                    checked={selected.has(it.path)}
                    disabled={it.locked}
                    onChange={() => toggle(it.path, it.locked)}
                    aria-label={t('a11y.selectItem', { name: it.name })}
                    className="h-4 w-4 rounded accent-blue-700 shrink-0"
                  />
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-medium text-slate-900">{it.app}</span>
                      <span className="font-mono text-[11px] text-slate-600" dir="ltr">{it.name}</span>
                      {it.locked && <Badge tone="amber">{t('p5.sqliteLockedBadge')}</Badge>}
                    </div>
                    <div className="font-mono text-[11px] text-slate-500 truncate" dir="ltr">{it.path}</div>
                  </div>
                </div>
                <div className="font-mono text-[11px] text-end tabular-nums shrink-0" dir="ltr">
                  <div className="font-medium text-slate-900">{fmtBytes(it.size_bytes)}</div>
                  <div className="text-slate-500">+{fmtBytes(it.freelist_bytes)}</div>
                </div>
              </label>
            ))}
          </div>
        </div>
      )}
    </PanelShell>
  );
}

/* ==================== 9. VSS SHADOW STORAGE & WSL2 .VHDX SHRINK ==================== */
interface VssWslResponse {
  is_elevated: boolean;
  vss: {
    available: boolean;
    requires_elevation: boolean;
    volumes: { volume: string; used_bytes: number; allocated_bytes: number; max_bytes?: number; recommended_command: string }[];
    note: string;
  };
  wsl_vhdx: {
    distro: string;
    path: string;
    size_bytes: number;
    allocated_bytes: number;
    is_running: boolean;
    sparse_command_preview: string;
    compact_command_preview: string;
  }[];
}

export function VssWslPanel({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [data, setData] = useState<VssWslResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyPath, setBusyPath] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const load = async () => {
    setLoading(true);
    setError(null);
    setNotice(null);
    try {
      const res = await apiFetch('/api/phase5/storage/vss-wsl');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  const shrinkWsl = async (distro: string, path: string, mode: 'set_sparse' | 'compact_check') => {
    setBusyPath(path);
    setError(null);
    setNotice(null);
    try {
      const res = await apiFetch('/api/phase5/storage/wsl-shrink', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ distro, path, mode, dry_run: false, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      const msg = String(json.message || t('p5.wslShrinkDone', { size: fmtBytes(Number(json.saved_bytes || 0)) }));
      setNotice(msg);
      onToast?.(msg, 'success');
      await load();
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusyPath(null);
    }
  };

  return (
    <PanelShell
      title={t('p5.vssWslTitle')}
      action={
        <button
          type="button"
          disabled={loading}
          title={t('p5.vssWslSub')}
          onClick={() => void load()}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {loading ? t('p5.scanning') : t('p5.scanBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className="mb-2 flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      {notice && (
        <div role="status" className="mb-2 rounded-lg bg-blue-50/70 px-3 py-2 text-xs text-blue-900">
          {notice}
        </div>
      )}
      {!data && !loading && !error && <p className="text-xs text-slate-500">{t('p5.vssWslHint')}</p>}
      {data && (
        <div className="space-y-4 text-xs">
          <div className="space-y-2">
            <div className="flex flex-wrap items-center gap-2 font-medium text-slate-900">
              <span>{t('p5.vssHeading')}</span>
              {data.vss.requires_elevation && <Badge tone="amber">{t('common.adminRequired')}</Badge>}
            </div>
            {data.vss.volumes.length === 0 ? (
              <p className="text-slate-500">{data.vss.note || t('p5.vssEmpty')}</p>
            ) : (
              <div className="divide-y divide-slate-100">
                {data.vss.volumes.map((v) => (
                  <div key={v.volume} className="py-2 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-mono font-medium text-slate-900" dir="ltr">{v.volume}</span>
                      <span className="font-mono text-slate-700 tabular-nums" dir="ltr">
                        {fmtBytes(v.used_bytes)} / {fmtBytes(v.allocated_bytes)}
                        {v.max_bytes != null ? ` (max ${fmtBytes(v.max_bytes)})` : ''}
                      </span>
                    </div>
                    {v.recommended_command && (
                      <code className="block rounded-lg bg-slate-50 px-2.5 py-1.5 font-mono text-[11px] text-slate-800 break-all" dir="ltr">
                        {v.recommended_command}
                      </code>
                    )}
                  </div>
                ))}
              </div>
            )}
          </div>

          <div className="space-y-2 border-t border-slate-100 pt-3">
            <div className="font-medium text-slate-900">{t('p5.wslHeading')}</div>
            {data.wsl_vhdx.length === 0 ? (
              <p className="text-slate-500">{t('p5.wslEmpty')}</p>
            ) : (
              <div className="divide-y divide-slate-100">
                {data.wsl_vhdx.map((w) => (
                  <div key={w.path} className="py-2 space-y-1.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-slate-900">{w.distro}</span>
                        {w.is_running ? (
                          <Badge tone="amber">{t('p5.wslRunning')}</Badge>
                        ) : (
                          <span className="text-[11px] text-slate-500">{t('p5.wslStopped')}</span>
                        )}
                      </div>
                      <span className="font-mono font-medium text-slate-900 tabular-nums" dir="ltr">
                        {fmtBytes(w.allocated_bytes)} / {fmtBytes(w.size_bytes)}
                      </span>
                    </div>
                    <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{w.path}</div>
                    <div className="flex flex-wrap gap-2">
                      <button
                        type="button"
                        disabled={busyPath === w.path || w.is_running}
                        onClick={() => void shrinkWsl(w.distro, w.path, 'set_sparse')}
                        className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
                      >
                        {t('p5.wslSetSparseBtn')}
                      </button>
                      <button
                        type="button"
                        disabled={busyPath === w.path}
                        onClick={() => void shrinkWsl(w.distro, w.path, 'compact_check')}
                        className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
                      >
                        {t('p5.wslCompactCheckBtn')}
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      )}
    </PanelShell>
  );
}

/* ==================== 6. SAFE WINAPP2.INI IMPORTER ==================== */
interface Winapp2ImportResult {
  ok: boolean;
  dry_run: boolean;
  pack_name: string;
  saved_path?: string;
  imported_count: number;
  rejected_count: number;
  skipped_regkeys_count: number;
  toml_preview: string;
  rejected_rules: { section: string; reason: string }[];
}

export function Winapp2ImportPanel({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [packName, setPackName] = useState('custom-winapp2');
  const [iniText, setIniText] = useState('');
  const [preview, setPreview] = useState<Winapp2ImportResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const submit = async (dryRun: boolean) => {
    if (!iniText.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/cleaners/winapp2-import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          ini_content: iniText,
          pack_name: packName.trim() || 'custom-winapp2',
          dry_run: dryRun,
          confirmed: !dryRun,
        }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setPreview(json as Winapp2ImportResult);
      if (!dryRun) {
        onToast?.(t('p5.winapp2SavedToast', { count: Number(json.imported_count || 0) }), 'success');
      }
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <PanelShell title={t('p5.winapp2Title')}>
      <div className="space-y-3 text-xs">
        <div className="flex flex-wrap items-center gap-2">
          <input
            type="text"
            value={packName}
            onChange={(e) => setPackName(e.target.value)}
            aria-label={t('p5.winapp2PackLabel')}
            placeholder="custom-winapp2"
            className="w-48 rounded-lg border border-slate-200 bg-white px-3 py-1.5 font-mono text-[11px]"
            dir="ltr"
          />
          <button
            type="button"
            disabled={busy || !iniText.trim()}
            onClick={() => void submit(true)}
            className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            {t('p5.winapp2PreviewBtn')}
          </button>
          <button
            type="button"
            disabled={busy || !preview || preview.imported_count === 0}
            onClick={() => void submit(false)}
            className="rounded-lg bg-blue-700 px-3 py-1.5 font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
          >
            {t('p5.winapp2SaveBtn')}
          </button>
        </div>

        <textarea
          rows={4}
          value={iniText}
          onChange={(e) => {
            setIniText(e.target.value);
            setPreview(null);
          }}
          aria-label={t('p5.winapp2Title')}
          placeholder="[Example App Cache*]&#10;FileKey1=%LocalAppData%\ExampleApp\Cache|*.*|RECURSE"
          className="w-full rounded-lg border border-slate-200 bg-white px-3 py-2 font-mono text-[11px]"
          dir="ltr"
        />

        {error && (
          <div role="alert" className="flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-rose-800">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        {preview && (
          <div className="space-y-2 border-t border-slate-100 pt-2.5">
            <div className="flex flex-wrap items-center gap-3 text-slate-700">
              <span>{t('p5.winapp2Imported', { count: preview.imported_count })}</span>
              {preview.rejected_count > 0 ? (
                <Badge tone="coral">{t('p5.winapp2Rejected', { count: preview.rejected_count })}</Badge>
              ) : (
                <span className="text-slate-500">{t('p5.winapp2Rejected', { count: 0 })}</span>
              )}
              <span className="text-slate-500">{t('p5.winapp2RegSkipped', { count: preview.skipped_regkeys_count })}</span>
            </div>
            {preview.rejected_rules.length > 0 && (
              <ul className="space-y-1 text-[11px] text-rose-800">
                {preview.rejected_rules.map((r, i) => (
                  <li key={`${r.section}-${i}`}>
                    {r.section}: {r.reason}
                  </li>
                ))}
              </ul>
            )}
            {preview.toml_preview && (
              <pre className="max-h-40 overflow-auto rounded-lg bg-slate-50 p-2 font-mono text-[11px] text-slate-800" dir="ltr">
                {preview.toml_preview}
              </pre>
            )}
          </div>
        )}
      </div>
    </PanelShell>
  );
}

/* ==================== 11. REVERSIBLE PRIVACY BLUEPRINTS ==================== */
interface PrivacyBlueprint {
  id: string;
  title: string;
  category: string;
  description: string;
  risk: 'safe';
  requires_admin: boolean;
  reg_path: string;
  value_name: string;
  current_value?: number;
  recommended_value: number;
  is_applied: boolean;
  has_backup: boolean;
  backup_path?: string;
  code_preview: string;
  revert_preview: string;
}

export function PrivacyBlueprintsPanel({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [blueprints, setBlueprints] = useState<PrivacyBlueprint[] | null>(null);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [confirmAction, setConfirmAction] = useState<{ id: string; action: 'apply' | 'revert' } | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const bpShake = useErrorShake();

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/privacy/blueprints');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setBlueprints(Array.isArray(json.blueprints) ? json.blueprints : []);
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  const mutate = async (id: string, action: 'apply' | 'revert') => {
    setBusyId(id);
    setError(null);
    setConfirmAction(null);
    try {
      const res = await apiFetch(`/api/phase5/privacy/${action}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ blueprint_id: id, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      onToast?.(t(action === 'apply' ? 'p5.privacyAppliedToast' : 'p5.privacyRevertedToast'), 'success');
      await load();
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
      bpShake.triggerShake();
    } finally {
      setBusyId(null);
    }
  };

  return (
    <PanelShell
      title={t('p5.privacyTitle')}
      action={
        <button
          type="button"
          disabled={loading}
          title={t('p5.privacySub')}
          onClick={() => void load()}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
          {loading ? t('p5.loading') : t('p5.refreshBtn')}
        </button>
      }
    >
      {error && (
        <div role="alert" className={`mb-2 flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-xs text-rose-800 ${bpShake.shakeClass}`}>
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      {blueprints === null && !loading && !error && (
        <p className="text-xs text-slate-500">{t('p5.privacyHint')}</p>
      )}
      {blueprints !== null && blueprints.length > 0 && (
        <div className="divide-y divide-slate-100 text-xs">
          {blueprints.map((bp) => {
            const open = expandedId === bp.id;
            const confirming = confirmAction?.id === bp.id ? confirmAction.action : null;
            return (
              <div key={bp.id} className="py-2.5 space-y-2">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-medium text-slate-900">{bp.title}</span>
                      {bp.is_applied && <Badge tone="blue">{t('p5.privacyAppliedBadge')}</Badge>}
                    </div>
                    <p className="mt-0.5 text-[11px] text-slate-600">{bp.description}</p>
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5 shrink-0">
                    <button
                      type="button"
                      onClick={() => setExpandedId(open ? null : bp.id)}
                      className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                    >
                      {t('p5.privacyPreviewBtn')}
                    </button>
                    {bp.is_applied ? (
                      <button
                        type="button"
                        disabled={busyId === bp.id || (bp as any).has_backup === false}
                        title={(bp as any).has_backup === false ? 'No ATLAS backup recorded for this setting' : undefined}
                        onClick={() => setConfirmAction(confirming === 'revert' ? null : { id: bp.id, action: 'revert' })}
                        className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
                      >
                        <RotateCcw className="h-3 w-3" aria-hidden="true" />
                        {t('p5.privacyRevertBtn')}
                      </button>
                    ) : (
                      <button
                        type="button"
                        disabled={busyId === bp.id}
                        onClick={() => setConfirmAction(confirming === 'apply' ? null : { id: bp.id, action: 'apply' })}
                        className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
                      >
                        {t('p5.privacyApplyBtn')}
                      </button>
                    )}
                  </div>
                </div>

                {confirming && (
                  <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-slate-50 px-3 py-2 text-[11px]">
                    <span className="text-slate-700">
                      {confirming === 'apply' ? t('p5.privacyApplyBtn') : t('p5.privacyRevertBtn')}: <strong>{bp.title}</strong>
                    </span>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        disabled={busyId === bp.id}
                        onClick={() => void mutate(bp.id, confirming)}
                        className="rounded-lg bg-blue-700 px-2.5 py-1 font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
                      >
                        {confirming === 'apply' ? t('p5.privacyApplyBtn') : t('p5.privacyRevertBtn')}
                      </button>
                      <button
                        type="button"
                        onClick={() => setConfirmAction(null)}
                        className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                      >
                        {t('common.cancel')}
                      </button>
                    </div>
                  </div>
                )}

                {open && (
                  <div className="grid grid-cols-1 md:grid-cols-2 gap-2 pt-1">
                    <div>
                      <div className="text-[11px] font-medium text-slate-500 mb-1">{t('p5.privacyApplyCode')}</div>
                      <pre className="overflow-x-auto rounded-lg bg-slate-50 p-2 font-mono text-[11px] text-slate-800" dir="ltr">
                        {bp.code_preview}
                      </pre>
                    </div>
                    <div>
                      <div className="text-[11px] font-medium text-slate-500 mb-1">{t('p5.privacyRevertCode')}</div>
                      <pre className="overflow-x-auto rounded-lg bg-slate-50 p-2 font-mono text-[11px] text-slate-800" dir="ltr">
                        {bp.revert_preview}
                      </pre>
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </PanelShell>
  );
}

/* ==================== 10. REAL-TIME UNINSTALL SENTINEL ==================== */
interface SentinelEvent {
  event_id: string;
  detected_at: string;
  app_name: string;
  publisher?: string;
  leftover_count: number;
  leftover_bytes: number;
  leftover_paths: string[];
  dismissed: boolean;
}

export function UninstallSentinelCard({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [enabled, setEnabled] = useState(false);
  const [trackedApps, setTrackedApps] = useState(0);
  const [events, setEvents] = useState<SentinelEvent[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const res = await apiFetch('/api/phase5/sentinel/status');
      if (!res.ok) return;
      const json = await res.json();
      setEnabled(Boolean(json.enabled));
      setTrackedApps(Number(json.tracked_apps_count || 0));
      setEvents(Array.isArray(json.events) ? json.events : []);
      setLoaded(true);
    } catch {
      // degrade quietly
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const toggle = async () => {
    setBusy(true);
    try {
      const next = !enabled;
      const res = await apiFetch('/api/phase5/sentinel/toggle', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ enabled: next, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setEnabled(Boolean(json.enabled));
      setTrackedApps(Number(json.tracked_apps_count || trackedApps));
      onToast?.(t(next ? 'p5.sentinelEnabledToast' : 'p5.sentinelDisabledToast'), 'success');
    } catch (e: any) {
      onToast?.(e?.message || t('p5.unavailable'), 'error');
    } finally {
      setBusy(false);
    }
  };

  const checkNow = async () => {
    setBusy(true);
    try {
      const res = await apiFetch('/api/phase5/sentinel/check-now', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      });
      if (res.ok) {
        const json = await res.json();
        setEvents(Array.isArray(json.events) ? json.events : []);
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <PanelShell
      title={t('p5.sentinelTitle')}
      action={
        <>
          <button
            type="button"
            disabled={busy}
            title={t('p5.sentinelSub')}
            onClick={() => void checkNow()}
            className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            {t('p5.sentinelCheckBtn')}
          </button>
          <button
            type="button"
            disabled={busy}
            aria-pressed={enabled}
            onClick={() => void toggle()}
            className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 cursor-pointer"
          >
            {enabled ? t('p5.disableBtn') : t('p5.enableBtn')}
          </button>
        </>
      }
    >
      <div className="space-y-2.5 text-xs">
        <div className="flex flex-wrap items-center gap-3 text-slate-600">
          <span className="font-medium text-slate-800">
            {enabled ? t('p5.sentinelActive') : t('p5.sentinelPaused')}
          </span>
          {loaded && <span>{t('p5.sentinelTracked', { count: trackedApps })}</span>}
        </div>
        {events.length === 0 ? (
          <p className="text-slate-500">{t('p5.sentinelEmpty')}</p>
        ) : (
          <ul className="divide-y divide-slate-100">
            {events.map((ev) => (
              <li key={ev.event_id} className="flex flex-wrap items-center justify-between gap-2 py-2">
                <div>
                  <span className="font-medium text-slate-900">{ev.app_name}</span>
                  <div className="text-[11px] text-slate-500" dir="ltr">{fmtTime(ev.detected_at)}</div>
                </div>
                <span className="font-mono text-[11px] text-slate-700 tabular-nums" dir="ltr">
                  {ev.leftover_count} ({fmtBytes(ev.leftover_bytes)})
                </span>
              </li>
            ))}
          </ul>
        )}
      </div>
    </PanelShell>
  );
}

/* ==================== 12a. UNIFIED PACKAGE AUDIT & WINGET BUNDLE ==================== */
interface PackageAuditResponse {
  generated_at: string;
  managers: {
    manager: string;
    available: boolean;
    package_count: number;
    packages: { name: string; id: string; version: string; source: string }[];
  }[];
  winget_bundle_json: Record<string, unknown>;
}

export function PackageAuditPanel() {
  const { t } = useI18n();
  const [data, setData] = useState<PackageAuditResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/packages/audit');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <PanelShell
      title={t('p5.packagesTitle')}
      action={
        <>
          {data?.winget_bundle_json && (
            <button
              type="button"
              onClick={() => downloadJsonFile(data.winget_bundle_json, 'apps-bundle.json')}
              className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" />
              {t('p5.wingetExportBtn')}
            </button>
          )}
          <button
            type="button"
            disabled={loading}
            title={t('p5.packagesSub')}
            onClick={() => void load()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            <Package className="h-3.5 w-3.5" aria-hidden="true" />
            {loading ? t('p5.scanning') : t('p5.scanBtn')}
          </button>
        </>
      }
    >
      {error && (
        <div role="alert" className="mb-2 flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      {!data && !loading && !error && <p className="text-xs text-slate-500">{t('p5.packagesHint')}</p>}
      {data && (
        <div className="overflow-x-auto text-xs">
          <table className="w-full text-start">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pe-3 font-medium">{t('p5.pkgManagerCol')}</th>
                <th className="py-2 pe-3 font-medium">{t('common.status')}</th>
                <th className="py-2 font-medium text-end">{t('p5.pkgCountCol')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {data.managers.map((m) => (
                <tr key={m.manager}>
                  <td className="py-2 pe-3 font-medium text-slate-900 capitalize">{m.manager}</td>
                  <td className="py-2 pe-3">
                    {m.available ? (
                      <span className="text-slate-600">{t('p5.available')}</span>
                    ) : (
                      <Badge tone="neutral">{t('p5.unavailable')}</Badge>
                    )}
                  </td>
                  <td className="py-2 font-mono text-end tabular-nums" dir="ltr">{m.package_count}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </PanelShell>
  );
}

/* ==================== 15c. ADB CORPSEFINDER ==================== */
interface AdbCorpseItem {
  path: string;
  package_id: string;
  app_label: string;
  size_bytes: number;
  cleanable: boolean;
  reason: string;
}

export function AdbCorpseFinderPanel() {
  const { t } = useI18n();
  const [serial, setSerial] = useState('');
  const [corpses, setCorpses] = useState<AdbCorpseItem[] | null>(null);
  const [pkgCount, setPkgCount] = useState(0);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const scan = async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/adb/corpses', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ serial: serial.trim() }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setCorpses(Array.isArray(json.corpses) ? json.corpses : []);
      setPkgCount(Number(json.installed_packages_count || 0));
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  return (
    <PanelShell title={t('p5.adbTitle')}>
      <div className="space-y-3 text-xs">
        <div className="flex flex-wrap gap-2">
          <input
            type="text"
            value={serial}
            onChange={(e) => setSerial(e.target.value)}
            placeholder={t('p5.adbSerialPlaceholder')}
            aria-label={t('p5.adbSerialPlaceholder')}
            className="flex-1 min-w-[180px] rounded-lg border border-slate-200 bg-white px-3 py-1.5 font-mono text-[11px]"
            dir="ltr"
          />
          <button
            type="button"
            disabled={loading}
            onClick={() => void scan()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            <Smartphone className="h-3.5 w-3.5" aria-hidden="true" />
            {loading ? t('p5.scanning') : t('p5.scanBtn')}
          </button>
        </div>
        {error && (
          <div role="alert" className="flex items-center gap-2 rounded-lg bg-rose-50 px-3 py-2 text-rose-800">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}
        {corpses !== null && corpses.length === 0 && (
          <p className="text-slate-500">{t('p5.adbEmpty', { count: pkgCount })}</p>
        )}
        {corpses !== null && corpses.length > 0 && (
          <ul className="divide-y divide-slate-100">
            {corpses.map((c) => (
              <li key={c.path} className="flex flex-wrap items-center justify-between gap-2 py-2">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-medium text-slate-900">{c.app_label}</span>
                    <span className="font-mono text-[11px] text-slate-500" dir="ltr">{c.package_id}</span>
                    {c.cleanable && <Badge tone="amber">{t('p5.adbCleanable')}</Badge>}
                  </div>
                  <div className="font-mono text-[11px] text-slate-500 truncate" dir="ltr">{c.path}</div>
                  <div className="text-[11px] text-slate-600">{c.reason}</div>
                </div>
                <span className="font-mono font-medium text-slate-900 tabular-nums shrink-0" dir="ltr">
                  {fmtBytes(c.size_bytes)}
                </span>
              </li>
            ))}
          </ul>
        )}
      </div>
    </PanelShell>
  );
}

/* ==================== 13c. CONTEXT MENU LOCK INSPECTOR TOGGLE ==================== */
export function ContextMenuLockInspectorRow({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [registered, setRegistered] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    void apiFetch('/api/phase5/context-menu/locks')
      .then((r) => (r.ok ? r.json() : null))
      .then((d) => {
        if (active && d && typeof d.registered === 'boolean') {
          setRegistered(d.registered);
        }
      })
      .catch(() => {
        /* degrade quietly */
      });
    return () => {
      active = false;
    };
  }, []);

  const toggle = async () => {
    setBusy(true);
    const next = !registered;
    try {
      const res = await apiFetch('/api/phase5/context-menu/locks', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ enabled: next, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setRegistered(Boolean(json.registered));
      onToast?.(t(next ? 'p5.lockMenuToastOn' : 'p5.lockMenuToastOff'), 'success');
    } catch (e: any) {
      onToast?.(e?.message || t('p5.unavailable'), 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 py-3">
      <div className="text-xs">
        <span className="font-medium text-slate-900" title={t('p5.lockMenuHint')}>
          {t('p5.lockMenuLabel')}
        </span>
        {registered && (
          <span className="ms-2 text-[11px] text-slate-500">{t('settings.contextMenuRegistered')}</span>
        )}
      </div>
      <button
        type="button"
        disabled={busy}
        aria-label={`${t('p5.lockMenuLabel')}: ${registered ? t('p5.disableBtn') : t('p5.enableBtn')}`}
        onClick={() => void toggle()}
        className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 cursor-pointer disabled:opacity-50 shrink-0"
      >
        {registered ? t('p5.disableBtn') : t('p5.enableBtn')}
      </button>
    </div>
  );
}
