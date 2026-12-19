import { AtlasBundle, AtlasSettings, PageId, fmtGB, sanitizeCsvFormula } from '../types';

export type ReportFormat = 'pdf' | 'csv' | 'md';

export interface ReportKpi {
  label: string;
  value: string;
}

export interface ReportSection {
  title: string;
  columns: string[];
  rows: (string | number)[][];
}

export interface PageReportModel {
  page: PageId;
  title: string;
  machineName: string;
  generatedAt: string;
  kpis: ReportKpi[];
  sections: ReportSection[];
}

export interface ExportPageReportOptions {
  title: string;
  lang: string;
  settings?: AtlasSettings;
  journalSessions?: any[];
}

function num(v: unknown, fallback = 0): number {
  const n = Number(v);
  return Number.isFinite(n) ? n : fallback;
}

function str(v: unknown, fallback = '—'): string {
  if (v === null || v === undefined || v === '') return fallback;
  return String(v);
}

function escapeHtml(raw: unknown): string {
  return String(raw ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function escapeMdCell(raw: unknown): string {
  return String(raw ?? '')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/\|/g, '\\|')
    .replace(/\r?\n/g, ' ')
    .trim();
}

function csvCell(raw: unknown): string {
  const s = sanitizeCsvFormula(String(raw ?? ''));
  return `"${s.replace(/"/g, '""')}"`;
}

function safeSlug(page: string): string {
  return page.replace(/[^a-z0-9_-]/gi, '_').toLowerCase();
}

/**
 * Builds a structured, self-contained report model tailored to the active ATLAS view.
 * Covers all 20 PageIds across Simple Mode and Advanced Mode.
 */
export function buildPageReport(
  page: PageId,
  bundle: AtlasBundle,
  options: ExportPageReportOptions
): PageReportModel {
  const sum = bundle.summary || {};
  const st = bundle.storage || {};
  const dups = bundle.duplicates || {};
  const machineName = str(sum.machine_name || bundle.system_inventory?.computer_name, 'Local PC');
  const generatedAt = str(st.generated_at || sum.generated_at, new Date().toISOString());

  const kpis: ReportKpi[] = [];
  const sections: ReportSection[] = [];

  switch (page) {
    case 'command': {
      kpis.push(
        { label: 'Recoverable Estimate', value: fmtGB(sum.kpis?.estimated_recoverable_gb ?? bundle.cleanup_plan?.totals?.total_recoverable_gb) },
        { label: 'Used Storage', value: fmtGB(st.summary?.total_used_gb) },
        { label: 'Files Inspected', value: num(st.summary?.total_files_inspected).toLocaleString() },
        { label: 'Verified Duplicates', value: String(num(dups.summary?.verified_groups_count)) },
      );
      sections.push({
        title: 'Drives Overview',
        columns: ['Drive', 'Used (GB)', 'Free (GB)', 'Total (GB)', 'Used %'],
        rows: (st.drives || []).map((d: any) => [
          str(d.drive || d.mount),
          num(d.used_gb).toFixed(2),
          num(d.free_gb).toFixed(2),
          num(d.total_gb).toFixed(2),
          `${num(d.percent_used ?? d.used_pct).toFixed(1)}%`,
        ]),
      });
      sections.push({
        title: 'Top Cleanup Candidates',
        columns: ['Category', 'Title', 'Risk', 'Recoverable (GB)', 'Path / Evidence'],
        rows: (bundle.cleanup_plan?.actions || bundle.classification?.items || []).slice(0, 50).map((a: any) => [
          str(a.category || a.classification),
          str(a.title || a.name),
          str(a.risk || a.risk_tier || 'safe'),
          num(a.estimated_gb ?? a.recoverable_gb ?? a.gb).toFixed(2),
          str(a.path || a.evidence),
        ]),
      });
      break;
    }

    case 'storage': {
      kpis.push(
        { label: 'Total Used', value: fmtGB(st.summary?.total_used_gb) },
        { label: 'Files Inspected', value: num(st.summary?.total_files_inspected).toLocaleString() },
        { label: 'Hardlinks Deduped', value: num(st.summary?.hardlinks_deduplicated).toLocaleString() },
        { label: 'Cloud Placeholders Skipped', value: num(st.summary?.cloud_only_files_skipped).toLocaleString() },
      );
      sections.push({
        title: 'Top Folders by Size',
        columns: ['Folder Name', 'Path', 'Size (GB)', 'Size (Bytes)', 'Files'],
        rows: (st.largest_dirs || []).slice(0, 100).map((d: any) => [
          str(d.name),
          str(d.path),
          num(d.gb ?? num(d.bytes) / 1073741824).toFixed(3),
          num(d.bytes ?? Math.round(num(d.gb) * 1073741824)),
          num(d.files ?? d.file_count),
        ]),
      });
      sections.push({
        title: 'Storage by Category',
        columns: ['Category', 'Size (GB)', 'Files'],
        rows: (st.by_category || []).map((c: any) => [
          str(c.category || c.name),
          num(c.gb).toFixed(2),
          num(c.count ?? c.files),
        ]),
      });
      break;
    }

    case 'files': {
      const files = st.largest_files || [];
      kpis.push(
        { label: 'Largest Files Listed', value: String(files.length) },
        { label: 'Categories', value: String((st.by_category || []).length) },
      );
      sections.push({
        title: 'Largest Files',
        columns: ['File Name', 'Path', 'Size (GB)', 'Extension', 'Modified'],
        rows: files.slice(0, 200).map((f: any) => [
          str(f.name),
          str(f.path),
          num(f.gb ?? num(f.bytes) / 1073741824).toFixed(3),
          str(f.ext || f.extension),
          str(f.mtime),
        ]),
      });
      break;
    }

    case 'duplicates': {
      const groups = dups.verified_groups || dups.groups || [];
      const dupFolders = dups.duplicate_folders || [];
      kpis.push(
        { label: 'Verified Duplicate Groups', value: String(groups.length) },
        { label: 'Recoverable (GB)', value: fmtGB(dups.summary?.total_recoverable_gb) },
        { label: 'Duplicate Folder Groups', value: String(dupFolders.length) },
      );
      sections.push({
        title: 'Verified Duplicate File Groups (BLAKE3)',
        columns: ['Hash', 'Copies', 'File Size (MB)', 'Wasted (MB)', 'Sample Paths'],
        rows: groups.slice(0, 200).map((g: any) => [
          str(g.hash_sha256 || g.hash).slice(0, 16),
          num(g.count ?? (g.files || g.paths || []).length),
          (num(g.size_bytes ?? num(g.size_mb) * 1048576) / 1048576).toFixed(2),
          (num(g.wasted_bytes ?? num(g.wasted_mb) * 1048576) / 1048576).toFixed(2),
          (g.files || g.paths || [])
            .slice(0, 4)
            .map((f: any) => (typeof f === 'string' ? f : f.path))
            .join(' ; '),
        ]),
      });
      if (dupFolders.length > 0) {
        sections.push({
          title: 'Duplicate Folders (Merkle)',
          columns: ['Merkle Hash', 'Copies', 'Size (MB)', 'Paths'],
          rows: dupFolders.slice(0, 100).map((f: any) => [
            str(f.merkle_hash || f.hash).slice(0, 16),
            num((f.paths || f.folders || []).length),
            (num(f.size_bytes) / 1048576).toFixed(2),
            (f.paths || f.folders || []).join(' ; '),
          ]),
        });
      }
      break;
    }

    case 'forgotten': {
      const items = bundle.forgotten_files?.files || bundle.forgotten_files?.items || [];
      kpis.push(
        { label: 'Forgotten Files', value: String(items.length) },
        { label: 'Total Size', value: fmtGB(bundle.forgotten_files?.summary?.total_gb) },
      );
      sections.push({
        title: 'Forgotten & Stale Files',
        columns: ['Name', 'Path', 'Size (MB)', 'Age (Days)', 'Last Modified'],
        rows: items.slice(0, 200).map((f: any) => [
          str(f.name),
          str(f.path),
          num(f.mb ?? num(f.size_bytes) / 1048576).toFixed(2),
          num(f.age_days),
          str(f.mtime),
        ]),
      });
      break;
    }

    case 'projects': {
      const projects = bundle.projects?.projects || [];
      kpis.push(
        { label: 'Detected Projects', value: String(projects.length) },
        { label: 'Total Project Size', value: fmtGB(bundle.projects?.summary?.total_gb) },
      );
      sections.push({
        title: 'Projects Observatory',
        columns: ['Name', 'Kind', 'Path', 'Size (GB)', 'Status'],
        rows: projects.slice(0, 200).map((p: any) => [
          str(p.name),
          str(p.kind || p.type || p.ecosystem),
          str(p.path),
          num(p.gb ?? num(p.size_mb) / 1024).toFixed(2),
          str(p.status || (p.stale ? 'Stale' : 'Active')),
        ]),
      });
      break;
    }

    case 'git': {
      const repos = bundle.git_repos?.repositories || bundle.git_repos?.repos || [];
      kpis.push(
        { label: 'Git Repositories', value: String(repos.length) },
        { label: 'Dirty Repos', value: String(repos.filter((r: any) => r.dirty || r.is_dirty).length) },
      );
      sections.push({
        title: 'Git Repositories',
        columns: ['Repository', 'Path', 'Branch', 'Dirty', 'Unpushed', 'Size (MB)'],
        rows: repos.slice(0, 200).map((r: any) => [
          str(r.name),
          str(r.path),
          str(r.branch || r.current_branch),
          r.dirty || r.is_dirty ? 'Yes' : 'No',
          num(r.unpushed_commits ?? r.ahead),
          num(r.size_mb ?? num(r.gb) * 1024).toFixed(1),
        ]),
      });
      break;
    }

    case 'worktrees': {
      const wts = bundle.worktrees?.worktrees || [];
      kpis.push({ label: 'Git Worktrees', value: String(wts.length) });
      sections.push({
        title: 'Git Worktrees',
        columns: ['Repo', 'Worktree Path', 'Branch', 'Status', 'Size (MB)'],
        rows: wts.slice(0, 200).map((w: any) => [
          str(w.repo || w.repo_name),
          str(w.path),
          str(w.branch),
          str(w.status || (w.inactive ? 'Inactive' : 'Active')),
          num(w.size_mb).toFixed(1),
        ]),
      });
      break;
    }

    case 'ai_workspaces': {
      const spaces = bundle.ai_workspaces?.workspaces || bundle.ai_workspaces?.items || [];
      kpis.push({ label: 'AI & Scratch Workspaces', value: String(spaces.length) });
      sections.push({
        title: 'AI & Scratch Workspaces',
        columns: ['Name', 'Category', 'Path', 'Size (GB)', 'Protected'],
        rows: spaces.slice(0, 200).map((w: any) => [
          str(w.name),
          str(w.kind || w.category),
          str(w.path),
          num(w.gb ?? num(w.size_mb) / 1024).toFixed(2),
          w.protected ? 'Yes' : 'No',
        ]),
      });
      break;
    }

    case 'applications': {
      const apps = bundle.applications?.applications || [];
      kpis.push({ label: 'Installed Applications', value: String(apps.length) });
      sections.push({
        title: 'Installed Applications',
        columns: ['Application', 'Publisher', 'Version', 'Size (MB)', 'Install Date'],
        rows: apps.slice(0, 300).map((a: any) => [
          str(a.name),
          str(a.publisher),
          str(a.version),
          num(a.size_mb ?? num(a.estimated_size_kb) / 1024).toFixed(1),
          str(a.install_date),
        ]),
      });
      break;
    }

    case 'hardware': {
      const hw = bundle.hardware_health || {};
      kpis.push(
        { label: 'Hardware Score', value: `${str(sum.health_scores?.hardware ?? hw.score)} / 100` },
        { label: 'CPU', value: str(hw.cpu?.name || bundle.system_inventory?.cpu) },
        { label: 'RAM (GB)', value: str(hw.memory?.total_gb || bundle.system_inventory?.ram_gb) },
      );
      sections.push({
        title: 'Hardware Checks & Issues',
        columns: ['Component', 'Status', 'Detail'],
        rows: (hw.issues || hw.checks || hw.disks || []).map((i: any) => [
          str(i.component || i.name || i.model),
          str(i.severity || i.status || 'info'),
          str(i.message || i.detail || i.health_status),
        ]),
      });
      break;
    }

    case 'os_health': {
      const os = bundle.os_health || {};
      kpis.push(
        { label: 'OS & Software Score', value: `${str(sum.health_scores?.os_software ?? os.score)} / 100` },
        { label: 'Issues Found', value: String((os.issues || []).length) },
      );
      sections.push({
        title: 'OS Health Findings',
        columns: ['Check', 'Severity', 'Detail'],
        rows: (os.issues || os.checks || []).map((i: any) => [
          str(i.title || i.name || i.check),
          str(i.severity || i.status),
          str(i.detail || i.message || i.recommendation),
        ]),
      });
      break;
    }

    case 'performance': {
      const perf = bundle.performance || {};
      kpis.push(
        { label: 'Performance Score', value: `${str(sum.health_scores?.performance ?? perf.score)} / 100` },
        { label: 'RAM Used %', value: `${num(perf.ram_percent ?? perf.memory_percent).toFixed(1)}%` },
        { label: 'CPU Avg %', value: `${num(perf.cpu_percent).toFixed(1)}%` },
      );
      sections.push({
        title: 'Top Resource Processes',
        columns: ['Process', 'PID', 'CPU %', 'Memory (MB)'],
        rows: (perf.top_processes || perf.processes || []).slice(0, 100).map((p: any) => [
          str(p.name),
          str(p.pid),
          num(p.cpu_percent ?? p.cpu).toFixed(1),
          num(p.memory_mb ?? p.ram_mb).toFixed(1),
        ]),
      });
      break;
    }

    case 'security': {
      const sec = bundle.security || {};
      kpis.push(
        { label: 'Security Posture', value: `${str(sum.health_scores?.security ?? sec.score)} / 100` },
        { label: 'Findings', value: String((sec.issues || sec.checks || []).length) },
      );
      sections.push({
        title: 'Security & Privacy Checks',
        columns: ['Control / Check', 'Status', 'Detail'],
        rows: (sec.issues || sec.checks || []).map((c: any) => [
          str(c.title || c.name || c.check),
          str(c.status || c.severity),
          str(c.detail || c.message || c.recommendation),
        ]),
      });
      break;
    }

    case 'cleanup':
    case 'cleaners': {
      const actions = bundle.cleanup_plan?.actions || [];
      const items = bundle.classification?.items || [];
      kpis.push(
        { label: 'Planned Actions', value: String(actions.length) },
        { label: 'Recoverable Estimate', value: fmtGB(bundle.cleanup_plan?.totals?.total_recoverable_gb ?? sum.kpis?.estimated_recoverable_gb) },
      );
      sections.push({
        title: 'Cleanup Plan & Safe Categories',
        columns: ['Category', 'Title', 'Risk Tier', 'Recoverable (GB)', 'Path / Scope'],
        rows: (actions.length > 0 ? actions : items).slice(0, 200).map((a: any) => [
          str(a.category || a.classification),
          str(a.title || a.name),
          str(a.risk || a.risk_tier || 'safe'),
          num(a.estimated_gb ?? a.recoverable_gb ?? a.gb).toFixed(2),
          str(a.path || a.evidence),
        ]),
      });
      break;
    }

    case 'tools': {
      const tools = bundle.tools_registry?.tools || [];
      kpis.push({ label: 'Detected Dev/System Tools', value: String(tools.length) });
      sections.push({
        title: 'Skills & Tools Registry',
        columns: ['Tool', 'Category', 'Version', 'Path'],
        rows: tools.slice(0, 200).map((tool: any) => [
          str(tool.name),
          str(tool.category),
          str(tool.version),
          str(tool.path),
        ]),
      });
      break;
    }

    case 'history': {
      const snaps = bundle.audit_history?.snapshots || [];
      kpis.push({ label: 'Recorded Snapshots', value: String(snaps.length) });
      sections.push({
        title: 'Audit History Snapshots',
        columns: ['Timestamp', 'Used Storage (GB)', 'Recoverable (GB)', 'Health Score'],
        rows: snaps.map((s: any) => [
          str(s.generated_at || s.timestamp),
          num(s.kpis?.total_used_gb ?? s.total_used_gb).toFixed(2),
          num(s.kpis?.estimated_recoverable_gb ?? s.recoverable_gb).toFixed(2),
          str(s.health_scores?.overall ?? s.overall_health),
        ]),
      });
      break;
    }

    case 'undo': {
      const sessions = options.journalSessions || [];
      kpis.push({ label: 'Journal Sessions', value: String(sessions.length) });
      sections.push({
        title: 'Operations Journal & Undo History',
        columns: ['Session ID', 'Timestamp', 'Action', 'Items', 'Recovered (MB)', 'Restorable'],
        rows: sessions.map((s: any) => [
          str(s.session_id || s.id),
          str(s.timestamp || s.started_at),
          str(s.action || s.kind || 'recycle'),
          num(s.item_count ?? (s.items || []).length),
          (num(s.total_bytes ?? s.reclaimed_bytes) / 1048576).toFixed(2),
          s.restorable === false ? 'No' : 'Yes',
        ]),
      });
      break;
    }

    case 'settings': {
      const s = options.settings;
      kpis.push(
        { label: 'Mode', value: s?.advanced_mode ? 'Advanced Mode' : 'Simple Mode' },
        { label: 'Font Scale', value: `${s?.font_scale ?? 100}%` },
        { label: 'Exclusions', value: String((s?.exclusions || []).length) },
      );
      sections.push({
        title: 'ATLAS Settings & Protected Exclusions',
        columns: ['Setting', 'Value'],
        rows: [
          ['Mode', s?.advanced_mode ? 'Advanced Mode' : 'Simple Mode'],
          ['Font Scale', `${s?.font_scale ?? 100}%`],
          ['High Contrast', s?.high_contrast ? 'Enabled' : 'Disabled'],
          ['Reduced Motion', s?.reduced_motion ? 'Enabled' : 'Disabled'],
          ['Chart Palette', str(s?.chart_palette, 'default')],
          ['Active Project Guard (Days)', String(s?.min_project_age_days ?? 14)],
          ...(s?.exclusions || []).map((ex) => ['Excluded Path', ex]),
        ],
      });
      break;
    }
  }

  return {
    page,
    title: options.title,
    machineName,
    generatedAt,
    kpis,
    sections,
  };
}

/**
 * Generates an Excel-ready UTF-8 CSV (with BOM `\uFEFF` so Arabic & Unicode open cleanly in Excel).
 */
export function renderReportCsv(model: PageReportModel): string {
  const lines: string[] = [];
  lines.push([csvCell('ATLAS Report'), csvCell(model.title), csvCell('Machine'), csvCell(model.machineName), csvCell('Generated'), csvCell(model.generatedAt)].join(','));
  if (model.kpis.length > 0) {
    lines.push('');
    lines.push([csvCell('Metric'), csvCell('Value')].join(','));
    for (const k of model.kpis) {
      lines.push([csvCell(k.label), csvCell(k.value)].join(','));
    }
  }
  for (const sec of model.sections) {
    lines.push('');
    lines.push(csvCell(sec.title));
    lines.push(sec.columns.map(csvCell).join(','));
    if (sec.rows.length === 0) {
      lines.push(csvCell('No records'));
    } else {
      for (const row of sec.rows) {
        lines.push(row.map(csvCell).join(','));
      }
    }
  }
  return '\uFEFF' + lines.join('\r\n');
}

/**
 * Generates a clean GitHub-Flavored Markdown (`.md`) report.
 */
export function renderReportMarkdown(model: PageReportModel): string {
  const out: string[] = [];
  out.push(`# ATLAS — ${model.title}`);
  out.push('');
  out.push(`- **Machine:** ${model.machineName}`);
  out.push(`- **Section:** \`${model.page}\``);
  out.push(`- **Generated:** ${model.generatedAt}`);
  out.push('');

  if (model.kpis.length > 0) {
    out.push('## Summary');
    out.push('');
    out.push('| Metric | Value |');
    out.push('| --- | --- |');
    for (const k of model.kpis) {
      out.push(`| ${escapeMdCell(k.label)} | ${escapeMdCell(k.value)} |`);
    }
    out.push('');
  }

  for (const sec of model.sections) {
    out.push(`## ${sec.title}`);
    out.push('');
    if (sec.rows.length === 0) {
      out.push('_No records available for this section._');
      out.push('');
      continue;
    }
    out.push(`| ${sec.columns.map(escapeMdCell).join(' | ')} |`);
    out.push(`| ${sec.columns.map(() => '---').join(' | ')} |`);
    for (const row of sec.rows) {
      out.push(`| ${row.map(escapeMdCell).join(' | ')} |`);
    }
    out.push('');
  }

  return out.join('\n');
}

/**
 * Generates a 100% offline, CSP-safe print-ready HTML document for Save-as-PDF (supports Arabic RTL).
 */
export function renderReportPrintableHtml(model: PageReportModel, lang: string): string {
  const dir = lang === 'ar' ? 'rtl' : 'ltr';
  const kpiHtml = model.kpis
    .map(
      (k) =>
        `<div class="kpi"><div class="lbl">${escapeHtml(k.label)}</div><div class="val">${escapeHtml(k.value)}</div></div>`
    )
    .join('');

  const sectionsHtml = model.sections
    .map((sec) => {
      const thead = sec.columns.map((c) => `<th>${escapeHtml(c)}</th>`).join('');
      const tbody =
        sec.rows.length === 0
          ? `<tr><td colspan="${sec.columns.length}" class="empty">No records available.</td></tr>`
          : sec.rows
              .map(
                (row) =>
                  `<tr>${row.map((cell) => `<td>${escapeHtml(cell)}</td>`).join('')}</tr>`
              )
              .join('');
      return `<section class="card"><h2>${escapeHtml(sec.title)}</h2><table><thead><tr>${thead}</tr></thead><tbody>${tbody}</tbody></table></section>`;
    })
    .join('');

  return `<!doctype html>
<html lang="${escapeHtml(lang)}" dir="${dir}">
<head>
<meta charset="utf-8" />
<title>ATLAS — ${escapeHtml(model.title)}</title>
<style>
  @page { margin: 14mm; size: A4; }
  body { font-family: 'Segoe UI', 'Cairo', system-ui, -apple-system, sans-serif; color: #0f172a; background: #fff; margin: 0; padding: 16px; font-size: 12px; line-height: 1.5; }
  .header { border-bottom: 2px solid #1d4ed8; padding-bottom: 10px; margin-bottom: 16px; }
  h1 { margin: 0 0 4px; font-size: 20px; color: #0f172a; }
  .meta { color: #475569; font-size: 11px; }
  .kpis { display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 10px; margin-bottom: 16px; }
  .kpi { border: 1px solid #e2e8f0; border-radius: 8px; padding: 10px; background: #f8fafc; }
  .kpi .lbl { font-size: 10px; color: #475569; text-transform: uppercase; letter-spacing: 0.03em; }
  .kpi .val { font-size: 16px; font-weight: 700; color: #1d4ed8; margin-top: 2px; }
  .card { margin-bottom: 18px; page-break-inside: auto; }
  h2 { font-size: 14px; margin: 0 0 8px; color: #1e293b; border-bottom: 1px solid #e2e8f0; padding-bottom: 4px; }
  table { width: 100%; border-collapse: collapse; font-size: 11px; }
  th, td { border-bottom: 1px solid #e2e8f0; padding: 6px 8px; text-align: start; word-break: break-word; }
  th { background: #f1f5f9; font-weight: 600; color: #334155; }
  tr { page-break-inside: avoid; }
  .empty { color: #64748b; font-style: italic; text-align: center; padding: 12px; }
</style>
</head>
<body>
  <div class="header">
    <h1>ATLAS — ${escapeHtml(model.title)}</h1>
    <div class="meta">${escapeHtml(model.machineName)} · ${escapeHtml(model.generatedAt)} · Offline Report</div>
  </div>
  ${kpiHtml ? `<div class="kpis">${kpiHtml}</div>` : ''}
  ${sectionsHtml}
</body>
</html>`;
}

function triggerFileDownload(content: string, mimeType: string, filename: string): void {
  const blob = new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/**
 * Triggers native Print-to-PDF via an offline hidden iframe (zero popup blockers, zero inline scripts, 100% CSP-safe).
 */
function triggerPrintToPdf(html: string): void {
  const iframe = document.createElement('iframe');
  iframe.setAttribute('aria-hidden', 'true');
  iframe.tabIndex = -1;
  iframe.style.position = 'fixed';
  iframe.style.right = '0';
  iframe.style.bottom = '0';
  iframe.style.width = '0';
  iframe.style.height = '0';
  iframe.style.border = '0';
  document.body.appendChild(iframe);

  const doc = iframe.contentDocument || iframe.contentWindow?.document;
  if (doc) {
    doc.open();
    doc.write(html);
    doc.close();
  }

  const cleanup = () => {
    if (iframe.parentNode) {
      iframe.parentNode.removeChild(iframe);
    }
  };

  setTimeout(() => {
    const previous = document.activeElement;
    try {
      iframe.contentWindow?.print();
    } finally {
      if (document.activeElement === iframe && previous instanceof HTMLElement && previous.isConnected) {
        previous.focus({ preventScroll: true });
      }
      setTimeout(cleanup, 1500);
    }
  }, 150);
}

export function exportPageReport(
  page: PageId,
  format: ReportFormat,
  bundle: AtlasBundle,
  options: ExportPageReportOptions
): PageReportModel {
  const model = buildPageReport(page, bundle, options);
  const stamp = new Date().toISOString().slice(0, 10);
  const baseName = `atlas_${safeSlug(page)}_report_${stamp}`;

  if (format === 'csv') {
    const csv = renderReportCsv(model);
    triggerFileDownload(csv, 'text/csv;charset=utf-8;', `${baseName}.csv`);
  } else if (format === 'md') {
    const md = renderReportMarkdown(model);
    triggerFileDownload(md, 'text/markdown;charset=utf-8;', `${baseName}.md`);
  } else {
    const html = renderReportPrintableHtml(model, options.lang);
    triggerPrintToPdf(html);
  }

  return model;
}
