use super::primitives::{
    bento_card, card_header, danger_button, disabled_button, mono_text, pill_badge, primary_button,
    render_precision_filter_bar, rtl_row, secondary_button, subtle_button, tab_bar_container,
    tab_pill, text_input, truncate_str, BadgeTone, ToastVariant,
};
use crate::app::AtlasDesktopApp;
use crate::backend::{
    inspect_live_path, is_executable_cleaner_item, is_guided_cli_cleaner_item,
    CLEANER_INITIAL_LIMIT,
};
use crate::i18n::{t, t_fmt};
use crate::theme::{format_bytes, ThemePalette};
use atlas_scanner::cleaners::CleanerItem;
use gpui::{div, prelude::*, px, rgb, Context, Div, FontWeight, SharedString};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrganizerCachedFile {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrganizerCachedScan {
    pub target_dir: String,
    pub files: Vec<OrganizerCachedFile>,
    pub existing_dest_paths: Vec<String>,
}

#[derive(Clone, Debug)]
struct OrganizerPlannedMove {
    source_path: String,
    dest_path: String,
    bucket: String,
    collision_resolved: bool,
}

fn classify_extension(filename: &str) -> &'static str {
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" | "rtf" => {
            "Documents"
        }
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "heic" | "ico" | "tif" => {
            "Images"
        }
        "exe" | "msi" | "msix" | "dmg" | "pkg" | "deb" | "rpm" | "iso" => "Installers",
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" => "Archives",
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "mp3" | "wav" | "flac" | "m4a" | "ogg" => "Media",
        "ts" | "tsx" | "js" | "jsx" | "py" | "rs" | "go" | "json" | "yaml" | "yml" | "toml" => {
            "Code"
        }
        _ => "Other",
    }
}

fn is_safe_organizer_folder_name(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains("..") || trimmed.ends_with('.') {
        return false;
    }
    !trimmed.chars().any(|c| {
        c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    })
}

fn sanitize_organizer_folder_segment(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        .collect();
    let trimmed = cleaned.trim_end_matches('.').trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.contains("..") {
        "Matched".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

fn format_year_month(modified: Option<&str>) -> String {
    let Some(s) = modified else {
        return "Undated".to_string();
    };
    // Expects ASCII ISO-8601 prefix YYYY-MM (byte-validated before slicing so multi-byte UTF-8 never panics)
    let b = s.as_bytes();
    if b.len() >= 7
        && b[4] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
    {
        format!("{}\\{}", &s[0..4], &s[5..7])
    } else {
        "Undated".to_string()
    }
}

fn split_name_and_ext(filename: &str) -> (&str, &str) {
    if let Some(dot) = filename.rfind('.') {
        if dot > 0 {
            return (&filename[..dot], &filename[dot..]);
        }
    }
    (filename, "")
}

fn build_organizer_moves(
    scan: &OrganizerCachedScan,
    mode: &str,
    keyword_prefix: &str,
    keyword_folder: &str,
) -> Vec<OrganizerPlannedMove> {
    let root = scan.target_dir.trim_end_matches(['\\', '/']);
    let mut occupied: HashSet<String> = scan
        .existing_dest_paths
        .iter()
        .map(|p| p.replace('/', "\\").to_ascii_lowercase())
        .collect();
    for f in &scan.files {
        occupied.insert(f.path.replace('/', "\\").to_ascii_lowercase());
    }

    let kw = keyword_prefix.trim().to_ascii_lowercase();
    let kw_folder = sanitize_organizer_folder_segment(if keyword_folder.trim().is_empty() {
        "ProjectFiles"
    } else {
        keyword_folder
    });

    let mut moves = Vec::new();
    for f in &scan.files {
        let bucket = match mode {
            "date" => format_year_month(f.modified.as_deref()),
            "keyword" => {
                if kw.is_empty() || !f.name.to_ascii_lowercase().contains(&kw) {
                    continue;
                }
                kw_folder.clone()
            }
            _ => classify_extension(&f.name).to_string(),
        };

        let (stem, ext) = split_name_and_ext(&f.name);
        let mut candidate = format!("{root}\\{bucket}\\{}", f.name);
        let src_lower = f.path.replace('/', "\\").to_ascii_lowercase();
        if candidate.to_ascii_lowercase() == src_lower {
            continue;
        }
        let mut collision_resolved = false;
        let mut counter = 1usize;
        while occupied.contains(&candidate.to_ascii_lowercase()) {
            collision_resolved = true;
            candidate = format!("{root}\\{bucket}\\{stem} ({counter}){ext}");
            counter += 1;
        }
        occupied.insert(candidate.to_ascii_lowercase());
        moves.push(OrganizerPlannedMove {
            source_path: f.path.clone(),
            dest_path: candidate,
            bucket,
            collision_resolved,
        });
    }
    moves
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Command-injection-proof PowerShell dry-run organizer script matching `organizerPlan.ts`.
fn build_safe_organizer_ps1(moves: &[OrganizerPlannedMove]) -> String {
    #[derive(Serialize)]
    struct ManifestEntry<'a> {
        source: &'a str,
        destination: &'a str,
        bucket: &'a str,
    }
    let manifest: Vec<ManifestEntry<'_>> = moves
        .iter()
        .map(|m| ManifestEntry {
            source: &m.source_path,
            destination: &m.dest_path,
            bucket: &m.bucket,
        })
        .collect();
    let json = serde_json::to_string(&manifest).unwrap_or_else(|_| "[]".to_string());
    let payload_b64 = base64_encode(json.as_bytes());
    [
        "# ATLAS Smart Folder Organizer — Safe Dry-Run PowerShell Move Script",
        "# Dry-run by default (no directories created and Move-Item runs with -WhatIf). Pass -Apply to execute.",
        "param([switch]$Apply)",
        "",
        "$ErrorActionPreference = 'Stop'",
        &format!("$PlanBase64 = '{payload_b64}'"),
        "$PlanJson = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String($PlanBase64))",
        "$Moves = @($PlanJson | ConvertFrom-Json)",
        "",
        "foreach ($m in $Moves) {",
        "  $src = [string]$m.source",
        "  $dest = [string]$m.destination",
        "  if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { continue }",
        "  $destDir = [System.IO.Path]::GetDirectoryName($dest)",
        "  if ($destDir -and -not (Test-Path -LiteralPath $destDir)) {",
        "    if ($Apply) {",
        "      [System.IO.Directory]::CreateDirectory($destDir) | Out-Null",
        "    } else {",
        "      Write-Host (\"What if: Create directory '{0}'\" -f $destDir)",
        "    }",
        "  }",
        "  $finalDest = $dest",
        "  if (Test-Path -LiteralPath $finalDest) {",
        "    $stem = [System.IO.Path]::GetFileNameWithoutExtension($dest)",
        "    $ext = [System.IO.Path]::GetExtension($dest)",
        "    $counter = 1",
        "    do {",
        "      $finalDest = [System.IO.Path]::Combine($destDir, (\"{0} ({1}){2}\" -f $stem, $counter, $ext))",
        "      $counter++",
        "    } while (Test-Path -LiteralPath $finalDest)",
        "  }",
        "  Move-Item -LiteralPath $src -Destination $finalDest -WhatIf:(-not $Apply)",
        "}",
    ]
    .join("\r\n")
}

fn trigger_organizer_inspect(
    app: &mut AtlasDesktopApp,
    target_dir: String,
    cx: &mut Context<AtlasDesktopApp>,
) {
    let trimmed = target_dir.trim().to_string();
    if trimmed.is_empty() {
        app.push_toast(
            ToastVariant::Warning,
            "Enter a target folder path to build an organizer preview.",
            cx,
        );
        cx.notify();
        return;
    }
    if app.busy_label.is_some() {
        app.push_toast(
            ToastVariant::Warning,
            "Another operation is currently in progress. Wait for it to finish.",
            cx,
        );
        cx.notify();
        return;
    }
    app.busy_label = Some("Inspecting folder for Smart Organizer preview...".into());
    cx.notify();

    cx.spawn(async move |this, cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                catch_unwind(AssertUnwindSafe(|| {
                    let info = inspect_live_path(&trimmed);
                    if !info.exists || !info.is_dir {
                        return Err(info.error.unwrap_or_else(|| {
                            "Folder not found or not a directory.".to_string()
                        }));
                    }
                    let mut files = Vec::new();
                    let mut existing_dest_paths = Vec::new();
                    let mut subdirs = Vec::new();
                    for ch in info.children {
                        if ch.is_dir {
                            if subdirs.len() < 20 {
                                subdirs.push(ch.path);
                            }
                        } else {
                            files.push(OrganizerCachedFile {
                                name: ch.name,
                                path: ch.path,
                                size_bytes: ch.size_bytes,
                                modified: ch.modified,
                            });
                        }
                    }
                    for sub in subdirs {
                        let sub_info = inspect_live_path(&sub);
                        for entry in sub_info.children {
                            existing_dest_paths.push(entry.path);
                        }
                    }
                    Ok(OrganizerCachedScan {
                        target_dir: trimmed,
                        files,
                        existing_dest_paths,
                    })
                }))
            })
            .await;

        let _ = this.update(cx, |app, cx| {
            app.busy_label = None;
            match result {
                Ok(Ok(scan)) => {
                    let count = scan.files.len();
                    app.organizer_cached_scan = Some(scan);
                    app.organizer_cached_error = None;
                    app.push_toast(
                        ToastVariant::Success,
                        format!("Inspected {count} direct file(s) for Smart Organizer preview."),
                        cx,
                    );
                }
                Ok(Err(err)) => {
                    app.organizer_cached_scan = None;
                    app.organizer_cached_error = Some(err.clone());
                    app.push_toast(ToastVariant::Error, err, cx);
                }
                Err(_) => {
                    app.organizer_cached_scan = None;
                    let msg = "Unexpected background panic while inspecting folder.".to_string();
                    app.organizer_cached_error = Some(msg.clone());
                    app.push_toast(ToastVariant::Error, msg, cx);
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn risk_badge_tone(risk: &str) -> BadgeTone {
    match risk.to_ascii_lowercase().as_str() {
        "safe" => BadgeTone::Blue,
        "moderate" => BadgeTone::Amber,
        _ => BadgeTone::Coral,
    }
}

fn render_post_exec_banner(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<Div> {
    let outcome = app.last_recycle_outcome.as_ref()?;
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let (bg, border, fg, title_key) = if outcome.succeeded_count == 0 && outcome.failed_count > 0 {
        (
            p.danger_soft,
            p.danger_border,
            p.danger_text,
            "modal.execFailed",
        )
    } else if outcome.failed_count > 0 {
        (
            p.warning_soft,
            p.warning_border,
            p.warning_text,
            "modal.execPartial",
        )
    } else {
        (
            p.accent_soft,
            p.border_strong,
            p.accent_text,
            "modal.execComplete",
        )
    };

    let expanded = app.recycle_logs_expanded;
    let logs_count = outcome.logs.len();

    let mut banner = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(14.0))
        .rounded(px(16.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(p.text_body_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(fg)
                                .child(format!(
                                    "{} — {} moved, {} failed",
                                    t(lang, title_key),
                                    outcome.succeeded_count,
                                    outcome.failed_count
                                )),
                        )
                        .child(mono_text(p).text_color(fg).child(t_fmt(
                            lang,
                            "modal.estimatedVsMeasured",
                            &[
                                ("est", format!("{:.1}", outcome.estimated_mb)),
                                ("measured", format!("{:.1}", outcome.measured_freed_mb)),
                            ],
                        ))),
                )
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(6.0))
                        .when(logs_count > 0, |el| {
                            el.child(
                                secondary_button(
                                    "cln-exec-logs-toggle",
                                    if expanded {
                                        t_fmt(
                                            lang,
                                            "modal.hideItemLogs",
                                            &[("count", logs_count.to_string())],
                                        )
                                    } else {
                                        t_fmt(
                                            lang,
                                            "modal.showItemLogs",
                                            &[("count", logs_count.to_string())],
                                        )
                                    },
                                    p,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.recycle_logs_expanded = !this.recycle_logs_expanded;
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .child(
                            secondary_button("cln-exec-dismiss", t(lang, "common.dismiss"), p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.last_recycle_outcome = None;
                                    cx.notify();
                                })),
                        ),
                ),
        );

    if expanded && logs_count > 0 {
        let mut logs_col = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(8.0))
            .border_t_1()
            .border_color(border);
        for entry in outcome.logs.iter().take(40) {
            logs_col = logs_col.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .p(px(8.0))
                    .rounded(px(10.0))
                    .bg(p.bg_surface)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(
                                mono_text(p)
                                    .text_color(p.text_primary)
                                    .child(entry.target.clone()),
                            )
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(if entry.ok {
                                        p.text_secondary
                                    } else {
                                        p.danger_text
                                    })
                                    .child(entry.message.clone()),
                            ),
                    )
                    .child(pill_badge(
                        if entry.ok { "Cleaned" } else { "Failed" },
                        if entry.ok {
                            BadgeTone::Blue
                        } else {
                            BadgeTone::Coral
                        },
                        p,
                    )),
            );
        }
        banner = banner.child(logs_col);
    }

    Some(banner)
}

fn render_safe_cleaners_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let filter = app.read_precision_filter("cleaners");

    let mut age_chips = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child(format!("{}:", t(lang, "cleaners.minAgeDays"))),
        );
    for days in [0u64, 3, 7, 14, 30, 90] {
        let active = app.cleaners_min_age_days == days;
        age_chips = age_chips.child(
            tab_pill(
                format!("cln-age-{days}"),
                t_fmt(lang, "common.ageDays", &[("days", days.to_string())]),
                active,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.trigger_cleaners_scan_with_age(days, cx);
            })),
        );
    }

    let header = bento_card(p)
        .child(card_header(
            t(lang, "cleaners.tabSafe"),
            Some("Only non-info, unblocked recycle items are checkable and counted in reclaimable totals. Guided CLI tools provide copyable commands."),
            Some(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        primary_button("cln-scan", t(lang, "cleaners.scanNow"), p)
                            .on_click(cx.listener(|this, _, _, cx| this.trigger_cleaners_scan(cx))),
                    )
                    .when(app.cleaners_report.is_some(), |el| {
                        el.child(
                            secondary_button("cln-select-safe", t(lang, "cleaners.selectSafe"), p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.select_all_safe_cleaners(cx);
                                })),
                        )
                        .child(
                            subtle_button("cln-plan-all", "Two-Step Server Plan", BadgeTone::Blue, p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_cleaners_plan_preview(None, cx);
                                })),
                        )
                    }),
            ),
            p,
        ))
        .child(age_chips);

    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header)
        .when_some(render_post_exec_banner(app, p, cx), |el, b| el.child(b));

    let Some(report) = &app.cleaners_report else {
        return content.child(
            bento_card(p).child(
                div()
                    .py(px(12.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child("Click 'Scan Cleaners' to inspect caches, dev build artifacts, Steam redistributables, Windows temp files, and Guided CLI maintenance commands."),
            ),
        );
    };

    // Strict executable item filtering & totals (matching CleanersAndOrganizer.tsx)
    let all_items: Vec<&CleanerItem> = report
        .reports
        .iter()
        .flat_map(|cat| cat.items.iter().chain(cat.info_items.iter()))
        .collect();
    let executable_items: Vec<&CleanerItem> = all_items
        .iter()
        .copied()
        .filter(|it| is_executable_cleaner_item(it))
        .collect();
    let total_exec_bytes: u64 = executable_items.iter().map(|it| it.size_bytes).sum();

    let selected_exec_items: Vec<&CleanerItem> = executable_items
        .iter()
        .copied()
        .filter(|it| app.selected_cleaner_paths.contains(&it.path))
        .collect();
    let selected_exec_bytes: u64 = selected_exec_items.iter().map(|it| it.size_bytes).sum();

    let hidden_selected_paths: Vec<String> = selected_exec_items
        .iter()
        .filter(|it| !filter.matches(&it.label, &it.path, it.size_bytes, it.age_days))
        .map(|it| it.path.clone())
        .collect();

    // Summary Strip
    content = content.child(
        bento_card(p).child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(14.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_secondary)
                                .child(format!(
                                    "Executable Reclaimable: {} ({} items)",
                                    format_bytes(total_exec_bytes),
                                    executable_items.len()
                                )),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.accent_text)
                                .child(format!(
                                    "Selected: {} ({})",
                                    selected_exec_items.len(),
                                    format_bytes(selected_exec_bytes)
                                )),
                        ),
                )
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(8.0))
                        .when(!selected_exec_items.is_empty(), |el| {
                            el.child(
                                secondary_button("cln-clear-sel", t(lang, "common.clear"), p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_cleaner_selection(cx);
                                    })),
                            )
                        })
                        .child(if !selected_exec_items.is_empty() {
                            danger_button(
                                "cln-preview-sel",
                                t_fmt(
                                    lang,
                                    "common.previewRecycle",
                                    &[("count", selected_exec_items.len().to_string())],
                                ),
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                let paths: Vec<String> =
                                    this.selected_cleaner_paths.iter().cloned().collect();
                                this.open_dry_run_preview(paths, "Safe Cleaners Selection", cx);
                            }))
                            .into_any_element()
                        } else {
                            disabled_button(
                                t_fmt(lang, "common.previewRecycle", &[("count", "0".to_string())]),
                                p,
                            )
                            .into_any_element()
                        }),
                ),
        ),
    );

    // Precision Filter Bar
    content = content.child(render_precision_filter_bar(app, "cleaners", p, cx));

    // Hidden-Selected Warning Banner
    if !hidden_selected_paths.is_empty() {
        let hidden_n = hidden_selected_paths.len();
        content = content.child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(14.0))
                .bg(p.warning_soft)
                .border_1()
                .border_color(p.warning_border)
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.warning_text)
                        .child(t_fmt(
                            lang,
                            "cleaners.hiddenSelectedWarn",
                            &[("count", hidden_n.to_string())],
                        )),
                )
                .child(
                    secondary_button(
                        "cln-deselect-hidden",
                        format!("Deselect Hidden ({hidden_n})"),
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        for hp in &hidden_selected_paths {
                            this.selected_cleaner_paths.remove(hp);
                        }
                        cx.notify();
                    })),
                ),
        );
    }

    // Category Cards
    for (c_idx, cat) in report.reports.iter().enumerate() {
        let cat_all: Vec<&CleanerItem> = cat.items.iter().chain(cat.info_items.iter()).collect();
        let visible_items: Vec<&CleanerItem> = cat_all
            .iter()
            .copied()
            .filter(|it| {
                !is_executable_cleaner_item(it)
                    || filter.matches(&it.label, &it.path, it.size_bytes, it.age_days)
            })
            .collect();
        if visible_items.is_empty() {
            continue;
        }
        let cat_exec_bytes: u64 = cat_all
            .iter()
            .filter(|it| is_executable_cleaner_item(it))
            .map(|it| it.size_bytes)
            .sum();
        let is_expanded = app.cleaners_expanded_cats.contains(&cat.cleaner);
        let limit = if is_expanded {
            visible_items.len()
        } else {
            CLEANER_INITIAL_LIMIT
        };

        let mut rows = div().flex().flex_col().gap(px(8.0));
        for (i_idx, item) in visible_items.iter().take(limit).enumerate() {
            let is_exec = is_executable_cleaner_item(item);
            let is_guided_cli = is_guided_cli_cleaner_item(item)
                || (!is_exec
                    && item
                        .command_preview
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                    && item.blocked_reason.is_none());

            if is_guided_cli {
                if let Some(cmd) = item.command_preview.as_deref() {
                    let cmd_copy = cmd.to_string();
                    let cmd_box_bg = if p.high_contrast {
                        p.bg_app
                    } else {
                        rgb(0x0f172a)
                    };
                    let cmd_box_fg = if p.high_contrast {
                        p.text_primary
                    } else {
                        rgb(0xf1f5f9)
                    };
                    rows = rows.child(
                        rtl_row(is_rtl)
                            .items_start()
                            .justify_between()
                            .gap(px(10.0))
                            .p(px(12.0))
                            .rounded(px(14.0))
                            .bg(p.violet_soft)
                            .border_1()
                            .border_color(p.violet_border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(5.0))
                                    .child(
                                        rtl_row(is_rtl)
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(p.text_xs_px())
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.text_primary)
                                                    .child(item.label.clone()),
                                            )
                                            .child(pill_badge(
                                                t(lang, "cleaners.guidedCli"),
                                                BadgeTone::Violet,
                                                p,
                                            ))
                                            .child(pill_badge(
                                                item.risk.to_uppercase(),
                                                risk_badge_tone(&item.risk),
                                                p,
                                            ))
                                            .when(item.requires_admin, |el| {
                                                el.child(pill_badge(
                                                    t(lang, "common.adminRequired"),
                                                    BadgeTone::Amber,
                                                    p,
                                                ))
                                            }),
                                    )
                                    .child(
                                        mono_text(p)
                                            .text_color(p.text_muted)
                                            .child(item.path.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(p.text_xs_px())
                                            .text_color(p.text_secondary)
                                            .child(item.reason.clone()),
                                    )
                                    .child(
                                        rtl_row(is_rtl)
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .pt(px(2.0))
                                            .child(
                                                div()
                                                    .px(px(10.0))
                                                    .py(px(6.0))
                                                    .rounded(px(10.0))
                                                    .bg(cmd_box_bg)
                                                    .border_1()
                                                    .border_color(if p.high_contrast {
                                                        p.border
                                                    } else {
                                                        p.violet_border
                                                    })
                                                    .child(
                                                        mono_text(p)
                                                            .text_color(cmd_box_fg)
                                                            .child(cmd.to_string()),
                                                    ),
                                            )
                                            .child(
                                                subtle_button(
                                                    format!("cln-copy-cmd-{c_idx}-{i_idx}"),
                                                    t(lang, "cleaners.copyCommand"),
                                                    BadgeTone::Violet,
                                                    p,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_text(cmd_copy.clone(), cx);
                                                })),
                                            ),
                                    ),
                            )
                            .child(
                                mono_text(p)
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child(format_bytes(item.size_bytes)),
                            ),
                    );
                    continue;
                }
            }

            if !is_exec && item.blocked_reason.is_none() {
                rows = rows.child(
                    rtl_row(is_rtl)
                        .items_start()
                        .justify_between()
                        .gap(px(10.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border_subtle)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(3.0))
                                .child(
                                    rtl_row(is_rtl)
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(p.text_xs_px())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text_primary)
                                                .child(item.label.clone()),
                                        )
                                        .child(pill_badge("Info Only", BadgeTone::Neutral, p))
                                        .when(item.requires_admin, |el| {
                                            el.child(pill_badge(
                                                t(lang, "common.adminRequired"),
                                                BadgeTone::Amber,
                                                p,
                                            ))
                                        }),
                                )
                                .child(
                                    mono_text(p)
                                        .text_color(p.text_muted)
                                        .child(item.path.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_secondary)
                                        .child(item.reason.clone()),
                                ),
                        )
                        .child(
                            mono_text(p)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_secondary)
                                .child(format_bytes(item.size_bytes)),
                        ),
                );
                continue;
            }

            let is_sel = is_exec && app.selected_cleaner_paths.contains(&item.path);
            let path_toggle = item.path.clone();
            let path_insp = item.path.clone();

            let mut info_block = div()
                .id(SharedString::from(format!("cln-{c_idx}-{i_idx}")))
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(3.0))
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(format!(
                                    "{} {}",
                                    if item.blocked_reason.is_some() {
                                        "[blocked]"
                                    } else if is_sel {
                                        "[x]"
                                    } else {
                                        "[ ]"
                                    },
                                    item.label
                                )),
                        )
                        .child(pill_badge(
                            item.risk.to_uppercase(),
                            risk_badge_tone(&item.risk),
                            p,
                        ))
                        .when(item.requires_admin, |el| {
                            el.child(pill_badge(
                                t(lang, "common.adminRequired"),
                                BadgeTone::Amber,
                                p,
                            ))
                        })
                        .when(item.blocked_reason.is_some(), |el| {
                            el.child(pill_badge("Blocked", BadgeTone::Coral, p))
                        }),
                )
                .child(
                    mono_text(p)
                        .text_color(p.text_muted)
                        .child(item.path.clone()),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_secondary)
                        .child(
                            item.blocked_reason
                                .as_deref()
                                .map(|b| format!("{} — {b}", item.reason))
                                .unwrap_or_else(|| item.reason.clone()),
                        ),
                );
            if is_exec {
                info_block =
                    info_block
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_cleaner_path(&path_toggle, cx);
                        }));
            }

            let row = rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(if is_sel {
                    p.accent_soft
                } else {
                    p.bg_surface_alt
                })
                .border_1()
                .border_color(if is_sel { p.border_strong } else { p.border })
                .child(info_block)
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            mono_text(p)
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(format_bytes(item.size_bytes)),
                        )
                        .child(
                            secondary_button(
                                format!("cln-insp-{c_idx}-{i_idx}"),
                                t(lang, "common.inspectLive"),
                                p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_inspector(path_insp.clone(), cx);
                                },
                            )),
                        ),
                );
            rows = rows.child(row);
        }

        if visible_items.len() > CLEANER_INITIAL_LIMIT {
            let cleaner_name = cat.cleaner.clone();
            let total_vis = visible_items.len();
            rows = rows.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .pt(px(4.0))
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child(if is_expanded {
                                format!("Showing all {total_vis} items")
                            } else {
                                format!(
                                    "Showing {} of {total_vis} items ({} hidden)",
                                    CLEANER_INITIAL_LIMIT,
                                    total_vis.saturating_sub(CLEANER_INITIAL_LIMIT)
                                )
                            }),
                    )
                    .child(
                        secondary_button(
                            format!("cln-exp-{c_idx}"),
                            if is_expanded {
                                t(lang, "common.showLess").to_string()
                            } else {
                                format!("{} ({total_vis})", t(lang, "common.showAll"))
                            },
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_cleaner_category_expanded(&cleaner_name, cx);
                        })),
                    ),
            );
        }

        let cat_title = cat.cleaner.replace('_', " ");
        let cat_plan_key = cat.cleaner.clone();
        content = content.child(
            bento_card(p)
                .child(card_header(
                    &cat_title,
                    Some(&format!(
                        "{} visible item(s) · {} executable",
                        visible_items.len(),
                        format_bytes(cat_exec_bytes)
                    )),
                    Some(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(8.0))
                            .child(pill_badge(format_bytes(cat_exec_bytes), BadgeTone::Blue, p))
                            .when(cat_exec_bytes > 0, |el| {
                                el.child(
                                    subtle_button(
                                        format!("cln-plan-cat-{c_idx}"),
                                        "Plan Category",
                                        BadgeTone::Violet,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_cleaners_plan_preview(
                                                Some(cat_plan_key.clone()),
                                                cx,
                                            );
                                        },
                                    )),
                                )
                            }),
                    ),
                    p,
                ))
                .child(rows),
        );
    }

    content
}

fn render_compress_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let folder_val = app.input_value("compress.folder").to_string();

    let mut age_row = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child(format!("{}:", t(lang, "cleaners.minAgeDays"))),
        );
    for days in [0u64, 30, 90, 180, 365] {
        let active = app.compress_min_age_days == days;
        age_row = age_row.child(
            tab_pill(
                format!("cmp-age-{days}"),
                t_fmt(lang, "common.ageDays", &[("days", days.to_string())]),
                active,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.compress_min_age_days = days;
                cx.notify();
            })),
        );
    }

    let mut quick_dirs = rtl_row(is_rtl).flex_wrap().items_center().gap(px(6.0));
    for (idx, d) in app.snapshot.largest_dirs.iter().take(5).enumerate() {
        let path_val = d.path.clone();
        quick_dirs = quick_dirs.child(
            secondary_button(
                format!("cmp-qdir-{idx}"),
                format!("{} ({:.1} GB)", truncate_str(&d.path, 32), d.gb),
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_input_value("compress.folder", path_val.clone(), cx);
            })),
        );
    }

    let mut card = bento_card(p)
        .child(card_header(
            t(lang, "compress.title"),
            Some(t(lang, "compress.subtitle")),
            Some(pill_badge("compact.exe /EXE:LZX", BadgeTone::Blue, p)),
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().min_w(px(260.0)).child(text_input(
                    app,
                    "compress.folder",
                    t(lang, "compress.folderPlaceholder"),
                    p,
                    cx,
                )))
                .child({
                    let f_clone = folder_val.clone();
                    primary_button("cmp-preview-btn", t(lang, "compress.previewBtn"), p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.trigger_compress_preview(f_clone.clone(), cx);
                        }),
                    )
                }),
        )
        .child(age_row)
        .when(!app.snapshot.largest_dirs.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child("Quick-fill from largest scanned folders:"),
                    )
                    .child(quick_dirs),
            )
        });

    if let Some(pv) = &app.compress_preview {
        let canon_exec = pv.canonical_path.clone();
        let canon_undo = pv.canonical_path.clone();
        let cmd_copy = pv.command_preview.clone();
        let cmd_bg = if p.high_contrast {
            p.bg_app
        } else {
            rgb(0x0f172a)
        };
        let cmd_fg = if p.high_contrast {
            p.text_primary
        } else {
            rgb(0xf1f5f9)
        };

        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .p(px(16.0))
                .rounded(px(16.0))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.border_strong)
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    mono_text(p)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(pv.canonical_path.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_secondary)
                                        .child(format!(
                                            "Volume {} · FS: {} · {} files{}",
                                            pv.volume_root,
                                            pv.filesystem,
                                            pv.file_count,
                                            if pv.skipped_cloud_placeholders > 0 {
                                                format!(
                                                    " · {} cloud placeholders skipped",
                                                    pv.skipped_cloud_placeholders
                                                )
                                            } else {
                                                String::new()
                                            }
                                        )),
                                ),
                        )
                        .child(pill_badge(
                            if pv.eligible_by_age {
                                format!("Eligible (≥ {}d)", pv.min_age_days)
                            } else {
                                "Recently Modified".to_string()
                            },
                            if pv.eligible_by_age {
                                BadgeTone::Blue
                            } else {
                                BadgeTone::Amber
                            },
                            p,
                        )),
                )
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(150.0))
                                .p(px(12.0))
                                .rounded(px(12.0))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border)
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child("Logical Size"),
                                )
                                .child(
                                    mono_text(p)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(format_bytes(pv.logical_bytes)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(150.0))
                                .p(px(12.0))
                                .rounded(px(12.0))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border)
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child("Allocated on Disk"),
                                )
                                .child(
                                    mono_text(p)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(format_bytes(pv.allocated_bytes)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(150.0))
                                .p(px(12.0))
                                .rounded(px(12.0))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_strong)
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.accent_text)
                                        .child("Estimated Savings"),
                                )
                                .child(
                                    mono_text(p)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.accent_text)
                                        .child(format_bytes(pv.estimated_saved_bytes)),
                                ),
                        ),
                )
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(cmd_bg)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            mono_text(p)
                                .flex_1()
                                .min_w_0()
                                .text_color(cmd_fg)
                                .child(pv.command_preview.clone()),
                        )
                        .child(
                            secondary_button("cmp-copy-cmd", t(lang, "cleaners.copyCommand"), p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text(cmd_copy.clone(), cx);
                                })),
                        ),
                )
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            primary_button("cmp-exec-btn", t(lang, "compress.executeBtn"), p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.trigger_compress_execute(canon_exec.clone(), cx);
                                })),
                        )
                        .child(
                            secondary_button("cmp-undo-btn", t(lang, "compress.undoBtn"), p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.trigger_compress_undo(canon_undo.clone(), cx);
                                })),
                        ),
                ),
        );
    }

    if let Some(res) = &app.compress_result {
        let res_path = res.path.clone();
        card = card.child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .p(px(12.0))
                .rounded(px(14.0))
                .bg(if res.ok {
                    p.success_soft
                } else {
                    p.danger_soft
                })
                .border_1()
                .border_color(if res.ok {
                    p.success_border
                } else {
                    p.danger_border
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(if res.ok { p.success } else { p.danger_text })
                                .child(res.message.clone()),
                        )
                        .child(mono_text(p).text_color(p.text_secondary).child(format!(
                            "Before: {} -> After: {} · Saved: {:.1} MB",
                            format_bytes(res.allocated_before_bytes),
                            format_bytes(res.allocated_after_bytes),
                            res.measured_saved_mb
                        ))),
                )
                .child(
                    secondary_button("cmp-res-undo", t(lang, "compress.undoBtn"), p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.trigger_compress_undo(res_path.clone(), cx);
                        }),
                    ),
                ),
        );
    }

    card
}

fn render_organizer_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let target_dir = app.input_value("organizer.target").to_string();
    let kw_prefix = app.input_value("organizer.keyword_prefix").to_string();
    let kw_folder = app.input_value("organizer.keyword_folder").to_string();
    let kw_folder_valid = is_safe_organizer_folder_name(&kw_folder);
    let org_error = app.organizer_cached_error.clone().unwrap_or_default();

    let cached_scan: Option<&OrganizerCachedScan> = app
        .organizer_cached_scan
        .as_ref()
        .filter(|s| s.target_dir.eq_ignore_ascii_case(target_dir.trim()));
    let planned_moves: Vec<OrganizerPlannedMove> = match cached_scan {
        Some(scan) if app.organizer_mode != "keyword" || kw_folder_valid => {
            build_organizer_moves(scan, &app.organizer_mode, &kw_prefix, &kw_folder)
        }
        _ => Vec::new(),
    };

    let modes = [
        ("category", t(lang, "organizer.modeCategory")),
        ("date", t(lang, "organizer.modeDate")),
        ("keyword", t(lang, "organizer.modeKeyword")),
    ];
    let mut mode_row = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("Rule Mode:"),
        );
    for (id, label) in modes {
        let active = app.organizer_mode == id;
        let id_str = id.to_string();
        mode_row = mode_row.child(
            tab_pill(format!("org-mode-{id}"), label, active, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.organizer_mode = id_str.clone();
                    cx.notify();
                },
            )),
        );
    }

    let mut card = bento_card(p)
        .child(card_header(
            t(lang, "organizer.title"),
            Some(t(lang, "organizer.subtitle")),
            Some(pill_badge("Dry-Run Only (.ps1)", BadgeTone::Amber, p)),
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().min_w(px(260.0)).child(text_input(
                    app,
                    "organizer.target",
                    "Target folder (e.g. C:\\Users\\You\\Downloads)",
                    p,
                    cx,
                )))
                .child({
                    let dir_clone = target_dir.clone();
                    primary_button("org-preview-btn", t(lang, "organizer.previewBtn"), p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            trigger_organizer_inspect(this, dir_clone.clone(), cx);
                        }),
                    )
                }),
        )
        .child(mode_row);

    if app.organizer_mode == "keyword" {
        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(div().flex_1().min_w(px(180.0)).child(text_input(
                            app,
                            "organizer.keyword_prefix",
                            "Filename keyword (e.g. invoice, report)",
                            p,
                            cx,
                        )))
                        .child(div().flex_1().min_w(px(180.0)).child(text_input(
                            app,
                            "organizer.keyword_folder",
                            "Destination subfolder (default: ProjectFiles)",
                            p,
                            cx,
                        ))),
                )
                .when(!kw_folder_valid, |el| {
                    el.child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.danger_text)
                            .child("Destination folder name must be a single safe Windows folder segment (no path separators, '..' or reserved characters)."),
                    )
                }),
        );
    }

    if !org_error.is_empty() {
        card = card.child(
            div()
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(p.danger_soft)
                .border_1()
                .border_color(p.danger_border)
                .text_size(p.text_xs_px())
                .text_color(p.danger_text)
                .child(org_error),
        );
    }

    if !planned_moves.is_empty() {
        let open_dir = cached_scan
            .map(|s| s.target_dir.clone())
            .unwrap_or_else(|| target_dir.clone());
        let moves_for_export = planned_moves.clone();

        let mut table_rows = div().flex().flex_col().gap(px(6.0));
        table_rows = table_rows.child(
            rtl_row(is_rtl)
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(10.0))
                .bg(p.bg_surface_alt)
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(div().flex_1().child("Source"))
                .child(div().flex_1().child("Destination"))
                .child(div().w(px(110.0)).child("Bucket")),
        );

        for mv in planned_moves.iter().take(60) {
            table_rows = table_rows.child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .p(px(8.0))
                    .rounded(px(10.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(
                        mono_text(p)
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(p.text_secondary)
                            .child(mv.source_path.clone()),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                mono_text(p)
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_color(p.accent_text)
                                    .child(mv.dest_path.clone()),
                            )
                            .when(mv.collision_resolved, |el| {
                                el.child(pill_badge("Renamed", BadgeTone::Amber, p))
                            }),
                    )
                    .child(div().w(px(110.0)).child(pill_badge(
                        mv.bucket.clone(),
                        BadgeTone::Neutral,
                        p,
                    ))),
            );
        }

        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(p.border_subtle)
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(format!(
                                    "{} collision-safe move(s) planned (runs -WhatIf by default)",
                                    planned_moves.len()
                                )),
                        )
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    secondary_button(
                                        "org-open-folder",
                                        t(lang, "common.openExplorer"),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_path_in_explorer(&open_dir, cx);
                                        },
                                    )),
                                )
                                .child(
                                    primary_button(
                                        "org-export-ps1",
                                        format!(
                                            "{} ({})",
                                            t(lang, "organizer.exportScript"),
                                            planned_moves.len()
                                        ),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            // Build & base64-encode PowerShell manifest lazily on click, never per frame
                                            let ps1 = build_safe_organizer_ps1(&moves_for_export);
                                            this.export_organizer_script(ps1, cx);
                                        },
                                    )),
                                ),
                        ),
                )
                .child(table_rows),
        );
    } else if cached_scan.is_some() {
        card = card.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No direct files matched the selected organizer rule in this folder."),
        );
    }

    card
}

pub(super) fn render_cleaners(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let sub_tabs = tab_bar_container(is_rtl, p)
        .child(
            tab_pill(
                "cln-tab-safe",
                t(lang, "cleaners.tabSafe"),
                app.cleaners_sub_tab == 0,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.cleaners_sub_tab = 0;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "cln-tab-compress",
                t(lang, "cleaners.tabCompress"),
                app.cleaners_sub_tab == 1,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.cleaners_sub_tab = 1;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "cln-tab-organizer",
                t(lang, "cleaners.tabOrganizer"),
                app.cleaners_sub_tab == 2,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.cleaners_sub_tab = 2;
                cx.notify();
            })),
        );

    let body = match app.cleaners_sub_tab {
        1 => render_compress_tab(app, p, cx),
        2 => render_organizer_tab(app, p, cx),
        _ => render_safe_cleaners_tab(app, p, cx),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(sub_tabs)
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn organizer_rejects_traversal_and_resolves_collisions() {
        assert!(!is_safe_organizer_folder_name("../escape"));
        assert!(!is_safe_organizer_folder_name("bad:name"));
        assert!(!is_safe_organizer_folder_name("trailing."));
        assert!(is_safe_organizer_folder_name("ProjectFiles"));

        let scan = OrganizerCachedScan {
            target_dir: r"C:\Downloads".to_string(),
            files: vec![OrganizerCachedFile {
                name: "report.pdf".to_string(),
                path: r"C:\Downloads\report.pdf".to_string(),
                size_bytes: 4096,
                modified: Some("2026-04-12T10:00:00Z".to_string()),
            }],
            existing_dest_paths: vec![r"C:\Downloads\Documents\report.pdf".to_string()],
        };
        let moves = build_organizer_moves(&scan, "category", "", "");
        assert_eq!(moves.len(), 1);
        assert!(moves[0].collision_resolved);
        assert_eq!(moves[0].dest_path, r"C:\Downloads\Documents\report (1).pdf");

        let script = build_safe_organizer_ps1(&moves);
        assert!(script.contains("param([switch]$Apply)"));
        assert!(script.contains("-WhatIf:(-not $Apply)"));
        assert!(script.contains("ConvertFrom-Json"));
    }

    #[test]
    fn format_year_month_handles_multibyte_utf8_without_panicking() {
        assert_eq!(format_year_month(Some("2026-04-12T10:00:00Z")), "2026\\04");
        assert_eq!(format_year_month(Some("2026-日本語")), "Undated");
        assert_eq!(format_year_month(Some("日本語-04-12")), "Undated");
        assert_eq!(format_year_month(Some("2026-4")), "Undated");
        assert_eq!(format_year_month(None), "Undated");
    }
}
