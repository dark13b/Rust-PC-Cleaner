import React, { useEffect, useState } from 'react';
import {
  LineChart, Line, XAxis, YAxis, Tooltip, ResponsiveContainer, BarChart, Bar, CartesianGrid,
} from 'recharts';
import { Cpu, Shield, Activity, Battery, HardDrive, Lock, Play, Pause } from 'lucide-react';
import { AtlasBundle, PageId, fmtGB, fmtTime } from '../types';
import { Badge, BentoCard, FreshnessBar, LimitationsBox, severityTone } from '../components/UiPrimitives';

interface CommonProps {
  bundle: AtlasBundle;
  favorites: string[];
  onToggleFavorite: (p: string) => void;
  onNavigate: (p: PageId) => void;
  onInspectPath: (p: string) => void;
  onRequestRecycle: (paths: string[]) => void;
}

/* ==================== 10. APPLICATIONS ==================== */
export function ApplicationsPage({ bundle }: CommonProps) {
  const appsData = bundle.applications || {};
  const sum = appsData.summary || {};
  const [query, setQuery] = useState('');
  const apps = (appsData.applications || []).filter((a: any) =>
    !query || String(a.name || '').toLowerCase().includes(query.toLowerCase()) || String(a.publisher || '').toLowerCase().includes(query.toLowerCase())
  );

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={appsData.generated_at} note="Usage is NOT guessed when Windows does not record reliable last-used timestamps" />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Installed Applications</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.total_installed_apps || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Startup Entries</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.startup_entries_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Overlapping Categories</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{sum.overlapping_categories_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Winget Updates Detected</div>
          <div className="mt-1 text-2xl font-bold text-slate-900">{sum.updates_available_count || 0}</div>
        </BentoCard>
      </div>

      {(appsData.overlapping_software || []).length > 0 && (
        <BentoCard title="Overlapping / Similar Applications" subtitle="Multiple installed tools serving similar functions">
          <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
            {appsData.overlapping_software.map((ov: any) => (
              <div key={ov.category} className="rounded-xl border border-slate-100 bg-slate-50/60 p-3 text-xs">
                <div className="font-semibold text-slate-900 mb-1.5">{ov.category} ({ov.count})</div>
                <div className="flex flex-wrap gap-1">
                  {ov.apps.map((n: string) => <Badge key={n} tone="neutral">{n}</Badge>)}
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      <div className="grid grid-cols-1 lg:grid-cols-12 gap-5">
        <BentoCard
          className="lg:col-span-8"
          title="Installed Applications Registry"
          subtitle={`Showing ${Math.min(apps.length, 80)} of ${apps.length} matching applications`}
          action={
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Filter apps or publisher..."
              className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs outline-none focus:border-blue-400"
            />
          }
        >
          <div className="overflow-x-auto max-h-[460px] overflow-y-auto">
            <table className="w-full text-left text-xs">
              <thead className="sticky top-0 bg-white">
                <tr className="border-b border-slate-200 text-slate-500">
                  <th className="py-2 pr-3">Application</th>
                  <th className="py-2 pr-3">Version</th>
                  <th className="py-2 pr-3">Publisher</th>
                  <th className="py-2 text-right">Est. Size</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {apps.slice(0, 80).map((a: any, i: number) => (
                  <tr key={`${a.name}-${i}`} className="hover:bg-slate-50/70">
                    <td className="py-2 pr-3 font-medium text-slate-900">{a.name}</td>
                    <td className="py-2 pr-3 font-mono text-[11px] text-slate-500">{a.version}</td>
                    <td className="py-2 pr-3 text-slate-600">{a.publisher}</td>
                    <td className="py-2 text-right font-mono text-slate-700">
                      {a.estimated_size_mb ? (a.estimated_size_mb >= 1024 ? fmtGB(a.estimated_size_mb / 1024) : `${a.estimated_size_mb} MB`) : '—'}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </BentoCard>

        <BentoCard className="lg:col-span-4" title="Startup Run Entries" subtitle="Programs configured to launch at Windows logon">
          <div className="space-y-2 max-h-[460px] overflow-y-auto pr-1">
            {(appsData.startup_run_keys || []).map((s: any, i: number) => (
              <div key={i} className="rounded-xl border border-slate-100 bg-slate-50/50 p-2.5 text-xs">
                <div className="flex items-center justify-between">
                  <span className="font-semibold text-slate-900">{s.Name}</span>
                  <Badge tone="blue">{s.Scope}</Badge>
                </div>
                <div className="mt-1 font-mono text-[10px] text-slate-500 break-all">{s.Command}</div>
              </div>
            ))}
          </div>
        </BentoCard>
      </div>
    </div>
  );
}

/* ==================== 11. HARDWARE HEALTH ==================== */
export function HardwareHealthPage({ bundle }: CommonProps) {
  const inv = bundle.system_inventory || {};
  const hw = bundle.hardware_health || {};
  const cpu = inv.cpu || {};
  const mb = inv.motherboard || {};
  const bios = inv.bios || {};
  const ramMods = inv.ram?.modules || [];
  const nvGpus = hw.gpus_nvidia || [];
  const disks = hw.disks_smart || [];
  const batts = hw.battery?.batteries || [];

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={hw.generated_at} note="Hardware is NEVER marked healthy where sensor telemetry requires elevated privileges" />

      {/* Core Specs Bento */}
      <div className="grid grid-cols-1 md:grid-cols-3 gap-5">
        <BentoCard title="Processor & Platform" subtitle={`${inv.computer?.Manufacturer || ''} ${inv.computer?.Model || ''}`}>
          <div className="space-y-1.5 text-xs">
            <div className="font-semibold text-slate-900">{cpu.Name || 'Unknown CPU'}</div>
            <div className="text-slate-500">Cores / Threads: <strong className="text-slate-800">{cpu.NumberOfCores ?? '—'} / {cpu.NumberOfLogicalProcessors ?? '—'}</strong></div>
            <div className="text-slate-500">Max Clock: <strong className="text-slate-800">{cpu.MaxClockSpeed != null ? `${cpu.MaxClockSpeed} MHz` : '—'}</strong></div>
            <div className="text-slate-500">Motherboard: <strong className="text-slate-800">{[mb.Manufacturer, mb.Product].filter(Boolean).join(' ') || '—'}</strong></div>
            <div className="text-slate-500">BIOS: <strong className="text-slate-800">{bios.SMBIOSBIOSVersion ?? '—'}</strong></div>
            <div className="text-slate-500">CPU Temp: <Badge tone="amber">{hw.cpu_temp_status ?? '—'}</Badge></div>
          </div>
        </BentoCard>

        <BentoCard title="GPU & VRAM Telemetry" subtitle="Verified via nvidia-smi & CIM">
          {nvGpus.length > 0 ? (
            nvGpus.map((g: any, i: number) => (
              <div key={i} className="space-y-1.5 text-xs">
                <div className="font-semibold text-slate-900">{g.name || 'GPU'}</div>
                <div className="text-slate-500">Driver: <strong className="font-mono text-slate-800">{g.driver_version ?? '—'}</strong></div>
                <div className="text-slate-500">VRAM: <strong className="text-slate-800">{g.vram_used_mb ?? '—'} / {g.vram_total_mb ?? '—'} MB</strong></div>
                <div className="text-slate-500">Temp: <Badge tone={(g.temperature_c || 0) >= 80 ? 'coral' : 'blue'}>{g.temperature_c ?? '—'} °C</Badge></div>
                <div className="text-slate-500">Power: <strong className="text-slate-800">{g.power_draw_w ?? '—'}W / {g.power_limit_w ?? '—'}W{g.pstate ? ` (${g.pstate})` : ''}</strong></div>
              </div>
            ))
          ) : (
            <p className="text-xs text-slate-500">No NVIDIA GPU telemetry available.</p>
          )}
        </BentoCard>

        <BentoCard title="Memory & Battery" subtitle={`${inv.ram?.total_gb ?? 0} GB Total Physical RAM`}>
          <div className="space-y-2 text-xs">
            {ramMods.map((m: any, i: number) => (
              <div key={i} className="flex justify-between rounded-lg bg-slate-50 px-2.5 py-1.5">
                <span className="font-medium text-slate-700">{m.DeviceLocator || `DIMM ${i + 1}`}</span>
                <span className="font-mono text-slate-900">{Math.round((m.Capacity || 0) / 1024 ** 3)} GB @ {m.ConfiguredClockSpeed || m.Speed || '—'} MHz</span>
              </div>
            ))}
            {batts.map((b: any, i: number) => (
              <div key={i} className="mt-2 rounded-xl border border-amber-100 bg-amber-50/40 p-2.5">
                <div className="flex items-center justify-between font-semibold text-slate-900">
                  <span className="flex items-center gap-1"><Battery className="h-3.5 w-3.5 text-amber-600" /> Battery Health</span>
                  <Badge tone={(b.wear_percent || 0) >= 25 ? 'amber' : 'blue'}>{b.health_percent ?? '—'}% ({b.wear_percent ?? '—'}% wear)</Badge>
                </div>
                <div className="mt-1 text-[11px] text-slate-600">
                  {b.full_charge_capacity_mwh?.toLocaleString() ?? '—'} / {b.design_capacity_mwh?.toLocaleString() ?? '—'} mWh · Cycles: {b.cycle_count ?? 'N/A'}
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      </div>

      {/* Physical Disks & SMART */}
      <BentoCard title="Storage Devices & SMART Reliability" subtitle="NVMe / SSD operational health and endurance counters">
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          {disks.map((d: any, i: number) => (
            <div key={i} className="rounded-xl border border-slate-100 bg-slate-50/50 p-3.5 text-xs">
              <div className="flex items-center justify-between mb-1.5">
                <span className="font-semibold text-slate-900">{d.FriendlyName}</span>
                <Badge tone={d.HealthStatus === 'Healthy' ? 'blue' : 'coral'}>{d.HealthStatus}</Badge>
              </div>
              <div className="grid grid-cols-2 gap-1 text-[11px] text-slate-600">
                <span>Bus / Media: <strong>{d.BusType ?? '—'} / {d.MediaType ?? '—'}</strong></span>
                <span>Capacity: <strong>{d.SizeGB != null ? `${d.SizeGB} GB` : '—'}</strong></span>
                <span>Temp: <strong>{d.Temperature !== null && d.Temperature !== undefined ? `${d.Temperature}°C` : 'Admin required'}</strong></span>
                <span>Wear: <strong>{d.Wear !== null && d.Wear !== undefined ? `${d.Wear}%` : 'Admin required'}</strong></span>
              </div>
            </div>
          ))}
        </div>
      </BentoCard>

      {(hw.issues || []).length > 0 && (
        <BentoCard title="Confirmed Hardware Issues">
          <div className="space-y-2">
            {hw.issues.map((iss: any, i: number) => (
              <div key={i} className="rounded-xl border border-rose-100 bg-rose-50/40 p-3 text-xs">
                <div className="flex items-center justify-between">
                  <span className="font-semibold text-slate-900">{iss.title}</span>
                  <Badge tone={severityTone(iss.severity)}>{iss.severity}</Badge>
                </div>
                <p className="mt-1 text-slate-600">{iss.evidence}</p>
                <p className="mt-1 text-blue-700 font-medium">Recommendation: {iss.recommendation}</p>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      <LimitationsBox items={hw.limitations} />
    </div>
  );
}

/* ==================== 12. SYSTEM HEALTH ==================== */
export function SystemHealthPage({ bundle }: CommonProps) {
  const os = bundle.os_health || {};
  const sum = os.summary || {};

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={os.generated_at} note="Read-only Windows Event Logs (last 30 days), Reliability Monitor & Minidumps" />

      <div className="grid grid-cols-2 md:grid-cols-5 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Confirmed OS Issues</div>
          <div className="mt-1 text-2xl font-bold text-rose-600">{sum.confirmed_issues_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">System Errors (30d)</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{sum.system_errors_30d || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Unexpected Shutdowns</div>
          <div className="mt-1 text-2xl font-bold text-rose-600">{sum.unexpected_shutdowns_30d || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">BSOD Minidumps</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.bsod_minidumps_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Disk/NTFS Events (30d)</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.disk_events_30d || 0}</div>
        </BentoCard>
      </div>

      <BentoCard title="Confirmed Operating System Issues" subtitle="Separated from noisy warnings; includes evidence, cause & risk">
        {(os.issues || []).length === 0 ? (
          <p className="text-xs text-slate-500">No confirmed high-severity OS errors found in last 30 days.</p>
        ) : (
          <div className="space-y-3">
            {os.issues.map((iss: any, i: number) => (
              <div key={i} className="rounded-xl border border-slate-100 bg-slate-50/60 p-3.5 text-xs">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-bold text-slate-900">{iss.title}</span>
                  <div className="flex gap-1.5">
                    <Badge tone={severityTone(iss.severity)}>{iss.severity}</Badge>
                    <Badge tone="neutral">{iss.frequency}</Badge>
                  </div>
                </div>
                <p className="mt-1.5 text-slate-600"><strong>Likely cause:</strong> {iss.likely_cause}</p>
                <p className="mt-1 text-slate-500 font-mono text-[11px]">{iss.evidence}</p>
                <p className="mt-1.5 text-blue-700 font-medium">Recommended: {iss.recommendation}</p>
              </div>
            ))}
          </div>
        )}
      </BentoCard>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard title="Top Recurring System Event Errors (30d)" subtitle="Grouped by provider & event ID">
          <div className="space-y-2 max-h-72 overflow-y-auto pr-1">
            {(os.system_errors_grouped || []).map((e: any, i: number) => (
              <div key={i} className="rounded-xl border border-slate-100 bg-slate-50/50 p-2.5 text-xs">
                <div className="flex justify-between">
                  <span className="font-semibold text-slate-800">{e.provider} (ID {e.event_id})</span>
                  <Badge tone={e.count_30d >= 10 ? 'coral' : 'amber'}>{e.count_30d}×</Badge>
                </div>
                <p className="mt-1 text-[11px] text-slate-500 line-clamp-2">{e.sample_message}</p>
              </div>
            ))}
          </div>
        </BentoCard>

        <BentoCard title="Top Recurring Application Errors (30d)" subtitle="Grouped by application source & event ID">
          <div className="space-y-2 max-h-72 overflow-y-auto pr-1">
            {(os.app_errors_grouped || []).map((e: any, i: number) => (
              <div key={i} className="rounded-xl border border-slate-100 bg-slate-50/50 p-2.5 text-xs">
                <div className="flex justify-between">
                  <span className="font-semibold text-slate-800">{e.provider} (ID {e.event_id})</span>
                  <Badge tone="amber">{e.count_30d}×</Badge>
                </div>
                <p className="mt-1 text-[11px] text-slate-500 line-clamp-2">{e.sample_message}</p>
              </div>
            ))}
          </div>
        </BentoCard>
      </div>

      <LimitationsBox items={os.limitations} />
    </div>
  );
}

/* ==================== 13. RAM & PERFORMANCE ==================== */
export function PerformancePage({ bundle }: CommonProps) {
  const perf = bundle.performance || {};
  const avg = perf.averages || {};
  const snaps = perf.snapshots || [];
  const topRam = perf.top_ram_grouped || [];
  const [liveMode, setLiveMode] = useState(false);
  const [livePoints, setLivePoints] = useState<any[]>([]);

  useEffect(() => {
    if (!liveMode) return;
    let active = true;
    const poll = async () => {
      try {
        const r = await fetch('/api/live-telemetry');
        if (!r.ok || !active) return;
        const pt = await r.json();
        setLivePoints((prev) => [
          ...prev.slice(-24),
          {
            ...pt,
            label: new Date(pt.timestamp).toLocaleTimeString([], { hour12: false, minute: '2-digit', second: '2-digit' }),
          },
        ]);
      } catch {
        // ignore
      }
    };
    poll();
    const id = setInterval(poll, 2000);
    return () => {
      active = false;
      clearInterval(id);
    };
  }, [liveMode]);

  const latestLive = livePoints[livePoints.length - 1];

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex-1">
          <FreshnessBar
            timestamp={liveMode && latestLive ? latestLive.timestamp : perf.generated_at}
            note={liveMode ? 'LIVE TELEMETRY — Polling localhost every 2s' : `Snapshot (${perf.sample_count || 3} sequential samples)`}
          />
        </div>
        <button
          onClick={() => setLiveMode(!liveMode)}
          className={`mb-4 inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold cursor-pointer shadow-xs ${
            liveMode ? 'bg-rose-600 text-white hover:bg-rose-700' : 'bg-blue-600 text-white hover:bg-blue-700'
          }`}
        >
          {liveMode ? <Pause className="h-3.5 w-3.5" /> : <Play className="h-3.5 w-3.5" />}
          {liveMode ? 'Pause Live Monitor' : 'Start Live Monitor (2s)'}
        </button>
      </div>

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{liveMode ? 'Live RAM Utilization' : 'Avg RAM Utilization'}</div>
          <div className={`mt-1 text-2xl font-bold ${((liveMode && latestLive ? latestLive.ram_percent : avg.ram_percent) || 0) >= 80 ? 'text-rose-600' : 'text-blue-600'}`}>
            {liveMode && latestLive ? (latestLive.ram_percent ?? 0) : (avg.ram_percent ?? 0)}%
          </div>
          <div className="text-[11px] text-slate-400">
            {liveMode && latestLive ? `${latestLive.ram_used_gb ?? 0} / ${latestLive.ram_total_gb ?? 0} GB` : `${avg.ram_used_gb ?? 0} / ${avg.ram_total_gb ?? 0} GB`}
          </div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{liveMode ? 'Live CPU Utilization' : 'Avg CPU Utilization'}</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">
            {liveMode && latestLive ? (latestLive.cpu_percent ?? 0) : (avg.cpu_percent ?? 0)}%
          </div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{liveMode ? 'Live Disk R/W' : 'Commit / Swap Usage'}</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">
            {liveMode && latestLive ? `${latestLive.disk_read_mb_s ?? 0}/${latestLive.disk_write_mb_s ?? 0} MB/s` : `${avg.swap_percent ?? 0}%`}
          </div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{liveMode && latestLive?.gpu ? 'Live GPU Temp / Util' : 'Active Processes'}</div>
          <div className="mt-1 text-2xl font-bold text-slate-900">
            {liveMode && latestLive?.gpu ? `${latestLive.gpu.temp_c ?? '—'}°C · ${latestLive.gpu.util_pct ?? '—'}%` : (perf.total_processes ?? 0)}
          </div>
        </BentoCard>
      </div>

      {(perf.bottlenecks || []).length > 0 && (
        <BentoCard title="Observed Performance Bottlenecks" subtitle="Evidence-based telemetry diagnosis">
          <div className="space-y-2">
            {perf.bottlenecks.map((b: any, i: number) => (
              <div key={i} className="rounded-xl border border-amber-200 bg-amber-50/50 p-3 text-xs">
                <span className="font-bold text-amber-900">{b.category} — {b.status}:</span>{' '}
                <span className="text-amber-900/80">{b.detail}</span>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard
          title={liveMode ? 'Live Streaming CPU & RAM Telemetry (%)' : 'Multi-Sample CPU & RAM Telemetry (%)'}
          subtitle={liveMode ? 'Real-time 2-second rolling window' : 'Observed across consecutive audit samples'}
        >
          <div className="h-64">
            <ResponsiveContainer width="100%" height="100%">
              <LineChart data={liveMode && livePoints.length ? livePoints : snaps}>
                <CartesianGrid strokeDasharray="3 3" stroke="#F1EFEA" />
                <XAxis dataKey={liveMode && livePoints.length ? 'label' : 'sample'} tickFormatter={(v) => (liveMode ? v : `Sample #${v}`)} tick={{ fontSize: 11 }} />
                <YAxis domain={[0, 100]} tick={{ fontSize: 11 }} />
                <Tooltip />
                <Line type="monotone" dataKey="ram_percent" name="RAM %" stroke="#F43F5E" strokeWidth={2.5} dot={{ r: 3 }} isAnimationActive={false} />
                <Line type="monotone" dataKey="cpu_percent" name="CPU %" stroke="#3B82F6" strokeWidth={2.5} dot={{ r: 3 }} isAnimationActive={false} />
                <Line type="monotone" dataKey="swap_percent" name="Commit %" stroke="#F59E0B" strokeWidth={2} dot={false} isAnimationActive={false} />
              </LineChart>
            </ResponsiveContainer>
          </div>
        </BentoCard>

        <BentoCard title="Top Memory-Consuming Applications (Grouped MB)" subtitle="Aggregated across multi-process apps (browsers, IDEs)">
          <div className="h-64">
            <ResponsiveContainer width="100%" height="100%">
              <BarChart data={topRam.slice(0, 10)} layout="vertical" margin={{ left: 20, right: 20 }}>
                <XAxis type="number" tick={{ fontSize: 11 }} />
                <YAxis type="category" dataKey="name" width={125} tick={{ fontSize: 11 }} />
                <Tooltip formatter={(v: any) => [`${v} MB`, 'RAM']} />
                <Bar dataKey="ram_mb" fill="#7C3AED" radius={[0, 8, 8, 0]} />
              </BarChart>
            </ResponsiveContainer>
          </div>
        </BentoCard>
      </div>
    </div>
  );
}

/* ==================== 14. SECURITY & PRIVACY ==================== */
export function SecurityPage({ bundle }: CommonProps) {
  const sec = bundle.security || {};
  const sum = sec.summary || {};

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={sec.generated_at} note="Non-invasive local security review — zero secrets, tokens, or keys read or exposed" />

      <div className="grid grid-cols-2 md:grid-cols-5 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Windows Defender RT</div>
          <div className="mt-1 text-lg font-bold text-blue-600">{sum.realtime_protection ? 'Enabled' : 'Check Needed'}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Firewall Profiles</div>
          <div className="mt-1 text-lg font-bold text-slate-900">{sum.firewall_profiles_enabled || 0} / {sum.firewall_profiles_total || 3} Active</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">TPM 2.0</div>
          <div className="mt-1 text-lg font-bold text-violet-600">{sum.tpm_ready ? 'Ready' : 'Unverified'}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Listening Ports</div>
          <div className="mt-1 text-lg font-bold text-slate-900">{sum.listening_ports_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">Exposed Dev Ports</div>
          <div className="mt-1 text-lg font-bold text-rose-600">{sum.exposed_dev_ports_count || 0}</div>
        </BentoCard>
      </div>

      {(sec.issues || []).length > 0 && (
        <BentoCard title="Security Findings" subtitle="Confirmed posture warnings">
          <div className="space-y-2.5">
            {sec.issues.map((iss: any, i: number) => (
              <div key={i} className="rounded-xl border border-rose-100 bg-rose-50/40 p-3.5 text-xs">
                <div className="flex justify-between">
                  <span className="font-bold text-slate-900">{iss.title}</span>
                  <Badge tone={severityTone(iss.severity)}>{iss.severity}</Badge>
                </div>
                <p className="mt-1 font-mono text-[11px] text-slate-600">{iss.evidence}</p>
                <p className="mt-1 text-blue-700 font-medium">Recommendation: {iss.recommendation}</p>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard title="Protected Credential Locations (Redacted)" subtitle="Presence check ONLY — contents were never opened or read">
          <div className="space-y-2">
            {(sec.protected_credential_locations || []).map((c: any) => (
              <div key={c.path} className="rounded-xl border border-slate-100 bg-slate-50/60 p-3 text-xs">
                <div className="flex items-center justify-between">
                  <span className="font-semibold text-slate-900 flex items-center gap-1.5"><Lock className="h-3.5 w-3.5 text-violet-600" /> {c.description}</span>
                  <Badge tone={String(c.risk || '').startsWith('High') ? 'coral' : 'violet'}>Redacted</Badge>
                </div>
                <div className="mt-1 font-mono text-[11px] text-slate-500">{c.path}</div>
                <div className="mt-1 text-[11px] text-slate-600">{c.risk}</div>
              </div>
            ))}
          </div>
        </BentoCard>

        <BentoCard title="Active Listening Network Ports" subtitle="Top listening TCP sockets mapped to owning process">
          <div className="overflow-x-auto max-h-72 overflow-y-auto">
            <table className="w-full text-left text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-500">
                  <th className="py-1.5 pr-3">Address</th>
                  <th className="py-1.5 pr-3">Port</th>
                  <th className="py-1.5 pr-3">Process</th>
                  <th className="py-1.5">PID</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100 font-mono text-[11px]">
                {(sec.listening_ports || []).slice(0, 40).map((p: any, i: number) => (
                  <tr key={i}>
                    <td className="py-1.5 pr-3 text-slate-600">{p.LocalAddress}</td>
                    <td className="py-1.5 pr-3 font-semibold text-blue-700">{p.LocalPort}</td>
                    <td className="py-1.5 pr-3 text-slate-800">{p.ProcessName || 'System'}</td>
                    <td className="py-1.5 text-slate-400">{p.PID}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </BentoCard>
      </div>

      <LimitationsBox items={sec.limitations} />
    </div>
  );
}
