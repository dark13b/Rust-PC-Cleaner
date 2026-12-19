import { apiFetch } from './api';
import type { Lang } from './i18n';

export type { Lang };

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
  | 'cleaners'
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

export type ChartPaletteId = 'default' | 'okabe-ito' | 'viridis' | 'cividis';

export interface AtlasSettings {
  exclusions: string[];
  min_project_age_days: number;
  ignored_duplicate_groups: string[];
  font_scale: number;
  reduced_motion: boolean;
  high_contrast?: boolean;
  chart_palette?: ChartPaletteId;
  advanced_mode?: boolean;
}

export const DEFAULT_ATLAS_SETTINGS: AtlasSettings = {
  exclusions: [],
  min_project_age_days: 14,
  ignored_duplicate_groups: [],
  font_scale: 100,
  reduced_motion: false,
  high_contrast: false,
  chart_palette: 'default',
  advanced_mode: false,
};

export interface CleanupPlanItem {
  id: string;
  kind: string;
  label: string;
  target: string;
  size_mb: number;
  exists_live: boolean;
  excluded_by_rule: boolean;
  blocked_reason?: string | null;
}

export interface CleanupPlan {
  plan_id: string;
  items: CleanupPlanItem[];
  expiresAt: number;
}

export function parseCleanupPlan(value: unknown, requestedAt = Date.now()): CleanupPlan {
  if (typeof value !== 'object' || value === null) throw new Error('Invalid cleanup preview.');
  const plan = value as Record<string, unknown>;
  if (typeof plan.error === 'string') throw new Error(plan.error);
  if (typeof plan.plan_id !== 'string' || !plan.plan_id || !Array.isArray(plan.items)) {
    throw new Error('Invalid cleanup preview.');
  }
  const seen = new Set<string>();
  for (const item of plan.items) {
    if (!item || typeof item.id !== 'string' || !item.id || seen.has(item.id)
      || typeof item.kind !== 'string' || typeof item.label !== 'string'
      || typeof item.target !== 'string' || !Number.isFinite(item.size_mb)
      || typeof item.exists_live !== 'boolean' || typeof item.excluded_by_rule !== 'boolean'
      || (item.blocked_reason != null && typeof item.blocked_reason !== 'string')) {
      throw new Error('Invalid cleanup preview item.');
    }
    seen.add(item.id);
  }
  const ttl = plan.expires_in_seconds ?? 900;
  if (typeof ttl !== 'number' || !Number.isFinite(ttl) || ttl < 0) throw new Error('Invalid preview lifetime.');
  return { plan_id: plan.plan_id, items: plan.items as CleanupPlanItem[], expiresAt: requestedAt + Math.min(ttl, 900) * 1000 };
}

// A completed request is only a receipt if every approved item is accounted for.
export function readActionCounts(value: unknown, expected: number) {
  if (!value || typeof value !== 'object' || expected < 1) return null;
  const data = value as Record<string, unknown>;
  const succeeded = data.succeeded ?? data.moved_count;
  const failed = data.failed ?? data.failed_count;
  if (data.error || typeof succeeded !== 'number' || !Number.isSafeInteger(succeeded) || succeeded < 0 ||
      typeof failed !== 'number' || !Number.isSafeInteger(failed) || failed < 0 ||
      succeeded + failed !== expected || (data.ok === false && failed === 0) ||
      (data.moved_count != null && data.moved_count !== succeeded) ||
      (data.failed_count != null && data.failed_count !== failed)) return null;
  return { succeeded, failed };
}

export function isEligibleRecycleItem(item: CleanupPlanItem): boolean {
  return ['recycle_file', 'recycle_dir', 'recycle_duplicate'].includes(item.kind)
    && item.exists_live && !item.excluded_by_rule && !item.blocked_reason;
}

export interface CleanerItem {
  id: string;
  cleaner: string;
  subcategory: string;
  label: string;
  path: string;
  size_bytes: number;
  size_mb: number;
  age_days?: number | null;
  last_used?: string | null;
  risk: string;
  preselected: boolean;
  action_kind: string;
  command_preview?: string | null;
  requires_admin: boolean;
  info_only: boolean;
  reason: string;
  blocked_reason?: string | null;
  model_name?: string | null;
  is_dir: boolean;
}

export interface CleanerScanReport {
  cleaner: string;
  min_age_days: number;
  scanned_roots: string[];
  total_cleanable_bytes: number;
  total_cleanable_mb: number;
  item_count: number;
  info_items: CleanerItem[];
  items: CleanerItem[];
  notes: string[];
}

export interface AllCleanersReport {
  generated_at: string;
  total_cleanable_bytes: number;
  total_cleanable_mb: number;
  total_items: number;
  reports: CleanerScanReport[];
}

export interface CompressPreview {
  path: string;
  canonical_path: string;
  volume_root: string;
  filesystem: string;
  min_age_days: number;
  age_days?: number | null;
  last_used?: string | null;
  file_count: number;
  logical_bytes: number;
  allocated_bytes: number;
  estimated_saved_bytes: number;
  estimated_saved_mb: number;
  command_preview: string;
  undo_command_preview: string;
  eligible_by_age: boolean;
}

export interface DuplicateFolderGroup {
  merkle_hash: string;
  file_count: number;
  total_bytes: number;
  total_mb: number;
  recoverable_bytes: number;
  recoverable_mb: number;
  folders: string[];
}

export interface StorageDeltaEvent {
  path?: string;
  folder_path?: string;
  delta_bytes?: number;
  new_size_bytes?: number;
  file_delta?: number;
  reason?: string;
  timestamp?: string;
}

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

export type DatasetName = keyof AtlasBundle;

export interface CommonProps {
  bundle: AtlasBundle;
  favorites: string[];
  onToggleFavorite: (p: string) => void;
  onNavigate: (p: PageId, drive?: string) => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[], duplicateOnly?: boolean) => void;
  lang?: Lang;
  onSetLang?: (l: Lang) => void;
  onTriggerRescan?: (cat: string) => void;
  onRefreshBundle?: () => void;
  scanStatus?: any;
  settings?: AtlasSettings;
  onSaveSettings?: (next: AtlasSettings) => Promise<boolean | void>;
  onIgnoreDuplicate?: (hash: string) => Promise<void>;
  onUnignoreDuplicate?: (hash: string) => Promise<void>;
  onToast?: (msg: string) => void;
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
