const MAX_THRESHOLD_BYTES: u64 = 1 << 50;
const MAX_AGE_DAYS: u64 = 36_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SizeUnit {
    Kb,
    Mb,
    Gb,
    Tb,
}

impl SizeUnit {
    fn multiplier(self) -> u64 {
        match self {
            Self::Kb => 1 << 10,
            Self::Mb => 1 << 20,
            Self::Gb => 1 << 30,
            Self::Tb => 1 << 40,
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

fn parse_age_multiplier(unit: &str) -> Option<u64> {
    let u = unit.trim_matches(|c: char| !c.is_alphanumeric());
    match u {
        "d" | "day" | "days" | "يوم" | "أيام" | "ايام" | "يوما" | "tag" | "tage" | "tagen"
        | "día" | "días" | "dia" | "dias" | "天" | "gün" | "gun" | "日" | "일" => Some(1),
        "w" | "wk" | "wks" | "week" | "weeks" | "أسبوع" | "اسبوع" | "أسابيع" | "اسابيع"
        | "woche" | "wochen" | "semana" | "semanas" | "周" | "hafta" | "週間" | "주" => Some(7),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Comparison {
    Greater,
    AtLeast,
    Less,
    AtMost,
}

impl Comparison {
    pub(super) fn matches(self, actual: u64, threshold: u64) -> bool {
        match self {
            Self::Greater => actual > threshold,
            Self::AtLeast => actual >= threshold,
            Self::Less => actual < threshold,
            Self::AtMost => actual <= threshold,
        }
    }

    pub(super) fn operator(self) -> &'static str {
        match self {
            Self::Greater => ">",
            Self::AtLeast => ">=",
            Self::Less => "<",
            Self::AtMost => "<=",
        }
    }
}

pub(super) type Threshold = Option<(Comparison, u64)>;

fn clean_token(token: &str) -> &str {
    token
        .trim_matches(|ch: char| {
            matches!(
                ch,
                ',' | '،' | ';' | ':' | '(' | ')' | '[' | ']' | '!' | '?'
            )
        })
        .trim_end_matches('.')
}

fn comparison(before: &str) -> Comparison {
    use Comparison::*;
    let ends = |suffixes: &[&str]| {
        suffixes.iter().any(|suffix| {
            before == *suffix
                || before
                    .strip_suffix(suffix)
                    .is_some_and(|prefix| prefix.ends_with(' '))
        })
    };
    if ends(&["<=", "at most", "no more than", "no older than"]) {
        AtMost
    } else if ends(&[">=", "at least", "no less than"]) {
        AtLeast
    } else if ends(&[
        "<",
        "under",
        "below",
        "smaller than",
        "less than",
        "younger than",
        "newer than",
        "أصغر من",
        "اقل من",
        "أقل من",
        "أحدث من",
    ]) {
        Less
    } else if ends(&[
        ">",
        "over",
        "above",
        "larger than",
        "greater than",
        "more than",
        "older than",
        "أكبر من",
        "اكثر من",
        "أكثر من",
        "أقدم من",
        "فوق",
    ]) {
        Greater
    } else {
        AtLeast
    }
}

fn normalized_tokens(prompt: &str) -> String {
    let mut text = String::new();
    let mut chars = prompt.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '>' | '<' => {
                text.push(' ');
                text.push(ch);
                if chars.peek() == Some(&'=') {
                    text.push(chars.next().unwrap());
                }
                text.push(' ');
            }
            '٠'..='٩' => text.push(char::from(b'0' + (ch as u32 - '٠' as u32) as u8)),
            '۰'..='۹' => text.push(char::from(b'0' + (ch as u32 - '۰' as u32) as u8)),
            '٫' => text.push('.'),
            _ => text.extend(ch.to_lowercase()),
        }
    }
    text
}

fn magnitude(text: &str, unit: u64, allow_decimal: bool) -> Option<u64> {
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || !whole.bytes().all(|ch| ch.is_ascii_digit())
        || !frac.bytes().all(|ch| ch.is_ascii_digit())
        || (!allow_decimal && text.contains('.'))
        || frac.len() > 12
    {
        return None;
    }
    let whole = whole.parse::<u64>().ok()?.checked_mul(unit)?;
    if frac.is_empty() {
        return Some(whole);
    }
    let numerator = frac.parse::<u128>().ok()?.checked_mul(u128::from(unit))?;
    whole.checked_add(u64::try_from(numerator / 10_u128.pow(frac.len() as u32)).ok()?)
}

pub(super) fn parse_thresholds(prompt: &str) -> Result<(Threshold, Threshold), String> {
    let text = normalized_tokens(prompt);
    let tokens: Vec<_> = text.split_whitespace().map(clean_token).collect();
    let mut size = None;
    let mut age = None;
    let mut found_numeric_filter = false;
    for (index, token) in tokens.iter().enumerate() {
        if !token.starts_with(|ch: char| ch.is_ascii_digit() || matches!(ch, '+' | '-' | '.' | '−'))
            || !token.contains(|ch: char| ch.is_ascii_digit())
        {
            continue;
        }
        let before = tokens[..index].join(" ");
        let operator = comparison(&before);
        let next = tokens.get(index + 1).copied().unwrap_or("");
        let attached_size = match_unit_suffix(token);
        let attached_age = ATTACHED_SUFFIXES.iter().find_map(|(suffix, days)| {
            let number = token.strip_suffix(suffix)?;
            number
                .ends_with(|ch: char| ch.is_ascii_digit())
                .then_some((number, *days))
        });
        let separated = token.ends_with(|ch: char| ch.is_ascii_digit());
        let matched_size = attached_size.or_else(|| {
            separated
                .then(|| match_standalone_unit(next).map(|unit| (*token, unit)))
                .flatten()
        });
        let matched_age = attached_age.or_else(|| {
            separated
                .then(|| parse_age_multiplier(next).map(|days| (*token, days)))
                .flatten()
        });
        if let Some((number, unit)) = matched_size {
            if size.is_some() {
                return Err("Use a single size threshold".to_string());
            }
            let bytes = magnitude(number, unit.multiplier(), true)
                .filter(|bytes| *bytes <= MAX_THRESHOLD_BYTES)
                .ok_or("Invalid or out-of-range size threshold")?;
            size = Some((operator, bytes));
            found_numeric_filter = true;
        } else if let Some((number, days)) = matched_age {
            if age.is_some() {
                return Err("Use a single age threshold".to_string());
            }
            let days = magnitude(number, days, false)
                .filter(|days| *days <= MAX_AGE_DAYS)
                .ok_or("Invalid or out-of-range age threshold")?;
            age = Some((operator, days));
            found_numeric_filter = true;
        } else if operator != Comparison::AtLeast
            || before.ends_with("at least")
            || before.ends_with(">=")
        {
            return Err("A size or age comparison needs a supported unit".to_string());
        }
    }
    if found_numeric_filter
        && tokens.iter().any(|token| {
            matches!(
                *token,
                "not"
                    | "don't"
                    | "dont"
                    | "doesn't"
                    | "doesnt"
                    | "never"
                    | "without"
                    | "exclude"
                    | "keep"
                    | "skip"
                    | "except"
                    | "or"
                    | "between"
                    | "إلا"
                    | "ليس"
                    | "لا"
                    | "أو"
                    | "بين"
            )
        })
    {
        return Err(
            "Use explicit size and age comparisons without negation, alternatives, or ranges"
                .to_string(),
        );
    }
    if !found_numeric_filter
        && (comparison(&tokens.join(" ")) != Comparison::AtLeast
            || tokens
                .iter()
                .any(|token| matches!(*token, ">" | "<" | ">=" | "<=")))
    {
        return Err("A size or age comparison needs a number and supported unit".to_string());
    }
    Ok((size, age))
}

pub fn extract_size_threshold_bytes(prompt: &str) -> Option<u64> {
    parse_thresholds(prompt).ok()?.0.map(|(_, bytes)| bytes)
}

pub fn extract_mb_threshold(prompt: &str) -> Option<f64> {
    extract_size_threshold_bytes(prompt).map(|bytes| bytes as f64 / 1_048_576.0)
}

pub fn extract_age_days_threshold(prompt: &str) -> Option<u64> {
    parse_thresholds(prompt).ok()?.1.map(|(_, days)| days)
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

fn is_latin_or_ascii_word(s: &str) -> bool {
    s.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                'ä' | 'ö'
                    | 'ü'
                    | 'ß'
                    | 'é'
                    | 'í'
                    | 'á'
                    | 'ó'
                    | 'ú'
                    | 'ı'
                    | 'ş'
                    | 'ç'
                    | 'ğ'
                    | ' '
                    | '-'
                    | '\''
            )
    })
}

/// Checks whether `needle` appears in `haystack` respecting word boundaries for Latin/ASCII
/// tokens (preventing `"ai"` matching `"daily"`/`"email"`/`"main"` or `"sil"` matching `"silent"`).
/// When `exact_end` is true, requires both leading and trailing word boundaries; otherwise requires
/// a leading word boundary so inflected stems (`"duplikat"` -> `"duplikate"`, `"temporal"` -> `"temporales"`) still match.
fn contains_word_aware(haystack: &str, needle: &str, exact_end: bool) -> bool {
    if !is_latin_or_ascii_word(needle) {
        return haystack.contains(needle);
    }
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let end = idx + needle.len();
        let before_ok = haystack[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = !exact_end
            || haystack[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = idx + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn contains_any_word(haystack: &str, exact: &[&str], stems: &[&str]) -> bool {
    exact.iter().any(|n| contains_word_aware(haystack, n, true))
        || stems
            .iter()
            .any(|n| contains_word_aware(haystack, n, false))
}

fn prompt_has_negation(pl: &str) -> bool {
    contains_any_word(
        pl,
        &[
            "don't",
            "dont",
            "do not",
            "doesn't",
            "doesnt",
            "never",
            "not",
            "without",
            "exclude",
            "keep",
            "skip",
            "no delete",
            "no clean",
        ],
        &["لا تحذف", "لا تمسح", "لا تنظف", "لا تزيل"],
    )
}

pub fn prompt_wants_mutation(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    if prompt_has_negation(&pl) {
        return false;
    }
    contains_any_word(
        &pl,
        &[
            // Short exact words (must not match substrings like "silent", "silver")
            "sil",
        ],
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
    contains_any_word(
        &pl,
        &["dup", "dups"],
        &[
            "duplicate",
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
    contains_any_word(
        &pl,
        &[],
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
    contains_any_word(
        &pl,
        &["temp", "temps", "temporary", "tmp", "dump", "dumps"],
        &[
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
    contains_any_word(
        &pl,
        &[],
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
    contains_any_word(
        &pl,
        &[],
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
    contains_any_word(
        &pl,
        &["dal", "dallar"],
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
            "ブランチ",
            "브랜치",
        ],
    )
}

pub(super) fn prompt_mentions_video(pl: &str) -> bool {
    contains_any_word(
        pl,
        &[],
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
    contains_any_word(
        pl,
        &[],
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
    contains_any_word(
        pl,
        &["ai"],
        &[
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

#[cfg(test)]
mod strict_filter_tests {
    use super::*;

    #[test]
    fn strict_size_and_age_boundaries() {
        for prompt in ["smaller than 130 MB", "أصغر من ١٣٠ ميجا"] {
            let (Some((op, limit)), None) = parse_thresholds(prompt).unwrap() else {
                panic!("{prompt}")
            };
            assert_eq!(op, Comparison::Less);
            for mb in [120, 130, 150, 180, 200] {
                assert_eq!(op.matches(mb * 1_048_576, limit), mb == 120);
            }
        }
        let (size, age) = parse_thresholds("at least 2 MB and older than 30 days").unwrap();
        assert_eq!(size, Some((Comparison::AtLeast, 2_097_152)));
        assert_eq!(age, Some((Comparison::Greater, 30)));
        for bad in [
            "larger than -5 MB",
            "> 999999999999999 TB",
            "older than −5 days",
            "larger than 10 XB",
            "larger than",
            "not larger than 1 MB",
            "over 1 MB or under 2 MB",
        ] {
            assert!(parse_thresholds(bad).is_err(), "{bad}");
        }
    }
}
