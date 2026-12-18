import React from 'react';
import { Eye } from 'lucide-react';
import { DuplicateFolderGroup, fmtGB } from '../types';
import { Badge, BentoCard } from './UiPrimitives';

export interface DuplicateFoldersTabProps {
  dupFolderGroups: DuplicateFolderGroup[];
  onInspectPath: (path: string) => void;
}

export function DuplicateFoldersTab({
  dupFolderGroups,
  onInspectPath,
}: DuplicateFoldersTabProps) {
  return (
    <div className="space-y-3">
      <p className="text-xs text-slate-500">Folder matches are available for inspection. Recycling requires verification of the entire folder tree.</p>
      {dupFolderGroups.length === 0 ? (
        <BentoCard>
          <p className="text-xs text-slate-500 py-4 text-center">
            No matching folder trees detected in the latest storage scan.
          </p>
        </BentoCard>
      ) : (
        dupFolderGroups.map((fg) => (
          <BentoCard key={fg.merkle_hash} className="p-4 space-y-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-bold text-slate-900">
                  {fg.folders.length} matching folder trees · {fg.file_count.toLocaleString()} files each
                </div>
                <div className="font-mono text-[11px] text-slate-500" dir="ltr">
                  Merkle BLAKE3: {fg.merkle_hash.slice(0, 16)}…
                </div>
              </div>
              <div className="flex items-center gap-2">
                <Badge tone="blue">{fmtGB(fg.total_bytes / 1_073_741_824)} each</Badge>
                <Badge tone="coral">Potential savings {fmtGB(fg.recoverable_bytes / 1_073_741_824)}</Badge>
              </div>
            </div>
            <div className="space-y-1.5">
              {fg.folders.map((dirPath, idx) => (
                <div
                  key={dirPath}
                  className="flex items-center justify-between gap-2 rounded-xl border border-slate-100 bg-slate-50/60 px-3 py-2 text-xs"
                >
                  <div className="flex items-center gap-2.5 min-w-0">
                    <Badge tone={idx === 0 ? 'blue' : 'amber'}>
                      {idx === 0 ? 'Primary Copy' : 'Matching Tree'}
                    </Badge>
                    <span className="font-mono text-[11px] text-slate-800 truncate" dir="ltr">
                      {dirPath}
                    </span>
                  </div>
                  <button
                    type="button"
                    onClick={() => onInspectPath(dirPath)}
                    aria-label={`Inspect ${dirPath}`}
                    className="rounded-lg p-1.5 text-slate-500 hover:bg-violet-50 hover:text-violet-600 cursor-pointer shrink-0"
                  >
                    <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                </div>
              ))}
            </div>
          </BentoCard>
        ))
      )}
    </div>
  );
}
