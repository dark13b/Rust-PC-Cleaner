import React, { useCallback, useState } from 'react';
import {
  AlertTriangle, Box, Camera, Film, Globe, MessageSquare,
  Music, RefreshCw, ShieldCheck,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { Badge, RiskBadge } from './UiPrimitives';

const DEFAULT_CAP = 8;

function fmtBytes(bytes?: number | null): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  const sign = bytes < 0 ? '-' : '';
  const abs = Math.abs(bytes);
  if (abs >= 1_073_741_824) return `${sign}${(abs / 1_073_741_824).toFixed(2)} GB`;
  if (abs >= 1_048_576) return `${sign}${(abs / 1_048_576).toFixed(1)} MB`;
  if (abs >= 1024) return `${sign}${(abs / 1024).toFixed(0)} KB`;
  return `${sign}${abs} B`;
}

export interface ProCleanersSummary {
  browsers?: {
    honest_pledge?: string;
    items: { browser: string; cache_kind: string; path: string; size_bytes: number; locked_files_skipped: number }[];
  };
  messaging?: {
    protected_note?: string;
    items: { app: string; cache_kind: string; path: string; size_bytes: number; risk: string }[];
  };
  daw_audio?: { app: string; kind: string; path: string; size_bytes: number; risk: string }[];
  video_motion?: { app: string; kind: string; path: string; size_bytes: number; risk: string }[];
  photo_raw_helper?: {
    lightroom_caches: { path: string; size_bytes: number; age_days: number }[];
    raw_jpeg_pairs: { raw_master_path: string; jpeg_sibling_path: string; jpeg_bytes: number; risk: string }[];
    orphan_xmp_sidecars: { path: string; size_bytes: number; risk: string }[];
  };
  cad_3d_slicers?: { app: string; path: string; size_bytes: number; risk: string }[];
}

function ShowMoreRow({
  total,
  shown,
  onMore,
}: {
  total: number;
  shown: number;
  onMore: () => void;
}) {
  const { t } = useI18n();
  if (total <= shown) return null;
  return (
    <div className="pt-2">
      <button
        type="button"
        onClick={onMore}
        className="text-xs font-medium text-blue-700 hover:underline cursor-pointer"
      >
        {t('duplicates.showMore')} ({shown}/{total})
      </button>
    </div>
  );
}

/* ==================== #125 BROWSER CACHE-ONLY ==================== */
export function BrowserCacheOnlyCard({ data }: { data?: ProCleanersSummary['browsers'] }) {
  const { t } = useI18n();
  const [limit, setLimit] = useState(DEFAULT_CAP);
  const items = Array.isArray(data?.items) ? data.items : [];
  const pledge = data?.honest_pledge || t('p4.browserPledgeFallback');

  return (
    <section className="py-4 border-b border-[#E6E4DF] min-w-0">
      <div className="flex flex-wrap items-center justify-between gap-2 mb-2">
        <div className="flex flex-wrap items-center gap-2 min-w-0">
          <h4 className="text-sm font-semibold text-slate-900">{t('p4.browserTitle')}</h4>
          <span
            className="inline-flex items-center gap-1 text-[11px] font-medium text-slate-600"
            title={pledge}
          >
            <ShieldCheck className="h-3.5 w-3.5 text-slate-500" aria-hidden="true" />
            {t('p4.honestLimitsBadge')}
          </span>
        </div>
      </div>

      {items.length === 0 ? (
        <p className="text-xs text-slate-500">{t('p4.browserEmpty')}</p>
      ) : (
        <div className="divide-y divide-[#E6E4DF] text-xs min-w-0">
          {items.slice(0, limit).map((it) => (
            <div key={it.path} className="py-2.5 min-w-0 space-y-0.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2 min-w-0">
                  <Globe className="h-3.5 w-3.5 text-slate-500 shrink-0" aria-hidden="true" />
                  <span className="font-medium text-slate-900">{it.browser}</span>
                  <span className="text-[11px] text-slate-500">{it.cache_kind}</span>
                  {it.locked_files_skipped > 0 && (
                    <Badge tone="amber">{t('p4.browserLockedSkipped', { count: it.locked_files_skipped })}</Badge>
                  )}
                </div>
                <span className="font-mono font-medium text-slate-900 tabular-nums shrink-0" dir="ltr">
                  {fmtBytes(it.size_bytes)}
                </span>
              </div>
              <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{it.path}</div>
            </div>
          ))}
          <ShowMoreRow total={items.length} shown={limit} onMore={() => setLimit((n) => n + DEFAULT_CAP)} />
        </div>
      )}
    </section>
  );
}

/* ==================== #129 MESSAGING MEDIA CACHES ==================== */
export function MessagingCacheCard({ data }: { data?: ProCleanersSummary['messaging'] }) {
  const { t } = useI18n();
  const [limit, setLimit] = useState(DEFAULT_CAP);
  const items = Array.isArray(data?.items) ? data.items : [];
  const note = data?.protected_note || t('p4.messagingProtectedFallback');

  return (
    <section className="py-4 border-b border-[#E6E4DF] min-w-0">
      <div className="flex flex-wrap items-center justify-between gap-2 mb-2">
        <h4 className="text-sm font-semibold text-slate-900" title={note}>{t('p4.messagingTitle')}</h4>
      </div>

      {items.length === 0 ? (
        <p className="text-xs text-slate-500">{t('p4.messagingEmpty')}</p>
      ) : (
        <div className="divide-y divide-[#E6E4DF] text-xs min-w-0">
          {items.slice(0, limit).map((it) => (
            <div key={it.path} className="py-2.5 min-w-0 space-y-0.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2 min-w-0">
                  <MessageSquare className="h-3.5 w-3.5 text-slate-500 shrink-0" aria-hidden="true" />
                  <span className="font-medium text-slate-900">{it.app}</span>
                  <span className="text-[11px] text-slate-500">{it.cache_kind}</span>
                  <RiskBadge risk={it.risk} />
                </div>
                <span className="font-mono font-medium text-slate-900 tabular-nums shrink-0" dir="ltr">
                  {fmtBytes(it.size_bytes)}
                </span>
              </div>
              <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{it.path}</div>
            </div>
          ))}
          <ShowMoreRow total={items.length} shown={limit} onMore={() => setLimit((n) => n + DEFAULT_CAP)} />
        </div>
      )}
    </section>
  );
}

/* ==================== #126, #127, #132 CREATIVE & CAD ==================== */
export function CreativeProCleanersCard({
  dawAudio,
  videoMotion,
  cadSlicers,
}: {
  dawAudio?: ProCleanersSummary['daw_audio'];
  videoMotion?: ProCleanersSummary['video_motion'];
  cadSlicers?: ProCleanersSummary['cad_3d_slicers'];
}) {
  const { t } = useI18n();
  const [limit, setLimit] = useState(DEFAULT_CAP);
  const daw = Array.isArray(dawAudio) ? dawAudio : [];
  const video = Array.isArray(videoMotion) ? videoMotion : [];
  const cad = Array.isArray(cadSlicers) ? cadSlicers : [];
  const combined = [
    ...daw.map((it) => ({ ...it, group: 'daw' as const })),
    ...video.map((it) => ({ ...it, group: 'video' as const })),
    ...cad.map((it) => ({ ...it, kind: '', group: 'cad' as const })),
  ];

  return (
    <section className="py-4 border-b border-[#E6E4DF] min-w-0">
      <div className="flex flex-wrap items-center justify-between gap-2 mb-2">
        <h4 className="text-sm font-semibold text-slate-900">{t('p4.creativeTitle')}</h4>
      </div>
      {combined.length === 0 ? (
        <p className="text-xs text-slate-500">{t('p4.creativeEmpty')}</p>
      ) : (
        <div className="divide-y divide-[#E6E4DF] text-xs min-w-0">
          {combined.slice(0, limit).map((it) => {
            const Icon = it.group === 'daw' ? Music : it.group === 'video' ? Film : Box;
            return (
              <div key={it.path} className="py-2.5 min-w-0 space-y-0.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2 min-w-0">
                    <Icon className="h-3.5 w-3.5 text-slate-500 shrink-0" aria-hidden="true" />
                    <span className="font-medium text-slate-900">{it.app}</span>
                    {it.kind && <span className="text-[11px] text-slate-500">{it.kind}</span>}
                    <RiskBadge risk={it.risk} />
                  </div>
                  <span className="font-mono font-medium text-slate-900 tabular-nums shrink-0" dir="ltr">
                    {fmtBytes(it.size_bytes)}
                  </span>
                </div>
                <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{it.path}</div>
              </div>
            );
          })}
          <ShowMoreRow total={combined.length} shown={limit} onMore={() => setLimit((n) => n + DEFAULT_CAP)} />
        </div>
      )}
    </section>
  );
}

/* ==================== #128 PHOTO RAW+JPEG & LIGHTROOM ==================== */
export function PhotoRawPairHelperCard({ data }: { data?: ProCleanersSummary['photo_raw_helper'] }) {
  const { t } = useI18n();
  const [limit, setLimit] = useState(DEFAULT_CAP);
  const lr = Array.isArray(data?.lightroom_caches) ? data.lightroom_caches : [];
  const pairs = Array.isArray(data?.raw_jpeg_pairs) ? data.raw_jpeg_pairs : [];
  const xmp = Array.isArray(data?.orphan_xmp_sidecars) ? data.orphan_xmp_sidecars : [];
  const hasAny = lr.length > 0 || pairs.length > 0 || xmp.length > 0;

  return (
    <section className="py-4 min-w-0">
      <div className="flex flex-wrap items-center justify-between gap-2 mb-2">
        <h4 className="text-sm font-semibold text-slate-900">{t('p4.photoTitle')}</h4>
      </div>
      {!hasAny ? (
        <p className="text-xs text-slate-500">{t('p4.photoEmpty')}</p>
      ) : (
        <div className="divide-y divide-[#E6E4DF] text-xs min-w-0">
          {lr.slice(0, limit).map((it) => (
            <div key={it.path} className="flex flex-wrap items-center justify-between gap-2 py-2.5 min-w-0">
              <div className="flex items-center gap-2 min-w-0 flex-1">
                <Camera className="h-3.5 w-3.5 text-slate-500 shrink-0" aria-hidden="true" />
                <span className="font-mono text-[11px] text-slate-700 break-all min-w-0" dir="ltr">{it.path}</span>
              </div>
              <div className="flex items-center gap-3 shrink-0 tabular-nums">
                <span className="text-[11px] text-slate-500">{t('common.daysAgo', { days: it.age_days })}</span>
                <span className="font-mono font-medium text-slate-900" dir="ltr">{fmtBytes(it.size_bytes)}</span>
              </div>
            </div>
          ))}

          {pairs.slice(0, limit).map((p) => (
            <div key={p.jpeg_sibling_path} className="py-2.5 min-w-0 space-y-1">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <RiskBadge risk={p.risk} />
                <span className="font-mono font-medium text-slate-900 tabular-nums shrink-0" dir="ltr">
                  {fmtBytes(p.jpeg_bytes)}
                </span>
              </div>
              <div className="text-[11px] text-slate-700 break-all">
                <span className="text-slate-500">{t('p4.rawMaster')}: </span>
                <span className="font-mono" dir="ltr">{p.raw_master_path}</span>
              </div>
              <div className="text-[11px] text-slate-700 break-all">
                <span className="text-slate-500">{t('p4.jpegSibling')}: </span>
                <span className="font-mono" dir="ltr">{p.jpeg_sibling_path}</span>
              </div>
            </div>
          ))}

          {xmp.slice(0, limit).map((it) => (
            <div key={it.path} className="flex flex-wrap items-center justify-between gap-2 py-2.5 min-w-0">
              <span className="font-mono text-[11px] text-slate-700 break-all min-w-0 flex-1" dir="ltr">{it.path}</span>
              <div className="flex items-center gap-2 shrink-0 tabular-nums">
                <RiskBadge risk={it.risk} />
                <span className="font-mono font-medium text-slate-900" dir="ltr">{fmtBytes(it.size_bytes)}</span>
              </div>
            </div>
          ))}

          <ShowMoreRow
            total={Math.max(lr.length, pairs.length, xmp.length)}
            shown={limit}
            onMore={() => setLimit((n) => n + DEFAULT_CAP)}
          />
        </div>
      )}
    </section>
  );
}

export function Phase4ProPanels({ initialData = null }: { initialData?: ProCleanersSummary | null }) {
  const { t } = useI18n();
  const [data, setData] = useState<ProCleanersSummary | null>(initialData);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await apiFetch('/api/pro/cleaners-summary');
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      setData(await res.json());
    } catch (e: any) {
      setError(e?.message || t('p4.unavailable'));
    } finally {
      setLoading(false);
    }
  }, [t]);

  return (
    <section className="border-t border-[#E6E4DF] pt-5 min-w-0">
      <div className="flex flex-wrap items-center justify-between gap-3 mb-2 min-w-0">
        <h3 className="text-sm font-semibold text-slate-900">{t('p4.proSectionTitle')}</h3>
        <button
          type="button"
          onClick={load}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:opacity-50 cursor-pointer shrink-0"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p4.scanBtn')}
        </button>
      </div>

      {error && (
        <div role="alert" className="mb-3 flex items-center gap-2 text-xs text-rose-700 py-2">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="break-all">{error}</span>
        </div>
      )}

      {loading && !data && (
        <div role="status" className="flex items-center gap-2 py-2 text-xs text-slate-500">
          <RefreshCw className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
          {t('p4.loading')}
        </div>
      )}

      {data && (
        <div className="min-w-0">
          <BrowserCacheOnlyCard data={data.browsers} />
          <MessagingCacheCard data={data.messaging} />
          <CreativeProCleanersCard
            dawAudio={data.daw_audio}
            videoMotion={data.video_motion}
            cadSlicers={data.cad_3d_slicers}
          />
          <PhotoRawPairHelperCard data={data.photo_raw_helper} />
        </div>
      )}
    </section>
  );
}
