import React, { useMemo, useRef, useState } from 'react';
import {
  CheckCircle2, ChevronDown, ChevronRight, Download, RefreshCw, Trash2,
} from 'lucide-react';
import { usePathVerification } from '../components/usePathVerification';
import { CommonProps, exportCSV, fmtGB, fmtTime } from '../types';
import { useI18n } from '../i18n';
import { Badge, PathActions } from '../components/UiPrimitives';
import { CloudFootprintCard, ForensicsCard } from '../components/Phase3ScanPanels';
import { useFileTableRows } from '../components/VirtualList';

function readParam(key: string): string | null {
  try {
    return new URLSearchParams(window.location.search).get(key);
  } catch {
    return null;
  }
}

function writeParams(updates: Record<string, string | null>) {
  try {
    const url = new URL(window.location.href);
    for (const [k, v] of Object.entries(updates)) {
      if (!v) url.searchParams.delete(k);
      else url.searchParams.set(k, v);
    }
    window.history.replaceState(window.history.state, '', `${url.pathname}${url.search}${url.hash}`);
  } catch {
    // Ignore history restrictions
  }
}

export function FileIntelligencePage({
  bundle,
  favorites,
  onToggleFavorite,
  onInspectPath,
  onRequestRecycle,
  onTriggerRescan,
}: CommonProps) {
  const { t } = useI18n();
  const st = bundle.storage || {};

  const [catFilter, setCatFilter] = useState<string>(() => readParam('cat') || 'All');
  const [query, setQuery] = useState<string>(() => readParam('q') || '');
  const [sortBy, setSortBy] = useState<'size' | 'mtime' | 'name'>(() => {
    const s = readParam('sort');
    return s === 'mtime' || s === 'name' || s === 'size' ? s : 'size';
  });
  const [showDiagnostics, setShowDiagnostics] = useState(false);
  const [swipedPath, setSwipedPath] = useState<string | null>(null);
  const swipeStartRef = useRef<number | null>(null);

  const { liveExists, verifying, verify, message, failed } = usePathVerification(st.largest_files);

  const files = st.largest_files || [];
  const cats = ['All', ...Array.from(new Set(files.map((f: any) => f.category)))];

  const handleQuery = (next: string) => {
    setQuery(next);
    writeParams({ q: next.trim() || null });
  };
  const handleCategory = (next: string) => {
    setCatFilter(next);
    writeParams({ cat: next === 'All' ? null : next });
  };
  const handleSort = (next: 'size' | 'mtime' | 'name') => {
    setSortBy(next);
    writeParams({ sort: next === 'size' ? null : next });
  };

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = files.filter((f: any) => {
      if (catFilter !== 'All' && f.category !== catFilter) return false;
      if (q && !String(f.name || '').toLowerCase().includes(q) && !String(f.path || '').toLowerCase().includes(q)) return false;
      return true;
    });
    return [...list].sort((a: any, b: any) => {
      if (sortBy === 'name') return String(a.name || '').localeCompare(String(b.name || ''));
      if (sortBy === 'mtime') return String(b.mtime).localeCompare(String(a.mtime));
      return (b.bytes || 0) - (a.bytes || 0);
    });
  }, [files, catFilter, query, sortBy]);

  const v = useFileTableRows(filtered.length);

  return (
    <div className="space-y-5">
      <section className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
        {/* Flat Filter Toolbar */}
        <div className="flex flex-wrap items-center justify-between gap-3 px-5 py-3.5 border-b border-[#E6E4DF]">
          <div className="flex items-baseline gap-2 min-w-0">
            <h2 className="text-sm font-semibold text-slate-900">{t('files.tableTitle')}</h2>
            <span className="font-mono text-xs text-slate-500 tabular-nums">{filtered.length}</span>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <input
              value={query}
              aria-label={t('files.searchPlaceholder')}
              onChange={(e) => handleQuery(e.target.value)}
              placeholder={t('files.searchPlaceholder')}
              className="min-h-[34px] rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs outline-none focus:border-blue-600"
            />
            <select
              aria-label={t('common.category')}
              value={catFilter}
              onChange={(e) => handleCategory(e.target.value)}
              className="min-h-[34px] rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs text-slate-700"
            >
              {cats.map((c: any) => (
                <option key={c} value={c}>{c === 'All' ? t('common.all') : c}</option>
              ))}
            </select>
            <select
              aria-label={t('duplicates.sortBy')}
              value={sortBy}
              onChange={(e) => handleSort(e.target.value as 'size' | 'mtime' | 'name')}
              className="min-h-[34px] rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs text-slate-700"
            >
              <option value="size">{t('files.sortSize')}</option>
              <option value="mtime">{t('files.sortModified')}</option>
              <option value="name">{t('files.sortName')}</option>
            </select>
            <button
              type="button"
              onClick={() => verify(files.map((file: any) => file.path))}
              disabled={verifying || !files.length}
              className="inline-flex min-h-[34px] items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${verifying ? 'animate-spin' : ''}`} aria-hidden="true" />
              {t('common.verifyLive')}
            </button>
            <button
              type="button"
              disabled={!filtered.length}
              onClick={() => exportCSV(filtered, 'atlas_largest_files.csv')}
              className="inline-flex min-h-[34px] items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" />
              {t('common.csv')}
            </button>
          </div>
        </div>

        {message && (
          <p
            className={failed ? 'px-5 py-2.5 text-xs bg-amber-50 text-amber-900 border-b border-[#E6E4DF]' : 'px-5 py-2 text-xs text-slate-600 border-b border-[#E6E4DF]'}
            role={failed ? 'alert' : 'status'}
          >
            {message}
          </p>
        )}

        <div
          ref={v.containerRef}
          onScroll={v.onScroll}
          className={v.virtual ? 'file-rows virtual-files max-h-[640px] overflow-auto' : 'file-rows overflow-x-auto'}
        >
          <table aria-rowcount={filtered.length} className="w-full text-start text-sm">
            <thead>
              <tr className="border-b border-[#E6E4DF] text-xs text-slate-600">
                <th className="py-2.5 ps-5 pe-3 font-medium">{t('common.file')}</th>
                <th className="py-2.5 pe-3 font-medium">{t('common.category')}</th>
                <th className="py-2.5 pe-3 font-medium text-end">{t('common.size')}</th>
                <th className="py-2.5 pe-3 font-medium hidden md:table-cell">{t('common.modified')}</th>
                <th className="py-2.5 pe-5 font-medium text-end">{t('common.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-[#E6E4DF]">
              {v.topSpacer > 0 && <tr aria-hidden="true"><td colSpan={5} style={{ height: v.topSpacer, padding: 0 }} /></tr>}
              {v.visibleIndices.map((idx) => {
                const f = filtered[idx];
                return (
                  <tr
                    key={f.path}
                    aria-rowindex={idx + 1}
                    data-atlas-row=""
                    tabIndex={0}
                    aria-label={`${t('common.liveInspect')}: ${f.name}`}
                    data-swiped={swipedPath === f.path ? 'true' : undefined}
                    onTouchStart={(e) => {
                      swipeStartRef.current = e.touches[0]?.clientX ?? null;
                    }}
                    onTouchEnd={(e) => {
                      const startX = swipeStartRef.current;
                      swipeStartRef.current = null;
                      const endX = e.changedTouches[0]?.clientX;
                      if (startX === null || endX === undefined) return;
                      const dx = endX - startX;
                      const isRtl = document.documentElement.dir === 'rtl';
                      // Swipe toward inline-end reveals actions; opposite collapses.
                      if (isRtl ? dx > 40 : dx < -40) setSwipedPath(f.path);
                      else if (isRtl ? dx < -30 : dx > 30) setSwipedPath((cur) => (cur === f.path ? null : cur));
                    }}
                    onClick={(e) => {
                      if (!(e.target as Element).closest('button, a, input')) onInspectPath(f.path);
                    }}
                    onKeyDown={(e) => {
                      if (e.target !== e.currentTarget) return;
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        onInspectPath(f.path);
                      }
                    }}
                    className="group hover:bg-slate-50/70 focus-visible:bg-blue-50/50 cursor-pointer transition-colors"
                  >
                    <td className="py-2.5 ps-5 pe-3 max-w-md">
                      <button
                        type="button"
                        className="file-name w-full text-start"
                        onClick={() => onInspectPath(f.path)}
                        title={f.path}
                      >
                        <span className="flex items-center gap-1.5 font-medium text-slate-900">
                          {liveExists[f.path] === true && (
                            <CheckCircle2 className="h-3.5 w-3.5 text-blue-600 shrink-0" aria-hidden="true" />
                          )}
                          <bdi dir="ltr" className="truncate">{f.name}</bdi>
                          <ChevronRight
                            className="h-3.5 w-3.5 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                            aria-hidden="true"
                          />
                        </span>
                        {liveExists[f.path] === false && (
                          <Badge tone="coral">{t('modal.notFound')}</Badge>
                        )}
                        <span className="font-mono text-xs text-slate-500 truncate block" dir="ltr">{f.path}</span>
                      </button>
                    </td>
                    <td className="py-2.5 pe-3 text-xs text-slate-600">{f.category}</td>
                    <td className="py-2.5 pe-3 text-end font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                      {fmtGB(f.gb)}
                    </td>
                    <td className="py-2.5 pe-3 text-xs text-slate-600 hidden md:table-cell" dir="ltr">
                      {fmtTime(f.mtime)}
                    </td>
                    <td className="py-2.5 pe-5 text-end">
                      <div className="atlas-row-actions inline-flex items-center gap-1">
                        <button
                          type="button"
                          disabled={liveExists[f.path] === false || verifying}
                          onClick={() => onRequestRecycle([f.path])}
                          title={t('common.moveToRecycleBin')}
                          aria-label={`${t('common.moveToRecycleBin')}: ${f.name}`}
                          className="rounded-lg p-1.5 text-slate-500 hover:bg-rose-50 hover:text-rose-700 cursor-pointer"
                        >
                          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        </button>
                        <PathActions path={f.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                      </div>
                    </td>
                  </tr>
                );
              })}
              {v.bottomSpacer > 0 && <tr aria-hidden="true"><td colSpan={5} style={{ height: v.bottomSpacer, padding: 0 }} /></tr>}
            </tbody>
          </table>

          {!filtered.length && (
            <div role="status" className="py-8 text-center space-y-3">
              <p className="text-sm text-slate-600">
                {query || catFilter !== 'All' ? t('globalFiles.empty') : t('common.noData')}
              </p>
              <div className="flex flex-wrap justify-center gap-2">
                {query || catFilter !== 'All' ? (
                  <button
                    type="button"
                    onClick={() => {
                      handleQuery('');
                      handleCategory('All');
                    }}
                    className="rounded-lg border border-slate-200 bg-white px-3.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {t('files.resetFilters')}
                  </button>
                ) : onTriggerRescan ? (
                  <button
                    type="button"
                    onClick={() => onTriggerRescan('storage')}
                    className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
                  >
                    <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                    {t('files.emptyScanCta')}
                  </button>
                ) : null}
              </div>
            </div>
          )}

          {v.showMore && (
            <div className="border-t border-[#E6E4DF] px-5 py-2.5">
              <button
                type="button"
                className="text-xs font-medium text-slate-700 hover:text-slate-900 cursor-pointer"
                onClick={v.showMore}
              >
                {t('globalFiles.more')}
              </button>
            </div>
          )}
        </div>
      </section>

      {/* On-demand Cloud Footprint & Forensics (hidden by default so no empty cards clutter the page) */}
      <div className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
        <button
          type="button"
          aria-expanded={showDiagnostics}
          onClick={() => setShowDiagnostics((v) => !v)}
          className="w-full flex items-center justify-between gap-3 px-5 py-3 text-start text-sm font-medium text-slate-800 hover:bg-slate-50/70 transition cursor-pointer"
        >
          <span>Cloud footprint and file checks</span>
          <ChevronDown
            className={`h-4 w-4 text-slate-500 transition-transform ${showDiagnostics ? 'rotate-180' : ''}`}
            aria-hidden="true"
          />
        </button>
        {showDiagnostics && (
          <div className="border-t border-[#E6E4DF] p-5 grid grid-cols-1 lg:grid-cols-2 gap-5">
            <CloudFootprintCard />
            <ForensicsCard onInspectPath={onInspectPath} />
          </div>
        )}
      </div>
    </div>
  );
}
