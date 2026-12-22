//! Zero-extraction CBZ (ZIP) archive reader.

use crate::image_format::ImageFormat;
use std::cmp::Ordering;
use std::io::{Read, Seek};
use std::path::Path;
use thiserror::Error;
use zip::ZipArchive;

/// Maximum uncompressed size allowed for a single comic page (128 MiB) to guard against zip bombs.
pub const MAX_PAGE_BYTES: u64 = 128 * 1024 * 1024;
/// Initial page buffer pre-allocation cap (8 MiB) to guard against lying ZIP size headers.
pub const INITIAL_PAGE_BUF_CAPACITY: usize = 8 * 1024 * 1024;
/// Maximum uncompressed size allowed for `ComicInfo.xml` metadata (2 MiB).
pub const MAX_METADATA_BYTES: u64 = 2 * 1024 * 1024;

/// Errors returned when opening or streaming pages from a CBZ archive.
#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("page index {index} out of bounds (total pages: {total})")]
    PageOutOfBounds { index: usize, total: usize },
    #[error("archive entry exceeds maximum allowed size ({limit} bytes)")]
    EntryTooLarge { limit: u64 },
    #[error("CBZ archive contains no readable image pages")]
    EmptyArchive,
}

/// Metadata extracted from a CBZ archive (e.g. `ComicInfo.xml`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveMetadata {
    pub comic_info_xml: Option<String>,
}

/// Indexed page descriptor inside a CBZ archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageEntry {
    pub name: String,
    pub format: ImageFormat,
    zip_index: usize,
}

/// Zero-extraction CBZ (ZIP) archive reader that caches the sorted page index in memory.
pub struct CbzArchive<R: Read + Seek> {
    zip: ZipArchive<R>,
    pages: Vec<PageEntry>,
    comic_info_index: Option<usize>,
}

impl<R: Read + Seek> CbzArchive<R> {
    /// Open a CBZ stream, indexing and naturally sorting all supported image entries without extracting.
    pub fn open(reader: R) -> Result<Self, ArchiveError> {
        let mut zip = ZipArchive::new(reader)?;
        let mut pages = Vec::with_capacity(zip.len());
        let mut comic_info_index = None;
        let mut comic_info_is_root = false;

        for idx in 0..zip.len() {
            let entry = zip.by_index_raw(idx)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name();
            if is_ignored_entry(name) {
                continue;
            }
            if is_comic_info(name) {
                let is_root = !name.contains('/') && !name.contains('\\');
                if comic_info_index.is_none() || (is_root && !comic_info_is_root) {
                    comic_info_index = Some(idx);
                    comic_info_is_root = is_root;
                }
                continue;
            }
            if let Some(format) = ImageFormat::from_path(name) {
                pages.push(PageEntry {
                    name: name.to_owned(),
                    format,
                    zip_index: idx,
                });
            }
        }

        if pages.is_empty() {
            return Err(ArchiveError::EmptyArchive);
        }

        pages.sort_by(|a, b| natural_cmp(&a.name, &b.name));

        Ok(Self {
            zip,
            pages,
            comic_info_index,
        })
    }

    /// Total number of readable image pages in natural reading order.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Indexed page metadata for `index`.
    pub fn page_entry(&self, index: usize) -> Option<&PageEntry> {
        self.pages.get(index)
    }

    /// Index of the cover page (defaults to the first page).
    pub fn cover_page_index(&self) -> usize {
        0
    }

    /// Stream raw encoded image bytes for `index` without extracting the archive to disk.
    pub fn read_page_bytes(&mut self, index: usize) -> Result<Vec<u8>, ArchiveError> {
        let zip_idx = self
            .pages
            .get(index)
            .ok_or(ArchiveError::PageOutOfBounds {
                index,
                total: self.pages.len(),
            })?
            .zip_index;

        let file = self.zip.by_index(zip_idx)?;
        let declared = file.size().min(MAX_PAGE_BYTES) as usize;
        read_bounded_bytes(file, MAX_PAGE_BYTES, declared.min(INITIAL_PAGE_BUF_CAPACITY))
    }

    /// Read optional `ComicInfo.xml` metadata if present in the CBZ.
    pub fn read_metadata(&mut self) -> Result<ArchiveMetadata, ArchiveError> {
        let Some(idx) = self.comic_info_index else {
            return Ok(ArchiveMetadata::default());
        };
        let file = self.zip.by_index(idx)?;
        let declared = file.size().min(MAX_METADATA_BYTES) as usize;
        let bytes = read_bounded_bytes(file, MAX_METADATA_BYTES, declared)?;
        let xml = String::from_utf8(bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(ArchiveMetadata {
            comic_info_xml: Some(xml),
        })
    }
}

fn read_bounded_bytes<R: Read>(
    mut reader: R,
    limit: u64,
    initial_cap: usize,
) -> Result<Vec<u8>, ArchiveError> {
    let mut buf = Vec::with_capacity(initial_cap);
    let mut limited = (&mut reader).take(limit.saturating_add(1));
    limited.read_to_end(&mut buf)?;
    if (buf.len() as u64) > limit {
        return Err(ArchiveError::EntryTooLarge { limit });
    }
    Ok(buf)
}

fn is_ignored_entry(name: &str) -> bool {
    name.contains('\0')
        || name.starts_with('/')
        || name.starts_with('\\')
        || name
            .split(['/', '\\'])
            .any(|seg| seg == "__MACOSX" || seg == ".." || seg.starts_with('.'))
}

fn is_comic_info(name: &str) -> bool {
    Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("ComicInfo.xml"))
}

/// Natural alphanumeric comparison so `page_2.jpg` sorts before `page_10.jpg`.
/// Handles arbitrarily long digit runs without `u64` overflow and breaks leading-zero ties
/// deterministically (e.g. `"01"` vs `"1"`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut ia = 0usize;
    let mut ib = 0usize;

    while ia < ab.len() && ib < bb.len() {
        let ca = ab[ia];
        let cb = bb[ib];
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let a_start = ia;
            while ia < ab.len() && ab[ia].is_ascii_digit() {
                ia += 1;
            }
            let b_start = ib;
            while ib < bb.len() && bb[ib].is_ascii_digit() {
                ib += 1;
            }
            let a_run = &ab[a_start..ia];
            let b_run = &bb[b_start..ib];
            let a_sig = strip_leading_zeros(a_run);
            let b_sig = strip_leading_zeros(b_run);
            match a_sig.len().cmp(&b_sig.len()).then_with(|| a_sig.cmp(b_sig)) {
                Ordering::Equal => match a_run.len().cmp(&b_run.len()) {
                    Ordering::Equal => continue,
                    non_eq => return non_eq,
                },
                non_eq => return non_eq,
            }
        }
        let la = ca.to_ascii_lowercase();
        let lb = cb.to_ascii_lowercase();
        match la.cmp(&lb) {
            Ordering::Equal => {
                ia += 1;
                ib += 1;
            }
            non_eq => return non_eq,
        }
    }

    (ab.len() - ia).cmp(&(bb.len() - ib))
}

fn strip_leading_zeros(digits: &[u8]) -> &[u8] {
    let first_nonzero = digits.iter().position(|&b| b != b'0').unwrap_or(digits.len());
    &digits[first_nonzero..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn build_test_cbz() -> Cursor<Vec<u8>> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();

            zw.start_file("__MACOSX/._001.png", opts).expect("zip");
            zw.write_all(b"junk").expect("write");

            zw.start_file("ch1/page_10.png", opts).expect("zip");
            zw.write_all(b"page10").expect("write");

            zw.start_file("ch1/page_2.jpg", opts).expect("zip");
            zw.write_all(b"page2").expect("write");

            zw.start_file("ch1/page_1.jxl", opts).expect("zip");
            zw.write_all(b"page1").expect("write");

            zw.start_file("ch1/page_11.avif", opts).expect("zip");
            zw.write_all(b"page11").expect("write");

            zw.start_file("ComicInfo.xml", opts).expect("zip");
            zw.write_all(b"<ComicInfo><Title>Ruka</Title></ComicInfo>")
                .expect("write");

            zw.finish().expect("finish");
        }
        buf.set_position(0);
        buf
    }

    #[test]
    fn cbz_natural_sort_and_first_party_formats() {
        let mut cbz = CbzArchive::open(build_test_cbz()).expect("open cbz");
        assert_eq!(cbz.page_count(), 4);
        assert_eq!(
            cbz.page_entry(0).map(|p| (p.name.as_str(), p.format)),
            Some(("ch1/page_1.jxl", ImageFormat::Jxl))
        );
        assert_eq!(
            cbz.page_entry(1).map(|p| (p.name.as_str(), p.format)),
            Some(("ch1/page_2.jpg", ImageFormat::Jpeg))
        );
        assert_eq!(
            cbz.page_entry(2).map(|p| (p.name.as_str(), p.format)),
            Some(("ch1/page_10.png", ImageFormat::Png))
        );
        assert_eq!(
            cbz.page_entry(3).map(|p| (p.name.as_str(), p.format)),
            Some(("ch1/page_11.avif", ImageFormat::Avif))
        );

        assert_eq!(cbz.read_page_bytes(1).expect("page 1"), b"page2");
        assert_eq!(cbz.read_page_bytes(3).expect("page 3"), b"page11");

        let meta = cbz.read_metadata().expect("metadata");
        assert_eq!(
            meta.comic_info_xml.as_deref(),
            Some("<ComicInfo><Title>Ruka</Title></ComicInfo>")
        );
    }

    #[test]
    fn cbz_out_of_bounds_returns_error() {
        let mut cbz = CbzArchive::open(build_test_cbz()).expect("open cbz");
        let err = cbz.read_page_bytes(99).expect_err("expected oob");
        assert!(matches!(
            err,
            ArchiveError::PageOutOfBounds { index: 99, total: 4 }
        ));
    }

    #[test]
    fn cbz_rejects_path_traversal_and_enforces_size_limit() {
        assert!(is_ignored_entry("../secret.png"));
        assert!(is_ignored_entry("a/../../b.jpg"));
        assert!(is_ignored_entry("/abs/path.png"));
        assert!(is_ignored_entry("..\\win\\escape.png"));

        let oversized = vec![0u8; 32];
        let err = read_bounded_bytes(oversized.as_slice(), 16, 16).expect_err("expected limit");
        assert!(matches!(err, ArchiveError::EntryTooLarge { limit: 16 }));
    }

    #[test]
    fn natural_cmp_handles_long_numbers_and_leading_zeros() {
        assert_eq!(
            natural_cmp("100000000000000000001.png", "100000000000000000002.png"),
            Ordering::Less
        );
        assert_eq!(natural_cmp("1.png", "01.png"), Ordering::Less);
        assert_eq!(natural_cmp("page_2.jpg", "page_10.jpg"), Ordering::Less);
    }
}
