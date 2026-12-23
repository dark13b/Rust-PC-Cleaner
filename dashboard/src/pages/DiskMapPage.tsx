import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  FlameGraphChart, HorizontalBarChart, IcicleChart, SquarifiedTreemap, SunburstChart,
} from '../components/Charts';
import {
  ArrowLeft, ChevronRight, Download, Eye, FileCode2, FolderTree,
  HardDrive, Loader2, SlidersHorizontal, Trash2, X,
} from 'lucide-react';
import { IndexChildEntry, fetchIndexChildren } from '../api';
import { CommonProps, StorageDeltaEvent, fmtGB } from '../types';
import { useI18n } from '../i18n';
import {
  Badge, BentoCard, ChartTableToggle, PathActions, getChartPalette,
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

type DiskSubTab = 'map' | 'largest' | 'forgotten' | 'grew';

const VALID_SUB_TABS: DiskSubTab[] = ['map', 'largest', 'forgotten', 'grew'];
const DEFAULT_FOLDER_CAP = 10;

function normalizeWindowsPath(raw: string): string {
  const s = raw.trim().replace(/\//g, '\\').replace(/\\+$/, '');
  if (/^[a-zA-Z]:$/.test(s)) return `${s.toUpperCase()}\\`;
  return s;
}

function readUrlParam(key: string): string | null {
  try {
    return new URLSearchParams(window.location.search).get(key);
  } catch {
    return null;
  }
}

function writeUrlParams(updates: Record<string, string | null>) {
  try {
    const url = new URL(window.location.href);
    for (const [k, v] of Object.entries(updates)) {
      if (v === null || v === '') url.searchParams.delete(k);
      else url.searchParams.set(k, v);
    }
    window.history.replaceState(window.history.state, '', `${url.pathname}${url.search}${url.hash}`);
  } catch {
    // Ignore history errors in restricted environments
  }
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
  initialDrive,
}: CommonProps & { initialDrive?: string }) {
  const { t } = useI18n();
  const palette = settings?.chart_palette && settings.chart_palette !== 'default'
    ? getChartPalette(settings.chart_palette)
    : ['#1E3A8A', '#1D4ED8', '#64748B', '#94A3B8', '#CBD5E1', '#E2E8F0', '#475569', '#334155'];
  const isAdvanced = !!settings?.advanced_mode;
  const st = bundle.storage || {};
  const hierarchy = st.hierarchy || [];
  const largestDirs = (st.largest_dirs || []).slice(0, 10);
  const forgottenFiles = bundle.forgotten_files?.large_forgotten_files || [];
  const whatGrewRef = useRef<HTMLDivElement | null>(null);

  const [subTab, setSubTab] = useState<DiskSubTab>(() => {
    if (initialView === 'what-grew') return 'grew';
    const fromUrl = readUrlParam('sub') as DiskSubTab | null;
    return fromUrl && VALID_SUB_TABS.includes(fromUrl) ? fromUrl : 'map';
  });

  const urlDrive = readUrlParam('drive');
  const preferredDrive = initialDrive || urlDrive || undefined;

  const defaultDriveNode = useMemo(() => {
    if (preferredDrive) {
      const root = (value: string) => value.replace(/[\\/]+$/, '').toUpperCase();
      const matched = hierarchy.find((node: any) => root(node.path || node.name || '') === root(preferredDrive));
      if (matched) return matched;
    }
    const populated = hierarchy.filter((n: any) => Array.isArray(n.children) && n.children.length > 0);
    if (populated.length === 0) return null;
    return [...populated].sort((a: any, b: any) => (Number(b.gb) || 0) - (Number(a.gb) || 0))[0];
  }, [hierarchy, preferredDrive]);

  const [trail, setTrail] = useState<any[]>(() => (defaultDriveNode ? [defaultDriveNode] : []));
  const [userNavigatedRoot, setUserNavigatedRoot] = useState(false);
  const [showFilterExport, setShowFilterExport] = useState(false);
  const [showAllFolders, setShowAllFolders] = useState(false);
  const [showAllForgotten, setShowAllForgotten] = useState(false);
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

  const changeSubTab = useCallback((next: DiskSubTab) => {
    setSubTab(next);
    writeUrlParams({ sub: next === 'map' ? null : next });
  }, []);

  // Reset cached deep children, stale selections, and reconcile trail when storage snapshot refreshes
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

  // Honor a drive click even when the hierarchy arrives after the overview.
  useEffect(() => {
    if (!focusPath && !userNavigatedRoot && trail.length === 0 && defaultDriveNode) {
      setTrail([defaultDriveNode]);
    }
  }, [defaultDriveNode, trail.length, userNavigatedRoot, focusPath]);

  // Deep-link or drive-card focus handling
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

  useEffect(() => {
    if (initialView === 'what-grew') {
      setSubTab('grew');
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

  const visibleFolders = showAllFolders ? currentNodes : currentNodes.slice(0, DEFAULT_FOLDER_CAP);
  const visibleForgotten = showAllForgotten ? forgottenFiles : forgottenFiles.slice(0, 10);

  const selectDrive = (drv: any | null) => {
    if (!drv) {
      setUserNavigatedRoot(true);
      setTrail([]);
      writeUrlParams({ drive: null });
      return;
    }
    setUserNavigatedRoot(false);
    setTrail(drv.children?.length ? [drv] : []);
    writeUrlParams({ drive: String(drv.name || drv.path || '').replace(/\\+$/, '') });
  };

  return (
    <div className="space-y-5">
      {/* URL-Synced Sub-Tabs + Export Actions */}
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-[#E6E4DF]">
        <div role="tablist" aria-label="Storage views" className="flex items-center gap-5 -mb-px">
          {([
            { id: 'map', label: 'Map' },
            { id: 'largest', label: 'Largest' },
            { id: 'forgotten', label: 'Forgotten' },
            { id: 'grew', label: 'What grew' },
          ] as const).map((tab) => {
            const active = subTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => changeSubTab(tab.id)}
                className={`py-2.5 text-sm font-medium border-b-2 transition cursor-pointer whitespace-nowrap ${
                  active
                    ? 'border-blue-700 text-slate-900'
                    : 'border-transparent text-slate-600 hover:text-slate-900'
                }`}
              >
                {tab.label}
              </button>
            );
          })}
        </div>

        <div className="flex flex-wrap items-center gap-2 pb-2">
          {streamState === 'live' && deltaCount > 0 && (
            <span className="font-mono text-xs text-slate-500" dir="ltr">
              {t('storage.streamLive', { count: deltaCount })}
            </span>
          )}
          <button
            type="button"
            onClick={() => {
              exportAuditReport(bundle, 'html', settings?.chart_palette);
              onToast?.(t('storage.exportHtmlToast'));
            }}
            className="inline-flex min-h-[34px] items-center gap-1.5 rounded-lg border border-[#E6E4DF] bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            <Download className="h-3.5 w-3.5" aria-hidden="true" /> {t('storage.htmlReport')}
          </button>
        </div>
      </div>

      {focusPath && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-blue-200 bg-blue-50/70 px-3.5 py-2 text-xs text-blue-900"
        >
          <span className="font-medium break-all">
            {t('storage.focusedBanner', { path: normalizeWindowsPath(focusPath) })}
          </span>
          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={() => onInspectPath(normalizeWindowsPath(focusPath))}
              className="inline-flex items-center gap-1 rounded-lg border border-blue-300 bg-white px-2.5 py-1 text-[11px] font-medium text-blue-700 hover:bg-blue-50 cursor-pointer"
            >
              <Eye className="h-3 w-3" aria-hidden="true" /> {t('common.liveInspect')}
            </button>
            {onClearFocusPath && (
              <button
                type="button"
                onClick={onClearFocusPath}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                <X className="h-3 w-3" aria-hidden="true" /> {t('storage.clearFocus')}
              </button>
            )}
          </div>
        </div>
      )}

      {/* MAP TAB: Dominant Full-Width Flat Treemap + Flat Folder Table */}
      {subTab === 'map' && (
        <>
          <section className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
            {/* Drive switcher + visualization toggle right next to the map */}
            <div className="flex flex-wrap items-center justify-between gap-3 px-5 py-3 border-b border-[#E6E4DF]">
              <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label={t('storage.allLocalDrives')}>
                {hierarchy.map((drv: any) => {
                  const isSelected = trail.length > 0 && trail[0]?.path === drv.path;
                  return (
                    <button
                      key={drv.path || drv.name}
                      type="button"
                      aria-pressed={isSelected}
                      onClick={() => selectDrive(drv)}
                      className={`inline-flex min-h-[34px] items-center gap-1.5 rounded-lg px-2.5 py-1 text-xs font-medium transition cursor-pointer ${
                        isSelected
                          ? 'bg-slate-900 text-white'
                          : 'bg-slate-100 text-slate-700 hover:bg-slate-200/80'
                      }`}
                    >
                      <HardDrive className="h-3.5 w-3.5" aria-hidden="true" />
                      <span dir="ltr">{drv.name}</span>
                      <span className={`font-mono text-[11px] ${isSelected ? 'text-slate-300' : 'text-slate-500'}`} dir="ltr">
                        {fmtGB(drv.gb)}
                      </span>
                    </button>
                  );
                })}
                <button
                  type="button"
                  aria-pressed={trail.length === 0}
                  onClick={() => selectDrive(null)}
                  className={`min-h-[34px] rounded-lg px-2.5 py-1 text-xs font-medium transition cursor-pointer ${
                    trail.length === 0
                      ? 'bg-slate-900 text-white'
                      : 'bg-slate-100 text-slate-700 hover:bg-slate-200/80'
                  }`}
                >
                  {t('storage.allLocalDrives')}
                </button>
              </div>

              <div className="flex flex-wrap items-center gap-2">
                {drillingPath && <Loader2 className="h-3.5 w-3.5 animate-spin text-slate-500" aria-hidden="true" />}
                <div role="group" aria-label={t('p3.vizModeAria')} className="inline-flex flex-wrap items-center rounded-lg bg-slate-100 p-0.5 text-xs">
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
                      className={`rounded-md px-2 py-1 font-medium cursor-pointer transition ${
                        treemapView === m.id ? 'bg-white text-slate-900 shadow-xs' : 'text-slate-600 hover:text-slate-900'
                      }`}
                    >
                      {m.label}
                    </button>
                  ))}
                </div>
                {trail.length > 0 && (
                  <button
                    type="button"
                    onClick={() => setTrail(trail.slice(0, -1))}
                    className="inline-flex min-h-[34px] items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    <ArrowLeft className="h-3.5 w-3.5 rtl:rotate-180" aria-hidden="true" /> {t('storage.upOneLevel')}
                  </button>
                )}
              </div>
            </div>

            {/* Breadcrumb */}
            <nav aria-label={t('storage.treemapTitle')} className="px-5 py-2.5 flex flex-wrap items-center gap-1 text-xs text-slate-600 border-b border-[#E6E4DF]">
              <button
                type="button"
                onClick={() => selectDrive(null)}
                className="font-medium text-slate-700 hover:text-slate-900 hover:underline cursor-pointer"
              >
                {t('storage.computer')}
              </button>
              {trail.map((trItem, i) => (
                <React.Fragment key={trItem.path}>
                  <ChevronRight className="h-3.5 w-3.5 text-slate-400 rtl:rotate-180" aria-hidden="true" />
                  <button
                    type="button"
                    onClick={() => setTrail(trail.slice(0, i + 1))}
                    className="font-medium text-slate-800 hover:underline cursor-pointer"
                    dir="ltr"
                  >
                    {trItem.name}
                  </button>
                </React.Fragment>
              ))}
            </nav>

            {/* Full-Width Treemap / Visualization */}
            <div className="p-4">
              {treemapView === 'treemap' ? (
                <div className="h-80 w-full" dir="ltr" role="img" aria-label={`${t('storage.treemapTitle')} ${t('p3.vizTreemap')}`}>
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
                <div className="h-80 w-full" dir="ltr" role="img" aria-label={t('p3.vizSunburst')}>
                  <SunburstChart data={treemapData} colors={palette} onTileClick={(node: any) => { void drillIntoNode(node); }} />
                </div>
              ) : treemapView === 'flame' ? (
                <div className="h-80 w-full" dir="ltr" role="img" aria-label={t('p5.vizFlame')}>
                  <FlameGraphChart
                    data={treemapData}
                    colors={palette}
                    rootLabel={activeRoot?.name || t('storage.computer')}
                    onTileClick={(node: any) => { void drillIntoNode(node); }}
                  />
                </div>
              ) : treemapView === 'icicle' ? (
                <div className="h-80 w-full" dir="ltr" role="img" aria-label={t('p3.vizIcicle')}>
                  <IcicleChart data={treemapData} colors={palette} onTileClick={(node: any) => { void drillIntoNode(node); }} />
                </div>
              ) : null}
            </div>

            {/* Flat Clickable Folder Table directly below the map (visible › cue, no duplicate path strings) */}
            <div className="border-t border-[#E6E4DF]">
              <table className="w-full text-start text-sm">
                <thead>
                  <tr className="border-b border-[#E6E4DF] text-xs text-slate-600">
                    <th className="py-2.5 ps-5 pe-3 font-medium">{t('common.folder')}</th>
                    <th className="py-2.5 pe-3 font-medium text-end">{t('common.size')}</th>
                    <th className="py-2.5 pe-3 font-medium text-end hidden sm:table-cell">{t('common.files', { count: '' }).trim()}</th>
                    <th className="py-2.5 pe-5 font-medium text-end">{t('common.actions')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[#E6E4DF]">
                  {visibleFolders.map((n: any) => {
                    const canDrill = n.is_dir !== false;
                    return (
                      <tr key={n.path} className="group hover:bg-slate-50/70 transition-colors">
                        <td className="py-2.5 ps-5 pe-3">
                          <button
                            type="button"
                            className="inline-flex items-center gap-2 text-start font-medium text-slate-900 hover:text-blue-700 cursor-pointer max-w-full"
                            title={n.path}
                            aria-label={canDrill ? t('storage.drillFolderAria', { name: n.name }) : undefined}
                            onClick={() => (canDrill ? void drillIntoNode(n) : onInspectPath(n.path))}
                          >
                            <FolderTree className="h-4 w-4 text-slate-500 shrink-0" aria-hidden="true" />
                            <span className="truncate" dir="ltr">{n.name}</span>
                            <ChevronRight
                              className="h-4 w-4 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                              aria-hidden="true"
                            />
                          </button>
                        </td>
                        <td className="py-2.5 pe-3 text-end font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                          {fmtGB(n.gb)}
                        </td>
                        <td className="py-2.5 pe-3 text-end font-mono text-xs text-slate-600 tabular-nums hidden sm:table-cell">
                          {(n.files || 0).toLocaleString()}
                        </td>
                        <td className="py-2.5 pe-5 text-end">
                          <div className="inline-flex items-center gap-1">
                            <button
                              type="button"
                              onClick={() => onInspectPath(n.path)}
                              title={t('common.liveInspect')}
                              aria-label={`${t('common.liveInspect')}: ${n.name}`}
                              className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-800 cursor-pointer"
                            >
                              <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                            </button>
                            <PathActions path={n.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
              {currentNodes.length > DEFAULT_FOLDER_CAP && (
                <div className="border-t border-[#E6E4DF] px-5 py-2.5">
                  <button
                    type="button"
                    onClick={() => setShowAllFolders((v) => !v)}
                    className="text-xs font-medium text-slate-700 hover:text-slate-900 cursor-pointer"
                  >
                    {showAllFolders ? 'Show less' : `Show more (${currentNodes.length - DEFAULT_FOLDER_CAP})`}
                  </button>
                </div>
              )}
            </div>
          </section>

          {/* Top 10 Space Hogs (flat hairline list) */}
          {largestDirs.length > 0 && (
            <section className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
              <div className="px-5 py-3.5 border-b border-[#E6E4DF]">
                <h2 className="text-sm font-semibold text-slate-900">{t('storage.topHogsTitle')}</h2>
              </div>
              <div className="divide-y divide-[#E6E4DF]">
                {largestDirs.map((dir: any, idx: number) => (
                  <div
                    key={dir.path || `${dir.name}-${idx}`}
                    className="group flex items-center justify-between gap-3 px-5 py-2.5 hover:bg-slate-50/70 transition"
                  >
                    <button
                      type="button"
                      onClick={() => onInspectPath(dir.path)}
                      className="min-w-0 flex-1 text-start flex items-center gap-2.5 cursor-pointer"
                      title={dir.path}
                    >
                      <span className="font-mono text-xs text-slate-500 w-6 shrink-0" dir="ltr">#{idx + 1}</span>
                      <span className="text-sm font-medium text-slate-900 truncate" dir="ltr">{dir.name}</span>
                      <ChevronRight
                        className="h-4 w-4 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                        aria-hidden="true"
                      />
                    </button>
                    <div className="flex items-center gap-2 shrink-0">
                      <span className="font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                        {fmtGB(dir.gb)}
                      </span>
                      <PathActions path={dir.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                    </div>
                  </div>
                ))}
              </div>
            </section>
          )}

          {/* Precision Filter & Selection Builder */}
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
                <div className="rounded-xl border border-rose-200 bg-rose-50/40 p-3.5 space-y-2">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-xs font-medium text-rose-900">
                      {t('storage.selectedLargestTitle', { count: selectedStorageFiles.size })}
                    </span>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() => setSelectedStorageFiles(new Set())}
                        className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                      >
                        {t('storage.clearSelection')}
                      </button>
                      <button
                        type="button"
                        onClick={() => onRequestRecycle(Array.from(selectedStorageFiles))}
                        className="inline-flex items-center gap-1.5 rounded-lg border border-rose-300 bg-white px-3 py-1.5 text-xs font-medium text-rose-700 hover:bg-rose-50 cursor-pointer"
                      >
                        <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        {t('storage.moveSelectedBtn', { count: selectedStorageFiles.size })}
                      </button>
                    </div>
                  </div>
                  <ul className="max-h-32 overflow-y-auto divide-y divide-rose-100 font-mono text-[11px] text-slate-700">
                    {Array.from(selectedStorageFiles).map((p) => (
                      <li key={p} className="flex items-center justify-between gap-2 py-1">
                        <span className="truncate" dir="ltr">{p}</span>
                        <button
                          type="button"
                          onClick={() => {
                            const next = new Set(selectedStorageFiles);
                            next.delete(p);
                            setSelectedStorageFiles(next);
                          }}
                          className="text-[11px] font-sans font-medium text-rose-700 hover:underline shrink-0 cursor-pointer"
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
        </>
      )}

      {/* LARGEST TAB: Top Hogs + File Type Breakdown + Special Buckets */}
      {subTab === 'largest' && (
        <div className="space-y-5">
          {largestDirs.length > 0 && (
            <section className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
              <div className="px-5 py-3.5 border-b border-[#E6E4DF]">
                <h2 className="text-sm font-semibold text-slate-900">{t('storage.topHogsTitle')}</h2>
              </div>
              <div className="divide-y divide-[#E6E4DF]">
                {largestDirs.map((dir: any, idx: number) => (
                  <div
                    key={dir.path || `${dir.name}-${idx}`}
                    className="group flex items-center justify-between gap-3 px-5 py-2.5 hover:bg-slate-50/70 transition"
                  >
                    <button
                      type="button"
                      onClick={() => onInspectPath(dir.path)}
                      className="min-w-0 flex-1 text-start flex items-center gap-2.5 cursor-pointer"
                      title={dir.path}
                    >
                      <span className="font-mono text-xs text-slate-500 w-6 shrink-0" dir="ltr">#{idx + 1}</span>
                      <div className="min-w-0">
                        <div className="text-sm font-medium text-slate-900 truncate" dir="ltr">{dir.name}</div>
                        <div className="font-mono text-xs text-slate-500 truncate" dir="ltr">{dir.path}</div>
                      </div>
                      <ChevronRight
                        className="h-4 w-4 text-slate-400 group-hover:text-slate-700 shrink-0 ms-auto rtl:rotate-180"
                        aria-hidden="true"
                      />
                    </button>
                    <div className="flex items-center gap-2 shrink-0">
                      <span className="font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                        {fmtGB(dir.gb)}
                      </span>
                      <PathActions path={dir.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                    </div>
                  </div>
                ))}
              </div>
            </section>
          )}

          <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
            {byCat.length > 0 && (
              <BentoCard
                title={t('storage.byCategoryTitle')}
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
                  <table className="w-full text-start text-xs">
                    <thead>
                      <tr className="border-b border-[#E6E4DF] text-slate-600">
                        <th className="py-2 pe-3 font-medium">{t('common.category')}</th>
                        <th className="py-2 text-end font-medium">{t('common.size')}</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-[#E6E4DF]">
                      {byCat.map((c: any) => (
                        <tr key={c.category}>
                          <td className="py-2 pe-3 font-medium text-slate-800">{c.category}</td>
                          <td className="py-2 text-end font-mono font-medium text-slate-900 tabular-nums" dir="ltr">
                            {fmtGB(c.gb)}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </BentoCard>
            )}

            {(st.special_buckets || []).length > 0 && (
              <BentoCard title={t('storage.specialBucketsTitle')}>
                <div className="divide-y divide-[#E6E4DF]">
                  {(st.special_buckets || []).map((b: any) => (
                    <div key={b.bucket} className="flex items-center justify-between py-2.5 text-xs">
                      <div>
                        <div className="font-medium text-slate-900">{b.bucket}</div>
                        <div className="text-[11px] text-slate-500">
                          {t('common.files', { count: (b.count || 0).toLocaleString() })}
                        </div>
                      </div>
                      <span className={`font-mono font-medium tabular-nums ${b.gb >= 20 ? 'text-rose-700' : b.gb >= 5 ? 'text-amber-800' : 'text-slate-900'}`} dir="ltr">
                        {fmtGB(b.gb)}
                      </span>
                    </div>
                  ))}
                </div>
              </BentoCard>
            )}
          </div>
        </div>
      )}

      {/* FORGOTTEN TAB: Large Inactive Files */}
      {subTab === 'forgotten' && (
        <section className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
          <div className="px-5 py-3.5 border-b border-[#E6E4DF] flex items-center justify-between">
            <h2 className="text-sm font-semibold text-slate-900">{t('forgotten.inactiveTitle')}</h2>
            <span className="font-mono text-xs text-slate-500">{forgottenFiles.length}</span>
          </div>
          {forgottenFiles.length === 0 ? (
            <p className="px-5 py-6 text-sm text-slate-600">{t('forgotten.emptyDesc')}</p>
          ) : (
            <>
              <div className="divide-y divide-[#E6E4DF]">
                {visibleForgotten.map((f: any) => (
                  <button
                    key={f.path}
                    type="button"
                    onClick={() => onInspectPath(f.path)}
                    className="group w-full flex items-center justify-between gap-3 px-5 py-2.5 text-start hover:bg-slate-50/70 transition cursor-pointer"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="text-sm font-medium text-slate-900 truncate" dir="ltr">{f.name}</div>
                      <div className="font-mono text-xs text-slate-500 truncate" dir="ltr">{f.path}</div>
                    </div>
                    <div className="flex items-center gap-3 shrink-0">
                      <span className="text-xs text-slate-600">{t('common.days', { days: f.age_days })}</span>
                      <span className="font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                        {(f.mb ?? 0) >= 1024 ? fmtGB((f.mb ?? 0) / 1024) : `${f.mb ?? 0} MB`}
                      </span>
                      <ChevronRight
                        className="h-4 w-4 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                        aria-hidden="true"
                      />
                    </div>
                  </button>
                ))}
              </div>
              {forgottenFiles.length > 10 && (
                <div className="border-t border-[#E6E4DF] px-5 py-2.5">
                  <button
                    type="button"
                    onClick={() => setShowAllForgotten((v) => !v)}
                    className="text-xs font-medium text-slate-700 hover:text-slate-900 cursor-pointer"
                  >
                    {showAllForgotten ? 'Show less' : `Show more (${forgottenFiles.length - 10})`}
                  </button>
                </div>
              )}
            </>
          )}
        </section>
      )}

      {/* WHAT GREW TAB: Snapshot Diff & Storage Diagnostics */}
      {subTab === 'grew' && (
        <div ref={whatGrewRef} id="what-grew-section" className="space-y-5">
          <WhatGrewPanel
            onInspectPath={onInspectPath}
            onRequestRecycle={onRequestRecycle}
            onTriggerRescan={onTriggerRescan}
            isScanning={!!scanStatus?.running}
            scanTimestamp={st.generated_at}
          />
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
      )}
    </div>
  );
}

export const StorageExplorerPage = DiskMapPage;
