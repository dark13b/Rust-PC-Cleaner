import React, { useEffect, useState } from 'react';
import { HorizontalBarChart, MultiLineChart } from '../components/Charts';
import { ChevronRight, Pause, Play, RefreshCw } from 'lucide-react';
import { apiFetch } from '../api';
import { CommonProps, fmtGB } from '../types';
import { useI18n } from '../i18n';
import { Badge, ChartTableToggle, LimitationsBox, severityTone } from '../components/UiPrimitives';
import {
  SelectedAppForAction,
  StartupManagerPanel,
  UninstallLeftoversModal,
} from '../components/StartupAndUninstallPanel';
import {
  AppxPackagesCard,
  AutorunsAuditCard,
  BatteryHealthCard,
  BootTimelineCard,
  SmartNvmeCard,
} from '../components/Phase3ScanPanels';
import { BulkUninstallPanel } from '../components/Phase3ActionPanels';
import {
  AdbCorpseFinderPanel,
  PackageAuditPanel,
  PrivacyBlueprintsPanel,
  UninstallSentinelCard,
} from '../components/Phase5SystemPanels';

function readUrlParam(key: string): string | null {
  if (typeof window === 'undefined') return null;
  return new URLSearchParams(window.location.search).get(key);
}

function writeUrlParam(key: string, value: string | null, defaultValue?: string) {
  if (typeof window === 'undefined') return;
  const url = new URL(window.location.href);
  if (!value || value === defaultValue) {
    url.searchParams.delete(key);
  } else {
    url.searchParams.set(key, value);
  }
  window.history.replaceState({}, '', `${url.pathname}${url.search}${url.hash}`);
}

function SectionShell({
  title,
  summary,
  action,
  children,
}: {
  title: string;
  summary?: React.ReactNode;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="rounded-xl border border-slate-200/80 bg-white px-5 py-4 min-w-0">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0">
          <h2 className="text-sm font-semibold text-slate-900">{title}</h2>
          {summary && <div className="mt-0.5 text-xs text-slate-600">{summary}</div>}
        </div>
        {action && <div className="flex flex-wrap items-center gap-2">{action}</div>}
      </div>
      {children}
    </section>
  );
}

function ShowMoreRow({
  shown,
  total,
  step = 20,
  onMore,
}: {
  shown: number;
  total: number;
  step?: number;
  onMore: () => void;
}) {
  const { t } = useI18n();
  if (shown >= total) return null;
  return (
    <div className="pt-2.5">
      <button
        type="button"
        onClick={onMore}
        className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
      >
        {t('common.showMore')} ({Math.min(step, total - shown)} / {total - shown})
      </button>
    </div>
  );
}

/* ==================== 10. APPLICATIONS ==================== */
type AppSubTab = 'installed' | 'startup' | 'packages' | 'leftovers';
const APP_SUB_TABS: readonly AppSubTab[] = ['installed', 'startup', 'packages', 'leftovers'];

export function ApplicationsPage({ bundle, onToast, onTriggerRescan }: CommonProps) {
  const { t } = useI18n();
  const appsData = bundle.applications || {};
  const sum = appsData.summary || {};
  const [subTab, setSubTab] = useState<AppSubTab>(() => {
    const raw = readUrlParam('sub');
    return APP_SUB_TABS.includes(raw as AppSubTab) ? (raw as AppSubTab) : 'installed';
  });
  const [query, setQuery] = useState('');
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [limit, setLimit] = useState(30);
  const [selectedApp, setSelectedApp] = useState<SelectedAppForAction | null>(null);

  const changeSubTab = (next: AppSubTab) => {
    setSubTab(next);
    writeUrlParam('sub', next, 'installed');
  };

  const apps = (appsData.applications || []).filter(
    (a: any) =>
      !query ||
      String(a.name || '').toLowerCase().includes(query.toLowerCase()) ||
      String(a.publisher || '').toLowerCase().includes(query.toLowerCase())
  );
  const visibleApps = apps.slice(0, limit);
  const overlapping = appsData.overlapping_software || [];

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-xs text-slate-600 tabular-nums">
          {sum.total_installed_apps ?? (appsData.applications || []).length} {t('apps.kpiInstalled').toLowerCase()}
          {`, ${sum.startup_entries_count || 0} ${t('apps.kpiStartup').toLowerCase()}`}
          {(sum.updates_available_count || 0) > 0 && (
            <span>{`, ${sum.updates_available_count} ${t('apps.kpiUpdates').toLowerCase()}`}</span>
          )}
          {(sum.overlapping_categories_count || 0) > 0 && (
            <span className="text-amber-800">{`, ${sum.overlapping_categories_count} ${t('apps.kpiOverlapping').toLowerCase()}`}</span>
          )}
        </p>

        <div className="flex flex-wrap items-center gap-1 border-b border-slate-200" role="tablist" aria-label={t('apps.registryTitle')}>
          {[
            { id: 'installed' as AppSubTab, label: t('apps.kpiInstalled') },
            { id: 'startup' as AppSubTab, label: t('apps.kpiStartup') },
            { id: 'packages' as AppSubTab, label: t('p5.packagesTitle') },
            { id: 'leftovers' as AppSubTab, label: t('ws9.leftoversBtn') },
          ].map((tab) => {
            const active = subTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => changeSubTab(tab.id)}
                className={`-mb-px border-b-2 px-3 py-1.5 text-xs font-medium cursor-pointer transition-colors ${
                  active ? 'border-blue-700 text-blue-700' : 'border-transparent text-slate-600 hover:text-slate-900'
                }`}
              >
                {tab.label}
              </button>
            );
          })}
        </div>
      </div>

      {subTab === 'installed' && (
        <>
          {overlapping.length > 0 && (
            <SectionShell title={t('apps.overlappingTitle')}>
              <div className="divide-y divide-slate-100 text-xs">
                {overlapping.map((ov: any) => (
                  <div key={ov.category} className="flex flex-wrap items-baseline justify-between gap-2 py-2">
                    <span className="font-medium text-slate-900">
                      {ov.category} ({ov.count})
                    </span>
                    <span className="text-slate-600">{(ov.apps || []).join(', ')}</span>
                  </div>
                ))}
              </div>
            </SectionShell>
          )}

          <SectionShell
            title={t('apps.registryTitle')}
            summary={t('apps.registrySub', { shown: visibleApps.length, total: apps.length })}
            action={
              <>
                <button
                  type="button"
                  onClick={() => setSelectedApp({ name: '', mode: 'orphans' })}
                  className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                >
                  {t('ws9.scanOrphansBtn')}
                </button>
                <input
                  value={query}
                  onChange={(e) => {
                    setQuery(e.target.value);
                    setLimit(30);
                  }}
                  placeholder={t('apps.filterPlaceholder')}
                  aria-label={t('apps.filterPlaceholder')}
                  className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs outline-none focus:border-blue-500"
                />
              </>
            }
          >
            {apps.length === 0 ? (
              <div role="status" className="py-6 text-center space-y-2.5">
                <p className="text-xs text-slate-600">{query ? t('apps.emptyTable') : t('common.noData')}</p>
                {query ? (
                  <button
                    type="button"
                    onClick={() => setQuery('')}
                    className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                  >
                    {t('apps.clearFilter')}
                  </button>
                ) : onTriggerRescan ? (
                  <button
                    type="button"
                    onClick={() => onTriggerRescan('software')}
                    className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
                  >
                    <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                    {t('files.emptyScanCta')}
                  </button>
                ) : null}
              </div>
            ) : (
              <>
                <div className="divide-y divide-slate-100">
                  {visibleApps.map((a: any, i: number) => {
                    const rowKey = `${a.name}-${i}`;
                    const open = expandedKey === rowKey;
                    const sizeLabel = a.estimated_size_mb
                      ? a.estimated_size_mb >= 1024
                        ? fmtGB(a.estimated_size_mb / 1024)
                        : `${a.estimated_size_mb} MB`
                      : '—';
                    return (
                      <div key={rowKey} className="py-2">
                        <button
                          type="button"
                          aria-expanded={open}
                          onClick={() => setExpandedKey(open ? null : rowKey)}
                          className="flex w-full items-center justify-between gap-3 rounded-lg px-1 py-1 text-start hover:bg-slate-50/80 cursor-pointer"
                        >
                          <div className="min-w-0 flex-1 flex flex-wrap items-baseline gap-x-3 gap-y-0.5">
                            <span className="text-xs font-medium text-slate-900">{a.name}</span>
                            {a.version && (
                              <span className="font-mono text-[11px] text-slate-500" dir="ltr">
                                {a.version}
                              </span>
                            )}
                            {a.publisher && (
                              <span className="hidden sm:inline text-[11px] text-slate-500">{a.publisher}</span>
                            )}
                          </div>
                          <div className="flex shrink-0 items-center gap-3">
                            <span className="font-mono text-xs text-slate-700 tabular-nums" dir="ltr">
                              {sizeLabel}
                            </span>
                            <ChevronRight
                              className={`h-4 w-4 text-slate-400 transition-transform rtl:rotate-180 ${open ? 'rotate-90 rtl:-rotate-90' : ''}`}
                              aria-hidden="true"
                            />
                          </div>
                        </button>
                        {open && (
                          <div className="mt-2 flex flex-wrap items-center justify-between gap-2 ps-2 pe-1 text-xs">
                            <div className="text-[11px] text-slate-600">
                              {a.publisher || t('common.na')}
                            </div>
                            <div className="flex flex-wrap items-center gap-2">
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
                                  className="rounded-lg border border-rose-200 bg-rose-50 px-2.5 py-1 text-[11px] font-medium text-rose-700 hover:bg-rose-100 cursor-pointer"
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
                                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-[11px] font-medium text-slate-700 hover:bg-slate-50 cursor-pointer"
                              >
                                {t('ws9.leftoversBtn')}
                              </button>
                            </div>
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
                <ShowMoreRow shown={visibleApps.length} total={apps.length} step={30} onMore={() => setLimit((n) => n + 30)} />
              </>
            )}
          </SectionShell>
        </>
      )}

      {subTab === 'startup' && (
        <div className="space-y-4">
          <StartupManagerPanel
            initialEntries={appsData.startup_run_keys}
            initialBootDuration={appsData.boot_duration}
          />
          <BootTimelineCard />
        </div>
      )}

      {subTab === 'packages' && (
        <div className="space-y-4">
          <AppxPackagesCard />
          <PackageAuditPanel />
        </div>
      )}

      {subTab === 'leftovers' && (
        <div className="space-y-4">
          <BulkUninstallPanel />
          <UninstallSentinelCard onToast={onToast} />
          <AdbCorpseFinderPanel />
        </div>
      )}

      <UninstallLeftoversModal target={selectedApp} onClose={() => setSelectedApp(null)} />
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
  const issues = hw.issues || [];
  const cpuTempStatus = hw.cpu_temp_status ?? '—';
  const cpuTempWarn = /warn|high|hot|crit/i.test(String(cpuTempStatus));

  return (
    <div className="space-y-4">
      <SectionShell
        title={t('hardware.cpuTitle')}
        summary={[inv.computer?.Manufacturer, inv.computer?.Model].filter(Boolean).join(' ') || undefined}
      >
        <div className="divide-y divide-slate-100 text-xs">
          <div className="flex flex-wrap justify-between gap-2 py-2">
            <span className="text-slate-600">{cpu.Name || t('hardware.unknownCpu')}</span>
            <span className="font-mono text-slate-900" dir="ltr">
              {cpu.NumberOfCores ?? '—'}C / {cpu.NumberOfLogicalProcessors ?? '—'}T
              {cpu.MaxClockSpeed != null ? ` at ${cpu.MaxClockSpeed} MHz` : ''}
            </span>
          </div>
          <div className="flex flex-wrap justify-between gap-2 py-2">
            <span className="text-slate-600">{t('hardware.motherboard')}</span>
            <span className="font-medium text-slate-900" dir="ltr">
              {[mb.Manufacturer, mb.Product].filter(Boolean).join(' ') || '—'}
            </span>
          </div>
          <div className="flex flex-wrap justify-between gap-2 py-2">
            <span className="text-slate-600">{t('hardware.bios')}</span>
            <span className="font-mono text-slate-900" dir="ltr">{bios.SMBIOSBIOSVersion ?? '—'}</span>
          </div>
          <div className="flex flex-wrap justify-between gap-2 py-2">
            <span className="text-slate-600">{t('hardware.cpuTemp')}</span>
            {cpuTempWarn ? (
              <Badge tone="amber">{cpuTempStatus}</Badge>
            ) : (
              <span className="text-slate-800">{cpuTempStatus}</span>
            )}
          </div>
        </div>
      </SectionShell>

      {nvGpus.length > 0 && (
        <SectionShell title={t('hardware.gpuTitle')}>
          <div className="divide-y divide-slate-100 text-xs">
            {nvGpus.map((g: any, i: number) => (
              <div key={i} className="space-y-1 py-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-medium text-slate-900" dir="ltr">{g.name || 'GPU'}</span>
                  {(g.temperature_c || 0) >= 80 ? (
                    <Badge tone="coral"><span dir="ltr">{g.temperature_c} °C</span></Badge>
                  ) : (
                    <span className="font-mono text-slate-700" dir="ltr">{g.temperature_c ?? '—'} °C</span>
                  )}
                </div>
                <div className="flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-slate-600">
                  <span>{t('hardware.driver')} <strong className="font-mono text-slate-800" dir="ltr">{g.driver_version ?? '—'}</strong></span>
                  <span>{t('hardware.vram')} <strong className="font-mono text-slate-800" dir="ltr">{g.vram_used_mb ?? '—'} / {g.vram_total_mb ?? '—'} MB</strong></span>
                  <span>{t('hardware.power')} <strong className="font-mono text-slate-800" dir="ltr">{g.power_draw_w ?? '—'}W / {g.power_limit_w ?? '—'}W{g.pstate ? ` (${g.pstate})` : ''}</strong></span>
                </div>
              </div>
            ))}
          </div>
        </SectionShell>
      )}

      {(ramMods.length > 0 || (inv.ram?.total_gb ?? 0) > 0) && (
        <SectionShell
          title={t('hardware.memBattTitle')}
          summary={inv.ram?.total_gb != null ? `${inv.ram.total_gb} GB` : undefined}
        >
          <div className="divide-y divide-slate-100 text-xs">
            {ramMods.map((m: any, i: number) => (
              <div key={i} className="flex flex-wrap justify-between gap-2 py-2">
                <span className="text-slate-700" dir="ltr">{m.DeviceLocator || `DIMM ${i + 1}`}</span>
                <span className="font-mono text-slate-900" dir="ltr">
                  {Math.round((m.Capacity || 0) / 1024 ** 3)} GB @ {m.ConfiguredClockSpeed || m.Speed || '—'} MHz
                </span>
              </div>
            ))}
          </div>
        </SectionShell>
      )}

      {batts.length > 0 && (
        <SectionShell title={t('hardware.batteryHealth')}>
          <div className="divide-y divide-slate-100 text-xs">
            {batts.map((b: any, i: number) => {
              const highWear = (b.wear_percent || 0) >= 25;
              return (
                <div key={i} className="flex flex-wrap items-center justify-between gap-2 py-2">
                  <div className="space-y-0.5">
                    <div className="font-medium text-slate-900">
                      {t('hardware.batteryWear', { health: b.health_percent ?? '—', wear: b.wear_percent ?? '—' })}
                    </div>
                    <div className="flex flex-wrap gap-x-4 text-[11px] text-slate-600">
                      <span className="font-mono" dir="ltr">
                        {b.full_charge_capacity_mwh?.toLocaleString() ?? '—'} / {b.design_capacity_mwh?.toLocaleString() ?? '—'} mWh
                      </span>
                      <span>{t('hardware.batteryCycles', { cycles: b.cycle_count ?? t('common.na') })}</span>
                    </div>
                  </div>
                  {highWear && <Badge tone="amber">{b.wear_percent}% wear</Badge>}
                </div>
              );
            })}
          </div>
        </SectionShell>
      )}

      {disks.length > 0 && (
        <SectionShell title={t('hardware.disksTitle')}>
          <div className="divide-y divide-slate-100 text-xs">
            {disks.map((d: any, i: number) => {
              const unhealthy = d.HealthStatus && d.HealthStatus !== 'Healthy';
              const highTemp = d.Temperature != null && d.Temperature >= 70;
              const highWear = d.Wear != null && d.Wear >= 25;
              return (
                <div key={i} className="py-2.5 space-y-1">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-medium text-slate-900" dir="ltr">{d.FriendlyName}</span>
                    <div className="flex items-center gap-2">
                      {unhealthy && <Badge tone="coral">{d.HealthStatus}</Badge>}
                      {highTemp && <Badge tone="coral"><span dir="ltr">{d.Temperature}°C</span></Badge>}
                      {highWear && <Badge tone="amber"><span dir="ltr">{d.Wear}% wear</span></Badge>}
                      <span className="font-mono text-slate-700" dir="ltr">
                        {d.SizeGB != null ? `${d.SizeGB} GB` : '—'}
                      </span>
                    </div>
                  </div>
                  <div className="flex flex-wrap gap-x-4 gap-y-0.5 text-[11px] text-slate-600">
                    <span>{t('hardware.busMedia')} <strong dir="ltr">{d.BusType ?? '—'} / {d.MediaType ?? '—'}</strong></span>
                    {!highTemp && (
                      <span>{t('hardware.temp')} <strong>{d.Temperature != null ? `${d.Temperature}°C` : t('common.adminRequired')}</strong></span>
                    )}
                    {!highWear && (
                      <span>{t('hardware.wear')} <strong>{d.Wear != null ? `${d.Wear}%` : t('common.adminRequired')}</strong></span>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </SectionShell>
      )}

      {issues.length > 0 && (
        <SectionShell title={t('hardware.issuesTitle')}>
          <div className="divide-y divide-slate-100 text-xs">
            {issues.map((iss: any, i: number) => (
              <div key={i} className="py-2.5 space-y-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-semibold text-slate-900">{iss.title}</span>
                  <Badge tone={severityTone(iss.severity)}>{iss.severity}</Badge>
                </div>
                <p className="text-slate-600">{iss.evidence}</p>
                <p className="text-blue-700">{t('common.recommendation')} {iss.recommendation}</p>
              </div>
            ))}
          </div>
        </SectionShell>
      )}

      {/* Live probes collapsed by default so bundle facts above are never duplicated */}
      <details className="rounded-xl border border-slate-200/80 bg-white px-5 py-3">
        <summary className="cursor-pointer text-xs font-medium text-slate-700 hover:text-slate-900">
          {t('p3.smartTitle')} / {t('p3.batteryTitle')}
        </summary>
        <div className="mt-3 space-y-4">
          <SmartNvmeCard />
          <BatteryHealthCard />
        </div>
      </details>

      <LimitationsBox items={hw.limitations} />
    </div>
  );
}

/* ==================== 12. SYSTEM HEALTH ==================== */
export function SystemHealthPage({ bundle, onTriggerRescan }: CommonProps) {
  const { t } = useI18n();
  const os = bundle.os_health || {};
  const issues = os.issues || [];
  const sysErrors = os.system_errors_grouped || [];
  const appErrors = os.app_errors_grouped || [];
  const allClear = issues.length === 0 && sysErrors.length === 0 && appErrors.length === 0;
  const [sysLimit, setSysLimit] = useState(15);
  const [appLimit, setAppLimit] = useState(15);

  return (
    <div className="space-y-4">
      {allClear ? (
        <section className="rounded-xl border border-slate-200/80 bg-white px-5 py-6 text-center space-y-3">
          <p className="text-sm font-medium text-slate-900">{t('os.issuesEmpty')}</p>
          {onTriggerRescan && (
            <button
              type="button"
              onClick={() => onTriggerRescan('system')}
              className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3.5 py-2 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
            >
              <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
              {t('files.emptyScanCta')}
            </button>
          )}
        </section>
      ) : (
        <>
          {issues.length > 0 && (
            <SectionShell title={t('os.issuesTitle')}>
              <div className="divide-y divide-slate-100 text-xs">
                {issues.map((iss: any, i: number) => (
                  <div key={i} className="py-2.5 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-semibold text-slate-900">{iss.title}</span>
                      <div className="flex items-center gap-2">
                        <Badge tone={severityTone(iss.severity)}>{iss.severity}</Badge>
                        {iss.frequency && <span className="text-[11px] text-slate-500">{iss.frequency}</span>}
                      </div>
                    </div>
                    <p className="text-slate-600">{iss.likely_cause}</p>
                    {iss.evidence && (
                      <p className="font-mono text-[11px] text-slate-500" dir="ltr">{iss.evidence}</p>
                    )}
                    <p className="text-blue-700">{t('common.recommended')} {iss.recommendation}</p>
                  </div>
                ))}
              </div>
            </SectionShell>
          )}

          {sysErrors.length > 0 && (
            <SectionShell title={t('os.sysErrorsTitle')}>
              <div className="divide-y divide-slate-100 text-xs">
                {sysErrors.slice(0, sysLimit).map((e: any, i: number) => (
                  <div key={i} className="py-2.5 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-medium text-slate-900" dir="ltr">
                        {e.provider} (ID {e.event_id})
                      </span>
                      {(e.count_30d || 0) >= 10 ? (
                        <Badge tone="coral">{e.count_30d}×</Badge>
                      ) : (
                        <span className="font-mono text-[11px] text-slate-600 tabular-nums">{e.count_30d}×</span>
                      )}
                    </div>
                    <p className="text-[11px] text-slate-600 line-clamp-2">{e.sample_message}</p>
                  </div>
                ))}
              </div>
              <ShowMoreRow shown={sysLimit} total={sysErrors.length} step={15} onMore={() => setSysLimit((n) => n + 15)} />
            </SectionShell>
          )}

          {appErrors.length > 0 && (
            <SectionShell title={t('os.appErrorsTitle')}>
              <div className="divide-y divide-slate-100 text-xs">
                {appErrors.slice(0, appLimit).map((e: any, i: number) => (
                  <div key={i} className="py-2.5 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-medium text-slate-900" dir="ltr">
                        {e.provider} (ID {e.event_id})
                      </span>
                      {(e.count_30d || 0) >= 10 ? (
                        <Badge tone="coral">{e.count_30d}×</Badge>
                      ) : (
                        <span className="font-mono text-[11px] text-slate-600 tabular-nums">{e.count_30d}×</span>
                      )}
                    </div>
                    <p className="text-[11px] text-slate-600 line-clamp-2">{e.sample_message}</p>
                  </div>
                ))}
              </div>
              <ShowMoreRow shown={appLimit} total={appErrors.length} step={15} onMore={() => setAppLimit((n) => n + 15)} />
            </SectionShell>
          )}
        </>
      )}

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
  const [liveDisconnected, setLiveDisconnected] = useState(false);
  const [livePoints, setLivePoints] = useState<any[]>([]);
  const [telemetryView, setTelemetryView] = useState<'chart' | 'table'>('chart');
  const [topRamView, setTopRamView] = useState<'chart' | 'table'>('chart');

  useEffect(() => {
    if (!liveMode) {
      setLiveDisconnected(false);
      return;
    }
    let active = true;
    const poll = async () => {
      try {
        const r = await apiFetch('/api/live-telemetry');
        if (!active) return;
        if (!r.ok) {
          setLiveDisconnected(true);
          return;
        }
        const pt = await r.json();
        if (!active) return;
        setLiveDisconnected(false);
        setLivePoints((prev) => [
          ...prev.slice(-24),
          {
            ...pt,
            label: new Date(pt.timestamp).toLocaleTimeString([], { hour12: false, minute: '2-digit', second: '2-digit' }),
          },
        ]);
      } catch {
        if (active) setLiveDisconnected(true);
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
  const telemetryRows = liveMode && livePoints.length ? livePoints : snaps;
  const ramPct = (liveMode && latestLive ? latestLive.ram_percent : avg.ram_percent) ?? 0;
  const cpuPct = (liveMode && latestLive ? latestLive.cpu_percent : avg.cpu_percent) ?? 0;

  return (
    <div className="space-y-4">
      <section className="rounded-xl border border-slate-200/80 bg-white px-5 py-4 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-baseline gap-x-5 gap-y-1 text-xs tabular-nums">
            <span>
              <span className="text-slate-500 me-1.5">{liveMode ? t('perf.liveRam') : t('perf.avgRam')}</span>
              <strong className={`font-mono text-sm ${ramPct >= 80 ? 'text-rose-700' : 'text-slate-900'}`}>
                {ramPct}%
              </strong>
              <span className="ms-1.5 font-mono text-[11px] text-slate-500" dir="ltr">
                {liveMode && latestLive
                  ? `${latestLive.ram_used_gb ?? 0} / ${latestLive.ram_total_gb ?? 0} GB`
                  : `${avg.ram_used_gb ?? 0} / ${avg.ram_total_gb ?? 0} GB`}
              </span>
            </span>
            <span>
              <span className="text-slate-500 me-1.5">{liveMode ? t('perf.liveCpu') : t('perf.avgCpu')}</span>
              <strong className="font-mono text-sm text-slate-900">{cpuPct}%</strong>
            </span>
            <span>
              <span className="text-slate-500 me-1.5">{liveMode ? t('perf.liveDisk') : t('perf.commitSwap')}</span>
              <strong className="font-mono text-sm text-slate-900" dir="ltr">
                {liveMode && latestLive
                  ? `${latestLive.disk_read_mb_s ?? 0}/${latestLive.disk_write_mb_s ?? 0} MB/s`
                  : `${avg.swap_percent ?? 0}%`}
              </strong>
            </span>
            <span>
              <span className="text-slate-500 me-1.5">
                {liveMode && latestLive?.gpu ? t('perf.liveGpu') : t('perf.activeProcs')}
              </span>
              <strong className="font-mono text-sm text-slate-900" dir="ltr">
                {liveMode && latestLive?.gpu
                  ? `${latestLive.gpu.temp_c ?? '—'}°C ${latestLive.gpu.util_pct ?? '—'}%`
                  : perf.total_processes ?? 0}
              </strong>
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {liveMode && liveDisconnected && (
              <span role="status">
                <Badge tone="amber">{t('perf.liveDisconnected')}</Badge>
              </span>
            )}
            <ChartTableToggle mode={telemetryView} onChange={setTelemetryView} />
            <button
              type="button"
              onClick={() => setLiveMode(!liveMode)}
              className="inline-flex items-center gap-1.5 rounded-lg bg-blue-700 px-3.5 py-2 text-xs font-medium text-white hover:bg-blue-800 cursor-pointer"
            >
              {liveMode ? <Pause className="h-3.5 w-3.5" aria-hidden="true" /> : <Play className="h-3.5 w-3.5" aria-hidden="true" />}
              {liveMode ? t('perf.pauseLive') : t('perf.startLive')}
            </button>
          </div>
        </div>

        {telemetryView === 'chart' ? (
          <div
            className="h-72"
            dir="ltr"
            role="img"
            aria-label={liveMode ? t('perf.chartLiveTitle') : t('perf.chartSnapTitle')}
          >
            <MultiLineChart
              data={telemetryRows}
              xKey={liveMode && livePoints.length ? 'label' : 'sample'}
              xTickFormatter={(v) => (liveMode ? v : t('perf.sampleLabel', { n: v }))}
              domain={[0, 100]}
              series={[
                { dataKey: 'ram_percent', name: 'RAM %', stroke: '#E11D48', strokeWidth: 2, showDots: true },
                { dataKey: 'cpu_percent', name: 'CPU %', stroke: '#1D4ED8', strokeWidth: 2, showDots: true },
                { dataKey: 'swap_percent', name: 'Commit %', stroke: '#D97706', strokeWidth: 2, showDots: true },
              ]}
            />
          </div>
        ) : (
          <div className="overflow-x-auto max-h-72 overflow-y-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-600">
                  <th className="py-2 pe-3">{t('perf.colSample')}</th>
                  <th className="py-2 pe-3 text-end">RAM %</th>
                  <th className="py-2 pe-3 text-end">CPU %</th>
                  <th className="py-2 text-end">Commit %</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100 font-mono" dir="ltr">
                {telemetryRows.map((row: any, i: number) => (
                  <tr key={row.label ?? row.sample ?? i}>
                    <td className="py-1.5 pe-3 text-slate-800">
                      {liveMode && livePoints.length ? row.label : t('perf.sampleLabel', { n: row.sample ?? i + 1 })}
                    </td>
                    <td className="py-1.5 pe-3 text-end text-rose-700">{row.ram_percent ?? '—'}%</td>
                    <td className="py-1.5 pe-3 text-end text-blue-700">{row.cpu_percent ?? '—'}%</td>
                    <td className="py-1.5 text-end text-amber-800">{row.swap_percent ?? '—'}%</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {(perf.bottlenecks || []).length > 0 && (
        <SectionShell title={t('perf.bottlenecksTitle')}>
          <div className="divide-y divide-slate-100 text-xs">
            {perf.bottlenecks.map((b: any, i: number) => (
              <div key={i} className="py-2">
                <span className="font-semibold text-amber-900">
                  {b.category} ({b.status}):
                </span>{' '}
                <span className="text-slate-700">{b.detail}</span>
              </div>
            ))}
          </div>
        </SectionShell>
      )}

      <SectionShell
        title={t('perf.topRamTitle')}
        action={<ChartTableToggle mode={topRamView} onChange={setTopRamView} />}
      >
        {topRamView === 'chart' ? (
          <div className="h-64" dir="ltr" role="img" aria-label={t('perf.topRamTitle')}>
            <HorizontalBarChart
              data={topRam.slice(0, 10)}
              labelKey="name"
              valueKey="ram_mb"
              fill="#1D4ED8"
              labelWidth={125}
              unit="MB"
              tooltipLabel="RAM"
            />
          </div>
        ) : (
          <div className="overflow-x-auto max-h-64 overflow-y-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-600">
                  <th className="py-2 pe-3">{t('perf.colApp')}</th>
                  <th className="py-2 text-end">RAM (MB)</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {topRam.slice(0, 10).map((row: any, i: number) => (
                  <tr key={`${row.name}-${i}`}>
                    <td className="py-1.5 pe-3 font-medium text-slate-800">{row.name}</td>
                    <td className="py-1.5 text-end font-mono font-medium text-slate-900" dir="ltr">
                      {row.ram_mb ?? 0} MB
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </SectionShell>
    </div>
  );
}

/* ==================== 14. SECURITY & PRIVACY ==================== */
export function SecurityPage({ bundle, onToast }: CommonProps) {
  const { t } = useI18n();
  const sec = bundle.security || {};
  const sum = sec.summary || {};
  const issues = sec.issues || [];
  const creds = sec.protected_credential_locations || [];
  const ports = sec.listening_ports || [];
  const [portsLimit, setPortsLimit] = useState(20);

  const fwEnabled = sum.firewall_profiles_enabled || 0;
  const fwTotal = sum.firewall_profiles_total || 3;
  const exposedPorts = sum.exposed_dev_ports_count || 0;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-x-5 gap-y-2 text-xs text-slate-700">
        <span className="inline-flex items-center gap-1.5">
          <span>{t('security.kpiDefender')}:</span>
          {sum.realtime_protection ? (
            <strong className="font-medium text-slate-900">{t('security.enabled')}</strong>
          ) : (
            <Badge tone="coral">{t('security.checkNeeded')}</Badge>
          )}
        </span>
        <span className="inline-flex items-center gap-1.5">
          <span>{t('security.kpiFirewall')}:</span>
          {fwEnabled >= fwTotal ? (
            <strong className="font-medium text-slate-900">
              {t('security.activeCount', { enabled: fwEnabled, total: fwTotal })}
            </strong>
          ) : (
            <Badge tone="amber">{t('security.activeCount', { enabled: fwEnabled, total: fwTotal })}</Badge>
          )}
        </span>
        <span className="inline-flex items-center gap-1.5">
          <span>{t('security.kpiTpm')}:</span>
          {sum.tpm_ready ? (
            <strong className="font-medium text-slate-900">{t('security.ready')}</strong>
          ) : (
            <Badge tone="amber">{t('security.unverified')}</Badge>
          )}
        </span>
        {exposedPorts > 0 && (
          <Badge tone="coral">
            {t('security.kpiExposed')}: {exposedPorts}
          </Badge>
        )}
      </div>

      {issues.length > 0 && (
        <SectionShell title={t('security.findingsTitle')}>
          <div className="divide-y divide-slate-100 text-xs">
            {issues.map((iss: any, i: number) => (
              <div key={i} className="py-2.5 space-y-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-semibold text-slate-900">{iss.title}</span>
                  <Badge tone={severityTone(iss.severity)}>{iss.severity}</Badge>
                </div>
                {iss.evidence && (
                  <p className="font-mono text-[11px] text-slate-600" dir="ltr">{iss.evidence}</p>
                )}
                <p className="text-blue-700">{t('common.recommendation')} {iss.recommendation}</p>
              </div>
            ))}
          </div>
        </SectionShell>
      )}

      {creds.length > 0 && (
        <SectionShell title={t('security.credsTitle')}>
          <div className="divide-y divide-slate-100 text-xs">
            {creds.map((c: any) => (
              <div key={c.path} className="py-2.5 space-y-0.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-medium text-slate-900">{c.description}</span>
                  {String(c.risk || '').startsWith('High') && (
                    <Badge tone="coral">{t('security.redacted')}</Badge>
                  )}
                </div>
                <div className="font-mono text-[11px] text-slate-500 break-all" dir="ltr">{c.path}</div>
              </div>
            ))}
          </div>
        </SectionShell>
      )}

      {ports.length > 0 && (
        <SectionShell title={t('security.portsTitle')}>
          <div className="overflow-x-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-slate-200 text-slate-500">
                  <th className="py-1.5 pe-3 font-medium">{t('security.colAddress')}</th>
                  <th className="py-1.5 pe-3 font-medium">{t('security.colPort')}</th>
                  <th className="py-1.5 pe-3 font-medium">{t('security.colProcess')}</th>
                  <th className="py-1.5 font-medium">{t('security.colPid')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100 font-mono text-[11px]">
                {ports.slice(0, portsLimit).map((p: any, i: number) => (
                  <tr key={i}>
                    <td className="py-1.5 pe-3 text-slate-600" dir="ltr">{p.LocalAddress}</td>
                    <td className="py-1.5 pe-3 font-medium text-slate-900" dir="ltr">{p.LocalPort}</td>
                    <td className="py-1.5 pe-3 text-slate-800" dir="ltr">{p.ProcessName || 'System'}</td>
                    <td className="py-1.5 text-slate-500" dir="ltr">{p.PID}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <ShowMoreRow shown={portsLimit} total={ports.length} step={20} onMore={() => setPortsLimit((n) => n + 20)} />
        </SectionShell>
      )}

      <PrivacyBlueprintsPanel onToast={onToast} />
      <AutorunsAuditCard />
      <LimitationsBox items={sec.limitations} />
    </div>
  );
}
