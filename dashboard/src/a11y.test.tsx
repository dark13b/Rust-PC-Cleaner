// @vitest-environment jsdom
import React, { useState } from 'react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { waitFor, render, cleanup, fireEvent } from '@testing-library/react';
import axe from 'axe-core';

import { I18nProvider } from './i18n';
import { DEFAULT_ATLAS_SETTINGS, AtlasBundle } from './types';
import { CommandCenterPage } from './pages/CommandCenterPage';
import { QuickCleanPage } from './pages/QuickCleanPage';
import { DiskMapPage } from './pages/DiskMapPage';
import { FileIntelligencePage } from './pages/FileIntelligencePage';
import { DuplicatesPage } from './pages/DuplicatesPage';
import { ForgottenFilesPage } from './pages/ForgottenFilesPage';
import {
  ProjectObservatoryPage, GitRepositoriesPage, WorktreeManagerPage, AiWorkspacesPage,
} from './pages/ProjectsAndDev';
import {
  ApplicationsPage, HardwareHealthPage, SystemHealthPage, PerformancePage, SecurityPage,
} from './pages/SystemAndSecurity';
import {
  CleanupPlannerPage, SkillsAndToolsPage, AuditHistoryPage, SettingsPage,
} from './pages/PlanningAndMeta';
import { HistoryAndUndoPage } from './pages/HistoryAndUndo';
import { CleanersAndOrganizerPage } from './pages/CleanersAndOrganizer';
import { SectionPromptBar } from './components/SectionPromptBar';
import { InspectorDrawer, RecycleConfirmModal } from './components/InteractiveModals';

// Polyfill ResizeObserver for Recharts ResponsiveContainer in jsdom
class MockResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}
(globalThis as any).ResizeObserver = MockResizeObserver;

// Avoid jsdom "Not implemented: HTMLCanvasElement.prototype.getContext" exceptions inside axe-core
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
  summary: {
    health_scores: { overall: 82 },
    kpis: { files_inspected: 1200, low_risk_recoverable_gb: 4.5, protected_pro_files: 12 },
  },
  system_inventory: {},
  hardware_health: {},
  performance: {},
  storage: {
    generated_at: '2026-01-01T00:00:00Z',
    summary: { total_used_gb: 300, total_free_gb: 200, total_files_inspected: 1200 },
    drives: [{ drive: 'C:', used_percent: 60 }],
    hierarchy: [
      { name: 'C:', path: 'C:\\', gb: 300, files: 1200, children: [{ name: 'Temp', path: 'C:\\Temp', gb: 4.5, files: 20 }] },
    ],
    by_category: [{ category: 'Temp', gb: 4.5 }],
    special_buckets: [{ bucket: 'Temp', count: 20, gb: 4.5 }],
    largest_files: [],
  },
  duplicates: {
    generated_at: '2026-01-01T00:00:00Z',
    summary: { verified_groups_count: 1, verified_redundant_files: 1, total_recoverable_gb: 0.5 },
    verified_groups: [
      {
        hash_sha256: 'deadbeef00112233',
        copies: 2,
        recoverable_mb: 512,
        category: 'Archive',
        reason: 'Newest copy retained',
        files: [
          { name: 'archive.zip', path: 'D:\\Keep\\archive.zip', is_recommended_keep: true, mtime: '2026-01-01T00:00:00Z' },
          { name: 'archive.zip', path: 'D:\\Dup\\archive.zip', is_recommended_keep: false, mtime: '2025-12-01T00:00:00Z' },
        ],
      },
    ],
    duplicate_folders: [
      {
        merkle_hash: 'abcdef1234567890',
        file_count: 4,
        total_bytes: 10485760,
        total_mb: 10,
        recoverable_bytes: 10485760,
        recoverable_mb: 10,
        folders: ['D:\\Backups\\A', 'D:\\Backups\\B'],
      },
    ],
  },
  forgotten_files: { generated_at: '2026-01-01T00:00:00Z', age_buckets: {}, large_forgotten_files: [] },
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
    generated_at: '2026-01-01T00:00:00Z',
    totals: { total_recoverable_gb: 12.5, safe_gb: 4.5, moderate_gb: 3.0, advanced_gb: 5.0 },
    actions: [
      {
        id: 'CLN-001',
        title: 'Clear User Temp Files',
        category: 'Cache & Temp Cleanup',
        risk: 'safe',
        risk_tier: 'Low-Risk',
        timeline: 'Quick Wins',
        recoverable_gb: 4.5,
        confidence: 'High',
        what_changes: 'Moves temp files to Recycle Bin.',
        evidence: 'Temp: 4.5 GB',
        performance_benefit: 'Frees C: space',
        reversibility: 'Reproducible',
        item_count: '20 files',
      },
      {
        id: 'CLN-002',
        title: 'Prune Unused AI Model Caches',
        category: 'AI Model Caches',
        risk: 'advanced',
        risk_tier: 'Advanced',
        timeline: 'This Week',
        recoverable_gb: 5.0,
        confidence: 'Medium',
        what_changes: 'Removes unused weights.',
        evidence: '5.0 GB',
        performance_benefit: 'Frees C: space',
        reversibility: 'Re-downloadable',
        item_count: 'AI models',
      },
    ],
  },
  tools_registry: {},
  audit_history: {},
};

const commonProps = {
  bundle: MOCK_BUNDLE,
  favorites: [],
  onToggleFavorite: vi.fn(),
  onNavigate: vi.fn(),
  onInspectPath: vi.fn(),
  onRequestRecycle: vi.fn(),
  lang: 'en' as const,
  onSetLang: vi.fn(),
  onTriggerRescan: vi.fn(),
  scanStatus: { running: false },
  settings: {
    ...DEFAULT_ATLAS_SETTINGS,
    exclusions: ['*.bak', 'D:\\Keep'],
    font_scale: 115,
  },
  onSaveSettings: vi.fn().mockResolvedValue(undefined),
  onIgnoreDuplicate: vi.fn().mockResolvedValue(undefined),
  onUnignoreDuplicate: vi.fn().mockResolvedValue(undefined),
  onToast: vi.fn(),
};

async function assertNoSeriousOrCriticalViolations(container: HTMLElement) {
  const results = await axe.run(container, {
    rules: {
      'color-contrast': { enabled: false },
    },
  });
  const bad = results.violations.filter(
    (v) => v.impact === 'serious' || v.impact === 'critical'
  );
  if (bad.length > 0) {
    const summary = bad
      .map((v) => `${v.id} (${v.impact}): ${v.description} [${v.nodes.length} nodes]`)
      .join('\n');
    throw new Error(`Axe serious/critical violations found:\n${summary}`);
  }
  expect(bad).toHaveLength(0);
}

describe('ATLAS Dashboard Accessibility (#37 — full axe-core & focus trap)', () => {
  beforeEach(() => {
    cleanup();
    localStorage.clear();
    // Mock fetch for pages that query /api/* on mount (History, Cleaners, Startup, SSE)
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(JSON.stringify({ sessions: [], reports: [], entries: [], boot_duration: { available: false } }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        })
      )
    );
  });

  it('CleanupPlannerPage has zero serious/critical axe violations and preselects only safe items', async () => {
    const { container, getAllByRole } = render(
      <I18nProvider>
        <main>
          <CleanupPlannerPage {...commonProps} />
        </main>
      </I18nProvider>
    );

    const checkboxes = getAllByRole('checkbox') as HTMLInputElement[];
    expect(checkboxes.length).toBe(2);
    expect(checkboxes[0].checked).toBe(true);
    expect(checkboxes[1].checked).toBe(false);

    await assertNoSeriousOrCriticalViolations(container);
  });

  it('SettingsPage has zero serious/critical axe violations (AR RTL & High Contrast)', async () => {
    localStorage.setItem('atlas_lang', 'ar');
    const { container } = render(
      <I18nProvider>
        <main>
          <SettingsPage {...commonProps} lang="ar" settings={{ ...commonProps.settings, high_contrast: true, chart_palette: 'okabe-ito' }} />
        </main>
      </I18nProvider>
    );
    await assertNoSeriousOrCriticalViolations(container);
  });

  it('DiskMapPage supports accessible table fallback with zero violations', async () => {
    const { container, getAllByRole } = render(
      <I18nProvider>
        <main>
          <DiskMapPage {...commonProps} />
        </main>
      </I18nProvider>
    );

    const tableButtons = getAllByRole('button', { name: /Table view/i });
    tableButtons.forEach((btn) => fireEvent.click(btn));
    expect(container.querySelectorAll('table').length).toBeGreaterThanOrEqual(2);

    await assertNoSeriousOrCriticalViolations(container);
  });

  it.each([
    ['CommandCenterPage', () => <CommandCenterPage {...commonProps} />],
    ['QuickCleanPage', () => <QuickCleanPage {...commonProps} />],
    ['FileIntelligencePage', () => <FileIntelligencePage {...commonProps} />],
    ['DuplicatesPage', () => <DuplicatesPage {...commonProps} />],
    ['ForgottenFilesPage', () => <ForgottenFilesPage {...commonProps} />],
    ['ProjectObservatoryPage', () => <ProjectObservatoryPage {...commonProps} />],
    ['GitRepositoriesPage', () => <GitRepositoriesPage {...commonProps} />],
    ['WorktreeManagerPage', () => <WorktreeManagerPage {...commonProps} />],
    ['AiWorkspacesPage', () => <AiWorkspacesPage {...commonProps} />],
    ['ApplicationsPage', () => <ApplicationsPage {...commonProps} />],
    ['HardwareHealthPage', () => <HardwareHealthPage {...commonProps} />],
    ['SystemHealthPage', () => <SystemHealthPage {...commonProps} />],
    ['PerformancePage', () => <PerformancePage {...commonProps} />],
    ['SecurityPage', () => <SecurityPage {...commonProps} />],
    ['SkillsAndToolsPage', () => <SkillsAndToolsPage {...commonProps} />],
    ['AuditHistoryPage', () => <AuditHistoryPage {...commonProps} />],
    ['HistoryAndUndoPage', () => <HistoryAndUndoPage onRestored={vi.fn()} onToast={vi.fn()} />],
    ['CleanersAndOrganizerPage', () => <CleanersAndOrganizerPage bundle={MOCK_BUNDLE} onToast={vi.fn()} />],
  ])('%s has zero serious/critical axe violations', async (_name, renderPage) => {
    const { container } = render(
      <I18nProvider>
        <main>{renderPage()}</main>
      </I18nProvider>
    );
    await assertNoSeriousOrCriticalViolations(container);
  });

  it('SectionPromptBar, InspectorDrawer, and RecycleConfirmModal have zero serious/critical axe violations', async () => {
    const { container } = render(
      <I18nProvider>
        <main>
          <SectionPromptBar section="cleanup" onExecuted={vi.fn()} onToast={vi.fn()} />
          <InspectorDrawer
            path="C:\\Temp\\sample.tmp"
            onClose={vi.fn()}
            onInspectPath={vi.fn()}
            onRequestRecycle={vi.fn()}
          />
          <RecycleConfirmModal
            paths={['C:\\Temp\\sample.tmp']}
            onCancel={vi.fn()}
            onDone={vi.fn()}
          />
        </main>
      </I18nProvider>
    );
    await assertNoSeriousOrCriticalViolations(container);
  });

  it('RecycleConfirmModal traps Tab focus, closes on Escape, and restores focus to trigger (#37)', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify({
      plan_id: 'plan_demo', items: [{ id: 'REC-1', kind: 'recycle_file', label: 'sample.tmp',
        target: 'C:\\Temp\\sample.tmp', size_mb: 1, exists_live: true, excluded_by_rule: false }],
    }))));
    function Harness() {
      const [open, setOpen] = useState(false);
      return (
        <I18nProvider>
          <button type="button" onClick={() => setOpen(true)}>
            Open Recycle Modal
          </button>
          <RecycleConfirmModal
            paths={open ? ['C:\\Temp\\sample.tmp'] : null}
            onCancel={() => setOpen(false)}
            onDone={vi.fn()}
          />
        </I18nProvider>
      );
    }

    const { getByRole, queryByRole } = render(<Harness />);
    const trigger = getByRole('button', { name: 'Open Recycle Modal' });
    trigger.focus();
    expect(document.activeElement).toBe(trigger);

    fireEvent.click(trigger);
    const dialog = getByRole('dialog');
    expect(dialog.contains(document.activeElement)).toBe(true);

    // Tab wraps within modal buttons
    const buttons = await waitFor(() => {
      const enabled = Array.from(dialog.querySelectorAll<HTMLButtonElement>('button:not([disabled])'));
      expect(enabled.length).toBe(2);
      return enabled;
    });
    expect(buttons.length).toBeGreaterThanOrEqual(2);
    buttons[buttons.length - 1].focus();
    fireEvent.keyDown(window, { key: 'Tab' });
    expect(document.activeElement).toBe(buttons[0]);

    // Shift+Tab wraps backwards
    fireEvent.keyDown(window, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(buttons[buttons.length - 1]);

    // Escape closes modal and restores focus to trigger
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});
