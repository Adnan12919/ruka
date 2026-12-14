//! Comic page extension filter for CBZ archive indexing.
//!
//! Actual image format sniffing, header validation, pixel-budget limits, and
//! decoding are handled natively by Rune's `ImageCache`.

use std::path::Path;

/// First-party comic page image formats indexed inside CBZ archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    Jpeg,
    Png,
    Avif,
    Jxl,
}

impl ImageFormat {
    /// Identify a supported comic page entry inside a CBZ archive by extension.
    pub fn from_path(path: &str) -> Option<Self> {
        let ext = Path::new(path).extension()?.to_str()?;
        if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
            Some(Self::Jpeg)
        } else if ext.eq_ignore_ascii_case("png") {
            Some(Self::Png)
        } else if ext.eq_ignore_ascii_case("avif") {
            Some(Self::Avif)
        } else if ext.eq_ignore_ascii_case("jxl") {
            Some(Self::Jxl)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_first_party_cbz_page_extensions() {
        assert_eq!(ImageFormat::from_path("001.JPG"), Some(ImageFormat::Jpeg));
        assert_eq!(ImageFormat::from_path("002.png"), Some(ImageFormat::Png));
        assert_eq!(ImageFormat::from_path("003.avif"), Some(ImageFormat::Avif));
        assert_eq!(ImageFormat::from_path("004.jxl"), Some(ImageFormat::Jxl));
        assert_eq!(ImageFormat::from_path("notes.txt"), None);
    }
}
