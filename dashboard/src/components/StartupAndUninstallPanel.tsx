import React, { useCallback, useEffect, useRef, useState } from 'react';
import { Transition } from './Transition';
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  Download,
  FolderSearch,
  RefreshCw,
  RotateCcw,
  ShieldAlert,
  Trash2,
  X,
} from 'lucide-react';
import { apiFetch } from '../api';
import { formatActionableError, useI18n } from '../i18n';
import {
  BootDurationInfo,
  CleanupPlan,
  fmtTime,
  readActionCounts,
  LeftoverScanResult,
  RegBackupResult,
  StartupEntry,
  StartupOverview,
  isEligibleRecycleItem,
  parseCleanupPlan,
} from '../types';
import { Badge, BentoCard } from './UiPrimitives';
import { useErrorShake } from './UxPrimitives';
import { WhyProtectedModal, type WhyProtectedTarget, useModalFocusTrap } from './InteractiveModals';

function fmtBytes(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${bytes} B`;
}

function fmtMsSeconds(ms?: number | null): string {
  if (ms === null || ms === undefined) return '—';
  return `${(ms / 1000).toFixed(1)}s`;
}

function downloadTextFile(content: string, filename: string) {
  const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

/* ==================== STARTUP MANAGER PANEL ==================== */

interface StartupManagerPanelProps {
  initialEntries?: any[];
  initialBootDuration?: BootDurationInfo | null;
}

function normalizeInitialEntries(raw?: any[]): StartupEntry[] {
  if (!Array.isArray(raw)) return [];
  return raw.map((s, idx) => ({
    id: s.id || `${s.Scope || s.scope || 'HKCU'}:${s.Name || s.name || idx}`,
    scope: s.Scope || s.scope || 'HKCU',
    name: s.Name || s.name || 'Unknown',
    command: s.Command || s.command || '',
    enabled: typeof s.enabled === 'boolean' ? s.enabled : true,
    disabled_at: s.disabled_at ?? null,
    impact: s.impact || 'not_measured',
    impact_ms: s.impact_ms ?? null,
    requires_admin:
      typeof s.requires_admin === 'boolean'
        ? s.requires_admin
        : String(s.Scope || s.scope || '').toUpperCase() !== 'HKCU',
  }));
}

export function StartupManagerPanel({
  initialEntries,
  initialBootDuration,
}: StartupManagerPanelProps) {
  const { lang, t } = useI18n();
  const [entries, setEntries] = useState<StartupEntry[]>(() =>
    normalizeInitialEntries(initialEntries)
  );
  const [bootDuration, setBootDuration] = useState<BootDurationInfo | null>(
    initialBootDuration ?? null
  );
  const [loading, setLoading] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const toggleShake = useErrorShake();
  const [lastToggle, setLastToggle] = useState<{
    itemId: string;
    name: string;
    enabled: boolean;
  } | null>(null);
  const [undoing, setUndoing] = useState(false);

  const loadStartup = useCallback(async () => {
    setLoading(true);
    setErrorMsg(null);
    try {
      const res = await apiFetch('/api/startup');
      if (!res.ok) {
        const err = await res.json().catch(() => ({}));
        throw new Error(err.error || `HTTP ${res.status}`);
      }
      const data: StartupOverview = await res.json();
      if (Array.isArray(data.entries)) {
        setEntries(data.entries);
      }
      if (data.boot_duration) {
        setBootDuration(data.boot_duration);
      }
    } catch (e: any) {
      setErrorMsg(formatActionableError(e, 'Failed to load startup entries', lang));
    } finally {
      setLoading(false);
    }
  }, [lang]);

  useEffect(() => {
    loadStartup();
  }, [loadStartup]);

  const handleToggle = async (entry: StartupEntry) => {
    setBusyId(entry.id);
    setErrorMsg(null);
    const prevEnabled = entry.enabled;
    const prevDisabledAt = entry.disabled_at ?? null;
    const nextEnabled = !prevEnabled;
    // Optimistically flip startup entry immediately; roll back on error.
    setEntries((prev) =>
      prev.map((item) =>
        item.id === entry.id
          ? {
              ...item,
              enabled: nextEnabled,
              disabled_at: nextEnabled ? null : new Date().toISOString(),
            }
          : item
      )
    );
    try {
      const res = await apiFetch('/api/startup/toggle', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          scope: entry.scope,
          name: entry.name,
          enable: nextEnabled,
          confirmed: true,
        }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      if (data.item_id) {
        setLastToggle({
          itemId: data.item_id,
          name: entry.name,
          enabled: nextEnabled,
        });
      }
    } catch (e: any) {
      setEntries((prev) =>
        prev.map((item) =>
          item.id === entry.id
            ? {
                ...item,
                enabled: prevEnabled,
                disabled_at: prevDisabledAt,
              }
            : item
        )
      );
      setErrorMsg(formatActionableError(e, 'Failed to update startup entry', lang));
      toggleShake.triggerShake();
    } finally {
      setBusyId(null);
    }
  };

  const handleUndoLast = async () => {
    if (!lastToggle) return;
    setUndoing(true);
    setErrorMsg(null);
    try {
      const res = await apiFetch('/api/startup/undo', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ item_id: lastToggle.itemId, confirmed: true }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setLastToggle(null);
      await loadStartup();
    } catch (e: any) {
      setErrorMsg(e?.message || 'Failed to undo startup toggle');
    } finally {
      setUndoing(false);
    }
  };

  const renderImpactBadge = (entry: StartupEntry) => {
    const msLabel = entry.impact_ms != null ? ` (${entry.impact_ms} ms)` : '';
    if (entry.impact === 'high') {
      return <Badge tone="coral">{t('ws9.impactHigh')}{msLabel}</Badge>;
    }
    if (entry.impact === 'medium') {
      return <Badge tone="amber">{t('ws9.impactMedium')}{msLabel}</Badge>;
    }
    if (entry.impact === 'low') {
      return <span className="text-[11px] text-slate-500">{t('ws9.impactLow')}{msLabel}</span>;
    }
    return null;
  };

  const [limit, setLimit] = useState(20);
  const visibleEntries = entries.slice(0, limit);

  return (
    <BentoCard
      className="lg:col-span-5"
      title={t('ws9.startupTitle')}
      action={
        <button
          type="button"
          onClick={loadStartup}
          disabled={loading}
          title={t('ws9.startupSub')}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('ws9.startupRefresh')}
        </button>
      }
    >
      {/* Boot Duration Inline Summary */}
      {bootDuration?.available ? (
        <div className="mb-3 flex flex-wrap items-center gap-x-4 gap-y-1 border-b border-slate-100 pb-2.5 text-xs text-slate-600">
          <span className="inline-flex items-center gap-1.5 font-medium text-slate-800">
            <Clock className="h-3.5 w-3.5 text-slate-500 shrink-0" aria-hidden="true" />
            {t('ws9.bootTitle')}
          </span>
          <span>
            {t('ws9.bootTotal')}: <strong className="font-mono text-slate-900" dir="ltr">{fmtMsSeconds(bootDuration.boot_time_ms)}</strong>
          </span>
          <span>
            {t('ws9.bootMain')}: <strong className="font-mono text-slate-900" dir="ltr">{fmtMsSeconds(bootDuration.main_path_boot_time_ms)}</strong>
          </span>
          <span>
            {t('ws9.bootPost')}: <strong className="font-mono text-slate-900" dir="ltr">{fmtMsSeconds(bootDuration.post_boot_time_ms)}</strong>
          </span>
        </div>
      ) : null}

      {/* Undo Banner */}
      {lastToggle && (
        <div
          role="status"
          className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-emerald-200 bg-emerald-50/70 px-3 py-2 text-xs text-emerald-900"
        >
          <span className="inline-flex items-center gap-1.5">
            <CheckCircle2 className="h-3.5 w-3.5 text-emerald-600 shrink-0" aria-hidden="true" />
            {t('ws9.startupUndoBanner', {
              name: lastToggle.name,
              state: lastToggle.enabled ? t('ws9.startupEnabled') : t('ws9.startupDisabled'),
            })}
          </span>
          <button
            type="button"
            onClick={handleUndoLast}
            disabled={undoing}
            className="inline-flex items-center gap-1 rounded-lg bg-emerald-700 px-2.5 py-1 text-[11px] font-semibold text-white hover:bg-emerald-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-emerald-600 cursor-pointer disabled:opacity-50"
          >
            <RotateCcw className="h-3 w-3" aria-hidden="true" />
            {undoing ? t('ws9.startupUndoing') : t('ws9.startupUndoBtn')}
          </button>
        </div>
      )}

      {/* Error Banner */}
      {errorMsg && (
        <div
          role="alert"
          className={`mb-3 flex items-start gap-2 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs text-rose-800 ${toggleShake.shakeClass}`}
        >
          <AlertTriangle className="h-4 w-4 text-rose-600 shrink-0 mt-0.5" aria-hidden="true" />
          <span>{errorMsg}</span>
        </div>
      )}

      {/* Startup Entries List */}
      <div className="divide-y divide-slate-100">
        {entries.length === 0 ? (
          <p className="text-xs text-slate-500 py-4 text-center">{t('ws9.startupEmpty')}</p>
        ) : (
          visibleEntries.map((entry) => {
            const isBusy = busyId === entry.id;
            return (
              <div
                key={entry.id}
                className={`py-2.5 text-xs transition-opacity ${
                  entry.enabled ? '' : 'opacity-70'
                }`}
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-medium text-slate-900 break-words">
                        {entry.name}
                      </span>
                      <span className="font-mono text-[11px] text-slate-500">{entry.scope}</span>
                      {entry.requires_admin && (
                        <Badge tone="amber">{t('ws9.startupAdminBadge')}</Badge>
                      )}
                      {renderImpactBadge(entry)}
                    </div>
                    <div
                      className="mt-0.5 font-mono text-[11px] text-slate-500 break-all rtl:text-right"
                      dir="ltr"
                    >
                      {entry.command}
                    </div>
                  </div>

                  <div className="flex flex-col items-end gap-1 shrink-0">
                    <button
                      type="button"
                      role="switch"
                      aria-checked={entry.enabled}
                      aria-label={t('ws9.startupToggleAria', { name: entry.name })}
                      disabled={isBusy}
                      onClick={() => handleToggle(entry)}
                      className={`relative inline-flex h-6 w-11 items-center rounded-full transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 focus-visible:ring-offset-2 cursor-pointer disabled:opacity-50 ${
                        entry.enabled ? 'bg-blue-700' : 'bg-slate-300'
                      }`}
                    >
                      <span
                        className={`inline-block h-4 w-4 transform rounded-full bg-white shadow transition-transform ${
                          entry.enabled ? 'translate-x-6 rtl:-translate-x-6' : 'translate-x-1 rtl:-translate-x-1'
                        }`}
                      />
                    </button>
                    <span className="text-[11px] text-slate-500">
                      {isBusy ? (
                        <span className="inline-flex items-center gap-1 text-blue-700">
                          <RefreshCw className="h-3 w-3 animate-spin" aria-hidden="true" />
                          {t('app.saving')}
                        </span>
                      ) : entry.enabled ? t('ws9.startupEnabled') : t('ws9.startupDisabled')}
                    </span>
                  </div>
                </div>
              </div>
            );
          })
        )}
      </div>
      {limit < entries.length && (
        <div className="pt-2">
          <button
            type="button"
            onClick={() => setLimit((n) => n + 20)}
            className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            {t('common.showMore')} ({entries.length - limit})
          </button>
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== UNINSTALL & LEFTOVERS MODAL ==================== */

export interface SelectedAppForAction {
  name: string;
  publisher?: string;
  registry_hive?: string;
  registry_subkey?: string;
  has_uninstall_string?: boolean;
  mode: 'uninstall' | 'leftovers' | 'orphans';
}

interface UninstallLeftoversModalProps {
  target: SelectedAppForAction | null;
  onClose: () => void;
}

export function UninstallLeftoversModal({ target, onClose }: UninstallLeftoversModalProps) {
  return (
    <Transition show={!!target} duration="--modal-close-dur">
      {phase => target && (
        <LeftoversDialog key={JSON.stringify(target)} target={target} onClose={onClose} phase={phase} />
      )}
    </Transition>
  );
}

function LeftoversDialog({ target, onClose, phase }: {
  target: SelectedAppForAction;
  onClose: () => void;
  phase: 'is-open' | 'is-closing';
}) {
  const dialog = useRef<HTMLDivElement>(null);
  const started = useRef(false);
  const { t } = useI18n();
  const [launching, setLaunching] = useState(false);
  const [launchInfo, setLaunchInfo] = useState<{
    display_name: string;
    stripped_silent_flags: string[];
  } | null>(null);
  const [scanning, setScanning] = useState(false);
  const [scanResult, setScanResult] = useState<LeftoverScanResult | null>(null);
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(new Set());
  const [buildingPlan, setBuildingPlan] = useState(false);
  const [plan, setPlan] = useState<CleanupPlan | null>(null);
  const [recycling, setRecycling] = useState(false);
  const launchingRef = useRef(false);
  const recyclingRef = useRef(false);
  const [explainTarget, setExplainTarget] = useState<WhyProtectedTarget | null>(null);
  const [recycleSummary, setRecycleSummary] = useState<{
    moved: number;
    failed: number;
  } | null>(null);
  const [regBackups, setRegBackups] = useState<Record<string, RegBackupResult>>({});
  const [exportingKey, setExportingKey] = useState<string | null>(null);
  const [confirmRemoveKey, setConfirmRemoveKey] = useState<string | null>(null);
  const [removingKey, setRemovingKey] = useState<string | null>(null);
  const [removedKeys, setRemovedKeys] = useState<Record<string, string>>({});
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const busy = launching || recycling || !!removingKey || !!exportingKey;
  useModalFocusTrap(phase === 'is-open', dialog, () => { if (!busy) onClose(); });

  const runLeftoverScan = useCallback(async (appName: string, publisher?: string) => {
    setScanning(true);
    setErrorMsg(null);
    setPlan(null);
    setSelectedPaths(new Set());
    setScanResult(null);
    try {
      const res = await apiFetch('/api/apps/leftovers/scan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          app_name: appName,
          publisher: publisher || null,
        }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setScanResult(data as LeftoverScanResult);
      // Do NOT preselect moderate leftovers; let user explicitly choose.
      setSelectedPaths(new Set());
    } catch (e: any) {
      setErrorMsg(e?.message || 'Leftover scan failed');
    } finally {
      setScanning(false);
    }
  }, []);

  useEffect(() => {
    // This keyed dialog owns one request, including under Strict Mode effect replay.
    if (started.current) return;
    started.current = true;

    if (target.mode === 'leftovers') {
      runLeftoverScan(target.name, target.publisher);
    } else if (target.mode === 'orphans') {
      runLeftoverScan('', undefined);
    }
  }, [target, runLeftoverScan]);

  useEffect(() => {
    if (!plan || recycling) return;
    const timer = window.setTimeout(() => {
      setPlan(null);
      setErrorMsg(t('quickClean.expired'));
    }, Math.max(0, plan.expiresAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [plan, recycling, t]);

  const handleConfirmUninstall = async () => {
    if (
      !target ||
      target.mode !== 'uninstall' ||
      !target.registry_hive ||
      !target.registry_subkey ||
      launchingRef.current ||
      launchInfo
    ) {
      return;
    }
    launchingRef.current = true;
    setLaunching(true);
    setErrorMsg(null);
    try {
      const res = await apiFetch('/api/apps/uninstall', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          hive: target.registry_hive,
          subkey: target.registry_subkey,
          confirmed: true,
        }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setLaunchInfo({
        display_name: data.display_name || target.name,
        stripped_silent_flags: data.stripped_silent_flags || [],
      });
    } catch (e: any) {
      setErrorMsg(e?.message || 'Failed to launch uninstaller');
    } finally {
      launchingRef.current = false;
      setLaunching(false);
    }
  };

  const togglePath = (p: string) => {
    setPlan(null);
    setRecycleSummary(null);
    setErrorMsg(null);
    setSelectedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(p)) next.delete(p);
      else next.add(p);
      return next;
    });
  };

  const handleBuildPlan = async () => {
    const paths = Array.from(selectedPaths);
    if (!paths.length || recycling || buildingPlan) return;
    const requestedAt = Date.now();
    setPlan(null);
    setBuildingPlan(true);
    setErrorMsg(null);
    try {
      const res = await apiFetch('/api/apps/leftovers/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ paths }),
      });
      const raw = await res.json().catch(() => ({}));
      if (!res.ok || raw.error) {
        throw new Error(raw.error || `HTTP ${res.status}`);
      }
      const next = parseCleanupPlan(raw, requestedAt);
      if (paths.length !== next.items.length || next.items.some((item, i) =>
          item.target !== paths[i].trim())) {
        throw new Error(t('quickClean.changed'));
      }
      setPlan(next);
    } catch (e: any) {
      setErrorMsg(e?.message || 'Failed to build recycle plan');
    } finally {
      setBuildingPlan(false);
    }
  };

  const eligiblePlanItems = plan ? plan.items.filter(isEligibleRecycleItem) : [];

  const handleConfirmRecycle = async () => {
    if (recyclingRef.current || buildingPlan || !plan || !eligiblePlanItems.length) return;
    if (plan.expiresAt <= Date.now()) {
      setPlan(null);
      setErrorMsg(t('quickClean.expired'));
      return;
    }
    recyclingRef.current = true;
    setRecycling(true);
    setErrorMsg(null);
    try {
      const res = await apiFetch('/api/recycle', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          confirmed: true,
          plan_id: plan.plan_id,
          item_ids: eligiblePlanItems.map((it) => it.id),
        }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      const counts = readActionCounts(data, eligiblePlanItems.length);
      if (!counts) throw new Error(t('quickClean.uncertain'));
      setRecycleSummary({ moved: counts.succeeded, failed: counts.failed });
      await runLeftoverScan(target.mode === 'orphans' ? '' : target.name, target.publisher);
    } catch (e: any) {
      setPlan(null);
      setErrorMsg([e?.message || t('quickClean.uncertain'), t('quickClean.checkHistory')].join(' '));
    } finally {
      recyclingRef.current = false;
      setRecycling(false);
    }
  };

  const handleExportReg = async (hive: string, subkey: string) => {
    const keyId = `${hive}:${subkey}`;
    setExportingKey(keyId);
    setErrorMsg(null);
    try {
      const res = await apiFetch('/api/apps/leftovers/reg-export', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ hive, subkey }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setRegBackups((prev) => ({ ...prev, [keyId]: data as RegBackupResult }));
    } catch (e: any) {
      setErrorMsg(e?.message || 'Failed to export .reg backup');
    } finally {
      setExportingKey(null);
    }
  };

  const handleRemoveRegKey = async (hive: string, subkey: string) => {
    const keyId = `${hive}:${subkey}`;
    setRemovingKey(keyId);
    setErrorMsg(null);
    try {
      const res = await apiFetch('/api/apps/leftovers/reg-remove', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ hive, subkey, confirmed: true }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setRemovedKeys((prev) => ({ ...prev, [keyId]: data.backup_path || '' }));
      setConfirmRemoveKey(null);
    } catch (e: any) {
      setErrorMsg(e?.message || 'Failed to remove registry key');
    } finally {
      setRemovingKey(null);
    }
  };

  return (
    <div
      ref={dialog}
      tabIndex={-1}
      className={'atlas-scrim fixed inset-0 z-50 flex items-center justify-center bg-slate-900/50 p-4 backdrop-blur-xs ' + phase}
      role="dialog"
      aria-modal="true"
      aria-labelledby="ws9-leftovers-modal-title"
    >
      <div className={'t-modal flex max-h-[88dvh] min-w-0 w-full max-w-3xl flex-col overflow-hidden rounded-2xl border border-slate-200 bg-white shadow-xl ' + phase}>
        {/* Header */}
        <div className="flex items-center justify-between border-b border-slate-200 px-5 py-4">
          <div>
            <h2
              id="ws9-leftovers-modal-title"
              className="text-base font-bold text-slate-900"
            >
              {target.mode === 'orphans'
                ? t('ws9.modalOrphansTitle')
                : `${t('ws9.modalTitle')} — ${target.name}`}
            </h2>
            {target.publisher && (
              <p className="text-xs text-slate-500">{target.publisher}</p>
            )}
          </div>
          <button
            type="button"
            onClick={onClose}
            disabled={busy}
            aria-label={t('ws9.modalClose')}
            className="inline-flex h-9 w-9 items-center justify-center rounded-xl text-slate-500 hover:bg-slate-100 hover:text-slate-900 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto p-5 text-xs">
          {errorMsg && (
            <div
              role="alert"
              className="flex items-start gap-2 rounded-xl border border-rose-200 bg-rose-50 p-3 text-rose-800"
            >
              <AlertTriangle className="h-4 w-4 text-rose-600 shrink-0 mt-0.5" aria-hidden="true" />
              <span>{errorMsg}</span>
            </div>
          )}

          {/* Explicit Uninstall Confirmation Gate (UI-05) */}
          {target.mode === 'uninstall' && !launchInfo && (
            <div className="rounded-xl border border-amber-300 bg-amber-50 p-4 space-y-3 text-amber-950">
              <div className="flex items-start gap-2">
                <ShieldAlert className="h-4 w-4 text-amber-700 shrink-0 mt-0.5" aria-hidden="true" />
                <div className="space-y-1">
                  <div className="font-bold text-xs">
                    {t('ws9.uninstallConfirmTitle', { name: target.name })}
                  </div>
                  <p className="text-[11px] text-amber-900">
                    {t('ws9.uninstallConfirmBody')}
                  </p>
                  {target.registry_hive && target.registry_subkey && (
                    <div className="font-mono text-[10px] text-amber-900 break-all" dir="ltr">
                      {target.registry_hive}\...\Uninstall\{target.registry_subkey}
                    </div>
                  )}
                </div>
              </div>
              <div className="flex flex-wrap gap-2">
                <button
                  type="button"
                  onClick={handleConfirmUninstall}
                  disabled={launching}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-rose-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500 cursor-pointer disabled:opacity-50"
                >
                  <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                  {launching ? t('ws9.scanning') : t('ws9.uninstallConfirmBtn')}
                </button>
                <button
                  type="button"
                  onClick={onClose}
                  disabled={busy}
                  className="rounded-xl border border-slate-300 bg-white px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('ws9.cancel')}
                </button>
              </div>
            </div>
          )}

          {launchInfo && (
            <div className="rounded-xl border border-blue-200 bg-blue-50/70 p-3.5 text-blue-950 space-y-2">
              <div className="flex items-start gap-2">
                <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0 mt-0.5" aria-hidden="true" />
                <span>{t('ws9.uninstallLaunched', { name: launchInfo.display_name })}</span>
              </div>
              {launchInfo.stripped_silent_flags.length > 0 && (
                <div className="text-[11px] text-blue-800">
                  {t('ws9.uninstallStrippedNote')}{' '}
                  <code className="rounded bg-blue-100 px-1 py-0.5 font-mono" dir="ltr">
                    {launchInfo.stripped_silent_flags.join(' ')}
                  </code>
                </div>
              )}
              <button
                type="button"
                onClick={() => runLeftoverScan(target.name, target.publisher)}
                disabled={scanning || buildingPlan || recycling}
                className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer disabled:opacity-50"
              >
                <FolderSearch className="h-3.5 w-3.5" aria-hidden="true" />
                {scanning ? t('ws9.scanning') : t('ws9.scanLeftoversBtn')}
              </button>
            </div>
          )}

          {recycleSummary && (
            <div
              role={recycleSummary.failed ? 'alert' : 'status'}
              className={'flex items-center gap-2 rounded-xl border p-3 ' + (recycleSummary.failed
                ? 'border-amber-200 bg-amber-50 text-amber-900' : 'border-emerald-200 bg-emerald-50 text-emerald-900')}
            >
              {recycleSummary.failed
                ? <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
                : <CheckCircle2 className="h-4 w-4 text-emerald-600 shrink-0" aria-hidden="true" />}
              <span>
                {t('ws9.recycleDone', {
                  moved: recycleSummary.moved,
                  failed: recycleSummary.failed,
                })}
              </span>
            </div>
          )}

          {scanning && (
            <div className="py-6 text-center text-slate-500">{t('ws9.scanning')}</div>
          )}

          {scanResult && !scanning && (
            <>
              {/* Section A: Leftover Files & Folders */}
              {target.mode !== 'orphans' && (
                <section className="space-y-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <h3 className="text-sm font-bold text-slate-900">
                        {t('ws9.filesSectionTitle')} ({(scanResult.files || []).length})
                      </h3>
                      <p className="text-[11px] text-slate-500">{t('ws9.filesSectionSub')}</p>
                    </div>
                    {selectedPaths.size > 0 && !plan && (
                      <button
                        type="button"
                        onClick={handleBuildPlan}
                        disabled={buildingPlan || recycling}
                        className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer disabled:opacity-50"
                      >
                        <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        {buildingPlan
                          ? t('ws9.buildingPlan')
                          : t('ws9.buildPlanBtn', { count: selectedPaths.size })}
                      </button>
                    )}
                  </div>

                  {/* Two-step Server Plan Confirmation Box */}
                  {plan && (
                    <div className="rounded-xl border border-amber-300 bg-amber-50 p-3.5 space-y-2">
                      <div className="font-semibold text-amber-950">
                        {t('ws9.planReadyTitle')}
                      </div>
                      <p className="text-[11px] text-amber-900">
                        {t('ws9.planReadySub', {
                          id: plan.plan_id,
                          count: eligiblePlanItems.length,
                        })}
                      </p>
                      <p className="text-[11px] text-amber-900/80">
                        {t('cleaners.planExpiresHint', {
                          time: fmtTime(new Date(plan.expiresAt).toISOString()),
                        })}
                      </p>
                      <ul className="max-h-28 overflow-y-auto space-y-1 font-mono text-[10px] text-amber-950">
                        {plan.items.map((it) => (
                          <li key={it.id} dir="ltr" className="break-all rtl:text-right">
                            • {it.target}
                            {!isEligibleRecycleItem(it) && (
                              <span className="inline-flex flex-wrap items-center gap-1.5 text-rose-700 ms-1" dir="auto">
                                <span className="text-slate-600">{it.blocked_reason || 'Unavailable'}</span>
                                {it.blocked_reason && (
                                  <button
                                    type="button"
                                    onClick={() =>
                                      setExplainTarget({
                                        path: it.target,
                                        block_code: it.block_code,
                                        blocked_reason: it.blocked_reason,
                                        offending_path: it.offending_path,
                                        remediation_hint: it.remediation_hint,
                                      })
                                    }
                                    aria-label={t('whyProtected.buttonAria', { path: it.target })}
                                    className="rounded-md border border-violet-300 bg-violet-50 px-1.5 py-0.5 font-sans text-[10px] font-semibold text-violet-800 hover:bg-violet-100 cursor-pointer"
                                  >
                                    {t('whyProtected.button')}
                                  </button>
                                )}
                              </span>
                            )}
                          </li>
                        ))}
                      </ul>
                      <div className="flex flex-wrap gap-2 pt-1">
                        <button
                          type="button"
                          onClick={handleConfirmRecycle}
                          disabled={recycling || eligiblePlanItems.length === 0}
                          className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-rose-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500 cursor-pointer disabled:opacity-50"
                        >
                          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                          {recycling ? t('ws9.recycling') : t('ws9.confirmRecycleBtn')}
                        </button>
                        <button
                          type="button"
                          disabled={recycling}
                          onClick={() => setPlan(null)}
                          className="rounded-xl border border-slate-300 bg-white px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                        >
                          {t('ws9.cancelPlanBtn')}
                        </button>
                      </div>
                    </div>
                  )}

                  {(scanResult.files || []).length === 0 ? (
                    <p className="rounded-xl border border-slate-100 bg-slate-50 p-3 text-slate-500">
                      {t('ws9.filesEmpty')}
                    </p>
                  ) : (
                    <div className="divide-y divide-slate-100">
                      {(scanResult.files || []).map((f) => {
                        const checked = selectedPaths.has(f.path);
                        return (
                          <label
                            key={f.path}
                            className={`flex items-start gap-2.5 py-2.5 ${
                              f.deletable
                                ? 'hover:bg-slate-50/70 cursor-pointer'
                                : 'bg-rose-50/30 cursor-not-allowed px-2 rounded-lg'
                            }`}
                          >
                            <input
                              type="checkbox"
                              checked={checked}
                              disabled={!f.deletable || buildingPlan || recycling}
                              onChange={() => togglePath(f.path)}
                              className="mt-0.5 h-4 w-4 rounded border-slate-300 text-blue-700 focus:ring-blue-500"
                            />
                            <div className="min-w-0 flex-1">
                              <div className="flex flex-wrap items-center gap-2">
                                <span className="text-[11px] text-slate-500">{f.root_label}</span>
                                {f.risk !== 'safe' && (
                                  <Badge tone="amber">
                                    {f.risk === 'moderate' || f.risk === 'advanced'
                                      ? t(`risk.${f.risk}`)
                                      : f.risk}
                                  </Badge>
                                )}
                                <span className="font-mono text-[11px] font-medium text-slate-800" dir="ltr">
                                  {fmtBytes(f.size_bytes)}
                                </span>
                                {!f.deletable && (
                                  <Badge tone="coral">{t('ws9.blockedLabel')}</Badge>
                                )}
                              </div>
                              <div
                                className="mt-0.5 font-mono text-[11px] text-slate-800 break-all rtl:text-right"
                                dir="ltr"
                              >
                                {f.path}
                              </div>
                              {f.block_reason && (
                                <div className="mt-1 inline-flex flex-wrap items-center gap-1.5 text-[11px] text-rose-700">
                                  <ShieldAlert className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                                  <span>{f.block_reason}</span>
                                  <button
                                    type="button"
                                    onClick={(e) => {
                                      e.preventDefault();
                                      e.stopPropagation();
                                      setExplainTarget({
                                        path: f.path,
                                        blocked_reason: f.block_reason,
                                      });
                                    }}
                                    aria-label={t('whyProtected.buttonAria', { path: f.path })}
                                    className="rounded-md border border-slate-200 bg-white px-1.5 py-0.5 text-[10px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                                  >
                                    {t('whyProtected.button')}
                                  </button>
                                </div>
                              )}
                            </div>
                          </label>
                        );
                      })}
                    </div>
                  )}
                </section>
              )}

              {/* Section B: Leftover / Orphaned Uninstall Registry Keys */}
              <section className="space-y-2.5 pt-2 border-t border-slate-200">
                <div>
                  <h3 className="text-sm font-bold text-slate-900">
                    {t('ws9.regSectionTitle')} ({(scanResult.registry_keys || []).length})
                  </h3>
                  <p className="text-[11px] text-slate-500">{t('ws9.regSectionSub')}</p>
                </div>

                {(scanResult.registry_keys || []).length === 0 ? (
                  <p className="rounded-xl border border-slate-100 bg-slate-50 p-3 text-slate-500">
                    {t('ws9.regEmpty')}
                  </p>
                ) : (
                  <div className="divide-y divide-slate-100">
                    {(scanResult.registry_keys || []).map((rk) => {
                      const keyId = `${rk.hive}:${rk.subkey}`;
                      const backup = regBackups[keyId];
                      const removedBackupPath = removedKeys[keyId];
                      const isConfirming = confirmRemoveKey === keyId;

                      return (
                        <div
                          key={keyId}
                          className="py-2.5 space-y-1.5"
                        >
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex items-center gap-2">
                              <span className="font-medium text-slate-900">
                                {rk.display_name}
                              </span>
                              <span className="font-mono text-[11px] text-slate-500">{rk.hive}</span>
                            </div>
                            {!removedBackupPath && (
                              <div className="flex flex-wrap items-center gap-1.5">
                                <button
                                  type="button"
                                  onClick={() => handleExportReg(rk.hive, rk.subkey)}
                                  disabled={exportingKey === keyId}
                                  className="inline-flex items-center gap-1 rounded-lg border border-slate-300 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer disabled:opacity-50"
                                >
                                  <Download className="h-3 w-3" aria-hidden="true" />
                                  {exportingKey === keyId
                                    ? t('ws9.regExporting')
                                    : t('ws9.regExportBtn')}
                                </button>
                                <button
                                  type="button"
                                  onClick={() =>
                                    setConfirmRemoveKey(isConfirming ? null : keyId)
                                  }
                                  className="inline-flex items-center gap-1 rounded-lg border border-rose-200 bg-rose-50 px-2.5 py-1 text-[11px] font-medium text-rose-700 hover:bg-rose-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500 cursor-pointer"
                                >
                                  <Trash2 className="h-3 w-3" aria-hidden="true" />
                                  {t('ws9.regRemoveOptIn')}
                                </button>
                              </div>
                            )}
                          </div>

                          <div
                            className="font-mono text-[10px] text-slate-600 break-all rtl:text-right"
                            dir="ltr"
                          >
                            {rk.full_path}
                          </div>
                          <div className="text-[11px] text-amber-800">{rk.reason}</div>

                          {backup && (
                            <div className="rounded-lg border border-emerald-200 bg-emerald-50/70 p-2 text-[11px] text-emerald-900 space-y-1">
                              <div>
                                {t('ws9.regExported', { count: backup.value_count })}{' '}
                                <code className="font-mono break-all" dir="ltr">
                                  {backup.backup_path}
                                </code>
                              </div>
                              <button
                                type="button"
                                onClick={() =>
                                  downloadTextFile(
                                    backup.content,
                                    `${rk.hive}_${rk.subkey}`.replace(/[^a-zA-Z0-9._-]/g, '_') + '.reg'
                                  )
                                }
                                className="inline-flex items-center gap-1 rounded bg-emerald-700 px-2 py-0.5 text-[10px] font-semibold text-white hover:bg-emerald-800 cursor-pointer"
                              >
                                <Download className="h-3 w-3" aria-hidden="true" />
                                {t('ws9.regDownloadBtn')}
                              </button>
                            </div>
                          )}

                          {isConfirming && !removedBackupPath && (
                            <div className="rounded-lg border border-rose-300 bg-rose-50 p-2.5 space-y-2">
                              <p className="text-[11px] font-medium text-rose-900">
                                {t('ws9.regConfirmPrompt')}
                              </p>
                              <div className="flex gap-2">
                                <button
                                  type="button"
                                  onClick={() => handleRemoveRegKey(rk.hive, rk.subkey)}
                                  disabled={removingKey === keyId}
                                  className="rounded-lg bg-rose-600 px-3 py-1 text-[11px] font-semibold text-white hover:bg-rose-700 cursor-pointer disabled:opacity-50"
                                >
                                  {removingKey === keyId
                                    ? t('ws9.regRemoving')
                                    : t('ws9.regConfirmBtn')}
                                </button>
                                <button
                                  type="button"
                                  onClick={() => setConfirmRemoveKey(null)}
                                  className="rounded-lg border border-slate-300 bg-white px-3 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                                >
                                  {t('ws9.cancel')}
                                </button>
                              </div>
                            </div>
                          )}

                          {removedBackupPath && (
                            <div className="rounded-lg border border-emerald-200 bg-emerald-50 p-2 text-[11px] text-emerald-900">
                              {t('ws9.regRemoved', { key: rk.display_name })}{' '}
                              <code className="font-mono break-all" dir="ltr">
                                {removedBackupPath}
                              </code>
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                )}
              </section>
            </>
          )}
        </div>
      </div>
      <WhyProtectedModal target={explainTarget} onClose={() => setExplainTarget(null)} />
    </div>
  );
}
