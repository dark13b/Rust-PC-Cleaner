import React, { useEffect, useRef, useState } from 'react';
import { ChevronDown, Download, FileSpreadsheet, FileText, Printer } from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { AtlasBundle, AtlasSettings, PageId } from '../types';
import { ReportFormat, exportPageReport } from '../utils/pageReport';

interface PageExportMenuProps {
  page: PageId;
  title: string;
  bundle: AtlasBundle | null;
  settings?: AtlasSettings;
  onToast?: (msg: string) => void;
}

export function PageExportMenu({
  page,
  title,
  bundle,
  settings,
  onToast,
}: PageExportMenuProps) {
  const { lang, t } = useI18n();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const wrapRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const handleExport = async (format: ReportFormat) => {
    if (!bundle || busy) return;
    setOpen(false);
    setBusy(true);
    try {
      let journalSessions: any[] | undefined;
      if (page === 'undo') {
        try {
          const res = await apiFetch('/api/history');
          if (res.ok) {
            const data = await res.json();
            journalSessions = Array.isArray(data?.sessions) ? data.sessions : [];
          }
        } catch {
          journalSessions = [];
        }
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
      onToast?.(t(key, { title }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div ref={wrapRef} className="relative">
      <button
        type="button"
        disabled={!bundle || busy}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={t('export.buttonLabel')}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex items-center gap-1.5 rounded-xl border border-[#E5E2DC] bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:border-blue-300 hover:text-blue-600 disabled:opacity-50 cursor-pointer min-h-[38px]"
      >
        <Download className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />
        <span className="hidden sm:inline">{t('export.buttonLabel')}</span>
        <ChevronDown className="h-3.5 w-3.5 text-slate-500" aria-hidden="true" />
      </button>

      {open && (
        <div
          role="menu"
          aria-label={t('export.menuLabel')}
          className="absolute end-0 mt-1.5 w-56 rounded-2xl border border-[#E5E2DC] bg-white shadow-xl p-1.5 z-50"
        >
          <div className="px-2.5 py-1.5 text-[11px] font-semibold text-slate-600 border-b border-slate-100 mb-1 truncate">
            {t('export.sectionHeader', { title })}
          </div>
          <button
            type="button"
            role="menuitem"
            onClick={() => handleExport('pdf')}
            className="w-full flex items-center gap-2.5 rounded-xl px-2.5 py-2 text-start text-xs font-medium text-slate-800 hover:bg-blue-50 hover:text-blue-700 cursor-pointer"
          >
            <Printer className="h-4 w-4 text-rose-600 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <div className="font-semibold">{t('export.pdfTitle')}</div>
              <div className="text-[11px] text-slate-600">{t('export.pdfSub')}</div>
            </div>
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => handleExport('csv')}
            className="w-full flex items-center gap-2.5 rounded-xl px-2.5 py-2 text-start text-xs font-medium text-slate-800 hover:bg-blue-50 hover:text-blue-700 cursor-pointer"
          >
            <FileSpreadsheet className="h-4 w-4 text-emerald-600 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <div className="font-semibold">{t('export.csvTitle')}</div>
              <div className="text-[11px] text-slate-600">{t('export.csvSub')}</div>
            </div>
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => handleExport('md')}
            className="w-full flex items-center gap-2.5 rounded-xl px-2.5 py-2 text-start text-xs font-medium text-slate-800 hover:bg-blue-50 hover:text-blue-700 cursor-pointer"
          >
            <FileText className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <div className="font-semibold">{t('export.mdTitle')}</div>
              <div className="text-[11px] text-slate-600">{t('export.mdSub')}</div>
            </div>
          </button>
        </div>
      )}
    </div>
  );
}
