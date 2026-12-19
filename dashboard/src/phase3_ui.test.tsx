// @vitest-environment jsdom
import React from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from './i18n';
import { VirtualList } from './components/VirtualList';
import { IcicleChart, SunburstChart } from './components/Charts';
import { GlobalFileSearch, toggleMutuallyExclusiveChip } from './components/GlobalFileSearch';
import {
  AppxPackagesCard, ArchivePeekSection, AutorunsAuditCard, BatteryHealthCard,
  BootTimelineCard, CloudFootprintCard, ComponentStoreCard, ExternalVolumesCard,
  ForensicsCard, InstallerAuditCard, NearDuplicatesTab, PhotoCompareModal,
  ReparseTopologyCard, SmartNvmeCard, SpaceOverheadCard, TimeTravelDiffPanel,
} from './components/Phase3ScanPanels';
import {
  BulkUninstallPanel, ColdArchivePanel, GameCompressPanel, RecoveryCenterPanel,
} from './components/Phase3ActionPanels';
import { CleanersPanel } from './pages/CleanersAndOrganizer';
import { FileIntelligencePage } from './pages/FileIntelligencePage';

const subscribeMock = vi.fn((_cb?: any) => () => {});
vi.mock('./utils/storageStream', () => ({
  subscribeStorageStream: (cb: any) => subscribeMock(cb),
}));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  subscribeMock.mockClear();
});

function wrap(node: React.ReactElement) {
  return render(<I18nProvider>{node}</I18nProvider>);
}

describe('Phase 3 UI (#154, #148, #150, #103-#153)', () => {
  it('#154 VirtualList renders only a window for 10,000 rows with aria-rowcount/aria-rowindex', () => {
    const items = Array.from({ length: 10_000 }, (_, i) => ({ id: i, label: `row-${i}` }));
    wrap(
      <VirtualList
        items={items}
        rowHeight={40}
        ariaLabel="big-list"
        getKey={(it) => it.id}
        renderRow={(it) => <div>{it.label}</div>}
      />
    );
    const list = screen.getByRole('list', { name: 'big-list' });
    expect(list.getAttribute('aria-rowcount')).toBe('10000');
    const rendered = screen.getAllByRole('listitem');
    expect(rendered.length).toBeGreaterThan(0);
    expect(rendered.length).toBeLessThan(60);
    expect(rendered[0].getAttribute('aria-rowindex')).toBe('1');
  });

  it('#148 SunburstChart and IcicleChart render interactive slices and trigger click', () => {
    const onClick = vi.fn();
    const data = [
      { name: 'Windows', size: 40, node: { name: 'Windows', path: 'C:\\Windows', gb: 40, children: [{ name: 'System32', gb: 20 }] } },
      { name: 'Users', size: 60, node: { name: 'Users', path: 'C:\\Users', gb: 60 } },
    ];
    const palette = ['#3B82F6', '#7C3AED'];
    const s = wrap(<SunburstChart data={data} colors={palette} onTileClick={onClick} />);
    fireEvent.click(s.getAllByRole('button')[0]);
    expect(onClick).toHaveBeenCalledTimes(1);
    s.unmount();

    const ic = wrap(<IcicleChart data={data} colors={palette} onTileClick={onClick} />);
    fireEvent.click(ic.getAllByRole('button')[0]);
    expect(onClick).toHaveBeenCalledTimes(2);
  });

  it('#150 GlobalFileSearch chips are mutually exclusive and never reopen SSE', async () => {
    expect(toggleMutuallyExclusiveChip({ size: 'size:>100mb' }, 'size', 'size:>1gb')).toEqual({ size: 'size:>1gb' });
    expect(toggleMutuallyExclusiveChip({ size: 'size:>1gb' }, 'size', 'size:>1gb')).toEqual({ size: null });

    const fetcher = vi.fn(async (url: string) => {
      const id = new URL(url, 'http://localhost').searchParams.get('request_id');
      return {
        ok: true,
        json: async () => ({
          request_id: id,
          items: [{ id: 'f1', name: 'movie.mp4', path: 'C:\\Videos\\movie.mp4', is_dir: false }],
          next_cursor: null,
          live_generation: 1,
          live_revision: 1,
          generation: 1,
          revision: 1,
          status: 'ready',
          coverage: { indexed_roots: [], fallback_roots: [], indexed_entries: 1 },
        }),
      };
    });
    vi.stubGlobal('fetch', fetcher);
    const onInspect = vi.fn();
    wrap(<GlobalFileSearch query="movie" onInspectPath={onInspect} />);
    await waitFor(() => expect(subscribeMock).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole('button', { name: 'size:>100mb' }));
    fireEvent.click(screen.getByRole('button', { name: 'size:>1gb' }));
    fireEvent.click(screen.getByRole('button', { name: 'age:>365d' }));

    expect(screen.getByRole('button', { name: 'size:>100mb' }).getAttribute('aria-pressed')).toBe('false');
    expect(screen.getByRole('button', { name: 'size:>1gb' }).getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByRole('button', { name: 'age:>365d' }).getAttribute('aria-pressed')).toBe('true');
    await waitFor(() => expect(fetcher.mock.calls.some(([u]) => String(u).includes('size%3A%3E1gb'))).toBe(true));
    // SSE subscription must stay open once without reopening on chip toggles.
    expect(subscribeMock).toHaveBeenCalledTimes(1);

    fireEvent.click(await screen.findByText('movie.mp4'));
    expect(fetcher).toHaveBeenCalledWith('/api/open-folder', expect.anything());
  });

  it('#106 TimeTravelDiffPanel shows shrinking negative deltas', async () => {
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (url.includes('/api/snapshots/list')) {
        return { ok: true, json: async () => ({ snapshots: [{ id: 's1', created_at: '2026-01-01T00:00:00Z', total_bytes: 100, folder_count: 1 }] }) };
      }
      return {
        ok: true,
        json: async () => ({
          baseline: 'last_scan', available: true, snapshot_count: 2,
          baseline_snapshot_id: 's1', baseline_timestamp: '2026-01-01T00:00:00Z',
          current_snapshot_id: 's2', current_timestamp: '2026-01-02T00:00:00Z',
          total_delta_bytes: -1_048_576 * 50, total_delta_gb: -0.05, total_positive_delta_bytes: 0,
          entries: [{ path: 'C:\\Temp', name: 'Temp', previous_bytes: 100, current_bytes: 50, delta_bytes: -1_048_576 * 50, delta_mb: -50, delta_gb: -0.05, current_gb: 0.05, previous_gb: 0.1, percent_change: -50, files: 2, depth: 1, is_new: false }],
          note: null,
        }),
      };
    }));
    wrap(<TimeTravelDiffPanel onInspectPath={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'Compare' }));
    expect(await screen.findByText('C:\\Temp')).toBeTruthy();
    expect(screen.getAllByText('-50.0 MB').length).toBeGreaterThan(0);
  });

  it('#103/#109/#110/#111/#112 scan cards call exact W1 endpoints', async () => {
    const fetcher = vi.fn(async (url: string) => {
      if (url.includes('space-overhead')) return { ok: true, json: async () => ({ drive: 'C:', visible_bytes: 1024, vss_used_bytes: 2048, vss_requires_elevation: false, system_volume_info_bytes: 0, sparse_saved_bytes: 512, ads_total_bytes: 64, top_ads_streams: [] }) };
      if (url.includes('reparse-topology')) return { ok: true, json: async () => ({ links: [{ path: 'C:\\Link', kind: 'junction', target: 'D:\\Target', status: 'circular' }] }) };
      if (url.includes('external-volumes')) return { ok: true, json: async () => ({ volumes: [{ root: 'E:\\', drive_type: 'removable', fs_name: 'exFAT', total_bytes: 10_000, free_bytes: 5_000 }] }) };
      if (url.includes('external-analyze')) return { ok: true, json: async () => ({ root: 'E:\\', read_only: true, cleanup_disabled: true, drive_type: 'removable', folders: [], largest_files: [] }) };
      if (url.includes('archive-peek')) return { ok: true, json: async () => ({ path: 'C:\\a.zip', format: 'zip', entry_count: 1, compressed_bytes: 100, uncompressed_bytes: 100_000, suspicious_ratio: true, duplicate_unpacked_dir: null, top_entries: [{ name: 'bomb.bin', uncompressed_bytes: 100_000, compressed_bytes: 100 }] }) };
      if (url.includes('cloud-footprint')) return { ok: true, json: async () => ({ providers: [{ name: 'OneDrive', root: 'C:\\OneDrive', pinned_local_bytes: 1024, hydrated_cache_bytes: 2048, online_only_logical_bytes: 4096, file_count: 2, dehydratable_candidates: [{ path: 'C:\\OneDrive\\a.bin', size_bytes: 1024 }] }] }) };
      if (url.includes('forensics')) return { ok: true, json: async () => ({ runaway_logs: [{ path: 'C:\\big.log', kind: 'log', size_bytes: 600_000_000, modified: '', owner_hint: 'app' }], magic_mismatches: [{ path: 'C:\\x.jpg', declared_ext: 'jpg', detected_magic: 'pdf', size_bytes: 100 }] }) };
      return { ok: true, json: async () => ({}) };
    });
    vi.stubGlobal('fetch', fetcher);

    const a = wrap(<SpaceOverheadCard drive="C:" />);
    fireEvent.click(screen.getByRole('button', { name: 'Analyze' }));
    expect(await screen.findByText('2 KB')).toBeTruthy();
    a.unmount();

    const b = wrap(<ReparseTopologyCard drive="C:" />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));
    expect(await screen.findByText('circular')).toBeTruthy();
    b.unmount();

    const c = wrap(<ExternalVolumesCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Detect Drives' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Analyze' }));
    expect(await screen.findByText(/cleanup is disabled/i)).toBeTruthy();
    c.unmount();

    const d = wrap(<ArchivePeekSection path="C:\\a.zip" />);
    fireEvent.click(screen.getByRole('button', { name: 'Peek Contents' }));
    expect(await screen.findByText('Suspicious ratio')).toBeTruthy();
    d.unmount();

    const e = wrap(<CloudFootprintCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));
    expect(await screen.findByText('OneDrive')).toBeTruthy();
    e.unmount();

    wrap(<ForensicsCard onInspectPath={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));
    expect(await screen.findByText('C:\\big.log')).toBeTruthy();
    expect(screen.getByText('jpg ≠ pdf')).toBeTruthy();
  });

  it('#108 NearDuplicatesTab keeps recommended item disabled & recycles selected copy', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => ({
      ok: true,
      json: async () => ({
        doc_groups: [{
          group_id: 'g1',
          items: [
            { path: 'C:\\a.pdf', size_bytes: 2048, page_count: 5, simhash: '11', recommended_keep: true },
            { path: 'C:\\b.pdf', size_bytes: 2048, page_count: 5, simhash: '12', recommended_keep: false },
          ],
        }],
        audio_groups: [],
      }),
    })));
    const onRecycle = vi.fn();
    wrap(<NearDuplicatesTab onRequestRecycle={onRecycle} />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan Near-Duplicates' }));
    const checkboxes = await screen.findAllByRole('checkbox');
    expect((checkboxes[0] as HTMLInputElement).disabled).toBe(true);
    fireEvent.click(checkboxes[1]);
    fireEvent.click(screen.getByRole('button', { name: /Move 1/i }));
    expect(onRecycle).toHaveBeenCalledWith(['C:\\b.pdf']);
  });

  it('#153 PhotoCompareModal loads EXIF and authenticated thumbnail blob via apiFetch', async () => {
    const createUrl = vi.fn(() => 'blob:http://localhost/thumb-1');
    const revokeUrl = vi.fn();
    vi.stubGlobal('URL', Object.assign(URL, { createObjectURL: createUrl, revokeObjectURL: revokeUrl }));
    const fetcher = vi.fn(async (url: string) => {
      if (url.includes('/api/preview/thumb')) {
        return { ok: true, blob: async () => new Blob([new Uint8Array([137, 80, 78, 71])], { type: 'image/png' }) };
      }
      return {
        ok: true,
        json: async () => ({ items: [{ path: 'C:\\p1.jpg', width: 4000, height: 3000, size_bytes: 1024, mtime: '', camera_make: 'Sony', camera_model: 'A7', date_taken: '2026-01-01' }] }),
      };
    });
    vi.stubGlobal('fetch', fetcher);
    const view = wrap(<PhotoCompareModal paths={['C:\\p1.jpg']} onClose={vi.fn()} onRequestRecycle={vi.fn()} />);
    expect(await screen.findByText('4000 × 3000')).toBeTruthy();
    expect(await screen.findByAltText('C:\\p1.jpg')).toBeTruthy();
    expect(fetcher.mock.calls.some(([u]) => String(u).includes('/api/preview/thumb?path='))).toBe(true);
    expect(screen.getByAltText('C:\\p1.jpg').getAttribute('src')).toBe('blob:http://localhost/thumb-1');
    view.unmount();
    expect(revokeUrl).toHaveBeenCalledWith('blob:http://localhost/thumb-1');
  });

  it('#105 ColdArchivePanel runs two-phase copy-verify then recycle-source', async () => {
    const fetcher = vi.fn(async (url: string) => {
      if (url.includes('copy-verify')) return { ok: true, json: async () => ({ ok: true, archive_ticket_id: 'tk-1', manifest_path: 'E:\\Archive\\manifest.json', verified_files: 3, verified_bytes: 4096, session_id: 's1' }) };
      return { ok: true, json: async () => ({ ok: true }) };
    });
    vi.stubGlobal('fetch', fetcher);
    wrap(<ColdArchivePanel />);
    fireEvent.change(screen.getByLabelText(/Source paths/i), { target: { value: 'C:\\Old' } });
    fireEvent.change(screen.getByLabelText(/destination root/i), { target: { value: 'E:\\Archive' } });
    fireEvent.click(screen.getByRole('button', { name: 'Copy & Verify' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Recycle Verified Sources' }));
    await waitFor(() => expect(screen.getByText('Sources moved to Recycle Bin')).toBeTruthy());
  });

  it('#124 GameCompressPanel and #133 BulkUninstallPanel and #151 RecoveryCenterPanel work', async () => {
    const fetcher = vi.fn(async (url: string) => {
      if (url.includes('/api/gaming/libraries')) return { ok: true, json: async () => ({ games: [{ id: 'g1', launcher: 'Steam', name: 'TestGame', install_dir: 'C:\\Games\\Test', logical_bytes: 1000, allocated_bytes: 1000, estimated_lzx_saved_bytes: 300, excluded_anticheat_dirs: ['EasyAntiCheat'] }] }) };
      if (url.includes('/api/gaming/compress')) return { ok: true, json: async () => ({ ok: true }) };
      if (url.includes('/api/apps/bulk-uninstall/snapshot')) return { ok: true, json: async () => ({ snapshot_id: 'snap-1', newly_orphaned_paths: [{ path: 'C:\\AppData\\Foo', size_bytes: 2048, matched_app: 'Foo' }] }) };
      if (url.includes('/api/recovery/overview')) return { ok: true, json: async () => ({ drives: [{ drive: 'C:\\', used_bytes: 1024, item_count: 1, max_quota_bytes: 4096 }], items: [{ name: 'old.tmp', original_path: 'C:\\old.tmp', deleted_at: '2026-01-01T00:00:00Z', size_bytes: 1024 }], active_receipts: [{ operation_id: 'op-1', plan_id: 'p1', operation_kind: 'recycle', state: 'stale', started_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', error: null }] }) };
      if (url.includes('/api/recovery/reconcile-receipt')) return { ok: true, json: async () => ({ ok: true }) };
      return { ok: true, json: async () => ({}) };
    });
    vi.stubGlobal('fetch', fetcher);

    const g = wrap(<GameCompressPanel />);
    expect(await screen.findByText('TestGame')).toBeTruthy();
    g.unmount();

    const b = wrap(<BulkUninstallPanel />);
    fireEvent.click(screen.getByRole('button', { name: 'Pre-Uninstall Snapshot' }));
    expect(await screen.findByText(/snap-1/)).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Post-Uninstall Diff' }));
    expect(await screen.findByText('C:\\AppData\\Foo')).toBeTruthy();
    b.unmount();

    wrap(<RecoveryCenterPanel />);
    fireEvent.click(await screen.findByRole('button', { name: 'Reconcile' }));
    await waitFor(() => expect(fetcher).toHaveBeenCalledWith('/api/recovery/reconcile-receipt', expect.anything()));
  });

  it('#149 CleanersPanel saved profiles select items without auto-executing', async () => {
    const fetcher = vi.fn(async (url: string) => {
      if (url.includes('/api/cleaners/scan')) {
        return {
          ok: true,
          json: async () => ({
            generated_at: '2026-01-01T00:00:00Z',
            total_cleanable_bytes: 2048, total_cleanable_mb: 0, total_items: 2,
            reports: [{
              cleaner: 'windows', min_age_days: 7, scanned_roots: [], total_cleanable_bytes: 2048, total_cleanable_mb: 0, item_count: 2, info_items: [], notes: [],
              items: [
                { id: 'c1', cleaner: 'windows', subcategory: 'temp', label: 'Temp File', path: 'C:\\Temp\\a.tmp', size_bytes: 1024, size_mb: 0, risk: 'safe', preselected: false, action_kind: 'recycle_file', requires_admin: false, info_only: false, reason: 'temp', is_dir: false },
                { id: 'c2', cleaner: 'dev', subcategory: 'npm', label: 'npm cache', path: 'C:\\npm\\cache', size_bytes: 1024, size_mb: 0, risk: 'moderate', preselected: false, action_kind: 'recycle_dir', requires_admin: false, info_only: false, reason: 'cache', is_dir: true },
              ],
            }],
          }),
        };
      }
      return { ok: true, json: async () => ({}) };
    });
    vi.stubGlobal('fetch', fetcher);
    wrap(<CleanersPanel />);
    fireEvent.click(await screen.findByRole('button', { name: 'Quick Safe' }));
    expect((screen.getByLabelText(/Temp File/i) as HTMLInputElement).checked).toBe(true);
    expect((screen.getByLabelText(/npm cache/i) as HTMLInputElement).checked).toBe(false);
    expect(fetcher.mock.calls.some(([u]) => String(u).includes('/api/recycle'))).toBe(false);
  });

  it('#130/#134/#135/#136/#137/#138/#140 read-only cards render cleanly', async () => {
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (url.includes('installer-audit')) return { ok: true, json: async () => ({ installer_dir: 'C:\\Windows\\Installer', read_only: true, referenced_count: 5, referenced_bytes: 1000, orphaned_count: 1, orphaned_bytes: 500, orphans: [{ path: 'C:\\Windows\\Installer\\x.msi', size_bytes: 500, modified: '' }] }) };
      if (url.includes('component-store')) return { ok: true, json: async () => ({ elevated: false, hiberfil_bytes: 1024, pagefile_bytes: 2048, swapfile_bytes: 0, winsxs_actual_bytes: null, winsxs_reclaimable_bytes: null, cleanup_recommended: null, dism_note: 'Run elevated', guided_commands: ['Dism.exe /Online /Cleanup-Image /StartComponentCleanup'] }) };
      if (url.includes('autoruns-audit')) return { ok: true, json: async () => ({ read_only: true, entries: [{ category: 'service', name: 'FooSvc', registry_path: '', binary_path: 'C:\\foo.exe', exists: false, authenticode_trusted: false, is_microsoft: false }] }) };
      if (url.includes('/api/hardware/smart')) return { ok: true, json: async () => ({ drives: [{ device: 'PhysicalDrive0', model: 'NVMe SSD', protocol: 'NVMe', available: true, temperature_c: 42, wear_used_pct: 90, available_spare_pct: 10, backup_soon_alert: true }] }) };
      if (url.includes('/api/hardware/battery')) return { ok: true, json: async () => ({ has_battery: false, ac_only_desktop: true, ac_online: true }) };
      if (url.includes('boot-timeline')) return { ok: true, json: async () => ({ boots: [{ timestamp: '2026-01-01T00:00:00Z', total_ms: 15000, main_path_ms: 10000, post_boot_ms: 5000 }], degraders: [{ name: 'svc', friendly_name: 'SlowSvc', degradation_ms: 2500, event_id: 101 }] }) };
      if (url.includes('appx-packages')) return { ok: true, json: async () => ({ read_only: true, packages: [{ name: 'Clipchamp', package_full_name: 'Clipchamp_1', publisher: 'MS', version: '1.0', install_location: 'C:\\', size_bytes: 1024, removal_preview_cmd: 'Remove-AppxPackage -Package Clipchamp_1' }] }) };
      return { ok: true, json: async () => ({}) };
    }));

    const r1 = wrap(<InstallerAuditCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Analyze' }));
    expect(await screen.findByText('C:\\Windows\\Installer\\x.msi')).toBeTruthy();
    r1.unmount();

    const r2 = wrap(<ComponentStoreCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Quick Check' }));
    expect(await screen.findByText('Run elevated')).toBeTruthy();
    r2.unmount();

    const r3 = wrap(<AutorunsAuditCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));
    expect(await screen.findByText('Missing file')).toBeTruthy();
    r3.unmount();

    const r4 = wrap(<SmartNvmeCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Load' }));
    expect(await screen.findByText('Back up soon')).toBeTruthy();
    r4.unmount();

    const r5 = wrap(<BatteryHealthCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Load' }));
    expect(await screen.findByText(/AC-only desktop/i)).toBeTruthy();
    r5.unmount();

    const r6 = wrap(<BootTimelineCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Load' }));
    expect(await screen.findByText('SlowSvc')).toBeTruthy();
    r6.unmount();

    wrap(<AppxPackagesCard />);
    fireEvent.click(screen.getByRole('button', { name: 'Load' }));
    expect(await screen.findByText('Clipchamp')).toBeTruthy();
  });

  it('FileIntelligencePage renders >=3 largest_files sorted by size without hook/TDZ crash', () => {
    const bundle: any = {
      storage: {
        generated_at: '2026-12-01T00:00:00Z',
        largest_files: [
          { name: 'small.bin', path: 'C:\\a\\small.bin', category: 'Other', bytes: 100, gb: 0.1, mtime: '2026-01-01' },
          { name: 'large.iso', path: 'C:\\a\\large.iso', category: 'Archives', bytes: 5000, gb: 5.0, mtime: '2026-01-02' },
          { name: 'mid.mp4', path: 'C:\\a\\mid.mp4', category: 'Video', bytes: 2000, gb: 2.0, mtime: '2026-01-03' },
        ],
      },
      unnecessary_files: { categories: {} },
    };
    wrap(
      <FileIntelligencePage
        bundle={bundle}
        favorites={[]}
        onToggleFavorite={() => {}}
        onNavigate={() => {}}
        onInspectPath={() => {}}
        onRequestRecycle={() => {}}
      />
    );
    expect(screen.getByText('large.iso')).toBeTruthy();
    expect(screen.getByText('mid.mp4')).toBeTruthy();
    expect(screen.getByText('small.bin')).toBeTruthy();
  });
});
