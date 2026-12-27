// @vitest-environment jsdom
import React from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import axe from 'axe-core';
import { I18nProvider, loadLocale } from './i18n';
import { FlameGraphChart } from './components/Charts';
import { GameCompressPanel } from './components/Phase3ActionPanels';
import { FolderCompressionPanel } from './pages/CleanersAndOrganizer';
import {
  ExportPs1PlanButton,
  OllamaAuditorPanel,
  ProfileTomlCard,
  QuarantineVaultPanel,
  SimilarAudioTab,
  SpaceStoryCard,
} from './components/Phase5CorePanels';
import {
  AdbCorpseFinderPanel,
  ContextMenuLockInspectorRow,
  CorruptFilesPanel,
  PackageAuditPanel,
  PrivacyBlueprintsPanel,
  SqliteVacuumPanel,
  UninstallSentinelCard,
  VssWslPanel,
  Winapp2ImportPanel,
} from './components/Phase5SystemPanels';

function jsonRes(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

describe('Phase 5 UI Components (all 15 features + Arabic RTL a11y)', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    if (!URL.createObjectURL) {
      Object.defineProperty(URL, 'createObjectURL', { value: vi.fn(() => 'blob:mock'), configurable: true });
    }
    if (!URL.revokeObjectURL) {
      Object.defineProperty(URL, 'revokeObjectURL', { value: vi.fn(), configurable: true });
    }
  });

  afterEach(() => {
    cleanup();
    localStorage.clear();
    vi.unstubAllGlobals();
    document.documentElement.dir = 'ltr';
    document.documentElement.lang = 'en';
  });

  it('SpaceStoryCard renders plain-language breakdown and navigates to target page', async () => {
    const onNavigate = vi.fn();
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(jsonRes({
      headline: 'Games and dev caches account for 62% of used space.',
      summary_sentences: ['You can safely recover 14.2 GB right now.'],
      total_used_bytes: 200 * 1_073_741_824,
      total_capacity_bytes: 500 * 1_073_741_824,
      reclaimable_bytes: 14 * 1_073_741_824,
      slices: [
        {
          id: 'games',
          label: 'Games',
          bytes: 80 * 1_073_741_824,
          pct_of_used: 40,
          plain_explanation: 'Installed games and shaders',
          target_page: 'cleaners',
        },
      ],
    })));

    render(
      <I18nProvider>
        <SpaceStoryCard onNavigate={onNavigate} />
      </I18nProvider>
    );

    expect(await screen.findByText(/Games and dev caches account for 62%/)).toBeTruthy();
    fireEvent.click(screen.getByText('Games'));
    expect(onNavigate).toHaveBeenCalledWith('cleaners');
  });

  it('OllamaAuditorPanel displays loopback offline badge and calls confirmed audit', async () => {
    const fetchMock = vi.fn(async (url: string) => {
      if (url.includes('/ollama-status')) {
        return jsonRes({ available: true, endpoint: 'http://127.0.0.1:11434', models: ['llama3.2:3b'], local_only: true });
      }
      return jsonRes({
        ok: true,
        local_only: true,
        model: 'llama3.2:3b',
        prompt_preview: 'Total used: 200 GB',
        advisory: 'Start by clearing npm and cargo caches.',
      });
    });
    vi.stubGlobal('fetch', fetchMock);

    render(
      <I18nProvider>
        <OllamaAuditorPanel />
      </I18nProvider>
    );

    expect(screen.getByText(/127\.0\.0\.1:11434/)).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /Local Ollama Auditor/i }));
    expect(await screen.findByText('Local Ollama connected')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /Ask Local Model/i }));
    expect(await screen.findByText('Start by clearing npm and cargo caches.')).toBeTruthy();
  });

  it('FlameGraphChart renders root and child bands and handles clicks', () => {
    const onTileClick = vi.fn();
    render(
      <FlameGraphChart
        data={[
          { name: 'Users', size: 120, node: { name: 'Users', path: 'C:\\Users', children: [{ name: 'Docs', gb: 40, path: 'C:\\Users\\Docs' }] } },
          { name: 'Windows', size: 60, node: { name: 'Windows', path: 'C:\\Windows' } },
        ]}
        colors={['#1D4ED8', '#0284C7']}
        rootLabel="C:"
        onTileClick={onTileClick}
      />
    );
    const btn = screen.getByRole('button', { name: /Users/ });
    fireEvent.click(btn);
    expect(onTileClick).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('button', { name: /Docs/ })).toBeTruthy();
  });

  it('SimilarAudioTab locks primary lossless copy and allows selecting duplicate', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(jsonRes({
      scanned_files: 12,
      group_count: 1,
      reclaimable_bytes: 5_000_000,
      groups: [{
        group_id: 'g1',
        match_reason: 'Same title & duration',
        reclaimable_bytes: 5_000_000,
        items: [
          { path: 'C:\\Music\\track.flac', name: 'track.flac', format: 'flac', size_bytes: 25_000_000, similarity_pct: 99, is_primary: true },
          { path: 'C:\\Downloads\\track.mp3', name: 'track.mp3', format: 'mp3', size_bytes: 5_000_000, similarity_pct: 96, is_primary: false },
        ],
      }],
    })));
    const onRecycle = vi.fn();

    render(
      <I18nProvider>
        <SimilarAudioTab onRequestRecycle={onRecycle} />
      </I18nProvider>
    );

    fireEvent.click(screen.getByRole('button', { name: 'Scan' }));
    const boxes = await screen.findAllByRole('checkbox');
    expect((boxes[0] as HTMLInputElement).disabled).toBe(true);
    expect((boxes[1] as HTMLInputElement).disabled).toBe(false);
    fireEvent.click(boxes[1]);
    fireEvent.click(screen.getByRole('button', { name: /Move 1 Selected/i }));
    expect(onRecycle).toHaveBeenCalledWith(['C:\\Downloads\\track.mp3']);
  });

  it('CorruptFilesPanel, SqliteVacuumPanel, VssWslPanel, and Winapp2ImportPanel render API results', async () => {
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (url.includes('/corrupt-scan')) {
        return jsonRes({
          scanned_files: 20,
          total_bytes: 4096,
          items: [{ path: 'C:\\Docs\\bad.pdf', name: 'bad.pdf', size_bytes: 4096, issue_kind: 'extension_mismatch', claimed_ext: 'pdf', suggested_ext: 'png', reason: 'PNG header', deletable: false }],
        });
      }
      if (url.includes('/sqlite-vacuum/scan')) {
        return jsonRes({
          total_databases: 2,
          total_bytes: 10_000_000,
          estimated_reclaimable_bytes: 2_000_000,
          items: [
            { path: 'C:\\App\\locked.db', app: 'Chrome', name: 'History', size_bytes: 5_000_000, freelist_bytes: 1_000_000, locked: true, locked_by: ['chrome.exe'] },
            { path: 'C:\\App\\free.db', app: 'VS Code', name: 'state.vscdb', size_bytes: 5_000_000, freelist_bytes: 1_000_000, locked: false, locked_by: [] },
          ],
        });
      }
      if (url.includes('/vss-wsl')) {
        return jsonRes({
          is_elevated: false,
          vss: { available: true, requires_elevation: true, volumes: [], note: 'Elevation required' },
          wsl_vhdx: [{ distro: 'Ubuntu', path: 'C:\\WSL\\ext4.vhdx', size_bytes: 20_000_000_000, allocated_bytes: 12_000_000_000, is_running: false, sparse_command_preview: 'wsl --manage Ubuntu --set-sparse true', compact_command_preview: 'Optimize-VHD' }],
        });
      }
      if (url.includes('/winapp2-import')) {
        return jsonRes({
          ok: true,
          dry_run: true,
          pack_name: 'custom-winapp2',
          imported_count: 1,
          rejected_count: 0,
          skipped_regkeys_count: 2,
          toml_preview: '[[rules]]\nid = "example"',
          rejected_rules: [],
        });
      }
      return jsonRes({});
    }));

    render(
      <I18nProvider>
        <div>
          <CorruptFilesPanel />
          <SqliteVacuumPanel />
          <VssWslPanel />
          <Winapp2ImportPanel />
        </div>
      </I18nProvider>
    );

    const scanButtons = screen.getAllByRole('button', { name: 'Scan' });
    scanButtons.forEach((btn) => fireEvent.click(btn));

    expect(await screen.findByText('bad.pdf')).toBeTruthy();
    expect(await screen.findByText('state.vscdb')).toBeTruthy();
    expect(await screen.findByText('Ubuntu')).toBeTruthy();

    const boxes = screen.getAllByRole('checkbox');
    expect((boxes[0] as HTMLInputElement).disabled).toBe(true);
    expect((boxes[1] as HTMLInputElement).disabled).toBe(false);

    fireEvent.change(screen.getByRole('textbox', { name: /Safe winapp2.ini Importer/i }), {
      target: { value: '[Example*]\nFileKey1=%LocalAppData%\\Ex\\Cache|*.*' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Dry-Run Preview' }));
    expect(await screen.findByText('2 RegKeys skipped')).toBeTruthy();
  });

  it('PrivacyBlueprintsPanel, QuarantineVaultPanel, Sentinel, PackageAudit, ADB, ContextMenu, Profile, and PS1 work cleanly', async () => {
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (url.includes('/privacy/blueprints')) {
        return jsonRes({
          blueprints: [{
            id: 'ad_id',
            title: 'Disable Advertising ID',
            category: 'Privacy',
            description: 'Prevents apps from using advertising ID.',
            risk: 'safe',
            requires_admin: false,
            reg_path: 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\AdvertisingInfo',
            value_name: 'Enabled',
            recommended_value: 0,
            is_applied: false,
            has_backup: false,
            code_preview: 'reg add ... /d 0',
            revert_preview: 'reg add ... /d 1',
          }],
        });
      }
      if (url.includes('/quarantine')) {
        return jsonRes({ total_items: 1, total_bytes: 1024, expired_count: 0, default_ttl_days: 14, items: [{ item_id: 'q1', session_id: 's1', original_path: 'C:\\Temp\\old.log', quarantine_path: 'C:\\.atlas-quarantine\\s1\\q1', volume: 'C:', size_bytes: 1024, quarantined_at: '2026-12-01T00:00:00Z', expires_at: '2026-12-15T00:00:00Z', ttl_days: 14, expired: false, restorable: true }] });
      }
      if (url.includes('/reboot-delete')) {
        return jsonRes({ requires_elevation: true, queued_items: [] });
      }
      if (url.includes('/sentinel/status')) {
        return jsonRes({ enabled: true, watching_keys: 2, tracked_apps_count: 42, events: [] });
      }
      if (url.includes('/packages/audit')) {
        return jsonRes({ generated_at: '2026-12-20T00:00:00Z', managers: [{ manager: 'winget', available: true, package_count: 18, packages: [] }], winget_bundle_json: { Sources: [] } });
      }
      if (url.includes('/adb/corpses')) {
        return jsonRes({ serial: 'emu-1', installed_packages_count: 50, corpses: [{ path: '/sdcard/Android/data/com.old.app', package_id: 'com.old.app', app_label: 'Old App', size_bytes: 4096, cleanable: true, reason: 'Uninstalled' }] });
      }
      if (url.includes('/context-menu/locks')) {
        return jsonRes({ supported: true, registered: false, registry_path: 'HKCU\\...', label: 'Check File Locks' });
      }
      if (url.includes('/plan/export-ps1')) {
        return jsonRes({ ok: true, filename: 'atlas-cleanup-plan.ps1', item_count: 3, total_bytes: 4096, script: '# safe' });
      }
      if (url.includes('/profile/export')) {
        return jsonRes({ format: 'atlas-profile-v1', filename: 'atlas-profile.toml', toml: '[profile]\nversion = 1' });
      }
      return jsonRes({ ok: true });
    }));

    await loadLocale('ar');
    localStorage.setItem('atlas_lang', 'ar');
    document.documentElement.dir = 'rtl';
    document.documentElement.lang = 'ar';
    const { container } = render(
      <I18nProvider>
        <div dir="rtl">
          <PrivacyBlueprintsPanel />
          <QuarantineVaultPanel />
          <UninstallSentinelCard />
          <PackageAuditPanel />
          <AdbCorpseFinderPanel />
          <ContextMenuLockInspectorRow />
          <ExportPs1PlanButton />
          <ProfileTomlCard />
        </div>
      </I18nProvider>
    );

    expect(await screen.findByText('C:\\Temp\\old.log')).toBeTruthy();
    const results = await axe.run(container, {
      rules: {
        'color-contrast': { enabled: false },
        region: { enabled: false },
      },
    });
    const serious = results.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical');
    expect(serious).toEqual([]);
  });

  it('FolderCompressionPanel and GameCompressPanel send selected algorithm to /api/phase5/compress/execute', async () => {
    const calls: { url: string; body: any }[] = [];
    vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({ url, body });
      if (url.includes('/api/cleaners/compress/preview')) {
        return jsonRes({
          plan_id: 'P5-PLAN',
          item_id: 'CMP-1',
          algorithm: body?.algorithm || 'LZX',
          preview: {
            canonical_path: 'D:\\OldDocs',
            volume_root: 'D:\\',
            filesystem: 'NTFS',
            min_age_days: 90,
            file_count: 10,
            logical_bytes: 1_000_000,
            allocated_bytes: 1_000_000,
            estimated_saved_bytes: 300_000,
            estimated_saved_mb: 0.3,
            command_preview: 'compact /C /S:"D:\\OldDocs" /I /EXE:LZX',
            undo_command_preview: 'compact /U /S:"D:\\OldDocs" /I',
            eligible_by_age: true,
          },
        });
      }
      if (url.includes('/api/gaming/libraries')) {
        return jsonRes({
          games: [{
            id: 'g1',
            name: 'Example Game',
            launcher: 'Steam',
            install_dir: 'D:\\Games\\Example',
            estimated_lzx_saved_bytes: 500_000_000,
            excluded_anticheat_dirs: [],
          }],
        });
      }
      if (url.includes('/api/phase5/compress/execute')) {
        return jsonRes({
          ok: true,
          algorithm: body?.algorithm || 'LZX',
          path: body?.path || '',
          measured_saved_bytes: 104_857_600,
          measured_saved_mb: 100,
          command: 'compact',
          session_id: 's1',
          message: 'ok',
        });
      }
      return jsonRes({ ok: true });
    }));

    const folderView = render(
      <I18nProvider>
        <FolderCompressionPanel />
      </I18nProvider>
    );
    fireEvent.change(folderView.getByLabelText('Folder path to compress'), { target: { value: 'D:\\OldDocs' } });
    fireEvent.change(folderView.getByLabelText('Algorithm'), { target: { value: 'XPRESS16K' } });
    fireEvent.click(folderView.getByRole('button', { name: /Preview LZX Savings/i }));
    expect(await folderView.findByText(/\/EXE:XPRESS16K/)).toBeTruthy();
    fireEvent.click(folderView.getByRole('button', { name: /Execute LZX Compression/i }));
    expect(await folderView.findByText(/Actual measured saved: 100 MB/i)).toBeTruthy();
    const folderExec = calls.find((c) => c.url === '/api/phase5/compress/execute');
    expect(folderExec?.body).toMatchObject({
      path: 'D:\\OldDocs',
      algorithm: 'XPRESS16K',
      is_game: false,
      undo: false,
      confirmed: true,
    });
    cleanup();

    const gameView = render(
      <I18nProvider>
        <GameCompressPanel />
      </I18nProvider>
    );
    expect(await gameView.findByText('Example Game')).toBeTruthy();
    fireEvent.change(gameView.getByLabelText('Algorithm'), { target: { value: 'XPRESS8K' } });
    fireEvent.click(gameView.getByRole('button', { name: /Execute LZX Compression/i }));
    await waitFor(() => {
      const gameExec = calls.find((c) => c.url === '/api/phase5/compress/execute' && c.body?.is_game === true);
      expect(gameExec?.body).toMatchObject({
        path: 'D:\\Games\\Example',
        algorithm: 'XPRESS8K',
        is_game: true,
        undo: false,
        confirmed: true,
      });
    });
  });
});
