import React, { useState } from 'react';
import { Archive, ChevronDown } from 'lucide-react';
import { CommonProps } from '../types';
import { useI18n } from '../i18n';
import { BentoCard, FreshnessBar } from '../components/UiPrimitives';
import { DriveUsageCard } from '../components/DriveUsageCard';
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
  const sum = bundle.summary || {};
  const drives = bundle.storage?.drives || [];
  const isFirstRun = (bundle.storage?.summary?.total_files_inspected || 0) === 0;
  const isScanning = !!scanStatus?.running;

  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={bundle.storage?.generated_at || sum.generated_at}
        note={[sum.machine_name || 'PC', sum.machine_model, sum.os_caption].filter(Boolean).join(' · ')}
      />

      {isScanning && (
        <div className="notice flex-wrap">
          <span role="status" className="min-w-0 flex-1 break-all" dir="auto">
            {scanStatus?.log_tail?.at(-1) || t('command.runningScanFallback', { category: scanStatus?.category || 'storage' })}
          </span>
          {onCancelRescan && (
            <button type="button" className="min-h-10 rounded-lg border px-3 text-sm font-semibold" onClick={onCancelRescan}>
              {t('app.cancelScan')}
            </button>
          )}
        </div>
      )}

      <div className="quick-layout">
        <CleanersPanel
          simpleMode
          initialSettings={settings}
          onSaveSettings={onSaveSettings}
          firstRun={isFirstRun}
          scanning={isScanning}
          onScan={() => onTriggerRescan?.('storage')}
          onRefreshBundle={onRefreshBundle}
          onToast={onToast}
        />
        <div className="quick-side space-y-5 min-w-0">
          {drives.length > 0 && (
            <BentoCard
              title={t('command.drivesTitle')}
              subtitle={t('mode.driveStripSub')}
            >
              <div className="grid gap-3">
                {drives.map((d: any) => (
                  <DriveUsageCard
                    key={d.drive}
                    drive={d}
                    compact
                    onClick={() => onFocusStoragePath && d.drive
                      ? onFocusStoragePath(String(d.drive))
                      : onNavigate('storage', d.drive)}
                  />
                ))}
              </div>
            </BentoCard>
          )}

          {/* Collapsible Plain-Language Folder Compression */}
          <div className="t-acc bento-card overflow-hidden" data-open={showCompression}>
            <button
              type="button"
              aria-controls="quick-compress" aria-expanded={showCompression}
              onClick={() => setShowCompression((v) => !v)}
              className="t-acc-head w-full min-h-[44px] flex items-center justify-between gap-3 px-5 py-3.5 text-start hover:bg-slate-50/70 transition cursor-pointer"
            >
              <div className="flex items-center gap-2.5 min-w-0">
                <Archive className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
                <div className="min-w-0">
                  <div className="text-sm font-semibold text-slate-900">{t('mode.lzxTitle')}</div>
                  <div className="text-xs text-slate-600">{t('mode.lzxSub')}</div>
                </div>
              </div>
              <ChevronDown className="t-acc-chevron size-4 text-slate-600 shrink-0" aria-hidden="true" />
            </button>
            <div id="quick-compress" aria-hidden={!showCompression} className="t-acc-panel"
              ref={el => { if (el) el.inert = !showCompression; }}>
              <div className="t-acc-panel-inner">
                <div className="border-t border-slate-100 px-4"><FolderCompressionPanel onToast={onToast} /></div>
              </div>
            </div>
          </div>

          {/* Compact What Grew? Panel */}
          <WhatGrewPanel
            onInspectPath={onInspectPath}
            onRequestRecycle={onRequestRecycle}
            onTriggerRescan={onTriggerRescan}
            isScanning={isScanning}
            scanTimestamp={bundle.storage?.generated_at}
          />
        </div>
      </div>
    </div>
  );
}
