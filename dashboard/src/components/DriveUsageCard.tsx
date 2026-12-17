import React from 'react';
import { HardDrive } from 'lucide-react';
import { fmtGB } from '../types';
import { useI18n } from '../i18n';

export function DriveUsageCard({
  drive,
  onClick,
  compact = false,
}: {
  drive: any;
  onClick?: () => void;
  compact?: boolean;
}) {
  const { t } = useI18n();
  const pct = Math.max(0, Math.min(100, Number(drive.used_percent || 0)));
  const isCritical = pct >= 90;
  const isWarn = pct >= 75 && pct < 90;
  const barColor = isCritical ? '#F43F5E' : isWarn ? '#F59E0B' : '#3B82F6';

  return (
    <button
      type="button"
      onClick={onClick}
      className={`w-full text-start rounded-2xl border border-slate-200/80 bg-white hover:border-blue-300 transition-colors cursor-pointer shadow-2xs ${
        compact ? 'p-3' : 'p-3.5'
      }`}
    >
      <div className="flex items-center justify-between gap-2 text-xs mb-2">
        <span className="inline-flex items-center gap-1.5 font-bold text-slate-900" dir="ltr">
          <HardDrive className="h-3.5 w-3.5 text-slate-400 shrink-0" aria-hidden="true" />
          {drive.drive} {drive.fstype ? `(${drive.fstype})` : ''}
        </span>
        <span className="font-mono text-slate-600" dir="ltr">
          {fmtGB(drive.used_gb)} / {fmtGB(drive.total_gb)} ({pct}%)
        </span>
      </div>
      <div
        role="progressbar"
        aria-valuenow={pct}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-label={`${drive.drive} ${pct}%`}
        className="h-2.5 w-full rounded-full bg-slate-100 overflow-hidden"
      >
        <div
          className="h-full rounded-full transition-all duration-300"
          style={{ width: `${pct}%`, backgroundColor: barColor }}
        />
      </div>
      <div className="mt-1.5 flex items-center justify-between text-[11px] text-slate-500">
        <span>
          {t('common.free')}{' '}
          <strong className={isCritical ? 'text-rose-600' : 'text-slate-700'} dir="ltr">
            {fmtGB(drive.free_gb)}
          </strong>
        </span>
        {drive.files_count !== undefined && (
          <span>{t('common.files', { count: Number(drive.files_count || 0).toLocaleString() })}</span>
        )}
      </div>
    </button>
  );
}
