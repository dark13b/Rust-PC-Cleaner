import { Transition } from './Transition';
import React, { useState } from 'react';
import { usePopup } from './usePopup';
import { useSafeTriangle } from '../hooks/useSafeTriangle';
import { Loader2, ChevronDown, Download, FileSpreadsheet, FileText, Printer } from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { AtlasBundle, AtlasSettings, PageId } from '../types';
import { ReportFormat, exportPageReport } from '../utils/pageReport';

interface PageExportMenuProps {
  page: PageId;
  title: string;
  bundle: AtlasBundle | null;
  settings?: AtlasSettings;
  onToast?: (msg: string, tone?: 'success' | 'error' | 'info') => void;
}

export function PageExportMenu({
  page,
  title,
  bundle,
  settings,
  onToast,
}: PageExportMenuProps) {
  const { lang, t, dir } = useI18n();
  const { open, close, id, wrapper, button } = usePopup();
  const safeTri = useSafeTriangle({ open, onClose: close, rtl: dir === 'rtl' });
  const [busy, setBusy] = useState(false);

  const handleExport = async (format: ReportFormat) => {
    if (!bundle || busy) return;
    close();
    setBusy(true);
    try {
      let journalSessions: any[] | undefined;
      if (page === 'undo') {
        const res = await apiFetch('/api/history');
        if (!res.ok) throw new Error();
        const data = await res.json();
        if (!Array.isArray(data?.sessions)) throw new Error();
        journalSessions = data.sessions;
      }
      exportPageReport(page, format, bundle, {
        title,
        lang,
        settings,
        journalSessions,
      });
      const key =
        format === 'pdf'
          ? 'export.toastPdf'
          : format === 'csv'
          ? 'export.toastCsv'
          : 'export.toastMd';
      onToast?.(t(key, { title }), format === 'pdf' ? 'info' : 'success');
    } catch {
      onToast?.(t('app.reportFailed'), 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div {...wrapper} className="relative">
      <button
        type="button"
        disabled={!bundle} aria-disabled={busy || !bundle} aria-busy={busy}
        aria-haspopup="menu"
        {...button}
        onPointerEnter={safeTri.recordAnchor}
        onPointerLeave={safeTri.handleLeaveToPanel}
        aria-label={t(busy ? 'app.saving' : 'export.buttonLabel')}
        className="inline-flex items-center gap-1.5 rounded-xl border border-[#E5E2DC] bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:border-blue-300 hover:text-blue-600 disabled:opacity-50 cursor-pointer min-h-[38px]"
      >
        {busy ? <Loader2 className="size-4 animate-spin" aria-hidden="true" /> : <Download className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />}
        <span className="hidden sm:inline">{t('export.buttonLabel')}</span>
        <ChevronDown className="h-3.5 w-3.5 text-slate-500" aria-hidden="true" />
      </button>

      <Transition show={open} duration="--dropdown-close-dur">
        {state => (
        <div
          ref={(node) => {
            safeTri.panelRef.current = node;
          }}
          onPointerEnter={safeTri.handlePanelEnter}
          data-origin={dir === 'rtl' ? 'top-left' : 'top-right'}
          id={id} role="menu"
          aria-label={t('export.menuLabel')}
          className={'t-dropdown atlas-menu-surface atlas-scroll-pane absolute end-0 mt-1.5 w-56 border border-[#E5E2DC] bg-white shadow-xl z-50 ' + state}
        >
          <div className="px-2.5 py-1.5 text-[11px] font-semibold text-slate-600 border-b border-slate-100 mb-1 truncate">
            {t('export.sectionHeader', { title })}
          </div>
          <button
            type="button"
            role="menuitem" tabIndex={-1}
            onClick={() => handleExport('pdf')}
            className="atlas-menu-item w-full flex items-center gap-2.5 px-2.5 py-2 text-start text-xs font-medium text-slate-800 hover:bg-blue-50 hover:text-blue-700 cursor-pointer"
          >
            <Printer className="h-4 w-4 text-rose-600 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <div className="font-semibold">{t('export.pdfTitle')}</div>
              <div className="text-[11px] text-slate-600">{t('export.pdfSub')}</div>
            </div>
          </button>
          <button
            type="button"
            role="menuitem" tabIndex={-1}
            onClick={() => handleExport('csv')}
            className="atlas-menu-item w-full flex items-center gap-2.5 px-2.5 py-2 text-start text-xs font-medium text-slate-800 hover:bg-blue-50 hover:text-blue-700 cursor-pointer"
          >
            <FileSpreadsheet className="h-4 w-4 text-emerald-600 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <div className="font-semibold">{t('export.csvTitle')}</div>
              <div className="text-[11px] text-slate-600">{t('export.csvSub')}</div>
            </div>
          </button>
          <button
            type="button"
            role="menuitem" tabIndex={-1}
            onClick={() => handleExport('md')}
            className="atlas-menu-item w-full flex items-center gap-2.5 px-2.5 py-2 text-start text-xs font-medium text-slate-800 hover:bg-blue-50 hover:text-blue-700 cursor-pointer"
          >
            <FileText className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <div className="font-semibold">{t('export.mdTitle')}</div>
              <div className="text-[11px] text-slate-600">{t('export.mdSub')}</div>
            </div>
          </button>
        </div>
        )}
      </Transition>
    </div>
  );
}
