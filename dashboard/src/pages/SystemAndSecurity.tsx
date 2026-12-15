import React, { useEffect, useState } from 'react';
import {
  LineChart, Line, XAxis, YAxis, Tooltip, ResponsiveContainer, BarChart, Bar, CartesianGrid,
} from 'recharts';
import { Battery, Lock, Play, Pause } from 'lucide-react';
import { apiFetch } from '../api';
import { AtlasBundle, PageId, fmtGB } from '../types';
import { useI18n } from '../i18n';
import { Badge, BentoCard, FreshnessBar, LimitationsBox, severityTone } from '../components/UiPrimitives';
import {
  SelectedAppForAction,
  StartupManagerPanel,
  UninstallLeftoversModal,
} from '../components/StartupAndUninstallPanel';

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
  const { t } = useI18n();
  const appsData = bundle.applications || {};
  const sum = appsData.summary || {};
  const [query, setQuery] = useState('');
  const [selectedApp, setSelectedApp] = useState<SelectedAppForAction | null>(null);
  const apps = (appsData.applications || []).filter((a: any) =>
    !query || String(a.name || '').toLowerCase().includes(query.toLowerCase()) || String(a.publisher || '').toLowerCase().includes(query.toLowerCase())
  );

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={appsData.generated_at} note={t('apps.freshnessNote')} />

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('apps.kpiInstalled')}</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.total_installed_apps || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('apps.kpiStartup')}</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.startup_entries_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('apps.kpiOverlapping')}</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{sum.overlapping_categories_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('apps.kpiUpdates')}</div>
          <div className="mt-1 text-2xl font-bold text-slate-900">{sum.updates_available_count || 0}</div>
        </BentoCard>
      </div>

      {(appsData.overlapping_software || []).length > 0 && (
        <BentoCard title={t('apps.overlappingTitle')} subtitle={t('apps.overlappingSub')}>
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
          className="lg:col-span-7"
          title={t('apps.registryTitle')}
          subtitle={t('apps.registrySub', { shown: Math.min(apps.length, 80), total: apps.length })}
          action={
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                onClick={() => setSelectedApp({ name: '', mode: 'orphans' })}
                className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
              >
                {t('ws9.scanOrphansBtn')}
              </button>
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t('apps.filterPlaceholder')}
                aria-label={t('apps.filterPlaceholder')}
                className="rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs outline-none focus:border-blue-400"
              />
            </div>
          }
        >
          <div className="overflow-x-auto max-h-[500px] overflow-y-auto">
            <table className="w-full text-start text-xs">
              <thead className="sticky top-0 bg-white">
                <tr className="border-b border-slate-200 text-slate-500">
                  <th className="py-2 pe-3">{t('apps.colApp')}</th>
                  <th className="py-2 pe-3">{t('apps.colVersion')}</th>
                  <th className="py-2 pe-3">{t('apps.colPublisher')}</th>
                  <th className="py-2 pe-3 text-end">{t('apps.colEstSize')}</th>
                  <th className="py-2 text-end">{t('ws9.colActions')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {apps.slice(0, 80).map((a: any, i: number) => (
                  <tr key={`${a.name}-${i}`} className="hover:bg-slate-50/70">
                    <td className="py-2 pe-3 font-medium text-slate-900">{a.name}</td>
                    <td className="py-2 pe-3 font-mono text-[11px] text-slate-500" dir="ltr">{a.version}</td>
                    <td className="py-2 pe-3 text-slate-600">{a.publisher}</td>
                    <td className="py-2 pe-3 text-end font-mono text-slate-700" dir="ltr">
                      {a.estimated_size_mb ? (a.estimated_size_mb >= 1024 ? fmtGB(a.estimated_size_mb / 1024) : `${a.estimated_size_mb} MB`) : '—'}
                    </td>
                    <td className="py-2 text-end">
                      <div className="inline-flex items-center justify-end gap-1.5">
                        {a.has_uninstall_string && a.registry_hive && a.registry_subkey && (
                          <button
                            type="button"
                            onClick={() =>
                              setSelectedApp({
                                name: a.name,
                                publisher: a.publisher,
                                registry_hive: a.registry_hive,
                                registry_subkey: a.registry_subkey,
                                has_uninstall_string: true,
                                mode: 'uninstall',
                              })
                            }
                            aria-label={t('ws9.uninstallAria', { name: a.name })}
                            className="rounded-lg border border-rose-200 bg-rose-50 px-2 py-1 text-[11px] font-medium text-rose-700 hover:bg-rose-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500 cursor-pointer"
                          >
                            {t('ws9.uninstallBtn')}
                          </button>
                        )}
                        <button
                          type="button"
                          onClick={() =>
                            setSelectedApp({
                              name: a.name,
                              publisher: a.publisher,
                              registry_hive: a.registry_hive,
                              registry_subkey: a.registry_subkey,
                              mode: 'leftovers',
                            })
                          }
                          aria-label={t('ws9.leftoversAria', { name: a.name })}
                          className="rounded-lg border border-slate-200 bg-white px-2 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-500 cursor-pointer"
                        >
                          {t('ws9.leftoversBtn')}
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </BentoCard>

        <StartupManagerPanel
          initialEntries={appsData.startup_run_keys}
          initialBootDuration={appsData.boot_duration}
        />
      </div>

      <UninstallLeftoversModal
        target={selectedApp}
        onClose={() => setSelectedApp(null)}
      />
    </div>
  );
}

/* ==================== 11. HARDWARE HEALTH ==================== */
export function HardwareHealthPage({ bundle }: CommonProps) {
  const { t } = useI18n();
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
      <FreshnessBar timestamp={hw.generated_at} note={t('hardware.freshnessNote')} />

      {/* Core Specs Bento */}
      <div className="grid grid-cols-1 md:grid-cols-3 gap-5">
        <BentoCard title={t('hardware.cpuTitle')} subtitle={`${inv.computer?.Manufacturer || ''} ${inv.computer?.Model || ''}`}>
          <div className="space-y-1.5 text-xs">
            <div className="font-semibold text-slate-900" dir="ltr">{cpu.Name || t('hardware.unknownCpu')}</div>
            <div className="text-slate-500">{t('hardware.coresThreads')} <strong className="text-slate-800" dir="ltr">{cpu.NumberOfCores ?? '—'} / {cpu.NumberOfLogicalProcessors ?? '—'}</strong></div>
            <div className="text-slate-500">{t('hardware.maxClock')} <strong className="text-slate-800" dir="ltr">{cpu.MaxClockSpeed != null ? `${cpu.MaxClockSpeed} MHz` : '—'}</strong></div>
            <div className="text-slate-500">{t('hardware.motherboard')} <strong className="text-slate-800" dir="ltr">{[mb.Manufacturer, mb.Product].filter(Boolean).join(' ') || '—'}</strong></div>
            <div className="text-slate-500">{t('hardware.bios')} <strong className="text-slate-800" dir="ltr">{bios.SMBIOSBIOSVersion ?? '—'}</strong></div>
            <div className="text-slate-500">{t('hardware.cpuTemp')} <Badge tone="amber">{hw.cpu_temp_status ?? '—'}</Badge></div>
          </div>
        </BentoCard>

        <BentoCard title={t('hardware.gpuTitle')} subtitle={t('hardware.gpuSub')}>
          {nvGpus.length > 0 ? (
            nvGpus.map((g: any, i: number) => (
              <div key={i} className="space-y-1.5 text-xs">
                <div className="font-semibold text-slate-900" dir="ltr">{g.name || 'GPU'}</div>
                <div className="text-slate-500">{t('hardware.driver')} <strong className="font-mono text-slate-800" dir="ltr">{g.driver_version ?? '—'}</strong></div>
                <div className="text-slate-500">{t('hardware.vram')} <strong className="text-slate-800" dir="ltr">{g.vram_used_mb ?? '—'} / {g.vram_total_mb ?? '—'} MB</strong></div>
                <div className="text-slate-500">{t('hardware.temp')} <Badge tone={(g.temperature_c || 0) >= 80 ? 'coral' : 'blue'}><span dir="ltr">{g.temperature_c ?? '—'} °C</span></Badge></div>
                <div className="text-slate-500">{t('hardware.power')} <strong className="text-slate-800" dir="ltr">{g.power_draw_w ?? '—'}W / {g.power_limit_w ?? '—'}W{g.pstate ? ` (${g.pstate})` : ''}</strong></div>
              </div>
            ))
          ) : (
            <p className="text-xs text-slate-500">{t('hardware.noNvidia')}</p>
          )}
        </BentoCard>

        <BentoCard title={t('hardware.memBattTitle')} subtitle={t('hardware.memBattSub', { gb: inv.ram?.total_gb ?? 0 })}>
          <div className="space-y-2 text-xs">
            {ramMods.map((m: any, i: number) => (
              <div key={i} className="flex justify-between rounded-lg bg-slate-50 px-2.5 py-1.5">
                <span className="font-medium text-slate-700" dir="ltr">{m.DeviceLocator || `DIMM ${i + 1}`}</span>
                <span className="font-mono text-slate-900" dir="ltr">{Math.round((m.Capacity || 0) / 1024 ** 3)} GB @ {m.ConfiguredClockSpeed || m.Speed || '—'} MHz</span>
              </div>
            ))}
            {batts.map((b: any, i: number) => (
              <div key={i} className="mt-2 rounded-xl border border-amber-100 bg-amber-50/40 p-2.5">
                <div className="flex items-center justify-between font-semibold text-slate-900 gap-2">
                  <span className="flex items-center gap-1"><Battery className="h-3.5 w-3.5 text-amber-600 shrink-0" /> {t('hardware.batteryHealth')}</span>
                  <Badge tone={(b.wear_percent || 0) >= 25 ? 'amber' : 'blue'}>
                    {t('hardware.batteryWear', { health: b.health_percent ?? '—', wear: b.wear_percent ?? '—' })}
                  </Badge>
                </div>
                <div className="mt-1 text-[11px] text-slate-600">
                  <span dir="ltr">{b.full_charge_capacity_mwh?.toLocaleString() ?? '—'} / {b.design_capacity_mwh?.toLocaleString() ?? '—'} mWh</span> ·{' '}
                  {t('hardware.batteryCycles', { cycles: b.cycle_count ?? t('common.na') })}
                </div>
              </div>
            ))}
          </div>
        </BentoCard>
      </div>

      {/* Physical Disks & SMART */}
      <BentoCard title={t('hardware.disksTitle')} subtitle={t('hardware.disksSub')}>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          {disks.map((d: any, i: number) => (
            <div key={i} className="rounded-xl border border-slate-100 bg-slate-50/50 p-3.5 text-xs">
              <div className="flex items-center justify-between mb-1.5 gap-2">
                <span className="font-semibold text-slate-900" dir="ltr">{d.FriendlyName}</span>
                <Badge tone={d.HealthStatus === 'Healthy' ? 'blue' : 'coral'}>{d.HealthStatus}</Badge>
              </div>
              <div className="grid grid-cols-2 gap-1 text-[11px] text-slate-600">
                <span>{t('hardware.busMedia')} <strong dir="ltr">{d.BusType ?? '—'} / {d.MediaType ?? '—'}</strong></span>
                <span>{t('hardware.capacity')} <strong dir="ltr">{d.SizeGB != null ? `${d.SizeGB} GB` : '—'}</strong></span>
                <span>{t('hardware.temp')} <strong>{d.Temperature !== null && d.Temperature !== undefined ? `${d.Temperature}°C` : t('common.adminRequired')}</strong></span>
                <span>{t('hardware.wear')} <strong>{d.Wear !== null && d.Wear !== undefined ? `${d.Wear}%` : t('common.adminRequired')}</strong></span>
              </div>
            </div>
          ))}
        </div>
      </BentoCard>

      {(hw.issues || []).length > 0 && (
        <BentoCard title={t('hardware.issuesTitle')}>
          <div className="space-y-2">
            {hw.issues.map((iss: any, i: number) => (
              <div key={i} className="rounded-xl border border-rose-100 bg-rose-50/40 p-3 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-semibold text-slate-900">{iss.title}</span>
                  <Badge tone={severityTone(iss.severity)}>{iss.severity}</Badge>
                </div>
                <p className="mt-1 text-slate-600">{iss.evidence}</p>
                <p className="mt-1 text-blue-700 font-medium">{t('common.recommendation')} {iss.recommendation}</p>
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
  const { t } = useI18n();
  const os = bundle.os_health || {};
  const sum = os.summary || {};

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={os.generated_at} note={t('os.freshnessNote')} />

      <div className="grid grid-cols-2 md:grid-cols-5 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('os.kpiConfirmed')}</div>
          <div className="mt-1 text-2xl font-bold text-rose-600">{sum.confirmed_issues_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('os.kpiSysErrors')}</div>
          <div className="mt-1 text-2xl font-bold text-amber-600">{sum.system_errors_30d || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('os.kpiShutdowns')}</div>
          <div className="mt-1 text-2xl font-bold text-rose-600">{sum.unexpected_shutdowns_30d || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('os.kpiMinidumps')}</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">{sum.bsod_minidumps_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('os.kpiDiskEvents')}</div>
          <div className="mt-1 text-2xl font-bold text-blue-600">{sum.disk_events_30d || 0}</div>
        </BentoCard>
      </div>

      <BentoCard title={t('os.issuesTitle')} subtitle={t('os.issuesSub')}>
        {(os.issues || []).length === 0 ? (
          <p className="text-xs text-slate-500">{t('os.issuesEmpty')}</p>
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
                <p className="mt-1.5 text-slate-600"><strong>{t('os.likelyCause')}</strong> {iss.likely_cause}</p>
                <p className="mt-1 text-slate-500 font-mono text-[11px]" dir="ltr">{iss.evidence}</p>
                <p className="mt-1.5 text-blue-700 font-medium">{t('common.recommended')} {iss.recommendation}</p>
              </div>
            ))}
          </div>
        )}
      </BentoCard>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard title={t('os.sysErrorsTitle')} subtitle={t('os.sysErrorsSub')}>
          <div className="space-y-2 max-h-72 overflow-y-auto pe-1">
            {(os.system_errors_grouped || []).map((e: any, i: number) => (
              <div key={i} className="rounded-xl border border-slate-100 bg-slate-50/50 p-2.5 text-xs">
                <div className="flex justify-between gap-2">
                  <span className="font-semibold text-slate-800" dir="ltr">{e.provider} (ID {e.event_id})</span>
                  <Badge tone={e.count_30d >= 10 ? 'coral' : 'amber'}>{e.count_30d}×</Badge>
                </div>
                <p className="mt-1 text-[11px] text-slate-500 line-clamp-2">{e.sample_message}</p>
              </div>
            ))}
          </div>
        </BentoCard>

        <BentoCard title={t('os.appErrorsTitle')} subtitle={t('os.appErrorsSub')}>
          <div className="space-y-2 max-h-72 overflow-y-auto pe-1">
            {(os.app_errors_grouped || []).map((e: any, i: number) => (
              <div key={i} className="rounded-xl border border-slate-100 bg-slate-50/50 p-2.5 text-xs">
                <div className="flex justify-between gap-2">
                  <span className="font-semibold text-slate-800" dir="ltr">{e.provider} (ID {e.event_id})</span>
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
  const { t } = useI18n();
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
        const r = await apiFetch('/api/live-telemetry');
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
            note={liveMode ? t('perf.freshnessLive') : t('perf.freshnessSnapshot', { count: perf.sample_count || 3 })}
          />
        </div>
        <button
          onClick={() => setLiveMode(!liveMode)}
          className={`mb-4 inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold cursor-pointer shadow-xs ${
            liveMode ? 'bg-rose-600 text-white hover:bg-rose-700' : 'bg-blue-600 text-white hover:bg-blue-700'
          }`}
        >
          {liveMode ? <Pause className="h-3.5 w-3.5" /> : <Play className="h-3.5 w-3.5" />}
          {liveMode ? t('perf.pauseLive') : t('perf.startLive')}
        </button>
      </div>

      <div className="grid grid-cols-2 md:grid-cols-4 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{liveMode ? t('perf.liveRam') : t('perf.avgRam')}</div>
          <div className={`mt-1 text-2xl font-bold ${((liveMode && latestLive ? latestLive.ram_percent : avg.ram_percent) || 0) >= 80 ? 'text-rose-600' : 'text-blue-600'}`}>
            {liveMode && latestLive ? (latestLive.ram_percent ?? 0) : (avg.ram_percent ?? 0)}%
          </div>
          <div className="text-[11px] text-slate-400" dir="ltr">
            {liveMode && latestLive ? `${latestLive.ram_used_gb ?? 0} / ${latestLive.ram_total_gb ?? 0} GB` : `${avg.ram_used_gb ?? 0} / ${avg.ram_total_gb ?? 0} GB`}
          </div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{liveMode ? t('perf.liveCpu') : t('perf.avgCpu')}</div>
          <div className="mt-1 text-2xl font-bold text-violet-600">
            {liveMode && latestLive ? (latestLive.cpu_percent ?? 0) : (avg.cpu_percent ?? 0)}%
          </div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{liveMode ? t('perf.liveDisk') : t('perf.commitSwap')}</div>
          <div className="mt-1 text-2xl font-bold text-amber-600" dir="ltr">
            {liveMode && latestLive ? `${latestLive.disk_read_mb_s ?? 0}/${latestLive.disk_write_mb_s ?? 0} MB/s` : `${avg.swap_percent ?? 0}%`}
          </div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{liveMode && latestLive?.gpu ? t('perf.liveGpu') : t('perf.activeProcs')}</div>
          <div className="mt-1 text-2xl font-bold text-slate-900" dir="ltr">
            {liveMode && latestLive?.gpu ? `${latestLive.gpu.temp_c ?? '—'}°C · ${latestLive.gpu.util_pct ?? '—'}%` : (perf.total_processes ?? 0)}
          </div>
        </BentoCard>
      </div>

      {(perf.bottlenecks || []).length > 0 && (
        <BentoCard title={t('perf.bottlenecksTitle')} subtitle={t('perf.bottlenecksSub')}>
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
          title={liveMode ? t('perf.chartLiveTitle') : t('perf.chartSnapTitle')}
          subtitle={liveMode ? t('perf.chartLiveSub') : t('perf.chartSnapSub')}
        >
          <div className="h-64" dir="ltr">
            <ResponsiveContainer width="100%" height="100%">
              <LineChart data={liveMode && livePoints.length ? livePoints : snaps}>
                <CartesianGrid strokeDasharray="3 3" stroke="#F1EFEA" />
                <XAxis
                  dataKey={liveMode && livePoints.length ? 'label' : 'sample'}
                  tickFormatter={(v) => (liveMode ? v : t('perf.sampleLabel', { n: v }))}
                  tick={{ fontSize: 11 }}
                />
                <YAxis domain={[0, 100]} tick={{ fontSize: 11 }} />
                <Tooltip />
                <Line type="monotone" dataKey="ram_percent" name="RAM %" stroke="#F43F5E" strokeWidth={2.5} dot={{ r: 3 }} isAnimationActive={false} />
                <Line type="monotone" dataKey="cpu_percent" name="CPU %" stroke="#3B82F6" strokeWidth={2.5} dot={{ r: 3 }} isAnimationActive={false} />
                <Line type="monotone" dataKey="swap_percent" name="Commit %" stroke="#F59E0B" strokeWidth={2} dot={false} isAnimationActive={false} />
              </LineChart>
            </ResponsiveContainer>
          </div>
        </BentoCard>

        <BentoCard title={t('perf.topRamTitle')} subtitle={t('perf.topRamSub')}>
          <div className="h-64" dir="ltr">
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
  const { t } = useI18n();
  const sec = bundle.security || {};
  const sum = sec.summary || {};

  return (
    <div className="space-y-5">
      <FreshnessBar timestamp={sec.generated_at} note={t('security.freshnessNote')} />

      <div className="grid grid-cols-2 md:grid-cols-5 gap-4">
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('security.kpiDefender')}</div>
          <div className="mt-1 text-lg font-bold text-blue-600">{sum.realtime_protection ? t('security.enabled') : t('security.checkNeeded')}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('security.kpiFirewall')}</div>
          <div className="mt-1 text-lg font-bold text-slate-900">
            {t('security.activeCount', { enabled: sum.firewall_profiles_enabled || 0, total: sum.firewall_profiles_total || 3 })}
          </div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('security.kpiTpm')}</div>
          <div className="mt-1 text-lg font-bold text-violet-600">{sum.tpm_ready ? t('security.ready') : t('security.unverified')}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('security.kpiPorts')}</div>
          <div className="mt-1 text-lg font-bold text-slate-900">{sum.listening_ports_count || 0}</div>
        </BentoCard>
        <BentoCard className="p-4">
          <div className="text-[11px] text-slate-500">{t('security.kpiExposed')}</div>
          <div className="mt-1 text-lg font-bold text-rose-600">{sum.exposed_dev_ports_count || 0}</div>
        </BentoCard>
      </div>

      {(sec.issues || []).length > 0 && (
        <BentoCard title={t('security.findingsTitle')} subtitle={t('security.findingsSub')}>
          <div className="space-y-2.5">
            {sec.issues.map((iss: any, i: number) => (
              <div key={i} className="rounded-xl border border-rose-100 bg-rose-50/40 p-3.5 text-xs">
                <div className="flex justify-between gap-2">
                  <span className="font-bold text-slate-900">{iss.title}</span>
                  <Badge tone={severityTone(iss.severity)}>{iss.severity}</Badge>
                </div>
                <p className="mt-1 font-mono text-[11px] text-slate-600" dir="ltr">{iss.evidence}</p>
                <p className="mt-1 text-blue-700 font-medium">{t('common.recommendation')} {iss.recommendation}</p>
              </div>
            ))}
          </div>
        </BentoCard>
      )}

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <BentoCard title={t('security.credsTitle')} subtitle={t('security.credsSub')}>
          <div className="space-y-2">
            {(sec.protected_credential_locations || []).map((c: any) => (
              <div key={c.path} className="rounded-xl border border-slate-100 bg-slate-50/60 p-3 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-semibold text-slate-900 flex items-center gap-1.5">
                    <Lock className="h-3.5 w-3.5 text-violet-600 shrink-0" /> {c.description}
                  </span>
                  <Badge tone={String(c.risk || '').startsWith('High') ? 'coral' : 'violet'}>{t('security.redacted')}</Badge>
                </div>
                <div className="mt-1 font-mono text-[11px] text-slate-500" dir="ltr">{c.path}</div>
                <div className="mt-1 text-[11px] text-slate-600">{c.risk}</div>
              </div>
            ))}
          </div>
        </BentoCard>

        <BentoCard title={t('security.portsTitle')} subtitle={t('security.portsSub')}>
          <div className="overflow-x-auto max-h-72 overflow-y-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-500">
                  <th className="py-1.5 pe-3">{t('security.colAddress')}</th>
                  <th className="py-1.5 pe-3">{t('security.colPort')}</th>
                  <th className="py-1.5 pe-3">{t('security.colProcess')}</th>
                  <th className="py-1.5">{t('security.colPid')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100 font-mono text-[11px]">
                {(sec.listening_ports || []).slice(0, 40).map((p: any, i: number) => (
                  <tr key={i}>
                    <td className="py-1.5 pe-3 text-slate-600" dir="ltr">{p.LocalAddress}</td>
                    <td className="py-1.5 pe-3 font-semibold text-blue-700" dir="ltr">{p.LocalPort}</td>
                    <td className="py-1.5 pe-3 text-slate-800" dir="ltr">{p.ProcessName || 'System'}</td>
                    <td className="py-1.5 text-slate-400" dir="ltr">{p.PID}</td>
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
