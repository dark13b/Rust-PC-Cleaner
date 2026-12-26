use crate::arabic;
use crate::locales;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Supported UI languages matching `dashboard/src/i18n.ts` (`SUPPORTED_LANGUAGES`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    #[default]
    En,
    Ar,
    De,
    Es,
    Ja,
    Ko,
    Tr,
    Zh,
}

impl Lang {
    pub const ALL: [Lang; 8] = [
        Lang::En,
        Lang::Ar,
        Lang::De,
        Lang::Es,
        Lang::Ja,
        Lang::Ko,
        Lang::Tr,
        Lang::Zh,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ar => "ar",
            Self::De => "de",
            Self::Es => "es",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Tr => "tr",
            Self::Zh => "zh",
        }
    }

    /// Native display label shown in the language picker and Command Palette.
    pub fn label(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Ar => "العربية",
            Self::De => "Deutsch",
            Self::Es => "Español",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
            Self::Tr => "Türkçe",
            Self::Zh => "简体中文",
        }
    }

    /// Display label shaped for GPUI rendering (shapes Arabic into connected visual RTL forms).
    pub fn display_label(self) -> &'static str {
        if self == Self::Ar {
            static SHAPED_AR_LABEL: OnceLock<&'static str> = OnceLock::new();
            return SHAPED_AR_LABEL.get_or_init(|| {
                Box::leak(arabic::shape_for_gpui(Self::Ar.label(), true).into_boxed_str())
            });
        }
        self.label()
    }

    pub fn english_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Ar => "Arabic",
            Self::De => "German",
            Self::Es => "Spanish",
            Self::Ja => "Japanese",
            Self::Ko => "Korean",
            Self::Tr => "Turkish",
            Self::Zh => "Simplified Chinese",
        }
    }

    pub fn is_rtl(self) -> bool {
        matches!(self, Self::Ar)
    }

    pub fn from_code(code: &str) -> Self {
        match code.trim().to_ascii_lowercase().as_str() {
            "ar" => Self::Ar,
            "de" => Self::De,
            "es" => Self::Es,
            "ja" => Self::Ja,
            "ko" => Self::Ko,
            "tr" => Self::Tr,
            "zh" | "zh-cn" | "zh-hans" => Self::Zh,
            _ => Self::En,
        }
    }
}

fn build_map(
    entries: &'static [(&'static str, &'static str)],
) -> HashMap<&'static str, &'static str> {
    let mut map = HashMap::with_capacity(entries.len());
    for &(k, v) in entries {
        map.insert(k, v);
    }
    map
}

fn locale_map(lang: Lang) -> &'static HashMap<&'static str, &'static str> {
    static EN: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static AR: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static DE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static ES: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static JA: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static KO: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static TR: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static ZH: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

    match lang {
        Lang::En => EN.get_or_init(|| build_map(locales::en::STRINGS)),
        Lang::Ar => AR.get_or_init(|| build_map(locales::ar::STRINGS)),
        Lang::De => DE.get_or_init(|| build_map(locales::de::STRINGS)),
        Lang::Es => ES.get_or_init(|| build_map(locales::es::STRINGS)),
        Lang::Ja => JA.get_or_init(|| build_map(locales::ja::STRINGS)),
        Lang::Ko => KO.get_or_init(|| build_map(locales::ko::STRINGS)),
        Lang::Tr => TR.get_or_init(|| build_map(locales::tr::STRINGS)),
        Lang::Zh => ZH.get_or_init(|| build_map(locales::zh::STRINGS)),
    }
}

/// Returns the raw key-value slice for a given locale (used by localization parity tests).
#[allow(dead_code)]
pub fn locale_entries(lang: Lang) -> &'static [(&'static str, &'static str)] {
    match lang {
        Lang::En => locales::en::STRINGS,
        Lang::Ar => locales::ar::STRINGS,
        Lang::De => locales::de::STRINGS,
        Lang::Es => locales::es::STRINGS,
        Lang::Ja => locales::ja::STRINGS,
        Lang::Ko => locales::ko::STRINGS,
        Lang::Tr => locales::tr::STRINGS,
        Lang::Zh => locales::zh::STRINGS,
    }
}

/// Returns all canonical English keys defined in `locales::en::STRINGS`.
#[allow(dead_code)]
pub fn en_keys() -> Vec<&'static str> {
    locales::en::STRINGS.iter().map(|(k, _)| *k).collect()
}

fn shaped_ar_map() -> &'static HashMap<&'static str, &'static str> {
    static AR_SHAPED: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    AR_SHAPED.get_or_init(|| {
        let mut map = HashMap::with_capacity(locales::ar::STRINGS.len());
        for &(k, v) in locales::ar::STRINGS {
            let shaped: &'static str = Box::leak(arabic::shape_for_gpui(v, true).into_boxed_str());
            map.insert(k, shaped);
        }
        map
    })
}

/// Raw unshaped logical lookup used internally by `t_fmt` before placeholder substitution.
fn t_raw(lang: Lang, key: &'static str) -> &'static str {
    if lang != Lang::En {
        if let Some(&val) = locale_map(lang).get(key) {
            if !val.is_empty() {
                return val;
            }
        }
    }
    locale_map(Lang::En).get(key).copied().unwrap_or(key)
}

/// Translates `key` in `lang`, falling back cleanly to English and finally to `key` itself.
/// For Arabic (`Lang::Ar`), returns pre-shaped visual Presentation Forms-B for GPUI DirectWrite.
pub fn t(lang: Lang, key: &'static str) -> &'static str {
    if lang == Lang::Ar {
        if let Some(&val) = shaped_ar_map().get(key) {
            if !val.is_empty() {
                return val;
            }
        }
    }
    t_raw(lang, key)
}

/// Translates `key` and substitutes `{name}` placeholders cleanly without regex overhead,
/// then applies Arabic visual shaping when `lang == Lang::Ar`.
pub fn t_fmt(lang: Lang, key: &'static str, params: &[(&str, String)]) -> String {
    let mut out = t_raw(lang, key).to_string();
    for (k, v) in params {
        let placeholder = format!("{{{k}}}");
        out = out.replace(&placeholder, v);
    }
    if lang == Lang::Ar {
        arabic::shape_for_gpui(&out, true)
    } else {
        out
    }
}

// GPUI 0.2 on Windows paints glyphs in logical order. Shape just the static
// Arabic progress labels and keep each run of decimal digits in reading order.
pub(crate) fn progress_text(lang: Lang, key: &'static str, params: &[(&str, String)]) -> String {
    let text = t_fmt(lang, key, params);
    #[cfg(windows)]
    if lang == Lang::Ar {
        use arabic_reshaper::ArabicReshaper;
        use std::sync::OnceLock;
        use unicode_bidi::{BidiInfo, Level};
        static SHAPER: OnceLock<ArabicReshaper<'static>> = OnceLock::new();
        let shaped = SHAPER.get_or_init(ArabicReshaper::new).reshape(&text);
        let bidi = BidiInfo::new(&shaped, Some(Level::rtl()));
        if let Some(line) = bidi.paragraphs.first() {
            return bidi.reorder_line(line, line.range.clone()).into_owned();
        }
    }
    text
}

#[cfg(all(test, windows))]
#[test]
fn progress_keeps_digits_in_order_inside_arabic_labels() {
    let counts = [
        ("done", "709".into()),
        ("total", "1144".into()),
        ("left", "435".into()),
    ];
    let label = progress_text(Lang::Ar, "modal.progressCount", &counts);
    assert!(label.starts_with("435"));
    assert!(label.contains("1144") && label.contains("709"));
    assert_eq!(
        progress_text(Lang::En, "modal.progressCount", &counts),
        t_fmt(Lang::En, "modal.progressCount", &counts)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_rtl_and_codes_match_spec() {
        assert!(Lang::Ar.is_rtl());
        for lang in Lang::ALL {
            if lang != Lang::Ar {
                assert!(!lang.is_rtl(), "{lang:?} must be LTR");
            }
            assert_eq!(Lang::from_code(lang.code()), lang);
        }
        assert_eq!(Lang::from_code("unknown"), Lang::En);
    }

    #[test]
    fn t_resolves_english_and_formats_placeholders() {
        assert_eq!(t(Lang::En, "nav.command"), "Command Center");
        assert_eq!(
            t_fmt(Lang::En, "common.items", &[("count", "4".to_string())]),
            "4 item(s)"
        );
    }
}
