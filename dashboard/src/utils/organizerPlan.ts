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
  return Object.hasOwn(CATEGORY_MAP, ext) ? CATEGORY_MAP[ext] : 'Other';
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
 * Generates a deterministic dry-run move plan for Smart Folder Organizer (#62).
 * Resolves filename collisions by appending ` (1)`, ` (2)`, ... so an existing
 * destination file is NEVER overwritten.
 */
export function buildOrganizerMovePlan(
  files: OrganizerFileInput[],
  config: OrganizerRuleConfig,
  existingDestPaths: Iterable<string> = []
): OrganizerPlannedMove[] {
  const root = config.targetRoot.replace(/\//g, '\\').replace(/[\\/]+$/, '');
  const occupied = new Set<string>(
    Array.from(existingDestPaths).map((p) => p.replace(/\//g, '\\').toLowerCase())
  );
  // Also mark all source paths so we don't collide with untouched files
  for (const f of files) {
    occupied.add(f.path.replace(/\//g, '\\').toLowerCase());
  }

  const moves: OrganizerPlannedMove[] = [];
  const kw = (config.keywordPrefix || '').trim().toLowerCase();
  const kwFolder = (config.keywordFolder ?? 'Matched').trim();
  if (config.mode === 'keyword' && !validOrganizerBucket(kwFolder)) return [];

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


// A keyword bucket must be one Windows folder name, relative to the inspected folder.
export function validOrganizerBucket(value: string) {
  const name = value.trim();
  return name.length > 0 && name.length <= 255 && !/[<>:"/\\|?*\x00-\x1F]/.test(name) &&
    !name.endsWith('.') && !/^(con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³])(\..*)?$/i.test(name);
}

export function organizerPreviewScript(moves: OrganizerPlannedMove[]) {
  // Pass paths as data, including apostrophes, brackets, Unicode and dollar signs.
  const records = moves.map(({ sourcePath, destPath }) => ({ sourcePath, destPath }));
  return [
    '# ATLAS Smart Folder Organizer preview. Both operations use -WhatIf.',
    '# Existing destinations are skipped. Review every path before applying changes.',
    "$ErrorActionPreference = 'Stop'",
    "$plan = @'",
    JSON.stringify(records, null, 2),
    "'@",
    'foreach ($move in ($plan | ConvertFrom-Json)) {',
    '  if (!(Test-Path -LiteralPath $move.sourcePath -PathType Leaf) -or (Test-Path -LiteralPath $move.destPath)) {',
    '    Write-Warning ("Skipped missing source or occupied destination: " + $move.destPath)',
    '    continue',
    '  }',
    '  $folder = Split-Path -LiteralPath $move.destPath',
    '  if (!(Test-Path -LiteralPath $folder -PathType Container)) {',
    '    New-Item -ItemType Directory -Path $folder -WhatIf | Out-Null',
    '  }',
    '  Move-Item -LiteralPath $move.sourcePath -Destination $move.destPath -WhatIf',
    '}',
    '',
  ].join('\n').replace(/\n/g, '\r\n');
}
