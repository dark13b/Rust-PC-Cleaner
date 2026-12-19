// @vitest-environment jsdom
import React from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import axe from 'axe-core';
import { I18nProvider } from './i18n';
import {
  ContainerRuntimeCard,
  DevEcosystemAuditPanels,
  LocalAiHubPanel,
  type AiHubResponse,
  type ContainersResponse,
  type DevAuditResponse,
} from './components/Phase4DevPanels';
import {
  Phase4ProPanels,
  type ProCleanersSummary,
} from './components/Phase4ProPanels';
import { AiWorkspacesPage } from './pages/ProjectsAndDev';
import { CleanersAndOrganizerPage } from './pages/CleanersAndOrganizer';
import { DEFAULT_ATLAS_SETTINGS, type AtlasBundle } from './types';

Object.defineProperty(HTMLCanvasElement.prototype, 'getContext', {
  writable: true,
  value: vi.fn().mockReturnValue(null),
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function wrap(node: React.ReactElement) {
  return render(<I18nProvider><main>{node}</main></I18nProvider>);
}

async function assertCleanAxe(container: HTMLElement) {
  const results = await axe.run(container, {
    rules: { 'color-contrast': { enabled: false } },
  });
  const bad = results.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical');
  expect(bad.map((v) => `${v.id}: ${v.description}`)).toEqual([]);
}

const MOCK_AI_HUB: AiHubResponse = {
  total_bytes: 9_663_676_416,
  duplicate_waste_bytes: 4_831_838_208,
  models: [
    {
      id: 'ollama-llama3',
      runtime: 'ollama',
      category: 'llm',
      name: 'llama3:8b',
      quantization: 'Q4_K_M',
      path: 'C:\\Users\\demo\\.ollama\\models\\blobs\\sha256-abc',
      size_bytes: 4_831_838_208,
      last_used: '2026-12-01',
      duplicate_group: 'dup-1',
      risk: 'advanced',
      manifest_managed: true,
      remove_command: 'ollama rm llama3:8b',
    },
    {
      id: 'lmstudio-llama3',
      runtime: 'lmstudio',
      category: 'llm',
      name: 'llama3-8b.gguf',
      quantization: 'FP16',
      path: 'C:\\Users\\demo\\.lmstudio\\models\\llama3-8b.gguf',
      size_bytes: 4_831_838_208,
      last_used: null,
      duplicate_group: 'dup-1',
      risk: 'advanced',
      manifest_managed: false,
      remove_command: null,
    },
  ],
};

const MOCK_CONTAINERS: ContainersResponse = {
  runtimes: [
    {
      runtime: 'docker',
      daemon_running: true,
      status_note: '',
      images_total_bytes: 2_147_483_648,
      images_reclaimable_bytes: 536_870_912,
      containers_total_bytes: 104_857_600,
      containers_reclaimable_bytes: 52_428_800,
      build_cache_total_bytes: 1_073_741_824,
      build_cache_reclaimable_bytes: 1_073_741_824,
      volumes_total_bytes: 268_435_456,
      volumes_reclaimable_bytes: 67_108_864,
      safe_prune_commands: ['docker builder prune'],
      volume_warning: 'Pruning volumes can permanently delete databases.',
    },
    {
      runtime: 'podman',
      daemon_running: false,
      status_note: 'Podman machine is stopped.',
      images_total_bytes: 0,
      images_reclaimable_bytes: 0,
      containers_total_bytes: 0,
      containers_reclaimable_bytes: 0,
      build_cache_total_bytes: 0,
      build_cache_reclaimable_bytes: 0,
      volumes_total_bytes: 0,
      volumes_reclaimable_bytes: 0,
      safe_prune_commands: [],
      volume_warning: '',
    },
  ],
};

const MOCK_DEV_AUDIT: DevAuditResponse = {
  mobile_sdk: {
    avd_bytes: 2_147_483_648,
    stale_gradle_dists_bytes: 536_870_912,
    stale_ndk_bytes: 0,
    ios_backups_bytes: 1_073_741_824,
    items: [
      {
        kind: 'ios_backup',
        label: 'iPhone Backup',
        path: 'C:\\Users\\demo\\AppData\\Roaming\\Apple Computer\\MobileSync\\Backup\\abc',
        size_bytes: 1_073_741_824,
        read_only: true,
        risk: 'advanced',
      },
    ],
  },
  rust_ecosystem: {
    active_toolchain: 'stable-x86_64-pc-windows-msvc',
    toolchains: [
      { name: 'stable-x86_64-pc-windows-msvc', path: 'C:\\Users\\demo\\.rustup\\toolchains\\stable', size_bytes: 1_200_000_000, is_default: true, uninstall_cmd: null },
      { name: 'nightly-2025-01-01', path: 'C:\\Users\\demo\\.rustup\\toolchains\\nightly', size_bytes: 900_000_000, is_default: false, uninstall_cmd: 'rustup toolchain uninstall nightly-2025-01-01' },
    ],
    sccache_bytes: 524_288_000,
    cargo_registry_src_bytes: 262_144_000,
    dormant_targets: [{ path: 'D:\\OldRepo\\target', size_bytes: 3_221_225_472, age_days: 120 }],
  },
  node_ecosystem: {
    total_node_modules_bytes: 1_500_000_000,
    estimated_pnpm_savings_bytes: 800_000_000,
    stores: [{ manager: 'pnpm', path: 'C:\\Users\\demo\\AppData\\Local\\pnpm\\store', size_bytes: 600_000_000, prune_cmd: 'pnpm store prune' }],
    top_node_modules: [{ path: 'D:\\App\\node_modules', size_bytes: 400_000_000, age_days: 45, uses_pnpm_links: true }],
  },
  virtual_disks: [
    { path: 'D:\\VMs\\ubuntu.vhdx', format: 'vhdx', provider: 'WSL2', size_bytes: 10_737_418_240, attached: true, read_only: true },
  ],
  databases: [
    { path: 'D:\\Data\\app.sqlite', engine: 'sqlite', size_bytes: 268_435_456, reclaimable_freelist_bytes: 80_000_000, advice: 'Run VACUUM offline' },
  ],
  git_maintenance: [
    { repo_path: 'D:\\Repos\\atlas', git_dir_bytes: 300_000_000, pack_bytes: 200_000_000, loose_objects: 150, lfs_bytes: 80_000_000, recommended_cmds: ['git gc --prune=now'] },
  ],
  ide_bloat: [
    { ide: 'VS Code', subcategory: 'CachedExtensionVSIXs', path: 'C:\\Users\\demo\\AppData\\Roaming\\Code\\CachedExtensionVSIXs', size_bytes: 200_000_000, risk: 'safe' },
  ],
  python_ml: [
    { tool: 'uv', path: 'C:\\Users\\demo\\AppData\\Local\\uv\\cache', size_bytes: 450_000_000, risk: 'safe', command_preview: 'uv cache clean' },
  ],
};

const MOCK_PRO_SUMMARY: ProCleanersSummary = {
  browsers: {
    honest_pledge: 'Cache-only: Cookies, passwords, history, and extensions are never read or deleted.',
    items: [
      { browser: 'Chrome', cache_kind: 'Cache_Data', path: 'C:\\Users\\demo\\AppData\\Local\\Google\\Chrome\\Cache\\Cache_Data', size_bytes: 420_000_000, locked_files_skipped: 3 },
    ],
  },
  messaging: {
    protected_note: 'Telegram tdata keys and chat SQLite databases are hard-blocked.',
    items: [
      { app: 'Telegram', cache_kind: 'media_cache', path: 'C:\\Users\\demo\\AppData\\Roaming\\Telegram Desktop\\tdata\\user_data\\media_cache', size_bytes: 310_000_000, risk: 'moderate' },
    ],
  },
  daw_audio: [
    { app: 'REAPER', kind: 'reapeaks', path: 'D:\\Audio\\track.reapeaks', size_bytes: 12_000_000, risk: 'safe' },
  ],
  video_motion: [
    { app: 'After Effects', kind: 'Disk Cache', path: 'D:\\Cache\\AE', size_bytes: 2_000_000_000, risk: 'safe' },
  ],
  photo_raw_helper: {
    lightroom_caches: [{ path: 'D:\\Photos\\Catalog Previews.lrdata', size_bytes: 500_000_000, age_days: 30 }],
    raw_jpeg_pairs: [{ raw_master_path: 'D:\\Photos\\IMG_001.CR3', jpeg_sibling_path: 'D:\\Photos\\IMG_001.JPG', jpeg_bytes: 6_000_000, risk: 'advanced' }],
    orphan_xmp_sidecars: [{ path: 'D:\\Photos\\OLD_999.xmp', size_bytes: 16_384, risk: 'advanced' }],
  },
  cad_3d_slicers: [
    { app: 'Bambu Studio', path: 'C:\\Users\\demo\\AppData\\Roaming\\BambuStudio\\cache', size_bytes: 95_000_000, risk: 'safe' },
  ],
};

describe('Phase 4 UI (#113..#122, #125..#132, Local AI Hub)', () => {
  it('#114 LocalAiHubPanel scans /api/ai/hub and copies ollama rm command', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { writable: true, value: { writeText } });
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify(MOCK_AI_HUB), { status: 200 })));

    const { container } = wrap(<LocalAiHubPanel />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));

    expect(await screen.findByText('llama3:8b')).toBeTruthy();
    expect(screen.getByText('Q4_K_M')).toBeTruthy();
    expect(screen.getAllByText('Duplicate').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('Manifest-managed')).toBeTruthy();
    expect(screen.getByText('ollama rm llama3:8b')).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('ollama rm llama3:8b'));
    await assertCleanAxe(container);
  });

  it('#113 ContainerRuntimeCard handles running runtime, warning, and stopped daemon', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify(MOCK_CONTAINERS), { status: 200 })));

    const { container } = wrap(<ContainerRuntimeCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));

    expect(await screen.findByText('docker')).toBeTruthy();
    expect(screen.getByText('Running')).toBeTruthy();
    expect(screen.getByText('Daemon not running')).toBeTruthy();
    expect(screen.getByText('Pruning volumes can permanently delete databases.')).toBeTruthy();
    expect(screen.getByText('docker builder prune')).toBeTruthy();
    await assertCleanAxe(container);
  });

  it('#115..#122 DevEcosystemAuditPanels renders all 8 ecosystem audit cards', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify(MOCK_DEV_AUDIT), { status: 200 })));

    const { container } = wrap(<DevEcosystemAuditPanels />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));

    expect(await screen.findByText('iPhone Backup')).toBeTruthy();
    expect(screen.getByText('Active default')).toBeTruthy();
    expect(screen.getByText('pnpm links')).toBeTruthy();
    expect(screen.getByText('WSL2')).toBeTruthy();
    expect(screen.getByText('Run VACUUM offline')).toBeTruthy();
    expect(screen.getByText('git gc --prune=now')).toBeTruthy();
    expect(screen.getByText('CachedExtensionVSIXs')).toBeTruthy();
    expect(screen.getByText('uv cache clean')).toBeTruthy();
    await assertCleanAxe(container);
  });

  it('#125..#129, #132 Phase4ProPanels renders Honest Limits pledge and all 4 cards', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify(MOCK_PRO_SUMMARY), { status: 200 })));

    const { container } = wrap(<Phase4ProPanels />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));

    expect(await screen.findByText('Honest Limits')).toBeTruthy();
    expect(screen.getByText('3 locked skipped')).toBeTruthy();
    expect(screen.getByText('Telegram')).toBeTruthy();
    expect(screen.getByText('REAPER')).toBeTruthy();
    expect(screen.getByText('After Effects')).toBeTruthy();
    expect(screen.getByText('Bambu Studio')).toBeTruthy();
    expect(screen.getByText('D:\\Photos\\IMG_001.CR3')).toBeTruthy();
    expect(screen.getByText('D:\\Photos\\OLD_999.xmp')).toBeTruthy();
    await assertCleanAxe(container);
  });

  it('shows graceful error alert on HTTP failure', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response('fail', { status: 500 })));
    wrap(<LocalAiHubPanel />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('HTTP 500');
  });

  it('renders cleanly in Arabic RTL with zero serious/critical axe violations', async () => {
    localStorage.setItem('atlas_lang', 'ar');
    const { container } = wrap(
      <>
        <LocalAiHubPanel initialData={MOCK_AI_HUB} />
        <ContainerRuntimeCard initialData={MOCK_CONTAINERS} />
        <Phase4ProPanels initialData={MOCK_PRO_SUMMARY} />
      </>
    );
    expect(document.documentElement.dir).toBe('rtl');
    await assertCleanAxe(container);
  });

  it('mounts Phase 4 panels inside AiWorkspacesPage and CleanersAndOrganizerPage', () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify({ reports: [] }), { status: 200 })));
    const bundle = {
      ai_workspaces: {},
      dev_dependencies: {},
    } as unknown as AtlasBundle;

    const a = wrap(
      <AiWorkspacesPage
        bundle={bundle}
        favorites={[]}
        onToggleFavorite={vi.fn()}
        onNavigate={vi.fn()}
        onInspectPath={vi.fn()}
        onRequestRecycle={vi.fn()}
        onToast={vi.fn()}
        settings={DEFAULT_ATLAS_SETTINGS}
      />
    );
    expect(screen.getByText('Local AI Model Hub')).toBeTruthy();
    expect(screen.getByText('Container Runtimes')).toBeTruthy();
    expect(screen.getByText('Dev Ecosystem Audit')).toBeTruthy();
    a.unmount();

    wrap(<CleanersAndOrganizerPage bundle={bundle} onToast={vi.fn()} />);
    expect(screen.getByText('Specialized Pro & App Cleaners')).toBeTruthy();
  });
});
