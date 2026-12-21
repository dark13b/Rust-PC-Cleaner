import React, { useMemo, useState } from 'react';
import { Download, Trash2, CheckCircle2, RefreshCw } from 'lucide-react';
import { usePathVerification } from '../components/usePathVerification';
import { CommonProps, exportCSV, fmtGB, fmtTime } from '../types';
import { useI18n } from '../i18n';
import { Badge, BentoCard, FreshnessBar, PathActions } from '../components/UiPrimitives';
import { CloudFootprintCard, ForensicsCard } from '../components/Phase3ScanPanels';
import { useFileTableRows } from '../components/VirtualList';

export function FileIntelligencePage({
  bundle,
  favorites,
  onToggleFavorite,
  onInspectPath,
  onRequestRecycle,
}: CommonProps) {
  const { t } = useI18n();
  const st = bundle.storage || {};
  const unnec = bundle.unnecessary_files || {};
  const [catFilter, setCatFilter] = useState('All');
  const [query, setQuery] = useState('');
  const [sortBy, setSortBy] = useState<'size' | 'mtime' | 'name'>('size');
  const { liveExists, verifying, verify, message, failed } = usePathVerification(st.largest_files);

  const files = st.largest_files || [];
  const cats = ['All', ...Array.from(new Set(files.map((f: any) => f.category)))];
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = files.filter((f: any) => {
      if (catFilter !== 'All' && f.category !== catFilter) return false;
      if (q && !String(f.name || '').toLowerCase().includes(q) && !String(f.path || '').toLowerCase().includes(q)) return false;
      return true;
    });
    return [...list].sort((a: any, b: any) => {
      if (sortBy === 'name') return String(a.name || '').localeCompare(String(b.name || ''));
      if (sortBy === 'mtime') return String(b.mtime).localeCompare(String(a.mtime));
      return (b.bytes || 0) - (a.bytes || 0);
    });
  }, [files, catFilter, query, sortBy]);

  const v = useFileTableRows(filtered.length);
  return (
    <div className="space-y-5">
      <FreshnessBar
        timestamp={st.generated_at}
        note={t('files.freshnessNote', { engine: st.scanner_engine || 'Rust Parallel Scanner' })}
      />

      {/* Unnecessary Clutter Summary */}
      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        {Object.entries(unnec.categories || {}).map(([k, v]: [string, any]) => (
          <BentoCard key={k} className="p-4">
            <div className="text-[11px] font-medium text-slate-500 capitalize">{k.replace(/_/g, ' ')}</div>
            <div className="mt-1 text-xl font-bold text-slate-900" dir="ltr">
              {v.gb !== undefined ? fmtGB(v.gb) : `${(v.count || 0).toLocaleString()}`}
            </div>
            <div className="text-[11px] text-slate-400">{t('common.items', { count: (v.count || 0).toLocaleString() })}</div>
          </BentoCard>
        ))}
      </div>

      {/* Largest Files Table */}
      <BentoCard
        title={t('files.tableTitle')}
        subtitle={t('files.tableSub')}
        action={
          <div className="flex flex-wrap items-center gap-2">
            <input
              value={query}
              aria-label={t('files.searchPlaceholder')}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t('files.searchPlaceholder')}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs outline-none focus:border-blue-400"
            />
            <select
              aria-label={t('common.category')}
              value={catFilter}
              onChange={(e) => setCatFilter(e.target.value)}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-700"
            >
              {cats.map((c: any) => (
                <option key={c} value={c}>{c === 'All' ? t('common.all') : c}</option>
              ))}
            </select>
            <select
              aria-label={t('duplicates.sortBy')}
              value={sortBy}
              onChange={(e) => setSortBy(e.target.value as any)}
              className="rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-700"
            >
              <option value="size">{t('files.sortSize')}</option>
              <option value="mtime">{t('files.sortModified')}</option>
              <option value="name">{t('files.sortName')}</option>
            </select>
            <button
              type="button"
              onClick={() => verify(files.map((file: any) => file.path))}
              disabled={verifying || !files.length}
              className="inline-flex items-center gap-1 rounded-xl border border-blue-200 bg-blue-50 px-2.5 py-1.5 text-xs font-semibold text-blue-700 hover:bg-blue-100 cursor-pointer"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${verifying ? 'animate-spin' : ''}`} aria-hidden="true" /> {t('common.verifyLive')}
            </button>
            <button
              type="button"
              disabled={!filtered.length}
              onClick={() => exportCSV(filtered, 'atlas_largest_files.csv')}
              className="inline-flex items-center gap-1 rounded-xl border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" /> {t('common.csv')}
            </button>
          </div>
        }
      >
        {message && <p className={failed ? "notice warning" : "text-sm text-slate-600 pb-2"} role={failed ? "alert" : "status"}>{message}</p>}
        <div ref={v.containerRef} onScroll={v.onScroll} className={v.virtual ? "file-rows virtual-files max-h-[600px] overflow-auto" : "file-rows"}>
          <table aria-rowcount={filtered.length} className="w-full text-start text-sm">
            <thead>
              <tr className="border-b border-slate-200 text-slate-500">
                <th className="py-2 pe-3 font-medium">{t('common.file')}</th>
                <th className="py-2 pe-3 font-medium">{t('common.category')}</th>
                <th className="py-2 pe-3 font-medium">{t('common.size')}</th>
                <th className="py-2 pe-3 font-medium">{t('common.modified')}</th>
                <th className="py-2 font-medium text-end">{t('common.actions')}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {v.topSpacer > 0 && <tr aria-hidden="true"><td colSpan={5} style={{ height: v.topSpacer, padding: 0 }} /></tr>}
              {v.visibleIndices.map((idx) => {
                const f = filtered[idx];
                return (
                <tr
                  key={f.path}
                  aria-rowindex={idx + 1}
                  data-atlas-row=""
                  tabIndex={0}
                  aria-label={`${t('common.liveInspect')}: ${f.name}`}
                  onClick={e => {
                    if (!(e.target as Element).closest('button, a, input')) onInspectPath(f.path);
                  }}
                  onKeyDown={(e) => {
                    if (e.target !== e.currentTarget) return;
                    if (e.key === 'Enter' || e.key === ' ') {
                      e.preventDefault();
                      onInspectPath(f.path);
                    }
                  }}
                  className="hover:bg-blue-50/40 focus-visible:bg-blue-50/50 cursor-pointer transition-colors"
                >
                  <td className="py-2.5 pe-3 max-w-md">
                    <button type="button" className="file-name" onClick={() => onInspectPath(f.path)} title={f.path}>
                      <span className="flex items-center gap-1.5 font-semibold">
                        {liveExists[f.path] === true && <CheckCircle2 className="h-3.5 w-3.5 text-blue-500 shrink-0" aria-hidden="true" />}
                        <bdi dir="ltr">{f.name}</bdi>
                      </span>
                      {liveExists[f.path] === false && <span className="text-xs text-rose-700">{t('modal.notFound')}</span>}
                      <span className="font-mono text-xs text-slate-500" dir="ltr">{f.path}</span>
                    </button>
                  </td>
                  <td className="py-2.5 pe-3"><Badge tone="violet">{f.category}</Badge></td>
                  <td className="py-2.5 pe-3 font-mono font-semibold text-slate-900" dir="ltr">{fmtGB(f.gb)}</td>
                  <td className="py-2.5 pe-3 text-slate-500" dir="ltr">{fmtTime(f.mtime)}</td>
                  <td className="py-2.5 text-end">
                    <div className="inline-flex flex-wrap items-center gap-1">
                      <button
                        type="button"
                        disabled={liveExists[f.path] === false || verifying}
                        onClick={() => onRequestRecycle([f.path])}
                        title={t('common.moveToRecycleBin')}
                        aria-label={`${t('common.moveToRecycleBin')}: ${f.name}`}
                        className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600 cursor-pointer"
                      >
                        <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                      </button>
                      <PathActions path={f.path} favorites={favorites} onToggleFavorite={onToggleFavorite} />
                    </div>
                  </td>
                </tr>
                );
              })}
              {v.bottomSpacer > 0 && <tr aria-hidden="true"><td colSpan={5} style={{ height: v.bottomSpacer, padding: 0 }} /></tr>}
            </tbody>
          </table>
          {!filtered.length && <p role="status" className="py-6 text-center text-sm text-slate-600">{query || catFilter !== 'All' ? t('globalFiles.empty') : t('common.noData')}</p>}
          {v.showMore && <button type="button" className="show-more" onClick={v.showMore}>{t('globalFiles.more')}</button>}
        </div>
      </BentoCard>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <CloudFootprintCard />
        <ForensicsCard onInspectPath={onInspectPath} />
      </div>
    </div>
  );
}
