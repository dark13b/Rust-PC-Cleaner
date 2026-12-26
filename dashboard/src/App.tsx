import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Transition } from './components/Transition';
import {
  LayoutDashboard, HardDrive, FileSearch, Copy, Clock, Briefcase, GitBranch,
  FolderGit2, Eraser, FolderCode, AppWindow, Cpu, Activity, Gauge, Shield, Trash2,
  Wrench, History, RotateCcw, Settings, Search, RefreshCw, Menu, X, Compass,
  Command, Archive, Lock, Square, Sun, Moon, AlertTriangle, HelpCircle,
} from 'lucide-react';
import { GlobalFileSearch } from './components/GlobalFileSearch';
import { CommandPalette } from './components/CommandPalette';
import { ShortcutCheatSheetModal } from './components/ShortcutCheatSheetModal';
import { ToastStack, type ToastAction, type ToastItem } from './components/ToastBanner';
import { LanguageSelector } from './components/LanguageSelector';
import { IconSwap, Tooltip, TooltipProvider } from './components/UxPrimitives';
import { useSlidingPill, useVerticalNavIndicator } from './components/SlidingPillGroup';
import { PageExportMenu } from './components/PageExportMenu';
import {
  AtlasAuthError, apiFetch, cancelActiveScan, fetchDataset, fetchOverview,
  invalidateDatasetCache, isAtlasAuthError, mergeOverviewIntoBundle,
} from './api';
import {
  AtlasBundle, AtlasSettings, DEFAULT_ATLAS_SETTINGS, DatasetName, PageId,
  ThemeMode, ToastVariant,
} from './types';
import {
  I18nProvider, PAGE_GROUPS, type Lang, formatActionableError, getNavLabel,
  isNetworkError, isValidLang, useI18n,
} from './i18n';
import { InspectorDrawer, RecycleConfirmModal, useModalFocusTrap } from './components/InteractiveModals';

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
  { id: 'command', icon: Eraser, labelKey: 'mode.navQuickClean' },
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
  { id: 'ai_workspaces', icon: FolderCode },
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

function PageSkeleton({ page }: { page?: PageId }) {
  const { t } = useI18n();
  if (page === 'storage') {
    return (
      <div role="status" aria-label={t('app.loadingSection')} className="atlas-skeleton space-y-5">
        <div className="h-72 rounded-xl bg-slate-200/60" />
        <div className="divide-y divide-[#E6E4DF]">
          {[0, 1, 2, 3, 4].map((i) => (
            <div key={i} className="h-12 bg-slate-200/35" />
          ))}
        </div>
      </div>
    );
  }
  if (page === 'cleaners' || page === 'duplicates' || page === 'files') {
    return (
      <div role="status" aria-label={t('app.loadingSection')} className="atlas-skeleton grid grid-cols-1 lg:grid-cols-[minmax(0,1.35fr)_minmax(20rem,1fr)] gap-6">
        <div className="space-y-3">
          <div className="h-8 rounded-lg bg-slate-200/60 w-56" />
          <div className="divide-y divide-[#E6E4DF]">
            {[0, 1, 2, 3, 4, 5].map((i) => (
              <div key={i} className="h-14 bg-slate-200/35" />
            ))}
          </div>
        </div>
        <div className="h-72 rounded-xl bg-slate-200/45" />
      </div>
    );
  }
  return (
    <div role="status" aria-label={t('app.loadingSection')} className="atlas-skeleton space-y-5">
      <div className="h-12 rounded-lg bg-slate-200/55 w-72" />
      <div className="h-3 rounded bg-slate-200/60 w-full" />
      <div className="divide-y divide-[#E6E4DF]">
        {[0, 1, 2, 3, 4].map((i) => (
          <div key={i} className="h-12 bg-slate-200/35" />
        ))}
      </div>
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
  const [prefs, setPrefs] = useState<'loading' | 'ready' | 'failed' | 'saving'>('loading');
  const [incomplete, setIncomplete] = useState(false);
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
  const requestRecycle = (paths: string[], duplicateOnly = false) => {
    setInspectPath(null);
    setRecycleRequest({ paths, duplicateOnly });
  };
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutModalOpen, setShortcutModalOpen] = useState(false);
  const [liveAnnouncement, setLiveAnnouncement] = useState('');
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const toastPausedRef = useRef(false);
  const toastSeqRef = useRef(0);
  const [disconnected, setDisconnected] = useState(false);
  const [loadingPageKey, setLoadingPageKey] = useState<string | null>(null);
  const [systemDark, setSystemDark] = useState<boolean>(getSystemPrefersDark);
  const [settings, setSettings] = useState<AtlasSettings>(() => ({
    ...DEFAULT_ATLAS_SETTINGS,
    ...loadLocalA11yPrefs(),
    advanced_mode: readInitialAdvancedMode(),
  }));
  const [settingsLoaded, setSettingsLoaded] = useState(false);

  const isAdvanced = !!settings.advanced_mode;
  const [initialDrive, setInitialDrive] = useState<string>(() => {
    if (typeof window === 'undefined') return '';
    return new URLSearchParams(window.location.search).get('drive')?.trim() || '';
  });
  const [scanError, setScanError] = useState<string | null>(null);
  const [scanPending, setScanPending] = useState(false);
  const navRef = useRef<HTMLElement>(null);
  const navListRef = useRef<HTMLElement>(null);
  const navIndicatorRef = useRef<HTMLSpanElement>(null);
  const modeGroupRef = useRef<HTMLDivElement>(null);
  const modePillRef = useRef<HTMLSpanElement>(null);
  const searchRef = useRef<HTMLDivElement>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  const screen = useRef<HTMLDivElement>(null);
  const anyModalOpen = !!(mobileNav || paletteOpen || shortcutModalOpen || inspectPath || recycleRequest);
  const resolvedDark =
    !settings.high_contrast &&
    (settings.theme_mode === 'dark' || (settings.theme_mode !== 'light' && systemDark));

  useSlidingPill(modeGroupRef, modePillRef, '[aria-pressed="true"]', isAdvanced);
  useVerticalNavIndicator(navListRef, navIndicatorRef, `${isAdvanced ? 'adv' : 'simple'}:${page}`);

  useModalFocusTrap(mobileNav, navRef, () => setMobileNav(false));

  useEffect(() => {
    if (!mobileNav) return;
    const desktop = window.matchMedia('(min-width: 64rem)');
    const closeOnDesktop = () => { if (desktop.matches) setMobileNav(false); };
    desktop.addEventListener('change', closeOnDesktop);
    return () => desktop.removeEventListener('change', closeOnDesktop);
  }, [mobileNav]);

  useEffect(() => {
    const overlay = !!(paletteOpen || shortcutModalOpen || inspectPath || recycleRequest);
    if (screen.current) screen.current.inert = mobileNav || overlay;
    if (navRef.current) navRef.current.inert = overlay;
  }, [mobileNav, paletteOpen, shortcutModalOpen, inspectPath, recycleRequest]);

  const announceLive = useCallback((msg: string) => {
    setLiveAnnouncement('');
    // Reset then populate so assistive tech re-announces identical consecutive messages
    queueMicrotask(() => setLiveAnnouncement(msg));
  }, []);

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const showToast = useCallback((msg: string, variant: ToastVariant = 'success', action?: ToastAction) => {
    const id = `t_${++toastSeqRef.current}`;
    setToasts((prev) => {
      const next = [...prev, { id, message: msg, variant, action }];
      if (next.length <= 3) return next;
      // Preserve sticky errors and Undo action toasts when evicting oldest toast.
      const evictIdx = next.findIndex((item, idx) => idx < next.length - 1 && item.variant !== 'error' && !item.action);
      if (evictIdx >= 0) {
        return next.filter((_, idx) => idx !== evictIdx);
      }
      return next.slice(-3);
    });
  }, []);

  const navigate = useCallback((next: PageId, drive?: string, focusPath?: string) => {
    const runNav = () => {
      const params = new URLSearchParams(window.location.search);
      const samePage = next === page;
      params.set('tab', next);
      if (!samePage) {
        params.delete('sub');
        params.delete('q');
        params.delete('view');
      }
      if (drive) {
        params.set('drive', drive);
      } else if (!samePage) {
        params.delete('drive');
      }
      if (focusPath) {
        params.set('focus', focusPath);
      } else if (!samePage) {
        params.delete('focus');
      }
      const qs = params.toString();
      const targetUrl = `${window.location.pathname}${qs ? `?${qs}` : ''}${window.location.hash}`;
      if (next !== page || drive !== initialDrive || focusPath) {
        window.history.pushState({ atlasPage: next, drive, focusPath }, '', targetUrl);
      } else {
        window.history.replaceState({ atlasPage: next, drive, focusPath }, '', targetUrl);
      }
      setInitialDrive(drive || '');
      setStorageFocusPath(focusPath ?? null);
      setStorageInitialView(null);
      setPage(next);
      setSearch('');
      setMobileNav(false);
    };

    // #7 Smooth expand-element transition when drilling from a drive row into Disk Map
    const reduced =
      document.documentElement.classList.contains('reduce-motion') ||
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (
      drive &&
      next === 'storage' &&
      !reduced &&
      !settings.high_contrast &&
      typeof (document as any).startViewTransition === 'function'
    ) {
      try {
        (document as any).startViewTransition(runNav);
        return;
      } catch {
        // fallback below
      }
    }
    runNav();
  }, [page, initialDrive, settings.high_contrast]);

  const handleFocusStoragePath = useCallback((target: string) => navigate('storage', undefined, target), [navigate]);

  // Track live OS prefers-color-scheme: dark
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    setSystemDark(mq.matches);
    const handler = (e: MediaQueryListEvent) => setSystemDark(e.matches);
    mq.addEventListener?.('change', handler);
    return () => mq.removeEventListener?.('change', handler);
  }, []);

  useEffect(() => {
    const restore = () => {
      const parsed = parseDeepLink(window.location.search, window.location.hash);
      const state = window.history.state;
      const next = state?.atlasPage ?? parsed.page;
      if (!NAV_ITEMS.some(item => item.id === next)) return;
      const params = new URLSearchParams(window.location.search);
      setPage(isAdvanced || SIMPLE_PAGES.has(next) ? next : 'command');
      setInitialDrive(state?.drive || params.get('drive')?.trim() || '');
      setStorageFocusPath(state?.atlasPage ? state.focusPath ?? null : parsed.focusPath);
      setStorageInitialView(state?.atlasPage ? null : parsed.view);
      setAuthHintElevated(parsed.authHintElevated);
      setSearch('');
      setMobileNav(false);
    };
    window.addEventListener('popstate', restore);
    window.addEventListener('hashchange', restore);
    return () => {
      window.removeEventListener('popstate', restore);
      window.removeEventListener('hashchange', restore);
    };
  }, [isAdvanced]);

  const lastView = useRef({ page, isAdvanced });
  useEffect(() => {
    if (lastView.current.page === page && lastView.current.isAdvanced === isAdvanced) return;
    lastView.current = { page, isAdvanced };
    setSearch('');
    if (!mobileNav) {
      document.scrollingElement?.scrollTo?.({ top: 0, behavior: 'instant' });
      document.getElementById('main-content')?.focus({ preventScroll: true });
    }
  }, [page, isAdvanced, mobileNav]);

  useEffect(() => {
    if (!search) return;
    const dismiss = (event: Event) => {
      if (!searchRef.current?.contains(event.target as Node)) setSearch('');
    };
    document.addEventListener('pointerdown', dismiss);
    document.addEventListener('focusin', dismiss);
    return () => {
      document.removeEventListener('pointerdown', dismiss);
      document.removeEventListener('focusin', dismiss);
    };
  }, [!!search]);

  const onSearchKey = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.nativeEvent.isComposing) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      setSearch('');
      searchInput.current?.focus();
      return;
    }
    const targets = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'));
    if (!targets.length) return;
    if (event.key === 'Enter' && event.target === searchInput.current) {
      event.preventDefault();
      event.currentTarget.querySelector<HTMLButtonElement>('[data-search-result]')?.click();
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const index = targets.indexOf(document.activeElement as HTMLButtonElement);
      const next = index + (event.key === 'ArrowDown' ? 1 : -1);
      if (index < 0 && next < 0) targets[targets.length - 1].focus();
      else (targets[next] ?? searchInput.current)?.focus();
    }
  };

  const [toastsPaused, setToastsPaused] = useState(false);
  useEffect(() => {
    toastPausedRef.current = toastsPaused;
  }, [toastsPaused]);
  useEffect(() => {
    if (toasts.length === 0 || toastsPaused) return;
    const head = toasts[toasts.length - 1];
    const ms = head.variant === 'error' ? 8000 : head.action ? 6000 : 4000;
    const timer = window.setTimeout(() => {
      if (!toastPausedRef.current) {
        setToasts((prev) => prev.filter((item) => item.id !== head.id));
      }
    }, ms);
    return () => window.clearTimeout(timer);
  }, [toasts, toastsPaused]);

  const loadSettings = async () => {
    setPrefs('loading');
    const localPrefs = loadLocalA11yPrefs();
    const cachedAdv = readInitialAdvancedMode();
    try {
      const res = await apiFetch('/api/settings');
      setDisconnected(false);
      if (res.status === 401) {
        setAuthRequired(true);
        setPrefs('failed');
        return;
      }
      const data = await res.json();
      if (res.ok && data && typeof data === 'object' && !Array.isArray(data)) {
        setPrefs('ready');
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
      showToast(data?.error || t('app.settingsLoadError'), 'error');
    } catch (err) {
      if (isAtlasAuthError(err)) {
        setAuthRequired(true);
        setPrefs('failed');
        return;
      }
      if (isNetworkError(err)) {
        setDisconnected(true);
      }
      // keep defaults + local prefs if unavailable
    }
    setPrefs('failed');
    setSettings((prev) => ({ ...prev, ...localPrefs, advanced_mode: cachedAdv }));
    setSettingsLoaded(true);
  };

  const saveSettings = async (next: AtlasSettings, options?: { silent?: boolean }) => {
    if (prefs === 'loading' || prefs === 'failed') return false;
    setPrefs('saving');
    const prevSettings = settings;
    const nextAdv = !!next.advanced_mode;
    const normalized: AtlasSettings = { ...next, advanced_mode: nextAdv };
    // Optimistically apply updated settings immediately; roll back on error.
    setSettings(normalized);
    try {
      const res = await apiFetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(normalized),
      });
      setDisconnected(false);
      if (res.status === 401) {
        setSettings(prevSettings);
        setAuthRequired(true);
        return false;
      }
      const saved = await res.json();
      if (!res.ok || !saved || typeof saved !== 'object' || Array.isArray(saved) || saved.error) {
        throw new Error(saved?.error || t('app.prefsSaveError'));
      }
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
      if (!options?.silent) {
        showToast(t('settings.savedToast'), 'success');
      }
      return true;
    } catch (err) {
      setSettings(prevSettings);
      if (isAtlasAuthError(err)) {
        setAuthRequired(true);
      } else {
        if (isNetworkError(err)) setDisconnected(true);
        showToast(formatActionableError(err, t('app.prefsSaveError'), lang), 'error');
      }
      return false;
    } finally {
      setPrefs('ready');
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

  // Ensure active tab is reflected in the URL for refresh persistence
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const params = new URLSearchParams(window.location.search);
    if (params.get('tab') !== page) {
      params.set('tab', page);
      const qs = params.toString();
      window.history.replaceState(window.history.state, '', `${window.location.pathname}${qs ? `?${qs}` : ''}${window.location.hash}`);
    }
  }, [page]);

  // Redirect to Quick Clean if advanced_mode is turned off while on an Advanced-only route
  useEffect(() => {
    if (!settingsLoaded) return;
    if (!isAdvanced && !SIMPLE_PAGES.has(page)) {
      setPage('command');
    }
  }, [settingsLoaded, isAdvanced, page]);

  const updateDuplicateRule = async (hash: string, ignore: boolean) => {
    if (prefs !== 'ready') return;
    setPrefs('saving');
    const prevSettings = settings;
    const nextIgnored = ignore
      ? Array.from(new Set([...(prevSettings.ignored_duplicate_groups || []), hash]))
      : (prevSettings.ignored_duplicate_groups || []).filter((h) => h.toLowerCase() !== hash.toLowerCase());
    // Optimistically update ignored groups immediately; roll back on error.
    setSettings((prev) => ({ ...prev, ignored_duplicate_groups: nextIgnored }));
    try {
      const res = await apiFetch(ignore ? '/api/duplicates/ignore' : '/api/duplicates/unignore', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ hash_sha256: hash }),
      });
      setDisconnected(false);
      if (res.status === 401) {
        setSettings(prevSettings);
        setAuthRequired(true);
        return;
      }
      const saved = await res.json();
      if (!res.ok || !saved || saved.error) throw new Error(saved?.error || `HTTP ${res.status}`);
      setSettings((prev) => ({ ...prev, ...saved }));
      showToast(t(ignore ? 'duplicates.ignoredToast' : 'settings.savedToast'), 'success');
    } catch (err) {
      setSettings(prevSettings);
      if (isAtlasAuthError(err)) {
        setAuthRequired(true);
      } else {
        if (isNetworkError(err)) setDisconnected(true);
        showToast(formatActionableError(err, t('app.prefsSaveError'), lang), 'error');
      }
    } finally {
      setPrefs('ready');
    }
  };
  const ignoreDuplicate = (hash: string) => updateDuplicateRule(hash, true);
  const unignoreDuplicate = (hash: string) => updateDuplicateRule(hash, false);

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
      if (!inspectPath && !recycleRequest && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        if (!paletteOpen && !mobileNav && document.querySelector('[aria-modal="true"]:not([inert] *)')) return;
        setMobileNav(false);
        setPaletteOpen((v) => !v);
        return;
      }
      if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
      if (isEditableTarget(e.target) || isEditableTarget(document.activeElement)) return;

      const otherModalOpen = mobileNav || paletteOpen || !!inspectPath || !!recycleRequest ||
        (!shortcutModalOpen && !!document.querySelector('[aria-modal="true"]:not([inert] *)'));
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
  }, [mobileNav, paletteOpen, inspectPath, recycleRequest, shortcutModalOpen]);

  const [favorites, setFavorites] = useState<string[]>(() => {
    try {
      return JSON.parse(localStorage.getItem('atlas_favorites') || '[]');
    } catch {
      return [];
    }
  });

  const [dataVersion, setDataVersion] = useState(0);
  const bundleModeRef = useRef<'overview' | 'bundle'>('overview');
  const refreshGenRef = useRef(0);
  const [loadedDatasets, setLoadedDatasets] = useState<Set<DatasetName>>(() => new Set());

  const loadInitialData = useCallback(async (gen: number) => {
    try {
      const overview = await fetchOverview();
      if (gen !== refreshGenRef.current) return;
      if (overview) {
        bundleModeRef.current = 'overview';
        setLoadedDatasets(new Set());
        setBundle((prev) => mergeOverviewIntoBundle(overview, prev));
        if (overview.scan_state && typeof overview.scan_state === 'object') {
          setScanStatus(overview.scan_state);
        }
        setAuthRequired(false);
        setDisconnected(false);
        setError(null);
        setLoading(false);
        setDataVersion((v) => v + 1);
        return;
      }

      // Graceful fallback when /api/overview is unavailable (legacy server or tests)
      const res = await apiFetch('/api/bundle');
      if (gen !== refreshGenRef.current) return;
      setDisconnected(false);
      if (res.status === 401) {
        throw new AtlasAuthError('HTTP 401');
      }
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      if (gen !== refreshGenRef.current) return;
      bundleModeRef.current = 'bundle';
      setLoadedDatasets(new Set(ALL_DATASET_NAMES));
      setBundle(data);
      setAuthRequired(false);
      setError(null);
    } catch (e: any) {
      if (gen !== refreshGenRef.current) return;
      if (isAtlasAuthError(e)) {
        setAuthRequired(true);
        setError(null);
      } else {
        setAuthRequired(false);
        if (isNetworkError(e)) setDisconnected(true);
        setError(formatActionableError(e, t('app.loadError'), lang));
      }
    } finally {
      if (gen === refreshGenRef.current) {
        setLoading(false);
      }
    }
  }, [t, lang]);

  const refreshAllData = useCallback(() => {
    invalidateDatasetCache();
    const gen = ++refreshGenRef.current;
    setLoadedDatasets(new Set());
    void loadInitialData(gen);
  }, [loadInitialData]);

  useEffect(() => {
    const gen = ++refreshGenRef.current;
    void loadInitialData(gen);
    void loadSettings();
  }, []);

  const pageKey = `${isAdvanced ? 'adv' : 'simple'}:${page}`;
  const needsDatasetLoad =
    !loading &&
    !authRequired &&
    bundleModeRef.current === 'overview' &&
    !incomplete &&
    getRequiredDatasets(page, isAdvanced).some((d) => !loadedDatasets.has(d));

  // Lazily fetch only the datasets needed for the active page when booted via /api/overview
  useEffect(() => {
    setIncomplete(false);
    if (loading || authRequired || bundleModeRef.current !== 'overview') {
      setLoadingPageKey(null);
      return;
    }
    const needed = getRequiredDatasets(page, isAdvanced).filter((d) => !loadedDatasets.has(d));
    if (needed.length === 0) {
      setLoadingPageKey(null);
      return;
    }

    const gen = refreshGenRef.current;
    const controller = new AbortController();
    let authFailed = false;
    let networkFailed = false;
    setLoadingPageKey(pageKey);
    Promise.all(
      needed.map(async (name) => {
        try {
          const data = await fetchDataset(name, undefined, { signal: controller.signal });
          return [name, data] as const;
        } catch (err) {
          if (isAtlasAuthError(err)) {
            authFailed = true;
          } else if (isNetworkError(err)) {
            networkFailed = true;
          }
          return [name, undefined] as const;
        }
      })
    ).then((entries) => {
      if (controller.signal.aborted || gen !== refreshGenRef.current) return;
      setLoadingPageKey((cur) => (cur === pageKey ? null : cur));
      if (authFailed) {
        setAuthRequired(true);
        return;
      }
      if (networkFailed) {
        setDisconnected(true);
      } else {
        setDisconnected(false);
      }
      setIncomplete(entries.some(([, data]) => data == null));
      const patch: Partial<AtlasBundle> = {};
      const newlyLoaded: DatasetName[] = [];
      for (const [name, data] of entries) {
        if (data != null) {
          patch[name] = data;
          newlyLoaded.push(name);
        }
      }
      if (newlyLoaded.length > 0) {
        setLoadedDatasets((prev) => {
          const next = new Set(prev);
          for (const name of newlyLoaded) next.add(name);
          return next;
        });
      }
      if (Object.keys(patch).length > 0) {
        setBundle((prev) => (prev ? { ...prev, ...patch } : prev));
      }
    });

    return () => {
      controller.abort();
      setLoadingPageKey((cur) => (cur === pageKey ? null : cur));
    };
  }, [page, isAdvanced, pageKey, dataVersion, loading, authRequired, loadedDatasets]);

  useEffect(() => {
    if (!scanStatus.running || authRequired) return;
    let active = true;
    let timer: number;
    const poll = async () => {
      try {
        const r = await apiFetch('/api/rescan/status');
        if (!active) return;
        setDisconnected(false);
        if (r.status === 401) {
          setAuthRequired(true);
          return;
        }
        if (!r.ok) throw new Error();
        const st = await r.json();
        if (!active) return;
        if (typeof st?.running !== 'boolean') throw new Error();
        setScanError(null);
        setScanStatus(st);
        if (!st.running) {
          setCancellingScan(false);
          if (st.cancelled) {
            showToast(t('app.scanCancelled'), 'warning');
            announceLive(t('a11y.scanCancelledAnnouncement'));
          } else if (typeof st.last_exit_code === 'number' && st.last_exit_code !== 0) {
            setScanError(st.last_error || t('app.scanFailed', { code: st.last_exit_code }));
            showToast(
              st.last_error || t('app.scanFailed', { code: st.last_exit_code }),
              'error'
            );
            announceLive(t('a11y.scanFailedAnnouncement', { code: st.last_exit_code }));
          } else {
            showToast(t('app.scanDone'), 'success');
            announceLive(t('a11y.scanFinishedAnnouncement'));
          }
          refreshAllData();
          return;
        }
      } catch (err) {
        if (!active) return;
        if (isAtlasAuthError(err)) {
          setAuthRequired(true);
          return;
        }
        if (isNetworkError(err)) setDisconnected(true);
        setScanError(t('app.scanDisconnected'));
      }
      if (active) timer = window.setTimeout(poll, 2000);
    };
    timer = window.setTimeout(poll, 2000);
    return () => { active = false; window.clearTimeout(timer); };
  }, [scanStatus.running, authRequired, refreshAllData, showToast, announceLive, t]);

  const triggerRescan = async (cat: string) => {
    if (scanPending || scanStatus.running) return;
    setScanPending(true);
    setScanError(null);
    try {
      const r = await apiFetch(`/api/rescan/${cat}`, { method: 'POST' });
      setDisconnected(false);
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
          (data && typeof data.error === 'string' && data.error) ||
            formatActionableError(`HTTP ${r.status}`, t('app.rescanError'), lang),
          'error'
        );
      }
    } catch (err) {
      if (isAtlasAuthError(err)) {
        setAuthRequired(true);
        return;
      }
      if (isNetworkError(err)) setDisconnected(true);
      showToast(formatActionableError(err, t('app.rescanError'), lang), 'error');
    } finally {
      setScanPending(false);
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

  const reorderFavorites = (next: string[]) => {
    setFavorites(next);
    try {
      localStorage.setItem('atlas_favorites', JSON.stringify(next));
    } catch {
      // ignore storage quota/privacy mode errors
    }
  };

  // #11 Dark mode circular clip-path wipe radiating from toggle button coords
  const handleQuickThemeToggle = (e: React.MouseEvent<HTMLButtonElement>) => {
    const nextTheme: ThemeMode = resolvedDark ? 'light' : 'dark';
    const root = document.documentElement;
    const reduced =
      root.classList.contains('reduce-motion') ||
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    const rect = e.currentTarget.getBoundingClientRect();
    const cx = e.clientX || rect.left + rect.width / 2;
    const cy = e.clientY || rect.top + rect.height / 2;
    const maxR = Math.ceil(
      Math.hypot(Math.max(cx, window.innerWidth - cx), Math.max(cy, window.innerHeight - cy))
    );

    if (
      !reduced &&
      !settings.high_contrast &&
      typeof (document as any).startViewTransition === 'function'
    ) {
      root.style.setProperty('--atlas-wipe-x', `${cx}px`);
      root.style.setProperty('--atlas-wipe-y', `${cy}px`);
      root.style.setProperty('--atlas-wipe-r', `${maxR}px`);
      root.classList.add('atlas-theme-wiping');
      try {
        const vt = (document as any).startViewTransition(() => {
          root.classList.toggle('dark', nextTheme === 'dark');
          void saveSettings({ ...settings, theme_mode: nextTheme, high_contrast: false }, { silent: true });
        });
        const cleanupWipe = () => root.classList.remove('atlas-theme-wiping');
        if (vt?.finished && typeof vt.finished.finally === 'function') {
          vt.finished.finally(cleanupWipe);
        } else {
          window.setTimeout(cleanupWipe, 450);
        }
        return;
      } catch {
        root.classList.remove('atlas-theme-wiping');
      }
    }
    void saveSettings({ ...settings, theme_mode: nextTheme, high_contrast: false }, { silent: true });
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
      const gk = PAGE_GROUPS[item.id];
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
      onReorderFavorites: reorderFavorites,
      onNavigate: navigate,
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
                onNavigateHistory={() => navigate('undo')}
                onRestored={refreshAllData}
                onToast={showToast}
              />
              <QuickCleanPage {...props} onRefreshBundle={refreshAllData} />
            </>
          );
        case 'storage':
          return <DiskMapPage initialDrive={initialDrive || undefined} {...props} />;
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
                onNavigateHistory={() => navigate('undo')}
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
              onNavigateHistory={() => navigate('undo')}
              onRestored={refreshAllData}
              onToast={showToast}
            />
            <CommandCenterPage {...props} />
          </>
        );
      case 'storage': return <DiskMapPage initialDrive={initialDrive || undefined} {...props} />;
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
      case 'cleaners': return <CleanersAndOrganizerPage {...props} onRefreshBundle={refreshAllData} />;
      case 'tools': return <SkillsAndToolsPage {...props} />;
      case 'history': return <AuditHistoryPage {...props} />;
      case 'undo': return <HistoryAndUndoPage onRestored={refreshAllData} onToast={showToast} onNavigate={navigate} />;
      case 'settings': return <SettingsPage {...props} />;
    }
  };

  return (
    <TooltipProvider>
    <div className="min-h-screen flex bg-[#FAF9F6] text-slate-800 relative">
      <a
        href="#main-content"
        onClick={event => {
          const main = document.getElementById('main-content');
          if (!main) return;
          // Route hashes and browser history belong to page navigation.
          event.preventDefault();
          main.focus({ preventScroll: true });
          main.scrollIntoView?.({ block: 'start' });
        }}
        className="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:start-3 focus:z-50 focus:rounded-xl focus:bg-blue-600 focus:px-4 focus:py-2 focus:text-xs focus:font-semibold focus:text-white focus:shadow-lg"
      >
        {t('a11y.skipToMain')}
      </a>
      <ToastStack
        items={toasts}
        onDismiss={dismissToast}
        onPauseChange={setToastsPaused}
      />
      <div role="status" aria-live="polite" aria-atomic="true" className="sr-only">
        {liveAnnouncement}
      </div>

      {/* Sidebar */}
      <Transition show={mobileNav} duration="--modal-close-dur">
        {state => <div className={'atlas-scrim fixed inset-0 z-40 bg-slate-950/35 lg:hidden ' + state}
          aria-hidden="true" onClick={() => setMobileNav(false)} />}
      </Transition>
      <aside
        ref={navRef}
        id="atlas-navigation"
        role={mobileNav ? 'dialog' : undefined}
        aria-modal={mobileNav || undefined}
        aria-label={t('a11y.mainNav')}
        className={`atlas-nav fixed inset-y-0 start-0 z-40 w-56 shrink-0 border-e border-[#E6E4DF] bg-[#F5F4F0] flex flex-col lg:sticky lg:top-0 lg:translate-x-0 ${
          mobileNav ? 'translate-x-0' : 'max-lg:invisible max-lg:ltr:-translate-x-full max-lg:rtl:translate-x-full'
        }`}
      >
        <div className="flex items-center justify-between px-4 h-14 border-b border-[#E6E4DF]">
          <div className="flex items-center gap-2.5">
            <div className="h-7 w-7 rounded-lg bg-[#1D4ED8] flex items-center justify-center text-white shrink-0">
              <Compass className="h-4 w-4" aria-hidden="true" />
            </div>
            <div className="text-sm font-semibold tracking-tight text-slate-900">ATLAS</div>
          </div>
          <button
            type="button"
            onClick={() => setMobileNav(false)}
            aria-label={t('a11y.closeMenu')}
            className="lg:hidden grid size-11 place-items-center text-slate-600"
          >
            <X className="h-5 w-5" aria-hidden="true" />
          </button>
        </div>

        <nav
          ref={navListRef}
          aria-label={t('a11y.mainNav')}
          className="relative flex-1 overflow-y-auto px-2.5 py-3 space-y-0.5"
        >
          <span ref={navIndicatorRef} aria-hidden="true" className="atlas-nav-indicator" />
          {!isAdvanced ? (
            SIMPLE_NAV_ITEMS.map(({ id, icon: Icon, labelKey }) => {
              const active = id === 'undo' ? page === 'undo' || page === 'settings' : page === id;
              return (
                <button
                  type="button"
                  key={id}
                  aria-current={active ? 'page' : undefined}
                  onClick={() => navigate(id)}
                  className={`relative w-full flex items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium transition cursor-pointer ${
                    active ? 'bg-blue-50 text-blue-700' : 'text-slate-700 hover:bg-black/[0.04] hover:text-slate-900'
                  }`}
                >
                  <Icon className={`h-4 w-4 shrink-0 ${active ? 'text-blue-700' : 'text-slate-500'}`} aria-hidden="true" />
                  <span className="truncate">{t(labelKey)}</span>
                </button>
              );
            })
          ) : (
            <div className="space-y-4">
              {groupedAdvancedNav.map((group) => (
                <div key={group.groupKey} className="space-y-0.5">
                  {group.items.map(({ id, icon: Icon }) => {
                    const active = page === id;
                    return (
                      <button
                        type="button"
                        key={id}
                        aria-current={active ? 'page' : undefined}
                        onClick={() => navigate(id)}
                        className={`relative w-full flex items-center gap-2.5 rounded-lg px-3 py-1.5 text-sm font-medium transition cursor-pointer ${
                          active ? 'bg-blue-50 text-blue-700' : 'text-slate-700 hover:bg-black/[0.04] hover:text-slate-900'
                        }`}
                      >
                        <Icon className={`h-4 w-4 shrink-0 ${active ? 'text-blue-700' : 'text-slate-500'}`} aria-hidden="true" />
                        <span className="truncate">{getNavLabel(lang, id)}</span>
                      </button>
                    );
                  })}
                </div>
              ))}
            </div>
          )}
        </nav>

        {/* Simple / Advanced Mode + Language Switcher */}
        <div className="px-3 py-3 border-t border-[#E6E4DF] space-y-2">
          <div className="flex items-center justify-between gap-2">
            <LanguageSelector variant="compact" placement="top" onSelectLang={handleLanguageChange} />
            <Tooltip content={t('shortcuts.openAria')} placement="top">
              <button
                type="button"
                onClick={() => setShortcutModalOpen(true)}
                aria-label={t('shortcuts.openAria')}
                className="inline-flex items-center justify-center rounded-lg p-1.5 text-slate-500 hover:bg-black/[0.04] hover:text-slate-800 cursor-pointer"
              >
                <HelpCircle className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            </Tooltip>
          </div>
          <button type="button" className="lg:hidden flex items-center gap-2 w-full px-2 text-sm font-medium"
            onClick={() => { setMobileNav(false); setPaletteOpen(true); }}>
            <Command className="size-4" aria-hidden="true" /> {t('app.commandPalette')}
          </button>

          <div
            ref={modeGroupRef}
            role="group"
            aria-label={t('mode.toggleAria')}
            className="atlas-toggle-track relative grid grid-cols-2 bg-black/[0.05] text-xs"
          >
            <span
              ref={modePillRef}
              aria-hidden="true"
              className="atlas-sliding-pill atlas-toggle-pill bg-white shadow-2xs"
            />
            <button
              type="button"
              aria-pressed={!isAdvanced}
              disabled={prefs === 'loading' || prefs === 'failed'}
              title={prefs === 'loading' || prefs === 'failed' ? t('app.modeSwitchDisabledHint') : undefined}
              onClick={() => setAdvancedMode(false)}
              className={`relative z-10 atlas-toggle-pill py-1.5 font-medium transition-colors cursor-pointer disabled:opacity-50 ${
                !isAdvanced ? 'text-slate-900' : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              {t('mode.simple')}
            </button>
            <button
              type="button"
              aria-pressed={isAdvanced}
              disabled={prefs === 'loading' || prefs === 'failed'}
              title={prefs === 'loading' || prefs === 'failed' ? t('app.modeSwitchDisabledHint') : undefined}
              onClick={() => setAdvancedMode(true)}
              className={`relative z-10 atlas-toggle-pill py-1.5 font-medium transition-colors cursor-pointer disabled:opacity-50 ${
                isAdvanced ? 'text-slate-900' : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              {t('mode.advanced')}
            </button>
          </div>
          {(prefs === 'loading' || prefs === 'failed') && (
            <p className="mt-1.5 text-[11px] text-slate-500">{t('app.modeSwitchDisabledHint')}</p>
          )}
        </div>
      </aside>

      {/* Main Content */}
      <div
        ref={screen}
        data-modal-open={anyModalOpen ? 'true' : undefined}
        className="atlas-shell-stage flex-1 flex flex-col min-w-0"
      >
        {/* Top Bar */}
        <header className="atlas-header sticky top-0 z-30 border-b border-[#E6E4DF] bg-[#FAF9F6] px-4 sm:px-8 h-14 flex items-center">
          <div className="atlas-toolbar w-full flex items-center justify-between gap-3">
            <div className="flex items-center gap-2 min-w-0">
              <button
                type="button"
                onClick={() => setMobileNav(true)}
                aria-controls="atlas-navigation" aria-expanded={mobileNav}
                aria-label={t('a11y.openMenu')}
                className="lg:hidden grid place-items-center size-10 shrink-0 rounded-lg hover:bg-black/[0.04]"
              >
                <Menu className="size-5" aria-hidden="true" />
              </button>
              <div className="min-w-0">
                <h1 className="text-lg leading-tight font-semibold tracking-tight text-slate-900 truncate">
                  {currentHeading}
                </h1>
              </div>
            </div>

            {/* Right controls — calm, minimal (Figcraft Option A) + #25 Instant Tooltips */}
            <div className="atlas-tools flex items-center gap-2 shrink-0">
              <Tooltip content={t('app.commandPalette')}>
                <button
                  type="button"
                  onClick={() => setPaletteOpen(true)}
                  aria-label={t('app.commandPalette')}
                  className="inline-flex items-center gap-4 rounded-lg border border-[#E6E4DF] bg-white px-3 py-1.5 text-xs text-slate-500 hover:border-slate-300 hover:text-slate-700 cursor-pointer"
                >
                  <span className="inline-flex items-center gap-1.5">
                    <Search className="h-3.5 w-3.5 text-slate-400" aria-hidden="true" />
                    <span className="hidden sm:inline">{t('app.searchPlaceholder')}</span>
                  </span>
                  <span className="hidden md:inline font-mono text-[11px] text-slate-400" dir="ltr">Ctrl+K</span>
                </button>
              </Tooltip>
              <Tooltip content={resolvedDark ? t('settings.themeLight') : t('settings.themeDark')}>
                <button
                  type="button"
                  onClick={handleQuickThemeToggle}
                  aria-label={resolvedDark ? t('settings.themeLight') : t('settings.themeDark')}
                  className="inline-flex items-center justify-center rounded-lg border border-[#E6E4DF] bg-white p-2 text-slate-600 hover:bg-slate-50 cursor-pointer"
                >
                  <IconSwap activeKey={resolvedDark}>
                    {resolvedDark ? (
                      <Sun className="h-3.5 w-3.5 text-amber-500" aria-hidden="true" />
                    ) : (
                      <Moon className="h-3.5 w-3.5 text-slate-600" aria-hidden="true" />
                    )}
                  </IconSwap>
                </button>
              </Tooltip>
              <Tooltip content={t('app.refreshAudit')}>
                <button
                  type="button"
                  disabled={scanPending || scanStatus.running}
                  aria-label={scanStatus.running ? t('app.scanning') : t('app.refreshAudit')}
                  onClick={() => triggerRescan(isAdvanced ? 'all' : 'storage')}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-[#E6E4DF] bg-white px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-slate-50 disabled:opacity-60 cursor-pointer"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${scanStatus.running ? 'animate-spin' : ''}`} aria-hidden="true" />
                  <span className="hidden sm:inline">{scanStatus.running ? t('app.scanning') : t('app.refreshAudit')}</span>
                </button>
              </Tooltip>
            </div>
          </div>

          {scanError && <div role="alert" className="notice warning mt-2">{scanError}</div>}
          {scanStatus.running && (
            <div role="status" className="mt-2 rounded-xl border border-blue-200 bg-blue-50 px-3 py-2 text-sm text-blue-800 flex flex-wrap items-center justify-between gap-2">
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
        <main id="main-content" tabIndex={-1} className="flex-1 min-w-0 p-4 sm:p-6 pb-8 max-w-[1480px] w-full mx-auto outline-none">
          {!authRequired && disconnected && (
            <div role="alert" className="notice warning mb-4 flex flex-wrap items-center justify-between gap-2">
              <span className="flex items-center gap-2">
                <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
                <span>{t('app.disconnectedBanner')}</span>
              </span>
              <button
                type="button"
                onClick={() => {
                  setDisconnected(false);
                  refreshAllData();
                  void loadSettings();
                }}
                className="rounded-lg border border-amber-400 bg-white px-3 py-1 text-xs font-semibold text-amber-950 hover:bg-amber-50 cursor-pointer shrink-0"
              >
                {t('app.reconnectBtn')}
              </button>
            </div>
          )}
          {!authRequired && prefs === 'failed' && <div role="alert" className="notice warning mb-4">
            <span>{t('app.prefsError')}</span><button type="button" onClick={loadSettings}>{t('app.retry')}</button>
          </div>}
          {!authRequired && incomplete && !error && <div role="alert" className="notice warning mb-4">
            <span>{t('app.partial')}</span><button type="button" onClick={() => setDataVersion(v => v + 1)}>{t('app.retry')}</button>
          </div>}
          {loading || (!authRequired && prefs === 'loading') || (!error && !authRequired && (loadingPageKey === pageKey || needsDatasetLoad)) ? (
            <PageSkeleton page={page} />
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
                <li>{t('app.authStep2', { noBrowser: '\u2066--no-browser\u2069', browser: '\u2066--browser\u2069' })}</li>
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
              <button type="button" onClick={() => { setLoading(true); refreshAllData(); }} className="mt-3 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white cursor-pointer">
                {t('app.retry')}
              </button>
            </div>
          ) : (
            <div className="atlas-view" key={(isAdvanced ? 'adv-' : 'simple-') + page}>
                <Suspense fallback={<PageSkeleton page={page} />}>
                  {renderPage()}
                </Suspense>
            </div>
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
        onNavigate={navigate}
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
        suspended={!!recycleRequest}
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
        onDone={(data?: any) => {
          if (inspectPath) setInspectPath(null);
          const moved = Number(data?.moved_count ?? data?.succeeded ?? 0);
          if (moved > 0) {
            showToast(
              t('cleaners.toastMoved', { count: moved }),
              'success',
              {
                label: t('app.toastUndoAction'),
                onClick: () => {
                  setToasts((prev) => prev.filter((item) => !item.action));
                  navigate('undo');
                },
              }
            );
          }
          refreshAllData();
        }}
      />
    </div>
    </TooltipProvider>
  );
}

class AtlasErrorBoundary extends React.Component<
  {
    children: React.ReactNode;
    title: string;
    fallbackMessage: string;
    recoverLabel: string;
  },
  { hasError: boolean; message: string }
> {
  constructor(props: {
    children: React.ReactNode;
    title: string;
    fallbackMessage: string;
    recoverLabel: string;
  }) {
    super(props);
    this.state = { hasError: false, message: '' };
  }

  static getDerivedStateFromError(error: Error) {
    return { hasError: true, message: error?.message || '' };
  }

  render() {
    if (this.state.hasError) {
      return (
        <div role="alert" className="min-h-screen flex items-center justify-center bg-[#FAF9F6] p-6">
          <div className="max-w-md w-full rounded-2xl border border-rose-200 bg-white p-6 shadow-sm space-y-3 text-center">
            <h1 className="text-base font-bold text-slate-900">{this.props.title}</h1>
            <p className="text-xs text-rose-700 break-words">{this.state.message || this.props.fallbackMessage}</p>
            <button
              type="button"
              onClick={() => this.setState({ hasError: false, message: '' })}
              className="rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
            >
              {this.props.recoverLabel}
            </button>
          </div>
        </div>
      );
    }
    return this.props.children;
  }
}

function LocalizedErrorBoundary({ children }: { children: React.ReactNode }) {
  const { t } = useI18n();
  return (
    <AtlasErrorBoundary
      title={t('app.errorBoundaryTitle')}
      fallbackMessage={t('app.errorBoundaryFallback')}
      recoverLabel={t('app.errorBoundaryRecover')}
    >
      {children}
    </AtlasErrorBoundary>
  );
}

export default function App() {
  return (
    <I18nProvider>
      <LocalizedErrorBoundary>
        <AtlasShell />
      </LocalizedErrorBoundary>
    </I18nProvider>
  );
}
