import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { FlameGraphChart, HorizontalBarChart, IcicleChart, SquarifiedTreemap, SunburstChart } from '../components/Charts';
import {
  FolderTree, ChevronRight, ArrowLeft, Download, Trash2, Eye,
  Radio, FileCode2, SlidersHorizontal, HardDrive, Loader2, X,
} from 'lucide-react';
import { IndexChildEntry, fetchIndexChildren } from '../api';
import { CommonProps, StorageDeltaEvent, fmtGB } from '../types';
import { useI18n } from '../i18n';
import {
  Badge, BentoCard, ChartTableToggle, FreshnessBar, PathActions, getChartPalette,
} from '../components/UiPrimitives';
import {
  EMPTY_PRECISION_FILTER, PrecisionFilterBar, PrecisionFilterItem, PrecisionFilterState,
} from '../components/PrecisionFilterBar';
import { WhatGrewPanel } from '../components/WhatGrewPanel';
import {
  ExternalVolumesCard, ReparseTopologyCard, SpaceOverheadCard, TimeTravelDiffPanel,
} from '../components/Phase3ScanPanels';
import { exportAuditReport } from '../utils/exportReport';
import { StreamConnectionState, subscribeStorageStream } from '../utils/storageStream';

function normalizeWindowsPath(raw: string): string {
  const s = raw.trim().replace(/\//g, '\\').replace(/\\+$/, '');
  if (/^[a-zA-Z]:$/.test(s)) return `${s.toUpperCase()}\\`;
  return s;
}

function findHierarchyTrailForPath(hierarchy: any[], targetPath: string): any[] {
  const normTarget = normalizeWindowsPath(targetPath).toLowerCase();
  if (!normTarget) return [];

  const matchNode = (nodes: any[]): any[] => {
    for (const node of nodes) {
      const nodePath = normalizeWindowsPath(String(node?.path || node?.name || '')).toLowerCase();
      if (!nodePath) continue;
      if (nodePath === normTarget) {
        return [node];
      }
      const prefix = nodePath.endsWith('\\') ? nodePath : `${nodePath}\\`;
      if (normTarget.startsWith(prefix)) {
        const sub = Array.isArray(node.children) && node.children.length > 0 ? matchNode(node.children) : [];
        return [node, ...sub];
      }
    }
    return [];
  };

  return matchNode(hierarchy);
}

export function DiskMapPage({
  bundle,
  favorites,
  onToggleFavorite,
  onInspectPath,
  onRequestRecycle,
  onTriggerRescan,
  scanStatus,
  settings,
  onToast,
  focusPath,
  onClearFocusPath,
  initialView,
}: CommonProps) {
  const { t } = useI18n();
  const palette = getChartPalette(settings?.chart_palette);
  const isAdvanced = !!settings?.advanced_mode;
  const st = bundle.storage || {};
  const hierarchy = st.hierarchy || [];
  const largestDirs = (st.largest_dirs || []).slice(0, 10);
  const whatGrewRef = useRef<HTMLDivElement | null>(null);

  const defaultDriveNode = useMemo(() => {
    const populated = hierarchy.filter((n: any) => Array.isArray(n.children) && n.children.length > 0);
    if (populated.length === 0) return null;
    return [...populated].sort((a: any, b: any) => (Number(b.gb) || 0) - (Number(a.gb) || 0))[0];
  }, [hierarchy]);

  const [trail, setTrail] = useState<any[]>(() => (defaultDriveNode ? [defaultDriveNode] : []));
  const [userNavigatedRoot, setUserNavigatedRoot] = useState(false);
  const [showFilterExport, setShowFilterExport] = useState(false);
  const [treemapView, setTreemapView] = useState<'treemap' | 'sunburst' | 'flame' | 'icicle' | 'table'>('treemap');
  const [treemapDeltaMap, setTreemapDeltaMap] = useState<Record<string, { delta_bytes: number; percent_change?: number | null }>>({});
  const [catChartView, setCatChartView] = useState<'chart' | 'table'>('chart');
  const [streamState, setStreamState] = useState<StreamConnectionState>('connecting');
  const [refreshRevision, setRefreshRevision] = useState(0);
  const [deltaCount, setDeltaCount] = useState(0);
  const [precisionFilter, setPrecisionFilter] = useState<PrecisionFilterState>(EMPTY_PRECISION_FILTER);
  const [selectedStorageFiles, setSelectedStorageFiles] = useState<Set<string>>(new Set());
  const [drillingPath, setDrillingPath] = useState<string | null>(null);
  const deepChildrenCacheRef = useRef<Map<string, IndexChildEntry[]>>(new Map());
  const drillAbortRef = useRef<AbortController | null>(null);

  // Reset cached deep children, stale selections, and reconcile trail when storage snapshot refreshes (UI-06)
  useEffect(() => {
    deepChildrenCacheRef.current.clear();
    setSelectedStorageFiles(new Set());
    if (!userNavigatedRoot) {
      setTrail(defaultDriveNode ? [defaultDriveNode] : []);
    } else {
      setTrail([]);
    }
  }, [st.generated_at]);

  useEffect(() => {
    return () => {
      drillAbortRef.current?.abort();
    };
  }, []);

  // Auto-drill into largest populated drive once hierarchy loads if user has not navigated
  useEffect(() => {
    if (!focusPath && !userNavigatedRoot && trail.length === 0 && defaultDriveNode) {
      setTrail([defaultDriveNode]);
    }
  }, [defaultDriveNode, trail.length, userNavigatedRoot, focusPath]);

  // Deep-link or drive-card focus handling (?focus=<path>#storage or clicking drive card in QuickCleanPage)
  useEffect(() => {
    if (!focusPath) return;
    const normalized = normalizeWindowsPath(focusPath);
    if (!normalized) return;

    const matchedTrail = findHierarchyTrailForPath(hierarchy, normalized);
    if (matchedTrail.length > 0) {
      setUserNavigatedRoot(false);
      setTrail(matchedTrail);
      const deepest = matchedTrail[matchedTrail.length - 1];
      const deepestNorm = normalizeWindowsPath(String(deepest?.path || '')).toLowerCase();
      if (deepestNorm === normalized.toLowerCase()) {
        return;
      }
    }

    // If focusPath is deeper than in-memory hierarchy, try live index drilldown
    const controller = new AbortController();
    void fetchIndexChildren(normalized, 100, controller.signal).then((res) => {
      if (controller.signal.aborted) return;
      if (res && res.children.length > 0) {
        const name = normalized.split('\\').filter(Boolean).pop() || normalized;
        const focusNode = {
          name,
          path: normalized,
          bytes: res.children.reduce((acc, c) => acc + c.bytes, 0),
          gb: res.children.reduce((acc, c) => acc + c.gb, 0),
          files: res.children.reduce((acc, c) => acc + c.files, 0),
          is_dir: true,
          children: res.children,
        };
        setUserNavigatedRoot(false);
        setTrail(matchedTrail.length > 0 ? [...matchedTrail, focusNode] : [focusNode]);
      }
    });
    return () => controller.abort();
  }, [focusPath, hierarchy]);

  // Scroll to What Grew panel when deep-linked via ?view=what-grew#storage
  useEffect(() => {
    if (initialView === 'what-grew') {
      whatGrewRef.current?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
    }
  }, [initialView]);

  useEffect(() => {
    let pending: ReturnType<typeof setTimeout> | undefined;
    const refresh = () => {
      deepChildrenCacheRef.current.clear();
      if (pending === undefined) {
        pending = setTimeout(() => {
          pending = undefined;
          setRefreshRevision((revision) => revision + 1);
        }, 300);
      }
    };
    const unsubscribe = subscribeStorageStream({
      onStateChange: setStreamState,
      onStatus: ({ reset }) => {
        if (reset) {
          setDeltaCount(0);
          refresh();
        }
      },
      onRevision: refresh,
      onDelta: (_event: StorageDeltaEvent) => setDeltaCount((count) => count + 1),
    });
    return () => {
      unsubscribe();
      if (pending !== undefined) clearTimeout(pending);
    };
  }, []);

  /**
   * Deep folder drilldown:
   * 1. Uses in-memory `node.children` immediately when available.
   * 2. Otherwise queries `GET /api/index/children?path=...&limit=100` (VolumeIndex / live fallback).
   * 3. Gracefully falls back to the Live Inspector Drawer (`/api/inspect`) if the node is a file
   *    or has no drillable children.
   */
  const drillIntoNode = useCallback(
    async (node: any) => {
      if (!node) return;
      if (Array.isArray(node.children) && node.children.length > 0) {
        setUserNavigatedRoot(false);
        setTrail((prev) => [...prev, node]);
        return;
      }
      const targetPath = String(node.path || '');
      if (!targetPath) return;

      // Explicit leaf file -> inspect directly
      if (node.is_dir === false) {
        onInspectPath(targetPath);
        return;
      }

      const cacheKey = targetPath.toLowerCase();
      const cached = deepChildrenCacheRef.current.get(cacheKey);
      if (cached && cached.length > 0) {
        setUserNavigatedRoot(false);
        setTrail((prev) => [...prev, { ...node, children: cached }]);
        return;
      }

      drillAbortRef.current?.abort();
      const controller = new AbortController();
      drillAbortRef.current = controller;
      setDrillingPath(targetPath);

      try {
        const res = await fetchIndexChildren(targetPath, 100, controller.signal);
        if (controller.signal.aborted) return;
        if (res && res.children.length > 0) {
          deepChildrenCacheRef.current.set(cacheKey, res.children);
          setUserNavigatedRoot(false);
          setTrail((prev) => [...prev, { ...node, children: res.children }]);
          return;
        }
      } finally {
        if (!controller.signal.aborted) {
          setDrillingPath((cur) => (cur === targetPath ? null : cur));
        }
      }

      // Graceful fallback when /api/index/children is unavailable or folder has no sub-entries
      onInspectPath(targetPath);
    },
    [onInspectPath]
  );

  const activeRoot = trail.length > 0 ? trail[trail.length - 1] : null;
  const activePath = String(activeRoot?.path || '');
  const [liveChildren, setLiveChildren] = useState<{ path: string; children: IndexChildEntry[] } | null>(null);
  useEffect(() => {
    if (!activePath || streamState !== 'live') {
      setLiveChildren(null);
      return;
    }
    const controller = new AbortController();
    void fetchIndexChildren(activePath, 100, controller.signal).then((result) => {
      if (!controller.signal.aborted) {
        setLiveChildren(result ? { path: activePath, children: result.children } : null);
      }
    });
    return () => controller.abort();
  }, [activePath, refreshRevision, streamState]);
  const currentNodes = liveChildren?.path === activePath
    ? liveChildren.children
    : activeRoot ? (activeRoot.children || []) : hierarchy;

  const treemapData = useMemo(() => {
    return currentNodes
      .filter((n: any) => Number(n.bytes || 0) > 0 || Number(n.gb || 0) > 0)
      .slice(0, 20)
      .map((n: any, idx: number) => {
        const baseGb = Number(n.gb || 0) > 0 ? Number(n.gb) : Number(n.bytes || 0) / 1_073_741_824;
        const effectiveGb = Math.max(0.0001, baseGb);
        return {
          name: n.name,
          size: Number(effectiveGb.toFixed(4)),
          path: n.path,
          fill: palette[idx % palette.length],
          node: n,
        };
      });
  }, [currentNodes, palette]);

  const byCat = (st.by_category || []).slice(0, 10);

  const storagePrecisionItems: PrecisionFilterItem[] = useMemo(() => {
    const now = Date.now();
    return (st.largest_files || []).map((f: any) => {
      const mtimeMs = f.mtime ? Date.parse(f.mtime) : NaN;
      const ageDays = Number.isFinite(mtimeMs) ? Math.max(0, Math.floor((now - mtimeMs) / 86_400_000)) : null;
      return {
        id: String(f.path),
        path: String(f.path),
        name: f.name,
        sizeBytes: Number(f.bytes ?? Math.round((f.gb || 0) * 1_073_741_824)),
        ageDays,
      };
    });
  }, [st.largest_files]);

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex-1 min-w-[240px]">
          <FreshnessBar
            timestamp={st.generated_at}
            note={t('storage.freshnessNote', {
              hardlinks: (st.summary?.hardlinks_deduplicated || 0).toLocaleString(),
              cloud: (st.summary?.cloud_only_files_skipped || 0).toLocaleString(),
              reparse: (st.summary?.reparse_points_skipped || 0).toLocaleString(),
            })}
          />
        </div>
        <div className="flex flex-wrap items-center gap-2 mb-4">
          <Badge tone={streamState === 'live' ? 'blue' : streamState === 'reconnecting' ? 'amber' : 'neutral'}>
            <Radio className={`h-3 w-3 ${streamState === 'live' ? 'animate-pulse' : ''}`} aria-hidden="true" />
            {streamState === 'live'
              ? t('storage.streamLive', { count: deltaCount })
              : streamState === 'reconnecting'
              ? t('storage.streamReconnecting')
              : t('storage.streamManual')}
          </Badge>
          {!isAdvanced && (
            <button
              type="button"
              aria-expanded={showFilterExport}
              onClick={() => setShowFilterExport((v) => !v)}
              className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <SlidersHorizontal className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />
              {t('mode.filterAndExport')}
            </button>
          )}
          {(isAdvanced || showFilterExport) && (
            <>
              <button
                type="button"
                onClick={() => {
                  exportAuditReport(bundle, 'csv', settings?.chart_palette);
                  onToast?.(t('storage.exportCsvToast'));
                }}
                className="inline-flex min-h-[40px] items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <Download className="h-3.5 w-3.5" aria-hidden="true" /> CSV
              </button>
              <button
                type="button"
                onClick={() => {
                  exportAuditReport(bundle, 'json', settings?.chart_palette);
                  onToast?.(t('storage.exportJsonToast'));
                }}
                className="inline-flex min-h-[40px] items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <Download className="h-3.5 w-3.5" aria-hidden="true" /> JSON
              </button>
              <button
                type="button"
                onClick={() => {
                  exportAuditReport(bundle, 'html', settings?.chart_palette);
                  onToast?.(t('storage.exportHtmlToast'));
                }}
                className="inline-flex min-h-[40px] items-center gap-1 rounded-xl bg-blue-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
              >
                <FileCode2 className="h-3.5 w-3.5" aria-hidden="true" /> {t('storage.htmlReport')}
              </button>
            </>
          )}
        </div>
      </div>

      {focusPath && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-blue-200 bg-blue-50/70 px-3.5 py-2 text-xs text-blue-900"
        >
          <span className="font-medium break-all">
            {t('storage.focusedBanner', { path: normalizeWindowsPath(focusPath) })}
          </span>
          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={() => onInspectPath(normalizeWindowsPath(focusPath))}
              className="inline-flex items-center gap-1 rounded-lg border border-blue-300 bg-white px-2.5 py-1 text-[11px] font-semibold text-blue-700 hover:bg-blue-50 cursor-pointer"
            >
              <Eye className="h-3 w-3" aria-hidden="true" /> {t('common.liveInspect')}
            </button>
            {onClearFocusPath && (
              <button
                type="button"
                onClick={onClearFocusPath}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <X className="h-3 w-3" aria-hidden="true" /> {t('storage.clearFocus')}
              </button>
            )}
          </div>
        </div>
      )}

      {initialView === 'what-grew' && (
        <div ref={whatGrewRef} id="what-grew-section">
          <WhatGrewPanel
            onInspectPath={onInspectPath}
            onRequestRecycle={onRequestRecycle}
            onTriggerRescan={onTriggerRescan}
            isScanning={!!scanStatus?.running}
            scanTimestamp={st.generated_at}
          />
        </div>
      )}

      {/* #65 Precision Filter & Selection Builder for Storage */}
      {storagePrecisionItems.length > 0 && (isAdvanced || showFilterExport) && (
        <div className="space-y-2">
          <PrecisionFilterBar
            title={t('storage.precisionTitle')}
            items={storagePrecisionItems}
            selectedIds={selectedStorageFiles}
            filter={precisionFilter}
            onChangeFilter={setPrecisionFilter}
            onSelectMatching={(ids) => {
              const next = new Set(selectedStorageFiles);
              ids.forEach((id) => next.add(id));
              setSelectedStorageFiles(next);
            }}
            onDeselectMatching={(ids) => {
              const next = new Set(selectedStorageFiles);
              ids.forEach((id) => next.delete(id));
              setSelectedStorageFiles(next);
            }}
          />
          {selectedStorageFiles.size > 0 && (
            <div className="rounded-2xl border border-rose-200/80 bg-rose-50/40 p-3 space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-xs font-semibold text-rose-900">
                  {t('storage.selectedLargestTitle', { count: selectedStorageFiles.size })}
                </span>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setSelectedStorageFiles(new Set())}
                    className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {t('storage.clearSelection')}
                  </button>
                  <button
                    type="button"
                    onClick={() => onRequestRecycle(Array.from(selectedStorageFiles))}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer"
                  >
                    <Trash2 className="h-3.5 w-3.5" aria-hidden="true" /> {t('storage.moveSelectedBtn', { count: selectedStorageFiles.size })}
                  </button>
                </div>
              </div>
              <ul className="max-h-32 overflow-y-auto space-y-1 font-mono text-[11px] text-slate-700">
                {Array.from(selectedStorageFiles).map((p) => (
                  <li key={p} className="flex items-center justify-between gap-2 rounded-lg bg-white/80 px-2.5 py-1 border border-slate-100">
                    <span className="truncate" dir="ltr">{p}</span>
                    <button
                      type="button"
                      onClick={() => {
                        const next = new Set(selectedStorageFiles);
                        next.delete(p);
                        setSelectedStorageFiles(next);
                      }}
                      className="text-[10px] font-sans font-semibold text-rose-700 hover:underline shrink-0 cursor-pointer"
                    >
                      {t('storage.removeItem')}
                    </button>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      )}

      {/* Interactive Treemap + Drill-down */}
      <BentoCard
        title={t('storage.treemapTitle')}
        subtitle={t('storage.treemapSub')}
        action={
          <div className="flex flex-wrap items-center gap-2">
            {drillingPath && (
              <span className="inline-flex items-center gap-1 text-[11px] font-medium text-blue-600">
                <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
              </span>
            )}
            <div role="group" aria-label={t('p3.vizModeAria')} className="inline-flex flex-wrap items-center rounded-xl border border-slate-200 bg-white p-0.5 text-[11px] max-w-full min-w-0">
              {([
                { id: 'treemap', label: t('p3.vizTreemap') },
                { id: 'sunburst', label: t('p3.vizSunburst') },
                { id: 'flame', label: t('p5.vizFlame') },
                { id: 'icicle', label: t('p3.vizIcicle') },
                { id: 'table', label: t('a11y.viewTable') },
              ] as const).map((m) => (
                <button
                  key={m.id}
                  type="button"
                  aria-pressed={treemapView === m.id}
                  onClick={() => setTreemapView(m.id)}
                  className={`rounded-lg px-2 py-1 font-medium cursor-pointer ${treemapView === m.id ? 'bg-blue-600 text-white' : 'text-slate-600 hover:text-slate-900'}`}
                >
                  {m.label}
                </button>
              ))}
            </div>
            {trail.length > 0 ? (
              <button
                type="button"
                onClick={() => setTrail(trail.slice(0, -1))}
                className="inline-flex min-h-[40px] items-center gap-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <ArrowLeft className="h-3.5 w-3.5 rtl:rotate-180" aria-hidden="true" /> {t('storage.upOneLevel')}
              </button>
            ) : (
              <Badge tone="blue">{t('storage.allLocalDrives')}</Badge>
            )}
          </div>
        }
      >
        {/* Drive Selector Pill Bar */}
        {hierarchy.length > 0 && (
          <div className="mb-3 flex flex-wrap items-center gap-1.5" role="group" aria-label={t('storage.allLocalDrives')}>
            {hierarchy.map((drv: any) => {
              const isSelected = trail.length > 0 && trail[0]?.path === drv.path;
              return (
                <button
                  key={drv.path || drv.name}
                  type="button"
                  aria-pressed={isSelected}
                  onClick={() => {
                    setUserNavigatedRoot(false);
                    setTrail(drv.children?.length ? [drv] : []);
                  }}
                  className={`inline-flex min-h-[40px] items-center gap-1.5 rounded-xl px-3 py-1.5 text-xs font-semibold transition cursor-pointer ${
                    isSelected
                      ? 'bg-blue-600 text-white shadow-2xs'
                      : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
                  }`}
                >
                  <HardDrive className="h-3.5 w-3.5" aria-hidden="true" />
                  <span dir="ltr">{drv.name}</span>
                  <span className={`font-mono text-[11px] ${isSelected ? 'text-blue-100' : 'text-slate-500'}`} dir="ltr">
                    {fmtGB(drv.gb)}
                  </span>
                </button>
              );
            })}
            <button
              type="button"
              aria-pressed={trail.length === 0}
              onClick={() => {
                setUserNavigatedRoot(true);
                setTrail([]);
              }}
              className={`min-h-[40px] rounded-xl px-3 py-1.5 text-xs font-semibold transition cursor-pointer ${
                trail.length === 0
                  ? 'bg-blue-600 text-white shadow-2xs'
                  : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
              }`}
            >
              {t('storage.allLocalDrives')}
            </button>
          </div>
        )}

        <nav aria-label={t('storage.treemapTitle')} className="mb-3 flex flex-wrap items-center gap-1 text-xs text-slate-600">
          <button
            type="button"
            onClick={() => {
              setUserNavigatedRoot(true);
              setTrail([]);
            }}
            className="font-medium text-blue-600 hover:underline cursor-pointer"
          >
            {t('storage.computer')}
          </button>
          {trail.map((trItem, i) => (
            <React.Fragment key={trItem.path}>
              <ChevronRight className="h-3.5 w-3.5 text-slate-600 rtl:rotate-180" aria-hidden="true" />
              <button
                type="button"
                onClick={() => setTrail(trail.slice(0, i + 1))}
                className="font-medium text-slate-700 hover:text-blue-600 cursor-pointer"
                dir="ltr"
              >
                {trItem.name}
              </button>
            </React.Fragment>
          ))}
        </nav>

        {treemapView === 'treemap' ? (
          <div className="h-72 w-full" dir="ltr" role="img" aria-label={t('storage.treemapTitle')}>
            <SquarifiedTreemap
              data={treemapData}
              colors={palette}
              otherLabel={t('storage.otherTail')}
              deltaMap={treemapDeltaMap}
              onTileClick={(node: any) => {
                void drillIntoNode(node);
              }}
            />
          </div>
        ) : treemapView === 'sunburst' ? (
          <div className="h-72 w-full" dir="ltr" role="img" aria-label={t('p3.vizSunburst')}>
            <SunburstChart data={treemapData} colors={palette} onTileClick={(node: any) => { void drillIntoNode(node); }} />
          </div>
        ) : treemapView === 'flame' ? (
          <div className="h-72 w-full" dir="ltr" role="img" aria-label={t('p5.vizFlame')}>
            <FlameGraphChart
              data={treemapData}
              colors={palette}
              rootLabel={activeRoot?.name || t('storage.computer')}
              onTileClick={(node: any) => { void drillIntoNode(node); }}
            />
          </div>
        ) : treemapView === 'icicle' ? (
          <div className="h-72 w-full" dir="ltr" role="img" aria-label={t('p3.vizIcicle')}>
            <IcicleChart data={treemapData} colors={palette} onTileClick={(node: any) => { void drillIntoNode(node); }} />
          </div>
        ) : (
          <div className="overflow-x-auto max-h-72 overflow-y-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-600">
                  <th className="py-2 pe-3">{t('common.folder')}</th>
                  <th className="py-2 pe-3">{t('common.size')}</th>
                  <th className="py-2 pe-3">{t('common.files', { count: '' }).trim()}</th>
                  <th className="py-2 text-end">{t('common.actions')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {currentNodes.map((n: any) => (
                  <tr key={n.path} className="hover:bg-slate-50/70">
                    <td className="py-2 pe-3">
                      {n.is_dir !== false ? (
                        <button
                          type="button"
                          onClick={() => {
                            void drillIntoNode(n);
                          }}
                          className="font-semibold text-blue-700 hover:underline cursor-pointer text-start"
                          dir="ltr"
                        >
                          {n.name}
                        </button>
                      ) : (
                        <span className="font-semibold text-slate-800" dir="ltr">{n.name}</span>
                      )}
                      <div className="font-mono text-[10px] text-slate-500 truncate max-w-md" dir="ltr">{n.path}</div>
                    </td>
                    <td className="py-2 pe-3 font-mono font-semibold text-slate-900" dir="ltr">{fmtGB(n.gb)}</td>
                    <td className="py-2 pe-3 font-mono text-slate-600">{(n.files || 0).toLocaleString()}</td>
                    <td className="py-2 text-end">
                      <button
                        type="button"
                        onClick={() => onInspectPath(n.path)}
                        aria-label={`${t('common.liveInspect')}: ${n.name}`}
                        className="rounded-lg p-1.5 text-slate-500 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                      >
                        <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {/* Drill-down Folder List */}
        <div className="mt-4 grid grid-cols-1 md:grid-cols-2 gap-2.5">
          {currentNodes.map((n: any) => {
            const canDrill = n.is_dir !== false;
            return (
              <div
                key={n.path}
                tabIndex={canDrill ? 0 : undefined}
                aria-label={canDrill ? t('storage.drillFolderAria', { name: n.name }) : undefined}
                onClick={() => {
                  if (canDrill) void drillIntoNode(n);
                }}
                onKeyDown={(e) => {
                  if (!canDrill || e.target !== e.currentTarget) return;
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault();
                    void drillIntoNode(n);
                  }
                }}
                className={`flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/60 px-3.5 py-2.5 ${
                  canDrill ? 'cursor-pointer hover:border-blue-200 hover:bg-blue-50/30 focus-visible:border-blue-400' : ''
                }`}
              >
                <div className="min-w-0 pe-2">
                  <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-800 truncate">
                    <FolderTree className="h-3.5 w-3.5 text-blue-500 shrink-0" aria-hidden="true" />
                    <span className="truncate" dir="ltr">{n.name}</span>
                    {canDrill && <ChevronRight className="h-3.5 w-3.5 text-slate-600 shrink-0 rtl:rotate-180" aria-hidden="true" />}
                  </div>
                  <div className="text-[11px] text-slate-600 truncate font-mono" dir="ltr">{n.path}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <div className="text-end">
                    <div className="text-xs font-bold text-slate-900" dir="ltr">{fmtGB(n.gb)}</div>
                    <div className="text-[10px] text-slate-600">{t('common.files', { count: (n.files || 0).toLocaleString() })}</div>
                  </div>
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      onInspectPath(n.path);
                    }}
                    title={t('common.liveInspect')}
                    aria-label={`${t('common.liveInspect')}: ${n.name}`}
                    className="rounded-lg p-1.5 text-slate-600 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                  >
                    <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                  <PathActions path={n.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            );
          })}
        </div>
      </BentoCard>

      {/* Top 10 Space Hogs across all drives */}
      {largestDirs.length > 0 && (
        <BentoCard title={t('storage.topHogsTitle')} subtitle={t('storage.topHogsSub')}>
          <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
            {largestDirs.map((dir: any, idx: number) => (
              <div
                key={dir.path || `${dir.name}-${idx}`}
                className="flex items-center justify-between gap-2 rounded-xl border border-slate-100 bg-slate-50/60 px-3.5 py-2.5 hover:border-blue-200 transition"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-1.5 text-xs font-semibold text-slate-800 truncate">
                    <span className="font-mono text-[10px] text-slate-600" dir="ltr">#{idx + 1}</span>
                    <span className="truncate" dir="ltr">{dir.name}</span>
                  </div>
                  <div className="text-[11px] font-mono text-slate-600 truncate" dir="ltr">{dir.path}</div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <span className="text-xs font-bold text-slate-900 font-mono" dir="ltr">{fmtGB(dir.gb)}</span>
                  <button
                    type="button"
                    onClick={() => onInspectPath(dir.path)}
                    title={t('common.liveInspect')}
                    aria-label={`${t('common.liveInspect')}: ${dir.name}`}
                    className="rounded-lg p-1.5 text-slate-500 hover:bg-violet-50 hover:text-violet-600 cursor-pointer"
                  >
                    <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                  <PathActions path={dir.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      {/* Distribution by File Type + Special Buckets */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard
          title={t('storage.byCategoryTitle')}
          subtitle={t('storage.byCategorySub')}
          action={<ChartTableToggle mode={catChartView} onChange={setCatChartView} />}
        >
          {catChartView === 'chart' ? (
            <div className="h-72" dir="ltr" role="img" aria-label={t('storage.byCategoryTitle')}>
              <HorizontalBarChart
                data={byCat}
                labelKey="category"
                valueKey="gb"
                colors={palette}
                labelWidth={145}
                unit="GB"
                tooltipLabel={t('common.size')}
              />
            </div>
          ) : (
            <div className="overflow-x-auto max-h-72 overflow-y-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-slate-200 text-slate-600">
                    <th className="py-2 pe-3">{t('common.category')}</th>
                    <th className="py-2 text-end">{t('common.size')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-100">
                  {byCat.map((c: any) => (
                    <tr key={c.category}>
                      <td className="py-2 pe-3 font-medium text-slate-800">{c.category}</td>
                      <td className="py-2 text-end font-mono font-semibold text-slate-900" dir="ltr">{fmtGB(c.gb)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </BentoCard>

        <BentoCard title={t('storage.specialBucketsTitle')} subtitle={t('storage.specialBucketsSub')}>
          <div className="space-y-2 max-h-72 overflow-y-auto pe-1">
            {(st.special_buckets || []).map((b: any) => (
              <div key={b.bucket} className="flex items-center justify-between rounded-xl border border-slate-100 bg-slate-50/50 px-3 py-2 text-xs">
                <div>
                  <div className="font-semibold text-slate-800">{b.bucket}</div>
                  <div className="text-[11px] text-slate-600">{t('common.files', { count: (b.count || 0).toLocaleString() })}</div>
                </div>
                <Badge tone={b.gb >= 20 ? 'coral' : b.gb >= 5 ? 'amber' : 'blue'}><span dir="ltr">{fmtGB(b.gb)}</span></Badge>
              </div>
            ))}
          </div>
        </BentoCard>
      </div>

      {/* Phase 3 Storage Diagnostics (#103, #106, #109, #110) */}
      <TimeTravelDiffPanel
        onInspectPath={onInspectPath}
        onDiffChange={(diff) => {
          const map: Record<string, { delta_bytes: number; percent_change?: number | null }> = {};
          for (const e of diff?.entries || []) {
            if (e.path) {
              const prev = (e as any).previous_bytes ?? (e as any).base_bytes ?? 0;
              const pct = prev > 0 ? (e.delta_bytes / prev) * 100 : undefined;
              map[String(e.path).toLowerCase()] = { delta_bytes: e.delta_bytes, percent_change: pct };
            }
          }
          setTreemapDeltaMap(map);
        }}
      />
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <SpaceOverheadCard drive={activeRoot?.name?.endsWith(':') ? activeRoot.name : 'C:'} />
        <ReparseTopologyCard drive={activeRoot?.name?.endsWith(':') ? activeRoot.name : 'C:'} />
      </div>
      <ExternalVolumesCard />
    </div>
  );
}

export const StorageExplorerPage = DiskMapPage;
