import { ViewTabs } from '../components/ViewTabs';
import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Sparkles, RefreshCw, SlidersHorizontal, ChevronDown, Trash2, ShieldCheck, Archive, RotateCcw,
  FolderSync, AlertTriangle, CheckCircle2, Play, FolderOpen, Download,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import {
  AllCleanersReport, AtlasBundle, CleanerItem, CleanupPlan, CompressPreview, fmtGB,
  isEligibleRecycleItem, openLocalFolder, parseCleanupPlan, readActionCounts,
} from '../types';
import { Badge, BentoCard, RiskBadge } from '../components/UiPrimitives';
import {
  EMPTY_PRECISION_FILTER, PrecisionFilterBar, PrecisionFilterItem, PrecisionFilterState,
  filterPrecisionItems,
} from '../components/PrecisionFilterBar';
import {
  OrganizerFileInput, OrganizerMode, buildOrganizerMovePlan, organizerPreviewScript, validOrganizerBucket,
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
function selectable(item: CleanerItem) {
  return !item.info_only && !item.blocked_reason &&
    (item.action_kind === 'recycle_file' || item.action_kind === 'recycle_dir');
}

export function CleanersPanel({
  simpleMode = false,
  firstRun = false,
  scanning = false,
  onScan,
  onRefreshBundle,
  onToast,
}: {
  simpleMode?: boolean;
  firstRun?: boolean;
  scanning?: boolean;
  onScan?: () => void;
  onRefreshBundle?: () => void;
  onToast?: (msg: string) => void;
}) {
  const { t } = useI18n();
  const [report, setReport] = useState<AllCleanersReport | null>(null);
  // A new profile has no disk snapshot. Let the user choose which scan to run first.
  const [loading, setLoading] = useState(!(simpleMode && firstRun && onScan));
  const [error, setError] = useState<string | null>(null);
  const [age, setAge] = useState('7');
  const [scannedAge, setScannedAge] = useState(7);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [planning, setPlanning] = useState(false);
  const [plan, setPlan] = useState<CleanupPlan | null>(null);
  const [executing, setExecuting] = useState(false);
  const [receipt, setReceipt] = useState<{ message: string; warning: boolean } | null>(null);
  const reviewRef = useRef<HTMLDivElement>(null);
  const previewButton = useRef<HTMLButtonElement>(null);
  const pendingPlan = useRef<AbortController | null>(null);
  const pendingScan = useRef<AbortController | null>(null);
  const submitting = useRef(false);
  const ageValid = age !== '' && Number.isInteger(+age) && +age >= 0 && +age <= 365;
  const rescanRequired = !ageValid || +age !== scannedAge;

  // A new selection, filter or age must invalidate both a visible plan and any late response.
  function invalidatePlan() {
    pendingPlan.current?.abort();
    pendingPlan.current = null;
    setPlanning(false);
    setPlan(null);
    setError(null);
  }

  async function scan() {
    if (!ageValid || submitting.current) return;
    pendingScan.current?.abort();
    const controller = new AbortController();
    pendingScan.current = controller;
    invalidatePlan();
    setLoading(true);
    setReport(null);
    setSelectedIds(new Set());
    try {
      const res = await apiFetch('/api/cleaners/scan?min_age_days=' + Number(age), { signal: controller.signal });
      if (!res.ok) throw new Error('HTTP ' + res.status);
      const data: AllCleanersReport = await res.json();
      if (controller.signal.aborted) return;
      if (!Array.isArray(data?.reports)) throw new Error(t('quickClean.scanError'));
      const rows = data.reports.flatMap(group => group.items || []);
      const initial = rows.filter(item => selectable(item) && item.risk === 'safe' &&
        item.preselected && !item.requires_admin);
      setReport(data);
      setScannedAge(Number(age));
      setSelectedIds(new Set(initial.map(item => item.id)));
    } catch (e) {
      if (!controller.signal.aborted) setError(e instanceof Error ? e.message : t('quickClean.scanError'));
    } finally {
      if (!controller.signal.aborted) setLoading(false);
    }
  }

  useEffect(() => {
    if (loading) void scan();
    return () => {
      pendingScan.current?.abort();
      pendingPlan.current?.abort();
    };
  }, []);

  useEffect(() => {
    if (!plan || executing) return;
    reviewRef.current?.focus({ preventScroll: true });
    reviewRef.current?.scrollIntoView?.({ block: 'nearest' });
    const timer = window.setTimeout(() => {
      setPlan(null);
      setError(t('quickClean.expired'));
    }, Math.max(0, plan.expiresAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [plan, executing, t]);

  const allItems = useMemo(() => (report?.reports ?? []).flatMap(group => group.items || []), [report]);
  const precisionItems = useMemo<PrecisionFilterItem[]>(() => allItems.filter(selectable).map(item => ({
    id: item.id, path: item.path, name: item.label, sizeBytes: item.size_bytes, ageDays: item.age_days ?? null,
  })), [allItems]);
  const filtered = useMemo(() => filterPrecisionItems(precisionItems, precisionFilter), [precisionItems, precisionFilter]);
  const matches = useMemo(() => new Set(filtered.matched.map(item => item.id)), [filtered]);
  // Keep hidden checks for when the filter is cleared. Only visible matches enter a review.
  const selected = useMemo(() => allItems.filter(item => selectable(item) &&
    matches.has(item.id) && selectedIds.has(item.id)), [allItems, matches, selectedIds]);
  const selectedBytes = selected.reduce((sum, item) => sum + item.size_bytes, 0);
  const matchedBytes = filtered.matched.reduce((n, item) => n + item.sizeBytes, 0);
  const hasFilters = Object.keys(precisionFilter).some(key =>
    precisionFilter[key as keyof PrecisionFilterState] !== EMPTY_PRECISION_FILTER[key as keyof PrecisionFilterState]);
  const eligible = plan?.items.filter(isEligibleRecycleItem) ?? [];
  const canPreview = !!report && !rescanRequired && !filtered.error && selected.length > 0 &&
    !loading && !planning && !executing && !scanning;

  function select(ids: string[], checked: boolean) {
    invalidatePlan();
    setSelectedIds(previous => {
      const next = new Set(previous);
      for (const id of ids) {
        if (checked) next.add(id);
        else next.delete(id);
      }
      return next;
    });
  }

  async function buildPlan() {
    if (!canPreview || pendingPlan.current || submitting.current) return;
    const controller = new AbortController();
    pendingPlan.current = controller;
    const started = Date.now();
    setPlanning(true);
    setPlan(null);
    setError(null);
    setReceipt(null);
    try {
      const res = await apiFetch('/api/cleaners/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        signal: controller.signal,
        body: JSON.stringify({ min_age_days: scannedAge, selected_candidate_ids: selected.map(item => item.id) }),
      });
      const raw = await res.json();
      if (controller.signal.aborted) return;
      const data = parseCleanupPlan(raw, started);
      const wanted = new Map(selected.map(item => [item.id, item]));
      if (!res.ok || wanted.size !== selected.length || data.items.length !== wanted.size ||
          data.items.some(item => wanted.get(item.id)?.path !== item.target ||
            wanted.get(item.id)?.action_kind !== item.kind)) {
        throw new Error(t('quickClean.changed'));
      }
      setPlan(data);
    } catch (e) {
      if (!controller.signal.aborted) setError(e instanceof Error ? e.message : t('quickClean.changed'));
    } finally {
      if (pendingPlan.current === controller) {
        pendingPlan.current = null;
        setPlanning(false);
      }
    }
  }

  async function executePlan() {
    if (!plan || !canPreview || !eligible.length || submitting.current) return;
    if (Date.now() >= plan.expiresAt) {
      setPlan(null);
      setError(t('quickClean.expired'));
      return;
    }
    submitting.current = true;
    setExecuting(true);
    setError(null);
    setReceipt(null);
    let refresh = false;
    try {
      const res = await apiFetch('/api/recycle', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ confirmed: true, plan_id: plan.plan_id, item_ids: eligible.map(item => item.id) }),
      });
      const data = await res.json();
      const counts = readActionCounts(data, eligible.length);
      if (!res.ok || !counts) throw new Error(data?.error || t('quickClean.uncertain'));
      const { succeeded: moved, failed } = counts;
      const message = t('quickClean.result', { moved, count: eligible.length });
      setReceipt({ message, warning: failed > 0 });
      if (!failed) onToast?.(message);
      refresh = true;
    } catch (e) {
      setReceipt({ message: t('quickClean.uncertain') + (e instanceof Error &&
        e.message !== t('quickClean.uncertain') ? ' ' + e.message : ''), warning: true });
      setSelectedIds(new Set());
    } finally {
      submitting.current = false;
      setExecuting(false);
      setPlan(null);
      if (refresh) {
        onRefreshBundle?.();
        void scan();
      }
    }
  }

  const waiting = loading || !report || rescanRequired;
  const idle = !loading && !report && !error;
  const needsStorage = simpleMode && firstRun && !!onScan && !precisionItems.length && !loading && !error;
  const heading = needsStorage ? t('quickClean.heroHeadlineFirstRun')
    : idle ? t('quickClean.scanCandidates')
    : loading ? t('quickClean.loading') : !report ? t('quickClean.scanError')
    : rescanRequired ? t('quickClean.applyAge')
    : !precisionItems.length ? t('quickClean.heroHeadlineClean')
    : !selected.length ? t('quickClean.none')
    : t('quickClean.heroHeadlineReclaim', { size: fmtBytesMb(selectedBytes) });
  const prompt = needsStorage ? t('quickClean.firstHelp')
    : loading ? t('quickClean.scanWait') : !report ? t('quickClean.candidateHelp')
    : t('quickClean.heroReassurance');
  return (
    <div className="min-w-0 space-y-5">
      <section className="clean-summary" aria-label={t('quickClean.heroBadge')}>
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="min-w-0 flex-1 basis-60">
            <h2 className="text-2xl sm:text-3xl font-semibold tracking-tight leading-tight" aria-live="polite">
              {heading}
            </h2>
            <p className="mt-2 text-sm leading-relaxed">{prompt}</p>
          </div>
          {needsStorage ? (
            <button type="button" className="review-action" disabled={scanning} onClick={onScan}>
              <RefreshCw className={scanning ? 'size-4 animate-spin' : 'size-4'} aria-hidden="true" />
              {scanning ? t('quickClean.ctaScanning') : t('quickClean.ctaScan')}
            </button>
          ) : !report ? (
            loading && <RefreshCw className="size-6 animate-spin" aria-hidden="true" />
          ) : (
            <button aria-busy={planning} ref={previewButton} type="button" className="review-action" disabled={!canPreview}
              onClick={plan ? () => reviewRef.current?.focus() : buildPlan}>
              {planning ? <RefreshCw className="size-5 animate-spin" aria-hidden="true" /> : <ShieldCheck className="size-5 shrink-0" aria-hidden="true" />}
              {planning ? t('quickClean.planning') : t('quickClean.ctaCleanNow', { count: selected.length })}
            </button>
          )}
        </div>
        {!waiting && !needsStorage && precisionItems.length > 0 && (
          <div className="mt-5">
            <div className="flex flex-wrap justify-between gap-2 text-sm tabular-nums">
              <span>{t('quickClean.selection', { count: selected.length, total: matches.size })}</span>
              <span>{t('quickClean.available', { size: fmtBytesMb(matchedBytes) })}</span>
            </div>
            <div className="mt-2 flex h-2 overflow-hidden rounded-full bg-white/20" aria-hidden="true">
              <span className="selection-meter bg-white rounded-full"
                style={{ width: (matchedBytes ? Math.min(100, selectedBytes / matchedBytes * 100) : 0) + '%' }} />
            </div>
          </div>
        )}
      </section>

      {receipt && (
        <div role={receipt.warning ? 'alert' : 'status'} className={receipt.warning ? 'notice warning' : 'notice success'}>
          {receipt.warning ? <AlertTriangle aria-hidden="true" /> : <CheckCircle2 aria-hidden="true" />}
          <span>{receipt.message} {receipt.warning && t('quickClean.checkHistory')}</span>
        </div>
      )}
      {error && (
        <div role="alert" className="notice warning">
          <AlertTriangle aria-hidden="true" /><span className="flex-1">{error}</span>
          {!report && <button type="button" className="underline font-semibold" onClick={scan} disabled={!ageValid || scanning}>{t('app.retry')}</button>}
        </div>
      )}

      {plan && (
        <div role="region" ref={reviewRef} tabIndex={-1} aria-label={t('quickClean.plan')}
          className="clean-review bento-card space-y-3 p-5 scroll-mt-28"
          onKeyDown={event => {
            if (event.key === 'Escape' && !executing) {
              invalidatePlan();
              previewButton.current?.focus();
            }
          }}>
          <h2 className="text-lg font-semibold">{t('quickClean.plan')}</h2>
          <div className="text-sm">
            {t('quickClean.selection', { count: eligible.length, total: plan.items.length })} ·{' '}
            <strong dir="ltr">{fmtBytesMb(eligible.reduce((n, item) => n + item.size_mb, 0) * 1048576)}</strong>
          </div>
          <ul className="max-h-64 overflow-y-auto divide-y divide-slate-200 text-sm">
            {plan.items.map(item => (
              <li key={item.id} className="py-2">
                <div className="flex flex-wrap justify-between gap-2 font-semibold">
                  <span>{item.label}</span><span dir="ltr">{fmtBytesMb(item.size_mb * 1048576)}</span>
                </div>
                <div dir="ltr" className="font-mono text-xs break-all text-slate-600">{item.target}</div>
                {!isEligibleRecycleItem(item) && <span className="text-rose-700">{item.blocked_reason || t('undo.statusBlocked')}</span>}
              </li>
            ))}
          </ul>
          <div className="text-xs text-slate-600 break-all">{t('undo.planLabel')} <bdi>{plan.plan_id}</bdi></div>
          <div className="flex flex-wrap justify-end gap-3">
            <button type="button" className="min-h-11 px-4 py-2 border border-slate-300 rounded-xl text-sm font-semibold"
              disabled={executing} onClick={() => { invalidatePlan(); previewButton.current?.focus(); }}>
              {t('common.cancel')}
            </button>
            <button type="button" disabled={!canPreview || !eligible.length} onClick={executePlan}
              className="inline-flex min-h-11 items-center justify-center gap-2 rounded-xl bg-rose-700 px-4 py-2 text-sm font-semibold text-white hover:bg-rose-800 disabled:opacity-60">
              <Trash2 className="size-4 shrink-0" aria-hidden="true" />
              {executing ? t('modal.moving') : t('modal.moveItemsBtn', { count: eligible.length })}
            </button>
          </div>
        </div>
      )}

      <BentoCard
        title={t('quickClean.cleanersSimpleTitle')}
        subtitle={t(idle ? 'quickClean.candidateHelp' : 'quickClean.cleanersSimpleSub')}
        action={
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="cleaner-min-age" className="text-sm text-slate-600">{t('quickClean.age')}</label>
            <input id="cleaner-min-age" type="number" min={0} max={365} step="1" value={age}
              disabled={loading || executing} aria-invalid={!ageValid}
              aria-describedby={ageValid ? undefined : 'age-error'}
              onChange={e => { invalidatePlan(); setAge(e.target.value); }}
              className="w-20 min-h-10 rounded-lg border border-slate-300 px-2 text-sm tabular-nums" dir="ltr" />
            <button type="button" disabled={loading || executing || scanning || !ageValid}
              onClick={scan} aria-label={t(idle ? 'quickClean.scanCandidates' : 'quickClean.rescan')}
              title={t(idle ? 'quickClean.scanCandidates' : 'quickClean.rescan')}
              className="min-h-10 inline-flex items-center justify-center gap-2 rounded-lg px-3 py-2 border border-slate-300 text-sm font-semibold hover:bg-blue-50">
              <RefreshCw className={loading ? 'size-4 animate-spin' : 'size-4'} aria-hidden="true" />
              {t(idle ? 'quickClean.scanCandidates' : 'quickClean.ctaRescan')}
            </button>
          </div>
        }
      >
        {!ageValid && <p className="mb-3 text-sm text-rose-700" id="age-error" role="alert">{t('quickClean.ageError')}</p>}
        {loading ? (
          <div role="status" aria-label={t('quickClean.loading')} className="space-y-4 py-3">
            {[78, 63, 85].map(width => (
              <div key={width} className="atlas-skeleton flex items-center gap-3" aria-hidden="true">
                <div className="size-5 rounded bg-slate-200" />
                <div className="space-y-2 grow">
                  <div className="h-3 rounded bg-slate-200 w-1/3" />
                  <div className="h-2 rounded bg-slate-100" style={{ width: width + '%' }} />
                </div>
                <div className="h-3 w-16 rounded bg-slate-200" />
              </div>
            ))}
          </div>
        ) : report && !allItems.length ? (
          <p className="py-5 text-sm text-slate-600">{t('quickClean.empty')}</p>
        ) : report && (
          <fieldset className="t-acc min-w-0" data-open={filtersOpen} disabled={executing || rescanRequired}>
            <div className="flex items-center flex-wrap justify-between gap-2 pb-3 border-b border-slate-200">
              <button type="button" aria-expanded={filtersOpen} aria-controls="cleaner-filters"
                onClick={() => setFiltersOpen(open => !open)}
                className="t-acc-head inline-flex items-center gap-2 rounded-lg px-2.5 min-h-10 text-sm text-blue-800 bg-blue-50 font-semibold hover:bg-blue-100">
                <SlidersHorizontal className="size-4" aria-hidden="true" />
                {t('quickClean.filters')}{hasFilters && ' (' + matches.size + ')'}
                <ChevronDown aria-hidden="true" className="t-acc-chevron size-4" />
              </button>
              <div className="flex flex-wrap gap-2">
                <button type="button" disabled={!!filtered.error || !matches.size}
                  onClick={() => select(allItems.filter(item => matches.has(item.id) &&
                    item.risk === 'safe' && !item.requires_admin && item.preselected).map(item => item.id), true)}
                  className="text-sm min-h-10 text-blue-700 font-semibold px-2 hover:underline">{t('quickClean.lowRisk')}</button>
                <button type="button" onClick={() => select([...selectedIds], false)} disabled={!selectedIds.size}
                  className="text-sm min-h-10 text-slate-600 font-medium px-2 hover:underline">{t('quickClean.clear')}</button>
              </div>
            </div>
            <div id="cleaner-filters" aria-hidden={!filtersOpen} className="t-acc-panel"
              ref={el => { if (el) el.inert = !filtersOpen; }}>
              <div className="t-acc-panel-inner">
                <PrecisionFilterBar
                  title={t('quickClean.filters')}
                  items={precisionItems}
                  selectedIds={new Set(selected.map(item => item.id))}
                  filter={precisionFilter}
                  onChangeFilter={next => { invalidatePlan(); setPrecisionFilter(next); }}
                  onSelectMatching={ids => select(ids, true)}
                  onDeselectMatching={ids => select(ids, false)}
                />
              </div>
            </div>
            {hasFilters && (
              <div className="flex flex-wrap items-center justify-between gap-2 text-sm text-slate-700 bg-blue-50 p-3">
                <span>{filtered.error || (matches.size ? t('quickClean.filtered') : t('quickClean.noMatches'))}</span>
                <button type="button" className="font-semibold underline"
                  onClick={() => { invalidatePlan(); setPrecisionFilter(EMPTY_PRECISION_FILTER); }}>{t('quickClean.reset')}</button>
              </div>
            )}
            {report.reports.map((group, index) => {
              const visible = (group.items || []).filter(item => matches.has(item.id) || (!hasFilters && !selectable(item)));
              if (!visible.length) return null;
              const size = visible.reduce((total, item) => total + (selectable(item) ? item.size_bytes : 0), 0);
              return (
                <section key={group.cleaner + index} className="clean-group">
                  <h3 className="flex flex-wrap items-center justify-between gap-2 pt-5 pb-2 text-sm font-semibold">
                    <span className="capitalize text-slate-800">{group.cleaner.replace(/_/g, ' ')} <span className="text-slate-600 font-normal">({visible.length})</span></span>
                    <span className="text-slate-600 font-medium tabular-nums" dir="ltr">{fmtBytesMb(size)}</span>
                  </h3>
                  {visible.map(item => (
                    <label key={item.id} className="clean-item">
                      <input type="checkbox" disabled={!selectable(item)} checked={selectedIds.has(item.id)}
                        onChange={e => select([item.id], e.target.checked)}
                        aria-label={t('a11y.selectItem', { name: item.label })} />
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-semibold text-slate-900">{item.label}</span>
                          <RiskBadge risk={item.risk} />
                          {item.requires_admin && <Badge tone="amber">Admin</Badge>}
                          {!selectable(item) && <Badge tone="coral">{t('undo.statusBlocked')}</Badge>}
                        </div>
                        <div className="mt-1 text-xs text-slate-600 break-all" dir="ltr">{item.path}</div>
                        <div className="mt-0.5 text-xs text-slate-600">{item.blocked_reason || item.reason}</div>
                      </div>
                      <strong className="tabular-nums font-semibold" dir="ltr">{fmtBytesMb(item.size_bytes)}</strong>
                    </label>
                  ))}
                </section>
              );
            })}
          </fieldset>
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
      onToast?.('NTFS LZX compression completed');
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
      title="NTFS LZX folder compression"
      subtitle="Preview estimated savings for infrequently used folders. ATLAS uses Windows compact.exe and can decompress files after a successful run."
    >
      <div className="space-y-4">
        <div className="flex flex-wrap gap-3">
          <input
            type="text"
            aria-label="Folder path to compress"
            value={folderPath}
            disabled={busy}
            onChange={(e) => { resetPreview(); setFolderPath(e.target.value); }}
            placeholder="Enter cold folder path (e.g. D:\Archives\2024)"
            className="flex-1 basis-64 min-w-0 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-sm font-mono text-slate-800"
            dir="ltr"
          />
          <div className="flex flex-wrap items-center gap-2">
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
              className="inline-flex min-h-11 items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-sm font-semibold text-white hover:bg-blue-700 disabled:opacity-50 cursor-pointer"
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
  const [mode, setMode] = useState<OrganizerMode>('category');
  const [keywordPrefix, setKeywordPrefix] = useState('');
  const [keywordFolder, setKeywordFolder] = useState('ProjectFiles');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [files, setFiles] = useState<OrganizerFileInput[]>([]);
  const [inspected, setInspected] = useState(false);
  const invalidBucket = mode === 'keyword' && !validOrganizerBucket(keywordFolder);

  const inspectFolder = async (dirPath: string) => {
    const trimmed = dirPath.trim();
    if (!trimmed || loading) return;
    setInspected(false);
    setFiles([]);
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
      const directFiles: OrganizerFileInput[] = (data.children || [])
        .filter((c: any) => !c.is_dir)
        .map((c: any) => ({
          name: c.name,
          path: c.path,
          sizeBytes: Number(c.size_bytes || 0),
          mtime: c.mtime,
        }));
      setFiles(directFiles);
      setInspected(true);
    } catch (e: any) {
      setFiles([]);
      setError(e?.message || 'Failed to inspect folder');
    } finally {
      setLoading(false);
    }
  };

  const plannedMoves = useMemo(() => {
    if (!targetDir.trim() || files.length === 0) return [];
    return buildOrganizerMovePlan(files, {
      mode,
      targetRoot: targetDir.trim(),
      keywordPrefix,
      keywordFolder,
    });
  }, [files, targetDir, mode, keywordPrefix, keywordFolder]);

  const exportMoveScript = () => {
    if (plannedMoves.length === 0) return;
    const blob = new Blob(['\uFEFF', organizerPreviewScript(plannedMoves)], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'atlas_organizer_plan.ps1';
    a.click();
    URL.revokeObjectURL(url);
    onToast?.(`Exported PowerShell dry-run script for ${plannedMoves.length} move(s)`);
  };

  return (
    <BentoCard
      title="Smart folder organizer"
      subtitle="Preview up to 50 entries from one folder. The exported script previews changes and skips occupied destinations."
      action={<Badge tone="amber">Dry-Run Preview Only</Badge>}
    >
      <div className="space-y-4">
        <div className="flex flex-wrap gap-2">
          <input
            type="text"
            aria-label="Target folder to organize"
            value={targetDir}
            disabled={loading}
            onKeyDown={event => { if (event.key === 'Enter' && !event.nativeEvent.isComposing) void inspectFolder(targetDir); }}
            onChange={(e) => {
              setTargetDir(e.target.value);
              setInspected(false);
              setFiles([]);
              setError(null);
            }}
            placeholder="e.g. C:\Users\You\Downloads or C:\Users\You\Desktop"
            className="flex-1 basis-56 min-w-0 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-mono text-slate-800"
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
              aria-invalid={invalidBucket}
              value={keywordFolder}
              onChange={(e) => setKeywordFolder(e.target.value)}
              placeholder="Target subfolder"
              className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono"
              dir="ltr"
            />
          </div>
        )}

        {error && (
          <div role="alert" className="rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800 flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        {invalidBucket && <p role="alert" className="notice warning">Enter a single valid subfolder name.</p>}
        {inspected && !invalidBucket && !plannedMoves.length && (
          <p role="status" className="text-sm text-slate-600">{files.length ? 'No filenames match this keyword.' : 'No files to preview in the returned entries.'}</p>
        )}
        {plannedMoves.length > 0 && (
          <div className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-xs font-semibold text-slate-700">
                Files in preview · {plannedMoves.length}
              </span>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={async () => { if (!await openLocalFolder(targetDir.trim())) setError('Could not open the folder.'); }}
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
                  {plannedMoves.map((m) => (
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
  const { t } = useI18n();
  const [tab, setTab] = useState<CleanerTab>('cleaners');

  return (
    <div className="space-y-4">
      <ViewTabs label={t('nav.cleaners')} value={tab} onChange={setTab} items={[
        { id: 'cleaners', label: t('cleaners.tab'), icon: Sparkles },
        { id: 'compress', label: t('cleaners.compressTab'), icon: Archive },
        { id: 'organizer', label: t('cleaners.organizerTab'), icon: FolderSync },
      ]}>
        {tab === 'cleaners' && <CleanersPanel onRefreshBundle={onRefreshBundle} onToast={onToast} />}
        {tab === 'compress' && <FolderCompressionPanel onToast={onToast} />}
        {tab === 'organizer' && <SmartFolderOrganizerPanel onToast={onToast} />}
      </ViewTabs>
    </div>
  );
}
