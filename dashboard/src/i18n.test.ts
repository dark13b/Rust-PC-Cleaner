import { describe, it, expect } from 'vitest';
import { en } from './locales/en';
import { ar } from './locales/ar';
import { de } from './locales/de';
import { es } from './locales/es';
import { ja } from './locales/ja';
import { ko } from './locales/ko';
import { tr } from './locales/tr';
import { zh } from './locales/zh';
import { SUPPORTED_LANGUAGES, type Lang } from './i18n';

const LOCALE_DICTS: Record<Lang, Record<string, string>> = {
  en,
  ar,
  de,
  es,
  ja,
  ko,
  tr,
  zh,
};

function extractPlaceholders(value: string): string[] {
  const matches = value.match(/\{[a-zA-Z0-9_]+\}/g) || [];
  return Array.from(new Set(matches)).sort();
}

describe('i18n locale parity (#27)', () => {
  const enKeys = Object.keys(en).sort();

  it('covers all 8 supported languages with exact key parity against en.ts', () => {
    expect(SUPPORTED_LANGUAGES).toHaveLength(8);

    for (const { code } of SUPPORTED_LANGUAGES) {
      const dict = LOCALE_DICTS[code];
      expect(dict, `Missing dictionary for locale ${code}`).toBeDefined();
      const keys = Object.keys(dict).sort();

      const missing = enKeys.filter((k) => !(k in dict));
      const extra = keys.filter((k) => !(k in en));

      expect(missing, `Locale "${code}" is missing keys: ${missing.join(', ')}`).toEqual([]);
      expect(extra, `Locale "${code}" has unexpected extra keys: ${extra.join(', ')}`).toEqual([]);
      expect(keys).toHaveLength(enKeys.length);
    }
  });

  it('preserves all interpolation placeholders across all 8 locales', () => {
    for (const { code } of SUPPORTED_LANGUAGES) {
      if (code === 'en') continue;
      const dict = LOCALE_DICTS[code];
      for (const key of enKeys) {
        const expectedVars = extractPlaceholders(en[key as keyof typeof en]);
        const actualVars = extractPlaceholders(dict[key] || '');
        expect(
          actualVars,
          `Placeholder mismatch in locale "${code}" for key "${key}": expected [${expectedVars.join(', ')}], got [${actualVars.join(', ')}]`
        ).toEqual(expectedVars);
        expect(dict[key].trim().length, `Empty translation in "${code}" for "${key}"`).toBeGreaterThan(0);
      }
    }
  });
});
