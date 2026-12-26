import { Transition } from './Transition';
import React, { useEffect, useRef, useState } from 'react';
import {
  X, FolderOpen, Copy, Check, Trash2, AlertTriangle, CheckCircle2,
  Folder, File, ArrowUp, RefreshCw, ShieldAlert, ShieldCheck,
} from 'lucide-react';
import { apiFetch } from '../api';
import {
  CleanupPlan, SafetyExplainResponse, copyToClipboard, fmtGB, fmtTime,
  isEligibleRecycleItem, openLocalFolder, parseCleanupPlan, readActionCounts,
} from '../types';
import { type TranslationKey, useI18n } from '../i18n';
import { ARCHIVE_EXT_RE, ArchivePeekSection } from './Phase3ScanPanels';
import { CheckmarkDraw, IconSwap, StackedChips } from './UxPrimitives';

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
            className="atlas-drawer w-full max-w-lg bg-white h-full shadow-xl border-s border-[#E6E4DF] flex flex-col overflow-hidden"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between px-5 py-3.5 border-b border-[#E6E4DF] bg-[#FAF9F6]">
              <div className="min-w-0 pe-3">
                <div id="inspector-drawer-title" className="text-xs font-medium text-slate-600">{t('modal.inspectorTitle')}</div>
                <div className="text-sm font-semibold text-slate-900 truncate" dir="ltr">{info?.name || path}</div>
              </div>
              <button
                type="button"
                onClick={onClose}
                aria-label={t('a11y.closeDialog')}
                className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-200/60 hover:text-slate-700 cursor-pointer"
              >
                <X className="h-5 w-5" aria-hidden="true" />
              </button>
            </div>

            <div className="atlas-scroll-pane flex-1 overflow-y-auto p-5 space-y-4">
              {loading ? (
                <div role="status" className="flex items-center gap-2 text-xs text-slate-500 py-8 justify-center">
                  <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" /> {t('modal.verifyingDisk')}
                </div>
              ) : info ? (
                <>
                  {/* Live Existence Verification */}
                  <div
                    className={`rounded-lg px-3 py-2.5 flex items-center justify-between gap-2 ${
                      info.exists ? 'bg-blue-50/60' : 'bg-rose-50/70'
                    }`}
                  >
                    <div className="flex items-center gap-2 text-xs font-semibold">
                      {info.exists ? (
                        <>
                          <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
                          <span className="text-blue-900">{t('modal.verifiedLive')}</span>
                        </>
                      ) : (
                        <>
                          <AlertTriangle className="h-4 w-4 text-rose-600 shrink-0" aria-hidden="true" />
                          <span className="text-rose-900">{info.error ? t('modal.inspectError') : t('modal.notFound')}</span>
                        </>
                      )}
                    </div>
                    <button
                      type="button"
                      onClick={() => setReload(value => value + 1)}
                      className="text-[11px] font-medium text-slate-600 hover:text-blue-600 flex items-center gap-1 cursor-pointer shrink-0"
                    >
                      <RefreshCw className="h-3 w-3" aria-hidden="true" /> {t('modal.recheck')}
                    </button>
                  </div>

                  {/* Path Box */}
                  <div className="border-b border-[#E6E4DF] pb-3">
                    <div className="text-xs font-medium text-slate-500 mb-1">{t('modal.fullPath')}</div>
                    <div className="font-mono text-[11px] text-slate-800 break-all" dir="ltr">{info.path}</div>
                  </div>

                  {/* File-Lock Inspector (#139) + #15 Stacked chip fan-out */}
                  {Array.isArray(info.locked_by) && info.locked_by.length > 0 && (
                    <div role="alert" className="rounded-xl border border-amber-300 bg-amber-50 p-3 space-y-2 text-xs text-amber-950">
                      <StackedChips
                        chips={info.locked_by.map((proc: { pid: number; app_name: string }, idx: number) => ({
                          id: `${proc.pid}-${idx}`,
                          label: `${proc.app_name} (${proc.pid})`,
                          title: t('modal.lockedByLabel', { app: proc.app_name, pid: proc.pid }),
                          tone: 'amber' as const,
                        }))}
                      />
                      <div className="sr-only">
                        {info.locked_by.map((proc: { pid: number; app_name: string }, idx: number) => (
                          <span key={`${proc.pid}-${idx}`}>
                            {t('modal.lockedByLabel', { app: proc.app_name, pid: proc.pid })}
                          </span>
                        ))}
                      </div>
                    </div>
                  )}

                  {/* #111 Archive Peek (Zero-Extract) */}
                  {info.exists && !info.is_dir && ARCHIVE_EXT_RE.test(String(info.path || path)) && (
                    <ArchivePeekSection path={info.path || path} />
                  )}

                  {/* Quick Actions */}
                  {info.exists && (
                    <div className="flex flex-wrap gap-2">
                      <button
                        type="button"
                        onClick={async () => {
                          const ok = await copyToClipboard(info.path);
                          setCopied(ok);
                          setActionError(ok ? null : t('app.copyFailed'));
                          setTimeout(() => setCopied(false), 1500);
                        }}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                      >
                        <IconSwap activeKey={copied}>
                          {copied ? <Check className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" /> : <Copy className="h-3.5 w-3.5" aria-hidden="true" />}
                        </IconSwap>
                        {copied ? t('common.copied') : t('common.copyPath')}
                      </button>
                      <button
                        type="button"
                        onClick={async () => setActionError(await openLocalFolder(info.path) ? null : t('app.openFailed'))}
                        className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
                      >
                        <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" /> {t('common.openFolderShort')}
                      </button>
                      {info.parent && (
                        <button
                          type="button"
                          onClick={() => onInspectPath(info.parent)}
                          className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                        >
                          <ArrowUp className="h-3.5 w-3.5" aria-hidden="true" /> {t('modal.parentFolder')}
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() => onRequestRecycle([info.path])}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs font-semibold text-rose-700 hover:bg-rose-100 cursor-pointer"
                      >
                        <Trash2 className="h-3.5 w-3.5" aria-hidden="true" /> {t('common.moveToRecycleBin')}
                      </button>
                    </div>
                  )}

                  {actionError && <p role="alert" className="text-sm text-rose-700">{actionError}</p>}

                  {/* Metadata */}
                  {info.exists && (
                    <div className="grid grid-cols-2 gap-x-4 gap-y-3 border-y border-[#E6E4DF] py-3 text-xs">
                      <div>
                        <div className="text-[11px] text-slate-500">{t('modal.type')}</div>
                        <div className="font-medium text-slate-900 mt-0.5">
                          {info.is_dir ? t('common.directoryFolder') : t('common.file')}
                        </div>
                      </div>
                      <div>
                        <div className="text-[11px] text-slate-500">{t('modal.directSize')}</div>
                        <div className="font-mono font-medium text-slate-900 mt-0.5" dir="ltr">
                          {info.is_dir
                            ? t('modal.directItems', { count: info.children?.length || 0 })
                            : (info.size_mb ?? 0) >= 1024
                            ? fmtGB((info.size_mb ?? 0) / 1024)
                            : `${info.size_mb ?? 0} MB`}
                        </div>
                      </div>
                      <div>
                        <div className="text-[11px] text-slate-500">{t('common.modified')}</div>
                        <div className="font-medium text-slate-800 mt-0.5" dir="ltr">{fmtTime(info.mtime)}</div>
                      </div>
                      <div>
                        <div className="text-[11px] text-slate-500">{t('common.created')}</div>
                        <div className="font-medium text-slate-800 mt-0.5" dir="ltr">{fmtTime(info.ctime)}</div>
                      </div>
                    </div>
                  )}

                  {/* Live Directory Browser inside Drawer */}
                  {info.exists && info.is_dir && info.children?.length > 0 && (
                    <div>
                      <div className="text-xs font-medium text-slate-700 mb-2">
                        {t('modal.liveDirContents', { count: info.children.length })}
                      </div>
                      <div className="divide-y divide-[#E6E4DF]">
                        {info.children.map((c: any) => (
                          <button
                            type="button"
                            key={c.path}
                            onClick={() => onInspectPath(c.path)}
                            className="w-full flex items-center justify-between gap-2 px-2 py-2 text-start text-xs hover:bg-slate-50 transition cursor-pointer"
                          >
                            <div className="flex items-center gap-2 min-w-0">
                              {c.is_dir ? (
                                <Folder className="h-3.5 w-3.5 text-blue-500 shrink-0" aria-hidden="true" />
                              ) : (
                                <File className="h-3.5 w-3.5 text-slate-400 shrink-0" aria-hidden="true" />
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

export interface WhyProtectedTarget {
  path: string;
  block_code?: string | null;
  blocked_reason?: string | null;
  offending_path?: string | null;
  remediation_hint?: string | null;
}

const KNOWN_BLOCK_CODES = new Set<string>([
  'git_metadata_protected',
  'git_dirty_worktree',
  'git_untracked_source',
  'git_status_failed',
  'project_too_recent',
  'protected_descendant',
  'protected_pro_extension',
  'revit_master_protected',
  'virtual_disk_protected',
  'keystore_protected',
  'ai_agent_protected',
  'user_excluded',
  'embedded_reparse_point',
  'reparse_point',
  'protected_system_path',
  'known_folder_root',
  'drive_root',
  'atlas_data_dir',
  'non_fixed_drive',
  'exceeds_recycle_bin_quota',
  'recycle_bin_disabled',
  'recycle_bin_would_evict',
  'recycle_bin_unavailable',
  'dir_walk_cap_exceeded',
  'dir_walk_timeout',
  'invalid_safety_policy',
]);

function WhyProtectedBody({
  target,
  onClose,
  backLabel,
}: {
  target: WhyProtectedTarget;
  onClose: () => void;
  backLabel?: string;
}) {
  const { t } = useI18n();
  const [loading, setLoading] = useState(false);
  const [fetched, setFetched] = useState<SafetyExplainResponse | null>(null);
  const [fetchError, setFetchError] = useState<string | null>(null);
  const [copiedPath, setCopiedPath] = useState<string | null>(null);

  const hasStructured = Boolean(
    target.block_code || target.offending_path || target.remediation_hint
  );

  useEffect(() => {
    setFetched(null);
    setFetchError(null);
    setCopiedPath(null);
    if (!target.path || hasStructured) {
      setLoading(false);
      return;
    }
    const controller = new AbortController();
    setLoading(true);
    void (async () => {
      try {
        const res = await apiFetch('/api/safety/explain', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ path: target.path }),
          signal: controller.signal,
        });
        const data = await res.json().catch(() => null);
        if (!res.ok) {
          throw new Error(
            (data && typeof data.error === 'string' && data.error) || `HTTP ${res.status}`
          );
        }
        if (!controller.signal.aborted && data && typeof data === 'object') {
          setFetched(data as SafetyExplainResponse);
        }
      } catch (err: any) {
        if (!controller.signal.aborted && err?.name !== 'AbortError') {
          setFetchError(err?.message || t('whyProtected.error'));
        }
      } finally {
        if (!controller.signal.aborted) {
          setLoading(false);
        }
      }
    })();
    return () => controller.abort();
  }, [target.path, hasStructured, t]);

  const blockCode = target.block_code ?? fetched?.block_code ?? null;
  const blockedReason = target.blocked_reason ?? fetched?.blocked_reason ?? null;
  const offendingPath = target.offending_path ?? fetched?.offending_path ?? null;
  const remediationHint = target.remediation_hint ?? fetched?.remediation_hint ?? null;
  const notBlocked = fetched && fetched.blocked === false && !blockedReason;

  const ruleTitleKey = (
    blockCode && KNOWN_BLOCK_CODES.has(blockCode)
      ? `whyProtected.code.${blockCode}`
      : 'whyProtected.code.generic'
  ) as TranslationKey;

  const handleCopy = async (val: string) => {
    const ok = await copyToClipboard(val);
    if (ok) {
      setCopiedPath(val);
      setTimeout(() => setCopiedPath((cur) => (cur === val ? null : cur)), 1500);
    }
  };

  return (
    <>
      <div className="flex items-start justify-between gap-3 px-5 py-4 border-b border-[#E6E4DF]">
        <div className="flex items-start gap-2.5 min-w-0">
          <div className="rounded-lg bg-blue-50 p-2 text-blue-700 shrink-0">
            <ShieldCheck className="h-4 w-4" aria-hidden="true" />
          </div>
          <div className="min-w-0">
            <h2 id="why-protected-title" className="text-sm font-semibold text-slate-900">
              {t('whyProtected.title')}
            </h2>
            <p className="text-xs text-slate-600">{t('whyProtected.subtitle')}</p>
          </div>
        </div>
        <button
          type="button"
          onClick={onClose}
          aria-label={t('a11y.closeDialog')}
          className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-800 cursor-pointer shrink-0"
        >
          <X className="h-4 w-4" aria-hidden="true" />
        </button>
      </div>

      <div className="p-5 space-y-3.5 text-xs">
        <div className="border-b border-[#E6E4DF] pb-3">
          <div className="text-xs font-medium text-slate-500 mb-1">
            {t('whyProtected.targetPath')}
          </div>
          <div className="font-mono text-[11px] text-slate-800 break-all" dir="ltr">
            {target.path}
          </div>
        </div>

        {loading ? (
          <div role="status" className="flex items-center gap-2 text-slate-600 py-3">
            <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
            <span>{t('whyProtected.loading')}</span>
          </div>
        ) : fetchError ? (
          <div role="alert" className="rounded-lg bg-rose-50 p-3 text-rose-800">
            {fetchError}
            {blockedReason && <div className="mt-1 text-slate-700">{blockedReason}</div>}
          </div>
        ) : notBlocked ? (
          <div className="rounded-lg bg-blue-50/70 p-3 text-blue-900">
            {t('whyProtected.notBlocked')}
          </div>
        ) : (
          <>
            <div className="space-y-1">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-xs font-medium text-slate-600">
                  {t('whyProtected.ruleLabel')}
                </span>
                {blockCode && (
                  <code className="rounded bg-slate-100 px-1.5 py-0.5 font-mono text-[11px] text-slate-800" dir="ltr">
                    {blockCode}
                  </code>
                )}
              </div>
              <div className="font-semibold text-slate-900">{t(ruleTitleKey)}</div>
              {blockedReason && <p className="text-slate-700 leading-relaxed">{blockedReason}</p>}
            </div>

            {offendingPath && (
              <div className="rounded-lg bg-amber-50/70 p-3 space-y-2">
                <div className="text-xs font-medium text-amber-900">
                  {t('whyProtected.offendingPath')}
                </div>
                <div className="font-mono text-[11px] text-slate-900 break-all" dir="ltr">
                  {offendingPath}
                </div>
                <div className="flex flex-wrap gap-2">
                  <button
                    type="button"
                    onClick={() => handleCopy(offendingPath)}
                    className="inline-flex items-center gap-1 rounded-lg border border-[#E6E4DF] bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    <IconSwap activeKey={copiedPath === offendingPath}>
                      {copiedPath === offendingPath ? (
                        <Check className="h-3 w-3 text-blue-600" aria-hidden="true" />
                      ) : (
                        <Copy className="h-3 w-3" aria-hidden="true" />
                      )}
                    </IconSwap>
                    {copiedPath === offendingPath ? t('common.copied') : t('common.copyPath')}
                  </button>
                  <button
                    type="button"
                    onClick={() => openLocalFolder(offendingPath)}
                    className="inline-flex items-center gap-1 rounded-lg bg-blue-700 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-blue-800 cursor-pointer"
                  >
                    <FolderOpen className="h-3 w-3" aria-hidden="true" />
                    {t('common.openFolderShort')}
                  </button>
                </div>
              </div>
            )}

            {remediationHint && (
              <div className="border-t border-[#E6E4DF] pt-3 space-y-1">
                <div className="text-xs font-medium text-slate-600">
                  {t('whyProtected.remediationLabel')}
                </div>
                <p className="text-slate-700 leading-relaxed">{remediationHint}</p>
              </div>
            )}
          </>
        )}

        <div className="flex justify-end pt-1">
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg border border-[#E6E4DF] bg-white px-4 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            {backLabel || t('common.close')}
          </button>
        </div>
      </div>
    </>
  );
}

export function WhyProtectedModal({
  target,
  onClose,
}: {
  target: WhyProtectedTarget | null;
  onClose: () => void;
}) {
  const dialogRef = useRef<HTMLDivElement>(null);
  useModalFocusTrap(!!target, dialogRef, onClose);

  if (!target) return null;

  return (
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-slate-900/35 backdrop-blur-[2px] p-4"
      onClick={onClose}
      role="dialog"
      aria-modal="true"
      aria-labelledby="why-protected-title"
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-lg rounded-xl border border-[#E6E4DF] bg-white shadow-xl overflow-hidden"
      >
        <WhyProtectedBody target={target} onClose={onClose} />
      </div>
    </div>
  );
}

function RecycleProgress({ planId, total }: { planId: string; total: number }) {
  const { t } = useI18n();
  const [{ checked, processed, failed }, setCounts] = useState({ checked: 0, processed: 0, failed: 0 });

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    let timer: number;
    const poll = async () => {
      try {
        const res = await apiFetch(`/api/operations/${encodeURIComponent(planId)}/progress`,
          { signal, cache: 'no-store' });
        const next = res.ok ? await res.json() : null;
        if (!signal.aborted && next?.total === total &&
            [next.checked, next.processed, next.failed].every(Number.isSafeInteger) &&
            next.failed >= 0 && next.failed <= next.processed &&
            next.processed <= next.checked && next.checked <= total) {
          setCounts(next);
        }
      } catch {
        // Only the original POST determines the outcome. Never repeat it on a polling error.
      }
      if (!signal.aborted) timer = window.setTimeout(poll, 350);
    };
    timer = window.setTimeout(poll, 150);
    return () => { controller.abort(); window.clearTimeout(timer); };
  }, [planId, total]);

  const phase = checked < total ? t('modal.progressChecking', { checked, total })
    : processed === total ? t('modal.progressFinishing') : t('modal.progressMoving');
  const label = t('modal.progressCount', { done: processed, total, left: total - processed });
  return (
    <div className="space-y-2 rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-sm text-blue-900 tabular-nums">
      <div className="flex items-center justify-between gap-2 font-semibold">
        <span>{phase}</span><bdi>{Math.floor(100 * processed / total)}%</bdi>
      </div>
      <progress className="block h-2.5 w-full accent-blue-700" max={total} value={processed}
        aria-label={t('modal.progressMoving')} aria-valuetext={label} />
      <div role="status" aria-atomic="true" className="font-semibold">{label}</div>
      <div className="text-xs">{t('modal.progressResults', { moved: processed - failed, failed })}</div>
    </div>
  );
}

export function RecycleConfirmModal({
  paths,
  groupHash,
  duplicateOnly,
  onCancel,
  onDone,
  onAnnounce,
}: {
  paths: string[] | null;
  groupHash?: string | null;
  duplicateOnly?: boolean;
  onCancel: () => void;
  onDone: (result: any) => void;
  onAnnounce?: (message: string) => void;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<any>(null);
  const [preview, setPreview] = useState<{ request: string; plan?: CleanupPlan; error?: string } | null>(null);
  const [explainTarget, setExplainTarget] = useState<WhyProtectedTarget | null>(null);
  const executing = useRef(false);
  const dialogRef = useRef<HTMLDivElement>(null);
  const request = paths?.length ? JSON.stringify({ paths, group_hash: groupHash, duplicate_only: duplicateOnly }) : '';
  const currentPreview = preview?.request === request ? preview : null;
  const eligibleItems = currentPreview?.plan?.items.filter(isEligibleRecycleItem) ?? [];

  useEffect(() => {
    setResult(null);
    setPreview(null);
    setExplainTarget(null);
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
        const raw = await response.json().catch(() => null);
        if (!response.ok) {
          const msg = raw && typeof raw === 'object' && typeof (raw as any).error === 'string'
            ? (raw as any).error
            : `${t('prompt.execError')} (HTTP ${response.status})`;
          throw new Error(msg);
        }
        const plan = parseCleanupPlan(raw, started);
        const requested = JSON.parse(request).paths as string[];
        if (requested.length !== plan.items.length ||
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
    if (explainTarget) {
      setExplainTarget(null);
      return;
    }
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
      onAnnounce?.(t('a11y.cleanupResultAnnouncement', { moved: counts.succeeded }));
      if (counts.succeeded > 0) onDone(data);
    } catch (e: any) {
      setResult({ error: [e.message || t('quickClean.uncertain'), t('quickClean.checkHistory')].join(' ') });
    } finally {
      executing.current = false;
      setBusy(false);
    }
  };

  const failedEntries: { path: string; reason: string; lockedBy?: { pid: number; app_name: string }[] }[] = result
    ? [
        ...((result.results || [])
          .filter((r: any) => !r.ok)
          .map((r: any) => ({ path: r.path, reason: r.error || 'Blocked', lockedBy: Array.isArray(r.locked_by) ? r.locked_by : undefined }))),
        ...((result.logs || [])
          .filter((l: any) => !l.ok)
          .map((l: any) => ({ path: l.target, reason: l.message || 'Blocked', lockedBy: Array.isArray(l.locked_by) ? l.locked_by : undefined }))),
      ]
    : [];

  return (
    <Transition show={!!request} duration="--modal-close-dur">
      {state => (
        <div
          className={'atlas-scrim fixed inset-0 z-50 flex items-center justify-center bg-slate-900/30 backdrop-blur-[2px] p-4 ' + state}
          role="dialog"
          aria-modal="true"
          aria-labelledby={explainTarget ? 'why-protected-title' : 'recycle-modal-title'}
        >
          <div
            ref={dialogRef}
            tabIndex={-1}
            className={'t-modal w-full max-w-lg max-h-[calc(100dvh-2rem)] overflow-y-auto rounded-xl bg-white border border-[#E6E4DF] shadow-xl ' + (explainTarget ? 'overflow-hidden ' : 'p-4 sm:p-6 space-y-4 ') + state}
          >
            {explainTarget ? (
              <WhyProtectedBody target={explainTarget} onClose={() => setExplainTarget(null)} backLabel={t('common.close')} />
            ) : (
            <>
            <div className="flex items-start gap-3">
              <div className="rounded-lg bg-rose-50 p-2.5 text-rose-600 shrink-0">
                <ShieldAlert className="h-5 w-5" aria-hidden="true" />
              </div>
              <div>
                <h3 id="recycle-modal-title" className="text-base font-semibold text-slate-900">{t('modal.recycleTitle')}</h3>
                <p className="mt-1 text-xs text-slate-600">{t('modal.recycleSubtitle')}</p>
              </div>
            </div>

            <div className="max-h-48 overflow-y-auto border-y border-[#E6E4DF] py-3 space-y-1">
              {currentPreview?.plan?.items.map((item) => (
                <div key={item.id} className="font-mono text-[11px] text-slate-700 break-all" dir="ltr">
                  {item.target}
                  {!isEligibleRecycleItem(item) && (
                    <span className="inline-flex flex-wrap items-center gap-1.5 text-rose-700 ms-1.5" dir="auto">
                      <span>{item.blocked_reason || t('modal.unavailable')}</span>
                      {item.blocked_reason && (
                        <button
                          type="button"
                          onClick={() =>
                            setExplainTarget({
                              path: item.target,
                              block_code: item.block_code,
                              blocked_reason: item.blocked_reason,
                              offending_path: item.offending_path,
                              remediation_hint: item.remediation_hint,
                            })
                          }
                          aria-label={t('whyProtected.buttonAria', { path: item.target })}
                          className="inline-flex items-center min-h-6 rounded-md border border-[#E6E4DF] bg-white px-2 py-0.5 font-sans text-[11px] font-medium text-blue-800 hover:bg-blue-50 cursor-pointer"
                        >
                          {t('whyProtected.button')}
                        </button>
                      )}
                    </span>
                  )}
                </div>
              ))}
              {!currentPreview && <div role="status">{t('quickClean.planning')}</div>}
              {currentPreview?.error && <div role="alert" className="text-rose-700">{currentPreview.error}</div>}
            </div>

            {busy && currentPreview?.plan && eligibleItems.length > 0 && (
              <RecycleProgress key={currentPreview.plan.plan_id} planId={currentPreview.plan.plan_id} total={eligibleItems.length} />
            )}
            {currentPreview?.plan && !eligibleItems.length && (
              <p role="status" className="text-sm font-semibold text-slate-700">{t('quickClean.heroHeadlineClean')}</p>
            )}
            {result && (
              <div role={result.error || result.failed ? "alert" : "status"} className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-sm text-blue-900 space-y-1.5 break-words">
                {result.error ? (
                  <div className="text-rose-700 font-semibold">{result.error}</div>
                ) : (
                  <>
                    <div className="flex items-center gap-2">
                      {result.failed === 0 && <CheckmarkDraw size={18} className="text-emerald-600" />}
                      <span>
                        {t('quickClean.result', { moved: result.succeeded, count: eligibleItems.length })}
                        {result.failed > 0 && (
                          <span className="text-rose-700 ms-1">{t('modal.recycleFailed', { failed: result.failed })}</span>
                        )}
                      </span>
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
                        {f.lockedBy && f.lockedBy.length > 0 && (
                          <div className="mt-0.5 font-semibold text-amber-900">
                            {f.lockedBy.map((proc, idx) => (
                              <span key={`${proc.pid}-${idx}`} className="me-2">
                                {t('modal.lockedByLabel', { app: proc.app_name, pid: proc.pid })}
                              </span>
                            ))}
                          </div>
                        )}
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
                className="rounded-lg border border-[#E6E4DF] bg-white px-4 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
              >
                {result || !eligibleItems.length ? t('common.close') : t('common.cancel')}
              </button>
              {!result && eligibleItems.length > 0 && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={execute}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-rose-600 px-4 py-2 text-xs font-medium text-white hover:bg-rose-700 disabled:opacity-60 cursor-pointer"
                >
                  <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />{' '}
                  {busy ? t('modal.moving') : t('modal.moveItemsBtn', { count: eligibleItems.length })}
                </button>
              )}
            </div>
            </>
            )}
          </div>
        </div>
      )}
    </Transition>
  );
}
