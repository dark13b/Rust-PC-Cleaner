import React from 'react';
import { HardDrive } from 'lucide-react';
import { fmtGB } from '../types';
import { useI18n } from '../i18n';
import { Badge, RowChevron } from './UiPrimitives';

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
  const isLowSpace = pct >= 80;
  const barColor = isCritical ? '#E11D48' : isLowSpace ? '#D97706' : '#1D4ED8';

  return (
    <button
      type="button"
      onClick={onClick}
      className={`drive-meter w-full text-start flex items-center gap-3 cursor-pointer ${
        compact ? 'py-2.5 px-2' : 'py-3 px-2'
      }`}
    >
      <HardDrive className="h-4 w-4 text-slate-400 shrink-0" aria-hidden="true" />
      <div className="min-w-0 flex-1 space-y-1.5">
        <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
          <span className="inline-flex items-center gap-2 font-medium text-slate-900" dir="ltr">
            <span>{drive.drive}</span>
            {drive.fstype && <span className="text-xs font-normal text-slate-500">{drive.fstype}</span>}
            {isLowSpace && (
              <Badge tone={isCritical ? 'coral' : 'amber'}>Low space</Badge>
            )}
          </span>
          <span className="font-mono tabular-nums text-xs text-slate-600" dir="ltr">
            {fmtGB(drive.used_gb)} / {fmtGB(drive.total_gb)}
          </span>
        </div>
        <div
          role="progressbar"
          aria-valuenow={pct}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-label={`${drive.drive} ${pct}%`}
          className="h-1.5 w-full bg-slate-100 overflow-hidden"
        >
          <div
            className="h-full transition-[width]"
            style={{ width: `${pct}%`, backgroundColor: barColor }}
          />
        </div>
        <div className="flex flex-wrap gap-3 items-center justify-between text-xs text-slate-500">
          <span>
            {t('common.free')}{' '}
            <span className={`font-mono tabular-nums ${isCritical ? 'text-rose-700 font-medium' : 'text-slate-700'}`} dir="ltr">
              {fmtGB(drive.free_gb)}
            </span>
          </span>
          {drive.files_count !== undefined && (
            <span className="tabular-nums">{t('common.files', { count: Number(drive.files_count || 0).toLocaleString() })}</span>
          )}
        </div>
      </div>
      <RowChevron />
    </button>
  );
}
