import { DuplicateFolderGroup } from '../types';

export type SmartDuplicateRule =
  | 'keep_newest'
  | 'keep_oldest'
  | 'keep_shortest_path'
  | 'keep_highest_resolution'
  | 'prefer_folder';

export interface DuplicateFileEntry {
  name?: string;
  path: string;
  mtime?: string;
  size_bytes?: number;
  width?: number;
  height?: number;
  resolution_px?: number;
  is_recommended_keep?: boolean;
}

export interface DuplicateGroupEntry {
  hash_sha256: string;
  copies?: number;
  recoverable_mb?: number;
  files: DuplicateFileEntry[];
}

export interface SmartSelectionResult {
  selectedPaths: Record<string, boolean>;
  keptByGroup: Record<string, string>;
  totalSelected: number;
  totalRecoverableMb: number;
}

function parseTimeMs(mtime?: string): number {
  if (!mtime) return 0;
  const t = Date.parse(mtime);
  return Number.isFinite(t) ? t : 0;
}

function resolutionScore(f: DuplicateFileEntry): number {
  if (typeof f.resolution_px === 'number' && f.resolution_px > 0) return f.resolution_px;
  if (typeof f.width === 'number' && typeof f.height === 'number') return f.width * f.height;
  // Fallback: parse common WxH suffixes in filename (e.g., photo_3840x2160.jpg)
  const m = String(f.name || f.path || '').match(/(\d{3,5})[xX](\d{3,5})/);
  if (m) return Number(m[1]) * Number(m[2]);
  return 0;
}

function normalizePath(p: string): string {
  return (p || '').replace(/\//g, '\\').toLowerCase();
}

/**
 * Deterministically picks the ONE file to retain in a duplicate group according to `rule`,
 * guaranteeing the keep-at-least-one invariant with deterministic tie-breaking (#53).
 */
export function chooseFileToKeep(
  files: DuplicateFileEntry[],
  rule: SmartDuplicateRule,
  preferredFolder?: string
): DuplicateFileEntry | null {
  if (!files || files.length === 0) return null;
  const prefNorm = preferredFolder ? normalizePath(preferredFolder).replace(/\\+$/, '') : '';

  const sorted = [...files].sort((a, b) => {
    let cmp = 0;
    if (rule === 'keep_newest') {
      cmp = parseTimeMs(b.mtime) - parseTimeMs(a.mtime);
    } else if (rule === 'keep_oldest') {
      cmp = parseTimeMs(a.mtime) - parseTimeMs(b.mtime);
    } else if (rule === 'keep_shortest_path') {
      cmp = (a.path || '').length - (b.path || '').length;
    } else if (rule === 'keep_highest_resolution') {
      cmp = resolutionScore(b) - resolutionScore(a);
      if (cmp === 0) cmp = (b.size_bytes || 0) - (a.size_bytes || 0);
    } else if (rule === 'prefer_folder' && prefNorm) {
      const aNorm = normalizePath(a.path);
      const bNorm = normalizePath(b.path);
      const aIn = aNorm === prefNorm || aNorm.startsWith(`${prefNorm}\\`) ? 1 : 0;
      const bIn = bNorm === prefNorm || bNorm.startsWith(`${prefNorm}\\`) ? 1 : 0;
      cmp = bIn - aIn;
    }
    // Deterministic tie-breakers: recommended keep, shorter path, lexicographical path
    if (cmp === 0) {
      const aRec = a.is_recommended_keep ? 1 : 0;
      const bRec = b.is_recommended_keep ? 1 : 0;
      cmp = bRec - aRec;
    }
    if (cmp === 0) cmp = (a.path || '').length - (b.path || '').length;
    if (cmp === 0) cmp = normalizePath(a.path).localeCompare(normalizePath(b.path));
    return cmp;
  });

  return sorted[0] ?? null;
}

/**
 * Applies a smart auto-selection rule across all visible duplicate groups.
 * Strictly enforces the keep-at-least-one invariant: at least one live file in every group
 * is NEVER selected for deletion (#53).
 */
export function applySmartDuplicateRule(
  groups: DuplicateGroupEntry[],
  rule: SmartDuplicateRule,
  options?: { preferredFolder?: string; liveExists?: Record<string, boolean> }
): SmartSelectionResult {
  const selectedPaths: Record<string, boolean> = {};
  const keptByGroup: Record<string, string> = {};
  let totalSelected = 0;
  let totalRecoverableMb = 0;
  const liveExists = options?.liveExists || {};

  for (const g of groups) {
    const liveFiles = (g.files || []).filter((f) => f.path && liveExists[f.path] !== false);
    if (liveFiles.length < 2) continue;

    const keeper = chooseFileToKeep(liveFiles, rule, options?.preferredFolder);
    if (!keeper) continue;

    keptByGroup[g.hash_sha256] = keeper.path;
    const redundant = liveFiles.filter((f) => f.path !== keeper.path);
    const perFileMb =
      redundant.length > 0 && typeof g.recoverable_mb === 'number'
        ? g.recoverable_mb / Math.max(1, liveFiles.length - 1)
        : 0;

    for (const f of redundant) {
      selectedPaths[f.path] = true;
      totalSelected += 1;
      totalRecoverableMb += f.size_bytes ? f.size_bytes / 1_048_576 : perFileMb;
    }
  }

  return {
    selectedPaths,
    keptByGroup,
    totalSelected,
    totalRecoverableMb: Number(totalRecoverableMb.toFixed(2)),
  };
}

/**
 * Enforces keep-at-least-one invariant for DuplicateFolderGroup selection (#25).
 */
export function canToggleDuplicateFolder(
  group: DuplicateFolderGroup,
  folderPath: string,
  currentSelection: Record<string, boolean>,
  nextChecked: boolean
): boolean {
  if (!nextChecked) return true;
  const selectedAfter = group.folders.filter((p) =>
    p === folderPath ? true : !!currentSelection[p]
  );
  return selectedAfter.length < group.folders.length;
}
