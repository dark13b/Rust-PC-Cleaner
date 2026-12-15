import React, { useEffect, useState } from 'react';
import {
  X, FolderOpen, Copy, Check, Trash2, AlertTriangle, CheckCircle2,
  Folder, File, ArrowUp, RefreshCw, ShieldAlert,
} from 'lucide-react';
import { copyToClipboard, fmtGB, fmtTime, openLocalFolder } from '../types';
import { Badge } from './UiPrimitives';

export function InspectorDrawer({
  path,
  onClose,
  onInspectPath,
  onRequestRecycle,
}: {
  path: string | null;
  onClose: () => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
}) {
  const [info, setInfo] = useState<any>(null);
  const [loading, setLoading] = useState(false);
  const [copied, setCopied] = useState(false);

  const load = async (target: string) => {
    setLoading(true);
    try {
      const r = await fetch('/api/inspect-path', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: target }),
      });
      setInfo(await r.json());
    } catch {
      setInfo({ path: target, exists: false, error: 'Failed to inspect path' });
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (path) load(path);
  }, [path]);

  if (!path) return null;

  return (
    <div className="fixed inset-0 z-50 flex justify-end bg-slate-900/20 backdrop-blur-[1px]" onClick={onClose}>
      <div
        className="w-full max-w-lg bg-white h-full shadow-2xl border-l border-slate-200 flex flex-col overflow-hidden"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between px-5 py-4 border-b border-slate-100 bg-[#FAF9F6]">
          <div className="min-w-0 pr-3">
            <div className="text-xs font-semibold text-blue-600 uppercase tracking-wider">Live Disk Inspector</div>
            <div className="text-sm font-bold text-slate-900 truncate">{info?.name || path}</div>
          </div>
          <button onClick={onClose} className="rounded-xl p-1.5 text-slate-400 hover:bg-slate-200/60 hover:text-slate-700 cursor-pointer">
            <X className="h-5 w-5" />
          </button>
        </div>

        <div className="flex-1 overflow-y-auto p-5 space-y-4">
          {loading ? (
            <div className="flex items-center gap-2 text-xs text-slate-500 py-8 justify-center">
              <RefreshCw className="h-4 w-4 animate-spin text-blue-600" /> Verifying live status on disk...
            </div>
          ) : info ? (
            <>
              {/* Live Existence Verification */}
              <div
                className={`rounded-2xl border p-3.5 flex items-center justify-between gap-2 ${
                  info.exists ? 'border-blue-200 bg-blue-50/50' : 'border-rose-200 bg-rose-50/60'
                }`}
              >
                <div className="flex items-center gap-2 text-xs font-semibold">
                  {info.exists ? (
                    <>
                      <CheckCircle2 className="h-4 w-4 text-blue-600" />
                      <span className="text-blue-900">Verified Live on Disk</span>
                    </>
                  ) : (
                    <>
                      <AlertTriangle className="h-4 w-4 text-rose-600" />
                      <span className="text-rose-900">Not Found — Already Deleted or Moved</span>
                    </>
                  )}
                </div>
                <button
                  onClick={() => load(path)}
                  className="text-[11px] font-medium text-slate-600 hover:text-blue-600 flex items-center gap-1 cursor-pointer"
                >
                  <RefreshCw className="h-3 w-3" /> Re-check
                </button>
              </div>

              {/* Path Box */}
              <div className="rounded-xl bg-slate-50 border border-slate-200/70 p-3">
                <div className="text-[10px] font-semibold uppercase text-slate-400 mb-1">Full Path</div>
                <div className="font-mono text-[11px] text-slate-800 break-all">{info.path}</div>
              </div>

              {/* Quick Actions */}
              {info.exists && (
                <div className="flex flex-wrap gap-2">
                  <button
                    onClick={async () => {
                      await copyToClipboard(info.path);
                      setCopied(true);
                      setTimeout(() => setCopied(false), 1500);
                    }}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {copied ? <Check className="h-3.5 w-3.5 text-blue-600" /> : <Copy className="h-3.5 w-3.5" />}
                    {copied ? 'Copied' : 'Copy Path'}
                  </button>
                  <button
                    onClick={() => openLocalFolder(info.path)}
                    className="inline-flex items-center gap-1.5 rounded-xl bg-blue-600 px-3 py-2 text-xs font-semibold text-white hover:bg-blue-700 cursor-pointer"
                  >
                    <FolderOpen className="h-3.5 w-3.5" /> Open in Explorer
                  </button>
                  {info.parent && (
                    <button
                      onClick={() => onInspectPath(info.parent)}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
                    >
                      <ArrowUp className="h-3.5 w-3.5" /> Parent Folder
                    </button>
                  )}
                  <button
                    onClick={() => onRequestRecycle([info.path])}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs font-semibold text-rose-700 hover:bg-rose-100 cursor-pointer"
                  >
                    <Trash2 className="h-3.5 w-3.5" /> Move to Recycle Bin
                  </button>
                </div>
              )}

              {/* Metadata */}
              {info.exists && (
                <div className="grid grid-cols-2 gap-3 text-xs">
                  <div className="rounded-xl border border-slate-100 bg-slate-50/50 p-3">
                    <div className="text-[10px] text-slate-400">Type</div>
                    <div className="font-semibold text-slate-900 mt-0.5">{info.is_dir ? 'Directory / Folder' : 'File'}</div>
                  </div>
                  <div className="rounded-xl border border-slate-100 bg-slate-50/50 p-3">
                    <div className="text-[10px] text-slate-400">Direct Size</div>
                    <div className="font-mono font-semibold text-slate-900 mt-0.5">
                      {info.is_dir ? `${info.children?.length || 0} direct items` : (info.size_mb ?? 0) >= 1024 ? fmtGB((info.size_mb ?? 0) / 1024) : `${info.size_mb ?? 0} MB`}
                    </div>
                  </div>
                  <div className="rounded-xl border border-slate-100 bg-slate-50/50 p-3">
                    <div className="text-[10px] text-slate-400">Modified</div>
                    <div className="font-medium text-slate-800 mt-0.5">{fmtTime(info.mtime)}</div>
                  </div>
                  <div className="rounded-xl border border-slate-100 bg-slate-50/50 p-3">
                    <div className="text-[10px] text-slate-400">Created</div>
                    <div className="font-medium text-slate-800 mt-0.5">{fmtTime(info.ctime)}</div>
                  </div>
                </div>
              )}

              {/* Live Directory Browser inside Drawer */}
              {info.exists && info.is_dir && info.children?.length > 0 && (
                <div>
                  <div className="text-xs font-semibold text-slate-700 mb-2">Live Directory Contents ({info.children.length})</div>
                  <div className="space-y-1.5">
                    {info.children.map((c: any) => (
                      <button
                        key={c.path}
                        onClick={() => onInspectPath(c.path)}
                        className="w-full flex items-center justify-between gap-2 rounded-xl border border-slate-100 bg-white px-3 py-2 text-left text-xs hover:border-blue-200 hover:bg-blue-50/30 transition cursor-pointer"
                      >
                        <div className="flex items-center gap-2 min-w-0">
                          {c.is_dir ? (
                            <Folder className="h-3.5 w-3.5 text-blue-500 shrink-0" />
                          ) : (
                            <File className="h-3.5 w-3.5 text-slate-400 shrink-0" />
                          )}
                          <span className="truncate font-medium text-slate-800">{c.name}</span>
                        </div>
                        <span className="font-mono text-[11px] text-slate-500 shrink-0">
                          {c.is_dir ? 'Folder →' : `${((c.size_bytes || 0) / 1048576).toFixed(1)} MB`}
                        </span>
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </>
          ) : null}
        </div>
      </div>
    </div>
  );
}

export function RecycleConfirmModal({
  paths,
  onCancel,
  onDone,
}: {
  paths: string[] | null;
  onCancel: () => void;
  onDone: (result: any) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<any>(null);

  if (!paths || paths.length === 0) return null;

  const execute = async () => {
    setBusy(true);
    try {
      const r = await fetch('/api/recycle', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ confirmed: true, paths }),
      });
      const data = await r.json();
      setResult(data);
      onDone(data);
    } catch (e: any) {
      setResult({ error: e.message || 'Failed' });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/30 backdrop-blur-[2px] p-4">
      <div className="w-full max-w-lg rounded-2xl bg-white border border-slate-200 shadow-2xl p-6 space-y-4">
        <div className="flex items-start gap-3">
          <div className="rounded-xl bg-rose-50 p-2.5 text-rose-600">
            <ShieldAlert className="h-5 w-5" />
          </div>
          <div>
            <h3 className="text-base font-bold text-slate-900">Confirm Safe Move to Recycle Bin</h3>
            <p className="mt-1 text-xs text-slate-500">
              Items will be moved to the Windows Recycle Bin (reversible). System directories are strictly blocked.
            </p>
          </div>
        </div>

        <div className="max-h-48 overflow-y-auto rounded-xl border border-slate-100 bg-slate-50 p-3 space-y-1">
          {paths.map((p) => (
            <div key={p} className="font-mono text-[11px] text-slate-700 break-all">• {p}</div>
          ))}
        </div>

        {result && (
          <div className="rounded-xl border border-blue-200 bg-blue-50/70 p-3 text-xs text-blue-900">
            Moved <strong>{result.moved_count || 0}</strong> item(s) to Recycle Bin (freed <strong>{result.freed_mb || 0} MB</strong>).
            {result.failed_count > 0 && <span className="text-rose-700 ml-1">({result.failed_count} skipped/failed)</span>}
          </div>
        )}

        <div className="flex justify-end gap-2 pt-2">
          <button
            onClick={onCancel}
            className="rounded-xl border border-slate-200 bg-white px-4 py-2 text-xs font-semibold text-slate-700 hover:bg-slate-50 cursor-pointer"
          >
            {result ? 'Close' : 'Cancel'}
          </button>
          {!result && (
            <button
              disabled={busy}
              onClick={execute}
              className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-4 py-2 text-xs font-semibold text-white hover:bg-rose-700 disabled:opacity-60 cursor-pointer"
            >
              <Trash2 className="h-3.5 w-3.5" /> {busy ? 'Moving...' : `Move ${paths.length} Item(s) to Recycle Bin`}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
