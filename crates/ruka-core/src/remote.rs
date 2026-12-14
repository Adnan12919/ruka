//! Unified `LibrarySource` abstraction for local folders and remote CBZ libraries
//! (Komga, OPDS, WebDAV) with deterministic reading-progress conflict resolution.

use thiserror::Error;

/// Supported remote library backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RemoteKind {
    Komga,
    Opds,
    WebDav,
}

impl RemoteKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Komga => "Komga",
            Self::Opds => "OPDS",
            Self::WebDav => "WebDAV",
        }
    }
}

/// Configuration for a remote CBZ source (credentials live in OS keychain, never plaintext logs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSourceConfig {
    pub id: String,
    pub kind: RemoteKind,
    pub name: String,
    pub base_url: String,
}

/// Remote CBZ book descriptor returned by a [`LibrarySource`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteBook {
    pub id: String,
    pub title: String,
    pub series: Option<String>,
    pub page_count: usize,
    pub last_page: usize,
}

/// Errors returned by local or remote [`LibrarySource`] operations.
#[derive(Debug, Error)]
pub enum SourceError {
    #[error("network or transport error: {0}")]
    Transport(String),
    #[error("authentication required for {0}")]
    Unauthorized(String),
    #[error("item not found: {0}")]
    NotFound(String),
}

/// Unified interface shared by local folders, Komga, OPDS, and WebDAV sources.
pub trait LibrarySource {
    fn kind_label(&self) -> &'static str;
    fn list_books(&mut self) -> Result<Vec<RemoteBook>, SourceError>;
    fn fetch_cover(&mut self, book_id: &str) -> Result<Vec<u8>, SourceError>;
    fn fetch_cbz(&mut self, book_id: &str) -> Result<Vec<u8>, SourceError>;
    fn sync_progress(&mut self, book_id: &str, page: usize, updated_at_epoch: u64) -> Result<(), SourceError>;
}

/// Resolve reading-progress conflicts deterministically by newest timestamp,
/// breaking ties in favor of the furthest page read.
pub const fn resolve_progress_conflict(
    local_page: usize,
    local_epoch: u64,
    remote_page: usize,
    remote_epoch: u64,
) -> usize {
    if local_epoch > remote_epoch {
        local_page
    } else if remote_epoch > local_epoch {
        remote_page
    } else if local_page >= remote_page {
        local_page
    } else {
        remote_page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_progress_conflict_by_timestamp_then_furthest_page() {
        assert_eq!(resolve_progress_conflict(12, 200, 18, 100), 12);
        assert_eq!(resolve_progress_conflict(12, 100, 18, 200), 18);
        assert_eq!(resolve_progress_conflict(12, 100, 18, 100), 18);
    }
}
