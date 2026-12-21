import React, { useState } from 'react';
import { VerticalBarChart } from '../components/Charts';
import { Trash2 } from 'lucide-react';
import { CommonProps, fmtGB } from '../types';
import { useI18n } from '../i18n';
import {
  Badge, BentoCard, ChartTableToggle, FreshnessBar, PathActions,
  getChartPalette, severityTone,
} from '../components/UiPrimitives';
import { SupersededInstallersCard } from '../components/Phase3ScanPanels';
import { ColdArchivePanel } from '../components/Phase3ActionPanels';
import { useFileTableRows } from '../components/VirtualList';

export function ForgottenFilesPage({
  bundle,
  favorites,
  onToggleFavorite,
  onInspectPath,
  onRequestRecycle,
  onToast,
  settings,
}: CommonProps) {
  const { t } = useI18n();
  const palette = getChartPalette(settings?.chart_palette);
  const [ageChartView, setAgeChartView] = useState<'chart' | 'table'>('chart');
  const fg = bundle.forgotten_files || {};
  const buckets = fg.age_buckets || {};
  const chartData = Object.entries(buckets).map(([k, v]: [string, any]) => ({
    bucket: k.replace(/_/g, ' '),
    gb: v.gb || 0,
    count: v.count || 0,
  }));

  const forgottenFiles = fg.large_forgotten_files || [];
  const v = useFileTableRows(forgottenFiles.length);
  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={fg.generated_at} note={t('forgotten.freshnessNote')} />

      <BentoCard
        title={t('forgotten.ageTitle')}
        subtitle={t('forgotten.ageSub')}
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
                <tr className="border-b border-slate-200 text-slate-600">
                  <th className="py-2 pe-3">{t('common.age')}</th>
                  <th className="py-2 pe-3">{t('common.size')}</th>
                  <th className="py-2 text-end">{t('common.files', { count: '' }).trim()}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {chartData.map((row) => (
                  <tr key={row.bucket}>
                    <td className="py-2 pe-3 font-medium text-slate-800">{row.bucket}</td>
                    <td className="py-2 pe-3 font-mono font-semibold text-slate-900" dir="ltr">{fmtGB(row.gb)}</td>
                    <td className="py-2 text-end font-mono text-slate-600">{row.count.toLocaleString()}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </BentoCard>

      <BentoCard title={t('forgotten.inactiveTitle')} subtitle={t('forgotten.inactiveSub')}>
        <div ref={v.containerRef} onScroll={v.onScroll} className={v.virtual ? "file-rows virtual-files max-h-[600px] overflow-auto" : "file-rows"}>
          <table aria-rowcount={forgottenFiles.length} className="w-full text-start text-sm">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pe-3">{t('common.file')}</th>
                <th className="py-2 pe-3">{t('common.age')}</th>
                <th className="py-2 pe-3">{t('common.size')}</th>
                <th className="py-2 pe-3">{t('forgotten.colClassification')}</th>
                <th className="py-2 text-end">{t('common.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {v.topSpacer > 0 && <tr aria-hidden="true"><td colSpan={5} style={{ height: v.topSpacer, padding: 0 }} /></tr>}
              {v.visibleIndices.map((idx) => {
                const f = forgottenFiles[idx];
                return (
                <tr
                  key={f.path}
                  aria-rowindex={idx + 1}
                  data-atlas-row=""
                  tabIndex={0}
                  aria-label={`${t('common.liveInspect')}: ${f.name}`}
                  onClick={e => {
                    if (!(e.target as Element).closest('button, a, input')) onInspectPath(f.path);
                  }}
                  onKeyDown={(e) => {
                    if (e.target !== e.currentTarget) return;
                    if (e.key === 'Enter' || e.key === ' ') {
                      e.preventDefault();
                      onInspectPath(f.path);
                    }
                  }}
                  className="hover:bg-blue-50/40 focus-visible:bg-blue-50/50 cursor-pointer transition-colors"
                >
                  <td className="py-2.5 pe-3 max-w-md">
                    <button type="button" className="file-name" onClick={() => onInspectPath(f.path)} title={f.path}>
                      <bdi dir="ltr" className="font-semibold">{f.name}</bdi>
                      <span className="font-mono text-xs text-slate-500" dir="ltr">{f.path}</span>
                    </button>
                  </td>
                  <td className="py-2.5 pe-3 text-slate-600">{t('common.days', { days: f.age_days })}</td>
                  <td className="py-2.5 pe-3 font-mono font-semibold" dir="ltr">
                    {(f.mb ?? 0) >= 1024 ? fmtGB((f.mb ?? 0) / 1024) : `${f.mb ?? 0} MB`}
                  </td>
                  <td className="py-2.5 pe-3">
                    <Badge tone={severityTone(f.classification)}>{f.classification}</Badge>
                  </td>
                  <td className="py-2.5 text-end">
                    <div className="inline-flex flex-wrap items-center gap-1">
                      {!String(f.classification).includes('Protected') && (
                        <button
                          type="button"
                          onClick={() => onRequestRecycle([f.path])}
                          title={t('common.moveToRecycleBin')}
                          aria-label={`${t('common.moveToRecycleBin')}: ${f.name}`}
                          className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600 cursor-pointer"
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
          {!(fg.large_forgotten_files || []).length && <p role="status" className="py-6 text-center text-sm text-slate-600">{t('common.noData')}</p>}
          {v.showMore && <button type="button" className="show-more" onClick={v.showMore}>{t('globalFiles.more')}</button>}
        </div>
      </BentoCard>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <ColdArchivePanel onToast={onToast} />
        <SupersededInstallersCard onRequestRecycle={onRequestRecycle} />
      </div>
    </div>
  );
}
