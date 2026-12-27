use super::primitives::{
    bento_card, card_header, core_p5, danger_button, ltr_isolate, mono_path_text, mono_text,
    pill_badge, primary_button, render_freshness_bar, render_precision_filter_bar, rtl_row,
    secondary_button, static_kpi_tile, subtle_button, switch_toggle, tab_bar_container, tab_pill,
    tabular_num, text_input, toggle_audio_selection, truncate_str, BadgeTone, ToastVariant,
};
use crate::app::AtlasDesktopApp;
use crate::backend::thumbnails::is_supported_image_ext;
use crate::backend::{
    can_select_duplicate_copy, p5_hardlink_dedup, p5_hardlink_undo, p5_scan_similar_audio,
    p5_verify_duplicate_bytes, DuplicateFileEntry, DuplicateGroupItem,
};
use crate::i18n::{t, t_fmt};
use crate::nav::NavTab;
use crate::theme::{format_bytes, ThemePalette};
use atlas_scanner::cleaners::perceptual::PerceptualAlgo;
use gpui::{div, img, prelude::*, px, Context, Div, FontWeight, ObjectFit, SharedString};
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

fn render_duplicate_thumbnail(app: &AtlasDesktopApp, path: &str, p: ThemePalette) -> Option<Div> {
    if !is_supported_image_ext(path) {
        return None;
    }
    let frame = div()
        .flex_shrink_0()
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(6.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border)
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center();
    if let Some(tex) = app.thumbnail_cache.get(path) {
        Some(
            frame.child(
                img(tex)
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(6.0))
                    .object_fit(ObjectFit::Cover),
            ),
        )
    } else {
        let ext = path
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_uppercase())
            .unwrap_or_else(|| "IMG".to_string());
        let short_ext: String = ext.chars().take(4).collect();
        Some(
            frame.child(
                div()
                    .text_size(p.font_px(9.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_muted)
                    .child(short_ext),
            ),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SmartDupPreset {
    KeepNewest,
    KeepOldest,
    ShortestPath,
    HighestRes,
    PreferFolder,
}

fn parent_folder_of(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    if let Some(idx) = normalized.rfind('\\') {
        if idx > 0 {
            return normalized[..idx].to_string();
        }
    }
    normalized
}

fn normalize_path_lower(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn resolution_score(file: &DuplicateFileEntry) -> u64 {
    if let (Some(w), Some(h)) = (file.width, file.height) {
        return (w as u64).saturating_mul(h as u64);
    }
    // Fallback: parse WxH pattern in filename (e.g. photo_3840x2160.jpg)
    let name = file.name.as_str();
    let bytes = name.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'x' || bytes[i] == b'X' {
            let mut l = i;
            while l > 0 && bytes[l - 1].is_ascii_digit() {
                l -= 1;
            }
            let mut r = i + 1;
            while r < bytes.len() && bytes[r].is_ascii_digit() {
                r += 1;
            }
            let left_len = i - l;
            let right_len = r - (i + 1);
            if (3..=5).contains(&left_len) && (3..=5).contains(&right_len) {
                if let (Ok(w), Ok(h)) = (name[l..i].parse::<u64>(), name[i + 1..r].parse::<u64>()) {
                    return w.saturating_mul(h);
                }
            }
        }
    }
    0
}

/// Deterministically chooses the single file to KEEP in `files` under `preset`,
/// strictly upholding the keep-at-least-one safety invariant.
fn choose_keeper_index(
    files: &[&DuplicateFileEntry],
    preset: SmartDupPreset,
    preferred_folder: &str,
) -> Option<usize> {
    if files.is_empty() {
        return None;
    }
    let pref_norm = normalize_path_lower(preferred_folder);
    let mut best_idx = 0usize;
    for idx in 1..files.len() {
        let a = files[idx];
        let b = files[best_idx];
        let better = compare_keeper_preference(a, b, preset, &pref_norm).is_lt();
        if better {
            best_idx = idx;
        }
    }
    Some(best_idx)
}

fn compare_keeper_preference(
    a: &DuplicateFileEntry,
    b: &DuplicateFileEntry,
    preset: SmartDupPreset,
    pref_norm: &str,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let primary = match preset {
        SmartDupPreset::KeepNewest => {
            // Smaller age_days = newer; fallback to descending mtime string (ISO-8601)
            match (a.age_days, b.age_days) {
                (Some(da), Some(db)) => da.cmp(&db),
                _ => b.mtime.cmp(&a.mtime),
            }
        }
        SmartDupPreset::KeepOldest => match (a.age_days, b.age_days) {
            (Some(da), Some(db)) => db.cmp(&da),
            _ => a.mtime.cmp(&b.mtime),
        },
        SmartDupPreset::ShortestPath => a.path.len().cmp(&b.path.len()),
        SmartDupPreset::HighestRes => resolution_score(b).cmp(&resolution_score(a)),
        SmartDupPreset::PreferFolder => {
            if pref_norm.is_empty() {
                Ordering::Equal
            } else {
                let a_norm = normalize_path_lower(&a.path);
                let b_norm = normalize_path_lower(&b.path);
                let a_in = a_norm == pref_norm || a_norm.starts_with(&format!("{pref_norm}\\"));
                let b_in = b_norm == pref_norm || b_norm.starts_with(&format!("{pref_norm}\\"));
                b_in.cmp(&a_in)
            }
        }
    };
    if primary != Ordering::Equal {
        return primary;
    }
    // Deterministic tie-breakers: recommended keep, shorter path, lexicographical path
    let rec = b.is_recommended_keep.cmp(&a.is_recommended_keep);
    if rec != Ordering::Equal {
        return rec;
    }
    let len_cmp = a.path.len().cmp(&b.path.len());
    if len_cmp != Ordering::Equal {
        return len_cmp;
    }
    normalize_path_lower(&a.path).cmp(&normalize_path_lower(&b.path))
}

#[derive(Default)]
struct DupSortCache {
    generation: u64,
    sort_by: String,
    sort_asc: bool,
    ignored_fingerprint: u64,
    indices: Vec<usize>,
}

fn fingerprint_ignored_groups(ignored: &[String]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h ^= ignored.len() as u64;
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    for item in ignored {
        for b in item.as_bytes() {
            h ^= b.to_ascii_lowercase() as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

thread_local! {
    static DUP_SORT_CACHE: std::cell::RefCell<DupSortCache> =
        std::cell::RefCell::new(DupSortCache::default());
}

fn sorted_visible_indices_cached(
    generation: u64,
    groups: &[DuplicateGroupItem],
    ignored_list: &[String],
    sort_by: &str,
    sort_asc: bool,
) -> Vec<usize> {
    let ignored_fp = fingerprint_ignored_groups(ignored_list);

    DUP_SORT_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let hit = cache.generation == generation
            && cache.sort_by == sort_by
            && cache.sort_asc == sort_asc
            && cache.ignored_fingerprint == ignored_fp;
        if !hit {
            let ignored: HashSet<String> = ignored_list
                .iter()
                .map(|h| h.to_ascii_lowercase())
                .collect();
            let mut idx_keys: Vec<(usize, String)> = groups
                .iter()
                .enumerate()
                .filter(|(_, g)| !ignored.contains(&g.hash.to_ascii_lowercase()))
                .map(|(idx, g)| {
                    let key = if sort_by == "path" {
                        g.files
                            .first()
                            .map(|f| f.path.to_ascii_lowercase())
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    (idx, key)
                })
                .collect();

            idx_keys.sort_by(|(ia, ka), (ib, kb)| {
                let a = &groups[*ia];
                let b = &groups[*ib];
                let ord = match sort_by {
                    "count" => a.copies.cmp(&b.copies),
                    "path" => ka.cmp(kb),
                    _ => a.recoverable_bytes.cmp(&b.recoverable_bytes),
                };
                if sort_asc {
                    ord
                } else {
                    ord.reverse()
                }
            });

            cache.generation = generation;
            cache.sort_by = sort_by.to_string();
            cache.sort_asc = sort_asc;
            cache.ignored_fingerprint = ignored_fp;
            cache.indices = idx_keys.into_iter().map(|(i, _)| i).collect();
        }
        cache.indices.clone()
    })
}

fn sorted_visible_groups(app: &AtlasDesktopApp) -> Vec<&DuplicateGroupItem> {
    let indices = sorted_visible_indices_cached(
        app.snapshot_generation,
        &app.snapshot.duplicate_groups,
        &app.snapshot.settings.ignored_duplicate_groups,
        &app.dup_sort_by,
        app.dup_sort_asc,
    );
    indices
        .into_iter()
        .filter_map(|idx| app.snapshot.duplicate_groups.get(idx))
        .collect()
}

fn apply_smart_preset(
    app: &mut AtlasDesktopApp,
    preset: SmartDupPreset,
    cx: &mut Context<AtlasDesktopApp>,
) {
    let pref_folder = app.input_value("dup.prefer_folder").trim().to_string();
    if preset == SmartDupPreset::PreferFolder && pref_folder.is_empty() {
        app.push_toast(
            ToastVariant::Warning,
            "Enter or pick a preferred folder first before applying Prefer Folder.",
            cx,
        );
        cx.notify();
        return;
    }
    let visible = sorted_visible_groups(app);
    let displayed_hashes: Vec<String> = visible
        .into_iter()
        .take(app.dup_visible_limit)
        .map(|g| g.hash.clone())
        .collect();

    let mut next_map: HashMap<String, HashSet<String>> = HashMap::new();
    let mut total_selected = 0usize;
    let mut total_bytes = 0u64;

    for hash in displayed_hashes {
        if let Some(group) = app
            .snapshot
            .duplicate_groups
            .iter()
            .find(|g| g.hash == hash)
        {
            let live_files: Vec<&DuplicateFileEntry> = group
                .files
                .iter()
                .filter(|f| app.files_live_status.get(&f.path) != Some(&false))
                .collect();
            if live_files.len() < 2 {
                continue;
            }
            if let Some(keeper_idx) = choose_keeper_index(&live_files, preset, &pref_folder) {
                let keeper_path = &live_files[keeper_idx].path;
                let mut set = HashSet::new();
                for f in &live_files {
                    if &f.path != keeper_path {
                        set.insert(f.path.clone());
                        total_selected += 1;
                        total_bytes = total_bytes.saturating_add(group.file_size_bytes);
                    }
                }
                if !set.is_empty() {
                    next_map.insert(group.hash.clone(), set);
                }
            }
        }
    }

    app.selected_dup_paths = next_map;
    let preset_name = match preset {
        SmartDupPreset::KeepNewest => t(app.lang, "duplicates.keepNewest"),
        SmartDupPreset::KeepOldest => t(app.lang, "duplicates.keepOldest"),
        SmartDupPreset::ShortestPath => t(app.lang, "duplicates.shortestPath"),
        SmartDupPreset::HighestRes => t(app.lang, "duplicates.highestRes"),
        SmartDupPreset::PreferFolder => t(app.lang, "duplicates.preferFolder"),
    };
    app.push_toast(
        ToastVariant::Success,
        format!(
            "Smart preset '{preset_name}': selected {total_selected} redundant copy/copies ({}) with keep-at-least-1 enforced.",
            format_bytes(total_bytes)
        ),
        cx,
    );
    cx.notify();
}

/// Counts non-missing copies in a duplicate group so keep-at-least-1 guards always protect
/// the last remaining live copy on disk.
fn live_duplicate_copy_count(
    group: &DuplicateGroupItem,
    live_status: &HashMap<String, bool>,
) -> usize {
    group
        .files
        .iter()
        .filter(|f| live_status.get(&f.path) != Some(&false))
        .count()
}

fn select_all_in_folder(
    app: &mut AtlasDesktopApp,
    folder: &str,
    cx: &mut Context<AtlasDesktopApp>,
) {
    let prefix = normalize_path_lower(folder);
    if prefix.is_empty() {
        return;
    }
    let visible = sorted_visible_groups(app);
    let displayed_hashes: Vec<String> = visible
        .into_iter()
        .take(app.dup_visible_limit)
        .map(|g| g.hash.clone())
        .collect();

    let mut added = 0usize;
    for hash in displayed_hashes {
        if let Some(group) = app
            .snapshot
            .duplicate_groups
            .iter()
            .find(|g| g.hash == hash)
        {
            let live_copies = live_duplicate_copy_count(group, &app.files_live_status);
            if live_copies < 2 {
                continue;
            }
            let entry = app.selected_dup_paths.entry(hash.clone()).or_default();
            entry.retain(|p| app.files_live_status.get(p) != Some(&false));
            for f in &group.files {
                if app.files_live_status.get(&f.path) == Some(&false) {
                    continue;
                }
                let dir_norm = normalize_path_lower(&parent_folder_of(&f.path));
                let matches_dir =
                    dir_norm == prefix || dir_norm.starts_with(&format!("{prefix}\\"));
                if matches_dir
                    && !entry.contains(&f.path)
                    && can_select_duplicate_copy(live_copies, entry.len(), false)
                {
                    entry.insert(f.path.clone());
                    added += 1;
                }
            }
        }
    }
    app.selected_dup_paths.retain(|_, s| !s.is_empty());
    app.push_toast(
        ToastVariant::Success,
        format!("Selected {added} duplicate copy/copies in '{folder}' (keep-at-least-1 enforced)."),
        cx,
    );
    cx.notify();
}

fn select_precision_matching_duplicates(
    app: &mut AtlasDesktopApp,
    select: bool,
    cx: &mut Context<AtlasDesktopApp>,
) {
    let filter = app.read_precision_filter("dup");
    let visible = sorted_visible_groups(app);
    let displayed_hashes: Vec<String> = visible
        .into_iter()
        .take(app.dup_visible_limit)
        .map(|g| g.hash.clone())
        .collect();
    let mut changed = 0usize;
    for hash in displayed_hashes {
        if let Some(group) = app
            .snapshot
            .duplicate_groups
            .iter()
            .find(|g| g.hash == hash)
        {
            let live_copies = live_duplicate_copy_count(group, &app.files_live_status);
            if select && live_copies < 2 {
                continue;
            }
            let entry = app.selected_dup_paths.entry(hash.clone()).or_default();
            entry.retain(|p| app.files_live_status.get(p) != Some(&false));
            for f in &group.files {
                if app.files_live_status.get(&f.path) == Some(&false) {
                    continue;
                }
                if !filter.matches(&f.name, &f.path, group.file_size_bytes, f.age_days) {
                    continue;
                }
                if select {
                    if !f.is_recommended_keep
                        && !entry.contains(&f.path)
                        && can_select_duplicate_copy(live_copies, entry.len(), false)
                    {
                        entry.insert(f.path.clone());
                        changed += 1;
                    }
                } else if entry.remove(&f.path) {
                    changed += 1;
                }
            }
        }
    }
    app.selected_dup_paths.retain(|_, s| !s.is_empty());
    let verb = if select { "Selected" } else { "Deselected" };
    app.push_toast(
        ToastVariant::Success,
        format!("{verb} {changed} duplicate copy/copies matching precision filters."),
        cx,
    );
    cx.notify();
}

fn toggle_perceptual_path(
    app: &mut AtlasDesktopApp,
    group_id: &str,
    total_items: usize,
    path: &str,
    cx: &mut Context<AtlasDesktopApp>,
) {
    let entry = app
        .selected_perceptual_paths
        .entry(group_id.to_string())
        .or_default();
    let is_selected = entry.contains(path);
    if !can_select_duplicate_copy(total_items, entry.len(), is_selected) {
        app.push_toast(
            ToastVariant::Warning,
            "Keep-at-least-one guard: at least one media copy in each perceptual group must remain untouched.",
            cx,
        );
        cx.notify();
        return;
    }
    if is_selected {
        entry.remove(path);
    } else {
        entry.insert(path.to_string());
    }
    app.selected_perceptual_paths.retain(|_, s| !s.is_empty());
    cx.notify();
}

fn render_exact_duplicates_tab(
    app: &AtlasDesktopApp,
    visible_groups: &[&DuplicateGroupItem],
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let filter = app.read_precision_filter("dup");
    let displayed_count = visible_groups.len().min(app.dup_visible_limit);
    let displayed = &visible_groups[..displayed_count];
    let (total_dup_selected, total_dup_groups) = app.total_selected_duplicates();

    // Compute top parent folders containing duplicate copies inside displayed groups
    let mut folder_counts: HashMap<String, usize> = HashMap::new();
    for g in displayed {
        for f in &g.files {
            if !f.is_recommended_keep {
                let dir = parent_folder_of(&f.path);
                *folder_counts.entry(dir).or_insert(0) += 1;
            }
        }
    }
    let mut top_folders: Vec<(String, usize)> = folder_counts.into_iter().collect();
    top_folders.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_folders.truncate(8);

    // 1. Smart Auto-Select Presets Card
    let presets = [
        (
            "preset-newest",
            SmartDupPreset::KeepNewest,
            t(lang, "duplicates.keepNewest"),
        ),
        (
            "preset-oldest",
            SmartDupPreset::KeepOldest,
            t(lang, "duplicates.keepOldest"),
        ),
        (
            "preset-shortest",
            SmartDupPreset::ShortestPath,
            t(lang, "duplicates.shortestPath"),
        ),
        (
            "preset-res",
            SmartDupPreset::HighestRes,
            t(lang, "duplicates.highestRes"),
        ),
        (
            "preset-folder",
            SmartDupPreset::PreferFolder,
            t(lang, "duplicates.preferFolder"),
        ),
    ];

    let mut preset_row = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("Smart Auto-Select:"),
        );
    for (id, preset, label) in presets {
        preset_row = preset_row.child(subtle_button(id, label, BadgeTone::Violet, p).on_click(
            cx.listener(move |this, _, _, cx| {
                apply_smart_preset(this, preset, cx);
            }),
        ));
    }
    if total_dup_selected > 0 {
        preset_row = preset_row.child(
            secondary_button("dup-clear-sel", t(lang, "common.clear"), p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.clear_duplicate_selections(cx);
                },
            )),
        );
    }

    // 2. Sort + Verify Live Disk + Folder Picker Card
    let sort_opts = [
        ("size", t(lang, "duplicates.sortSize")),
        ("count", t(lang, "duplicates.sortCount")),
        ("path", t(lang, "duplicates.sortPath")),
    ];
    let mut sort_row = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("Sort:"),
        );
    for (key, label) in sort_opts {
        let active = app.dup_sort_by == key;
        let key_str = key.to_string();
        sort_row = sort_row.child(
            tab_pill(format!("dup-sort-{key}"), label, active, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.dup_sort_by = key_str.clone();
                    cx.notify();
                },
            )),
        );
    }
    sort_row = sort_row
        .child(
            secondary_button(
                "dup-sort-dir",
                if app.dup_sort_asc {
                    "Asc ↑"
                } else {
                    "Desc ↓"
                },
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dup_sort_asc = !this.dup_sort_asc;
                cx.notify();
            })),
        )
        .child({
            let paranoia_on = core_p5().paranoia_verify_bytes;
            rtl_row(is_rtl)
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child(t(lang, "p5.paranoiaToggle")),
                )
                .child(
                    switch_toggle("dup-paranoia-toggle", paranoia_on, p).on_click(cx.listener(
                        |_, _, _, cx| {
                            let mut st = core_p5();
                            st.paranoia_verify_bytes = !st.paranoia_verify_bytes;
                            cx.notify();
                        },
                    )),
                )
        })
        .child({
            let verify_paths: Vec<String> = displayed
                .iter()
                .take(40)
                .flat_map(|g| g.files.iter().map(|f| f.path.clone()))
                .take(200)
                .collect();
            subtle_button(
                "dup-verify-live",
                t(lang, "common.verifyLive"),
                BadgeTone::Blue,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.verify_paths_live(verify_paths.clone(), cx);
            }))
        })
        .child(
            secondary_button(
                "dup-select-all-red",
                t(lang, "duplicates.selectRedundant"),
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.select_all_redundant_duplicates(cx);
            })),
        );

    let undo_hardlink_paths = core_p5().last_hardlinked_paths.clone();
    let mut toolbar_right = rtl_row(is_rtl).flex_wrap().items_center().gap(px(8.0));
    if !undo_hardlink_paths.is_empty() {
        let count_str = undo_hardlink_paths.len().to_string();
        let undo_paths_clone = undo_hardlink_paths.clone();
        toolbar_right = toolbar_right.child(
            secondary_button(
                "dup-hardlink-undo",
                t_fmt(lang, "p5.hardlinkUndoBtn", &[("count", count_str)]),
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                trigger_hardlink_undo(this, undo_paths_clone.clone(), cx);
            })),
        );
    }
    if total_dup_selected > 0 {
        toolbar_right = toolbar_right.child(
            danger_button(
                "dup-preview-all-top",
                format!(
                    "{} ({}g)",
                    t_fmt(
                        lang,
                        "common.previewRecycle",
                        &[("count", total_dup_selected.to_string())]
                    ),
                    total_dup_groups
                ),
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_all_duplicates_dry_run(cx);
            })),
        );
    }

    let picked_folder = app.input_value("dup.prefer_folder").to_string();
    let folder_picker_bar = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .pt(px(10.0))
        .border_t_1()
        .border_color(p.border_subtle)
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("Folder Scope / Prefer Folder:"),
                )
                .child(div().flex_1().min_w(px(220.0)).child(text_input(
                    app,
                    "dup.prefer_folder",
                    "Folder path (e.g. C:\\Users\\Downloads)",
                    p,
                    cx,
                )))
                .child({
                    let target = picked_folder.clone();
                    subtle_button(
                        "dup-select-folder-copies",
                        "Select Copies in Folder",
                        BadgeTone::Blue,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        select_all_in_folder(this, &target, cx);
                    }))
                }),
        )
        .when(!top_folders.is_empty(), |el| {
            let mut chips = rtl_row(is_rtl).flex_wrap().items_center().gap(px(6.0));
            for (idx, (dir, cnt)) in top_folders.iter().enumerate() {
                let dir_val = dir.clone();
                let active = picked_folder.eq_ignore_ascii_case(dir);
                chips = chips.child(
                    tab_pill(
                        format!("dup-fchip-{idx}"),
                        format!("{} ({cnt})", truncate_str(dir, 36)),
                        active,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_input_value("dup.prefer_folder", dir_val.clone(), cx);
                    })),
                );
            }
            el.child(chips)
        });

    // Precision Filter Bar + Select/Deselect matching actions
    let filter_section = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(render_precision_filter_bar(app, "dup", p, cx))
        .when(!filter.is_empty(), |el| {
            el.child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        subtle_button("dup-flt-sel", "Select Matching Copies", BadgeTone::Blue, p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                select_precision_matching_duplicates(this, true, cx);
                            })),
                    )
                    .child(
                        secondary_button("dup-flt-desel", "Deselect Matching", p).on_click(
                            cx.listener(|this, _, _, cx| {
                                select_precision_matching_duplicates(this, false, cx);
                            }),
                        ),
                    ),
            )
        });

    // 3. Group Cards List (pre-filtered so empty filter results render a Reset Filters CTA)
    let filtered_displayed: Vec<_> = displayed
        .iter()
        .filter(|group| {
            filter.is_empty()
                || group
                    .files
                    .iter()
                    .any(|f| filter.matches(&f.name, &f.path, group.file_size_bytes, f.age_days))
        })
        .collect();
    let ignored_count = app.snapshot.settings.ignored_duplicate_groups.len();
    let mut groups_col = div().flex().flex_col().gap(px(12.0));
    if filtered_displayed.is_empty() {
        let filter_hid_all = !displayed.is_empty() && !filter.is_empty();
        let all_ignored = displayed.is_empty() && ignored_count > 0;
        let msg = if filter_hid_all {
            "No duplicate groups match your active precision filters."
        } else if all_ignored {
            "All detected duplicate groups are currently ignored."
        } else {
            "No verified BLAKE3 duplicate groups found yet."
        };
        groups_col = groups_col.child(
            bento_card(p).child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.0))
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child(msg),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .when(filter_hid_all, |el| {
                                el.child(
                                    primary_button("dup-empty-reset", t(lang, "filter.reset"), p)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_precision_filter("dup", cx);
                                        })),
                                )
                            })
                            .when(ignored_count > 0, |el| {
                                el.child(
                                    secondary_button(
                                        "dup-empty-ignored",
                                        t(lang, "duplicates.manageIgnored"),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.set_tab(NavTab::Settings, cx);
                                        },
                                    )),
                                )
                            })
                            .when(!filter_hid_all, |el| {
                                el.child(
                                    primary_button(
                                        "dup-empty-scan",
                                        t(lang, "quickClean.ctaScanPc"),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.trigger_storage_scan(cx);
                                        },
                                    )),
                                )
                            }),
                    ),
            ),
        );
    } else {
        for (g_idx, group) in filtered_displayed.into_iter().enumerate() {
            let selected_set = app.selected_dup_paths.get(&group.hash);
            let selected_count = selected_set.map(|s| s.len()).unwrap_or(0);
            let is_open = app.dup_expanded_groups.contains(&group.hash);
            let hash_toggle_open = group.hash.clone();
            let hash_select_red = group.hash.clone();
            let hash_preview = group.hash.clone();
            let hash_ignore = group.hash.clone();
            let short_hash: String = group.hash.chars().take(16).collect();

            let group_thumb_paths: Vec<String> = group
                .files
                .iter()
                .filter(|f| is_supported_image_ext(&f.path))
                .map(|f| f.path.clone())
                .collect();
            let paranoia_res = core_p5().paranoia_results.get(&group.hash).cloned();
            let paranoia_hash = group.hash.clone();
            let paranoia_paths: Vec<PathBuf> =
                group.files.iter().map(|f| PathBuf::from(&f.path)).collect();
            let survivor_path = group
                .files
                .iter()
                .filter(|f| app.files_live_status.get(&f.path) != Some(&false))
                .find(|f| {
                    selected_set.is_none_or(|s| !s.contains(&f.path)) && f.is_recommended_keep
                })
                .or_else(|| {
                    group
                        .files
                        .iter()
                        .filter(|f| app.files_live_status.get(&f.path) != Some(&false))
                        .find(|f| selected_set.is_none_or(|s| !s.contains(&f.path)))
                })
                .map(|f| PathBuf::from(&f.path));
            let hardlink_dups: Vec<PathBuf> = if let Some(ref surv) = survivor_path {
                let surv_s = surv.to_string_lossy();
                if let Some(sel) = selected_set.filter(|s| !s.is_empty()) {
                    group
                        .files
                        .iter()
                        .filter(|f| {
                            app.files_live_status.get(&f.path) != Some(&false)
                                && sel.contains(&f.path)
                                && !f.path.eq_ignore_ascii_case(surv_s.as_ref())
                        })
                        .map(|f| PathBuf::from(&f.path))
                        .collect()
                } else {
                    group
                        .files
                        .iter()
                        .filter(|f| {
                            app.files_live_status.get(&f.path) != Some(&false)
                                && !f.path.eq_ignore_ascii_case(surv_s.as_ref())
                        })
                        .map(|f| PathBuf::from(&f.path))
                        .collect()
                }
            } else {
                Vec::new()
            };
            let hardlink_count = hardlink_dups.len();
            let mut card = bento_card(p).child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("dup-grp-hdr-{g_idx}")))
                            .flex()
                            .when(is_rtl, |d| d.flex_row_reverse())
                            .when(!is_rtl, |d| d.flex_row())
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.dup_expanded_groups.remove(&hash_toggle_open) {
                                    this.dup_expanded_groups.insert(hash_toggle_open.clone());
                                    if !group_thumb_paths.is_empty() {
                                        this.request_thumbnails(group_thumb_paths.clone(), cx);
                                    }
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(8.0))
                                    .bg(p.bg_surface_alt)
                                    .border_1()
                                    .border_color(p.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_secondary)
                                    .child(if is_open {
                                        "▾"
                                    } else if is_rtl {
                                        "◂"
                                    } else {
                                        "▸"
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .gap(px(3.0))
                                    .child(
                                        rtl_row(is_rtl)
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(p.text_body_px())
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.text_primary)
                                                    .child(
                                                        group
                                                            .files
                                                            .first()
                                                            .map(|f| f.name.as_str())
                                                            .unwrap_or("Duplicate Group")
                                                            .to_string(),
                                                    ),
                                            )
                                            .child(pill_badge(
                                                group.category.clone(),
                                                BadgeTone::Violet,
                                                p,
                                            ))
                                            .child(pill_badge(
                                                ltr_isolate(format!(
                                                    "{} copies · Save {}",
                                                    group.copies,
                                                    format_bytes(group.recoverable_bytes)
                                                )),
                                                BadgeTone::Coral,
                                                p,
                                            ))
                                            .when_some(paranoia_res, |el, pr| {
                                                el.child(pill_badge(
                                                    if pr.all_identical {
                                                        t(lang, "p5.paranoiaOk")
                                                    } else {
                                                        t(lang, "p5.paranoiaDiff")
                                                    },
                                                    if pr.all_identical {
                                                        BadgeTone::Green
                                                    } else {
                                                        BadgeTone::Coral
                                                    },
                                                    p,
                                                ))
                                            }),
                                    )
                                    .child(mono_text(p).text_color(p.text_muted).child(
                                        ltr_isolate(format!(
                                            "BLAKE3: {short_hash}… · {} each · Selected: {}/{}",
                                            format_bytes(group.file_size_bytes),
                                            selected_count,
                                            group.copies.saturating_sub(1)
                                        )),
                                    )),
                            ),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                secondary_button(
                                    format!("dup-pbyte-{g_idx}"),
                                    t(lang, "p5.paranoiaBtn"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        trigger_paranoia_verify(
                                            this,
                                            paranoia_hash.clone(),
                                            paranoia_paths.clone(),
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .when(hardlink_count > 0 && survivor_path.is_some(), |el| {
                                let surv_clone = survivor_path.clone().unwrap_or_default();
                                let dups_clone = hardlink_dups.clone();
                                el.child(
                                    subtle_button(
                                        format!("dup-hlink-{g_idx}"),
                                        t_fmt(
                                            lang,
                                            "p5.hardlinkBtn",
                                            &[("count", hardlink_count.to_string())],
                                        ),
                                        BadgeTone::Blue,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            trigger_hardlink_for_group(
                                                this,
                                                surv_clone.clone(),
                                                dups_clone.clone(),
                                                cx,
                                            );
                                        },
                                    )),
                                )
                            })
                            .child(
                                secondary_button(
                                    format!("dup-auto-{g_idx}"),
                                    t(lang, "duplicates.selectRedundant"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.dup_expanded_groups.insert(hash_select_red.clone());
                                        this.select_redundant_duplicates(&hash_select_red, cx);
                                    },
                                )),
                            )
                            .when(selected_count > 0, |el| {
                                el.child(
                                    danger_button(
                                        format!("dup-prev-{g_idx}"),
                                        t_fmt(
                                            lang,
                                            "common.previewRecycle",
                                            &[("count", selected_count.to_string())],
                                        ),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_duplicate_dry_run(&hash_preview, cx);
                                        },
                                    )),
                                )
                            })
                            .child(
                                secondary_button(
                                    format!("dup-ign-{g_idx}"),
                                    t(lang, "duplicates.ignoreGroup"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.ignore_duplicate_group(&hash_ignore, cx);
                                    },
                                )),
                            ),
                    ),
            );

            if is_open {
                let mut file_rows = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .pt(px(10.0))
                    .border_t_1()
                    .border_color(p.border_subtle);

                let live_copies = live_duplicate_copy_count(group, &app.files_live_status);
                for (f_idx, f) in group.files.iter().enumerate() {
                    let is_selected = selected_set.map(|s| s.contains(&f.path)).unwrap_or(false);
                    let live_missing = app.files_live_status.get(&f.path) == Some(&false);
                    let live_ok = app.files_live_status.get(&f.path) == Some(&true);
                    let hash_toggle = group.hash.clone();
                    let path_toggle = f.path.clone();
                    let path_open = f.path.clone();
                    let path_inspect = f.path.clone();
                    let path_inspect_text = f.path.clone();
                    let path_copy = f.path.clone();
                    let path_fav = f.path.clone();
                    let is_fav = app.is_favorite(&f.path);

                    let (role_label, role_tone) = if live_missing {
                        (t(lang, "modal.notFound"), BadgeTone::Neutral)
                    } else if f.is_recommended_keep && !is_selected {
                        (t(lang, "duplicates.recommendedKeep"), BadgeTone::Blue)
                    } else {
                        (t(lang, "duplicates.redundantCopy"), BadgeTone::Amber)
                    };

                    let mut meta_parts = Vec::new();
                    if !f.mtime.is_empty() {
                        meta_parts.push(format!("{}: {}", t(lang, "common.modified"), f.mtime));
                    }
                    if let Some(age) = f.age_days {
                        meta_parts.push(t_fmt(
                            lang,
                            "common.ageDays",
                            &[("days", age.to_string())],
                        ));
                    }
                    if let (Some(w), Some(h)) = (f.width, f.height) {
                        meta_parts.push(format!("{w}×{h}"));
                    }
                    if live_ok {
                        meta_parts.push("Live ✓".to_string());
                    }

                    file_rows = file_rows.child(
                        rtl_row(is_rtl)
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .p(px(10.0))
                            .rounded(px(12.0))
                            .bg(if is_selected {
                                p.accent_soft
                            } else {
                                p.bg_surface_alt
                            })
                            .border_1()
                            .border_color(if is_selected {
                                p.border_strong
                            } else {
                                p.border
                            })
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(10.0))
                                    .child(
                                        subtle_button(
                                            format!("dup-chk-{g_idx}-{f_idx}"),
                                            if is_selected {
                                                t(lang, "duplicates.recycleCopy")
                                            } else {
                                                t(lang, "duplicates.keepCopy")
                                            },
                                            if is_selected {
                                                BadgeTone::Coral
                                            } else {
                                                BadgeTone::Neutral
                                            },
                                            p,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if !live_missing {
                                                    this.toggle_duplicate_path(
                                                        &hash_toggle,
                                                        live_copies,
                                                        &path_toggle,
                                                        cx,
                                                    );
                                                }
                                            }),
                                        ),
                                    )
                                    .when_some(
                                        render_duplicate_thumbnail(app, &f.path, p),
                                        |el, thumb| el.child(thumb),
                                    )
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
                                                    .child(pill_badge(role_label, role_tone, p))
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "dup-path-{g_idx}-{f_idx}"
                                                            )))
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.open_inspector(
                                                                        path_inspect_text.clone(),
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                mono_path_text(&f.path, p)
                                                                    .text_color(if live_missing {
                                                                        p.text_muted
                                                                    } else {
                                                                        p.text_primary
                                                                    }),
                                                            ),
                                                    ),
                                            )
                                            .when(!meta_parts.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_size(p.text_xs_px())
                                                        .text_color(p.text_muted)
                                                        .child(meta_parts.join(" · ")),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .flex_shrink_0()
                                    .gap(px(5.0))
                                    .child(
                                        secondary_button(
                                            format!("dup-open-{g_idx}-{f_idx}"),
                                            t(lang, "common.openExplorer"),
                                            p,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.open_path_in_explorer(&path_open, cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        subtle_button(
                                            format!("dup-insp-{g_idx}-{f_idx}"),
                                            t(lang, "common.inspectLive"),
                                            BadgeTone::Violet,
                                            p,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.open_inspector(path_inspect.clone(), cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        secondary_button(
                                            format!("dup-copy-{g_idx}-{f_idx}"),
                                            t(lang, "common.copyPath"),
                                            p,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.copy_text(path_copy.clone(), cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        secondary_button(
                                            format!("dup-fav-{g_idx}-{f_idx}"),
                                            if is_fav { "★" } else { "☆" },
                                            p,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.toggle_favorite(path_fav.clone(), cx);
                                            }),
                                        ),
                                    ),
                            ),
                    );
                }
                card = card.child(file_rows);
            }

            groups_col = groups_col.child(card);
        }

        // Pagination controls (Show more / Show all)
        if visible_groups.len() > displayed_count {
            let total_vis = visible_groups.len();
            groups_col = groups_col.child(
                bento_card(p).child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_secondary)
                                .child(format!("Showing {displayed_count} of {total_vis} verified duplicate groups")),
                        )
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    subtle_button("dup-show-more", t(lang, "common.showMore"), BadgeTone::Blue, p)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.dup_visible_limit = this.dup_visible_limit.saturating_add(25);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    secondary_button(
                                        "dup-show-all",
                                        format!("{} ({total_vis})", t(lang, "common.showAll")),
                                        p,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.dup_visible_limit = total_vis;
                                        cx.notify();
                                    })),
                                ),
                        ),
                ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(bento_card(p).child(preset_row))
        .child(filter_section)
        .child(
            bento_card(p)
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(sort_row)
                        .child(toolbar_right),
                )
                .child(folder_picker_bar),
        )
        .child(groups_col)
}

fn render_perceptual_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let sel_paths: Vec<String> = app
        .selected_perceptual_paths
        .values()
        .flatten()
        .cloned()
        .collect();
    let sel_count = sel_paths.len();

    let mut threshold_row = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child(t(lang, "duplicates.maxDistance")),
        );
    for dist in [4u32, 8, 10, 12, 16] {
        let active = app.perceptual_max_distance == dist;
        threshold_row = threshold_row.child(
            tab_pill(format!("perc-dist-{dist}"), format!("≤ {dist}"), active, p).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.perceptual_max_distance = dist;
                    cx.notify();
                }),
            ),
        );
    }

    let controls = bento_card(p)
        .child(card_header(
            t(lang, "duplicates.tabPerceptual"),
            Some("Pure-Rust dHash & pHash visual similarity scan across Pictures, Downloads, Desktop & Videos. Keep-at-least-1 strictly enforced."),
            Some(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .when(sel_count > 0, |el| {
                        let paths_clone = sel_paths.clone();
                        el.child(
                            secondary_button("perc-clear", t(lang, "common.clear"), p).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.selected_perceptual_paths.clear();
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            danger_button(
                                "perc-preview-recycle",
                                t_fmt(
                                    lang,
                                    "common.previewRecycle",
                                    &[("count", sel_count.to_string())],
                                ),
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_dry_run_preview(
                                    paths_clone.clone(),
                                    "Perceptual Media Duplicates",
                                    cx,
                                );
                            })),
                        )
                    })
                    .child(
                        primary_button("perc-scan-btn", t(lang, "duplicates.perceptualScan"), p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_perceptual_scan(cx);
                            })),
                    ),
            ),
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_secondary)
                                .child(t(lang, "duplicates.algorithm")),
                        )
                        .child(
                            tab_pill(
                                "perc-algo-dhash",
                                "dHash (Fast Gradient)",
                                app.perceptual_algo == PerceptualAlgo::DHash,
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.perceptual_algo = PerceptualAlgo::DHash;
                                cx.notify();
                            })),
                        )
                        .child(
                            tab_pill(
                                "perc-algo-phash",
                                "pHash (DCT Structural)",
                                app.perceptual_algo == PerceptualAlgo::PHash,
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.perceptual_algo = PerceptualAlgo::PHash;
                                cx.notify();
                            })),
                        ),
                )
                .child(threshold_row)
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(t(lang, "duplicates.perceptualVideos")),
                        )
                        .child(
                            switch_toggle("perc-videos-toggle", app.perceptual_include_videos, p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.perceptual_include_videos =
                                        !this.perceptual_include_videos;
                                    cx.notify();
                                })),
                        ),
                ),
        );

    let mut groups_col = div().flex().flex_col().gap(px(12.0));
    if app.perceptual_groups.is_empty() {
        groups_col = groups_col.child(
            bento_card(p).child(
                div()
                    .py(px(12.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child("No perceptual media groups loaded yet. Click 'Scan Perceptual Media' above to detect visually similar photos and videos."),
            ),
        );
    } else {
        let perc_limit = app.perceptual_visible_limit.max(50);
        for (g_idx, grp) in app.perceptual_groups.iter().take(perc_limit).enumerate() {
            let sel_set = app.selected_perceptual_paths.get(&grp.group_id);
            let total_items = grp.items.len();
            let algo_label = match grp.algorithm {
                PerceptualAlgo::DHash => "dHash",
                PerceptualAlgo::PHash => "pHash",
            };
            let mut rows = div().flex().flex_col().gap(px(8.0));
            for (i_idx, item) in grp.items.iter().enumerate() {
                let is_sel = sel_set.map(|s| s.contains(&item.path)).unwrap_or(false);
                let gid = grp.group_id.clone();
                let p_toggle = item.path.clone();
                let p_open = item.path.clone();
                let p_insp = item.path.clone();
                let p_copy = item.path.clone();

                rows = rows.child(
                    rtl_row(is_rtl)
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
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .gap(px(8.0))
                                .child(
                                    subtle_button(
                                        format!("perc-chk-{g_idx}-{i_idx}"),
                                        if is_sel {
                                            t(lang, "duplicates.recycleCopy")
                                        } else {
                                            t(lang, "duplicates.keepCopy")
                                        },
                                        if is_sel {
                                            BadgeTone::Coral
                                        } else {
                                            BadgeTone::Neutral
                                        },
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            toggle_perceptual_path(
                                                this,
                                                &gid,
                                                total_items,
                                                &p_toggle,
                                                cx,
                                            );
                                        },
                                    )),
                                )
                                .when_some(
                                    render_duplicate_thumbnail(app, &item.path, p),
                                    |el, thumb| el.child(thumb),
                                )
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
                                                .child(pill_badge(
                                                    if item.is_primary {
                                                        t(lang, "duplicates.primaryCopy")
                                                            .to_string()
                                                    } else {
                                                        t_fmt(
                                                            lang,
                                                            "duplicates.distanceLabel",
                                                            &[(
                                                                "dist",
                                                                item.distance_to_primary
                                                                    .to_string(),
                                                            )],
                                                        )
                                                    },
                                                    if item.is_primary {
                                                        BadgeTone::Blue
                                                    } else {
                                                        BadgeTone::Amber
                                                    },
                                                    p,
                                                ))
                                                .child(pill_badge(
                                                    format!(
                                                        "{} {}×{}",
                                                        item.format.to_uppercase(),
                                                        item.width,
                                                        item.height
                                                    ),
                                                    BadgeTone::Violet,
                                                    p,
                                                ))
                                                .child(pill_badge(
                                                    format_bytes(item.size_bytes),
                                                    BadgeTone::Neutral,
                                                    p,
                                                )),
                                        )
                                        .child(
                                            mono_path_text(&item.path, p)
                                                .text_color(p.text_primary),
                                        ),
                                ),
                        )
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    secondary_button(
                                        format!("perc-open-{g_idx}-{i_idx}"),
                                        t(lang, "common.openExplorer"),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_path_in_explorer(&p_open, cx);
                                        },
                                    )),
                                )
                                .child(
                                    subtle_button(
                                        format!("perc-insp-{g_idx}-{i_idx}"),
                                        t(lang, "common.inspectLive"),
                                        BadgeTone::Violet,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_inspector(p_insp.clone(), cx);
                                        },
                                    )),
                                )
                                .child(
                                    secondary_button(
                                        format!("perc-copy-{g_idx}-{i_idx}"),
                                        t(lang, "common.copyPath"),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.copy_text(p_copy.clone(), cx);
                                        },
                                    )),
                                ),
                        ),
                );
            }

            groups_col = groups_col.child(
                bento_card(p)
                    .child(card_header(
                        &format!("Similar Media Group {} ({total_items} items)", grp.group_id),
                        Some(&format!(
                            "Algorithm: {algo_label} · Max Hamming distance ≤ {} · Keep-at-least-1 enforced",
                            grp.max_distance
                        )),
                        Some(pill_badge(algo_label, BadgeTone::Violet, p)),
                        p,
                    ))
                    .child(rows),
            );
        }
        if app.perceptual_groups.len() > perc_limit {
            let remaining = app.perceptual_groups.len().saturating_sub(perc_limit);
            groups_col = groups_col.child(
                secondary_button(
                    "perc-show-more",
                    format!("Show more groups (+50, {remaining} remaining)"),
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.perceptual_visible_limit =
                        this.perceptual_visible_limit.saturating_add(50);
                    cx.notify();
                })),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(controls)
        .child(groups_col)
}

fn render_duplicate_folders_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let groups = &app.snapshot.duplicate_folders;

    let mut col = div().flex().flex_col().gap(px(12.0)).child(
        div()
            .text_size(p.text_xs_px())
            .text_color(p.text_muted)
            .child("Folders with identical Merkle BLAKE3 trees contain the exact same relative file paths and verified content hashes."),
    );

    if groups.is_empty() {
        col = col.child(
            bento_card(p).child(
                div()
                    .py(px(12.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(
                        "No identical duplicate folder trees detected in the latest storage audit.",
                    ),
            ),
        );
        return col;
    }

    for (g_idx, fg) in groups.iter().enumerate() {
        let short_merkle: String = fg.merkle_hash.chars().take(16).collect();
        let mut rows = div().flex().flex_col().gap(px(6.0));
        for (f_idx, dir_path) in fg.folders.iter().enumerate() {
            let p_insp = dir_path.clone();
            let p_open = dir_path.clone();
            let p_copy = dir_path.clone();
            rows = rows.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.0))
                            .child(pill_badge(
                                if f_idx == 0 {
                                    t(lang, "duplicates.primaryCopy")
                                } else {
                                    t(lang, "duplicates.matchingTree")
                                },
                                if f_idx == 0 {
                                    BadgeTone::Blue
                                } else {
                                    BadgeTone::Amber
                                },
                                p,
                            ))
                            .child(
                                mono_text(p)
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_color(p.text_primary)
                                    .child(dir_path.clone()),
                            ),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                secondary_button(
                                    format!("dfold-open-{g_idx}-{f_idx}"),
                                    t(lang, "common.openExplorer"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_path_in_explorer(&p_open, cx);
                                    },
                                )),
                            )
                            .child(
                                subtle_button(
                                    format!("dfold-insp-{g_idx}-{f_idx}"),
                                    t(lang, "common.inspectLive"),
                                    BadgeTone::Violet,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_inspector(p_insp.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                secondary_button(
                                    format!("dfold-copy-{g_idx}-{f_idx}"),
                                    t(lang, "common.copyPath"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.copy_text(p_copy.clone(), cx);
                                    },
                                )),
                            ),
                    ),
            );
        }

        col = col.child(
            bento_card(p)
                .child(card_header(
                    &format!(
                        "{} identical folders · {} files",
                        fg.folders.len(),
                        fg.file_count
                    ),
                    Some(&format!("Merkle BLAKE3: {short_merkle}…")),
                    Some(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(pill_badge(
                                format!("Each: {}", format_bytes(fg.total_bytes)),
                                BadgeTone::Blue,
                                p,
                            ))
                            .child(pill_badge(
                                format!("Save {}", format_bytes(fg.recoverable_bytes)),
                                BadgeTone::Coral,
                                p,
                            )),
                    ),
                    p,
                ))
                .child(rows),
        );
    }

    col
}

fn trigger_paranoia_verify(
    app: &mut AtlasDesktopApp,
    group_hash: String,
    paths: Vec<PathBuf>,
    cx: &mut Context<AtlasDesktopApp>,
) {
    if paths.len() < 2 {
        app.push_toast(
            ToastVariant::Warning,
            "Need at least two copies to run byte-for-byte proof.",
            cx,
        );
        return;
    }
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_executor()
            .spawn(
                async move { catch_unwind(AssertUnwindSafe(|| p5_verify_duplicate_bytes(&paths))) },
            )
            .await;
        let _ = this.update(cx, |app, cx| {
            let lang = app.lang;
            match res {
                Ok(Ok(report)) => {
                    let ok = report.all_identical;
                    core_p5().paranoia_results.insert(group_hash, report);
                    app.push_toast(
                        if ok {
                            ToastVariant::Success
                        } else {
                            ToastVariant::Error
                        },
                        t(
                            lang,
                            if ok {
                                "p5.paranoiaMatchToast"
                            } else {
                                "p5.paranoiaMismatchToast"
                            },
                        ),
                        cx,
                    );
                }
                Ok(Err(err)) => app.push_toast(ToastVariant::Error, err, cx),
                Err(_) => app.push_toast(
                    ToastVariant::Error,
                    "Unexpected panic during byte-for-byte verification.",
                    cx,
                ),
            }
            cx.notify();
        });
    })
    .detach();
}

fn trigger_hardlink_for_group(
    app: &mut AtlasDesktopApp,
    survivor: PathBuf,
    duplicates: Vec<PathBuf>,
    cx: &mut Context<AtlasDesktopApp>,
) {
    if duplicates.is_empty() {
        return;
    }
    let verify_bytes = core_p5().paranoia_verify_bytes;
    let data_dir = app.config.data_dir.clone();
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                catch_unwind(AssertUnwindSafe(|| {
                    p5_hardlink_dedup(&data_dir, &survivor, &duplicates, verify_bytes, false, true)
                }))
            })
            .await;
        let _ = this.update(cx, |app, cx| {
            let lang = app.lang;
            match res {
                Ok(Ok(report)) => {
                    let linked: Vec<String> = report
                        .items
                        .iter()
                        .filter(|it| it.status == "linked")
                        .map(|it| it.path.clone())
                        .collect();
                    if !linked.is_empty() {
                        let mut st = core_p5();
                        for p in linked {
                            if !st.last_hardlinked_paths.contains(&p) {
                                st.last_hardlinked_paths.push(p);
                            }
                        }
                    }
                    app.push_toast(
                        if report.linked_count > 0 {
                            ToastVariant::Success
                        } else {
                            ToastVariant::Warning
                        },
                        t_fmt(
                            lang,
                            "p5.hardlinkDoneToast",
                            &[
                                ("count", report.linked_count.to_string()),
                                ("size", format_bytes(report.saved_bytes)),
                            ],
                        ),
                        cx,
                    );
                }
                Ok(Err(err)) => app.push_toast(ToastVariant::Error, err, cx),
                Err(_) => app.push_toast(
                    ToastVariant::Error,
                    "Unexpected panic during hardlink deduplication.",
                    cx,
                ),
            }
            cx.notify();
        });
    })
    .detach();
}

fn trigger_hardlink_undo(
    app: &mut AtlasDesktopApp,
    paths: Vec<String>,
    cx: &mut Context<AtlasDesktopApp>,
) {
    let data_dir = app.config.data_dir.clone();
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                catch_unwind(AssertUnwindSafe(|| {
                    let mut unlinked = Vec::new();
                    let mut errors = Vec::new();
                    for p in paths {
                        match p5_hardlink_undo(&data_dir, &PathBuf::from(&p), true) {
                            Ok(r) if r.unlinked => unlinked.push(p),
                            Ok(r) => errors.push(r.message),
                            Err(e) => errors.push(e),
                        }
                    }
                    (unlinked, errors)
                }))
            })
            .await;
        let _ = this.update(cx, |app, cx| {
            let lang = app.lang;
            match res {
                Ok((unlinked, errors)) => {
                    let count = unlinked.len();
                    {
                        let mut st = core_p5();
                        st.last_hardlinked_paths.retain(|p| !unlinked.contains(p));
                    }
                    if !errors.is_empty() && count == 0 {
                        app.push_toast(ToastVariant::Error, errors.join(" · "), cx);
                    } else {
                        app.push_toast(
                            ToastVariant::Success,
                            t_fmt(
                                lang,
                                "p5.hardlinkUndoToast",
                                &[("count", count.to_string())],
                            ),
                            cx,
                        );
                    }
                }
                Err(_) => app.push_toast(
                    ToastVariant::Error,
                    "Unexpected panic during hardlink undo.",
                    cx,
                ),
            }
            cx.notify();
        });
    })
    .detach();
}

fn trigger_similar_audio_scan(cx: &mut Context<AtlasDesktopApp>) {
    {
        let mut st = core_p5();
        if st.audio_loading {
            return;
        }
        st.audio_loading = true;
        st.audio_error = None;
        st.selected_audio_paths.clear();
    }
    cx.notify();

    let roots: Vec<PathBuf> = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|profile| {
            ["Music", "Downloads", "Desktop"]
                .iter()
                .map(|sub| profile.join(sub))
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();

    cx.spawn(async move |this, cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                catch_unwind(AssertUnwindSafe(|| p5_scan_similar_audio(Some(&roots), 0)))
            })
            .await;
        let _ = this.update(cx, |_, cx| {
            let mut st = core_p5();
            st.audio_loading = false;
            match res {
                Ok(report) => {
                    st.audio_dup_report = Some(report);
                }
                Err(_) => {
                    st.audio_error = Some("Failed to scan audio libraries.".to_string());
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn render_similar_audio_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let st = core_p5();
    let loading = st.audio_loading;
    let error = st.audio_error.as_deref();
    let sel_paths: Vec<String> = st
        .selected_audio_paths
        .values()
        .flatten()
        .cloned()
        .collect();
    let sel_count = sel_paths.len();

    let controls = bento_card(p).child(card_header(
        t(lang, "p5.audioTitle"),
        Some(t(lang, "p5.audioSub")),
        Some(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(8.0))
                .when(sel_count > 0, |el| {
                    let paths_clone = sel_paths.clone();
                    el.child(
                        secondary_button("aud-clear", t(lang, "common.clear"), p).on_click(
                            cx.listener(|_, _, _, cx| {
                                core_p5().selected_audio_paths.clear();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        danger_button(
                            "aud-preview-rec",
                            t_fmt(
                                lang,
                                "common.previewRecycle",
                                &[("count", sel_count.to_string())],
                            ),
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_dry_run_preview(paths_clone.clone(), "Similar Audio", cx);
                        })),
                    )
                })
                .child(
                    primary_button(
                        "aud-scan-btn",
                        if loading {
                            t(lang, "p5.scanning")
                        } else {
                            t(lang, "p5.scanBtn")
                        },
                        p,
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        trigger_similar_audio_scan(cx);
                    })),
                ),
        ),
        p,
    ));

    let mut body = div().flex().flex_col().gap(px(12.0)).child(controls);
    if let Some(err) = error {
        body = body.child(
            bento_card(p).child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.danger_text)
                    .child(err.to_string()),
            ),
        );
    }

    match st.audio_dup_report.as_ref() {
        None => {
            body = body.child(
                bento_card(p).child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(t(lang, "p5.audioHint")),
                ),
            );
        }
        Some(rep) if rep.groups.is_empty() => {
            body = body.child(
                bento_card(p).child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(t_fmt(
                            lang,
                            "p5.audioEmpty",
                            &[("count", rep.scanned_files.to_string())],
                        )),
                ),
            );
        }
        Some(rep) => {
            body = body.child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_secondary)
                    .child(t_fmt(
                        lang,
                        "p5.audioSummary",
                        &[
                            ("groups", rep.groups.len().to_string()),
                            ("files", rep.scanned_files.to_string()),
                            ("size", format_bytes(rep.reclaimable_bytes)),
                        ],
                    )),
            );

            let audio_limit = app.audio_visible_limit.max(50);
            for (g_idx, grp) in rep.groups.iter().take(audio_limit).enumerate() {
                let total_items = grp.items.len();
                let mut rows = div().flex().flex_col().gap(px(8.0));
                for (i_idx, it) in grp.items.iter().enumerate() {
                    let is_sel = st
                        .selected_audio_paths
                        .get(&grp.group_id)
                        .is_some_and(|s| s.contains(&it.path));
                    let gid = grp.group_id.clone();
                    let p_toggle = it.path.clone();
                    let is_primary = it.is_primary;

                    rows = rows.child(
                        rtl_row(is_rtl)
                            .flex_wrap()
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
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_1()
                                    .min_w(px(220.0))
                                    .child(if is_primary {
                                        div().child(pill_badge(
                                            t(lang, "duplicates.recommendedKeep"),
                                            BadgeTone::Blue,
                                            p,
                                        ))
                                    } else {
                                        div().child(
                                            subtle_button(
                                                format!("aud-chk-{g_idx}-{i_idx}"),
                                                if is_sel {
                                                    t(lang, "duplicates.recycleCopy")
                                                } else {
                                                    t(lang, "duplicates.keepCopy")
                                                },
                                                if is_sel {
                                                    BadgeTone::Coral
                                                } else {
                                                    BadgeTone::Neutral
                                                },
                                                p,
                                            )
                                            .on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    let changed = toggle_audio_selection(
                                                        &mut core_p5(),
                                                        &gid,
                                                        total_items,
                                                        &p_toggle,
                                                        false,
                                                    );
                                                    if !changed {
                                                        this.push_toast(
                                                            ToastVariant::Warning,
                                                            "Keep-at-least-one guard: at least one audio copy must remain.",
                                                            cx,
                                                        );
                                                    }
                                                    cx.notify();
                                                },
                                            )),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .gap(px(2.0))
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
                                                            .child(ltr_isolate(
                                                                it.title
                                                                    .as_deref()
                                                                    .unwrap_or(&it.name),
                                                            )),
                                                    )
                                                    .child(pill_badge(
                                                        it.format.to_uppercase(),
                                                        BadgeTone::Neutral,
                                                        p,
                                                    ))
                                                    .child(
                                                        tabular_num(
                                                            format!("{}%", it.similarity_pct),
                                                            p,
                                                        )
                                                        .text_color(p.text_muted),
                                                    ),
                                            )
                                            .child(
                                                mono_path_text(truncate_str(&it.path, 86), p)
                                                    .text_color(p.text_muted),
                                            ),
                                    ),
                            )
                            .child(
                                rtl_row(false)
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap(px(10.0))
                                    .when_some(it.bitrate_kbps, |el, br| {
                                        el.child(
                                            tabular_num(format!("{br} kbps"), p)
                                                .text_color(p.text_muted),
                                        )
                                    })
                                    .when_some(it.duration_secs, |el, dur| {
                                        el.child(
                                            tabular_num(format!("{}s", dur.round() as u64), p)
                                                .text_color(p.text_muted),
                                        )
                                    })
                                    .child(
                                        tabular_num(format_bytes(it.size_bytes), p)
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(p.text_primary),
                                    ),
                            ),
                    );
                }

                body = body.child(
                    bento_card(p)
                        .child(card_header(
                            &grp.match_reason,
                            None,
                            Some(pill_badge(
                                ltr_isolate(format_bytes(grp.reclaimable_bytes)),
                                BadgeTone::Coral,
                                p,
                            )),
                            p,
                        ))
                        .child(rows),
                );
            }
            if rep.groups.len() > audio_limit {
                let remaining = rep.groups.len().saturating_sub(audio_limit);
                body = body.child(
                    secondary_button(
                        "aud-show-more",
                        format!("Show more audio groups (+50, {remaining} remaining)"),
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.audio_visible_limit = this.audio_visible_limit.saturating_add(50);
                        cx.notify();
                    })),
                );
            }
        }
    }

    body
}

pub(super) fn render_duplicates(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let visible_groups = sorted_visible_groups(app);
    let redundant_copies: usize = visible_groups
        .iter()
        .map(|g| g.copies.saturating_sub(1))
        .sum();
    let recoverable_bytes: u64 = visible_groups.iter().map(|g| g.recoverable_bytes).sum();
    let (exact_sel, _) = app.total_selected_duplicates();
    let perc_sel: usize = app
        .selected_perceptual_paths
        .values()
        .map(HashSet::len)
        .sum();
    let total_selected = exact_sel + perc_sel;
    let ignored_count = app.snapshot.settings.ignored_duplicate_groups.len();

    let kpi_row = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(static_kpi_tile(
            t(lang, "duplicates.kpiGroups"),
            visible_groups.len().to_string(),
            "Verified BLAKE3".to_string(),
            p.accent_text,
            p,
        ))
        .child(static_kpi_tile(
            t(lang, "duplicates.kpiCopies"),
            redundant_copies.to_string(),
            "Safe to prune".to_string(),
            p.violet,
            p,
        ))
        .child(static_kpi_tile(
            t(lang, "duplicates.kpiRecoverable"),
            format_bytes(recoverable_bytes),
            "Keep-at-least-1 active".to_string(),
            p.danger_text,
            p,
        ))
        .child(static_kpi_tile(
            t(lang, "duplicates.kpiSelected"),
            total_selected.to_string(),
            format!("{exact_sel} exact · {perc_sel} perceptual"),
            p.warning_text,
            p,
        ));

    let reassurance_banner = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(14.0))
        .bg(p.accent_soft)
        .border_1()
        .border_color(p.border_strong)
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.accent_text)
                .child(t(lang, "duplicates.recycleOnlyNotice")),
        )
        .when(ignored_count > 0, |el| {
            el.child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .child(pill_badge(
                        t_fmt(
                            lang,
                            "duplicates.ignoredCount",
                            &[("count", ignored_count.to_string())],
                        ),
                        BadgeTone::Neutral,
                        p,
                    ))
                    .child(
                        subtle_button(
                            "dup-manage-ignored",
                            t(lang, "duplicates.manageIgnored"),
                            BadgeTone::Blue,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.advanced_mode {
                                this.set_tab(NavTab::Settings, cx);
                            } else {
                                this.history_sub_tab = 2;
                                this.set_tab(NavTab::History, cx);
                            }
                        })),
                    ),
            )
        });

    let sub_tabs = tab_bar_container(is_rtl, p)
        .child(
            tab_pill(
                "dup-tab-exact",
                format!(
                    "{} ({})",
                    t(lang, "duplicates.tabExact"),
                    visible_groups.len()
                ),
                app.dup_sub_tab == 0,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dup_sub_tab = 0;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "dup-tab-perc",
                format!(
                    "{} ({})",
                    t(lang, "duplicates.tabPerceptual"),
                    app.perceptual_groups.len()
                ),
                app.dup_sub_tab == 1,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dup_sub_tab = 1;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "dup-tab-folders",
                format!(
                    "{} ({})",
                    t(lang, "duplicates.tabFolders"),
                    app.snapshot.duplicate_folders.len()
                ),
                app.dup_sub_tab == 2,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dup_sub_tab = 2;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "dup-tab-audio",
                format!(
                    "{} ({})",
                    t(lang, "p5.audioTab"),
                    core_p5()
                        .audio_dup_report
                        .as_ref()
                        .map(|r| r.groups.len())
                        .unwrap_or(0)
                ),
                app.dup_sub_tab == 3,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dup_sub_tab = 3;
                cx.notify();
            })),
        );

    let tab_body = match app.dup_sub_tab {
        1 => render_perceptual_tab(app, p, cx),
        2 => render_duplicate_folders_tab(app, p, cx),
        3 => render_similar_audio_tab(app, p, cx),
        _ => render_exact_duplicates_tab(app, &visible_groups, p, cx),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_freshness_bar(app, p))
        .child(kpi_row)
        .child(reassurance_banner)
        .child(sub_tabs)
        .child(tab_body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(
        path: &str,
        age_days: u64,
        keep: bool,
        w: Option<usize>,
        h: Option<usize>,
    ) -> DuplicateFileEntry {
        DuplicateFileEntry {
            name: path.rsplit('\\').next().unwrap_or(path).to_string(),
            path: path.to_string(),
            is_recommended_keep: keep,
            mtime: String::new(),
            age_days: Some(age_days),
            width: w,
            height: h,
        }
    }

    #[test]
    fn smart_presets_pick_deterministic_keeper_with_keep_one_invariant() {
        let f1 = sample_entry(
            r"C:\Photos\holiday_1920x1080.jpg",
            10,
            false,
            Some(1920),
            Some(1080),
        );
        let f2 = sample_entry(
            r"D:\Archive\Very\Long\Path\holiday.jpg",
            90,
            true,
            Some(3840),
            Some(2160),
        );
        let f3 = sample_entry(r"C:\Keep\h.jpg", 30, false, None, None);
        let refs = [&f1, &f2, &f3];

        assert_eq!(
            choose_keeper_index(&refs, SmartDupPreset::KeepNewest, ""),
            Some(0)
        );
        assert_eq!(
            choose_keeper_index(&refs, SmartDupPreset::KeepOldest, ""),
            Some(1)
        );
        assert_eq!(
            choose_keeper_index(&refs, SmartDupPreset::ShortestPath, ""),
            Some(2)
        );
        assert_eq!(
            choose_keeper_index(&refs, SmartDupPreset::HighestRes, ""),
            Some(1)
        );
        assert_eq!(
            choose_keeper_index(&refs, SmartDupPreset::PreferFolder, r"C:\Keep"),
            Some(2)
        );
    }

    #[test]
    fn dup_sort_cache_invalidates_when_ignored_set_changes_same_len_and_first() {
        let mk = |h: &str, bytes: u64| DuplicateGroupItem {
            hash: h.to_string(),
            copies: 2,
            file_size_bytes: bytes,
            recoverable_bytes: bytes,
            category: "Other".to_string(),
            files: vec![],
        };
        let groups = vec![mk("A", 300), mk("B", 200), mk("C", 100)];
        let ig1 = vec!["A".to_string(), "B".to_string()];
        let ig2 = vec!["A".to_string(), "C".to_string()];
        let r1 = sorted_visible_indices_cached(99, &groups, &ig1, "size", false);
        assert_eq!(r1, vec![2]); // only C visible
        let r2 = sorted_visible_indices_cached(99, &groups, &ig2, "size", false);
        assert_eq!(r2, vec![1]); // only B visible
    }

    #[test]
    fn live_duplicate_guard_blocks_selecting_last_remaining_live_copy() {
        let group = DuplicateGroupItem {
            hash: "abc123".to_string(),
            category: "Photos".to_string(),
            copies: 2,
            file_size_bytes: 2048,
            recoverable_bytes: 2048,
            files: vec![
                sample_entry(r"C:\Photos\only_live.jpg", 10, true, None, None),
                sample_entry(r"D:\Gone\missing.jpg", 20, false, None, None),
            ],
        };
        let mut live_status = HashMap::new();
        live_status.insert(r"C:\Photos\only_live.jpg".to_string(), true);
        live_status.insert(r"D:\Gone\missing.jpg".to_string(), false);

        let live_copies = live_duplicate_copy_count(&group, &live_status);
        assert_eq!(live_copies, 1);
        assert!(!can_select_duplicate_copy(live_copies, 0, false));
        // Deselecting an already-selected item remains allowed
        assert!(can_select_duplicate_copy(live_copies, 1, true));
    }
}
