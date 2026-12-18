import React, { useEffect, useRef, useState } from 'react';
import {
  X, FolderOpen, Copy, Check, Trash2, AlertTriangle, CheckCircle2,
  Folder, File, ArrowUp, RefreshCw, ShieldAlert,
} from 'lucide-react';
import { apiFetch } from '../api';
import { CleanupPlan, copyToClipboard, fmtGB, fmtTime, isEligibleRecycleItem, openLocalFolder, parseCleanupPlan } from '../types';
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
  const onEscapeRef = useRef(onEscape);
  onEscapeRef.current = onEscape;

  useEffect(() => {
    if (!active) return;
    const previousFocus = document.activeElement as HTMLElement | null;
    const container = containerRef.current;

    const focusables = () =>
      container
        ? Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
            (el) => !el.hasAttribute('disabled') && el.getAttribute('aria-hidden') !== 'true'
          )
        : [];

    // Move focus into the dialog on open
    const initial = focusables();
    if (initial.length > 0) {
      initial[0].focus();
    } else if (container) {
      container.focus();
    }

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        onEscapeRef.current?.();
        return;
      }
      if (e.key !== 'Tab') return;
      const list = focusables();
      if (list.length === 0) {
        e.preventDefault();
        return;
      }
      const first = list[0];
      const last = list[list.length - 1];
      if (e.shiftKey) {
        if (document.activeElement === first || !container?.contains(document.activeElement)) {
          e.preventDefault();
          last.focus();
        }
      } else {
        if (document.activeElement === last || !container?.contains(document.activeElement)) {
          e.preventDefault();
          first.focus();
        }
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      if (previousFocus && typeof previousFocus.focus === 'function' && previousFocus.isConnected) {
        previousFocus.focus();
      }
    };
  }, [active, containerRef]);
}

export function InspectorDrawer({
  path,
  onClose,
  onInspectPath,
  onRequestRecycle,
}: {
  path: string | null;
  onClose: () => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
}) {
  const { t } = useI18n();
  const [info, setInfo] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [copied, setCopied] = useState(false);
  const dialogRef = useRef<HTMLDivElement>(null);
  const abortRef = useRef<AbortController | null>(null);
  const seqRef = useRef(0);

  const load = async (target: string) => {
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    const seq = ++seqRef.current;
    setLoading(true);
    setInfo(null);
    try {
      const r = await apiFetch('/api/inspect-path', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: target }),
        signal: controller.signal,
      });
      const data = await r.json();
      if (!controller.signal.aborted && seq === seqRef.current) {
        setInfo(data);
      }
    } catch (e: any) {
      if (!controller.signal.aborted && seq === seqRef.current && e?.name !== 'AbortError') {
        setInfo({ path: target, exists: false, error: t('modal.inspectError') });
      }
    } finally {
      if (seq === seqRef.current) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    if (path) {
      void load(path);
    } else {
      abortRef.current?.abort();
      setInfo(null);
    }
    return () => {
      abortRef.current?.abort();
    };
  }, [path]);

  useModalFocusTrap(!!path, dialogRef, onClose);

  if (!path) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex justify-end bg-slate-900/20 backdrop-blur-[1px]"
      onClick={onClose}
      role="dialog"
      aria-modal="true"
      aria-labelledby="inspector-drawer-title"
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        className="w-full max-w-lg bg-white h-full shadow-2xl border-s border-slate-200 flex flex-col overflow-hidden"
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
            <div className="flex items-center gap-2 text-xs text-slate-500 py-8 justify-center">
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
                      <span className="text-rose-900">{t('modal.notFound')}</span>
                    </>
                  )}
                </div>
                <button
                  onClick={() => load(path)}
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
                      await copyToClipboard(info.path);
                      setCopied(true);
                      setTimeout(() => setCopied(false), 1500);
                    }}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {copied ? <Check className="h-3.5 w-3.5 text-blue-600" /> : <Copy className="h-3.5 w-3.5" />}
                    {copied ? t('common.copied') : t('common.copyPath')}
                  </button>
                  <button
                    onClick={() => openLocalFolder(info.path)}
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
        const response = await apiFetch('/api/recycle/plan', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: request,
          signal: abort.signal,
        });
        const raw = await response.json().catch(() => null);
        if (!response.ok) {
          const msg = raw && typeof raw === 'object' && typeof (raw as any).error === 'string'
            ? (raw as any).error
            : `${t('prompt.execError')} (HTTP ${response.status})`;
          throw new Error(msg);
        }
        const plan = parseCleanupPlan(raw);
        if (!abort.signal.aborted) setPreview({ request, plan });
      } catch (error) {
        if (!abort.signal.aborted) setPreview({ request, error: error instanceof Error ? error.message : String(error) });
      }
    })();
    return () => abort.abort();
  }, [request, t]);

  useModalFocusTrap(!!paths && paths.length > 0, dialogRef, () => {
    if (!busy) onCancel();
  });

  if (!paths || paths.length === 0) return null;

  const execute = async () => {
    if (!currentPreview?.plan || !eligibleItems.length || executing.current) return;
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
      setResult(data);
      if (r.ok && !data.error) onDone(data);
    } catch (e: any) {
      setResult({ error: e.message || t('prompt.execError') });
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
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/30 backdrop-blur-[2px] p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="recycle-modal-title"
    >
      <div ref={dialogRef} tabIndex={-1} className="w-full max-w-lg rounded-2xl bg-white border border-slate-200 shadow-2xl p-6 space-y-4">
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
              {!isEligibleRecycleItem(item) && <span className="text-rose-700"> · {item.blocked_reason || t('modal.unavailable')}</span>}
            </div>
          ))}
          {!currentPreview && <div role="status">{t('modal.preparingPreview')}</div>}
          {currentPreview?.error && <div role="alert" className="text-rose-700">{currentPreview.error}</div>}
        </div>

        {result && (
          <div role="status" aria-live="polite" className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-xs text-blue-900 space-y-1.5">
            {result.error ? (
              <div className="text-rose-700 font-semibold">{result.error}</div>
            ) : (
              <>
                <div>
                  {t('modal.recycleMoved', { moved: result.moved_count || 0, freed: result.freed_mb || 0 })}
                  {result.failed_count > 0 && (
                    <span className="text-rose-700 ms-1">{t('modal.recycleFailed', { failed: result.failed_count })}</span>
                  )}
                </div>
                <div className="font-mono text-[11px] font-semibold text-blue-800">
                  {t('modal.recycleEstimatedMeasured', {
                    estimated: result.freed_mb ?? 0,
                    measured: result.measured_freed_mb ?? 0,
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

        <div className="flex justify-end gap-2 pt-2">
          <button
            type="button"
            onClick={onCancel}
            className="rounded-xl border border-slate-200 bg-white px-4 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            {result ? t('common.close') : t('common.cancel')}
          </button>
          {!result && (
            <button
              type="button"
              disabled={busy || eligibleItems.length === 0}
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
  );
}
