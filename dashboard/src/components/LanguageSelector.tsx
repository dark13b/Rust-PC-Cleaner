import React, { useEffect, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { Check, ChevronDown, Globe } from 'lucide-react';
import { SUPPORTED_LANGUAGES, type Lang, useI18n } from '../i18n';
import { playSpellSound } from './DesignSpells';

export function LanguageSelector({
  variant = 'compact',
}: {
  variant?: 'compact' | 'full';
}) {
  const { lang, meta, setLang, t } = useI18n();
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  const handleSelect = (code: Lang) => {
    playSpellSound('click');
    setLang(code);
    setOpen(false);
  };

  return (
    <div ref={containerRef} className={`relative ${variant === 'full' ? 'w-full max-w-xs' : 'inline-block'}`}>
      <button
        type="button"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={t('app.selectLanguage')}
        title={t('app.switchLanguage')}
        onClick={() => {
          playSpellSound('click');
          setOpen((v) => !v);
        }}
        className={`inline-flex items-center justify-between gap-1.5 rounded-xl border border-[#E5E2DC] bg-white text-xs font-semibold text-slate-700 hover:border-blue-300 hover:bg-slate-50 transition cursor-pointer ${
          variant === 'full' ? 'w-full px-3.5 py-2.5' : 'px-2.5 py-2'
        }`}
      >
        <span className="inline-flex items-center gap-1.5 min-w-0">
          <Globe className="h-3.5 w-3.5 text-violet-600 shrink-0" />
          <span className="truncate">{meta.nativeName}</span>
          {variant === 'full' && meta.nativeName !== meta.englishName && (
            <span className="text-[11px] font-normal text-slate-400">({meta.englishName})</span>
          )}
        </span>
        <ChevronDown className={`h-3.5 w-3.5 text-slate-400 shrink-0 transition-transform ${open ? 'rotate-180' : ''}`} />
      </button>

      <AnimatePresence>
        {open && (
          <motion.ul
            role="listbox"
            aria-label={t('app.selectLanguage')}
            initial={{ opacity: 0, y: -6, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: -4, scale: 0.96 }}
            transition={{ duration: 0.14 }}
            className={`absolute z-50 mt-1.5 rounded-2xl border border-slate-200 bg-white p-1.5 shadow-xl ${
              variant === 'full' ? 'inset-x-0' : 'end-0 w-52'
            }`}
          >
            {SUPPORTED_LANGUAGES.map((item) => {
              const selected = item.code === lang;
              return (
                <li key={item.code} role="option" aria-selected={selected}>
                  <button
                    type="button"
                    data-lang={item.code}
                    onClick={() => handleSelect(item.code)}
                    className={`w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-start text-xs transition cursor-pointer ${
                      selected
                        ? 'bg-blue-50 text-blue-700 font-semibold'
                        : 'text-slate-700 hover:bg-slate-50'
                    }`}
                  >
                    <div className="flex flex-col min-w-0">
                      <span className="truncate" dir={item.dir}>
                        {item.nativeName}
                      </span>
                      <span className="text-[10px] font-normal text-slate-400 truncate">
                        {item.englishName}
                        {item.dir === 'rtl' ? ' · RTL' : ''}
                      </span>
                    </div>
                    {selected && <Check className="h-3.5 w-3.5 text-blue-600 shrink-0" />}
                  </button>
                </li>
              );
            })}
          </motion.ul>
        )}
      </AnimatePresence>
    </div>
  );
}
