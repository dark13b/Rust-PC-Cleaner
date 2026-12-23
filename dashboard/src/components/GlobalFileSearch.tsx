import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Eye, Trash2 } from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { openLocalFolder } from '../types';
import { subscribeStorageStream } from '../utils/storageStream';

type Page = { items: { id: string; name: string; path: string; is_dir: boolean }[]; next_cursor: string | null; request_id: string; live_generation: number; live_revision: number; generation: number; revision: number; status: 'building' | 'ready' | 'partial' | 'stale' | 'repairing' | 'failed'; coverage: { indexed_roots: string[]; fallback_roots: string[]; indexed_entries: number } };

const CHIP_GROUPS: { group: string; tokens: string[] }[] = [
  { group: 'size', tokens: ['size:>100mb', 'size:>1gb'] },
  { group: 'age', tokens: ['age:>365d'] },
  { group: 'ext', tokens: ['ext:mp4', 'ext:zip', 'ext:iso'] },
];

export function toggleMutuallyExclusiveChip(currentTokens: Record<string, string | null>, group: string, token: string): Record<string, string | null> {
  return { ...currentTokens, [group]: currentTokens[group] === token ? null : token };
}

export function GlobalFileSearch({
  query,
  fallbackFiles = [],
  onInspectPath,
  onRequestRecycle,
}: {
  query: string;
  fallbackFiles?: { name: string; path: string }[];
  onInspectPath?: (path: string) => void;
  onRequestRecycle?: (paths: string[]) => void;
}) {
  const { t } = useI18n();
  const [chipState, setChipState] = useState<Record<string, string | null>>({});
  const effectiveQuery = useMemo(() => {
    const extras = Object.values(chipState).filter((v): v is string => Boolean(v));
    return [query.trim(), ...extras].filter(Boolean).join(' ').trim();
  }, [query, chipState]);
  const [page, setPage] = useState<Page | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const controller = useRef<AbortController | null>(null);
  const sequence = useRef(0);
  const opening = useRef(0);
  const [outcome, setOutcome] = useState<{ path: string; ok: boolean } | null>(null);
  const snapshot = useRef<{ generation: number; revision: number } | null>(null);
  const load = useCallback(async (cursor?: string, retry = true) => {
    controller.current?.abort();
    const abort = new AbortController();
    controller.current = abort;
    const id = String(++sequence.current);
    setLoading(true); setError('');
    const params = new URLSearchParams({ q: effectiveQuery, limit: '50', request_id: id });
    if (cursor) params.set('cursor', cursor);
    try {
      const response = await apiFetch(`/api/search?${params}`, { signal: abort.signal });
      if (abort.signal.aborted || id !== String(sequence.current)) return;
      if (response.status === 409 && cursor && retry) { setPage(null); await load(undefined, false); return; }
      if (!response.ok) throw new Error(response.status === 400 ? 'invalid' : 'unavailable');
      const result: Page = await response.json();
      if (abort.signal.aborted || id !== String(sequence.current)) return;
      if (result?.request_id !== id || !Array.isArray(result.items) || !Array.isArray(result.coverage?.fallback_roots)) {
        throw new Error('unavailable');
      }
      snapshot.current = { generation: result.live_generation, revision: result.live_revision };
      if (result.status === 'failed') { setPage(null); setError('unavailable'); return; }
      setPage(previous => cursor && previous ? { ...result, items: [...previous.items, ...result.items] } : result);
    } catch (e) {
      if (!abort.signal.aborted && id === String(sequence.current)) { setPage(null); setError(e instanceof Error && e.message === 'invalid' ? 'invalid' : 'unavailable'); }
    } finally {
      if (id === String(sequence.current)) {
        controller.current = null;
        setLoading(false);
      }
    }
  }, [effectiveQuery]);
  const loadRef = useRef(load);
  loadRef.current = load;
  const hasQuery = Boolean(effectiveQuery);
  const markInput = (q: string) => {
    try {
      if (q.trim() && typeof performance !== 'undefined' && typeof performance.mark === 'function') {
        performance.mark('atlas:search:input');
      }
    } catch { /* ignore in unsupported environments */ }
  };
  useEffect(() => {
    setPage(null); setError('');
    opening.current++;
    setOutcome(null);
    snapshot.current = null;
    if (!hasQuery) return;
    markInput(effectiveQuery);
    const timer = window.setTimeout(() => void load(), 25);
    return () => { window.clearTimeout(timer); controller.current?.abort(); controller.current = null; sequence.current++; };
  }, [effectiveQuery, hasQuery, load]);
  useEffect(() => {
    if (!page || loading) return;
    const recordPaint = () => {
      try {
        if (typeof performance !== 'undefined' && typeof performance.mark === 'function') {
          performance.mark('atlas:search:paint');
          if (typeof performance.measure === 'function') {
            performance.measure('atlas:search:input-to-paint', 'atlas:search:input', 'atlas:search:paint');
          }
        }
      } catch { /* ignore missing start mark */ }
    };
    if (typeof window !== 'undefined' && typeof window.requestAnimationFrame === 'function') {
      const raf = window.requestAnimationFrame(recordPaint);
      return () => window.cancelAnimationFrame(raf);
    }
    recordPaint();
  }, [page, loading]);
  useEffect(() => {
    if (!hasQuery) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    // Coalesce bursts without indefinitely postponing a refresh. A change
    // during the first request must be checked after its response arrives.
    let latest: { generation: number; revision: number } | undefined;
    const refresh = () => {
      timer = undefined;
      if (!latest) return;
      if (controller.current) {
        timer = setTimeout(refresh, 40);
        return;
      }
      const current = snapshot.current;
      if (current && (latest.generation !== current.generation || latest.revision > current.revision)) {
        void loadRef.current();
      }
    };
    const callbacks = {
      onStateChange: () => {}, onDelta: () => {},
      onRevision: (next: { generation: number; revision: number }) => {
        latest = next;
        if (timer === undefined) timer = setTimeout(refresh, 60);
      },
    };
    const unsubscribe = subscribeStorageStream(callbacks);
    return () => { clearTimeout(timer); unsubscribe(); snapshot.current = null; };
  }, [hasQuery]);
  if (!query.trim() && !hasQuery) return null;
  const fallback = error === 'unavailable'
    ? fallbackFiles.filter(file => (file.name + ' ' + file.path).toLowerCase().includes(query.trim().toLowerCase())).slice(0, 50)
    : [];

  async function openResult(path: string) {
    const openId = ++opening.current;
    setOutcome(null);
    const ok = await openLocalFolder(path);
    if (openId === opening.current) setOutcome({ path, ok });
  }

  return <section aria-label={t('globalFiles.title')} className="border-t border-slate-100 p-2">
    <div className="flex flex-wrap items-center justify-between gap-1.5 mb-1 min-w-0">
        <h2 className="text-sm font-semibold">{t('globalFiles.title')}</h2>
        {error === 'unavailable' && (
          <button type="button" className="px-3 text-sm font-semibold text-blue-700" onClick={() => void load()}>
            {t('app.retry')}
          </button>
        )}
      <div className="flex flex-wrap items-center gap-1 min-w-0" role="group" aria-label={t('p3.searchChipsAria')}>
        {CHIP_GROUPS.map(({ group, tokens }) =>
          tokens.map((tok) => {
            const active = chipState[group] === tok;
            return (
              <button
                key={tok}
                type="button"
                aria-pressed={active}
                onClick={() => setChipState((prev) => toggleMutuallyExclusiveChip(prev, group, tok))}
                className={`inline-flex items-center justify-center min-h-6 min-w-6 rounded-lg px-2 py-1 font-mono text-[11px] font-semibold cursor-pointer ${active ? 'bg-blue-600 text-white' : 'border border-slate-200 bg-slate-50 text-slate-600 hover:bg-slate-100'}`}
                dir="ltr"
              >
                {tok}
              </button>
            );
          })
        )}
      </div>
    </div>
      <div role="status" className="text-xs text-slate-600 mt-1 mb-2">
        {loading ? t('globalFiles.loading') : error ? t(error === 'invalid' ? 'globalFiles.invalid' : 'globalFiles.unavailable') : page && (
          <>
            {t('globalFiles.status')} {t(`globalFiles.status.${page.status}`)}, {page.coverage.indexed_entries.toLocaleString()} {t('globalFiles.indexed')}
            {page.coverage.fallback_roots.length > 0 && <>, {page.coverage.fallback_roots.length} {t('globalFiles.fallback')}</>}
          </>
        )}
      </div>
    {page?.coverage.fallback_roots.map(root => <div key={root} className="text-xs text-slate-500 break-all" dir="ltr">{root}</div>)}
    {(page?.items ?? fallback).map(item => (
      <div key={item.path} className="flex flex-wrap items-center justify-between gap-1 rounded-xl px-2 py-1 hover:bg-blue-50 min-w-0">
        <button type="button" data-search-result onClick={() => void openResult(item.path)} title={t('common.openFolder')} className="flex-1 min-w-0 text-start cursor-pointer">
          <div className="text-xs font-semibold break-all">{item.name}</div>
          <div className="text-[10px] font-mono text-slate-500 break-all" dir="ltr">{item.path}</div>
        </button>
        {page && (onInspectPath || onRequestRecycle) && (
          <div className="flex items-center gap-1 shrink-0">
            {onInspectPath && (
              <button type="button" aria-label={`${t('common.liveInspect')}: ${item.name}`} onClick={() => onInspectPath(item.path)} className="inline-flex items-center justify-center min-w-6 min-h-6 rounded-lg p-1.5 text-slate-500 hover:bg-white hover:text-blue-600 cursor-pointer">
                <Eye className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            )}
            {onRequestRecycle && (
              <button type="button" aria-label={`${t('common.moveToRecycleBin')}: ${item.name}`} onClick={() => onRequestRecycle([item.path])} className="inline-flex items-center justify-center min-w-6 min-h-6 rounded-lg p-1.5 text-slate-500 hover:bg-white hover:text-rose-600 cursor-pointer">
                <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            )}
          </div>
        )}
        {outcome?.path === item.path && (
          <p role={outcome.ok ? 'status' : 'alert'} className={outcome.ok ? 'notice success basis-full' : 'notice warning basis-full'}>
            {t(outcome.ok ? 'app.searchOpen' : 'app.openFailed')}
          </p>
        )}
      </div>
    ))}
    {page && !loading && page.items.length === 0 && <div className="text-xs text-slate-500">{t('globalFiles.empty')}</div>}
    {page?.next_cursor && <button type="button" disabled={loading} onClick={() => void load(page.next_cursor!)} className="show-more">{t('globalFiles.more')}</button>}
  </section>;
}
