import { ViewTabs } from '../components/ViewTabs';
import React, { useEffect, useState } from 'react';
import { RotateCcw, Settings } from 'lucide-react';
import { CommonProps } from '../types';
import { useI18n } from '../i18n';
import { HistoryAndUndoPage } from './HistoryAndUndo';
import { SettingsPage } from './PlanningAndMeta';

type UndoSettingsTab = 'undo' | 'settings';

function readUrlTab(fallback: UndoSettingsTab): UndoSettingsTab {
  if (typeof window === 'undefined') return fallback;
  const raw = new URLSearchParams(window.location.search).get('tab');
  if (raw === 'undo' || raw === 'settings') return raw;
  return fallback;
}

function writeUrlTab(next: UndoSettingsTab) {
  if (typeof window === 'undefined') return;
  const params = new URLSearchParams(window.location.search);
  params.set('tab', next);
  if (next === 'settings') {
    params.delete('sub');
  }
  const qs = params.toString();
  window.history.replaceState(null, '', `${window.location.pathname}${qs ? `?${qs}` : ''}${window.location.hash}`);
}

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
  onSettingsImported,
  onUnignoreDuplicate,
  onRestored,
  onToast,
}: CommonProps & {
  initialTab?: 'undo' | 'settings';
  onRestored: () => void;
}) {
  const { t } = useI18n();
  const [tab, setTab] = useState<UndoSettingsTab>(() => readUrlTab(initialTab));

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab]);

  const handleTabChange = (next: UndoSettingsTab) => {
    setTab(next);
    writeUrlTab(next);
  };

  return (
    <div className="space-y-4">
      <ViewTabs
        label={t('mode.navUndoSettings')}
        value={tab}
        onChange={handleTabChange}
        items={[
          { id: 'undo', label: t('nav.undo'), icon: RotateCcw },
          { id: 'settings', label: t('nav.settings'), icon: Settings },
        ]}
      >
        {tab === 'undo' ? (
          <HistoryAndUndoPage onRestored={onRestored} onToast={onToast} onNavigate={onNavigate} />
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
            onSettingsImported={onSettingsImported}
            onUnignoreDuplicate={onUnignoreDuplicate}
            onToast={onToast}
          />
        )}
      </ViewTabs>
    </div>
  );
}
