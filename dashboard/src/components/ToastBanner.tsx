import React from 'react';
import { Transition } from './Transition';
import { AlertCircle, CheckCircle2, Info, X } from 'lucide-react';
import { useI18n } from '../i18n';

export function ToastBanner({ message, tone = 'info', onDismiss }: {
  message: string | null;
  tone?: 'info' | 'success' | 'error';
  onDismiss: () => void;
}) {
  const { t } = useI18n();
  const Icon = tone === 'error' ? AlertCircle : tone === 'success' ? CheckCircle2 : Info;

  return (
    <Transition show={!!message} duration="--toast-close">
      {state => (
        <div
          key={message}
          role={tone === 'error' ? 'alert' : 'status'}
          className={'t-toast atlas-toast notice ' + state + ' ' + (tone === 'error' ? 'warning' : tone)}
        >
          <Icon aria-hidden="true" />
          <span>{message}</span>
          <button type="button" className="grid place-items-center size-9 rounded-lg hover:bg-black/5"
            onClick={onDismiss} aria-label={t('common.close')}>
            <X className="size-4" aria-hidden="true" />
          </button>
        </div>
      )}
    </Transition>
  );
}
