import { AtlasBundle, ChartPaletteId, exportCSV, exportJSON, fmtGB } from '../types';
import { getChartPalette } from '../components/UiPrimitives';

export interface WizTreeCsvRow {
  Path: string;
  Size: number;
  Allocated: number;
  Files: number;
  Folders: number;
  Modified: string;
}

function escapeHtml(raw: unknown): string {
  return String(raw ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

/**
 * Flattens storage hierarchy / largest_dirs into WizTree-compatible CSV rows (#52).
 */
export function buildWizTreeCsvRows(bundle: AtlasBundle): WizTreeCsvRow[] {
  const st = bundle.storage || {};
  const rows: WizTreeCsvRow[] = [];
  const seen = new Set<string>();

  const pushNode = (n: any) => {
    if (!n || !n.path) return;
    const key = String(n.path).toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    const sizeBytes =
      typeof n.bytes === 'number'
        ? n.bytes
        : typeof n.size_bytes === 'number'
        ? n.size_bytes
        : Math.round((Number(n.gb) || 0) * 1073741824);
    const allocated =
      typeof n.allocated_bytes === 'number' ? n.allocated_bytes : sizeBytes;
    rows.push({
      Path: String(n.path),
      Size: sizeBytes,
      Allocated: allocated,
      Files: Number(n.files ?? n.file_count ?? 0),
      Folders: Array.isArray(n.children) ? n.children.length : Number(n.folders ?? 0),
      Modified: String(n.mtime || st.generated_at || ''),
    });
  };

  const walk = (nodes: any[]) => {
    for (const n of nodes || []) {
      pushNode(n);
      if (Array.isArray(n.children) && n.children.length > 0) {
        walk(n.children);
      }
    }
  };

  walk(st.hierarchy || []);
  for (const d of st.largest_dirs || []) pushNode(d);
  for (const f of st.largest_files || []) {
    pushNode({ ...f, files: 1, folders: 0 });
  }

  return rows.sort((a, b) => b.Size - a.Size);
}

/**
 * Generates an inline SVG treemap (zero external dependencies) for the top folders.
 */
function buildInlineSvgTreemap(
  folders: { name: string; path: string; gb: number }[],
  palette: readonly string[]
): string {
  const top = folders.filter((f) => f.gb > 0).slice(0, 12);
  const width = 880;
  const height = 220;
  if (top.length === 0) {
    return `<svg viewBox="0 0 ${width} ${height}" width="100%" height="${height}" role="img" aria-label="Storage Treemap"><rect width="${width}" height="${height}" rx="12" fill="#f1f5f9"/><text x="440" y="115" text-anchor="middle" fill="#64748b" font-size="14">No folder data available</text></svg>`;
  }

  const total = top.reduce((s, f) => s + f.gb, 0) || 1;
  // Simple two-row proportional layout (clean, deterministic, zero external libs)
  const mid = Math.ceil(top.length / 2);
  const rows = [top.slice(0, mid), top.slice(mid)].filter((r) => r.length > 0);
  const rowTotals = rows.map((r) => r.reduce((s, f) => s + f.gb, 0));

  let y = 0;
  let colorIdx = 0;
  const rects: string[] = [];

  rows.forEach((row, rIdx) => {
    const rH = Math.max(48, Math.round((rowTotals[rIdx] / total) * height));
    const actualH = rIdx === rows.length - 1 ? height - y : rH;
    const rSum = rowTotals[rIdx] || 1;
    let x = 0;
    row.forEach((item, cIdx) => {
      const w = cIdx === row.length - 1 ? width - x : Math.max(36, Math.round((item.gb / rSum) * width));
      const fill = palette[colorIdx % palette.length];
      colorIdx += 1;
      const label = escapeHtml(item.name.slice(0, Math.max(6, Math.floor(w / 9))));
      const sizeText = escapeHtml(fmtGB(item.gb));
      rects.push(
        `<g><title>${escapeHtml(item.path)} (${sizeText})</title>` +
          `<rect x="${x + 1}" y="${y + 1}" width="${Math.max(0, w - 2)}" height="${Math.max(0, actualH - 2)}" rx="6" fill="${fill}"/>` +
          (w >= 64
            ? `<text x="${x + 8}" y="${y + 20}" fill="#ffffff" font-size="12" font-weight="600">${label}</text>` +
              `<text x="${x + 8}" y="${y + 38}" fill="#ffffff" fill-opacity="0.9" font-size="11">${sizeText}</text>`
            : '') +
          `</g>`
      );
      x += w;
    });
    y += actualH;
  });

  return `<svg viewBox="0 0 ${width} ${height}" width="100%" height="${height}" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="Top Folders Treemap">${rects.join('')}</svg>`;
}

/**
 * Generates a 100% self-contained single-file offline HTML audit report (#52)
 * with Top 50 folders, embedded SVG Treemap, duplicate summary, and recent growth delta.
 * Zero external CDN or network requests.
 */
export function buildStandaloneHtmlReport(
  bundle: AtlasBundle,
  paletteId: ChartPaletteId = 'default'
): string {
  const sum = bundle.summary || {};
  const st = bundle.storage || {};
  const dups = bundle.duplicates || {};
  const hist = bundle.audit_history?.snapshots || [];
  const palette = getChartPalette(paletteId);

  const rawFolders: { name: string; path: string; gb: number; files: number }[] = [];
  const seen = new Set<string>();
  const addDir = (d: any) => {
    if (!d || !d.path) return;
    const key = String(d.path).toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    rawFolders.push({
      name: String(d.name || d.path),
      path: String(d.path),
      gb: Number(d.gb ?? (Number(d.bytes || 0) / 1073741824)),
      files: Number(d.files ?? 0),
    });
  };
  for (const d of st.largest_dirs || []) addDir(d);
  for (const h of st.hierarchy || []) {
    addDir(h);
    for (const c of h.children || []) addDir(c);
  }
  const top50 = rawFolders.sort((a, b) => b.gb - a.gb).slice(0, 50);
  const svg = buildInlineSvgTreemap(top50, palette);

  const latestSnap = hist[0];
  const prevSnap = hist[1];
  const growthDeltaGb =
    latestSnap && prevSnap
      ? Number(((latestSnap.kpis?.total_used_gb || 0) - (prevSnap.kpis?.total_used_gb || 0)).toFixed(2))
      : null;

  const folderRowsHtml = top50
    .map(
      (f, i) =>
        `<tr><td>${i + 1}</td><td class="mono">${escapeHtml(f.path)}</td><td class="num">${escapeHtml(fmtGB(f.gb))}</td><td class="num">${f.files.toLocaleString()}</td></tr>`
    )
    .join('');

  const dupSummary = dups.summary || {};
  const dupFoldersCount = (dups.duplicate_folders || []).length;

  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>ATLAS Storage Audit Report</title>
<style>
  body{font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#f8fafc;color:#0f172a;margin:0;padding:24px;line-height:1.5}
  .wrap{max-width:1040px;margin:0 auto}
  .card{background:#fff;border:1px solid #e2e8f0;border-radius:14px;padding:20px;margin-bottom:18px}
  h1{margin:0 0 4px;font-size:22px}
  h2{margin:0 0 12px;font-size:16px}
  .meta{color:#475569;font-size:12px;margin-bottom:16px}
  .kpis{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:12px}
  .kpi{background:#f8fafc;border:1px solid #e2e8f0;border-radius:10px;padding:12px}
  .kpi .lbl{font-size:11px;color:#475569}
  .kpi .val{font-size:20px;font-weight:700;color:#1d4ed8;margin-top:2px}
  table{width:100%;border-collapse:collapse;font-size:12px}
  th,td{text-align:left;padding:8px 10px;border-bottom:1px solid #e2e8f0}
  th{color:#475569;font-weight:600;background:#f8fafc}
  .num{text-align:right;font-variant-numeric:tabular-nums}
  .mono{font-family:ui-monospace,SFMono-Regular,Consolas,monospace;word-break:break-all}
</style>
</head>
<body>
<div class="wrap">
  <div class="card">
    <h1>ATLAS Offline Storage Audit Report</h1>
    <div class="meta">Machine: ${escapeHtml(sum.machine_name || 'Local PC')} · Generated: ${escapeHtml(st.generated_at || sum.generated_at || new Date().toISOString())} · Offline single-file report</div>
    <div class="kpis">
      <div class="kpi"><div class="lbl">Overall Health</div><div class="val">${escapeHtml(sum.health_scores?.overall ?? '—')} / 100</div></div>
      <div class="kpi"><div class="lbl">Used Storage</div><div class="val">${escapeHtml(fmtGB(st.summary?.total_used_gb))}</div></div>
      <div class="kpi"><div class="lbl">Recoverable Estimate</div><div class="val">${escapeHtml(fmtGB(sum.kpis?.estimated_recoverable_gb ?? bundle.cleanup_plan?.totals?.total_recoverable_gb))}</div></div>
      <div class="kpi"><div class="lbl">Verified Duplicates</div><div class="val">${Number(dupSummary.verified_groups_count || 0)} groups (${escapeHtml(fmtGB(dupSummary.total_recoverable_gb))})</div></div>
      <div class="kpi"><div class="lbl">Duplicate Folders</div><div class="val">${dupFoldersCount}</div></div>
      <div class="kpi"><div class="lbl">Recent Growth Delta</div><div class="val">${growthDeltaGb === null ? 'N/A' : `${growthDeltaGb >= 0 ? '+' : ''}${growthDeltaGb} GB`}</div></div>
    </div>
  </div>
  <div class="card">
    <h2>Top Folders Treemap</h2>
    ${svg}
  </div>
  <div class="card">
    <h2>Top 50 Folders</h2>
    <table>
      <thead><tr><th>#</th><th>Folder Path</th><th class="num">Size</th><th class="num">Files</th></tr></thead>
      <tbody>${folderRowsHtml || '<tr><td colspan="4">No folder entries recorded.</td></tr>'}</tbody>
    </table>
  </div>
</div>
</body>
</html>`;
}

export function exportAuditReport(
  bundle: AtlasBundle,
  format: 'csv' | 'json' | 'html',
  paletteId: ChartPaletteId = 'default'
) {
  if (format === 'json') {
    exportJSON(bundle, 'atlas_storage_audit.json');
    return;
  }
  if (format === 'csv') {
    const rows = buildWizTreeCsvRows(bundle);
    exportCSV(rows, 'atlas_storage_audit_wiztree.csv');
    return;
  }
  const html = buildStandaloneHtmlReport(bundle, paletteId);
  const blob = new Blob([html], { type: 'text/html;charset=utf-8;' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = 'atlas_storage_audit_report.html';
  a.click();
  URL.revokeObjectURL(url);
}
