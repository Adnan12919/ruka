//! Local CBZ library index, folder scanner, and `ComicInfo.xml` metadata extractor.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rune_core::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::archive::natural_cmp;

/// Library sort criterion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortBy {
    #[default]
    Title,
    LastRead,
    Progress,
    DateAdded,
}

impl SortBy {
    pub const fn next(self) -> Self {
        match self {
            Self::Title => Self::LastRead,
            Self::LastRead => Self::Progress,
            Self::Progress => Self::DateAdded,
            Self::DateAdded => Self::Title,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Title => "Sort: Title",
            Self::LastRead => "Sort: Last Read",
            Self::Progress => "Sort: Progress",
            Self::DateAdded => "Sort: Date Added",
        }
    }
}

/// Library read-state filter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibraryFilter {
    #[default]
    All,
    Unread,
    Reading,
    Completed,
}

impl LibraryFilter {
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Reading,
            Self::Reading => Self::Unread,
            Self::Unread => Self::Completed,
            Self::Completed => Self::All,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Reading => "Reading",
            Self::Unread => "Unread",
            Self::Completed => "Completed",
        }
    }

    pub fn matches(self, e: &LibraryEntry) -> bool {
        match self {
            Self::All => true,
            Self::Unread => e.last_page == 0,
            Self::Reading => e.last_page > 0 && e.last_page + 1 < e.page_count.max(1),
            Self::Completed => e.page_count > 0 && e.last_page > 0 && e.last_page + 1 >= e.page_count,
        }
    }
}

/// Library cover card display size in DPI-aware logical points.
/// Aspect ratio follows standard manga tankōbon proportions (~`1 : 1.43`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CardSize {
    Compact,
    Medium,
    #[default]
    Large,
    ExtraLarge,
}

impl CardSize {
    pub const ALL: [Self; 4] = [Self::Compact, Self::Medium, Self::Large, Self::ExtraLarge];
    pub const LABELS: [&'static str; 4] = ["Compact", "Medium", "Large", "XL"];
    /// Logical vertical height reserved below the cover art for title and caption.
    pub const META_HEIGHT: f32 = 74.0;

    pub const fn next(self) -> Self {
        match self {
            Self::Compact => Self::Medium,
            Self::Medium => Self::Large,
            Self::Large => Self::ExtraLarge,
            Self::ExtraLarge => Self::Compact,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Medium => "Medium",
            Self::Large => "Large",
            Self::ExtraLarge => "Extra Large",
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Compact => 0,
            Self::Medium => 1,
            Self::Large => 2,
            Self::ExtraLarge => 3,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Compact,
            1 => Self::Medium,
            3 => Self::ExtraLarge,
            _ => Self::Large,
        }
    }

    pub const fn width(self) -> f32 {
        match self {
            Self::Compact => 160.0,
            Self::Medium => 200.0,
            Self::Large => 240.0,
            Self::ExtraLarge => 288.0,
        }
    }

    pub const fn cover_height(self) -> f32 {
        match self {
            Self::Compact => 229.0,
            Self::Medium => 286.0,
            Self::Large => 343.0,
            Self::ExtraLarge => 411.0,
        }
    }

    pub const fn cell_size(self) -> (f32, f32) {
        (self.width(), self.cover_height() + Self::META_HEIGHT)
    }
}

/// Rich metadata extracted from `ComicInfo.xml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComicMetadata {
    pub title: Option<String>,
    pub series: Option<String>,
    pub number: Option<String>,
    pub summary: Option<String>,
    pub writer: Option<String>,
    pub penciller: Option<String>,
    pub publisher: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub web: Option<String>,
    pub notes: Option<String>,
}

/// Metadata and reading progress for one CBZ volume in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryEntry {
    pub path: PathBuf,
    pub title: String,
    pub series: Option<String>,
    pub page_count: usize,
    pub last_page: usize,
    pub meta: ComicMetadata,
}

impl Default for LibraryEntry {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            title: String::new(),
            series: None,
            page_count: 0,
            last_page: 0,
            meta: ComicMetadata::default(),
        }
    }
}

/// O(1)-indexed local library store with precomputed lowercase search keys.
#[derive(Debug, Default, Clone)]
pub struct LibraryIndex {
    entries: Vec<LibraryEntry>,
    /// Parallel lowercase `(title, series)` keys for zero-allocation filtering/grouping.
    search_keys: Vec<(String, Option<String>)>,
    by_path: FxHashMap<PathBuf, usize>,
    version: u64,
}

impl LibraryIndex {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[LibraryEntry] {
        &self.entries
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Build an O(1)-indexed library from persisted entries in O(N).
    pub fn from_entries(entries: Vec<LibraryEntry>) -> Self {
        let mut out = Self {
            entries: Vec::with_capacity(entries.len()),
            search_keys: Vec::with_capacity(entries.len()),
            by_path: FxHashMap::with_capacity_and_hasher(entries.len(), Default::default()),
            version: 0,
        };
        for entry in entries {
            out.upsert(entry);
        }
        out
    }

    pub fn get(&self, idx: usize) -> Option<&LibraryEntry> {
        self.entries.get(idx)
    }

    pub fn get_by_path(&self, path: &Path) -> Option<&LibraryEntry> {
        self.by_path.get(path).and_then(|&idx| self.entries.get(idx))
    }

    /// Insert or update an entry in O(1) amortized time.
    pub fn upsert(&mut self, entry: LibraryEntry) -> usize {
        self.version = self.version.wrapping_add(1);
        let key = (
            entry.title.to_ascii_lowercase(),
            entry.series.as_deref().map(str::to_ascii_lowercase),
        );
        if let Some(&idx) = self.by_path.get(&entry.path) {
            let preserved_page = self.entries[idx].last_page.min(entry.page_count.saturating_sub(1));
            self.entries[idx] = LibraryEntry {
                last_page: entry.last_page.max(preserved_page),
                ..entry
            };
            self.search_keys[idx] = key;
            idx
        } else {
            let idx = self.entries.len();
            self.by_path.insert(entry.path.clone(), idx);
            self.entries.push(entry);
            self.search_keys.push(key);
            idx
        }
    }

    /// Update reading progress in RAM in O(1) without touching disk.
    pub fn set_progress(&mut self, path: &Path, page: usize) {
        if let Some(&idx) = self.by_path.get(path) {
            let max_page = self.entries[idx].page_count.saturating_sub(1);
            let clamped = page.min(max_page);
            if self.entries[idx].last_page != clamped {
                self.entries[idx].last_page = clamped;
                self.version = self.version.wrapping_add(1);
            }
        }
    }

    /// Remove an entry by path in O(1) amortized time using `swap_remove`.
    pub fn remove_by_path(&mut self, path: &Path) -> bool {
        let Some(idx) = self.by_path.remove(path) else {
            return false;
        };
        self.version = self.version.wrapping_add(1);
        self.entries.swap_remove(idx);
        self.search_keys.swap_remove(idx);
        if let Some(moved) = self.entries.get(idx) {
            self.by_path.insert(moved.path.clone(), idx);
        }
        true
    }

    /// Return entry indices matching `query` in O(N), sorted naturally by title.
    pub fn query_indices(&self, query: &str, ascending: bool) -> Vec<usize> {
        self.query_sorted(query, SortBy::Title, ascending, LibraryFilter::All, |_| (0, 0))
    }

    /// Return entry indices matching `query` and `filter`, sorted by `sort_by`.
    /// Accepts a zero-allocation `timestamp_of` lookup returning `(last_read, date_added)`.
    pub fn query_sorted(
        &self,
        query: &str,
        sort_by: SortBy,
        ascending: bool,
        filter: LibraryFilter,
        timestamp_of: impl Fn(&Path) -> (u64, u64),
    ) -> Vec<usize> {
        let trimmed = query.trim();
        let q: Cow<'_, str> = if trimmed.is_empty() {
            Cow::Borrowed("")
        } else if trimmed.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(trimmed.to_ascii_lowercase())
        } else {
            Cow::Borrowed(trimmed)
        };
        let mut keyed: Vec<(u64, usize)> = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                if !filter.matches(e) {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let (ref title_l, ref series_l) = self.search_keys[i];
                title_l.contains(q.as_ref())
                    || series_l.as_deref().is_some_and(|s| s.contains(q.as_ref()))
            })
            .map(|i| {
                let e = &self.entries[i];
                // Precompute sort keys once (Schwartzian transform) to avoid O(N log N) HashMap lookups.
                let key = match sort_by {
                    SortBy::Title => 0,
                    SortBy::LastRead => timestamp_of(&e.path).0,
                    SortBy::DateAdded => timestamp_of(&e.path).1,
                    SortBy::Progress => {
                        if e.last_page == 0 || e.page_count == 0 {
                            0
                        } else {
                            (((e.last_page + 1).min(e.page_count) * 10_000) / e.page_count) as u64
                        }
                    }
                };
                (key, i)
            })
            .collect();

        keyed.sort_by(|&(ka, a), &(kb, b)| {
            let ea = &self.entries[a];
            let eb = &self.entries[b];
            let ord = match sort_by {
                SortBy::Title => natural_cmp(&ea.title, &eb.title),
                SortBy::LastRead | SortBy::DateAdded | SortBy::Progress => {
                    ka.cmp(&kb).then_with(|| natural_cmp(&ea.title, &eb.title))
                }
            };
            if ascending { ord } else { ord.reverse() }
        });
        keyed.into_iter().map(|(_, i)| i).collect()
    }

    /// Return the previous or next volume in the same series (or parent folder), sorted naturally.
    /// Resolve the previous/next volume in the same series using canonical series grouping and ordering.
    pub fn adjacent_volume(&self, current_path: &Path, next: bool) -> Option<PathBuf> {
        let cur = self.get_by_path(current_path)?;
        let cur_key = canonical_series_key(&entry_series_display_name(cur));

        let mut peers: Vec<&LibraryEntry> = self
            .entries
            .iter()
            .filter(|e| canonical_series_key(&entry_series_display_name(e)) == cur_key)
            .collect();

        if peers.len() <= 1 {
            return None;
        }

        peers.sort_by(|a, b| cmp_entries_in_series(a, b));

        let pos = peers.iter().position(|e| e.path == current_path)?;
        let target_idx = if next {
            pos.checked_add(1).filter(|&i| i < peers.len())?
        } else {
            pos.checked_sub(1)?
        };
        Some(peers[target_idx].path.clone())
    }

    /// Update the series assignment for a volume in O(1).
    pub fn set_series(&mut self, path: &Path, series: Option<String>) {
        if let Some(&idx) = self.by_path.get(path) {
            self.search_keys[idx].1 = series.as_deref().map(str::to_ascii_lowercase);
            self.entries[idx].series = series;
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Group library entries by `series` (case-insensitive) or parent directory name in O(N log N).
    pub fn series_groups(&self, query: &str, ascending: bool) -> Vec<SeriesGroup> {
        self.series_groups_filtered(query, ascending, LibraryFilter::All)
    }

    pub fn series_groups_filtered(
        &self,
        query: &str,
        ascending: bool,
        filter: LibraryFilter,
    ) -> Vec<SeriesGroup> {
        let trimmed = query.trim();
        let q: Cow<'_, str> = if trimmed.is_empty() {
            Cow::Borrowed("")
        } else if trimmed.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(trimmed.to_ascii_lowercase())
        } else {
            Cow::Borrowed(trimmed)
        };
        let mut by_key: FxHashMap<String, (String, Vec<usize>)> = FxHashMap::default();

        for (idx, entry) in self.entries.iter().enumerate() {
            if !filter.matches(entry) {
                continue;
            }
            let group_name = entry_series_display_name(entry);
            let (ref title_l, _) = self.search_keys[idx];
            let key = canonical_series_key(&group_name);
            let group_l = group_name.to_ascii_lowercase();
            if !q.is_empty() && !group_l.contains(q.as_ref()) && !title_l.contains(q.as_ref()) {
                continue;
            }
            if let Some((_, indices)) = by_key.get_mut(&key) {
                indices.push(idx);
            } else {
                by_key.insert(key, (group_name.into_owned(), vec![idx]));
            }
        }

        let mut groups: Vec<SeriesGroup> = by_key
            .into_values()
            .map(|(name, mut entry_indices)| {
                entry_indices
                    .sort_by(|&a, &b| cmp_entries_in_series(&self.entries[a], &self.entries[b]));
                let cover_path = self.entries[entry_indices[0]].path.clone();
                let total_pages = entry_indices.iter().map(|&i| self.entries[i].page_count).sum();
                let read_pages = entry_indices
                    .iter()
                    .map(|&i| {
                        let e = &self.entries[i];
                        if e.last_page > 0 {
                            (e.last_page + 1).min(e.page_count)
                        } else {
                            0
                        }
                    })
                    .sum();
                SeriesGroup {
                    name,
                    entry_indices,
                    cover_path,
                    total_pages,
                    read_pages,
                }
            })
            .collect();

        groups.sort_by(|a, b| {
            let ord = natural_cmp(&a.name, &b.name);
            if ascending { ord } else { ord.reverse() }
        });
        groups
    }

    /// Collect a single [`SeriesGroup`] matching `name` without grouping unrelated series.
    pub fn series_group_by_name(&self, name: &str) -> Option<SeriesGroup> {
        let target_key = canonical_series_key(name);
        let mut entry_indices = Vec::new();
        let mut total_pages = 0usize;
        let mut read_pages = 0usize;
        let mut display_name: Option<String> = None;
        for (idx, entry) in self.entries.iter().enumerate() {
            let group_name = entry_series_display_name(entry);
            if canonical_series_key(&group_name) == target_key {
                if display_name.is_none() {
                    display_name = Some(group_name.into_owned());
                }
                entry_indices.push(idx);
                total_pages += entry.page_count;
                if entry.last_page > 0 {
                    read_pages += (entry.last_page + 1).min(entry.page_count);
                }
            }
        }
        if entry_indices.is_empty() {
            return None;
        }
        entry_indices.sort_by(|&a, &b| cmp_entries_in_series(&self.entries[a], &self.entries[b]));
        let cover_path = self.entries[entry_indices[0]].path.clone();
        Some(SeriesGroup {
            name: display_name.unwrap_or_else(|| name.to_owned()),
            cover_path,
            entry_indices,
            total_pages,
            read_pages,
        })
    }
}

/// Aggregated series/directory group for the library grid and details view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesGroup {
    pub name: String,
    pub entry_indices: Vec<usize>,
    pub cover_path: PathBuf,
    pub total_pages: usize,
    pub read_pages: usize,
}

/// Iteratively scan `root` for `.cbz` files in O(N), following symlinks safely with cycle detection.
/// Uses `(dev, ino)` on Unix to avoid calling `fs::canonicalize()` on every directory.
pub fn scan_cbz_folder(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    #[cfg(unix)]
    let mut visited: HashSet<(u64, u64)> = HashSet::new();
    #[cfg(not(unix))]
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let Ok(meta) = fs::metadata(&dir) else {
                continue;
            };
            if !visited.insert((meta.dev(), meta.ino())) {
                continue;
            }
        }
        #[cfg(not(unix))]
        {
            let Ok(canon) = fs::canonicalize(&dir) else {
                continue;
            };
            if !visited.insert(canon) {
                continue;
            }
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let is_dir = ft.is_dir() || (ft.is_symlink() && path.is_dir());
            if is_dir {
                stack.push(path);
            } else {
                let is_file = ft.is_file() || (ft.is_symlink() && path.is_file());
                if is_file
                    && path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("cbz"))
                {
                    found.push(path);
                }
            }
        }
    }

    // Precompute string keys once to avoid O(N log N) `to_string_lossy()` allocations.
    let mut keyed: Vec<(String, PathBuf)> = found
        .into_iter()
        .map(|p| {
            let key = p.to_string_lossy().into_owned();
            (key, p)
        })
        .collect();
    keyed.sort_by(|(ka, _), (kb, _)| natural_cmp(ka, kb));
    keyed.into_iter().map(|(_, p)| p).collect()
}

/// Extract `<Title>` and `<Series>` from `ComicInfo.xml` in O(N).
pub fn parse_comic_info(xml: &str) -> (Option<String>, Option<String>) {
    let meta = parse_comic_info_metadata(xml);
    (meta.title, meta.series)
}

/// Extract rich comic metadata from `ComicInfo.xml` in O(N), lowercasing the XML once.
pub fn parse_comic_info_metadata(xml: &str) -> ComicMetadata {
    let lower = xml.to_ascii_lowercase();
    ComicMetadata {
        title: extract_tag(xml, &lower, "title"),
        series: extract_tag(xml, &lower, "series"),
        number: extract_tag(xml, &lower, "number"),
        summary: extract_tag(xml, &lower, "summary"),
        writer: extract_tag(xml, &lower, "writer"),
        penciller: extract_tag(xml, &lower, "penciller"),
        publisher: extract_tag(xml, &lower, "publisher"),
        genre: extract_tag(xml, &lower, "genre"),
        year: extract_tag(xml, &lower, "year").and_then(|y| y.parse::<u32>().ok()),
        web: extract_tag(xml, &lower, "web"),
        notes: extract_tag(xml, &lower, "notes"),
    }
}

fn decode_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded: Option<char> = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn extract_tag(xml: &str, lower: &str, tag_lower: &str) -> Option<String> {
    let open_prefix = format!("<{tag_lower}");
    let close = format!("</{tag_lower}>");

    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(&open_prefix) {
        let pos = search_from + rel;
        // Skip matches inside XML comments `<!-- ... -->`.
        if let Some(comment_rel) = lower[search_from..pos].find("<!--") {
            let comment_start = search_from + comment_rel + 4;
            let end_rel = lower[comment_start..].find("-->")?;
            search_from = comment_start + end_rel + 3;
            continue;
        }
        let after_name = pos + open_prefix.len();
        let next_byte = xml.as_bytes().get(after_name).copied()?;
        // Ensure exact tag name match (followed by '>' or whitespace/attributes).
        if !matches!(next_byte, b'>' | b' ' | b'\t' | b'\r' | b'\n') {
            search_from = after_name;
            continue;
        }
        let gt_rel = xml[after_name..].find('>')?;
        if gt_rel > 0 && xml.as_bytes()[after_name + gt_rel - 1] == b'/' {
            // Self-closing tag `<Tag .../>`
            search_from = after_name + gt_rel + 1;
            continue;
        }
        let start = after_name + gt_rel + 1;
        let end = lower[start..].find(&close)? + start;
        let mut val = xml[start..end].trim();
        if let Some(inner) = val
            .strip_prefix("<![CDATA[")
            .and_then(|s| s.strip_suffix("]]>"))
        {
            val = inner.trim();
        }
        if !val.is_empty() {
            return Some(decode_xml_entities(val));
        }
        search_from = end + close.len();
    }
    None
}

/// Normalize a manual series name (trimmed, repeated whitespace collapsed).
/// Returns `None` if empty or whitespace-only.
pub fn normalize_series_name(raw: &str) -> Option<String> {
    let mut out = String::new();
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Strip parenthesized/bracketed release tags like `(Digital)` or `[Group]`.
fn strip_release_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    for ch in raw.chars() {
        match ch {
            '(' => depth_paren += 1,
            ')' => depth_paren = depth_paren.saturating_sub(1),
            '[' => depth_bracket += 1,
            ']' => depth_bracket = depth_bracket.saturating_sub(1),
            _ if depth_paren == 0 && depth_bracket == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

const VOLUME_CHAPTER_MARKERS: &[&str] = &[
    "volume ", "volume", "vol. ", "vol.", "vol ", "vol", "omnibus ", "tome ", "book ", "book",
    "bk. ", "bk.", "bk ", "part ", "part", "pt. ", "pt.", "pt ", "issue ", "issue", "no. ", "no.",
    "episode ", "ep. ", "ep ", "chapter ", "chapter", "ch. ", "ch.", "ch ", "ch", "v. ", "v.",
    "v", "c. ", "c.", "c", "#", "第",
];

/// Canonical case- and punctuation-insensitive key used to merge equivalent series names
/// (e.g. `"Berserk:"`, `"berserk"`, `"Berserk"` all map to `"berserk"`).
pub fn canonical_series_key(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_space = true;
    for ch in name.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        } else if !last_space && (ch.is_whitespace() || matches!(ch, '_' | '-' | '–' | '—' | ':' | '.'))
        {
            out.push(' ');
            last_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() {
        name.trim().to_ascii_lowercase()
    } else {
        out
    }
}

/// Replace filename underscores and dots (when not between digits) with spaces so
/// titles like `"Naruto_Vol_01"` or `"Bleach.v03"` infer cleanly.
fn normalize_separators_for_inference(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    for (i, &ch) in chars.iter().enumerate() {
        if ch == '_' {
            out.push(' ');
        } else if ch == '.' {
            let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
            let next_digit = i + 1 < chars.len() && chars[i + 1].is_ascii_digit();
            if prev_digit && next_digit {
                out.push('.');
            } else {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_leading_number_f64(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    let mut end = 0usize;
    let mut seen_dot = false;
    for (i, ch) in trimmed.char_indices() {
        if ch.is_ascii_digit() {
            end = i + ch.len_utf8();
        } else if ch == '.' && !seen_dot && end > 0 {
            seen_dot = true;
            end = i + 1;
        } else {
            break;
        }
    }
    let slice = trimmed[..end].trim_end_matches('.');
    if slice.is_empty() {
        return None;
    }
    slice.parse::<f64>().ok().filter(|&n| n.is_finite() && n > 0.0)
}

/// Extract a numeric volume/chapter sort key from `meta.number` or `title` (`12.5` > `12`).
pub fn entry_sort_number(entry: &LibraryEntry) -> Option<f64> {
    if let Some(num) = entry.meta.number.as_deref()
        && let Some(n) = parse_leading_number_f64(num)
    {
        return Some(n);
    }
    let cleaned = strip_release_tags(&entry.title);
    let lower = cleaned.to_ascii_lowercase();
    for &marker in VOLUME_CHAPTER_MARKERS {
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(marker) {
            let pos = from + rel;
            let before_ok = pos == 0 || !lower.as_bytes()[pos - 1].is_ascii_alphanumeric();
            let after = pos + marker.len();
            if before_ok
                && let Some(n) = parse_leading_number_f64(&lower[after..])
            {
                return Some(n);
            }
            from = after;
        }
    }
    // Fallback: last standalone 1-3 digit number (skips 4-digit release years like 1989).
    let mut last: Option<f64> = None;
    let mut i = 0usize;
    let bytes = lower.as_bytes();
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Some(n) = parse_leading_number_f64(&lower[start..i]) {
                let int_part = n.trunc() as u64;
                if !(1900..=2100).contains(&int_part) {
                    last = Some(n);
                }
            }
        } else {
            i += 1;
        }
    }
    last
}

/// Compare two volumes within a series: numeric volume/chapter order first, then natural title.
pub fn cmp_entries_in_series(a: &LibraryEntry, b: &LibraryEntry) -> std::cmp::Ordering {
    match (entry_sort_number(a), entry_sort_number(b)) {
        (Some(na), Some(nb)) => na
            .partial_cmp(&nb)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| natural_cmp(&a.title, &b.title)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => natural_cmp(&a.title, &b.title),
    }
}

/// Infer the base series name from a volume/chapter title when `ComicInfo.xml` `<Series>` is absent.
/// Returns `None` if the title is purely numeric/chapter (e.g. `"01"`, `"Ch. 03"`).
pub fn infer_series_name_from_title(title: &str) -> Option<String> {
    let cleaned = normalize_separators_for_inference(&strip_release_tags(title));
    let lower = cleaned.to_ascii_lowercase();

    let mut cut: Option<usize> = None;
    for &marker in VOLUME_CHAPTER_MARKERS {
        let mut from = 0usize;
        while let Some(rel) = lower[from..].find(marker) {
            let pos = from + rel;
            let before_ok = pos == 0 || !lower.as_bytes()[pos - 1].is_ascii_alphanumeric();
            let after = pos + marker.len();
            if before_ok && parse_leading_number_f64(&lower[after..]).is_some() {
                cut = Some(cut.map_or(pos, |c| c.min(pos)));
            }
            from = after;
        }
    }

    let base_raw = if let Some(idx) = cut {
        &cleaned[..idx]
    } else {
        // Strip a single trailing standalone 1-3 digit volume number separated by space or dash
        // (e.g. "One Piece 01", "Berserk-02", "Akira - 03").
        let trimmed = cleaned.trim_end();
        if let Some((head, tail)) = trimmed.rsplit_once([' ', '-', '–', '—'])
            && !head.trim_end().is_empty()
            && let Some(n) = parse_leading_number_f64(tail)
            && !(1900..=2100).contains(&(n.trunc() as u64))
            && tail.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        {
            head
        } else {
            return None;
        }
    };

    let base = base_raw
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '—' | '_' | '.' | ':'));
    if base.chars().filter(|c| c.is_alphanumeric()).count() >= 2
        && base.chars().any(char::is_alphabetic)
    {
        Some(base.to_owned())
    } else {
        None
    }
}

/// Canonical display name for the series an entry belongs to:
/// 1. Explicit `entry.series` (`ComicInfo.xml` or user's **Set Series…** override).
/// 2. Inferred series name from the volume title (groups flat folders like `~/Downloads` properly).
/// 3. Parent directory name when the title is purely numeric/chapter (e.g. `Manga/Akira/01.cbz`).
/// 4. The entry title itself so unrelated standalone books never collapse into `"Downloads"`.
pub fn entry_series_display_name(entry: &LibraryEntry) -> Cow<'_, str> {
    if let Some(series) = entry.series.as_deref().filter(|s| !s.trim().is_empty()) {
        return Cow::Borrowed(series);
    }
    if let Some(inferred) = infer_series_name_from_title(&entry.title) {
        return Cow::Owned(inferred);
    }
    let title_has_words = entry.title.chars().any(|c| c.is_alphabetic())
        && entry.title.chars().filter(|c| c.is_alphanumeric()).count() >= 4;
    if !title_has_words
        && let Some(dir) = entry
            .path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|s| !s.trim().is_empty())
    {
        return Cow::Borrowed(dir);
    }
    Cow::Borrowed(entry.title.as_str())
}

/// Format a UNIX epoch timestamp (seconds) as a concise UTC `YYYY-MM-DD HH:MM UTC` string
/// using native `rune_core::time::LocalTime`.
pub fn format_utc_timestamp(epoch_secs: u64) -> String {
    if epoch_secs == 0 {
        return "Never".to_owned();
    }
    let epoch_ms = i64::try_from(epoch_secs)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000);
    let t = rune_core::time::LocalTime::at_offset(epoch_ms, 0);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        t.year, t.month, t.day, t.hour, t.minute
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_index_upsert_progress_and_query_work_in_o_1_and_o_n() {
        let mut lib = LibraryIndex::default();
        lib.upsert(LibraryEntry {
            path: PathBuf::from("/manga/vol_10.cbz"),
            title: "Vol 10".into(),
            series: Some("Ruka".into()),
            page_count: 24,
            last_page: 0,
            ..Default::default()
        });
        lib.upsert(LibraryEntry {
            path: PathBuf::from("/manga/vol_2.cbz"),
            title: "Vol 2".into(),
            series: Some("Ruka".into()),
            page_count: 20,
            last_page: 0,
            ..Default::default()
        });

        lib.set_progress(Path::new("/manga/vol_2.cbz"), 15);
        assert_eq!(lib.get(1).map(|e| e.last_page), Some(15));

        let asc = lib.query_indices("ruka", true);
        assert_eq!(asc, vec![1, 0]);
        let desc = lib.query_indices("", false);
        assert_eq!(desc, vec![0, 1]);

        assert_eq!(
            lib.adjacent_volume(Path::new("/manga/vol_2.cbz"), true),
            Some(PathBuf::from("/manga/vol_10.cbz"))
        );
        assert_eq!(
            lib.adjacent_volume(Path::new("/manga/vol_10.cbz"), false),
            Some(PathBuf::from("/manga/vol_2.cbz"))
        );
        assert_eq!(lib.adjacent_volume(Path::new("/manga/vol_10.cbz"), true), None);

        let groups = lib.series_groups("", true);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "Ruka");
        assert_eq!(groups[0].entry_indices, vec![1, 0]);
        assert_eq!(groups[0].total_pages, 44);
        assert_eq!(groups[0].read_pages, 16);
    }

    #[test]
    fn parses_comic_info_title_and_series() {
        let xml = "<ComicInfo><Series>Dungeon</Series><Title>Chapter 1</Title></ComicInfo>";
        assert_eq!(
            parse_comic_info(xml),
            (Some("Chapter 1".into()), Some("Dungeon".into()))
        );
    }

    #[test]
    fn normalizes_series_and_merges_groups_case_insensitively() {
        assert_eq!(normalize_series_name("   "), None);
        assert_eq!(
            normalize_series_name("  One   Piece  "),
            Some("One Piece".to_owned())
        );

        let mut idx = LibraryIndex::default();
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/a/v1.cbz"),
            title: "Vol 1".into(),
            series: Some("One Piece".into()),
            page_count: 10,
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/b/v2.cbz"),
            title: "Vol 2".into(),
            series: Some("one piece".into()),
            page_count: 12,
            ..Default::default()
        });
        let groups = idx.series_groups("", true);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].entry_indices.len(), 2);

        idx.set_series(Path::new("/b/v2.cbz"), Some("Bleach".into()));
        assert_eq!(idx.series_groups("", true).len(), 2);
        assert_eq!(format_utc_timestamp(0), "Never");
        assert_eq!(format_utc_timestamp(1_700_000_000), "2023-11-14 22:13 UTC");
    }

    #[test]
    fn parses_rich_comic_info_metadata() {
        let xml = r#"<ComicInfo>
            <title lang="en">Vol 1</title>
            <Series><![CDATA[Ruka & Friends]]></Series>
            <Number>1.5</Number>
            <Summary>A &lt;great&gt; story</Summary>
            <Writer>Jane Doe</Writer>
            <Penciller>John Smith</Penciller>
            <Publisher>Indie</Publisher>
            <Genre>Action, Drama</Genre>
            <Year>2025</Year>
        </ComicInfo>"#;
        let meta = parse_comic_info_metadata(xml);
        assert_eq!(meta.title.as_deref(), Some("Vol 1"));
        assert_eq!(meta.series.as_deref(), Some("Ruka & Friends"));
        assert_eq!(meta.number.as_deref(), Some("1.5"));
        assert_eq!(meta.summary.as_deref(), Some("A <great> story"));
        assert_eq!(meta.writer.as_deref(), Some("Jane Doe"));
        assert_eq!(meta.penciller.as_deref(), Some("John Smith"));
        assert_eq!(meta.publisher.as_deref(), Some("Indie"));
        assert_eq!(meta.genre.as_deref(), Some("Action, Drama"));
        assert_eq!(meta.year, Some(2025));
    }

    #[test]
    fn progress_sort_treats_all_unread_books_equally() {
        let mut idx = LibraryIndex::default();
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/a/short_unread.cbz"),
            title: "Alpha".into(),
            page_count: 10,
            last_page: 0,
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/a/long_unread.cbz"),
            title: "Beta".into(),
            page_count: 200,
            last_page: 0,
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/a/started.cbz"),
            title: "Gamma".into(),
            page_count: 200,
            last_page: 5,
            ..Default::default()
        });
        let asc = idx.query_sorted("", SortBy::Progress, true, LibraryFilter::All, |_| (0, 0));
        // Alpha and Beta both score 0 (tie-broken by title), Gamma is ahead of both.
        assert_eq!(asc, vec![0, 1, 2]);
    }

    #[test]
    fn swap_remove_keeps_index_and_search_keys_consistent() {
        let mut idx = LibraryIndex::default();
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/a/one.cbz"),
            title: "One".into(),
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/a/two.cbz"),
            title: "Two".into(),
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/a/three.cbz"),
            title: "Three".into(),
            ..Default::default()
        });
        assert!(idx.remove_by_path(Path::new("/a/one.cbz")));
        assert_eq!(idx.len(), 2);
        assert!(idx.get_by_path(Path::new("/a/one.cbz")).is_none());
        assert_eq!(
            idx.get_by_path(Path::new("/a/three.cbz")).map(|e| e.title.as_str()),
            Some("Three")
        );
        let q = idx.query_indices("three", true);
        assert_eq!(q.len(), 1);
        assert_eq!(idx.get(q[0]).map(|e| e.title.as_str()), Some("Three"));
    }

    #[test]
    fn series_groups_filtered_and_lookup_by_name_match_filter_state() {
        let mut idx = LibraryIndex::default();
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/manga/Alpha/vol1.cbz"),
            title: "Alpha Vol 1".into(),
            series: Some("Alpha".into()),
            page_count: 100,
            last_page: 25,
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/manga/Beta/vol1.cbz"),
            title: "Beta Vol 1".into(),
            series: Some("Beta".into()),
            page_count: 50,
            last_page: 0,
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/manga/Gamma/vol1.cbz"),
            title: "Gamma Vol 1".into(),
            series: Some("Gamma".into()),
            page_count: 40,
            last_page: 39,
            ..Default::default()
        });

        let reading = idx.series_groups_filtered("", true, LibraryFilter::Reading);
        assert_eq!(reading.len(), 1);
        assert_eq!(reading[0].name, "Alpha");

        let unread = idx.series_groups_filtered("", true, LibraryFilter::Unread);
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].name, "Beta");

        let completed = idx.series_groups_filtered("", true, LibraryFilter::Completed);
        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].name, "Gamma");

        let single = idx.series_group_by_name("alpha").expect("alpha series");
        assert_eq!(single.entry_indices.len(), 1);
        assert_eq!(single.total_pages, 100);
        assert_eq!(single.read_pages, 26);
        assert_eq!(
            idx.series_group_by_name("beta").expect("beta series").read_pages,
            0
        );
        assert!(idx.series_group_by_name("Missing").is_none());

        // Single-page unread archive must match Unread only, not Completed.
        let one_page = LibraryEntry {
            path: PathBuf::from("/manga/one.cbz"),
            title: "One Page".into(),
            page_count: 1,
            last_page: 0,
            ..Default::default()
        };
        assert!(LibraryFilter::Unread.matches(&one_page));
        assert!(!LibraryFilter::Completed.matches(&one_page));
    }

    #[test]
    fn infers_series_in_flat_folders_and_sorts_volumes_numerically() {
        let mut idx = LibraryIndex::default();
        for (file, title) in [
            ("berserk_v10.cbz", "Berserk v10"),
            ("berserk_v02.cbz", "Berserk v02 (Digital) [Group]"),
            ("berserk_v12.5.cbz", "Berserk v12.5"),
            ("berserk_v01.cbz", "Berserk v01"),
            ("akira_01.cbz", "Akira 01"),
            ("lone_wolf.cbz", "Lone Wolf"),
        ] {
            idx.upsert(LibraryEntry {
                path: PathBuf::from(format!("/home/user/Downloads/{file}")),
                title: title.into(),
                series: None,
                page_count: 100,
                ..Default::default()
            });
        }
        // Purely numeric filenames in a dedicated folder fall back to folder name.
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/manga/Blame/01.cbz"),
            title: "01".into(),
            series: None,
            page_count: 50,
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/manga/Blame/02.cbz"),
            title: "02".into(),
            series: None,
            page_count: 50,
            ..Default::default()
        });

        let groups = idx.series_groups("", true);
        let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, vec!["Akira", "Berserk", "Blame", "Lone Wolf"]);

        let berserk = idx.series_group_by_name("Berserk").expect("berserk group");
        let titles: Vec<&str> = berserk
            .entry_indices
            .iter()
            .filter_map(|&i| idx.get(i).map(|e| e.title.as_str()))
            .collect();
        assert_eq!(
            titles,
            vec![
                "Berserk v01",
                "Berserk v02 (Digital) [Group]",
                "Berserk v10",
                "Berserk v12.5",
            ]
        );
        let blame = idx.series_group_by_name("Blame").expect("blame group");
        assert_eq!(blame.entry_indices.len(), 2);
    }

    #[test]
    fn comic_info_skips_comments_and_decodes_numeric_entities() {
        let xml = r#"<ComicInfo>
            <!-- <Title>Fake Comment Title</Title> -->
            <Title></Title>
            <Title>Hero&#39;s &#x26; Friend</Title>
        </ComicInfo>"#;
        let meta = parse_comic_info_metadata(xml);
        assert_eq!(meta.title.as_deref(), Some("Hero's & Friend"));
    }

    #[test]
    fn adjacent_volume_matches_series_case_insensitively() {
        let mut idx = LibraryIndex::default();
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/a/v1.cbz"),
            title: "Vol 1".into(),
            series: Some("Dungeon".into()),
            page_count: 10,
            ..Default::default()
        });
        idx.upsert(LibraryEntry {
            path: PathBuf::from("/b/v2.cbz"),
            title: "Vol 2".into(),
            series: Some("dungeon".into()),
            page_count: 10,
            ..Default::default()
        });
        assert_eq!(
            idx.adjacent_volume(Path::new("/a/v1.cbz"), true),
            Some(PathBuf::from("/b/v2.cbz"))
        );
    }

    #[test]
    fn infer_series_handles_underscores_dots_dashes_and_punctuation() {
        assert_eq!(infer_series_name_from_title("Naruto_Vol_01").as_deref(), Some("Naruto"));
        assert_eq!(infer_series_name_from_title("Bleach.v03").as_deref(), Some("Bleach"));
        assert_eq!(infer_series_name_from_title("Berserk-02").as_deref(), Some("Berserk"));
        assert_eq!(infer_series_name_from_title("Akira Omnibus 01").as_deref(), Some("Akira"));
        assert_eq!(infer_series_name_from_title("Vagabond Book 3").as_deref(), Some("Vagabond"));
        assert_eq!(canonical_series_key("Berserk:"), canonical_series_key("berserk"));
        assert_eq!(canonical_series_key("One_Piece - "), canonical_series_key("One Piece"));

        let mut idx = LibraryIndex::default();
        for (p, t) in [
            ("/d/naruto_1.cbz", "Naruto_Vol_01"),
            ("/d/naruto_2.cbz", "Naruto Vol 02"),
            ("/d/naruto_3.cbz", "Naruto-03"),
        ] {
            idx.upsert(LibraryEntry {
                path: PathBuf::from(p),
                title: t.into(),
                series: None,
                page_count: 20,
                ..Default::default()
            });
        }
        let groups = idx.series_groups("", true);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].entry_indices.len(), 3);
    }
}
