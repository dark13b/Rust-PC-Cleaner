import React from 'react';
import { Transition } from './Transition';
import { AlertCircle, AlertTriangle, CheckCircle2, Info, X } from 'lucide-react';
import type { ToastVariant } from '../types';
import { useI18n } from '../i18n';

export function ToastBanner({ message, variant = 'success', onDismiss }: {
  message: string | null;
  variant?: ToastVariant;
  onDismiss?: () => void;
}) {
  const { t } = useI18n();
  const Icon = variant === 'error' ? AlertCircle : variant === 'warning' ? AlertTriangle : variant === 'success' ? CheckCircle2 : Info;

  return (
    <Transition show={!!message} duration="--toast-close">
      {state => (
        <div
          key={message}
          role={variant === 'error' ? 'alert' : 'status'}
          aria-live={variant === 'error' ? 'assertive' : 'polite'}
          data-toast-variant={variant}
          className={'t-toast atlas-toast notice ' + state + ' ' + variant}
        >
          <Icon aria-hidden="true" />
          <span>{message}</span>
          {onDismiss && <button type="button" className="grid place-items-center size-9 rounded-lg hover:bg-black/5"
            onClick={onDismiss} aria-label={t('common.close')}>
            <X className="size-4" aria-hidden="true" />
          </button>}
        </div>
      )}
    </Transition>
  );
}
