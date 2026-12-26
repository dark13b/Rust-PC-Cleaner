import React, { useCallback, useEffect, useState } from 'react';
import { Eye, RefreshCw, Trash2, TrendingUp, AlertCircle } from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { SnapshotDiffBaseline, SnapshotDiffResponse, fmtGB, fmtTime } from '../types';
import { Badge, BentoCard } from './UiPrimitives';

interface WhatGrewPanelProps {
  onInspectPath: (path: string) => void;
  onRequestRecycle: (paths: string[]) => void;
  onTriggerRescan?: (category: string) => void;
  isScanning?: boolean;
  scanTimestamp?: string | null;
}

function formatDeltaBytes(bytes: number): string {
  const sign = bytes >= 0 ? '+' : '-';
  const abs = Math.abs(bytes);
  const gb = abs / 1_073_741_824;
  if (gb >= 1) return `${sign}${gb.toFixed(2)} GB`;
  const mb = abs / 1_048_576;
  if (mb >= 1) return `${sign}${mb.toFixed(1)} MB`;
  const kb = abs / 1024;
  if (kb >= 1) return `${sign}${kb.toFixed(0)} KB`;
  return `${sign}${abs} B`;
}

export function WhatGrewPanel({
  onInspectPath,
  onRequestRecycle,
  onTriggerRescan,
  isScanning = false,
  scanTimestamp,
}: WhatGrewPanelProps) {
  const { t } = useI18n();
  const [baseline, setBaseline] = useState<SnapshotDiffBaseline>('last_scan');
  const [data, setData] = useState<SnapshotDiffResponse | null>(null);
  const [loading, setLoading] = useState<boolean>(true);
  const [error, setError] = useState<string | null>(null);

  const loadDiff = useCallback(async (targetBaseline: SnapshotDiffBaseline) => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch(`/api/snapshots/diff?baseline=${encodeURIComponent(targetBaseline)}`);
      if (!res.ok) {
        const errBody = await res.json().catch(() => ({}));
        throw new Error(errBody?.error || `HTTP ${res.status}`);
      }
      const json: SnapshotDiffResponse = await res.json();
      setData(json);
    } catch (err: any) {
      setError(err?.message || t('diff.loadError'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    loadDiff(baseline);
  }, [baseline, scanTimestamp, loadDiff]);

  const toggleControls = (
    <div className="flex flex-wrap items-center gap-2">
      <div
        role="group"
        aria-label={t('diff.toggleAria')}
        className="chart-switch inline-flex max-w-full items-stretch rounded-lg bg-slate-100 p-0.5 text-xs"
      >
        <button
          type="button"
          onClick={() => setBaseline('last_scan')}
          aria-pressed={baseline === 'last_scan'}
          className={`rounded-md px-2.5 py-1 font-medium transition cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600 ${
            baseline === 'last_scan'
              ? 'bg-white text-slate-900 shadow-2xs'
              : 'text-slate-600 hover:text-slate-900'
          }`}
        >
          {t('diff.baselineLastScan')}
        </button>
        <button
          type="button"
          onClick={() => setBaseline('last_week')}
          aria-pressed={baseline === 'last_week'}
          className={`rounded-md px-2.5 py-1 font-medium transition cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600 ${
            baseline === 'last_week'
              ? 'bg-white text-slate-900 shadow-2xs'
              : 'text-slate-600 hover:text-slate-900'
          }`}
        >
          {t('diff.baselineLastWeek')}
        </button>
      </div>
      <button
        type="button"
        onClick={() => loadDiff(baseline)}
        disabled={loading}
        aria-label={t('diff.refreshAria')}
        className="inline-flex items-center gap-1 rounded-lg border border-[#E6E4DF] bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-60 transition cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
      >
        <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
        <span>{t('diff.refresh')}</span>
      </button>
    </div>
  );

  const showFallbackWeekNote =
    baseline === 'last_week' && data?.available && Boolean(data.note);

  return (
    <BentoCard
      title={t('diff.title')}
      subtitle={t('diff.subtitle')}
      action={toggleControls}
    >
      <div aria-busy={loading}>
        {loading && !data ? (
          <div role="status" aria-live="polite" className="py-8 text-center text-xs text-slate-500">
            {t('diff.loading')}
          </div>
        ) : error ? (
          <div
            role="alert"
            className="flex flex-col sm:flex-row items-start sm:items-center justify-between gap-3 rounded-lg bg-rose-50/70 p-3.5 text-xs text-rose-800"
          >
            <div className="flex items-center gap-2">
              <AlertCircle className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span>{error}</span>
            </div>
            <button
              type="button"
              onClick={() => loadDiff(baseline)}
              className="rounded-lg border border-rose-300 bg-white px-3 py-1 font-medium text-rose-700 hover:bg-rose-50 transition cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-rose-600"
            >
              {t('diff.retry')}
            </button>
          </div>
        ) : !data || !data.available ? (
          <div className="flex flex-col sm:flex-row flex-wrap items-start sm:items-center justify-between gap-4 py-3">
            <div className="space-y-1 min-w-0 flex-1 basis-60">
              <div className="flex flex-wrap items-center gap-2">
                <TrendingUp className="h-4 w-4 text-slate-500 shrink-0" aria-hidden="true" />
                <span className="text-sm font-medium text-slate-900">
                  {t('diff.notEnoughTitle')}
                </span>
                <span className="text-xs text-slate-500">
                  {t('diff.snapshotsSaved', { count: data?.snapshot_count ?? 0 })}
                </span>
              </div>
              <p className="text-sm text-slate-600 max-w-2xl leading-relaxed">
                {t('diff.notEnoughDesc')}
              </p>
            </div>
            {onTriggerRescan && (
              <button
                type="button"
                disabled={isScanning}
                onClick={() => onTriggerRescan('storage')}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[#E6E4DF] bg-white px-3.5 py-2 text-xs font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-60 transition cursor-pointer shrink-0 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${isScanning ? 'animate-spin' : ''}`} aria-hidden="true" />
                <span>{isScanning ? t('diff.scanning') : t('diff.runScanBtn')}</span>
              </button>
            )}
          </div>
        ) : (
          <div className="space-y-3">
            {/* Summary strip */}
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[#E6E4DF] pb-2.5 text-xs text-slate-600">
              <div className="flex flex-wrap items-center gap-3">
                <span>
                  {t('diff.baselineMeta', { time: fmtTime(data.baseline_timestamp) })}
                </span>
                <span className="text-slate-500">
                  {t('diff.snapshotsSaved', { count: data.snapshot_count })}
                </span>
              </div>
              <div className="flex items-center gap-2">
                {data.total_delta_bytes > 0 ? (
                  <Badge tone="coral">
                    <span>
                      {t('diff.netDelta', {
                        delta: `\u2066${formatDeltaBytes(data.total_delta_bytes)}\u2069`,
                      })}
                    </span>
                  </Badge>
                ) : (
                  <span className="font-mono text-xs text-slate-700">
                    {t('diff.netDelta', {
                      delta: `\u2066${formatDeltaBytes(data.total_delta_bytes)}\u2069`,
                    })}
                  </span>
                )}
              </div>
            </div>

            {showFallbackWeekNote && (
              <p role="status" className="text-xs text-amber-800 bg-amber-50/70 rounded-lg px-3 py-1.5">
                {t('diff.fallbackWeekNote')}
              </p>
            )}

            {data.entries.length === 0 ? (
              <div role="status" className="py-6 text-center space-y-1">
                <div className="text-xs font-semibold text-slate-800">{t('diff.noGrowthTitle')}</div>
                <p className="text-[11px] text-slate-500">{t('diff.noGrowthDesc')}</p>
              </div>
            ) : (
              <div className="overflow-x-auto">
                <table className="w-full text-start text-xs">
                  <caption className="sr-only">{t('diff.tableCaption')}</caption>
                  <thead>
                    <tr className="border-b border-slate-200 text-slate-600">
                      <th scope="col" className="py-2 pe-3 font-semibold text-start">
                        {t('diff.colFolder')}
                      </th>
                      <th scope="col" className="py-2 px-3 font-semibold text-end whitespace-nowrap">
                        {t('diff.colGrowth')}
                      </th>
                      <th scope="col" className="py-2 px-3 font-semibold text-end whitespace-nowrap">
                        {t('diff.colCurrentSize')}
                      </th>
                      <th scope="col" className="py-2 ps-3 font-semibold text-end whitespace-nowrap">
                        {t('diff.colActions')}
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-slate-100">
                    {data.entries.map((row) => (
                      <tr key={row.path} className="hover:bg-slate-50/80 transition-colors">
                        <td className="py-2.5 pe-3 max-w-md">
                          <div className="flex items-center gap-1.5">
                            <span className="font-semibold text-slate-900 truncate">{row.name}</span>
                            {row.is_new && <Badge tone="amber">{t('diff.newBadge')}</Badge>}
                          </div>
                          <div
                            dir="ltr"
                            title={row.path}
                            className="mt-0.5 text-[11px] font-mono text-slate-500 truncate rtl:text-right"
                          >
                            {row.path}
                          </div>
                        </td>
                        <td className="py-2.5 px-3 text-end whitespace-nowrap">
                          <span dir="ltr" className="font-mono font-bold text-rose-700">
                            {formatDeltaBytes(row.delta_bytes)}
                          </span>
                          {row.percent_change !== null && (
                            <div className="text-[10px] text-slate-500">
                              <span dir="ltr">+{row.percent_change}%</span>
                            </div>
                          )}
                        </td>
                        <td className="py-2.5 px-3 text-end whitespace-nowrap">
                          <div className="font-mono font-semibold text-slate-800">
                            <span dir="ltr">{fmtGB(row.current_gb)}</span>
                          </div>
                          {!row.is_new && (
                            <div className="text-[10px] text-slate-500">
                              {t('diff.previousSize', {
                                size: `\u2066${fmtGB(row.previous_gb)}\u2069`,
                              })}
                            </div>
                          )}
                        </td>
                        <td className="py-2.5 ps-3 text-end whitespace-nowrap">
                          <div className="inline-flex items-center justify-end gap-1.5">
                            <button
                              type="button"
                              onClick={() => onInspectPath(row.path)}
                              aria-label={t('diff.inspectAria', { name: row.name })}
                              className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:border-blue-300 hover:text-blue-700 transition cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
                            >
                              <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                              <span>{t('diff.inspectBtn')}</span>
                            </button>
                            <button
                              type="button"
                              onClick={() => onRequestRecycle([row.path])}
                              aria-label={t('diff.cleanAria', { name: row.name })}
                              className="inline-flex items-center gap-1 rounded-lg border border-rose-200 bg-rose-50/70 px-2.5 py-1 text-[11px] font-medium text-rose-700 hover:bg-rose-100/80 transition cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-rose-600"
                            >
                              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                              <span>{t('diff.cleanBtn')}</span>
                            </button>
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        )}
      </div>
    </BentoCard>
  );
}
