import React from 'react';
import { AnimatePresence, m } from 'framer-motion';
import { AlertCircle, AlertTriangle, CheckCircle2 } from 'lucide-react';
import type { ToastVariant } from '../types';

export function ToastBanner({
  message,
  variant = 'success',
}: {
  message: string | null;
  variant?: ToastVariant;
}) {
  const isError = variant === 'error';
  const isWarning = variant === 'warning';

  const containerStyle = isError
    ? 'border-rose-300 bg-rose-50/95 text-rose-900'
    : isWarning
    ? 'border-amber-300 bg-amber-50/95 text-amber-950'
    : 'border-blue-200/80 bg-white/95 text-slate-800';

  return (
    <AnimatePresence>
      {message && (
        <m.div
          role={isError ? 'alert' : 'status'}
          aria-live={isError ? 'assertive' : 'polite'}
          data-toast-variant={variant}
          initial={{ opacity: 0, y: -14, scale: 0.96 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={{ opacity: 0, y: -10, scale: 0.96 }}
          transition={{ duration: 0.16 }}
          className={`fixed top-4 end-5 z-[60] flex items-center gap-2 rounded-2xl border backdrop-blur px-4 py-2.5 text-xs font-semibold shadow-lg ${containerStyle}`}
        >
          {isError ? (
            <AlertCircle className="h-4 w-4 text-rose-600 shrink-0" aria-hidden="true" />
          ) : isWarning ? (
            <AlertTriangle className="h-4 w-4 text-amber-600 shrink-0" aria-hidden="true" />
          ) : (
            <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
          )}
          <span>{message}</span>
        </m.div>
      )}
    </AnimatePresence>
  );
}
