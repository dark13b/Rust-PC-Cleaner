// @vitest-environment jsdom
import React from 'react';
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, cleanup, fireEvent, waitFor } from '@testing-library/react';
import { I18nProvider } from './i18n';
import { DEFAULT_ATLAS_SETTINGS } from './types';
import { GlobalFileSearch } from './components/GlobalFileSearch';
import { InspectorDrawer, RecycleConfirmModal } from './components/InteractiveModals';
import { RulePackTrustSection } from './pages/CleanersAndOrganizer';
import { SettingsPage } from './pages/PlanningAndMeta';

class MockResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}
(globalThis as any).ResizeObserver = MockResizeObserver;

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

describe('Phase 2 UI (#73, #94, #139, #169)', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    window.localStorage.setItem('atlas_lang', 'en');
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('#73 emits search input and paint performance marks', async () => {
    const markSpy = vi.spyOn(performance, 'mark').mockImplementation(() => ({} as PerformanceMark));
    const measureSpy = vi.spyOn(performance, 'measure').mockImplementation(() => ({} as PerformanceMeasure));
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input: RequestInfo | URL) => {
      const reqId = new URL(String(input), 'http://localhost').searchParams.get('request_id') ?? '1';
      return new Response(
        JSON.stringify({
          items: [{ id: '1', name: 'report.pdf', path: 'C:\\Docs\\report.pdf', is_dir: false }],
          next_cursor: null,
          request_id: reqId,
          live_generation: 1,
          live_revision: 1,
          generation: 1,
          revision: 1,
          status: 'ready',
          coverage: { indexed_roots: ['C:\\'], fallback_roots: [], indexed_entries: 10 },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } }
      );
    });

    render(
      <I18nProvider>
        <GlobalFileSearch query="report" />
      </I18nProvider>
    );

    await waitFor(() => {
      expect(markSpy).toHaveBeenCalledWith('atlas:search:input');
      expect(markSpy).toHaveBeenCalledWith('atlas:search:paint');
      expect(measureSpy).toHaveBeenCalledWith(
        'atlas:search:input-to-paint',
        'atlas:search:input',
        'atlas:search:paint'
      );
    });
  });

  it('#94 displays rule-pack trust status and invokes trust/revoke API', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/cleaners/rules-packs')) {
        return new Response(
          JSON.stringify({
            packs: [
              {
                file_name: 'community.toml',
                name: 'Community Cache Pack',
                rule_count: 2,
                target_summary: ['%LOCALAPPDATA%\\Foo\\Cache'],
                signature_status: 'untrusted_key',
                publisher_pubkey_hex: 'a'.repeat(64),
                fingerprint_blake3: 'b'.repeat(16),
                trusted: false,
                dry_run_only: true,
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      }
      if (url.includes('/api/cleaners/rules-trust')) {
        return new Response(JSON.stringify({ ok: true, trusted_publishers: ['a'.repeat(64)] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(JSON.stringify({ reports: [] }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    });

    const { findByText, getByRole } = render(
      <I18nProvider>
        <RulePackTrustSection />
      </I18nProvider>
    );

    expect(await findByText('Community Cache Pack')).toBeTruthy();
    expect(await findByText('Untrusted Key')).toBeTruthy();
    expect(await findByText('Dry-run only')).toBeTruthy();

    fireEvent.click(getByRole('button', { name: 'Trust Publisher' }));
    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith(
        '/api/cleaners/rules-trust',
        expect.objectContaining({ method: 'POST' })
      );
    });
  });

  it('#139 renders Locked by process metadata in InspectorDrawer and RecycleConfirmModal', async () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/api/inspect-path')) {
        return new Response(
          JSON.stringify({
            path: 'C:\\Temp\\locked.log',
            name: 'locked.log',
            exists: true,
            is_dir: false,
            locked_by: [{ pid: 4321, app_name: 'Notepad', app_type: 'desktop' }],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      }
      if (url.includes('/api/recycle/plan')) {
        return new Response(
          JSON.stringify({
            plan_id: 'plan-lock-1',
            expires_at: '2099-01-01T00:00:00Z',
            items: [
              {
                id: 'item-1',
                kind: 'recycle_file',
                label: 'locked.log',
                target: 'C:\\Temp\\locked.log',
                size_mb: 1,
                exists_live: true,
                excluded_by_rule: false,
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      }
      if (url.includes('/api/recycle')) {
        return new Response(
          JSON.stringify({
            moved_count: 0,
            failed_count: 1,
            freed_mb: 0,
            measured_freed_mb: 0,
            results: [
              {
                path: 'C:\\Temp\\locked.log',
                ok: false,
                error: 'Sharing violation',
                locked_by: [{ pid: 9988, app_name: 'Code.exe', app_type: 'desktop' }],
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      }
      return new Response(JSON.stringify({}), { status: 200 });
    });

    const inspector = render(
      <I18nProvider>
        <InspectorDrawer
          path="C:\\Temp\\locked.log"
          onClose={() => {}}
          onInspectPath={() => {}}
          onRequestRecycle={() => {}}
        />
      </I18nProvider>
    );
    expect(await inspector.findByText('Locked by: Notepad (PID 4321)')).toBeTruthy();
    inspector.unmount();

    const modal = render(
      <I18nProvider>
        <RecycleConfirmModal
          paths={['C:\\Temp\\locked.log']}
          onCancel={() => {}}
          onDone={() => {}}
        />
      </I18nProvider>
    );
    const confirmBtn = await waitFor(() => {
      const btn = modal.getAllByRole('button').find((b) => !(b as HTMLButtonElement).disabled && /recycle|confirm|move/i.test(b.textContent || ''));
      if (!btn) throw new Error('confirm button not ready');
      return btn;
    });
    fireEvent.click(confirmBtn);
    expect(await modal.findByText('Locked by: Code.exe (PID 9988)')).toBeTruthy();
  });

  it('keeps progress separate from the final receipt and submits the reviewed selection once', async () => {
    const paths = ['C:\\Temp\\a.tmp', 'C:\\Temp\\b.tmp', 'C:\\Temp\\c.tmp'];
    let finish!: (r: Response) => void;
    const pending = new Promise<Response>(resolve => { finish = resolve; });
    const done = vi.fn();
    let submissions = 0;
    const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
      switch (String(input)) {
        case '/api/recycle/plan':
          return Response.json({ plan_id: 'plan-test', expires_in_seconds: 900,
            items: paths.map((target, i) => ({ id: String(i), kind: 'recycle_file', target,
              exists_live: true, excluded_by_rule: false, size_mb: 1, label: target })) });
        case '/api/recycle':
          submissions++;
          return pending;
        case '/api/operations/plan-test/progress':
          return Response.json({ total: 3, checked: 3, processed: 2, failed: 1 });
        default: return Response.json({});
      }
    });
    const modal = render(<I18nProvider><RecycleConfirmModal paths={paths} onCancel={vi.fn()} onDone={done} /></I18nProvider>);
    const button = await modal.findByRole('button', { name: /Move to Recycle Bin/i });
    fireEvent.click(button);
    expect(await modal.findByText('Processed 2 of 3 · 1 remaining')).toBeTruthy();
    expect(modal.getByRole('progressbar').getAttribute('value')).toBe('2');
    expect(modal.getByText('Moved 1 · Not moved 1')).toBeTruthy();
    expect(done).not.toHaveBeenCalled();
    expect((button as HTMLButtonElement).disabled).toBe(true);
    const signal = fetcher.mock.calls.find(([u]) => String(u).endsWith('/progress'))?.[1]?.signal;
    finish(Response.json({ succeeded: 2, failed: 1 }));
    await waitFor(() => expect(modal.queryByRole('progressbar')).toBeNull());
    expect(done).toHaveBeenCalledOnce();
    expect(signal?.aborted).toBe(true);
    expect(submissions).toBe(1);
  });

  it('#169 makes zero update-check requests on mount and renders verified SHA-256 sums on click', async () => {
    const calledUrls: string[] = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input: RequestInfo | URL) => {
      const url = String(input);
      calledUrls.push(url);
      if (url.includes('/api/system/update-check')) {
        return new Response(
          JSON.stringify({
            current_version: '1.3.0',
            latest_version: '1.4.0',
            update_available: true,
            release_url: 'https://github.com/dark13b/Rust-PC-Cleaner/releases/tag/v1.4.0',
            sha256_sums: {
              'atlas-windows-x64.exe': 'a'.repeat(64),
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      }
      return new Response(JSON.stringify({}), { status: 200, headers: { 'Content-Type': 'application/json' } });
    });

    const { getByRole, findByText } = render(
      <I18nProvider>
        <SettingsPage
          bundle={{ summary: {}, storage: {}, duplicates: {}, cleanup_plan: {} } as any}
          settings={DEFAULT_ATLAS_SETTINGS}
          favorites={[]}
          onToggleFavorite={() => {}}
          onInspectPath={() => {}}
          onRequestRecycle={() => {}}
          onNavigate={() => {}}
          onSaveSettings={async () => {}}
          onSetLang={() => {}}
        />
      </I18nProvider>
    );

    await waitFor(() => {
      expect(calledUrls.some((u) => u.includes('/api/platform/info'))).toBe(true);
    });
    expect(calledUrls.filter((u) => u.includes('/api/system/update-check'))).toHaveLength(0);

    fireEvent.click(getByRole('button', { name: 'Check for Updates' }));
    expect(await findByText('Update available: v1.4.0 (current v1.3.0)')).toBeTruthy();
    expect(await findByText('a'.repeat(64))).toBeTruthy();
    expect(calledUrls.filter((u) => u.includes('/api/system/update-check'))).toHaveLength(1);
  });
});
