export type OrganizerMode = 'category' | 'date' | 'keyword';

export interface OrganizerFileInput {
  name: string;
  path: string;
  sizeBytes: number;
  mtime?: string;
}

export interface OrganizerPlannedMove {
  id: string;
  sourcePath: string;
  destPath: string;
  bucket: string;
  sizeBytes: number;
  collisionResolved: boolean;
}

export interface OrganizerRuleConfig {
  mode: OrganizerMode;
  targetRoot: string;
  keywordPrefix?: string;
  keywordFolder?: string;
}

const CATEGORY_MAP: Record<string, string> = {
  // Documents
  pdf: 'Documents', doc: 'Documents', docx: 'Documents', xls: 'Documents',
  xlsx: 'Documents', ppt: 'Documents', pptx: 'Documents', txt: 'Documents',
  md: 'Documents', csv: 'Documents', rtf: 'Documents',
  // Images
  png: 'Images', jpg: 'Images', jpeg: 'Images', webp: 'Images', gif: 'Images',
  svg: 'Images', bmp: 'Images', heic: 'Images', ico: 'Images', tif: 'Images',
  // Installers
  exe: 'Installers', msi: 'Installers', msix: 'Installers', dmg: 'Installers',
  pkg: 'Installers', deb: 'Installers', rpm: 'Installers', iso: 'Installers',
  // Archives
  zip: 'Archives', '7z': 'Archives', rar: 'Archives', tar: 'Archives',
  gz: 'Archives', bz2: 'Archives', xz: 'Archives', zst: 'Archives',
  // Media
  mp4: 'Media', mkv: 'Media', mov: 'Media', avi: 'Media', webm: 'Media',
  mp3: 'Media', wav: 'Media', flac: 'Media', m4a: 'Media', ogg: 'Media',
  // Code
  ts: 'Code', tsx: 'Code', js: 'Code', jsx: 'Code', py: 'Code', rs: 'Code',
  go: 'Code', json: 'Code', yaml: 'Code', yml: 'Code', toml: 'Code',
};

export function classifyExtension(filename: string): string {
  const dot = filename.lastIndexOf('.');
  if (dot <= 0) return 'Other';
  const ext = filename.slice(dot + 1).toLowerCase();
  return CATEGORY_MAP[ext] || 'Other';
}

function splitNameAndExt(filename: string): [string, string] {
  const dot = filename.lastIndexOf('.');
  if (dot <= 0) return [filename, ''];
  return [filename.slice(0, dot), filename.slice(dot)];
}

function formatYearMonth(mtime?: string): string {
  if (!mtime) return 'Undated';
  const d = new Date(mtime);
  if (Number.isNaN(d.getTime())) return 'Undated';
  const y = d.getUTCFullYear();
  const m = String(d.getUTCMonth() + 1).padStart(2, '0');
  return `${y}\\${m}`;
}

/**
 * Sanitizes a user-supplied subfolder name to a single safe Windows path segment.
 * Rejects path traversal (`.`/`..`), drive letters (`:`), path separators, and
 * control/reserved characters so moves can never escape `targetRoot`.
 */
export function sanitizeOrganizerFolderSegment(raw?: string): string {
  const cleaned = (raw || '')
    .trim()
    .replace(/[\x00-\x1f\x7f<>:"/\\|?*]/g, '')
    .replace(/\.+$/g, '')
    .trim();
  if (!cleaned || cleaned === '.' || cleaned === '..' || cleaned.includes('..')) {
    return 'Matched';
  }
  return cleaned.slice(0, 80);
}

export function isSafeOrganizerFolderName(raw?: string): boolean {
  const trimmed = (raw || '').trim();
  if (!trimmed) return true;
  if (trimmed === '.' || trimmed === '..' || trimmed.includes('..')) return false;
  if (/[\x00-\x1f\x7f<>:"/\\|?*]/.test(trimmed)) return false;
  if (trimmed.endsWith('.')) return false;
  return true;
}

function encodeUtf8Base64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = '';
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary);
}

/**
 * Generates a command-injection-proof PowerShell dry-run move script (#UI-01).
 * File paths are serialized as UTF-8 JSON inside Base64 (strictly `[A-Za-z0-9+/=]`)
 * and parsed via `ConvertFrom-Json`, eliminating ALL string interpolation and
 * Unicode smart-quote (`U+2018`-`U+201B`) tokenizer breakout vectors.
 * Directory creation uses `[System.IO.Directory]::CreateDirectory` (wildcard-safe for
 * bracketed paths like `[Work]` in PowerShell 5.1) gated behind `$Apply`, `Move-Item`
 * honors `-WhatIf` by default unless `-Apply` is passed, and runtime
 * `Test-Path -LiteralPath` prevents overwriting pre-existing files.
 */
export function buildSafeOrganizerScript(moves: OrganizerPlannedMove[]): string {
  const manifest = moves.map((m) => ({
    source: m.sourcePath,
    destination: m.destPath,
    bucket: m.bucket,
  }));
  const payloadB64 = encodeUtf8Base64(JSON.stringify(manifest));
  return [
    '# ATLAS Smart Folder Organizer — Safe Dry-Run PowerShell Move Script',
    '# Dry-run by default (no directories created and Move-Item runs with -WhatIf). Pass -Apply to execute.',
    'param([switch]$Apply)',
    '',
    "$ErrorActionPreference = 'Stop'",
    `$PlanBase64 = '${payloadB64}'`,
    '$PlanJson = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String($PlanBase64))',
    '$Moves = @($PlanJson | ConvertFrom-Json)',
    '',
    'foreach ($m in $Moves) {',
    '  $src = [string]$m.source',
    '  $dest = [string]$m.destination',
    '  if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { continue }',
    '  $destDir = [System.IO.Path]::GetDirectoryName($dest)',
    '  if ($destDir -and -not (Test-Path -LiteralPath $destDir)) {',
    '    if ($Apply) {',
    '      [System.IO.Directory]::CreateDirectory($destDir) | Out-Null',
    '    } else {',
    '      Write-Host ("What if: Create directory \'{0}\'" -f $destDir)',
    '    }',
    '  }',
    '  $finalDest = $dest',
    '  if (Test-Path -LiteralPath $finalDest) {',
    '    $stem = [System.IO.Path]::GetFileNameWithoutExtension($dest)',
    '    $ext = [System.IO.Path]::GetExtension($dest)',
    '    $counter = 1',
    '    do {',
    '      $finalDest = [System.IO.Path]::Combine($destDir, ("{0} ({1}){2}" -f $stem, $counter, $ext))',
    '      $counter++',
    '    } while (Test-Path -LiteralPath $finalDest)',
    '  }',
    '  Move-Item -LiteralPath $src -Destination $finalDest -WhatIf:(-not $Apply)',
    '}',
  ].join('\r\n');
}

/**
 * Generates a deterministic dry-run move plan for Smart Folder Organizer (#62).
 * Resolves filename collisions by appending ` (1)`, ` (2)`, ... so an existing
 * destination file is NEVER overwritten.
 */
export function buildOrganizerMovePlan(
  files: OrganizerFileInput[],
  config: OrganizerRuleConfig,
  existingDestPaths: Iterable<string> = []
): OrganizerPlannedMove[] {
  const root = config.targetRoot.replace(/[\\/]+$/, '');
  const occupied = new Set<string>(
    Array.from(existingDestPaths).map((p) => p.replace(/\//g, '\\').toLowerCase())
  );
  // Also mark all source paths so we don't collide with untouched files
  for (const f of files) {
    occupied.add(f.path.replace(/\//g, '\\').toLowerCase());
  }

  const moves: OrganizerPlannedMove[] = [];
  const kw = (config.keywordPrefix || '').trim().toLowerCase();
  const kwFolder = sanitizeOrganizerFolderSegment(config.keywordFolder);

  files.forEach((f, idx) => {
    let bucket: string;
    if (config.mode === 'date') {
      bucket = formatYearMonth(f.mtime);
    } else if (config.mode === 'keyword') {
      if (!kw || !f.name.toLowerCase().includes(kw)) return;
      bucket = kwFolder;
    } else {
      bucket = classifyExtension(f.name);
    }

    const [stem, ext] = splitNameAndExt(f.name);
    let candidate = `${root}\\${bucket}\\${f.name}`;
    let collisionResolved = false;

    // Skip if already in exact target path
    if (candidate.toLowerCase() === f.path.replace(/\//g, '\\').toLowerCase()) {
      return;
    }

    let counter = 1;
    while (occupied.has(candidate.toLowerCase())) {
      collisionResolved = true;
      candidate = `${root}\\${bucket}\\${stem} (${counter})${ext}`;
      counter += 1;
    }
    occupied.add(candidate.toLowerCase());

    moves.push({
      id: `ORG-${idx + 1}`,
      sourcePath: f.path,
      destPath: candidate,
      bucket,
      sizeBytes: f.sizeBytes,
      collisionResolved,
    });
  });

  return moves;
}
