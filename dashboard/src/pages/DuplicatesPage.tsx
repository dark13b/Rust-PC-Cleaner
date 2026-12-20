import React, { useEffect, useMemo, useState } from 'react';
import {
  ChevronRight, ChevronDown, Trash2, RefreshCw, Eye, EyeOff, FolderOpen,
  ArrowUpDown, CheckSquare, Wand2, SlidersHorizontal,
} from 'lucide-react';
import { apiFetch } from '../api';
import { CommonProps, DuplicateFolderGroup, fmtGB, fmtTime, openLocalFolder } from '../types';
import { useI18n } from '../i18n';
import { Badge, BentoCard, FreshnessBar, PathActions } from '../components/UiPrimitives';
import {
  EMPTY_PRECISION_FILTER, PrecisionFilterBar, PrecisionFilterItem, PrecisionFilterState,
} from '../components/PrecisionFilterBar';
import { DuplicateFileEntry, SmartDuplicateRule, applySmartDuplicateRule } from '../utils/duplicateRules';
import { DuplicateFoldersTab } from '../components/DuplicateFoldersTab';
import { NearDuplicatesTab, PhotoCompareModal } from '../components/Phase3ScanPanels';
import { SimilarAudioTab } from '../components/Phase5CorePanels';
import { useVirtualRows } from '../components/VirtualList';

const IMAGE_EXT_RE = /\.(png|jpe?g|webp|gif|bmp)$/i;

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
  settings,
  onIgnoreDuplicate,
  onToast,
}: CommonProps) {
  const { t } = useI18n();
  const isAdvanced = !!settings?.advanced_mode;
  const dups = bundle.duplicates || {};
  const sum = dups.summary || {};
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [requestedCopies, setSelectedCopies] = useState<Record<string, boolean>>({});
  const [preferredKeepers, setPreferredKeepers] = useState<Record<string, string>>({});
  const [liveExists, setLiveExists] = useState<Record<string, boolean>>({});
  const [verifying, setVerifying] = useState(false);
  const [sortBy, setSortBy] = useState<'size' | 'count' | 'path'>('size');
  const [sortDir, setSortDir] = useState<'desc' | 'asc'>('desc');
  const [folderPick, setFolderPick] = useState('');
  const [activeTab, setActiveTab] = useState<'files' | 'folders' | 'near' | 'audio'>('files');
  const [paranoiaVerify, setParanoiaVerify] = useState(false);
  const [hardlinkBusy, setHardlinkBusy] = useState(false);
  const [lastHardlinked, setLastHardlinked] = useState<string[]>([]);
  const [paranoiaResult, setParanoiaResult] = useState<Record<string, { ok: boolean; digest?: string; mismatches?: string[] }>>({});
  const [comparePaths, setComparePaths] = useState<string[] | null>(null);
  const [activeSmartRule, setActiveSmartRule] = useState<SmartDuplicateRule | null>(null);
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);
  const [showAdvancedFilter, setShowAdvancedFilter] = useState(false);
  const [visibleLimit, setVisibleLimit] = useState(80);

  // Clear stale selections whenever duplicate scan data refreshes (UI-06)
  useEffect(() => {
    setSelectedCopies({});
    setPreferredKeepers({});
    setActiveSmartRule(null);
    setLiveExists({});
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
  const groupVirtual = useVirtualRows({ count: displayedGroups.length, rowHeight: 92 });

  // A preset can retain a different copy than the scanner recommended. Every
  // selection path and the final submitted list must use the same live keeper,
  // scoped strictly to displayedGroups so hidden groups beyond pagination are never silently selected (UI-06).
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

  // Unique folders containing at least one selectable copy (within displayed groups)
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
      // Safety invariant: always leave at least one copy unselected per group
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
      onToast?.(e?.message || t('p5.unavailable'), 'error');
    }
  };

  const runHardlinkDedup = async () => {
    if (selectedList.length === 0 || hardlinkBusy) return;
    setHardlinkBusy(true);
    try {
      let linkedTotal = 0;
      let savedTotal = 0;
      const linkedPaths: string[] = [];
      const selSet = new Set(selectedList);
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
        linkedTotal += Number(json.linked_count || 0);
        savedTotal += Number(json.saved_bytes || 0);
        if (Array.isArray(json.items)) {
          for (const it of json.items) {
            if (it?.status === 'linked' && typeof it.path === 'string') {
              linkedPaths.push(it.path);
            }
          }
        }
      }
      if (linkedPaths.length > 0) setLastHardlinked(linkedPaths);
      onToast?.(
        t('p5.hardlinkDoneToast', {
          count: linkedTotal,
          size: fmtGB(savedTotal / 1_073_741_824),
        }),
        'success'
      );
      setSelectedCopies({});
    } catch (e: any) {
      onToast?.(e?.message || t('p5.unavailable'), 'error');
    } finally {
      setHardlinkBusy(false);
    }
  };

  const runHardlinkUndo = async () => {
    if (lastHardlinked.length === 0 || hardlinkBusy) return;
    setHardlinkBusy(true);
    try {
      let undone = 0;
      for (const path of lastHardlinked) {
        const res = await apiFetch('/api/phase5/duplicates/hardlink-undo', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ path, confirmed: true }),
        });
        if (res.ok) {
          const json = await res.json().catch(() => ({}));
          if (json.unlinked) undone += 1;
        }
      }
      setLastHardlinked([]);
      onToast?.(t('p5.hardlinkUndoToast', { count: undone }), 'success');
    } catch (e: any) {
      onToast?.(e?.message || t('p5.unavailable'), 'error');
    } finally {
      setHardlinkBusy(false);
    }
  };

  const verifyAllVisible = async () => {
    setVerifying(true);
    try {
      const paths: string[] = [];
      visibleGroups.slice(0, 40).forEach((g: any) => {
        (g.files || []).forEach((f: any) => paths.push(f.path));
      });
      const r = await apiFetch('/api/verify-paths', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ paths: paths.slice(0, 200) }),
      });
      const d = await r.json();
      setLiveExists(d.exists || {});
    } finally {
      setVerifying(false);
    }
  };

  const ignoredCount = (dups.verified_groups || []).length - visibleGroups.length;

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={dups.generated_at} note={t('duplicates.freshnessNote')} />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-600">{t('duplicates.kpiGroups')}</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{visibleGroups.length}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-600">{t('duplicates.kpiCopies')}</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.verified_redundant_files || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-600">{t('duplicates.kpiRecoverable')}</div>
          <div className="mt-1 text-2xl font-bold text-rose-600" dir="ltr">{fmtGB(sum.total_recoverable_gb)}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-600">{t('duplicates.kpiSelected')}</div>
          <div className="mt-1 text-2xl font-bold text-amber-700">{selectedList.length}</div>
        </BentoCard>
      </div>

      {/* WS12 #5: Recycle Bin Only Notice + Ignored Groups Banner */}
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-blue-200/80 bg-blue-50/50 px-3.5 py-2 text-xs text-blue-900">
        <span>{t('duplicates.recycleOnlyNotice')}</span>
        {ignoredCount > 0 && (
          <div className="flex items-center gap-2">
            <Badge tone="neutral">{t('duplicates.ignoredBanner', { count: ignoredCount })}</Badge>
            <button
              type="button"
              onClick={() => onNavigate('settings')}
              className="font-semibold text-blue-700 hover:underline cursor-pointer"
            >
              {t('duplicates.manageIgnored')}
            </button>
          </div>
        )}
      </div>

      {/* #25 Tabs: Duplicate Files vs Duplicate Folders */}
      <div role="tablist" aria-label={t('duplicates.viewModeAria')} className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'files'}
          onClick={() => setActiveTab('files')}
          className={`min-h-[40px] rounded-xl px-3.5 py-2 text-xs font-semibold cursor-pointer ${
            activeTab === 'files'
              ? 'bg-blue-600 text-white'
              : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
          }`}
        >
          {t('duplicates.tabFiles', { count: visibleGroups.length })}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'folders'}
          onClick={() => setActiveTab('folders')}
          className={`min-h-[40px] rounded-xl px-3.5 py-2 text-xs font-semibold cursor-pointer ${
            activeTab === 'folders'
              ? 'bg-blue-600 text-white'
              : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
          }`}
        >
          {t('duplicates.tabFolders', { count: dupFolderGroups.length })}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'near'}
          onClick={() => setActiveTab('near')}
          className={`min-h-[40px] rounded-xl px-3.5 py-2 text-xs font-semibold cursor-pointer ${
            activeTab === 'near'
              ? 'bg-blue-600 text-white'
              : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
          }`}
        >
          {t('p3.nearDupTab')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'audio'}
          onClick={() => setActiveTab('audio')}
          className={`min-h-[40px] rounded-xl px-3.5 py-2 text-xs font-semibold cursor-pointer ${
            activeTab === 'audio'
              ? 'bg-blue-600 text-white'
              : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
          }`}
        >
          {t('p5.audioTab')}
        </button>
      </div>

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
        <>
          {/* #53 Smart Auto-Select Presets Toolbar */}
          <div className="bento-card p-3.5 space-y-2.5">
            <div className="flex flex-wrap items-center gap-2">
              <span className="inline-flex items-center gap-1 text-xs font-semibold text-slate-700">
                <Wand2 className="h-3.5 w-3.5 text-violet-600" aria-hidden="true" /> {t('duplicates.smartAutoSelect')}
              </span>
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
                  onClick={() => applySmartPreset(preset.id)}
                  className={`rounded-xl px-2.5 py-1.5 text-[11px] font-semibold cursor-pointer disabled:opacity-50 ${
                    activeSmartRule === preset.id
                      ? 'bg-violet-600 text-white'
                      : 'border border-violet-200 bg-violet-50/70 text-violet-800 hover:bg-violet-100'
                  }`}
                >
                  {preset.label}
                </button>
              ))}
              {lastHardlinked.length > 0 && (
                <button
                  type="button"
                  disabled={hardlinkBusy}
                  onClick={() => void runHardlinkUndo()}
                  className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-amber-300 bg-amber-50 px-3 py-1.5 text-xs font-semibold text-amber-900 hover:bg-amber-100 disabled:opacity-50 cursor-pointer"
                >
                  {t('p5.hardlinkUndoBtn', { count: lastHardlinked.length })}
                </button>
              )}

              {selectedList.length > 0 && (
                <button
                  type="button"
                  onClick={() => {
                    setSelectedCopies({});
                    setPreferredKeepers({});
                    setActiveSmartRule(null);
                  }}
                  className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-medium text-slate-600 hover:bg-slate-50 cursor-pointer"
                >
                  {t('duplicates.clearSelection')}
                </button>
              )}
            </div>
          </div>

          {/* #65 Precision Filter for Duplicate Copies */}
          {dupPrecisionItems.length > 0 && (
            <div className="space-y-2">
              {!isAdvanced && (
                <div className="flex justify-end">
                  <button
                    type="button"
                    aria-expanded={showAdvancedFilter}
                    onClick={() => setShowAdvancedFilter((v) => !v)}
                    className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    <SlidersHorizontal className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />
                    {t('mode.advancedFilter')}
                  </button>
                </div>
              )}
              {(isAdvanced || showAdvancedFilter) && (
                <PrecisionFilterBar
                  title={t('duplicates.precisionTitle')}
                  items={dupPrecisionItems}
                  selectedIds={selectedCopiesSet}
                  filter={precisionFilter}
                  onChangeFilter={setPrecisionFilter}
                  onSelectMatching={(ids) => {
                    const next = { ...selectedCopies };
                    ids.forEach((id) => {
                      next[id] = true;
                    });
                    setSelectedCopies(next);
                  }}
                  onDeselectMatching={(ids) => {
                    const next = { ...selectedCopies };
                    ids.forEach((id) => {
                      delete next[id];
                    });
                    setSelectedCopies(next);
                  }}
                />
              )}
            </div>
          )}

          {/* WS12 #5: Sort + Select-by-Folder Toolbar */}
          <div className="bento-card p-3.5 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-xs font-semibold text-slate-600">{t('duplicates.sortBy')}</span>
                {(
                  [
                    { id: 'size', label: t('duplicates.sortSize') },
                    { id: 'count', label: t('duplicates.sortCount') },
                    { id: 'path', label: t('duplicates.sortPath') },
                  ] as const
                ).map((opt) => (
                  <button
                    type="button"
                    key={opt.id}
                    aria-pressed={sortBy === opt.id}
                    onClick={() => setSortBy(opt.id)}
                    className={`rounded-xl px-3 py-1.5 text-xs font-semibold cursor-pointer ${
                      sortBy === opt.id
                        ? 'bg-blue-600 text-white'
                        : 'bg-white border border-slate-200 text-slate-700 hover:bg-slate-50'
                    }`}
                  >
                    {opt.label}
                  </button>
                ))}
                <button
                  type="button"
                  onClick={() => setSortDir((d) => (d === 'desc' ? 'asc' : 'desc'))}
                  aria-label={sortDir === 'desc' ? t('duplicates.sortDesc') : t('duplicates.sortAsc')}
                  className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  <ArrowUpDown className="h-3.5 w-3.5" aria-hidden="true" />
                  {sortDir === 'desc' ? t('duplicates.sortDesc') : t('duplicates.sortAsc')}
                </button>
                <button
                  type="button"
                  onClick={verifyAllVisible}
                  disabled={verifying}
                  className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${verifying ? 'animate-spin' : ''}`} aria-hidden="true" /> {t('common.verifyLiveDisk')}
                </button>
                <button
                  type="button"
                  aria-pressed={paranoiaVerify}
                  onClick={() => setParanoiaVerify((v) => !v)}
                  className={`inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border px-3 py-1.5 text-xs font-medium cursor-pointer ${
                    paranoiaVerify
                      ? 'border-blue-600 bg-blue-50 text-blue-800 font-semibold'
                      : 'border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                  }`}
                >
                  <span>{t('p5.paranoiaToggle')}</span>
                </button>
              </div>

              {lastHardlinked.length > 0 && (
                <button
                  type="button"
                  disabled={hardlinkBusy}
                  onClick={() => void runHardlinkUndo()}
                  className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-amber-300 bg-amber-50 px-3 py-1.5 text-xs font-semibold text-amber-900 hover:bg-amber-100 disabled:opacity-50 cursor-pointer"
                >
                  {t('p5.hardlinkUndoBtn', { count: lastHardlinked.length })}
                </button>
              )}

              {selectedList.length > 0 && (
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    disabled={hardlinkBusy}
                    onClick={() => void runHardlinkDedup()}
                    className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl border border-blue-300 bg-blue-50 px-3.5 py-2 text-xs font-semibold text-blue-800 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
                  >
                    {hardlinkBusy ? t('p5.loading') : t('p5.hardlinkBtn', { count: selectedList.length })}
                  </button>
                  <button
                    type="button"
                    onClick={() => onRequestRecycle(selectedList, true)}
                    className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer"
                  >
                    <Trash2 className="h-3.5 w-3.5" aria-hidden="true" /> {t('duplicates.moveSelected', { count: selectedList.length })}
                  </button>
                </div>
              )}
            </div>

            {/* Select all duplicates inside folder X */}
            {duplicateFolders.length > 0 && (
              <div className="flex flex-wrap items-center gap-2 pt-2 border-t border-slate-100">
                <label htmlFor="dup-folder-select" className="text-xs font-semibold text-slate-600">
                  {t('duplicates.selectFolderLabel')}
                </label>
                <select
                  id="dup-folder-select"
                  value={folderPick}
                  onChange={(e) => setFolderPick(e.target.value)}
                  className="flex-1 min-w-[200px] rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-mono text-slate-800"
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
                  className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
                >
                  <CheckSquare className="h-3.5 w-3.5" aria-hidden="true" /> {t('duplicates.selectFolderBtn')}
                </button>
              </div>
            )}
          </div>

          {(() => {
            const anyExpanded = displayedGroups.some((g: any) => !!expanded[g.hash_sha256]);
            const useWindowing = displayedGroups.length > 80 && !anyExpanded;
            const rowsToRender = useWindowing
              ? groupVirtual.visibleIndices.map((i) => displayedGroups[i]).filter(Boolean)
              : displayedGroups;
            return (
          <div
            ref={groupVirtual.containerRef}
            onScroll={groupVirtual.onScroll}
            className={`space-y-3 ${useWindowing ? 'max-h-[720px] overflow-y-auto pe-1' : ''}`}
          >
            {useWindowing && groupVirtual.topSpacer > 0 && <div style={{ height: groupVirtual.topSpacer }} aria-hidden="true" />}
            {rowsToRender.map((g: any) => {
              const isOpen = !!expanded[g.hash_sha256];
              const saveDisplay = (g.recoverable_mb ?? 0) >= 1024 ? fmtGB((g.recoverable_mb ?? 0) / 1024) : `${g.recoverable_mb ?? 0} MB`;
              const imagePaths = (g.files || []).map((f: any) => String(f.path || '')).filter((p: string) => IMAGE_EXT_RE.test(p));
              return (
                <div key={g.hash_sha256} className="bento-card overflow-hidden">
                  <div className="flex items-center justify-between gap-2 p-4 hover:bg-slate-50/70">
                    <button
                      type="button"
                      aria-expanded={isOpen}
                      onClick={() => setExpanded({ ...expanded, [g.hash_sha256]: !isOpen })}
                      className="flex-1 flex items-center justify-between gap-3 text-start cursor-pointer min-w-0"
                    >
                      <div className="flex items-center gap-3 min-w-0">
                        {isOpen ? (
                          <ChevronDown className="h-4 w-4 text-slate-500 shrink-0" aria-hidden="true" />
                        ) : (
                          <ChevronRight className="h-4 w-4 text-slate-500 shrink-0 rtl:rotate-180" aria-hidden="true" />
                        )}
                        <div className="min-w-0">
                          <div className="text-xs font-semibold text-slate-900 truncate">
                            <span dir="ltr">{g.files?.[0]?.name || t('duplicates.groupFallback')}</span>{' '}
                            <span className="font-normal text-slate-500">{t('duplicates.identicalCopies', { count: g.copies })}</span>
                          </div>
                          <div className="text-[11px] text-slate-600 mt-0.5">
                            <span dir="ltr">BLAKE3: <span className="font-mono">{g.hash_sha256}…</span></span> · {t('duplicates.retainReason')} {g.reason}
                          </div>
                        </div>
                      </div>
                      <div className="flex items-center gap-2 shrink-0">
                        <Badge tone="violet">{g.category}</Badge>
                        <Badge tone="coral">{t('duplicates.saveBadge', { size: saveDisplay })}</Badge>
                      </div>
                    </button>
                    {paranoiaVerify && (
                      <button
                        type="button"
                        onClick={() => void runParanoiaVerify(g)}
                        className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer shrink-0"
                      >
                        {paranoiaResult[g.hash_sha256]
                          ? paranoiaResult[g.hash_sha256].ok
                            ? t('p5.paranoiaOk')
                            : t('p5.paranoiaDiff')
                          : t('p5.paranoiaBtn')}
                      </button>
                    )}
                    {imagePaths.length >= 2 && (
                      <button
                        type="button"
                        onClick={() => setComparePaths(imagePaths)}
                        className="rounded-lg border border-blue-200 bg-blue-50 px-2.5 py-1.5 text-[11px] font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer shrink-0"
                      >
                        {t('p3.comparePhotosBtn')}
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => onIgnoreDuplicate?.(g.hash_sha256)}
                      title={t('duplicates.ignoreForever')}
                      aria-label={`${t('duplicates.ignoreForever')}: ${g.files?.[0]?.name || g.hash_sha256}`}
                      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-medium text-slate-600 hover:bg-slate-100 hover:text-slate-900 cursor-pointer shrink-0"
                    >
                      <EyeOff className="h-3.5 w-3.5" aria-hidden="true" />
                      <span className="hidden sm:inline">{t('duplicates.ignoreForever')}</span>
                    </button>
                  </div>
                  {isOpen && (
                    <div className="border-t border-slate-100 bg-slate-50/40 p-4 space-y-2">
                      {(g.files || []).map((f: any) => {
                        const gone = liveExists[f.path] === false;
                        return (
                          <div
                            key={f.path}
                            data-atlas-row=""
                            tabIndex={0}
                            className={`flex items-center justify-between gap-2 rounded-xl bg-white border border-slate-100 px-3 py-2 text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 ${gone ? 'opacity-45 line-through' : ''}`}
                          >
                            <div className="flex items-center gap-2.5 min-w-0">
                              {selectable.has(f.path) && (
                                <input
                                  type="checkbox"
                                  checked={!!selectedCopies[f.path]}
                                  onChange={(e) => setSelectedCopies({ ...selectedCopies, [f.path]: e.target.checked })}
                                  aria-label={t('a11y.selectItem', { name: f.path })}
                                  className="h-4 w-4 rounded accent-rose-600 cursor-pointer shrink-0"
                                />
                              )}
                              <div className="min-w-0">
                                <div className="flex items-center gap-2">
                                  <Badge tone={gone ? 'neutral' : !selectable.has(f.path) ? 'blue' : 'amber'}>
                                    {gone ? t('duplicates.alreadyDeleted') : !selectable.has(f.path) ? t('duplicates.recommendedKeep') : t('duplicates.redundantCopy')}
                                  </Badge>
                                  <button
                                    type="button"
                                    onClick={() => onInspectPath(f.path)}
                                    className="font-mono text-[11px] text-slate-700 truncate hover:text-blue-600 cursor-pointer text-start"
                                    dir="ltr"
                                  >
                                    {f.path}
                                  </button>
                                </div>
                                <div className="mt-1 text-[10px] text-slate-500">
                                  {t('common.modified')}: <span dir="ltr">{fmtTime(f.mtime)}</span>
                                </div>
                              </div>
                            </div>
                            <div className="flex items-center gap-1 shrink-0">
                              <button
                                type="button"
                                onClick={() => openLocalFolder(f.path)}
                                title={t('common.openFolderShort')}
                                aria-label={`${t('common.openFolderShort')}: ${f.name || f.path}`}
                                className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-700 hover:bg-blue-50 hover:text-blue-700 cursor-pointer"
                              >
                                <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                                <span className="hidden md:inline">{t('common.openFolderShort')}</span>
                              </button>
                              <button
                                type="button"
                                onClick={() => onInspectPath(f.path)}
                                title={t('common.inspectLive')}
                                aria-label={`${t('common.inspectLive')}: ${f.name || f.path}`}
                                className="rounded-lg p-1.5 text-slate-500 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                              >
                                <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                              </button>
                              <PathActions path={f.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            })}
            {useWindowing && groupVirtual.bottomSpacer > 0 && <div style={{ height: groupVirtual.bottomSpacer }} aria-hidden="true" />}
            {visibleGroups.length > displayedGroups.length && (
              <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-slate-200 bg-white px-4 py-3 text-xs text-slate-600">
                <span>
                  {t('duplicates.showingCount', { shown: displayedGroups.length, total: visibleGroups.length })}
                </span>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setVisibleLimit((n) => n + 80)}
                    className="rounded-xl border border-blue-200 bg-blue-50 px-3 py-1.5 font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
                  >
                    {t('duplicates.showMore')}
                  </button>
                  <button
                    type="button"
                    onClick={() => setVisibleLimit(visibleGroups.length)}
                    className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {t('duplicates.showAll', { count: visibleGroups.length })}
                  </button>
                </div>
              </div>
            )}
          </div>
            );
          })()}
        </>
      )}
      <PhotoCompareModal
        paths={comparePaths}
        onClose={() => setComparePaths(null)}
        onRequestRecycle={(paths) => { setComparePaths(null); onRequestRecycle(paths, true); }}
      />
    </div>
  );
}

export const DuplicateFinderPage = DuplicatesPage;
