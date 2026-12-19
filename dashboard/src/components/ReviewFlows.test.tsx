// @vitest-environment jsdom
import React from 'react';
import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { I18nProvider } from '../i18n';
import { readActionCounts } from '../types';
import { RecycleConfirmModal } from './InteractiveModals';
import { UninstallLeftoversModal } from './StartupAndUninstallPanel';
import { SectionPromptBar } from './SectionPromptBar';
import { usePathVerification } from './usePathVerification';

const path = 'C:\\Test\\report.tmp';
const item = {
  id: 'r1', target: path, label: 'report.tmp', kind: 'recycle_file', risk: 'safe',
  size_mb: 2, exists_live: true, excluded_by_rule: false,
};
const plan = { plan_id: 'test', summary: 'Sample preview', items: [item] };

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

const leftovers = {
  app_name: 'Example', files: [{ path, size_bytes: 2_097_152, risk: 'moderate', deletable: true }],
  registry_keys: [], total_deletable_bytes: 2_097_152,
};

async function reviewLeftovers(preview = plan) {
  const fetch = vi.fn()
    .mockResolvedValueOnce(Response.json(leftovers))
    .mockResolvedValueOnce(Response.json(preview));
  vi.stubGlobal('fetch', fetch);
  const close = vi.fn();
  render(<I18nProvider><UninstallLeftoversModal target={{ name: 'Example', mode: 'leftovers' }} onClose={close} /></I18nProvider>);
  const check = await screen.findByRole('checkbox') as HTMLInputElement;
  expect(check.checked).toBe(false);
  fireEvent.click(check);
  fireEvent.click(screen.getByRole('button', { name: /Review Recycle Plan/ }));
  return { fetch, check, close };
}

it('invalidates the leftovers approval on a selection change and closes on Escape', async () => {
  const { fetch, check, close } = await reviewLeftovers();
  await screen.findByRole('button', { name: /Confirm Move/ });
  fireEvent.click(check);
  expect(screen.queryByRole('button', { name: /Confirm Move/ })).toBeNull();
  fireEvent.keyDown(window, { key: 'Escape' });
  expect(close).toHaveBeenCalledOnce();
  expect(fetch).toHaveBeenCalledTimes(2);
});

it('rejects a redirected leftover preview', async () => {
  const { fetch } = await reviewLeftovers({ ...plan, items: [{ ...item, target: path + '.other' }] });
  await screen.findByText(/Files changed/);
  expect(screen.queryByRole('button', { name: /Confirm Move/ })).toBeNull();
  expect(fetch).toHaveBeenCalledTimes(2);
});

it.each([
  [{ succeeded: 1, failed: 0 }, /Moved 1 leftover/],
  [{ succeeded: 0, failed: 1 }, /1 failed/],
  [{}, /couldn’t be confirmed/],
])('preserves valid recycle receipts across refresh and flags ambiguous ones', async (result, message) => {
  const { fetch } = await reviewLeftovers();
  fetch.mockResolvedValueOnce(Response.json(result)).mockResolvedValueOnce(Response.json(leftovers));
  fireEvent.click(await screen.findByRole('button', { name: /Confirm Move/ }));
  await screen.findByText(message);
  expect(screen.queryByRole('button', { name: /Confirm Move/ })).toBeNull();
  expect(fetch).toHaveBeenCalledTimes('succeeded' in result ? 4 : 3);
});

it('discards a pending section preview as soon as the user edits its filter', async () => {
  let release!: (value: Response) => void;
  const response = new Promise<Response>(resolve => { release = resolve; });
  const fetch = vi.fn().mockReturnValue(response);
  vi.stubGlobal('fetch', fetch);
  render(<I18nProvider><SectionPromptBar section="files" onExecuted={vi.fn()} onToast={vi.fn()} /></I18nProvider>);
  const input = screen.getByRole('textbox');
  fireEvent.change(input, { target: { value: 'test' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  expect(fetch).toHaveBeenCalledOnce();
  fireEvent.change(input, { target: { value: 'music' } });
  expect(fetch.mock.calls[0][1].signal.aborted).toBe(true);
  await act(async () => { release(Response.json(plan)); });
  expect(screen.queryByText(plan.summary)).toBeNull();
  expect(screen.queryByRole('checkbox')).toBeNull();
});

it('never reoffers a consumed plan or reports an unconfirmed section result as success', async () => {
  const fetch = vi.fn()
    .mockResolvedValueOnce(Response.json(plan))
    .mockResolvedValueOnce(Response.json({}, { status: 503 }));
  vi.stubGlobal('fetch', fetch);
  const executed = vi.fn();
  render(<I18nProvider><SectionPromptBar section="files" onExecuted={executed} onToast={vi.fn()} /></I18nProvider>);
  fireEvent.keyDown(screen.getByRole('textbox'), { key: 'Enter' });
  expect((await screen.findByRole('checkbox') as HTMLInputElement).checked).toBe(true);
  const approve = screen.getByRole('button', { name: /Confirm.*1/i });
  fireEvent.click(approve);
  await screen.findByRole('alert');
  expect(executed).not.toHaveBeenCalled();
  expect(approve.isConnected).toBe(false);
  expect((screen.getByRole('checkbox') as HTMLInputElement).disabled).toBe(true);
  expect(fetch).toHaveBeenCalledTimes(2);
});

it.each([
  [{ ...item, target: 'C:\\Test\\other.tmp' }, /Files changed/],
  [{ ...item, excluded_by_rule: true }, /No eligible items/],
  [{ ...item, exists_live: false }, /No eligible items/],
])('offers no confirmation for an outdated or blocked recycle preview', async (row, text) => {
  const fetch = vi.fn().mockResolvedValueOnce(Response.json({ ...plan, items: [row] }));
  vi.stubGlobal('fetch', fetch);
  render(<I18nProvider><RecycleConfirmModal paths={[path]} onCancel={vi.fn()} onDone={vi.fn()} /></I18nProvider>);
  await screen.findByText(text);
  expect(screen.queryByRole('button', { name: /Move to Recycle Bin/ })).toBeNull();
  expect(fetch).toHaveBeenCalledOnce();
});

it('rejects conflicting or incomplete receipts, retaining partial results', () => {
  expect(readActionCounts({ succeeded: 1, failed: 1 }, 2)).toEqual({ succeeded: 1, failed: 1 });
  expect(readActionCounts({ succeeded: 1, moved_count: 2, failed: 1 }, 2)).toBeNull();
  expect(readActionCounts({ moved_count: 2, failed_count: 0, ok: false }, 2)).toBeNull();
  expect(readActionCounts({ succeeded: 1 }, 2)).toBeNull();
  expect(readActionCounts({ succeeded: 2, failed: 0 }, 3)).toBeNull();
});

it('batches live checks at 200 and preserves the previous complete result if a batch fails', async () => {
  const paths = Array.from({ length: 405 }, (_, i) => 'C:\\Test\\' + i);
  const batches: number[] = [];
  const fetch = vi.fn(async (_url: string, init: RequestInit) => {
    const batch: string[] = JSON.parse(init.body as string).paths;
    batches.push(batch.length);
    if (batches.length === 5) return Response.json({}, { status: 503 });
    return Response.json({ exists: Object.fromEntries(batch.map(p => [p, batches.length <= 3])) });
  });
  vi.stubGlobal('fetch', fetch);
  const { result } = renderHook(() => usePathVerification(paths), { wrapper: I18nProvider });
  await act(() => result.current.verify(paths));
  expect(batches).toEqual([200, 200, 5]);
  expect(Object.keys(result.current.liveExists)).toHaveLength(405);
  await act(() => result.current.verify(paths));
  expect(result.current.failed).toBe(true);
  expect(result.current.liveExists[paths[0]]).toBe(true);
  expect(result.current.verifying).toBe(false);
});

it('requires opt-in for Git and excludes unsupported commands from the selection', async () => {
  const preview = { ...plan, items: [
    { ...item, id: 'git', kind: 'git_branch_delete', label: 'sample', target: 'sample||feature' },
    { ...item, id: 'cmd', kind: 'run_cache_clean' },
  ] };
  vi.stubGlobal('fetch', vi.fn().mockResolvedValueOnce(Response.json(preview)));
  render(<I18nProvider><SectionPromptBar section="git" onExecuted={vi.fn()} onToast={vi.fn()} /></I18nProvider>);
  fireEvent.keyDown(screen.getByRole('textbox'), { key: 'Enter' });
  const check = await screen.findByRole('checkbox') as HTMLInputElement;
  expect(check.checked).toBe(false);
  expect(screen.getByText(/Preview only/)).toBeTruthy();
  fireEvent.click(check);
  expect(screen.getByText(/bypass the Recycle Bin/)).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Confirm selected actions (1)' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: /Move to Recycle Bin/ })).toBeNull();
});

it('moves focus to the current page without navigating to the default route', async () => {
  const { default: App } = await import('../App');
  const { invalidateDatasetCache } = await import('../api');
  const original = window.location.href;
  window.history.replaceState(null, '', '/');
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    if (input === '/api/settings') return Response.json({ advanced_mode: true });
    if (input === '/api/overview') return Response.json({ summary: {} });
    return Response.json({ reports: [], packs: [], sessions: [], entries: [] });
  }));
  try {
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'Cleaners & Compress' }));
    await screen.findByText('Specialized Pro & App Cleaners');
    const skip = screen.getByRole('link', { name: 'Skip to main content' });
    skip.focus();
    fireEvent.click(skip);
    expect(document.activeElement).toBe(screen.getByRole('main'));
    expect(window.location.hash).toBe('');
    expect(window.history.state.atlasPage).toBe('cleaners');
    expect(screen.getByText('Specialized Pro & App Cleaners')).toBeTruthy();
  } finally {
    window.history.replaceState(null, '', original);
    localStorage.clear();
    invalidateDatasetCache();
  }
});

it('explains how to reopen an unauthenticated session and lets the user try again', async () => {
  const { default: App } = await import('../App');
  const { invalidateDatasetCache, resetAtlasAuthForTest } = await import('../api');
  let signedIn = false;
  const original = window.location.href;
  window.history.replaceState(null, '', '/');
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    if (!signedIn) return new Response(null, { status: 401 });
    if (input === '/api/settings') return Response.json({ advanced_mode: true });
    if (input === '/api/overview') return Response.json({ summary: {} });
    return Response.json({ reports: [], packs: [], sessions: [], entries: [] });
  }));
  try {
    render(<App />);
    const retry = await screen.findByRole('button', { name: 'Check Session Again' });
    expect(screen.getByText(/--no-browser.*--browser/)).toBeTruthy();
    signedIn = true;
    fireEvent.click(retry);
    await screen.findByRole('button', { name: 'Cleaners & Compress' });
    expect(screen.queryByText('ATLAS Session Authentication Required')).toBeNull();
  } finally {
    window.history.replaceState(null, '', original);
    localStorage.clear();
    invalidateDatasetCache();
    resetAtlasAuthForTest();
  }
});
