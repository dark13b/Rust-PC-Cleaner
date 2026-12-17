import React, { useState } from 'react';
import { Archive, ChevronDown, ChevronRight, RefreshCw, Sparkles } from 'lucide-react';
import { AtlasBundle, AtlasSettings, PageId } from '../types';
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
  onRefreshBundle,
  scanStatus,
  onToast,
}: {
  bundle: AtlasBundle;
  onNavigate: (p: PageId) => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
  onTriggerRescan?: (cat: string) => void;
  onRefreshBundle?: () => void;
  scanStatus?: any;
  settings?: AtlasSettings;
  onToast?: (msg: string) => void;
}) {
  const { t } = useI18n();
  const [showCompression, setShowCompression] = useState(false);

  const sum = bundle.summary || {};
  const drives = bundle.storage?.drives || [];
  const isFirstRun = (bundle.storage?.summary?.total_files_inspected || 0) === 0;
  const isScanning = !!scanStatus?.running;
  const latestScanLog = scanStatus?.log_tail?.[scanStatus.log_tail.length - 1];

  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={bundle.storage?.generated_at || sum.generated_at}
        note={[sum.machine_name || 'PC', sum.machine_model, sum.os_caption].filter(Boolean).join(' · ')}
      />

      {isFirstRun && (
        <div className="rounded-2xl border border-blue-200/90 bg-gradient-to-br from-blue-600 via-indigo-600 to-violet-600 p-5 sm:p-6 text-white shadow-md">
          <div className="flex flex-col lg:flex-row lg:items-center lg:justify-between gap-4">
            <div className="space-y-1.5 max-w-2xl">
              <div className="inline-flex items-center gap-1.5 rounded-full bg-white/15 px-3 py-0.5 text-[11px] font-semibold">
                <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('command.firstRunBadge')}</span>
              </div>
              <h2 className="text-lg sm:text-xl font-extrabold tracking-tight">{t('command.firstRunTitle')}</h2>
              <p className="text-xs sm:text-sm text-blue-50/90 leading-relaxed">{t('command.firstRunSubtitle')}</p>
            </div>
            <div className="flex flex-col items-stretch sm:items-end gap-2 shrink-0">
              <button
                type="button"
                disabled={isScanning || !onTriggerRescan}
                onClick={() => onTriggerRescan?.('storage')}
                className="inline-flex items-center justify-center gap-2 rounded-xl bg-white px-5 py-3 text-xs sm:text-sm font-bold text-blue-700 shadow-sm hover:bg-blue-50 disabled:opacity-75 transition cursor-pointer"
              >
                <RefreshCw className={`h-4 w-4 ${isScanning ? 'animate-spin' : ''}`} aria-hidden="true" />
                <span>{isScanning ? t('command.firstRunScanning') : t('command.firstRunCta')}</span>
              </button>
              {isScanning && (
                <div className="rounded-xl bg-white/15 px-3 py-1.5 text-[11px] font-mono text-blue-50 max-w-xs truncate" dir="ltr">
                  {latestScanLog || t('command.runningScanFallback', { category: scanStatus?.category || 'storage' })}
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Static Drive Capacity Strip */}
      {drives.length > 0 && (
        <BentoCard
          title={t('command.drivesTitle')}
          subtitle={t('mode.driveStripSub')}
        >
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-3">
            {drives.map((d: any) => (
              <DriveUsageCard
                key={d.drive}
                drive={d}
                compact
                onClick={() => onNavigate('storage')}
              />
            ))}
          </div>
        </BentoCard>
      )}

      {/* 1-Click Safe Cleanup Hero */}
      <CleanersPanel onRefreshBundle={onRefreshBundle} onToast={onToast} />

      {/* Collapsible NTFS LZX Compression */}
      <div className="rounded-2xl border border-[#ECEAE4] bg-white overflow-hidden">
        <button
          type="button"
          aria-expanded={showCompression}
          onClick={() => setShowCompression((v) => !v)}
          className="w-full flex items-center justify-between gap-3 px-5 py-3.5 text-start hover:bg-slate-50/70 transition cursor-pointer"
        >
          <div className="flex items-center gap-2.5 min-w-0">
            <Archive className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <div className="text-sm font-semibold text-slate-900">{t('mode.lzxTitle')}</div>
              <div className="text-xs text-slate-500 truncate">{t('mode.lzxSub')}</div>
            </div>
          </div>
          {showCompression ? (
            <ChevronDown className="h-4 w-4 text-slate-400 shrink-0" aria-hidden="true" />
          ) : (
            <ChevronRight className="h-4 w-4 text-slate-400 shrink-0 rtl:rotate-180" aria-hidden="true" />
          )}
        </button>
        {showCompression && (
          <div className="border-t border-slate-100 p-4">
            <FolderCompressionPanel onToast={onToast} />
          </div>
        )}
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
  );
}
