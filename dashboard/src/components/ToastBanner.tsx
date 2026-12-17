import React from 'react';
import { AnimatePresence, m } from 'framer-motion';
import { CheckCircle2 } from 'lucide-react';

export function ToastBanner({ message }: { message: string | null }) {
  return (
    <AnimatePresence>
      {message && (
        <m.div
          role="status"
          aria-live="polite"
          initial={{ opacity: 0, y: -14, scale: 0.96 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={{ opacity: 0, y: -10, scale: 0.96 }}
          transition={{ duration: 0.16 }}
          className="fixed top-4 end-5 z-[60] flex items-center gap-2 rounded-2xl border border-blue-200/80 bg-white/95 backdrop-blur px-4 py-2.5 text-xs font-semibold text-slate-800 shadow-lg"
        >
          <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
          <span>{message}</span>
        </m.div>
      )}
    </AnimatePresence>
  );
}
