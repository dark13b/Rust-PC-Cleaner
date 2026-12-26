use super::primitives::{
    bento_card, card_header, finite_clamp_f32, ltr_isolate, mono_text, pill_badge,
    render_freshness_bar, rtl_row, secondary_button, static_kpi_tile, tab_bar_container, tab_pill,
    BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::t;
use crate::theme::ThemePalette;
use gpui::{div, prelude::*, px, relative, Context, Div, FontWeight};
use serde_json::Value;

fn severity_tone(sev: &str) -> BadgeTone {
    match sev.to_ascii_lowercase().as_str() {
        "critical" | "high" | "error" => BadgeTone::Coral,
        "medium" | "warning" | "warn" => BadgeTone::Amber,
        "healthy" | "ok" | "low" | "info" => BadgeTone::Blue,
        _ => BadgeTone::Neutral,
    }
}

fn render_hardware_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let is_rtl = app.lang.is_rtl();
    let inv = &app.system_inventory_json;
    let hw = &app.hardware_health_json;
    let cpu = inv.get("cpu").unwrap_or(&Value::Null);
    let mb = inv.get("motherboard").unwrap_or(&Value::Null);
    let bios = inv.get("bios").unwrap_or(&Value::Null);
    let ram_mods = inv
        .get("ram")
        .and_then(|r| r.get("modules"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let ram_total_gb = inv
        .get("ram")
        .and_then(|r| r.get("total_gb"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let gpus = hw
        .get("gpus_nvidia")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let disks = hw
        .get("disks_smart")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let batts = hw
        .get("battery")
        .and_then(|b| b.get("batteries"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let issues = hw
        .get("issues")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let cpu_card = bento_card(p)
        .flex_1()
        .min_w(px(280.0))
        .child(card_header("CPU & Motherboard", None, None, p))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_secondary)
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(ltr_isolate(
                            cpu.get("Name")
                                .and_then(Value::as_str)
                                .unwrap_or("Unknown CPU"),
                        )),
                )
                .child(mono_text(p).child(ltr_isolate(format!(
                    "Cores / Threads: {} / {}",
                    cpu.get("NumberOfCores")
                        .and_then(Value::as_u64)
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "—".to_string()),
                    cpu.get("NumberOfLogicalProcessors")
                        .and_then(Value::as_u64)
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "—".to_string())
                ))))
                .child(mono_text(p).child(ltr_isolate(format!(
                    "Max Clock: {}",
                    cpu.get("MaxClockSpeed")
                        .and_then(Value::as_u64)
                        .map(|v| format!("{v} MHz"))
                        .unwrap_or_else(|| "—".to_string())
                ))))
                .child(format!(
                    "Motherboard: {} {}",
                    mb.get("Manufacturer").and_then(Value::as_str).unwrap_or(""),
                    mb.get("Product").and_then(Value::as_str).unwrap_or("—")
                ))
                .child(format!(
                    "BIOS: {}",
                    bios.get("SMBIOSBIOSVersion")
                        .and_then(Value::as_str)
                        .unwrap_or("—")
                )),
        );

    let mut gpu_body = div().flex().flex_col().gap(px(6.0));
    if gpus.is_empty() {
        gpu_body = gpu_body.child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child("No NVIDIA GPU telemetry reported yet."),
                )
                .child(
                    secondary_button("hw-gpu-rescan", t(app.lang, "topbar.refreshAudit"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_category_rescan("hardware", cx);
                        })),
                ),
        );
    } else {
        for g in gpus.iter().take(4) {
            let temp = g.get("temperature_c").and_then(Value::as_u64);
            gpu_body = gpu_body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(ltr_isolate(
                                g.get("name").and_then(Value::as_str).unwrap_or("GPU"),
                            )),
                    )
                    .child(mono_text(p).child(ltr_isolate(format!(
                        "Driver: {} · VRAM: {} / {} MB",
                        g.get("driver_version")
                            .and_then(Value::as_str)
                            .unwrap_or("—"),
                        g.get("vram_used_mb")
                            .and_then(Value::as_u64)
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_string()),
                        g.get("vram_total_mb")
                            .and_then(Value::as_u64)
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_string())
                    ))))
                    .when_some(temp, |el, t_c| {
                        el.child(pill_badge(
                            ltr_isolate(format!("{t_c} °C")),
                            if t_c >= 80 {
                                BadgeTone::Coral
                            } else {
                                BadgeTone::Blue
                            },
                            p,
                        ))
                    }),
            );
        }
    }
    let gpu_card = bento_card(p)
        .flex_1()
        .min_w(px(280.0))
        .child(card_header("GPU Telemetry", None, None, p))
        .child(gpu_body);

    let mut mem_body = div().flex().flex_col().gap(px(6.0));
    for (i, m) in ram_mods.iter().take(8).enumerate() {
        let cap_gb = m
            .get("Capacity")
            .and_then(Value::as_u64)
            .map(|b| b / 1_073_741_824)
            .unwrap_or(0);
        let speed = m
            .get("ConfiguredClockSpeed")
            .or_else(|| m.get("Speed"))
            .and_then(Value::as_u64)
            .map(|s| format!("{s} MHz"))
            .unwrap_or_else(|| "—".to_string());
        mem_body = mem_body.child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(p.bg_surface_alt)
                .text_size(p.text_xs_px())
                .child(ltr_isolate(
                    m.get("DeviceLocator")
                        .and_then(Value::as_str)
                        .unwrap_or(&format!("DIMM {}", i + 1)),
                ))
                .child(mono_text(p).child(ltr_isolate(format!("{cap_gb} GB @ {speed}")))),
        );
    }
    for b in batts.iter().take(2) {
        let wear = b.get("wear_percent").and_then(Value::as_f64).unwrap_or(0.0);
        let health = b
            .get("health_percent")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        mem_body = mem_body.child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(p.warning_soft)
                .border_1()
                .border_color(p.warning_border)
                .text_size(p.text_xs_px())
                .child("Battery Health")
                .child(pill_badge(
                    ltr_isolate(format!("{health:.0}% (wear {wear:.0}%)")),
                    if wear >= 25.0 {
                        BadgeTone::Amber
                    } else {
                        BadgeTone::Blue
                    },
                    p,
                )),
        );
    }
    let mem_card = bento_card(p)
        .flex_1()
        .min_w(px(280.0))
        .child(card_header(
            "Memory & Battery",
            Some(&format!("Installed RAM: {ram_total_gb:.0} GB")),
            None,
            p,
        ))
        .child(mem_body);

    let mut disk_grid = rtl_row(is_rtl).flex_wrap().gap(px(10.0));
    if disks.is_empty() {
        disk_grid = disk_grid.child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .w_full()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child("No physical disk SMART telemetry recorded yet."),
                )
                .child(
                    secondary_button("hw-disk-rescan", t(app.lang, "topbar.refreshAudit"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_category_rescan("hardware", cx);
                        })),
                ),
        );
    } else {
        for d in disks.iter().take(12) {
            let name = d
                .get("FriendlyName")
                .and_then(Value::as_str)
                .unwrap_or("Disk");
            let health = d
                .get("HealthStatus")
                .and_then(Value::as_str)
                .unwrap_or("Unknown");
            let bus = d.get("BusType").and_then(Value::as_str).unwrap_or("—");
            let media = d.get("MediaType").and_then(Value::as_str).unwrap_or("—");
            let size = d
                .get("SizeGB")
                .and_then(Value::as_f64)
                .map(|v| format!("{v:.0} GB"))
                .unwrap_or_else(|| "—".to_string());
            let temp = d
                .get("Temperature")
                .and_then(Value::as_i64)
                .map(|v| format!("{v}°C"))
                .unwrap_or_else(|| "Admin req.".to_string());
            let wear = d
                .get("Wear")
                .and_then(Value::as_u64)
                .map(|v| format!("{v}%"))
                .unwrap_or_else(|| "Admin req.".to_string());

            disk_grid =
                disk_grid.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(260.0))
                        .gap(px(6.0))
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(ltr_isolate(name)),
                                )
                                .child(pill_badge(
                                    health.to_string(),
                                    if health.eq_ignore_ascii_case("Healthy") {
                                        BadgeTone::Blue
                                    } else {
                                        BadgeTone::Coral
                                    },
                                    p,
                                )),
                        )
                        .child(mono_text(p).text_color(p.text_secondary).child(ltr_isolate(
                            format!("{bus} / {media} · {size} · Temp: {temp} · Wear: {wear}"),
                        ))),
                );
        }
    }

    let issues_card = if !issues.is_empty() {
        let mut list = div().flex().flex_col().gap(px(8.0));
        for iss in issues {
            let title = iss.get("title").and_then(Value::as_str).unwrap_or("Issue");
            let sev = iss
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("info");
            let evidence = iss.get("evidence").and_then(Value::as_str).unwrap_or("");
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child(title.to_string()),
                            )
                            .child(pill_badge(sev.to_uppercase(), severity_tone(sev), p)),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_secondary)
                            .child(evidence.to_string()),
                    ),
            );
        }
        Some(
            bento_card(p)
                .child(card_header("Hardware Alerts", None, None, p))
                .child(list),
        )
    } else {
        None
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_start()
                .gap(px(14.0))
                .child(cpu_card)
                .child(gpu_card)
                .child(mem_card),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Physical Disks & SMART",
                    Some("Read-only NVMe / SATA health status and wear counters."),
                    None,
                    p,
                ))
                .child(disk_grid),
        )
        .when_some(issues_card, |el, c| el.child(c))
}

fn render_os_health_tab(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
    let is_rtl = app.lang.is_rtl();
    let os = &app.os_health_json;
    let sum = os.get("summary").unwrap_or(&Value::Null);
    let issues = os
        .get("issues")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let sys_errors = os
        .get("system_errors_grouped")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let app_errors = os
        .get("app_errors_grouped")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let kpis = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(static_kpi_tile(
            "Confirmed Issues",
            ltr_isolate(
                sum.get("confirmed_issues_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Event log findings".to_string(),
            p.danger_text,
            p,
        ))
        .child(static_kpi_tile(
            "System Errors (30d)",
            ltr_isolate(
                sum.get("system_errors_30d")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "System Event Log".to_string(),
            p.warning_text,
            p,
        ))
        .child(static_kpi_tile(
            "Unexpected Shutdowns",
            ltr_isolate(
                sum.get("unexpected_shutdowns_30d")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Last 30 days".to_string(),
            p.danger_text,
            p,
        ))
        .child(static_kpi_tile(
            "BSOD Minidumps",
            ltr_isolate(
                sum.get("bsod_minidumps_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Crash dump count".to_string(),
            p.violet,
            p,
        ))
        .child(static_kpi_tile(
            "Disk Events (30d)",
            ltr_isolate(
                sum.get("disk_events_30d")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "I/O & controller warnings".to_string(),
            p.accent_text,
            p,
        ));

    let mut issues_list = div().flex().flex_col().gap(px(8.0));
    if issues.is_empty() {
        issues_list = issues_list.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No confirmed Windows OS health issues recorded."),
        );
    } else {
        for iss in issues.iter().take(25) {
            let title = iss.get("title").and_then(Value::as_str).unwrap_or("Issue");
            let sev = iss
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("info");
            let cause = iss
                .get("likely_cause")
                .and_then(Value::as_str)
                .unwrap_or("");
            let rec = iss
                .get("recommendation")
                .and_then(Value::as_str)
                .unwrap_or("");
            issues_list = issues_list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child(title.to_string()),
                            )
                            .child(pill_badge(sev.to_uppercase(), severity_tone(sev), p)),
                    )
                    .when(!cause.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_secondary)
                                .child(format!("Likely cause: {cause}")),
                        )
                    })
                    .when(!rec.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.accent_text)
                                .child(format!("Recommended: {rec}")),
                        )
                    }),
            );
        }
    }

    let render_err_group = |title: &str, items: &[Value]| {
        let mut rows = div().flex().flex_col().gap(px(6.0));
        if items.is_empty() {
            rows = rows.child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child("None recorded in the last 30 days."),
            );
        } else {
            for e in items.iter().take(20) {
                let provider = e
                    .get("provider")
                    .and_then(Value::as_str)
                    .unwrap_or("Provider");
                let eid = e.get("event_id").and_then(Value::as_u64).unwrap_or(0);
                let cnt = e.get("count_30d").and_then(Value::as_u64).unwrap_or(0);
                let msg = e
                    .get("sample_message")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                rows = rows.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border_subtle)
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .justify_between()
                                .child(
                                    mono_text(p)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(ltr_isolate(format!("{provider} (ID {eid})"))),
                                )
                                .child(pill_badge(
                                    ltr_isolate(format!("{cnt}x")),
                                    if cnt >= 10 {
                                        BadgeTone::Coral
                                    } else {
                                        BadgeTone::Amber
                                    },
                                    p,
                                )),
                        )
                        .when(!msg.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_muted)
                                    .child(msg.chars().take(160).collect::<String>()),
                            )
                        }),
                );
            }
        }
        bento_card(p)
            .flex_1()
            .min_w(px(320.0))
            .child(card_header(title, None, None, p))
            .child(rows)
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(kpis)
        .child(
            bento_card(p)
                .child(card_header(
                    "OS Health Findings",
                    Some("Diagnosed reliability issues from Windows Event Logs & crash dumps."),
                    None,
                    p,
                ))
                .child(issues_list),
        )
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_start()
                .gap(px(16.0))
                .child(render_err_group("Grouped System Errors (30d)", sys_errors))
                .child(render_err_group(
                    "Grouped Application Errors (30d)",
                    app_errors,
                )),
        )
}

fn render_performance_tab(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
    let is_rtl = app.lang.is_rtl();
    let perf = &app.performance_json;
    let avg = perf.get("averages").unwrap_or(&Value::Null);
    let bottlenecks = perf
        .get("bottlenecks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let top_ram = perf
        .get("top_ram_grouped")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let ram_pct = avg
        .get("ram_percent")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let cpu_pct = avg
        .get("cpu_percent")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let swap_pct = avg
        .get("swap_percent")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let total_procs = perf
        .get("total_processes")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let ram_used = avg
        .get("ram_used_gb")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let ram_total = avg
        .get("ram_total_gb")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);

    let kpis = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(static_kpi_tile(
            "Avg RAM Usage",
            ltr_isolate(format!("{ram_pct:.0}%")),
            ltr_isolate(format!("{ram_used:.1} / {ram_total:.1} GB")),
            if ram_pct >= 80.0 {
                p.danger_text
            } else {
                p.accent_text
            },
            p,
        ))
        .child(static_kpi_tile(
            "Avg CPU Load",
            ltr_isolate(format!("{cpu_pct:.0}%")),
            "Snapshot average".to_string(),
            p.violet,
            p,
        ))
        .child(static_kpi_tile(
            "Commit / Swap",
            ltr_isolate(format!("{swap_pct:.0}%")),
            "Pagefile pressure".to_string(),
            p.warning_text,
            p,
        ))
        .child(static_kpi_tile(
            "Active Processes",
            ltr_isolate(total_procs.to_string()),
            "Running process count".to_string(),
            p.text_primary,
            p,
        ));

    let bottlenecks_card = if !bottlenecks.is_empty() {
        let mut list = div().flex().flex_col().gap(px(6.0));
        for b in bottlenecks {
            let cat = b
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("System");
            let status = b.get("status").and_then(Value::as_str).unwrap_or("");
            let detail = b.get("detail").and_then(Value::as_str).unwrap_or("");
            list = list.child(
                div()
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(p.warning_soft)
                    .border_1()
                    .border_color(p.warning_border)
                    .text_size(p.text_xs_px())
                    .text_color(p.warning_text)
                    .child(format!("{cat} — {status}: {detail}")),
            );
        }
        Some(
            bento_card(p)
                .child(card_header("Detected Bottlenecks", None, None, p))
                .child(list),
        )
    } else {
        None
    };

    let max_ram_mb = top_ram
        .iter()
        .filter_map(|p_row| p_row.get("ram_mb").and_then(Value::as_f64))
        .fold(1.0f64, f64::max);

    let mut proc_rows = div().flex().flex_col().gap(px(8.0));
    if top_ram.is_empty() {
        proc_rows = proc_rows.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No process RAM snapshot recorded in performance.json yet."),
        );
    } else {
        for proc_row in top_ram.iter().take(12) {
            let name = proc_row
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("process");
            let ram_mb = proc_row
                .get("ram_mb")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let frac = finite_clamp_f32((ram_mb / max_ram_mb) as f32, 0.02, 1.0);
            proc_rows = proc_rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .justify_between()
                            .text_size(p.text_xs_px())
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .child(ltr_isolate(name)),
                            )
                            .child(
                                mono_text(p)
                                    .text_color(p.text_secondary)
                                    .child(ltr_isolate(format!("{ram_mb:.0} MB"))),
                            ),
                    )
                    .child(
                        div()
                            .h(px(7.0))
                            .w_full()
                            .rounded(px(999.0))
                            .bg(p.bg_surface_alt)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(frac))
                                    .rounded(px(999.0))
                                    .bg(p.violet),
                            ),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(kpis)
        .when_some(bottlenecks_card, |el, c| el.child(c))
        .child(
            bento_card(p)
                .child(card_header(
                    "Top RAM Consumers (Grouped)",
                    Some("Processes ranked by combined working-set memory."),
                    None,
                    p,
                ))
                .child(proc_rows),
        )
}

pub(super) fn render_system_health(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let tabs = tab_bar_container(is_rtl, p)
        .child(
            tab_pill(
                "hlth-tab-0",
                t(lang, "nav.hardware"),
                app.health_sub_tab == 0,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.health_sub_tab = 0;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "hlth-tab-1",
                t(lang, "nav.osHealth"),
                app.health_sub_tab == 1,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.health_sub_tab = 1;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "hlth-tab-2",
                t(lang, "nav.performance"),
                app.health_sub_tab == 2,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.health_sub_tab = 2;
                cx.notify();
            })),
        );

    let body = match app.health_sub_tab {
        1 => render_os_health_tab(app, p),
        2 => render_performance_tab(app, p),
        _ => render_hardware_tab(app, p, cx),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_freshness_bar(app, p))
        .child(tabs)
        .child(body)
}
