import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  History,
  RefreshCw,
  RotateCcw,
} from 'lucide-react';
import { apiFetch } from '../api';
import { formatActionableError, useI18n } from '../i18n';
import { PageId, fmtTime } from '../types';
import { Badge, BentoCard } from '../components/UiPrimitives';
import { CheckmarkDraw, usePulseOnChange } from '../components/UxPrimitives';
import { ViewTabs } from '../components/ViewTabs';
import { RecoveryCenterPanel } from '../components/Phase3ActionPanels';
import { ExportPs1PlanButton, QuarantineVaultPanel } from '../components/Phase5CorePanels';

type HistorySubTab = 'history' | 'recovery' | 'quarantine';

const SESSION_CAP = 15;
const ITEM_CAP = 25;

function readHistorySubTab(): HistorySubTab {
  if (typeof window === 'undefined') return 'history';
  const raw = new URLSearchParams(window.location.search).get('sub');
  if (raw === 'history' || raw === 'recovery' || raw === 'quarantine') return raw;
  return 'history';
}

function writeHistorySubTab(next: HistorySubTab) {
  if (typeof window === 'undefined') return;
  const params = new URLSearchParams(window.location.search);
  params.set('sub', next);
  const qs = params.toString();
  window.history.replaceState(null, '', `${window.location.pathname}${qs ? `?${qs}` : ''}${window.location.hash}`);
}

export interface HistoryItemView {
  item_id: string;
  session_id: string;
  timestamp: string;
  action_kind: string;
  original_path: string;
  size: number;
  mtime: number | null;
  plan_id: string | null;
  result: string;
  error: string | null;
  restorable: boolean;
  already_restored: boolean;
  restored_to: string | null;
}

export interface HistorySession {
  session_id: string;
  started_at: string;
  ended_at: string;
  plan_id: string | null;
  action_kinds: string[];
  total_items: number;
  succeeded_count: number;
  failed_count: number;
  total_bytes: number;
  restorable_count: number;
  restored_count: number;
  items: HistoryItemView[];
}

export interface HistoryResponse {
  total_sessions: number;
  returned_sessions: number;
  last_restorable_session_id: string | null;
  last_restorable_item_count: number;
  last_restorable_bytes: number;
  sessions: HistorySession[];
}

export interface RestoreItemResult {
  item_id: string;
  original_path: string;
  restored_path: string | null;
  renamed_on_conflict: boolean;
  ok: boolean;
  error: string | null;
}

export interface RestoreSummary {
  restore_session_id: string;
  requested_count: number;
  restored_count: number;
  failed_count: number;
  results: RestoreItemResult[];
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes === 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function fileBaseName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

/* ==================== COMMAND CENTER UNDO LAST CLEANUP BAR ==================== */
interface UndoLastCleanupBarProps {
  refreshKey?: number;
  onNavigateHistory: () => void;
  onRestored: () => void;
  onToast?: (msg: string) => void;
}

export function UndoLastCleanupBar({
  refreshKey = 0,
  onNavigateHistory,
  onRestored,
  onToast,
}: UndoLastCleanupBarProps) {
  const { lang, t } = useI18n();
  const [history, setHistory] = useState<HistoryResponse | null>(null);
  const [restoring, setRestoring] = useState(false);
  const restoringRef = useRef(false);
  const [feedback, setFeedback] = useState<{
    tone: 'ok' | 'warn' | 'err';
    message: string;
    renamed?: RestoreItemResult[];
  } | null>(null);

  const loadLatest = useCallback(async (signal?: AbortSignal) => {
    try {
      const res = await apiFetch('/api/history?limit=1', { signal });
      if (!res.ok || signal?.aborted) return;
      const data: HistoryResponse = await res.json();
      if (!signal?.aborted) {
        setHistory(data);
      }
    } catch {
      // Degrade quietly on Command Center if history is unavailable
    }
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    void loadLatest(controller.signal);
    return () => controller.abort();
  }, [loadLatest, refreshKey]);

  const handleUndoLast = async () => {
    const sid = history?.last_restorable_session_id;
    if (!sid || restoring || restoringRef.current) return;
    restoringRef.current = true;
    setRestoring(true);
    setFeedback(null);
    try {
      const res = await apiFetch('/api/restore', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ session_id: sid }),
      });
      const data = await res.json();
      if (!res.ok) {
        const msg = t('undo.resultFailed', {
          error: data?.error || formatActionableError(`HTTP ${res.status}`, t('undo.loadError'), lang),
        });
        setFeedback({ tone: 'err', message: msg });
        onToast?.(msg);
      } else {
        const summary = data as RestoreSummary;
        const renamed = (summary.results || []).filter((r) => r.ok && r.renamed_on_conflict);
        const msg =
          summary.failed_count > 0
            ? t('undo.resultPartial', {
                restored: summary.restored_count,
                requested: summary.requested_count,
                failed: summary.failed_count,
              })
            : t('undo.resultSuccess', {
                restored: summary.restored_count,
                requested: summary.requested_count,
              });
        setFeedback({
          tone: summary.failed_count > 0 ? 'warn' : 'ok',
          message: msg,
          renamed,
        });
        onToast?.(msg);
        await loadLatest();
        onRestored();
      }
    } catch (e: any) {
      const msg = t('undo.resultFailed', { error: formatActionableError(e, t('undo.loadError'), lang) });
      setFeedback({ tone: 'err', message: msg });
      onToast?.(msg);
    } finally {
      restoringRef.current = false;
      setRestoring(false);
    }
  };

  const hasRestorable =
    !!history?.last_restorable_session_id && history.last_restorable_item_count > 0;
  const undoPulse = usePulseOnChange(history?.last_restorable_session_id ?? '');
  const latestSession = (history?.sessions || []).find(
    (s) => s.session_id === history?.last_restorable_session_id
  ) ?? history?.sessions?.[0];

  if (!hasRestorable && !feedback) {
    return null;
  }

  return (
    <section
      aria-label={t('undo.cmdBarTitle')}
      aria-busy={restoring}
      className="mb-4 border-b border-[#E6E4DF] pb-3.5"
    >
      {hasRestorable && (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0">
            <div className="text-xs font-semibold text-slate-900">{t('undo.cmdBarTitle')}</div>
            <div className="mt-0.5 flex flex-wrap items-center gap-3 text-[11px] text-slate-600">
              <span>
                {t('undo.cmdBarMeta', {
                  count: history!.last_restorable_item_count,
                  size: formatBytes(history!.last_restorable_bytes),
                })}
              </span>
              {history?.last_restorable_session_id && (
                <span className="font-mono text-slate-500" dir="ltr">
                  {history.last_restorable_session_id}
                </span>
              )}
              {latestSession?.ended_at && (
                <span className="text-slate-500" dir="ltr">
                  {fmtTime(latestSession.ended_at)}
                </span>
              )}
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={onNavigateHistory}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
            >
              <History className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('undo.cmdViewHistory')}</span>
            </button>
            <button
              type="button"
              disabled={restoring}
              onClick={handleUndoLast}
              className={`inline-flex items-center gap-1.5 rounded-lg border border-amber-300 bg-amber-50 px-3 py-1.5 text-xs font-medium text-amber-900 hover:bg-amber-100 disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-amber-500 cursor-pointer ${undoPulse}`}
            >
              <RotateCcw
                className={`h-3.5 w-3.5 ${restoring ? 'animate-spin' : ''}`}
                aria-hidden="true"
              />
              <span>{restoring ? t('undo.restoring') : t('undo.cmdUndoBtn')}</span>
            </button>
          </div>
        </div>
      )}

      {feedback && (
        <div
          role="status"
          aria-live="polite"
          className={`${hasRestorable ? 'mt-2.5 pt-2 border-t border-[#E6E4DF]' : ''} text-xs ${
            feedback.tone === 'err'
              ? 'text-rose-700'
              : feedback.tone === 'warn'
              ? 'text-amber-800'
              : 'text-emerald-800'
          }`}
        >
          <div className="font-medium flex items-center gap-2">
            {feedback.tone === 'ok' && <CheckmarkDraw size={16} className="text-emerald-600" />}
            <span>{feedback.message}</span>
          </div>
          {feedback.renamed && feedback.renamed.length > 0 && (
            <ul className="mt-1 space-y-0.5 text-[11px] text-slate-700">
              {feedback.renamed.map((r) => (
                <li key={r.item_id}>
                  <span>{t('undo.renamedNotice')} </span>
                  <span className="font-mono" dir="ltr">
                    {r.restored_path}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </section>
  );
}

/* ==================== FULL HISTORY & UNDO PAGE ==================== */
interface HistoryAndUndoPageProps {
  onRestored: () => void;
  onToast?: (msg: string) => void;
  onNavigate?: (page: PageId) => void;
}

export function HistoryAndUndoPage({ onRestored, onToast, onNavigate }: HistoryAndUndoPageProps) {
  const { lang, t } = useI18n();
  const [subTab, setSubTab] = useState<HistorySubTab>(() => readHistorySubTab());
  const [data, setData] = useState<HistoryResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [sessionLimit, setSessionLimit] = useState(SESSION_CAP);
  const [itemLimits, setItemLimits] = useState<Record<string, number>>({});
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [restoreBanner, setRestoreBanner] = useState<{
    tone: 'ok' | 'warn' | 'err';
    message: string;
    details: RestoreItemResult[];
  } | null>(null);

  const handleSubTabChange = (next: HistorySubTab) => {
    setSubTab(next);
    writeHistorySubTab(next);
  };

  const loadHistory = useCallback(async () => {
    setLoading(true);
    try {
      const res = await apiFetch('/api/history?limit=100');
      if (!res.ok) {
        throw new Error(`HTTP ${res.status}`);
      }
      const json: HistoryResponse = await res.json();
      setData(json);
      setError(null);
      if (json.sessions.length > 0) {
        setExpanded((prev) => {
          if (Object.keys(prev).length > 0) return prev;
          return { [json.sessions[0].session_id]: true };
        });
      }
    } catch (e: any) {
      setError(formatActionableError(e, t('undo.loadError'), lang));
    } finally {
      setLoading(false);
    }
  }, [t, lang]);

  useEffect(() => {
    loadHistory();
  }, [loadHistory]);

  const runRestore = async (
    key: string,
    payload: { session_id?: string; item_ids?: string[] }
  ) => {
    if (busyKey) return;
    setBusyKey(key);
    setRestoreBanner(null);
    try {
      const res = await apiFetch('/api/restore', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const json = await res.json();
      if (!res.ok) {
        const msg = t('undo.resultFailed', {
          error: json?.error || formatActionableError(`HTTP ${res.status}`, t('undo.loadError'), lang),
        });
        setRestoreBanner({ tone: 'err', message: msg, details: [] });
        onToast?.(msg);
      } else {
        const summary = json as RestoreSummary;
        const msg =
          summary.failed_count > 0
            ? t('undo.resultPartial', {
                restored: summary.restored_count,
                requested: summary.requested_count,
                failed: summary.failed_count,
              })
            : t('undo.resultSuccess', {
                restored: summary.restored_count,
                requested: summary.requested_count,
              });
        setRestoreBanner({
          tone: summary.failed_count > 0 ? 'warn' : 'ok',
          message: msg,
          details: summary.results,
        });
        onToast?.(msg);
        await loadHistory();
        onRestored();
      }
    } catch (e: any) {
      const msg = t('undo.resultFailed', { error: formatActionableError(e, t('undo.loadError'), lang) });
      setRestoreBanner({ tone: 'err', message: msg, details: [] });
      onToast?.(msg);
    } finally {
      setBusyKey(null);
    }
  };

  const toggleExpanded = (sid: string) => {
    setExpanded((prev) => ({ ...prev, [sid]: !prev[sid] }));
  };

  const sessions = data?.sessions || [];
  const latestRestorableId = data?.last_restorable_session_id ?? null;

  return (
    <div className="space-y-4" aria-busy={loading || busyKey !== null}>
      <ViewTabs
        label={t('p3.historyTabsAria')}
        value={subTab}
        onChange={handleSubTabChange}
        items={[
          { id: 'history', label: t('undo.title') },
          { id: 'recovery', label: t('p3.recoveryTab') },
          { id: 'quarantine', label: t('p5.quarantineTab') },
        ]}
      >
        {subTab === 'quarantine' ? (
          <QuarantineVaultPanel onToast={onToast} />
        ) : subTab === 'recovery' ? (
          <RecoveryCenterPanel onToast={onToast} />
        ) : (
          <div className="space-y-4">
            {/* Compact header row with 1-line summary */}
            <div className="flex flex-wrap items-center justify-between gap-3 pb-3 border-b border-[#E6E4DF]">
              <div className="flex flex-wrap items-center gap-3 text-xs text-slate-600">
                <h2 className="text-sm font-semibold text-slate-900">{t('undo.title')}</h2>
                {data && (
                  <span>{t('undo.sessionsCount', { count: data.total_sessions })}</span>
                )}
                {data?.last_restorable_session_id && data.last_restorable_item_count > 0 && (
                  <span className="text-amber-800 font-medium">
                    {t('undo.restorableBadge', { count: data.last_restorable_item_count })}
                  </span>
                )}
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <ExportPs1PlanButton onToast={onToast} />
                <button
                  type="button"
                  disabled={loading}
                  onClick={loadHistory}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
                >
                  <RefreshCw
                    className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`}
                    aria-hidden="true"
                  />
                  <span>{loading ? t('undo.refreshing') : t('undo.refresh')}</span>
                </button>
              </div>
            </div>

            {restoreBanner && (
              <div
                role="status"
                aria-live="polite"
                className={`rounded-lg border px-4 py-3 text-xs ${
                  restoreBanner.tone === 'err'
                    ? 'border-rose-200 bg-rose-50 text-rose-800'
                    : restoreBanner.tone === 'warn'
                    ? 'border-amber-200 bg-amber-50 text-amber-900'
                    : 'border-slate-200 bg-slate-50 text-slate-800'
                }`}
              >
                <div className="flex items-center gap-2 font-medium">
                  {restoreBanner.tone === 'ok' ? (
                    <CheckmarkDraw size={16} className="text-blue-700" />
                  ) : (
                    <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
                  )}
                  <span>{restoreBanner.message}</span>
                </div>
                {restoreBanner.details.some((d) => d.renamed_on_conflict || !d.ok) && (
                  <ul className="mt-2 space-y-1 text-[11px]">
                    {restoreBanner.details
                      .filter((d) => d.renamed_on_conflict || !d.ok)
                      .map((d) => (
                        <li key={d.item_id} className="flex flex-wrap items-center gap-1.5">
                          {d.ok && d.renamed_on_conflict ? (
                            <>
                              <span className="font-medium">{t('undo.renamedNotice')}</span>
                              <span className="font-mono" dir="ltr">
                                {d.restored_path}
                              </span>
                            </>
                          ) : (
                            <>
                              <span className="font-mono" dir="ltr">
                                {d.original_path}
                              </span>
                              <span>— {d.error}</span>
                            </>
                          )}
                        </li>
                      ))}
                  </ul>
                )}
              </div>
            )}

            {error && (
              <div
                role="alert"
                className="bento-card p-5 flex flex-wrap items-center justify-between gap-3 border-rose-200 bg-rose-50/60"
              >
                <div>
                  <p className="text-sm font-semibold text-rose-700">{t('undo.loadError')}</p>
                  <p className="text-xs text-rose-600 mt-0.5">{error}</p>
                </div>
                <button
                  type="button"
                  onClick={loadHistory}
                  className="rounded-lg bg-rose-700 px-3.5 py-2 text-xs font-medium text-white hover:bg-rose-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500 cursor-pointer"
                >
                  {t('undo.retry')}
                </button>
              </div>
            )}

            {loading && data === null && !error && (
              <div role="status" aria-label={t('p5.loading')} className="bento-card p-5 space-y-3">
                {[75, 60, 82].map((w) => (
                  <div key={w} className="atlas-skeleton flex items-center gap-3" aria-hidden="true">
                    <div className="flex-1 space-y-1.5">
                      <div className="h-3 rounded bg-slate-200 w-1/3" />
                      <div className="h-2.5 rounded bg-slate-100" style={{ width: `${w}%` }} />
                    </div>
                    <div className="h-8 w-24 rounded-lg bg-slate-200 shrink-0" />
                  </div>
                ))}
              </div>
            )}

            {!error && !loading && sessions.length === 0 && (
              <div className="bento-card p-10 text-center">
                <History className="mx-auto mb-3 h-6 w-6 text-slate-400" aria-hidden="true" />
                <h2 className="text-sm font-semibold text-slate-900">{t('undo.emptyTitle')}</h2>
                <p className="mt-1 text-xs text-slate-500 max-w-md mx-auto">{t('undo.emptyDesc')}</p>
                {onNavigate && (
                  <button
                    type="button"
                    onClick={() => onNavigate('command')}
                    className="mt-4 inline-flex items-center gap-1.5 rounded-lg bg-[#1D4ED8] px-4 py-2 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
                  >
                    {t('undo.goToQuickClean')}
                  </button>
                )}
              </div>
            )}

            {sessions.length > 0 && (
              <BentoCard className="p-0 overflow-hidden">
                <div className="divide-y divide-[#E6E4DF]">
                  {sessions.slice(0, sessionLimit).map((session) => {
                    const isOpen = !!expanded[session.session_id];
                    const panelId = `session-panel-${session.session_id}`;
                    const isRestoringSession = busyKey === `session:${session.session_id}`;
                    const isPrimaryRestore =
                      session.session_id === latestRestorableId && session.restorable_count > 0;
                    const sessionItems = session.items || [];
                    const currentItemCap = itemLimits[session.session_id] ?? ITEM_CAP;

                    return (
                      <section key={session.session_id} aria-label={session.session_id}>
                        <div className="px-4 py-3 flex flex-wrap items-center justify-between gap-3 hover:bg-slate-50/60">
                          <button
                            type="button"
                            aria-expanded={isOpen}
                            aria-controls={panelId}
                            aria-label={t('undo.expandSessionAria', { id: session.session_id })}
                            onClick={() => toggleExpanded(session.session_id)}
                            className="flex items-center gap-2.5 text-start min-w-0 flex-1 py-0.5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer rounded"
                          >
                            {isOpen ? (
                              <ChevronDown className="h-4 w-4 text-slate-500 shrink-0" aria-hidden="true" />
                            ) : (
                              <ChevronRight className="h-4 w-4 text-slate-500 shrink-0 rtl:rotate-180" aria-hidden="true" />
                            )}
                            <div className="min-w-0 flex-1">
                              <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5">
                                <span className="font-mono text-xs font-medium text-slate-900" dir="ltr">
                                  {session.session_id}
                                </span>
                                <span className="text-[11px] text-slate-500" dir="ltr">
                                  {fmtTime(session.ended_at)}
                                </span>
                                {session.plan_id && (
                                  <span className="text-[11px] text-slate-500 font-mono" dir="ltr">
                                    {t('undo.planLabel')} {session.plan_id}
                                  </span>
                                )}
                              </div>
                              <div className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px] text-slate-600 tabular-nums">
                                <span>{t('undo.itemsCount', { count: session.total_items })}</span>
                                <span className="font-mono" dir="ltr">{formatBytes(session.total_bytes)}</span>
                                {session.restorable_count > 0 && (
                                  <span className="text-amber-800">
                                    {t('undo.restorableBadge', { count: session.restorable_count })}
                                  </span>
                                )}
                                {session.restored_count > 0 && (
                                  <span className="text-slate-500">
                                    {t('undo.restoredBadge', { count: session.restored_count })}
                                  </span>
                                )}
                                {session.failed_count > 0 && (
                                  <Badge tone="coral">
                                    {t('undo.failedBadge', { count: session.failed_count })}
                                  </Badge>
                                )}
                              </div>
                            </div>
                          </button>

                          <button
                            type="button"
                            disabled={session.restorable_count === 0 || busyKey !== null}
                            aria-label={t('undo.restoreSessionAria', { id: session.session_id })}
                            onClick={() =>
                              runRestore(`session:${session.session_id}`, {
                                session_id: session.session_id,
                              })
                            }
                            className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer disabled:cursor-not-allowed shrink-0 ${
                              isPrimaryRestore
                                ? 'bg-[#1D4ED8] text-white hover:bg-blue-800'
                                : 'border border-slate-300 bg-white text-slate-700 hover:bg-slate-50'
                            }`}
                          >
                            <RotateCcw
                              className={`h-3.5 w-3.5 ${isRestoringSession ? 'animate-spin' : ''}`}
                              aria-hidden="true"
                            />
                            <span>
                              {isRestoringSession ? t('undo.restoring') : t('undo.restoreSession')}
                            </span>
                          </button>
                        </div>

                        {isOpen && (
                          <div id={panelId} className="border-t border-[#E6E4DF] overflow-x-auto bg-slate-50/40">
                            <table className="w-full text-start text-xs">
                              <thead>
                                <tr className="border-b border-[#E6E4DF] text-slate-500">
                                  <th scope="col" className="py-2 ps-4 pe-3 font-medium">
                                    {t('undo.colPath')}
                                  </th>
                                  <th scope="col" className="py-2 pe-3 font-medium">
                                    {t('undo.colAction')}
                                  </th>
                                  <th scope="col" className="py-2 pe-3 font-medium">
                                    {t('undo.colSize')}
                                  </th>
                                  <th scope="col" className="py-2 pe-3 font-medium">
                                    {t('undo.colStatus')}
                                  </th>
                                  <th scope="col" className="py-2 pe-4 text-end font-medium">
                                    {t('undo.colRestore')}
                                  </th>
                                </tr>
                              </thead>
                              <tbody className="divide-y divide-[#E6E4DF]">
                                {sessionItems.slice(0, currentItemCap).map((item) => {
                                  const isItemBusy = busyKey === `item:${item.item_id}`;
                                  const isException = item.result === 'blocked' || (item.result !== 'ok' && !item.already_restored);
                                  const statusLabel = item.already_restored
                                    ? t('undo.statusRestored')
                                    : item.result === 'ok'
                                    ? t('undo.statusOk')
                                    : item.result === 'blocked'
                                    ? t('undo.statusBlocked')
                                    : t('undo.statusError');

                                  return (
                                    <tr
                                      key={item.item_id}
                                      className={`hover:bg-white/70 ${isItemBusy ? 'opacity-60' : ''}`}
                                    >
                                      <td className="py-2 ps-4 pe-3 max-w-md">
                                        <div
                                          className="font-mono text-[11px] text-slate-800 break-all rtl:text-right"
                                          dir="ltr"
                                        >
                                          {item.original_path}
                                        </div>
                                        {item.restored_to && (
                                          <div className="mt-0.5 text-[11px] text-slate-600">
                                            <span>{t('undo.restoredTo')} </span>
                                            <span className="font-mono break-all" dir="ltr">
                                              {item.restored_to}
                                            </span>
                                          </div>
                                        )}
                                        {item.error && (
                                          <div className="mt-0.5 text-[11px] text-rose-700">
                                            {item.error}
                                          </div>
                                        )}
                                      </td>
                                      <td className="py-2 pe-3 font-mono text-[11px] text-slate-600">
                                        <span dir="ltr">{item.action_kind}</span>
                                      </td>
                                      <td className="py-2 pe-3 font-mono text-[11px] text-slate-600 tabular-nums">
                                        <span dir="ltr">{formatBytes(item.size)}</span>
                                      </td>
                                      <td className="py-2 pe-3">
                                        {isException ? (
                                          <Badge tone={item.result === 'blocked' ? 'amber' : 'coral'}>
                                            {statusLabel}
                                          </Badge>
                                        ) : (
                                          <span className="text-[11px] text-slate-600">{statusLabel}</span>
                                        )}
                                      </td>
                                      <td className="py-2 pe-4 text-end">
                                        {item.restorable ? (
                                          <button
                                            type="button"
                                            disabled={busyKey !== null}
                                            aria-label={t('undo.restoreItemAria', {
                                              name: fileBaseName(item.original_path),
                                            })}
                                            onClick={() =>
                                              runRestore(`item:${item.item_id}`, {
                                                item_ids: [item.item_id],
                                              })
                                            }
                                            className="inline-flex items-center gap-1 rounded-lg border border-slate-300 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
                                          >
                                            <RotateCcw
                                              className={`h-3 w-3 ${isItemBusy ? 'animate-spin' : ''}`}
                                              aria-hidden="true"
                                            />
                                            <span>
                                              {isItemBusy ? t('undo.restoring') : t('undo.restoreItem')}
                                            </span>
                                          </button>
                                        ) : (
                                          <span className="text-[11px] text-slate-500">
                                            {item.already_restored
                                              ? t('undo.alreadyRestored')
                                              : t('undo.notRestorable')}
                                          </span>
                                        )}
                                      </td>
                                    </tr>
                                  );
                                })}
                              </tbody>
                            </table>
                            {sessionItems.length > currentItemCap && (
                              <div className="px-4 py-2 border-t border-[#E6E4DF]">
                                <button
                                  type="button"
                                  onClick={() =>
                                    setItemLimits((prev) => ({
                                      ...prev,
                                      [session.session_id]: currentItemCap + ITEM_CAP,
                                    }))
                                  }
                                  className="text-xs font-medium text-blue-700 hover:underline cursor-pointer"
                                >
                                  {t('duplicates.showMore')} ({currentItemCap}/{sessionItems.length})
                                </button>
                              </div>
                            )}
                          </div>
                        )}
                      </section>
                    );
                  })}
                </div>
                {sessions.length > sessionLimit && (
                  <div className="px-4 py-3 border-t border-[#E6E4DF]">
                    <button
                      type="button"
                      onClick={() => setSessionLimit((n) => n + SESSION_CAP)}
                      className="text-xs font-medium text-blue-700 hover:underline cursor-pointer"
                    >
                      {t('duplicates.showMore')} ({sessionLimit}/{sessions.length})
                    </button>
                  </div>
                )}
              </BentoCard>
            )}
          </div>
        )}
      </ViewTabs>
    </div>
  );
}
