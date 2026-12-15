import React, { createContext, useContext, useEffect, useMemo, useState } from 'react';
import type { PageId } from './types';
import { en, type TranslationDict, type TranslationKey as BaseTranslationKey } from './locales/en';
import { ar } from './locales/ar';
import { de } from './locales/de';
import { es } from './locales/es';
import { zh } from './locales/zh';
import { tr } from './locales/tr';
import { ja } from './locales/ja';
import { ko } from './locales/ko';

const UNDO_STRINGS_EN = {
  'nav.undo': 'History & Undo',
  'undo.title': 'Operations Journal & Undo',
  'undo.subtitle': 'Append-only log of executed cleanup actions. Restore recycled items safely without overwriting existing files.',
  'undo.refresh': 'Refresh history',
  'undo.refreshing': 'Refreshing...',
  'undo.loadError': 'Could not load operations history',
  'undo.retry': 'Retry',
  'undo.emptyTitle': 'No cleanup operations recorded yet',
  'undo.emptyDesc': 'Every cleanup action you execute is appended to the local operations journal so recycled files can be restored here.',
  'undo.sessionsCount': '{count} session(s)',
  'undo.itemsCount': '{count} item(s)',
  'undo.restorableBadge': '{count} restorable',
  'undo.restoredBadge': '{count} restored',
  'undo.failedBadge': '{count} failed',
  'undo.restoreSession': 'Restore session',
  'undo.restoring': 'Restoring...',
  'undo.restoreItem': 'Restore',
  'undo.restoreItemAria': 'Restore {name} from Recycle Bin',
  'undo.restoreSessionAria': 'Restore all restorable items from session {id}',
  'undo.expandSessionAria': 'Toggle details for session {id}',
  'undo.alreadyRestored': 'Restored',
  'undo.restoredTo': 'Restored to:',
  'undo.renamedNotice': 'Renamed to avoid overwrite:',
  'undo.notRestorable': 'Not restorable',
  'undo.colPath': 'Original Path',
  'undo.colAction': 'Action',
  'undo.colSize': 'Size',
  'undo.colStatus': 'Status',
  'undo.colRestore': 'Undo',
  'undo.statusOk': 'Recycled',
  'undo.statusBlocked': 'Blocked',
  'undo.statusError': 'Failed',
  'undo.statusRestored': 'Restored',
  'undo.resultSuccess': 'Restored {restored} of {requested} item(s) safely.',
  'undo.resultPartial': 'Restored {restored} of {requested} item(s); {failed} could not be restored.',
  'undo.resultFailed': 'Restore failed: {error}',
  'undo.cmdBarTitle': 'Last cleanup can be undone',
  'undo.cmdBarMeta': '{count} recycled item(s) ({size}) ready to restore without overwriting existing files.',
  'undo.cmdUndoBtn': 'Undo last cleanup',
  'undo.cmdViewHistory': 'History & Undo',
  'undo.planLabel': 'Plan',
} as const;

const UNDO_STRINGS_AR: Record<keyof typeof UNDO_STRINGS_EN, string> = {
  'nav.undo': 'السجل والتراجع',
  'undo.title': 'سجل العمليات والتراجع',
  'undo.subtitle': 'سجل إلحاقي فقط لعمليات التنظيف المنفّذة. استعد العناصر المحذوفة إلى سلة المحذوفات بأمان دون استبدال الملفات الموجودة.',
  'undo.refresh': 'تحديث السجل',
  'undo.refreshing': 'جارٍ التحديث...',
  'undo.loadError': 'تعذّر تحميل سجل العمليات',
  'undo.retry': 'إعادة المحاولة',
  'undo.emptyTitle': 'لا توجد عمليات تنظيف مسجّلة بعد',
  'undo.emptyDesc': 'يتم تسجيل كل عملية تنظيف تنفّذها في سجل العمليات المحلي حتى تتمكن من استعادة الملفات من سلة المحذوفات هنا.',
  'undo.sessionsCount': '{count} جلسة',
  'undo.itemsCount': '{count} عنصر',
  'undo.restorableBadge': '{count} قابل للاستعادة',
  'undo.restoredBadge': 'تمت استعادة {count}',
  'undo.failedBadge': '{count} فشل',
  'undo.restoreSession': 'استعادة الجلسة',
  'undo.restoring': 'جارٍ الاستعادة...',
  'undo.restoreItem': 'استعادة',
  'undo.restoreItemAria': 'استعادة {name} من سلة المحذوفات',
  'undo.restoreSessionAria': 'استعادة جميع العناصر القابلة للاستعادة من الجلسة {id}',
  'undo.expandSessionAria': 'عرض أو إخفاء تفاصيل الجلسة {id}',
  'undo.alreadyRestored': 'تمت الاستعادة',
  'undo.restoredTo': 'تمت الاستعادة إلى:',
  'undo.renamedNotice': 'أُعيدت التسمية لتجنب الاستبدال:',
  'undo.notRestorable': 'غير قابل للاستعادة',
  'undo.colPath': 'المسار الأصلي',
  'undo.colAction': 'الإجراء',
  'undo.colSize': 'الحجم',
  'undo.colStatus': 'الحالة',
  'undo.colRestore': 'تراجع',
  'undo.statusOk': 'في السلة',
  'undo.statusBlocked': 'محظور',
  'undo.statusError': 'فشل',
  'undo.statusRestored': 'مستعاد',
  'undo.resultSuccess': 'تمت استعادة {restored} من أصل {requested} عنصر بأمان.',
  'undo.resultPartial': 'تمت استعادة {restored} من أصل {requested} عنصر؛ تعذّرت استعادة {failed}.',
  'undo.resultFailed': 'فشلت الاستعادة: {error}',
  'undo.cmdBarTitle': 'يمكن التراجع عن آخر عملية تنظيف',
  'undo.cmdBarMeta': '{count} عنصر في سلة المحذوفات ({size}) جاهز للاستعادة دون استبدال الملفات الموجودة.',
  'undo.cmdUndoBtn': 'التراجع عن آخر تنظيف',
  'undo.cmdViewHistory': 'السجل والتراجع',
  'undo.planLabel': 'الخطة',
};

export type UndoTranslationKey = keyof typeof UNDO_STRINGS_EN;
export type TranslationKey = BaseTranslationKey | UndoTranslationKey;

export type Lang = 'en' | 'ar' | 'de' | 'es' | 'zh' | 'tr' | 'ja' | 'ko';
export type { TranslationDict };

export interface LanguageMeta {
  code: Lang;
  nativeName: string;
  englishName: string;
  dir: 'ltr' | 'rtl';
}

export const SUPPORTED_LANGUAGES: readonly LanguageMeta[] = [
  { code: 'en', nativeName: 'English', englishName: 'English', dir: 'ltr' },
  { code: 'ar', nativeName: 'العربية', englishName: 'Arabic', dir: 'rtl' },
  { code: 'de', nativeName: 'Deutsch', englishName: 'German', dir: 'ltr' },
  { code: 'es', nativeName: 'Español', englishName: 'Spanish', dir: 'ltr' },
  { code: 'zh', nativeName: '中文', englishName: 'Simplified Chinese', dir: 'ltr' },
  { code: 'tr', nativeName: 'Türkçe', englishName: 'Turkish', dir: 'ltr' },
  { code: 'ja', nativeName: '日本語', englishName: 'Japanese', dir: 'ltr' },
  { code: 'ko', nativeName: '한국어', englishName: 'Korean', dir: 'ltr' },
] as const;

export const LANG_STORAGE_KEY = 'atlas_lang';

export const TRANSLATIONS: Record<Lang, Partial<TranslationDict>> = {
  en,
  ar,
  de,
  es,
  zh,
  tr,
  ja,
  ko,
};

export function isValidLang(value: string | null | undefined): value is Lang {
  return !!value && SUPPORTED_LANGUAGES.some((l) => l.code === value);
}

export function getLanguageMeta(lang: Lang): LanguageMeta {
  return SUPPORTED_LANGUAGES.find((l) => l.code === lang) || SUPPORTED_LANGUAGES[0];
}

export function getInitialLang(): Lang {
  try {
    const saved = localStorage.getItem(LANG_STORAGE_KEY);
    if (isValidLang(saved)) return saved;
  } catch {
    // ignore storage errors
  }
  return 'en';
}

export function translate(
  lang: Lang,
  key: TranslationKey,
  params?: Record<string, string | number>
): string {
  let text: string;
  if (key in UNDO_STRINGS_EN) {
    const uKey = key as UndoTranslationKey;
    text = lang === 'ar' ? UNDO_STRINGS_AR[uKey] : UNDO_STRINGS_EN[uKey];
  } else {
    const bKey = key as BaseTranslationKey;
    const dict = TRANSLATIONS[lang] || en;
    text = dict[bKey] ?? en[bKey] ?? key;
  }
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      text = text.replace(new RegExp(`\\{${k}\\}`, 'g'), () => String(v));
    }
  }
  return text;
}

export const PAGE_GROUPS: Record<PageId, TranslationKey> = {
  command: 'navGroup.overview',
  storage: 'navGroup.storage',
  files: 'navGroup.storage',
  duplicates: 'navGroup.storage',
  forgotten: 'navGroup.storage',
  projects: 'navGroup.dev',
  git: 'navGroup.dev',
  worktrees: 'navGroup.dev',
  ai_workspaces: 'navGroup.dev',
  applications: 'navGroup.system',
  hardware: 'navGroup.system',
  os_health: 'navGroup.system',
  performance: 'navGroup.system',
  security: 'navGroup.system',
  cleanup: 'navGroup.action',
  tools: 'navGroup.action',
  history: 'navGroup.action',
  undo: 'navGroup.action',
  settings: 'navGroup.action',
};

export function getNavLabel(lang: Lang, page: PageId): string {
  return translate(lang, `nav.${page}` as TranslationKey);
}

export function getNavGroupLabel(lang: Lang, page: PageId): string {
  return translate(lang, PAGE_GROUPS[page]);
}

const SECTION_PRESET_KEYS: Record<PageId, TranslationKey[]> = {
  command: ['preset.command.0', 'preset.command.1'],
  storage: ['preset.storage.0', 'preset.storage.1'],
  files: ['preset.files.0', 'preset.files.1'],
  duplicates: ['preset.duplicates.0', 'preset.duplicates.1', 'preset.duplicates.2'],
  forgotten: ['preset.forgotten.0', 'preset.forgotten.1'],
  projects: ['preset.projects.0', 'preset.projects.1'],
  git: ['preset.git.0', 'preset.git.1'],
  worktrees: ['preset.worktrees.0', 'preset.worktrees.1'],
  ai_workspaces: ['preset.ai_workspaces.0', 'preset.ai_workspaces.1'],
  applications: ['preset.applications.0', 'preset.applications.1'],
  hardware: ['preset.hardware.0', 'preset.hardware.1'],
  os_health: ['preset.os_health.0', 'preset.os_health.1'],
  performance: ['preset.performance.0', 'preset.performance.1'],
  security: ['preset.security.0', 'preset.security.1'],
  cleanup: ['preset.cleanup.0', 'preset.cleanup.1'],
  tools: ['preset.tools.0', 'preset.tools.1'],
  history: ['preset.history.0', 'preset.history.1'],
  undo: ['preset.history.0', 'preset.history.1'],
  settings: ['preset.settings.0', 'preset.settings.1'],
};

export function getSectionPresets(lang: Lang, page: PageId): string[] {
  return (SECTION_PRESET_KEYS[page] || []).map((k) => translate(lang, k));
}

export const TRANSLATION_KEY_COUNT = Object.keys(en).length;

/* ==================== REACT CONTEXT ==================== */
interface I18nContextValue {
  lang: Lang;
  dir: 'ltr' | 'rtl';
  meta: LanguageMeta;
  setLang: (next: Lang) => void;
  t: (key: TranslationKey, params?: Record<string, string | number>) => string;
}

const I18nContext = createContext<I18nContextValue>({
  lang: 'en',
  dir: 'ltr',
  meta: SUPPORTED_LANGUAGES[0],
  setLang: () => {},
  t: (key, params) => translate('en', key, params),
});

export function I18nProvider({ children }: { children: React.ReactNode }) {
  const [lang, setLangState] = useState<Lang>(getInitialLang);
  const meta = getLanguageMeta(lang);

  const setLang = (next: Lang) => {
    setLangState(next);
    try {
      localStorage.setItem(LANG_STORAGE_KEY, next);
    } catch {
      // ignore storage errors
    }
  };

  useEffect(() => {
    document.documentElement.dir = meta.dir;
    document.documentElement.lang = meta.code;
  }, [meta.dir, meta.code]);

  const value = useMemo<I18nContextValue>(
    () => ({
      lang,
      dir: meta.dir,
      meta,
      setLang,
      t: (key, params) => translate(lang, key, params),
    }),
    [lang, meta]
  );

  return React.createElement(I18nContext.Provider, { value }, children);
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}
