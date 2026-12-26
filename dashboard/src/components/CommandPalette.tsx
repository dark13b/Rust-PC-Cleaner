import React, { useEffect, useRef, useState } from 'react';
import { Transition } from './Transition';
import { ArrowRight, Search, X } from 'lucide-react';
import { useModalFocusTrap } from './InteractiveModals';
import { Lang, PageId } from '../types';
import { SUPPORTED_LANGUAGES, getNavGroupLabel, getNavLabel, useI18n } from '../i18n';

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

  const dialog = useRef<HTMLDivElement>(null);
  useModalFocusTrap(open, dialog, onClose);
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
    ...SUPPORTED_LANGUAGES.filter((l) => l.code !== lang).map((l) => ({
      id: `lang-${l.code}`,
      label: t('spells.paletteSwitchLang', { native: l.nativeName, english: l.englishName }),
      group: t('spells.paletteGroupLang'),
      run: () => onSetLang(l.code),
    })),
  ];

  const filtered = actions.filter((a) => !q.trim() || a.label.toLowerCase().includes(q.trim().toLowerCase()));

  const onResultKey = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.nativeEvent.isComposing || !['ArrowUp', 'ArrowDown'].includes(e.key)) return;
    const buttons = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[data-command]'));
    if (!buttons.length) return;
    e.preventDefault();
    const index = buttons.findIndex(button => button === document.activeElement);
    const next = index + (e.key === 'ArrowDown' ? 1 : -1);
    if (index < 0 && next < 0) buttons[buttons.length - 1].focus();
    else (buttons[next] ?? e.currentTarget.querySelector('input'))?.focus();
  };

  return (
    <Transition show={open} duration="--modal-close-dur">
      {state => (
        <div
          ref={dialog}
          onKeyDown={onResultKey}
          role="dialog"
          aria-modal="true"
          aria-label={t('app.commandPalette')}
          className={'atlas-scrim fixed inset-0 z-50 flex items-start justify-center pt-[min(10dvh,5rem)] px-4 ' + state}
        >
          <div
            onClick={onClose}
            className="fixed inset-0 bg-slate-900/20 backdrop-blur-xs"
          />
          <div
            className={'t-modal relative z-10 w-full max-w-lg rounded-2xl border border-slate-200 bg-white shadow-2xl overflow-hidden ' + state}
          >
            <div className="flex items-center gap-2.5 border-b border-slate-100 px-4 py-3">
              <Search className="h-4 w-4 text-blue-500 shrink-0" aria-hidden="true" />
              <input
                aria-label={t('app.commandPalette')}
                value={q}
                onChange={(e) => setQ(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && !e.nativeEvent.isComposing && q.trim() && filtered[0]) {
                    filtered[0].run();
                    onClose();
                  }
                }}
                placeholder={t('spells.palettePlaceholder')}
                className="flex-1 min-w-0 rounded-lg bg-transparent px-1.5 py-1 text-sm text-slate-800 placeholder:text-slate-400 focus-visible:ring-2 focus-visible:ring-blue-600"
              />
              <button type="button" onClick={onClose} aria-label={t('a11y.closeDialog')} className="grid place-items-center size-9 rounded-lg hover:bg-slate-100"><X className="size-4" aria-hidden="true" /></button>
            </div>
            <div className="atlas-scroll-pane max-h-[min(25rem,65dvh)] overflow-y-auto p-2 space-y-0.5">
              {!filtered.length && <p role="status" className="p-4 text-sm text-slate-600">{t('app.noCommands')}</p>}
              {filtered.map((item) => (
                <button
                  type="button"
                  data-command
                  key={item.id}
                  onClick={() => {
                    item.run();
                    onClose();
                  }}
                  className="w-full min-h-11 flex flex-wrap gap-x-3 items-center justify-between rounded-lg px-3 py-2 text-start text-sm text-slate-700 hover:bg-blue-50 transition-colors cursor-pointer"
                  style={{ direction: dir }}
                >
                  <span className="font-medium">{item.label}</span>
                  <span className="flex items-center gap-1 text-xs text-slate-500">
                    {item.group} <ArrowRight className="h-3 w-3 rtl:rotate-180" aria-hidden="true" />
                  </span>
                </button>
              ))}
            </div>
          </div>
        </div>
      )}
    </Transition>
  );
}
