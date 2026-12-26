import React, { useMemo, useRef, useState } from 'react';
import { VerticalBarChart } from '../components/Charts';
import { ChevronDown, ChevronRight, RefreshCw, Trash2 } from 'lucide-react';
import { CommonProps, fmtGB } from '../types';
import { useI18n } from '../i18n';
import {
  Badge, BentoCard, ChartTableToggle, PathActions, getChartPalette, severityTone,
} from '../components/UiPrimitives';
import { SupersededInstallersCard } from '../components/Phase3ScanPanels';
import { ColdArchivePanel } from '../components/Phase3ActionPanels';
import { useFileTableRows } from '../components/VirtualList';

function readParam(key: string): string | null {
  try {
    return new URLSearchParams(window.location.search).get(key);
  } catch {
    return null;
  }
}

function writeParam(key: string, value: string | null) {
  try {
    const url = new URL(window.location.href);
    if (!value) url.searchParams.delete(key);
    else url.searchParams.set(key, value);
    window.history.replaceState(window.history.state, '', `${url.pathname}${url.search}${url.hash}`);
  } catch {
    // Ignore history restrictions
  }
}

function isExceptionClassification(raw?: string): boolean {
  const s = String(raw || '').toLowerCase();
  return s.includes('protected') || s.includes('critical') || s.includes('risk') || s.includes('high');
}

export function ForgottenFilesPage({
  bundle,
  favorites,
  onToggleFavorite,
  onInspectPath,
  onRequestRecycle,
  onTriggerRescan,
  onToast,
  settings,
}: CommonProps) {
  const { t } = useI18n();
  const palette = getChartPalette(settings?.chart_palette);
  const [ageChartView, setAgeChartView] = useState<'chart' | 'table'>('chart');
  const [query, setQuery] = useState<string>(() => readParam('q') || '');
  const [sortBy, setSortBy] = useState<'size' | 'age'>(() => (readParam('sort') === 'age' ? 'age' : 'size'));
  const [showArchiveTools, setShowArchiveTools] = useState(false);
  const [swipedPath, setSwipedPath] = useState<string | null>(null);
  const swipeStartRef = useRef<number | null>(null);

  const fg = bundle.forgotten_files || {};
  const buckets = fg.age_buckets || {};
  const chartData = Object.entries(buckets).map(([k, v]: [string, any]) => ({
    bucket: k.replace(/_/g, ' '),
    gb: v.gb || 0,
    count: v.count || 0,
  }));

  const rawForgotten = fg.large_forgotten_files || [];
  const forgottenFiles = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = q
      ? rawForgotten.filter(
          (f: any) =>
            String(f.name || '').toLowerCase().includes(q) ||
            String(f.path || '').toLowerCase().includes(q)
        )
      : rawForgotten;
    return [...list].sort((a: any, b: any) => {
      if (sortBy === 'age') return (Number(b.age_days) || 0) - (Number(a.age_days) || 0);
      return (Number(b.mb) || 0) - (Number(a.mb) || 0);
    });
  }, [rawForgotten, query, sortBy]);

  const v = useFileTableRows(forgottenFiles.length);

  return (
    <div className="space-y-5">
      {/* Dominant Flat Clickable Table */}
      <section className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
        <div className="flex flex-wrap items-center justify-between gap-3 px-5 py-3.5 border-b border-[#E6E4DF]">
          <div className="flex items-baseline gap-2">
            <h2 className="text-sm font-semibold text-slate-900">{t('forgotten.inactiveTitle')}</h2>
            <span className="font-mono text-xs text-slate-500 tabular-nums">{forgottenFiles.length}</span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              value={query}
              aria-label="Filter forgotten files"
              onChange={(e) => {
                setQuery(e.target.value);
                writeParam('q', e.target.value.trim() || null);
              }}
              placeholder="Filter filename or path"
              className="min-h-[34px] rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs outline-none focus:border-blue-600"
            />
            <select
              aria-label={t('duplicates.sortBy')}
              value={sortBy}
              onChange={(e) => {
                const next = e.target.value === 'age' ? 'age' : 'size';
                setSortBy(next);
                writeParam('sort', next === 'size' ? null : next);
              }}
              className="min-h-[34px] rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs text-slate-700"
            >
              <option value="size">{t('files.sortSize')}</option>
              <option value="age">{t('common.age')}</option>
            </select>
          </div>
        </div>

        <div
          ref={v.containerRef}
          onScroll={v.onScroll}
          className={v.virtual ? 'file-rows virtual-files max-h-[600px] overflow-auto' : 'file-rows overflow-x-auto'}
        >
          <table aria-rowcount={forgottenFiles.length} className="w-full text-start text-sm">
            <thead>
              <tr className="border-b border-[#E6E4DF] text-xs text-slate-600">
                <th className="py-2.5 ps-5 pe-3 font-medium">{t('common.file')}</th>
                <th className="py-2.5 pe-3 font-medium">{t('common.age')}</th>
                <th className="py-2.5 pe-3 font-medium text-end">{t('common.size')}</th>
                <th className="py-2.5 pe-3 font-medium">{t('forgotten.colClassification')}</th>
                <th className="py-2.5 pe-5 font-medium text-end">{t('common.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-[#E6E4DF]">
              {v.topSpacer > 0 && <tr aria-hidden="true"><td colSpan={5} style={{ height: v.topSpacer, padding: 0 }} /></tr>}
              {v.visibleIndices.map((idx) => {
                const f = forgottenFiles[idx];
                const isException = isExceptionClassification(f.classification);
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
                          <bdi dir="ltr" className="truncate">{f.name}</bdi>
                          <ChevronRight
                            className="h-3.5 w-3.5 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                            aria-hidden="true"
                          />
                        </span>
                        <span className="font-mono text-xs text-slate-500 truncate block" dir="ltr">{f.path}</span>
                      </button>
                    </td>
                    <td className="py-2.5 pe-3 text-xs text-slate-600">
                      {t('common.days', { days: f.age_days })}
                    </td>
                    <td className="py-2.5 pe-3 text-end font-mono text-xs font-medium text-slate-900 tabular-nums" dir="ltr">
                      {(f.mb ?? 0) >= 1024 ? fmtGB((f.mb ?? 0) / 1024) : `${f.mb ?? 0} MB`}
                    </td>
                    <td className="py-2.5 pe-3 text-xs">
                      {isException ? (
                        <Badge tone={severityTone(f.classification)}>{f.classification}</Badge>
                      ) : (
                        <span className="text-slate-600">{f.classification}</span>
                      )}
                    </td>
                    <td className="py-2.5 pe-5 text-end">
                      <div className="atlas-row-actions inline-flex items-center gap-1">
                        {!String(f.classification).includes('Protected') && (
                          <button
                            type="button"
                            onClick={() => onRequestRecycle([f.path])}
                            title={t('common.moveToRecycleBin')}
                            aria-label={`${t('common.moveToRecycleBin')}: ${f.name}`}
                            className="rounded-lg p-1.5 text-slate-500 hover:bg-rose-50 hover:text-rose-700 cursor-pointer"
                          >
                            <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                          </button>
                        )}
                        <PathActions path={f.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                      </div>
                    </td>
                  </tr>
                );
              })}
              {v.bottomSpacer > 0 && <tr aria-hidden="true"><td colSpan={5} style={{ height: v.bottomSpacer, padding: 0 }} /></tr>}
            </tbody>
          </table>

          {!forgottenFiles.length && (
            <div role="status" className="py-8 text-center space-y-3">
              <p className="text-sm text-slate-600">{t('forgotten.emptyDesc')}</p>
              {onTriggerRescan && (
                <button
                  type="button"
                  onClick={() => onTriggerRescan('storage')}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
                >
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('files.emptyScanCta')}
                </button>
              )}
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

      {/* Age Distribution Chart — hidden automatically when empty */}
      {chartData.length > 0 && (
        <BentoCard
          title={t('forgotten.ageTitle')}
          action={<ChartTableToggle mode={ageChartView} onChange={setAgeChartView} />}
        >
          {ageChartView === 'chart' ? (
            <div className="h-64" dir="ltr" role="img" aria-label={t('forgotten.ageTitle')}>
              <VerticalBarChart
                data={chartData}
                labelKey="bucket"
                valueKey="gb"
                colors={palette}
                unit="GB"
                tooltipLabel={t('common.storage')}
              />
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-[#E6E4DF] text-slate-600">
                    <th className="py-2 pe-3 font-medium">{t('common.age')}</th>
                    <th className="py-2 pe-3 text-end font-medium">{t('common.size')}</th>
                    <th className="py-2 text-end font-medium">{t('common.files', { count: '' }).trim()}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[#E6E4DF]">
                  {chartData.map((row) => (
                    <tr key={row.bucket}>
                      <td className="py-2 pe-3 font-medium text-slate-800">{row.bucket}</td>
                      <td className="py-2 pe-3 text-end font-mono font-medium text-slate-900 tabular-nums" dir="ltr">
                        {fmtGB(row.gb)}
                      </td>
                      <td className="py-2 text-end font-mono text-slate-600 tabular-nums">
                        {row.count.toLocaleString()}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </BentoCard>
      )}

      {/* On-demand Cold Archive & Superseded Installers (hidden by default so empty cards stay out of sight) */}
      <div className="rounded-xl border border-[#E6E4DF] bg-white overflow-hidden">
        <button
          type="button"
          aria-expanded={showArchiveTools}
          onClick={() => setShowArchiveTools((v) => !v)}
          className="w-full flex items-center justify-between gap-3 px-5 py-3 text-start text-sm font-medium text-slate-800 hover:bg-slate-50/70 transition cursor-pointer"
        >
          <span>Cold archive and old installers</span>
          <ChevronDown
            className={`h-4 w-4 text-slate-500 transition-transform ${showArchiveTools ? 'rotate-180' : ''}`}
            aria-hidden="true"
          />
        </button>
        {showArchiveTools && (
          <div className="border-t border-[#E6E4DF] p-5 grid grid-cols-1 lg:grid-cols-2 gap-5">
            <ColdArchivePanel onToast={onToast} />
            <SupersededInstallersCard onRequestRecycle={onRequestRecycle} />
          </div>
        )}
      </div>
    </div>
  );
}
