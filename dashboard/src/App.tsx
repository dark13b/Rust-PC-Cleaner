import React, { Suspense, lazy, useEffect, useMemo, useState } from 'react';
import { LazyMotion, domAnimation, m, AnimatePresence, MotionConfig } from 'framer-motion';
import {
  LayoutDashboard, HardDrive, FileSearch, Copy, Clock, Briefcase, GitBranch,
  FolderGit2, Sparkles, AppWindow, Cpu, Activity, Gauge, Shield, Trash2,
  Wrench, History, RotateCcw, Settings, Search, RefreshCw, Menu, X, Compass,
  Command, Volume2, VolumeX, Archive,
} from 'lucide-react';
import {
  AmbientAurora, AtlasCompanionOrb, CommandPalette, FloatingMagicDock,
  MagneticButton, ToastBanner, fireConfettiBurst, playSpellSound, setSoundEnabled,
} from './components/DesignSpells';
import { LanguageSelector } from './components/LanguageSelector';
import { apiFetch } from './api';
import { AtlasBundle, AtlasSettings, DEFAULT_ATLAS_SETTINGS, PageId } from './types';
import { I18nProvider, getNavLabel, useI18n } from './i18n';
import { InspectorDrawer, RecycleConfirmModal } from './components/InteractiveModals';
import { SectionPromptBar } from './components/SectionPromptBar';

// #36: Lazy-load route-level pages for smaller initial JS payload & clean Vite chunks
const CommandCenterPage = lazy(() => import('./pages/OverviewAndStorage').then((m) => ({ default: m.CommandCenterPage })));
const StorageExplorerPage = lazy(() => import('./pages/OverviewAndStorage').then((m) => ({ default: m.StorageExplorerPage })));
const FileIntelligencePage = lazy(() => import('./pages/OverviewAndStorage').then((m) => ({ default: m.FileIntelligencePage })));
const DuplicateFinderPage = lazy(() => import('./pages/OverviewAndStorage').then((m) => ({ default: m.DuplicateFinderPage })));
const ForgottenFilesPage = lazy(() => import('./pages/OverviewAndStorage').then((m) => ({ default: m.ForgottenFilesPage })));

const ProjectObservatoryPage = lazy(() => import('./pages/ProjectsAndDev').then((m) => ({ default: m.ProjectObservatoryPage })));
const GitRepositoriesPage = lazy(() => import('./pages/ProjectsAndDev').then((m) => ({ default: m.GitRepositoriesPage })));
const WorktreeManagerPage = lazy(() => import('./pages/ProjectsAndDev').then((m) => ({ default: m.WorktreeManagerPage })));
const AiWorkspacesPage = lazy(() => import('./pages/ProjectsAndDev').then((m) => ({ default: m.AiWorkspacesPage })));

const ApplicationsPage = lazy(() => import('./pages/SystemAndSecurity').then((m) => ({ default: m.ApplicationsPage })));
const HardwareHealthPage = lazy(() => import('./pages/SystemAndSecurity').then((m) => ({ default: m.HardwareHealthPage })));
const SystemHealthPage = lazy(() => import('./pages/SystemAndSecurity').then((m) => ({ default: m.SystemHealthPage })));
const PerformancePage = lazy(() => import('./pages/SystemAndSecurity').then((m) => ({ default: m.PerformancePage })));
const SecurityPage = lazy(() => import('./pages/SystemAndSecurity').then((m) => ({ default: m.SecurityPage })));

const CleanupPlannerPage = lazy(() => import('./pages/PlanningAndMeta').then((m) => ({ default: m.CleanupPlannerPage })));
const SkillsAndToolsPage = lazy(() => import('./pages/PlanningAndMeta').then((m) => ({ default: m.SkillsAndToolsPage })));
const AuditHistoryPage = lazy(() => import('./pages/PlanningAndMeta').then((m) => ({ default: m.AuditHistoryPage })));
const SettingsPage = lazy(() => import('./pages/PlanningAndMeta').then((m) => ({ default: m.SettingsPage })));

const HistoryAndUndoPage = lazy(() => import('./pages/HistoryAndUndo').then((m) => ({ default: m.HistoryAndUndoPage })));
const UndoLastCleanupBar = lazy(() => import('./pages/HistoryAndUndo').then((m) => ({ default: m.UndoLastCleanupBar })));
const CleanersAndOrganizerPage = lazy(() => import('./pages/CleanersAndOrganizer').then((m) => ({ default: m.CleanersAndOrganizerPage })));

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

const NAV_ITEMS: { id: PageId; icon: React.ComponentType<any> }[] = [
  { id: 'command', icon: LayoutDashboard },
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
  { id: 'cleaners', icon: Archive },
  { id: 'tools', icon: Wrench },
  { id: 'history', icon: History },
  { id: 'undo', icon: RotateCcw },
  { id: 'settings', icon: Settings },
];

function AtlasShell() {
  const { lang, setLang, t } = useI18n();
  const [bundle, setBundle] = useState<AtlasBundle | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [page, setPage] = useState<PageId>('command');
  const [search, setSearch] = useState('');
  const [mobileNav, setMobileNav] = useState(false);
  const [scanStatus, setScanStatus] = useState<any>({ running: false });
  const [inspectPath, setInspectPath] = useState<string | null>(null);
  const [recyclePaths, setRecyclePaths] = useState<string[] | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [soundOn, setSoundOn] = useState(true);
  const [toast, setToast] = useState<string | null>(null);
  const [settings, setSettings] = useState<AtlasSettings>(DEFAULT_ATLAS_SETTINGS);

  const showToast = (msg: string) => {
    setToast(msg);
    setTimeout(() => setToast((cur) => (cur === msg ? null : cur)), 2600);
  };

  // Load persisted settings (exclusions, font scale, reduced motion, high contrast, chart palette, ignored duplicates)
  const loadLocalA11yPrefs = (): Partial<AtlasSettings> => {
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
  };

  const loadSettings = async () => {
    const localPrefs = loadLocalA11yPrefs();
    try {
      const res = await apiFetch('/api/settings');
      if (res.ok) {
        const data = await res.json();
        setSettings({ ...DEFAULT_ATLAS_SETTINGS, ...localPrefs, ...data });
        return;
      }
    } catch {
      // keep defaults + local prefs if unavailable
    }
    setSettings((prev) => ({ ...prev, ...localPrefs }));
  };

  const saveSettings = async (next: AtlasSettings) => {
    setSettings(next);
    try {
      localStorage.setItem(
        'atlas_a11y_prefs',
        JSON.stringify({
          high_contrast: !!next.high_contrast,
          chart_palette: next.chart_palette || 'default',
        })
      );
    } catch {
      // ignore storage errors
    }
    try {
      const res = await apiFetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(next),
      });
      if (res.ok) {
        const saved = await res.json();
        setSettings({
          ...DEFAULT_ATLAS_SETTINGS,
          ...saved,
          high_contrast: saved.high_contrast ?? next.high_contrast,
          chart_palette: saved.chart_palette ?? next.chart_palette,
        });
        showToast(t('settings.savedToast'));
      }
    } catch {
      // ignore network error
    }
  };

  const ignoreDuplicate = async (hash: string) => {
    try {
      const res = await apiFetch('/api/duplicates/ignore', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ hash_sha256: hash }),
      });
      if (res.ok) {
        const saved = await res.json();
        setSettings({ ...DEFAULT_ATLAS_SETTINGS, ...saved });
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
        setSettings({ ...DEFAULT_ATLAS_SETTINGS, ...saved });
        showToast(t('settings.savedToast'));
      }
    } catch {
      // ignore
    }
  };

  // Apply HiDPI font scale (90%–150%), reduced-motion, and WCAG AAA high-contrast theme (#58)
  useEffect(() => {
    if (typeof document === 'undefined') return;
    const clamped = Math.max(90, Math.min(150, settings.font_scale || 100));
    document.documentElement.style.fontSize = `${clamped}%`;
    document.documentElement.classList.toggle('reduce-motion', !!settings.reduced_motion);
    document.documentElement.classList.toggle('high-contrast', !!settings.high_contrast);
    document.documentElement.classList.toggle('contrast-override-off', settings.high_contrast === false);
  }, [settings.font_scale, settings.reduced_motion, settings.high_contrast]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        playSpellSound('pop');
        setPaletteOpen((v) => !v);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const toggleSound = () => {
    const next = !soundOn;
    setSoundOn(next);
    setSoundEnabled(next);
    if (next) playSpellSound('pop');
    showToast(next ? t('app.soundEnabledToast') : t('app.soundMutedToast'));
  };

  const [favorites, setFavorites] = useState<string[]>(() => {
    try {
      return JSON.parse(localStorage.getItem('atlas_favorites') || '[]');
    } catch {
      return [];
    }
  });

  const loadBundle = async () => {
    try {
      const res = await apiFetch('/api/bundle');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      setBundle(data);
      setError(null);
    } catch (e: any) {
      setError(e.message || t('app.loadError'));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    loadBundle();
    loadSettings();
  }, []);

  useEffect(() => {
    if (!scanStatus.running) return;
    const id = setInterval(async () => {
      try {
        const r = await apiFetch('/api/rescan/status');
        const st = await r.json();
        setScanStatus(st);
        if (!st.running) {
          loadBundle();
        }
      } catch {
        // ignore
      }
    }, 2000);
    return () => clearInterval(id);
  }, [scanStatus.running]);

  const triggerRescan = async (cat: string) => {
    try {
      const r = await apiFetch(`/api/rescan/${cat}`, { method: 'POST' });
      if (r.ok) {
        setScanStatus({ running: true, category: cat, log_tail: [`Started ${cat} rescan...`] });
      }
    } catch {
      // ignore
    }
  };

  const toggleFavorite = (p: string) => {
    const next = favorites.includes(p) ? favorites.filter((x) => x !== p) : [...favorites, p];
    setFavorites(next);
    localStorage.setItem('atlas_favorites', JSON.stringify(next));
  };

  // Global search results across files, repos, apps, issues
  const searchResults = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q || !bundle) return [];
    const hits: { type: string; title: string; sub: string; target: PageId }[] = [];
    (bundle.storage?.largest_files || []).forEach((f: any) => {
      if (f.name?.toLowerCase().includes(q) || f.path?.toLowerCase().includes(q)) {
        hits.push({ type: t('app.searchTypeFile'), title: f.name, sub: f.path, target: 'files' });
      }
    });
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
  }, [search, bundle, lang]);

  const renderPage = () => {
    if (!bundle) return null;
    const props = {
      bundle,
      favorites,
      onToggleFavorite: toggleFavorite,
      onNavigate: setPage,
      onInspectPath: setInspectPath,
      onRequestRecycle: setRecyclePaths,
      lang,
      onSetLang: setLang,
      onTriggerRescan: triggerRescan,
      scanStatus,
      settings,
      onSaveSettings: saveSettings,
      onIgnoreDuplicate: ignoreDuplicate,
      onUnignoreDuplicate: unignoreDuplicate,
      onToast: showToast,
    };
    switch (page) {
      case 'command':
        return (
          <>
            <UndoLastCleanupBar
              onNavigateHistory={() => setPage('undo')}
              onRestored={loadBundle}
              onToast={showToast}
            />
            <CommandCenterPage {...props} />
          </>
        );
      case 'storage': return <StorageExplorerPage {...props} />;
      case 'files': return <FileIntelligencePage {...props} />;
      case 'duplicates': return <DuplicateFinderPage {...props} />;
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
      case 'cleaners': return <CleanersAndOrganizerPage bundle={bundle} onRefreshBundle={loadBundle} onToast={showToast} />;
      case 'tools': return <SkillsAndToolsPage {...props} />;
      case 'history': return <AuditHistoryPage {...props} />;
      case 'undo': return <HistoryAndUndoPage onRestored={loadBundle} onToast={showToast} />;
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
      <AmbientAurora />
      <ToastBanner message={toast} />
      {/* Sidebar */}
      <aside
        className={`fixed inset-y-0 start-0 z-40 w-64 shrink-0 border-e border-[#ECEAE4] bg-white/95 backdrop-blur flex flex-col transition-transform lg:static lg:translate-x-0 ${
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

        <nav aria-label={t('a11y.mainNav')} className="flex-1 overflow-y-auto px-3 py-3 space-y-0.5">
          {NAV_ITEMS.map(({ id, icon: Icon }) => {
            const active = page === id;
            return (
              <button
                type="button"
                key={id}
                aria-current={active ? 'page' : undefined}
                onClick={() => {
                  playSpellSound('click');
                  setPage(id);
                  setMobileNav(false);
                }}
                className={`relative w-full flex items-center gap-2.5 rounded-xl px-3 py-2 text-xs font-medium transition cursor-pointer ${
                  active ? 'text-blue-700 font-semibold' : 'text-slate-600 hover:bg-slate-50 hover:text-slate-900'
                }`}
              >
                {active && (
                  <m.div
                    initial={{ opacity: 0, scale: 0.96 }}
                    animate={{ opacity: 1, scale: 1 }}
                    transition={{ duration: 0.14 }}
                    className="absolute inset-0 rounded-xl bg-blue-50 border border-blue-200/70 shadow-2xs"
                  />
                )}
                <Icon className={`relative z-10 h-4 w-4 shrink-0 ${active ? 'text-blue-600' : 'text-slate-400'}`} aria-hidden="true" />
                <span className="relative z-10 truncate">{getNavLabel(lang, id)}</span>
              </button>
            );
          })}
        </nav>

        <AtlasCompanionOrb
          healthScore={bundle?.summary?.health_scores?.overall ?? 0}
          cUsedPct={bundle?.storage?.drives?.find((d: any) => d.drive === 'C:')?.used_percent ?? 0}
          filesInspected={bundle?.summary?.kpis?.files_inspected ?? bundle?.storage?.summary?.total_files_inspected ?? 0}
          lowRiskRecoverableGb={bundle?.summary?.kpis?.low_risk_recoverable_gb ?? bundle?.cleanup_plan?.totals?.low_risk_gb ?? 0}
          protectedProFiles={bundle?.summary?.kpis?.protected_pro_files ?? bundle?.projects?.summary?.total_protected_files ?? 0}
        />

        <div className="p-3 border-t border-[#F1EFEA] text-[10px] text-slate-400 flex items-center justify-between gap-2">
          <span className="truncate">{t('app.localOnly')}</span>
          <span className="font-semibold text-blue-600 shrink-0">{t('app.rustReadOnly')}</span>
        </div>
      </aside>

      {/* Main Content */}
      <div className="flex-1 flex flex-col min-w-0">
        {/* Top Bar */}
        <header className="sticky top-0 z-30 border-b border-[#ECEAE4] bg-[#FAF9F6]/90 backdrop-blur px-4 sm:px-6 py-3">
          <div className="flex items-center justify-between gap-3">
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
                  {getNavLabel(lang, page)}
                </h1>
              </div>
            </div>

            {/* Global Search */}
            <div className="relative flex-1 max-w-md hidden md:block">
              <Search className="h-4 w-4 text-slate-400 absolute start-3 top-1/2 -translate-y-1/2" aria-hidden="true" />
              <input
                type="search"
                aria-label={t('a11y.searchLabel')}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={t('app.searchPlaceholder')}
                className="w-full rounded-xl border border-[#E5E2DC] bg-white ps-9 pe-3 py-2 text-xs outline-none focus:border-blue-400 focus:ring-2 focus:ring-blue-100"
              />
              {searchResults.length > 0 && (
                <div className="absolute inset-x-0 mt-1.5 rounded-2xl border border-slate-200 bg-white shadow-xl p-2 z-50 max-h-80 overflow-y-auto">
                  {searchResults.map((h, i) => (
                    <button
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

            {/* Right controls */}
            <div className="flex items-center gap-2 shrink-0">
              <MagneticButton
                onClick={() => setPaletteOpen(true)}
                title={t('app.commandPalette')}
                className="inline-flex items-center gap-1.5 rounded-xl border border-[#E5E2DC] bg-white px-2.5 py-2 text-xs font-semibold text-slate-700 hover:border-blue-300 hover:text-blue-600 cursor-pointer"
              >
                <Command className="h-3.5 w-3.5 text-blue-500" />
                <span className="hidden sm:inline font-mono text-[11px]" dir="ltr">Ctrl+K</span>
              </MagneticButton>
              <button
                type="button"
                onClick={toggleSound}
                title={soundOn ? t('app.muteSound') : t('app.enableSound')}
                aria-label={soundOn ? t('app.muteSound') : t('app.enableSound')}
                aria-pressed={soundOn}
                className="inline-flex items-center justify-center rounded-xl border border-[#E5E2DC] bg-white p-2 text-slate-600 hover:bg-slate-50 cursor-pointer"
              >
                {soundOn ? <Volume2 className="h-3.5 w-3.5 text-violet-600" aria-hidden="true" /> : <VolumeX className="h-3.5 w-3.5 text-slate-500" aria-hidden="true" />}
              </button>
              <LanguageSelector variant="compact" />
              <MagneticButton
                disabled={scanStatus.running}
                onClick={() => triggerRescan('all')}
                className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-60 cursor-pointer shadow-sm"
              >
                <RefreshCw className={`h-3.5 w-3.5 ${scanStatus.running ? 'animate-spin' : ''}`} />
                <span className="hidden sm:inline">{scanStatus.running ? t('app.scanning') : t('app.refreshAudit')}</span>
              </MagneticButton>
            </div>
          </div>

          {scanStatus.running && (
            <div className="mt-2 rounded-xl border border-blue-200 bg-blue-50 px-3 py-2 text-xs text-blue-800 flex items-center justify-between gap-2">
              <span>{t('app.runningRescan', { category: scanStatus.category })}</span>
              <span className="font-mono text-[11px] truncate max-w-md" dir="ltr">
                {scanStatus.log_tail?.[scanStatus.log_tail.length - 1]}
              </span>
            </div>
          )}
        </header>

        {/* Page Body */}
        <main id="main-content" tabIndex={-1} className="flex-1 p-4 sm:p-6 pb-24 max-w-[1480px] w-full mx-auto outline-none">
          {loading ? (
            <div className="bento-card p-10 text-center text-sm text-slate-500">{t('app.loading')}</div>
          ) : error ? (
            <div className="bento-card p-8 text-center">
              <p className="text-sm font-semibold text-rose-600">{error}</p>
              <button onClick={loadBundle} className="mt-3 rounded-xl bg-blue-600 px-4 py-2 text-xs font-semibold text-white cursor-pointer">
                {t('app.retry')}
              </button>
            </div>
          ) : (
            <AnimatePresence mode="wait">
              <m.div
                key={page}
                initial={{ opacity: 0, y: 10 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -6 }}
                transition={{ type: 'spring', stiffness: 360, damping: 30 }}
              >
                <SectionPromptBar
                  section={page}
                  lang={lang}
                  onExecuted={loadBundle}
                  onToast={showToast}
                />
                <Suspense fallback={<PageSkeleton />}>
                  {renderPage()}
                </Suspense>
              </m.div>
            </AnimatePresence>
          )}
        </main>
      </div>

      {/* Floating macOS-Style Magnification Dock */}
      <FloatingMagicDock
        activePage={page}
        onNavigate={(p) => setPage(p)}
        onOpenPalette={() => setPaletteOpen(true)}
      />

      {/* Raycast-Style Command Palette (Ctrl+K) */}
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        lang={lang}
        onNavigate={setPage}
        onSetLang={setLang}
        onRescan={triggerRescan}
        onToggleSound={toggleSound}
        soundOn={soundOn}
      />

      {/* Live Slide-Over Disk Inspector Drawer */}
      <InspectorDrawer
        path={inspectPath}
        onClose={() => setInspectPath(null)}
        onInspectPath={setInspectPath}
        onRequestRecycle={(paths) => setRecyclePaths(paths)}
      />

      {/* Safe Confirmation Modal for Moving to Windows Recycle Bin */}
      <RecycleConfirmModal
        paths={recyclePaths}
        onCancel={() => setRecyclePaths(null)}
        onDone={(res) => {
          if (res?.moved_count > 0) fireConfettiBurst();
          if (inspectPath) setInspectPath(null);
          loadBundle();
        }}
      />
    </div>
    </LazyMotion>
    </MotionConfig>
  );
}

export default function App() {
  return (
    <I18nProvider>
      <AtlasShell />
    </I18nProvider>
  );
}
