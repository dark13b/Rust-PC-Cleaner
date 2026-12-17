import React from 'react';
import { Eye, Trash2 } from 'lucide-react';
import { DuplicateFolderGroup, fmtGB } from '../types';
import { Badge, BentoCard } from './UiPrimitives';
import { canToggleDuplicateFolder } from '../utils/duplicateRules';

export interface DuplicateFoldersTabProps {
  dupFolderGroups: DuplicateFolderGroup[];
  selectedDupFolders: Record<string, boolean>;
  onChangeSelectedDupFolders: (next: Record<string, boolean>) => void;
  onInspectPath: (path: string) => void;
  onRequestRecycle: (paths: string[]) => void;
}

export function DuplicateFoldersTab({
  dupFolderGroups,
  selectedDupFolders,
  onChangeSelectedDupFolders,
  onInspectPath,
  onRequestRecycle,
}: DuplicateFoldersTabProps) {
  const selectedFolderList = Object.entries(selectedDupFolders)
    .filter(([, v]) => v)
    .map(([k]) => k);

  return (
    <div className="space-y-3">
      {selectedFolderList.length > 0 && (
        <div className="flex justify-end">
          <button
            type="button"
            onClick={() => onRequestRecycle(selectedFolderList)}
            className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 cursor-pointer shadow-sm"
          >
            <Trash2 className="h-3.5 w-3.5" aria-hidden="true" /> Move {selectedFolderList.length} Duplicate Folder(s) to Recycle Bin
          </button>
        </div>
      )}
      {dupFolderGroups.length === 0 ? (
        <BentoCard>
          <p className="text-xs text-slate-500 py-4 text-center">
            No identical Merkle-verified duplicate folders detected in the latest storage scan.
          </p>
        </BentoCard>
      ) : (
        dupFolderGroups.map((fg) => (
          <BentoCard key={fg.merkle_hash} className="p-4 space-y-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-bold text-slate-900">
                  {fg.folders.length} identical folder trees · {fg.file_count.toLocaleString()} files each
                </div>
                <div className="font-mono text-[11px] text-slate-500" dir="ltr">
                  Merkle BLAKE3: {fg.merkle_hash.slice(0, 16)}…
                </div>
              </div>
              <div className="flex items-center gap-2">
                <Badge tone="blue">{fmtGB(fg.total_bytes / 1_073_741_824)} each</Badge>
                <Badge tone="coral">Save {fmtGB(fg.recoverable_bytes / 1_073_741_824)}</Badge>
              </div>
            </div>
            <div className="space-y-1.5">
              {fg.folders.map((dirPath, idx) => {
                const checked = !!selectedDupFolders[dirPath];
                const canCheck = canToggleDuplicateFolder(fg, dirPath, selectedDupFolders, true);
                return (
                  <div
                    key={dirPath}
                    className="flex items-center justify-between gap-2 rounded-xl border border-slate-100 bg-slate-50/60 px-3 py-2 text-xs"
                  >
                    <div className="flex items-center gap-2.5 min-w-0">
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={!checked && !canCheck}
                        onChange={(e) => {
                          const nextChecked = e.target.checked;
                          if (!canToggleDuplicateFolder(fg, dirPath, selectedDupFolders, nextChecked)) {
                            return;
                          }
                          onChangeSelectedDupFolders({ ...selectedDupFolders, [dirPath]: nextChecked });
                        }}
                        aria-label={`Select duplicate folder ${dirPath}`}
                        className="h-4 w-4 rounded accent-rose-600 cursor-pointer shrink-0"
                      />
                      <Badge tone={idx === 0 ? 'blue' : 'amber'}>
                        {idx === 0 ? 'Primary Copy' : 'Duplicate Tree'}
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
                );
              })}
            </div>
          </BentoCard>
        ))
      )}
    </div>
  );
}
