import React, { useMemo, useState } from 'react';
import { Archive, ChevronDown, ChevronRight, HardDrive } from 'lucide-react';
import { CommonProps, fmtGB } from '../types';
import { useI18n } from '../i18n';
import { Badge } from '../components/UiPrimitives';
import { RollingNumber } from '../components/UxPrimitives';
import { WhatGrewPanel } from '../components/WhatGrewPanel';
import { CleanersPanel, FolderCompressionPanel } from './CleanersAndOrganizer';

export function QuickCleanPage({
  bundle,
  onNavigate,
  onInspectPath,
  onRequestRecycle,
  onTriggerRescan,
  onCancelRescan,
  onRefreshBundle,
  onFocusStoragePath,
  scanStatus,
  settings,
  onSaveSettings,
  onToast,
}: CommonProps) {
  const { t } = useI18n();
  const [showCompression, setShowCompression] = useState(false);
  const drives = bundle.storage?.drives || [];
  const isFirstRun = (bundle.storage?.summary?.total_files_inspected || 0) === 0;
  const isScanning = !!scanStatus?.running;

  const totalCapacityGb = useMemo(
    () => drives.reduce((acc: number, d: any) => acc + Math.max(0, Number(d.total_gb || 0)), 0),
    [drives]
  );
  const totalUsedGb = useMemo(
    () => drives.reduce((acc: number, d: any) => acc + Math.max(0, Number(d.used_gb || 0)), 0),
    [drives]
  );
  const totalFreeGb = useMemo(
    () => drives.reduce((acc: number, d: any) => acc + Math.max(0, Number(d.free_gb || 0)), 0),
    [drives]
  );

  return (
    <div className="space-y-6">
      {isScanning && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[#E6E4DF] bg-white px-4 py-3 text-sm text-slate-700">
          <span role="status" className="min-w-0 flex-1 break-all font-mono text-xs" dir="auto">
            {scanStatus?.log_tail?.at(-1) || t('command.runningScanFallback', { category: scanStatus?.category || 'storage' })}
          </span>
          {onCancelRescan && (
            <button
              type="button"
              className="min-h-9 rounded-lg border border-slate-200 bg-white px-3 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              onClick={onCancelRescan}
            >
              {t('app.cancelScan')}
            </button>
          )}
        </div>
      )}

      {/* Dominant Cleaners Checklist (owns live estimate + single filled primary CTA) */}
      <CleanersPanel
        simpleMode
        initialSettings={settings}
        onSaveSettings={onSaveSettings}
        firstRun={isFirstRun}
        scanning={isScanning}
        onScan={() => onTriggerRescan?.('storage')}
        onRefreshBundle={onRefreshBundle}
        onNavigate={onNavigate}
        onToast={onToast}
      />

      {/* Flat Segmented Capacity Summary & Clickable Drive Rows (#22 Capped Stagger) */}
      {drives.length > 0 && (
        <section className="atlas-stagger-item rounded-xl border border-[#E6E4DF] bg-white overflow-hidden" style={{ '--stagger-i': 1 } as React.CSSProperties}>
          <div className="px-5 py-3.5 border-b border-[#E6E4DF] flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-sm font-semibold text-slate-900">{t('command.drivesTitle')}</h2>
            {totalCapacityGb > 0 && (
              <span className="font-mono text-xs text-slate-600 tabular-nums" dir="ltr">
                <RollingNumber value={fmtGB(totalFreeGb)} numericValue={totalFreeGb} /> free of {fmtGB(totalCapacityGb)}
              </span>
            )}
          </div>

          {totalCapacityGb > 0 && (
            <div className="px-5 pt-4 pb-2">
              <div
                className="flex h-2.5 w-full bg-slate-100 overflow-hidden"
                role="img"
                aria-label="Disk usage across local drives"
              >
                <div
                  className="h-full bg-blue-700"
                  style={{ width: `${Math.min(100, (totalUsedGb / totalCapacityGb) * 100)}%` }}
                  title={`Used: ${fmtGB(totalUsedGb)}`}
                />
              </div>
            </div>
          )}

          <div className="divide-y divide-[#E6E4DF]">
            {drives.map((d: any, idx: number) => {
              const pct = Math.max(0, Math.min(100, Number(d.used_percent || 0)));
              const isLowSpace = pct > 80;
              const barColor = isLowSpace ? '#D97706' : '#1D4ED8';
              return (
                <button
                  key={d.drive}
                  type="button"
                  style={idx < 5 ? ({ '--stagger-i': idx + 2 } as React.CSSProperties) : undefined}
                  onClick={() =>
                    onFocusStoragePath && d.drive
                      ? onFocusStoragePath(String(d.drive))
                      : onNavigate('storage', d.drive)
                  }
                  className={`group w-full flex flex-wrap sm:flex-nowrap items-center justify-between gap-4 px-5 py-3 text-start hover:bg-slate-50/70 transition-colors cursor-pointer ${
                    idx < 5 ? 'atlas-stagger-item' : ''
                  }`}
                >
                  <div className="flex items-center gap-2.5 min-w-[110px] shrink-0">
                    <HardDrive className="h-4 w-4 text-slate-500 shrink-0" aria-hidden="true" />
                    <span className="font-mono text-sm font-medium text-slate-900" dir="ltr">
                      {d.drive}
                    </span>
                    {isLowSpace && <Badge tone="amber">Low space</Badge>}
                  </div>
                  <div className="flex-1 min-w-[100px] max-w-xs hidden sm:block">
                    <div className="h-2 w-full bg-slate-100 overflow-hidden">
                      <div className="h-full" style={{ width: `${pct}%`, backgroundColor: barColor }} />
                    </div>
                  </div>
                  <div className="flex items-center gap-4 shrink-0 ms-auto">
                    <span className="font-mono text-xs text-slate-600 tabular-nums" dir="ltr">
                      {fmtGB(d.free_gb)} free
                    </span>
                    <ChevronRight
                      className="h-4 w-4 text-slate-400 group-hover:text-slate-700 shrink-0 rtl:rotate-180"
                      aria-hidden="true"
                    />
                  </div>
                </button>
              );
            })}
          </div>
        </section>
      )}

      {/* Collapsible Folder Compression */}
      <div className="t-acc rounded-xl border border-[#E6E4DF] bg-white overflow-hidden" data-open={showCompression}>
        <button
          type="button"
          title={t('mode.lzxSub')}
          aria-controls="quick-compress"
          aria-expanded={showCompression}
          onClick={() => setShowCompression((v) => !v)}
          className="t-acc-head w-full min-h-[44px] flex items-center justify-between gap-3 px-5 py-3.5 text-start hover:bg-slate-50/70 transition cursor-pointer"
        >
          <span className="flex items-center gap-2.5 min-w-0 text-sm font-medium text-slate-900">
            <Archive className="h-4 w-4 text-slate-600 shrink-0" aria-hidden="true" />
            <span>{t('mode.lzxTitle')}</span>
          </span>
          <ChevronDown className="t-acc-chevron size-4 text-slate-500 shrink-0" aria-hidden="true" />
        </button>
        <div
          id="quick-compress"
          aria-hidden={!showCompression}
          className="t-acc-panel"
          ref={(el) => {
            if (el) el.inert = !showCompression;
          }}
        >
          <div className="t-acc-panel-inner">
            <div className="border-t border-[#E6E4DF] px-4">
              <FolderCompressionPanel onToast={onToast} />
            </div>
          </div>
        </div>
      </div>

      {/* What Grew? Snapshot Diff Panel */}
      <WhatGrewPanel
        onInspectPath={onInspectPath}
        onRequestRecycle={onRequestRecycle}
        onTriggerRescan={onTriggerRescan}
        isScanning={isScanning}
        scanTimestamp={bundle.storage?.generated_at}
      />
    </div>
  );
}
