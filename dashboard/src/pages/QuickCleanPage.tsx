import React, { useRef, useState } from 'react';
import {
  Archive, ArrowRight, CheckCircle2, ChevronDown, ChevronRight,
  RefreshCw, RotateCcw, ShieldCheck, Sparkles, Square,
} from 'lucide-react';
import { AllCleanersReport, CommonProps, fmtGB, isExecutableCleanerItem } from '../types';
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
  onToast,
}: CommonProps) {
  const { t } = useI18n();
  const [showCompression, setShowCompression] = useState(false);
  const [cleanersReport, setCleanersReport] = useState<AllCleanersReport | null>(null);
  const [previewTrigger, setPreviewTrigger] = useState(0);
  const cleanersSectionRef = useRef<HTMLDivElement | null>(null);

  const sum = bundle.summary || {};
  const drives = bundle.storage?.drives || [];
  const isFirstRun = (bundle.storage?.summary?.total_files_inspected || 0) === 0;
  const isScanning = !!scanStatus?.running;
  const latestScanLog = scanStatus?.log_tail?.[scanStatus.log_tail.length - 1];

  const liveSafeBytes = cleanersReport?.reports.flatMap((report) => report.items || []).reduce(
    (bytes, item) => item.risk === 'safe' && item.preselected && isExecutableCleanerItem(item)
      ? bytes + item.size_bytes
      : bytes,
    0,
  );
  const bundleSafeGb = Number(
    bundle.cleanup_plan?.totals?.safe_gb ?? sum.kpis?.low_risk_recoverable_gb ?? 0
  );
  const safeReclaimGb = liveSafeBytes === undefined ? bundleSafeGb : liveSafeBytes / 1_073_741_824;
  const hasSafeJunk = !isFirstRun && safeReclaimGb > 0.001;

  const handlePrimaryHeroAction = () => {
    if (isFirstRun || !hasSafeJunk) {
      onTriggerRescan?.('storage');
      return;
    }
    cleanersSectionRef.current?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
    setPreviewTrigger((n) => n + 1);
  };

  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={bundle.storage?.generated_at || sum.generated_at}
        note={[sum.machine_name || 'PC', sum.machine_model, sum.os_caption].filter(Boolean).join(' · ')}
      />

      {/* Monkey-Brain 1-Click Safe Clean Hero */}
      <section
        aria-label={t('quickClean.heroBadge')}
        className="rounded-3xl border border-blue-200/90 bg-gradient-to-br from-blue-600 via-indigo-600 to-violet-600 p-6 sm:p-7 text-white shadow-md"
      >
        <div className="flex flex-col lg:flex-row lg:items-center lg:justify-between gap-6">
          <div className="space-y-3 max-w-2xl">
            <div className="inline-flex items-center gap-1.5 rounded-full bg-white/15 px-3 py-1 text-xs font-semibold">
              <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('quickClean.heroBadge')}</span>
            </div>

            <div className="space-y-1">
              {hasSafeJunk && (
                <div className="text-4xl sm:text-5xl font-black tracking-tight leading-none" dir="ltr">
                  {fmtGB(safeReclaimGb)}
                </div>
              )}
              <h2 className="text-xl sm:text-2xl font-extrabold tracking-tight">
                {isFirstRun
                  ? t('quickClean.heroHeadlineFirstRun')
                  : hasSafeJunk
                  ? t('quickClean.heroHeadlineReclaim', { size: fmtGB(safeReclaimGb) })
                  : t('quickClean.heroHeadlineClean')}
              </h2>
            </div>

            {/* 3-Step Visual Strip */}
            <ol className="flex flex-wrap items-center gap-2 pt-1 text-xs font-semibold text-white">
              <li className="inline-flex items-center gap-1.5 rounded-full bg-white/15 px-3 py-1.5">
                <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('quickClean.step1')}</span>
              </li>
              <li aria-hidden="true" className="text-blue-200">
                <ArrowRight className="h-3.5 w-3.5 rtl:rotate-180" />
              </li>
              <li className="inline-flex items-center gap-1.5 rounded-full bg-white/15 px-3 py-1.5">
                <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('quickClean.step2')}</span>
              </li>
              <li aria-hidden="true" className="text-blue-200">
                <ArrowRight className="h-3.5 w-3.5 rtl:rotate-180" />
              </li>
              <li className="inline-flex items-center gap-1.5 rounded-full bg-white/15 px-3 py-1.5">
                <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('quickClean.step3')}</span>
              </li>
            </ol>

            {/* Plain Reassurance Line */}
            <p className="flex items-start gap-2 text-xs sm:text-sm text-blue-50 leading-relaxed">
              <CheckCircle2 className="h-4 w-4 shrink-0 mt-0.5 text-emerald-200" aria-hidden="true" />
              <span>{t('quickClean.heroReassurance')}</span>
            </p>
          </div>

          <div className="flex flex-col items-stretch sm:items-end gap-2.5 shrink-0">
            <button
              type="button"
              disabled={isScanning || ((isFirstRun || !hasSafeJunk) && !onTriggerRescan)}
              onClick={handlePrimaryHeroAction}
              className="inline-flex min-h-[48px] items-center justify-center gap-2.5 rounded-2xl bg-white px-7 py-3.5 text-sm sm:text-base font-extrabold text-blue-700 shadow-sm hover:bg-blue-50 disabled:opacity-75 transition cursor-pointer"
            >
              {isScanning ? (
                <RefreshCw className="h-5 w-5 animate-spin" aria-hidden="true" />
              ) : hasSafeJunk ? (
                <ShieldCheck className="h-5 w-5" aria-hidden="true" />
              ) : (
                <RefreshCw className="h-5 w-5" aria-hidden="true" />
              )}
              <span>
                {isScanning
                  ? t('quickClean.ctaScanning')
                  : isFirstRun
                  ? t('quickClean.ctaScan')
                  : hasSafeJunk
                  ? t('quickClean.ctaCleanNow', { size: fmtGB(safeReclaimGb) })
                  : t('quickClean.ctaRescan')}
              </span>
            </button>
            {isScanning && (
              <div className="flex flex-wrap items-center justify-end gap-2">
                <div className="rounded-xl bg-white/15 px-3 py-1.5 text-[11px] font-mono text-blue-50 max-w-xs truncate" dir="ltr">
                  {latestScanLog || t('command.runningScanFallback', { category: scanStatus?.category || 'storage' })}
                </div>
                {onCancelRescan && (
                  <button
                    type="button"
                    onClick={onCancelRescan}
                    className="inline-flex items-center gap-1 rounded-xl border border-white/30 bg-white/15 px-3 py-1.5 text-xs font-semibold text-white hover:bg-white/25 cursor-pointer"
                  >
                    <Square className="h-3 w-3 fill-current" aria-hidden="true" />
                    {t('app.cancelScan')}
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
      </section>

      {/* Safe Junk Cleaners Panel */}
      <div id="safe-cleaners-section" ref={cleanersSectionRef}>
        <CleanersPanel
          simpleMode
          onRefreshBundle={onRefreshBundle}
          onToast={onToast}
          onReportChange={setCleanersReport}
          previewTrigger={previewTrigger}
        />
      </div>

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
                onClick={() => {
                  if (onFocusStoragePath && d.drive) {
                    onFocusStoragePath(String(d.drive));
                  } else {
                    onNavigate('storage');
                  }
                }}
              />
            ))}
          </div>
        </BentoCard>
      )}

      {/* Collapsible Plain-Language Folder Compression */}
      <div className="rounded-2xl border border-[#ECEAE4] bg-white overflow-hidden">
        <button
          type="button"
          aria-expanded={showCompression}
          onClick={() => setShowCompression((v) => !v)}
          className="w-full min-h-[44px] flex items-center justify-between gap-3 px-5 py-3.5 text-start hover:bg-slate-50/70 transition cursor-pointer"
        >
          <div className="flex items-center gap-2.5 min-w-0">
            <Archive className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <div className="text-sm font-semibold text-slate-900">{t('mode.lzxTitle')}</div>
              <div className="text-xs text-slate-600 truncate">{t('mode.lzxSub')}</div>
            </div>
          </div>
          {showCompression ? (
            <ChevronDown className="h-4 w-4 text-slate-600 shrink-0" aria-hidden="true" />
          ) : (
            <ChevronRight className="h-4 w-4 text-slate-600 shrink-0 rtl:rotate-180" aria-hidden="true" />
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
