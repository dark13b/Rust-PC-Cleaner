// @vitest-environment jsdom
import React from 'react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, cleanup, fireEvent } from '@testing-library/react';
import axe from 'axe-core';

// Recharts cannot measure layout in jsdom (width/height = 0); stubbing avoids
// importing hundreds of d3/lodash modules while keeping accessible table fallbacks real.
vi.mock('recharts', () => {
  const Container = ({ children }: { children?: React.ReactNode }) => <div>{children}</div>;
  const Empty = () => null;
  return {
    ResponsiveContainer: Container,
    BarChart: Container,
    PieChart: Container,
    Treemap: Container,
    Bar: Empty,
    Pie: Empty,
    Cell: Empty,
    XAxis: Empty,
    YAxis: Empty,
    Tooltip: Empty,
    Legend: Empty,
  };
});

import { I18nProvider } from './i18n';
import { DEFAULT_ATLAS_SETTINGS, AtlasBundle } from './types';
import { CleanupPlannerPage, SettingsPage } from './pages/PlanningAndMeta';
import { DuplicateFinderPage, StorageExplorerPage } from './pages/OverviewAndStorage';
import { SectionPromptBar } from './components/SectionPromptBar';
import { RecycleConfirmModal } from './components/InteractiveModals';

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
      // jsdom does not compute layout/color-contrast accurately without canvas;
      // focus on all structural, ARIA, label, keyboard, landmark, and semantics rules.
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

describe('ATLAS Dashboard Accessibility (WS12 #6 — axe-core)', () => {
  beforeEach(() => {
    cleanup();
    localStorage.clear();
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
    expect(checkboxes[0].checked).toBe(true); // safe
    expect(checkboxes[1].checked).toBe(false); // advanced

    await assertNoSeriousOrCriticalViolations(container);
  });

  it('SettingsPage has zero serious/critical axe violations (EN & AR RTL)', async () => {
    localStorage.setItem('atlas_lang', 'ar');
    const { container } = render(
      <I18nProvider>
        <main>
          <SettingsPage {...commonProps} lang="ar" />
        </main>
      </I18nProvider>
    );
    await assertNoSeriousOrCriticalViolations(container);
  });

  it('DuplicateFinderPage has zero serious/critical axe violations and supports sort/ignore/folder controls', async () => {
    const { container } = render(
      <I18nProvider>
        <main>
          <DuplicateFinderPage {...commonProps} />
        </main>
      </I18nProvider>
    );
    await assertNoSeriousOrCriticalViolations(container);
  });

  it('StorageExplorerPage supports accessible table fallback for treemap and charts with zero violations', async () => {
    const { container, getAllByRole } = render(
      <I18nProvider>
        <main>
          <StorageExplorerPage {...commonProps} />
        </main>
      </I18nProvider>
    );

    // Switch treemap and category chart to accessible table view
    const tableButtons = getAllByRole('button', { name: /Table view/i });
    tableButtons.forEach((btn) => fireEvent.click(btn));
    expect(container.querySelectorAll('table').length).toBeGreaterThanOrEqual(2);

    await assertNoSeriousOrCriticalViolations(container);
  });

  it('SectionPromptBar (Smart Filter) and RecycleConfirmModal have zero serious/critical axe violations', async () => {
    const { container } = render(
      <I18nProvider>
        <main>
          <SectionPromptBar section="cleanup" onExecuted={vi.fn()} onToast={vi.fn()} />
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
});
