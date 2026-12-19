import { useEffect, useRef, useState } from 'react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';

export function usePathVerification(dataset: unknown) {
  const { t } = useI18n();
  const [liveExists, setLiveExists] = useState<Record<string, boolean>>({});
  const [verifying, setVerifying] = useState(false);
  const [failed, setFailed] = useState(false);
  const pending = useRef<AbortController | null>(null);

  useEffect(() => {
    setLiveExists({});
    setVerifying(false);
    setFailed(false);
    return () => pending.current?.abort();
  }, [dataset]);

  async function verify(paths: string[]) {
    pending.current?.abort();
    const controller = new AbortController();
    pending.current = controller;
    const { signal } = controller;
    setVerifying(true);
    setFailed(false);
    try {
      // The local API checks at most 200 paths per request. Publish one consistent result.
      const unique = Array.from(new Set(paths));
      const checked: Record<string, boolean> = {};
      for (let offset = 0; offset < unique.length; offset += 200) {
        const batch = unique.slice(offset, offset + 200);
        const response = await apiFetch('/api/verify-paths', {
          method: 'POST', signal,
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ paths: batch }),
        });
        const data = await response.json();
        if (signal.aborted) return;
        if (!response.ok || batch.some(path => typeof data?.exists?.[path] !== 'boolean')) throw new Error();
        for (const path of batch) checked[path] = data.exists[path];
      }
      setLiveExists(checked);
    } catch {
      if (!signal.aborted) setFailed(true);
    } finally {
      if (!signal.aborted) setVerifying(false);
    }
  }

  const values = Object.values(liveExists);
  const message = verifying ? t('modal.verifyingDisk') : failed ? t('files.verifyFailed') :
    values.length ? t('files.verified', { count: values.length, missing: values.filter(v => !v).length }) : '';
  return { liveExists, verifying, verify, message, failed };
}
