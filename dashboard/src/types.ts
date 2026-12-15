import { apiFetch } from './api';

export type { Lang } from './i18n';

export type PageId =
  | 'command'
  | 'storage'
  | 'files'
  | 'duplicates'
  | 'forgotten'
  | 'projects'
  | 'git'
  | 'worktrees'
  | 'ai_workspaces'
  | 'applications'
  | 'hardware'
  | 'os_health'
  | 'performance'
  | 'security'
  | 'cleanup'
  | 'tools'
  | 'history'
  | 'undo'
  | 'settings';

export type RiskTier = 'safe' | 'moderate' | 'advanced';

export type SnapshotDiffBaseline = 'last_scan' | 'last_week';

export interface FolderGrowthEntry {
  path: string;
  name: string;
  previous_bytes: number;
  current_bytes: number;
  delta_bytes: number;
  delta_mb: number;
  delta_gb: number;
  current_gb: number;
  previous_gb: number;
  percent_change: number | null;
  files: number;
  depth: number;
  is_new: boolean;
}

export interface SnapshotDiffResponse {
  baseline: SnapshotDiffBaseline;
  available: boolean;
  snapshot_count: number;
  baseline_snapshot_id: string | null;
  baseline_timestamp: string | null;
  current_snapshot_id: string | null;
  current_timestamp: string | null;
  total_delta_bytes: number;
  total_delta_gb: number;
  total_positive_delta_bytes: number;
  entries: FolderGrowthEntry[];
  note: string | null;
}

export interface AtlasSettings {
  exclusions: string[];
  min_project_age_days: number;
  ignored_duplicate_groups: string[];
  font_scale: number;
  reduced_motion: boolean;
}

export const DEFAULT_ATLAS_SETTINGS: AtlasSettings = {
  exclusions: [],
  min_project_age_days: 14,
  ignored_duplicate_groups: [],
  font_scale: 100,
  reduced_motion: false,
};

export function normalizeRiskTier(raw?: string | null): RiskTier {
  const s = (raw || '').toLowerCase();
  if (s === 'safe' || s === 'low-risk' || s === 'low') return 'safe';
  if (s === 'advanced' || s === 'archive' || s === 'high') return 'advanced';
  return 'moderate';
}

export interface StartupEntry {
  id: string;
  scope: string;
  name: string;
  command: string;
  enabled: boolean;
  disabled_at?: string | null;
  impact: 'high' | 'medium' | 'low' | 'not_measured' | string;
  impact_ms?: number | null;
  requires_admin: boolean;
}

export interface BootDurationInfo {
  available: boolean;
  boot_time_ms?: number | null;
  main_path_boot_time_ms?: number | null;
  post_boot_time_ms?: number | null;
  recorded_at?: string | null;
  source: string;
  note?: string | null;
}

export interface StartupOverview {
  entries: StartupEntry[];
  boot_duration: BootDurationInfo;
}

export interface LeftoverFileEntry {
  path: string;
  root_label: string;
  is_dir: boolean;
  size_bytes: number;
  file_count: number;
  deletable: boolean;
  block_reason?: string | null;
  risk: string;
}

export interface LeftoverRegistryKey {
  hive: string;
  subkey: string;
  full_path: string;
  display_name: string;
  publisher?: string | null;
  install_location?: string | null;
  uninstall_string?: string | null;
  reason: string;
}

export interface LeftoverScanResult {
  app_name: string;
  publisher?: string | null;
  files: LeftoverFileEntry[];
  registry_keys: LeftoverRegistryKey[];
  total_deletable_bytes: number;
}

export interface RegBackupResult {
  backup_path: string;
  full_key_path: string;
  content: string;
  value_count: number;
}

export interface AtlasBundle {
  summary: any;
  system_inventory: any;
  hardware_health: any;
  performance: any;
  storage: any;
  duplicates: any;
  forgotten_files: any;
  projects: any;
  unnecessary_files: any;
  git_repos: any;
  worktrees: any;
  ai_workspaces: any;
  dev_dependencies: any;
  applications: any;
  os_health: any;
  security: any;
  classification: any;
  cleanup_plan: any;
  tools_registry: any;
  audit_history: any;
}

export function fmtTime(iso?: string | null): string {
  if (!iso) return 'N/A';
  try {
    const d = new Date(iso);
    return d.toLocaleString(undefined, {
      year: 'numeric',
      month: 'short',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
    });
  } catch {
    return iso;
  }
}

export function fmtGB(val?: number | null): string {
  if (val === undefined || val === null || Number.isNaN(val)) return '—';
  if (val >= 1000) return `${(val / 1024).toFixed(2)} TB`;
  if (val < 0.01 && val > 0) return `${(val * 1024).toFixed(1)} MB`;
  return `${val.toFixed(2)} GB`;
}

export function exportJSON(data: any, filename: string) {
  const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

export function exportCSV(rows: Record<string, any>[], filename: string) {
  if (!rows.length) return;
  const headers = Object.keys(rows[0]);
  const esc = (v: any) => {
    const s = v === null || v === undefined ? '' : typeof v === 'object' ? JSON.stringify(v) : String(v);
    return `"${s.replace(/"/g, '""')}"`;
  };
  const lines = [headers.join(','), ...rows.map((r) => headers.map((h) => esc(r[h])).join(','))];
  const blob = new Blob([lines.join('\n')], { type: 'text/csv;charset=utf-8;' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

export async function copyToClipboard(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export async function openLocalFolder(path: string): Promise<boolean> {
  try {
    const res = await apiFetch('/api/open-folder', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ path }),
    });
    return res.ok;
  } catch {
    return false;
  }
}
