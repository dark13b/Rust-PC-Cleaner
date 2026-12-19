import { test, expect, type Page } from '@playwright/test';

const MOCK_BUNDLE = {
  summary: {
    generated_at: '2026-12-19T00:00:00Z',
    data_dir: 'C:\\ProgramData\\ATLAS',
    total_reclaimable_gb: 14.2,
    drives: [{ letter: 'C', total_gb: 512, used_gb: 320, free_gb: 192 }],
  },
  storage: {
    generated_at: '2026-12-19T00:00:00Z',
    summary: { total_size_gb: 320, total_files: 125000, largest_folder_gb: 48.2 },
    drives: [{ letter: 'C', total_gb: 512, used_gb: 320, free_gb: 192 }],
    folders: [
      { path: 'C:\\Users\\Demo\\Downloads', name: 'Downloads', size_gb: 48.2, file_count: 1400 },
      { path: 'C:\\Users\\Demo\\AppData\\Local\\Temp', name: 'Temp', size_gb: 12.4, file_count: 8500 },
    ],
    largest_files: [
      { path: 'C:\\Users\\Demo\\Downloads\\archive.zip', name: 'archive.zip', size_mb: 2400, modified: '2026-10-01' },
    ],
  },
  duplicates: {
    generated_at: '2026-12-19T00:00:00Z',
    summary: { group_count: 1, duplicate_files: 2, reclaimable_mb: 512 },
    groups: [
      {
        hash: 'a'.repeat(64),
        size_mb: 512,
        files: [
          { path: 'C:\\Users\\Demo\\Downloads\\video.mp4', modified: '2026-09-01' },
          { path: 'C:\\Users\\Demo\\Videos\\video-copy.mp4', modified: '2026-09-02' },
        ],
      },
    ],
  },
  cleanup_plan: {
    generated_at: '2026-12-19T00:00:00Z',
    actions: [
      {
        id: 'safe-temp',
        title: 'User Temp Files',
        risk: 'safe',
        category: 'Cache',
        recoverable_gb: 12.4,
        item_count: '8,500 files',
        timeline: 'Now',
        confidence: 'High',
        what_changes: 'Moves stale temp files to Recycle Bin.',
        evidence: 'Older than 7 days.',
        performance_benefit: 'Low',
        reversibility: 'Recycle Bin',
        paths: ['C:\\Users\\Demo\\AppData\\Local\\Temp'],
      },
    ],
  },
  history: [],
  tools_registry: { total_entries: 0, registry: [] },
};

const MOCK_SETTINGS = {
  language: 'en',
  theme_mode: 'light',
  high_contrast: false,
  font_scale: 100,
  advanced_mode: true,
  exclusions: ['C:\\Projects\\BIM'],
  min_project_age_days: 30,
};

async function installApiMocks(page: Page, overrides: Partial<typeof MOCK_SETTINGS> = {}) {
  const settings = { ...MOCK_SETTINGS, ...overrides };
  await page.route('**/api/**', async (route) => {
    const url = new URL(route.request().url());
    const path = url.pathname;
    if (path === '/api/storage/stream') {
      // HTTP 204 instructs EventSource to stop reconnecting without logging errors.
      return route.fulfill({ status: 204, body: '' });
    }
    if (path === '/api/bundle' || path === '/api/data') {
      return route.fulfill({ json: MOCK_BUNDLE });
    }
    if (path === '/api/settings') {
      return route.fulfill({ json: settings });
    }
    if (path === '/api/cleaners/scan') {
      return route.fulfill({ json: { reports: [] } });
    }
    if (path === '/api/cleaners/rules-packs') {
      return route.fulfill({ json: { packs: [] } });
    }
    if (path === '/api/platform/info') {
      return route.fulfill({ json: { data_dir: 'C:\\ProgramData\\ATLAS', platform: 'windows' } });
    }
    if (path === '/api/platform/context-menu') {
      return route.fulfill({ json: { registered: false, supported: true } });
    }
    if (path === '/api/health') {
      return route.fulfill({ json: { status: 'ok' } });
    }
    if (path === '/api/scan/status') {
      return route.fulfill({ json: { running: false } });
    }
    return route.fulfill({ json: {} });
  });
}

const ROUTES = ['Command Center', 'Storage', 'Duplicates', 'Cleaners', 'Settings'];

for (const mode of [
  { name: 'en-ltr-100', language: 'en', dir: 'ltr', highContrast: false, fontScale: 100 },
  { name: 'ar-rtl-100', language: 'ar', dir: 'rtl', highContrast: false, fontScale: 100 },
  { name: 'aaa-hc-150', language: 'en', dir: 'ltr', highContrast: true, fontScale: 150 },
]) {
  test(`visual & overflow audit: ${mode.name}`, async ({ page }, testInfo) => {
    const errors: string[] = [];
    page.on('console', (msg) => {
      if (msg.type() === 'error') errors.push(`console: ${msg.text()}`);
    });
    page.on('pageerror', (err) => errors.push(`pageerror: ${err.message}`));

    await installApiMocks(page, {
      language: mode.language,
      high_contrast: mode.highContrast,
      font_scale: mode.fontScale,
    });
    await page.addInitScript(({ language }) => {
      localStorage.setItem('atlas_lang', language);
    }, { language: mode.language });

    await page.goto('/');
    await expect(page.locator('#main-content')).toBeVisible();

    // Assert App.tsx applied the mocked /api/settings values directly (no init-script overrides).
    await expect
      .poll(() =>
        page.evaluate(() => ({
          dir: getComputedStyle(document.documentElement).direction,
          fontSizePx: Math.round(parseFloat(getComputedStyle(document.documentElement).fontSize)),
          highContrast: document.documentElement.classList.contains('high-contrast'),
        }))
      )
      .toEqual({
        dir: mode.dir,
        fontSizePx: Math.round((16 * mode.fontScale) / 100),
        highContrast: mode.highContrast,
      });

    // Verify RTL mirrors the sidebar relative to the main content region.
    const asideBox = await page.locator('aside').first().boundingBox();
    const mainBox = await page.locator('#main-content').first().boundingBox();
    if (asideBox && mainBox) {
      if (mode.dir === 'rtl') {
        expect(asideBox.x, 'RTL sidebar should sit to the right of #main-content').toBeGreaterThan(mainBox.x);
      } else {
        expect(asideBox.x, 'LTR sidebar should sit to the left of #main-content').toBeLessThan(mainBox.x);
      }
    }

    for (const label of ROUTES) {
      const nav = page.locator('nav button, aside button').filter({ hasText: new RegExp(label, 'i') }).first();
      if ((await nav.count()) > 0 && (await nav.isVisible())) {
        await nav.click();
        await page.waitForTimeout(150);
      }
      const overflowInfo = await page.evaluate(() => {
        const vw = document.documentElement.clientWidth;
        const overflow = document.documentElement.scrollWidth - vw;
        if (overflow <= 1) return { overflow, culprits: [] as string[] };
        const culprits = Array.from(document.querySelectorAll('*'))
          .filter((el) => el.getBoundingClientRect().right > vw + 1)
          .slice(0, 6)
          .map((el) => {
            const cls = typeof el.className === 'string' ? el.className.slice(0, 60) : '';
            return `${el.tagName.toLowerCase()}[right=${Math.round(el.getBoundingClientRect().right)}].${cls}`;
          });
        return { overflow, culprits };
      });
      expect(
        overflowInfo.overflow,
        `${mode.name} horizontal overflow on ${label}: ${overflowInfo.culprits.join(' | ')}`
      ).toBeLessThanOrEqual(1);
    }

    await page.screenshot({ path: testInfo.outputPath(`${mode.name}.png`), fullPage: false });
    expect(errors, `unexpected console/page errors in ${mode.name}`).toEqual([]);
  });
}
