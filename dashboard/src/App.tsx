import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { LazyMotion, domAnimation, m, AnimatePresence, MotionConfig } from 'framer-motion';
import {
  LayoutDashboard, HardDrive, FileSearch, Copy, Clock, Briefcase, GitBranch,
  FolderGit2, Sparkles, AppWindow, Cpu, Activity, Gauge, Shield, Trash2,
  Wrench, History, RotateCcw, Settings, Search, RefreshCw, Menu, X, Compass,
  Command, Archive, Lock, Square, Sun, Moon, AlertTriangle, HelpCircle,
} from 'lucide-react';
import { GlobalFileSearch } from './components/GlobalFileSearch';
import { CommandPalette } from './components/CommandPalette';
import { ShortcutCheatSheetModal } from './components/ShortcutCheatSheetModal';
import { ToastBanner } from './components/ToastBanner';
import { LanguageSelector } from './components/LanguageSelector';
import { PageExportMenu } from './components/PageExportMenu';
import {
  AtlasAuthError, apiFetch, cancelActiveScan, fetchDataset, fetchOverview,
  invalidateDatasetCache, isAtlasAuthError, mergeOverviewIntoBundle,
} from './api';
import {
  AtlasBundle, AtlasSettings, DEFAULT_ATLAS_SETTINGS, DatasetName, PageId,
  ThemeMode, ToastVariant,
} from './types';
import { I18nProvider, PAGE_GROUPS, type Lang, getNavLabel, isValidLang, useI18n } from './i18n';
import { InspectorDrawer, RecycleConfirmModal } from './components/InteractiveModals';
import { SectionPromptBar } from './components/SectionPromptBar';

const QuickCleanPage = lazy(() => import('./pages/QuickCleanPage').then((mod) => ({ default: mod.QuickCleanPage })));
const UndoAndSettingsPage = lazy(() => import('./pages/UndoAndSettingsPage').then((mod) => ({ default: mod.UndoAndSettingsPage })));

const CommandCenterPage = lazy(() => import('./pages/CommandCenterPage').then((mod) => ({ default: mod.CommandCenterPage })));
const DiskMapPage = lazy(() => import('./pages/DiskMapPage').then((mod) => ({ default: mod.DiskMapPage })));
const FileIntelligencePage = lazy(() => import('./pages/FileIntelligencePage').then((mod) => ({ default: mod.FileIntelligencePage })));
const DuplicatesPage = lazy(() => import('./pages/DuplicatesPage').then((mod) => ({ default: mod.DuplicatesPage })));
const ForgottenFilesPage = lazy(() => import('./pages/ForgottenFilesPage').then((mod) => ({ default: mod.ForgottenFilesPage })));

const ProjectObservatoryPage = lazy(() => import('./pages/ProjectsAndDev').then((mod) => ({ default: mod.ProjectObservatoryPage })));
const GitRepositoriesPage = lazy(() => import('./pages/ProjectsAndDev').then((mod) => ({ default: mod.GitRepositoriesPage })));
const WorktreeManagerPage = lazy(() => import('./pages/ProjectsAndDev').then((mod) => ({ default: mod.WorktreeManagerPage })));
const AiWorkspacesPage = lazy(() => import('./pages/ProjectsAndDev').then((mod) => ({ default: mod.AiWorkspacesPage })));

const ApplicationsPage = lazy(() => import('./pages/SystemAndSecurity').then((mod) => ({ default: mod.ApplicationsPage })));
const HardwareHealthPage = lazy(() => import('./pages/SystemAndSecurity').then((mod) => ({ default: mod.HardwareHealthPage })));
const SystemHealthPage = lazy(() => import('./pages/SystemAndSecurity').then((mod) => ({ default: mod.SystemHealthPage })));
const PerformancePage = lazy(() => import('./pages/SystemAndSecurity').then((mod) => ({ default: mod.PerformancePage })));
const SecurityPage = lazy(() => import('./pages/SystemAndSecurity').then((mod) => ({ default: mod.SecurityPage })));

const CleanupPlannerPage = lazy(() => import('./pages/PlanningAndMeta').then((mod) => ({ default: mod.CleanupPlannerPage })));
const SkillsAndToolsPage = lazy(() => import('./pages/PlanningAndMeta').then((mod) => ({ default: mod.SkillsAndToolsPage })));
const AuditHistoryPage = lazy(() => import('./pages/PlanningAndMeta').then((mod) => ({ default: mod.AuditHistoryPage })));
const SettingsPage = lazy(() => import('./pages/PlanningAndMeta').then((mod) => ({ default: mod.SettingsPage })));

const HistoryAndUndoPage = lazy(() => import('./pages/HistoryAndUndo').then((mod) => ({ default: mod.HistoryAndUndoPage })));
const UndoLastCleanupBar = lazy(() => import('./pages/HistoryAndUndo').then((mod) => ({ default: mod.UndoLastCleanupBar })));
const CleanersAndOrganizerPage = lazy(() => import('./pages/CleanersAndOrganizer').then((mod) => ({ default: mod.CleanersAndOrganizerPage })));

const ADVANCED_MODE_STORAGE_KEY = 'atlas_advanced_mode';

const SIMPLE_PAGES: ReadonlySet<PageId> = new Set(['command', 'storage', 'duplicates', 'undo', 'settings']);
const VALID_PAGE_IDS: ReadonlySet<PageId> = new Set([
  'command', 'storage', 'files', 'duplicates', 'forgotten', 'projects', 'git',
  'worktrees', 'ai_workspaces', 'applications', 'hardware', 'os_health',
  'performance', 'security', 'cleanup', 'cleaners', 'tools', 'history', 'undo', 'settings',
]);

export interface ParsedDeepLink {
  page: PageId;
  focusPath: string | null;
  view: string | null;
  authHintElevated: boolean;
}

/**
 * Parses deep-link parameters from `window.location.search` and `window.location.hash`
 * while safely ignoring `#atlas-bootstrap=<nonce>` fragments.
 * Supports:
 *  - `/?focus=<encoded_path>#storage`
 *  - `/?view=what-grew#storage`
 *  - `/?view=what-grew&tab=storage#atlas-bootstrap=<nonce>`
 *  - `?auth_hint=elevated`
 */
export function parseDeepLink(search: string, hash: string): ParsedDeepLink {
  const params = new URLSearchParams(search || '');
  const focusRaw = params.get('focus')?.trim() || null;
  const viewRaw = params.get('view')?.trim() || null;
  const tabRaw = params.get('tab')?.trim() || null;
  const authHintElevated = params.get('auth_hint')?.trim().toLowerCase() === 'elevated';

  let hashRoute: string | null = null;
  const cleanHash = (hash || '').replace(/^#/, '');
  if (cleanHash) {
    for (const part of cleanHash.split('&')) {
      const trimmed = part.trim();
      if (!trimmed || trimmed.startsWith('atlas-bootstrap=')) continue;
      const eq = trimmed.indexOf('=');
      if (eq < 0) {
        hashRoute = trimmed;
        break;
      }
    }
  }

  let page: PageId = 'command';
  if (tabRaw && VALID_PAGE_IDS.has(tabRaw as PageId)) {
    page = tabRaw as PageId;
  } else if (hashRoute && VALID_PAGE_IDS.has(hashRoute as PageId)) {
    page = hashRoute as PageId;
  } else if (focusRaw || viewRaw === 'what-grew') {
    page = 'storage';
  }

  return {
    page,
    focusPath: focusRaw,
    view: viewRaw,
    authHintElevated,
  };
}

const ALL_DATASET_NAMES: DatasetName[] = [
  'summary', 'system_inventory', 'hardware_health', 'performance', 'storage',
  'duplicates', 'forgotten_files', 'projects', 'unnecessary_files', 'git_repos',
  'worktrees', 'ai_workspaces', 'dev_dependencies', 'applications', 'os_health',
  'security', 'classification', 'cleanup_plan', 'tools_registry', 'audit_history',
];

function getRequiredDatasets(page: PageId, isAdvanced: boolean): DatasetName[] {
  if (!isAdvanced) {
    switch (page) {
      case 'command': return [];
      case 'storage': return ['storage'];
      case 'duplicates': return ['duplicates'];
      case 'undo':
      case 'settings': return ['storage', 'audit_history'];
      default: return [];
    }
  }
  switch (page) {
    case 'command':
      return ['storage', 'duplicates', 'cleanup_plan', 'classification', 'worktrees', 'dev_dependencies', 'hardware_health', 'performance'];
    case 'storage': return ['storage'];
    case 'files': return ['storage', 'unnecessary_files'];
    case 'duplicates': return ['duplicates'];
    case 'forgotten': return ['forgotten_files'];
    case 'projects': return ['projects'];
    case 'git': return ['git_repos'];
    case 'worktrees': return ['worktrees'];
    case 'ai_workspaces': return ['ai_workspaces'];
    case 'applications': return ['applications'];
    case 'hardware': return ['hardware_health'];
    case 'os_health': return ['os_health', 'system_inventory'];
    case 'performance': return ['performance'];
    case 'security': return ['security'];
    case 'cleanup': return ['cleanup_plan', 'storage'];
    case 'cleaners': return ['storage', 'cleanup_plan'];
    case 'tools': return ['tools_registry'];
    case 'history': return ['audit_history'];
    case 'undo': return [];
    case 'settings': return ['storage', 'audit_history'];
    default: return [];
  }
}

const SIMPLE_NAV_ITEMS: { id: PageId; icon: React.ComponentType<any>; labelKey: 'mode.navQuickClean' | 'mode.navDiskMap' | 'mode.navDuplicates' | 'mode.navUndoSettings' }[] = [
  { id: 'command', icon: Sparkles, labelKey: 'mode.navQuickClean' },
  { id: 'storage', icon: HardDrive, labelKey: 'mode.navDiskMap' },
  { id: 'duplicates', icon: Copy, labelKey: 'mode.navDuplicates' },
  { id: 'undo', icon: RotateCcw, labelKey: 'mode.navUndoSettings' },
];

const NAV_ITEMS: { id: PageId; icon: React.ComponentType<any> }[] = [
  { id: 'command', icon: LayoutDashboard },
  { id: 'cleaners', icon: Archive },
  { id: 'storage', icon: HardDrive },
  { id: 'files', icon: FileSearch },
  { id: 'duplicates', icon: Copy },
  { id: 'forgotten', icon: Clock },
  { id: 'projects', icon: Briefcase },
  { id: 'git', icon: GitBranch },
  { id: 'worktrees', icon: FolderGit2 },
  { id: 'ai_workspaces', icon: Sparkles },
  { id: 'applications', icon: AppWindow },
  { id: 'hardware', icon: Cpu },
  { id: 'os_health', icon: Activity },
  { id: 'performance', icon: Gauge },
  { id: 'security', icon: Shield },
  { id: 'cleanup', icon: Trash2 },
  { id: 'tools', icon: Wrench },
  { id: 'history', icon: History },
  { id: 'undo', icon: RotateCcw },
  { id: 'settings', icon: Settings },
];

function readInitialAdvancedMode(): boolean {
  try {
    return localStorage.getItem(ADVANCED_MODE_STORAGE_KEY) === 'true';
  } catch {
    return false;
  }
}

function loadLocalA11yPrefs(): Partial<AtlasSettings> {
  try {
    const raw = localStorage.getItem('atlas_a11y_prefs');
    if (raw) return JSON.parse(raw);
  } catch {
    // ignore
  }
  const osHighContrast =
    typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-contrast: more)').matches;
  return osHighContrast ? { high_contrast: true } : {};
}

function getSystemPrefersDark(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-color-scheme: dark)').matches
  );
}

function PageSkeleton() {
  return (
    <div role="status" aria-label="Loading section" className="space-y-4 animate-pulse">
      <div className="h-10 rounded-xl bg-slate-200/70 w-full" />
      <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
        <div className="h-36 rounded-2xl bg-slate-200/60" />
        <div className="h-36 rounded-2xl bg-slate-200/60" />
        <div className="h-36 rounded-2xl bg-slate-200/60" />
      </div>
      <div className="h-64 rounded-2xl bg-slate-200/50" />
    </div>
  );
}

function AtlasShell() {
  const { lang, setLang, t } = useI18n();
  const initialDeepLink = useMemo(
    () =>
      typeof window !== 'undefined'
        ? parseDeepLink(window.location.search, window.location.hash)
        : { page: 'command' as PageId, focusPath: null, view: null, authHintElevated: false },
    []
  );
  const [bundle, setBundle] = useState<AtlasBundle | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [authRequired, setAuthRequired] = useState(false);
  const [authHintElevated, setAuthHintElevated] = useState(initialDeepLink.authHintElevated);
  const [page, setPage] = useState<PageId>(initialDeepLink.page);
  const [storageFocusPath, setStorageFocusPath] = useState<string | null>(initialDeepLink.focusPath);
  const [storageInitialView, setStorageInitialView] = useState<string | null>(initialDeepLink.view);
  const [search, setSearch] = useState('');
  const [mobileNav, setMobileNav] = useState(false);
  const [scanStatus, setScanStatus] = useState<any>({ running: false });
  const [cancellingScan, setCancellingScan] = useState(false);
  const [inspectPath, setInspectPath] = useState<string | null>(null);
  const [recycleRequest, setRecycleRequest] = useState<{ paths: string[]; duplicateOnly: boolean } | null>(null);
  const requestRecycle = (paths: string[], duplicateOnly = false) => setRecycleRequest({ paths, duplicateOnly });
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutModalOpen, setShortcutModalOpen] = useState(false);
  const [liveAnnouncement, setLiveAnnouncement] = useState('');
  const [toast, setToast] = useState<{ message: string; variant: ToastVariant } | null>(null);
  const [systemDark, setSystemDark] = useState<boolean>(getSystemPrefersDark);
  const [settings, setSettings] = useState<AtlasSettings>(() => ({
    ...DEFAULT_ATLAS_SETTINGS,
    ...loadLocalA11yPrefs(),
    advanced_mode: readInitialAdvancedMode(),
  }));
  const [settingsLoaded, setSettingsLoaded] = useState(false);

  const isAdvanced = !!settings.advanced_mode;
  const resolvedDark =
    !settings.high_contrast &&
    (settings.theme_mode === 'dark' || (settings.theme_mode !== 'light' && systemDark));

  const announceLive = useCallback((msg: string) => {
    setLiveAnnouncement('');
    // Reset then populate so assistive tech re-announces identical consecutive messages
    queueMicrotask(() => setLiveAnnouncement(msg));
  }, []);

  const showToast = useCallback((msg: string, variant: ToastVariant = 'success') => {
    setToast({ message: msg, variant });
    announceLive(msg);
    setTimeout(() => setToast((cur) => (cur?.message === msg ? null : cur)), 3200);
  }, [announceLive]);

  const handleFocusStoragePath = useCallback((targetPath: string) => {
    setStorageFocusPath(targetPath);
    setStorageInitialView(null);
    setPage('storage');
  }, []);

  // Listen to hashchange/popstate for dynamic deep-links
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onUrlChange = () => {
      const parsed = parseDeepLink(window.location.search, window.location.hash);
      if (parsed.page !== 'command' || window.location.hash || window.location.search) {
        setPage(parsed.page);
      }
      if (parsed.focusPath !== null) setStorageFocusPath(parsed.focusPath);
      if (parsed.view !== null) setStorageInitialView(parsed.view);
      if (parsed.authHintElevated) setAuthHintElevated(true);
    };
    window.addEventListener('hashchange', onUrlChange);
    window.addEventListener('popstate', onUrlChange);
    return () => {
      window.removeEventListener('hashchange', onUrlChange);
      window.removeEventListener('popstate', onUrlChange);
    };
  }, []);

  // Track live OS prefers-color-scheme: dark
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    setSystemDark(mq.matches);
    const handler = (e: MediaQueryListEvent) => setSystemDark(e.matches);
    mq.addEventListener?.('change', handler);
    return () => mq.removeEventListener?.('change', handler);
  }, []);

  const loadSettings = async () => {
    const localPrefs = loadLocalA11yPrefs();
    const cachedAdv = readInitialAdvancedMode();
    try {
      const res = await apiFetch('/api/settings');
      if (res.status === 401) {
        setAuthRequired(true);
        return;
      }
      const data = await res.json().catch(() => ({}));
      if (res.ok) {
        const adv = typeof data.advanced_mode === 'boolean' ? data.advanced_mode : cachedAdv;
        const resolvedHighContrast =
          typeof data.high_contrast === 'boolean' ? data.high_contrast : localPrefs.high_contrast;
        const resolvedPalette =
          typeof data.chart_palette === 'string' && data.chart_palette
            ? data.chart_palette
            : localPrefs.chart_palette;
        const resolvedTheme =
          typeof data.theme_mode === 'string' && data.theme_mode
            ? data.theme_mode
            : localPrefs.theme_mode;
        try {
          localStorage.setItem(ADVANCED_MODE_STORAGE_KEY, String(adv));
        } catch {
          // ignore
        }
        if (isValidLang(data.language) && data.language !== lang) {
          setLang(data.language);
        }
        setSettings({
          ...DEFAULT_ATLAS_SETTINGS,
          ...localPrefs,
          ...data,
          high_contrast: resolvedHighContrast ?? false,
          chart_palette: (resolvedPalette as AtlasSettings['chart_palette']) ?? 'default',
          theme_mode: (resolvedTheme as ThemeMode) ?? 'system',
          advanced_mode: adv,
        });
        setSettingsLoaded(true);
        return;
      }
      showToast(data.error || t('app.settingsLoadError'), 'error');
    } catch (err) {
      if (isAtlasAuthError(err)) {
        setAuthRequired(true);
        return;
      }
      // keep defaults + local prefs if unavailable
    }
    setSettings((prev) => ({ ...prev, ...localPrefs, advanced_mode: cachedAdv }));
    setSettingsLoaded(true);
  };

  const saveSettings = async (next: AtlasSettings) => {
    const nextAdv = !!next.advanced_mode;
    const normalized: AtlasSettings = { ...next, advanced_mode: nextAdv };
    try {
      const res = await apiFetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(normalized),
      });
      if (res.status === 401) {
        setAuthRequired(true);
        return;
      }
      const saved = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(saved.error || t('app.settingsSaveError'));
      setSettings({
        ...DEFAULT_ATLAS_SETTINGS,
        ...saved,
        high_contrast:
          typeof saved.high_contrast === 'boolean' ? saved.high_contrast : normalized.high_contrast,
        chart_palette: saved.chart_palette ?? normalized.chart_palette,
        theme_mode: saved.theme_mode ?? normalized.theme_mode ?? 'system',
        advanced_mode: typeof saved.advanced_mode === 'boolean' ? saved.advanced_mode : nextAdv,
      });
      setSettingsLoaded(true);
      if (!nextAdv && !SIMPLE_PAGES.has(page)) {
        setPage('command');
      }
      try {
        localStorage.setItem(ADVANCED_MODE_STORAGE_KEY, String(nextAdv));
        localStorage.setItem(
          'atlas_a11y_prefs',
          JSON.stringify({
            high_contrast: !!normalized.high_contrast,
            chart_palette: normalized.chart_palette || 'default',
            theme_mode: normalized.theme_mode || 'system',
          })
        );
      } catch {
        // ignore storage errors
      }
      showToast(t('settings.savedToast'), 'success');
    } catch (err) {
      if (isAtlasAuthError(err)) {
        setAuthRequired(true);
        return;
      }
      showToast(err instanceof Error ? err.message : t('app.settingsSaveError'), 'error');
    }
  };

  const setAdvancedMode = (nextAdv: boolean) => {
    if (nextAdv === isAdvanced) return;
    void saveSettings({ ...settings, advanced_mode: nextAdv });
  };

  const handleLanguageChange = useCallback(
    (next: Lang) => {
      setLang(next);
      setSettings((prev) => ({ ...prev, language: next }));
      if (!settingsLoaded || authRequired) return;
      void apiFetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ...settings, language: next }),
      })
        .then(async (res) => {
          if (res.ok) {
            const saved = await res.json().catch(() => null);
            if (saved && typeof saved === 'object') {
              setSettings((prev) => ({ ...prev, ...saved }));
            }
          }
        })
        .catch(() => {
          // silently ignore offline/unauth persistence failure
        });
    },
    [setLang, settingsLoaded, authRequired, settings]
  );

  const handleSettingsImported = useCallback(
    (saved: AtlasSettings) => {
      const nextAdv = !!saved.advanced_mode;
      setSettings((prev) => ({
        ...DEFAULT_ATLAS_SETTINGS,
        ...prev,
        ...saved,
        advanced_mode: nextAdv,
      }));
      if (isValidLang(saved.language)) {
        setLang(saved.language);
      }
      if (!nextAdv && !SIMPLE_PAGES.has(page)) {
        setPage('command');
      }
      try {
        localStorage.setItem(ADVANCED_MODE_STORAGE_KEY, String(nextAdv));
      } catch {
        // ignore storage errors
      }
    },
    [setLang, page]
  );

  // Redirect to Quick Clean if advanced_mode is turned off while on an Advanced-only route
  useEffect(() => {
    if (!settingsLoaded) return;
    if (!isAdvanced && !SIMPLE_PAGES.has(page)) {
      setPage('command');
    }
  }, [settingsLoaded, isAdvanced, page]);

  const ignoreDuplicate = async (hash: string) => {
    try {
      const res = await apiFetch('/api/duplicates/ignore', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ hash_sha256: hash }),
      });
      if (res.ok) {
        const saved = await res.json();
        setSettings((prev) => ({
          ...DEFAULT_ATLAS_SETTINGS,
          ...saved,
          advanced_mode: typeof saved.advanced_mode === 'boolean' ? saved.advanced_mode : prev.advanced_mode,
        }));
        showToast(t('duplicates.ignoredToast'));
      }
    } catch {
      // ignore
    }
  };

  const unignoreDuplicate = async (hash: string) => {
    try {
      const res = await apiFetch('/api/duplicates/unignore', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ hash_sha256: hash }),
      });
      if (res.ok) {
        const saved = await res.json();
        setSettings((prev) => ({
          ...DEFAULT_ATLAS_SETTINGS,
          ...saved,
          advanced_mode: typeof saved.advanced_mode === 'boolean' ? saved.advanced_mode : prev.advanced_mode,
        }));
        showToast(t('settings.savedToast'));
      }
    } catch {
      // ignore
    }
  };

  // Apply HiDPI font scale (90%–150%), reduced-motion, Dark Mode, and WCAG AAA high-contrast theme
  useEffect(() => {
    if (typeof document === 'undefined') return;
    const clamped = Math.max(90, Math.min(150, settings.font_scale || 100));
    document.documentElement.style.fontSize = `${clamped}%`;
    document.documentElement.classList.toggle('reduce-motion', !!settings.reduced_motion);
    document.documentElement.classList.toggle('high-contrast', !!settings.high_contrast);
    document.documentElement.classList.toggle('contrast-override-off', settings.high_contrast === false);
    document.documentElement.classList.toggle('dark', resolvedDark);
  }, [settings.font_scale, settings.reduced_motion, settings.high_contrast, resolvedDark]);

  useEffect(() => {
    const isEditableTarget = (node: EventTarget | null) => {
      const el = node instanceof HTMLElement ? node : null;
      if (!el) return false;
      const tag = el.tagName.toLowerCase();
      return (
        tag === 'input' ||
        tag === 'textarea' ||
        tag === 'select' ||
        el.isContentEditable ||
        el.getAttribute('contenteditable') === 'true'
      );
    };

    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setPaletteOpen((v) => !v);
        return;
      }
      if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
      if (isEditableTarget(e.target) || isEditableTarget(document.activeElement)) return;

      const otherModalOpen = paletteOpen || !!inspectPath || !!recycleRequest;
      if (e.key === '?') {
        if (!otherModalOpen) {
          e.preventDefault();
          setShortcutModalOpen((v) => !v);
        }
        return;
      }

      if (otherModalOpen || shortcutModalOpen) return;

      if (e.key === 'j' || e.key === 'k') {
        const rows = Array.from(document.querySelectorAll<HTMLElement>('#main-content [data-atlas-row]'));
        if (rows.length === 0) return;
        e.preventDefault();
        const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        const currentIdx = active ? rows.findIndex((r) => r === active || r.contains(active)) : -1;
        const nextIdx =
          e.key === 'j'
            ? currentIdx < 0
              ? 0
              : Math.min(rows.length - 1, currentIdx + 1)
            : currentIdx < 0
            ? rows.length - 1
            : Math.max(0, currentIdx - 1);
        const target = rows[nextIdx];
        target.focus();
        target.scrollIntoView?.({ block: 'nearest', behavior: 'smooth' });
        return;
      }

      if (e.key === ' ' || e.code === 'Space') {
        const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        const targetTag = active?.tagName.toLowerCase();
        if (targetTag === 'button' || targetTag === 'a' || targetTag === 'label') return;
        const row = active?.closest?.('[data-atlas-row]') as HTMLElement | null;
        if (!row) return;
        const checkbox = row.querySelector<HTMLInputElement>('input[type="checkbox"]:not(:disabled)');
        if (checkbox) {
          e.preventDefault();
          checkbox.click();
        } else {
          e.preventDefault();
          row.click();
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [paletteOpen, inspectPath, recycleRequest, shortcutModalOpen]);

  const [favorites, setFavorites] = useState<string[]>(() => {
    try {
      return JSON.parse(localStorage.getItem('atlas_favorites') || '[]');
    } catch {
      return [];
    }
  });

  const [dataVersion, setDataVersion] = useState(0);
  const bundleModeRef = useRef<'overview' | 'bundle'>('overview');
  const loadedDatasetsRef = useRef<Set<DatasetName>>(new Set());

  const loadInitialData = useCallback(async () => {
    try {
      const overview = await fetchOverview();
      if (overview) {
        bundleModeRef.current = 'overview';
        loadedDatasetsRef.current.clear();
        setBundle((prev) => mergeOverviewIntoBundle(overview, prev));
        if (overview.scan_state && typeof overview.scan_state === 'object') {
          setScanStatus(overview.scan_state);
        }
        setAuthRequired(false);
        setError(null);
        setLoading(false);
        return;
      }

      // Graceful fallback when /api/overview is unavailable (legacy server or tests)
      const res = await apiFetch('/api/bundle');
      if (res.status === 401) {
        throw new AtlasAuthError('HTTP 401');
      }
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      bundleModeRef.current = 'bundle';
      loadedDatasetsRef.current = new Set(ALL_DATASET_NAMES);
      setBundle(data);
      setAuthRequired(false);
      setError(null);
    } catch (e: any) {
      if (isAtlasAuthError(e)) {
        setAuthRequired(true);
        setError(null);
      } else {
        setAuthRequired(false);
        setError(e.message || t('app.loadError'));
      }
    } finally {
      setLoading(false);
    }
  }, [t]);

  const refreshAllData = useCallback(() => {
    invalidateDatasetCache();
    loadedDatasetsRef.current.clear();
    void loadInitialData();
    setDataVersion((v) => v + 1);
  }, [loadInitialData]);

  useEffect(() => {
    void loadInitialData();
    void loadSettings();
  }, []);

  // Lazily fetch only the datasets needed for the active page when booted via /api/overview
  useEffect(() => {
    if (loading || authRequired || bundleModeRef.current !== 'overview') return;
    const needed = getRequiredDatasets(page, isAdvanced).filter((d) => !loadedDatasetsRef.current.has(d));
    if (needed.length === 0) return;

    const controller = new AbortController();
    let authFailed = false;
    Promise.all(
      needed.map(async (name) => {
        try {
          const data = await fetchDataset(name, undefined, { signal: controller.signal });
          return [name, data] as const;
        } catch (err) {
          if (isAtlasAuthError(err)) {
            authFailed = true;
          }
          return [name, null] as const;
        }
      })
    ).then((entries) => {
      if (controller.signal.aborted) return;
      if (authFailed) {
        setAuthRequired(true);
        return;
      }
      const patch: Partial<AtlasBundle> = {};
      for (const [name, data] of entries) {
        if (data !== null) {
          patch[name] = data;
          loadedDatasetsRef.current.add(name);
        }
      }
      if (Object.keys(patch).length > 0) {
        setBundle((prev) => (prev ? { ...prev, ...patch } : prev));
      }
    });

    return () => {
      controller.abort();
    };
  }, [page, isAdvanced, dataVersion, loading, authRequired]);

  useEffect(() => {
    if (!scanStatus.running || authRequired) return;
    const id = setInterval(async () => {
      try {
        const r = await apiFetch('/api/rescan/status');
        if (r.status === 401) {
          setAuthRequired(true);
          return;
        }
        if (!r.ok) return;
        const st = await r.json();
        setScanStatus(st);
        if (!st.running) {
          setCancellingScan(false);
          if (st.cancelled) {
            showToast(t('app.scanCancelled'), 'warning');
            announceLive(t('a11y.scanCancelledAnnouncement'));
          } else if (typeof st.last_exit_code === 'number' && st.last_exit_code !== 0) {
            showToast(
              st.last_error || t('app.scanFailed', { code: st.last_exit_code }),
              'error'
            );
            announceLive(t('a11y.scanFailedAnnouncement', { code: st.last_exit_code }));
          } else {
            announceLive(t('a11y.scanFinishedAnnouncement'));
          }
          refreshAllData();
        }
      } catch (err) {
        if (isAtlasAuthError(err)) {
          setAuthRequired(true);
        }
        // ignore transient poll failure
      }
    }, 2000);
    return () => clearInterval(id);
  }, [scanStatus.running, authRequired, refreshAllData, showToast, announceLive, t]);

  const triggerRescan = async (cat: string) => {
    try {
      const r = await apiFetch(`/api/rescan/${cat}`, { method: 'POST' });
      if (r.status === 401) {
        setAuthRequired(true);
        return;
      }
      const data = await r.json().catch(() => ({}));
      if (r.ok) {
        setCancellingScan(false);
        setScanStatus({ running: true, category: cat, log_tail: [`Started ${cat} rescan...`] });
      } else {
        showToast(
          (data && typeof data.error === 'string' && data.error) || `${t('app.rescanError')} (HTTP ${r.status})`,
          'error'
        );
      }
    } catch (err) {
      if (isAtlasAuthError(err)) {
        setAuthRequired(true);
        return;
      }
      showToast(t('app.rescanError'), 'error');
    }
  };

  const cancelRescan = async () => {
    if (cancellingScan) return;
    setCancellingScan(true);
    const res = await cancelActiveScan();
    if (res.ok) {
      showToast(t('app.scanCancelRequested'), 'warning');
    } else {
      setCancellingScan(false);
      showToast(res.error || t('app.rescanError'), 'error');
    }
  };

  const toggleFavorite = (p: string) => {
    const next = favorites.includes(p) ? favorites.filter((x) => x !== p) : [...favorites, p];
    setFavorites(next);
    try {
      localStorage.setItem('atlas_favorites', JSON.stringify(next));
    } catch {
      // ignore storage quota/privacy mode errors (UI-12)
    }
  };

  // Global search results (Advanced Mode)
  const searchResults = useMemo(() => {
    if (!isAdvanced) return [];
    const q = search.trim().toLowerCase();
    if (!q || !bundle) return [];
    const hits: { type: string; title: string; sub: string; target: PageId }[] = [];
    (bundle.git_repos?.repositories || []).forEach((r: any) => {
      if (r.name?.toLowerCase().includes(q) || r.path?.toLowerCase().includes(q)) {
        hits.push({ type: t('app.searchTypeGitRepo'), title: r.name, sub: r.path, target: 'git' });
      }
    });
    (bundle.applications?.applications || []).forEach((a: any) => {
      if (a.name?.toLowerCase().includes(q)) {
        hits.push({ type: t('app.searchTypeApp'), title: a.name, sub: a.publisher, target: 'applications' });
      }
    });
    (bundle.classification?.items || []).forEach((i: any) => {
      if (i.title?.toLowerCase().includes(q) || i.evidence?.toLowerCase().includes(q)) {
        hits.push({ type: i.classification, title: i.title, sub: i.category, target: 'cleanup' });
      }
    });
    return hits.slice(0, 14);
  }, [isAdvanced, search, bundle, lang]);

  // Grouped nav items for Advanced Mode sidebar
  const groupedAdvancedNav = useMemo(() => {
    const groups: { groupKey: string; items: typeof NAV_ITEMS }[] = [];
    for (const item of NAV_ITEMS) {
      const gk = item.id === 'cleaners' ? 'navGroup.overview' : PAGE_GROUPS[item.id];
      const existing = groups.find((g) => g.groupKey === gk);
      if (existing) {
        existing.items.push(item);
      } else {
        groups.push({ groupKey: gk, items: [item] });
      }
    }
    return groups;
  }, []);

  const currentHeading = useMemo(() => {
    if (!isAdvanced) {
      if (page === 'command') return t('mode.navQuickClean');
      if (page === 'storage') return t('mode.navDiskMap');
      if (page === 'duplicates') return t('mode.navDuplicates');
      if (page === 'undo' || page === 'settings') return t('mode.navUndoSettings');
    }
    return getNavLabel(lang, page);
  }, [isAdvanced, page, lang, t]);

  const renderPage = () => {
    if (!bundle) return null;
    const props = {
      bundle,
      favorites,
      onToggleFavorite: toggleFavorite,
      onNavigate: setPage,
      onInspectPath: setInspectPath,
      onRequestRecycle: requestRecycle,
      lang,
      onSetLang: handleLanguageChange,
      onTriggerRescan: triggerRescan,
      onCancelRescan: cancelRescan,
      onFocusStoragePath: handleFocusStoragePath,
      focusPath: storageFocusPath,
      onClearFocusPath: () => setStorageFocusPath(null),
      initialView: storageInitialView,
      scanStatus,
      settings,
      onSaveSettings: saveSettings,
      onSettingsImported: handleSettingsImported,
      onIgnoreDuplicate: ignoreDuplicate,
      onUnignoreDuplicate: unignoreDuplicate,
      onToast: showToast,
    };

    if (!isAdvanced) {
      switch (page) {
        case 'command':
          return (
            <>
              <UndoLastCleanupBar
                refreshKey={dataVersion}
                onNavigateHistory={() => setPage('undo')}
                onRestored={refreshAllData}
                onToast={showToast}
              />
              <QuickCleanPage {...props} onRefreshBundle={refreshAllData} />
            </>
          );
        case 'storage':
          return <DiskMapPage {...props} />;
        case 'duplicates':
          return <DuplicatesPage {...props} />;
        case 'undo':
        case 'settings':
          return (
            <UndoAndSettingsPage
              initialTab={page === 'settings' ? 'settings' : 'undo'}
              {...props}
              onRestored={refreshAllData}
            />
          );
        default:
          return (
            <>
              <UndoLastCleanupBar
                refreshKey={dataVersion}
                onNavigateHistory={() => setPage('undo')}
                onRestored={refreshAllData}
                onToast={showToast}
              />
              <QuickCleanPage {...props} onRefreshBundle={refreshAllData} />
            </>
          );
      }
    }

    switch (page) {
      case 'command':
        return (
          <>
            <UndoLastCleanupBar
              refreshKey={dataVersion}
              onNavigateHistory={() => setPage('undo')}
              onRestored={refreshAllData}
              onToast={showToast}
            />
            <CommandCenterPage {...props} />
          </>
        );
      case 'storage': return <DiskMapPage {...props} />;
      case 'files': return <FileIntelligencePage {...props} />;
      case 'duplicates': return <DuplicatesPage {...props} />;
      case 'forgotten': return <ForgottenFilesPage {...props} />;
      case 'projects': return <ProjectObservatoryPage {...props} />;
      case 'git': return <GitRepositoriesPage {...props} />;
      case 'worktrees': return <WorktreeManagerPage {...props} />;
      case 'ai_workspaces': return <AiWorkspacesPage {...props} />;
      case 'applications': return <ApplicationsPage {...props} />;
      case 'hardware': return <HardwareHealthPage {...props} />;
      case 'os_health': return <SystemHealthPage {...props} />;
      case 'performance': return <PerformancePage {...props} />;
      case 'security': return <SecurityPage {...props} />;
      case 'cleanup': return <CleanupPlannerPage {...props} />;
      case 'cleaners': return <CleanersAndOrganizerPage bundle={bundle} onRefreshBundle={refreshAllData} onToast={showToast} />;
      case 'tools': return <SkillsAndToolsPage {...props} />;
      case 'history': return <AuditHistoryPage {...props} />;
      case 'undo': return <HistoryAndUndoPage onRestored={refreshAllData} onToast={showToast} />;
      case 'settings': return <SettingsPage {...props} />;
    }
  };

  return (
    <MotionConfig reducedMotion={settings.reduced_motion ? 'always' : 'user'}>
    <LazyMotion features={domAnimation} strict>
    <div className="min-h-screen flex bg-[#FAF9F6] text-slate-800 relative">
      <a
        href="#main-content"
        className="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:start-3 focus:z-50 focus:rounded-xl focus:bg-blue-600 focus:px-4 focus:py-2 focus:text-xs focus:font-semibold focus:text-white focus:shadow-lg"
      >
        {t('a11y.skipToMain')}
      </a>
      <ToastBanner message={toast?.message ?? null} variant={toast?.variant ?? 'success'} />
      <div role="status" aria-live="polite" aria-atomic="true" className="sr-only">
        {liveAnnouncement}
      </div>

      {/* Sidebar */}
      <aside
        className={`fixed inset-y-0 start-0 z-40 w-64 max-w-[260px] shrink-0 border-e border-[#ECEAE4] bg-white/95 backdrop-blur flex flex-col transition-transform lg:static lg:translate-x-0 ${
          mobileNav ? 'translate-x-0' : 'max-lg:ltr:-translate-x-full max-lg:rtl:translate-x-full'
        }`}
      >
        <div className="flex items-center justify-between px-5 py-4 border-b border-[#F1EFEA]">
          <div className="flex items-center gap-2.5">
            <div className="h-9 w-9 rounded-2xl bg-gradient-to-br from-blue-600 via-indigo-600 to-violet-600 flex items-center justify-center text-white shadow-sm shrink-0">
              <Compass className="h-5 w-5" aria-hidden="true" />
            </div>
            <div>
              <div className="text-sm font-extrabold tracking-tight text-slate-900">ATLAS</div>
              <div className="text-[10px] font-medium text-slate-500">{t('app.brandSub')}</div>
            </div>
          </div>
          <button
            type="button"
            onClick={() => setMobileNav(false)}
            aria-label={t('a11y.closeMenu')}
            className="lg:hidden p-1 text-slate-500"
          >
            <X className="h-5 w-5" aria-hidden="true" />
          </button>
        </div>

        <nav aria-label={t('a11y.mainNav')} className="flex-1 overflow-y-auto px-3 py-3 space-y-1">
          {!isAdvanced ? (
            SIMPLE_NAV_ITEMS.map(({ id, icon: Icon, labelKey }) => {
              const active = id === 'undo' ? page === 'undo' || page === 'settings' : page === id;
              return (
                <button
                  type="button"
                  key={id}
                  aria-current={active ? 'page' : undefined}
                  onClick={() => {
                    setPage(id);
                    setMobileNav(false);
                  }}
                  className={`relative w-full flex items-center gap-2.5 rounded-xl px-3 py-2.5 text-xs font-medium transition cursor-pointer ${
                    active ? 'bg-blue-50 text-blue-700 font-semibold border border-blue-200/70' : 'text-slate-600 hover:bg-slate-50 hover:text-slate-900 border border-transparent'
                  }`}
                >
                  <Icon className={`h-4 w-4 shrink-0 ${active ? 'text-blue-600' : 'text-slate-400'}`} aria-hidden="true" />
                  <span className="truncate">{t(labelKey)}</span>
                </button>
              );
            })
          ) : (
            <div className="space-y-3">
              {groupedAdvancedNav.map((group) => (
                <div key={group.groupKey} className="space-y-0.5">
                  <div className="px-3 pb-1 text-[10px] font-bold uppercase tracking-wider text-slate-400">
                    {t(group.groupKey as any)}
                  </div>
                  {group.items.map(({ id, icon: Icon }) => {
                    const active = page === id;
                    return (
                      <button
                        type="button"
                        key={id}
                        aria-current={active ? 'page' : undefined}
                        onClick={() => {
                          setPage(id);
                          setMobileNav(false);
                        }}
                        className={`relative w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-xs font-medium transition cursor-pointer ${
                          active ? 'bg-blue-50 text-blue-700 font-semibold border border-blue-200/70' : 'text-slate-600 hover:bg-slate-50 hover:text-slate-900 border border-transparent'
                        }`}
                      >
                        <Icon className={`h-4 w-4 shrink-0 ${active ? 'text-blue-600' : 'text-slate-400'}`} aria-hidden="true" />
                        <span className="truncate">{getNavLabel(lang, id)}</span>
                      </button>
                    );
                  })}
                </div>
              ))}
            </div>
          )}
        </nav>

        {/* Simple | Advanced Mode Switcher */}
        <div className="px-3 py-2.5 border-t border-[#F1EFEA]">
          <div
            role="group"
            aria-label={t('mode.toggleAria')}
            className="grid grid-cols-2 rounded-xl border border-slate-200 bg-slate-50 p-0.5 text-[11px]"
          >
            <button
              type="button"
              aria-pressed={!isAdvanced}
              onClick={() => setAdvancedMode(false)}
              className={`rounded-lg py-1.5 font-semibold transition cursor-pointer ${
                !isAdvanced ? 'bg-blue-600 text-white shadow-2xs' : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              {t('mode.simple')}
            </button>
            <button
              type="button"
              aria-pressed={isAdvanced}
              onClick={() => setAdvancedMode(true)}
              className={`rounded-lg py-1.5 font-semibold transition cursor-pointer ${
                isAdvanced ? 'bg-blue-600 text-white shadow-2xs' : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              {t('mode.advanced')}
            </button>
          </div>
        </div>

        <div className="p-3 border-t border-[#F1EFEA] text-[10px] text-slate-400 flex items-center justify-between gap-2">
          <span className="truncate">{t('app.localOnly')}</span>
          <span className="font-semibold text-blue-600 shrink-0">{t('app.rustReadOnly')}</span>
        </div>
      </aside>

      {/* Main Content */}
      <div className="flex-1 flex flex-col min-w-0">
        {/* Top Bar */}
        <header className="sticky top-0 z-30 border-b border-[#ECEAE4] bg-[#FAF9F6]/90 backdrop-blur px-4 sm:px-6 py-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-3 min-w-0">
              <button
                type="button"
                onClick={() => setMobileNav(true)}
                aria-label={t('a11y.openMenu')}
                className="lg:hidden rounded-xl border border-slate-200 bg-white p-2"
              >
                <Menu className="h-4 w-4" aria-hidden="true" />
              </button>
              <div className="min-w-0">
                <h1 className="text-base sm:text-lg font-bold tracking-tight text-slate-900 truncate">
                  {currentHeading}
                </h1>
              </div>
            </div>

            {/* Global Search (Advanced Mode) */}
            {isAdvanced && (
              <div className="relative flex-1 min-w-0 max-w-md hidden md:block">
                <Search className="h-4 w-4 text-slate-400 absolute start-3 top-1/2 -translate-y-1/2" aria-hidden="true" />
                <input
                  type="search"
                  aria-label={t('a11y.searchLabel')}
                  value={search}
                  onChange={(e) => setSearch(e.target.value)}
                  placeholder={t('app.searchPlaceholder')}
                  className="w-full rounded-xl border border-[#E5E2DC] bg-white ps-9 pe-3 py-2 text-xs outline-none focus:border-blue-400 focus:ring-2 focus:ring-blue-100"
                />
                {search.trim() && (
                  <div className="absolute inset-x-0 mt-1.5 rounded-2xl border border-slate-200 bg-white shadow-xl p-2 z-50 max-h-80 overflow-y-auto">
                    <GlobalFileSearch
                      query={search}
                      fallbackFiles={bundle?.storage?.largest_files || []}
                      onInspectPath={(p) => { setSearch(''); setInspectPath(p); }}
                      onRequestRecycle={(paths) => { setSearch(''); setRecycleRequest({ paths, duplicateOnly: false }); }}
                    />
                    {searchResults.map((h, i) => (
                      <button
                        type="button"
                        key={i}
                        onClick={() => {
                          setPage(h.target);
                          setSearch('');
                        }}
                        className="w-full text-start rounded-xl px-3 py-2 hover:bg-blue-50/60 transition cursor-pointer"
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="text-xs font-semibold text-slate-900 truncate">{h.title}</span>
                          <span className="text-[10px] font-medium text-blue-600 shrink-0">{h.type}</span>
                        </div>
                        <div className="text-[10px] font-mono text-slate-400 truncate" dir="ltr">{h.sub}</div>
                      </button>
                    ))}
                  </div>
                )}
              </div>
            )}

            {/* Right controls */}
            <div className="flex flex-wrap items-center gap-2 min-w-0 max-w-full">
              <PageExportMenu
                page={page}
                title={currentHeading}
                bundle={bundle}
                settings={settings}
                onToast={showToast}
              />
              <button
                type="button"
                onClick={() => setPaletteOpen(true)}
                title={t('app.commandPalette')}
                aria-label={t('app.commandPalette')}
                className="inline-flex items-center gap-1.5 rounded-xl border border-[#E5E2DC] bg-white px-2.5 py-2 text-xs font-semibold text-slate-700 hover:border-blue-300 hover:text-blue-600 cursor-pointer"
              >
                <Command className="h-3.5 w-3.5 text-blue-500" aria-hidden="true" />
                <span className="hidden sm:inline font-mono text-[11px]" dir="ltr">Ctrl+K</span>
              </button>
              <button
                type="button"
                onClick={() => {
                  const nextTheme: ThemeMode = resolvedDark ? 'light' : 'dark';
                  void saveSettings({ ...settings, theme_mode: nextTheme, high_contrast: false });
                }}
                title={resolvedDark ? t('settings.themeLight') : t('settings.themeDark')}
                aria-label={resolvedDark ? t('settings.themeLight') : t('settings.themeDark')}
                className="inline-flex items-center justify-center rounded-xl border border-[#E5E2DC] bg-white p-2 text-slate-700 hover:border-blue-300 hover:text-blue-600 cursor-pointer"
              >
                {resolvedDark ? (
                  <Sun className="h-3.5 w-3.5 text-amber-500" aria-hidden="true" />
                ) : (
                  <Moon className="h-3.5 w-3.5 text-slate-600" aria-hidden="true" />
                )}
              </button>
              <button
                type="button"
                onClick={() => setShortcutModalOpen(true)}
                title={t('shortcuts.openAria')}
                aria-label={t('shortcuts.openAria')}
                className="inline-flex items-center justify-center rounded-xl border border-[#E5E2DC] bg-white p-2 text-slate-700 hover:border-blue-300 hover:text-blue-600 cursor-pointer"
              >
                <HelpCircle className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
              <LanguageSelector variant="compact" onSelectLang={handleLanguageChange} />
              <button
                type="button"
                disabled={scanStatus.running}
                onClick={() => triggerRescan(isAdvanced ? 'all' : 'storage')}
                className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-60 cursor-pointer shadow-sm"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${scanStatus.running ? 'animate-spin' : ''}`} aria-hidden="true" />
                <span className="hidden sm:inline">{scanStatus.running ? t('app.scanning') : t('app.refreshAudit')}</span>
              </button>
            </div>
          </div>

          {scanStatus.running && (
            <div className="mt-2 rounded-xl border border-blue-200 bg-blue-50 px-3 py-2 text-xs text-blue-800 flex flex-wrap items-center justify-between gap-2">
              <span>{t('app.runningRescan', { category: scanStatus.category })}</span>
              <div className="flex items-center gap-2 min-w-0">
                <span className="font-mono text-[11px] truncate max-w-md" dir="ltr">
                  {scanStatus.log_tail?.[scanStatus.log_tail.length - 1]}
                </span>
                <button
                  type="button"
                  disabled={cancellingScan}
                  onClick={cancelRescan}
                  className="inline-flex items-center gap-1 rounded-lg border border-rose-300 bg-white px-2.5 py-1 text-[11px] font-semibold text-rose-700 hover:bg-rose-50 disabled:opacity-50 cursor-pointer shrink-0"
                >
                  <Square className="h-3 w-3 fill-current" aria-hidden="true" />
                  {cancellingScan ? t('app.cancellingScan') : t('app.cancelScan')}
                </button>
              </div>
            </div>
          )}
        </header>

        {/* Page Body */}
        <main id="main-content" tabIndex={-1} className="flex-1 p-4 sm:p-6 pb-8 max-w-[1480px] w-full mx-auto outline-none">
          {loading ? (
            <div className="bento-card p-10 text-center text-sm text-slate-500">{t('app.loading')}</div>
          ) : authRequired ? (
            <div role="alert" className="bento-card p-8 max-w-xl mx-auto space-y-4">
              <div className="flex items-start gap-3">
                <div className="rounded-xl bg-amber-50 border border-amber-200 p-2.5 text-amber-700 shrink-0">
                  <Lock className="h-5 w-5" aria-hidden="true" />
                </div>
                <div className="space-y-1">
                  <h2 className="text-base font-bold text-slate-900">{t('app.authTitle')}</h2>
                  <p className="text-xs text-slate-600 leading-relaxed">{t('app.authSubtitle')}</p>
                </div>
              </div>
              {authHintElevated && (
                <div className="rounded-xl border border-amber-300 bg-amber-50 p-3 text-xs text-amber-950 flex items-start gap-2">
                  <AlertTriangle className="h-4 w-4 text-amber-600 shrink-0 mt-0.5" aria-hidden="true" />
                  <span>{t('app.authElevatedNote')}</span>
                </div>
              )}
              <ol className="list-decimal ps-5 space-y-1.5 text-xs text-slate-700">
                <li>{t('app.authStep1')}</li>
                <li>{t('app.authStep2')}</li>
              </ol>
              <div className="flex flex-wrap items-center gap-2 pt-1">
                <button
                  type="button"
                  onClick={() => {
                    refreshAllData();
                    void loadSettings();
                  }}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
                >
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('app.authRetry')}
                </button>
              </div>
            </div>
          ) : error ? (
            <div role="alert" className="bento-card p-8 text-center">
              <p className="text-sm font-semibold text-rose-600">{error}</p>
              <button type="button" onClick={refreshAllData} className="mt-3 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white cursor-pointer">
                {t('app.retry')}
              </button>
            </div>
          ) : (
            <AnimatePresence mode="wait">
              <m.div
                key={`${isAdvanced ? 'adv' : 'simple'}-${page}`}
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -4 }}
                transition={{ duration: 0.14 }}
              >
                {isAdvanced && (
                  <SectionPromptBar
                    section={page}
                    lang={lang}
                    onExecuted={refreshAllData}
                    onToast={showToast}
                  />
                )}
                <Suspense fallback={<PageSkeleton />}>
                  {renderPage()}
                </Suspense>
              </m.div>
            </AnimatePresence>
          )}
        </main>
      </div>

      {/* Command Palette (Ctrl+K) */}
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        lang={lang}
        advancedMode={isAdvanced}
        onToggleAdvancedMode={() => setAdvancedMode(!isAdvanced)}
        onNavigate={setPage}
        onSetLang={handleLanguageChange}
        onRescan={triggerRescan}
      />

      {/* Keyboard Shortcut Cheat Sheet (?) */}
      <ShortcutCheatSheetModal
        open={shortcutModalOpen}
        onClose={() => setShortcutModalOpen(false)}
      />

      {/* Live Slide-Over Disk Inspector Drawer */}
      <InspectorDrawer
        path={inspectPath}
        onClose={() => setInspectPath(null)}
        onInspectPath={setInspectPath}
        onRequestRecycle={requestRecycle}
      />

      {/* Safe Confirmation Modal for Moving to Windows Recycle Bin */}
      <RecycleConfirmModal
        paths={recycleRequest?.paths ?? null}
        duplicateOnly={recycleRequest?.duplicateOnly}
        onCancel={() => setRecycleRequest(null)}
        onAnnounce={announceLive}
        onDone={() => {
          if (inspectPath) setInspectPath(null);
          refreshAllData();
        }}
      />
    </div>
    </LazyMotion>
    </MotionConfig>
  );
}

class AtlasErrorBoundary extends React.Component<
  { children: React.ReactNode },
  { hasError: boolean; message: string }
> {
  constructor(props: { children: React.ReactNode }) {
    super(props);
    this.state = { hasError: false, message: '' };
  }

  static getDerivedStateFromError(error: Error) {
    return { hasError: true, message: error?.message || 'Unexpected rendering error' };
  }

  render() {
    if (this.state.hasError) {
      return (
        <div role="alert" className="min-h-screen flex items-center justify-center bg-[#FAF9F6] p-6">
          <div className="max-w-md w-full rounded-2xl border border-rose-200 bg-white p-6 shadow-sm space-y-3 text-center">
            <h1 className="text-base font-bold text-slate-900">ATLAS encountered a display error</h1>
            <p className="text-xs text-rose-700 break-words">{this.state.message}</p>
            <button
              type="button"
              onClick={() => this.setState({ hasError: false, message: '' })}
              className="rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
            >
              Recover View
            </button>
          </div>
        </div>
      );
    }
    return this.props.children;
  }
}

export default function App() {
  return (
    <AtlasErrorBoundary>
      <I18nProvider>
        <AtlasShell />
      </I18nProvider>
    </AtlasErrorBoundary>
  );
}
