import React, { useEffect, useRef, useState } from 'react';
import { AnimatePresence, m } from 'framer-motion';
import { ArrowRight, Search } from 'lucide-react';
import { Lang, PageId } from '../types';
import { SUPPORTED_LANGUAGES, getNavGroupLabel, getNavLabel, useI18n } from '../i18n';
import { useModalFocusTrap } from './InteractiveModals';

const ALL_PAGE_IDS: PageId[] = [
  'command', 'cleaners', 'storage', 'files', 'duplicates', 'forgotten', 'projects', 'git',
  'worktrees', 'ai_workspaces', 'applications', 'hardware', 'os_health',
  'performance', 'security', 'cleanup', 'tools', 'history', 'undo', 'settings',
];

const SIMPLE_PAGE_IDS: PageId[] = ['command', 'storage', 'duplicates', 'undo'];

export function CommandPalette({
  open,
  onClose,
  lang,
  advancedMode,
  onToggleAdvancedMode,
  onNavigate,
  onSetLang,
  onRescan,
}: {
  open: boolean;
  onClose: () => void;
  lang: Lang;
  advancedMode: boolean;
  onToggleAdvancedMode: () => void;
  onNavigate: (p: PageId) => void;
  onSetLang: (l: Lang) => void;
  onRescan: (cat: string) => void;
}) {
  const { t, dir } = useI18n();
  const [q, setQ] = useState('');
  const dialogRef = useRef<HTMLDivElement>(null);

  useModalFocusTrap(open, dialogRef, onClose);

  useEffect(() => {
    if (!open) setQ('');
  }, [open]);

  const pageIds = advancedMode ? ALL_PAGE_IDS : SIMPLE_PAGE_IDS;

  const getSimpleOrAdvLabel = (pid: PageId): string => {
    if (!advancedMode) {
      if (pid === 'command') return t('mode.navQuickClean');
      if (pid === 'storage') return t('mode.navDiskMap');
      if (pid === 'duplicates') return t('mode.navDuplicates');
      if (pid === 'undo') return t('mode.navUndoSettings');
    }
    return getNavLabel(lang, pid);
  };

  const actions = [
    {
      id: 'act-mode',
      label: advancedMode ? t('mode.switchToSimple') : t('mode.switchToAdvanced'),
      group: t('spells.paletteGroupQuick'),
      run: onToggleAdvancedMode,
    },
    {
      id: 'act-rescan',
      label: t('spells.paletteRescan'),
      group: t('spells.paletteGroupQuick'),
      run: () => onRescan('storage'),
    },
    ...SUPPORTED_LANGUAGES.filter((l) => l.code !== lang).map((l) => ({
      id: `lang-${l.code}`,
      label: t('spells.paletteSwitchLang', { native: l.nativeName, english: l.englishName }),
      group: t('spells.paletteGroupLang'),
      run: () => onSetLang(l.code),
    })),
    ...pageIds.map((pid) => {
      const activeLabel = getSimpleOrAdvLabel(pid);
      const enLabel = getNavLabel('en', pid);
      return {
        id: `nav-${pid}`,
        label: lang === 'en' ? activeLabel : `${activeLabel} — ${enLabel}`,
        group: getNavGroupLabel(lang, pid),
        run: () => onNavigate(pid),
      };
    }),
  ];

  const filtered = actions.filter((a) => !q.trim() || a.label.toLowerCase().includes(q.toLowerCase()));

  return (
    <AnimatePresence>
      {open && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label={t('app.commandPalette')}
          className="fixed inset-0 z-50 flex items-start justify-center pt-20 px-4"
        >
          <m.div
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            onClick={onClose}
            className="fixed inset-0 bg-slate-900/20 backdrop-blur-xs"
          />
          <m.div
            ref={dialogRef}
            tabIndex={-1}
            initial={{ opacity: 0, scale: 0.95, y: -14 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.96, y: -10 }}
            transition={{ duration: 0.14 }}
            className="relative z-10 w-full max-w-lg rounded-2xl border border-slate-200 bg-white shadow-2xl overflow-hidden"
          >
            <div className="flex items-center gap-2.5 border-b border-slate-100 px-4 py-3">
              <Search className="h-4 w-4 text-blue-500 shrink-0" aria-hidden="true" />
              <input
                autoFocus
                value={q}
                onChange={(e) => setQ(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && filtered[0]) {
                    filtered[0].run();
                    onClose();
                  }
                }}
                placeholder={t('spells.palettePlaceholder')}
                className="flex-1 bg-transparent text-sm text-slate-800 outline-none placeholder:text-slate-400"
              />
              <kbd className="rounded-md bg-slate-100 px-1.5 py-0.5 font-mono text-[10px] text-slate-500">ESC</kbd>
            </div>
            <div className="max-h-80 overflow-y-auto p-2 space-y-0.5">
              {filtered.slice(0, 16).map((item) => (
                <button
                  type="button"
                  key={item.id}
                  onClick={() => {
                    item.run();
                    onClose();
                  }}
                  className="w-full flex items-center justify-between rounded-xl px-3 py-2 text-start text-xs text-slate-700 hover:bg-blue-50 transition-colors cursor-pointer"
                  style={{ direction: dir }}
                >
                  <span className="font-medium truncate">{item.label}</span>
                  <span className="flex items-center gap-1 text-[10px] text-slate-400 shrink-0">
                    {item.group} <ArrowRight className="h-3 w-3 rtl:rotate-180" aria-hidden="true" />
                  </span>
                </button>
              ))}
            </div>
          </m.div>
        </div>
      )}
    </AnimatePresence>
  );
}
