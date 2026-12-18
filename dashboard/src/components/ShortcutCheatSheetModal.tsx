import React, { useRef } from 'react';
import { Keyboard, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { useModalFocusTrap } from './InteractiveModals';

interface ShortcutRow {
  keys: string[];
  label: string;
}

export function ShortcutCheatSheetModal({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const dialogRef = useRef<HTMLDivElement>(null);

  useModalFocusTrap(open, dialogRef, onClose);

  if (!open) return null;

  const groups: { title: string; rows: ShortcutRow[] }[] = [
    {
      title: t('shortcuts.groupGlobal'),
      rows: [
        { keys: ['Ctrl', 'K'], label: t('shortcuts.cmdPalette') },
        { keys: ['?'], label: t('shortcuts.helpSheet') },
      ],
    },
    {
      title: t('shortcuts.groupNavigation'),
      rows: [
        { keys: ['j'], label: t('shortcuts.nextRow') },
        { keys: ['k'], label: t('shortcuts.prevRow') },
        { keys: ['Space'], label: t('shortcuts.toggleRow') },
      ],
    },
    {
      title: t('shortcuts.groupSafety'),
      rows: [{ keys: ['Esc'], label: t('shortcuts.closeDialog') }],
    },
  ];

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/30 backdrop-blur-[2px] p-4"
      onClick={onClose}
      role="dialog"
      aria-modal="true"
      aria-labelledby="shortcut-cheatsheet-title"
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-md rounded-2xl border border-slate-200 bg-white shadow-2xl overflow-hidden"
      >
        <div className="flex items-start justify-between gap-3 px-5 py-4 border-b border-slate-100 bg-[#FAF9F6]">
          <div className="flex items-center gap-2.5 min-w-0">
            <div className="rounded-xl bg-blue-50 p-2 text-blue-600 shrink-0">
              <Keyboard className="h-4 w-4" aria-hidden="true" />
            </div>
            <div className="min-w-0">
              <h2 id="shortcut-cheatsheet-title" className="text-sm font-bold text-slate-900">
                {t('shortcuts.title')}
              </h2>
              <p className="text-[11px] text-slate-600">{t('shortcuts.subtitle')}</p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={t('a11y.closeDialog')}
            className="rounded-xl p-1.5 text-slate-500 hover:bg-slate-200/60 hover:text-slate-700 cursor-pointer shrink-0"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <div className="p-5 space-y-4">
          {groups.map((group) => (
            <section key={group.title} className="space-y-1.5">
              <h3 className="text-[10px] font-bold uppercase tracking-wider text-slate-500">
                {group.title}
              </h3>
              <ul className="divide-y divide-slate-100 rounded-xl border border-slate-200/80 bg-slate-50/40">
                {group.rows.map((row) => (
                  <li key={row.label} className="flex items-center justify-between gap-3 px-3 py-2 text-xs">
                    <span className="text-slate-700">{row.label}</span>
                    <span className="inline-flex items-center gap-1 shrink-0" dir="ltr">
                      {row.keys.map((k, idx) => (
                        <React.Fragment key={k}>
                          {idx > 0 && <span className="text-[10px] text-slate-400">+</span>}
                          <kbd className="rounded-md border border-slate-300 bg-white px-2 py-0.5 font-mono text-[11px] font-semibold text-slate-800 shadow-2xs">
                            {k}
                          </kbd>
                        </React.Fragment>
                      ))}
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          ))}

          <p className="text-[11px] text-slate-500 leading-relaxed">{t('shortcuts.ariaNote')}</p>
        </div>
      </div>
    </div>
  );
}
