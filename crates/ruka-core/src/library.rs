//! Local CBZ library index, folder scanner, and `ComicInfo.xml` metadata extractor.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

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

/// O(1)-indexed local library store.
#[derive(Debug, Default, Clone)]
pub struct LibraryIndex {
    entries: Vec<LibraryEntry>,
    by_path: HashMap<PathBuf, usize>,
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
            by_path: HashMap::with_capacity(entries.len()),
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
        if let Some(&idx) = self.by_path.get(&entry.path) {
            let preserved_page = self.entries[idx].last_page.min(entry.page_count.saturating_sub(1));
            self.entries[idx] = LibraryEntry {
                last_page: entry.last_page.max(preserved_page),
                ..entry
            };
            idx
        } else {
            let idx = self.entries.len();
            self.by_path.insert(entry.path.clone(), idx);
            self.entries.push(entry);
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

    /// Remove an entry by path in O(N) and rebuild index map.
    pub fn remove_by_path(&mut self, path: &Path) -> bool {
        let Some(&idx) = self.by_path.get(path) else {
            return false;
        };
        self.version = self.version.wrapping_add(1);
        self.entries.remove(idx);
        self.by_path.clear();
        for (i, e) in self.entries.iter().enumerate() {
            self.by_path.insert(e.path.clone(), i);
        }
        true
    }

    /// Return entry indices matching `query` in O(N), sorted naturally by title.
    pub fn query_indices(&self, query: &str, ascending: bool) -> Vec<usize> {
        self.query_sorted(query, SortBy::Title, ascending, LibraryFilter::All, &HashMap::new())
    }

    /// Return entry indices matching `query` and `filter`, sorted by `sort_by`.
    pub fn query_sorted(
        &self,
        query: &str,
        sort_by: SortBy,
        ascending: bool,
        filter: LibraryFilter,
        timestamps: &HashMap<PathBuf, (u64, u64)>,
    ) -> Vec<usize> {
        let q = query.trim().to_ascii_lowercase();
        let mut out: Vec<usize> = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                let matches_filter = match filter {
                    LibraryFilter::All => true,
                    LibraryFilter::Unread => e.last_page == 0,
                    LibraryFilter::Reading => {
                        e.last_page > 0 && e.last_page + 1 < e.page_count.max(1)
                    }
                    LibraryFilter::Completed => {
                        e.page_count > 0 && e.last_page + 1 >= e.page_count
                    }
                };
                if !matches_filter {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                e.title.to_ascii_lowercase().contains(&q)
                    || e.series
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
            })
            .collect();

        out.sort_by(|&a, &b| {
            let ea = &self.entries[a];
            let eb = &self.entries[b];
            let ord = match sort_by {
                SortBy::Title => natural_cmp(&ea.title, &eb.title),
                SortBy::LastRead => {
                    let ta = timestamps.get(&ea.path).map_or(0, |t| t.0);
                    let tb = timestamps.get(&eb.path).map_or(0, |t| t.0);
                    ta.cmp(&tb).then_with(|| natural_cmp(&ea.title, &eb.title))
                }
                SortBy::DateAdded => {
                    let ta = timestamps.get(&ea.path).map_or(0, |t| t.1);
                    let tb = timestamps.get(&eb.path).map_or(0, |t| t.1);
                    ta.cmp(&tb).then_with(|| natural_cmp(&ea.title, &eb.title))
                }
                SortBy::Progress => {
                    let pa = ((ea.last_page + 1) * 10_000)
                        .checked_div(ea.page_count)
                        .unwrap_or(0);
                    let pb = ((eb.last_page + 1) * 10_000)
                        .checked_div(eb.page_count)
                        .unwrap_or(0);
                    pa.cmp(&pb).then_with(|| natural_cmp(&ea.title, &eb.title))
                }
            };
            if ascending { ord } else { ord.reverse() }
        });
        out
    }

    /// Return the previous or next volume in the same series (or parent folder), sorted naturally.
    pub fn adjacent_volume(&self, current_path: &Path, next: bool) -> Option<PathBuf> {
        let cur = self.get_by_path(current_path)?;
        let cur_series = cur.series.as_deref().filter(|s| !s.is_empty());
        let cur_dir = current_path.parent();

        let mut peers: Vec<&LibraryEntry> = self
            .entries
            .iter()
            .filter(|e| {
                if let Some(series) = cur_series {
                    e.series.as_deref() == Some(series)
                } else {
                    e.path.parent() == cur_dir
                }
            })
            .collect();

        if peers.len() <= 1 {
            return None;
        }

        peers.sort_by(|a, b| {
            let num_a = a.meta.number.as_deref().unwrap_or(&a.title);
            let num_b = b.meta.number.as_deref().unwrap_or(&b.title);
            natural_cmp(num_a, num_b).then_with(|| natural_cmp(&a.title, &b.title))
        });

        let pos = peers.iter().position(|e| e.path == current_path)?;
        let target_idx = if next {
            pos.checked_add(1).filter(|&i| i < peers.len())?
        } else {
            pos.checked_sub(1)?
        };
        Some(peers[target_idx].path.clone())
    }

    /// Group library entries by `series` (or parent directory name) in O(N log N).
    pub fn series_groups(&self, query: &str, ascending: bool) -> Vec<SeriesGroup> {
        let q = query.trim().to_ascii_lowercase();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();

        for (idx, entry) in self.entries.iter().enumerate() {
            let group_name = entry
                .series
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    entry
                        .path
                        .parent()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| entry.title.clone());

            if !q.is_empty() {
                let matches = group_name.to_ascii_lowercase().contains(&q)
                    || entry.title.to_ascii_lowercase().contains(&q);
                if !matches {
                    continue;
                }
            }
            by_name.entry(group_name).or_default().push(idx);
        }

        let mut groups: Vec<SeriesGroup> = by_name
            .into_iter()
            .map(|(name, mut entry_indices)| {
                entry_indices.sort_by(|&a, &b| {
                    let ea = &self.entries[a];
                    let eb = &self.entries[b];
                    let na = ea.meta.number.as_deref().unwrap_or(&ea.title);
                    let nb = eb.meta.number.as_deref().unwrap_or(&eb.title);
                    natural_cmp(na, nb).then_with(|| natural_cmp(&ea.title, &eb.title))
                });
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
pub fn scan_cbz_folder(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(canon) = fs::canonicalize(&dir) else {
            continue;
        };
        if !visited.insert(canon) {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cbz"))
            {
                found.push(path);
            }
        }
    }

    found.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
    found
}

/// Extract `<Title>` and `<Series>` from `ComicInfo.xml` in O(N).
pub fn parse_comic_info(xml: &str) -> (Option<String>, Option<String>) {
    let meta = parse_comic_info_metadata(xml);
    (meta.title, meta.series)
}

/// Extract rich comic metadata from `ComicInfo.xml` in O(N).
pub fn parse_comic_info_metadata(xml: &str) -> ComicMetadata {
    ComicMetadata {
        title: extract_tag(xml, "Title"),
        series: extract_tag(xml, "Series"),
        number: extract_tag(xml, "Number"),
        summary: extract_tag(xml, "Summary"),
        writer: extract_tag(xml, "Writer"),
        penciller: extract_tag(xml, "Penciller"),
        publisher: extract_tag(xml, "Publisher"),
        genre: extract_tag(xml, "Genre"),
        year: extract_tag(xml, "Year").and_then(|y| y.parse::<u32>().ok()),
    }
}

fn decode_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let val = xml[start..end].trim();
    (!val.is_empty()).then(|| decode_xml_entities(val))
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
    fn parses_rich_comic_info_metadata() {
        let xml = r#"<ComicInfo>
            <Title>Vol 1</Title>
            <Series>Ruka &amp; Friends</Series>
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
}
