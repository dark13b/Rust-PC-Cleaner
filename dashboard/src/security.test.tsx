// @vitest-environment jsdom
import React from 'react';
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, cleanup, fireEvent, waitFor } from '@testing-library/react';
import { I18nProvider } from './i18n';
import { apiFetch, resetAtlasAuthForTest } from './api';
import { sanitizeCsvFormula, DEFAULT_ATLAS_SETTINGS, AtlasBundle } from './types';
import { buildOrganizerMovePlan, buildSafeOrganizerScript, sanitizeOrganizerFolderSegment } from './utils/organizerPlan';
import { buildPageReport, renderReportCsv, renderReportMarkdown } from './utils/pageReport';
import { compileSafePattern } from './components/PrecisionFilterBar';
import { UndoLastCleanupBar } from './pages/HistoryAndUndo';
import { CleanersPanel, SmartFolderOrganizerPanel } from './pages/CleanersAndOrganizer';
import { StartupManagerPanel, UninstallLeftoversModal } from './components/StartupAndUninstallPanel';
import { InspectorDrawer } from './components/InteractiveModals';
import { SectionPromptBar } from './components/SectionPromptBar';
import { DuplicatesPage } from './pages/DuplicatesPage';
import { DiskMapPage } from './pages/DiskMapPage';

const MIN_BUNDLE: AtlasBundle = {
  summary: { machine_name: '=CMD|"/C calc"!A0' },
  system_inventory: {},
  hardware_health: {},
  performance: {},
  storage: {
    generated_at: '2026-04-01T00:00:00Z',
    summary: { total_used_gb: 100, total_free_gb: 200 },
    hierarchy: [{ name: 'C:', path: 'C:\\', gb: 100, files: 10, children: [{ name: 'Temp', path: 'C:\\Temp', gb: 10, files: 5 }] }],
    largest_dirs: [{ name: '=1+1', path: 'C:\\Temp\\=1+1', gb: 1, files: 1 }],
    largest_files: [
      { name: '=HYPERLINK("http://evil")', path: 'C:\\Temp\\=HYPERLINK("http://evil")', bytes: 1048576, mtime: '2026-03-01T00:00:00Z' },
    ],
  },
  duplicates: { summary: { verified_groups_count: 0, total_recoverable_gb: 0 }, verified_groups: [], duplicate_folders: [] },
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
  audit_history: {},
};

describe('UI Security & Reliability Regression Suite (UI-01..UI-13, API-01, API-06)', () => {
  beforeEach(() => {
    cleanup();
    resetAtlasAuthForTest();
    window.history.replaceState(null, '', '/');
    document.querySelectorAll('meta[name="atlas-token"]').forEach((m) => m.remove());
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('UI-01: SmartFolderOrganizer generates Base64+ConvertFrom-Json script immune to Unicode smart-quote injection and sanitizes keywordFolder', () => {
    expect(sanitizeOrganizerFolderSegment('..\\..\\Windows')).toBe('Matched');
    expect(sanitizeOrganizerFolderSegment('C:\\Evil')).toBe('CEvil');
    expect(sanitizeOrganizerFolderSegment('..')).toBe('Matched');

    // Malicious filename containing U+2019 right single quotation mark (PowerShell 5.1 string terminator)
    const trickyName = 'doc\u2019; Write-Output PWNED #.pdf';
    const moves = buildOrganizerMovePlan(
      [{ name: trickyName, path: `C:\\Downloads\\${trickyName}`, sizeBytes: 1024 }],
      { mode: 'keyword', targetRoot: 'C:\\Downloads', keywordPrefix: 'doc', keywordFolder: '..\\outside' }
    );
    expect(moves).toHaveLength(1);
    // Traversal rejected -> bucket falls back to 'Matched'
    expect(moves[0].destPath).toBe(`C:\\Downloads\\Matched\\${trickyName}`);

    const script = buildSafeOrganizerScript(moves);
    // Zero raw filename interpolation in script
    expect(script).not.toContain('Write-Output PWNED');
    expect(script).not.toContain('\u2019');
    expect(script).toContain('ConvertFrom-Json');
    expect(script).toContain('FromBase64String');
    // Wildcard-safe directory creation gated on $Apply (no New-Item -Path bracket bug, HR-07)
    expect(script).not.toContain('New-Item ');
    expect(script).toContain('[System.IO.Directory]::CreateDirectory($destDir) | Out-Null');
    expect(script).toContain(`Write-Host ("What if: Create directory '{0}'" -f $destDir)`);
    expect(script).toContain('Move-Item -LiteralPath $src -Destination $finalDest -WhatIf:(-not $Apply)');
    expect(script).toContain('Test-Path -LiteralPath $finalDest');

    // Bracketed target path like C:\Users\Alice\Downloads\[Work] must round-trip cleanly without New-Item -Path
    const bracketMoves = buildOrganizerMovePlan(
      [{ name: 'spec[v1].pdf', path: 'C:\\Users\\Alice\\Downloads\\[Work]\\spec[v1].pdf', sizeBytes: 512 }],
      { mode: 'category', targetRoot: 'C:\\Users\\Alice\\Downloads\\[Work]' }
    );
    expect(bracketMoves).toHaveLength(1);
    expect(bracketMoves[0].destPath).toBe('C:\\Users\\Alice\\Downloads\\[Work]\\Documents\\spec[v1].pdf');
    const bracketScript = buildSafeOrganizerScript(bracketMoves);
    expect(bracketScript).not.toContain('New-Item');
    expect(bracketScript).toContain('[System.IO.Directory]::CreateDirectory($destDir)');
    expect(bracketScript).toContain('[System.IO.Path]::Combine($destDir');
  });

  it('UI-01: SmartFolderOrganizerPanel clears inspected files when targetDir is edited', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({
            exists: true,
            is_dir: true,
            children: [{ name: 'a.pdf', path: 'C:\\Downloads\\a.pdf', is_dir: false, size_bytes: 100 }],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        )
      )
    );
    const view = render(
      <I18nProvider>
        <SmartFolderOrganizerPanel />
      </I18nProvider>
    );
    const input = view.getByLabelText('Target folder to organize');
    fireEvent.change(input, { target: { value: 'C:\\Downloads' } });
    fireEvent.click(view.getByRole('button', { name: /Generate Dry-Run Plan/i }));
    await waitFor(() => expect(view.getByText(/Dry-run move preview: 1 file/i)).toBeTruthy());

    // Editing targetDir must immediately clear stale preview so old files aren't moved into partial path
    fireEvent.change(input, { target: { value: 'C:\\Other' } });
    expect(view.queryByText(/Dry-run move preview/i)).toBeNull();
  });

  it('UI-02 & UI-13: neutralizes CSV formula injection and escapes raw HTML in Markdown exports', () => {
    expect(sanitizeCsvFormula('=1+1')).toBe("'=1+1");
    expect(sanitizeCsvFormula('+cmd|"/C calc"!A0')).toBe("'+cmd|\"/C calc\"!A0");
    expect(sanitizeCsvFormula('-2+3')).toBe("'-2+3");
    expect(sanitizeCsvFormula('@SUM(A1:A2)')).toBe("'@SUM(A1:A2)");
    expect(sanitizeCsvFormula('  =HYPERLINK("x")')).toBe("'  =HYPERLINK(\"x\")");
    expect(sanitizeCsvFormula('normal.txt')).toBe('normal.txt');

    const model = buildPageReport('files', MIN_BUNDLE, {
      title: '<script>alert(1)</script>',
      lang: 'en',
      settings: DEFAULT_ATLAS_SETTINGS,
    });
    const csv = renderReportCsv(model);
    expect(csv).toContain(`"'=HYPERLINK(""http://evil"")"`);
    expect(csv).toContain(`"'=CMD|""/C calc""!A0"`);

    const htmlFileBundle: AtlasBundle = {
      ...MIN_BUNDLE,
      storage: {
        ...MIN_BUNDLE.storage,
        largest_files: [{ name: '<img src=x onerror=1>.txt', path: 'C:\\<b>x</b>.txt', bytes: 100 }],
      },
    };
    const mdModel = buildPageReport('files', htmlFileBundle, { title: 'Files', lang: 'en' });
    const md = renderReportMarkdown(mdModel);
    expect(md).not.toContain('<img ');
    expect(md).toContain('&lt;img src=x onerror=1&gt;.txt');
  });

  it('UI-03: UndoLastCleanupBar re-fetches latest receipt when refreshKey increments', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            total_sessions: 1,
            returned_sessions: 1,
            last_restorable_session_id: 'SESS-OLD',
            last_restorable_item_count: 2,
            last_restorable_bytes: 1024,
            sessions: [{ session_id: 'SESS-OLD', ended_at: '2026-04-01T00:00:00Z' }],
          }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            total_sessions: 2,
            returned_sessions: 1,
            last_restorable_session_id: 'SESS-NEW',
            last_restorable_item_count: 5,
            last_restorable_bytes: 4096,
            sessions: [{ session_id: 'SESS-NEW', ended_at: '2026-04-02T00:00:00Z' }],
          }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({ restore_session_id: 'R1', requested_count: 5, restored_count: 5, failed_count: 0, results: [] }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            total_sessions: 2,
            returned_sessions: 1,
            last_restorable_session_id: null,
            last_restorable_item_count: 0,
            last_restorable_bytes: 0,
            sessions: [],
          }),
          { status: 200 }
        )
      );
    vi.stubGlobal('fetch', fetchMock);

    const view = render(
      <I18nProvider>
        <UndoLastCleanupBar refreshKey={0} onNavigateHistory={vi.fn()} onRestored={vi.fn()} />
      </I18nProvider>
    );
    await waitFor(() => expect(view.getByText(/SESS-OLD/)).toBeTruthy());

    view.rerender(
      <I18nProvider>
        <UndoLastCleanupBar refreshKey={1} onNavigateHistory={vi.fn()} onRestored={vi.fn()} />
      </I18nProvider>
    );
    await waitFor(() => expect(view.getByText(/SESS-NEW/)).toBeTruthy());

    fireEvent.click(view.getByRole('button', { name: /Undo last cleanup/i }));
    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(4));
    expect(JSON.parse(String(fetchMock.mock.calls[2][1]?.body))).toEqual({ session_id: 'SESS-NEW' });
  });

  it('UI-04: CleanersPanel invalidates open plan when PrecisionFilterBar deselects matching items', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            generated_at: '2026-04-01T00:00:00Z',
            total_cleanable_bytes: 1048576,
            total_cleanable_mb: 1,
            total_items: 1,
            reports: [
              {
                cleaner: 'temp',
                min_age_days: 7,
                scanned_roots: [],
                total_cleanable_bytes: 1048576,
                total_cleanable_mb: 1,
                item_count: 1,
                info_items: [],
                notes: [],
                items: [
                  {
                    id: 'TMP-1',
                    cleaner: 'temp',
                    subcategory: 'logs',
                    label: 'old.log',
                    path: 'C:\\Temp\\old.log',
                    size_bytes: 1048576,
                    size_mb: 1,
                    risk: 'safe',
                    preselected: true,
                    action_kind: 'recycle_file',
                    requires_admin: false,
                    info_only: false,
                    reason: 'Temp log',
                    is_dir: false,
                  },
                ],
              },
            ],
          }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            plan_id: 'PLAN-STALE-TEST',
            items: [{ id: 'TMP-1', kind: 'recycle_file', label: 'old.log', target: 'C:\\Temp\\old.log', size_mb: 1, exists_live: true, excluded_by_rule: false }],
          }),
          { status: 200 }
        )
      );
    vi.stubGlobal('fetch', fetchMock);

    const view = render(
      <I18nProvider>
        <CleanersPanel />
      </I18nProvider>
    );
    await waitFor(() => expect(view.getByText('old.log')).toBeTruthy());
    fireEvent.click(view.getByRole('button', { name: /Preview Dry-Run Plan/i }));
    await waitFor(() => expect(view.getByText(/PLAN-STALE-TEST/)).toBeTruthy());

    // Deselect via PrecisionFilterBar (open collapsible Filters drawer first) must immediately dismiss the stale plan
    fireEvent.click(view.getByRole('button', { name: /Filters/i }));
    fireEvent.click(view.getByRole('button', { name: /Deselect Matching/i }));
    expect(view.queryByText(/PLAN-STALE-TEST/)).toBeNull();
  });

  it('UI-04 & UI-05 & API-06: UninstallLeftoversModal requires explicit confirmation before uninstall, sends confirmed:true, and clears plan on checkbox toggle', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ display_name: 'DemoApp', stripped_silent_flags: [] }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);

    const view = render(
      <I18nProvider>
        <UninstallLeftoversModal
          target={{
            name: 'DemoApp',
            publisher: 'DemoCorp',
            registry_hive: 'HKCU',
            registry_subkey: 'DemoAppKey',
            has_uninstall_string: true,
            mode: 'uninstall',
          }}
          onClose={vi.fn()}
        />
      </I18nProvider>
    );

    // Must NOT auto-fire POST /api/apps/uninstall on mount!
    expect(fetchMock).not.toHaveBeenCalled();
    fireEvent.click(view.getByRole('button', { name: /Confirm & Launch Uninstaller/i }));
    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));
    expect(fetchMock.mock.calls[0][0]).toBe('/api/apps/uninstall');
    expect(JSON.parse(String(fetchMock.mock.calls[0][1]?.body))).toEqual({
      hive: 'HKCU',
      subkey: 'DemoAppKey',
      confirmed: true,
    });
    cleanup();

    // Verify StartupManagerPanel sends confirmed: true on toggle
    const startupFetch = vi.fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            entries: [{ id: 'HKCU:App', scope: 'HKCU', name: 'App', command: 'app.exe', enabled: true, impact: 'low', requires_admin: false }],
            boot_duration: { available: false, source: 'test' },
          }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(new Response(JSON.stringify({ ok: true, item_id: 'IT-1' }), { status: 200 }));
    vi.stubGlobal('fetch', startupFetch);
    const sView = render(
      <I18nProvider>
        <StartupManagerPanel />
      </I18nProvider>
    );
    const sw = await sView.findByRole('switch');
    fireEvent.click(sw);
    await waitFor(() => expect(startupFetch).toHaveBeenCalledTimes(2));
    expect(JSON.parse(String(startupFetch.mock.calls[1][1]?.body))).toMatchObject({ confirmed: true });
    cleanup();

    // Verify leftover plan is cleared when user toggles a checkbox
    const leftoverFetch = vi.fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            app_name: 'DemoApp',
            files: [{ path: 'C:\\Users\\Me\\AppData\\DemoApp', root_label: 'AppData', is_dir: true, size_bytes: 1000, file_count: 1, deletable: true, risk: 'moderate' }],
            registry_keys: [],
            total_deletable_bytes: 1000,
          }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            plan_id: 'PLAN-LEFT-1',
            items: [{ id: 'L-1', kind: 'recycle_dir', label: 'DemoApp', target: 'C:\\Users\\Me\\AppData\\DemoApp', size_mb: 1, exists_live: true, excluded_by_rule: false }],
          }),
          { status: 200 }
        )
      );
    vi.stubGlobal('fetch', leftoverFetch);
    const lView = render(
      <I18nProvider>
        <UninstallLeftoversModal target={{ name: 'DemoApp', mode: 'leftovers' }} onClose={vi.fn()} />
      </I18nProvider>
    );
    const cb = await lView.findByRole('checkbox');
    fireEvent.click(cb);
    fireEvent.click(lView.getByRole('button', { name: /Review Recycle Plan/i }));
    await waitFor(() => expect(lView.getByText(/PLAN-LEFT-1/)).toBeTruthy());
    fireEvent.click(cb);
    expect(lView.queryByText(/PLAN-LEFT-1/)).toBeNull();
  });

  it('UI-06: DuplicatesPage scopes smart bulk presets to visible groups and resets selection on rescan', () => {
    const groups = Array.from({ length: 85 }, (_, i) => ({
      hash_sha256: `hash-${i}`,
      copies: 2,
      recoverable_mb: 10,
      category: 'Other',
      files: [
        { name: `f${i}.bin`, path: `D:\\A\\f${i}.bin`, mtime: '2026-01-01', is_recommended_keep: true },
        { name: `f${i}.bin`, path: `D:\\B\\f${i}.bin`, mtime: '2025-01-01', is_recommended_keep: false },
      ],
    }));
    const onRecycle = vi.fn();
    const bundle1: AtlasBundle = {
      ...MIN_BUNDLE,
      duplicates: { generated_at: '2026-04-01T00:00:00Z', verified_groups: groups, duplicate_folders: [] },
    };
    const view = render(
      <I18nProvider>
        <DuplicatesPage
          bundle={bundle1}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={onRecycle}
        />
      </I18nProvider>
    );
    fireEvent.click(view.getByRole('button', { name: 'Keep Newest' }));
    // Only the 40 initially visible groups should be selected, NOT the 45 hidden groups beyond Show more cap
    expect(view.getByRole('button', { name: /Move 40 Selected/i })).toBeTruthy();

    // Rescan (new generated_at) must clear stale selection
    const bundle2: AtlasBundle = {
      ...MIN_BUNDLE,
      duplicates: { generated_at: '2026-04-02T00:00:00Z', verified_groups: groups, duplicate_folders: [] },
    };
    view.rerender(
      <I18nProvider>
        <DuplicatesPage
          bundle={bundle2}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={onRecycle}
        />
      </I18nProvider>
    );
    expect(view.queryByRole('button', { name: /Move .* Selected/i })).toBeNull();
  });

  it('UI-06: DiskMapPage shows Clear Selection and clears stale storage selection on snapshot refresh', () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(null, { status: 404 })));
    const view = render(
      <I18nProvider>
        <DiskMapPage
          bundle={MIN_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          settings={{ ...DEFAULT_ATLAS_SETTINGS, advanced_mode: true }}
        />
      </I18nProvider>
    );
    fireEvent.click(view.getByRole('button', { name: /^Select Matching$/i }));
    expect(view.getByRole('button', { name: /Clear Selection/i })).toBeTruthy();

    view.rerender(
      <I18nProvider>
        <DiskMapPage
          bundle={{ ...MIN_BUNDLE, storage: { ...MIN_BUNDLE.storage, generated_at: '2026-04-02T00:00:00Z' } }}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          settings={{ ...DEFAULT_ATLAS_SETTINGS, advanced_mode: true }}
        />
      </I18nProvider>
    );
    expect(view.queryByRole('button', { name: /Clear Selection/i })).toBeNull();
  });

  it('UI-07: InspectorDrawer ignores stale response from previously inspected path and SectionPromptBar renders errors as alerts', async () => {
    const resolvers: Array<(r: Response) => void> = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(() => new Promise<Response>((resolve) => resolvers.push(resolve)))
    );

    const onRecycle = vi.fn();
    const view = render(
      <I18nProvider>
        <InspectorDrawer path="C:\\OldFolder" onClose={vi.fn()} onInspectPath={vi.fn()} onRequestRecycle={onRecycle} />
      </I18nProvider>
    );
    await waitFor(() => expect(resolvers).toHaveLength(1));

    // Switch quickly to C:\NewFolder before C:\OldFolder responds
    view.rerender(
      <I18nProvider>
        <InspectorDrawer path="C:\\NewFolder" onClose={vi.fn()} onInspectPath={vi.fn()} onRequestRecycle={onRecycle} />
      </I18nProvider>
    );
    await waitFor(() => expect(resolvers).toHaveLength(2));

    // NewFolder resolves first, then OldFolder resolves late
    resolvers[1](new Response(JSON.stringify({ exists: true, name: 'NewFolder', path: 'C:\\NewFolder', is_dir: true }), { status: 200 }));
    await waitFor(() => expect(view.getByText('C:\\NewFolder')).toBeTruthy());
    resolvers[0](new Response(JSON.stringify({ exists: true, name: 'OldFolder', path: 'C:\\OldFolder', is_dir: true }), { status: 200 }));

    fireEvent.click(view.getByRole('button', { name: /Move to Recycle Bin/i }));
    expect(onRecycle).toHaveBeenCalledWith(['C:\\NewFolder']);
    cleanup();

    // SectionPromptBar error renders with role="alert", not "Execution Complete"
    const promptFetch = vi.fn()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            plan_id: 'P-ERR',
            summary: '1 item',
            items: [{ id: 'I-1', kind: 'recycle_file', label: 'tmp', target: 'C:\\tmp', risk: 'safe', size_mb: 1, exists_live: true, excluded_by_rule: false }],
          }),
          { status: 200 }
        )
      )
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: 'Plan expired' }), { status: 400 }));
    vi.stubGlobal('fetch', promptFetch);
    const pView = render(
      <I18nProvider>
        <SectionPromptBar section="cleanup" onExecuted={vi.fn()} onToast={vi.fn()} />
      </I18nProvider>
    );
    fireEvent.click(pView.getByRole('button', { name: /Run Smart Filter/i }));
    const confirmBtn = await pView.findByRole('button', { name: /Confirm & Move to Recycle Bin/i });
    fireEvent.click(confirmBtn);
    const alert = await pView.findByRole('alert');
    expect(alert.textContent).toContain('Plan expired');
    expect(pView.queryByText(/Execution Complete/i)).toBeNull();
  });

  it('UI-13: PrecisionFilterBar rejects nested-paren, brace-quantifier, and quantified-alternation ReDoS patterns', () => {
    expect(compileSafePattern('((a)+)+$', 'regex').matcher).toBeNull();
    expect(compileSafePattern('(a{1,5})+$', 'regex').matcher).toBeNull();
    expect(compileSafePattern('(a|aa)+$', 'regex').matcher).toBeNull();
    expect(compileSafePattern('(?=a)b', 'regex').matcher).toBeNull();
    expect(compileSafePattern('^report_\\d{4}\\.pdf$', 'regex').error).toBeNull();
  });

  it('API-01: exchanges #atlas-bootstrap nonce via POST /api/auth/bootstrap, scrubs URL hash, and recovers on 401 via POST /api/auth/session', async () => {
    window.history.replaceState(null, '', '/#storage&atlas-bootstrap=abc123nonce');
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ token: 'tok-boot-1' }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ ok: true }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);

    await apiFetch('/api/overview');
    expect(window.location.hash).toBe('#storage');
    expect(fetchMock.mock.calls[0][0]).toBe('/api/auth/bootstrap');
    expect(JSON.parse(String(fetchMock.mock.calls[0][1]?.body))).toEqual({ nonce: 'abc123nonce' });
    const headers = fetchMock.mock.calls[1][1]?.headers as Headers;
    expect(headers.get('X-Atlas-Token')).toBe('tok-boot-1');

    // Now test 401 -> POST /api/auth/session retry when meta is empty
    resetAtlasAuthForTest();
    const sessionFetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: 'unauthorized' }), { status: 401 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ token: 'tok-cookie-2' }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ ok: true }), { status: 200 }));
    vi.stubGlobal('fetch', sessionFetch);

    const res = await apiFetch('/api/overview');
    expect(res.status).toBe(200);
    expect(sessionFetch.mock.calls[1][0]).toBe('/api/auth/session');
    const retryHeaders = sessionFetch.mock.calls[2][1]?.headers as Headers;
    expect(retryHeaders.get('X-Atlas-Token')).toBe('tok-cookie-2');
  });
});
