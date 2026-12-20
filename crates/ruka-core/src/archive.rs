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

        for idx in 0..zip.len() {
            let entry = zip.by_index_raw(idx)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name();
            if is_ignored_entry(name) {
                continue;
            }
            if is_comic_info(name) && comic_info_index.is_none() {
                comic_info_index = Some(idx);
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

/// Probe `(width, height)` from encoded PNG or JPEG header bytes without full decoding.
pub fn probe_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG: 8-byte signature + IHDR chunk (length 13, "IHDR", big-endian width/height).
    const PNG_SIG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() >= 24 && bytes[0..8] == PNG_SIG && &bytes[12..16] == b"IHDR" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }

    // JPEG: SOI (FF D8), walk markers until SOF0..SOF3/SOF5..SOF7/SOF9..SOF11/SOF13..SOF15.
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut i = 2;
        while i + 3 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            while i < bytes.len() && bytes[i] == 0xFF {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let marker = bytes[i];
            i += 1;
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
                continue;
            }
            if i + 2 > bytes.len() {
                break;
            }
            let len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
            if len < 2 || i + len > bytes.len() {
                break;
            }
            let is_sof = matches!(
                marker,
                0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
            );
            if is_sof && len >= 7 {
                let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                return (w > 0 && h > 0).then_some((w, h));
            }
            i += len;
        }
    }
    // WebP: "RIFF" <size:u32> "WEBP" followed by VP8 / VP8L / VP8X chunk.
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let chunk = &bytes[12..16];
        if chunk == b"VP8X" && bytes.len() >= 30 {
            let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            return (w > 0 && h > 0).then_some((w, h));
        }
        if chunk == b"VP8L" && bytes.len() >= 25 && bytes[20] == 0x2F {
            let b0 = bytes[21] as u32;
            let b1 = bytes[22] as u32;
            let b2 = bytes[23] as u32;
            let b3 = bytes[24] as u32;
            let w = 1 + (b0 | ((b1 & 0x3F) << 8));
            let h = 1 + ((b1 >> 6) | (b2 << 2) | ((b3 & 0x0F) << 10));
            return (w > 0 && h > 0).then_some((w, h));
        }
        if chunk == b"VP8 " && bytes.len() >= 30 && bytes[23..26] == [0x9D, 0x01, 0x2A] {
            let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
            let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
            return (w > 0 && h > 0).then_some((w, h));
        }
    }
    None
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
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ia = a.as_bytes().iter().peekable();
    let mut ib = b.as_bytes().iter().peekable();

    while let (Some(&ca), Some(&cb)) = (ia.peek(), ib.peek()) {
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let na = consume_digits(&mut ia);
            let nb = consume_digits(&mut ib);
            match na.cmp(&nb) {
                Ordering::Equal => continue,
                non_eq => return non_eq,
            }
        }
        let la = ca.to_ascii_lowercase();
        let lb = cb.to_ascii_lowercase();
        match la.cmp(&lb) {
            Ordering::Equal => {
                ia.next();
                ib.next();
            }
            non_eq => return non_eq,
        }
    }

    ia.count().cmp(&ib.count())
}

fn consume_digits<'a, I>(iter: &mut std::iter::Peekable<I>) -> u64
where
    I: Iterator<Item = &'a u8>,
{
    let mut val: u64 = 0;
    while let Some(&&b) = iter.peek() {
        if !b.is_ascii_digit() {
            break;
        }
        val = val.saturating_mul(10).saturating_add(u64::from(b - b'0'));
        iter.next();
    }
    val
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_png_and_jpeg_dimensions_without_full_decode() {
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
        ];
        assert_eq!(probe_image_dimensions(PNG_1X1), Some((1, 1)));

        // Minimal JPEG SOI + SOF0 segment declaring 640x480.
        const JPEG_640X480: &[u8] = &[
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x01, 0xE0, 0x02, 0x80, 0x01, 0x01, 0x11,
            0x00,
        ];
        assert_eq!(probe_image_dimensions(JPEG_640X480), Some((640, 480)));
        assert_eq!(probe_image_dimensions(b"not an image"), None);
    }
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
}
