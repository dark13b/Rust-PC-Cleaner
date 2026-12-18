import React, { useMemo } from 'react';
import { Filter, CheckSquare, Square, AlertCircle } from 'lucide-react';
import { fmtGB } from '../types';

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

/**
 * Compiles a safe linear-time matcher (glob or bounded regex) that rejects
 * ReDoS-prone constructs like nested quantifiers `(a+)+` or backreferences (#65).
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
    const regexStr = escaped.replace(/\*+/g, '[^]*?').replace(/\?/g, '.');
    try {
      const re = new RegExp(regexStr, 'i');
      return { matcher: (s: string) => re.test(s), error: null };
    } catch {
      return { matcher: null, error: 'Invalid glob pattern' };
    }
  }

  // ReDoS safety check: reject nested quantifiers, lookbehinds, and backreferences
  if (
    /(\([^)]*[+*][^)]*\))[+*{]/.test(trimmed) ||
    /\\[1-9]/.test(trimmed) ||
    /\(\?</.test(trimmed)
  ) {
    return {
      matcher: null,
      error: 'Unsafe regex rejected (nested quantifiers/backreferences disabled to prevent ReDoS)',
    };
  }

  try {
    const re = new RegExp(trimmed, 'i');
    return { matcher: (s: string) => re.test(s), error: null };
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
  title = 'Precision Filter & Selection Builder',
}: {
  items: PrecisionFilterItem[];
  selectedIds: Set<string>;
  filter: PrecisionFilterState;
  onChangeFilter: (next: PrecisionFilterState) => void;
  onSelectMatching: (matchedIds: string[]) => void;
  onDeselectMatching: (matchedIds: string[]) => void;
  title?: string;
}) {
  const { matched, error } = useMemo(() => filterPrecisionItems(items, filter), [items, filter]);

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
      aria-label={title}
      className="bento-card p-3.5 space-y-2.5 border-slate-200/90"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-xs font-semibold text-slate-800">
          <Filter className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />
          <span>{title}</span>
          <span className="font-mono text-[11px] font-normal text-slate-500">
            ({matched.length} matching · {fmtGB(matchedBytes / 1_073_741_824)})
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span className="font-mono text-[11px] font-semibold text-blue-700" dir="ltr">
            Selected: {selectedIds.size} ({fmtGB(selectedBytes / 1_073_741_824)})
          </span>
          <button
            type="button"
            disabled={matched.length === 0 || !!error}
            onClick={() => onSelectMatching(matched.map((m) => m.id))}
            className="inline-flex items-center gap-1 rounded-lg border border-blue-200 bg-blue-50 px-2.5 py-1 text-[11px] font-semibold text-blue-700 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
          >
            <CheckSquare className="h-3 w-3" aria-hidden="true" /> Select Matching
          </button>
          <button
            type="button"
            disabled={matched.length === 0 || !!error}
            onClick={() => onDeselectMatching(matched.map((m) => m.id))}
            className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-semibold text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            <Square className="h-3 w-3" aria-hidden="true" /> Deselect Matching
          </button>
          <button
            type="button"
            onClick={() => onChangeFilter(EMPTY_PRECISION_FILTER)}
            className="rounded-lg px-2 py-1 text-[11px] font-medium text-slate-500 hover:text-slate-800 cursor-pointer"
          >
            Reset
          </button>
        </div>
      </div>

      <div className="grid grid-cols-2 sm:grid-cols-4 lg:grid-cols-6 gap-2 text-xs">
        <input
          type="text"
          aria-label="Include extensions"
          placeholder="Include ext (.log, .tmp)"
          value={filter.includeExts}
          onChange={(e) => onChangeFilter({ ...filter, includeExts: e.target.value })}
          className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-mono text-slate-800"
          dir="ltr"
        />
        <input
          type="text"
          aria-label="Exclude extensions"
          placeholder="Exclude ext (.pdf, .docx)"
          value={filter.excludeExts}
          onChange={(e) => onChangeFilter({ ...filter, excludeExts: e.target.value })}
          className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-mono text-slate-800"
          dir="ltr"
        />
        <div className="flex gap-1">
          <input
            type="number"
            min={0}
            aria-label="Minimum size in MB"
            placeholder="Min MB"
            value={filter.minSizeMb}
            onChange={(e) => onChangeFilter({ ...filter, minSizeMb: e.target.value })}
            className="w-1/2 rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
            dir="ltr"
          />
          <input
            type="number"
            min={0}
            aria-label="Maximum size in MB"
            placeholder="Max MB"
            value={filter.maxSizeMb}
            onChange={(e) => onChangeFilter({ ...filter, maxSizeMb: e.target.value })}
            className="w-1/2 rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
            dir="ltr"
          />
        </div>
        <div className="flex gap-1">
          <input
            type="number"
            min={0}
            aria-label="Minimum age in days"
            placeholder="Min days"
            value={filter.minAgeDays}
            onChange={(e) => onChangeFilter({ ...filter, minAgeDays: e.target.value })}
            className="w-1/2 rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
            dir="ltr"
          />
          <input
            type="number"
            min={0}
            aria-label="Maximum age in days"
            placeholder="Max days"
            value={filter.maxAgeDays}
            onChange={(e) => onChangeFilter({ ...filter, maxAgeDays: e.target.value })}
            className="w-1/2 rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
            dir="ltr"
          />
        </div>
        <input
          type="text"
          aria-label="Parent folder scope"
          placeholder="Folder scope (e.g. C:\\Users)"
          value={filter.folderScope}
          onChange={(e) => onChangeFilter({ ...filter, folderScope: e.target.value })}
          className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11px] font-mono text-slate-800"
          dir="ltr"
        />
        <div className="flex gap-1">
          <select
            aria-label="Pattern mode"
            value={filter.patternMode}
            onChange={(e) =>
              onChangeFilter({ ...filter, patternMode: e.target.value as 'glob' | 'regex' })
            }
            className="rounded-lg border border-slate-200 bg-white px-1.5 py-1.5 text-[11px] text-slate-700"
          >
            <option value="glob">Glob</option>
            <option value="regex">Regex</option>
          </select>
          <input
            type="text"
            aria-label="Include pattern"
            placeholder="Match pattern"
            value={filter.includePattern}
            onChange={(e) => onChangeFilter({ ...filter, includePattern: e.target.value })}
            className="flex-1 min-w-0 rounded-lg border border-slate-200 bg-white px-2 py-1.5 text-[11px] font-mono text-slate-800"
            dir="ltr"
          />
        </div>
      </div>

      {error && (
        <div role="alert" className="flex items-center gap-1.5 text-[11px] font-medium text-rose-700">
          <AlertCircle className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
    </section>
  );
}
