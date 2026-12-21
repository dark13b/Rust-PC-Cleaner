import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  History,
  RefreshCw,
  RotateCcw,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { fmtTime } from '../types';
import { Badge, BentoCard } from '../components/UiPrimitives';
import { RecoveryCenterPanel } from '../components/Phase3ActionPanels';
import { ExportPs1PlanButton, QuarantineVaultPanel } from '../components/Phase5CorePanels';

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
  const { t } = useI18n();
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
        const msg = t('undo.resultFailed', { error: data?.error || `HTTP ${res.status}` });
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
      const msg = t('undo.resultFailed', { error: e?.message || 'Network error' });
      setFeedback({ tone: 'err', message: msg });
      onToast?.(msg);
    } finally {
      restoringRef.current = false;
      setRestoring(false);
    }
  };

  const hasRestorable =
    !!history?.last_restorable_session_id && history.last_restorable_item_count > 0;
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
      className="mb-5 rounded-2xl border border-amber-200/80 bg-amber-50/70 px-4 py-3 shadow-2xs"
    >
      {hasRestorable && (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-3 min-w-0">
            <div className="h-9 w-9 rounded-xl bg-amber-100 text-amber-700 flex items-center justify-center shrink-0">
              <RotateCcw className="h-4 w-4" aria-hidden="true" />
            </div>
            <div className="min-w-0">
              <div className="text-xs font-bold text-slate-900">{t('undo.cmdBarTitle')}</div>
              <div className="text-[11px] text-slate-600">
                {t('undo.cmdBarMeta', {
                  count: history!.last_restorable_item_count,
                  size: formatBytes(history!.last_restorable_bytes),
                })}
                {history?.last_restorable_session_id && (
                  <span className="ms-1.5 font-mono text-[10px] text-slate-500" dir="ltr">
                    ({history.last_restorable_session_id}
                    {latestSession?.ended_at ? ` · ${fmtTime(latestSession.ended_at)}` : ''})
                  </span>
                )}
              </div>
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={onNavigateHistory}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:border-blue-300 hover:text-blue-600 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
            >
              <History className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('undo.cmdViewHistory')}</span>
            </button>
            <button
              type="button"
              disabled={restoring}
              onClick={handleUndoLast}
              className="inline-flex items-center gap-1.5 rounded-xl bg-amber-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-amber-700 disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-amber-500 cursor-pointer shadow-xs"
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
          className={`${hasRestorable ? 'mt-3 pt-2.5 border-t border-amber-200/70' : ''} text-xs ${
            feedback.tone === 'err'
              ? 'text-rose-700'
              : feedback.tone === 'warn'
              ? 'text-amber-800'
              : 'text-emerald-800'
          }`}
        >
          <div className="font-semibold">{feedback.message}</div>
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
}

export function HistoryAndUndoPage({ onRestored, onToast }: HistoryAndUndoPageProps) {
  const { t } = useI18n();
  const [subTab, setSubTab] = useState<'history' | 'recovery' | 'quarantine'>('history');
  const [data, setData] = useState<HistoryResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [restoreBanner, setRestoreBanner] = useState<{
    tone: 'ok' | 'warn' | 'err';
    message: string;
    details: RestoreItemResult[];
  } | null>(null);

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
      setError(e?.message || t('undo.loadError'));
    } finally {
      setLoading(false);
    }
  }, [t]);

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
        const msg = t('undo.resultFailed', { error: json?.error || `HTTP ${res.status}` });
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
      const msg = t('undo.resultFailed', { error: e?.message || 'Network error' });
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

  return (
    <div className="space-y-5" aria-busy={loading || busyKey !== null}>
      <div role="tablist" aria-label={t('p3.historyTabsAria')} className="flex flex-wrap items-center gap-2 min-w-0">
        <button
          type="button"
          role="tab"
          aria-selected={subTab === 'history'}
          onClick={() => setSubTab('history')}
          className={`min-h-[38px] rounded-xl px-3.5 py-1.5 text-xs font-semibold cursor-pointer ${subTab === 'history' ? 'bg-blue-600 text-white' : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'}`}
        >
          {t('undo.title')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={subTab === 'recovery'}
          onClick={() => setSubTab('recovery')}
          className={`min-h-[38px] rounded-xl px-3.5 py-1.5 text-xs font-semibold cursor-pointer ${subTab === 'recovery' ? 'bg-blue-600 text-white' : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'}`}
        >
          {t('p3.recoveryTab')}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={subTab === 'quarantine'}
          onClick={() => setSubTab('quarantine')}
          className={`min-h-[38px] rounded-xl px-3.5 py-1.5 text-xs font-semibold cursor-pointer ${subTab === 'quarantine' ? 'bg-blue-600 text-white' : 'border border-slate-200 bg-white text-slate-700 hover:bg-slate-50'}`}
        >
          {t('p5.quarantineTab')}
        </button>
      </div>

      {subTab === 'quarantine' ? (
        <QuarantineVaultPanel onToast={onToast} />
      ) : subTab === 'recovery' ? (
        <RecoveryCenterPanel onToast={onToast} />
      ) : (
      <>
      <BentoCard
        title={t('undo.title')}
        subtitle={t('undo.subtitle')}
        action={
          <div className="flex flex-wrap items-center gap-2">
            <ExportPs1PlanButton onToast={onToast} />
            <button
              type="button"
              disabled={loading}
              onClick={loadHistory}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:border-blue-300 hover:text-blue-600 disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
            >
              <RefreshCw
                className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`}
                aria-hidden="true"
              />
              <span>{loading ? t('undo.refreshing') : t('undo.refresh')}</span>
            </button>
          </div>
        }
      >
        <div className="flex flex-wrap items-center gap-2 text-xs text-slate-600">
          {data && (
            <Badge tone="blue">{t('undo.sessionsCount', { count: data.total_sessions })}</Badge>
          )}
          {data?.last_restorable_session_id && (
            <Badge tone="amber">
              {t('undo.restorableBadge', { count: data.last_restorable_item_count })}
            </Badge>
          )}
        </div>
      </BentoCard>

      {restoreBanner && (
        <div
          role="status"
          aria-live="polite"
          className={`rounded-2xl border px-4 py-3 text-xs ${
            restoreBanner.tone === 'err'
              ? 'border-rose-200 bg-rose-50 text-rose-800'
              : restoreBanner.tone === 'warn'
              ? 'border-amber-200 bg-amber-50 text-amber-900'
              : 'border-emerald-200 bg-emerald-50 text-emerald-900'
          }`}
        >
          <div className="flex items-center gap-2 font-semibold">
            {restoreBanner.tone === 'ok' ? (
              <CheckCircle2 className="h-4 w-4 shrink-0" aria-hidden="true" />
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
          className="bento-card p-6 flex flex-wrap items-center justify-between gap-3 border-rose-200 bg-rose-50/60"
        >
          <div>
            <p className="text-sm font-semibold text-rose-700">{t('undo.loadError')}</p>
            <p className="text-xs text-rose-600 mt-0.5">{error}</p>
          </div>
          <button
            type="button"
            onClick={loadHistory}
            className="rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-rose-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500 cursor-pointer"
          >
            {t('undo.retry')}
          </button>
        </div>
      )}

      {!error && !loading && sessions.length === 0 && (
        <div className="bento-card p-10 text-center">
          <div className="mx-auto mb-3 h-11 w-11 rounded-2xl bg-slate-100 text-slate-400 flex items-center justify-center">
            <History className="h-5 w-5" aria-hidden="true" />
          </div>
          <h2 className="text-sm font-bold text-slate-900">{t('undo.emptyTitle')}</h2>
          <p className="mt-1 text-xs text-slate-500 max-w-md mx-auto">{t('undo.emptyDesc')}</p>
        </div>
      )}

      <div className="space-y-3">
        {sessions.map((session) => {
          const isOpen = !!expanded[session.session_id];
          const panelId = `session-panel-${session.session_id}`;
          const isRestoringSession = busyKey === `session:${session.session_id}`;

          return (
            <section
              key={session.session_id}
              className="bento-card overflow-hidden"
              aria-label={session.session_id}
            >
              <div className="p-4 flex flex-wrap items-center justify-between gap-3">
                <button
                  type="button"
                  aria-expanded={isOpen}
                  aria-controls={panelId}
                  aria-label={t('undo.expandSessionAria', { id: session.session_id })}
                  onClick={() => toggleExpanded(session.session_id)}
                  className="flex items-center gap-3 text-start min-w-0 flex-1 rounded-xl p-1 -m-1 hover:bg-slate-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
                >
                  <span className="h-8 w-8 rounded-xl bg-slate-100 text-slate-600 flex items-center justify-center shrink-0">
                    {isOpen ? (
                      <ChevronUp className="h-4 w-4" aria-hidden="true" />
                    ) : (
                      <ChevronDown className="h-4 w-4" aria-hidden="true" />
                    )}
                  </span>
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-mono text-xs font-bold text-slate-900" dir="ltr">
                        {session.session_id}
                      </span>
                      <span className="text-[11px] text-slate-500" dir="ltr">
                        {fmtTime(session.ended_at)}
                      </span>
                      {session.plan_id && (
                        <Badge tone="neutral">
                          {t('undo.planLabel')}: <span dir="ltr">{session.plan_id}</span>
                        </Badge>
                      )}
                    </div>
                    <div className="mt-1 flex flex-wrap items-center gap-2 text-[11px]">
                      <Badge tone="blue">
                        {t('undo.itemsCount', { count: session.total_items })}
                      </Badge>
                      <span className="font-mono text-slate-500" dir="ltr">
                        {formatBytes(session.total_bytes)}
                      </span>
                      {session.restorable_count > 0 && (
                        <Badge tone="amber">
                          {t('undo.restorableBadge', { count: session.restorable_count })}
                        </Badge>
                      )}
                      {session.restored_count > 0 && (
                        <Badge tone="blue">
                          {t('undo.restoredBadge', { count: session.restored_count })}
                        </Badge>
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
                  className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:bg-slate-200 disabled:text-slate-500 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer disabled:cursor-not-allowed shrink-0"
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
                <div id={panelId} className="border-t border-slate-100 overflow-x-auto">
                  <table className="w-full text-start text-xs">
                    <thead>
                      <tr className="border-b border-slate-200 bg-slate-50/70 text-slate-500">
                        <th scope="col" className="py-2.5 ps-4 pe-3 font-semibold">
                          {t('undo.colPath')}
                        </th>
                        <th scope="col" className="py-2.5 pe-3 font-semibold">
                          {t('undo.colAction')}
                        </th>
                        <th scope="col" className="py-2.5 pe-3 font-semibold">
                          {t('undo.colSize')}
                        </th>
                        <th scope="col" className="py-2.5 pe-3 font-semibold">
                          {t('undo.colStatus')}
                        </th>
                        <th scope="col" className="py-2.5 pe-4 text-end font-semibold">
                          {t('undo.colRestore')}
                        </th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-slate-100">
                      {(session.items || []).map((item) => {
                        const isItemBusy = busyKey === `item:${item.item_id}`;
                        const statusTone = item.already_restored
                          ? 'blue'
                          : item.result === 'ok'
                          ? 'blue'
                          : item.result === 'blocked'
                          ? 'amber'
                          : 'coral';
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
                            className={`hover:bg-slate-50/70 ${isItemBusy ? 'opacity-60' : ''}`}
                          >
                            <td className="py-2.5 ps-4 pe-3 max-w-md">
                              <div
                                className="font-mono text-[11px] text-slate-800 break-all rtl:text-right"
                                dir="ltr"
                              >
                                {item.original_path}
                              </div>
                              {item.restored_to && (
                                <div className="mt-0.5 text-[10px] text-emerald-700">
                                  <span>{t('undo.restoredTo')} </span>
                                  <span className="font-mono break-all" dir="ltr">
                                    {item.restored_to}
                                  </span>
                                </div>
                              )}
                              {item.error && (
                                <div className="mt-0.5 text-[10px] text-rose-600">
                                  {item.error}
                                </div>
                              )}
                            </td>
                            <td className="py-2.5 pe-3 font-mono text-[11px] text-slate-600">
                              <span dir="ltr">{item.action_kind}</span>
                            </td>
                            <td className="py-2.5 pe-3 font-mono text-[11px] text-slate-600">
                              <span dir="ltr">{formatBytes(item.size)}</span>
                            </td>
                            <td className="py-2.5 pe-3">
                              <Badge tone={statusTone}>{statusLabel}</Badge>
                            </td>
                            <td className="py-2.5 pe-4 text-end">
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
                                  className="inline-flex items-center gap-1 rounded-lg border border-blue-200 bg-blue-50 px-2.5 py-1 text-[11px] font-semibold text-blue-700 hover:bg-blue-100 disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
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
                                <span className="text-[11px] text-slate-400">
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
                </div>
              )}
            </section>
          );
        })}
      </div>
      </>
      )}
    </div>
  );
}
