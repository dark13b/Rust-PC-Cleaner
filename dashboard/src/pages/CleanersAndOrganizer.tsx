import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Eraser, RefreshCw, SlidersHorizontal, Trash2, ShieldCheck, Archive, RotateCcw,
  FolderSync, AlertTriangle, CheckCircle2, Play, FolderOpen, Download,
  Copy, Check, Terminal, ChevronDown, ChevronRight, Pencil, X,
} from 'lucide-react';
import { apiFetch } from '../api';
import { formatActionableError, useI18n } from '../i18n';
import {
  AllCleanersReport, AtlasBundle, AtlasSettings, CleanerItem, CleanupPlan, CommonProps, CompressPreview,
  PageId, ToastVariant, readActionCounts, copyToClipboard, fmtGB, fmtTime, isEligibleRecycleItem,
  isExecutableCleanerItem, isGuidedCliCleanerItem, openLocalFolder, parseCleanupPlan,
} from '../types';
import { Badge, BentoCard, RiskBadge } from '../components/UiPrimitives';
import { CheckmarkDraw, IconSwap, useErrorShake, usePulseOnChange, useRollDirection } from '../components/UxPrimitives';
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
import { ViewTabs } from '../components/ViewTabs';
import { CorruptFilesPanel, SqliteVacuumPanel, VssWslPanel, Winapp2ImportPanel } from '../components/Phase5SystemPanels';
import { VirtualList } from '../components/VirtualList';

interface ToastAction {
  label: string;
  onClick: () => void;
}

const INVALID_LOCAL_PATH_RE = /[<>"|?*\x00-\x1f]/;
const ALL_CATEGORIES = '__all__';
const CLEANER_ROW_CAP = 30;
const ORGANIZER_ROW_CAP = 25;

interface CleanersPageProps extends Pick<CommonProps, 'settings' | 'onSaveSettings'> {
  bundle: AtlasBundle;
  onRefreshBundle?: () => void;
  onNavigate?: (page: PageId) => void;
  onToast?: (msg: string, variant?: ToastVariant, action?: ToastAction) => void;
}

type CleanerTab = 'cleaners' | 'compress' | 'games' | 'organizer';

function readCleanerSubTab(): CleanerTab {
  if (typeof window === 'undefined') return 'cleaners';
  const raw = new URLSearchParams(window.location.search).get('sub');
  if (raw === 'cleaners' || raw === 'compress' || raw === 'games' || raw === 'organizer') return raw;
  return 'cleaners';
}

function writeCleanerSubTab(next: CleanerTab) {
  if (typeof window === 'undefined') return;
  const params = new URLSearchParams(window.location.search);
  params.set('sub', next);
  const qs = params.toString();
  window.history.replaceState(null, '', `${window.location.pathname}${qs ? `?${qs}` : ''}${window.location.hash}`);
}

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

function readCleanupProfiles(raw: unknown): SavedCleanupProfile[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .filter(p => p && typeof p.id === 'string' && typeof p.name === 'string' && Array.isArray(p.item_ids))
    .map(p => ({ id: p.id, name: p.name, item_ids: p.item_ids.filter((id: unknown) => typeof id === 'string') }));
}

/* ==================== #23 DEDICATED CLEANERS PANEL (SPLIT INSPECTOR) ==================== */
export function CleanersPanel({
  simpleMode = false,
  firstRun = false,
  scanning = false,
  onScan,
  onRefreshBundle,
  onNavigate,
  onToast,
  onReportChange,
  previewTrigger = 0,
  initialSettings,
  onSaveSettings,
}: {
  firstRun?: boolean;
  scanning?: boolean;
  onScan?: () => void;
  simpleMode?: boolean;
  onRefreshBundle?: () => void;
  onNavigate?: (page: PageId) => void;
  onToast?: (msg: string, variant?: ToastVariant, action?: ToastAction) => void;
  onReportChange?: (report: AllCleanersReport | null) => void;
  previewTrigger?: number;
  initialSettings?: AtlasSettings | null;
  onSaveSettings?: CommonProps['onSaveSettings'];
}) {
  const { lang, t } = useI18n();
  const [report, setReport] = useState<AllCleanersReport | null>(null);
  const [loading, setLoading] = useState(!(simpleMode && firstRun && onScan));
  const needsFirstRunAutoScanRef = useRef(Boolean(simpleMode && firstRun && onScan));
  const [error, setError] = useState<string | null>(null);
  const [age, setAge] = useState('7');
  const [scannedAge, setScannedAge] = useState(7);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [activeCategory, setActiveCategory] = useState<string>(ALL_CATEGORIES);
  const [rowLimit, setRowLimit] = useState(CLEANER_ROW_CAP);
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [planning, setPlanning] = useState(false);
  const [plan, setPlan] = useState<CleanupPlan | null>(null);
  const [executing, setExecuting] = useState(false);
  const [execResult, setExecResult] = useState<CleanerExecSummary | null>(null);
  const [showExecLogs, setShowExecLogs] = useState(false);
  const reviewRef = useRef<HTMLDivElement>(null);
  const previewButton = useRef<HTMLButtonElement>(null);
  const pendingPlan = useRef<AbortController | null>(null);
  const pendingScan = useRef<AbortController | null>(null);
  const submitting = useRef(false);
  const ageValid = age !== '' && Number.isInteger(+age) && +age >= 0 && +age <= 365;
  const rescanRequired = !ageValid || +age !== scannedAge;

  const [copiedCmdId, setCopiedCmdId] = useState<string | null>(null);
  const [explainTarget, setExplainTarget] = useState<WhyProtectedTarget | null>(null);

  const [customProfiles, setCustomProfiles] = useState(() => readCleanupProfiles(initialSettings?.saved_cleanup_profiles));
  const [profileNameInput, setProfileNameInput] = useState('');
  const [profileError, setProfileError] = useState<string | null>(null);
  const [editingProfileId, setEditingProfileId] = useState<string | null>(null);
  const [savingProfile, setSavingProfile] = useState(false);

  useEffect(() => {
    setCustomProfiles(readCleanupProfiles(initialSettings?.saved_cleanup_profiles));
  }, [initialSettings?.saved_cleanup_profiles]);

  const persistCustomProfiles = async (next: SavedCleanupProfile[]) => {
    if (savingProfile) return false;
    setSavingProfile(true);
    try {
      if (initialSettings && onSaveSettings) {
        const ok = await onSaveSettings({ ...initialSettings, saved_cleanup_profiles: next });
        if (ok === false) return false;
        setCustomProfiles(next);
        return true;
      }
      const cur = await apiFetch('/api/settings');
      if (!cur.ok) throw new Error();
      const base = await cur.json();
      if (!base || typeof base !== 'object' || Array.isArray(base) || base.error) throw new Error();
      const res = await apiFetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ...base, saved_cleanup_profiles: next }),
      });
      if (!res.ok) throw new Error();
      const saved = await res.json();
      if (!Array.isArray(saved?.saved_cleanup_profiles)) throw new Error();
      setCustomProfiles(readCleanupProfiles(saved.saved_cleanup_profiles));
      return true;
    } catch {
      setError(t('app.prefsSaveError'));
      return false;
    } finally {
      setSavingProfile(false);
    }
  };

  const saveCurrentProfile = async () => {
    const name = profileNameInput.trim().slice(0, 48);
    if (!name) {
      setProfileError(t('cleaners.profileDisabledName'));
      return;
    }
    if (!selected.length) {
      setProfileError(t('cleaners.profileDisabledSelection'));
      return;
    }
    if (!editingProfileId && customProfiles.length >= 64) {
      setProfileError(t('cleaners.profileDisabledLimit'));
      return;
    }
    setProfileError(null);
    const item_ids = selected.map(item => item.id);
    const next = editingProfileId
      ? customProfiles.map((p) => (p.id === editingProfileId ? { ...p, name, item_ids } : p))
      : [...customProfiles, { id: `prof_${Date.now()}`, name, item_ids }].slice(0, 64);
    if (await persistCustomProfiles(next)) {
      setProfileNameInput('');
      setEditingProfileId(null);
      if (!onSaveSettings) onToast?.(t('settings.savedToast'), 'success');
    }
  };

  const deleteCustomProfile = async (id: string) => {
    if (editingProfileId === id) {
      setEditingProfileId(null);
      setProfileNameInput('');
    }
    await persistCustomProfiles(customProfiles.filter((p) => p.id !== id));
  };

  const applyCustomProfile = (profile: SavedCleanupProfile) => {
    const available = matches;
    const next = new Set(profile.item_ids.filter((id) => available.has(id)));
    setSelectedIds(next);
    invalidatePlan();
    onToast?.(t('p3.profileAppliedToast', { count: next.size }), 'success');
  };

  function invalidatePlan() {
    pendingPlan.current?.abort();
    pendingPlan.current = null;
    setPlanning(false);
    setPlan(null);
    setError(null);
  }

  async function scan(background = false) {
    if (!ageValid || submitting.current) return;
    pendingScan.current?.abort();
    const controller = new AbortController();
    pendingScan.current = controller;
    if (!background) {
      invalidatePlan();
      setLoading(true);
      setReport(null);
      setSelectedIds(new Set());
      setActiveCategory(ALL_CATEGORIES);
      setRowLimit(CLEANER_ROW_CAP);
    }
    try {
      const res = await apiFetch('/api/cleaners/scan?min_age_days=' + Number(age), { signal: controller.signal });
      if (!res.ok) throw new Error('HTTP ' + res.status);
      const data: AllCleanersReport = await res.json();
      if (controller.signal.aborted) return;
      if (!Array.isArray(data?.reports)) throw new Error(t('quickClean.scanError'));
      const rows = data.reports.flatMap(group => group.items || []);
      const initial = rows.filter(item => isExecutableCleanerItem(item) && item.risk === 'safe' &&
        item.preselected && !item.requires_admin);
      setReport(data);
      onReportChange?.(data);
      setScannedAge(Number(age));
      setSelectedIds(new Set(initial.map(item => item.id)));
    } catch (e) {
      if (!controller.signal.aborted) {
        const msg = formatActionableError(e, t('quickClean.scanError'), lang);
        if (background) {
          onToast?.(msg, 'warning');
        } else {
          setError(msg);
        }
      }
    } finally {
      if (!controller.signal.aborted && !background) setLoading(false);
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
    if (needsFirstRunAutoScanRef.current && !firstRun && !scanning && !report && !loading) {
      needsFirstRunAutoScanRef.current = false;
      void scan();
    }
  }, [firstRun, scanning, report, loading]);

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

  const allItems: CleanerItem[] = useMemo(
    () => (report?.reports || []).flatMap((r) => [...(r.items || []), ...(r.info_items || [])]),
    [report]
  );

  const executableItems: CleanerItem[] = useMemo(
    () => allItems.filter(isExecutableCleanerItem),
    [allItems]
  );

  const precisionItems = useMemo<PrecisionFilterItem[]>(() => executableItems.map(item => ({
    id: item.id, path: item.path, name: item.label, sizeBytes: item.size_bytes, ageDays: item.age_days ?? null,
  })), [executableItems]);
  const filtered = useMemo(() => filterPrecisionItems(precisionItems, precisionFilter), [precisionItems, precisionFilter]);
  const matches = useMemo(() => new Set(filtered.matched.map(item => item.id)), [filtered]);
  const selected = useMemo(() => executableItems.filter(item =>
    matches.has(item.id) && selectedIds.has(item.id)), [executableItems, matches, selectedIds]);
  const ctaPulse = usePulseOnChange(selected.length);
  const hiddenSelectedItems = executableItems.filter(it => selectedIds.has(it.id) && !matches.has(it.id));
  const selectedBytes = selected.reduce((sum, item) => sum + item.size_bytes, 0);
  const headingRoll = useRollDirection(selectedBytes);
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

  const applyCleanupProfile = (preset: 'quick_safe' | 'dev_cache' | 'deep_review') => {
    const next = new Set<string>();
    for (const it of executableItems) {
      if (!matches.has(it.id)) continue;
      const text = `${it.cleaner} ${it.subcategory} ${it.label} ${it.path}`.toLowerCase();
      if (preset === 'quick_safe' && it.risk === 'safe') next.add(it.id);
      else if (preset === 'dev_cache' && /(cache|npm|pip|cargo|node|gradle|maven|docker|temp|build|target)/.test(text)) next.add(it.id);
      else if (preset === 'deep_review' && (it.risk === 'safe' || it.risk === 'moderate')) next.add(it.id);
    }
    setSelectedIds(next);
    invalidatePlan();
    onToast?.(t('p3.profileAppliedToast', { count: next.size }), 'success');
  };

  async function buildPlan() {
    if (!canPreview || pendingPlan.current || submitting.current) return;
    const controller = new AbortController();
    pendingPlan.current = controller;
    const started = Date.now();
    setPlanning(true);
    setPlan(null);
    setError(null);
    setExecResult(null);
    setShowExecLogs(false);
    try {
      const res = await apiFetch('/api/cleaners/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        signal: controller.signal,
        body: JSON.stringify({ min_age_days: scannedAge, selected_candidate_ids: selected.map(item => item.id) }),
      });
      const raw = await res.json().catch(() => null);
      if (controller.signal.aborted) return;
      if (!res.ok) throw new Error(raw?.error || 'HTTP ' + res.status);
      const data = parseCleanupPlan(raw, started);
      const wanted = new Map(selected.map(item => [item.id, item]));
      if (wanted.size !== selected.length || data.items.length !== wanted.size ||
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
    setExecResult(null);
    setShowExecLogs(false);
    let refresh = false;
    try {
      const res = await apiFetch('/api/recycle', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ confirmed: true, plan_id: plan.plan_id, item_ids: eligible.map(item => item.id) }),
      });
      const data = await res.json();
      const counts = readActionCounts(data, eligible.length);
      if (!res.ok || !counts) throw new Error(data?.error || t('quickClean.uncertain'));
      const summary = normalizeExecResult({ ...data, ...counts });
      setExecResult(summary);
      setShowExecLogs(summary.failed > 0);
      setSelectedIds(new Set());
      setPlan(null);
      const undoAction = onNavigate && summary.succeeded > 0
        ? { label: t('app.toastUndoAction'), onClick: () => onNavigate('undo') }
        : undefined;
      if (summary.succeeded === 0 && summary.failed > 0) {
        onToast?.(t('cleaners.toastFailed', { failed: summary.failed }), 'error');
      } else if (summary.failed > 0) {
        if (undoAction) {
          onToast?.(t('cleaners.toastPartial', { succeeded: summary.succeeded, failed: summary.failed }), 'warning', undoAction);
        } else {
          onToast?.(t('cleaners.toastPartial', { succeeded: summary.succeeded, failed: summary.failed }), 'warning');
        }
      } else {
        if (undoAction) {
          onToast?.(t('cleaners.toastMoved', { count: summary.succeeded }), 'success', undoAction);
        } else {
          onToast?.(t('cleaners.toastMoved', { count: summary.succeeded }), 'success');
        }
      }
      refresh = true;
    } catch (e) {
      const detail = formatActionableError(e, t('quickClean.uncertain'), lang);
      setError(t('quickClean.uncertain') + (detail && detail !== t('quickClean.uncertain') ? ' ' + detail : '') + ' ' + t('quickClean.checkHistory'));
      setSelectedIds(new Set());
    } finally {
      submitting.current = false;
      setExecuting(false);
      setPlan(null);
      if (refresh) {
        onRefreshBundle?.();
        void scan(true);
      }
    }
  }

  const handleCopyCommand = async (id: string, cmd: string) => {
    const ok = await copyToClipboard(cmd);
    if (ok) {
      setCopiedCmdId(id);
      onToast?.(t('cleaners.commandCopied'), 'success');
      setTimeout(() => setCopiedCmdId((cur) => (cur === id ? null : cur)), 1800);
    }
  };

  useEffect(() => {
    if (previewTrigger > 0 && selected.length > 0 && !planning) {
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

  const previewDisabledReason = !canPreview && !!report && !loading && !planning && !executing && !scanning
    ? rescanRequired
      ? t('cleaners.previewDisabledRescan')
      : filtered.error
      ? t('cleaners.previewDisabledFilter')
      : selected.length === 0
      ? t('cleaners.previewDisabledNone')
      : undefined
    : undefined;
  const profileDisabledReason = !profileNameInput.trim()
    ? t('cleaners.profileDisabledName')
    : !selected.length
    ? t('cleaners.profileDisabledSelection')
    : !editingProfileId && customProfiles.length >= 64
    ? t('cleaners.profileDisabledLimit')
    : undefined;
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

  const categories = useMemo(() => {
    if (!report) return [];
    return report.reports
      .map((cat) => {
        const catAllItems = [...(cat.items || []), ...(cat.info_items || [])];
        const visibleItems = catAllItems.filter((it) => !isExecutableCleanerItem(it) || matches.has(it.id));
        const execItems = visibleItems.filter(isExecutableCleanerItem);
        const bytes = execItems.reduce((acc, it) => acc + (it.size_bytes || 0), 0);
        const selectedCount = execItems.filter((it) => selectedIds.has(it.id)).length;
        return { key: cat.cleaner, label: cat.cleaner.replace(/_/g, ' '), visibleItems, execItems, bytes, selectedCount };
      })
      .filter((c) => c.visibleItems.length > 0);
  }, [report, matches, selectedIds]);

  const activeItems = useMemo(() => {
    if (activeCategory === ALL_CATEGORIES) {
      return categories.flatMap((c) => c.visibleItems);
    }
    return categories.find((c) => c.key === activeCategory)?.visibleItems ?? [];
  }, [categories, activeCategory]);

  const renderCleanerRow = (it: CleanerItem) => {
    const isExecutable = isExecutableCleanerItem(it);
    const isGuidedCli = isGuidedCliCleanerItem(it) || (!isExecutable && !!it.command_preview && !it.blocked_reason);

    if (isGuidedCli && it.command_preview) {
      const isCopied = copiedCmdId === it.id;
      return (
        <div key={it.id} className="flex flex-col sm:flex-row sm:items-start justify-between gap-3 py-3 text-xs">
          <div className="flex items-start gap-2.5 min-w-0 flex-1">
            <Terminal className="mt-0.5 h-4 w-4 text-slate-500 shrink-0" aria-hidden="true" />
            <div className="min-w-0 flex-1 space-y-1">
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="font-medium text-slate-900">{it.label}</span>
                <Badge tone="neutral">{t('cleaners.guidedCliBadge')}</Badge>
                <RiskBadge risk={it.risk} />
                {it.requires_admin && <Badge tone="amber">{t('cleaners.adminBadge')}</Badge>}
              </div>
              <div className="font-mono text-[11px] text-slate-500 truncate" dir="ltr" title={it.reason}>
                {it.path}
              </div>
              <div className="flex flex-wrap items-center gap-2 pt-0.5">
                <code className="rounded bg-slate-900 px-2 py-1 font-mono text-[11px] text-slate-100 break-all" dir="ltr">
                  {it.command_preview}
                </code>
                <button
                  type="button"
                  onClick={() => handleCopyCommand(it.id, it.command_preview!)}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-300 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer shrink-0"
                >
                  <IconSwap activeKey={isCopied}>
                    {isCopied ? <Check className="h-3 w-3 text-blue-700" aria-hidden="true" /> : <Copy className="h-3 w-3" aria-hidden="true" />}
                  </IconSwap>
                  {isCopied ? t('cleaners.commandCopied') : t('cleaners.copyCommand')}
                </button>
              </div>
            </div>
          </div>
          <span className="font-mono font-medium text-slate-800 tabular-nums shrink-0" dir="ltr">
            {fmtBytesMb(it.size_bytes)}
          </span>
        </div>
      );
    }

    if (!isExecutable && !it.blocked_reason && !simpleMode) {
      return (
        <div key={it.id} className="flex items-start justify-between gap-3 py-2.5 text-xs opacity-80">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-medium text-slate-900">{it.label}</span>
              <span className="text-[11px] text-slate-500">{t('cleaners.infoOnlyBadge')}</span>
              {it.requires_admin && <Badge tone="amber">{t('cleaners.adminBadge')}</Badge>}
            </div>
            <div className="font-mono text-[11px] text-slate-500 truncate" dir="ltr" title={it.reason}>
              {it.path}
            </div>
          </div>
          <span className="font-mono font-medium text-slate-700 tabular-nums shrink-0" dir="ltr">
            {fmtBytesMb(it.size_bytes)}
          </span>
        </div>
      );
    }

    const disabled = !isExecutable;
    const checked = isExecutable && selectedIds.has(it.id);
    const Row = disabled ? 'div' : 'label';
    return (
      <Row
        key={it.id}
        data-atlas-row=""
        tabIndex={0}
        className={`flex items-start justify-between gap-3 py-3 text-xs ${disabled ? 'opacity-70' : 'cursor-pointer hover:bg-slate-50/70'}`}
        onKeyDown={event => {
          if (!disabled && event.key === ' ' && event.target === event.currentTarget) {
            event.preventDefault();
            select([it.id], !checked);
          }
        }}
      >
        <div className="flex items-start gap-2.5 min-w-0 flex-1">
          <input
            type="checkbox"
            disabled={disabled}
            checked={checked}
            onChange={(e) => select([it.id], e.target.checked)}
            aria-label={t('a11y.selectItem', { name: it.label })}
            className="mt-0.5 h-4 w-4 rounded accent-blue-700 cursor-pointer shrink-0"
          />
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="font-medium text-slate-900">{it.label}</span>
              <RiskBadge risk={it.risk} />
              {it.requires_admin && <Badge tone="amber">{t('cleaners.adminBadge')}</Badge>}
              {it.blocked_reason && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    setExplainTarget({ path: it.path, blocked_reason: it.blocked_reason });
                  }}
                  aria-label={t('whyProtected.buttonAria', { path: it.path })}
                  className="inline-flex items-center gap-1 rounded-full border border-rose-300 bg-rose-50 px-2 py-0.5 text-[10px] font-medium text-rose-800 hover:bg-rose-100 cursor-pointer"
                >
                  {t('cleaners.blockedBadge')} — {t('whyProtected.button')}
                </button>
              )}
            </div>
            <div
              className="font-mono text-[11px] text-slate-500 break-all"
              dir="ltr"
              title={it.blocked_reason ? `${it.reason} — ${it.blocked_reason}` : it.reason}
            >
              {it.path}
            </div>
          </div>
        </div>
        <span className="font-mono font-medium text-slate-900 tabular-nums shrink-0" dir="ltr">
          {fmtBytesMb(it.size_bytes)}
        </span>
      </Row>
    );
  };

  return (
    <div className="min-w-0 space-y-4">
      {/* Quiet top summary header with strictly ONE filled primary CTA */}
      <section className="pb-4 border-b border-[#E6E4DF]" aria-label={t('quickClean.heroBadge')}>
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="min-w-0 flex-1 basis-60">
            <h2
              data-roll-dir={headingRoll.dir ?? undefined}
              className="text-xl sm:text-2xl font-semibold tracking-tight text-slate-900 tabular-nums"
              aria-live="polite"
            >
              <span
                key={headingRoll.rev}
                className={headingRoll.dir ? `atlas-rolling-value roll-${headingRoll.dir}` : undefined}
              >
                {heading}
              </span>
            </h2>
            {simpleMode && <p className="mt-1 text-xs text-slate-600">{prompt}</p>}
            {!waiting && !needsStorage && precisionItems.length > 0 && (
              <div className="mt-1 flex flex-wrap items-center gap-3 text-xs text-slate-600 tabular-nums">
                <span>{t('quickClean.selection', { count: selected.length, total: matches.size })}</span>
                <span>{t('quickClean.available', { size: fmtBytesMb(matchedBytes) })}</span>
              </div>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-2 shrink-0">
            <label htmlFor="cleaner-min-age" className="text-xs text-slate-600">{t('quickClean.age')}</label>
            <input
              id="cleaner-min-age"
              type="number"
              min={0}
              max={365}
              step="1"
              value={age}
              disabled={loading || executing}
              aria-invalid={!ageValid}
              aria-describedby={ageValid ? undefined : 'age-error'}
              onChange={e => { invalidatePlan(); setAge(e.target.value); }}
              className="w-16 rounded-lg border border-slate-300 bg-white px-2 py-1.5 text-xs tabular-nums"
              dir="ltr"
            />
            <button
              type="button"
              disabled={loading || executing || scanning || !ageValid}
              onClick={() => void scan()}
              aria-label={t(idle ? 'quickClean.scanCandidates' : 'quickClean.rescan')}
              title={t(idle ? 'quickClean.scanCandidates' : 'quickClean.rescan')}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-3 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
            >
              <RefreshCw className={loading ? 'size-3.5 animate-spin' : 'size-3.5'} aria-hidden="true" />
              {t(idle ? 'quickClean.scanCandidates' : 'quickClean.ctaRescan')}
            </button>

            {needsStorage ? (
              <button
                type="button"
                className={`inline-flex items-center gap-1.5 rounded-lg bg-[#1D4ED8] px-4 py-2 text-xs font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer ${ctaPulse}`}
                disabled={scanning}
                onClick={onScan}
              >
                <RefreshCw className={scanning ? 'size-3.5 animate-spin' : 'size-3.5'} aria-hidden="true" />
                {scanning ? t('quickClean.ctaScanning') : t('quickClean.ctaScan')}
              </button>
            ) : report ? (
              <button
                aria-busy={planning}
                ref={previewButton}
                type="button"
                disabled={!canPreview}
                title={previewDisabledReason}
                onClick={plan ? () => reviewRef.current?.focus() : buildPlan}
                className={`inline-flex items-center gap-1.5 rounded-lg bg-[#1D4ED8] px-4 py-2 text-xs font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer ${ctaPulse}`}
              >
                {planning ? <RefreshCw className="size-3.5 animate-spin" aria-hidden="true" /> : <ShieldCheck className="size-3.5 shrink-0" aria-hidden="true" />}
                {planning ? t('quickClean.planning') : t(simpleMode ? 'quickClean.ctaCleanNow' : 'cleaners.previewPlanBtn', { count: selected.length })}
              </button>
            ) : null}
          </div>
        </div>
        {!ageValid && <p className="mt-2 text-xs text-rose-700" id="age-error" role="alert">{t('quickClean.ageError')}</p>}
      </section>

      {execResult && (
        <div
          role={execBannerTone !== 'success' ? 'alert' : 'status'}
          aria-live={execBannerTone === 'error' ? 'assertive' : 'polite'}
          data-result-tone={execBannerTone}
          className={`rounded-lg border px-4 py-3 text-xs space-y-2 ${
            execBannerTone === 'error'
              ? 'border-rose-300 bg-rose-50 text-rose-900'
              : execBannerTone === 'warning'
              ? 'border-amber-300 bg-amber-50 text-amber-950'
              : 'border-slate-200 bg-slate-50 text-slate-900'
          }`}
        >
          <div className="flex flex-wrap items-start justify-between gap-2">
            <div className="flex items-start gap-2">
              {execBannerTone === 'success' ? (
                <CheckmarkDraw size={16} className="text-blue-700 mt-0.5" />
              ) : (
                <AlertTriangle className={`h-4 w-4 shrink-0 mt-0.5 ${execBannerTone === 'error' ? 'text-rose-600' : 'text-amber-600'}`} aria-hidden="true" />
              )}
              <div className="space-y-0.5">
                <div className="font-medium">
                  {simpleMode ? t('quickClean.result', { moved: execResult.succeeded, count: execResult.succeeded + execResult.failed }) : execBannerTone === 'error'
                    ? t('cleaners.resultFailed', { failed: execResult.failed })
                    : execBannerTone === 'warning'
                    ? t('cleaners.resultPartial', { succeeded: execResult.succeeded, failed: execResult.failed })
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
                className="inline-flex items-center gap-1 rounded-lg border border-current/20 bg-white/80 px-2.5 py-1 text-[11px] font-medium cursor-pointer shrink-0"
              >
                {showExecLogs ? <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" /> : <ChevronRight className="h-3.5 w-3.5 rtl:rotate-180" aria-hidden="true" />}
                {showExecLogs ? t('cleaners.hideDetails') : t('cleaners.showDetails', { count: execResult.logs.length })}
              </button>
            )}
          </div>

          {showExecLogs && execResult.logs.length > 0 && (
            <ul className="max-h-48 overflow-y-auto divide-y divide-current/15 border-t border-current/15 pt-2 text-[11px]">
              {execResult.logs.map((entry, idx) => (
                <li key={`${entry.id || entry.target}-${idx}`} className="flex flex-wrap items-start justify-between gap-2 py-1.5">
                  <div className="min-w-0 flex-1">
                    <div className="font-mono text-slate-800 break-all" dir="ltr">{entry.target}</div>
                    {entry.message && (
                      <div className={entry.ok ? 'text-slate-600' : 'text-rose-700 font-medium'}>{entry.message}</div>
                    )}
                  </div>
                  <Badge tone={entry.ok ? 'neutral' : 'coral'}>
                    {entry.ok ? t('cleaners.statusCleaned') : t('cleaners.statusSkipped')}
                  </Badge>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {error && (
        <div role="alert" className="notice warning">
          <AlertTriangle aria-hidden="true" />
          <span className="flex-1">{error}</span>
          {!report && (
            <button type="button" className="underline font-medium" onClick={() => void scan()} disabled={!ageValid || scanning}>
              {t('app.retry')}
            </button>
          )}
        </div>
      )}

      {plan && (
        <div
          role="region"
          ref={reviewRef}
          tabIndex={-1}
          aria-label={t('quickClean.plan')}
          className="bento-card space-y-3 p-5 scroll-mt-28"
          onKeyDown={event => {
            if (event.key === 'Escape' && !executing && !explainTarget) {
              invalidatePlan();
              previewButton.current?.focus();
            }
          }}
        >
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h2 className="text-base font-semibold text-slate-900">{t('quickClean.plan')}</h2>
            <span className="text-xs text-slate-600 tabular-nums">
              {t('quickClean.selection', { count: eligible.length, total: plan.items.length })}{' '}
              <strong dir="ltr">{fmtBytesMb(eligible.reduce((n, item) => n + item.size_mb, 0) * 1048576)}</strong>
            </span>
          </div>
          <ul className="max-h-60 overflow-y-auto divide-y divide-[#E6E4DF] text-xs">
            {plan.items.map(item => (
              <li key={item.id} className="py-2">
                <div className="flex flex-wrap justify-between gap-2 font-medium">
                  <span>{item.label}</span>
                  <span className="font-mono tabular-nums" dir="ltr">{fmtBytesMb(item.size_mb * 1048576)}</span>
                </div>
                <div dir="ltr" className="font-mono text-[11px] break-all text-slate-500">{item.target}</div>
                {!isEligibleRecycleItem(item) && (
                  <span className="inline-flex flex-wrap items-center gap-1.5 text-rose-700 mt-0.5">
                    <span>{item.blocked_reason || t('cleaners.unavailable')}</span>
                    {item.blocked_reason && (
                      <button
                        type="button"
                        onClick={() => setExplainTarget({
                          path: item.target,
                          block_code: item.block_code,
                          blocked_reason: item.blocked_reason,
                          offending_path: item.offending_path,
                          remediation_hint: item.remediation_hint,
                        })}
                        aria-label={t('whyProtected.buttonAria', { path: item.target })}
                        className="underline font-medium cursor-pointer"
                      >
                        {t('whyProtected.button')}
                      </button>
                    )}
                  </span>
                )}
              </li>
            ))}
          </ul>
          <div className="flex flex-wrap items-center justify-between gap-3 pt-2 border-t border-[#E6E4DF]">
            <div className="text-[11px] text-slate-500 break-all">
              <span>{t('undo.planLabel')} <bdi className="font-mono">{plan.plan_id}</bdi></span>
              <span className="ms-3">{t('cleaners.planExpiresHint', { time: fmtTime(new Date(plan.expiresAt).toISOString()) })}</span>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                className="rounded-lg border border-slate-300 bg-white px-3.5 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                disabled={executing}
                onClick={() => { invalidatePlan(); previewButton.current?.focus(); }}
              >
                {t('common.cancel')}
              </button>
              <button
                type="button"
                disabled={!canPreview || !eligible.length}
                onClick={executePlan}
                className="inline-flex items-center gap-1.5 rounded-lg bg-rose-700 px-4 py-2 text-xs font-medium text-white hover:bg-rose-800 disabled:opacity-60 cursor-pointer"
              >
                <Trash2 className="size-3.5 shrink-0" aria-hidden="true" />
                {executing ? t('modal.moving') : simpleMode ? t('modal.moveItemsBtn', { count: eligible.length }) : t('cleaners.confirmMoveBtn')}
              </button>
            </div>
          </div>
        </div>
      )}

      {loading ? (
        <div role="status" aria-label={t('quickClean.loading')} className="divide-y divide-[#E6E4DF]">
          {[78, 63, 85].map(width => (
            <div key={width} className="atlas-skeleton flex items-center gap-3 py-3" aria-hidden="true">
              <div className="size-4 rounded bg-slate-200" />
              <div className="space-y-2 grow">
                <div className="h-3 rounded bg-slate-200 w-1/3" />
                <div className="h-2 rounded bg-slate-100" style={{ width: width + '%' }} />
              </div>
              <div className="h-3 w-16 rounded bg-slate-200" />
            </div>
          ))}
        </div>
      ) : report && !allItems.length ? (
        <p className="py-6 text-xs text-slate-500">{t('quickClean.empty')}</p>
      ) : report && (
        <fieldset className="min-w-0 space-y-4" disabled={executing || rescanRequired}>
          {/* Compact presets & filters row */}
          <div className="flex flex-wrap items-center justify-between gap-2 pb-3 border-b border-[#E6E4DF] text-xs">
            <div className="flex flex-wrap items-center gap-1.5">
              {([
                { id: 'quick_safe', label: t('p3.profileQuickSafe') },
                { id: 'dev_cache', label: t('p3.profileDevCache') },
                { id: 'deep_review', label: t('p3.profileDeepReview') },
              ] as const).map((p) => (
                <button
                  key={p.id}
                  type="button"
                  onClick={() => applyCleanupProfile(p.id)}
                  title={t('p3.profilesDryRunNote')}
                  className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {p.label}
                </button>
              ))}
              {customProfiles.map((cp) => (
                <span key={cp.id} className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-0.5 text-xs">
                  <button
                    type="button"
                    onClick={() => applyCustomProfile(cp)}
                    className="font-medium text-slate-800 hover:text-blue-700 cursor-pointer"
                  >
                    {cp.name}
                  </button>
                  <button
                    type="button"
                    aria-label={t('cleaners.profileEditAria', { name: cp.name })}
                    onClick={() => { setEditingProfileId(cp.id); setProfileNameInput(cp.name); setProfileError(null); }}
                    className="text-slate-400 hover:text-slate-700 cursor-pointer"
                  >
                    <Pencil className="h-3 w-3" aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    aria-label={t('cleaners.profileDeleteAria', { name: cp.name })}
                    disabled={savingProfile}
                    onClick={() => { void deleteCustomProfile(cp.id); }}
                    className="text-slate-400 hover:text-rose-600 cursor-pointer"
                  >
                    <X className="h-3 w-3" aria-hidden="true" />
                  </button>
                </span>
              ))}
              {!simpleMode && (
                <div className="inline-flex items-center gap-1 ms-1">
                  <input
                    type="text"
                    value={profileNameInput}
                    aria-invalid={Boolean(profileError)}
                    aria-describedby={profileError ? 'cleaner-profile-error' : undefined}
                    onChange={(e) => { setProfileNameInput(e.target.value); setProfileError(null); }}
                    onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); void saveCurrentProfile(); } }}
                    placeholder={t('cleaners.profileNamePlaceholder')}
                    aria-label={t('cleaners.profileNameAria')}
                    className={`w-28 rounded-lg border bg-white px-2 py-1 text-[11px] ${profileError ? 'border-rose-400' : 'border-slate-200'}`}
                  />
                  <button
                    type="button"
                    disabled={savingProfile || !profileNameInput.trim() || !selected.length || (!editingProfileId && customProfiles.length >= 64)}
                    title={profileDisabledReason}
                    onClick={() => { void saveCurrentProfile(); }}
                    className="rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-45 cursor-pointer"
                  >
                    {editingProfileId ? t('cleaners.profileUpdateBtn') : t('cleaners.profileSaveBtn')}
                  </button>
                  {editingProfileId && (
                    <button
                      type="button"
                      onClick={() => { setEditingProfileId(null); setProfileNameInput(''); setProfileError(null); }}
                      className="text-[11px] text-slate-500 hover:text-slate-800 cursor-pointer px-1"
                    >
                      {t('cleaners.cancelBtn')}
                    </button>
                  )}
                </div>
              )}
              {profileError && (
                <span id="cleaner-profile-error" role="alert" className="text-[11px] text-rose-700">
                  {profileError}
                </span>
              )}
            </div>

            <div className="flex items-center gap-2">
              <button
                type="button"
                aria-expanded={filtersOpen}
                aria-controls="cleaner-filters"
                onClick={() => setFiltersOpen(open => !open)}
                className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <SlidersHorizontal className="size-3.5" aria-hidden="true" />
                {t('quickClean.filters')}{hasFilters ? ` (${matches.size})` : ''}
              </button>
              <button
                type="button"
                disabled={!!filtered.error || !matches.size || !allItems.some(item => matches.has(item.id) && item.risk === 'safe' && !item.requires_admin && item.preselected)}
                onClick={() => select(allItems.filter(item => matches.has(item.id) &&
                  item.risk === 'safe' && !item.requires_admin && item.preselected).map(item => item.id), true)}
                className="text-xs font-medium text-blue-700 hover:underline disabled:opacity-40 cursor-pointer"
              >
                {t('quickClean.lowRisk')}
              </button>
              <button
                type="button"
                onClick={() => select([...selectedIds], false)}
                disabled={!selectedIds.size}
                className="text-xs font-medium text-slate-600 hover:underline disabled:opacity-40 cursor-pointer"
              >
                {t('quickClean.clear')}
              </button>
            </div>
          </div>

          {filtersOpen && (
            <div id="cleaner-filters">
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
          )}

          {hasFilters && (
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-slate-700 py-1">
              <span>{filtered.error || (matches.size ? t('quickClean.filtered') : t('quickClean.noMatches'))}</span>
              <button
                type="button"
                className="font-medium text-blue-700 hover:underline cursor-pointer"
                onClick={() => { invalidatePlan(); setPrecisionFilter(EMPTY_PRECISION_FILTER); }}
              >
                {t('quickClean.reset')}
              </button>
            </div>
          )}

          {hiddenSelectedItems.length > 0 && (
            <div role="status" className="flex flex-wrap items-center justify-between gap-2 text-xs text-amber-900 py-1.5">
              <span>{t('cleaners.hiddenSelectedNotice', { count: hiddenSelectedItems.length })}</span>
              <button
                type="button"
                onClick={() => {
                  invalidatePlan();
                  const next = new Set(selectedIds);
                  hiddenSelectedItems.forEach((it) => next.delete(it.id));
                  setSelectedIds(next);
                }}
                className="font-medium underline cursor-pointer"
              >
                {t('cleaners.deselectHiddenBtn', { count: hiddenSelectedItems.length })}
              </button>
            </div>
          )}

          {/* Option B Two-Pane Master-Detail Layout */}
          <div className="grid grid-cols-1 lg:grid-cols-12 gap-5 items-start">
            {/* Left pane: Category checklist */}
            <div className="lg:col-span-4 divide-y divide-[#E6E4DF] border-t border-b border-[#E6E4DF]">
              <button
                type="button"
                aria-pressed={activeCategory === ALL_CATEGORIES}
                onClick={() => { setActiveCategory(ALL_CATEGORIES); setRowLimit(CLEANER_ROW_CAP); }}
                className={`w-full flex items-center justify-between gap-2 px-3 py-2.5 text-start text-xs font-medium cursor-pointer transition-colors ${
                  activeCategory === ALL_CATEGORIES ? 'bg-blue-50 text-blue-700' : 'text-slate-900 hover:bg-slate-50'
                }`}
              >
                <span>All ({matches.size})</span>
                <span className="flex items-center gap-1.5 shrink-0">
                  <span className="font-mono tabular-nums" dir="ltr">{fmtBytesMb(matchedBytes)}</span>
                  <ChevronRight className={`h-3.5 w-3.5 rtl:rotate-180 ${activeCategory === ALL_CATEGORIES ? 'text-blue-700' : 'text-slate-400'}`} aria-hidden="true" />
                </span>
              </button>

              {categories.map((cat) => {
                const isActive = activeCategory === cat.key;
                return (
                  <button
                    key={cat.key}
                    type="button"
                    aria-pressed={isActive}
                    onClick={() => { setActiveCategory(cat.key); setRowLimit(CLEANER_ROW_CAP); }}
                    className={`w-full flex items-center justify-between gap-2 px-3 py-2.5 text-start text-xs font-medium cursor-pointer transition-colors ${
                      isActive ? 'bg-blue-50 text-blue-700' : 'text-slate-900 hover:bg-slate-50'
                    }`}
                  >
                    <span className="capitalize truncate">
                      {cat.label}
                      {cat.selectedCount > 0 && (
                        <span className="ms-1.5 text-[11px] text-slate-500">({cat.selectedCount})</span>
                      )}
                    </span>
                    <span className="flex items-center gap-1.5 shrink-0">
                      <span className="font-mono tabular-nums" dir="ltr">{fmtBytesMb(cat.bytes)}</span>
                      <ChevronRight className={`h-3.5 w-3.5 rtl:rotate-180 ${isActive ? 'text-blue-700' : 'text-slate-400'}`} aria-hidden="true" />
                    </span>
                  </button>
                );
              })}
            </div>

            {/* Right pane: Persistent Inspector showing selected category items */}
            <div className="lg:col-span-8 min-w-0 lg:border-s lg:border-[#E6E4DF] lg:ps-5">
              {activeItems.length === 0 ? (
                <p className="py-6 text-xs text-slate-500">{t('quickClean.noMatches')}</p>
              ) : activeItems.length > 80 ? (
                <VirtualList
                  items={activeItems}
                  rowHeight={68}
                  ariaLabel={activeCategory}
                  getKey={(it) => it.id}
                  renderRow={renderCleanerRow}
                />
              ) : (
                <>
                  <div className="divide-y divide-[#E6E4DF] border-t border-[#E6E4DF] lg:border-t-0">
                    {activeItems.slice(0, rowLimit).map(renderCleanerRow)}
                  </div>
                  {activeItems.length > rowLimit && (
                    <div className="pt-3 border-t border-[#E6E4DF]">
                      <button
                        type="button"
                        onClick={() => setRowLimit((n) => n + CLEANER_ROW_CAP)}
                        className="text-xs font-medium text-blue-700 hover:underline cursor-pointer"
                      >
                        {t('duplicates.showMore')} ({rowLimit}/{activeItems.length})
                      </button>
                    </div>
                  )}
                </>
              )}
            </div>
          </div>
        </fieldset>
      )}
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

  // Hide empty Rule-Pack Trust Store unless rules exist or there is an error to report
  if (loading || (packs.length === 0 && !error)) {
    return null;
  }

  return (
    <section className="border-t border-[#E6E4DF] pt-5">
      <h3 className="text-sm font-semibold text-slate-900 mb-2">{t('cleaners.rulePacksTitle')}</h3>
      {error && (
        <div role="alert" className="mb-2 text-xs text-rose-700">{error}</div>
      )}
      <div className="divide-y divide-[#E6E4DF]">
        {packs.map((pack) => (
          <div key={pack.file_name} className="py-3 text-xs space-y-1">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2 min-w-0">
                <span className="font-medium text-slate-900">{pack.name}</span>
                <span className="font-mono text-[11px] text-slate-500" dir="ltr">{pack.file_name}</span>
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
                      className="rounded-lg border border-rose-300 bg-rose-50 px-2.5 py-1 text-[11px] font-medium text-rose-800 hover:bg-rose-100 disabled:opacity-50 cursor-pointer"
                    >
                      {t('cleaners.rulePacksRevokeBtn')}
                    </button>
                  ) : (
                    <button
                      type="button"
                      disabled={busyKey === pack.publisher_pubkey_hex || pack.signature_status === 'tampered'}
                      title={pack.signature_status === 'tampered' ? t('cleaners.rulePacksTamperedHint') : undefined}
                      onClick={() => void updateTrust('trust', pack)}
                      className="rounded-lg border border-slate-300 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
                    >
                      {t('cleaners.rulePacksTrustBtn')}
                    </button>
                  )}
                </div>
              )}
            </div>
            {pack.signature_status === 'tampered' && (
              <p className="text-[11px] text-rose-700">{t('cleaners.rulePacksTamperedHint')}</p>
            )}
            <div className="text-[11px] text-slate-500 font-mono break-all" dir="ltr">
              {t('cleaners.rulePacksFingerprint')}: {pack.fingerprint_blake3}
            </div>
            {pack.target_summary.length > 0 && (
              <div className="text-[11px] text-slate-600 break-all">
                <span>{t('cleaners.rulePacksTargets')}: </span>
                <span className="font-mono" dir="ltr">{pack.target_summary.join(', ')}</span>
              </div>
            )}
          </div>
        ))}
      </div>
    </section>
  );
}

/* ==================== #24 NTFS LZX FOLDER COMPRESSION PANEL ==================== */
export function FolderCompressionPanel({ onToast }: { onToast?: (msg: string, variant?: ToastVariant) => void }) {
  const { lang, t } = useI18n();
  const [folderPath, setFolderPath] = useState('');
  const [pathError, setPathError] = useState<string | null>(null);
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
    algorithm: 'XPRESS4K' | 'XPRESS8K' | 'XPRESS16K' | 'LZX';
    preview: CompressPreview;
  } | null>(null);
  const [execResult, setExecResult] = useState<{ savedMb: number } | null>(null);
  const [undoResult, setUndoResult] = useState(false);
  const pathShake = useErrorShake();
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
    if (busy) return;
    if (!trimmed) {
      setPathError(t('validation.pathRequired'));
      pathShake.triggerShake();
      return;
    }
    if (INVALID_LOCAL_PATH_RE.test(trimmed)) {
      setPathError(t('validation.pathInvalid'));
      pathShake.triggerShake();
      return;
    }
    setPathError(null);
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
      const serverAlgoRaw = data?.algorithm ?? data?.preview?.algorithm;
      const serverAlgo = typeof serverAlgoRaw === 'string' && serverAlgoRaw.trim()
        ? serverAlgoRaw.trim().toUpperCase()
        : null;
      if (!serverAlgo) {
        throw new Error('Server preview did not return a bound compression algorithm. Please update the backend or retry.');
      }
      if (serverAlgo !== algo) {
        throw new Error(`Compression preview returned algorithm ${serverAlgo}, which does not match requested ${algo}.`);
      }
      setPreviewData({
        ...data,
        algorithm: serverAlgo as 'XPRESS4K' | 'XPRESS8K' | 'XPRESS16K' | 'LZX',
      });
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
      setError(formatActionableError(e, 'Compression preview failed', lang));
    } finally {
      setLoading(false);
    }
  };

  const runExecute = async () => {
    if (!previewData || busy || execResult) return;
    if (!previewData.algorithm || previewData.algorithm !== algo) {
      setError('Selected compression algorithm changed since preview. Please re-run preview first.');
      return;
    }
    setExecuting(true);
    setError(null);
    const previewAlgo = previewData.algorithm;
    try {
      const res = await apiFetch('/api/phase5/compress/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          plan_id: previewData.plan_id,
          item_id: previewData.item_id,
          path: previewData.preview.canonical_path,
          algorithm: previewAlgo,
          is_game: false,
          undo: false,
          confirmed: true,
        }),
      });
      const data = await res.json();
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
      const isNoOp = data.no_op === true || data.outcome === 'no_op' || data.unchanged === true ||
        (Number(data.compressed_files ?? -1) === 0 && savedMb === 0);
      if (isNoOp) {
        const msg = data.message || 'No eligible files were compressed (0 bytes saved).';
        setPreviewData(null);
        setError(msg);
        onToast?.(msg, 'warning');
        return;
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
          algorithm: previewData.algorithm || algo,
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
    <BentoCard title={t('compress.title')}>
      <div className="space-y-4">
        <div className="flex flex-col sm:flex-row gap-2">
          <input
            type="text"
            aria-label={t('compress.pathAria')}
            aria-invalid={Boolean(pathError)}
            aria-describedby={pathError ? 'compress-path-error' : undefined}
            value={folderPath}
            disabled={busy}
            onChange={(e) => {
              const val = e.target.value;
              resetPreview();
              setFolderPath(val);
              setPathError(val.trim() && INVALID_LOCAL_PATH_RE.test(val) ? t('validation.pathInvalid') : null);
            }}
            onKeyDown={(e) => { if (e.key === 'Enter') void runPreview(); }}
            placeholder={t('compress.pathPlaceholder')}
            className={`flex-1 rounded-lg border bg-white px-3 py-2 text-xs font-mono text-slate-800 ${
              pathError ? `border-rose-400 ${pathShake.shakeClass}` : 'border-slate-200'
            }`}
            dir="ltr"
          />
          <div className="flex flex-wrap items-center gap-2">
            <label htmlFor="compress-algo" className="text-xs text-slate-600 shrink-0">{t('p5.algoLabel')}</label>
            <select
              id="compress-algo"
              value={algo}
              disabled={busy}
              onChange={(e) => { resetPreview(); setAlgo(e.target.value as any); }}
              className="rounded-lg border border-slate-200 bg-white px-2.5 py-2 text-xs font-mono"
              dir="ltr"
            >
              <option value="XPRESS4K">XPRESS4K</option>
              <option value="XPRESS8K">XPRESS8K</option>
              <option value="XPRESS16K">XPRESS16K</option>
              <option value="LZX">LZX</option>
            </select>
            <label htmlFor="compress-min-age" className="text-xs text-slate-600 shrink-0">{t('compress.minAgeLabel')}</label>
            <input
              id="compress-min-age"
              type="number"
              min={0}
              max={3650}
              value={minAgeDays}
              disabled={busy}
              onChange={(e) => { resetPreview(); setMinAgeDays(Math.max(0, Number(e.target.value) || 0)); }}
              className="w-16 rounded-lg border border-slate-200 bg-white px-2 py-2 text-xs font-mono"
              dir="ltr"
            />
            <button
              type="button"
              disabled={busy || !folderPath.trim() || Boolean(pathError)}
              onClick={runPreview}
              className={`inline-flex items-center gap-1.5 rounded-lg px-4 py-2 text-xs font-medium disabled:opacity-50 cursor-pointer shrink-0 ${
                pv ? 'border border-slate-300 bg-white text-slate-700 hover:bg-slate-50' : 'bg-[#1D4ED8] text-white hover:bg-blue-800'
              }`}
            >
              <Archive className="h-3.5 w-3.5" aria-hidden="true" />
              {loading ? t('compress.analyzing') : t('compress.previewBtn')}
            </button>
          </div>
        </div>
        {pathError && <p id="compress-path-error" role="alert" className="text-xs text-rose-700">{pathError}</p>}

        {error && (
          <div role="alert" className="flex items-center gap-2 text-xs text-rose-700">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        {pv && (
          <div className="border-t border-[#E6E4DF] pt-4 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-medium text-slate-900 font-mono" dir="ltr">{pv.canonical_path}</div>
                <div className="text-[11px] text-slate-500">
                  {t('compress.volumeMeta', {
                    volume: pv.volume_root,
                    fs: pv.filesystem,
                    files: pv.file_count.toLocaleString(),
                  })}
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                {entropyInfo && (
                  <span className="font-mono text-[11px] text-slate-600" dir="ltr">
                    {t('p5.entropyBadge', {
                      bits: entropyInfo.entropy_bits_per_byte.toFixed(2),
                      ratio: entropyInfo.predicted_ratio.toFixed(2),
                      algo: entropyInfo.recommended_algo,
                    })}
                  </span>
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
                    className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {t('p5.entropyCheckBtn')}
                  </button>
                )}
                {!pv.eligible_by_age && <Badge tone="amber">{t('compress.recentBadge')}</Badge>}
              </div>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-4 py-2 text-xs border-t border-b border-[#E6E4DF]">
              <div>
                <div className="text-[11px] text-slate-500">{t('compress.logicalSize')}</div>
                <div className="font-mono font-semibold text-slate-900 tabular-nums" dir="ltr">{fmtBytesMb(pv.logical_bytes)}</div>
              </div>
              <div>
                <div className="text-[11px] text-slate-500">{t('compress.allocatedSize')}</div>
                <div className="font-mono font-semibold text-slate-900 tabular-nums" dir="ltr">{fmtBytesMb(pv.allocated_bytes)}</div>
              </div>
              <div>
                <div className="text-[11px] text-slate-500">{t('compress.estimatedSavings')}</div>
                <div className="font-mono font-semibold text-blue-700 tabular-nums" dir="ltr">{fmtBytesMb(pv.estimated_saved_bytes)}</div>
              </div>
            </div>

            <div className="rounded-lg bg-slate-900 text-slate-100 px-3 py-2 font-mono text-[11px] overflow-x-auto" dir="ltr">
              {pv.command_preview.replace(/\/EXE:[A-Z0-9]+/i, `/EXE:${algo}`)}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy || !!execResult}
                onClick={runExecute}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[#1D4ED8] px-4 py-2 text-xs font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
              >
                <Play className="h-3.5 w-3.5" aria-hidden="true" />
                {executing ? t('compress.compressing') : t('compress.executeBtn')}
              </button>
              <button
                type="button"
                disabled={busy || !execResult}
                onClick={runUndo}
                className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-4 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
              >
                <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
                {undoing ? t('compress.decompressing') : t('compress.undoBtn')}
              </button>
            </div>
          </div>
        )}

        {execResult && (
          <div role="status" aria-live="polite" className="text-xs text-slate-900 space-y-0.5 pt-2 border-t border-[#E6E4DF]">
            <div className="font-medium flex items-center gap-1.5">
              <CheckmarkDraw size={16} className="text-blue-700" />
              {t('compress.execSuccessTitle')}
            </div>
            <div className="font-mono text-[11px] text-slate-600" dir="ltr">
              {t('compress.execSuccessMetrics', { succeeded: 1, saved: execResult.savedMb })}
            </div>
          </div>
        )}

        {undoResult && (
          <div role="status" aria-live="polite" className="text-xs text-slate-800 flex items-center gap-2 pt-2 border-t border-[#E6E4DF]">
            <RotateCcw className="h-4 w-4 text-slate-600 shrink-0" aria-hidden="true" />
            <span>{t('compress.undoSuccess')}</span>
          </div>
        )}
      </div>
    </BentoCard>
  );
}

/* ==================== #62 SMART FOLDER ORGANIZER PANEL ==================== */
export function SmartFolderOrganizerPanel({ onToast }: { onToast?: (msg: string, variant?: ToastVariant) => void }) {
  const { lang, t } = useI18n();
  const [targetDir, setTargetDir] = useState('');
  const [dirError, setDirError] = useState<string | null>(null);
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
  const [moveLimit, setMoveLimit] = useState(ORGANIZER_ROW_CAP);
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
      const movedCount = Number(execData.moved_count ?? 0);
      const failedItems: any[] = Array.isArray(execData.failed)
        ? execData.failed
        : Array.isArray(execData.errors)
          ? execData.errors
          : Array.isArray(execData.results)
            ? execData.results.filter((r: any) => r?.ok === false || r?.status === 'failed' || r?.error)
            : [];
      const failedCount = Number(execData.failed_count ?? failedItems.length);
      const firstErr = failedItems[0]?.error || failedItems[0]?.reason || failedItems[0]?.message || (typeof failedItems[0] === 'string' ? failedItems[0] : null);
      if (movedCount === 0 && (failedCount > 0 || execData.ok === false)) {
        const errMsg = firstErr
          ? `Organizer failed (${failedCount || eligibleIds.length} failed): ${firstErr}`
          : `Organizer failed (${failedCount || eligibleIds.length} items could not be moved).`;
        setError(errMsg);
        onToast?.(errMsg, 'error');
        return;
      }
      const msg = failedCount > 0
        ? `${t('p3.organizerDone', { count: movedCount })} (${failedCount} failed${firstErr ? `: ${firstErr}` : ''})`
        : t('p3.organizerDone', { count: movedCount });
      setExecMsg(msg);
      if (failedCount === 0) setServerPlan(null);
      onToast?.(msg, failedCount > 0 || movedCount === 0 ? 'warning' : 'success');
    } catch (e: any) {
      setError(e?.message || t('p3.unavailable'));
    } finally {
      setExecBusy(false);
    }
  };

  const inspectFolder = async (dirPath: string) => {
    const trimmed = dirPath.trim();
    if (loading || execBusy) return;
    if (!trimmed) {
      setDirError(t('validation.pathRequired'));
      return;
    }
    if (INVALID_LOCAL_PATH_RE.test(trimmed)) {
      setDirError(t('validation.pathInvalid'));
      return;
    }
    setDirError(null);
    setServerPlan(null);
    setExecMsg(null);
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
          } catch { /* best-effort */ }
        })
      );
      setInspectedDir(trimmed);
      setFiles(directFiles);
      setExistingDestPaths(subExisting);
      setMoveLimit(ORGANIZER_ROW_CAP);
    } catch (e: any) {
      setInspectedDir('');
      setFiles([]);
      setExistingDestPaths([]);
      setError(formatActionableError(e, 'Failed to inspect folder', lang));
    } finally {
      setLoading(false);
    }
  };

  const plannedMoves = useMemo(() => {
    if (!inspectedDir || files.length === 0) return [];
    if (mode === 'keyword' && !keywordFolderValid) return [];
    return buildOrganizerMovePlan(
      files,
      { mode, targetRoot: inspectedDir, keywordPrefix, keywordFolder },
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

  const hasMoves = plannedMoves.length > 0;

  return (
    <BentoCard
      title={t('organizer.title')}
      action={<span className="text-xs text-slate-500">{t('organizer.badge')}</span>}
    >
      <div className="space-y-4">
        <div className="flex flex-wrap gap-2">
          <input
            type="text"
            aria-label={t('organizer.targetAria')}
            aria-invalid={Boolean(dirError)}
            aria-describedby={dirError ? 'organizer-dir-error' : undefined}
            value={targetDir}
            disabled={loading || execBusy}
            onKeyDown={event => { if (event.key === 'Enter') void inspectFolder(targetDir); }}
            onChange={(e) => {
              const val = e.target.value;
              setTargetDir(val);
              setDirError(val.trim() && INVALID_LOCAL_PATH_RE.test(val) ? t('validation.pathInvalid') : null);
              setServerPlan(null);
              setExecMsg(null);
              setInspectedDir('');
              setFiles([]);
              setExistingDestPaths([]);
              setError(null);
            }}
            placeholder={t('organizer.targetPlaceholder')}
            className={`flex-1 min-w-[220px] rounded-lg border bg-white px-3 py-2 text-xs font-mono text-slate-800 ${
              dirError ? 'border-rose-400' : 'border-slate-200'
            }`}
            dir="ltr"
          />
          <button
            type="button"
            disabled={loading || execBusy || !targetDir.trim() || Boolean(dirError)}
            onClick={() => inspectFolder(targetDir)}
            className={`inline-flex items-center gap-1.5 rounded-lg px-4 py-2 text-xs font-medium disabled:opacity-50 cursor-pointer ${
              hasMoves ? 'border border-slate-300 bg-white text-slate-700 hover:bg-slate-50' : 'bg-[#1D4ED8] text-white hover:bg-blue-800'
            }`}
          >
            <FolderSync className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
            {loading ? t('organizer.inspecting') : t('organizer.generateBtn')}
          </button>
        </div>
        {dirError && <p id="organizer-dir-error" role="alert" className="text-xs text-rose-700">{dirError}</p>}

        <div className="flex flex-wrap items-center gap-1.5 text-xs">
          <span className="font-medium text-slate-600 me-1">{t('organizer.ruleLabel')}</span>
          {([
            { id: 'category', label: t('organizer.ruleCategory') },
            { id: 'date', label: t('organizer.ruleDate') },
            { id: 'keyword', label: t('organizer.ruleKeyword') },
          ] as const).map((r) => (
            <button
              key={r.id}
              type="button"
              aria-pressed={mode === r.id}
              disabled={loading || execBusy}
              onClick={() => { setMode(r.id); setServerPlan(null); setExecMsg(null); }}
              className={`rounded-lg px-3 py-1.5 text-xs font-medium cursor-pointer ${
                mode === r.id ? 'bg-blue-50 text-blue-700' : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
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
              className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono"
              dir="ltr"
            />
            <input
              type="text"
              aria-label={t('organizer.destFolderAria')}
              aria-invalid={!keywordFolderValid}
              value={keywordFolder}
              onChange={(e) => setKeywordFolder(e.target.value)}
              placeholder={t('organizer.destFolderPlaceholder')}
              className={`rounded-lg border bg-white px-3 py-1.5 text-xs font-mono ${
                !keywordFolderValid ? 'border-rose-400' : 'border-slate-200'
              }`}
              dir="ltr"
            />
            {!keywordFolderValid && (
              <span role="alert" className="w-full text-[11px] font-medium text-rose-700">{t('organizer.invalidFolder')}</span>
            )}
          </div>
        )}

        {error && (
          <div role="alert" className="flex items-center gap-2 text-xs text-rose-700">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}

        {hasMoves && (
          <div className="space-y-3 border-t border-[#E6E4DF] pt-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-xs font-medium text-slate-700">
                {t('organizer.previewSummary', { count: plannedMoves.length })}
              </span>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={async () => { if (!await openLocalFolder(inspectedDir)) setError(t('app.openFailed')); }}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('organizer.openFolder')}
                </button>
                <button
                  type="button"
                  onClick={exportMoveScript}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  <Download className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('organizer.exportScriptBtn', { count: plannedMoves.length })}
                </button>
                {(mode === 'category' || mode === 'date') && !serverPlan && (
                  <button
                    type="button"
                    disabled={execBusy}
                    onClick={previewNativeOrganizerPlan}
                    className="inline-flex items-center gap-1.5 rounded-lg bg-[#1D4ED8] px-3.5 py-1.5 text-xs font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
                  >
                    <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                    {execBusy ? t('cleaners.generatingPlan') : t('p3.organizerExecBtn')}
                  </button>
                )}
              </div>
            </div>

            {serverPlan && (
              <div role="region" aria-label={t('cleaners.planRegionAria')} className="border-t border-b border-[#E6E4DF] py-3 space-y-2.5 text-xs">
                <div className="flex flex-wrap items-center justify-between gap-2 min-w-0">
                  <span className="font-medium text-slate-900">
                    {t('cleaners.planReadyTitle', { id: serverPlan.plan_id })}{' '}
                    <span className="font-mono text-slate-600">
                      ({serverPlan.moves.filter((m) => !m.blocked_reason).length}/{serverPlan.moves.length})
                    </span>
                  </span>
                  <div className="flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      onClick={() => setServerPlan(null)}
                      className="rounded-lg border border-slate-300 bg-white px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                    >
                      {t('cleaners.cancelBtn')}
                    </button>
                    <button
                      type="button"
                      disabled={execBusy || !serverPlan.moves.some((m) => !m.blocked_reason)}
                      onClick={confirmNativeOrganizerExecute}
                      className="inline-flex items-center gap-1 rounded-lg bg-[#1D4ED8] px-3 py-1 text-xs font-medium text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
                    >
                      <Play className="h-3.5 w-3.5" aria-hidden="true" />
                      {execBusy ? t('cleaners.movingBtn') : t('p3.organizerExecBtn')}
                    </button>
                  </div>
                </div>
                <ul className="max-h-40 overflow-y-auto divide-y divide-[#E6E4DF] text-[11px]">
                  {serverPlan.moves.map((m) => (
                    <li key={m.id} className="flex flex-wrap items-center gap-2 py-1.5 min-w-0">
                      <span className="font-mono break-all" dir="ltr">{m.from} → {m.to}</span>
                      {m.blocked_reason && <Badge tone="coral">{m.blocked_reason}</Badge>}
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {execMsg && <div role="status" className="text-xs font-medium text-slate-900">{execMsg}</div>}

            <div className="overflow-x-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-[#E6E4DF] text-slate-500">
                    <th className="py-2 pe-3 font-medium">{t('organizer.colSource')}</th>
                    <th className="py-2 pe-3 font-medium">{t('organizer.colDest')}</th>
                    <th className="py-2 font-medium">{t('organizer.colBucket')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[#E6E4DF]">
                  {plannedMoves.slice(0, moveLimit).map((m) => (
                    <tr key={m.id}>
                      <td className="py-2 pe-3 font-mono text-[11px] text-slate-700 break-all" dir="ltr">{m.sourcePath}</td>
                      <td className="py-2 pe-3 font-mono text-[11px] text-slate-900 break-all" dir="ltr">
                        {m.destPath}
                        {m.collisionResolved && (
                          <span className="ms-1.5"><Badge tone="amber">{t('organizer.collisionRenamed')}</Badge></span>
                        )}
                      </td>
                      <td className="py-2 text-[11px] text-slate-600">{m.bucket}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {plannedMoves.length > moveLimit && (
                <div className="pt-2.5">
                  <button
                    type="button"
                    onClick={() => setMoveLimit((n) => n + ORGANIZER_ROW_CAP)}
                    className="text-xs font-medium text-blue-700 hover:underline cursor-pointer"
                  >
                    {t('duplicates.showMore')} ({moveLimit}/{plannedMoves.length})
                  </button>
                </div>
              )}
            </div>
          </div>
        )}
      </div>
    </BentoCard>
  );
}

/* ==================== COMBINED PAGE ==================== */
export function CleanersAndOrganizerPage({ onRefreshBundle, onNavigate, onToast, settings, onSaveSettings }: CleanersPageProps) {
  const { t } = useI18n();
  const [tab, setTab] = useState<CleanerTab>(() => readCleanerSubTab());
  const [loadedSettings, setLoadedSettings] = useState<AtlasSettings | null>(null);

  const handleTabChange = (next: CleanerTab) => {
    setTab(next);
    writeCleanerSubTab(next);
  };

  useEffect(() => {
    if (settings) return;
    let active = true;
    void (async () => {
      try {
        const res = await apiFetch('/api/settings');
        if (!res.ok || !active) return;
        const json = await res.json();
        if (active && json && typeof json === 'object') setLoadedSettings(json);
      } catch { /* graceful fallback */ }
    })();
    return () => { active = false; };
  }, [settings]);

  return (
    <div className="space-y-4">
      <ViewTabs
        label={t('cleaners.tablistAria')}
        value={tab}
        onChange={handleTabChange}
        items={[
          { id: 'cleaners', label: t('cleaners.tabCleaners'), icon: Eraser },
          { id: 'compress', label: t('cleaners.tabCompress'), icon: Archive },
          { id: 'games', label: t('p3.tabGames'), icon: Play },
          { id: 'organizer', label: t('cleaners.tabOrganizer'), icon: FolderSync },
        ]}
      >
        {tab === 'cleaners' && (
          <div className="space-y-5">
            <CleanersPanel
              onRefreshBundle={onRefreshBundle}
              onNavigate={onNavigate}
              onToast={onToast}
              initialSettings={settings ?? loadedSettings}
              onSaveSettings={onSaveSettings}
            />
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
      </ViewTabs>
    </div>
  );
}
