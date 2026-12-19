import React, { useCallback, useEffect, useRef, useState } from 'react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { openLocalFolder } from '../types';
import { subscribeStorageStream } from '../utils/storageStream';

type Page = { items: { id: string; name: string; path: string; is_dir: boolean }[]; next_cursor: string | null; request_id: string; live_generation: number; live_revision: number; generation: number; revision: number; status: 'building' | 'ready' | 'partial' | 'stale' | 'repairing' | 'failed'; coverage: { indexed_roots: string[]; fallback_roots: string[]; indexed_entries: number } };

export function GlobalFileSearch({ query, fallbackFiles = [] }: { query: string; fallbackFiles?: { name: string; path: string }[] }) {
  const { t } = useI18n();
  const [page, setPage] = useState<Page | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const controller = useRef<AbortController | null>(null);
  const sequence = useRef(0);
  const snapshot = useRef<{ generation: number; revision: number } | null>(null);
  const load = useCallback(async (cursor?: string, retry = true) => {
    controller.current?.abort();
    const abort = new AbortController();
    controller.current = abort;
    const id = String(++sequence.current);
    setLoading(true); setError('');
    const params = new URLSearchParams({ q: query.trim(), limit: '50', request_id: id });
    if (cursor) params.set('cursor', cursor);
    try {
      const response = await apiFetch(`/api/search?${params}`, { signal: abort.signal });
      if (abort.signal.aborted || id !== String(sequence.current)) return;
      if (response.status === 409 && cursor && retry) { setPage(null); await load(undefined, false); return; }
      if (!response.ok) throw new Error(response.status === 400 ? 'invalid' : 'unavailable');
      const result: Page = await response.json();
      if (abort.signal.aborted || id !== String(sequence.current) || result.request_id !== id) return;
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
  }, [query]);
  const loadRef = useRef(load);
  loadRef.current = load;
  const hasQuery = Boolean(query.trim());
  const markInput = (q: string) => {
    try {
      if (q.trim() && typeof performance !== 'undefined' && typeof performance.mark === 'function') {
        performance.mark('atlas:search:input');
      }
    } catch { /* ignore in unsupported environments */ }
  };
  useEffect(() => {
    setPage(null); setError('');
    snapshot.current = null;
    if (!hasQuery) return;
    markInput(query);
    const timer = window.setTimeout(() => void load(), 25);
    return () => { window.clearTimeout(timer); controller.current?.abort(); controller.current = null; sequence.current++; };
  }, [query, hasQuery, load]);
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
  if (!query.trim()) return null;
  return <section aria-label={t('globalFiles.title')} className="border-t border-slate-100 p-2">
    <div className="text-xs font-semibold">{t('globalFiles.title')}</div>
    <div role="status" className="text-xs text-slate-500">{loading ? t('globalFiles.loading') : error ? t(error === 'invalid' ? 'globalFiles.invalid' : 'globalFiles.unavailable') : page ? `${t('globalFiles.status')} ${t(`globalFiles.status.${page.status}`)} · ${page.coverage.indexed_entries} ${t('globalFiles.indexed')} · ${page.coverage.fallback_roots.length} ${t('globalFiles.fallback')}` : ''}</div>
    {error === 'unavailable' && fallbackFiles.filter(file => `${file.name} ${file.path}`.toLowerCase().includes(query.trim().toLowerCase())).slice(0, 50).map(file => <button type="button" key={file.path} onClick={() => void openLocalFolder(file.path)} title={t('common.openFolder')} className="w-full text-start rounded-xl px-3 py-2 hover:bg-blue-50"><div className="text-xs font-semibold break-all">{file.name}</div><div className="text-[10px] font-mono text-slate-500 break-all" dir="ltr">{file.path}</div></button>)}
    {page?.coverage.fallback_roots.map(root => <div key={root} className="text-xs text-slate-500 break-all" dir="ltr">{root}</div>)}
    {page?.items.map(item => <button type="button" key={item.id} onClick={() => void openLocalFolder(item.path)} title={t('common.openFolder')} className="w-full text-start rounded-xl px-3 py-2 hover:bg-blue-50"><div className="text-xs font-semibold break-all">{item.name}</div><div className="text-[10px] font-mono text-slate-500 break-all" dir="ltr">{item.path}</div></button>)}
    {page && !loading && page.items.length === 0 && <div className="text-xs text-slate-500">{t('globalFiles.empty')}</div>}
    {page?.next_cursor && <button type="button" disabled={loading} onClick={() => void load(page.next_cursor!)} className="text-xs text-blue-600 p-2">{t('globalFiles.more')}</button>}
  </section>;
}
