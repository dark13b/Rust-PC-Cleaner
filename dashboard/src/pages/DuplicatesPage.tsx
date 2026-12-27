import React, { useEffect, useMemo, useState } from 'react';
import {
  ChevronRight, Trash2, RefreshCw, Eye, EyeOff, FolderOpen,
  ArrowUpDown, CheckSquare, SlidersHorizontal,
} from 'lucide-react';
import { usePathVerification } from '../components/usePathVerification';
import { ViewTabs } from '../components/ViewTabs';
import { apiFetch } from '../api';
import { CommonProps, DuplicateFolderGroup, fmtGB, fmtTime, openLocalFolder } from '../types';
import { formatActionableError, useI18n } from '../i18n';
import { Badge, PathActions } from '../components/UiPrimitives';
import {
  DeleteCollapse,
  RollingNumber,
  ScrambleHash,
  StackedChips,
  usePulseOnChange,
} from '../components/UxPrimitives';
import {
  EMPTY_PRECISION_FILTER, PrecisionFilterBar, PrecisionFilterItem, PrecisionFilterState,
} from '../components/PrecisionFilterBar';
import { DuplicateFileEntry, SmartDuplicateRule, applySmartDuplicateRule } from '../utils/duplicateRules';
import { DuplicateFoldersTab } from '../components/DuplicateFoldersTab';
import { NearDuplicatesTab, PhotoCompareModal } from '../components/Phase3ScanPanels';
import { SimilarAudioTab } from '../components/Phase5CorePanels';
import { useVirtualRows } from '../components/VirtualList';

const IMAGE_EXT_RE = /\.(png|jpe?g|webp|gif|bmp)$/i;
const DEFAULT_GROUP_LIMIT = 40;

type DupTab = 'files' | 'folders' | 'near' | 'audio';

function readDupSubTab(): DupTab {
  if (typeof window === 'undefined') return 'files';
  const raw = new URLSearchParams(window.location.search).get('sub');
  if (raw === 'files' || raw === 'folders' || raw === 'near' || raw === 'audio') return raw;
  return 'files';
}

function writeDupSubTab(next: DupTab) {
  if (typeof window === 'undefined') return;
  const params = new URLSearchParams(window.location.search);
  params.set('sub', next);
  const qs = params.toString();
  window.history.replaceState(null, '', `${window.location.pathname}${qs ? `?${qs}` : ''}${window.location.hash}`);
}

function parentFolderOf(p: string): string {
  const normalized = (p || '').replace(/\//g, '\\');
  const idx = normalized.lastIndexOf('\\');
  return idx > 0 ? normalized.slice(0, idx) : normalized;
}

export function DuplicatesPage({
  bundle,
  favorites,
  onToggleFavorite,
  onNavigate,
  onInspectPath,
  onRequestRecycle,
  onTriggerRescan,
  settings,
  onIgnoreDuplicate,
  onToast,
}: CommonProps) {
  const { lang, t } = useI18n();
  const isAdvanced = !!settings?.advanced_mode;
  const dups = bundle.duplicates || {};
  const sum = dups.summary || {};
  const [activeGroupHash, setActiveGroupHash] = useState<string | null>(null);
  const [requestedCopies, setSelectedCopies] = useState<Record<string, boolean>>({});
  const [preferredKeepers, setPreferredKeepers] = useState<Record<string, string>>({});
  const { liveExists, verifying, verify, message, failed } = usePathVerification(dups.verified_groups);
  const [sortBy, setSortBy] = useState<'size' | 'count' | 'path'>('size');
  const [sortDir, setSortDir] = useState<'desc' | 'asc'>('desc');
  const [folderPick, setFolderPick] = useState('');
  const [activeTab, setActiveTab] = useState<DupTab>(() => readDupSubTab());
  const [paranoiaVerify, setParanoiaVerify] = useState(false);
  const [hardlinkBusy, setHardlinkBusy] = useState(false);
  const [lastHardlinked, setLastHardlinked] = useState<string[]>([]);
  const [paranoiaResult, setParanoiaResult] = useState<Record<string, { ok: boolean; digest?: string; mismatches?: string[] }>>({});
  const [comparePaths, setComparePaths] = useState<string[] | null>(null);
  const [activeSmartRule, setActiveSmartRule] = useState<SmartDuplicateRule | null>(null);
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);
  const [showAdvancedFilter, setShowAdvancedFilter] = useState(false);
  const [visibleLimit, setVisibleLimit] = useState(DEFAULT_GROUP_LIMIT);
  const [ignoringHash, setIgnoringHash] = useState<string | null>(null);

  const handleTabChange = (next: DupTab) => {
    setActiveTab(next);
    writeDupSubTab(next);
  };

  // Clear stale selections whenever duplicate scan data refreshes (UI-06)
  useEffect(() => {
    setSelectedCopies({});
    setPreferredKeepers({});
    setActiveSmartRule(null);
    setActiveGroupHash(null);
    setFolderPick('');
    setVisibleLimit(DEFAULT_GROUP_LIMIT);
    setComparePaths(null);
  }, [dups.generated_at, dups.verified_groups]);

  const dupFolderGroups: DuplicateFolderGroup[] = dups.duplicate_folders || [];

  const ignoredSet = useMemo(
    () => new Set((settings?.ignored_duplicate_groups || []).map((h) => h.toLowerCase())),
    [settings?.ignored_duplicate_groups]
  );

  const visibleGroups = useMemo(() => {
    const raw = (dups.verified_groups || []).filter(
      (g: any) => !ignoredSet.has(String(g.hash_sha256 || '').toLowerCase())
    );
    const sorted = [...raw].sort((a: any, b: any) => {
      let cmp = 0;
      if (sortBy === 'size') {
        cmp = (a.recoverable_mb || 0) - (b.recoverable_mb || 0);
      } else if (sortBy === 'count') {
        cmp = (a.copies || 0) - (b.copies || 0);
      } else {
        const pa = String(a.files?.[0]?.path || '').toLowerCase();
        const pb = String(b.files?.[0]?.path || '').toLowerCase();
        cmp = pa.localeCompare(pb);
      }
      return sortDir === 'desc' ? -cmp : cmp;
    });
    return sorted;
  }, [dups.verified_groups, ignoredSet, sortBy, sortDir]);

  const displayedGroups = useMemo(
    () => visibleGroups.slice(0, visibleLimit),
    [visibleGroups, visibleLimit]
  );
  const groupVirtual = useVirtualRows({ count: displayedGroups.length, rowHeight: 64 });

  const activeGroup = useMemo(
    () => visibleGroups.find((g: any) => g.hash_sha256 === activeGroupHash) ?? null,
    [visibleGroups, activeGroupHash]
  );

  // Scoped strictly to displayedGroups so hidden groups beyond pagination are never silently selected (UI-06).
  const selectable = useMemo(() => {
    const candidates = new Set<string>();
    const protectedPaths = new Set<string>();
    for (const group of displayedGroups) {
      const live = (group.files || []).filter((file: DuplicateFileEntry) => file.path && liveExists[file.path] !== false);
      const preferred = preferredKeepers[group.hash_sha256];
      const keeper = live.find((file: DuplicateFileEntry) => file.path === preferred)
        ?? live.find((file: DuplicateFileEntry) => file.is_recommended_keep)
        ?? live[0];
      if (!keeper) continue;
      protectedPaths.add(keeper.path);
      for (const file of live) candidates.add(file.path);
    }
    for (const path of protectedPaths) candidates.delete(path);
    return candidates;
  }, [displayedGroups, liveExists, preferredKeepers]);

  const selectedCopies = useMemo(() => Object.fromEntries(
    Object.entries(requestedCopies).filter(([path, selected]) => selected && selectable.has(path))
  ), [requestedCopies, selectable]);

  const duplicateFolders = useMemo(() => {
    const counts = new Map<string, number>();
    displayedGroups.forEach((g: any) => {
      (g.files || []).forEach((f: any) => {
        if (selectable.has(f.path)) {
          const dir = parentFolderOf(f.path);
          counts.set(dir, (counts.get(dir) || 0) + 1);
        }
      });
    });
    return Array.from(counts.entries())
      .sort((a, b) => b[1] - a[1])
      .slice(0, 60);
  }, [displayedGroups, selectable]);

  const selectAllInFolder = () => {
    if (!folderPick) return;
    const prefix = folderPick.toLowerCase();
    const next = { ...selectedCopies };
    let added = 0;
    displayedGroups.forEach((g: any) => {
      const files = g.files || [];
      const candidates = files.filter((f: any) => {
        const fDir = parentFolderOf(f.path || '').toLowerCase();
        return (
          selectable.has(f.path) &&
          (fDir === prefix || fDir.startsWith(`${prefix}\\`))
        );
      });
      candidates.forEach((f: any) => {
        if (!next[f.path]) {
          next[f.path] = true;
          added += 1;
        }
      });
    });
    setSelectedCopies(next);
    onToast?.(t('duplicates.selectFolderToast', { count: added, folder: folderPick }));
  };

  const selectedList = Object.entries(selectedCopies).filter(([, v]) => v).map(([k]) => k);

  const applySmartPreset = (rule: SmartDuplicateRule) => {
    const res = applySmartDuplicateRule(displayedGroups, rule, {
      preferredFolder: folderPick || undefined,
      liveExists,
    });
    setPreferredKeepers(res.keptByGroup);
    setActiveSmartRule(rule);
    setSelectedCopies(res.selectedPaths);
    onToast?.(
      t('duplicates.smartRuleToast', {
        rule: rule.replace(/_/g, ' '),
        count: res.totalSelected,
        mb: res.totalRecoverableMb,
        groups: displayedGroups.length,
      })
    );
  };

  const dupPrecisionItems: PrecisionFilterItem[] = useMemo(() => {
    const now = Date.now();
    const list: PrecisionFilterItem[] = [];
    displayedGroups.forEach((g: any) => {
      (g.files || []).forEach((f: any) => {
        if (selectable.has(f.path)) {
          const mtimeMs = f.mtime ? Date.parse(f.mtime) : NaN;
          const ageDays = Number.isFinite(mtimeMs) ? Math.max(0, Math.floor((now - mtimeMs) / 86_400_000)) : null;
          list.push({
            id: f.path,
            path: f.path,
            name: f.name,
            sizeBytes: Number(f.size_bytes ?? Math.round(((g.recoverable_mb || 0) / Math.max(1, (g.copies || 2) - 1)) * 1_048_576)),
            ageDays,
          });
        }
      });
    });
    return list;
  }, [displayedGroups, selectable]);

  const selectedCopiesSet = useMemo(() => new Set(selectedList), [selectedList]);

  const verifyAllVisible = () => verify(displayedGroups.flatMap((group: any) =>
    (group.files || []).map((file: DuplicateFileEntry) => file.path)));

  const runParanoiaVerify = async (group: any) => {
    const paths = (group.files || []).map((f: any) => String(f.path || '')).filter(Boolean);
    if (paths.length < 2) return;
    try {
      const res = await apiFetch('/api/phase5/duplicates/verify-bytes', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ paths }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(json.error || `HTTP ${res.status}`);
      setParanoiaResult((prev) => ({
        ...prev,
        [group.hash_sha256]: {
          ok: Boolean(json.all_identical),
          digest: json.digest_blake3,
          mismatches: Array.isArray(json.mismatches) ? json.mismatches : [],
        },
      }));
      onToast?.(
        json.all_identical ? t('p5.paranoiaMatchToast') : t('p5.paranoiaMismatchToast'),
        json.all_identical ? 'success' : 'warning'
      );
    } catch (e: any) {
      onToast?.(formatActionableError(e, t('p5.unavailable'), lang), 'error');
    }
  };

  const runHardlinkDedup = async () => {
    if (selectedList.length === 0 || hardlinkBusy) return;
    setHardlinkBusy(true);
    let linkedTotal = 0;
    let failedTotal = 0;
    let savedTotal = 0;
    let firstFailureReason: string | null = null;
    const linkedPaths: string[] = [];
    const selSet = new Set(selectedList);
    try {
      for (const group of displayedGroups) {
        const live = (group.files || []).filter((f: DuplicateFileEntry) => f.path && liveExists[f.path] !== false);
        const dupPaths = live.filter((f: DuplicateFileEntry) => selSet.has(f.path)).map((f: DuplicateFileEntry) => f.path);
        if (dupPaths.length === 0) continue;
        const preferred = preferredKeepers[group.hash_sha256];
        const survivor = live.find((f: DuplicateFileEntry) => f.path === preferred)
          ?? live.find((f: DuplicateFileEntry) => !selSet.has(f.path))
          ?? live[0];
        if (!survivor) continue;
        const res = await apiFetch('/api/phase5/duplicates/hardlink', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            survivor_path: survivor.path,
            duplicate_paths: dupPaths,
            verify_bytes: paranoiaVerify,
            dry_run: false,
            confirmed: true,
          }),
        });
        const json = await res.json().catch(() => ({}));
        if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
        const groupLinked = Number(json.linked_count || 0);
        linkedTotal += groupLinked;
        savedTotal += Number(json.saved_bytes || 0);
        let groupFailed = Number(json.failed_count || 0);
        if (Array.isArray(json.items)) {
          let itemFailed = 0;
          for (const it of json.items) {
            if (it?.status === 'linked' && typeof it.path === 'string') {
              linkedPaths.push(it.path);
            } else if (it?.status && it.status !== 'linked') {
              itemFailed += 1;
              if (!firstFailureReason) {
                firstFailureReason = it.error || it.reason || it.message || String(it.status);
              }
            }
          }
          groupFailed = Math.max(groupFailed, itemFailed);
        }
        if (json.ok === false && groupFailed === 0) {
          groupFailed = dupPaths.length;
        }
        failedTotal += groupFailed;
      }
      if (linkedTotal === 0 && failedTotal > 0) {
        const msg = firstFailureReason
          ? `Hardlink deduplication failed (${failedTotal} failed): ${firstFailureReason}`
          : `Hardlink deduplication failed (${failedTotal} items failed).`;
        onToast?.(msg, 'error');
      } else if (failedTotal > 0) {
        const base = t('p5.hardlinkDoneToast', {
          count: linkedTotal,
          size: fmtGB(savedTotal / 1_073_741_824),
        });
        onToast?.(`${base} (${failedTotal} failed${firstFailureReason ? `: ${firstFailureReason}` : ''})`, 'warning');
      } else if (linkedTotal === 0) {
        onToast?.('No duplicate files were hardlinked.', 'warning');
      } else {
        onToast?.(
          t('p5.hardlinkDoneToast', {
            count: linkedTotal,
            size: fmtGB(savedTotal / 1_073_741_824),
          }),
          'success'
        );
      }
    } catch (e: any) {
      const errMsg = formatActionableError(e, t('p5.unavailable'), lang);
      if (linkedTotal > 0) {
        onToast?.(`Partially linked ${linkedTotal} file(s) before error: ${errMsg}`, 'warning');
      } else {
        onToast?.(errMsg, 'error');
      }
    } finally {
      if (linkedPaths.length > 0) {
        const linkedSet = new Set(linkedPaths);
        setLastHardlinked((prev) => Array.from(new Set([...prev, ...linkedPaths])));
        setSelectedCopies((prev) => {
          const next: Record<string, boolean> = {};
          for (const [k, v] of Object.entries(prev)) {
            if (v && !linkedSet.has(k)) next[k] = true;
          }
          return next;
        });
      }
      setHardlinkBusy(false);
    }
  };

  const runHardlinkUndo = async () => {
    if (lastHardlinked.length === 0 || hardlinkBusy) return;
    setHardlinkBusy(true);
    let undone = 0;
    const undoneSet = new Set<string>();
    let firstErr: string | null = null;
    try {
      for (const path of lastHardlinked) {
        const res = await apiFetch('/api/phase5/duplicates/hardlink-undo', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ path, confirmed: true }),
        });
        const json = await res.json().catch(() => ({}));
        if (res.ok && json.unlinked && json.ok !== false && !json.error) {
          undone += 1;
          undoneSet.add(path);
        } else if (!firstErr) {
          firstErr = json.error || json.reason || json.message || `HTTP ${res.status}`;
        }
      }
      const remainingCount = lastHardlinked.length - undoneSet.size;
      if (undone === 0 && remainingCount > 0) {
        onToast?.(`Hardlink undo failed (${remainingCount} failed${firstErr ? `: ${firstErr}` : ''})`, 'error');
      } else if (remainingCount > 0) {
        onToast?.(`${t('p5.hardlinkUndoToast', { count: undone })} (${remainingCount} failed${firstErr ? `: ${firstErr}` : ''})`, 'warning');
      } else {
        onToast?.(t('p5.hardlinkUndoToast', { count: undone }), 'success');
      }
    } catch (e: any) {
      const errMsg = formatActionableError(e, t('p5.unavailable'), lang);
      if (undone > 0) {
        onToast?.(`Partially undid ${undone} hardlink(s) before error: ${errMsg}`, 'warning');
      } else {
        onToast?.(errMsg, 'error');
      }
    } finally {
      if (undoneSet.size > 0) {
        setLastHardlinked((prev) => prev.filter((p) => !undoneSet.has(p)));
      }
      setHardlinkBusy(false);
    }
  };

  const ignoredCount = (dups.verified_groups || []).length - visibleGroups.length;
  const recoverableGb = Number(sum.total_recoverable_gb || 0);
  const recoverableDisplay = fmtGB(recoverableGb);
  const dupSelPulse = usePulseOnChange(selectedList.length);

  return (
    <div className="space-y-4">
      {/* Crisp 1-line summary replacing the 4 colored KPI tiles and FreshnessBar */}
      <div className="flex flex-wrap items-baseline justify-between gap-3 pb-3 border-b border-[#E6E4DF]">
        <p className="text-sm text-slate-800 tabular-nums">
          <span className="font-semibold text-slate-900" dir="ltr">
            <RollingNumber value={recoverableDisplay} numericValue={recoverableGb} />
          </span>{' '}
          <span className="text-slate-600">{t('duplicates.kpiRecoverable').toLowerCase()}</span>{' '}
          <span className="text-slate-600">across</span>{' '}
          <span className="font-semibold text-slate-900">{visibleGroups.length}</span>{' '}
          <span className="text-slate-600">{t('duplicates.kpiGroups').toLowerCase()}</span>
          {selectedList.length > 0 && (
            <span className="ms-3 text-blue-700 font-medium">
              {t('duplicates.stickySelected', { count: selectedList.length })}
            </span>
          )}
        </p>

        {ignoredCount > 0 && (
          <div className="flex items-center gap-2 text-xs">
            <span className="text-slate-600">{t('duplicates.ignoredBanner', { count: ignoredCount })}</span>
            <button
              type="button"
              onClick={() => onNavigate('settings')}
              className="font-medium text-blue-700 hover:underline cursor-pointer"
            >
              {t('duplicates.manageIgnored')}
            </button>
          </div>
        )}
      </div>

      {/* URL-synced sub-tabs */}
      <ViewTabs
        label={t('duplicates.viewModeAria')}
        value={activeTab}
        onChange={handleTabChange}
        items={[
          { id: 'files', label: t('duplicates.tabFiles', { count: visibleGroups.length }) },
          { id: 'folders', label: t('duplicates.tabFolders', { count: dupFolderGroups.length }) },
          { id: 'near', label: t('p3.nearDupTab') },
          { id: 'audio', label: t('p5.audioTab') },
        ]}
      >
        {activeTab === 'audio' ? (
          <SimilarAudioTab onRequestRecycle={(paths) => onRequestRecycle(paths, false)} />
        ) : activeTab === 'near' ? (
          <NearDuplicatesTab onRequestRecycle={(paths) => onRequestRecycle(paths, false)} />
        ) : activeTab === 'folders' ? (
          <DuplicateFoldersTab
            dupFolderGroups={dupFolderGroups}
            onInspectPath={onInspectPath}
          />
        ) : (
          <div className="space-y-4">
            {/* Compact inline controls — zero competing filled blue pills */}
            <div className="flex flex-wrap items-center justify-between gap-2 pb-3 border-b border-[#E6E4DF]">
              <div className="flex flex-wrap items-center gap-1.5">
                {(
                  [
                    { id: 'keep_newest', label: t('duplicates.presetNewest') },
                    { id: 'keep_oldest', label: t('duplicates.presetOldest') },
                    { id: 'keep_shortest_path', label: t('duplicates.presetShortest') },
                    { id: 'keep_highest_resolution', label: t('duplicates.presetHighestRes') },
                    { id: 'prefer_folder', label: t('duplicates.presetPreferFolder') },
                  ] as const
                ).map((preset) => (
                  <button
                    key={preset.id}
                    type="button"
                    aria-pressed={activeSmartRule === preset.id}
                    disabled={preset.id === 'prefer_folder' && !folderPick}
                    title={preset.id === 'prefer_folder' && !folderPick ? t('duplicates.preferFolderDisabledHint') : undefined}
                    onClick={() => applySmartPreset(preset.id)}
                    className={`rounded-lg px-2.5 py-1.5 text-xs font-medium cursor-pointer disabled:opacity-45 ${
                      activeSmartRule === preset.id
                        ? 'bg-blue-50 text-blue-700'
                        : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                    }`}
                  >
                    {preset.label}
                  </button>
                ))}
              </div>

              <div className="flex flex-wrap items-center gap-1.5">
                <select
                  aria-label={t('duplicates.sortBy')}
                  value={sortBy}
                  onChange={(e) => setSortBy(e.target.value as 'size' | 'count' | 'path')}
                  className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700"
                >
                  <option value="size">{t('duplicates.sortSize')}</option>
                  <option value="count">{t('duplicates.sortCount')}</option>
                  <option value="path">{t('duplicates.sortPath')}</option>
                </select>
                <button
                  type="button"
                  onClick={() => setSortDir((d) => (d === 'desc' ? 'asc' : 'desc'))}
                  aria-label={sortDir === 'desc' ? t('duplicates.sortDesc') : t('duplicates.sortAsc')}
                  title={sortDir === 'desc' ? t('duplicates.sortDesc') : t('duplicates.sortAsc')}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  <ArrowUpDown className="h-3.5 w-3.5" aria-hidden="true" />
                </button>
                <button
                  type="button"
                  onClick={verifyAllVisible}
                  disabled={verifying || !displayedGroups.length}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-45 cursor-pointer"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${verifying ? 'animate-spin' : ''}`} aria-hidden="true" />
                  {t('common.verifyLiveDisk')}
                </button>
                <button
                  type="button"
                  aria-pressed={paranoiaVerify}
                  onClick={() => setParanoiaVerify((v) => !v)}
                  title="Verify exact byte-for-byte content using BLAKE3 hash before acting"
                  className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium cursor-pointer ${
                    paranoiaVerify
                      ? 'bg-blue-50 text-blue-700'
                      : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                  }`}
                >
                  <span>{t('p5.paranoiaToggle')}</span>
                </button>
                {dupPrecisionItems.length > 0 && (
                  <button
                    type="button"
                    aria-expanded={showAdvancedFilter}
                    onClick={() => setShowAdvancedFilter((v) => !v)}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    <SlidersHorizontal className="h-3.5 w-3.5" aria-hidden="true" />
                    {t('mode.advancedFilter')}
                  </button>
                )}
                {lastHardlinked.length > 0 && (
                  <button
                    type="button"
                    disabled={hardlinkBusy}
                    onClick={() => void runHardlinkUndo()}
                    title="Break NTFS hardlinks and restore independent copies"
                    className="inline-flex items-center gap-1.5 rounded-lg border border-amber-300 bg-amber-50 px-2.5 py-1.5 text-xs font-medium text-amber-900 hover:bg-amber-100 disabled:opacity-50 cursor-pointer"
                  >
                    {t('p5.hardlinkUndoBtn', { count: lastHardlinked.length })}
                  </button>
                )}
              </div>
            </div>

            {message && (
              <p className={failed ? 'notice warning' : 'text-xs text-slate-600'} role={failed ? 'alert' : 'status'}>
                {message}
              </p>
            )}

            {dupPrecisionItems.length > 0 && showAdvancedFilter && (
              <PrecisionFilterBar
                title={t('duplicates.precisionTitle')}
                items={dupPrecisionItems}
                selectedIds={selectedCopiesSet}
                filter={precisionFilter}
                onChangeFilter={setPrecisionFilter}
                onSelectMatching={(ids) => {
                  const next = { ...selectedCopies };
                  ids.forEach((id) => { next[id] = true; });
                  setSelectedCopies(next);
                }}
                onDeselectMatching={(ids) => {
                  const next = { ...selectedCopies };
                  ids.forEach((id) => { delete next[id]; });
                  setSelectedCopies(next);
                }}
              />
            )}

            {duplicateFolders.length > 0 && showAdvancedFilter && (
              <div className="flex flex-wrap items-center gap-2 text-xs">
                <label htmlFor="dup-folder-select" className="font-medium text-slate-600">
                  {t('duplicates.selectFolderLabel')}
                </label>
                <select
                  id="dup-folder-select"
                  value={folderPick}
                  onChange={(e) => setFolderPick(e.target.value)}
                  className="flex-1 min-w-[200px] max-w-md rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-mono text-slate-800"
                  dir="ltr"
                >
                  <option value="">{t('duplicates.selectFolderPlaceholder')}</option>
                  {duplicateFolders.map(([dir, cnt]) => (
                    <option key={dir} value={dir}>
                      {dir} ({cnt})
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  disabled={!folderPick}
                  onClick={selectAllInFolder}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-45 cursor-pointer"
                >
                  <CheckSquare className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('duplicates.selectFolderBtn')}
                </button>
              </div>
            )}

            {visibleGroups.length === 0 ? (
              <div role="status" className="py-12 text-center space-y-2.5 border-t border-[#E6E4DF]">
                <h2 className="text-sm font-semibold text-slate-900">
                  {ignoredCount > 0 ? t('duplicates.emptyIgnoredTitle') : t('duplicates.emptyCleanTitle')}
                </h2>
                <p className="text-xs text-slate-600 max-w-md mx-auto">
                  {ignoredCount > 0
                    ? t('duplicates.emptyIgnoredDesc', { count: ignoredCount })
                    : t('duplicates.emptyCleanDesc')}
                </p>
                <div className="pt-1 flex flex-wrap justify-center gap-2">
                  {ignoredCount > 0 && (
                    <button
                      type="button"
                      onClick={() => onNavigate('settings')}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-4 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                    >
                      {t('duplicates.manageIgnored')}
                    </button>
                  )}
                  {onTriggerRescan && (
                    <button
                      type="button"
                      onClick={() => onTriggerRescan('storage')}
                      className="inline-flex items-center gap-1.5 rounded-lg bg-[#1D4ED8] px-4 py-2 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
                    >
                      <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                      {t('quickClean.ctaScan')}
                    </button>
                  )}
                </div>
              </div>
            ) : (() => {
              const useWindowing = displayedGroups.length > 80;
              const rowsToRender = useWindowing
                ? groupVirtual.visibleIndices.map((i) => displayedGroups[i]).filter(Boolean)
                : displayedGroups;
              return (
                <div className="grid grid-cols-1 lg:grid-cols-12 gap-5 items-start">
                  {/* Left Master List */}
                  <div className="lg:col-span-6 xl:col-span-5 min-w-0">
                    <div
                      ref={groupVirtual.containerRef}
                      onScroll={groupVirtual.onScroll}
                      className={`divide-y divide-[#E6E4DF] border-t border-b border-[#E6E4DF] ${useWindowing ? 'max-h-[640px] overflow-y-auto' : ''}`}
                    >
                      {useWindowing && groupVirtual.topSpacer > 0 && (
                        <div style={{ height: groupVirtual.topSpacer }} aria-hidden="true" />
                      )}
                      {rowsToRender.map((g: any) => {
                        const isSelected = activeGroup?.hash_sha256 === g.hash_sha256;
                        const saveDisplay = (g.recoverable_mb ?? 0) >= 1024
                          ? fmtGB((g.recoverable_mb ?? 0) / 1024)
                          : `${g.recoverable_mb ?? 0} MB`;
                        const selectedInGroup = (g.files || []).filter((f: any) => selectedCopies[f.path]).length;
                        const rowBtn = (
                          <button
                            key={g.hash_sha256}
                            type="button"
                            aria-pressed={isSelected}
                            onClick={() => setActiveGroupHash(isSelected ? null : g.hash_sha256)}
                            className={`w-full flex items-center justify-between gap-3 px-3 py-3 text-start cursor-pointer transition-colors ${
                              isSelected ? 'bg-blue-50 text-blue-700' : 'hover:bg-slate-50/80 text-slate-900'
                            }`}
                          >
                            <div className="min-w-0 flex-1">
                              <div className="flex items-center gap-2 min-w-0">
                                <span className="text-xs font-medium truncate" dir="ltr">
                                  {g.files?.[0]?.name || g.sample_name || g.file_name || t('duplicates.groupFallback')}
                                </span>
                                {selectedInGroup > 0 && (
                                  <span className="text-[11px] font-medium text-blue-700 shrink-0 tabular-nums">
                                    ({selectedInGroup})
                                  </span>
                                )}
                              </div>
                              <div className="mt-0.5 flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[11px] text-slate-500">
                                <span>{t('duplicates.identicalCopies', { count: g.copies ?? g.file_count ?? g.count ?? (g.files?.length || 0) })}</span>
                                {g.category && <span>{g.category}</span>}
                                {Array.isArray(g.files) && g.files.length > 1 && (() => {
                                  const drives = Array.from(
                                    new Set(
                                      g.files
                                        .map((f: any) => String(f.path || '').match(/^[A-Za-z]:\\/)?.[0]?.slice(0, 2) || '')
                                        .filter(Boolean)
                                    )
                                  );
                                  const labels = drives.length > 1
                                    ? drives.map((d) => ({ id: String(d), label: String(d), tone: 'neutral' as const }))
                                    : Array.from(
                                        new Set(
                                          g.files
                                            .map((f: any) => {
                                              const parts = parentFolderOf(String(f.path || '')).split('\\').filter(Boolean);
                                              return parts[parts.length - 1] || '';
                                            })
                                            .filter(Boolean)
                                        )
                                      ).map((folder) => ({ id: String(folder), label: String(folder), tone: 'neutral' as const }));
                                  return labels.length > 0 ? (
                                    <StackedChips chips={labels} maxVisible={3} interactive={false} />
                                  ) : null;
                                })()}
                              </div>
                            </div>
                            <div className="flex items-center gap-2 shrink-0">
                              <span className="font-mono text-xs font-medium tabular-nums text-slate-800" dir="ltr">
                                {saveDisplay}
                              </span>
                              <ChevronRight
                                className={`h-4 w-4 shrink-0 rtl:rotate-180 ${isSelected ? 'text-blue-700' : 'text-slate-400'}`}
                                aria-hidden="true"
                              />
                            </div>
                          </button>
                        );
                        // #20 Only wrap non-virtualized rows in DeleteCollapse.
                        return useWindowing ? rowBtn : (
                          <DeleteCollapse
                            key={g.hash_sha256}
                            collapsing={ignoringHash === g.hash_sha256}
                            onExited={() => {
                              if (ignoringHash === g.hash_sha256) {
                                setIgnoringHash(null);
                                onIgnoreDuplicate?.(g.hash_sha256);
                                setActiveGroupHash(null);
                              }
                            }}
                          >
                            {rowBtn}
                          </DeleteCollapse>
                        );
                      })}
                      {useWindowing && groupVirtual.bottomSpacer > 0 && (
                        <div style={{ height: groupVirtual.bottomSpacer }} aria-hidden="true" />
                      )}
                    </div>

                    {visibleGroups.length > displayedGroups.length && (
                      <div className="flex flex-wrap items-center justify-between gap-2 pt-3 text-xs text-slate-600">
                        <span>
                          {t('duplicates.showingCount', { shown: displayedGroups.length, total: visibleGroups.length })}
                        </span>
                        <div className="flex items-center gap-3">
                          <button
                            type="button"
                            onClick={() => setVisibleLimit((n) => n + DEFAULT_GROUP_LIMIT)}
                            className="font-medium text-blue-700 hover:underline cursor-pointer"
                          >
                            {t('duplicates.showMore')}
                          </button>
                          <button
                            type="button"
                            onClick={() => setVisibleLimit(visibleGroups.length)}
                            className="font-medium text-slate-600 hover:underline cursor-pointer"
                          >
                            {t('duplicates.showAll', { count: visibleGroups.length })}
                          </button>
                        </div>
                      </div>
                    )}
                  </div>

                  {/* Right Persistent Inspector Pane */}
                  <div className="lg:col-span-6 xl:col-span-7 min-w-0 lg:sticky lg:top-20">
                    {!activeGroup ? (
                      <div className="border-t border-[#E6E4DF] lg:border-t-0 lg:border-s lg:ps-5 py-8 text-xs text-slate-500">
                        {t('duplicates.groupFallback')} — select a row to inspect and choose copies.
                      </div>
                    ) : (() => {
                      const g = activeGroup;
                      const imagePaths = (g.files || [])
                        .map((f: any) => String(f.path || ''))
                        .filter((p: string) => IMAGE_EXT_RE.test(p));
                      const pRes = paranoiaResult[g.hash_sha256];

                      return (
                        <div className="border-t border-[#E6E4DF] lg:border-t-0 lg:border-s lg:ps-5 pt-4 lg:pt-0 space-y-3 min-w-0">
                          <div className="flex flex-wrap items-start justify-between gap-2 pb-3 border-b border-[#E6E4DF]">
                            <div className="min-w-0 space-y-0.5">
                              <h3
                                className="text-sm font-semibold text-slate-900 break-all"
                                dir="ltr"
                                title={g.hash_sha256 ? `BLAKE3: ${g.hash_sha256}` : undefined}
                              >
                                {g.files?.[0]?.name || t('duplicates.groupFallback')}
                              </h3>
                              <div className="text-xs text-slate-600">
                                {t('duplicates.retainReason')} {g.reason}
                              </div>
                            </div>
                            <div className="flex flex-wrap items-center gap-1.5 shrink-0">
                              {paranoiaVerify && (
                                <button
                                  type="button"
                                  onClick={() => void runParanoiaVerify(g)}
                                  title="Compare raw file bytes using BLAKE3 hash"
                                  className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                                >
                                  <span>{pRes ? (pRes.ok ? t('p5.paranoiaOk') : t('p5.paranoiaDiff')) : t('p5.paranoiaBtn')}</span>
                                  {pRes?.digest && <ScrambleHash hash={pRes.digest} length={8} className="text-[10px] text-slate-500" />}
                                </button>
                              )}
                              {imagePaths.length >= 2 && (
                                <button
                                  type="button"
                                  onClick={() => setComparePaths(imagePaths)}
                                  className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                                >
                                  {t('p3.comparePhotosBtn')}
                                </button>
                              )}
                              <button
                                type="button"
                                disabled={ignoringHash !== null}
                                onClick={() => {
                                  const useWindowingNow = displayedGroups.length > 80;
                                  if (useWindowingNow) {
                                    onIgnoreDuplicate?.(g.hash_sha256);
                                    setActiveGroupHash(null);
                                  } else {
                                    setIgnoringHash(g.hash_sha256);
                                  }
                                }}
                                title={t('duplicates.ignoreForever')}
                                aria-label={`${t('duplicates.ignoreForever')}: ${g.files?.[0]?.name || g.hash_sha256}`}
                                className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-600 hover:bg-slate-50 hover:text-slate-900 cursor-pointer"
                              >
                                <EyeOff className="h-3.5 w-3.5" aria-hidden="true" />
                                <span className="hidden sm:inline">{t('duplicates.ignoreForever')}</span>
                              </button>
                            </div>
                          </div>

                          <div className="divide-y divide-[#E6E4DF]">
                            {(g.files || []).map((f: any) => {
                              const gone = liveExists[f.path] === false;
                              const isSelectable = selectable.has(f.path);
                              return (
                                <div
                                  key={f.path}
                                  data-atlas-row=""
                                  tabIndex={0}
                                  className={`flex flex-wrap items-center justify-between gap-2 py-2.5 text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 ${gone ? 'opacity-45 line-through' : ''}`}
                                >
                                  <div className="flex flex-1 basis-56 items-start gap-2.5 min-w-0">
                                    {isSelectable && (
                                      <input
                                        type="checkbox"
                                        checked={!!selectedCopies[f.path]}
                                        onChange={(e) => setSelectedCopies({ ...selectedCopies, [f.path]: e.target.checked })}
                                        aria-label={t('a11y.selectItem', { name: f.path })}
                                        className="mt-0.5 h-4 w-4 rounded accent-blue-700 cursor-pointer shrink-0"
                                      />
                                    )}
                                    <div className="min-w-0 space-y-0.5">
                                      <button
                                        type="button"
                                        onClick={() => onInspectPath(f.path)}
                                        className="font-mono text-[11px] text-slate-800 break-all hover:text-blue-700 cursor-pointer text-start"
                                        dir="ltr"
                                      >
                                        {f.path}
                                      </button>
                                      <div className="flex flex-wrap items-center gap-2 text-[11px] text-slate-500">
                                        {gone ? (
                                          <Badge tone="neutral">{t('duplicates.alreadyDeleted')}</Badge>
                                        ) : !isSelectable ? (
                                          <span className="font-medium text-blue-700">{t('duplicates.recommendedKeep')}</span>
                                        ) : (
                                          <span className="text-amber-800">{t('duplicates.redundantCopy')}</span>
                                        )}
                                        <span dir="ltr">{fmtTime(f.mtime)}</span>
                                      </div>
                                    </div>
                                  </div>
                                  <div className="flex items-center gap-1 shrink-0">
                                    <button
                                      type="button"
                                      onClick={async () => { if (!await openLocalFolder(f.path)) onToast?.(t('app.openFailed'), 'error'); }}
                                      title={t('common.openFolderShort')}
                                      aria-label={`${t('common.openFolderShort')}: ${f.name || f.path}`}
                                      className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-800 cursor-pointer"
                                    >
                                      <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                                    </button>
                                    <button
                                      type="button"
                                      onClick={() => onInspectPath(f.path)}
                                      title={t('common.inspectLive')}
                                      aria-label={`${t('common.inspectLive')}: ${f.name || f.path}`}
                                      className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-800 cursor-pointer"
                                    >
                                      <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                                    </button>
                                    <PathActions path={f.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                                  </div>
                                </div>
                              );
                            })}
                          </div>
                        </div>
                      );
                    })()}
                  </div>
                </div>
              );
            })()}

            {/* Sticky bottom action bar — strictly ONE filled primary CTA */}
            {selectedList.length > 0 && (
              <div
                role="region"
                aria-label={t('duplicates.kpiSelected')}
                className="sticky bottom-4 z-20 rounded-xl border border-[#E6E4DF] bg-white/95 backdrop-blur px-4 py-3 flex flex-wrap items-center justify-between gap-3"
              >
                <span className="text-xs font-medium text-slate-900 tabular-nums">
                  {t('duplicates.stickySelected', { count: selectedList.length })}
                </span>
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    onClick={() => {
                      setSelectedCopies({});
                      setPreferredKeepers({});
                      setActiveSmartRule(null);
                    }}
                    className="inline-flex min-h-[38px] items-center rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {t('duplicates.clearSelection')}
                  </button>
                  <button
                    type="button"
                    disabled={hardlinkBusy}
                    onClick={() => void runHardlinkDedup()}
                    title="Replace duplicate copies with NTFS hardlinks pointing to the kept file (zero extra disk space, reversible)"
                    className="inline-flex min-h-[38px] items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
                  >
                    {hardlinkBusy ? t('p5.loading') : t('p5.hardlinkBtn', { count: selectedList.length })}
                  </button>
                  <button
                    type="button"
                    onClick={() => onRequestRecycle(selectedList, true)}
                    title={t('duplicates.recycleOnlyNotice')}
                    className={`inline-flex min-h-[38px] items-center gap-1.5 rounded-lg bg-[#1D4ED8] px-4 py-1.5 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer ${dupSelPulse}`}
                  >
                    <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                    {t('duplicates.moveSelected', { count: selectedList.length })}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </ViewTabs>

      <PhotoCompareModal
        paths={comparePaths}
        onClose={() => setComparePaths(null)}
        onRequestRecycle={(paths) => { setComparePaths(null); onRequestRecycle(paths, true); }}
      />
    </div>
  );
}

export const DuplicateFinderPage = DuplicatesPage;
