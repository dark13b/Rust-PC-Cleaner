import React, { useEffect, useState } from 'react';
import { RotateCcw, Settings } from 'lucide-react';
import { AtlasBundle, AtlasSettings, Lang, PageId } from '../types';
import { useI18n } from '../i18n';
import { HistoryAndUndoPage } from './HistoryAndUndo';
import { SettingsPage } from './PlanningAndMeta';

export function UndoAndSettingsPage({
  initialTab = 'undo',
  bundle,
  favorites,
  onToggleFavorite,
  onNavigate,
  onInspectPath,
  onRequestRecycle,
  lang,
  onSetLang,
  onTriggerRescan,
  scanStatus,
  settings,
  onSaveSettings,
  onUnignoreDuplicate,
  onRestored,
  onToast,
}: {
  initialTab?: 'undo' | 'settings';
  bundle: AtlasBundle;
  favorites: string[];
  onToggleFavorite: (p: string) => void;
  onNavigate: (p: PageId) => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
  lang: Lang;
  onSetLang: (l: Lang) => void;
  onTriggerRescan: (cat: string) => void;
  scanStatus: any;
  settings: AtlasSettings;
  onSaveSettings: (next: AtlasSettings) => Promise<void>;
  onUnignoreDuplicate: (hash: string) => Promise<void>;
  onRestored: () => void;
  onToast: (msg: string) => void;
}) {
  const { t } = useI18n();
  const [tab, setTab] = useState<'undo' | 'settings'>(initialTab);

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab]);

  return (
    <div className="space-y-4">
      <div role="tablist" aria-label={t('mode.navUndoSettings')} className="flex flex-wrap gap-2">
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'undo'}
          onClick={() => setTab('undo')}
          className={`inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold cursor-pointer transition ${
            tab === 'undo'
              ? 'bg-blue-600 text-white shadow-xs'
              : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
          }`}
        >
          <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
          {t('nav.undo')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === 'settings'}
          onClick={() => setTab('settings')}
          className={`inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold cursor-pointer transition ${
            tab === 'settings'
              ? 'bg-blue-600 text-white shadow-xs'
              : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'
          }`}
        >
          <Settings className="h-3.5 w-3.5" aria-hidden="true" />
          {t('nav.settings')}
        </button>
      </div>

      {tab === 'undo' ? (
        <HistoryAndUndoPage onRestored={onRestored} onToast={onToast} />
      ) : (
        <SettingsPage
          bundle={bundle}
          favorites={favorites}
          onToggleFavorite={onToggleFavorite}
          onNavigate={onNavigate}
          onInspectPath={onInspectPath}
          onRequestRecycle={onRequestRecycle}
          lang={lang}
          onSetLang={onSetLang}
          onTriggerRescan={onTriggerRescan}
          scanStatus={scanStatus}
          settings={settings}
          onSaveSettings={onSaveSettings}
          onUnignoreDuplicate={onUnignoreDuplicate}
          onToast={onToast}
        />
      )}
    </div>
  );
}
