import React from 'react';
import { usePopup } from './usePopup';
import { Transition } from './Transition';
import { Check, ChevronDown, Globe } from 'lucide-react';
import { SUPPORTED_LANGUAGES, type Lang, useI18n } from '../i18n';

export function LanguageSelector({
  variant = 'compact',
  onSelectLang,
}: {
  variant?: 'compact' | 'full';
  onSelectLang?: (next: Lang) => void;
}) {
  const { lang, meta, setLang, t, dir } = useI18n();
  const { open, close, id, wrapper, button } = usePopup();

  const handleSelect = (code: Lang) => {
    (onSelectLang ?? setLang)(code);
    close();
  };

  return (
    <div {...wrapper} className={`relative ${variant === 'full' ? 'w-full max-w-xs' : 'inline-block'}`}>
      <button
        type="button"
        aria-haspopup="listbox"
        {...button}
        aria-label={t('app.selectLanguage')}
        title={t('app.switchLanguage')}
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

      <Transition show={open} duration="--dropdown-close-dur">
        {state => (
          <ul
            data-origin={dir === 'rtl' ? 'top-left' : 'top-right'}
            id={id} role="listbox"
            aria-label={t('app.selectLanguage')}
            className={`t-dropdown ${state} absolute z-50 mt-1.5 rounded-2xl border border-slate-200 bg-white p-1.5 shadow-xl ${
              variant === 'full' ? 'inset-x-0' : 'end-0 w-52'
            }`}
          >
            {SUPPORTED_LANGUAGES.map((item) => {
              const selected = item.code === lang;
              return (
                <li key={item.code} role="none">
                  <button
                    type="button"
                    role="option" aria-selected={selected} tabIndex={-1}
                    data-lang={item.code}
                    onClick={() => handleSelect(item.code)}
                    className={`w-full flex items-center justify-between gap-2 rounded-xl px-3 py-2 text-start text-xs transition cursor-pointer ${
                      selected
                        ? 'bg-blue-50 text-blue-700 font-semibold'
                        : 'text-slate-700 hover:bg-slate-50'
                    }`}
                  >
                    <div className="flex flex-col min-w-0">
                      <span lang={item.code} className="truncate" dir={item.dir}>
                        {item.nativeName}
                      </span>
                      <span className="text-xs font-normal text-slate-500 truncate">
                        {item.englishName}
                        {item.dir === 'rtl' ? ' (RTL)' : ''}
                      </span>
                    </div>
                    {selected && <Check className="h-3.5 w-3.5 text-blue-600 shrink-0" />}
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </Transition>
    </div>
  );
}
