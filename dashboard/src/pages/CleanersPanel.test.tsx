// @vitest-environment jsdom
import React from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { I18nProvider } from '../i18n';
import { CleanersPanel } from './CleanersAndOrganizer';

const rows = ['Editor', 'Browser', 'Archive', 'Command', 'System'].map((label, i) => ({
  label, id: label, path: 'C:\\Example\\' + label, risk: i === 2 ? 'moderate' : 'safe',
  action_kind: i === 3 ? 'package_cache_cmd' : 'recycle_dir', requires_admin: i === 4,
  preselected: true, size_bytes: (i + 1) * 1024 ** 3,
}));
const report = { reports: [{ cleaner: 'temp', items: rows }] };
const plan = { plan_id: 'first', items: rows.slice(0, 2).map(row => ({
  id: row.id, label: row.label, target: row.path, kind: row.action_kind,
  size_mb: row.size_bytes / 1024 ** 2, exists_live: true, excluded_by_rule: false,
})) };
const button = (name: RegExp) => screen.getByRole('button', { name }) as HTMLButtonElement;
const change = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });
it('lets a new profile choose a scan without starting an expensive scan on mount', async () => {
  const fetch = vi.fn().mockResolvedValueOnce(Response.json(report));
  const diskScan = vi.fn();
  vi.stubGlobal('fetch', fetch);
  render(<I18nProvider><CleanersPanel simpleMode firstRun onScan={diskScan} /></I18nProvider>);
  expect(fetch).not.toHaveBeenCalled();
  expect(button(/Scan My PC/).disabled).toBe(false);
  fireEvent.click(button(/Check for cleanup candidates/));
  expect(await screen.findByText('3.00 GB selected')).toBeTruthy();
  expect(fetch).toHaveBeenCalledOnce();
  expect(diskScan).not.toHaveBeenCalled();
});

async function start() {
  const fetch = vi.fn().mockResolvedValueOnce(Response.json(report));
  vi.stubGlobal('fetch', fetch);
  render(<I18nProvider><CleanersPanel simpleMode /></I18nProvider>);
  expect(await screen.findByText('3.00 GB selected')).toBeTruthy();
  return fetch;
}

it('counts only eligible, low-risk defaults and previews exactly the visible IDs', async () => {
  const fetch = await start();
  expect((screen.getByLabelText('Select Command') as HTMLInputElement).disabled).toBe(true);
  fireEvent.click(screen.getByLabelText('Select Browser'));
  expect(screen.getByText('1.00 GB selected')).toBeTruthy();
  fireEvent.click(button(/Clear selection/));
  expect(button(/Review selection/).disabled).toBe(true);
  fireEvent.click(button(/Select recommended/));
  fireEvent.click(button(/^Filters/));
  change('Include pattern', '*Browser*');
  expect(screen.getByText('2.00 GB selected')).toBeTruthy();
  fetch.mockResolvedValueOnce(Response.json({ ...plan, items: [plan.items[1]] }));
  fireEvent.click(button(/Review selection/));
  await screen.findByText('Review before moving');
  expect(JSON.parse(fetch.mock.calls[1][1].body)).toEqual({ min_age_days: 7, selected_candidate_ids: ['Browser'] });
  fireEvent.click(button(/Deselect Matching/));
  expect(screen.queryByText('Review before moving')).toBeNull();
  expect(button(/Review selection/).disabled).toBe(true);
  expect(fetch).toHaveBeenCalledTimes(2);
});

it('discards a late plan after an edit and rejects out-of-range age and stale candidates', async () => {
  const fetch = await start();
  let finish!: (response: Response) => void;
  fetch.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  fireEvent.click(button(/Review selection/));
  fireEvent.click(screen.getByLabelText('Select Browser'));
  expect(fetch.mock.calls[1][1].signal.aborted).toBe(true);
  await act(async () => finish(Response.json(plan)));
  expect(screen.queryByText('Review before moving')).toBeNull();
  change('Minimum age (days)', '366');
  expect(button(/Rescan cleaners/).disabled).toBe(true);
  change('Minimum age (days)', '14');
  expect(button(/Review selection/).disabled).toBe(true);
  fetch.mockResolvedValueOnce(Response.json(report));
  fireEvent.click(button(/Rescan cleaners/));
  await screen.findByText('3.00 GB selected');
  fetch.mockResolvedValueOnce(Response.json({ ...plan, items: plan.items.map(item => ({ ...item, target: 'different' })) }));
  fireEvent.click(button(/Review selection/));
  expect((await screen.findByRole('alert')).textContent).toContain('Rescan and review');
  expect(screen.queryByText('Review before moving')).toBeNull();
});

it('retires a visible review on age, filter or bulk-selection changes', async () => {
  const fetch = await start();
  for (const edit of [
    () => fireEvent.click(button(/Clear selection/)),
    () => { fireEvent.click(button(/^Filters/)); change('Include pattern', 'Editor'); },
    () => change('Minimum age (days)', '30'),
  ]) {
    fetch.mockResolvedValueOnce(Response.json(plan));
    fireEvent.click(button(/Review selection/));
    await screen.findByText('Review before moving');
    edit();
    expect(screen.queryByText('Review before moving')).toBeNull();
    if (screen.queryByText('Reset filters')) fireEvent.click(button(/Reset filters/));
    if (!button(/Select recommended/).disabled) fireEvent.click(button(/Select recommended/));
  }
  expect(fetch).toHaveBeenCalledTimes(4);
});

it.each([
  [{ moved_count: 1, failed_count: 1 }, 'Moved 1 of 2'],
  [{}, 'couldn’t be confirmed'],
  [{ moved_count: 2, failed_count: 0, ok: false }, 'couldn’t be confirmed'],
])('reports an incomplete or ambiguous receipt without a second submit', async (receipt, expected) => {
  const fetch = await start();
  fetch.mockResolvedValueOnce(Response.json(plan)).mockResolvedValueOnce(Response.json(receipt))
    .mockResolvedValueOnce(Response.json(report));
  fireEvent.click(button(/Review selection/));
  await screen.findByText('Review before moving');
  fireEvent.click(button(/Move to Recycle Bin \(2\)/));
  expect((await screen.findByRole('alert')).textContent).toContain(expected);
  expect(screen.queryByText('Review before moving')).toBeNull();
  expect(fetch.mock.calls.filter(([url]) => url === '/api/recycle')).toHaveLength(1);
});
