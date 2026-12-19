import React, { useState } from 'react';
import { VerticalBarChart } from '../components/Charts';
import { Trash2 } from 'lucide-react';
import { CommonProps, fmtGB } from '../types';
import { useI18n } from '../i18n';
import {
  Badge, BentoCard, ChartTableToggle, FreshnessBar, PathActions,
  getChartPalette, severityTone,
} from '../components/UiPrimitives';

export function ForgottenFilesPage({
  bundle,
  favorites,
  onToggleFavorite,
  onInspectPath,
  onRequestRecycle,
  settings,
}: CommonProps) {
  const { t } = useI18n();
  const palette = getChartPalette(settings?.chart_palette);
  const [ageChartView, setAgeChartView] = useState<'chart' | 'table'>('chart');
  const [limit, setLimit] = useState(80);
  const fg = bundle.forgotten_files || {};
  const buckets = fg.age_buckets || {};
  const chartData = Object.entries(buckets).map(([k, v]: [string, any]) => ({
    bucket: k.replace(/_/g, ' '),
    gb: v.gb || 0,
    count: v.count || 0,
  }));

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
        <div className="file-rows">
          <table className="w-full text-start text-sm">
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
              {(fg.large_forgotten_files || []).slice(0, limit).map((f: any) => (
                <tr key={f.path} className="hover:bg-blue-50/40 transition-colors">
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
              ))}
            </tbody>
          </table>
          {!(fg.large_forgotten_files || []).length && <p role="status" className="py-6 text-center text-sm text-slate-600">{t('common.noData')}</p>}
          {(fg.large_forgotten_files || []).length > limit && <button type="button" className="show-more" onClick={() => setLimit(n => n + 80)}>{t('globalFiles.more')}</button>}
        </div>
      </BentoCard>
    </div>
  );
}
