import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Sparkles, RefreshCw, Trash2, ShieldCheck, Archive, RotateCcw,
  FolderSync, AlertTriangle, CheckCircle2, Play, FolderOpen, Download,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import {
  AllCleanersReport, AtlasBundle, CleanerItem, CleanupPlan, CompressPreview, fmtGB,
  isEligibleRecycleItem, openLocalFolder, parseCleanupPlan,
} from '../types';
import { Badge, BentoCard, RiskBadge } from '../components/UiPrimitives';
import {
  EMPTY_PRECISION_FILTER, PrecisionFilterBar, PrecisionFilterItem, PrecisionFilterState,
  filterPrecisionItems,
} from '../components/PrecisionFilterBar';
import {
  OrganizerFileInput, OrganizerMode, buildOrganizerMovePlan,
  buildSafeOrganizerScript, isSafeOrganizerFolderName,
} from '../utils/organizerPlan';

interface CleanersPageProps {
  bundle: AtlasBundle;
  onRefreshBundle?: () => void;
  onToast?: (msg: string) => void;
}

type CleanerTab = 'cleaners' | 'compress' | 'organizer';

function fmtBytesMb(bytes: number): string {
  const mb = bytes / 1_048_576;
  return mb >= 1024 ? fmtGB(mb / 1024) : `${mb.toFixed(1)} MB`;
}

/* ==================== #23 DEDICATED CLEANERS PANEL ==================== */
export function CleanersPanel({
  simpleMode = false,
  onRefreshBundle,
  onToast,
  onReportChange,
  previewTrigger = 0,
}: {
  simpleMode?: boolean;
  onRefreshBundle?: () => void;
  onToast?: (msg: string) => void;
  onReportChange?: (report: AllCleanersReport | null) => void;
  previewTrigger?: number;
}) {
  const { t } = useI18n();
  const [report, setReport] = useState<AllCleanersReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [minAgeDays, setMinAgeDays] = useState<number>(7);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);

  // Two-step server plan state
  const [planning, setPlanning] = useState(false);
  const [plan, setPlan] = useState<(CleanupPlan & { total_mb: number }) | null>(null);
  const [executing, setExecuting] = useState(false);
  const [execResult, setExecResult] = useState<any>(null);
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
          if (it.preselected && !it.info_only && !it.blocked_reason) {
            initial.add(it.id);
          }
        });
      });
      setSelectedIds(initial);
    } catch (e: any) {
      if (controller.signal.aborted || seq !== scanSeqRef.current || e?.name === 'AbortError') return;
      setError(e?.message || 'Failed to scan cleaners');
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
    () => (report?.reports || []).flatMap((r) => r.items || []),
    [report]
  );

  const precisionItems: PrecisionFilterItem[] = useMemo(
    () =>
      allItems
        .filter((it) => !it.info_only && !it.blocked_reason)
        .map((it) => ({
          id: it.id,
          path: it.path,
          name: it.label,
          sizeBytes: it.size_bytes,
          ageDays: it.age_days ?? null,
        })),
    [allItems]
  );

  const filteredItemIdSet = useMemo(() => {
    const { matched } = filterPrecisionItems(precisionItems, precisionFilter);
    return new Set(matched.map((m) => m.id));
  }, [precisionItems, precisionFilter]);

  const selectedItems = useMemo(
    () => allItems.filter((it) => selectedIds.has(it.id) && !it.info_only && !it.blocked_reason),
    [allItems, selectedIds]
  );

  const hiddenSelectedItems = useMemo(
    () => selectedItems.filter((it) => !filteredItemIdSet.has(it.id)),
    [selectedItems, filteredItemIdSet]
  );

  const selectedBytes = useMemo(
    () => selectedItems.reduce((acc, it) => acc + (it.size_bytes || 0), 0),
    [selectedItems]
  );

  const buildPlan = async () => {
    if (selectedItems.length === 0) return;
    setPlanning(true);
    setError(null);
    setExecResult(null);
    try {
      // Build server-validated plan via /api/cleaners/plan
      const res = await apiFetch('/api/cleaners/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ min_age_days: minAgeDays, selected_candidate_ids: selectedItems.map((item) => item.id) }),
      });
      const data = parseCleanupPlan(await res.json());
      if (!res.ok) throw new Error('Failed to build cleaner plan.');
      const wanted = new Set(selectedItems.map((item) => item.id));
      if (data.items.length !== wanted.size || data.items.some((item) => !wanted.has(item.id))) {
        throw new Error('Cleaner selection changed since the scan. Refresh the scan and review the selection.');
      }
      const totalMb = data.items.filter(isEligibleRecycleItem).reduce((sum, item) => sum + item.size_mb, 0);
      setPlan({ ...data, total_mb: totalMb });
    } catch (e: any) {
      setError(e?.message || 'Could not generate dry-run plan');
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
      const data = await res.json();
      if (!res.ok || data.error) {
        throw new Error(data.error || 'Cleanup execution failed');
      }
      setExecResult(data);
      setPlan(null);
      onToast?.(`Moved ${data.moved_count ?? data.succeeded ?? 0} cleaner item(s) to Recycle Bin`);
      onRefreshBundle?.();
      void scan();
    } catch (e: any) {
      setError(e?.message || 'Cleanup execution failed');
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

  useEffect(() => {
    if (previewTrigger > 0 && selectedItems.length > 0 && !planning) {
      void buildPlan();
    }
  }, [previewTrigger]);

  return (
    <div className="space-y-4">
      <BentoCard
        title={simpleMode ? t('quickClean.cleanersSimpleTitle') : 'Dedicated Cleaners & Safe Reclaim'}
        subtitle={
          simpleMode
            ? t('quickClean.cleanersSimpleSub')
            : 'Windows Update caches, package caches (npm/cargo/uv), creative backups (Revit/AutoCAD/Blender), and AI model caches — always via dry-run plan + Recycle Bin.'
        }
        action={
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="cleaner-min-age" className="text-xs text-slate-600">
              Min age (days):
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
              Rescan Cleaners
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
          <div role="status" aria-live="polite" className="mb-3 rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-xs text-blue-900 flex items-center gap-2">
            <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
            <span>
              Safely moved <strong>{execResult.moved_count ?? execResult.succeeded ?? 0}</strong> item(s) to Recycle Bin (recoverable from History &amp; Undo).
            </span>
          </div>
        )}

        {loading ? (
          <div role="status" className="py-10 text-center text-xs text-slate-500 flex items-center justify-center gap-2">
            <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
            Scanning reclaimable caches and backups...
          </div>
        ) : !report || (report.reports || []).length === 0 || allItems.length === 0 ? (
          <div className="py-8 text-center text-xs text-slate-500">
            No reclaimable cleaner items found matching the current age filter.
          </div>
        ) : (
          <div className="space-y-4">
            {/* Summary Strip */}
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-slate-50 border border-slate-100 p-3 text-xs">
              <div className="flex flex-wrap items-center gap-3">
                <span>
                  Total reclaimable: <strong className="text-blue-700" dir="ltr">{fmtBytesMb(report.total_cleanable_bytes)}</strong> ({report.total_items} items)
                </span>
                <span>
                  Selected: <strong className="text-slate-900" dir="ltr">{selectedItems.length} ({fmtBytesMb(selectedBytes)})</strong>
                </span>
              </div>
              <button
                type="button"
                disabled={selectedItems.length === 0 || planning}
                onClick={buildPlan}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
              >
                <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                {planning ? 'Generating Dry-Run Plan...' : `Preview Dry-Run Plan (${selectedItems.length})`}
              </button>
            </div>

            {/* #65 Precision Filter Bar for Cleaners */}
            <PrecisionFilterBar
              title="Precision Cleaner Filter"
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

            {hiddenSelectedItems.length > 0 && (
              <div
                role="status"
                className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-900"
              >
                <span>
                  {hiddenSelectedItems.length} selected cleaner item(s) are currently hidden by your filter and would still be included in a cleanup plan.
                </span>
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
                  Deselect hidden ({hiddenSelectedItems.length})
                </button>
              </div>
            )}

            {/* Two-step Server Plan Confirmation Card */}
            {plan && (
              <div role="region" aria-label="Dry-run plan preview" className="rounded-2xl border-2 border-blue-300 bg-blue-50/50 p-4 space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="text-xs font-bold text-blue-900">
                      Server-Validated Dry-Run Plan Ready ({plan.plan_id})
                    </div>
                    <div className="text-[11px] text-blue-800">
                      {plan.items.filter(isEligibleRecycleItem).length} eligible item(s) · Estimated reclaim:{' '}
                      <strong dir="ltr">{plan.total_mb >= 1024 ? fmtGB(plan.total_mb / 1024) : `${plan.total_mb.toFixed(1)} MB`}</strong> · Recycle Bin only (reversible)
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => setPlan(null)}
                      className="min-h-[44px] rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                    >
                      Cancel
                    </button>
                    <button
                      type="button"
                      disabled={executing || !plan.items.some(isEligibleRecycleItem)}
                      onClick={executePlan}
                      className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 disabled:opacity-50 cursor-pointer"
                    >
                      <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                      {executing ? 'Moving to Recycle Bin...' : 'Confirm Move to Recycle Bin'}
                    </button>
                  </div>
                </div>
                <ul className="mt-3 max-h-48 overflow-y-auto space-y-1 text-xs">
                  {plan.items.map((item) => (
                    <li key={item.id} className="break-all">
                      <span className="font-mono" dir="ltr">{item.target}</span>
                      {!isEligibleRecycleItem(item) && <span className="text-rose-700"> · {item.blocked_reason || 'Unavailable'}</span>}
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {/* Category Groups */}
            <div className="space-y-3">
              {report.reports.map((cat) => {
                const visibleItems = (cat.items || []).filter(
                  (it) => it.info_only || it.blocked_reason || filteredItemIdSet.has(it.id)
                );
                if (visibleItems.length === 0) return null;
                return (
                  <div key={cat.cleaner} className="rounded-2xl border border-slate-200/80 bg-white p-4 space-y-2.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <span className="text-xs font-bold text-slate-900 capitalize">{cat.cleaner.replace(/_/g, ' ')}</span>
                        <Badge tone="blue">{cat.item_count} items</Badge>
                      </div>
                      <span className="font-mono text-xs font-bold text-blue-700" dir="ltr">
                        {fmtBytesMb(cat.total_cleanable_bytes)}
                      </span>
                    </div>
                    <div className="space-y-1.5">
                      {visibleItems.map((it) => {
                        const disabled = it.info_only || !!it.blocked_reason;
                        const checked = selectedIds.has(it.id);
                        return (
                          <label
                            key={it.id}
                            className={`flex items-start justify-between gap-3 rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs ${
                              disabled ? 'opacity-60' : 'cursor-pointer hover:bg-blue-50/30'
                            }`}
                          >
                            <div className="flex items-start gap-2.5 min-w-0">
                              <input
                                type="checkbox"
                                disabled={disabled}
                                checked={checked}
                                onChange={(e) => toggleItem(it.id, e.target.checked)}
                                aria-label={`Select ${it.label}`}
                                className="mt-0.5 h-4 w-4 rounded accent-blue-600 cursor-pointer shrink-0"
                              />
                              <div className="min-w-0">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <span className="font-semibold text-slate-900">{it.label}</span>
                                  <RiskBadge risk={it.risk} />
                                  {it.requires_admin && <Badge tone="amber">Admin</Badge>}
                                  {it.blocked_reason && <Badge tone="coral">Blocked</Badge>}
                                </div>
                                <div className="font-mono text-[10px] text-slate-500 truncate" dir="ltr">
                                  {it.path}
                                </div>
                                <div className="text-[11px] text-slate-600 mt-0.5">{it.reason}</div>
                              </div>
                            </div>
                            <span className="font-mono font-semibold text-slate-800 shrink-0" dir="ltr">
                              {fmtBytesMb(it.size_bytes)}
                            </span>
                          </label>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </BentoCard>
    </div>
  );
}

/* ==================== #24 NTFS LZX FOLDER COMPRESSION PANEL ==================== */
export function FolderCompressionPanel({ onToast }: { onToast?: (msg: string) => void }) {
  const [folderPath, setFolderPath] = useState('');
  const [minAgeDays, setMinAgeDays] = useState(90);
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
        body: JSON.stringify({ path: trimmed, min_age_days: minAgeDays }),
      });
      const data = await res.json();
      if (!res.ok || data.error) {
        throw new Error(data.error || `HTTP ${res.status}`);
      }
      setPreviewData(data);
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
      const res = await apiFetch('/api/cleaners/compress/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          confirmed: true,
          plan_id: previewData.plan_id,
          item_ids: [previewData.item_id],
        }),
      });
      const data = await res.json();
      // The executor returns HTTP 200 for failed items too. Use the
      // per-folder measurement, independent of other activity on the drive.
      const result = data.logs?.find((entry: { id: string }) => entry.id === previewData.item_id);
      if (!res.ok || data.error || data.ok === false || data.failed !== 0 ||
          data.succeeded !== 1 || result?.ok !== true ||
          !Number.isFinite(result.measured_saved_mb) || result.measured_saved_mb < 0) {
        throw new Error(data.error || result?.message || 'Compression failed');
      }
      setExecResult({ savedMb: result.measured_saved_mb });
      onToast?.('NTFS LZX compression completed (reversible via 1-click Undo)');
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
      const res = await apiFetch('/api/cleaners/compress/undo', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ confirmed: true, path: targetPath }),
      });
      const data = await res.json();
      if (!res.ok || data.error || data.ok !== true) {
        throw new Error(data.error || data.message || 'Decompression undo failed');
      }
      resetPreview();
      setUndoResult(true);
      onToast?.('Restored folder to uncompressed state (compact /U)');
    } catch (e: any) {
      setError(e?.message || 'Undo failed');
    } finally {
      setUndoing(false);
    }
  };

  const pv = previewData?.preview;

  return (
    <BentoCard
      title="NTFS LZX Folder Compression (Zero Data Loss)"
      subtitle="Reclaim gigabytes on cold folders using Windows compact.exe /EXE:LZX with transparent 1-click Undo (compact /U). Skips system folders, cloud placeholders, and already-compressed media."
    >
      <div className="space-y-4">
        <div className="flex flex-col sm:flex-row gap-2">
          <input
            type="text"
            aria-label="Folder path to compress"
            value={folderPath}
            disabled={busy}
            onChange={(e) => { resetPreview(); setFolderPath(e.target.value); }}
            placeholder="Enter cold folder path (e.g. D:\Archives\2024)"
            className="flex-1 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-mono text-slate-800"
            dir="ltr"
          />
          <div className="flex items-center gap-2">
            <label htmlFor="compress-min-age" className="text-xs text-slate-600 shrink-0">
              Min age (d):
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
              {loading ? 'Analyzing...' : 'Preview LZX Savings'}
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
                  Volume: {pv.volume_root} ({pv.filesystem}) · {pv.file_count.toLocaleString()} files
                </div>
              </div>
              <Badge tone={pv.eligible_by_age ? 'blue' : 'amber'}>
                {pv.eligible_by_age ? 'Eligible cold folder' : 'Recently modified'}
              </Badge>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 text-xs">
              <div className="rounded-xl bg-white border border-slate-200/80 p-3">
                <div className="text-[10px] text-slate-500">Logical Size</div>
                <div className="font-mono font-bold text-slate-900 mt-0.5" dir="ltr">
                  {fmtBytesMb(pv.logical_bytes)}
                </div>
              </div>
              <div className="rounded-xl bg-white border border-slate-200/80 p-3">
                <div className="text-[10px] text-slate-500">Allocated On-Disk</div>
                <div className="font-mono font-bold text-slate-900 mt-0.5" dir="ltr">
                  {fmtBytesMb(pv.allocated_bytes)}
                </div>
              </div>
              <div className="rounded-xl bg-white border border-blue-200 p-3">
                <div className="text-[10px] text-blue-700">Estimated LZX Savings</div>
                <div className="font-mono font-bold text-blue-700 mt-0.5" dir="ltr">
                  {fmtBytesMb(pv.estimated_saved_bytes)}
                </div>
              </div>
            </div>

            <div className="rounded-xl bg-slate-900 text-slate-100 p-2.5 font-mono text-[11px] overflow-x-auto" dir="ltr">
              {pv.command_preview}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy || !!execResult}
                onClick={runExecute}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
              >
                <Play className="h-3.5 w-3.5" aria-hidden="true" />
                {executing ? 'Compressing...' : 'Execute LZX Compression'}
              </button>
              <button
                type="button"
                disabled={busy || !execResult}
                onClick={runUndo}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-4 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
              >
                <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
                {undoing ? 'Decompressing...' : '1-Click Undo (compact /U)'}
              </button>
            </div>
          </div>
        )}

        {execResult && (
          <div role="status" aria-live="polite" className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-xs text-blue-900 space-y-1">
            <div className="font-semibold flex items-center gap-1.5">
              <CheckCircle2 className="h-4 w-4 text-blue-600" aria-hidden="true" />
              Compression executed cleanly
            </div>
            <div className="font-mono text-[11px]" dir="ltr">
              Succeeded: 1 · Actual measured saved: {execResult.savedMb} MB
            </div>
          </div>
        )}

        {undoResult && (
          <div role="status" aria-live="polite" className="rounded-xl border border-violet-200 bg-violet-50/70 p-3 text-xs text-violet-900 flex items-center gap-2">
            <RotateCcw className="h-4 w-4 text-violet-600 shrink-0" aria-hidden="true" />
            <span>Folder restored to uncompressed state cleanly.</span>
          </div>
        )}
      </div>
    </BentoCard>
  );
}

/* ==================== #62 SMART FOLDER ORGANIZER PANEL ==================== */
export function SmartFolderOrganizerPanel({ onToast }: { onToast?: (msg: string) => void }) {
  const [targetDir, setTargetDir] = useState('');
  const [inspectedDir, setInspectedDir] = useState('');
  const [mode, setMode] = useState<OrganizerMode>('category');
  const [keywordPrefix, setKeywordPrefix] = useState('');
  const [keywordFolder, setKeywordFolder] = useState('ProjectFiles');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [files, setFiles] = useState<OrganizerFileInput[]>([]);
  const [existingDestPaths, setExistingDestPaths] = useState<string[]>([]);
  const keywordFolderValid = isSafeOrganizerFolderName(keywordFolder);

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
      // Inspect existing direct subfolders (bounded to 20) so collision renaming accounts for
      // files already inside destination buckets (Documents/, Images/, YYYY/MM/, etc.).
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
    onToast?.(`Exported safe PowerShell dry-run script for ${plannedMoves.length} move(s)`);
  };

  return (
    <BentoCard
      title="Smart Folder Organizer (Dry-Run Preview & Script Export)"
      subtitle="Preview category, date (YYYY/MM), or keyword sorting plans with collision-safe renaming. Dry-run preview and PowerShell script export only — no disk changes are executed automatically."
      action={<Badge tone="amber">Dry-Run Preview Only</Badge>}
    >
      <div className="space-y-4">
        <div className="flex flex-wrap gap-2">
          <input
            type="text"
            aria-label="Target folder to organize"
            value={targetDir}
            onChange={(e) => {
              setTargetDir(e.target.value);
              setInspectedDir('');
              setFiles([]);
              setExistingDestPaths([]);
              setError(null);
            }}
            placeholder="e.g. C:\Users\You\Downloads or C:\Users\You\Desktop"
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
            {loading ? 'Inspecting...' : 'Generate Dry-Run Plan'}
          </button>
        </div>

        {/* Rule Mode Selector */}
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span className="font-semibold text-slate-600">Sorting rule:</span>
          {(
            [
              { id: 'category', label: 'By Category (Documents/Images/Installers/Archives)' },
              { id: 'date', label: 'By Date (YYYY/MM)' },
              { id: 'keyword', label: 'By Project / Keyword' },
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
              aria-label="Keyword prefix to match"
              value={keywordPrefix}
              onChange={(e) => setKeywordPrefix(e.target.value)}
              placeholder="Filename keyword (e.g. invoice, client-a)"
              className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono"
              dir="ltr"
            />
            <input
              type="text"
              aria-label="Destination subfolder name"
              value={keywordFolder}
              onChange={(e) => setKeywordFolder(e.target.value)}
              placeholder="Target subfolder"
              className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono"
              dir="ltr"
            />
            {!keywordFolderValid && (
              <span role="alert" className="w-full text-[11px] font-medium text-rose-700">
                Subfolder must be a single folder name without path separators, colons, or &quot;..&quot;.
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
                Dry-run move preview: {plannedMoves.length} file(s) (zero overwrites)
              </span>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => openLocalFolder(targetDir)}
                  className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" /> Open Folder
                </button>
                <button
                  type="button"
                  onClick={exportMoveScript}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
                >
                  <Download className="h-3.5 w-3.5" aria-hidden="true" />
                  Export PowerShell Script ({plannedMoves.length})
                </button>
              </div>
            </div>

            <div className="overflow-x-auto max-h-64 overflow-y-auto rounded-xl border border-slate-200">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-slate-200 bg-slate-50 text-slate-600">
                    <th className="py-2 px-3">Source</th>
                    <th className="py-2 px-3">Destination</th>
                    <th className="py-2 px-3">Bucket</th>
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
                            <Badge tone="amber">Collision renamed</Badge>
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
  const [tab, setTab] = useState<CleanerTab>('cleaners');

  return (
    <div className="space-y-4">
      <div role="tablist" aria-label="Cleaners and compression tools" className="flex flex-wrap gap-2">
        {(
          [
            { id: 'cleaners', label: 'Dedicated Cleaners', icon: Sparkles },
            { id: 'compress', label: 'NTFS LZX Compression', icon: Archive },
            { id: 'organizer', label: 'Smart Folder Organizer', icon: FolderSync },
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

      {tab === 'cleaners' && <CleanersPanel onRefreshBundle={onRefreshBundle} onToast={onToast} />}
      {tab === 'compress' && <FolderCompressionPanel onToast={onToast} />}
      {tab === 'organizer' && <SmartFolderOrganizerPanel onToast={onToast} />}
    </div>
  );
}
