import React, { useCallback, useState } from 'react';
import {
  AlertTriangle, Box, Camera, Film, Globe, MessageSquare,
  Music, RefreshCw, ShieldCheck,
} from 'lucide-react';
import { apiFetch } from '../api';
import { useI18n } from '../i18n';
import { Badge, BentoCard, RiskBadge } from './UiPrimitives';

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

/* ==================== #125 BROWSER CACHE-ONLY ==================== */
export function BrowserCacheOnlyCard({ data }: { data?: ProCleanersSummary['browsers'] }) {
  const { t } = useI18n();
  const items = Array.isArray(data?.items) ? data.items : [];
  const pledge = data?.honest_pledge || t('p4.browserPledgeFallback');

  return (
    <BentoCard
      title={t('p4.browserTitle')}
      subtitle={t('p4.browserSub')}
      action={<Badge tone="blue"><ShieldCheck className="h-3 w-3" aria-hidden="true" />{t('p4.honestLimitsBadge')}</Badge>}
    >
      <div className="space-y-2.5 text-xs min-w-0">
        <div className="flex items-start gap-2 rounded-xl border border-blue-200 bg-blue-50/70 p-2.5 text-[11px] text-blue-900">
          <ShieldCheck className="h-4 w-4 text-blue-600 shrink-0 mt-0.5" aria-hidden="true" />
          <span className="break-words min-w-0">{pledge}</span>
        </div>

        {items.length === 0 ? (
          <p className="text-[11px] text-slate-500">{t('p4.browserEmpty')}</p>
        ) : (
          <div className="space-y-1.5">
            {items.map((it) => (
              <div key={it.path} className="rounded-lg border border-slate-200 bg-white p-2.5 min-w-0 space-y-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Globe className="h-3.5 w-3.5 text-blue-600 shrink-0" aria-hidden="true" />
                    <span className="font-semibold text-slate-900">{it.browser}</span>
                    <Badge tone="neutral">{it.cache_kind}</Badge>
                    {it.locked_files_skipped > 0 && (
                      <Badge tone="amber">{t('p4.browserLockedSkipped', { count: it.locked_files_skipped })}</Badge>
                    )}
                  </div>
                  <span className="font-mono font-semibold text-slate-900 shrink-0" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                </div>
                <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{it.path}</div>
              </div>
            ))}
          </div>
        )}
      </div>
    </BentoCard>
  );
}

/* ==================== #129 MESSAGING MEDIA CACHES ==================== */
export function MessagingCacheCard({ data }: { data?: ProCleanersSummary['messaging'] }) {
  const { t } = useI18n();
  const items = Array.isArray(data?.items) ? data.items : [];
  const note = data?.protected_note || t('p4.messagingProtectedFallback');

  return (
    <BentoCard title={t('p4.messagingTitle')} subtitle={t('p4.messagingSub')}>
      <div className="space-y-2.5 text-xs min-w-0">
        <div className="flex items-start gap-2 rounded-xl border border-violet-200 bg-violet-50/70 p-2.5 text-[11px] text-violet-900">
          <ShieldCheck className="h-4 w-4 text-violet-600 shrink-0 mt-0.5" aria-hidden="true" />
          <span className="break-words min-w-0">{note}</span>
        </div>

        {items.length === 0 ? (
          <p className="text-[11px] text-slate-500">{t('p4.messagingEmpty')}</p>
        ) : (
          <div className="space-y-1.5">
            {items.map((it) => (
              <div key={it.path} className="rounded-lg border border-slate-200 bg-white p-2.5 min-w-0 space-y-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <MessageSquare className="h-3.5 w-3.5 text-violet-600 shrink-0" aria-hidden="true" />
                    <span className="font-semibold text-slate-900">{it.app}</span>
                    <Badge tone="neutral">{it.cache_kind}</Badge>
                    <RiskBadge risk={it.risk} />
                  </div>
                  <span className="font-mono font-semibold text-slate-900 shrink-0" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                </div>
                <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{it.path}</div>
              </div>
            ))}
          </div>
        )}
      </div>
    </BentoCard>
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
  const daw = Array.isArray(dawAudio) ? dawAudio : [];
  const video = Array.isArray(videoMotion) ? videoMotion : [];
  const cad = Array.isArray(cadSlicers) ? cadSlicers : [];
  const hasAny = daw.length > 0 || video.length > 0 || cad.length > 0;

  return (
    <BentoCard title={t('p4.creativeTitle')} subtitle={t('p4.creativeSub')}>
      {!hasAny ? (
        <p className="text-[11px] text-slate-500">{t('p4.creativeEmpty')}</p>
      ) : (
        <div className="space-y-3 text-xs min-w-0">
          {daw.length > 0 && (
            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5 font-semibold text-slate-800">
                <Music className="h-3.5 w-3.5 text-amber-600 shrink-0" aria-hidden="true" />
                {t('p4.dawTitle')}
              </div>
              {daw.map((it) => (
                <div key={it.path} className="rounded-lg border border-slate-200 bg-white p-2 min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="font-semibold text-slate-900">{it.app}</span>
                      <Badge tone="neutral">{it.kind}</Badge>
                      <RiskBadge risk={it.risk} />
                    </div>
                    <span className="font-mono font-semibold shrink-0" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                  </div>
                  <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{it.path}</div>
                </div>
              ))}
            </div>
          )}

          {video.length > 0 && (
            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5 font-semibold text-slate-800">
                <Film className="h-3.5 w-3.5 text-rose-600 shrink-0" aria-hidden="true" />
                {t('p4.videoTitle')}
              </div>
              {video.map((it) => (
                <div key={it.path} className="rounded-lg border border-slate-200 bg-white p-2 min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="font-semibold text-slate-900">{it.app}</span>
                      <Badge tone="neutral">{it.kind}</Badge>
                      <RiskBadge risk={it.risk} />
                    </div>
                    <span className="font-mono font-semibold shrink-0" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                  </div>
                  <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{it.path}</div>
                </div>
              ))}
            </div>
          )}

          {cad.length > 0 && (
            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5 font-semibold text-slate-800">
                <Box className="h-3.5 w-3.5 text-blue-600 shrink-0" aria-hidden="true" />
                {t('p4.cadTitle')}
              </div>
              {cad.map((it) => (
                <div key={it.path} className="rounded-lg border border-slate-200 bg-white p-2 min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="font-semibold text-slate-900">{it.app}</span>
                      <RiskBadge risk={it.risk} />
                    </div>
                    <span className="font-mono font-semibold shrink-0" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                  </div>
                  <div className="font-mono text-[10px] text-slate-500 break-all" dir="ltr">{it.path}</div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </BentoCard>
  );
}

/* ==================== #128 PHOTO RAW+JPEG & LIGHTROOM ==================== */
export function PhotoRawPairHelperCard({ data }: { data?: ProCleanersSummary['photo_raw_helper'] }) {
  const { t } = useI18n();
  const lr = Array.isArray(data?.lightroom_caches) ? data.lightroom_caches : [];
  const pairs = Array.isArray(data?.raw_jpeg_pairs) ? data.raw_jpeg_pairs : [];
  const xmp = Array.isArray(data?.orphan_xmp_sidecars) ? data.orphan_xmp_sidecars : [];
  const hasAny = lr.length > 0 || pairs.length > 0 || xmp.length > 0;

  return (
    <BentoCard title={t('p4.photoTitle')} subtitle={t('p4.photoSub')}>
      {!hasAny ? (
        <p className="text-[11px] text-slate-500">{t('p4.photoEmpty')}</p>
      ) : (
        <div className="space-y-3 text-xs min-w-0">
          {lr.length > 0 && (
            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5 font-semibold text-slate-800">
                <Camera className="h-3.5 w-3.5 text-blue-600 shrink-0" aria-hidden="true" />
                {t('p4.lightroomCaches')}
              </div>
              {lr.map((it) => (
                <div key={it.path} className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-200 bg-white p-2 min-w-0">
                  <span className="font-mono text-[10px] text-slate-700 break-all min-w-0 flex-1" dir="ltr">{it.path}</span>
                  <div className="flex items-center gap-1.5 shrink-0">
                    <Badge tone="neutral">{t('common.daysAgo', { days: it.age_days })}</Badge>
                    <span className="font-mono font-semibold" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                  </div>
                </div>
              ))}
            </div>
          )}

          {pairs.length > 0 && (
            <div className="space-y-1.5">
              <div className="font-semibold text-slate-800">{t('p4.rawPairs')}</div>
              {pairs.map((p) => (
                <div key={p.jpeg_sibling_path} className="rounded-lg border border-amber-200 bg-amber-50/40 p-2 min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <RiskBadge risk={p.risk} />
                    <span className="font-mono font-semibold shrink-0" dir="ltr">{fmtBytes(p.jpeg_bytes)}</span>
                  </div>
                  <div className="text-[10px] text-slate-700 break-all">
                    <strong>{t('p4.rawMaster')}:</strong> <span className="font-mono" dir="ltr">{p.raw_master_path}</span>
                  </div>
                  <div className="text-[10px] text-slate-700 break-all">
                    <strong>{t('p4.jpegSibling')}:</strong> <span className="font-mono" dir="ltr">{p.jpeg_sibling_path}</span>
                  </div>
                </div>
              ))}
            </div>
          )}

          {xmp.length > 0 && (
            <div className="space-y-1.5">
              <div className="font-semibold text-slate-800">{t('p4.orphanXmp')}</div>
              {xmp.map((it) => (
                <div key={it.path} className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-200 bg-white p-2 min-w-0">
                  <span className="font-mono text-[10px] text-slate-700 break-all min-w-0 flex-1" dir="ltr">{it.path}</span>
                  <div className="flex items-center gap-1.5 shrink-0">
                    <RiskBadge risk={it.risk} />
                    <span className="font-mono font-semibold" dir="ltr">{fmtBytes(it.size_bytes)}</span>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </BentoCard>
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
    <div className="space-y-4 min-w-0">
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-slate-200/80 bg-white p-4 min-w-0">
        <div className="min-w-0">
          <h3 className="text-[15px] font-semibold tracking-tight text-slate-900">{t('p4.proSectionTitle')}</h3>
          <p className="mt-0.5 text-xs text-slate-500">{t('p4.proSectionSub')}</p>
        </div>
        <button
          type="button"
          onClick={load}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-xl border border-blue-200 bg-blue-50 px-3 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 disabled:opacity-50 cursor-pointer shrink-0"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
          {t('p4.scanBtn')}
        </button>
      </div>

      {error && (
        <div role="alert" className="flex items-center gap-2 rounded-xl border border-rose-200 bg-rose-50 p-3 text-xs text-rose-800">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="break-all">{error}</span>
        </div>
      )}

      {!data && !loading && !error && (
        <p className="px-1 text-xs text-slate-500">{t('p4.proEmpty')}</p>
      )}

      {loading && !data && (
        <div role="status" className="flex items-center gap-2 px-1 py-2 text-xs text-slate-500">
          <RefreshCw className="h-4 w-4 animate-spin text-blue-600" aria-hidden="true" />
          {t('p4.loading')}
        </div>
      )}

      {data && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4 min-w-0">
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
    </div>
  );
}
