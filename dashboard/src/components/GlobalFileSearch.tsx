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
  const opening = useRef(0);
  const [outcome, setOutcome] = useState<{ path: string; ok: boolean } | null>(null);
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
  }, [query]);
  useEffect(() => {
    setPage(null); setError('');
    opening.current++;
    setOutcome(null);
    if (!query.trim()) return;
    const timer = window.setTimeout(() => void load(), 25);
    return () => { window.clearTimeout(timer); controller.current?.abort(); controller.current = null; sequence.current++; };
  }, [query, load]);
  useEffect(() => {
    if (!query.trim()) return;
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
        void load();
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
  }, [query, load]);
  if (!query.trim()) return null;
  const fallback = error === 'unavailable'
    ? fallbackFiles.filter(file => (file.name + ' ' + file.path).toLowerCase().includes(query.trim().toLowerCase())).slice(0, 50)
    : [];

  async function openResult(path: string) {
    const openId = ++opening.current;
    setOutcome(null);
    const ok = await openLocalFolder(path);
    if (openId === opening.current) setOutcome({ path, ok });
  }

  return (
    <section aria-label={t('globalFiles.title')} className="p-2">
      <div className="flex flex-wrap items-center justify-between gap-1">
        <h2 className="text-sm font-semibold">{t('globalFiles.title')}</h2>
        {error === 'unavailable' && (
          <button type="button" className="px-3 text-sm font-semibold text-blue-700" onClick={() => void load()}>
            {t('app.retry')}
          </button>
        )}
      </div>
      <div role="status" className="text-xs text-slate-600 mt-1 mb-2">
        {loading ? t('globalFiles.loading') : error ? t(error === 'invalid' ? 'globalFiles.invalid' : 'globalFiles.unavailable') : page && (
          <>
            {t('globalFiles.status')} {t(`globalFiles.status.${page.status}`)} · {page.coverage.indexed_entries.toLocaleString()} {t('globalFiles.indexed')}
            {page.coverage.fallback_roots.length > 0 && <> · {page.coverage.fallback_roots.length} {t('globalFiles.fallback')}</>}
          </>
        )}
      </div>
      {page?.coverage.fallback_roots.map(root => <div key={root} className="text-xs text-slate-600 break-all" dir="ltr">{root}</div>)}
      {(page?.items ?? fallback).map(file => (
        <div key={file.path}>
          <button type="button" data-search-result onClick={() => void openResult(file.path)}
            title={t('common.openFolder')} className="w-full text-start rounded-lg p-2 hover:bg-blue-50">
            <span className="block text-sm font-semibold text-slate-900 break-all" dir="auto">{file.name}</span>
            <span className="block text-xs font-mono text-slate-600 break-all" dir="ltr">{file.path}</span>
          </button>
          {outcome?.path === file.path && (
            <p role={outcome.ok ? 'status' : 'alert'} className={outcome.ok ? 'notice success' : 'notice warning'}>
              {t(outcome.ok ? 'app.searchOpen' : 'app.openFailed')}
            </p>
          )}
        </div>
      ))}
      {page && !loading && !page.items.length && <p className="text-sm text-slate-600">{t('globalFiles.empty')}</p>}
      {page?.next_cursor && (
        <button type="button" disabled={loading} onClick={() => void load(page.next_cursor!)} className="show-more">
          {t('globalFiles.more')}
        </button>
      )}
    </section>
  );
}
