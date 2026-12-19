import { Transition } from './Transition';
import React, { useEffect, useRef, useState } from 'react';
import {
  X, FolderOpen, Copy, Check, Trash2, AlertTriangle, CheckCircle2,
  Folder, File, ArrowUp, RefreshCw, ShieldAlert,
} from 'lucide-react';
import { apiFetch } from '../api';
import { CleanupPlan, copyToClipboard, fmtGB, fmtTime, isEligibleRecycleItem, openLocalFolder, parseCleanupPlan, readActionCounts } from '../types';
import { useI18n } from '../i18n';

const FOCUSABLE_SELECTOR = [
  'a[href]',
  'button:not([disabled])',
  'input:not([disabled])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[tabindex]:not([tabindex="-1"])',
].join(', ');

/**
 * Traps Tab/Shift+Tab keyboard focus inside an open modal/drawer, closes on Escape,
 * and restores focus to the triggering element on close (#37).
 */
export function useModalFocusTrap(
  active: boolean,
  containerRef: React.RefObject<HTMLElement | null>,
  onEscape?: () => void
) {
  const escape = useRef(onEscape);
  escape.current = onEscape;
  useEffect(() => {
    const container = containerRef.current;
    if (!active || !container) return;
    const trigger = document.activeElement as HTMLElement | null;
    const controls = () => Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR))
      .filter(el => !el.matches(':disabled') && !el.closest('[hidden], [inert], [aria-hidden="true"]') &&
        getComputedStyle(el).display !== 'none' && getComputedStyle(el).visibility !== 'hidden');

    (controls()[0] ?? container).focus({ preventScroll: true });
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || !['Tab', 'Escape'].includes(event.key)) return;
      // A confirmation can open above a path inspector. Only the top layer handles keys.
      const top = Array.from(document.querySelectorAll('[aria-modal="true"]')).filter(el => !el.closest('[inert]')).at(-1);
      if (top && !top.contains(container)) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        escape.current?.();
        return;
      }
      const list = controls();
      const first = list[0];
      const last = list[list.length - 1];
      if (!first || !list.includes(document.activeElement as HTMLElement) ||
          document.activeElement === (event.shiftKey ? first : last)) {
        event.preventDefault();
        ((event.shiftKey ? last : first) ?? container).focus();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      const restore = () => {
        if (document.activeElement !== document.body && !container.contains(document.activeElement)) return;
        if (trigger?.isConnected && !trigger.closest('[inert]') && trigger !== document.body &&
            getComputedStyle(trigger).visibility !== 'hidden') {
          trigger.focus({ preventScroll: true });
        } else if (!document.querySelector('[aria-modal="true"]')) {
          document.getElementById('main-content')?.focus({ preventScroll: true });
        }
      };
      // Allow the shell to remove inert before restoring a trigger behind the overlay.
      if (trigger?.closest('[inert]')) queueMicrotask(restore);
      else restore();
    };
  }, [active, containerRef]);
}

export function InspectorDrawer({
  path,
  onClose,
  onInspectPath,
  onRequestRecycle,
  suspended,
}: {
  path: string | null;
  onClose: () => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
  suspended?: boolean;
}) {
  const { t } = useI18n();
  const [info, setInfo] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [copied, setCopied] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const dialogRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    setInfo(null);
    setCopied(false);
    setActionError(null);
    if (!path) return;
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    void (async () => {
      try {
        const response = await apiFetch('/api/inspect-path', {
          method: 'POST', signal,
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ path }),
        });
        const data = await response.json();
        if (!response.ok || !data || typeof data.exists !== 'boolean') throw new Error();
        if (!signal.aborted) setInfo(data);
      } catch {
        if (!signal.aborted) setInfo({ path, exists: false, error: true });
      } finally {
        if (!signal.aborted) setLoading(false);
      }
    })();
    return () => controller.abort();
  }, [path, reload]);

  useModalFocusTrap(!!path, dialogRef, onClose);
  useEffect(() => {
    if (dialogRef.current) dialogRef.current.inert = !!suspended;
  }, [suspended, path]);

  return (
    <Transition show={!!path} duration="--panel-close-dur">
      {state => (
        <div
          className={'atlas-scrim fixed inset-0 z-50 flex justify-end bg-slate-900/20 backdrop-blur-[1px] ' + state}
          onClick={onClose}
          role="dialog"
          aria-modal="true"
          aria-labelledby="inspector-drawer-title"
        >
          <div
            ref={dialogRef}
            tabIndex={-1}
            className="atlas-drawer w-full max-w-lg bg-white h-full shadow-2xl border-s border-slate-200 flex flex-col overflow-hidden"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between px-5 py-4 border-b border-slate-100 bg-[#FAF9F6]">
              <div className="min-w-0 pe-3">
                <div id="inspector-drawer-title" className="text-xs font-semibold text-blue-600 uppercase tracking-wider">{t('modal.inspectorTitle')}</div>
                <div className="text-sm font-bold text-slate-900 truncate" dir="ltr">{info?.name || path}</div>
              </div>
              <button
                type="button"
                onClick={onClose}
                aria-label={t('a11y.closeDialog')}
                className="rounded-xl p-1.5 text-slate-500 hover:bg-slate-200/60 hover:text-slate-700 cursor-pointer"
              >
                <X className="h-5 w-5" aria-hidden="true" />
              </button>
            </div>

            <div className="flex-1 overflow-y-auto p-5 space-y-4">
              {loading ? (
                <div role="status" className="flex items-center gap-2 text-xs text-slate-500 py-8 justify-center">
                  <RefreshCw className="h-4 w-4 animate-spin text-blue-600" /> {t('modal.verifyingDisk')}
                </div>
              ) : info ? (
                <>
                  {/* Live Existence Verification */}
                  <div
                    className={`rounded-2xl border p-3.5 flex items-center justify-between gap-2 ${
                      info.exists ? 'border-blue-200 bg-blue-50/50' : 'border-rose-200 bg-rose-50/60'
                    }`}
                  >
                    <div className="flex items-center gap-2 text-xs font-semibold">
                      {info.exists ? (
                        <>
                          <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0" />
                          <span className="text-blue-900">{t('modal.verifiedLive')}</span>
                        </>
                      ) : (
                        <>
                          <AlertTriangle className="h-4 w-4 text-rose-600 shrink-0" />
                          <span className="text-rose-900">{info.error ? t('modal.inspectError') : t('modal.notFound')}</span>
                        </>
                      )}
                    </div>
                    <button
                      onClick={() => setReload(value => value + 1)}
                      className="text-[11px] font-medium text-slate-600 hover:text-blue-600 flex items-center gap-1 cursor-pointer shrink-0"
                    >
                      <RefreshCw className="h-3 w-3" /> {t('modal.recheck')}
                    </button>
                  </div>

                  {/* Path Box */}
                  <div className="rounded-xl bg-slate-50 border border-slate-200/70 p-3">
                    <div className="text-[10px] font-semibold uppercase text-slate-400 mb-1">{t('modal.fullPath')}</div>
                    <div className="font-mono text-[11px] text-slate-800 break-all" dir="ltr">{info.path}</div>
                  </div>

                  {/* Quick Actions */}
                  {info.exists && (
                    <div className="flex flex-wrap gap-2">
                      <button
                        onClick={async () => {
                          const ok = await copyToClipboard(info.path);
                          setCopied(ok);
                          setActionError(ok ? null : t('app.copyFailed'));
                          setTimeout(() => setCopied(false), 1500);
                        }}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                      >
                        {copied ? <Check className="h-3.5 w-3.5 text-blue-600" /> : <Copy className="h-3.5 w-3.5" />}
                        {copied ? t('common.copied') : t('common.copyPath')}
                      </button>
                      <button
                        onClick={async () => setActionError(await openLocalFolder(info.path) ? null : t('app.openFailed'))}
                        className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
                      >
                        <FolderOpen className="h-3.5 w-3.5" /> {t('common.openFolderShort')}
                      </button>
                      {info.parent && (
                        <button
                          onClick={() => onInspectPath(info.parent)}
                          className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                        >
                          <ArrowUp className="h-3.5 w-3.5" /> {t('modal.parentFolder')}
                        </button>
                      )}
                      <button
                        onClick={() => onRequestRecycle([info.path])}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs font-semibold text-rose-700 hover:bg-rose-100 cursor-pointer"
                      >
                        <Trash2 className="h-3.5 w-3.5" /> {t('common.moveToRecycleBin')}
                      </button>
                    </div>
                  )}

                  {actionError && <p role="alert" className="text-sm text-rose-700">{actionError}</p>}

                  {/* Metadata */}
                  {info.exists && (
                    <div className="grid grid-cols-2 gap-3 text-xs">
                      <div className="rounded-xl border border-slate-100 bg-slate-50/50 p-3">
                        <div className="text-[10px] text-slate-400">{t('modal.type')}</div>
                        <div className="font-semibold text-slate-900 mt-0.5">
                          {info.is_dir ? t('common.directoryFolder') : t('common.file')}
                        </div>
                      </div>
                      <div className="rounded-xl border border-slate-100 bg-slate-50/50 p-3">
                        <div className="text-[10px] text-slate-400">{t('modal.directSize')}</div>
                        <div className="font-mono font-semibold text-slate-900 mt-0.5" dir="ltr">
                          {info.is_dir
                            ? t('modal.directItems', { count: info.children?.length || 0 })
                            : (info.size_mb ?? 0) >= 1024
                            ? fmtGB((info.size_mb ?? 0) / 1024)
                            : `${info.size_mb ?? 0} MB`}
                        </div>
                      </div>
                      <div className="rounded-xl border border-slate-100 bg-slate-50/50 p-3">
                        <div className="text-[10px] text-slate-400">{t('common.modified')}</div>
                        <div className="font-medium text-slate-800 mt-0.5" dir="ltr">{fmtTime(info.mtime)}</div>
                      </div>
                      <div className="rounded-xl border border-slate-100 bg-slate-50/50 p-3">
                        <div className="text-[10px] text-slate-400">{t('common.created')}</div>
                        <div className="font-medium text-slate-800 mt-0.5" dir="ltr">{fmtTime(info.ctime)}</div>
                      </div>
                    </div>
                  )}

                  {/* Live Directory Browser inside Drawer */}
                  {info.exists && info.is_dir && info.children?.length > 0 && (
                    <div>
                      <div className="text-xs font-semibold text-slate-700 mb-2">
                        {t('modal.liveDirContents', { count: info.children.length })}
                      </div>
                      <div className="space-y-1.5">
                        {info.children.map((c: any) => (
                          <button
                            key={c.path}
                            onClick={() => onInspectPath(c.path)}
                            className="w-full flex items-center justify-between gap-2 rounded-xl border border-slate-100 bg-white px-3 py-2 text-start text-xs hover:border-blue-200 hover:bg-blue-50/30 transition cursor-pointer"
                          >
                            <div className="flex items-center gap-2 min-w-0">
                              {c.is_dir ? (
                                <Folder className="h-3.5 w-3.5 text-blue-500 shrink-0" />
                              ) : (
                                <File className="h-3.5 w-3.5 text-slate-400 shrink-0" />
                              )}
                              <span className="truncate font-medium text-slate-800" dir="ltr">{c.name}</span>
                            </div>
                            <span className="font-mono text-[11px] text-slate-500 shrink-0">
                              {c.is_dir ? t('modal.folderArrow') : `${((c.size_bytes || 0) / 1048576).toFixed(1)} MB`}
                            </span>
                          </button>
                        ))}
                      </div>
                    </div>
                  )}
                </>
              ) : null}
            </div>
          </div>
        </div>
      )}
    </Transition>
  );
}

export function RecycleConfirmModal({
  paths,
  groupHash,
  duplicateOnly,
  onCancel,
  onDone,
}: {
  paths: string[] | null;
  groupHash?: string | null;
  duplicateOnly?: boolean;
  onCancel: () => void;
  onDone: (result: any) => void;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<any>(null);
  const [preview, setPreview] = useState<{ request: string; plan?: CleanupPlan; error?: string } | null>(null);
  const executing = useRef(false);
  const dialogRef = useRef<HTMLDivElement>(null);
  const request = paths?.length ? JSON.stringify({ paths, group_hash: groupHash, duplicate_only: duplicateOnly }) : '';
  const currentPreview = preview?.request === request ? preview : null;
  const eligibleItems = currentPreview?.plan?.items.filter(isEligibleRecycleItem) ?? [];

  useEffect(() => {
    setResult(null);
    setPreview(null);
    if (!request) return;
    const abort = new AbortController();
    void (async () => {
      try {
        const started = Date.now();
        const response = await apiFetch('/api/recycle/plan', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: request,
          signal: abort.signal,
        });
        const plan = parseCleanupPlan(await response.json(), started);
        const requested = JSON.parse(request).paths as string[];
        if (!response.ok || requested.length !== plan.items.length ||
            plan.items.some((item, i) => item.target !== requested[i].trim())) {
          throw new Error(t('quickClean.changed'));
        }
        if (!abort.signal.aborted) setPreview({ request, plan });
      } catch (error) {
        if (!abort.signal.aborted) setPreview({ request, error: error instanceof Error ? error.message : String(error) });
      }
    })();
    return () => abort.abort();
  }, [request, t]);

  const expiresAt = currentPreview?.plan?.expiresAt;
  useEffect(() => {
    if (!expiresAt || busy || result) return;
    const timer = window.setTimeout(() => setPreview({ request, error: t('quickClean.expired') }),
      Math.max(0, expiresAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [expiresAt, busy, result, request, t]);

  useModalFocusTrap(!!paths && paths.length > 0, dialogRef, () => {
    if (!busy) onCancel();
  });

  const execute = async () => {
    if (!currentPreview?.plan || !eligibleItems.length || executing.current || result) return;
    if (Date.now() >= currentPreview.plan.expiresAt) {
      setPreview({ request, error: t('quickClean.expired') });
      return;
    }
    executing.current = true;
    setBusy(true);
    try {
      const body = {
        confirmed: true,
        plan_id: currentPreview.plan.plan_id,
        item_ids: eligibleItems.map((item) => item.id),
      };

      const r = await apiFetch('/api/recycle', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      });
      const data = await r.json();
      const counts = readActionCounts(data, eligibleItems.length);
      if (!r.ok || !counts) throw new Error(data?.error || t('quickClean.uncertain'));
      setResult({ ...data, ...counts });
      if (counts.succeeded > 0) onDone(data);
    } catch (e: any) {
      setResult({ error: [e.message || t('quickClean.uncertain'), t('quickClean.checkHistory')].join(' ') });
    } finally {
      executing.current = false;
      setBusy(false);
    }
  };

  const failedEntries: { path: string; reason: string }[] = result
    ? [
        ...((result.results || [])
          .filter((r: any) => !r.ok)
          .map((r: any) => ({ path: r.path, reason: r.error || 'Blocked' }))),
        ...((result.logs || [])
          .filter((l: any) => !l.ok)
          .map((l: any) => ({ path: l.target, reason: l.message || 'Blocked' }))),
      ]
    : [];

  return (
    <Transition show={!!request} duration="--modal-close-dur">
      {state => (
        <div
          className={'atlas-scrim fixed inset-0 z-50 flex items-center justify-center bg-slate-900/30 backdrop-blur-[2px] p-4 ' + state}
          role="dialog"
          aria-modal="true"
          aria-labelledby="recycle-modal-title"
        >
          <div ref={dialogRef} tabIndex={-1} className={'t-modal w-full max-w-lg max-h-[calc(100dvh-2rem)] overflow-y-auto rounded-2xl bg-white border border-slate-200 shadow-2xl p-4 sm:p-6 space-y-4 ' + state}>
            <div className="flex items-start gap-3">
              <div className="rounded-xl bg-rose-50 p-2.5 text-rose-600 shrink-0">
                <ShieldAlert className="h-5 w-5" aria-hidden="true" />
              </div>
              <div>
                <h3 id="recycle-modal-title" className="text-base font-bold text-slate-900">{t('modal.recycleTitle')}</h3>
                <p className="mt-1 text-xs text-slate-600">{t('modal.recycleSubtitle')}</p>
              </div>
            </div>

            <div className="max-h-48 overflow-y-auto rounded-xl border border-slate-100 bg-slate-50 p-3 space-y-1">
              {currentPreview?.plan?.items.map((item) => (
                <div key={item.id} className="font-mono text-[11px] text-slate-700 break-all" dir="ltr">
                  {item.target}
                  {!isEligibleRecycleItem(item) && <span className="text-rose-700"> · {item.blocked_reason || t('modal.notFound')}</span>}
                </div>
              ))}
              {!currentPreview && <div role="status">{t('quickClean.planning')}</div>}
              {currentPreview?.error && <div role="alert" className="text-rose-700">{currentPreview.error}</div>}
            </div>

            {currentPreview?.plan && !eligibleItems.length && (
              <p role="status" className="text-sm font-semibold text-slate-700">{t('quickClean.heroHeadlineClean')}</p>
            )}
            {result && (
              <div role={result.error || result.failed ? "alert" : "status"} className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-sm text-blue-900 space-y-1.5 break-words">
                {result.error ? (
                  <div className="text-rose-700 font-semibold">{result.error}</div>
                ) : (
                  <>
                    <div>
                      {t('quickClean.result', { moved: result.succeeded, count: eligibleItems.length })}
                      {result.failed > 0 && (
                        <span className="text-rose-700 ms-1">{t('modal.recycleFailed', { failed: result.failed })}</span>
                      )}
                    </div>
                    <div className="font-mono text-[11px] font-semibold text-blue-800">
                      {t('modal.recycleEstimatedMeasured', {
                        estimated: result.freed_mb ?? '—',
                        measured: result.measured_freed_mb ?? '—',
                      })}
                    </div>
                  </>
                )}
                {failedEntries.length > 0 && (
                  <div className="pt-1.5 border-t border-blue-200/60 space-y-1">
                    <div className="font-semibold text-rose-800">{t('modal.blockedItemsTitle')}</div>
                    {failedEntries.slice(0, 10).map((f, i) => (
                      <div key={i} className="text-[11px] text-rose-700 break-all">
                        <span className="font-mono" dir="ltr">{f.path}</span> — {f.reason}
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}

            <div className="flex flex-wrap justify-end gap-2 pt-2">
              <button
                type="button"
                disabled={busy}
                onClick={onCancel}
                className="rounded-xl border border-slate-200 bg-white px-4 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                {result || !eligibleItems.length ? t('common.close') : t('common.cancel')}
              </button>
              {!result && eligibleItems.length > 0 && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={execute}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 disabled:opacity-60 cursor-pointer"
                >
                  <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />{' '}
                  {busy ? t('modal.moving') : t('modal.moveItemsBtn', { count: eligibleItems.length })}
                </button>
              )}
            </div>
          </div>
        </div>
      )}
    </Transition>
  );
}
