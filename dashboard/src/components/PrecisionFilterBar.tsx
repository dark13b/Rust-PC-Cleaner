import React, { useEffect, useId, useMemo } from 'react';
import { Filter, CheckSquare, Square, AlertCircle } from 'lucide-react';
import { fmtGB } from '../types';
import { useI18n } from '../i18n';
import { useErrorShake } from './UxPrimitives';

export interface PrecisionFilterItem {
  id: string;
  path: string;
  name?: string;
  sizeBytes: number;
  ageDays?: number | null;
}

export interface PrecisionFilterState {
  includeExts: string;
  excludeExts: string;
  minSizeMb: string;
  maxSizeMb: string;
  minAgeDays: string;
  maxAgeDays: string;
  folderScope: string;
  patternMode: 'glob' | 'regex';
  includePattern: string;
  excludePattern: string;
}

export const EMPTY_PRECISION_FILTER: PrecisionFilterState = {
  includeExts: '',
  excludeExts: '',
  minSizeMb: '',
  maxSizeMb: '',
  minAgeDays: '',
  maxAgeDays: '',
  folderScope: '',
  patternMode: 'glob',
  includePattern: '',
  excludePattern: '',
};

const MAX_PATTERN_LEN = 128;
const MAX_MATCH_INPUT_LEN = 4096;

/**
 * Structural static analyzer that rejects ReDoS-prone regex constructs at ANY
 * parenthesis nesting depth:
 *  - Quantified groups containing inner quantifiers (`(a+)+`, `((a)+)+`, `(a{1,5})+`)
 *  - Quantified groups containing alternation (`(a|aa)+`, `(a|b)*`)
 *  - Backreferences (`\1`–`\9`) and lookarounds (`(?=`, `(?!`, `(?<=`, `(?<!`)
 *  - Excessive bounded quantifiers (`{n,m}` > 100) or adjacent wildcards (`.*.*`, `.+.+`)
 */
function detectUnsafeRegex(pattern: string): string | null {
  if (/\\[1-9]/.test(pattern)) {
    return 'Unsafe regex rejected (backreferences disabled to prevent ReDoS)';
  }
  if (/\(\?[=!<]/.test(pattern)) {
    return 'Unsafe regex rejected (lookarounds disabled to prevent ReDoS)';
  }
  if (/(?:\.\*|\.\+){2,}/.test(pattern)) {
    return 'Unsafe regex rejected (adjacent wildcards disabled to prevent ReDoS)';
  }

  interface Frame {
    hasQuantifier: boolean;
    hasAlternation: boolean;
  }
  const stack: Frame[] = [];
  let inCharClass = false;

  const isQuantifierAt = (idx: number): { isQuant: boolean; end: number; huge: boolean } => {
    const ch = pattern[idx];
    if (ch === '+' || ch === '*') return { isQuant: true, end: idx, huge: false };
    if (ch === '?') return { isQuant: true, end: idx, huge: false };
    if (ch === '{') {
      const m = pattern.slice(idx).match(/^\{(\d+)(?:,(\d*))?\}/);
      if (m) {
        const min = Number(m[1]);
        const max = m[2] === undefined ? min : m[2] === '' ? Infinity : Number(m[2]);
        const huge = min > 100 || (Number.isFinite(max) && max > 100);
        return { isQuant: true, end: idx + m[0].length - 1, huge };
      }
    }
    return { isQuant: false, end: idx, huge: false };
  };

  for (let i = 0; i < pattern.length; i += 1) {
    const ch = pattern[i];
    if (ch === '\\') {
      i += 1;
      continue;
    }
    if (inCharClass) {
      if (ch === ']') inCharClass = false;
      continue;
    }
    if (ch === '[') {
      inCharClass = true;
      continue;
    }
    if (ch === '(') {
      stack.push({ hasQuantifier: false, hasAlternation: false });
      continue;
    }
    if (ch === '|') {
      if (stack.length > 0) stack[stack.length - 1].hasAlternation = true;
      continue;
    }
    if (ch === ')') {
      const frame = stack.pop();
      if (!frame) continue;
      const q = isQuantifierAt(i + 1);
      if (q.huge) {
        return 'Unsafe regex rejected (excessive quantifier bound disabled to prevent ReDoS)';
      }
      if (q.isQuant) {
        if (frame.hasQuantifier || frame.hasAlternation) {
          return 'Unsafe regex rejected (nested quantifiers or quantified alternation disabled to prevent ReDoS)';
        }
        if (stack.length > 0) {
          stack[stack.length - 1].hasQuantifier = true;
        }
        i = q.end;
      } else if (stack.length > 0) {
        if (frame.hasQuantifier) stack[stack.length - 1].hasQuantifier = true;
        if (frame.hasAlternation) stack[stack.length - 1].hasAlternation = true;
      }
      continue;
    }
    const q = isQuantifierAt(i);
    if (q.huge) {
      return 'Unsafe regex rejected (excessive quantifier bound disabled to prevent ReDoS)';
    }
    if (q.isQuant) {
      // Check immediately chained quantifiers like a++ or a*+
      const nextCh = pattern[q.end + 1];
      if (nextCh === '+' || nextCh === '*' || nextCh === '{') {
        return 'Unsafe regex rejected (chained quantifiers disabled to prevent ReDoS)';
      }
      if (stack.length > 0) {
        stack[stack.length - 1].hasQuantifier = true;
      }
      i = q.end;
    }
  }
  return null;
}

/**
 * Compiles a safe linear-time matcher (glob or structurally validated regex) that rejects
 * ReDoS-prone constructs like nested quantifiers (`(a+)+`, `((a)+)+`, `(a{1,5})+`),
 * quantified alternation (`(a|aa)+`), lookarounds, or backreferences (#65).
 */
export function compileSafePattern(
  raw: string,
  mode: 'glob' | 'regex'
): { matcher: ((text: string) => boolean) | null; error: string | null } {
  const trimmed = raw.trim();
  if (!trimmed) return { matcher: null, error: null };
  if (trimmed.length > MAX_PATTERN_LEN) {
    return { matcher: null, error: `Pattern too long (max ${MAX_PATTERN_LEN} chars)` };
  }

  if (mode === 'glob') {
    // Convert glob (*, ?) to safe anchored/substring regex without nested quantifiers
    const escaped = trimmed.replace(/[.+^${}()|[\]\\]/g, '\\$&');
    const regexStr = escaped.replace(/\?/g, '.').replace(/\*+/g, '[^]*?');
    try {
      const re = new RegExp(regexStr, 'i');
      return { matcher: (s: string) => re.test(s.slice(0, MAX_MATCH_INPUT_LEN)), error: null };
    } catch {
      return { matcher: null, error: 'Invalid glob pattern' };
    }
  }

  const unsafeErr = detectUnsafeRegex(trimmed);
  if (unsafeErr) {
    return { matcher: null, error: unsafeErr };
  }

  try {
    const re = new RegExp(trimmed, 'i');
    return { matcher: (s: string) => re.test(s.slice(0, MAX_MATCH_INPUT_LEN)), error: null };
  } catch {
    return { matcher: null, error: 'Invalid regular expression' };
  }
}

function parseExtList(raw: string): string[] {
  return raw
    .split(/[\s,;]+/)
    .map((s) => s.trim().toLowerCase().replace(/^\./, ''))
    .filter(Boolean);
}

function getExtension(path: string): string {
  const base = path.replace(/\//g, '\\').split('\\').pop() || '';
  const dot = base.lastIndexOf('.');
  return dot > 0 ? base.slice(dot + 1).toLowerCase() : '';
}

export function filterPrecisionItems<T extends PrecisionFilterItem>(
  items: T[],
  state: PrecisionFilterState
): { matched: T[]; error: string | null } {
  const incCompiled = compileSafePattern(state.includePattern, state.patternMode);
  if (incCompiled.error) return { matched: [], error: incCompiled.error };
  const excCompiled = compileSafePattern(state.excludePattern, state.patternMode);
  if (excCompiled.error) return { matched: [], error: excCompiled.error };

  const incExts = parseExtList(state.includeExts);
  const excExts = parseExtList(state.excludeExts);
  const minBytes = state.minSizeMb.trim() !== '' ? Number(state.minSizeMb) * 1_048_576 : null;
  const maxBytes = state.maxSizeMb.trim() !== '' ? Number(state.maxSizeMb) * 1_048_576 : null;
  const minAge = state.minAgeDays.trim() !== '' ? Number(state.minAgeDays) : null;
  const maxAge = state.maxAgeDays.trim() !== '' ? Number(state.maxAgeDays) : null;
  const folderNorm = state.folderScope.trim().replace(/\//g, '\\').toLowerCase();

  const matched = items.filter((item) => {
    const ext = getExtension(item.path);
    if (incExts.length > 0 && !incExts.includes(ext)) return false;
    if (excExts.length > 0 && excExts.includes(ext)) return false;
    if (minBytes !== null && Number.isFinite(minBytes) && item.sizeBytes < minBytes) return false;
    if (maxBytes !== null && Number.isFinite(maxBytes) && item.sizeBytes > maxBytes) return false;
    if (minAge !== null && Number.isFinite(minAge)) {
      if (item.ageDays === null || item.ageDays === undefined || item.ageDays < minAge) return false;
    }
    if (maxAge !== null && Number.isFinite(maxAge)) {
      if (item.ageDays === null || item.ageDays === undefined || item.ageDays > maxAge) return false;
    }
    if (folderNorm && !item.path.replace(/\//g, '\\').toLowerCase().includes(folderNorm)) return false;
    if (incCompiled.matcher && !incCompiled.matcher(item.path)) return false;
    if (excCompiled.matcher && excCompiled.matcher(item.path)) return false;
    return true;
  });

  return { matched, error: null };
}

export function PrecisionFilterBar({
  items,
  selectedIds,
  filter,
  onChangeFilter,
  onSelectMatching,
  onDeselectMatching,
  title,
}: {
  items: PrecisionFilterItem[];
  selectedIds: Set<string>;
  filter: PrecisionFilterState;
  onChangeFilter: (next: PrecisionFilterState) => void;
  onSelectMatching: (matchedIds: string[]) => void;
  onDeselectMatching: (matchedIds: string[]) => void;
  title?: string;
}) {
  const { t } = useI18n();
  const baseId = useId();
  const errorId = `${baseId}-pattern-error`;
  const resolvedTitle = title || t('filter.defaultTitle');
  const { matched, error } = useMemo(() => filterPrecisionItems(items, filter), [items, filter]);
  const { shakeClass, triggerShake } = useErrorShake();
  useEffect(() => {
    if (error) triggerShake();
  }, [error, triggerShake]);

  const selectedBytes = useMemo(
    () => items.reduce((acc, it) => (selectedIds.has(it.id) ? acc + it.sizeBytes : acc), 0),
    [items, selectedIds]
  );

  const matchedBytes = useMemo(
    () => matched.reduce((acc, it) => acc + it.sizeBytes, 0),
    [matched]
  );

  return (
    <section
      aria-label={resolvedTitle}
      className="precision-filter border-y border-[#E6E4DF] py-3 space-y-2.5"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-xs font-medium text-slate-800">
          <Filter className="h-3.5 w-3.5 text-slate-500" aria-hidden="true" />
          <span>{resolvedTitle}</span>
          <span className="font-mono text-[11px] font-normal text-slate-500">
            {t('filter.matchingMeta', { count: matched.length, size: fmtGB(matchedBytes / 1_073_741_824) })}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span className="font-mono text-[11px] font-medium text-slate-700" dir="ltr">
            {t('filter.selectedMeta', { count: selectedIds.size, size: fmtGB(selectedBytes / 1_073_741_824) })}
          </span>
          <button
            type="button"
            disabled={matched.length === 0 || !!error}
            onClick={() => onSelectMatching(matched.map((m) => m.id))}
            className="inline-flex items-center gap-1 rounded-lg border border-[#E6E4DF] bg-white px-2.5 py-1 text-[11px] font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            <CheckSquare className="h-3 w-3" aria-hidden="true" /> {t('filter.selectMatching')}
          </button>
          <button
            type="button"
            disabled={matched.length === 0 || !!error}
            onClick={() => onDeselectMatching(matched.map((m) => m.id))}
            className="inline-flex items-center gap-1 rounded-lg border border-[#E6E4DF] bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            <Square className="h-3 w-3" aria-hidden="true" /> {t('filter.deselectMatching')}
          </button>
          <button
            type="button"
            onClick={() => onChangeFilter(EMPTY_PRECISION_FILTER)}
            className="rounded-lg px-2 py-1 text-[11px] font-medium text-slate-500 hover:text-slate-800 cursor-pointer"
          >
            {t('filter.reset')}
          </button>
        </div>
      </div>

      <div className="precision-fields grid gap-2 text-xs">
        <label className="flex flex-col gap-1 min-w-0">
          <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.includeExtAria')}</span>
          <input
            type="text"
            aria-label={t('filter.includeExtAria')}
            placeholder={t('filter.includeExtPlaceholder')}
            value={filter.includeExts}
            onChange={(e) => onChangeFilter({ ...filter, includeExts: e.target.value })}
            className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-mono text-slate-800"
            dir="ltr"
          />
        </label>
        <label className="flex flex-col gap-1 min-w-0">
          <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.excludeExtAria')}</span>
          <input
            type="text"
            aria-label={t('filter.excludeExtAria')}
            placeholder={t('filter.excludeExtPlaceholder')}
            value={filter.excludeExts}
            onChange={(e) => onChangeFilter({ ...filter, excludeExts: e.target.value })}
            className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-mono text-slate-800"
            dir="ltr"
          />
        </label>
        <div className="flex gap-1">
          <label className="flex flex-col gap-1 w-1/2 min-w-0">
            <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.minSizePlaceholder')}</span>
            <input
              type="number"
              min={0}
              aria-label={t('filter.minSizeAria')}
              placeholder={t('filter.minSizePlaceholder')}
              value={filter.minSizeMb}
              onChange={(e) => onChangeFilter({ ...filter, minSizeMb: e.target.value })}
              className="w-full rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
              dir="ltr"
            />
          </label>
          <label className="flex flex-col gap-1 w-1/2 min-w-0">
            <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.maxSizePlaceholder')}</span>
            <input
              type="number"
              min={0}
              aria-label={t('filter.maxSizeAria')}
              placeholder={t('filter.maxSizePlaceholder')}
              value={filter.maxSizeMb}
              onChange={(e) => onChangeFilter({ ...filter, maxSizeMb: e.target.value })}
              className="w-full rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
              dir="ltr"
            />
          </label>
        </div>
        <div className="flex gap-1">
          <label className="flex flex-col gap-1 w-1/2 min-w-0">
            <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.minAgePlaceholder')}</span>
            <input
              type="number"
              min={0}
              aria-label={t('filter.minAgeAria')}
              placeholder={t('filter.minAgePlaceholder')}
              value={filter.minAgeDays}
              onChange={(e) => onChangeFilter({ ...filter, minAgeDays: e.target.value })}
              className="w-full rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
              dir="ltr"
            />
          </label>
          <label className="flex flex-col gap-1 w-1/2 min-w-0">
            <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.maxAgePlaceholder')}</span>
            <input
              type="number"
              min={0}
              aria-label={t('filter.maxAgeAria')}
              placeholder={t('filter.maxAgePlaceholder')}
              value={filter.maxAgeDays}
              onChange={(e) => onChangeFilter({ ...filter, maxAgeDays: e.target.value })}
              className="w-full rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
              dir="ltr"
            />
          </label>
        </div>
        <label className="flex flex-col gap-1 min-w-0">
          <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.folderScopeAria')}</span>
          <input
            type="text"
            aria-label={t('filter.folderScopeAria')}
            placeholder={t('filter.folderScopePlaceholder')}
            value={filter.folderScope}
            onChange={(e) => onChangeFilter({ ...filter, folderScope: e.target.value })}
            className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-mono text-slate-800"
            dir="ltr"
          />
        </label>
        <div className="flex gap-1 items-end">
          <label className="flex flex-col gap-1 shrink-0">
            <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.patternModeAria')}</span>
            <select
              aria-label={t('filter.patternModeAria')}
              value={filter.patternMode}
              onChange={(e) =>
                onChangeFilter({ ...filter, patternMode: e.target.value as 'glob' | 'regex' })
              }
              className="rounded-lg border border-slate-200 bg-white px-1.5 py-1.5 text-[11px] text-slate-700"
            >
              <option value="glob">{t('filter.modeGlob')}</option>
              <option value="regex">{t('filter.modeRegex')}</option>
            </select>
          </label>
          <label className="flex flex-col gap-1 flex-1 min-w-0">
            <span className="text-[11px] font-medium text-slate-600 truncate">{t('filter.includePatternAria')}</span>
            <input
              type="text"
              aria-label={t('filter.includePatternAria')}
              aria-invalid={Boolean(error)}
              aria-describedby={error ? errorId : undefined}
              placeholder={t('filter.includePatternPlaceholder')}
              value={filter.includePattern}
              onChange={(e) => onChangeFilter({ ...filter, includePattern: e.target.value })}
              className={`w-full min-w-0 rounded-lg border bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800 ${
                error ? `border-rose-400 ${shakeClass}` : 'border-slate-200'
              }`}
              dir="ltr"
            />
          </label>
        </div>
      </div>

      {error && (
        <div id={errorId} role="alert" className="flex items-center gap-1.5 text-[11px] font-medium text-rose-700">
          <AlertCircle className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
    </section>
  );
}
