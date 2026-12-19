import React, { useEffect, useMemo, useRef, useState } from 'react';
import { m, AnimatePresence } from 'framer-motion';
import {
  Filter, Play, ShieldCheck, Trash2,
  AlertTriangle, CheckCircle2, X, Loader2, Terminal, ShieldAlert,
} from 'lucide-react';
import { apiFetch } from '../api';
import { Lang, PageId, fmtGB, normalizeRiskTier } from '../types';
import { getNavLabel, getSectionPresets, useI18n } from '../i18n';
import { Badge, RiskBadge } from './UiPrimitives';
import { WhyProtectedModal, type WhyProtectedTarget } from './InteractiveModals';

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
  const planAbortRef = useRef<AbortController | null>(null);
  const planSeqRef = useRef(0);
  const executingRef = useRef(false);

  // Reset panel and abort in-flight plan when switching section (UI-07)
  useEffect(() => {
    planAbortRef.current?.abort();
    planSeqRef.current += 1;
    setPlan(null);
    setSelectedIds({});
    setExecResult(null);
    setPrompt('');
    setPlanning(false);
    return () => {
      planAbortRef.current?.abort();
    };
  }, [section]);

  const presets = getSectionPresets(lang, section);

  const runPlan = async (customPrompt?: string) => {
    const q = (customPrompt ?? prompt).trim() || (presets[0] || 'Inspect section live');
    if (customPrompt) setPrompt(customPrompt);
    planAbortRef.current?.abort();
    const controller = new AbortController();
    planAbortRef.current = controller;
    const seq = ++planSeqRef.current;
    setPlanning(true);
    setExecResult(null);
    try {
      const r = await apiFetch('/api/section-prompt/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ section, prompt: q }),
        signal: controller.signal,
      });
      const data = await r.json();
      if (controller.signal.aborted || seq !== planSeqRef.current) return;
      if (!r.ok && !data.error) {
        setPlan({ error: `HTTP ${r.status}` });
        setSelectedIds({});
        return;
      }
      setPlan(data);
      // WS5: Only `safe` items that exist live and aren't excluded are preselected.
      const initSel: Record<string, boolean> = {};
      (data.items || []).forEach((it: any) => {
        if (
          !it.blocked_reason &&
          it.kind !== 'info' &&
          it.exists_live !== false &&
          it.excluded_by_rule !== true &&
          normalizeRiskTier(it.risk) === 'safe'
        ) {
          initSel[it.id] = true;
        }
      });
      setSelectedIds(initSel);
      onToast(t('prompt.analyzedToast', { section: getNavLabel(lang, section), ms: data.elapsed_ms ?? 0 }));
    } catch (e: any) {
      if (controller.signal.aborted || seq !== planSeqRef.current || e?.name === 'AbortError') return;
      setPlan({ error: e.message || t('prompt.analyzeError') });
      setSelectedIds({});
    } finally {
      if (seq === planSeqRef.current) {
        setPlanning(false);
      }
    }
  };

  const actionableItems: any[] = useMemo(
    () =>
      (plan?.items || []).filter(
        (it: any) =>
          !it.blocked_reason &&
          it.kind !== 'info' &&
          it.exists_live !== false &&
          it.excluded_by_rule !== true
      ),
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
      if (normalizeRiskTier(it.risk) === 'safe') next[it.id] = true;
    });
    setSelectedIds(next);
  };

  const selectedItems = actionableItems.filter((it: any) => selectedIds[it.id]);
  const selectedMB = selectedItems.reduce((acc: number, it: any) => acc + (it.size_mb || 0), 0);

  const executeConfirmed = async () => {
    if (selectedItems.length === 0 || !plan?.plan_id || executingRef.current) return;
    executingRef.current = true;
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
      const data = await r.json().catch(() => ({}));
      if (!r.ok || data.error) {
        setExecResult({ error: data.error || `HTTP ${r.status}` });
      } else {
        setExecResult(data);
        setSelectedIds({});
        if (data.succeeded > 0) {
          onToast(t('prompt.executedToast', { count: data.succeeded, mb: data.freed_mb ?? 0 }));
          onExecuted();
        }
      }
    } catch (e: any) {
      setExecResult({ error: e.message || t('prompt.execError') });
    } finally {
      executingRef.current = false;
      setExecuting(false);
    }
  };

  const selectedDisplay = fmtMbOrGb(selectedMB);
  const estimatedExecDisplay = fmtMbOrGb(execResult?.freed_mb ?? 0);
  const measuredExecDisplay = fmtMbOrGb(execResult?.measured_freed_mb ?? 0);

  return (
    <section
      aria-label={t('prompt.title')}
      className="mb-5 rounded-2xl border border-blue-200/80 bg-gradient-to-r from-white via-blue-50/30 to-violet-50/30 p-3.5 shadow-xs"
    >
      <div className="flex flex-col xl:flex-row items-stretch xl:items-center gap-2.5">
        <div className="flex items-center gap-2 min-w-0">
          <div className="h-8 w-8 rounded-xl bg-gradient-to-br from-blue-600 to-violet-600 text-white flex items-center justify-center shadow-xs">
            <Filter className="h-4 w-4" aria-hidden="true" />
          </div>
          <div className="leading-tight">
            <div className="text-[11px] font-extrabold text-slate-900">{t('prompt.title')}</div>
            <div className="text-[10px] text-slate-600">{t('prompt.subtitle')}</div>
          </div>
        </div>

        <div className="flex-1 flex flex-wrap sm:flex-nowrap items-center gap-2 min-w-0">
          <input
            type="text"
            aria-label={t('prompt.title')}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && runPlan()}
            placeholder={t('prompt.placeholder')}
            className="flex-1 min-w-0 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs text-slate-800 outline-none focus:border-blue-400 focus:ring-2 focus:ring-blue-100"
          />
          <button
            type="button"
            disabled={planning}
            onClick={() => runPlan()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-60 cursor-pointer shrink-0 shadow-xs"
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

      {/* Quick Section-Specific Filter Chips */}
      <div className="mt-2.5 flex flex-wrap items-center gap-1.5">
        <span className="text-[10px] font-semibold text-slate-500 me-1">{t('prompt.quickPrompts')}</span>
        {presets.map((p) => (
          <button
            type="button"
            key={p}
            onClick={() => runPlan(p)}
            className="rounded-full border border-slate-200/90 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:border-blue-300 hover:bg-blue-50 hover:text-blue-700 transition cursor-pointer"
          >
            {p}
          </button>
        ))}
      </div>

      {/* Live Dry-Run Plan Preview & Safe Execution Panel */}
      <AnimatePresence>
        {plan && (
          <m.div
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: 'auto' }}
            exit={{ opacity: 0, height: 0 }}
            className="mt-3 overflow-hidden"
          >
            <div className="rounded-2xl border border-slate-200 bg-white p-4 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-100 pb-2.5">
                <div className="flex flex-wrap items-center gap-2 text-xs">
                  <Terminal className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
                  <span className="font-bold text-slate-900">{plan.summary || plan.error}</span>
                  {plan.elapsed_ms !== undefined && <Badge tone="violet">Rust {plan.elapsed_ms}ms</Badge>}
                  {/* WS12 #3: Always echo user exclusions count in every plan */}
                  <Badge tone={(plan.excluded_by_rules_count ?? 0) > 0 ? 'violet' : 'neutral'}>
                    {t('prompt.excludedByRules', { count: plan.excluded_by_rules_count ?? 0 })}
                  </Badge>
                  {plan.already_deleted_skipped > 0 && (
                    <Badge tone="amber">{t('prompt.alreadyDeletedSkipped', { count: plan.already_deleted_skipped })}</Badge>
                  )}
                </div>
                <button
                  type="button"
                  onClick={() => setPlan(null)}
                  aria-label={t('common.close')}
                  className="rounded-lg p-1 text-slate-500 hover:bg-slate-100 hover:text-slate-700 cursor-pointer"
                >
                  <X className="h-4 w-4" aria-hidden="true" />
                </button>
              </div>

              {/* WS12 #3: Category toggles + Safe-only / Deselect controls */}
              {actionableItems.length > 0 && (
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
                  role="status"
                  aria-live="polite"
                  className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-xs text-blue-900 space-y-1.5"
                >
                  <div className="flex items-center gap-2">
                    <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0" aria-hidden="true" />
                    <span>
                      <strong>{t('prompt.execCompletePrefix')}</strong>{' '}
                      {t('prompt.execCompleteBody', {
                        succeeded: execResult.succeeded || 0,
                        failed: execResult.failed || 0,
                        ms: execResult.elapsed_ms ?? 0,
                      })}
                    </span>
                  </div>
                  <div className="ps-6 font-mono text-[11px] font-semibold text-blue-800">
                    {t('prompt.estimatedVsMeasured', {
                      estimated: estimatedExecDisplay,
                      measured: measuredExecDisplay,
                    })}
                  </div>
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
                    const blocked = !!it.blocked_reason;
                    const checked = !!selectedIds[it.id];
                    const cbId = `plan-item-${it.id}`;
                    return (
                      <div
                        key={it.id}
                        className={`flex items-center justify-between gap-2 rounded-xl border px-3 py-2 text-xs transition ${
                          blocked
                            ? 'border-violet-200 bg-violet-50/50'
                            : isInfo
                            ? 'border-slate-100 bg-slate-50/60'
                            : checked
                            ? 'border-blue-200 bg-blue-50/30'
                            : 'border-slate-100 bg-white hover:bg-slate-50'
                        }`}
                      >
                        <div className="flex items-start gap-2.5 min-w-0 flex-1">
                          {!isInfo && !blocked && (
                            <input
                              id={cbId}
                              type="checkbox"
                              checked={checked}
                              onChange={(e) => setSelectedIds({ ...selectedIds, [it.id]: e.target.checked })}
                              aria-label={t('a11y.selectItem', { name: it.label })}
                              className="mt-0.5 h-4 w-4 rounded accent-blue-600 cursor-pointer shrink-0"
                            />
                          )}
                          {blocked && <ShieldCheck className="mt-0.5 h-4 w-4 text-violet-600 shrink-0" aria-hidden="true" />}
                          <label htmlFor={!isInfo && !blocked ? cbId : undefined} className={`min-w-0 flex-1 ${!isInfo && !blocked ? 'cursor-pointer' : ''}`}>
                            <div className="font-semibold text-slate-900 truncate">{it.label}</div>
                            <div className="font-mono text-[10px] text-slate-500 truncate" dir="ltr">{it.target}</div>
                            {blocked ? (
                              <div className="text-[11px] font-medium text-violet-800 mt-0.5 flex flex-wrap items-center gap-1.5">
                                <span>
                                  <strong>{t('prompt.blockReasonLabel')}</strong> {it.blocked_reason}
                                </span>
                                <button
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
                                  className="rounded-md border border-violet-300 bg-white px-1.5 py-0.5 text-[10px] font-semibold text-violet-800 hover:bg-violet-100 cursor-pointer"
                                >
                                  {t('whyProtected.button')}
                                </button>
                              </div>
                            ) : (
                              <div className="text-[10px] text-slate-600">{it.reason}</div>
                            )}
                          </label>
                        </div>
                        <div className="shrink-0 flex flex-wrap items-center justify-end gap-1.5">
                          <RiskBadge risk={it.risk} />
                          {it.size_mb > 0 && (
                            <Badge tone={blocked ? 'violet' : 'blue'}>
                              {fmtMbOrGb(it.size_mb)}
                            </Badge>
                          )}
                          {blocked && <Badge tone="violet">{t('common.protected')}</Badge>}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}

              {selectedItems.length > 0 && (
                <div className="flex flex-wrap items-center justify-between gap-3 pt-2 border-t border-slate-100">
                  <div className="text-xs text-slate-600 flex items-center gap-1.5">
                    <AlertTriangle className="h-4 w-4 text-amber-500 shrink-0" aria-hidden="true" />
                    <span>{t('prompt.selectedSummary', { count: selectedItems.length, size: selectedDisplay })}</span>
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
                    {t('prompt.confirmExecute', { count: selectedItems.length })}
                  </button>
                </div>
              )}
            </div>
          </m.div>
        )}
      </AnimatePresence>
      <WhyProtectedModal target={explainTarget} onClose={() => setExplainTarget(null)} />
    </section>
  );
}
