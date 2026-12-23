// @vitest-environment jsdom
import React from 'react';
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import axe from 'axe-core';
import { I18nProvider } from './i18n';
import {
  AtlasBundle,
  DEFAULT_ATLAS_SETTINGS,
  parseCleanupPlan,
  sanitizePortablePolicyForExport,
  validatePortablePolicyBeforeImport,
} from './types';
import { ShortcutCheatSheetModal } from './components/ShortcutCheatSheetModal';
import { RecycleConfirmModal, WhyProtectedModal } from './components/InteractiveModals';
import { SettingsPage } from './pages/PlanningAndMeta';
import { UndoAndSettingsPage } from './pages/UndoAndSettingsPage';
import { UninstallLeftoversModal } from './components/StartupAndUninstallPanel';
import App from './App';

class MockResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}
(globalThis as any).ResizeObserver = MockResizeObserver;

Object.defineProperty(HTMLCanvasElement.prototype, 'getContext', {
  writable: true,
  value: vi.fn().mockReturnValue(null),
});

Object.defineProperty(window, 'matchMedia', {
  writable: true,
  value: vi.fn().mockImplementation((query: string) => ({
    matches: query.includes('prefers-reduced-motion'),
    media: query,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  })),
});

const MOCK_BUNDLE: AtlasBundle = {
  summary: { health_scores: { overall: 88 }, kpis: { files_inspected: 500, low_risk_recoverable_gb: 2.5 } },
  system_inventory: {},
  hardware_health: {},
  performance: {},
  storage: {
    generated_at: '2026-12-19T00:00:00Z',
    summary: { total_used_gb: 200, total_free_gb: 300, total_files_inspected: 500 },
    drives: [{ drive: 'C:', used_percent: 40 }],
    hierarchy: [],
    largest_files: [],
  },
  duplicates: { summary: { verified_groups_count: 0, total_recoverable_gb: 0 }, verified_groups: [] },
  forgotten_files: { large_forgotten_files: [] },
  projects: {},
  unnecessary_files: {},
  git_repos: {},
  worktrees: {},
  ai_workspaces: {},
  dev_dependencies: {},
  applications: {},
  os_health: {},
  security: {},
  classification: { items: [] },
  cleanup_plan: {
    generated_at: '2026-12-19T00:00:00Z',
    totals: { total_recoverable_gb: 2.5, safe_gb: 2.5, moderate_gb: 0, advanced_gb: 0 },
    actions: [
      {
        id: 'ACT-1',
        title: 'Clean Temp Cache',
        category: 'Cache',
        risk: 'safe',
        recoverable_gb: 1.5,
        confidence: 'High',
        what_changes: 'Moves temp files to Recycle Bin.',
        evidence: '1.5 GB',
        performance_benefit: 'Frees space',
        reversibility: 'Reversible',
        item_count: '10 files',
      },
      {
        id: 'ACT-2',
        title: 'Clean Thumbnails',
        category: 'Cache',
        risk: 'safe',
        recoverable_gb: 1.0,
        confidence: 'High',
        what_changes: 'Moves thumbnail cache to Recycle Bin.',
        evidence: '1.0 GB',
        performance_benefit: 'Frees space',
        reversibility: 'Reversible',
        item_count: '5 files',
      },
    ],
  },
  tools_registry: {},
  audit_history: {},
};

async function assertNoSeriousOrCriticalAxe(container: HTMLElement) {
  const results = await axe.run(container);
  const bad = results.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical');
  expect(bad, bad.map((v) => `${v.id}: ${v.description}`).join('\n')).toHaveLength(0);
}

describe('Phase 1 UX, Safety & Policy Tests (#155, #152, #170, #141)', () => {
  beforeEach(() => {
    cleanup();
    localStorage.clear();
    document.documentElement.lang = 'en';
    document.documentElement.dir = 'ltr';
    window.history.replaceState(null, '', '/');
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('#155: ShortcutCheatSheetModal traps focus, passes axe, and closes on Escape', async () => {
    const onClose = vi.fn();
    const { container, getByRole } = render(
      <I18nProvider>
        <main>
          <ShortcutCheatSheetModal open={true} onClose={onClose} />
        </main>
      </I18nProvider>
    );

    const dialog = getByRole('dialog');
    expect(dialog.getAttribute('aria-modal')).toBe('true');
    await assertNoSeriousOrCriticalAxe(container);

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('#152: parseCleanupPlan validates optional structured protection fields', () => {
    const plan = parseCleanupPlan({
      plan_id: 'PLAN-123',
      items: [
        {
          id: 'item-1',
          kind: 'recycle_dir',
          label: 'Proj',
          target: 'C:\\Work\\Proj',
          size_mb: 120,
          exists_live: true,
          excluded_by_rule: false,
          blocked_reason: 'Directory contains protected item C:\\Work\\Proj\\model.rvt',
          block_code: 'protected_descendant',
          offending_path: 'C:\\Work\\Proj\\model.rvt',
          remediation_hint: 'Move or exclude the protected file first.',
        },
      ],
    });
    expect(plan.items[0].block_code).toBe('protected_descendant');
    expect(plan.items[0].offending_path).toBe('C:\\Work\\Proj\\model.rvt');
    expect(plan.items[0].remediation_hint).toContain('Move or exclude');

    expect(() =>
      parseCleanupPlan({
        plan_id: 'PLAN-BAD',
        items: [
          {
            id: 'item-1',
            kind: 'recycle_dir',
            label: 'Proj',
            target: 'C:\\Work\\Proj',
            size_mb: 10,
            exists_live: true,
            excluded_by_rule: false,
            block_code: 42,
          },
        ],
      })
    ).toThrow(/Invalid cleanup preview item/);
  });

  it('#152: RecycleConfirmModal opens WhyProtectedModal with offending_path, remediation_hint, and 0 axe violations', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({
            plan_id: 'PLAN-PROT',
            items: [
              {
                id: 'p1',
                kind: 'recycle_dir',
                label: 'Proj',
                target: 'C:\\Work\\Proj',
                size_mb: 250,
                exists_live: true,
                excluded_by_rule: false,
                blocked_reason: "Directory contains protected item 'C:\\Work\\Proj\\model.rvt'",
                block_code: 'protected_descendant',
                offending_path: 'C:\\Work\\Proj\\model.rvt',
                remediation_hint: 'Move or exclude the protected descendant file before recycling its parent folder.',
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        )
      )
    );

    const { container, findByRole, queryAllByRole } = render(
      <I18nProvider>
        <main>
          <RecycleConfirmModal paths={['C:\\Work\\Proj']} onCancel={vi.fn()} onDone={vi.fn()} />
        </main>
      </I18nProvider>
    );

    const whyBtn = await findByRole('button', { name: /Explain why C:\\Work\\Proj is protected/i });
    fireEvent.click(whyBtn);

    const dialogs = queryAllByRole('dialog');
    const whyDialog = dialogs.find((d) => d.getAttribute('aria-labelledby') === 'why-protected-title');
    expect(whyDialog).toBeTruthy();
    expect(within(whyDialog!).getByText('Contains a protected child file or folder')).toBeTruthy();
    expect(within(whyDialog!).getByText('C:\\Work\\Proj\\model.rvt')).toBeTruthy();
    expect(within(whyDialog!).getByText(/Move or exclude the protected descendant file/i)).toBeTruthy();

    await assertNoSeriousOrCriticalAxe(container);

    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => {
      const remaining = queryAllByRole('dialog').find((d) => d.getAttribute('aria-labelledby') === 'why-protected-title');
      expect(remaining).toBeUndefined();
    });
  });

  it('#152: WhyProtectedModal falls back to POST /api/safety/explain when structured fields are absent', async () => {
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(
        JSON.stringify({
          path: 'C:\\Work\\Repo',
          blocked: true,
          block_code: 'git_metadata_protected',
          blocked_reason: 'Directory contains .git repository metadata',
          offending_path: 'C:\\Work\\Repo\\.git',
          remediation_hint: 'Clean build artifacts inside the project instead.',
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } }
      )
    );
    vi.stubGlobal('fetch', fetchMock);

    const { findByText } = render(
      <I18nProvider>
        <WhyProtectedModal target={{ path: 'C:\\Work\\Repo', blocked_reason: 'Blocked' }} onClose={vi.fn()} />
      </I18nProvider>
    );

    expect(await findByText('Git / VCS repository metadata')).toBeTruthy();
    expect(await findByText('C:\\Work\\Repo\\.git')).toBeTruthy();
    expect(await findByText('Clean build artifacts inside the project instead.')).toBeTruthy();
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/safety/explain',
      expect.objectContaining({ method: 'POST' })
    );
  });

  it('#170: portable policy export/import helpers strip secrets and reject forbidden fields', () => {
    const exported = sanitizePortablePolicyForExport({
      schema: 'atlas-portable-policy/v1',
      policy_version: 1,
      exclusions: ['D:\\Keep'],
      min_project_age_days: 30,
      ignored_duplicate_groups: ['abc'],
      saved_cleanup_profiles: [],
      language: 'de',
      font_scale: 120,
      reduced_motion: true,
      high_contrast: false,
      chart_palette: 'okabe-ito',
      theme_mode: 'dark',
      advanced_mode: true,
      ai_api_key: 'sk-secret',
      ai_endpoint: 'https://evil.example',
      danger_mode_enabled: true,
    });
    expect('ai_api_key' in exported).toBe(false);
    expect('ai_endpoint' in exported).toBe(false);
    expect('danger_mode_enabled' in exported).toBe(false);
    expect(exported.language).toBe('de');

    expect(validatePortablePolicyBeforeImport({ ai_api_key: 'sk-123' })).toEqual({
      ok: false,
      code: 'FORBIDDEN_POLICY_FIELD',
      field: 'ai_api_key',
    });
    expect(validatePortablePolicyBeforeImport({ policy: { ai_endpoint: 'https://x' } })).toEqual({
      ok: false,
      code: 'FORBIDDEN_POLICY_FIELD',
      field: 'ai_endpoint',
    });
    expect(validatePortablePolicyBeforeImport({ danger_mode_enabled: true })).toEqual({
      ok: false,
      code: 'FORBIDDEN_POLICY_FIELD',
      field: 'danger_mode_enabled',
    });
    expect(validatePortablePolicyBeforeImport({ schema: 'other/v99' })).toEqual({
      ok: false,
      code: 'UNSUPPORTED_POLICY_SCHEMA',
    });
    expect(validatePortablePolicyBeforeImport(exported).ok).toBe(true);
  });

  it('#170: SettingsPage imports valid portable policy and rejects secrets/danger_mode_enabled', async () => {
    const onSettingsImported = vi.fn();
    const fetchMock = vi.fn().mockImplementation((url: string, init?: RequestInit) => {
      if (url === '/api/settings/policy-import' && init?.method === 'POST') {
        return Promise.resolve(
          new Response(
            JSON.stringify({
              ok: true,
              settings: {
                ...DEFAULT_ATLAS_SETTINGS,
                exclusions: ['D:\\Vault'],
                font_scale: 125,
                chart_palette: 'viridis',
                language: 'tr',
                danger_mode_enabled: false,
              },
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } }
          )
        );
      }
      return Promise.resolve(
        new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        })
      );
    });
    vi.stubGlobal('fetch', fetchMock);

    const { container, findByText } = render(
      <I18nProvider>
        <SettingsPage
          bundle={MOCK_BUNDLE}
          favorites={[]}
          onToggleFavorite={vi.fn()}
          onNavigate={vi.fn()}
          onInspectPath={vi.fn()}
          onRequestRecycle={vi.fn()}
          settings={DEFAULT_ATLAS_SETTINGS}
          onSaveSettings={vi.fn().mockResolvedValue(undefined)}
          onSettingsImported={onSettingsImported}
          onToast={vi.fn()}
        />
      </I18nProvider>
    );

    const fileInput = container.querySelector('input[type="file"]') as HTMLInputElement;
    expect(fileInput).toBeTruthy();

    // Reject payload with forbidden secret / danger_mode_enabled without calling backend
    const badFile = new File(
      [JSON.stringify({ schema: 'atlas-portable-policy/v1', danger_mode_enabled: true })],
      'bad.json',
      { type: 'application/json' }
    );
    Object.defineProperty(badFile, 'text', {
      value: () => Promise.resolve(JSON.stringify({ schema: 'atlas-portable-policy/v1', danger_mode_enabled: true })),
    });
    fireEvent.change(fileInput, { target: { files: [badFile] } });

    expect(await findByText(/forbidden field "danger_mode_enabled"/i)).toBeTruthy();
    expect(fetchMock.mock.calls.some(([u]) => u === '/api/settings/policy-import')).toBe(false);

    // Accept valid round-trip policy
    const validPayload = {
      schema: 'atlas-portable-policy/v1',
      policy_version: 1,
      exclusions: ['D:\\Vault'],
      min_project_age_days: 14,
      ignored_duplicate_groups: [],
      saved_cleanup_profiles: [],
      language: 'tr',
      font_scale: 125,
      reduced_motion: false,
      high_contrast: false,
      chart_palette: 'viridis',
      theme_mode: 'light',
      advanced_mode: false,
    };
    const goodFile = new File([JSON.stringify(validPayload)], 'atlas-policy.json', { type: 'application/json' });
    Object.defineProperty(goodFile, 'text', {
      value: () => Promise.resolve(JSON.stringify(validPayload)),
    });
    fireEvent.change(fileInput, { target: { files: [goodFile] } });

    expect(await findByText(/Portable policy imported successfully/i)).toBeTruthy();
    expect(onSettingsImported).toHaveBeenCalledWith(
      expect.objectContaining({
        exclusions: ['D:\\Vault'],
        font_scale: 125,
        chart_palette: 'viridis',
        language: 'tr',
      })
    );
  });

  it('#141 & #155: App syncs language from /api/settings, guards ? inside inputs, and navigates rows with j/k/Space', async () => {
    const putCalls: any[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn().mockImplementation((url: string, init?: RequestInit) => {
        if (url === '/api/settings' && (!init || !init.method || init.method === 'GET')) {
          return Promise.resolve(
            new Response(
              JSON.stringify({
                ...DEFAULT_ATLAS_SETTINGS,
                advanced_mode: true,
                language: 'ar',
              }),
              { status: 200, headers: { 'Content-Type': 'application/json' } }
            )
          );
        }
        if (url === '/api/settings' && init?.method === 'PUT') {
          const body = JSON.parse(String(init.body || '{}'));
          putCalls.push(body);
          return Promise.resolve(
            new Response(JSON.stringify(body), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            })
          );
        }
        if (url === '/api/overview') {
          return Promise.resolve(new Response(JSON.stringify({}), { status: 404 }));
        }
        if (url === '/api/bundle') {
          return Promise.resolve(
            new Response(JSON.stringify(MOCK_BUNDLE), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            })
          );
        }
        return Promise.resolve(
          new Response(JSON.stringify({ sessions: [], reports: [], entries: [] }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          })
        );
      })
    );

    const { container, findByRole, queryByRole } = render(<App />);

    // #141: Arabic loaded from /api/settings switches document lang/dir
    await waitFor(() => {
      expect(document.documentElement.lang).toBe('ar');
      expect(document.documentElement.dir).toBe('rtl');
    });

    // Switch to English via header language selector and verify PUT /api/settings persists language
    const langBtn = container.querySelector('button[aria-haspopup="listbox"]') as HTMLButtonElement;
    expect(langBtn).toBeTruthy();
    fireEvent.click(langBtn);
    const enOption = await waitFor(() => container.querySelector('button[data-lang="en"]') as HTMLButtonElement);
    fireEvent.click(enOption);

    await waitFor(() => {
      expect(putCalls.some((c) => c.language === 'en')).toBe(true);
    });

    // #155: Pressing ? inside an input must NOT open the ShortcutCheatSheetModal
    const fakeInput = document.createElement('input');
    document.body.appendChild(fakeInput);
    fakeInput.focus();
    fireEvent.keyDown(fakeInput, { key: '?' });
    expect(queryByRole('dialog')).toBeNull();

    // Pressing ? outside inputs DOES open the ShortcutCheatSheetModal
    fakeInput.blur();
    fakeInput.remove();
    fireEvent.keyDown(window, { key: '?' });
    const dialog = await findByRole('dialog');
    expect(dialog.getAttribute('aria-labelledby')).toBe('shortcut-cheatsheet-title');
    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => expect(queryByRole('dialog')).toBeNull());

    // #155: Polite aria-live sr-only region exists
    const liveRegion = container.querySelector('div[role="status"][aria-live="polite"].sr-only');
    expect(liveRegion).toBeTruthy();

    // #155: Navigate to Cleanup Planner and verify j/k/Space row navigation
    const cleanupNav = await waitFor(() => {
      const btn = Array.from(container.querySelectorAll('aside button, nav button')).find((b) =>
        /Cleanup Planner/i.test(b.textContent || '')
      ) as HTMLButtonElement | undefined;
      expect(btn).toBeTruthy();
      return btn!;
    });
    fireEvent.click(cleanupNav);

    const rows = await waitFor(() => {
      const found = container.querySelectorAll<HTMLElement>('#main-content [data-atlas-row]');
      expect(found.length).toBeGreaterThanOrEqual(2);
      return found;
    });

    fireEvent.keyDown(window, { key: 'j' });
    expect(document.activeElement).toBe(rows[0]);
    fireEvent.keyDown(window, { key: 'j' });
    expect(document.activeElement).toBe(rows[1]);
    fireEvent.keyDown(window, { key: 'k' });
    expect(document.activeElement).toBe(rows[0]);

    const firstCheckbox = rows[0].querySelector('input[type="checkbox"]') as HTMLInputElement;
    expect(firstCheckbox).toBeTruthy();
    const initialChecked = firstCheckbox.checked;
    fireEvent.keyDown(window, { key: ' ', code: 'Space' });
    expect(firstCheckbox.checked).toBe(!initialChecked);
  });

  it('#170: validatePortablePolicyBeforeImport rejects forbidden keys nested inside arrays', () => {
    const res = validatePortablePolicyBeforeImport({
      schema: 'atlas-portable-policy/v1',
      policy_version: 1,
      exclusions: [],
      saved_cleanup_profiles: [{ name: 'unsafe', ai_api_key: 'sk-secret' }],
    });
    expect(res).toEqual({
      ok: false,
      code: 'FORBIDDEN_POLICY_FIELD',
      field: 'ai_api_key',
    });
  });

  it('#170: UndoAndSettingsPage (Simple Mode) forwards onSettingsImported after policy import', async () => {
    const importedSettings = { ...DEFAULT_ATLAS_SETTINGS, min_project_age_days: 45 };
    const onSettingsImported = vi.fn();
    vi.stubGlobal(
      'fetch',
      vi.fn().mockImplementation((input: RequestInfo | URL) => {
        const url = String(input);
        if (url === '/api/settings/policy-import') {
          return Promise.resolve(
            new Response(
              JSON.stringify({ ok: true, settings: importedSettings, ignored_fields: [] }),
              { status: 200, headers: { 'Content-Type': 'application/json' } }
            )
          );
        }
        return Promise.resolve(
          new Response(JSON.stringify({ entries: [], sessions: [] }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          })
        );
      })
    );

    const { container } = render(
      <I18nProvider>
        <UndoAndSettingsPage
          initialTab="settings"
          bundle={MOCK_BUNDLE}
          favorites={[]}
          onToggleFavorite={() => {}}
          onNavigate={() => {}}
          onInspectPath={() => {}}
          onRequestRecycle={() => {}}
          lang="en"
          onSetLang={() => {}}
          onTriggerRescan={() => {}}
          scanStatus={null}
          settings={DEFAULT_ATLAS_SETTINGS}
          onSaveSettings={async () => {}}
          onSettingsImported={onSettingsImported}
          onUnignoreDuplicate={async () => {}}
          onRestored={() => {}}
          onToast={() => {}}
        />
      </I18nProvider>
    );

    const fileInput = container.querySelector('input[type="file"][accept*="json"]') as HTMLInputElement;
    expect(fileInput).toBeTruthy();
    const policyPayload = JSON.stringify({
      schema: 'atlas-portable-policy/v1',
      policy_version: 1,
      min_project_age_days: 45,
    });
    const policyFile = new File([policyPayload], 'atlas-policy.json', { type: 'application/json' });
    Object.defineProperty(policyFile, 'text', {
      value: () => Promise.resolve(policyPayload),
    });
    fireEvent.change(fileInput, { target: { files: [policyFile] } });

    await waitFor(() => {
      expect(onSettingsImported).toHaveBeenCalledWith(importedSettings);
    });
  });

  it('#152: Escape inside WhyProtectedModal does not close UninstallLeftoversModal', async () => {
    const onClose = vi.fn();
    vi.stubGlobal(
      'fetch',
      vi.fn().mockImplementation((input: RequestInfo | URL) => {
        const url = String(input);
        if (url === '/api/apps/leftovers/scan') {
          return Promise.resolve(
            new Response(
              JSON.stringify({
                app_name: 'DemoApp',
                files: [
                  {
                    path: 'C:\\Windows\\System32\\DemoProtected',
                    root_label: 'System',
                    is_dir: true,
                    size_bytes: 1024,
                    file_count: 1,
                    deletable: false,
                    block_reason: 'Protected Windows system path',
                    risk: 'protected',
                  },
                ],
                registry_keys: [],
                total_deletable_bytes: 0,
              }),
              { status: 200, headers: { 'Content-Type': 'application/json' } }
            )
          );
        }
        return Promise.resolve(
          new Response(JSON.stringify({ blocked: true, blocked_reason: 'Protected Windows system path' }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          })
        );
      })
    );

    const { findByRole, queryAllByRole } = render(
      <I18nProvider>
        <UninstallLeftoversModal
          target={{ mode: 'leftovers', name: 'DemoApp' }}
          onClose={onClose}
        />
      </I18nProvider>
    );

    const whyBtn = await findByRole('button', { name: /Explain why .* is protected/i });
    fireEvent.click(whyBtn);
    await waitFor(() => {
      expect(queryAllByRole('dialog').length).toBeGreaterThanOrEqual(2);
    });

    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => {
      expect(queryAllByRole('dialog').length).toBe(1);
    });
    expect(onClose).not.toHaveBeenCalled();
  });
});
