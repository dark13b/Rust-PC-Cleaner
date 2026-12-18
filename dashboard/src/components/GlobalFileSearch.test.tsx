// @vitest-environment jsdom
import React from 'react';
import { afterEach, expect, it, vi } from 'vitest';
import { cleanup, render, waitFor } from '@testing-library/react';
import { I18nProvider } from '../i18n';
import { GlobalFileSearch } from './GlobalFileSearch';
let publish: (version: { generation: number; revision: number }) => void;
vi.mock('../utils/storageStream', () => ({
  subscribeStorageStream: (callbacks: { onRevision: typeof publish }) => {
    publish = callbacks.onRevision;
    return () => {};
  },
}));

afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
it('aborts a superseded search and ignores its late response', async () => {
  const pending: { signal: AbortSignal; resolve: (response: Response) => void; id: string }[] = [];
  vi.stubGlobal('fetch', vi.fn((url: string, init: RequestInit) => new Promise<Response>(resolve => {
    pending.push({ signal: init.signal as AbortSignal, resolve, id: new URL(url, 'http://localhost').searchParams.get('request_id')! });
  })));
  const view = render(<I18nProvider><GlobalFileSearch query="old" /></I18nProvider>);
  await waitFor(() => expect(pending).toHaveLength(1));
  view.rerender(<I18nProvider><GlobalFileSearch query="new" /></I18nProvider>);
  await waitFor(() => expect(pending).toHaveLength(2));
  expect(pending[0].signal.aborted).toBe(true);
  const result = (id: string, name: string) => ({ ok: true, json: async () => ({ request_id: id, items: [{ id: name, name, path: name }], next_cursor: null, status: 'ready', coverage: { indexed_roots: [], fallback_roots: [], indexed_entries: 1 } }) }) as Response;
  pending[1].resolve(result(pending[1].id, 'new-result'));
  await waitFor(() => expect(view.queryAllByText('new-result')).toHaveLength(2));
  pending[0].resolve(result(pending[0].id, 'old-result'));
  await waitFor(() => expect(view.queryByText('old-result')).toBeNull());
});
import { fireEvent } from '@testing-library/react';

it('restarts at the first page when the cursor is invalidated', async () => {
  const requests: string[] = [];
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const params = new URL(url, 'http://localhost').searchParams;
    requests.push(params.get('cursor') || 'first');
    if (params.has('cursor')) return { ok: false, status: 409 };
    return { ok: true, json: async () => ({ request_id: params.get('request_id'), items: [{ id: String(requests.length), name: requests.length === 1 ? 'old page' : 'fresh page', path: 'C:\\file' }], next_cursor: requests.length === 1 ? 'cursor' : null, status: 'ready', coverage: { indexed_roots: [], fallback_roots: [], indexed_entries: 1 } }) };
  }));
  const view = render(<I18nProvider><GlobalFileSearch query="file" /></I18nProvider>);
  await waitFor(() => expect(view.queryByText('old page')).toBeTruthy());
  fireEvent.click(view.getByText('Show more'));
  await waitFor(() => expect(view.queryByText('fresh page')).toBeTruthy());
  expect(view.queryByText('old page')).toBeNull();
  expect(requests).toEqual(['first', 'cursor', 'first']);
});

it('shows partial coverage and an empty result without mixing saved files', async () => {
  vi.stubGlobal('fetch', vi.fn(async (url: string) => ({ ok: true, json: async () => ({ request_id: new URL(url, 'http://localhost').searchParams.get('request_id'), items: [], next_cursor: null, status: 'partial', coverage: { indexed_roots: [], fallback_roots: ['D:\\'], indexed_entries: 0 } }) })));
  const view = render(<I18nProvider><GlobalFileSearch query="file" fallbackFiles={[{ name: 'saved file', path: 'C:\\file' }]} /></I18nProvider>);
  await waitFor(() => expect(view.queryByText('No matching files')).toBeTruthy());
  expect(view.getByRole('status').textContent).toContain('Partial');
  expect(view.queryByText('saved file')).toBeNull();
});

it('shows saved files only when search is unavailable', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => ({ ok: false, status: 503 })));
  const view = render(<I18nProvider><GlobalFileSearch query="file" fallbackFiles={[{ name: 'saved file', path: 'C:\\file' }]} /></I18nProvider>);
  await waitFor(() => expect(view.queryByText('saved file')).toBeTruthy());
});



it('starts the request within 25 ms', async () => {
  vi.useFakeTimers();
  const fetcher = vi.fn(() => new Promise<Response>(() => {}));
  vi.stubGlobal('fetch', fetcher);
  const view = render(<I18nProvider><GlobalFileSearch query="only-indexed" /></I18nProvider>);
  await vi.advanceTimersByTimeAsync(24);
  expect(fetcher).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(fetcher).toHaveBeenCalledTimes(1);
  view.unmount();
  vi.useRealTimers();
});

it('opens a selected indexed result through the existing local endpoint', async () => {
  const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
    if (url === '/api/open-folder') return { ok: true };
    return { ok: true, json: async () => ({ request_id: new URL(url, 'http://localhost').searchParams.get('request_id'), items: [{ id: '1', name: 'target.txt', path: 'C:\\test\\target.txt' }], next_cursor: null, status: 'ready', coverage: { indexed_roots: [], fallback_roots: [], indexed_entries: 1 } }) };
  });
  vi.stubGlobal('fetch', fetcher);
  const view = render(<I18nProvider><GlobalFileSearch query="target" /></I18nProvider>);
  fireEvent.click(await view.findByText('target.txt'));
  expect(fetcher).toHaveBeenCalledWith('/api/open-folder', expect.objectContaining({ method: 'POST', body: JSON.stringify({ path: 'C:\\test\\target.txt' }) }));
});


it('catches a live revision during the first request without mixing it with the page cursor', async () => {
  let release!: () => void;
  const wait = new Promise<void>(resolve => { release = resolve; });
  const fetcher = vi.fn(async (url: string) => {
    const id = new URL(url, 'http://localhost').searchParams.get('request_id');
    if (id === '1') await wait;
    return { ok: true, json: async () => ({
      request_id: id, generation: 1, revision: 1, live_generation: 7, live_revision: Number(id),
      items: [{ id, name: 'file-' + id, path: 'root/' + id }], status: 'ready',
      coverage: { indexed_roots: [], fallback_roots: [], indexed_entries: 1 },
    }) };
  });
  vi.stubGlobal('fetch', fetcher);
  const view = render(<I18nProvider><GlobalFileSearch query="file" /></I18nProvider>);
  await waitFor(() => expect(fetcher).toHaveBeenCalledTimes(1));
  publish({ generation: 7, revision: 2 });
  release();
  expect(await view.findByText('file-2')).toBeTruthy();
  expect(view.queryByText('file-1')).toBeNull();
  expect(fetcher).toHaveBeenCalledTimes(2);
});
