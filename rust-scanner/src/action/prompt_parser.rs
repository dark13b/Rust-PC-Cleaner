const MAX_SAFE_THRESHOLD_BYTES: f64 = 1_125_899_906_842_624.0; // 1 PB upper bound to prevent overflow

#[derive(Clone, Copy, Debug, PartialEq)]
enum SizeUnit {
    Kb,
    Mb,
    Gb,
    Tb,
}

impl SizeUnit {
    fn to_bytes_multiplier(self) -> f64 {
        match self {
            SizeUnit::Kb => 1024.0,
            SizeUnit::Mb => 1_048_576.0,
            SizeUnit::Gb => 1_073_741_824.0,
            SizeUnit::Tb => 1_099_511_627_776.0,
        }
    }

    fn to_mb_multiplier(self) -> f64 {
        match self {
            SizeUnit::Kb => 1.0 / 1024.0,
            SizeUnit::Mb => 1.0,
            SizeUnit::Gb => 1024.0,
            SizeUnit::Tb => 1_048_576.0,
        }
    }
}

fn match_unit_suffix(token: &str) -> Option<(&str, SizeUnit)> {
    // Check longest suffixes first so "تيرابايت" matches before "تيرا", etc.
    const SUFFIXES: &[(&str, SizeUnit)] = &[
        ("تيرابايت", SizeUnit::Tb),
        ("جيجابايت", SizeUnit::Gb),
        ("غيغابايت", SizeUnit::Gb),
        ("ميجابايت", SizeUnit::Mb),
        ("ميغابايت", SizeUnit::Mb),
        ("كيلوبايت", SizeUnit::Kb),
        ("تيرا", SizeUnit::Tb),
        ("جيجا", SizeUnit::Gb),
        ("غيغا", SizeUnit::Gb),
        ("ميجا", SizeUnit::Mb),
        ("ميغا", SizeUnit::Mb),
        ("كيلو", SizeUnit::Kb),
        ("tib", SizeUnit::Tb),
        ("gib", SizeUnit::Gb),
        ("mib", SizeUnit::Mb),
        ("kib", SizeUnit::Kb),
        ("tb", SizeUnit::Tb),
        ("gb", SizeUnit::Gb),
        ("mb", SizeUnit::Mb),
        ("kb", SizeUnit::Kb),
    ];
    for (suf, unit) in SUFFIXES {
        if let Some(num_part) = token.strip_suffix(suf) {
            if !num_part.is_empty() {
                return Some((num_part, *unit));
            }
        }
    }
    None
}

fn match_standalone_unit(token: &str) -> Option<SizeUnit> {
    let clean = token.trim_matches(|c: char| !c.is_alphanumeric());
    match clean {
        "kb" | "kib" | "كيلو" | "كيلوبايت" => Some(SizeUnit::Kb),
        "mb" | "mib" | "ميجا" | "ميغا" | "ميجابايت" | "ميغابايت" => {
            Some(SizeUnit::Mb)
        }
        "gb" | "gib" | "جيجا" | "غيغا" | "جيجابايت" | "غيغابايت" => {
            Some(SizeUnit::Gb)
        }
        "tb" | "tib" | "تيرا" | "تيرابايت" => Some(SizeUnit::Tb),
        _ => None,
    }
}

fn safe_size_to_mb(value: f64, unit: SizeUnit) -> Option<f64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let bytes = value * unit.to_bytes_multiplier();
    if !bytes.is_finite() || bytes > MAX_SAFE_THRESHOLD_BYTES {
        return None;
    }
    let mb = value * unit.to_mb_multiplier();
    if mb.is_finite() {
        Some(mb)
    } else {
        None
    }
}

/// Extracts a size threshold in bytes from English or Arabic prompts (KB, MB, GB, TB).
/// Returns `None` on overflow, negative values, or when no size threshold is present.
pub fn extract_size_threshold_bytes(prompt: &str) -> Option<u64> {
    let mb = extract_mb_threshold(prompt)?;
    let bytes = mb * 1_048_576.0;
    if !bytes.is_finite() || bytes < 0.0 || bytes > (u64::MAX as f64) {
        return None;
    }
    Some(bytes.round() as u64)
}

pub fn extract_mb_threshold(prompt: &str) -> Option<f64> {
    // Matches numbers like "512kb", "512 KB", "100mb", "0.5 GB", "1.5 TB",
    // "500 كيلوبايت", "50 ميجا", "2 جيجابايت", "1.5 تيرابايت"
    let prompt_lower = prompt.to_lowercase();
    let tokens: Vec<&str> = prompt_lower.split_whitespace().collect();
    for (i, tok) in tokens.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '.');
        if clean.is_empty() {
            continue;
        }
        if let Some((num_part, unit)) = match_unit_suffix(clean) {
            if let Ok(v) = num_part.parse::<f64>() {
                if let Some(mb) = safe_size_to_mb(v, unit) {
                    return Some(mb);
                }
            }
        } else if let Ok(v) = clean.parse::<f64>() {
            if let Some(next) = tokens.get(i + 1) {
                if let Some(unit) = match_standalone_unit(next) {
                    if let Some(mb) = safe_size_to_mb(v, unit) {
                        return Some(mb);
                    }
                }
            }
        }
    }
    None
}

/// Extracts an age threshold in days from prompts such as `> 90d`, `> 1y`,
/// `older than 30 days`, `أقدم من 90 يوم`, `6 months`, etc.
pub fn extract_age_days_threshold(prompt: &str) -> Option<u64> {
    let pl = prompt.to_lowercase();
    let tokens: Vec<&str> = pl.split_whitespace().collect();

    fn parse_age_multiplier(unit: &str) -> Option<u64> {
        let u = unit.trim_matches(|c: char| !c.is_alphanumeric());
        match u {
            "d" | "day" | "days" | "يوم" | "أيام" | "ايام" | "يوما" | "tag" | "tage" | "tagen"
            | "día" | "días" | "dia" | "dias" | "天" | "gün" | "gun" | "日" | "일" => Some(1),
            "w" | "wk" | "wks" | "week" | "weeks" | "أسبوع" | "اسبوع" | "أسابيع" | "اسابيع"
            | "woche" | "wochen" | "semana" | "semanas" | "周" | "hafta" | "週間" | "주" => {
                Some(7)
            }
            "mo" | "mos" | "month" | "months" | "شهر" | "أشهر" | "اشهر" | "شهور" | "monat"
            | "monate" | "monaten" | "mes" | "meses" | "个月" | "ay" | "ヶ月" | "개월" => {
                Some(30)
            }
            "y" | "yr" | "yrs" | "year" | "years" | "سنة" | "سنه" | "سنوات" | "عام" | "أعوام"
            | "اعوام" | "jahr" | "jahre" | "jahren" | "año" | "años" | "ano" | "anos" | "年"
            | "yıl" | "yil" | "년" => Some(365),
            _ => None,
        }
    }

    const ATTACHED_SUFFIXES: &[(&str, u64)] = &[
        ("months", 30),
        ("month", 30),
        ("weeks", 7),
        ("week", 7),
        ("years", 365),
        ("year", 365),
        ("days", 1),
        ("day", 1),
        ("mos", 30),
        ("mo", 30),
        ("yrs", 365),
        ("yr", 365),
        ("wks", 7),
        ("wk", 7),
        ("يوم", 1),
        ("أيام", 1),
        ("ايام", 1),
        ("شهر", 30),
        ("أشهر", 30),
        ("سنة", 365),
        ("سنوات", 365),
        ("个月", 30),
        ("天", 1),
        ("年", 365),
        ("日", 1),
        ("일", 1),
        ("년", 365),
        ("d", 1),
        ("w", 7),
        ("y", 365),
    ];

    for (i, tok) in tokens.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| !c.is_alphanumeric());
        if clean.is_empty() {
            continue;
        }
        // Check attached form like "90d", "1y", "30days", "90يوم"
        for (suf, mult) in ATTACHED_SUFFIXES {
            if let Some(num_part) = clean.strip_suffix(suf) {
                if !num_part.is_empty() && num_part.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(v) = num_part.parse::<u64>() {
                        if v > 0 {
                            return v.checked_mul(*mult);
                        }
                    }
                }
            }
        }
        // Check separated form like "30 days", "90 يوم", "1 year"
        if clean.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(v) = clean.parse::<u64>() {
                if v > 0 {
                    if let Some(next) = tokens.get(i + 1) {
                        if let Some(mult) = parse_age_multiplier(next) {
                            return v.checked_mul(mult);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Extracts extension filters from prompts like `*.log`, `*.zip`, `*.tmp`, `.log`, `.mp4`.
/// Returns normalized lowercase extensions with leading dot (e.g. `[".log", ".zip"]`).
pub fn extract_extension_filters(prompt: &str) -> Vec<String> {
    let mut exts: Vec<String> = Vec::new();
    for raw_tok in prompt.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'')
    }) {
        let tok = raw_tok.trim();
        let candidate = tok.strip_prefix("*.").or_else(|| tok.strip_prefix('.'));
        if let Some(raw_ext) = candidate {
            let ext_clean = raw_ext.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
            if !ext_clean.is_empty()
                && ext_clean.len() <= 12
                && ext_clean
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_alphabetic())
                    .unwrap_or(false)
                && ext_clean.chars().all(|c| c.is_ascii_alphanumeric())
            {
                let norm = format!(".{}", ext_clean.to_lowercase());
                if !exts.contains(&norm) {
                    exts.push(norm);
                }
            }
        }
    }
    exts
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

pub fn prompt_wants_mutation(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            // English
            "delete",
            "clean",
            "remove",
            "recycle",
            "prune",
            "clear",
            "purge",
            "erase",
            "wipe",
            // Arabic
            "حذف",
            "احذف",
            "نظف",
            "تنظيف",
            "امسح",
            "مسح",
            "ازل",
            "إزالة",
            "ازالة",
            "تطهير",
            // German
            "löschen",
            "loeschen",
            "bereinigen",
            "entfernen",
            "aufräumen",
            "aufraeumen",
            "leeren",
            // Spanish
            "eliminar",
            "limpiar",
            "borrar",
            "quitar",
            "vaciar",
            "depurar",
            // Chinese
            "删除",
            "清理",
            "清除",
            "移除",
            "删掉",
            "清空",
            // Turkish
            "sil",
            "temizle",
            "kaldır",
            "kaldir",
            "temizlik",
            "boşalt",
            // Japanese
            "削除",
            "クリーン",
            "消去",
            "整理",
            "片付け",
            "掃除",
            // Korean
            "삭제",
            "정리",
            "제거",
            "청소",
            "비우기",
            "지우기",
        ],
    )
}

pub fn prompt_mentions_duplicates(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "duplicate",
            "dup",
            "مكرر",
            "المكررة",
            "duplikat",
            "doppelt",
            "duplicado",
            "重复",
            "yinelenen",
            "kopya",
            "重複",
            "중복",
        ],
    )
}

pub fn prompt_mentions_cache(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "cache",
            "كاش",
            "ذاكرة مؤقتة",
            "zwischenspeicher",
            "caché",
            "缓存",
            "önbellek",
            "onbellek",
            "キャッシュ",
            "캐시",
        ],
    )
}

pub fn prompt_mentions_temp(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "temp",
            "tmp",
            "dump",
            "مؤقت",
            "مؤقتة",
            "temporär",
            "temporario",
            "temporal",
            "临时",
            "geçici",
            "gecici",
            "一時",
            "임시",
        ],
    )
}

pub fn prompt_mentions_downloads(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "download",
            "تنزيل",
            "التنزيلات",
            "descarga",
            "下载",
            "indirilen",
            "ダウンロード",
            "다운로드",
        ],
    )
}

pub fn prompt_mentions_worktrees(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "worktree",
            "شجرة عمل",
            "أشجار العمل",
            "arbeitsbaum",
            "árbol de trabajo",
            "工作树",
            "çalışma ağacı",
            "ワークツリー",
            "워크트리",
        ],
    )
}

pub fn prompt_mentions_branches(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "branch",
            "branches",
            "merged",
            "فرع",
            "فروع",
            "مدمج",
            "zweig",
            "zweige",
            "rama",
            "ramas",
            "分支",
            "dal",
            "dallar",
            "ブランチ",
            "브랜치",
        ],
    )
}

pub(super) fn prompt_mentions_video(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "video",
            "فيديو",
            "vídeo",
            "视频",
            "ビデオ",
            "동영상",
            "비디오",
        ],
    )
}

pub(super) fn prompt_mentions_image(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "image",
            "photo",
            "صور",
            "صورة",
            "bild",
            "imagen",
            "图片",
            "图像",
            "resim",
            "görsel",
            "画像",
            "이미지",
            "사진",
        ],
    )
}

pub(super) fn prompt_mentions_ai_models(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "ai",
            "model",
            "hugging",
            "ollama",
            "نموذج",
            "نماذج",
            "ذكاء",
            "modell",
            "modelo",
            "模型",
            "モデル",
            "모델",
        ],
    )
}
