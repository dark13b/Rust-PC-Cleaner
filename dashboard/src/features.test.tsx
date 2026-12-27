// @vitest-environment jsdom
import React from 'react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, cleanup, fireEvent, waitFor } from '@testing-library/react';
import { I18nProvider } from './i18n';
import App from './App';
import { DuplicatesPage } from './pages/DuplicatesPage';
import { DiskMapPage } from './pages/DiskMapPage';
import { QuickCleanPage } from './pages/QuickCleanPage';
import { RecycleConfirmModal } from './components/InteractiveModals';
import { invalidateDatasetCache, useDataset } from './api';
import { CleanersPanel, FolderCompressionPanel } from './pages/CleanersAndOrganizer';
import { applySmartDuplicateRule, canToggleDuplicateFolder } from './utils/duplicateRules';
import { buildWizTreeCsvRows, buildStandaloneHtmlReport } from './utils/exportReport';
import { buildOrganizerMovePlan } from './utils/organizerPlan';
import { compileSafePattern, EMPTY_PRECISION_FILTER, filterPrecisionItems } from './components/PrecisionFilterBar';
import { parseSseBuffer, subscribeStorageStream } from './utils/storageStream';
import {
  buildPageReport,
  renderReportCsv,
  renderReportMarkdown,
  renderReportPrintableHtml,
} from './utils/pageReport';
import { AtlasBundle, DEFAULT_ATLAS_SETTINGS, PageId } from './types';

const SAMPLE_BUNDLE: AtlasBundle = {
  summary: { machine_name: 'WORKSTATION-1', health_scores: { overall: 88 }, kpis: { estimated_recoverable_gb: 14.2 } },
  system_inventory: {},
  hardware_health: {},
  performance: {},
  storage: {
    generated_at: '2026-04-01T00:00:00Z',
    summary: { total_used_gb: 420, total_free_gb: 580 },
    hierarchy: [
      { name: 'C:', path: 'C:\\', gb: 420, files: 9000, children: [{ name: 'Users', path: 'C:\\Users', gb: 210, files: 4000 }] },
    ],
    largest_dirs: [{ name: 'Downloads', path: 'C:\\Users\\Me\\Downloads', gb: 45, files: 120 }],
    largest_files: [{ name: 'iso.img', path: 'C:\\Users\\Me\\Downloads\\iso.img', bytes: 5368709120, mtime: '2026-03-01T00:00:00Z' }],
  },
  duplicates: { summary: { verified_groups_count: 3, total_recoverable_gb: 2.4 }, duplicate_folders: [] },
  forgotten_files: {},
  projects: {},
  unnecessary_files: {},
  git_repos: {},
  worktrees: {},
  ai_workspaces: {},
  dev_dependencies: {},
  applications: {},
  os_health: {},
  security: {},
  classification: {},
  cleanup_plan: {},
  tools_registry: {},
  audit_history: { snapshots: [{ kpis: { total_used_gb: 420 } }, { kpis: { total_used_gb: 405 } }] },
};

describe('Dashboard Feature Suite (#23, #24, #25, #26, #52, #53, #62, #65)', () => {
  beforeEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('#53 smart duplicate rules enforce keep-at-least-one and deterministic tie-breaking', () => {
    const groups = [
      {
        hash_sha256: 'g1',
        recoverable_mb: 100,
        files: [
          { name: 'a.jpg', path: 'D:\\Long\\Nested\\Path\\a_1920x1080.jpg', mtime: '2025-01-01T00:00:00Z', width: 1920, height: 1080 },
          { name: 'a.jpg', path: 'D:\\a_3840x2160.jpg', mtime: '2026-01-01T00:00:00Z', width: 3840, height: 2160 },
          { name: 'a.jpg', path: 'D:\\Keep\\a.jpg', mtime: '2025-06-01T00:00:00Z', width: 1280, height: 720 },
        ],
      },
    ];

    const newest = applySmartDuplicateRule(groups, 'keep_newest');
    expect(newest.keptByGroup.g1).toBe('D:\\a_3840x2160.jpg');
    expect(newest.totalSelected).toBe(2);
    expect(newest.selectedPaths['D:\\a_3840x2160.jpg']).toBeUndefined();

    const oldest = applySmartDuplicateRule(groups, 'keep_oldest');
    expect(oldest.keptByGroup.g1).toBe('D:\\Long\\Nested\\Path\\a_1920x1080.jpg');
    expect(oldest.totalSelected).toBe(2);

    const shortest = applySmartDuplicateRule(groups, 'keep_shortest_path');
    expect(shortest.keptByGroup.g1).toBe('D:\\Keep\\a.jpg');

    const hiRes = applySmartDuplicateRule(groups, 'keep_highest_resolution');
    expect(hiRes.keptByGroup.g1).toBe('D:\\a_3840x2160.jpg');

    const prefFolder = applySmartDuplicateRule(groups, 'prefer_folder', { preferredFolder: 'D:\\Keep' });
    expect(prefFolder.keptByGroup.g1).toBe('D:\\Keep\\a.jpg');
  });

  it('#53 resolves ties consistently even if input order changes and skips a lone live copy', () => {
    const files = [{ path: 'D:/b' }, { path: 'D:/a' }];
    for (const ordered of [files, [...files].reverse()]) {
      const groups = [{ hash_sha256: 'tie', files: ordered }];
      const result = applySmartDuplicateRule(groups, 'keep_newest');
      expect(result.keptByGroup.tie).toBe('D:/a');
      expect(result.selectedPaths).toEqual({ 'D:/b': true });
      expect(applySmartDuplicateRule(groups, 'keep_newest', {
        liveExists: { 'D:/a': false },
      }).totalSelected).toBe(0);
    }
  });

  it('#53 protects the preset survivor when manually editing the selection', () => {
    const onRecycle = vi.fn();
    const group = {
      hash_sha256: 'same', copies: 2, recoverable_mb: 1,
      files: [
        { name: 'old.jpg', path: 'D:/old.jpg', mtime: '2025-01-01', is_recommended_keep: true },
        { name: 'new.jpg', path: 'D:/new.jpg', mtime: '2026-01-01' },
      ],
    };
    const view = render(
      <I18nProvider>
        <DuplicatesPage
          bundle={{ ...SAMPLE_BUNDLE, duplicates: { verified_groups: [group] } }}
          favorites={[]} onToggleFavorite={vi.fn()} onNavigate={vi.fn()}
          onInspectPath={vi.fn()} onRequestRecycle={onRecycle}
        />
      </I18nProvider>
    );
    fireEvent.click(view.getByRole('button', { name: 'Keep Newest' }));
    fireEvent.click(view.getByText('old.jpg').closest('button')!);
    const checkbox = view.getByRole('checkbox') as HTMLInputElement;
    expect(checkbox.checked).toBe(true);
    expect(checkbox.getAttribute('aria-label')).toContain('D:/old.jpg');
    fireEvent.click(checkbox);
    expect(view.queryByRole('button', { name: /Clear Selection/i })).toBeNull();
    fireEvent.click(checkbox);
    fireEvent.click(view.getByRole('button', { name: /move 1 selected to recycle bin/i }));
    expect(onRecycle).toHaveBeenCalledWith(['D:/old.jpg'], true);
  });

  it('#25 duplicate folder selection enforces keep-at-least-one invariant', () => {
    const fg = {
      merkle_hash: 'm1',
      file_count: 5,
      total_bytes: 5000,
      total_mb: 0.01,
      recoverable_bytes: 5000,
      recoverable_mb: 0.01,
      folders: ['D:\\A', 'D:\\B'],
    };
    expect(canToggleDuplicateFolder(fg, 'D:\\B', {}, true)).toBe(true);
    // Selecting D:\A when D:\B is already selected would select ALL folders -> blocked
    expect(canToggleDuplicateFolder(fg, 'D:\\A', { 'D:\\B': true }, true)).toBe(false);
    // Deselecting is always allowed
    expect(canToggleDuplicateFolder(fg, 'D:\\B', { 'D:\\B': true }, false)).toBe(true);
  });

  it('#52 generates WizTree-compatible CSV rows and 100% self-contained offline HTML report', () => {
    const rows = buildWizTreeCsvRows(SAMPLE_BUNDLE);
    expect(rows.length).toBeGreaterThan(0);
    expect(Object.keys(rows[0])).toEqual(['Path', 'Size', 'Allocated', 'Files', 'Folders', 'Modified']);

    const html = buildStandaloneHtmlReport(SAMPLE_BUNDLE, 'okabe-ito');
    expect(html).toContain('<!DOCTYPE html>');
    expect(html).toContain('<svg ');
    expect(html).toContain('WORKSTATION-1');
    expect(html).toContain('+15 GB');
    // Zero outbound CDN links (ignore xmlns SVG namespace)
    const withoutXmlns = html.replace(/xmlns="http:\/\/www\.w3\.org\/2000\/svg"/g, '');
    expect(withoutXmlns).not.toMatch(/https?:\/\//i);
  });

  it('#62 Smart Folder Organizer resolves collisions safely without overwriting existing files', () => {
    const moves = buildOrganizerMovePlan(
      [
        { name: 'report.pdf', path: 'C:\\Downloads\\report.pdf', sizeBytes: 1024, mtime: '2026-02-10T00:00:00Z' },
        { name: 'photo.png', path: 'C:\\Downloads\\photo.png', sizeBytes: 2048, mtime: '2026-02-10T00:00:00Z' },
      ],
      { mode: 'category', targetRoot: 'C:\\Downloads' },
      ['C:\\Downloads\\Documents\\report.pdf']
    );
    expect(moves).toHaveLength(2);
    expect(moves[0].destPath).toBe('C:\\Downloads\\Documents\\report (1).pdf');
    expect(moves[0].collisionResolved).toBe(true);
    expect(moves[1].destPath).toBe('C:\\Downloads\\Images\\photo.png');
    expect(moves[1].collisionResolved).toBe(false);
  });

  it('#65 Precision Filter supports extension/size/age/folder/glob/regex and rejects ReDoS patterns', () => {
    const items = [
      { id: '1', path: 'C:\\Temp\\debug.log', sizeBytes: 50 * 1_048_576, ageDays: 40 },
      { id: '2', path: 'C:\\Work\\contract.pdf', sizeBytes: 2 * 1_048_576, ageDays: 5 },
    ];

    const filtered = filterPrecisionItems(items, {
      ...EMPTY_PRECISION_FILTER,
      includeExts: '.log',
      minSizeMb: '10',
      minAgeDays: '30',
      folderScope: 'C:\\Temp',
    });
    expect(filtered.error).toBeNull();
    expect(filtered.matched.map((m) => m.id)).toEqual(['1']);

    // ReDoS nested quantifier rejected
    const redos = compileSafePattern('(a+)+$', 'regex');
    expect(redos.matcher).toBeNull();
    expect(redos.error).toMatch(/ReDoS/i);
  });

  it('#26 SSE parser and token-safe stream never leak token in URL', async () => {
    const parsed = parseSseBuffer('event: status\ndata: {"usn_active":true}\n\nevent: delta\ndata: {"path":"C:\\\\Temp","delta_bytes":1024}\n\n');
    expect(parsed.events).toHaveLength(2);
    expect(parsed.events[0].event).toBe('status');
    expect(parsed.events[1].event).toBe('delta');

    const fetchSpy = vi.fn().mockResolvedValue(new Response(null, { status: 404 }));
    vi.stubGlobal('fetch', fetchSpy);

    const states: string[] = [];
    const unsub = subscribeStorageStream({
      onStateChange: (s) => states.push(s),
      onDelta: vi.fn(),
    });

    await waitFor(() => expect(fetchSpy).toHaveBeenCalled());
    const [url] = fetchSpy.mock.calls[0];
    expect(String(url)).toBe('/api/storage/stream');
    expect(String(url)).not.toContain('token');
    unsub();
  });

  it('#23 CleanersPanel renders loading, error, empty, and plan-preview states', async () => {
    // Error state
    vi.stubGlobal('fetch', vi.fn().mockRejectedValueOnce(new Error('Backend offline')));
    const errRender = render(
      <I18nProvider>
        <CleanersPanel />
      </I18nProvider>
    );
    await waitFor(() => expect(errRender.getByRole('alert').textContent).toContain('Backend offline'));
    cleanup();

    // Populated + plan preview state
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            generated_at: '2026-04-01T00:00:00Z',
            total_cleanable_bytes: 52428800,
            total_cleanable_mb: 50,
            total_items: 1,
            reports: [
              {
                cleaner: 'packages',
                min_age_days: 7,
                scanned_roots: [],
                total_cleanable_bytes: 52428800,
                total_cleanable_mb: 50,
                item_count: 1,
                info_items: [],
                notes: [],
                items: [
                  {
                    id: 'PKG-1',
                    cleaner: 'packages',
                    subcategory: 'npm',
                    label: 'npm cache',
                    path: 'C:\\Users\\Me\\AppData\\Local\\npm-cache',
                    size_bytes: 52428800,
                    size_mb: 50,
                    risk: 'safe',
                    preselected: true,
                    action_kind: 'recycle_dir',
                    requires_admin: false,
                    info_only: false,
                    reason: 'Reproducible package cache',
                    is_dir: true,
                  },
                ],
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            plan_id: 'PLAN-CLEAN-1',
            items: [{ id: 'PKG-1', kind: 'recycle_dir', label: 'npm cache', exists_live: true, excluded_by_rule: false, target: 'C:\\Users\\Me\\AppData\\Local\\npm-cache', size_mb: 50 }],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        )
      );
    vi.stubGlobal('fetch', fetchMock);

    const view = render(
      <I18nProvider>
        <CleanersPanel />
      </I18nProvider>
    );
    await waitFor(() => expect(view.getByText('npm cache')).toBeTruthy());

    fireEvent.click(view.getByRole('button', { name: /Preview Dry-Run Plan \(1\)/i }));
    await waitFor(() => expect(view.getByText(/PLAN-CLEAN-1/)).toBeTruthy());
  });

  it('reviews every recycle row and sends only the eligible reviewed IDs', async () => {
    const rows = Array.from({ length: 101 }, (_, index) => ({
      id: `REC-${index}`, kind: 'recycle_file', label: `fixture-${index}.tmp`,
      target: `C:\\Temp\\fixture-${index}.tmp`, exists_live: true, excluded_by_rule: false,
      size_mb: 1, blocked_reason: index === 50 ? 'Excluded by policy' : null,
    }));
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ plan_id: 'plan_test', items: rows })))
      .mockResolvedValueOnce(new Response(JSON.stringify({ moved_count: 100, failed_count: 0 })));
    vi.stubGlobal('fetch', fetchMock);
    const view = render(
      <I18nProvider>
        <RecycleConfirmModal paths={rows.map((row) => row.target)} groupHash="group-test"
          onCancel={vi.fn()} onDone={vi.fn()} />
      </I18nProvider>,
    );
    await waitFor(() => expect(view.getByText(rows[100].target)).toBeTruthy());
    expect(view.getByText(/Excluded by policy/)).toBeTruthy();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(JSON.parse(fetchMock.mock.calls[0][1].body).group_hash).toBe('group-test');
    fireEvent.click(view.getByRole('button', { name: /Move to Recycle Bin \(100\)/i }));
    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(2));
    expect(JSON.parse(fetchMock.mock.calls[1][1].body)).toEqual({
      confirmed: true, plan_id: 'plan_test',
      item_ids: rows.filter((row) => !row.blocked_reason).map((row) => row.id),
    });
  });

  it('#24 FolderCompressionPanel wires preview, execute, and undo endpoints', async () => {
    const preview = (plan_id: string) => new Response(JSON.stringify({
      plan_id,
      item_id: 'CMP-1',
      algorithm: 'XPRESS8K',
      preview: {
        path: 'D:\\Archives',
        canonical_path: 'D:\\Archives',
        volume_root: 'D:\\',
        filesystem: 'NTFS',
        min_age_days: 90,
        file_count: 120,
        logical_bytes: 2147483648,
        allocated_bytes: 2147483648,
        estimated_saved_bytes: 644245094,
        estimated_saved_mb: 614.4,
        command_preview: 'compact /C /S:"D:\\Archives" /I /EXE:LZX',
        undo_command_preview: 'compact /U /S:"D:\\Archives" /I',
        eligible_by_age: true,
      },
    }));
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(preview('PLAN-EDIT'))
      .mockResolvedValueOnce(preview('PLAN-REJECT'))
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ failed: 1, succeeded: 0, logs: [
          { id: 'CMP-1', ok: false, message: 'Compression blocked by policy' },
        ] }), { status: 200 })
      )
      .mockResolvedValueOnce(preview('PLAN-SUCCESS'))
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ failed: 0, succeeded: 1, measured_freed_mb: 0, logs: [
          { id: 'CMP-1', ok: true, measured_saved_mb: 610 },
        ] }), {
          status: 200,
        })
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ ok: false, message: 'Undo blocked by policy' }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        })
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        })
      );
    vi.stubGlobal('fetch', fetchMock);

    const view = render(
      <I18nProvider>
        <FolderCompressionPanel />
      </I18nProvider>
    );
    fireEvent.change(view.getByLabelText('Folder path to compress'), { target: { value: 'D:\\Archives' } });
    fireEvent.click(view.getByRole('button', { name: /Preview LZX Savings/i }));
    await waitFor(() => expect(view.getByText(/compact \/C/)).toBeTruthy());
    fireEvent.change(view.getByRole('spinbutton'), { target: { value: '91' } });
    expect(view.queryByRole('button', { name: /Execute LZX Compression/i })).toBeNull();
    fireEvent.click(view.getByRole('button', { name: /Preview LZX Savings/i }));
    await view.findByRole('button', { name: /Execute LZX Compression/i });

    fireEvent.click(view.getByRole('button', { name: /Execute LZX Compression/i }));
    expect(await view.findByText('Compression blocked by policy')).toBeTruthy();
    expect(view.queryByText(/Compression executed cleanly/i)).toBeNull();
    expect(view.queryByRole('button', { name: /1-Click Undo/i })).toBeNull();
    fireEvent.click(view.getByRole('button', { name: /Preview LZX Savings/i }));
    await view.findByRole('button', { name: /Execute LZX Compression/i });

    fireEvent.click(view.getByRole('button', { name: /Execute LZX Compression/i }));
    expect(await view.findByText(/Actual measured saved: 610 MB/i)).toBeTruthy();
    fireEvent.click(view.getByRole('button', { name: /1-Click Undo/i }));
    expect(await view.findByText('Undo blocked by policy')).toBeTruthy();
    expect(view.queryByText(/restored to uncompressed state/i)).toBeNull();

    fireEvent.click(view.getByRole('button', { name: /1-Click Undo/i }));
    await waitFor(() => expect(view.getByText(/restored to uncompressed state/i)).toBeTruthy());
  });

  it('P0.1 Simple Mode defaults to 4 nav views and toggling Advanced Mode unlocks 20 views and persists settings', async () => {
    localStorage.removeItem('atlas_advanced_mode');
    const fetchMock = vi.fn().mockImplementation((input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.includes('/api/bundle')) {
        return Promise.resolve(new Response(JSON.stringify(SAMPLE_BUNDLE), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      if (url.includes('/api/settings') && init?.method === 'PUT') {
        return Promise.resolve(new Response(String(init.body || '{}'), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      if (url.includes('/api/settings')) {
        return Promise.resolve(new Response(JSON.stringify({ advanced_mode: false, exclusions: [], min_project_age_days: 14, ignored_duplicate_groups: [], font_scale: 100, reduced_motion: false }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      if (url.includes('/api/cleaners/scan')) {
        return Promise.resolve(new Response(JSON.stringify({ generated_at: '2026-04-01T00:00:00Z', total_cleanable_bytes: 0, total_cleanable_mb: 0, total_items: 0, reports: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      if (url.includes('/api/history')) {
        return Promise.resolve(new Response(JSON.stringify({ sessions: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      if (url.includes('/api/snapshots/diff')) {
        return Promise.resolve(new Response(JSON.stringify({ available: false, snapshot_count: 0, entries: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      return Promise.resolve(new Response(JSON.stringify({}), { status: 200, headers: { 'Content-Type': 'application/json' } }));
    });
    vi.stubGlobal('fetch', fetchMock);

    const view = render(<App />);
    const nav = await waitFor(() => view.getByRole('navigation', { name: /Main navigation/i }));
    expect(nav.querySelectorAll('button')).toHaveLength(4);

    // Toggle to Advanced Mode
    fireEvent.click(view.getByRole('button', { name: /^Advanced$/i }));
    await waitFor(() => expect(nav.querySelectorAll('button')).toHaveLength(20));
    expect(localStorage.getItem('atlas_advanced_mode')).toBe('true');

    // Navigate to an Advanced-only route (Hardware Health) then toggle back to Simple Mode -> redirects to Quick Clean
    fireEvent.click(view.getByRole('button', { name: /Hardware Health/i }));
    fireEvent.click(view.getByRole('button', { name: /^Simple$/i }));
    await waitFor(() => expect(nav.querySelectorAll('button')).toHaveLength(4));
    expect(view.getByRole('heading', { level: 1 }).textContent).toContain('Quick Clean');
    expect(localStorage.getItem('atlas_advanced_mode')).toBe('false');
  });

  it('P0.3 DiskMapPage auto-drills into largest populated drive and renders drive pills and Top 10 Space Hogs', () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(null, { status: 404 })));
    const view = render(
      <I18nProvider>
        <DiskMapPage
          bundle={SAMPLE_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
        />
      </I18nProvider>
    );
    // Auto-drilled into C:\ -> shows its child 'Users' in folder list
    expect(view.getAllByText('Users').length).toBeGreaterThan(0);
    // Drive selector pills present
    expect(view.getByRole('button', { name: /All Local Drives/i })).toBeTruthy();
    // Top 10 Space Hogs present
    expect(view.getByText('Top 10 Space Hogs')).toBeTruthy();
    expect(view.getByText('Downloads')).toBeTruthy();
  });

  it('P1.2 useDataset fetches /api/data/{name} with query params, caches, and refetches on invalidation', async () => {
    invalidateDatasetCache();
    let callCount = 0;
    const fetchMock = vi.fn().mockImplementation((input: RequestInfo | URL) => {
      callCount += 1;
      const url = String(input);
      return Promise.resolve(
        new Response(JSON.stringify({ url, callCount }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        })
      );
    });
    vi.stubGlobal('fetch', fetchMock);

    function Harness() {
      const { data, loading } = useDataset<{ url: string; callCount: number }>('storage', { offset: 0, limit: 10 });
      if (loading) return <div>loading</div>;
      return <div data-testid="ds">{data ? `${data.url}#${data.callCount}` : 'empty'}</div>;
    }

    const view = render(<Harness />);
    await waitFor(() =>
      expect(view.getByTestId('ds').textContent).toBe('/api/data/storage?offset=0&limit=10#1')
    );

    // Invalidating cache triggers a fresh fetch
    invalidateDatasetCache('storage');
    await waitFor(() =>
      expect(view.getByTestId('ds').textContent).toBe('/api/data/storage?offset=0&limit=10#2')
    );
  });

  it('P1.2 App boots from /api/overview and lazily fetches /api/data/storage on Disk Map navigation', async () => {
    invalidateDatasetCache();
    localStorage.removeItem('atlas_advanced_mode');
    const requestedUrls: string[] = [];
    const fetchMock = vi.fn().mockImplementation((input: RequestInfo | URL) => {
      const url = String(input);
      requestedUrls.push(url);
      if (url.includes('/api/overview')) {
        return Promise.resolve(
          new Response(
            JSON.stringify({
              summary: SAMPLE_BUNDLE.summary,
              storage_summary: { drives: [{ drive: 'C:', used_percent: 42 }], summary: { total_files_inspected: 9000 } },
              duplicates_summary: { group_count: 3, total_wasted_bytes: 2576980377 },
              cleanup_summary: { total_recoverable_gb: 14.2 },
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } }
          )
        );
      }
      if (url.includes('/api/data/storage')) {
        return Promise.resolve(
          new Response(JSON.stringify(SAMPLE_BUNDLE.storage), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          })
        );
      }
      if (url.includes('/api/settings')) {
        return Promise.resolve(
          new Response(JSON.stringify({ advanced_mode: false, exclusions: [], min_project_age_days: 14, ignored_duplicate_groups: [], font_scale: 100, reduced_motion: false }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          })
        );
      }
      if (url.includes('/api/cleaners/scan')) {
        return Promise.resolve(new Response(JSON.stringify({ generated_at: '2026-04-01T00:00:00Z', total_cleanable_bytes: 0, total_cleanable_mb: 0, total_items: 0, reports: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      if (url.includes('/api/history')) {
        return Promise.resolve(new Response(JSON.stringify({ sessions: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      if (url.includes('/api/snapshots/diff')) {
        return Promise.resolve(new Response(JSON.stringify({ available: false, snapshot_count: 0, entries: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      }
      return Promise.resolve(new Response(JSON.stringify({}), { status: 200, headers: { 'Content-Type': 'application/json' } }));
    });
    vi.stubGlobal('fetch', fetchMock);

    const view = render(<App />);
    await waitFor(() => expect(view.getByRole('heading', { level: 1 }).textContent).toContain('Quick Clean'));
    // Booted via /api/overview without hitting /api/bundle
    expect(requestedUrls.some((u) => u.includes('/api/overview'))).toBe(true);
    expect(requestedUrls.some((u) => u.includes('/api/bundle'))).toBe(false);

    // Navigating to Disk Map triggers lazy GET /api/data/storage
    fireEvent.click(view.getByRole('button', { name: /Disk Map/i }));
    await waitFor(() => expect(requestedUrls.some((u) => u.includes('/api/data/storage'))).toBe(true));
  });

  it('P1.2 DiskMapPage drills into deep folder via /api/index/children?path=...&limit=100', async () => {
    const fetchMock = vi.fn().mockImplementation((input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/index/children')) {
        return Promise.resolve(
          new Response(
            JSON.stringify({
              path: 'C:\\Users',
              children: [
                { name: 'Me', path: 'C:\\Users\\Me', bytes: 107374182400, gb: 100, files: 2000, is_dir: true },
              ],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } }
          )
        );
      }
      return Promise.resolve(new Response(null, { status: 404 }));
    });
    vi.stubGlobal('fetch', fetchMock);

    const onInspect = vi.fn();
    const view = render(
      <I18nProvider>
        <DiskMapPage
          bundle={SAMPLE_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={onInspect}
          onRequestRecycle={vi.fn()}
        />
      </I18nProvider>
    );

    // Click 'Users' folder card (has no in-memory children) -> fetches /api/index/children
    const usersLabels = view.getAllByText('Users');
    fireEvent.click(usersLabels[usersLabels.length - 1]);

    await waitFor(() => expect(view.getAllByText('Me').length).toBeGreaterThan(0));
    expect(fetchMock.mock.calls.some(([u]) => String(u).includes('/api/index/children?path=C%3A%5CUsers&limit=100'))).toBe(true);
    expect(onInspect).not.toHaveBeenCalled();
  });

  it('Audit #2 DiskMapPage renders Treemap tiles for <50 MB folders without going blank', () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(null, { status: 404 })));
    const smallBundle: AtlasBundle = {
      ...SAMPLE_BUNDLE,
      storage: {
        ...SAMPLE_BUNDLE.storage,
        hierarchy: [
          {
            name: 'C:',
            path: 'C:\\',
            gb: 0.03,
            bytes: 32_505_856,
            files: 40,
            children: [
              { name: 'SmallDocs', path: 'C:\\SmallDocs', bytes: 20_971_520, gb: 0.0195, files: 18, is_dir: true },
              { name: 'TinyLogs', path: 'C:\\TinyLogs', bytes: 11_534_336, gb: 0.0107, files: 22, is_dir: true },
            ],
          },
        ],
      },
    };

    const view = render(
      <I18nProvider>
        <DiskMapPage
          bundle={smallBundle}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
        />
      </I18nProvider>
    );

    const treemap = view.getByRole('img', { name: /Treemap/i });
    const tiles = treemap.querySelectorAll('g[role="button"]');
    expect(tiles.length).toBe(2);
    expect(treemap.textContent).toContain('SmallDocs');
    expect(treemap.textContent).toContain('TinyLogs');
  });

  it('Quick Clean never offers to move a snapshot estimate before a live review', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({
            generated_at: '2026-04-01T00:00:00Z',
            total_cleanable_bytes: 0,
            total_cleanable_mb: 0,
            total_items: 0,
            reports: [],
            available: false,
            snapshot_count: 0,
            entries: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        )
      )
    );

    const onRescan = vi.fn();
    const reclaimBundle: AtlasBundle = {
      ...SAMPLE_BUNDLE,
      storage: {
        ...SAMPLE_BUNDLE.storage,
        summary: { total_used_gb: 420, total_free_gb: 580, total_files_inspected: 5000 },
      },
      cleanup_plan: {
        totals: { safe_gb: 4.5, total_recoverable_gb: 4.5 },
      },
    };

    const view = render(
      <I18nProvider>
        <QuickCleanPage
          bundle={reclaimBundle}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          onTriggerRescan={onRescan}
        />
      </I18nProvider>
    );

    expect(view.getByText('Checking for cleanup candidates…')).toBeTruthy();
    expect(view.queryByText(/4.50 GB selected/)).toBeNull();
    expect(view.queryByRole('button', { name: /Review selection/ })).toBeNull();
    expect(view.getByText('Compress a folder')).toBeTruthy();
    expect(await view.findByText('No eligible items')).toBeTruthy();
    expect((view.getByRole('button', { name: /Review selection/ }) as HTMLButtonElement).disabled).toBe(true);
    expect(view.getByText(/Review the paths/)).toBeTruthy();
    cleanup();

    vi.stubGlobal('fetch', vi.fn(async () => Response.json({ reports: [], entries: [] })));
    const firstRun = render(
      <I18nProvider>
        <QuickCleanPage
          bundle={{ ...reclaimBundle, storage: {} }} favorites={[]}
          onToggleFavorite={vi.fn()} onNavigate={vi.fn()} onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()} onTriggerRescan={onRescan}
        />
      </I18nProvider>
    );
    fireEvent.click(firstRun.getByRole('button', { name: /Scan My PC/i }));
    expect(onRescan).toHaveBeenCalledWith('storage');
    expect(firstRun.queryByText(/Try a different minimum age/)).toBeNull();
    fireEvent.click(firstRun.getByRole('button', { name: /Check for cleanup candidates/ }));
    await firstRun.findByText(/Try a different minimum age/);
  });

  it('Universal per-page report exporter generates UTF-8 BOM Excel CSV, Markdown, and RTL PDF HTML for all 20 views', () => {
    const ALL_PAGES: PageId[] = [
      'command', 'storage', 'files', 'duplicates', 'forgotten',
      'projects', 'git', 'worktrees', 'ai_workspaces', 'applications',
      'hardware', 'os_health', 'performance', 'security', 'cleanup',
      'cleaners', 'tools', 'history', 'undo', 'settings',
    ];
    for (const p of ALL_PAGES) {
      const model = buildPageReport(p, SAMPLE_BUNDLE, {
        title: `Section ${p}`,
        lang: 'ar',
        settings: DEFAULT_ATLAS_SETTINGS,
        journalSessions: [],
      });
      expect(model.page).toBe(p);
      expect(model.sections.length).toBeGreaterThan(0);

      const csv = renderReportCsv(model);
      expect(csv.startsWith('\uFEFF')).toBe(true);
      expect(csv).toContain(`Section ${p}`);

      const md = renderReportMarkdown(model);
      expect(md).toContain(`# ATLAS — Section ${p}`);
      expect(md).toContain('## ');

      const html = renderReportPrintableHtml(model, 'ar');
      expect(html).toContain('dir="rtl"');
      expect(html).not.toContain('<script');
    }
  });
});
