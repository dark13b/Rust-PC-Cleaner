import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Filter, Play, ShieldCheck, Trash2,
  AlertTriangle, CheckCircle2, X, Loader2, Terminal, ShieldAlert,
} from 'lucide-react';
import { apiFetch } from '../api';
import { CleanupPlanItem, Lang, PageId, fmtGB, isEligibleRecycleItem, normalizeRiskTier, parseCleanupPlan, readActionCounts } from '../types';
import { getNavLabel, getSectionPresets, useI18n } from '../i18n';
import { Badge, RiskBadge } from './UiPrimitives';
import { WhyProtectedModal, type WhyProtectedTarget } from './InteractiveModals';

function canSelect(item: CleanupPlanItem) {
  // Mirror the server's Section route. Other kinds can be shown for information only.
  return isEligibleRecycleItem(item) || (
    ['git_branch_delete', 'git_worktree_remove'].includes(item.kind) && item.target.includes('||') &&
    item.exists_live && !item.excluded_by_rule && !item.blocked_reason
  );
}

function fmtMbOrGb(mb: number): string {
  return mb >= 1024 ? fmtGB(mb / 1024) : `${Number(mb.toFixed(2))} MB`;
}

export function SectionPromptBar({
  section,
  lang: propLang,
  onExecuted,
  onToast,
}: {
  section: PageId;
  lang?: Lang;
  onExecuted: () => void;
  onToast: (msg: string) => void;
}) {
  const { lang: ctxLang, t } = useI18n();
  const lang = propLang ?? ctxLang;
  const [prompt, setPrompt] = useState('');
  const [planning, setPlanning] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [plan, setPlan] = useState<any>(null);
  const [selectedIds, setSelectedIds] = useState<Record<string, boolean>>({});
  const [execResult, setExecResult] = useState<any>(null);
  const [explainTarget, setExplainTarget] = useState<WhyProtectedTarget | null>(null);
  const [emptyCue, setEmptyCue] = useState<string | null>(null);

  const pending = useRef<AbortController | null>(null);
  const submitting = useRef(false);

  const editPrompt = (value: string) => {
    pending.current?.abort();
    setPlanning(false);
    setPrompt(value);
    setEmptyCue(null);
    setPlan(null);
    setSelectedIds({});
    setExecResult(null);
    setExplainTarget(null);
  };

  useEffect(() => {
    editPrompt('');
    return () => pending.current?.abort();
  }, [section]);

  useEffect(() => {
    if (!plan?.expiresAt || executing || execResult) return;
    const timer = window.setTimeout(() => setPlan({ error: t('quickClean.expired') }),
      Math.max(0, plan.expiresAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [plan, executing, execResult, t]);

  const presets = getSectionPresets(lang, section);

  const runPlan = async (customPrompt?: string) => {
    if (submitting.current) return;
    const rawInput = (customPrompt ?? prompt).trim();
    const fallbackPrompt = presets[0] || 'Inspect section live';
    const q = rawInput || fallbackPrompt;
    editPrompt(q);
    if (customPrompt === undefined && !rawInput) {
      setEmptyCue(fallbackPrompt);
    }
    const controller = new AbortController();
    pending.current = controller;
    const started = Date.now();
    setPlanning(true);
    try {
      const response = await apiFetch('/api/section-prompt/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ section, prompt: q }),
        signal: controller.signal,
      });
      const data = await response.json();
      if (controller.signal.aborted) return;
      if (!response.ok) throw new Error(data?.error || t('prompt.analyzeError'));
      const preview = parseCleanupPlan(data, started);
      setPlan({ ...data, ...preview });
      const defaults = preview.items.filter((item) => isEligibleRecycleItem(item) && normalizeRiskTier(item.risk) === 'safe');
      setSelectedIds(Object.fromEntries(defaults.map((item: CleanupPlanItem) => [item.id, true])));
      onToast(t('prompt.analyzedToast', { section: getNavLabel(lang, section), ms: data.elapsed_ms ?? 0 }));
    } catch (e) {
      if (!controller.signal.aborted) setPlan({ error: e instanceof Error ? e.message : t('prompt.analyzeError') });
    } finally {
      if (!controller.signal.aborted) setPlanning(false);
    }
  };

  const actionableItems: any[] = useMemo(
    () => (plan?.items || []).filter(canSelect),
    [plan]
  );

  const categories: string[] = useMemo(() => {
    const set = new Set<string>();
    actionableItems.forEach((it) => set.add(it.category || 'General'));
    return Array.from(set);
  }, [actionableItems]);

  const toggleCategory = (cat: string) => {
    const inCat = actionableItems.filter((it) => (it.category || 'General') === cat);
    const allSelected = inCat.length > 0 && inCat.every((it) => !!selectedIds[it.id]);
    const next = { ...selectedIds };
    inCat.forEach((it) => {
      next[it.id] = !allSelected;
    });
    setSelectedIds(next);
  };

  const selectSafeOnly = () => {
    const next: Record<string, boolean> = {};
    actionableItems.forEach((it) => {
      if (isEligibleRecycleItem(it) && normalizeRiskTier(it.risk) === 'safe') next[it.id] = true;
    });
    setSelectedIds(next);
  };

  const selectedItems = actionableItems.filter((it: any) => selectedIds[it.id]);
  const includesGit = selectedItems.some(item => item.kind.startsWith('git_'));
  const selectedMB = selectedItems.reduce((acc: number, it: any) => acc + (it.size_mb || 0), 0);

  const executeConfirmed = async () => {
    if (selectedItems.length === 0 || !plan?.plan_id || submitting.current || execResult) return;
    if (Date.now() >= plan.expiresAt) {
      setPlan({ error: t('quickClean.expired') });
      return;
    }
    submitting.current = true;
    setExecuting(true);
    try {
      const r = await apiFetch('/api/section-prompt/execute', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          confirmed: true,
          plan_id: plan.plan_id,
          item_ids: selectedItems.map((it: any) => it.id),
        }),
      });
      const data = await r.json();
      const counts = readActionCounts(data, selectedItems.length);
      if (!r.ok || !counts) throw new Error(data?.error || t('quickClean.uncertain'));
      setExecResult({ ...data, ...counts });
      if (counts.succeeded > 0) {
        if (!includesGit && !counts.failed && Number.isFinite(data.freed_mb)) {
          onToast(t('prompt.executedToast', { count: counts.succeeded, mb: data.freed_mb }));
        }
        onExecuted();
      }
    } catch (e) {
      const reason = e instanceof Error ? e.message : t('quickClean.uncertain');
      setExecResult({ error: reason + ' ' + t('quickClean.checkHistory') });
    } finally {
      submitting.current = false;
      setExecuting(false);
    }
  };

  const selectedDisplay = fmtMbOrGb(selectedMB);
  const estimatedExecDisplay = Number.isFinite(execResult?.freed_mb) ? fmtMbOrGb(execResult.freed_mb) : '—';
  const measuredExecDisplay = Number.isFinite(execResult?.measured_freed_mb) ? fmtMbOrGb(execResult.measured_freed_mb) : '—';
  const warning = !!(execResult?.error || execResult?.failed);

  return (
    <section
      aria-label={t('prompt.title')}
      className="prompt-bar border-b border-[#E6E4DF] pb-4 mb-5"
    >
      <div className="flex flex-wrap items-center gap-3">
        <div className="flex flex-1 basis-64 min-w-0 items-center gap-3">
          <div className="shrink-0 h-8 w-8 rounded-xl bg-blue-600 text-white flex items-center justify-center">
            <Filter className="h-4 w-4" aria-hidden="true" />
          </div>
          <div className="leading-tight">
            <div className="text-sm font-semibold text-slate-900">{t('prompt.title')}</div>
            <div className="text-xs leading-normal text-slate-600">{t('prompt.subtitle')}</div>
          </div>
        </div>

        <div className="flex-1 basis-96 min-w-0 flex flex-wrap items-center gap-2">
          <input
            type="text"
            aria-label={t('prompt.title')}
            value={prompt}
            disabled={executing}
            onChange={(e) => editPrompt(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && !e.nativeEvent.isComposing && !planning && runPlan()}
            placeholder={t('prompt.placeholder')}
            className="flex-1 basis-44 min-w-0 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-sm text-slate-800 focus:border-blue-500 focus-visible:ring-2 focus-visible:ring-blue-600"
          />
          <button
            type="button"
            disabled={planning || executing}
            onClick={() => runPlan()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-60 cursor-pointer shrink-0"
          >
            {planning ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
            ) : (
              <Play className="h-3.5 w-3.5" aria-hidden="true" />
            )}
            {t('prompt.analyze')}
          </button>
        </div>
      </div>

      {emptyCue && (
        <p role="status" aria-live="polite" className="mt-2 text-xs text-blue-700">
          {t('prompt.quickPrompts')} <strong className="font-semibold">{emptyCue}</strong>
        </p>
      )}

      {/* Quick Section-Specific Filter Chips */}
      <div className="mt-2.5 flex flex-wrap items-center gap-1.5">
        <span className="text-[10px] font-semibold text-slate-500 me-1">{t('prompt.quickPrompts')}</span>
        {presets.map((p) => (
          <button
            type="button"
            key={p}
            disabled={executing}
            onClick={() => runPlan(p)}
            className="rounded-full border border-slate-200/90 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:border-blue-300 hover:bg-blue-50 hover:text-blue-700 transition cursor-pointer"
          >
            {p}
          </button>
        ))}
      </div>

      {/* Live Dry-Run Plan Preview & Safe Execution Panel */}
      {plan && (
        <div className="state-in mt-3">
            <div className="border-t border-[#E6E4DF] pt-4 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-100 pb-2.5">
                <div className="flex flex-wrap items-center gap-2 text-xs">
                  <Terminal className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
                  <span role={plan.error ? "alert" : "status"} className={plan.error ? "font-semibold text-rose-700" : "font-semibold text-slate-900"}>{plan.summary || plan.error}</span>
                  {plan.elapsed_ms !== undefined && <Badge tone="blue">Rust {plan.elapsed_ms}ms</Badge>}
                  {/* WS12 #3: Always echo user exclusions count in every plan */}
                  {!plan.error && <Badge tone={(plan.excluded_by_rules_count ?? 0) > 0 ? 'blue' : 'neutral'}>
                    {t('prompt.excludedByRules', { count: plan.excluded_by_rules_count ?? 0 })}
                  </Badge>}
                  {plan.already_deleted_skipped > 0 && (
                    <Badge tone="amber">{t('prompt.alreadyDeletedSkipped', { count: plan.already_deleted_skipped })}</Badge>
                  )}
                </div>
                <button
                  type="button"
                  disabled={executing}
                  onClick={() => editPrompt(prompt)}
                  aria-label={t('common.close')}
                  className="rounded-lg p-1 text-slate-500 hover:bg-slate-100 hover:text-slate-700 cursor-pointer"
                >
                  <X className="h-4 w-4" aria-hidden="true" />
                </button>
              </div>

              {/* WS12 #3: Category toggles + Safe-only / Deselect controls */}
              {!executing && !execResult && actionableItems.length > 0 && (
                <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-semibold text-slate-500">{t('prompt.categoriesLabel')}</span>
                    {categories.map((cat) => {
                      const inCat = actionableItems.filter((it) => (it.category || 'General') === cat);
                      const allSel = inCat.length > 0 && inCat.every((it) => !!selectedIds[it.id]);
                      return (
                        <button
                          type="button"
                          key={cat}
                          aria-pressed={allSel}
                          aria-label={t('a11y.toggleCategory', { category: cat })}
                          onClick={() => toggleCategory(cat)}
                          className={`rounded-lg border px-2 py-0.5 font-medium transition cursor-pointer ${
                            allSel
                              ? 'border-blue-300 bg-blue-50 text-blue-700'
                              : 'border-slate-200 bg-white text-slate-600 hover:bg-slate-50'
                          }`}
                        >
                          {cat} ({inCat.length})
                        </button>
                      );
                    })}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={selectSafeOnly}
                      className="rounded-lg border border-blue-200 bg-blue-50/70 px-2 py-0.5 font-medium text-blue-700 hover:bg-blue-100 cursor-pointer"
                    >
                      {t('prompt.selectSafeOnly')}
                    </button>
                    <button
                      type="button"
                      onClick={() => setSelectedIds({})}
                      className="rounded-lg border border-slate-200 bg-white px-2 py-0.5 font-medium text-slate-600 hover:bg-slate-50 cursor-pointer"
                    >
                      {t('prompt.deselectAll')}
                    </button>
                  </div>
                </div>
              )}

              {/* Honest UI: Error alert vs Estimated vs Measured disk freed */}
              {execResult && (
                execResult.error ? (
                  <div
                    role="alert"
                    className="rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-900 flex items-start gap-2"
                  >
                    <AlertTriangle className="h-4 w-4 text-rose-600 shrink-0 mt-0.5" aria-hidden="true" />
                    <span>
                      <strong>{t('prompt.execError')}:</strong> {execResult.error}
                    </span>
                  </div>
                ) : (
                <div
                  role={warning ? "alert" : "status"}
                  className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-xs text-blue-900 space-y-1.5"
                >
                  <div className="flex items-center gap-2">
                    {warning ? <AlertTriangle className="size-4 text-rose-700 shrink-0" aria-hidden="true" /> :
                      <CheckCircle2 className="size-4 text-blue-600 shrink-0" aria-hidden="true" />}
                    <span>
                      {!warning && <strong>{t('prompt.execCompletePrefix')} </strong>}
                      {execResult.error
                        ? execResult.error
                        : t('prompt.execCompleteBody', {
                            succeeded: execResult.succeeded || 0,
                            failed: execResult.failed || 0,
                            ms: execResult.elapsed_ms ?? 0,
                          })}
                    </span>
                  </div>
                  {!execResult.error && !includesGit && (
                    <div className="ps-6 font-mono text-[11px] font-semibold text-blue-800">
                      {t('prompt.estimatedVsMeasured', {
                        estimated: estimatedExecDisplay,
                        measured: measuredExecDisplay,
                      })}
                    </div>
                  )}
                  {(execResult.logs || []).some((l: any) => !l.ok) && (
                    <div className="ps-6 pt-1 space-y-1">
                      {(execResult.logs || [])
                        .filter((l: any) => !l.ok)
                        .slice(0, 8)
                        .map((l: any, idx: number) => (
                          <div key={idx} className="text-[11px] text-rose-700 flex items-center gap-1.5">
                            <ShieldAlert className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                            <span className="font-mono truncate" dir="ltr">{l.target}</span>
                            <span>— {l.message}</span>
                          </div>
                        ))}
                    </div>
                  )}
                </div>
                )
              )}

              {(plan.items || []).length > 0 && (
                <div className="max-h-64 overflow-y-auto space-y-1.5 pe-1">
                  {plan.items.map((it: any) => {
                    const isInfo = it.kind === 'info';
                    const blocked = !isInfo && !canSelect(it);
                    const checked = !!selectedIds[it.id];
                    const cbId = `plan-item-${it.id}`;
                    return (
                      <div
                        key={it.id}
                        className={`flex flex-wrap items-center justify-between gap-2 rounded-xl border px-3 py-2 text-xs transition-colors ${
                          blocked
                            ? 'border-slate-300 bg-slate-50/80'
                            : isInfo
                            ? 'border-slate-100 bg-slate-50/60'
                            : checked
                            ? 'border-blue-200 bg-blue-50/30'
                            : 'border-slate-100 bg-white hover:bg-slate-50'
                        }`}
                      >
                        <div className="flex items-start gap-2.5 min-w-0 flex-1 basis-56">
                          {!isInfo && !blocked && (
                            <input
                              id={cbId}
                              type="checkbox"
                              checked={checked}
                              disabled={executing || !!execResult}
                              onChange={(e) => setSelectedIds({ ...selectedIds, [it.id]: e.target.checked })}
                              aria-label={t('a11y.selectItem', { name: it.label })}
                              className="mt-0.5 h-4 w-4 rounded accent-blue-600 cursor-pointer shrink-0"
                            />
                          )}
                          {blocked && <ShieldCheck className="mt-0.5 h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />}
                          <label htmlFor={!isInfo && !blocked ? cbId : undefined} className={`min-w-0 flex-1 ${!isInfo && !blocked ? 'cursor-pointer' : ''}`}>
                            {it.kind === 'git_branch_delete' && <strong className="text-rose-700">{t('prompt.deleteBranch')}</strong>}
                            {it.kind === 'git_worktree_remove' && <strong className="text-rose-700">{t('prompt.removeTree')}</strong>}
                            <div className="font-semibold text-slate-900 break-all">{it.label}</div>
                            <div className="font-mono text-xs text-slate-600 break-all" dir="ltr">{it.target}</div>
                            {blocked ? (
                              <div className="text-[11px] font-medium text-slate-700 mt-0.5 flex flex-wrap items-center gap-1.5">
                                <span>
                                  <strong>{t('prompt.blockReasonLabel')}</strong> {it.blocked_reason || t(!it.exists_live ? 'modal.notFound' : 'prompt.unsupported')}
                                </span>
                                {it.blocked_reason && <button
                                  type="button"
                                  onClick={() =>
                                    setExplainTarget({
                                      path: it.target,
                                      block_code: it.block_code,
                                      blocked_reason: it.blocked_reason,
                                      offending_path: it.offending_path,
                                      remediation_hint: it.remediation_hint,
                                    })
                                  }
                                  aria-label={t('whyProtected.buttonAria', { path: it.target })}
                                  className="inline-flex items-center min-h-6 rounded-md border border-blue-200 bg-white px-2 py-0.5 text-[11px] font-semibold text-blue-800 hover:bg-blue-50 cursor-pointer"
                                >
                                  {t('whyProtected.button')}
                                </button>}
                              </div>
                            ) : (
                              <div className="text-[10px] text-slate-600">{it.reason}</div>
                            )}
                          </label>
                        </div>
                        <div className="flex flex-wrap items-center justify-end gap-1.5">
                          <RiskBadge risk={it.risk} />
                          {it.size_mb > 0 && (
                            <Badge tone={blocked ? 'neutral' : 'blue'}>
                              {fmtMbOrGb(it.size_mb)}
                            </Badge>
                          )}
                          {blocked && <Badge tone="neutral">{t('common.protected')}</Badge>}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}

              {!execResult && selectedItems.length > 0 && (
                <div className="flex flex-wrap items-center justify-between gap-3 pt-2 border-t border-slate-100">
                  <div className="text-xs text-slate-600 flex items-center gap-1.5">
                    <AlertTriangle className="h-4 w-4 text-amber-500 shrink-0" aria-hidden="true" />
                    <span>{includesGit ? t('prompt.gitWarning') : t('prompt.selectedSummary', { count: selectedItems.length, size: selectedDisplay })}</span>
                  </div>
                  <button
                    type="button"
                    disabled={executing}
                    onClick={executeConfirmed}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 disabled:opacity-60 cursor-pointer shadow-xs"
                  >
                    {executing ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                    ) : (
                      <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                    )}
                    {t(includesGit ? 'prompt.confirmActions' : 'prompt.confirmExecute', { count: selectedItems.length })}
                  </button>
                </div>
              )}
            </div>
        </div>
      )}
      <WhyProtectedModal target={explainTarget} onClose={() => setExplainTarget(null)} />
    </section>
  );
}
