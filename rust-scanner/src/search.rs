use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use std::collections::{BinaryHeap, HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SearchRow {
    pub id: String,
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub mtime: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SearchPage {
    pub items: Vec<SearchRow>,
    pub next_offset: Option<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Comparison {
    Equal,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
}

/// Match keys are independent of display names and file identity. Arabic harakat
/// are optional in queries, and alef variants match the base letter.
fn match_key(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase().replace('/', "\\");
    }
    text.chars()
        .filter_map(|c| match c {
            '\u{0610}'..='\u{061a}'
            | '\u{064b}'..='\u{065f}'
            | '\u{0670}'
            | '\u{06d6}'..='\u{06dc}'
            | '\u{06df}'..='\u{06e4}'
            | '\u{06e7}'..='\u{06e8}'
            | '\u{06ea}'..='\u{06ed}' => None,
            '\u{0622}' | '\u{0623}' | '\u{0625}' | '\u{0671}' => Some('\u{0627}'),
            '/' => Some('\\'),
            c => Some(c),
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn extension(name: &str) -> Option<&str> {
    name.rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        .map(|(_, ext)| ext)
}

pub(crate) fn drive_key(path: &str) -> Option<&str> {
    let drive = path.get(..2)?;
    let bytes = drive.as_bytes();
    (bytes[0].is_ascii_alphabetic() && bytes[1] == b':').then_some(drive)
}

fn grams(text: &str) -> impl Iterator<Item = u32> + '_ {
    text.as_bytes()
        .windows(3)
        .map(|set| u32::from_le_bytes([set[0], set[1], set[2], 0]))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    text: String,
    drive: Option<String>,
    ext: Option<String>,
    size: Option<(Comparison, u64)>,
    age: Option<(Comparison, u64, u64)>,
    modified: Option<(u64, u64)>,
    is_dir: Option<bool>,
}

impl SearchQuery {
    pub fn parse(q: &str, filters: &str) -> Result<Self, String> {
        Self::parse_at(q, filters, Utc::now())
    }

    pub fn parse_at(q: &str, filters: &str, now: DateTime<Utc>) -> Result<Self, String> {
        if q.len().saturating_add(filters.len()) > 4096 {
            return Err("Search query is too long.".into());
        }

        let mut query = Self::default();
        let mut terms = Vec::new();
        for (input, filters_only) in [(q, false), (filters, true)] {
            for (word, quoted) in tokens(input)? {
                if !quoted {
                    if let Some(extension) = word.strip_prefix("*.") {
                        query.add_filter("ext", extension, now)?;
                        continue;
                    }
                    if let Some((key, value)) = word.split_once(':') {
                        // Treat drive-qualified paths as literal text.
                        if !(drive_key(&word).is_some()
                            && (value.is_empty() || value.starts_with(['/', '\\'])))
                        {
                            query.add_filter(&key.to_ascii_lowercase(), value, now)?;
                            continue;
                        }
                    }
                }
                if filters_only {
                    return Err("Expected named search filters.".into());
                }
                terms.push(word);
            }
        }
        query.text = match_key(&terms.join(" "));
        if !terms.is_empty() && query.text.is_empty() {
            return Err("Search text contains only ignored characters.".into());
        }
        Ok(query)
    }

    fn add_filter(&mut self, key: &str, value: &str, now: DateTime<Utc>) -> Result<(), String> {
        fn set<T>(filter: &mut Option<T>, value: T) -> Result<(), String> {
            if filter.is_some() {
                return Err("Search filter appears more than once.".into());
            }
            *filter = Some(value);
            Ok(())
        }

        match key {
            "drive" => {
                let value = value.strip_suffix(':').unwrap_or(value);
                if value.len() != 1 || !value.as_bytes()[0].is_ascii_alphabetic() {
                    return Err("Drive filter requires one drive letter.".into());
                }
                set(&mut self.drive, format!("{}:", value.to_ascii_lowercase()))
            }
            "ext" => {
                let ext = match_key(value.strip_prefix('.').unwrap_or(value));
                if ext.is_empty()
                    || ext.chars().any(|c| {
                        c.is_whitespace() || matches!(c, '.' | '/' | '\\' | '*' | '?' | ':')
                    })
                {
                    return Err("Extension filter requires a single extension.".into());
                }
                set(&mut self.ext, ext)
            }
            "size" => set(&mut self.size, parse_size(value)?),
            "age" => {
                let (op, secs) = parse_age(value)?;
                let now_unix = now.timestamp().max(0) as u64;
                set(&mut self.age, (op, now_unix, secs))
            }
            "modified" => {
                let date = if value.eq_ignore_ascii_case("today") {
                    local_date(now).ok_or_else(|| "Local date is unavailable.".to_string())?
                } else {
                    NaiveDate::parse_from_str(value, "%Y-%m-%d")
                        .map_err(|_| "Modified filter requires today or YYYY-MM-DD.")?
                };
                let start = day_boundary(date);
                let end = date.succ_opt().and_then(day_boundary);
                let interval = start
                    .zip(end)
                    .filter(|(start, end)| start < end)
                    .ok_or_else(|| "Modified date is outside the supported range.".to_string())?;
                set(&mut self.modified, interval)
            }
            "kind" => {
                let is_dir = match value.to_ascii_lowercase().as_str() {
                    "dir" | "directory" | "folder" => true,
                    "file" => false,
                    _ => return Err("Kind filter requires file or dir.".into()),
                };
                set(&mut self.is_dir, is_dir)
            }
            "duplicate" => Err("Duplicate verification is unavailable for this index.".into()),
            _ => Err("Unknown search filter.".into()),
        }
    }

    fn allows(&self, entry: &Entry) -> bool {
        let row = &entry.row;
        self.is_dir.is_none_or(|is_dir| row.is_dir == is_dir)
            && self
                .drive
                .as_deref()
                .is_none_or(|drive| drive_key(&entry.path) == Some(drive))
            && self
                .ext
                .as_deref()
                .is_none_or(|ext| !row.is_dir && extension(&entry.name) == Some(ext))
            && self.size.is_none_or(|(op, bytes)| {
                if row.is_dir || (row.size_bytes == 0 && row.mtime == 0) {
                    return false;
                }
                match op {
                    Comparison::Equal => row.size_bytes == bytes,
                    Comparison::Greater => row.size_bytes > bytes,
                    Comparison::GreaterEqual => row.size_bytes >= bytes,
                    Comparison::Less => row.size_bytes < bytes,
                    Comparison::LessEqual => row.size_bytes <= bytes,
                }
            })
            && self.age.is_none_or(|(op, now_unix, secs)| {
                if row.mtime == 0 || row.mtime > now_unix {
                    return false;
                }
                let age_secs = now_unix - row.mtime;
                match op {
                    Comparison::Greater | Comparison::GreaterEqual => {
                        row.mtime <= now_unix.saturating_sub(secs)
                    }
                    Comparison::Less => age_secs < secs,
                    Comparison::LessEqual => age_secs <= secs,
                    Comparison::Equal => age_secs / 86_400 == secs / 86_400,
                }
            })
            && self
                .modified
                .is_none_or(|(start, end)| row.mtime != 0 && (start..end).contains(&row.mtime))
    }

    fn rank(&self, entry: &Entry) -> Option<usize> {
        if self.text.is_empty() || entry.name.as_ref() == self.text {
            Some(0)
        } else if entry.name.starts_with(&self.text) {
            Some(1)
        } else if entry.name.contains(&self.text) {
            Some(2)
        } else if entry.path.contains(&self.text) {
            Some(3)
        } else {
            None
        }
    }
}

fn tokens(input: &str) -> Result<Vec<(String, bool)>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut in_quotes = false;
    for ch in input.chars() {
        match ch {
            '"' => {
                quoted = true;
                in_quotes = !in_quotes;
            }
            ch if ch.is_whitespace() && !in_quotes => {
                if !word.is_empty() {
                    words.push((std::mem::take(&mut word), quoted));
                }
                quoted = false;
            }
            ch => word.push(ch),
        }
    }
    if in_quotes {
        return Err("Search query contains an unclosed quote.".into());
    }
    if !word.is_empty() {
        words.push((word, quoted));
    }
    Ok(words)
}

fn parse_age(input: &str) -> Result<(Comparison, u64), String> {
    let (op, rest) = [
        (">=", Comparison::GreaterEqual),
        ("<=", Comparison::LessEqual),
        (">", Comparison::Greater),
        ("<", Comparison::Less),
        ("=", Comparison::Equal),
    ]
    .into_iter()
    .find_map(|(prefix, op)| input.strip_prefix(prefix).map(|rest| (op, rest)))
    .unwrap_or((Comparison::GreaterEqual, input));
    let split = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (num_s, unit) = rest.split_at(split);
    let num: u64 = num_s
        .parse()
        .map_err(|_| "Age filter requires a valid integer duration (e.g. >365d, >1y).")?;
    let unit_secs: u64 = match unit.to_ascii_lowercase().as_str() {
        "d" | "day" | "days" => 86_400,
        "w" | "week" | "weeks" => 7 * 86_400,
        "m" | "mo" | "month" | "months" => 30 * 86_400,
        "y" | "yr" | "year" | "years" => 365 * 86_400,
        _ => return Err("Unsupported age unit; use d or y (e.g. age:>365d).".into()),
    };
    let secs = num
        .checked_mul(unit_secs)
        .ok_or_else(|| "Age filter value is too large.".to_string())?;
    Ok((op, secs))
}

fn parse_size(input: &str) -> Result<(Comparison, u64), String> {
    let (op, rest) = [
        (">=", Comparison::GreaterEqual),
        ("<=", Comparison::LessEqual),
        (">", Comparison::Greater),
        ("<", Comparison::Less),
        ("=", Comparison::Equal),
    ]
    .into_iter()
    .find_map(|(prefix, op)| input.strip_prefix(prefix).map(|rest| (op, rest)))
    .unwrap_or((Comparison::Equal, input));

    let split = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(rest.len());
    let (number, unit) = rest.split_at(split);
    let multiplier = match unit.to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "kb" => 1_000,
        "mb" => 1_000_000,
        "gb" => 1_000_000_000,
        "tb" => 1_000_000_000_000,
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        "tib" => 1 << 40,
        _ => return Err("Unsupported size unit.".into()),
    };
    let invalid = || "Size filter requires a valid byte value.".to_string();
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if number.ends_with('.') || fraction.len() > 9 {
        return Err(invalid());
    }
    let whole: u64 = whole.parse().map_err(|_| invalid())?;
    let fraction_bytes = if fraction.is_empty() {
        0
    } else {
        let digits: u128 = fraction.parse().map_err(|_| invalid())?;
        let scale = 10_u128.pow(fraction.len() as u32);
        let scaled = digits * u128::from(multiplier);
        // Round fractional boundaries in the direction required by the comparison.
        match op {
            Comparison::Equal if !scaled.is_multiple_of(scale) => return Err(invalid()),
            Comparison::Less | Comparison::GreaterEqual => scaled.div_ceil(scale) as u64,
            _ => (scaled / scale) as u64,
        }
    };
    let bytes = whole
        .checked_mul(multiplier)
        .and_then(|value| value.checked_add(fraction_bytes))
        .ok_or_else(invalid)?;
    Ok((op, bytes))
}

#[cfg(windows)]
mod local_clock {
    use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc};
    use std::ptr;
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::{
        SystemTimeToTzSpecificLocalTimeEx, TzSpecificLocalTimeToSystemTimeEx,
    };

    fn system_time(date: NaiveDate) -> Option<SYSTEMTIME> {
        Some(SYSTEMTIME {
            wYear: date.year().try_into().ok()?,
            wMonth: date.month() as u16,
            wDay: date.day() as u16,
            ..SYSTEMTIME::default()
        })
    }

    fn date(value: SYSTEMTIME) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(value.wYear.into(), value.wMonth.into(), value.wDay.into())
    }

    pub(super) fn local_date(now: DateTime<Utc>) -> Option<NaiveDate> {
        let mut utc = system_time(now.date_naive())?;
        utc.wHour = now.hour() as u16;
        utc.wMinute = now.minute() as u16;
        utc.wSecond = now.second() as u16;
        let mut local = SYSTEMTIME::default();
        let ok = unsafe { SystemTimeToTzSpecificLocalTimeEx(ptr::null(), &utc, &mut local) };
        (ok != 0).then(|| date(local)).flatten()
    }

    pub(super) fn day_boundary(day: NaiveDate) -> Option<u64> {
        let local = system_time(day)?;
        let mut utc = SYSTEMTIME::default();
        let ok = unsafe { TzSpecificLocalTimeToSystemTimeEx(ptr::null(), &local, &mut utc) };
        if ok == 0 {
            return None;
        }
        date(utc)?
            .and_hms_opt(utc.wHour.into(), utc.wMinute.into(), utc.wSecond.into())?
            .and_utc()
            .timestamp()
            .try_into()
            .ok()
    }
}

#[cfg(windows)]
use local_clock::{day_boundary, local_date};

#[cfg(not(windows))]
fn local_date(now: DateTime<Utc>) -> Option<NaiveDate> {
    Some(now.date_naive())
}

#[cfg(not(windows))]
fn day_boundary(day: NaiveDate) -> Option<u64> {
    day.and_hms_opt(0, 0, 0)?
        .and_utc()
        .timestamp()
        .try_into()
        .ok()
}

struct Entry {
    row: SearchRow,
    name: Box<str>,
    path: Box<str>,
}

impl Entry {
    fn path_cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.path
            .cmp(&other.path)
            .then_with(|| self.row.id.cmp(&other.row.id))
            .then_with(|| self.row.path.cmp(&other.row.path))
            .then_with(|| self.row.name.cmp(&other.row.name))
    }
}

/// Entries arrive in result order. Delta encoding keeps postings for common
/// directory prefixes compact while still allowing a sequential candidate scan.
#[derive(Default)]
struct Posting {
    encoded: Vec<u8>,
    last: u32,
    count: usize,
}

impl Posting {
    fn add(&mut self, index: u32) {
        let mut delta = index - self.last;
        while delta >= 128 {
            self.encoded.push((delta as u8) | 0x80);
            delta >>= 7;
        }
        self.encoded.push(delta as u8);
        self.last = index;
        self.count += 1;
    }

    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        let mut next = 0_u32;
        let mut bytes = self.encoded.iter();
        std::iter::from_fn(move || {
            let mut shift = 0;
            loop {
                let byte = *bytes.next()?;
                next += u32::from(byte & 0x7f) << shift;
                if byte & 0x80 == 0 {
                    return Some(next as usize);
                }
                shift += 7;
            }
        })
    }
}

pub struct SearchIndex {
    entries: Vec<Entry>,
    names: Vec<u32>,
    trigrams: HashMap<u32, Posting>,
    drives: HashMap<String, Posting>,
    extensions: HashMap<String, Posting>,
}

impl SearchIndex {
    pub fn new(rows: Vec<SearchRow>) -> Self {
        let mut entries: Vec<Entry> = rows
            .into_iter()
            .map(|row| Entry {
                name: match_key(&row.name).into_boxed_str(),
                path: match_key(&row.path).into_boxed_str(),
                row,
            })
            .collect();
        entries.sort_unstable_by(Entry::path_cmp);
        entries.truncate(u32::MAX as usize);

        let mut index = Self {
            entries,
            names: Vec::new(),
            trigrams: HashMap::new(),
            drives: HashMap::new(),
            extensions: HashMap::new(),
        };
        let mut row_grams = Vec::new();
        for (id, entry) in index.entries.iter().enumerate() {
            let Ok(id) = u32::try_from(id) else {
                break;
            };
            index.names.push(id);
            row_grams.extend(grams(&entry.name));
            row_grams.extend(grams(&entry.path));
            row_grams.sort_unstable();
            row_grams.dedup();
            for gram in row_grams.drain(..) {
                index.trigrams.entry(gram).or_default().add(id);
            }
            if let Some(drive) = drive_key(&entry.path) {
                index.drives.entry(drive.to_string()).or_default().add(id);
            }
            if let Some(ext) = (!entry.row.is_dir)
                .then(|| extension(&entry.name))
                .flatten()
            {
                index.extensions.entry(ext.to_string()).or_default().add(id);
            }
        }
        index.names.sort_unstable_by(|&a, &b| {
            index.entries[a as usize]
                .name
                .cmp(&index.entries[b as usize].name)
                .then_with(|| a.cmp(&b))
        });
        index
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn search(&self, query: &SearchQuery, offset: usize, limit: usize) -> SearchPage {
        Self::search_many([(self, None)], query, offset, limit)
    }

    pub fn search_many<'a>(
        indexes: impl IntoIterator<Item = (&'a Self, Option<&'a HashSet<String>>)>,
        query: &SearchQuery,
        offset: usize,
        limit: usize,
    ) -> SearchPage {
        let wanted = offset.saturating_add(limit).saturating_add(1);
        let mut matches = Vec::new();
        for (index, hidden) in indexes {
            matches.extend(index.top_matches(query, wanted, hidden));
        }
        // A single index has already emitted results in rank and path order.
        if !matches.is_sorted_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path_cmp(b.1)).is_le()) {
            matches.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path_cmp(b.1)));
        }
        SearchPage {
            next_offset: (limit != 0 && matches.len() >= wanted)
                .then(|| offset.checked_add(limit))
                .flatten(),
            items: matches
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|(_, entry)| entry.row.clone())
                .collect(),
        }
    }

    fn top_matches(
        &self,
        query: &SearchQuery,
        wanted: usize,
        hidden: Option<&HashSet<String>>,
    ) -> Vec<(usize, &Entry)> {
        let allows = |entry: &Entry| {
            query.allows(entry) && hidden.is_none_or(|ids| !ids.contains(&entry.row.id))
        };
        let mut smallest: Option<&Posting> = None;
        for posting in query
            .drive
            .iter()
            .map(|key| self.drives.get(key))
            .chain(query.ext.iter().map(|key| self.extensions.get(key)))
            .chain(grams(&query.text).map(|key| self.trigrams.get(&key)))
        {
            let Some(posting) = posting else {
                return Vec::new();
            };
            if smallest.is_none_or(|current| posting.count < current.count) {
                smallest = Some(posting);
            }
        }

        let mut ranks: [Vec<&Entry>; 4] = std::array::from_fn(|_| Vec::new());
        if !query.text.is_empty() {
            let first_exact = self.names.partition_point(|&id| {
                self.entries[id as usize].name.as_ref() < query.text.as_str()
            });
            let (exact, prefix) = self.names[first_exact..].split_at(
                self.names[first_exact..]
                    .partition_point(|&id| self.entries[id as usize].name.as_ref() == query.text),
            );
            ranks[0].extend(
                exact
                    .iter()
                    .map(|&id| &self.entries[id as usize])
                    .filter(|entry| allows(entry))
                    .take(wanted),
            );

            let slots = wanted - ranks[0].len();
            let prefix_count = prefix
                .partition_point(|&id| self.entries[id as usize].name.starts_with(&query.text));
            // Common prefixes may cover millions of names. Use path-sorted
            // candidates and stop at the page boundary instead of visiting all of them.
            if slots > 0 && prefix_count > (self.entries.len() / 128).max(256) {
                let matches_prefix = |entry: &&Entry| {
                    entry.name.len() > query.text.len()
                        && entry.name.starts_with(&query.text)
                        && allows(entry)
                };
                if let Some(posting) = smallest {
                    ranks[1].extend(
                        posting
                            .iter()
                            .map(|id| &self.entries[id])
                            .filter(matches_prefix)
                            .take(slots),
                    );
                } else {
                    ranks[1].extend(self.entries.iter().filter(matches_prefix).take(slots));
                }
            } else if slots > 0 {
                let mut best_prefixes = BinaryHeap::new();
                for &id in prefix {
                    let entry = &self.entries[id as usize];
                    if !entry.name.starts_with(&query.text) {
                        break;
                    }
                    if best_prefixes.len() == slots
                        && best_prefixes.peek().is_some_and(|&last| id >= last)
                    {
                        continue;
                    }
                    if allows(entry) {
                        if best_prefixes.len() == slots {
                            best_prefixes.pop();
                        }
                        best_prefixes.push(id);
                    }
                }
                ranks[1].extend(
                    best_prefixes
                        .into_sorted_vec()
                        .into_iter()
                        .map(|id| &self.entries[id as usize]),
                );
            }
        }

        let first_ranks = ranks[0].len() + ranks[1].len();
        if first_ranks < wanted {
            let slots = wanted - first_ranks;
            let path_only = query.text.contains('\\');
            let mut scan = |id: usize| {
                let entry = &self.entries[id];
                if allows(entry) {
                    match query.rank(entry) {
                        Some(0) if query.text.is_empty() => ranks[0].push(entry),
                        Some(2) => ranks[2].push(entry),
                        Some(3) if ranks[3].len() < slots => ranks[3].push(entry),
                        _ => {}
                    }
                }
                ranks[0].len() + ranks[1].len() + ranks[2].len() < wanted
                    && (!path_only || ranks[3].len() < slots)
            };
            if let Some(posting) = smallest {
                posting.iter().take_while(|&id| scan(id)).for_each(drop);
            } else {
                (0..self.entries.len())
                    .take_while(|&id| scan(id))
                    .for_each(drop);
            }
        }

        ranks
            .into_iter()
            .enumerate()
            .flat_map(|(rank, entries)| entries.into_iter().map(move |entry| (rank, entry)))
            .take(wanted)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u32, name: &str, path: String) -> SearchRow {
        SearchRow {
            id: id.to_string(),
            name: name.to_string(),
            path,
            is_dir: false,
            size_bytes: u64::from(id) * 1_000_000,
            mtime: 1_773_780_000 + u64::from(id),
        }
    }

    #[test]
    fn fixed_width_limits_and_fractional_comparisons_match_integer_reference() {
        for (unit, factor) in [
            ("B", 1u128),
            ("KB", 1000),
            ("MiB", 1 << 20),
            ("GB", 1_000_000_000),
            ("TiB", 1 << 40),
        ] {
            let max = u128::from(u64::MAX) / factor;
            for n in [0, 1, 2, max - 1, max, max + 1, max + 2] {
                let exact = n * factor;
                let got = parse_size(&format!("={n}{unit}")).ok().map(|(_, v)| v);
                assert_eq!(got, u64::try_from(exact).ok());
            }
        }
        for tenth in 0..=100 {
            for bytes in 0..=11u64 {
                for (symbol, expected) in [
                    ("<", bytes * 10 < tenth),
                    ("<=", bytes * 10 <= tenth),
                    (">", bytes * 10 > tenth),
                    (">=", bytes * 10 >= tenth),
                ] {
                    let q = SearchQuery::parse(
                        &format!("size:{symbol}{}.{}B", tenth / 10, tenth % 10),
                        "",
                    )
                    .unwrap();
                    let mut item = row(1, "n", "e:/n".into());
                    item.size_bytes = bytes;
                    assert_eq!(
                        q.allows(&Entry {
                            row: item,
                            name: "n".into(),
                            path: "e:/n".into()
                        }),
                        expected
                    );
                }
            }
        }
        assert!(parse_size("16777216TiB").is_err());
        assert!(parse_size("18446744073709551.616KB").is_err());
    }

    #[test]
    fn common_prefix_uses_path_order_across_pages_and_filters() {
        let rows = (0..1500)
            .map(|i| {
                let name = format!("project-{:04}.txt", 1500 - i);
                row(i, &name, format!("E:\\jobs\\{i:04}\\{name}"))
            })
            .collect();
        let index = SearchIndex::new(rows);
        for text in ["p", "project", "jobs/"] {
            let q = SearchQuery::parse(text, "size:>100MB").unwrap();
            let page = index.search(&q, 50, 50);
            assert_eq!(page.items[0].id, "151");
            assert_eq!(page.items[49].id, "200");
        }
    }

    #[test]
    fn search_matches_independent_linear_reference_across_all_pages() {
        let mut rows = Vec::new();
        for id in 1..=1500 {
            let name = match id % 9 {
                0 => "project",
                1 => "project details.txt",
                2 => "my-project.rvt",
                3 => "legend.rvt",
                4 => "حَسَن.txt",
                5 => "أَرشيف.rvt",
                6 => "ARCHIVE.rvt",
                7 => "zeta file.bin",
                _ => "دواء.txt",
            };
            let root = if id % 2 == 0 { "C:" } else { "E:" };
            let dir = if id % 7 == 0 { "project" } else { "workspace" };
            let path = format!("{root}\\{dir}\\set-{:04}\\{name}", id % 211);
            rows.push(row(id, name, path));
        }
        let index = SearchIndex::new(rows.clone());
        let normalize = |s: &str| {
            s.replace('/', "\\")
                .to_lowercase()
                .replace(['\u{064e}', '\u{064f}'], "")
                .replace('أ', "ا")
        };
        for input in [
            "project",
            "z",
            "xt",
            "set-001",
            "workspace/set",
            "حسن",
            "ارشيف",
            "دو",
            "missing",
        ] {
            let text = normalize(input);
            let mut expected: Vec<_> = rows
                .iter()
                .filter_map(|row| {
                    let name = normalize(&row.name);
                    let path = normalize(&row.path);
                    let rank = if name == text {
                        0
                    } else if name.starts_with(&text) {
                        1
                    } else if name.contains(&text) {
                        2
                    } else if path.contains(&text) {
                        3
                    } else {
                        return None;
                    };
                    Some((rank, path, &row.id, row))
                })
                .collect();
            expected.sort_unstable_by(|a, b| (&a.0, &a.1, a.2).cmp(&(&b.0, &b.1, b.2)));
            let query = SearchQuery::parse(input, "").unwrap();
            let mut actual = Vec::new();
            let mut offset = 0;
            loop {
                let page = index.search(&query, offset, 13);
                actual.extend(page.items);
                match page.next_offset {
                    Some(next) => {
                        assert_eq!(next, offset + 13, "{input}");
                        offset = next;
                    }
                    None => break,
                }
            }
            assert_eq!(
                actual,
                expected
                    .into_iter()
                    .map(|(_, _, _, row)| row.clone())
                    .collect::<Vec<_>>(),
                "{input}"
            );
        }
    }

    #[test]
    fn search_applies_filters_without_expanding_scope() {
        let now = Utc::now();
        let mut large = row(1100, "Small Project.rvt", r"E:\Small Project.rvt".into());
        large.mtime = now.timestamp() as u64;
        let mut small = row(15, "Small Project.rvt", r"E:\deep\Small Project.rvt".into());
        small.mtime = large.mtime;
        let mut unknown = row(0, "Unknown.rvt", r"E:\Unknown.rvt".into());
        unknown.mtime = 0;
        let index = SearchIndex::new(vec![large.clone(), small.clone(), unknown.clone()]);
        for (text, filters, expected) in [
            (
                "*.rvt",
                "drive:E size:>1GB modified:today",
                vec![large.clone()],
            ),
            ("small project", "size:>=1.1GB ext:rvt", vec![large.clone()]),
            ("", "size:<1GiB", vec![small.clone()]),
            (r"E:\deep", "ext:rvt kind:file", vec![small]),
            ("Unknown", "", vec![unknown]),
        ] {
            let query = SearchQuery::parse_at(text, filters, now).unwrap();
            assert_eq!(index.search(&query, 0, 10).items, expected);
        }
        for input in [
            "drive:EE",
            "size:>1ZiB",
            "size:>18446744073709551615TB",
            "size:=0.1B",
            "ext:rvt ext:txt",
            "duplicate:true",
            "modified:last-month",
            "junk:true",
            "\"unterminated",
        ] {
            assert!(SearchQuery::parse(input, "").is_err(), "{input}");
        }
    }

    #[test]
    fn common_prefix_respects_hidden_ids_and_offset_overflow_does_not_panic() {
        let rows: Vec<SearchRow> = (0..400)
            .map(|i| {
                let name = format!("project-{:04}.txt", i);
                row(i, &name, format!("E:\\work\\{name}"))
            })
            .collect();
        let index = SearchIndex::new(rows);
        let hidden: HashSet<String> = (0..10).map(|i| i.to_string()).collect();
        let query = SearchQuery::parse("project", "").unwrap();
        let page = SearchIndex::search_many([(&index, Some(&hidden))], &query, 0, 20);
        assert!(
            page.items.iter().all(|item| !hidden.contains(&item.id)),
            "Hidden/deleted IDs must never leak on common-prefix fast path"
        );
        // Extreme offset must not panic on `offset + limit`
        let end_page = index.search(&query, usize::MAX - 5, 20);
        assert!(end_page.items.is_empty());
        assert_eq!(end_page.next_offset, None);
    }

    #[test]
    fn age_filter_supports_days_and_years() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let now_u = now.timestamp() as u64;
        let mut old = row(1, "old.zip", r"C:\old.zip".into());
        old.mtime = now_u - 400 * 86_400;
        let mut exact = row(2, "exact.zip", r"C:\exact.zip".into());
        exact.mtime = now_u - 365 * 86_400;
        let mut fresh = row(3, "fresh.zip", r"C:\fresh.zip".into());
        fresh.mtime = now_u - 10 * 86_400;
        let mut zero = row(4, "zero.zip", r"C:\zero.zip".into());
        zero.mtime = 0;

        let index = SearchIndex::new(vec![old.clone(), exact.clone(), fresh.clone(), zero]);
        let q_days = SearchQuery::parse_at("", "age:>365d", now).unwrap();
        let ids: Vec<_> = index
            .search(&q_days, 0, 10)
            .items
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, vec!["2", "1"]);

        let q_years = SearchQuery::parse_at("", "age:>1y", now).unwrap();
        let ids_y: Vec<_> = index
            .search(&q_years, 0, 10)
            .items
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids_y, vec!["2", "1"]);

        let q_recent = SearchQuery::parse_at("", "age:<30d", now).unwrap();
        let ids_r: Vec<_> = index
            .search(&q_recent, 0, 10)
            .items
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids_r, vec!["3"]);

        assert!(SearchQuery::parse("age:>10x", "").is_err());
        assert!(SearchQuery::parse("age:abc", "").is_err());
    }
}
