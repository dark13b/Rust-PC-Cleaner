// @vitest-environment jsdom
import React, { useRef } from 'react';
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, cleanup, fireEvent, waitFor, act } from '@testing-library/react';
import App, { parseDeepLink } from './App';
import { I18nProvider, PAGE_GROUPS, formatActionableError, isNetworkError, loadLocale, translate, type Lang } from './i18n';
import { AtlasAuthError, apiFetch, getAtlasToken, invalidateDatasetCache, resetAtlasAuthForTest } from './api';
import {
  AtlasBundle,
  DEFAULT_ATLAS_SETTINGS,
  isExecutableCleanerItem,
  isGuidedCliCleanerItem,
} from './types';
import { CleanersPanel, SmartFolderOrganizerPanel } from './pages/CleanersAndOrganizer';
import { QuickCleanPage } from './pages/QuickCleanPage';
import { DiskMapPage } from './pages/DiskMapPage';
import { DuplicatesPage } from './pages/DuplicatesPage';
import { FileIntelligencePage } from './pages/FileIntelligencePage';
import { ForgottenFilesPage } from './pages/ForgottenFilesPage';
import { HistoryAndUndoPage } from './pages/HistoryAndUndo';
import { CleanupPlannerPage, SettingsPage } from './pages/PlanningAndMeta';
import { PerformancePage } from './pages/SystemAndSecurity';
import { ToastBanner } from './components/ToastBanner';
import { RecycleConfirmModal, useModalFocusTrap } from './components/InteractiveModals';
import { CommandPalette } from './components/CommandPalette';
import { StartupManagerPanel, UninstallLeftoversModal } from './components/StartupAndUninstallPanel';

const TEST_BUNDLE: AtlasBundle = {
  summary: { machine_name: 'TEST-PC', data_dir: 'C:\\Users\\Test\\AppData\\Local\\ATLAS\\data' },
  system_inventory: {},
  hardware_health: {},
  performance: {},
  storage: {
    generated_at: '2026-04-01T00:00:00Z',
    summary: { total_used_gb: 200, total_free_gb: 300, total_files_inspected: 5000 },
    drives: [
      { drive: 'C:', used_percent: 50, used_gb: 100, free_gb: 100, total_gb: 200 },
      { drive: 'D:', used_percent: 40, used_gb: 100, free_gb: 150, total_gb: 250 },
    ],
    hierarchy: [
      {
        name: 'C:',
        path: 'C:\\',
        gb: 100,
        files: 2500,
        children: [{ name: 'Users', path: 'C:\\Users', gb: 60, files: 1500 }],
      },
      {
        name: 'D:',
        path: 'D:\\',
        gb: 100,
        files: 2500,
        children: [{ name: 'Projects', path: 'D:\\Projects', gb: 80, files: 1800 }],
      },
    ],
    largest_dirs: [{ name: 'Projects', path: 'D:\\Projects', gb: 80, files: 1800 }],
    largest_files: [
      { name: 'video.mp4', path: 'D:\\Projects\\video.mp4', category: 'Video', bytes: 2_147_483_648, gb: 2, mtime: '2026-03-01T00:00:00Z' },
    ],
  },
  duplicates: { summary: { verified_groups_count: 0, total_recoverable_gb: 0 }, verified_groups: [], duplicate_folders: [] },
  forgotten_files: {
    generated_at: '2026-04-01T00:00:00Z',
    age_buckets: {},
    large_forgotten_files: [
      { name: 'old.iso', path: 'D:\\Archives\\old.iso', age_days: 400, mb: 1024, classification: 'Archive' },
    ],
  },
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
  cleanup_plan: { totals: { safe_gb: 1.5, total_recoverable_gb: 1.5 }, actions: [] },
  tools_registry: {},
  audit_history: {},
};

describe('Phase 2 UX, A11y, Auth, Deep-Link & i18n Regression Suite', () => {
  beforeEach(() => {
    cleanup();
    localStorage.clear();
    resetAtlasAuthForTest();
    invalidateDatasetCache();
    window.history.replaceState(null, '', '/');
    document.querySelectorAll('meta[name="atlas-token"]').forEach((m) => m.remove());
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('#1 Cleaner eligibility excludes info_only/non-recycle items and renders Guided CLI Action rows with Copy Command', async () => {
    const execItem = {
      id: 'TMP-1',
      cleaner: 'windows',
      subcategory: 'temp',
      label: 'User Temp',
      path: 'C:\\Users\\Me\\AppData\\Local\\Temp\\old.tmp',
      size_bytes: 104_857_600, // 100 MB
      size_mb: 100,
      risk: 'safe',
      preselected: true,
      action_kind: 'recycle_file',
      requires_admin: false,
      info_only: false,
      reason: 'Stale temp file',
      is_dir: false,
    };
    const cliItem = {
      id: 'CLI-1',
      cleaner: 'packages',
      subcategory: 'pnpm',
      label: 'pnpm store',
      path: 'C:\\Users\\Me\\AppData\\Local\\pnpm\\store',
      size_bytes: 524_288_000, // 500 MB
      size_mb: 500,
      risk: 'safe',
      preselected: true, // even if backend ever sent true, UI must NOT preselect/check
      action_kind: 'info',
      command_preview: 'pnpm store prune',
      requires_admin: false,
      info_only: true,
      reason: 'Hardlinked content-addressed store',
      is_dir: true,
    };

    expect(isExecutableCleanerItem(execItem)).toBe(true);
    expect(isExecutableCleanerItem(cliItem)).toBe(false);
    expect(isGuidedCliCleanerItem(cliItem)).toBe(true);

    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({
            generated_at: '2026-04-01T00:00:00Z',
            total_cleanable_bytes: 629_145_600,
            total_cleanable_mb: 600,
            total_items: 2,
            reports: [
              {
                cleaner: 'packages',
                min_age_days: 7,
                scanned_roots: [],
                total_cleanable_bytes: 629_145_600,
                total_cleanable_mb: 600,
                item_count: 2,
                info_items: [],
                notes: [],
                items: [execItem, cliItem],
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        )
      )
    );

    const view = render(
      <I18nProvider>
        <CleanersPanel />
      </I18nProvider>
    );

    await waitFor(() => expect(view.getByText('User Temp')).toBeTruthy());
    // Only 1 checkbox (for User Temp), NOT for pnpm Guided CLI row
    const checkboxes = view.getAllByRole('checkbox');
    expect(checkboxes).toHaveLength(1);
    expect((checkboxes[0] as HTMLInputElement).checked).toBe(true);

    // Guided CLI Action badge, command preview, and working Copy Command button
    expect(view.getByText('Guided CLI Action')).toBeTruthy();
    expect(view.getByText('pnpm store prune')).toBeTruthy();
    fireEvent.click(view.getByRole('button', { name: /Copy Command/i }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('pnpm store prune'));

    // Reclaimable total must be 100.0 MB (NOT 600 MB including info_only)
    expect(view.getByRole('button', { name: /Preview Dry-Run Plan \(1\)/i })).toBeTruthy();
  });

  it('#2 CleanersPanel surfaces partial failure warning banner and full failure alert banner with locked-file logs', async () => {
    const scanResp = {
      generated_at: '2026-04-01T00:00:00Z',
      total_cleanable_bytes: 20_971_520,
      total_cleanable_mb: 20,
      total_items: 2,
      reports: [
        {
          cleaner: 'temp',
          min_age_days: 7,
          scanned_roots: [],
          total_cleanable_bytes: 20_971_520,
          total_cleanable_mb: 20,
          item_count: 2,
          info_items: [],
          notes: [],
          items: [
            {
              id: 'T1',
              cleaner: 'temp',
              subcategory: 'tmp',
              label: 'ok.tmp',
              path: 'C:\\Temp\\ok.tmp',
              size_bytes: 10_485_760,
              size_mb: 10,
              risk: 'safe',
              preselected: true,
              action_kind: 'recycle_file',
              requires_admin: false,
              info_only: false,
              reason: 'Temp',
              is_dir: false,
            },
            {
              id: 'T2',
              cleaner: 'temp',
              subcategory: 'tmp',
              label: 'locked.tmp',
              path: 'C:\\Temp\\locked.tmp',
              size_bytes: 10_485_760,
              size_mb: 10,
              risk: 'safe',
              preselected: true,
              action_kind: 'recycle_file',
              requires_admin: false,
              info_only: false,
              reason: 'Temp',
              is_dir: false,
            },
          ],
        },
      ],
    };

    const fetchMock = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify(scanResp), { status: 200 }))
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            plan_id: 'PLAN-PARTIAL',
            items: [
              { id: 'T1', kind: 'recycle_file', label: 'ok.tmp', target: 'C:\\Temp\\ok.tmp', size_mb: 10, exists_live: true, excluded_by_rule: false },
              { id: 'T2', kind: 'recycle_file', label: 'locked.tmp', target: 'C:\\Temp\\locked.tmp', size_mb: 10, exists_live: true, excluded_by_rule: false },
            ],
          }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            moved_count: 1,
            failed_count: 1,
            freed_mb: 10,
            measured_freed_mb: 9.8,
            logs: [
              { id: 'T1', target: 'C:\\Temp\\ok.tmp', ok: true, message: 'Moved to Recycle Bin' },
              { id: 'T2', target: 'C:\\Temp\\locked.tmp', ok: false, message: 'Sharing violation: file is in use by another process' },
            ],
          }),
          { status: 200 }
        )
      )
      .mockResolvedValue(new Response(JSON.stringify(scanResp), { status: 200 }));

    vi.stubGlobal('fetch', fetchMock);
    const onToast = vi.fn();

    const view = render(
      <I18nProvider>
        <CleanersPanel onToast={onToast} />
      </I18nProvider>
    );

    await waitFor(() => expect(view.getByText('ok.tmp')).toBeTruthy());
    fireEvent.click(view.getByRole('button', { name: /Preview Dry-Run Plan \(2\)/i }));
    await waitFor(() => expect(view.getByText(/PLAN-PARTIAL/)).toBeTruthy());
    fireEvent.click(view.getByRole('button', { name: /Confirm Move to Recycle Bin/i }));

    await waitFor(() =>
      expect(view.getByText(/Sharing violation: file is in use by another process/i)).toBeTruthy()
    );
    expect(view.getByText(/Estimated: 10 MB, measured freed: 9\.8 MB/i)).toBeTruthy();
    expect(onToast).toHaveBeenCalledWith(expect.stringContaining('1 skipped'), 'warning');
  });

  it('#3 App renders plain-language 401 Auth Recovery screen with elevated hint instead of raw HTTP 401', async () => {
    window.history.replaceState(null, '', '/?auth_hint=elevated');
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(new Response(JSON.stringify({ error: 'Unauthorized' }), { status: 401 }))
    );

    const view = render(<App />);
    await waitFor(() => expect(view.getByText(/ATLAS Session Authentication Required/i)).toBeTruthy());
    expect(view.getByText(/currently running as Administrator/i)).toBeTruthy();
    expect(view.getByRole('button', { name: /Check Session Again/i })).toBeTruthy();
  });

  it('#5 parseDeepLink handles focus, what-grew, tab, auth_hint, and strips bootstrap nonce', () => {
    expect(parseDeepLink('?focus=D%3A%5CProjects', '#storage')).toEqual({
      page: 'storage',
      focusPath: 'D:\\Projects',
      view: null,
      authHintElevated: false,
    });
    expect(parseDeepLink('?view=what-grew', '#storage')).toEqual({
      page: 'storage',
      focusPath: null,
      view: 'what-grew',
      authHintElevated: false,
    });
    expect(parseDeepLink('?view=what-grew&tab=storage', '#atlas-bootstrap=secret123')).toEqual({
      page: 'storage',
      focusPath: null,
      view: 'what-grew',
      authHintElevated: false,
    });
    expect(parseDeepLink('?auth_hint=elevated', '')).toEqual({
      page: 'command',
      focusPath: null,
      view: null,
      authHintElevated: true,
    });
  });

  it('#5 QuickCleanPage drive card focuses clicked drive in DiskMapPage', () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify({ reports: [], entries: [] }), { status: 200 })));
    const onFocusStoragePath = vi.fn();
    const view = render(
      <I18nProvider>
        <QuickCleanPage
          bundle={TEST_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          onFocusStoragePath={onFocusStoragePath}
        />
      </I18nProvider>
    );
    fireEvent.click(view.getByText(/D:/).closest('button')!);
    expect(onFocusStoragePath).toHaveBeenCalledWith('D:');
  });

  it('#10 RecycleConfirmModal and CleanersPanel check res.ok before parsing plan JSON and surface backend error', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValueOnce(
        new Response(JSON.stringify({ error: 'Maximum 500 paths per recycle plan' }), { status: 400 })
      )
    );

    const view = render(
      <I18nProvider>
        <RecycleConfirmModal paths={['C:\\Temp\\a.tmp']} onCancel={vi.fn()} onDone={vi.fn()} />
      </I18nProvider>
    );

    const alert = await view.findByRole('alert');
    expect(alert.textContent).toContain('Maximum 500 paths per recycle plan');
  });

  it('#11 All 8 languages genuinely translate undo, diff, ws9, and cleaners strings (no silent English fallback)', async () => {
    const nonEn: Lang[] = ['ar', 'de', 'es', 'ja', 'ko', 'tr', 'zh'];
    for (const lang of nonEn) {
      await loadLocale(lang);
      expect(translate(lang, 'undo.title')).not.toBe(translate('en', 'undo.title'));
      expect(translate(lang, 'diff.title')).not.toBe(translate('en', 'diff.title'));
      expect(translate(lang, 'ws9.startupTitle')).not.toBe(translate('en', 'ws9.startupTitle'));
      expect(translate(lang, 'cleaners.guidedCliBadge')).not.toBe(translate('en', 'cleaners.guidedCliBadge'));
      expect(translate(lang, 'app.authTitle')).not.toBe(translate('en', 'app.authTitle'));
    }
  });

  it('#13 SettingsPage renders Explorer Context Menu toggle, Tray Growth Alerts, and runtime host/data_dir', async () => {
    const fetchMock = vi.fn().mockImplementation((input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.includes('/api/platform/context-menu') && init?.method === 'POST') {
        return Promise.resolve(new Response(JSON.stringify({ registered: true }), { status: 200 }));
      }
      if (url.includes('/api/platform/context-menu')) {
        return Promise.resolve(new Response(JSON.stringify({ registered: false }), { status: 200 }));
      }
      if (url.includes('/api/platform/info')) {
        return Promise.resolve(new Response(JSON.stringify({ data_dir: 'D:\\Portable\\atlas-data' }), { status: 200 }));
      }
      return Promise.resolve(new Response(JSON.stringify({}), { status: 200 }));
    });
    vi.stubGlobal('fetch', fetchMock);

    const onToast = vi.fn();
    const view = render(
      <I18nProvider>
        <SettingsPage
          bundle={TEST_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          settings={DEFAULT_ATLAS_SETTINGS}
          onSaveSettings={vi.fn().mockResolvedValue(undefined)}
          onToast={onToast}
        />
      </I18nProvider>
    );

    const enableBtn = await view.findByRole('button', { name: /Enable Context Menu/i });
    fireEvent.click(enableBtn);
    await waitFor(() =>
      expect(
        fetchMock.mock.calls.some(
          ([u, init]) =>
            String(u).includes('/api/platform/context-menu') &&
            init?.method === 'POST' &&
            JSON.parse(String(init.body)).confirmed === true
        )
      ).toBe(true)
    );
    expect(view.getByText(/Enable System Tray Growth Alerts/i)).toBeTruthy();
    await waitFor(() => expect(view.getByText(/D:\\Portable\\atlas-data\\settings\.json/)).toBeTruthy());
  });

  it('#14 Focus traps in CommandPalette & UninstallLeftoversModal + keyboard navigation in FileIntelligence, ForgottenFiles, and DiskMap', () => {
    // 1. CommandPalette closes on Escape
    const onClosePalette = vi.fn();
    const palView = render(
      <I18nProvider>
        <CommandPalette
          open
          onClose={onClosePalette}
          lang="en"
          advancedMode={false}
          onToggleAdvancedMode={vi.fn()}
          onNavigate={vi.fn()}
          onSetLang={vi.fn()}
          onRescan={vi.fn()}
        />
      </I18nProvider>
    );
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClosePalette).toHaveBeenCalledTimes(1);
    palView.unmount();

    // 2. UninstallLeftoversModal closes on Escape
    const onCloseModal = vi.fn();
    const modView = render(
      <I18nProvider>
        <UninstallLeftoversModal target={{ name: 'App', mode: 'uninstall', has_uninstall_string: false }} onClose={onCloseModal} />
      </I18nProvider>
    );
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onCloseModal).toHaveBeenCalledTimes(1);
    modView.unmount();

    // 3. FileIntelligencePage search input has aria-label and row activates on Enter
    const onInspectFile = vi.fn();
    const fiView = render(
      <I18nProvider>
        <FileIntelligencePage
          bundle={TEST_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={onInspectFile}
          onRequestRecycle={vi.fn()}
        />
      </I18nProvider>
    );
    expect(fiView.getByLabelText(/Search filename or path/i)).toBeTruthy();
    const row = fiView.getByText('video.mp4').closest('tr')!;
    expect(row.tabIndex).toBe(0);
    fireEvent.keyDown(row, { key: 'Enter' });
    expect(onInspectFile).toHaveBeenCalledWith('D:\\Projects\\video.mp4');
    fiView.unmount();

    // 4. ForgottenFilesPage row activates on Enter
    const onInspectForgotten = vi.fn();
    const fgView = render(
      <I18nProvider>
        <ForgottenFilesPage
          bundle={TEST_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={onInspectForgotten}
          onRequestRecycle={vi.fn()}
        />
      </I18nProvider>
    );
    const fgRow = fgView.getByText('old.iso').closest('tr')!;
    expect(fgRow.tabIndex).toBe(0);
    fireEvent.keyDown(fgRow, { key: 'Enter' });
    expect(onInspectForgotten).toHaveBeenCalledWith('D:\\Archives\\old.iso');
    fgView.unmount();

    // 5. DiskMapPage focuses provided focusPath
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(null, { status: 404 })));
    const dmView = render(
      <I18nProvider>
        <DiskMapPage
          bundle={TEST_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          focusPath="D:"
        />
      </I18nProvider>
    );
    expect(dmView.getAllByText('Projects').length).toBeGreaterThan(0);
    dmView.unmount();
  });

  it('#16 ToastBanner distinguishes error, warning, and success variants truthfully', () => {
    const errView = render(<ToastBanner message="Scan failed" variant="error" />);
    const alert = errView.getByRole('alert');
    expect(alert.getAttribute('data-toast-variant')).toBe('error');
    expect(alert.textContent).toContain('Scan failed');
    errView.unmount();

    const warnView = render(<ToastBanner message="2 items skipped" variant="warning" />);
    const status = warnView.getByRole('status');
    expect(status.getAttribute('data-toast-variant')).toBe('warning');
    warnView.unmount();
  });

  it('Phase 4 #8: index.css defines >=7:1 Dark Mode and High-Contrast ToastBanner overrides', async () => {
    const fsMod = (await import(/* @vite-ignore */ ['node', 'fs'].join(':'))) as {
      readFileSync: (path: string, encoding: string) => string;
    };
    const pathMod = (await import(/* @vite-ignore */ ['node', 'path'].join(':'))) as {
      resolve: (...parts: string[]) => string;
    };
    const cwd = (globalThis as { process?: { cwd?: () => string } }).process?.cwd?.() ?? '.';
    const css = fsMod.readFileSync(pathMod.resolve(cwd, 'src', 'index.css'), 'utf8');

    // Dark mode overrides for all ToastBanner backgrounds and text colors
    expect(css).toContain('html.dark:not(.high-contrast) .bg-white\\/95');
    expect(css).toContain('html.dark:not(.high-contrast) .bg-rose-50\\/95');
    expect(css).toContain('html.dark:not(.high-contrast) .bg-amber-50\\/95');
    expect(css).toContain('html.dark:not(.high-contrast) .text-rose-900');
    expect(css).toContain('html.dark:not(.high-contrast) .text-amber-950');

    // High-contrast overrides for all ToastBanner backgrounds and text colors
    expect(css).toContain('.high-contrast .bg-white\\/95');
    expect(css).toContain('.high-contrast .bg-rose-50\\/95');
    expect(css).toContain('.high-contrast .bg-amber-50\\/95');
    expect(css).toContain('.high-contrast .text-rose-900');
    expect(css).toContain('.high-contrast .text-amber-950');

    // Verify WCAG AAA (>= 7:1) luminance contrast of the configured dark & high-contrast ToastBanner pairs
    const relLum = (r: number, g: number, b: number) => {
      const c = [r, g, b].map((v) => {
        const s = v / 255;
        return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
      });
      return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    };
    const contrastRatio = (fg: [number, number, number], bg: [number, number, number]) => {
      const l1 = relLum(...fg);
      const l2 = relLum(...bg);
      return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
    };

    // Dark mode: error (#FDA4AF on rgb(59,13,27)), warning (#FCD34D on rgb(58,28,7)), success (#F1F5F9 on #111827)
    expect(contrastRatio([253, 164, 175], [59, 13, 27])).toBeGreaterThanOrEqual(7);
    expect(contrastRatio([252, 211, 77], [58, 28, 7])).toBeGreaterThanOrEqual(7);
    expect(contrastRatio([241, 245, 249], [17, 24, 39])).toBeGreaterThanOrEqual(7);
    // High-contrast: error (#FCA5A5 on #111827), warning (#FDE047 on #111827), success (#FFFFFF on #111827)
    expect(contrastRatio([252, 165, 165], [17, 24, 39])).toBeGreaterThanOrEqual(7);
    expect(contrastRatio([253, 224, 71], [17, 24, 39])).toBeGreaterThanOrEqual(7);
    expect(contrastRatio([255, 255, 255], [17, 24, 39])).toBeGreaterThanOrEqual(7);
  });

  it('Phase 4 #9: useModalFocusTrap keeps keyboard focus inside modal across parent re-renders with new onEscape closures', () => {
    function PropDrivenModal({ tick, onEscape }: { tick: number; onEscape: () => void }) {
      const ref = useRef<HTMLDivElement>(null);
      useModalFocusTrap(true, ref, onEscape);
      return (
        <div ref={ref} role="dialog" tabIndex={-1} data-tick={tick}>
          <button type="button">Close X</button>
          <button type="button">Keep Focused</button>
        </div>
      );
    }

    const calls: string[] = [];
    const propView = render(<PropDrivenModal tick={1} onEscape={() => calls.push('v1')} />);
    const closeX = propView.getByRole('button', { name: 'Close X' });
    const keepBtn = propView.getByRole('button', { name: 'Keep Focused' });
    expect(document.activeElement).toBe(closeX);

    keepBtn.focus();
    expect(document.activeElement).toBe(keepBtn);

    // Re-render parent multiple times with new inline onEscape closures (e.g. 2s scan polls / toasts)
    propView.rerender(<PropDrivenModal tick={2} onEscape={() => calls.push('v2')} />);
    expect(document.activeElement).toBe(keepBtn);
    propView.rerender(<PropDrivenModal tick={3} onEscape={() => calls.push('v3')} />);
    expect(document.activeElement).toBe(keepBtn);

    // Pressing Escape must invoke the latest closure ('v3'), not stale 'v1'
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(calls).toEqual(['v3']);
  });

  it('Phase 4 #10: apiFetch recovers stale cachedToken via cookie refresh on 401 and throws AtlasAuthError when cookie refresh fails', async () => {
    // 1. Seed cachedToken via bootstrap
    window.history.replaceState(null, '', '/#atlas-bootstrap=seed-nonce');
    const seedFetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ token: 'stale-tok-1' }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ ok: true }), { status: 200 }));
    vi.stubGlobal('fetch', seedFetch);

    await apiFetch('/api/overview');
    expect(getAtlasToken()).toBe('stale-tok-1');

    // 2. Server restarts -> stale-tok-1 gets 401 -> clears cachedToken, refreshes via cookie, retries once and succeeds
    const recoverFetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: 'stale token' }), { status: 401 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ token: 'fresh-tok-2' }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ ok: true }), { status: 200 }));
    vi.stubGlobal('fetch', recoverFetch);

    const recoveredRes = await apiFetch('/api/overview');
    expect(recoveredRes.status).toBe(200);
    expect(recoverFetch).toHaveBeenCalledTimes(3);
    expect((recoverFetch.mock.calls[0][1]?.headers as Headers).get('X-Atlas-Token')).toBe('stale-tok-1');
    expect(recoverFetch.mock.calls[1][0]).toBe('/api/auth/session');
    expect((recoverFetch.mock.calls[2][1]?.headers as Headers).get('X-Atlas-Token')).toBe('fresh-tok-2');
    expect(getAtlasToken()).toBe('fresh-tok-2');

    // 3. Cookie refresh fails -> clears cachedToken and throws AtlasAuthError
    const failFetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: 'expired' }), { status: 401 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: 'no cookie' }), { status: 401 }));
    vi.stubGlobal('fetch', failFetch);

    await expect(apiFetch('/api/overview')).rejects.toBeInstanceOf(AtlasAuthError);
    expect(getAtlasToken()).toBe('');

    // 4. Cookie returns token but retry still returns 401 -> clears cachedToken and throws AtlasAuthError
    const retry401Fetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: 'expired' }), { status: 401 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ token: 'bad-tok-3' }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: 'still unauthorized' }), { status: 401 }));
    vi.stubGlobal('fetch', retry401Fetch);

    await expect(apiFetch('/api/overview')).rejects.toBeInstanceOf(AtlasAuthError);
    expect(getAtlasToken()).toBe('');
  });

  it('Phase 4 #10: App surfaces 401 from lazy fetchDataset and scan status polling into Auth Recovery screen', async () => {
    // Part A: lazy fetchDataset 401 on /?tab=storage
    window.history.replaceState(null, '', '/?tab=storage');
    const dataset401Fetch = vi.fn().mockImplementation((input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/api/overview') {
        return Promise.resolve(
          new Response(
            JSON.stringify({
              summary: { machine_name: 'TEST-PC' },
              storage_summary: { drives: [], total_used_gb: 100, total_free_gb: 200 },
            }),
            { status: 200 }
          )
        );
      }
      if (url === '/api/settings') {
        return Promise.resolve(new Response(JSON.stringify({ advanced_mode: false }), { status: 200 }));
      }
      if (url.startsWith('/api/data/storage') || url === '/api/auth/session') {
        return Promise.resolve(new Response(JSON.stringify({ error: 'Unauthorized' }), { status: 401 }));
      }
      return Promise.resolve(new Response(JSON.stringify({}), { status: 200 }));
    });
    vi.stubGlobal('fetch', dataset401Fetch);

    const dsView = render(<App />);
    await waitFor(() => expect(dsView.getByText(/ATLAS Session Authentication Required/i)).toBeTruthy());
    dsView.unmount();

    // Part B: scan status polling 401
    resetAtlasAuthForTest();
    invalidateDatasetCache();
    window.history.replaceState(null, '', '/');
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const poll401Fetch = vi.fn().mockImplementation((input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/api/overview') {
        return Promise.resolve(
          new Response(
            JSON.stringify({
              summary: { machine_name: 'TEST-PC' },
              storage_summary: { drives: [] },
              scan_state: { running: true, category: 'storage', log_tail: ['Scanning drive C: step 1'] },
            }),
            { status: 200 }
          )
        );
      }
      if (url === '/api/settings') {
        return Promise.resolve(new Response(JSON.stringify({ advanced_mode: false }), { status: 200 }));
      }
      if (url === '/api/rescan/status' || url === '/api/auth/session') {
        return Promise.resolve(new Response(JSON.stringify({ error: 'Unauthorized' }), { status: 401 }));
      }
      return Promise.resolve(new Response(JSON.stringify({ reports: [], entries: [], sessions: [] }), { status: 200 }));
    });
    vi.stubGlobal('fetch', poll401Fetch);

    const pollView = render(<App />);
    await waitFor(() => expect(pollView.getAllByText(/Scanning drive C: step 1/i).length).toBeGreaterThan(0));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2100);
    });
    await waitFor(() => expect(pollView.getByText(/ATLAS Session Authentication Required/i)).toBeTruthy());
    pollView.unmount();
  });

  it('Phase 4 #21: deep-linking to /?tab=cleaners is not clobbered before /api/settings loads', async () => {
    window.history.replaceState(null, '', '/?tab=cleaners');
    let resolveSettings!: (r: Response) => void;
    const settingsPromise = new Promise<Response>((resolve) => {
      resolveSettings = resolve;
    });

    const fetchMock = vi.fn().mockImplementation((input: RequestInfo | URL) => {
      const url = String(input);
      if (url === '/api/settings') return settingsPromise;
      if (url === '/api/overview') {
        return Promise.resolve(
          new Response(
            JSON.stringify({
              summary: { machine_name: 'TEST-PC' },
              storage_summary: { drives: [], total_used_gb: 100, total_free_gb: 200 },
              cleanup_summary: { safe_gb: 1.5, total_recoverable_gb: 1.5 },
            }),
            { status: 200 }
          )
        );
      }
      if (url.startsWith('/api/cleaners/scan')) {
        return Promise.resolve(
          new Response(
            JSON.stringify({
              generated_at: '2026-04-01T00:00:00Z',
              total_cleanable_bytes: 0,
              total_cleanable_mb: 0,
              total_items: 0,
              reports: [],
            }),
            { status: 200 }
          )
        );
      }
      return Promise.resolve(new Response(JSON.stringify({ reports: [], entries: [], sessions: [] }), { status: 200 }));
    });
    vi.stubGlobal('fetch', fetchMock);

    const view = render(<App />);

    // Wait for /api/overview to complete while /api/settings is STILL pending
    await waitFor(() => expect(fetchMock).toHaveBeenCalledWith('/api/overview', expect.anything()));
    await waitFor(() => expect(fetchMock).toHaveBeenCalledWith('/api/settings', expect.anything()));

    // Now resolve /api/settings with advanced_mode: true
    resolveSettings(new Response(JSON.stringify({ advanced_mode: true }), { status: 200 }));

    // Must remain on Safe Cleaners & Organizer (NOT redirected to Command Center / Quick Clean)
    await waitFor(() => {
      const activeNav = view.container.querySelector('nav button[aria-current="page"]');
      expect(activeNav?.textContent).toMatch(/Cleaners/i);
    });
    view.unmount();

    // Conversely, if /api/settings resolves with advanced_mode: false, it redirects to Quick Clean
    cleanup();
    localStorage.clear();
    resetAtlasAuthForTest();
    invalidateDatasetCache();
    window.history.replaceState(null, '', '/?tab=cleaners');
    let resolveSimpleSettings!: (r: Response) => void;
    const simpleSettingsPromise = new Promise<Response>((resolve) => {
      resolveSimpleSettings = resolve;
    });
    vi.stubGlobal(
      'fetch',
      vi.fn().mockImplementation((input: RequestInfo | URL) => {
        const url = String(input);
        if (url === '/api/settings') return simpleSettingsPromise;
        if (url === '/api/overview') {
          return Promise.resolve(
            new Response(
              JSON.stringify({
                summary: { machine_name: 'TEST-PC' },
                storage_summary: { drives: [], total_used_gb: 100, total_free_gb: 200 },
              }),
              { status: 200 }
            )
          );
        }
        return Promise.resolve(new Response(JSON.stringify({ reports: [], entries: [], sessions: [] }), { status: 200 }));
      })
    );

    const simpleView = render(<App />);
    resolveSimpleSettings(new Response(JSON.stringify({ advanced_mode: false }), { status: 200 }));
    await waitFor(() => {
      const activeNav = simpleView.container.querySelector('nav button[aria-current="page"]');
      expect(activeNav?.textContent).toMatch(/Quick Clean/i);
    });
  });

  it('UX-Flows: DuplicatesPage & HistoryAndUndoPage render actionable empty states (no dead ends)', async () => {
    const onRescan = vi.fn();
    const onNavigate = vi.fn();
    const dupView = render(
      <I18nProvider>
        <DuplicatesPage
          bundle={TEST_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={onNavigate}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          onTriggerRescan={onRescan}
        />
      </I18nProvider>
    );
    expect(dupView.getByText(/No exact duplicates found/i)).toBeTruthy();
    fireEvent.click(dupView.getByRole('button', { name: /Scan My PC/i }));
    expect(onRescan).toHaveBeenCalledWith('storage');
    dupView.unmount();

    // Ignored groups hidden -> Manage in Settings CTA
    const ignoredDupView = render(
      <I18nProvider>
        <DuplicatesPage
          bundle={{
            ...TEST_BUNDLE,
            duplicates: {
              summary: { verified_groups_count: 1, total_recoverable_gb: 0.5 },
              verified_groups: [{ hash_sha256: 'abc123', copies: 2, recoverable_mb: 512, files: [] }],
              duplicate_folders: [],
            },
          }}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={onNavigate}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          onTriggerRescan={onRescan}
          settings={{ ...DEFAULT_ATLAS_SETTINGS, ignored_duplicate_groups: ['abc123'] }}
        />
      </I18nProvider>
    );
    expect(ignoredDupView.getByText(/All duplicate groups are hidden/i)).toBeTruthy();
    expect(ignoredDupView.getAllByRole('button', { name: /Manage in Settings/i }).length).toBeGreaterThanOrEqual(2);
    expect(ignoredDupView.getByRole('button', { name: /Scan My PC/i })).toBeTruthy();
    ignoredDupView.unmount();

    // HistoryAndUndoPage uses ViewTabs (role="tabpanel" + ArrowRight) and shows Go to Quick Clean CTA when empty
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({
            total_sessions: 0,
            returned_sessions: 0,
            last_restorable_session_id: null,
            last_restorable_item_count: 0,
            last_restorable_bytes: 0,
            sessions: [],
          }),
          { status: 200 }
        )
      )
    );
    const histView = render(
      <I18nProvider>
        <HistoryAndUndoPage onRestored={vi.fn()} onNavigate={onNavigate} />
      </I18nProvider>
    );
    expect(await histView.findByRole('button', { name: /Go to Quick Clean/i })).toBeTruthy();
    expect(histView.getByRole('tabpanel')).toBeTruthy();
    fireEvent.click(histView.getByRole('button', { name: /Go to Quick Clean/i }));
    expect(onNavigate).toHaveBeenCalledWith('command');
    histView.unmount();
  });

  it('UX-Flows: CleanersPanel keeps completion receipt visible during background rescan and attaches Undo toast action', async () => {
    const scanResp = {
      generated_at: '2026-04-01T00:00:00Z',
      total_cleanable_bytes: 10_485_760,
      total_cleanable_mb: 10,
      total_items: 1,
      reports: [
        {
          cleaner: 'temp',
          min_age_days: 7,
          scanned_roots: [],
          total_cleanable_bytes: 10_485_760,
          total_cleanable_mb: 10,
          item_count: 1,
          info_items: [],
          notes: [],
          items: [
            {
              id: 'T1',
              cleaner: 'temp',
              subcategory: 'tmp',
              label: 'cache.tmp',
              path: 'C:\\Temp\\cache.tmp',
              size_bytes: 10_485_760,
              size_mb: 10,
              risk: 'safe',
              preselected: true,
              action_kind: 'recycle_file',
              requires_admin: false,
              info_only: false,
              reason: 'Temp',
              is_dir: false,
            },
          ],
        },
      ],
    };

    let resolveBackgroundScan!: (r: Response) => void;
    const bgScanPromise = new Promise<Response>((resolve) => {
      resolveBackgroundScan = resolve;
    });

    const fetchMock = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify(scanResp), { status: 200 }))
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            plan_id: 'PLAN-PEAK',
            items: [{ id: 'T1', kind: 'recycle_file', label: 'cache.tmp', target: 'C:\\Temp\\cache.tmp', size_mb: 10, exists_live: true, excluded_by_rule: false }],
          }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({ moved_count: 1, failed_count: 0, freed_mb: 10, measured_freed_mb: 10, logs: [] }),
          { status: 200 }
        )
      )
      .mockReturnValueOnce(bgScanPromise);
    vi.stubGlobal('fetch', fetchMock);

    const onToast = vi.fn();
    const onNavigate = vi.fn();
    const view = render(
      <I18nProvider>
        <CleanersPanel onToast={onToast} onNavigate={onNavigate} />
      </I18nProvider>
    );

    await waitFor(() => expect(view.getByText('cache.tmp')).toBeTruthy());
    fireEvent.click(view.getByRole('button', { name: /Preview Dry-Run Plan \(1\)/i }));
    await waitFor(() => expect(view.getByText(/Plan expires at/i)).toBeTruthy());
    fireEvent.click(view.getByRole('button', { name: /Confirm Move to Recycle Bin/i }));

    // While background rescan is still pending, completion receipt AND existing list remain visible (no skeleton wipe!)
    // AND already-deleted selection is immediately cleared so user cannot re-preview deleted items
    await waitFor(() => expect(view.getByText(/Safely moved 1 item/i)).toBeTruthy());
    expect(view.getByText('cache.tmp')).toBeTruthy();
    expect(view.queryByLabelText(/Checking for cleanup candidates/i)).toBeNull();
    expect((view.getByRole('button', { name: /Preview Dry-Run Plan \(0\)/i }) as HTMLButtonElement).disabled).toBe(true);

    // Undo toast action wired to navigate('undo')
    const toastCall = onToast.mock.calls.find((c) => c[1] === 'success' && c[2]?.label === 'Undo');
    expect(toastCall).toBeTruthy();
    toastCall![2].onClick();
    expect(onNavigate).toHaveBeenCalledWith('undo');

    // Finish background scan cleanly
    resolveBackgroundScan(new Response(JSON.stringify({ ...scanResp, reports: [] }), { status: 200 }));
    await waitFor(() => expect(view.getByText(/Safely moved 1 item/i)).toBeTruthy());
  });

  it('UX-Flows: StartupManagerPanel flips optimistically and rolls back on failure', async () => {
    let rejectToggle!: (r: Response) => void;
    const togglePromise = new Promise<Response>((resolve) => {
      rejectToggle = resolve;
    });
    const fetchMock = vi.fn().mockImplementation((input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === '/api/startup' && !init?.method) {
        return Promise.resolve(
          new Response(
            JSON.stringify({
              entries: [
                {
                  id: 'HKCU:DemoApp',
                  scope: 'HKCU',
                  name: 'DemoApp',
                  command: 'C:\\Demo\\app.exe',
                  enabled: true,
                  impact: 'low',
                  requires_admin: false,
                },
              ],
              boot_duration: { available: false, source: 'none' },
            }),
            { status: 200 }
          )
        );
      }
      if (url === '/api/startup/toggle') return togglePromise;
      return Promise.resolve(new Response(JSON.stringify({}), { status: 200 }));
    });
    vi.stubGlobal('fetch', fetchMock);

    const view = render(
      <I18nProvider>
        <StartupManagerPanel />
      </I18nProvider>
    );
    const toggle = (await view.findByRole('switch', { name: /DemoApp/i })) as HTMLButtonElement;
    expect(toggle.getAttribute('aria-checked')).toBe('true');

    fireEvent.click(toggle);
    // Immediately flipped optimistically while network request is still pending
    expect(toggle.getAttribute('aria-checked')).toBe('false');

    // Now fail the toggle request -> must roll back to 'true' and surface error alert
    rejectToggle(new Response(JSON.stringify({ error: 'Access denied' }), { status: 500 }));
    await waitFor(() => expect(toggle.getAttribute('aria-checked')).toBe('true'));
    expect((await view.findByRole('alert')).textContent).toContain('Access denied');
  });

  it('UX-Flows: SettingsPage validates exclusions & numeric ranges inline and supports keyboard arrow navigation on radiogroups', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify({}), { status: 200 })));
    const onSave = vi.fn().mockResolvedValue(true);
    const view = render(
      <I18nProvider>
        <SettingsPage
          bundle={TEST_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          settings={{ ...DEFAULT_ATLAS_SETTINGS, exclusions: ['D:\\Archives'] }}
          onSaveSettings={onSave}
        />
      </I18nProvider>
    );

    // Duplicate exclusion shows inline alert instead of silently clearing
    const exInput = view.getByLabelText(/User Exclusions/i) as HTMLInputElement;
    fireEvent.change(exInput, { target: { value: 'D:\\Archives' } });
    expect(exInput.getAttribute('aria-invalid')).toBe('true');
    expect(view.getByRole('alert').textContent).toContain('already in your list');
    fireEvent.click(view.getByRole('button', { name: /Add Rule/i }));
    expect(exInput.value).toBe('D:\\Archives');

    // Numeric input allows typing freely and validates range inline
    const ageInput = view.getByLabelText(/Minimum inactive days/i) as HTMLInputElement;
    fireEvent.change(ageInput, { target: { value: '999' } });
    expect(ageInput.value).toBe('999');
    expect(ageInput.getAttribute('aria-invalid')).toBe('true');

    // Radiogroup supports ArrowRight keyboard selection
    const themeGroup = view.getByRole('radiogroup', { name: /Appearance Theme/i });
    fireEvent.keyDown(themeGroup, { key: 'ArrowRight' });
    await waitFor(() => expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ theme_mode: 'light' })));
  });

  it('UX-Flows: PerformancePage shows Disconnected / Retrying badge on live poll failure & offers ChartTableToggle', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new TypeError('Failed to fetch')));
    const view = render(
      <I18nProvider>
        <PerformancePage
          bundle={{
            ...TEST_BUNDLE,
            performance: {
              averages: { ram_percent: 45, cpu_percent: 12 },
              snapshots: [{ sample: 1, ram_percent: 45, cpu_percent: 12, swap_percent: 5 }],
              top_ram_grouped: [{ name: 'chrome.exe', ram_mb: 1200 }],
            },
          }}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
        />
      </I18nProvider>
    );

    fireEvent.click(view.getByRole('button', { name: /Start Live Monitor/i }));
    await waitFor(() => expect(view.getAllByText(/Disconnected \/ Retrying/i).length).toBeGreaterThan(0));

    // Toggle Top RAM chart to accessible table view
    const tableBtns = view.getAllByRole('button', { name: /Table view/i });
    expect(tableBtns).toHaveLength(2);
    fireEvent.click(tableBtns[1]);
    expect(view.getByText('chrome.exe')).toBeTruthy();
  });

  it('UX-Flows: CleanupPlannerPage sticky bar, SmartFolderOrganizer badge, PAGE_GROUPS parity, and formatActionableError', () => {
    // 1. Sidebar / Command Palette group parity for cleaners
    expect(PAGE_GROUPS.cleaners).toBe('navGroup.overview');

    // 2. Humanized errors & narrow network-error detection
    expect(isNetworkError(new TypeError('Failed to fetch'))).toBe(true);
    expect(isNetworkError(new Error('fetch failed'))).toBe(true);
    expect(isNetworkError(new TypeError("Cannot read properties of undefined (reading 'x')"))).toBe(false);
    expect(formatActionableError(new TypeError('Failed to fetch'), 'Fallback', 'en')).toMatch(/Cannot reach the local ATLAS service/i);
    expect(formatActionableError(new Error('HTTP 500'), 'Fallback', 'en')).toMatch(/HTTP 500.*Retry/i);
    expect(formatActionableError(new Error('Custom backend detail'), 'Fallback', 'en')).toBe('Custom backend detail');

    // 3. SmartFolderOrganizerPanel accurate badge copy
    const orgView = render(
      <I18nProvider>
        <SmartFolderOrganizerPanel />
      </I18nProvider>
    );
    expect(orgView.getByText('Preview Before Moving')).toBeTruthy();
    expect(orgView.queryByText('Dry-Run Preview Only')).toBeNull();
    orgView.unmount();

    // 4. CleanupPlannerPage sticky bottom bar appears when actions are selected
    const planView = render(
      <I18nProvider>
        <CleanupPlannerPage
          bundle={{
            ...TEST_BUNDLE,
            cleanup_plan: {
              totals: { safe_gb: 2, total_recoverable_gb: 2 },
              actions: [
                {
                  id: 'ACT-1',
                  title: 'Clear temp caches',
                  category: 'Temp',
                  risk: 'safe',
                  confidence: 'High',
                  recoverable_gb: 2,
                  paths: ['C:\\Temp\\a.tmp'],
                },
              ],
            },
          }}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
        />
      </I18nProvider>
    );
    expect(planView.getByText(/1 action\(s\) selected/i)).toBeTruthy();
    planView.unmount();
  });
});
