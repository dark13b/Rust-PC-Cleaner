import React, { useEffect, useState } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import {
  Sparkles, Cpu, Play, ShieldCheck, Trash2, CheckSquare, Square,
  AlertTriangle, CheckCircle2, X, Loader2, Terminal,
} from 'lucide-react';
import { apiFetch } from '../api';
import { Lang, PageId, fmtGB } from '../types';
import { getNavLabel, getSectionPresets, useI18n } from '../i18n';
import { Badge } from './UiPrimitives';
import { fireConfettiBurst, playSpellSound } from './DesignSpells';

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

  // Reset panel when switching section
  useEffect(() => {
    setPlan(null);
    setExecResult(null);
    setPrompt('');
  }, [section]);

  const presets = getSectionPresets(lang, section);

  const runPlan = async (customPrompt?: string) => {
    const q = (customPrompt ?? prompt).trim() || (presets[0] || 'Inspect section live');
    if (customPrompt) setPrompt(customPrompt);
    playSpellSound('pop');
    setPlanning(true);
    setExecResult(null);
    try {
      const r = await apiFetch('/api/section-prompt/plan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ section, prompt: q }),
      });
      const data = await r.json();
      setPlan(data);
      const initSel: Record<string, boolean> = {};
      (data.items || []).forEach((it: any) => {
        if (!it.blocked_reason && it.kind !== 'info') initSel[it.id] = true;
      });
      setSelectedIds(initSel);
      onToast(t('prompt.analyzedToast', { section: getNavLabel(lang, section), ms: data.elapsed_ms ?? 0 }));
    } catch (e: any) {
      setPlan({ error: e.message || t('prompt.analyzeError') });
    } finally {
      setPlanning(false);
    }
  };

  const selectedItems = (plan?.items || []).filter((it: any) => selectedIds[it.id] && !it.blocked_reason && it.kind !== 'info');
  const selectedMB = selectedItems.reduce((acc: number, it: any) => acc + (it.size_mb || 0), 0);

  const executeConfirmed = async () => {
    if (selectedItems.length === 0 || !plan?.plan_id) return;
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
      setExecResult(data);
      if (data.succeeded > 0) {
        fireConfettiBurst();
        onToast(t('prompt.executedToast', { count: data.succeeded, mb: data.freed_mb ?? 0 }));
        onExecuted();
      }
    } catch (e: any) {
      setExecResult({ error: e.message || t('prompt.execError') });
    } finally {
      setExecuting(false);
    }
  };

  const freedDisplay =
    (execResult?.freed_mb ?? 0) >= 1024 ? fmtGB(execResult.freed_gb) : `${execResult?.freed_mb ?? 0} MB`;
  const selectedDisplay = selectedMB >= 1024 ? fmtGB(selectedMB / 1024) : `${selectedMB.toFixed(1)} MB`;

  return (
    <div className="mb-5 rounded-2xl border border-blue-200/80 bg-gradient-to-r from-white via-blue-50/30 to-violet-50/30 p-3.5 shadow-xs">
      <div className="flex flex-col sm:flex-row items-stretch sm:items-center gap-2.5">
        <div className="flex items-center gap-2 shrink-0">
          <div className="h-8 w-8 rounded-xl bg-gradient-to-br from-blue-600 to-violet-600 text-white flex items-center justify-center shadow-xs">
            <Cpu className="h-4 w-4" />
          </div>
          <div className="leading-tight">
            <div className="text-[11px] font-extrabold text-slate-900 flex items-center gap-1">
              {t('prompt.title')}
              <Sparkles className="h-3 w-3 text-violet-500" />
            </div>
            <div className="text-[10px] text-slate-500">{t('prompt.subtitle')}</div>
          </div>
        </div>

        <div className="flex-1 flex items-center gap-2">
          <input
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && runPlan()}
            placeholder={t('prompt.placeholder')}
            className="flex-1 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs text-slate-800 outline-none focus:border-blue-400 focus:ring-2 focus:ring-blue-100"
          />
          <button
            disabled={planning}
            onClick={() => runPlan()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-700 disabled:opacity-60 cursor-pointer shrink-0 shadow-xs"
          >
            {planning ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
            {t('prompt.analyze')}
          </button>
        </div>
      </div>

      {/* Quick Section-Specific Preset Chips */}
      <div className="mt-2.5 flex flex-wrap items-center gap-1.5">
        <span className="text-[10px] font-semibold text-slate-400 me-1">{t('prompt.quickPrompts')}</span>
        {presets.map((p) => (
          <button
            key={p}
            onClick={() => runPlan(p)}
            className="rounded-full border border-slate-200/90 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-600 hover:border-blue-300 hover:bg-blue-50 hover:text-blue-700 transition cursor-pointer"
          >
            {p}
          </button>
        ))}
      </div>

      {/* Live Rust Dry-Run Plan Preview & Safe Execution Panel */}
      <AnimatePresence>
        {plan && (
          <motion.div
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: 'auto' }}
            exit={{ opacity: 0, height: 0 }}
            className="mt-3 overflow-hidden"
          >
            <div className="rounded-2xl border border-slate-200 bg-white p-4 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-100 pb-2.5">
                <div className="flex items-center gap-2 text-xs">
                  <Terminal className="h-4 w-4 text-blue-600 shrink-0" />
                  <span className="font-bold text-slate-900">{plan.summary || plan.error}</span>
                  {plan.elapsed_ms !== undefined && <Badge tone="violet">Rust {plan.elapsed_ms}ms</Badge>}
                  {plan.already_deleted_skipped > 0 && (
                    <Badge tone="amber">{t('prompt.alreadyDeletedSkipped', { count: plan.already_deleted_skipped })}</Badge>
                  )}
                </div>
                <button
                  onClick={() => setPlan(null)}
                  className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700 cursor-pointer"
                >
                  <X className="h-4 w-4" />
                </button>
              </div>

              {execResult && (
                <div className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-xs text-blue-900 flex items-center justify-between">
                  <div className="flex items-center gap-2">
                    <CheckCircle2 className="h-4 w-4 text-blue-600 shrink-0" />
                    <span>
                      <strong>{t('prompt.execCompletePrefix')}</strong>{' '}
                      {t('prompt.execCompleteBody', {
                        succeeded: execResult.succeeded || 0,
                        failed: execResult.failed || 0,
                        freed: freedDisplay,
                        ms: execResult.elapsed_ms ?? 0,
                      })}
                    </span>
                  </div>
                </div>
              )}

              {(plan.items || []).length > 0 && (
                <div className="max-h-60 overflow-y-auto space-y-1.5 pe-1">
                  {plan.items.slice(0, 50).map((it: any) => {
                    const isInfo = it.kind === 'info';
                    const blocked = !!it.blocked_reason;
                    const checked = !!selectedIds[it.id];
                    return (
                      <div
                        key={it.id}
                        onClick={() => !isInfo && !blocked && setSelectedIds({ ...selectedIds, [it.id]: !checked })}
                        className={`flex items-center justify-between gap-2 rounded-xl border px-3 py-2 text-xs transition ${
                          blocked
                            ? 'border-violet-100 bg-violet-50/40 opacity-80'
                            : isInfo
                            ? 'border-slate-100 bg-slate-50/60'
                            : checked
                            ? 'border-blue-200 bg-blue-50/30 cursor-pointer'
                            : 'border-slate-100 bg-white cursor-pointer hover:bg-slate-50'
                        }`}
                      >
                        <div className="flex items-center gap-2.5 min-w-0">
                          {!isInfo && !blocked && (
                            <span className="text-blue-600 shrink-0">
                              {checked ? <CheckSquare className="h-4 w-4" /> : <Square className="h-4 w-4 text-slate-300" />}
                            </span>
                          )}
                          {blocked && <ShieldCheck className="h-4 w-4 text-violet-600 shrink-0" />}
                          <div className="min-w-0">
                            <div className="font-semibold text-slate-900 truncate">{it.label}</div>
                            <div className="font-mono text-[10px] text-slate-400 truncate" dir="ltr">{it.target}</div>
                            <div className="text-[10px] text-slate-500">{blocked ? it.blocked_reason : it.reason}</div>
                          </div>
                        </div>
                        <div className="shrink-0 flex items-center gap-1.5">
                          {it.size_mb > 0 && (
                            <Badge tone={blocked ? 'violet' : 'blue'}>
                              {it.size_mb >= 1024 ? fmtGB(it.size_mb / 1024) : `${it.size_mb} MB`}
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
                    <AlertTriangle className="h-4 w-4 text-amber-500 shrink-0" />
                    <span>{t('prompt.selectedSummary', { count: selectedItems.length, size: selectedDisplay })}</span>
                  </div>
                  <button
                    disabled={executing}
                    onClick={executeConfirmed}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 disabled:opacity-60 cursor-pointer shadow-xs"
                  >
                    {executing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Trash2 className="h-3.5 w-3.5" />}
                    {t('prompt.confirmExecute', { count: selectedItems.length })}
                  </button>
                </div>
              )}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
