import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  AlertTriangle, CheckCircle2, ChevronDown, ChevronRight, Download,
  FileCode2, Lock, Music, RefreshCw, RotateCcw, ShieldCheck, Trash2, Upload,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { PageId, ToastVariant, fmtTime } from '../types';
import { Badge, BentoCard } from './UiPrimitives';

function fmtBytes(bytes?: number | null): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  const sign = bytes < 0 ? '-' : '';
  const abs = Math.abs(bytes);
  if (abs >= 1_073_741_824) return `${sign}${(abs / 1_073_741_824).toFixed(2)} GB`;
  if (abs >= 1_048_576) return `${sign}${(abs / 1_048_576).toFixed(1)} MB`;
  if (abs >= 1024) return `${sign}${(abs / 1024).toFixed(0)} KB`;
  return `${sign}${abs} B`;
}

function downloadBlobFile(content: string, filename: string, mime = 'text/plain;charset=utf-8') {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

const SLICE_COLORS = ['#1D4ED8', '#0284C7', '#0D9488', '#D97706', '#64748B', '#475569'];

/* ==================== 15a. PLAIN-LANGUAGE SPACE STORY ==================== */
export interface SpaceStorySlice {
  id: string;
  label: string;
  bytes: number;
  pct_of_used: number;
  plain_explanation: string;
  target_page: string;
}

export interface SpaceStoryResponse {
  headline: string;
  summary_sentences: string[];
  total_used_bytes: number;
  total_capacity_bytes: number;
  reclaimable_bytes: number;
  slices: SpaceStorySlice[];
}

export function SpaceStoryCard({ onNavigate }: { onNavigate: (p: PageId) => void }) {
  const { t } = useI18n();
  const [data, setData] = useState<SpaceStoryResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async (signal?: AbortSignal) => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/space-story', { signal });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      if (!signal?.aborted && json && typeof json === 'object' && Array.isArray(json.slices)) {
        setData(json as SpaceStoryResponse);
      }
    } catch (e: any) {
      if (!signal?.aborted && e?.name !== 'AbortError') {
        setError(e?.message || t('p5.unavailable'));
      }
    } finally {
      if (!signal?.aborted) setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    const controller = new AbortController();
    void load(controller.signal);
    return () => controller.abort();
  }, [load]);

  const validSlices = data?.slices ?? [];

  return (
    <BentoCard
      title={t('p5.storyTitle')}
      subtitle={t('p5.storySub')}
      action={
        <button
          type="button"
          onClick={() => void load()}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p5.refreshBtn')}
        </button>
      }
    >
      {error ? (
        <p className="text-xs text-slate-500">{t('p5.storyOffline')}</p>
      ) : !data ? (
        <p className="text-xs text-slate-500">{loading ? t('p5.loading') : t('p5.storyOffline')}</p>
      ) : (
        <div className="space-y-4 text-xs">
          <div className="flex flex-wrap items-baseline justify-between gap-3">
            <p className="text-sm font-semibold text-slate-900 max-w-2xl">{data.headline}</p>
            <span className="font-mono text-xs text-slate-600 tabular-nums shrink-0" dir="ltr">
              {fmtBytes(data.total_used_bytes)} / {fmtBytes(data.total_capacity_bytes)}
            </span>
          </div>

          {data.summary_sentences.length > 0 && (
            <ul className="space-y-1 text-slate-600">
              {data.summary_sentences.map((s, i) => (
                <li key={i} className="leading-relaxed">{s}</li>
              ))}
            </ul>
          )}

          {validSlices.length > 0 && (
            <div className="space-y-2.5">
              <div
                className="flex h-3 w-full overflow-hidden rounded-full bg-slate-100"
                role="img"
                aria-label={t('p5.storyTitle')}
              >
                {validSlices.map((s, i) => (
                  <div
                    key={s.id}
                    style={{
                      width: `${Math.max(1.5, Math.min(100, Number(s.pct_of_used) || 0))}%`,
                      backgroundColor: SLICE_COLORS[i % SLICE_COLORS.length],
                    }}
                    title={`${s.label}: ${fmtBytes(s.bytes)} (${Number(s.pct_of_used || 0).toFixed(1)}%)`}
                    className="h-full border-e border-white last:border-e-0"
                  />
                ))}
              </div>

              <div className="divide-y divide-slate-100">
                {validSlices.map((s, i) => (
                  <button
                    key={s.id}
                    type="button"
                    onClick={() => onNavigate((s.target_page || 'storage') as PageId)}
                    className="w-full flex flex-wrap items-center justify-between gap-2 py-2 text-start hover:bg-slate-50 rounded-lg px-1.5 transition-colors cursor-pointer"
                  >
                    <div className="flex items-start gap-2.5 min-w-0 flex-1">
                      <span
                        className="mt-1.5 h-2.5 w-2.5 rounded-sm shrink-0"
                        style={{ backgroundColor: SLICE_COLORS[i % SLICE_COLORS.length] }}
                        aria-hidden="true"
                      />
                      <div className="min-w-0">
                        <div className="font-semibold text-slate-900">{s.label}</div>
                        <div className="text-[11px] text-slate-500">{s.plain_explanation}</div>
                      </div>
                    </div>
                    <div className="flex items-center gap-3 shrink-0 tabular-nums font-mono" dir="ltr">
                      <span className="text-slate-500">{Number(s.pct_of_used || 0).toFixed(1)}%</span>
                      <span className="font-semibold text-slate-900">{fmtBytes(s.bytes)}</span>
                    </div>
                  </button>
                ))}
              </div>
            </div>
          )}

          {data.reclaimable_bytes > 0 && (
            <div className="flex flex-wrap items-center justify-between gap-2 pt-2 border-t border-slate-100 text-xs">
              <span className="text-slate-600">
                {t('p5.storyReclaimable', { size: fmtBytes(data.reclaimable_bytes) })}
              </span>
              <button
                type="button"
                onClick={() => onNavigate('cleanup')}
                className="font-semibold text-blue-700 hover:underline cursor-pointer"
              >
                {t('command.openCleanupPlanner')}
              </button>
            </div>
          )}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== 15b. LOCAL OLLAMA AUDITOR (STRICTLY LOOPBACK) ==================== */
interface OllamaStatus {
  available: boolean;
  endpoint: string;
  models: string[];
  local_only: boolean;
}

export function OllamaAuditorPanel() {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState<OllamaStatus | null>(null);
  const [model, setModel] = useState('');
  const [question, setQuestion] = useState('');
  const [loadingStatus, setLoadingStatus] = useState(false);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<{ model: string; prompt_preview: string; advisory: string } | null>(null);

  const checkStatus = useCallback(async () => {
    setLoadingStatus(true);
    setError(null);
    try {
      const res = await apiFetch('/api/phase5/ai/ollama-status');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json: OllamaStatus = await res.json();
      setStatus(json);
      if (Array.isArray(json.models) && json.models.length > 0 && !model) {
        setModel(json.models[0]);
      }
    } catch (e: any) {
      setStatus({ available: false, endpoint: 'http://127.0.0.1:11434', models: [], local_only: true });
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoadingStatus(false);
    }
  }, [model, t]);

  useEffect(() => {
    if (open && status === null) {
      void checkStatus();
    }
  }, [open, status, checkStatus]);

  const runAudit = async () => {
    setRunning(true);
    setError(null);
    setResult(null);
    try {
      const res = await apiFetch('/api/phase5/ai/ollama-audit', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          model: model || undefined,
          question: question.trim() || undefined,
          confirmed: true,
        }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setResult({
        model: String(json.model || model || 'local'),
        prompt_preview: String(json.prompt_preview || ''),
        advisory: String(json.advisory || ''),
      });
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setRunning(false);
    }
  };

  return (
    <section className="rounded-2xl border border-[#ECEAE4] bg-white overflow-hidden">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        className="w-full flex items-center justify-between gap-3 px-5 py-3.5 text-start hover:bg-slate-50/70 transition-colors cursor-pointer"
      >
        <div className="flex flex-wrap items-center gap-2.5 min-w-0">
          <span className="text-sm font-semibold text-slate-900">{t('p5.ollamaTitle')}</span>
          <Badge tone="neutral">
            <Lock className="h-3 w-3" aria-hidden="true" />
            {t('p5.ollamaLocalBadge')}
          </Badge>
        </div>
        {open ? (
          <ChevronDown className="h-4 w-4 text-slate-600 shrink-0" aria-hidden="true" />
        ) : (
          <ChevronRight className="h-4 w-4 text-slate-600 shrink-0 rtl:rotate-180" aria-hidden="true" />
        )}
      </button>

      {open && (
        <div className="border-t border-slate-100 p-5 space-y-3 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2 text-slate-600">
            <p className="max-w-2xl">{t('p5.ollamaSub')}</p>
            <button
              type="button"
              onClick={() => void checkStatus()}
              disabled={loadingStatus}
              className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 font-medium text-slate-700 hover:bg-slate-50 cursor-pointer shrink-0"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${loadingStatus ? 'animate-spin' : ''}`} aria-hidden="true" />
              {t('p5.ollamaCheckBtn')}
            </button>
          </div>

          {status && (
            <div className="flex flex-wrap items-center gap-2 text-[11px]">
              <Badge tone={status.available ? 'blue' : 'neutral'}>
                {status.available ? t('p5.ollamaOnline') : t('p5.ollamaOffline')}
              </Badge>
              <span className="font-mono text-slate-500" dir="ltr">{status.endpoint}</span>
            </div>
          )}

          <div className="flex flex-col sm:flex-row gap-2">
            {status && status.models.length > 0 && (
              <select
                aria-label={t('p5.ollamaModelLabel')}
                value={model}
                onChange={(e) => setModel(e.target.value)}
                className="rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-mono"
                dir="ltr"
              >
                {status.models.map((m) => (
                  <option key={m} value={m}>{m}</option>
                ))}
              </select>
            )}
            <input
              type="text"
              value={question}
              onChange={(e) => setQuestion(e.target.value)}
              placeholder={t('p5.ollamaQuestionPlaceholder')}
              aria-label={t('p5.ollamaQuestionPlaceholder')}
              className="flex-1 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs"
            />
            <button
              type="button"
              disabled={running || !status?.available}
              onClick={() => void runAudit()}
              className="rounded-xl bg-blue-700 px-4 py-2 text-xs font-semibold text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer shrink-0"
            >
              {running ? t('p5.ollamaRunning') : t('p5.ollamaAskBtn')}
            </button>
          </div>

          {error && (
            <div role="alert" className="flex items-center gap-2 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-rose-800">
              <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span>{error}</span>
            </div>
          )}

          {result && (
            <div className="space-y-2 rounded-xl border border-slate-200 bg-slate-50/70 p-3.5">
              <div className="flex items-center justify-between gap-2">
                <span className="font-semibold text-slate-900">{t('p5.ollamaResultLabel')}</span>
                <span className="font-mono text-[11px] text-slate-500" dir="ltr">{result.model}</span>
              </div>
              <p className="whitespace-pre-wrap text-slate-800 leading-relaxed">{result.advisory}</p>
              {result.prompt_preview && (
                <details className="text-[11px] text-slate-500">
                  <summary className="cursor-pointer font-medium hover:text-slate-800">{t('p5.ollamaPromptPreview')}</summary>
                  <pre className="mt-1.5 overflow-x-auto rounded-lg border border-slate-200 bg-white p-2 font-mono text-[10px]" dir="ltr">
                    {result.prompt_preview}
                  </pre>
                </details>
              )}
            </div>
          )}
        </div>
      )}
    </section>
  );
}

/* ==================== 4. SIMILAR AUDIO TAB ==================== */
interface AudioDupItem {
  path: string;
  name: string;
  format: string;
  size_bytes: number;
  duration_secs?: number;
  bitrate_kbps?: number;
  title?: string;
  artist?: string;
  similarity_pct: number;
  is_primary: boolean;
}

interface AudioDupGroup {
  group_id: string;
  match_reason: string;
  reclaimable_bytes: number;
  items: AudioDupItem[];
}

export function SimilarAudioTab({
  onRequestRecycle,
}: {
  onRequestRecycle: (paths: string[]) => void;
}) {
  const { t } = useI18n();
  const [groups, setGroups] = useState<AudioDupGroup[] | null>(null);
  const [scannedFiles, setScannedFiles] = useState(0);
  const [reclaimable, setReclaimable] = useState(0);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const scan = async () => {
    setLoading(true);
    setError(null);
    setSelected(new Set());
    try {
      const res = await apiFetch('/api/phase5/audio/similar-scan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ roots: [], min_age_days: 0 }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      setGroups(Array.isArray(json.groups) ? json.groups : []);
      setScannedFiles(Number(json.scanned_files || 0));
      setReclaimable(Number(json.reclaimable_bytes || 0));
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoading(false);
    }
  };

  const togglePath = (group: AudioDupGroup, path: string, isPrimary: boolean) => {
    if (isPrimary) return;
    const next = new Set(selected);
    if (next.has(path)) {
      next.delete(path);
    } else {
      const selectedInGroup = group.items.filter((it) => next.has(it.path)).length;
      // Strict keep-at-least-one invariant
      if (selectedInGroup >= group.items.length - 1) return;
      next.add(path);
    }
    setSelected(next);
  };

  return (
    <BentoCard
      title={t('p5.audioTitle')}
      subtitle={t('p5.audioSub')}
      action={
        <div className="flex flex-wrap items-center gap-2">
          {selected.size > 0 && (
            <button
              type="button"
              onClick={() => onRequestRecycle(Array.from(selected))}
              className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer"
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
              {t('duplicates.moveSelected', { count: selected.size })}
            </button>
          )}
          <button
            type="button"
            disabled={loading}
            onClick={() => void scan()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-700 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
            {loading ? t('p5.scanning') : t('p5.scanBtn')}
          </button>
        </div>
      }
    >
      {error && (
        <div role="alert" className="mb-3 flex items-center gap-2 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span>{error}</span>
        </div>
      )}
      {groups === null && !loading && !error && (
        <p className="text-xs text-slate-500">{t('p5.audioHint')}</p>
      )}
      {groups !== null && groups.length === 0 && (
        <p className="text-xs text-slate-500">{t('p5.audioEmpty', { count: scannedFiles })}</p>
      )}
      {groups !== null && groups.length > 0 && (
        <div className="space-y-3 text-xs">
          <div className="text-slate-600">
            {t('p5.audioSummary', {
              groups: groups.length,
              files: scannedFiles,
              size: fmtBytes(reclaimable),
            })}
          </div>
          {groups.map((g) => (
            <div key={g.group_id} className="rounded-xl border border-slate-200 bg-slate-50/60 p-3 space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="inline-flex items-center gap-1.5 font-semibold text-slate-900">
                  <Music className="h-3.5 w-3.5 text-blue-600 shrink-0" aria-hidden="true" />
                  {g.match_reason}
                </span>
                <span className="font-mono font-semibold text-slate-700 tabular-nums" dir="ltr">
                  {fmtBytes(g.reclaimable_bytes)}
                </span>
              </div>
              <div className="divide-y divide-slate-200/70 rounded-lg bg-white border border-slate-200/70">
                {g.items.map((it) => (
                  <label
                    key={it.path}
                    className={`flex flex-wrap items-center justify-between gap-2 px-3 py-2 ${it.is_primary ? 'opacity-85' : 'cursor-pointer hover:bg-slate-50'}`}
                  >
                    <div className="flex items-center gap-2.5 min-w-0 flex-1">
                      <input
                        type="checkbox"
                        checked={selected.has(it.path)}
                        disabled={it.is_primary}
                        onChange={() => togglePath(g, it.path, it.is_primary)}
                        aria-label={t('a11y.selectItem', { name: it.name })}
                        className="h-4 w-4 rounded accent-rose-600 shrink-0"
                      />
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-medium text-slate-900 break-all" dir="ltr">
                            {it.title || it.name}
                          </span>
                          <Badge tone={it.is_primary ? 'blue' : 'neutral'}>
                            {it.is_primary ? t('duplicates.recommendedKeep') : it.format.toUpperCase()}
                          </Badge>
                          <span className="font-mono text-[10px] text-slate-500" dir="ltr">
                            {it.similarity_pct}%
                          </span>
                        </div>
                        <div className="font-mono text-[10px] text-slate-500 truncate" dir="ltr">
                          {it.path}
                        </div>
                      </div>
                    </div>
                    <div className="flex items-center gap-3 shrink-0 font-mono text-[11px] text-slate-600 tabular-nums" dir="ltr">
                      {it.bitrate_kbps ? <span>{it.bitrate_kbps} kbps</span> : null}
                      {it.duration_secs ? <span>{Math.round(it.duration_secs)}s</span> : null}
                      <span className="font-semibold text-slate-900">{fmtBytes(it.size_bytes)}</span>
                    </div>
                  </label>
                ))}
              </div>
            </div>
          ))}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== 8 & 13b. QUARANTINE VAULT + DELETE-ON-REBOOT ==================== */
interface QuarantineItem {
  item_id: string;
  session_id: string;
  original_path: string;
  quarantine_path: string;
  volume: string;
  size_bytes: number;
  quarantined_at: string;
  expires_at: string;
  ttl_days: number;
  expired: boolean;
  restorable: boolean;
}

interface RebootDeleteItem {
  path: string;
  queued_at: string;
  size_bytes: number;
  locked_by: string[];
}

export function QuarantineVaultPanel({
  onToast,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [items, setItems] = useState<QuarantineItem[]>([]);
  const [totalBytes, setTotalBytes] = useState(0);
  const [expiredCount, setExpiredCount] = useState(0);
  const [ttlDays, setTtlDays] = useState<number>(14);
  const [stagePath, setStagePath] = useState('');
  const [rebootItems, setRebootItems] = useState<RebootDeleteItem[]>([]);
  const [rebootElevated, setRebootElevated] = useState(false);
  const [rebootPath, setRebootPath] = useState('');
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [qRes, rRes] = await Promise.all([
        apiFetch('/api/phase5/quarantine'),
        apiFetch('/api/phase5/reboot-delete'),
      ]);
      if (qRes.ok) {
        const q = await qRes.json();
        setItems(Array.isArray(q.items) ? q.items : []);
        setTotalBytes(Number(q.total_bytes || 0));
        setExpiredCount(Number(q.expired_count || 0));
      }
      if (rRes.ok) {
        const r = await rRes.json();
        setRebootItems(Array.isArray(r.queued_items) ? r.queued_items : []);
        setRebootElevated(Boolean(r.requires_elevation));
      }
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void load();
  }, [load]);

  const stageFile = async () => {
    const trimmed = stagePath.trim();
    if (!trimmed) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await apiFetch('/api/phase5/quarantine/stage', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ paths: [trimmed], ttl_days: ttlDays, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setStagePath('');
      const msg = t('p5.quarantineStagedToast', { count: Number(json.staged_count || 0) });
      setNotice(msg);
      onToast?.(msg, 'success');
      await load();
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  const restoreItems = async (itemIds: string[]) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await apiFetch('/api/phase5/quarantine/restore', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ item_ids: itemIds, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      const msg = t('p5.quarantineRestoredToast', { count: Number(json.restored_count || 0) });
      setNotice(msg);
      onToast?.(msg, 'success');
      await load();
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  const purgeExpired = async () => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await apiFetch('/api/phase5/quarantine/purge-expired', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      const msg = t('p5.quarantinePurgedToast', {
        count: Number(json.purged_count || 0),
        size: fmtBytes(Number(json.freed_bytes || 0)),
      });
      setNotice(msg);
      onToast?.(msg, 'success');
      await load();
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  const queueRebootDelete = async () => {
    const trimmed = rebootPath.trim();
    if (!trimmed) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await apiFetch('/api/phase5/reboot-delete/queue', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: trimmed, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      setRebootPath('');
      const msg = String(json.message || t('p5.rebootQueuedToast'));
      setNotice(msg);
      onToast?.(msg, 'success');
      await load();
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-4">
      <BentoCard
        title={t('p5.quarantineTitle')}
        subtitle={t('p5.quarantineSub')}
        action={
          <div className="flex flex-wrap items-center gap-2">
            {expiredCount > 0 && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void purgeExpired()}
                className="inline-flex items-center gap-1 rounded-xl bg-rose-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-rose-700 disabled:opacity-50 cursor-pointer"
              >
                <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                {t('p5.quarantinePurgeBtn', { count: expiredCount })}
              </button>
            )}
            <button
              type="button"
              onClick={() => void load()}
              disabled={loading}
              className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
              {t('p5.refreshBtn')}
            </button>
          </div>
        }
      >
        <div className="space-y-3 text-xs">
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              value={stagePath}
              onChange={(e) => setStagePath(e.target.value)}
              placeholder={t('p5.quarantineStagePlaceholder')}
              aria-label={t('p5.quarantineStagePlaceholder')}
              className="flex-1 min-w-[200px] rounded-xl border border-slate-200 bg-white px-3 py-1.5 font-mono text-[11px]"
              dir="ltr"
            />
            <select
              aria-label={t('p5.quarantineTtlLabel')}
              value={ttlDays}
              onChange={(e) => setTtlDays(Number(e.target.value) || 14)}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs"
            >
              <option value={7}>{t('p5.ttlDays', { days: 7 })}</option>
              <option value={14}>{t('p5.ttlDays', { days: 14 })}</option>
              <option value={30}>{t('p5.ttlDays', { days: 30 })}</option>
            </select>
            <button
              type="button"
              disabled={busy || !stagePath.trim()}
              onClick={() => void stageFile()}
              className="rounded-xl bg-blue-700 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
            >
              {t('p5.quarantineStageBtn')}
            </button>
          </div>

          <div className="flex flex-wrap items-center gap-3 text-slate-600 tabular-nums">
            <span>{t('p5.quarantineTotalItems', { count: items.length })}</span>
            <span className="font-mono" dir="ltr">{fmtBytes(totalBytes)}</span>
            {expiredCount > 0 && <Badge tone="amber">{t('p5.quarantineExpiredBadge', { count: expiredCount })}</Badge>}
          </div>

          {error && (
            <div role="alert" className="flex items-center gap-2 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-rose-800">
              <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span>{error}</span>
            </div>
          )}
          {notice && (
            <div role="status" className="flex items-center gap-2 rounded-xl border border-blue-200 bg-blue-50/70 px-3 py-2 text-blue-900">
              <CheckCircle2 className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span>{notice}</span>
            </div>
          )}

          {items.length === 0 ? (
            <p className="text-slate-500">{t('p5.quarantineEmpty')}</p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="border-b border-slate-200 text-slate-500">
                    <th className="py-2 pe-3 font-semibold">{t('undo.colPath')}</th>
                    <th className="py-2 pe-3 font-semibold text-end">{t('undo.colSize')}</th>
                    <th className="py-2 pe-3 font-semibold">{t('p5.quarantineExpiresCol')}</th>
                    <th className="py-2 font-semibold text-end">{t('undo.colRestore')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-100">
                  {items.map((it) => (
                    <tr key={it.item_id}>
                      <td className="py-2 pe-3 max-w-md">
                        <div className="font-mono text-[11px] text-slate-800 break-all" dir="ltr">{it.original_path}</div>
                        <div className="text-[10px] text-slate-500" dir="ltr">{it.volume} · {it.ttl_days}d</div>
                      </td>
                      <td className="py-2 pe-3 font-mono text-end tabular-nums" dir="ltr">{fmtBytes(it.size_bytes)}</td>
                      <td className="py-2 pe-3">
                        <Badge tone={it.expired ? 'amber' : 'neutral'}>
                          <span dir="ltr">{fmtTime(it.expires_at)}</span>
                        </Badge>
                      </td>
                      <td className="py-2 text-end">
                        <button
                          type="button"
                          disabled={busy || !it.restorable}
                          onClick={() => void restoreItems([it.item_id])}
                          className="inline-flex items-center gap-1 rounded-lg border border-blue-200 bg-blue-50 px-2.5 py-1 text-[11px] font-semibold text-blue-700 hover:bg-blue-100 disabled:opacity-50 cursor-pointer"
                        >
                          <RotateCcw className="h-3 w-3" aria-hidden="true" />
                          {t('undo.restoreItem')}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      </BentoCard>

      <BentoCard
        title={t('p5.rebootTitle')}
        subtitle={t('p5.rebootSub')}
        action={rebootElevated ? <Badge tone="amber">{t('common.adminRequired')}</Badge> : undefined}
      >
        <div className="space-y-3 text-xs">
          <div className="flex flex-wrap gap-2">
            <input
              type="text"
              value={rebootPath}
              onChange={(e) => setRebootPath(e.target.value)}
              placeholder={t('p5.rebootPlaceholder')}
              aria-label={t('p5.rebootPlaceholder')}
              className="flex-1 min-w-[200px] rounded-xl border border-slate-200 bg-white px-3 py-1.5 font-mono text-[11px]"
              dir="ltr"
            />
            <button
              type="button"
              disabled={busy || !rebootPath.trim()}
              onClick={() => void queueRebootDelete()}
              className="rounded-xl border border-slate-300 bg-white px-3.5 py-1.5 text-xs font-semibold text-slate-800 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
            >
              {t('p5.rebootQueueBtn')}
            </button>
          </div>
          {rebootItems.length === 0 ? (
            <p className="text-slate-500">{t('p5.rebootEmpty')}</p>
          ) : (
            <ul className="divide-y divide-slate-100">
              {rebootItems.map((it) => (
                <li key={it.path} className="flex flex-wrap items-center justify-between gap-2 py-2">
                  <div className="min-w-0 flex-1">
                    <div className="font-mono text-[11px] text-slate-800 break-all" dir="ltr">{it.path}</div>
                    {it.locked_by.length > 0 && (
                      <div className="text-[10px] text-slate-500">{it.locked_by.join(', ')}</div>
                    )}
                  </div>
                  <span className="font-mono text-[11px] text-slate-600 tabular-nums" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      </BentoCard>
    </div>
  );
}

/* ==================== 13a. EXPORT POWERSHELL PLAN (.PS1) ==================== */
export function ExportPs1PlanButton({
  planId,
  paths,
  onToast,
}: {
  planId?: string;
  paths?: string[];
  onToast?: (msg: string, variant?: ToastVariant) => void;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);

  const handleExport = async () => {
    setBusy(true);
    try {
      const res = await apiFetch('/api/phase5/plan/export-ps1', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ plan_id: planId, paths }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error || typeof json.script !== 'string') {
        throw new Error(json.error || `HTTP ${res.status}`);
      }
      downloadBlobFile(json.script, json.filename || 'atlas-cleanup-plan.ps1');
      onToast?.(t('p5.ps1ExportedToast', { count: Number(json.item_count || 0) }), 'success');
    } catch (e: any) {
      onToast?.(e?.message || t('p5.unavailable'), 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <button
      type="button"
      disabled={busy}
      onClick={() => void handleExport()}
      className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
    >
      <FileCode2 className="h-3.5 w-3.5" aria-hidden="true" />
      {busy ? t('p5.loading') : t('p5.exportPs1Btn')}
    </button>
  );
}

/* ==================== 12b. PROFILE TOML EXPORT / IMPORT ==================== */
export function ProfileTomlCard({
  onToast,
  onImported,
}: {
  onToast?: (msg: string, variant?: ToastVariant) => void;
  onImported?: (saved: any) => void;
}) {
  const { t } = useI18n();
  const inputRef = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  const exportProfile = async () => {
    setBusy(true);
    setError(null);
    setStatusMsg(null);
    try {
      const res = await apiFetch('/api/phase5/profile/export');
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error || typeof json.toml !== 'string') {
        throw new Error(json.error || `HTTP ${res.status}`);
      }
      downloadBlobFile(json.toml, json.filename || 'atlas-profile.toml', 'application/toml;charset=utf-8');
      const msg = t('p5.profileExportOk');
      setStatusMsg(msg);
      onToast?.(msg, 'success');
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  const handleFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    setBusy(true);
    setError(null);
    setStatusMsg(null);
    try {
      const toml = await file.text();
      const res = await apiFetch('/api/phase5/profile/import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ toml, confirmed: true }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok || json.error) throw new Error(json.error || `HTTP ${res.status}`);
      if (json.settings && typeof json.settings === 'object') {
        onImported?.(json.settings);
      }
      const msg = t('p5.profileImportOk', { count: Number(json.imported_exclusions_count || 0) });
      setStatusMsg(msg);
      onToast?.(msg, 'success');
    } catch (e: any) {
      setError(e?.message || t('p5.unavailable'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <BentoCard title={t('p5.profileTitle')} subtitle={t('p5.profileSub')}>
      <div className="space-y-3 text-xs">
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={() => void exportProfile()}
            className="inline-flex items-center gap-1.5 rounded-xl bg-blue-700 px-3.5 py-2 text-xs font-semibold text-white hover:bg-blue-800 disabled:opacity-50 cursor-pointer"
          >
            <Download className="h-3.5 w-3.5" aria-hidden="true" />
            {t('p5.profileExportBtn')}
          </button>
          <input
            ref={inputRef}
            type="file"
            accept=".toml,text/plain"
            aria-label={t('p5.profileImportBtn')}
            onChange={(e) => void handleFile(e)}
            className="sr-only"
          />
          <button
            type="button"
            disabled={busy}
            onClick={() => inputRef.current?.click()}
            className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer"
          >
            <Upload className="h-3.5 w-3.5" aria-hidden="true" />
            {t('p5.profileImportBtn')}
          </button>
          <span className="inline-flex items-center gap-1 text-[11px] text-slate-500">
            <ShieldCheck className="h-3.5 w-3.5 text-blue-600" aria-hidden="true" />
            atlas-profile.toml
          </span>
        </div>
        {error && (
          <div role="alert" className="flex items-center gap-2 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-rose-800">
            <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{error}</span>
          </div>
        )}
        {statusMsg && (
          <div role="status" className="rounded-xl border border-blue-200 bg-blue-50/70 px-3 py-2 text-blue-900">
            {statusMsg}
          </div>
        )}
      </div>
    </BentoCard>
  );
}
