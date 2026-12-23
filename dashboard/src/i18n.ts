import React, { createContext, useContext, useEffect, useMemo, useState } from 'react';
import type { PageId } from './types';
import { en, type TranslationDict, type TranslationKey } from './locales/en';

export type { TranslationDict, TranslationKey };

export type Lang = 'en' | 'ar' | 'de' | 'es' | 'zh' | 'tr' | 'ja' | 'ko';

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
  { code: 'zh', nativeName: '简体中文', englishName: 'Simplified Chinese', dir: 'ltr' },
  { code: 'tr', nativeName: 'Türkçe', englishName: 'Turkish', dir: 'ltr' },
  { code: 'ja', nativeName: '日本語', englishName: 'Japanese', dir: 'ltr' },
  { code: 'ko', nativeName: '한국어', englishName: 'Korean', dir: 'ltr' },
] as const;

export const LANG_STORAGE_KEY = 'atlas_lang';

export const TRANSLATIONS: Partial<Record<Lang, Partial<TranslationDict>>> = {
  en,
};

const LOCALE_LOADERS: Record<Exclude<Lang, 'en'>, () => Promise<Partial<TranslationDict>>> = {
  ar: () => import('./locales/ar').then((m) => m.ar),
  de: () => import('./locales/de').then((m) => m.de),
  es: () => import('./locales/es').then((m) => m.es),
  zh: () => import('./locales/zh').then((m) => m.zh),
  tr: () => import('./locales/tr').then((m) => m.tr),
  ja: () => import('./locales/ja').then((m) => m.ja),
  ko: () => import('./locales/ko').then((m) => m.ko),
};

const pendingLocaleLoads: Partial<Record<Lang, Promise<Partial<TranslationDict>>>> = {};

export async function loadLocale(lang: Lang): Promise<Partial<TranslationDict>> {
  if (TRANSLATIONS[lang]) return TRANSLATIONS[lang]!;
  if (lang === 'en') return en;
  if (!pendingLocaleLoads[lang]) {
    pendingLocaleLoads[lang] = LOCALE_LOADERS[lang]()
      .then((dict) => {
        TRANSLATIONS[lang] = dict;
        return dict;
      })
      .finally(() => {
        delete pendingLocaleLoads[lang];
      });
  }
  return pendingLocaleLoads[lang]!;
}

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
  const dict = TRANSLATIONS[lang] || en;
  let text: string = dict[key] ?? en[key] ?? key;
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
  cleaners: 'navGroup.overview',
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
  cleaners: ['preset.cleaners.0', 'preset.cleaners.1'],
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
  const [localeRevision, setLocaleRevision] = useState(0);
  const meta = getLanguageMeta(lang);

  const setLang = (next: Lang) => {
    setLangState(next);
    try {
      localStorage.setItem(LANG_STORAGE_KEY, next);
    } catch {
      // ignore storage errors
    }
    if (next !== 'en' && !TRANSLATIONS[next]) {
      void loadLocale(next).then(() => setLocaleRevision((r) => r + 1));
    }
  };

  useEffect(() => {
    document.documentElement.dir = meta.dir;
    document.documentElement.lang = meta.code;
  }, [meta.dir, meta.code]);

  useEffect(() => {
    let active = true;
    if (lang !== 'en' && !TRANSLATIONS[lang]) {
      void loadLocale(lang).then(() => {
        if (active) setLocaleRevision((r) => r + 1);
      });
    }
    return () => {
      active = false;
    };
  }, [lang]);

  const value = useMemo<I18nContextValue>(
    () => ({
      lang,
      dir: meta.dir,
      meta,
      setLang,
      t: (key, params) => translate(lang, key, params),
    }),
    [lang, meta, localeRevision]
  );

  return React.createElement(I18nContext.Provider, { value }, children);
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}

const NETWORK_ERR_RE = /^(failed to fetch|fetch failed|load failed|networkerror|network request failed|the network connection was lost|err_connection_refused)/i;
const RAW_HTTP_ERR_RE = /^HTTP\s+(\d{3})$/i;

export function isNetworkError(err: unknown): boolean {
  if (!err) return false;
  const msg = err instanceof Error ? err.message : typeof err === 'string' ? err : '';
  return NETWORK_ERR_RE.test(msg.trim());
}

export function formatActionableError(err: unknown, fallback: string, lang: Lang = 'en'): string {
  if (isNetworkError(err)) {
    return translate(lang, 'app.errorOffline');
  }
  const msg = (err instanceof Error ? err.message : typeof err === 'string' ? err : '').trim();
  if (!msg) return fallback;
  const httpMatch = RAW_HTTP_ERR_RE.exec(msg);
  if (httpMatch) {
    const status = Number(httpMatch[1]);
    return status >= 500
      ? translate(lang, 'app.errorServer', { status })
      : translate(lang, 'app.errorRequest', { status });
  }
  return msg;
}
