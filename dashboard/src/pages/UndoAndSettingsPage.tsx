import { ViewTabs } from '../components/ViewTabs';
import React, { useEffect, useState } from 'react';
import { RotateCcw, Settings } from 'lucide-react';
import { CommonProps } from '../types';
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
  onSettingsImported,
  onUnignoreDuplicate,
  onRestored,
  onToast,
}: CommonProps & {
  initialTab?: 'undo' | 'settings';
  onRestored: () => void;
}) {
  const { t } = useI18n();
  const [tab, setTab] = useState<'undo' | 'settings'>(initialTab);

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab]);

  return (
    <div className="space-y-4">
      <ViewTabs label={t('mode.navUndoSettings')} value={tab} onChange={setTab} items={[
        { id: 'undo', label: t('nav.undo'), icon: RotateCcw },
        { id: 'settings', label: t('nav.settings'), icon: Settings },
      ]}>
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
            onSettingsImported={onSettingsImported}
            onUnignoreDuplicate={onUnignoreDuplicate}
            onToast={onToast}
          />
        )}
      </ViewTabs>
    </div>
  );
}
