import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Sparkles, RefreshCw, Trash2, ShieldCheck, Archive, RotateCcw,
  FolderSync, AlertTriangle, CheckCircle2, Play, FolderOpen, Download,
  Copy, Check, Terminal, ChevronDown, ChevronRight,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import {
  AllCleanersReport, AtlasBundle, CleanerItem, CleanupPlan, CompressPreview,
  ToastVariant, copyToClipboard, fmtGB, isEligibleRecycleItem,
  isExecutableCleanerItem, isGuidedCliCleanerItem, openLocalFolder, parseCleanupPlan,
} from '../types';
import { Badge, BentoCard, RiskBadge } from '../components/UiPrimitives';
import { WhyProtectedModal, type WhyProtectedTarget } from '../components/InteractiveModals';
import {
  EMPTY_PRECISION_FILTER, PrecisionFilterBar, PrecisionFilterItem, PrecisionFilterState,
  filterPrecisionItems,
} from '../components/PrecisionFilterBar';
import {
  OrganizerFileInput, OrganizerMode, buildOrganizerMovePlan,
  buildSafeOrganizerScript, isSafeOrganizerFolderName,
} from '../utils/organizerPlan';
import { ComponentStoreCard, InstallerAuditCard } from '../components/Phase3ScanPanels';
import { GameCompressPanel } from '../components/Phase3ActionPanels';
import { Phase4ProPanels } from '../components/Phase4ProPanels';
import { CorruptFilesPanel, SqliteVacuumPanel, VssWslPanel, Winapp2ImportPanel } from '../components/Phase5SystemPanels';
import { VirtualList } from '../components/VirtualList';

interface CleanersPageProps {
  bundle: AtlasBundle;
  onRefreshBundle?: () => void;
  onToast?: (msg: string, variant?: ToastVariant) => void;
}

type CleanerTab = 'cleaners' | 'compress' | 'games' | 'organizer';

interface CleanerExecLogEntry {
  id?: string;
  target: string;
  ok: boolean;
  message?: string;
}

interface CleanerExecSummary {
  succeeded: number;
  failed: number;
  estimatedMb: number | null;
  measuredMb: number | null;
  logs: CleanerExecLogEntry[];
}

function fmtBytesMb(bytes: number): string {
  const mb = bytes / 1_048_576;
  return mb >= 1024 ? fmtGB(mb / 1024) : `${mb.toFixed(1)} MB`;
}

function normalizeExecResult(data: any): CleanerExecSummary {
  const rawLogs: CleanerExecLogEntry[] = [];
  if (Array.isArray(data?.logs)) {
    for (const l of data.logs) {
      rawLogs.push({
        id: l.id,
        target: String(l.target ?? l.path ?? l.id ?? ''),
        ok: Boolean(l.ok),
        message: l.message || l.error || undefined,
      });
    }
  } else if (Array.isArray(data?.results)) {
    for (const r of data.results) {
      rawLogs.push({
        target: String(r.path ?? r.target ?? ''),
        ok: Boolean(r.ok),
        message: r.error || r.message || undefined,
      });
    }
  }

  const succeeded = Number(data?.moved_count ?? data?.succeeded ?? rawLogs.filter((l) => l.ok).length ?? 0);
  const failed = Number(data?.failed_count ?? data?.failed ?? rawLogs.filter((l) => !l.ok).length ?? 0);
  const estimatedMb = typeof data?.freed_mb === 'number' && Number.isFinite(data.freed_mb) ? data.freed_mb : null;
  const measuredMb =
    typeof data?.measured_freed_mb === 'number' && Number.isFinite(data.measured_freed_mb)
      ? data.measured_freed_mb
      : null;

  return {
    succeeded,
    failed,
    estimatedMb,
    measuredMb,
    logs: rawLogs,
  };
}

type SavedCleanupProfile = { id: string; name: string; item_ids: string[] };

/* ==================== #23 DEDICATED CLEANERS PANEL ==================== */
export function CleanersPanel({
  simpleMode = false,
  onRefreshBundle,
  onToast,
  onReportChange,
  previewTrigger = 0,
  initialSettings,
}: {
  simpleMode?: boolean;
  onRefreshBundle?: () => void;
  onToast?: (msg: string, variant?: ToastVariant) => void;
  onReportChange?: (report: AllCleanersReport | null) => void;
  previewTrigger?: number;
  initialSettings?: Record<string, any> | null;
}) {
  const { t } = useI18n();
  const [report, setReport] = useState<AllCleanersReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [minAgeDays, setMinAgeDays] = useState<number>(7);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);
  const [copiedCmdId, setCopiedCmdId] = useState<string | null>(null);
  const [explainTarget, setExplainTarget] = useState<WhyProtectedTarget | null>(null);

  // #149 Persisted custom cleanup profiles (settings.json saved_cleanup_profiles)
  const [customProfiles, setCustomProfiles] = useState<SavedCleanupProfile[]>(() => {
    const raw = initialSettings?.saved_cleanup_profiles;
    if (!Array.isArray(raw)) return [];
    return raw
      .filter((p: any) => p && typeof p.id === 'string' && typeof p.name === 'string' && Array.isArray(p.item_ids))
      .map((p: any) => ({ id: p.id, name: p.name, item_ids: p.item_ids.filter((x: any) => typeof x === 'string') }));
  });
  const [profileNameInput, setProfileNameInput] = useState('');
  const [editingProfileId, setEditingProfileId] = useState<string | null>(null);
  const [settingsSnapshot, setSettingsSnapshot] = useState<Record<string, any> | null>(initialSettings ?? null);

  useEffect(() => {
    if (!initialSettings || typeof initialSettings !== 'object') return;
    setSettingsSnapshot(initialSettings);
    if (Array.isArray(initialSettings.saved_cleanup_profiles)) {
      const valid = initialSettings.saved_cleanup_profiles
        .filter((p: any) => p && typeof p.id === 'string' && typeof p.name === 'string' && Array.isArray(p.item_ids))
        .map((p: any) => ({ id: p.id, name: p.name, item_ids: p.item_ids.filter((x: any) => typeof x === 'string') }));
      setCustomProfiles(valid);
    }
  }, [initialSettings]);

  const persistCustomProfiles = async (next: SavedCleanupProfile[]) => {
    setCustomProfiles(next);
    try {
      let base = settingsSnapshot;
      if (!base) {
        const cur = await apiFetch('/api/settings');
        base = cur.ok ? await cur.json().catch(() => ({})) : {};
      }
      const res = await apiFetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ...base, saved_cleanup_profiles: next.slice(0, 64) }),
      });
      if (res.ok) {
        const saved = await res.json().catch(() => null);
        if (saved && typeof saved === 'object') setSettingsSnapshot(saved);
      }
    } catch {
      setError(t('cleaners.scanFailed'));
    }
  };

  const saveCurrentProfile = async () => {
    const name = profileNameInput.trim().slice(0, 48);
    if (!name || selectedIds.size === 0) return;
    const item_ids = Array.from(selectedIds);
    const next = editingProfileId
      ? customProfiles.map((p) => (p.id === editingProfileId ? { ...p, name, item_ids } : p))
      : [...customProfiles, { id: `prof_${Date.now()}`, name, item_ids }].slice(0, 64);
    setProfileNameInput('');
    setEditingProfileId(null);
    await persistCustomProfiles(next);
    onToast?.(t('p3.profileAppliedToast', { count: item_ids.length }), 'success');
  };

  const deleteCustomProfile = async (id: string) => {
    if (editingProfileId === id) {
      setEditingProfileId(null);
      setProfileNameInput('');
    }
    await persistCustomProfiles(customProfiles.filter((p) => p.id !== id));
  };

  const applyCustomProfile = (profile: SavedCleanupProfile) => {
    const available = new Set(executableItems.map((it) => it.id));
    const next = new Set(profile.item_ids.filter((id) => available.has(id)));
    setSelectedIds(next);
    setPlan(null);
    onToast?.(t('p3.profileAppliedToast', { count: next.size }), 'success');
  };

  // Two-step server plan state
  const [planning, setPlanning] = useState(false);
  const [plan, setPlan] = useState<(CleanupPlan & { total_mb: number }) | null>(null);
  const [executing, setExecuting] = useState(false);
  const [execResult, setExecResult] = useState<CleanerExecSummary | null>(null);
  const [showExecLogs, setShowExecLogs] = useState(false);
  const executingRef = useRef(false);
  const scanAbortRef = useRef<AbortController | null>(null);
  const scanSeqRef = useRef(0);

  const scan = async (age = minAgeDays) => {
    scanAbortRef.current?.abort();
    const controller = new AbortController();
    scanAbortRef.current = controller;
    const seq = ++scanSeqRef.current;
    setLoading(true);
    setError(null);
    setPlan(null);
    try {
      const res = await apiFetch(`/api/cleaners/scan?min_age_days=${encodeURIComponent(age)}`, {
        signal: controller.signal,
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data: AllCleanersReport = await res.json();
      if (controller.signal.aborted || seq !== scanSeqRef.current) return;
      setReport(data);
      onReportChange?.(data);
      const initial = new Set<string>();
      (data.reports || []).forEach((r) => {
        (r.items || []).forEach((it) => {
          if (it.preselected && isExecutableCleanerItem(it)) {
            initial.add(it.id);
          }
        });
      });
      setSelectedIds(initial);
    } catch (e: any) {
      if (controller.signal.aborted || seq !== scanSeqRef.current || e?.name === 'AbortError') return;
      setError(e?.message || t('cleaners.scanFailed'));
    } finally {
      if (seq === scanSeqRef.current) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    void scan();
    return () => {
      scanAbortRef.current?.abort();
    };
  }, []);

  const allItems: CleanerItem[] = useMemo(
    () => (report?.reports || []).flatMap((r) => [...(r.items || []), ...(r.info_items || [])]),
    [report]
  );

  const executableItems: CleanerItem[] = useMemo(
    () => allItems.filter(isExecutableCleanerItem),
    [allItems]
  );

  const totalExecutableBytes = useMemo(
    () => executableItems.reduce((acc, it) => acc + (it.size_bytes || 0), 0),
    [executableItems]
  );

  const precisionItems: PrecisionFilterItem[] = useMemo(
    () =>
      executableItems.map((it) => ({
        id: it.id,
        path: it.path,
        name: it.label,
        sizeBytes: it.size_bytes,
        ageDays: it.age_days ?? null,
      })),
    [executableItems]
  );

  const filteredItemIdSet = useMemo(() => {
    const { matched } = filterPrecisionItems(precisionItems, precisionFilter);
    return new Set(matched.map((m) => m.id));
  }, [precisionItems, precisionFilter]);

  const selectedItems = useMemo(
    () => executableItems.filter((it) => selectedIds.has(it.id)),
    [executableItems, selectedIds]
  );

  const hiddenSelectedItems = useMemo(
    () => selectedItems.filter((it) => !filteredItemIdSet.has(it.id)),
    [selectedItems, filteredItemIdSet]
  );

  const selectedBytes = useMemo(
    () => selectedItems.reduce((acc, it) => acc + (it.size_bytes || 0), 0),
    [selectedItems]
  );

  const applyCleanupProfile = (preset: 'quick_safe' | 'dev_cache' | 'deep_review') => {
    const next = new Set<string>();
    for (const it of executableItems) {
      const text = `${it.cleaner} ${it.subcategory} ${it.label} ${it.path}`.toLowerCase();
      if (preset === 'quick_safe' && it.risk === 'safe') next.add(it.id);
      else if (preset === 'dev_cache' && /(cache|npm|pip|cargo|node|gradle|maven|docker|temp|build|target)/.test(text)) next.add(it.id);
      else if (preset === 'deep_review' && (it.risk === 'safe' || it.risk === 'moderate')) next.add(it.id);
    }
    setSelectedIds(next);
    setPlan(null);
    onToast?.(t('p3.profileAppliedToast', { count: next.size }), 'success');
  };

  const buildPlan = async () => {
    if (selectedItems.length === 0) return;
    setPlanning(true);
    setError(null);
    setExecResult(null);
    setShowExecLogs(false);
    try {
      // Build server-validated plan via /api/cleaners/plan
      const res = await apiFetch('/api/cleaners/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ min_age_days: minAgeDays, selected_candidate_ids: selectedItems.map((item) => item.id) }),
      });
      const raw = await res.json().catch(() => null);
      if (!res.ok) {
        const msg = raw && typeof raw === 'object' && typeof (raw as any).error === 'string'
          ? (raw as any).error
          : `${t('cleaners.planFailed')} (HTTP ${res.status})`;
        throw new Error(msg);
      }
      const data = parseCleanupPlan(raw);
      const wanted = new Set(selectedItems.map((item) => item.id));
      if (data.items.length !== wanted.size || data.items.some((item) => !wanted.has(item.id))) {
        throw new Error(t('cleaners.planStale'));
      }
      const totalMb = data.items.filter(isEligibleRecycleItem).reduce((sum, item) => sum + item.size_mb, 0);
      setPlan({ ...data, total_mb: totalMb });
    } catch (e: any) {
      setError(e?.message || t('cleaners.planFailed'));
    } finally {
      setPlanning(false);
    }
  };

  const executePlan = async () => {
    if (!plan || executing || executingRef.current) return;
    const approvedIds = plan.items.filter(isEligibleRecycleItem).map((item) => item.id);
    if (!approvedIds.length) return;
    executingRef.current = true;
    setExecuting(true);
    setError(null);
    try {
      const res = await apiFetch('/api/recycle', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          confirmed: true,
          plan_id: plan.plan_id,
          item_ids: approvedIds,
        }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || data.error) {
        throw new Error(data.error || t('cleaners.execFailed'));
      }
      const summary = normalizeExecResult(data);
      setExecResult(summary);
      setShowExecLogs(summary.failed > 0);
      setPlan(null);
      if (summary.succeeded === 0 && summary.failed > 0) {
        onToast?.(t('cleaners.toastFailed', { failed: summary.failed }), 'error');
      } else if (summary.failed > 0) {
        onToast?.(t('cleaners.toastPartial', { succeeded: summary.succeeded, failed: summary.failed }), 'warning');
      } else {
        onToast?.(t('cleaners.toastMoved', { count: summary.succeeded }), 'success');
      }
      onRefreshBundle?.();
      void scan();
    } catch (e: any) {
      setError(e?.message || t('cleaners.execFailed'));
    } finally {
      executingRef.current = false;
      setExecuting(false);
    }
  };

  const toggleItem = (id: string, checked: boolean) => {
    setPlan(null);
    const next = new Set(selectedIds);
    if (checked) next.add(id);
    else next.delete(id);
    setSelectedIds(next);
  };

  const handleCopyCommand = async (id: string, cmd: string) => {
    const ok = await copyToClipboard(cmd);
    if (ok) {
      setCopiedCmdId(id);
      onToast?.(t('cleaners.commandCopied'), 'success');
      setTimeout(() => setCopiedCmdId((cur) => (cur === id ? null : cur)), 1800);
    }
  };

  useEffect(() => {
    if (previewTrigger > 0 && selectedItems.length > 0 && !planning) {
      void buildPlan();
    }
  }, [previewTrigger]);

  const execBannerTone = execResult
    ? execResult.succeeded === 0 && execResult.failed > 0
      ? 'error'
      : execResult.failed > 0
      ? 'warning'
      : 'success'
    : 'success';

  return (
    <div className="space-y-4">
      <BentoCard
        title={simpleMode ? t('quickClean.cleanersSimpleTitle') : t('cleaners.title')}
        subtitle={simpleMode ? t('quickClean.cleanersSimpleSub') : t('cleaners.subtitle')}
        action={
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="cleaner-min-age" className="text-xs text-slate-600">
              {t('cleaners.minAgeLabel')}
            </label>
            <input
              id="cleaner-min-age"
              type="number"
              min={0}
              max={365}
              value={minAgeDays}
              onChange={(e) => setMinAgeDays(Math.max(0, Number(e.target.value) || 0))}
              className="w-16 min-h-[40px] rounded-xl border border-slate-200 bg-white px-2 py-1 text-xs font-mono"
              dir="ltr"
            />
            <button
              type="button"
              disabled={loading}
              onClick={() => scan(minAgeDays)}
              className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3.5 py-2 text-xs font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
              {t('cleaners.rescanBtn')}
            </button>
          </div>
        }
      >
        {error && (
          <div role="alert" className="mb-3 rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800 flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        {execResult && (
          <div
            role={execBannerTone === 'error' ? 'alert' : 'status'}
            aria-live={execBannerTone === 'error' ? 'assertive' : 'polite'}
            data-result-tone={execBannerTone}
            className={`mb-3 rounded-xl border p-3 text-xs space-y-2 ${
              execBannerTone === 'error'
                ? 'border-rose-300 bg-rose-50 text-rose-900'
                : execBannerTone === 'warning'
                ? 'border-amber-300 bg-amber-50 text-amber-950'
                : 'border-blue-200 bg-blue-50/70 text-blue-900'
            }`}
          >
            <div className="flex flex-wrap items-start justify-between gap-2">
              <div className="flex items-start gap-2">
                {execBannerTone === 'success' ? (
                  <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0 mt-0.5" aria-hidden="true" />
                ) : (
                  <AlertTriangle
                    className={`h-4 w-4 shrink-0 mt-0.5 ${
                      execBannerTone === 'error' ? 'text-rose-600' : 'text-amber-600'
                    }`}
                    aria-hidden="true"
                  />
                )}
                <div className="space-y-0.5">
                  <div className="font-semibold">
                    {execBannerTone === 'error'
                      ? t('cleaners.resultFailed', { failed: execResult.failed })
                      : execBannerTone === 'warning'
                      ? t('cleaners.resultPartial', {
                          succeeded: execResult.succeeded,
                          failed: execResult.failed,
                        })
                      : t('cleaners.resultSuccess', { succeeded: execResult.succeeded })}
                  </div>
                  {(execResult.estimatedMb !== null || execResult.measuredMb !== null) && (
                    <div className="font-mono text-[11px] opacity-90" dir="ltr">
                      {t('cleaners.resultMetrics', {
                        estimated: execResult.estimatedMb ?? 0,
                        measured: execResult.measuredMb ?? 0,
                      })}
                    </div>
                  )}
                </div>
              </div>

              {execResult.logs.length > 0 && (
                <button
                  type="button"
                  aria-expanded={showExecLogs}
                  onClick={() => setShowExecLogs((v) => !v)}
                  className="inline-flex items-center gap-1 rounded-lg border border-current/20 bg-white/70 px-2.5 py-1 text-[11px] font-semibold cursor-pointer shrink-0"
                >
                  {showExecLogs ? (
                    <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
                  ) : (
                    <ChevronRight className="h-3.5 w-3.5 rtl:rotate-180" aria-hidden="true" />
                  )}
                  {showExecLogs
                    ? t('cleaners.hideDetails')
                    : t('cleaners.showDetails', { count: execResult.logs.length })}
                </button>
              )}
            </div>

            {showExecLogs && execResult.logs.length > 0 && (
              <ul className="max-h-48 overflow-y-auto space-y-1 border-t border-current/15 pt-2 text-[11px]">
                {execResult.logs.map((entry, idx) => (
                  <li
                    key={`${entry.id || entry.target}-${idx}`}
                    className="flex flex-wrap items-start justify-between gap-2 rounded-lg bg-white/80 px-2.5 py-1.5 border border-slate-200/70"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="font-mono text-slate-800 break-all" dir="ltr">
                        {entry.target}
                      </div>
                      {entry.message && (
                        <div className={entry.ok ? 'text-slate-600' : 'text-rose-700 font-medium'}>
                          {entry.message}
                        </div>
                      )}
                    </div>
                    <Badge tone={entry.ok ? 'blue' : 'coral'}>
                      {entry.ok ? t('cleaners.statusCleaned') : t('cleaners.statusSkipped')}
                    </Badge>
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}

        {loading ? (
          <div role="status" className="py-10 text-center text-xs text-slate-500 flex items-center justify-center gap-2">
            <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
            {t('cleaners.scanning')}
          </div>
        ) : !report || (report.reports || []).length === 0 || allItems.length === 0 ? (
          <div className="py-8 text-center text-xs text-slate-500">
            {t('cleaners.empty')}
          </div>
        ) : (
          <div className="space-y-4">
            {/* #149 Saved Cleanup Profiles (always dry-run first, persisted in settings.json) */}
            <div className="flex flex-wrap items-center gap-2 rounded-xl border border-slate-100 bg-slate-50/70 px-3 py-2 text-xs min-w-0">
              <span className="font-semibold text-slate-600">{t('p3.profilesLabel')}</span>
              {([
                { id: 'quick_safe', label: t('p3.profileQuickSafe') },
                { id: 'dev_cache', label: t('p3.profileDevCache') },
                { id: 'deep_review', label: t('p3.profileDeepReview') },
              ] as const).map((p) => (
                <button
                  key={p.id}
                  type="button"
                  onClick={() => applyCleanupProfile(p.id)}
                  className="rounded-lg border border-blue-200 bg-white px-2.5 py-1 text-[11px] font-semibold text-blue-700 hover:bg-blue-50 cursor-pointer"
                >
                  {p.label}
                </button>
              ))}
              {customProfiles.map((cp) => (
                <span key={cp.id} className="inline-flex items-center gap-1 rounded-lg border border-violet-200 bg-white px-2 py-0.5 text-[11px]">
                  <button
                    type="button"
                    onClick={() => applyCustomProfile(cp)}
                    className="font-semibold text-violet-700 hover:underline cursor-pointer"
                  >
                    {cp.name}
                  </button>
                  <button
                    type="button"
                    aria-label={`Edit ${cp.name}`}
                    onClick={() => { setEditingProfileId(cp.id); setProfileNameInput(cp.name); }}
                    className="text-slate-400 hover:text-blue-600 cursor-pointer px-0.5"
                  >
                    ✎
                  </button>
                  <button
                    type="button"
                    aria-label={`Delete ${cp.name}`}
                    onClick={() => { void deleteCustomProfile(cp.id); }}
                    className="text-slate-400 hover:text-rose-600 cursor-pointer px-0.5"
                  >
                    ×
                  </button>
                </span>
              ))}
              <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                <input
                  type="text"
                  value={profileNameInput}
                  onChange={(e) => setProfileNameInput(e.target.value)}
                  placeholder="Profile name"
                  aria-label="Cleanup profile name"
                  className="w-32 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px]"
                />
                <button
                  type="button"
                  disabled={!profileNameInput.trim() || selectedIds.size === 0}
                  onClick={() => { void saveCurrentProfile(); }}
                  className="rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-semibold text-slate-700 hover:bg-slate-100 disabled:opacity-50 cursor-pointer"
                >
                  {editingProfileId ? 'Update' : 'Save'}
                </button>
                {editingProfileId && (
                  <button
                    type="button"
                    onClick={() => { setEditingProfileId(null); setProfileNameInput(''); }}
                    className="rounded-lg px-2 py-1 text-[11px] text-slate-500 hover:text-slate-800 cursor-pointer"
                  >
                    {t('cleaners.cancelBtn')}
                  </button>
                )}
              </div>
              <span className="text-[10px] text-slate-500">{t('p3.profilesDryRunNote')}</span>
            </div>

            {/* Summary Strip */}
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-slate-50 border border-slate-100 p-3 text-xs">
              <div className="flex flex-wrap items-center gap-3">
                <span>
                  {t('cleaners.totalReclaimable')}{' '}
                  <strong className="text-blue-700" dir="ltr">{fmtBytesMb(totalExecutableBytes)}</strong>{' '}
                  ({t('cleaners.itemsCount', { count: executableItems.length })})
                </span>
                <span>
                  {t('cleaners.selectedLabel')}{' '}
                  <strong className="text-slate-900" dir="ltr">{selectedItems.length} ({fmtBytesMb(selectedBytes)})</strong>
                </span>
              </div>
              <button
                type="button"
                disabled={selectedItems.length === 0 || planning}
                onClick={buildPlan}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
              >
                <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                {planning ? t('cleaners.generatingPlan') : t('cleaners.previewPlanBtn', { count: selectedItems.length })}
              </button>
            </div>

            {/* #65 Precision Filter Bar for Cleaners */}
            {precisionItems.length > 0 && (
              <PrecisionFilterBar
                title={t('cleaners.precisionTitle')}
                items={precisionItems}
                selectedIds={selectedIds}
                filter={precisionFilter}
                onChangeFilter={(nextFilter) => {
                  setPlan(null);
                  setPrecisionFilter(nextFilter);
                }}
                onSelectMatching={(ids) => {
                  setPlan(null);
                  const next = new Set(selectedIds);
                  ids.forEach((id) => next.add(id));
                  setSelectedIds(next);
                }}
                onDeselectMatching={(ids) => {
                  setPlan(null);
                  const next = new Set(selectedIds);
                  ids.forEach((id) => next.delete(id));
                  setSelectedIds(next);
                }}
              />
            )}

            {hiddenSelectedItems.length > 0 && (
              <div
                role="status"
                className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-900"
              >
                <span>{t('cleaners.hiddenSelectedNotice', { count: hiddenSelectedItems.length })}</span>
                <button
                  type="button"
                  onClick={() => {
                    setPlan(null);
                    const next = new Set(selectedIds);
                    hiddenSelectedItems.forEach((it) => next.delete(it.id));
                    setSelectedIds(next);
                  }}
                  className="rounded-lg border border-amber-300 bg-white px-2.5 py-1 text-[11px] font-semibold text-amber-900 hover:bg-amber-100 cursor-pointer"
                >
                  {t('cleaners.deselectHiddenBtn', { count: hiddenSelectedItems.length })}
                </button>
              </div>
            )}

            {/* Two-step Server Plan Confirmation Card */}
            {plan && (
              <div role="region" aria-label={t('cleaners.planRegionAria')} className="rounded-2xl border-2 border-blue-300 bg-blue-50/50 p-4 space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="text-xs font-bold text-blue-900">
                      {t('cleaners.planReadyTitle', { id: plan.plan_id })}
                    </div>
                    <div className="text-[11px] text-blue-800">
                      {t('cleaners.planReadySub', {
                        count: plan.items.filter(isEligibleRecycleItem).length,
                        size: plan.total_mb >= 1024 ? fmtGB(plan.total_mb / 1024) : `${plan.total_mb.toFixed(1)} MB`,
                      })}
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => setPlan(null)}
                      className="min-h-[44px] rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                    >
                      {t('cleaners.cancelBtn')}
                    </button>
                    <button
                      type="button"
                      disabled={executing || !plan.items.some(isEligibleRecycleItem)}
                      onClick={executePlan}
                      className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 disabled:opacity-50 cursor-pointer"
                    >
                      <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                      {executing ? t('cleaners.movingBtn') : t('cleaners.confirmMoveBtn')}
                    </button>
                  </div>
                </div>
                <ul className="mt-3 max-h-48 overflow-y-auto space-y-1 text-xs">
                  {plan.items.map((item) => (
                    <li key={item.id} className="break-all">
                      <span className="font-mono" dir="ltr">{item.target}</span>
                      {!isEligibleRecycleItem(item) && (
                        <span className="inline-flex flex-wrap items-center gap-1.5 text-rose-700 ms-1">
                          <span>· {item.blocked_reason || t('cleaners.unavailable')}</span>
                          {item.blocked_reason && (
                            <button
                              type="button"
                              onClick={() =>
                                setExplainTarget({
                                  path: item.target,
                                  block_code: item.block_code,
                                  blocked_reason: item.blocked_reason,
                                  offending_path: item.offending_path,
                                  remediation_hint: item.remediation_hint,
                                })
                              }
                              aria-label={t('whyProtected.buttonAria', { path: item.target })}
                              className="rounded-md border border-violet-300 bg-violet-50 px-1.5 py-0.5 text-[10px] font-semibold text-violet-800 hover:bg-violet-100 cursor-pointer"
                            >
                              {t('whyProtected.button')}
                            </button>
                          )}
                        </span>
                      )}
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {/* Category Groups */}
            <div className="space-y-3">
              {report.reports.map((cat) => {
                const catAllItems = [...(cat.items || []), ...(cat.info_items || [])];
                const visibleItems = catAllItems.filter(
                  (it) => !isExecutableCleanerItem(it) || filteredItemIdSet.has(it.id)
                );
                if (visibleItems.length === 0) return null;
                const catExecutableItems = catAllItems.filter(isExecutableCleanerItem);
                const catExecutableBytes = catExecutableItems.reduce((acc, it) => acc + (it.size_bytes || 0), 0);
                return (
                  <div key={cat.cleaner} className="rounded-2xl border border-slate-200/80 bg-white p-4 space-y-2.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <span className="text-xs font-bold text-slate-900 capitalize">{cat.cleaner.replace(/_/g, ' ')}</span>
                        <Badge tone="blue">{t('cleaners.itemsCount', { count: visibleItems.length })}</Badge>
                      </div>
                      <span className="font-mono text-xs font-bold text-blue-700" dir="ltr">
                        {fmtBytesMb(catExecutableBytes)}
                      </span>
                    </div>
                    <div className="space-y-1.5">
                      {(() => {
                        const renderCleanerRow = (it: CleanerItem) => {
                        const isExecutable = isExecutableCleanerItem(it);
                        const isGuidedCli = isGuidedCliCleanerItem(it) || (!isExecutable && !!it.command_preview && !it.blocked_reason);

                        if (isGuidedCli && it.command_preview) {
                          const isCopied = copiedCmdId === it.id;
                          return (
                            <div
                              key={it.id}
                              className="flex flex-col sm:flex-row sm:items-start justify-between gap-3 rounded-xl border border-violet-200/80 bg-violet-50/40 px-3 py-2.5 text-xs"
                            >
                              <div className="flex items-start gap-2.5 min-w-0 flex-1">
                                <Terminal className="mt-0.5 h-4 w-4 text-violet-600 shrink-0" aria-hidden="true" />
                                <div className="min-w-0 flex-1 space-y-1">
                                  <div className="flex flex-wrap items-center gap-1.5">
                                    <span className="font-semibold text-slate-900">{it.label}</span>
                                    <Badge tone="violet">{t('cleaners.guidedCliBadge')}</Badge>
                                    <RiskBadge risk={it.risk} />
                                    {it.requires_admin && <Badge tone="amber">{t('cleaners.adminBadge')}</Badge>}
                                  </div>
                                  <div className="font-mono text-[10px] text-slate-500 truncate" dir="ltr">
                                    {it.path}
                                  </div>
                                  <div className="text-[11px] text-slate-600">{it.reason}</div>
                                  <div className="flex flex-wrap items-center gap-2 pt-1">
                                    <code
                                      className="rounded-lg bg-slate-900 px-2.5 py-1 font-mono text-[11px] text-slate-100 break-all"
                                      dir="ltr"
                                    >
                                      {it.command_preview}
                                    </code>
                                    <button
                                      type="button"
                                      onClick={() => handleCopyCommand(it.id, it.command_preview!)}
                                      className="inline-flex items-center gap-1 rounded-lg border border-violet-300 bg-white px-2.5 py-1 text-[11px] font-semibold text-violet-800 hover:bg-violet-50 cursor-pointer shrink-0"
                                    >
                                      {isCopied ? (
                                        <Check className="h-3 w-3 text-emerald-600" aria-hidden="true" />
                                      ) : (
                                        <Copy className="h-3 w-3" aria-hidden="true" />
                                      )}
                                      {isCopied ? t('cleaners.commandCopied') : t('cleaners.copyCommand')}
                                    </button>
                                  </div>
                                </div>
                              </div>
                              <span className="font-mono font-semibold text-slate-700 shrink-0" dir="ltr">
                                {fmtBytesMb(it.size_bytes)}
                              </span>
                            </div>
                          );
                        }

                        if (!isExecutable && !it.blocked_reason) {
                          return (
                            <div
                              key={it.id}
                              className="flex items-start justify-between gap-3 rounded-xl border border-slate-100 bg-slate-50/40 px-3 py-2 text-xs opacity-80"
                            >
                              <div className="min-w-0">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <span className="font-semibold text-slate-900">{it.label}</span>
                                  <Badge tone="neutral">{t('cleaners.infoOnlyBadge')}</Badge>
                                  {it.requires_admin && <Badge tone="amber">{t('cleaners.adminBadge')}</Badge>}
                                </div>
                                <div className="font-mono text-[10px] text-slate-500 truncate" dir="ltr">
                                  {it.path}
                                </div>
                                <div className="text-[11px] text-slate-600 mt-0.5">{it.reason}</div>
                              </div>
                              <span className="font-mono font-semibold text-slate-700 shrink-0" dir="ltr">
                                {fmtBytesMb(it.size_bytes)}
                              </span>
                            </div>
                          );
                        }

                        const disabled = !isExecutable;
                        const checked = isExecutable && selectedIds.has(it.id);
                        return (
                          <label
                            key={it.id}
                            data-atlas-row=""
                            tabIndex={0}
                            className={`flex items-start justify-between gap-3 rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 ${
                              disabled ? 'opacity-60' : 'cursor-pointer hover:bg-blue-50/30'
                            }`}
                          >
                            <div className="flex items-start gap-2.5 min-w-0">
                              <input
                                type="checkbox"
                                disabled={disabled}
                                checked={checked}
                                onChange={(e) => toggleItem(it.id, e.target.checked)}
                                aria-label={t('cleaners.selectAria', { label: it.label })}
                                className="mt-0.5 h-4 w-4 rounded accent-blue-600 cursor-pointer shrink-0"
                              />
                              <div className="min-w-0">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <span className="font-semibold text-slate-900">{it.label}</span>
                                  <RiskBadge risk={it.risk} />
                                  {it.requires_admin && <Badge tone="amber">{t('cleaners.adminBadge')}</Badge>}
                                  {it.blocked_reason && (
                                    <button
                                      type="button"
                                      onClick={(e) => {
                                        e.preventDefault();
                                        e.stopPropagation();
                                        setExplainTarget({
                                          path: it.path,
                                          blocked_reason: it.blocked_reason,
                                        });
                                      }}
                                      aria-label={t('whyProtected.buttonAria', { path: it.path })}
                                      className="inline-flex items-center gap-1 rounded-full border border-rose-300 bg-rose-50 px-2 py-0.5 text-[10px] font-semibold text-rose-800 hover:bg-rose-100 cursor-pointer"
                                    >
                                      {t('cleaners.blockedBadge')} · {t('whyProtected.button')}
                                    </button>
                                  )}
                                </div>
                                <div className="font-mono text-[10px] text-slate-500 truncate" dir="ltr">
                                  {it.path}
                                </div>
                                <div className="text-[11px] text-slate-600 mt-0.5">
                                  {it.blocked_reason ? `${it.reason} — ${it.blocked_reason}` : it.reason}
                                </div>
                              </div>
                            </div>
                            <span className="font-mono font-semibold text-slate-800 shrink-0" dir="ltr">
                              {fmtBytesMb(it.size_bytes)}
                            </span>
                          </label>
                        );
                        };
                        return visibleItems.length > 80 ? (
                          <VirtualList
                            items={visibleItems}
                            rowHeight={76}
                            ariaLabel={cat.cleaner}
                            getKey={(it) => it.id}
                            renderRow={renderCleanerRow}
                          />
                        ) : (
                          visibleItems.map(renderCleanerRow)
                        );
                      })()}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </BentoCard>
      <WhyProtectedModal target={explainTarget} onClose={() => setExplainTarget(null)} />
    </div>
  );
}

interface RulePackSummary {
  file_name: string;
  name: string;
  rule_count: number;
  target_summary: string[];
  signature_status: 'verified_official' | 'verified_trusted' | 'untrusted_key' | 'tampered' | 'unsigned';
  publisher_pubkey_hex: string | null;
  fingerprint_blake3: string;
  trusted: boolean;
  dry_run_only: boolean;
}

export function RulePackTrustSection({
  onChanged,
  onToast,
}: {
  onChanged?: () => void;
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [packs, setPacks] = useState<RulePackSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);

  const loadPacks = async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/cleaners/rules-packs');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      setPacks(Array.isArray(data?.packs) ? data.packs : []);
    } catch (e: any) {
      setError(e?.message || t('cleaners.rulePacksLoadFailed'));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void loadPacks();
  }, []);

  const updateTrust = async (action: 'trust' | 'revoke', pack: RulePackSummary) => {
    if (!pack.publisher_pubkey_hex) return;
    setBusyKey(pack.publisher_pubkey_hex);
    setError(null);
    try {
      const res = await apiFetch('/api/cleaners/rules-trust', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ action, pubkey_hex: pack.publisher_pubkey_hex, label: pack.name }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      await loadPacks();
      onChanged?.();
      onToast?.(t(action === 'trust' ? 'cleaners.rulePacksTrustBtn' : 'cleaners.rulePacksRevokeBtn'), 'success');
    } catch (e: any) {
      setError(e?.message || t('cleaners.rulePacksLoadFailed'));
    } finally {
      setBusyKey(null);
    }
  };

  const toneForStatus = (status: RulePackSummary['signature_status']): 'blue' | 'amber' | 'coral' | 'neutral' => {
    if (status === 'verified_official' || status === 'verified_trusted') return 'blue';
    if (status === 'tampered') return 'coral';
    if (status === 'untrusted_key') return 'amber';
    return 'neutral';
  };

  return (
    <BentoCard title={t('cleaners.rulePacksTitle')} subtitle={t('cleaners.rulePacksSub')}>
      {error && (
        <div role="alert" className="mb-2 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs text-rose-800">
          {error}
        </div>
      )}
      {loading ? (
        <div className="text-xs text-slate-500">{t('globalFiles.loading')}</div>
      ) : packs.length === 0 ? (
        <div className="text-xs text-slate-500">{t('cleaners.rulePacksEmpty')}</div>
      ) : (
        <div className="space-y-2.5">
          {packs.map((pack) => (
            <div key={pack.file_name} className="rounded-xl border border-slate-200 bg-slate-50/60 p-3 text-xs space-y-1.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                  <span className="font-semibold text-slate-900">{pack.name}</span>
                  <span className="font-mono text-[10px] text-slate-500" dir="ltr">{pack.file_name}</span>
                  <Badge tone={toneForStatus(pack.signature_status)}>
                    {t(`cleaners.rulePacksStatus.${pack.signature_status}`)}
                  </Badge>
                  {pack.dry_run_only && <Badge tone="amber">{t('cleaners.rulePacksDryRunOnly')}</Badge>}
                </div>
                {pack.publisher_pubkey_hex && pack.signature_status !== 'verified_official' && (
                  <div className="flex items-center gap-1.5 shrink-0">
                    {pack.trusted ? (
                      <button
                        type="button"
                        disabled={busyKey === pack.publisher_pubkey_hex}
                        onClick={() => void updateTrust('revoke', pack)}
                        className="rounded-lg border border-rose-300 bg-rose-50 px-2.5 py-1 text-[11px] font-semibold text-rose-800 hover:bg-rose-100 disabled:opacity-50 cursor-pointer"
                      >
                        {t('cleaners.rulePacksRevokeBtn')}
                      </button>
                    ) : (
                      <button
                        type="button"
                        disabled={busyKey === pack.publisher_pubkey_hex || pack.signature_status === 'tampered'}
                        onClick={() => void updateTrust('trust', pack)}
                        className="rounded-lg border border-blue-300 bg-blue-50 px-2.5 py-1 text-[11px] font-semibold text-blue-800 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
                      >
                        {t('cleaners.rulePacksTrustBtn')}
                      </button>
                    )}
                  </div>
                )}
              </div>
              <div className="text-[11px] text-slate-600 font-mono break-all" dir="ltr">
                {t('cleaners.rulePacksFingerprint')}: {pack.fingerprint_blake3}
              </div>
              {pack.target_summary.length > 0 && (
                <div className="text-[11px] text-slate-600 break-all">
                  <span className="font-semibold">{t('cleaners.rulePacksTargets')}:</span>{' '}
                  <span className="font-mono" dir="ltr">{pack.target_summary.join(', ')}</span>
                </div>
              )}
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #24 NTFS LZX FOLDER COMPRESSION PANEL ==================== */
export function FolderCompressionPanel({ onToast }: { onToast?: (msg: string, variant?: ToastVariant) => void }) {
  const { t } = useI18n();
  const [folderPath, setFolderPath] = useState('');
  const [minAgeDays, setMinAgeDays] = useState(90);
  const [algo, setAlgo] = useState<'XPRESS4K' | 'XPRESS8K' | 'XPRESS16K' | 'LZX'>('XPRESS8K');
  const [entropyInfo, setEntropyInfo] = useState<{
    entropy_bits_per_byte: number;
    predicted_ratio: number;
    recommended_algo: string;
    compressible: boolean;
  } | null>(null);
  const [loading, setLoading] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [undoing, setUndoing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [previewData, setPreviewData] = useState<{
    plan_id: string;
    item_id: string;
    preview: CompressPreview;
  } | null>(null);
  const [execResult, setExecResult] = useState<{ savedMb: number } | null>(null);
  const [undoResult, setUndoResult] = useState(false);
  const busy = loading || executing || undoing;

  const resetPreview = () => {
    setPreviewData(null);
    setEntropyInfo(null);
    setError(null);
    setExecResult(null);
    setUndoResult(false);
  };

  const runPreview = async () => {
    const trimmed = folderPath.trim();
    if (!trimmed || busy) return;
    resetPreview();
    setLoading(true);
    try {
      const res = await apiFetch('/api/cleaners/compress/preview', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: trimmed, min_age_days: minAgeDays, algorithm: algo }),
      });
      const data = await res.json();
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setPreviewData(data);
      // Read Shannon entropy inline when returned by the backend
      const inlineEnt = data?.entropy ?? data?.preview;
      if (inlineEnt && typeof inlineEnt.entropy_bits_per_byte === 'number') {
        setEntropyInfo({
          entropy_bits_per_byte: inlineEnt.entropy_bits_per_byte,
          predicted_ratio: Number(inlineEnt.predicted_ratio || 1),
          recommended_algo: String(inlineEnt.recommended_algo || algo),
          compressible: Boolean(inlineEnt.compressible),
        });
      }
    } catch (e: any) {
      setPreviewData(null);
      setError(e?.message || 'Compression preview failed');
    } finally {
      setLoading(false);
    }
  };

  const runExecute = async () => {
    if (!previewData || busy || execResult) return;
    setExecuting(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/compress/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          path: previewData.preview.canonical_path,
          algorithm: algo,
          is_game: false,
          undo: false,
          confirmed: true,
        }),
      });
      const data = await res.json();
      // Accept both Phase 5 direct response ({ ok, measured_saved_mb }) and legacy plan-log response
      const legacyResult = data.logs?.find((entry: { id: string }) => entry.id === previewData.item_id);
      const savedMb = Number.isFinite(data.measured_saved_mb)
        ? data.measured_saved_mb
        : legacyResult?.measured_saved_mb;
      const legacyOk = data.failed === 0 && data.succeeded === 1 && legacyResult?.ok === true;
      const phase5Ok = data.ok === true && !('logs' in data);
      if (!res.ok || data.error || data.ok === false || (!phase5Ok && !legacyOk) ||
          !Number.isFinite(savedMb) || savedMb < 0) {
        throw new Error(data.error || legacyResult?.message || data.message || 'Compression failed');
      }
      setExecResult({ savedMb });
      onToast?.(t('compress.toastCompressed'), 'success');
    } catch (e: any) {
      setPreviewData(null);
      setError(e?.message || 'Compression execution failed');
    } finally {
      setExecuting(false);
    }
  };

  const runUndo = async () => {
    const targetPath = previewData?.preview?.canonical_path;
    if (!targetPath || busy || !execResult) return;
    setUndoing(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/compress/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          path: targetPath,
          algorithm: algo,
          is_game: false,
          undo: true,
          confirmed: true,
        }),
      });
      const data = await res.json();
      if (!res.ok || data.error || data.ok !== true) {
        throw new Error(data.error || data.message || 'Decompression undo failed');
      }
      resetPreview();
      setUndoResult(true);
      onToast?.(t('compress.toastRestored'), 'success');
    } catch (e: any) {
      setError(e?.message || 'Undo failed');
    } finally {
      setUndoing(false);
    }
  };

  const pv = previewData?.preview;

  return (
    <BentoCard title={t('compress.title')} subtitle={t('compress.subtitle')}>
      <div className="space-y-4">
        <div className="flex flex-col sm:flex-row gap-2">
          <input
            type="text"
            aria-label={t('compress.pathAria')}
            value={folderPath}
            disabled={busy}
            onChange={(e) => { resetPreview(); setFolderPath(e.target.value); }}
            placeholder={t('compress.pathPlaceholder')}
            className="flex-1 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-mono text-slate-800"
            dir="ltr"
          />
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="compress-algo" className="text-xs text-slate-600 shrink-0">
              {t('p5.algoLabel')}
            </label>
            <select
              id="compress-algo"
              value={algo}
              disabled={busy}
              onChange={(e) => { resetPreview(); setAlgo(e.target.value as any); }}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-2 text-xs font-mono"
              dir="ltr"
            >
              <option value="XPRESS4K">XPRESS4K</option>
              <option value="XPRESS8K">XPRESS8K</option>
              <option value="XPRESS16K">XPRESS16K</option>
              <option value="LZX">LZX</option>
            </select>
            <label htmlFor="compress-min-age" className="text-xs text-slate-600 shrink-0">
              {t('compress.minAgeLabel')}
            </label>
            <input
              id="compress-min-age"
              type="number"
              min={0}
              max={3650}
              value={minAgeDays}
              disabled={busy}
              onChange={(e) => { resetPreview(); setMinAgeDays(Math.max(0, Number(e.target.value) || 0)); }}
              className="w-20 rounded-xl border border-slate-200 bg-white px-2.5 py-2 text-xs font-mono"
              dir="ltr"
            />
            <button
              type="button"
              disabled={busy || !folderPath.trim()}
              onClick={runPreview}
              className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer shrink-0"
            >
              <Archive className="h-3.5 w-3.5" aria-hidden="true" />
              {loading ? t('compress.analyzing') : t('compress.previewBtn')}
            </button>
          </div>
        </div>

        {error && (
          <div role="alert" className="rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800 flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        {pv && (
          <div className="rounded-2xl border border-blue-200 bg-blue-50/40 p-4 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-bold text-slate-900 font-mono" dir="ltr">
                  {pv.canonical_path}
                </div>
                <div className="text-[11px] text-slate-600">
                  {t('compress.volumeMeta', {
                    volume: pv.volume_root,
                    fs: pv.filesystem,
                    files: pv.file_count.toLocaleString(),
                  })}
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                {entropyInfo && (
                  <Badge tone={entropyInfo.compressible ? 'blue' : 'amber'}>
                    <span dir="ltr">
                      {t('p5.entropyBadge', {
                        bits: entropyInfo.entropy_bits_per_byte.toFixed(2),
                        ratio: entropyInfo.predicted_ratio.toFixed(2),
                        algo: entropyInfo.recommended_algo,
                      })}
                    </span>
                  </Badge>
                )}
                {!entropyInfo && (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      void apiFetch('/api/phase5/compress/entropy-preview', {
                        method: 'POST',
                        headers: { 'Content-Type': 'application/json' },
                        body: JSON.stringify({ path: pv.canonical_path, algorithm: algo, min_age_days: minAgeDays }),
                      })
                        .then((r) => (r.ok ? r.json() : null))
                        .then((ent) => {
                          if (ent && typeof ent.entropy_bits_per_byte === 'number') {
                            setEntropyInfo({
                              entropy_bits_per_byte: ent.entropy_bits_per_byte,
                              predicted_ratio: Number(ent.predicted_ratio || 1),
                              recommended_algo: String(ent.recommended_algo || algo),
                              compressible: Boolean(ent.compressible),
                            });
                            if (typeof ent.command_preview === 'string' && ent.command_preview) {
                              setPreviewData((prev) =>
                                prev ? { ...prev, preview: { ...prev.preview, command_preview: ent.command_preview } } : prev
                              );
                            }
                          }
                        })
                        .catch(() => { /* ignore */ });
                    }}
                    className="rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {t('p5.entropyCheckBtn')}
                  </button>
                )}
                <Badge tone={pv.eligible_by_age ? 'blue' : 'amber'}>
                  {pv.eligible_by_age ? t('compress.eligibleBadge') : t('compress.recentBadge')}
                </Badge>
              </div>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 text-xs">
              <div className="rounded-xl bg-white border border-slate-200/80 p-3">
                <div className="text-[10px] text-slate-500">{t('compress.logicalSize')}</div>
                <div className="font-mono font-bold text-slate-900 mt-0.5" dir="ltr">
                  {fmtBytesMb(pv.logical_bytes)}
                </div>
              </div>
              <div className="rounded-xl bg-white border border-slate-200/80 p-3">
                <div className="text-[10px] text-slate-500">{t('compress.allocatedSize')}</div>
                <div className="font-mono font-bold text-slate-900 mt-0.5" dir="ltr">
                  {fmtBytesMb(pv.allocated_bytes)}
                </div>
              </div>
              <div className="rounded-xl bg-white border border-blue-200 p-3">
                <div className="text-[10px] text-blue-700">{t('compress.estimatedSavings')}</div>
                <div className="font-mono font-bold text-blue-700 mt-0.5" dir="ltr">
                  {fmtBytesMb(pv.estimated_saved_bytes)}
                </div>
              </div>
            </div>

            <div className="rounded-xl bg-slate-900 text-slate-100 p-2.5 font-mono text-[11px] overflow-x-auto" dir="ltr">
              {pv.command_preview.replace(/\/EXE:[A-Z0-9]+/i, `/EXE:${algo}`)}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy || !!execResult}
                onClick={runExecute}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
              >
                <Play className="h-3.5 w-3.5" aria-hidden="true" />
                {executing ? t('compress.compressing') : t('compress.executeBtn')}
              </button>
              <button
                type="button"
                disabled={busy || !execResult}
                onClick={runUndo}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-4 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
              >
                <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
                {undoing ? t('compress.decompressing') : t('compress.undoBtn')}
              </button>
            </div>
          </div>
        )}

        {execResult && (
          <div role="status" aria-live="polite" className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-xs text-blue-900 space-y-1">
            <div className="font-semibold flex items-center gap-1.5">
              <CheckCircle2 className="h-4 w-4 text-blue-600" aria-hidden="true" />
              {t('compress.execSuccessTitle')}
            </div>
            <div className="font-mono text-[11px]" dir="ltr">
              {t('compress.execSuccessMetrics', { succeeded: 1, saved: execResult.savedMb })}
            </div>
          </div>
        )}

        {undoResult && (
          <div role="status" aria-live="polite" className="rounded-xl border border-violet-200 bg-violet-50/70 p-3 text-xs text-violet-900 flex items-center gap-2">
            <RotateCcw className="h-4 w-4 text-violet-600 shrink-0" aria-hidden="true" />
            <span>{t('compress.undoSuccess')}</span>
          </div>
        )}
      </div>
    </BentoCard>
  );
}

/* ==================== #62 SMART FOLDER ORGANIZER PANEL ==================== */
export function SmartFolderOrganizerPanel({ onToast }: { onToast?: (msg: string, variant?: ToastVariant) => void }) {
  const { t } = useI18n();
  const [targetDir, setTargetDir] = useState('');
  const [inspectedDir, setInspectedDir] = useState('');
  const [mode, setMode] = useState<OrganizerMode>('category');
  const [keywordPrefix, setKeywordPrefix] = useState('');
  const [keywordFolder, setKeywordFolder] = useState('ProjectFiles');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [files, setFiles] = useState<OrganizerFileInput[]>([]);
  const [existingDestPaths, setExistingDestPaths] = useState<string[]>([]);
  const [execBusy, setExecBusy] = useState(false);
  const [execMsg, setExecMsg] = useState<string | null>(null);
  const [serverPlan, setServerPlan] = useState<{ plan_id: string; moves: { id: string; from: string; to: string; size_bytes: number; blocked_reason?: string | null }[] } | null>(null);
  const keywordFolderValid = isSafeOrganizerFolderName(keywordFolder);

  const previewNativeOrganizerPlan = async () => {
    if (!inspectedDir || (mode !== 'category' && mode !== 'date') || execBusy) return;
    setExecBusy(true); setError(null); setExecMsg(null);
    try {
      const planRes = await apiFetch('/api/organizer/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ root: inspectedDir, mode }),
      });
      const planData = await planRes.json().catch(() => ({}));
      if (!planRes.ok || planData.error) throw new Error(planData.error || `HTTP ${planRes.status}`);
      setServerPlan({ plan_id: planData.plan_id, moves: Array.isArray(planData.moves) ? planData.moves : [] });
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setExecBusy(false);
    }
  };

  const confirmNativeOrganizerExecute = async () => {
    if (!serverPlan || execBusy) return;
    const eligibleIds = serverPlan.moves.filter((m) => !m.blocked_reason).map((m) => m.id);
    if (eligibleIds.length === 0) {
      setExecMsg(t('p3.organizerNoMoves'));
      setServerPlan(null);
      return;
    }
    setExecBusy(true); setError(null); setExecMsg(null);
    try {
      const execRes = await apiFetch('/api/organizer/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ plan_id: serverPlan.plan_id, item_ids: eligibleIds, confirmed: true }),
      });
      const execData = await execRes.json().catch(() => ({}));
      if (!execRes.ok || execData.error) throw new Error(execData.error || `HTTP ${execRes.status}`);
      const movedCount = Number(execData.moved_count ?? eligibleIds.length);
      const msg = t('p3.organizerDone', { count: movedCount });
      setExecMsg(msg);
      setServerPlan(null);
      onToast?.(msg, 'success');
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setExecBusy(false);
    }
  };

  const inspectFolder = async (dirPath: string) => {
    const trimmed = dirPath.trim();
    if (!trimmed) return;
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/inspect-path', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: trimmed }),
      });
      const data = await res.json();
      if (!res.ok || !data.exists || !data.is_dir) {
        throw new Error(data.error || data.note || 'Folder not found or not a directory');
      }
      const children = Array.isArray(data.children) ? data.children : [];
      const directFiles: OrganizerFileInput[] = children
        .filter((c: any) => !c.is_dir)
        .map((c: any) => ({
          name: c.name,
          path: c.path,
          sizeBytes: Number(c.size_bytes || 0),
          mtime: c.mtime,
        }));
      const subdirs = children.filter((c: any) => c.is_dir && c.path).slice(0, 20);
      const subExisting: string[] = [];
      await Promise.all(
        subdirs.map(async (sub: any) => {
          try {
            const subRes = await apiFetch('/api/inspect-path', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ path: sub.path }),
            });
            if (!subRes.ok) return;
            const subData = await subRes.json();
            for (const entry of subData.children || []) {
              if (entry?.path) subExisting.push(String(entry.path));
            }
          } catch {
            // best-effort; runtime script also checks Test-Path -LiteralPath
          }
        })
      );
      setInspectedDir(trimmed);
      setFiles(directFiles);
      setExistingDestPaths(subExisting);
    } catch (e: any) {
      setInspectedDir('');
      setFiles([]);
      setExistingDestPaths([]);
      setError(e?.message || 'Failed to inspect folder');
    } finally {
      setLoading(false);
    }
  };

  const plannedMoves = useMemo(() => {
    if (!inspectedDir || files.length === 0) return [];
    if (mode === 'keyword' && !keywordFolderValid) return [];
    return buildOrganizerMovePlan(
      files,
      {
        mode,
        targetRoot: inspectedDir,
        keywordPrefix,
        keywordFolder,
      },
      existingDestPaths
    );
  }, [files, existingDestPaths, inspectedDir, mode, keywordPrefix, keywordFolder, keywordFolderValid]);

  const exportMoveScript = () => {
    if (plannedMoves.length === 0) return;
    const script = buildSafeOrganizerScript(plannedMoves);
    const blob = new Blob([script], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'atlas_organizer_plan.ps1';
    a.click();
    URL.revokeObjectURL(url);
    onToast?.(t('organizer.exportToast', { count: plannedMoves.length }), 'success');
  };

  return (
    <BentoCard
      title={t('organizer.title')}
      subtitle={t('organizer.subtitle')}
      action={<Badge tone="amber">{t('organizer.badge')}</Badge>}
    >
      <div className="space-y-4">
        <div className="flex flex-wrap gap-2">
          <input
            type="text"
            aria-label={t('organizer.targetAria')}
            value={targetDir}
            onChange={(e) => {
              setTargetDir(e.target.value);
              setInspectedDir('');
              setFiles([]);
              setExistingDestPaths([]);
              setError(null);
            }}
            placeholder={t('organizer.targetPlaceholder')}
            className="flex-1 min-w-[220px] rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-mono text-slate-800"
            dir="ltr"
          />
          <button
            type="button"
            disabled={loading || !targetDir.trim()}
            onClick={() => inspectFolder(targetDir)}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
          >
            <FolderSync className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
            {loading ? t('organizer.inspecting') : t('organizer.generateBtn')}
          </button>
        </div>

        {/* Rule Mode Selector */}
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span className="font-semibold text-slate-600">{t('organizer.ruleLabel')}</span>
          {(
            [
              { id: 'category', label: t('organizer.ruleCategory') },
              { id: 'date', label: t('organizer.ruleDate') },
              { id: 'keyword', label: t('organizer.ruleKeyword') },
            ] as const
          ).map((r) => (
            <button
              key={r.id}
              type="button"
              aria-pressed={mode === r.id}
              onClick={() => setMode(r.id)}
              className={`rounded-xl px-3 py-1.5 text-xs font-semibold cursor-pointer ${
                mode === r.id
                  ? 'bg-blue-600 text-white'
                  : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
              }`}
            >
              {r.label}
            </button>
          ))}
        </div>

        {mode === 'keyword' && (
          <div className="flex flex-wrap gap-2 text-xs">
            <input
              type="text"
              aria-label={t('organizer.keywordPrefixAria')}
              value={keywordPrefix}
              onChange={(e) => setKeywordPrefix(e.target.value)}
              placeholder={t('organizer.keywordPrefixPlaceholder')}
              className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono"
              dir="ltr"
            />
            <input
              type="text"
              aria-label={t('organizer.destFolderAria')}
              value={keywordFolder}
              onChange={(e) => setKeywordFolder(e.target.value)}
              placeholder={t('organizer.destFolderPlaceholder')}
              className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono"
              dir="ltr"
            />
            {!keywordFolderValid && (
              <span role="alert" className="w-full text-[11px] font-medium text-rose-700">
                {t('organizer.invalidFolder')}
              </span>
            )}
          </div>
        )}

        {error && (
          <div role="alert" className="rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800 flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        {plannedMoves.length > 0 && (
          <div className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-xs font-semibold text-slate-700">
                {t('organizer.previewSummary', { count: plannedMoves.length })}
              </span>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => openLocalFolder(targetDir)}
                  className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" /> {t('organizer.openFolder')}
                </button>
                <button
                  type="button"
                  onClick={exportMoveScript}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  <Download className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('organizer.exportScriptBtn', { count: plannedMoves.length })}
                </button>
                {(mode === 'category' || mode === 'date') && !serverPlan && (
                  <button
                    type="button"
                    disabled={execBusy}
                    onClick={previewNativeOrganizerPlan}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
                  >
                    <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                    {execBusy ? t('cleaners.generatingPlan') : t('p3.organizerExecBtn')}
                  </button>
                )}
              </div>
            </div>
            {serverPlan && (
              <div role="region" aria-label={t('cleaners.planRegionAria')} className="rounded-xl border-2 border-blue-300 bg-blue-50/50 p-3 space-y-2.5 text-xs">
                <div className="flex flex-wrap items-center justify-between gap-2 min-w-0">
                  <span className="font-semibold text-blue-900">
                    {t('cleaners.planReadyTitle', { id: serverPlan.plan_id })} · {serverPlan.moves.filter((m) => !m.blocked_reason).length}/{serverPlan.moves.length}
                  </span>
                  <div className="flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      onClick={() => setServerPlan(null)}
                      className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                    >
                      {t('cleaners.cancelBtn')}
                    </button>
                    <button
                      type="button"
                      disabled={execBusy || !serverPlan.moves.some((m) => !m.blocked_reason)}
                      onClick={confirmNativeOrganizerExecute}
                      className="inline-flex items-center gap-1 rounded-lg bg-emerald-600 px-3 py-1 text-xs font-semibold text-white hover:bg-emerald-700 disabled:opacity-50 cursor-pointer"
                    >
                      <Play className="h-3.5 w-3.5" aria-hidden="true" />
                      {execBusy ? t('cleaners.movingBtn') : t('p3.organizerExecBtn')}
                    </button>
                  </div>
                </div>
                <ul className="max-h-40 overflow-y-auto space-y-1 text-[11px]">
                  {serverPlan.moves.map((m) => (
                    <li key={m.id} className="flex flex-wrap items-center gap-1.5 rounded bg-white px-2 py-1 border border-slate-100 min-w-0">
                      <span className="font-mono break-all" dir="ltr">{m.from} → {m.to}</span>
                      {m.blocked_reason && <Badge tone="coral">{m.blocked_reason}</Badge>}
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {execMsg && <div role="status" className="rounded-xl border border-emerald-200 bg-emerald-50 px-3 py-2 text-xs text-emerald-900">{execMsg}</div>}

            <div className="overflow-x-auto max-h-64 overflow-y-auto rounded-xl border border-slate-200">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-slate-200 bg-slate-50 text-slate-600">
                    <th className="py-2 px-3">{t('organizer.colSource')}</th>
                    <th className="py-2 px-3">{t('organizer.colDest')}</th>
                    <th className="py-2 px-3">{t('organizer.colBucket')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-100">
                  {plannedMoves.slice(0, 80).map((m) => (
                    <tr key={m.id}>
                      <td className="py-2 px-3 font-mono text-[11px] text-slate-700 break-all" dir="ltr">
                        {m.sourcePath}
                      </td>
                      <td className="py-2 px-3 font-mono text-[11px] text-blue-700 break-all" dir="ltr">
                        {m.destPath}
                        {m.collisionResolved && (
                          <span className="ms-1.5">
                            <Badge tone="amber">{t('organizer.collisionRenamed')}</Badge>
                          </span>
                        )}
                      </td>
                      <td className="py-2 px-3">
                        <Badge tone="neutral">{m.bucket}</Badge>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </div>
    </BentoCard>
  );
}

/* ==================== COMBINED PAGE ==================== */
export function CleanersAndOrganizerPage({ onRefreshBundle, onToast }: CleanersPageProps) {
  const { t } = useI18n();
  const [tab, setTab] = useState<CleanerTab>('cleaners');
  const [initialSettings, setInitialSettings] = useState<Record<string, any> | null>(null);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        const res = await apiFetch('/api/settings');
        if (!res.ok || !active) return;
        const json = await res.json();
        if (active && json && typeof json === 'object') setInitialSettings(json);
      } catch { /* graceful fallback */ }
    })();
    return () => { active = false; };
  }, []);

  return (
    <div className="space-y-4">
      <div role="tablist" aria-label={t('cleaners.tablistAria')} className="flex flex-wrap gap-2 min-w-0">
        {(
          [
            { id: 'cleaners', label: t('cleaners.tabCleaners'), icon: Sparkles },
            { id: 'compress', label: t('cleaners.tabCompress'), icon: Archive },
            { id: 'games', label: t('p3.tabGames'), icon: Play },
            { id: 'organizer', label: t('cleaners.tabOrganizer'), icon: FolderSync },
          ] as const
        ).map(({ id, label, icon: Icon }) => (
          <button
            key={id}
            role="tab"
            type="button"
            aria-selected={tab === id}
            onClick={() => setTab(id)}
            className={`inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold cursor-pointer ${
              tab === id
                ? 'bg-blue-600 text-white shadow-xs'
                : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
            }`}
          >
            <Icon className="h-3.5 w-3.5" aria-hidden="true" />
            {label}
          </button>
        ))}
      </div>

      {tab === 'cleaners' && (
        <div className="space-y-4">
          <CleanersPanel onRefreshBundle={onRefreshBundle} onToast={onToast} initialSettings={initialSettings} />
          <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
            <InstallerAuditCard />
            <ComponentStoreCard />
          </div>
          <Phase4ProPanels />
          <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
            <CorruptFilesPanel />
            <SqliteVacuumPanel onToast={onToast} />
          </div>
          <VssWslPanel onToast={onToast} />
          <Winapp2ImportPanel onToast={onToast} />
          <RulePackTrustSection onChanged={onRefreshBundle} onToast={onToast} />
        </div>
      )}
      {tab === 'compress' && <FolderCompressionPanel onToast={onToast} />}
      {tab === 'games' && <GameCompressPanel onToast={onToast} />}
      {tab === 'organizer' && <SmartFolderOrganizerPanel onToast={onToast} />}
    </div>
  );
}
