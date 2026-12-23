//! Pure-Rust Arabic contextual shaper and visual BiDi reorderer for GPUI 0.2.2 on Windows.
//!
//! Upstream `gpui 0.2.2`'s Windows DirectWrite `DrawGlyphRun` callback ignores
//! `DWRITE_GLYPH_RUN::bidiLevel` and lays out RTL glyph indices strictly left-to-right,
//! causing Arabic words to appear reversed (e.g. `العربية` -> `ةيبرعلا`).
//!
//! This module shapes Arabic letters into standard Unicode Arabic Presentation Forms-B
//! (`U+FE70..U+FEFF`, including mandatory Lam-Alef ligatures), reorders runs into visual
//! left-to-right order while preserving embedded LTR runs (Latin text, numbers, paths,
//! and `\u{2066}...\u{2069}` isolates), and wraps the result in `U+202D` (LRO) ... `U+202C`
//! (PDF) so DirectWrite sets `bidiLevel = 0` and GPUI renders the exact visual sequence.

const LRO: char = '\u{202D}';
const PDF: char = '\u{202C}';
const LRI: char = '\u{2066}';
const PDI: char = '\u{2069}';

#[derive(Clone, Copy)]
struct Forms {
    isolated: char,
    final_form: char,
    initial: Option<char>,
    medial: Option<char>,
}

impl Forms {
    #[inline]
    fn joins_next(self) -> bool {
        self.initial.is_some()
    }
}

#[inline]
fn is_arabic_diacritic(c: char) -> bool {
    matches!(c, '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06ED}')
}

#[inline]
pub fn contains_arabic(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{08A0}'..='\u{08FF}'))
}

#[inline]
fn is_arabic_presentation_form(c: char) -> bool {
    matches!(c, '\u{FE70}'..='\u{FEFF}' | '\u{FB50}'..='\u{FDFF}')
}

fn arabic_forms(c: char) -> Option<Forms> {
    let f = match c {
        // Non-joining Hamza
        '\u{0621}' => Forms {
            isolated: '\u{FE80}',
            final_form: '\u{FE80}',
            initial: None,
            medial: None,
        },
        // Right-joining letters (connect to previous, never to next)
        '\u{0622}' => Forms {
            isolated: '\u{FE81}',
            final_form: '\u{FE82}',
            initial: None,
            medial: None,
        }, // آ
        '\u{0623}' => Forms {
            isolated: '\u{FE83}',
            final_form: '\u{FE84}',
            initial: None,
            medial: None,
        }, // أ
        '\u{0624}' => Forms {
            isolated: '\u{FE85}',
            final_form: '\u{FE86}',
            initial: None,
            medial: None,
        }, // ؤ
        '\u{0625}' => Forms {
            isolated: '\u{FE87}',
            final_form: '\u{FE88}',
            initial: None,
            medial: None,
        }, // إ
        '\u{0627}' => Forms {
            isolated: '\u{FE8D}',
            final_form: '\u{FE8E}',
            initial: None,
            medial: None,
        }, // ا
        '\u{0629}' => Forms {
            isolated: '\u{FE93}',
            final_form: '\u{FE94}',
            initial: None,
            medial: None,
        }, // ة
        '\u{062F}' => Forms {
            isolated: '\u{FEA9}',
            final_form: '\u{FEAA}',
            initial: None,
            medial: None,
        }, // د
        '\u{0630}' => Forms {
            isolated: '\u{FEAB}',
            final_form: '\u{FEAC}',
            initial: None,
            medial: None,
        }, // ذ
        '\u{0631}' => Forms {
            isolated: '\u{FEAD}',
            final_form: '\u{FEAE}',
            initial: None,
            medial: None,
        }, // ر
        '\u{0632}' => Forms {
            isolated: '\u{FEAF}',
            final_form: '\u{FEB0}',
            initial: None,
            medial: None,
        }, // ز
        '\u{0648}' => Forms {
            isolated: '\u{FEED}',
            final_form: '\u{FEEE}',
            initial: None,
            medial: None,
        }, // و
        '\u{0649}' => Forms {
            isolated: '\u{FEEF}',
            final_form: '\u{FEF0}',
            initial: None,
            medial: None,
        }, // ى
        // Dual-joining letters (connect to both previous and next)
        '\u{0626}' => Forms {
            isolated: '\u{FE89}',
            final_form: '\u{FE8A}',
            initial: Some('\u{FE8B}'),
            medial: Some('\u{FE8C}'),
        }, // ئ
        '\u{0628}' => Forms {
            isolated: '\u{FE8F}',
            final_form: '\u{FE90}',
            initial: Some('\u{FE91}'),
            medial: Some('\u{FE92}'),
        }, // ب
        '\u{062A}' => Forms {
            isolated: '\u{FE95}',
            final_form: '\u{FE96}',
            initial: Some('\u{FE97}'),
            medial: Some('\u{FE98}'),
        }, // ت
        '\u{062B}' => Forms {
            isolated: '\u{FE99}',
            final_form: '\u{FE9A}',
            initial: Some('\u{FE9B}'),
            medial: Some('\u{FE9C}'),
        }, // ث
        '\u{062C}' => Forms {
            isolated: '\u{FE9D}',
            final_form: '\u{FE9E}',
            initial: Some('\u{FE9F}'),
            medial: Some('\u{FEA0}'),
        }, // ج
        '\u{062D}' => Forms {
            isolated: '\u{FEA1}',
            final_form: '\u{FEA2}',
            initial: Some('\u{FEA3}'),
            medial: Some('\u{FEA4}'),
        }, // ح
        '\u{062E}' => Forms {
            isolated: '\u{FEA5}',
            final_form: '\u{FEA6}',
            initial: Some('\u{FEA7}'),
            medial: Some('\u{FEA8}'),
        }, // خ
        '\u{0633}' => Forms {
            isolated: '\u{FEB1}',
            final_form: '\u{FEB2}',
            initial: Some('\u{FEB3}'),
            medial: Some('\u{FEB4}'),
        }, // س
        '\u{0634}' => Forms {
            isolated: '\u{FEB5}',
            final_form: '\u{FEB6}',
            initial: Some('\u{FEB7}'),
            medial: Some('\u{FEB8}'),
        }, // ش
        '\u{0635}' => Forms {
            isolated: '\u{FEB9}',
            final_form: '\u{FEBA}',
            initial: Some('\u{FEBB}'),
            medial: Some('\u{FEBC}'),
        }, // ص
        '\u{0636}' => Forms {
            isolated: '\u{FEBD}',
            final_form: '\u{FEBE}',
            initial: Some('\u{FEBF}'),
            medial: Some('\u{FEC0}'),
        }, // ض
        '\u{0637}' => Forms {
            isolated: '\u{FEC1}',
            final_form: '\u{FEC2}',
            initial: Some('\u{FEC3}'),
            medial: Some('\u{FEC4}'),
        }, // ط
        '\u{0638}' => Forms {
            isolated: '\u{FEC5}',
            final_form: '\u{FEC6}',
            initial: Some('\u{FEC7}'),
            medial: Some('\u{FEC8}'),
        }, // ظ
        '\u{0639}' => Forms {
            isolated: '\u{FEC9}',
            final_form: '\u{FECA}',
            initial: Some('\u{FECB}'),
            medial: Some('\u{FECC}'),
        }, // ع
        '\u{063A}' => Forms {
            isolated: '\u{FECD}',
            final_form: '\u{FECE}',
            initial: Some('\u{FECF}'),
            medial: Some('\u{FED0}'),
        }, // غ
        '\u{0640}' => Forms {
            isolated: '\u{0640}',
            final_form: '\u{0640}',
            initial: Some('\u{0640}'),
            medial: Some('\u{0640}'),
        }, // ـ Tatweel
        '\u{0641}' => Forms {
            isolated: '\u{FED1}',
            final_form: '\u{FED2}',
            initial: Some('\u{FED3}'),
            medial: Some('\u{FED4}'),
        }, // ف
        '\u{0642}' => Forms {
            isolated: '\u{FED5}',
            final_form: '\u{FED6}',
            initial: Some('\u{FED7}'),
            medial: Some('\u{FED8}'),
        }, // ق
        '\u{0643}' => Forms {
            isolated: '\u{FED9}',
            final_form: '\u{FEDA}',
            initial: Some('\u{FEDB}'),
            medial: Some('\u{FEDC}'),
        }, // ك
        '\u{0644}' => Forms {
            isolated: '\u{FEDD}',
            final_form: '\u{FEDE}',
            initial: Some('\u{FEDF}'),
            medial: Some('\u{FEE0}'),
        }, // ل
        '\u{0645}' => Forms {
            isolated: '\u{FEE1}',
            final_form: '\u{FEE2}',
            initial: Some('\u{FEE3}'),
            medial: Some('\u{FEE4}'),
        }, // م
        '\u{0646}' => Forms {
            isolated: '\u{FEE5}',
            final_form: '\u{FEE6}',
            initial: Some('\u{FEE7}'),
            medial: Some('\u{FEE8}'),
        }, // ن
        '\u{0647}' => Forms {
            isolated: '\u{FEE9}',
            final_form: '\u{FEEA}',
            initial: Some('\u{FEEB}'),
            medial: Some('\u{FEEC}'),
        }, // ه
        '\u{064A}' => Forms {
            isolated: '\u{FEF1}',
            final_form: '\u{FEF2}',
            initial: Some('\u{FEF3}'),
            medial: Some('\u{FEF4}'),
        }, // ي
        _ => return None,
    };
    Some(f)
}

#[inline]
fn joins_prev_letter(c: char) -> bool {
    c != '\u{0621}' && arabic_forms(c).is_some()
}

#[inline]
fn joins_next_letter(c: char) -> bool {
    arabic_forms(c).is_some_and(Forms::joins_next)
}

fn lam_alef_ligature(alef: char, prev_joins: bool) -> Option<char> {
    match (alef, prev_joins) {
        ('\u{0622}', false) => Some('\u{FEF5}'), // لآ isolated
        ('\u{0622}', true) => Some('\u{FEF6}'),  // لآ final
        ('\u{0623}', false) => Some('\u{FEF7}'), // لأ isolated
        ('\u{0623}', true) => Some('\u{FEF8}'),  // لأ final
        ('\u{0625}', false) => Some('\u{FEF9}'), // لإ isolated
        ('\u{0625}', true) => Some('\u{FEFA}'),  // لإ final
        ('\u{0627}', false) => Some('\u{FEFB}'), // لا isolated
        ('\u{0627}', true) => Some('\u{FEFC}'),  // لا final
        _ => None,
    }
}

/// Applies contextual Arabic shaping (Presentation Forms-B + Lam-Alef ligatures) in logical order.
fn shape_arabic_chars(line: &str) -> Vec<char> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;

    let find_prev_base = |idx: usize| -> Option<char> {
        let mut j = idx;
        while j > 0 {
            j -= 1;
            if !is_arabic_diacritic(chars[j]) {
                return Some(chars[j]);
            }
        }
        None
    };

    let find_next_base = |idx: usize| -> Option<(usize, char)> {
        let mut j = idx + 1;
        while j < chars.len() {
            if !is_arabic_diacritic(chars[j]) {
                return Some((j, chars[j]));
            }
            j += 1;
        }
        None
    };

    while i < chars.len() {
        let c = chars[i];
        if is_arabic_diacritic(c) {
            out.push(c);
            i += 1;
            continue;
        }

        let prev_joins = find_prev_base(i).is_some_and(joins_next_letter);

        // Mandatory Lam-Alef ligature (`ل` + optional diacritics + `آ`/`أ`/`إ`/`ا`).
        if c == '\u{0644}' {
            if let Some((next_idx, next_ch)) = find_next_base(i) {
                if let Some(lig) = lam_alef_ligature(next_ch, prev_joins) {
                    out.push(lig);
                    // Preserve any diacritics between Lam and Alef right after the ligature.
                    for &d in &chars[i + 1..next_idx] {
                        out.push(d);
                    }
                    i = next_idx + 1;
                    continue;
                }
            }
        }

        if let Some(forms) = arabic_forms(c) {
            let next_joins = find_next_base(i).is_some_and(|(_, nc)| joins_prev_letter(nc));
            let shaped = match (prev_joins && joins_prev_letter(c), next_joins) {
                (true, true) => forms.medial.unwrap_or(forms.final_form),
                (true, false) => forms.final_form,
                (false, true) => forms.initial.unwrap_or(forms.isolated),
                (false, false) => forms.isolated,
            };
            out.push(shaped);
        } else {
            out.push(c);
        }
        i += 1;
    }

    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunKind {
    Rtl,
    Ltr,
}

#[inline]
fn is_arabic_indic_digit(c: char) -> bool {
    matches!(c, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}')
}

#[inline]
fn is_rtl_char(c: char) -> bool {
    if is_arabic_indic_digit(c) {
        return false;
    }
    is_arabic_presentation_form(c)
        || matches!(
            c,
            '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{08A0}'..='\u{08FF}'
        )
}

#[inline]
fn is_ltr_strong(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || is_arabic_indic_digit(c)
        || (c.is_alphabetic() && !is_rtl_char(c))
        || matches!(c, '€' | '$' | '£' | '¥')
}

#[inline]
fn is_ltr_connector(c: char) -> bool {
    matches!(
        c,
        ':' | '.' | '/' | '\\' | '-' | '_' | '+' | '%' | ',' | '#' | '@' | '~' | '=' | '&' | '*'
    )
}

#[inline]
fn mirror_bracket(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '«' => '»',
        '»' => '«',
        '<' => '>',
        '>' => '<',
        _ => c,
    }
}

/// Reverses an RTL character slice visually while keeping combining diacritics attached
/// immediately after their base character and mirroring directional brackets.
fn reverse_rtl_visual(chars: &[char]) -> String {
    let mut clusters: Vec<Vec<char>> = Vec::with_capacity(chars.len());
    for &c in chars {
        if is_arabic_diacritic(c) {
            if let Some(last) = clusters.last_mut() {
                last.push(c);
                continue;
            }
        }
        clusters.push(vec![mirror_bracket(c)]);
    }
    let mut out = String::with_capacity(chars.len() * 3);
    for cluster in clusters.into_iter().rev() {
        for c in cluster {
            out.push(c);
        }
    }
    out
}

/// Splits a shaped line into alternating RTL and LTR runs, preserving explicit `\u{2066}...\u{2069}`
/// LTR isolates and keeping parenthesized LTR tokens like `(12)` or `(v0.1.6)` intact.
fn segment_runs(chars: &[char], base_rtl: bool) -> Vec<(RunKind, Vec<char>)> {
    let mut runs: Vec<(RunKind, Vec<char>)> = Vec::new();
    let n = chars.len();
    let mut i = 0;

    let push_run = |runs: &mut Vec<(RunKind, Vec<char>)>, kind: RunKind, slice: Vec<char>| {
        if slice.is_empty() {
            return;
        }
        if let Some((last_kind, last_buf)) = runs.last_mut() {
            if *last_kind == kind {
                last_buf.extend(slice);
                return;
            }
        }
        runs.push((kind, slice));
    };

    while i < n {
        // Explicit LTR isolate (`\u{2066}...\u{2069}`) -> keep inner contents verbatim as LTR.
        if chars[i] == LRI {
            i += 1;
            let mut inner = Vec::new();
            while i < n && chars[i] != PDI {
                inner.push(chars[i]);
                i += 1;
            }
            if i < n && chars[i] == PDI {
                i += 1;
            }
            push_run(&mut runs, RunKind::Ltr, inner);
            continue;
        }

        // Parenthesized purely-LTR token like `(12)`, `(EN)`, `(v0.1.6)` -> keep intact as LTR.
        if chars[i] == '(' {
            if let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == ')') {
                let close_idx = i + 1 + close_rel;
                let inside = &chars[i + 1..close_idx];
                let has_rtl = inside.iter().any(|&c| is_rtl_char(c));
                let has_ltr = inside.iter().any(|&c| is_ltr_strong(c));
                if !has_rtl && has_ltr {
                    push_run(&mut runs, RunKind::Ltr, chars[i..=close_idx].to_vec());
                    i = close_idx + 1;
                    continue;
                }
            }
        }

        if is_ltr_strong(chars[i]) {
            let start = i;
            i += 1;
            while i < n {
                let c = chars[i];
                if is_ltr_strong(c) || is_ltr_connector(c) {
                    i += 1;
                } else if c == ' ' {
                    // Keep space inside LTR run only if another LTR strong char immediately follows.
                    if i + 1 < n && is_ltr_strong(chars[i + 1]) {
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            // Trim trailing connector punctuation that belongs to surrounding RTL prose (e.g. `100:` -> `100` + `:`).
            let mut end = i;
            while end > start + 1
                && matches!(chars[end - 1], ':' | ',' | '.' | '-' | '/' | ';')
                && !matches!(chars[end - 1], '%' | '+')
            {
                // Preserve drive roots like `C:\` and decimals like `1.5` (already followed by digit).
                if chars[end - 1] == ':' && end >= start + 2 && chars[end - 2].is_ascii_alphabetic()
                {
                    break;
                }
                end -= 1;
            }
            i = end;
            push_run(&mut runs, RunKind::Ltr, chars[start..end].to_vec());
            continue;
        }

        // Otherwise consume RTL / neutral run until an LTR token or isolate begins.
        let start = i;
        i += 1;
        while i < n {
            if chars[i] == LRI || is_ltr_strong(chars[i]) {
                break;
            }
            if chars[i] == '(' {
                if let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == ')') {
                    let inside = &chars[i + 1..i + 1 + close_rel];
                    if !inside.iter().any(|&c| is_rtl_char(c))
                        && inside.iter().any(|&c| is_ltr_strong(c))
                    {
                        break;
                    }
                }
            }
            i += 1;
        }
        let kind = if base_rtl || chars[start..i].iter().any(|&c| is_rtl_char(c)) {
            RunKind::Rtl
        } else {
            RunKind::Ltr
        };
        push_run(&mut runs, kind, chars[start..i].to_vec());
    }

    runs
}

fn shape_line_for_gpui(line: &str, base_rtl: bool) -> String {
    if !contains_arabic(line) {
        return line.to_string();
    }
    let shaped = shape_arabic_chars(line);
    let runs = segment_runs(&shaped, base_rtl);
    let mut out = String::with_capacity(line.len() + 8);
    out.push(LRO);
    let iter: Box<dyn Iterator<Item = (RunKind, Vec<char>)>> = if base_rtl {
        Box::new(runs.into_iter().rev())
    } else {
        Box::new(runs.into_iter())
    };
    for (kind, chars) in iter {
        match kind {
            RunKind::Rtl => out.push_str(&reverse_rtl_visual(&chars)),
            RunKind::Ltr => {
                for c in chars {
                    out.push(c);
                }
            }
        }
    }
    out.push(PDF);
    out
}

/// Shapes Arabic text into visual Presentation Forms-B wrapped in LRO/PDF so GPUI 0.2.2
/// on Windows renders connected right-to-left Arabic properly.
///
/// Idempotent: strings already wrapped in `\u{202D}...\u{202C}` or containing no Arabic
/// characters are returned unchanged.
pub fn shape_for_gpui(text: &str, base_rtl: bool) -> String {
    if !contains_arabic(text) {
        return text.to_string();
    }
    if text.starts_with(LRO) && text.ends_with(PDF) {
        return text.to_string();
    }
    if !text.contains('\n') {
        return shape_line_for_gpui(text, base_rtl);
    }
    text.split('\n')
        .map(|line| shape_line_for_gpui(line, base_rtl))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_al_arabiyya_into_connected_visual_rtl_forms() {
        let shaped = shape_for_gpui("العربية", true);
        assert!(shaped.starts_with(LRO));
        assert!(shaped.ends_with(PDF));
        let inner: Vec<char> = shaped[LRO.len_utf8()..shaped.len() - PDF.len_utf8()]
            .chars()
            .collect();
        // Visual LTR order of `العربية`: ة(final), ي(medial), ب(initial), ر(final), ع(medial), ل(initial), ا(isolated)
        assert_eq!(
            inner,
            vec![
                '\u{FE94}', // ة final
                '\u{FEF4}', // ي medial
                '\u{FE91}', // ب initial
                '\u{FEAE}', // ر final
                '\u{FECC}', // ع medial
                '\u{FEDF}', // ل initial
                '\u{FE8D}', // ا isolated
            ]
        );
    }

    #[test]
    fn shapes_lam_alef_ligatures_isolated_and_final() {
        // Standalone `لا` -> U+FEFB
        let standalone = shape_for_gpui("لا", true);
        let inner_s: Vec<char> = standalone
            .trim_start_matches(LRO)
            .trim_end_matches(PDF)
            .chars()
            .collect();
        assert_eq!(inner_s, vec!['\u{FEFB}']);

        // Connected `بلا` -> visual LTR: لا(final U+FEFC), ب(initial U+FE91)
        let connected = shape_for_gpui("بلا", true);
        let inner_c: Vec<char> = connected
            .trim_start_matches(LRO)
            .trim_end_matches(PDF)
            .chars()
            .collect();
        assert_eq!(inner_c, vec!['\u{FEFC}', '\u{FE91}']);
    }

    #[test]
    fn preserves_embedded_numbers_and_parenthesized_counts_in_rtl_prose() {
        let shaped = shape_for_gpui("تم تحديد 12 عنصر", true);
        assert!(shaped.contains("12"));
        // Visually, `عنصر` (end of RTL sentence) appears before `12`, which appears before `تم تحديد`.
        let idx_12 = shaped.find("12").unwrap();
        let idx_ra = shaped.find('\u{FEAE}').unwrap(); // ر in عنصر
        let idx_ta = shaped.find('\u{FE97}').unwrap(); // ت in تم
        assert!(idx_ra < idx_12 && idx_12 < idx_ta);

        let paren = shape_for_gpui("معاينة (42)", true);
        assert!(paren.contains("(42)"));
    }

    #[test]
    fn non_arabic_and_already_shaped_strings_are_untouched() {
        assert_eq!(
            shape_for_gpui("Simplified Chinese", false),
            "Simplified Chinese"
        );
        assert_eq!(shape_for_gpui("简体中文", false), "简体中文");
        let once = shape_for_gpui("العربية", true);
        assert_eq!(shape_for_gpui(&once, true), once);
    }
}
