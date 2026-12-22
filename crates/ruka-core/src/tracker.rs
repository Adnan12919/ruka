//! Tracker integration domain for AniList (GraphQL v2):
//! - Extensible `TrackerProviderKind` / `TrackerTransport` design
//! - Secret-less OAuth 2.0 Implicit Grant loopback helpers for desktop apps
//! - OS keychain credential storage via `rune-shell::credentials`
//! - Per-series Volume/Chapter binding, `ComicInfo.xml` ID detection, and number heuristics
//! - Monotonic offline retry queue and status transition rules

use rune_http::{Client, ClientConfig, Method, Request};
use rune_shell::credentials::Credentials;
use rune_url::percent::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::library::ComicMetadata;

/// OS keychain service name shared by all Ruka tracker tokens.
pub const TRACKER_KEYCHAIN_SERVICE: &str = "ruka-tracker";
/// Public AniList OAuth application ID registered for Ruka (Implicit Grant, no secret).
pub const DEFAULT_ANILIST_CLIENT_ID: &str = "60919";
/// Fixed localhost loopback port registered for AniList OAuth callbacks.
pub const OAUTH_REDIRECT_PORT: u16 = 48621;
/// Exact redirect URI to register on `https://anilist.co/settings/developer`.
pub const OAUTH_REDIRECT_URI: &str = "http://127.0.0.1:48621/callback";
/// Maximum number of queued offline tracker updates.
pub const MAX_TRACKER_QUEUE_LEN: usize = 256;
/// Maximum HTTP response body size accepted from tracker APIs (4 MiB).
pub const MAX_TRACKER_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Characters percent-encoded in OAuth/API query parameters (RFC 3986 unreserved kept literal).
const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'&')
    .add(b'+')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// Supported manga tracking providers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrackerProviderKind {
    #[default]
    AniList,
}

impl TrackerProviderKind {
    pub const ALL: [Self; 1] = [Self::AniList];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AniList => "AniList",
        }
    }

    pub const fn keychain_account(self) -> &'static str {
        match self {
            Self::AniList => "anilist",
        }
    }

    pub const fn api_endpoint(self) -> &'static str {
        match self {
            Self::AniList => "https://graphql.anilist.co",
        }
    }
}

/// Whether a series tracks progress by Volume or Chapter on the remote database.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SyncUnit {
    #[default]
    Volume,
    Chapter,
}

impl SyncUnit {
    pub const LABELS: [&'static str; 2] = ["Volume", "Chapter"];

    pub const fn index(self) -> usize {
        match self {
            Self::Volume => 0,
            Self::Chapter => 1,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::Chapter,
            _ => Self::Volume,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Volume => "Volume",
            Self::Chapter => "Chapter",
        }
    }
}

/// Normalized reading status on AniList.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackerMediaStatus {
    Current,
    Completed,
    Planning,
}

impl TrackerMediaStatus {
    pub const fn anilist_str(self) -> &'static str {
        match self {
            Self::Current => "CURRENT",
            Self::Completed => "COMPLETED",
            Self::Planning => "PLANNING",
        }
    }
}

/// Connected AniList user profile shown in Settings and the sidebar footer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AniListViewer {
    pub id: u64,
    pub name: String,
    pub avatar_url: Option<String>,
}

/// Rich manga metadata fetched from AniList GraphQL v2 for the Series Details panel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AniListSeriesDetails {
    pub media_id: u64,
    pub title: String,
    pub status: Option<String>,
    pub format: Option<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub chapters: Option<u32>,
    pub volumes: Option<u32>,
    pub average_score: Option<u8>,
    pub authors: Vec<String>,
    pub genres: Vec<String>,
    pub description: Option<String>,
    pub banner_url: Option<String>,
}

/// Search candidate returned by AniList.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackerMedia {
    pub provider: TrackerProviderKind,
    pub media_id: u64,
    pub title: String,
    pub total_chapters: Option<u32>,
    pub total_volumes: Option<u32>,
    pub year: Option<u32>,
    pub cover_url: Option<String>,
    pub status: Option<String>,
    pub format: Option<String>,
    pub average_score: Option<u8>,
    pub genres: Vec<String>,
}

/// Explicit per-series binding stored in `PersistedState`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesTrackerBinding {
    pub provider: TrackerProviderKind,
    pub media_id: u64,
    pub title_snapshot: String,
    pub sync_unit: SyncUnit,
    pub total_chapters: Option<u32>,
    pub total_volumes: Option<u32>,
}

impl SeriesTrackerBinding {
    pub const fn total_for_unit(&self) -> Option<u32> {
        match self.sync_unit {
            SyncUnit::Volume => self.total_volumes,
            SyncUnit::Chapter => self.total_chapters,
        }
    }
}

/// Calendar date sent to AniList's `FuzzyDateInput` (`startedAt` / `completedAt`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FuzzyDate {
    pub year: u32,
    pub month: u32,
    pub day: u32,
}

impl FuzzyDate {
    /// Convert a UNIX epoch timestamp (seconds) into a UTC calendar date using native `rune_core::time`.
    pub fn from_epoch_secs(epoch_secs: u64) -> Option<Self> {
        if epoch_secs == 0 {
            return None;
        }
        let epoch_ms = i64::try_from(epoch_secs).ok()?.checked_mul(1_000)?;
        let t = rune_core::time::LocalTime::at_offset(epoch_ms, 0);
        if t.year <= 0 || t.month == 0 || t.day == 0 {
            return None;
        }
        Some(Self {
            year: u32::try_from(t.year).ok()?,
            month: t.month,
            day: t.day,
        })
    }

    pub fn format_iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// Queued tracker progress update waiting to sync (safe offline & monotonic).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingTrackerUpdate {
    pub provider: TrackerProviderKind,
    pub media_id: u64,
    pub sync_unit: SyncUnit,
    pub progress: u32,
    pub status: TrackerMediaStatus,
    pub queued_at_epoch_secs: u64,
    #[serde(default)]
    pub started_at: Option<FuzzyDate>,
    #[serde(default)]
    pub completed_at: Option<FuzzyDate>,
}

/// Errors returned by tracker OAuth, keychain, HTTP, or parsing operations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TrackerError {
    #[error("missing tracker credential for {0}")]
    Unauthorized(&'static str),
    #[error("keychain error: {0}")]
    Keychain(String),
    #[error("entropy source unavailable")]
    EntropyUnavailable,
    #[error("invalid OAuth callback: {0}")]
    OAuthCallback(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("rate limited by {0}; will retry later")]
    RateLimited(&'static str),
    #[error("TLS transport not configured for HTTPS tracker requests")]
    TlsUnavailable,
    #[error("invalid tracker response: {0}")]
    Parse(String),
}

// ---------------------------------------------------------------------------
// OS Keychain helpers (never store tokens in state.json or logs)
// ---------------------------------------------------------------------------

pub fn save_tracker_token_in(
    creds: &Credentials,
    provider: TrackerProviderKind,
    token: &str,
) -> Result<(), TrackerError> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(TrackerError::Unauthorized(provider.label()));
    }
    creds
        .write_account(
            TRACKER_KEYCHAIN_SERVICE,
            provider.keychain_account(),
            trimmed.as_bytes(),
        )
        .map_err(|e| TrackerError::Keychain(e.to_string()))
}

pub fn load_tracker_token_in(
    creds: &Credentials,
    provider: TrackerProviderKind,
) -> Result<Option<String>, TrackerError> {
    let entry = creds
        .read_account(TRACKER_KEYCHAIN_SERVICE, provider.keychain_account())
        .map_err(|e| TrackerError::Keychain(e.to_string()))?;
    let Some(cred) = entry else {
        return Ok(None);
    };
    let token = std::str::from_utf8(cred.secret())
        .map_err(|_| TrackerError::Keychain("stored token is not valid UTF-8".into()))?
        .trim()
        .to_owned();
    Ok((!token.is_empty()).then_some(token))
}

pub fn delete_tracker_token_in(
    creds: &Credentials,
    provider: TrackerProviderKind,
) -> Result<(), TrackerError> {
    let _ = creds
        .delete_account(TRACKER_KEYCHAIN_SERVICE, provider.keychain_account())
        .map_err(|e| TrackerError::Keychain(e.to_string()))?;
    Ok(())
}

pub fn save_tracker_token(provider: TrackerProviderKind, token: &str) -> Result<(), TrackerError> {
    save_tracker_token_in(&Credentials::system(), provider, token)
}

pub fn load_tracker_token(provider: TrackerProviderKind) -> Result<Option<String>, TrackerError> {
    load_tracker_token_in(&Credentials::system(), provider)
}

pub fn delete_tracker_token(provider: TrackerProviderKind) -> Result<(), TrackerError> {
    delete_tracker_token_in(&Credentials::system(), provider)
}

// ---------------------------------------------------------------------------
// OAuth 2.0 Implicit Grant (no client_secret embedded in desktop builds)
// ---------------------------------------------------------------------------

fn enc(s: &str) -> String {
    utf8_percent_encode(s, QUERY_ENCODE_SET).to_string()
}

/// Build the AniList OAuth 2.0 Implicit Grant URL (requires only a public `client_id`).
pub fn anilist_implicit_url(client_id: &str) -> String {
    format!(
        "https://anilist.co/api/v2/oauth/authorize?client_id={}&response_type=token",
        enc(client_id.trim()),
    )
}

/// Parse an `access_token=...` form body posted by the local loopback callback page.
pub fn parse_implicit_token_body(body: &str) -> Result<String, TrackerError> {
    for pair in body.trim().split('&') {
        if let Some(value) = pair.strip_prefix("access_token=") {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(TrackerError::OAuthCallback("empty access token".into()));
            }
            let decoded = rune_url::percent::percent_decode_str(trimmed)
                .decode_utf8()
                .map_err(|_| TrackerError::OAuthCallback("invalid UTF-8 in token".into()))?;
            if decoded.is_empty() || decoded.chars().any(|c| c.is_control() || c.is_whitespace()) {
                return Err(TrackerError::OAuthCallback("malformed access token".into()));
            }
            return Ok(decoded.into_owned());
        }
    }
    Err(TrackerError::OAuthCallback("missing access_token".into()))
}

// ---------------------------------------------------------------------------
// Search query cleaning, ComicInfo ID extraction & Volume/Chapter detection
// ---------------------------------------------------------------------------

/// Strip release noise like `(Digital)`, `[Group]`, and trailing `v01` / `vol 3` before searching.
pub fn clean_series_search_query(raw: &str) -> String {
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

/// Extract an explicit `(provider, media_id)` hint from `ComicInfo.xml` `<Web>` or `<Notes>`.
pub fn extract_comic_info_tracker_id(meta: &ComicMetadata) -> Option<(TrackerProviderKind, u64)> {
    let parse_after = |haystack: &str, needle: &str| -> Option<u64> {
        let pos = haystack.find(needle)?;
        let rest = &haystack[pos + needle.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u64>().ok().filter(|&id| id > 0)
    };
    for field in [meta.web.as_deref(), meta.notes.as_deref()].into_iter().flatten() {
        let lower = field.to_ascii_lowercase();
        if let Some(id) = parse_after(&lower, "anilist.co/manga/")
            .or_else(|| parse_after(&lower, "anilist:"))
        {
            return Some((TrackerProviderKind::AniList, id));
        }
    }
    None
}

fn parse_leading_floor_u32(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().filter(|&n| n > 0)
}

/// Infer the numeric chapter/volume progress for a finished `.cbz` file.
/// Floors fractional chapter numbers (`12.5` -> `12`) so trackers never advance early.
pub fn detect_volume_or_chapter_number(
    title: &str,
    meta: &ComicMetadata,
    preferred_unit: SyncUnit,
) -> Option<u32> {
    if let Some(num_str) = meta.number.as_deref()
        && let Some(n) = parse_leading_floor_u32(num_str)
    {
        return Some(n);
    }

    let lower = title.to_ascii_lowercase();
    let markers: &[&str] = match preferred_unit {
        SyncUnit::Volume => &[
            "volume ", "volume", "vol. ", "vol.", "vol ", "vol", "tome ", "v. ", "v.", "v",
        ],
        SyncUnit::Chapter => &[
            "chapter ", "chapter", "ch. ", "ch.", "ch ", "ch", "c. ", "c.", "c", "#",
        ],
    };
    for &marker in markers {
        let mut from = 0;
        while let Some(rel) = lower[from..].find(marker) {
            let pos = from + rel;
            let before_ok = pos == 0
                || !lower.as_bytes()[pos - 1].is_ascii_alphanumeric();
            let after = pos + marker.len();
            if before_ok
                && let Some(n) = parse_leading_floor_u32(&lower[after..])
            {
                return Some(n);
            }
            from = after;
        }
    }

    // Fallback: last standalone integer token in title (e.g. "MyManga 04").
    let mut last: Option<u32> = None;
    let mut i = 0;
    let bytes = lower.as_bytes();
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(n) = lower[start..i].parse::<u32>()
                && n > 0
                && !(1900..=2100).contains(&n)
            {
                last = Some(n);
            }
        } else {
            i += 1;
        }
    }
    last
}

/// Compute the monotonic `(new_progress, status)` update for a finished volume/chapter.
/// Never downgrades remote progress automatically; marks `COMPLETED` only when total is known.
pub fn compute_tracker_update(
    binding: &SeriesTrackerBinding,
    finished_number: u32,
    current_remote_progress: u32,
) -> (u32, TrackerMediaStatus) {
    let next = current_remote_progress.max(finished_number);
    let status = match binding.total_for_unit() {
        Some(total) if total > 0 && next >= total => TrackerMediaStatus::Completed,
        _ => TrackerMediaStatus::Current,
    };
    (next, status)
}

/// Enqueue an offline tracker update monotonically (keeping the highest progress per series/unit).
pub fn enqueue_tracker_update(queue: &mut Vec<PendingTrackerUpdate>, update: PendingTrackerUpdate) {
    if let Some(existing) = queue.iter_mut().find(|u| {
        u.provider == update.provider
            && u.media_id == update.media_id
            && u.sync_unit == update.sync_unit
    }) {
        // Always keep the earliest known start date regardless of which volume arrived first.
        existing.started_at = match (existing.started_at, update.started_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if update.progress >= existing.progress {
            existing.progress = update.progress;
            existing.queued_at_epoch_secs = update.queued_at_epoch_secs;
            if update.status == TrackerMediaStatus::Completed {
                existing.status = TrackerMediaStatus::Completed;
            }
            if update.completed_at.is_some() {
                existing.completed_at = update.completed_at;
            }
        } else if update.status == TrackerMediaStatus::Completed {
            existing.status = TrackerMediaStatus::Completed;
            if existing.completed_at.is_none() {
                existing.completed_at = update.completed_at;
            }
        }
        return;
    }
    if queue.len() >= MAX_TRACKER_QUEUE_LEN {
        queue.remove(0);
    }
    queue.push(update);
}

// ---------------------------------------------------------------------------
// AniList GraphQL v2 builders / parsers
// ---------------------------------------------------------------------------

/// Inspect an AniList GraphQL JSON body for `"errors"` even when HTTP status is `200 OK`.
pub fn anilist_check_graphql_errors(body: &str) -> Result<Value, TrackerError> {
    let root: Value = serde_json::from_str(body).map_err(|e| TrackerError::Parse(e.to_string()))?;
    if let Some(errors) = root.get("errors").and_then(Value::as_array)
        && let Some(first) = errors.first()
    {
        let status = first.get("status").and_then(Value::as_u64).unwrap_or(0);
        let msg = first
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("GraphQL error");
        if status == 401 || msg.to_ascii_lowercase().contains("invalid token") {
            return Err(TrackerError::Unauthorized("AniList"));
        }
        return Err(TrackerError::Network(msg.to_owned()));
    }
    Ok(root)
}

pub fn anilist_search_body(query: &str) -> String {
    let cleaned = clean_series_search_query(query);
    if let Ok(id) = cleaned.parse::<u64>()
        && id > 0
        && cleaned.bytes().all(|b| b.is_ascii_digit())
    {
        let gql = "query ($id: Int) { Media(id: $id, type: MANGA) { id title { romaji english } chapters volumes startDate { year } coverImage { large medium } status format averageScore genres } }";
        return json!({
            "query": gql,
            "variables": { "id": id }
        })
        .to_string();
    }
    let gql = "query ($search: String) { Page(perPage: 10) { media(search: $search, type: MANGA, sort: SEARCH_MATCH) { id title { romaji english } chapters volumes startDate { year } coverImage { large medium } status format averageScore genres } } }";
    json!({
        "query": gql,
        "variables": { "search": cleaned }
    })
    .to_string()
}

fn parse_anilist_media(item: &Value) -> Option<TrackerMedia> {
    let id = item.get("id").and_then(Value::as_u64)?;
    let title = item
        .pointer("/title/english")
        .and_then(Value::as_str)
        .or_else(|| item.pointer("/title/romaji").and_then(Value::as_str))
        .unwrap_or("Untitled")
        .to_owned();
    let total_chapters = item
        .get("chapters")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let total_volumes = item
        .get("volumes")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let year = item
        .pointer("/startDate/year")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let cover_url = item
        .pointer("/coverImage/large")
        .and_then(Value::as_str)
        .or_else(|| item.pointer("/coverImage/medium").and_then(Value::as_str))
        .filter(|u| u.starts_with("https://"))
        .map(str::to_owned);
    let status = item
        .get("status")
        .and_then(Value::as_str)
        .map(|s| format_anilist_status(s).to_owned());
    let format = item
        .get("format")
        .and_then(Value::as_str)
        .map(|f| format_anilist_format(f).to_owned());
    let average_score = item
        .get("averageScore")
        .and_then(Value::as_u64)
        .and_then(|v| u8::try_from(v.min(100)).ok());
    let genres = item
        .get("genres")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(4)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(TrackerMedia {
        provider: TrackerProviderKind::AniList,
        media_id: id,
        title,
        total_chapters,
        total_volumes,
        year,
        cover_url,
        status,
        format,
        average_score,
        genres,
    })
}

pub fn anilist_parse_search(body: &str) -> Result<Vec<TrackerMedia>, TrackerError> {
    let root = anilist_check_graphql_errors(body)?;
    if let Some(items) = root.pointer("/data/Page/media").and_then(Value::as_array) {
        return Ok(items.iter().filter_map(parse_anilist_media).collect());
    }
    if let Some(single) = root.pointer("/data/Media").filter(|v| !v.is_null()) {
        return Ok(parse_anilist_media(single).into_iter().collect());
    }
    if root.pointer("/data/Media").is_some() {
        return Ok(Vec::new());
    }
    Err(TrackerError::Parse(
        "missing data.Page.media or data.Media".into(),
    ))
}

pub fn anilist_remote_progress_body(media_id: u64) -> String {
    let gql = "query ($mediaId: Int) { Media(id: $mediaId, type: MANGA) { chapters volumes mediaListEntry { progress progressVolumes status startedAt { year month day } completedAt { year month day } } } }";
    json!({
        "query": gql,
        "variables": { "mediaId": media_id }
    })
    .to_string()
}

/// Build a single aliased GraphQL query to pre-fetch remote state for multiple `media_id`s
/// in ONE HTTP/TLS round-trip instead of N sequential requests.
pub fn anilist_batch_remote_progress_body(media_ids: &[u64]) -> String {
    let mut query = String::from("query { ");
    for (idx, &id) in media_ids.iter().enumerate() {
        query.push_str(&format!(
            "m{idx}: Media(id: {id}, type: MANGA) {{ id chapters volumes mediaListEntry {{ progress progressVolumes status startedAt {{ year month day }} completedAt {{ year month day }} }} }} "
        ));
    }
    query.push('}');
    json!({ "query": query }).to_string()
}

pub fn anilist_viewer_body() -> String {
    json!({
        "query": "query { Viewer { id name avatar { medium large } } }"
    })
    .to_string()
}

pub fn anilist_parse_viewer(body: &str) -> Result<AniListViewer, TrackerError> {
    let root = anilist_check_graphql_errors(body)?;
    let viewer = root
        .pointer("/data/Viewer")
        .filter(|v| !v.is_null())
        .ok_or_else(|| TrackerError::Parse("missing data.Viewer".into()))?;
    let id = viewer
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| TrackerError::Parse("missing Viewer.id".into()))?;
    let name = viewer
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("AniList User")
        .to_owned();
    let avatar_url = viewer
        .pointer("/avatar/medium")
        .and_then(Value::as_str)
        .or_else(|| viewer.pointer("/avatar/large").and_then(Value::as_str))
        .filter(|u| u.starts_with("https://"))
        .map(str::to_owned);
    Ok(AniListViewer {
        id,
        name,
        avatar_url,
    })
}

pub fn fetch_anilist_viewer(
    transport: &dyn TrackerTransport,
    token: &str,
) -> Result<AniListViewer, TrackerError> {
    let body = anilist_viewer_body();
    let (status, resp) = transport.request(
        Method::Post,
        TrackerProviderKind::AniList.api_endpoint(),
        Some(token),
        Some("application/json"),
        Some(body.as_bytes()),
    )?;
    if status == 401 {
        return Err(TrackerError::Unauthorized("AniList"));
    }
    if status == 429 {
        return Err(TrackerError::RateLimited("AniList"));
    }
    if !(200..300).contains(&status) {
        return Err(TrackerError::Network(format!("HTTP {status}")));
    }
    anilist_parse_viewer(&resp)
}

/// Fetch bounded image bytes (max 512 KiB) for a user's AniList avatar over HTTPS.
pub fn fetch_avatar_bytes(
    transport: &dyn TrackerTransport,
    url: &str,
) -> Result<Vec<u8>, TrackerError> {
    if !url.starts_with("https://") {
        return Err(TrackerError::Network("avatar URL must use HTTPS".into()));
    }
    let (status, bytes) = transport.request_bytes(Method::Get, url, 512 * 1024)?;
    if !(200..300).contains(&status) {
        return Err(TrackerError::Network(format!("avatar HTTP {status}")));
    }
    Ok(bytes)
}

pub fn anilist_details_body(media_id: u64) -> String {
    let gql = "query ($id: Int) { Media(id: $id, type: MANGA) { id title { romaji english } status format chapters volumes averageScore genres bannerImage description(asHtml: false) startDate { year month day } endDate { year month day } staff(perPage: 8, sort: RELEVANCE) { edges { role node { name { full } } } } } }";
    json!({
        "query": gql,
        "variables": { "id": media_id }
    })
    .to_string()
}

fn format_anilist_status(raw: &str) -> &'static str {
    match raw {
        "RELEASING" => "Publishing",
        "FINISHED" => "Completed",
        "NOT_YET_RELEASED" => "Upcoming",
        "CANCELLED" => "Cancelled",
        "HIATUS" => "Hiatus",
        _ => "Unknown",
    }
}

fn format_anilist_format(raw: &str) -> &'static str {
    match raw {
        "MANGA" => "Manga",
        "NOVEL" => "Light Novel",
        "ONE_SHOT" => "One-shot",
        _ => "Manga",
    }
}

fn format_fuzzy_date(node: &Value) -> Option<String> {
    let year = node.get("year").and_then(Value::as_u64)?;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = node
        .get("month")
        .and_then(Value::as_u64)
        .and_then(|m| MONTHS.get(m.checked_sub(1)? as usize).copied());
    match month {
        Some(m) => Some(format!("{m} {year}")),
        None => Some(format!("{year}")),
    }
}

/// Strip basic HTML markup and decode common entities from AniList descriptions.
pub fn strip_html_plain_text(raw: &str) -> String {
    let mut no_tags = String::with_capacity(raw.len());
    let mut in_tag = false;
    let mut tag_buf = String::new();
    for ch in raw.chars() {
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
        } else if ch == '>' && in_tag {
            in_tag = false;
            let t = tag_buf.trim().to_ascii_lowercase();
            if t.starts_with("br") || t == "/p" {
                no_tags.push('\n');
            }
        } else if in_tag {
            tag_buf.push(ch);
        } else {
            no_tags.push(ch);
        }
    }
    let cleaned = no_tags
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&hellip;", "…")
        .replace("&nbsp;", " ");
    let mut out = String::with_capacity(cleaned.len());
    let mut blank_run = 0u8;
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !out.is_empty() && blank_run < 1 {
                out.push('\n');
                blank_run += 1;
            }
        } else {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(trimmed);
            blank_run = 0;
        }
    }
    out.trim().to_owned()
}

pub fn anilist_parse_details(body: &str) -> Result<AniListSeriesDetails, TrackerError> {
    let root = anilist_check_graphql_errors(body)?;
    let media = root
        .pointer("/data/Media")
        .filter(|v| !v.is_null())
        .ok_or_else(|| TrackerError::Parse("missing data.Media".into()))?;
    let media_id = media
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| TrackerError::Parse("missing Media.id".into()))?;
    let title = media
        .pointer("/title/english")
        .and_then(Value::as_str)
        .or_else(|| media.pointer("/title/romaji").and_then(Value::as_str))
        .unwrap_or("Untitled")
        .to_owned();
    let status = media
        .get("status")
        .and_then(Value::as_str)
        .map(|s| format_anilist_status(s).to_owned());
    let format = media
        .get("format")
        .and_then(Value::as_str)
        .map(|f| format_anilist_format(f).to_owned());
    let start_date = media.get("startDate").and_then(format_fuzzy_date);
    let end_date = media.get("endDate").and_then(format_fuzzy_date);
    let chapters = media
        .get("chapters")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let volumes = media
        .get("volumes")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let average_score = media
        .get("averageScore")
        .and_then(Value::as_u64)
        .and_then(|v| u8::try_from(v.min(100)).ok());
    let genres = media
        .get("genres")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(5)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut authors = Vec::new();
    if let Some(edges) = media.pointer("/staff/edges").and_then(Value::as_array) {
        for edge in edges {
            let role = edge
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if (role.contains("story") || role.contains("art") || role.contains("original"))
                && let Some(name) = edge.pointer("/node/name/full").and_then(Value::as_str)
                && !authors.iter().any(|existing: &String| existing == name)
            {
                authors.push(name.to_owned());
                if authors.len() >= 3 {
                    break;
                }
            }
        }
    }
    let description = media
        .get("description")
        .and_then(Value::as_str)
        .map(strip_html_plain_text)
        .filter(|s| !s.is_empty());
    let banner_url = media
        .get("bannerImage")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);

    Ok(AniListSeriesDetails {
        media_id,
        title,
        status,
        format,
        start_date,
        end_date,
        chapters,
        volumes,
        average_score,
        authors,
        genres,
        description,
        banner_url,
    })
}

pub fn fetch_anilist_details(
    transport: &dyn TrackerTransport,
    token: Option<&str>,
    media_id: u64,
) -> Result<AniListSeriesDetails, TrackerError> {
    let body = anilist_details_body(media_id);
    let (status, resp) = transport.request(
        Method::Post,
        TrackerProviderKind::AniList.api_endpoint(),
        token,
        Some("application/json"),
        Some(body.as_bytes()),
    )?;
    if status == 401 {
        return Err(TrackerError::Unauthorized("AniList"));
    }
    if status == 429 {
        return Err(TrackerError::RateLimited("AniList"));
    }
    if !(200..300).contains(&status) {
        return Err(TrackerError::Network(format!("HTTP {status}")));
    }
    anilist_parse_details(&resp)
}

/// Current remote AniList list entry snapshot used to prevent downgrades, preserve dates,
/// and detect completion when total volumes/chapters are now known remotely.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteMediaListState {
    pub progress_chapters: u32,
    pub progress_volumes: u32,
    pub total_chapters: Option<u32>,
    pub total_volumes: Option<u32>,
    pub status: Option<String>,
    pub has_started_at: bool,
    pub has_completed_at: bool,
}

impl RemoteMediaListState {
    pub const fn progress_for(&self, unit: SyncUnit) -> u32 {
        match unit {
            SyncUnit::Volume => self.progress_volumes,
            SyncUnit::Chapter => self.progress_chapters,
        }
    }

    pub const fn total_for(&self, unit: SyncUnit) -> Option<u32> {
        match unit {
            SyncUnit::Volume => self.total_volumes,
            SyncUnit::Chapter => self.total_chapters,
        }
    }
}

fn parse_remote_media_node(media: &Value) -> RemoteMediaListState {
    let total_chapters = media
        .get("chapters")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0);
    let total_volumes = media
        .get("volumes")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0);
    let Some(entry) = media.get("mediaListEntry").filter(|v| !v.is_null()) else {
        return RemoteMediaListState {
            total_chapters,
            total_volumes,
            ..Default::default()
        };
    };
    let progress_chapters = entry
        .get("progress")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let progress_volumes = entry
        .get("progressVolumes")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let status = entry
        .get("status")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let has_started_at = entry
        .pointer("/startedAt/year")
        .and_then(Value::as_u64)
        .is_some();
    let has_completed_at = entry
        .pointer("/completedAt/year")
        .and_then(Value::as_u64)
        .is_some();
    RemoteMediaListState {
        progress_chapters,
        progress_volumes,
        total_chapters,
        total_volumes,
        status,
        has_started_at,
        has_completed_at,
    }
}

pub fn anilist_parse_remote_progress(
    body: &str,
    _unit: SyncUnit,
) -> Result<RemoteMediaListState, TrackerError> {
    let root = anilist_check_graphql_errors(body)?;
    let Some(media) = root.pointer("/data/Media").filter(|v| !v.is_null()) else {
        return Ok(RemoteMediaListState::default());
    };
    Ok(parse_remote_media_node(media))
}

/// Parse an aliased batch remote-progress response keyed by `media_id`.
pub fn anilist_parse_batch_remote_progress(
    body: &str,
    media_ids: &[u64],
) -> Result<std::collections::HashMap<u64, RemoteMediaListState>, TrackerError> {
    let root = anilist_check_graphql_errors(body)?;
    let mut out = std::collections::HashMap::with_capacity(media_ids.len());
    if let Some(data) = root.get("data").and_then(Value::as_object) {
        for (idx, &id) in media_ids.iter().enumerate() {
            let key = format!("m{idx}");
            if let Some(media) = data.get(&key).filter(|v| !v.is_null()) {
                out.insert(id, parse_remote_media_node(media));
            }
        }
    }
    Ok(out)
}

pub fn anilist_update_body(
    media_id: u64,
    sync_unit: SyncUnit,
    progress: u32,
    status: TrackerMediaStatus,
    started_at: Option<FuzzyDate>,
    completed_at: Option<FuzzyDate>,
) -> String {
    let (var_defs, arg_names, field_key) = match sync_unit {
        SyncUnit::Volume => (
            "$mediaId: Int, $progressVolumes: Int, $status: MediaListStatus",
            "mediaId: $mediaId, progressVolumes: $progressVolumes, status: $status",
            "progressVolumes",
        ),
        SyncUnit::Chapter => (
            "$mediaId: Int, $progress: Int, $status: MediaListStatus",
            "mediaId: $mediaId, progress: $progress, status: $status",
            "progress",
        ),
    };
    let mut vars_def = var_defs.to_owned();
    let mut args = arg_names.to_owned();
    let mut variables = json!({
        "mediaId": media_id,
        field_key: progress,
        "status": status.anilist_str(),
    });
    if let Some(d) = started_at {
        vars_def.push_str(", $startedAt: FuzzyDateInput");
        args.push_str(", startedAt: $startedAt");
        variables["startedAt"] = json!({ "year": d.year, "month": d.month, "day": d.day });
    }
    if let Some(d) = completed_at {
        vars_def.push_str(", $completedAt: FuzzyDateInput");
        args.push_str(", completedAt: $completedAt");
        variables["completedAt"] = json!({ "year": d.year, "month": d.month, "day": d.day });
    }
    let gql = format!(
        "mutation ({vars_def}) {{ SaveMediaListEntry({args}) {{ id status progress progressVolumes startedAt {{ year month day }} completedAt {{ year month day }} }} }}"
    );
    json!({ "query": gql, "variables": variables }).to_string()
}

// ---------------------------------------------------------------------------
// Transport abstraction backed by native `rune-http`
// ---------------------------------------------------------------------------

pub trait TrackerTransport: Send + Sync {
    fn request(
        &self,
        method: Method,
        url: &str,
        bearer_token: Option<&str>,
        content_type: Option<&str>,
        body: Option<&[u8]>,
    ) -> Result<(u16, String), TrackerError>;

    fn request_bytes(
        &self,
        _method: Method,
        _url: &str,
        _max_bytes: usize,
    ) -> Result<(u16, Vec<u8>), TrackerError> {
        Err(TrackerError::Network("binary fetch unsupported".into()))
    }
}

/// Native `rune-http` transport wrapper.
/// Requires a caller-supplied `rune_http::TlsConnector` for `https://` tracker endpoints.
pub struct RuneHttpTransport {
    client: Client,
    has_tls: bool,
}

impl RuneHttpTransport {
    pub fn new(tls: Option<std::sync::Arc<dyn rune_http::TlsConnector>>) -> Self {
        use std::time::Duration;
        let has_tls = tls.is_some();
        let config = ClientConfig::new()
            .connect_timeout(Some(Duration::from_secs(6)))
            .header_timeout(Some(Duration::from_secs(10)))
            .timeout(Some(Duration::from_secs(15)))
            .user_agent("Ruka/0.1");
        let mut client = Client::with_config(config);
        if let Some(connector) = tls {
            client = client.with_tls(connector);
        }
        Self { client, has_tls }
    }
}

impl TrackerTransport for RuneHttpTransport {
    fn request(
        &self,
        method: Method,
        url: &str,
        bearer_token: Option<&str>,
        content_type: Option<&str>,
        body: Option<&[u8]>,
    ) -> Result<(u16, String), TrackerError> {
        if url.starts_with("https://") && !self.has_tls {
            return Err(TrackerError::TlsUnavailable);
        }
        let mut req = Request::new(method, url)
            .header("Accept", "application/json")
            .header("User-Agent", "Ruka/0.1");
        if let Some(tok) = bearer_token {
            req = req.header("Authorization", format!("Bearer {tok}"));
        }
        if let Some(ct) = content_type {
            req = req.header("Content-Type", ct);
        }
        if let Some(bytes) = body {
            req = req.body(bytes.to_vec());
        }
        let resp = self
            .client
            .send(&req)
            .map_err(|e| TrackerError::Network(e.to_string()))?;
        let status = resp.status();
        let raw = resp
            .read_to_end_limited(MAX_TRACKER_RESPONSE_BYTES)
            .map_err(|e| TrackerError::Network(e.to_string()))?;
        let text = String::from_utf8(raw).map_err(|e| TrackerError::Parse(e.to_string()))?;
        Ok((status, text))
    }

    fn request_bytes(
        &self,
        method: Method,
        url: &str,
        max_bytes: usize,
    ) -> Result<(u16, Vec<u8>), TrackerError> {
        if url.starts_with("https://") && !self.has_tls {
            return Err(TrackerError::TlsUnavailable);
        }
        let req = Request::new(method, url)
            .header("Accept", "image/*")
            .header("User-Agent", "Ruka/0.1");
        let resp = self
            .client
            .send(&req)
            .map_err(|e| TrackerError::Network(e.to_string()))?;
        let status = resp.status();
        let raw = resp
            .read_to_end_limited(max_bytes)
            .map_err(|e| TrackerError::Network(e.to_string()))?;
        Ok((status, raw))
    }
}

pub fn search_tracker(
    transport: &dyn TrackerTransport,
    provider: TrackerProviderKind,
    token: Option<&str>,
    query: &str,
) -> Result<Vec<TrackerMedia>, TrackerError> {
    match provider {
        TrackerProviderKind::AniList => {
            let body = anilist_search_body(query);
            let (status, resp) = transport.request(
                Method::Post,
                provider.api_endpoint(),
                token,
                Some("application/json"),
                Some(body.as_bytes()),
            )?;
            if status == 401 {
                return Err(TrackerError::Unauthorized(provider.label()));
            }
            if status == 429 {
                return Err(TrackerError::RateLimited(provider.label()));
            }
            if !(200..300).contains(&status) {
                return Err(TrackerError::Network(format!("HTTP {status}")));
            }
            anilist_parse_search(&resp)
        }
    }
}

/// Pre-fetch remote AniList states for a batch of unique `media_id`s in ONE HTTP round-trip.
pub fn fetch_anilist_batch_remote_progress(
    transport: &dyn TrackerTransport,
    token: &str,
    media_ids: &[u64],
) -> Result<std::collections::HashMap<u64, RemoteMediaListState>, TrackerError> {
    if media_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let query_body = anilist_batch_remote_progress_body(media_ids);
    let (q_status, q_resp) = transport.request(
        Method::Post,
        TrackerProviderKind::AniList.api_endpoint(),
        Some(token),
        Some("application/json"),
        Some(query_body.as_bytes()),
    )?;
    if q_status == 401 {
        return Err(TrackerError::Unauthorized("AniList"));
    }
    if q_status == 429 {
        return Err(TrackerError::RateLimited("AniList"));
    }
    if !(200..300).contains(&q_status) {
        return Err(TrackerError::Network(format!("HTTP {q_status}")));
    }
    anilist_parse_batch_remote_progress(&q_resp, media_ids)
}

/// Push a tracker update using an already-fetched `RemoteMediaListState` (single HTTP round-trip).
pub fn push_tracker_update_with_remote(
    transport: &dyn TrackerTransport,
    token: &str,
    update: &PendingTrackerUpdate,
    remote: &RemoteMediaListState,
) -> Result<(), TrackerError> {
    let remote_progress = remote.progress_for(update.sync_unit);
    let already_completed = remote.status.as_deref() == Some("COMPLETED");
    let next_progress = remote_progress.max(update.progress);
    let reached_remote_total = remote
        .total_for(update.sync_unit)
        .is_some_and(|total| total > 0 && next_progress >= total);
    let next_status = if already_completed
        || reached_remote_total
        || update.status == TrackerMediaStatus::Completed
    {
        TrackerMediaStatus::Completed
    } else {
        update.status
    };
    let send_started = (!remote.has_started_at)
        .then_some(update.started_at)
        .flatten();
    let send_completed = (next_status == TrackerMediaStatus::Completed && !remote.has_completed_at)
        .then_some(update.completed_at.or_else(|| {
            (!already_completed)
                .then(|| FuzzyDate::from_epoch_secs(update.queued_at_epoch_secs))
                .flatten()
        }))
        .flatten();
    // Skip redundant mutation when AniList is already at or ahead of this state.
    let status_unchanged = remote
        .status
        .as_deref()
        .is_some_and(|s| s == next_status.anilist_str());
    if next_progress == remote_progress
        && status_unchanged
        && send_started.is_none()
        && send_completed.is_none()
    {
        return Ok(());
    }

    let body = anilist_update_body(
        update.media_id,
        update.sync_unit,
        next_progress,
        next_status,
        send_started,
        send_completed,
    );
    let (status, resp) = transport.request(
        Method::Post,
        update.provider.api_endpoint(),
        Some(token),
        Some("application/json"),
        Some(body.as_bytes()),
    )?;
    if status == 401 {
        return Err(TrackerError::Unauthorized(update.provider.label()));
    }
    if status == 429 {
        return Err(TrackerError::RateLimited(update.provider.label()));
    }
    if !(200..300).contains(&status) {
        return Err(TrackerError::Network(format!("HTTP {status}")));
    }
    let _ = anilist_check_graphql_errors(&resp)?;
    Ok(())
}

pub fn push_tracker_update(
    transport: &dyn TrackerTransport,
    token: &str,
    update: &PendingTrackerUpdate,
) -> Result<(), TrackerError> {
    match update.provider {
        TrackerProviderKind::AniList => {
            // Query current remote state first so local updates never downgrade higher
            // cross-device progress or flip COMPLETED back to CURRENT.
            let query_body = anilist_remote_progress_body(update.media_id);
            let (q_status, q_resp) = transport.request(
                Method::Post,
                update.provider.api_endpoint(),
                Some(token),
                Some("application/json"),
                Some(query_body.as_bytes()),
            )?;
            if q_status == 401 {
                return Err(TrackerError::Unauthorized(update.provider.label()));
            }
            if q_status == 429 {
                return Err(TrackerError::RateLimited(update.provider.label()));
            }
            if !(200..300).contains(&q_status) {
                return Err(TrackerError::Network(format!("HTTP {q_status}")));
            }
            let remote = anilist_parse_remote_progress(&q_resp, update.sync_unit)?;
            push_tracker_update_with_remote(transport, token, update, &remote)
        }
    }
}

// ---------------------------------------------------------------------------
// Native AniList Hub Client (Stats, Collections, Browse/Search, List Mutations)
// ---------------------------------------------------------------------------

/// Media type for the native AniList Hub browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AniListMediaKind {
    #[default]
    Manga,
    Anime,
}

impl AniListMediaKind {
    pub const ALL: [Self; 2] = [Self::Manga, Self::Anime];
    pub const LABELS: [&'static str; 2] = ["Manga", "Anime"];

    pub const fn index(self) -> usize {
        match self {
            Self::Manga => 0,
            Self::Anime => 1,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::Anime,
            _ => Self::Manga,
        }
    }

    pub const fn graphql_name(self) -> &'static str {
        match self {
            Self::Manga => "MANGA",
            Self::Anime => "ANIME",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Manga => "Manga",
            Self::Anime => "Anime",
        }
    }

    pub const fn unit_short(self) -> &'static str {
        match self {
            Self::Manga => "Ch.",
            Self::Anime => "Ep.",
        }
    }

    pub const fn url_segment(self) -> &'static str {
        match self {
            Self::Manga => "manga",
            Self::Anime => "anime",
        }
    }
}

/// AniList user list status for both anime and manga entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AniListListStatus {
    Current,
    Planning,
    Completed,
    Paused,
    Dropped,
    Repeating,
}

impl AniListListStatus {
    pub const ALL: [Self; 6] = [
        Self::Current,
        Self::Planning,
        Self::Completed,
        Self::Paused,
        Self::Dropped,
        Self::Repeating,
    ];

    pub const fn graphql_name(self) -> &'static str {
        match self {
            Self::Current => "CURRENT",
            Self::Planning => "PLANNING",
            Self::Completed => "COMPLETED",
            Self::Paused => "PAUSED",
            Self::Dropped => "DROPPED",
            Self::Repeating => "REPEATING",
        }
    }

    pub fn from_graphql(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "CURRENT" => Some(Self::Current),
            "PLANNING" => Some(Self::Planning),
            "COMPLETED" => Some(Self::Completed),
            "PAUSED" => Some(Self::Paused),
            "DROPPED" => Some(Self::Dropped),
            "REPEATING" => Some(Self::Repeating),
            _ => None,
        }
    }

    pub const fn label(self, kind: AniListMediaKind) -> &'static str {
        match (self, kind) {
            (Self::Current, AniListMediaKind::Anime) => "Watching",
            (Self::Current, AniListMediaKind::Manga) => "Reading",
            (Self::Planning, _) => "Planning",
            (Self::Completed, _) => "Completed",
            (Self::Paused, _) => "Paused",
            (Self::Dropped, _) => "Dropped",
            (Self::Repeating, AniListMediaKind::Anime) => "Rewatching",
            (Self::Repeating, AniListMediaKind::Manga) => "Rereading",
        }
    }
}

/// Account-level anime & manga statistics returned by AniList `Viewer.statistics`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AniListStats {
    pub anime_count: u32,
    pub episodes_watched: u32,
    pub minutes_watched: u32,
    pub anime_mean_score: f32,
    pub manga_count: u32,
    pub chapters_read: u32,
    pub volumes_read: u32,
    pub manga_mean_score: f32,
}

/// Upcoming episode schedule returned directly by AniList's `nextAiringEpisode` GraphQL field.
/// Note: AniList's API v2 provides this schedule for Anime only (Manga/Manhwa has no equivalent field).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NextAiringEpisode {
    pub airing_at: u64,
    pub time_until_airing: i64,
    pub episode: u32,
}

impl NextAiringEpisode {
    /// Format a concise card pill directly from AniList's `timeUntilAiring` and `airingAt` values,
    /// using Rune's native `rune_core::time::LocalTime` for calendar dates when >= 7 days away.
    pub fn format_card_label(self) -> Option<String> {
        let secs = self.time_until_airing;
        if secs < -86_400 {
            return None;
        }
        if secs <= 0 {
            return Some(format!("Ep {} airing", self.episode));
        }
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3_600;
        let mins = (secs % 3_600) / 60;
        if days >= 7 {
            let date = format_airing_date(self.airing_at);
            Some(format!("Ep {} · {date} ({days}d)", self.episode))
        } else if days >= 1 {
            Some(format!("Ep {} · {days}d {hours}h", self.episode))
        } else if hours >= 1 {
            Some(format!("Ep {} · {hours}h {mins}m", self.episode))
        } else {
            Some(format!("Ep {} · {}m", self.episode, mins.max(1)))
        }
    }
}

fn format_airing_date(epoch_secs: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let ts = rune_core::time::LocalTime::at(epoch_secs as i64 * 1000);
    let month = MONTHS
        .get((ts.month.saturating_sub(1)) as usize)
        .copied()
        .unwrap_or("?");
    format!("{month} {}", ts.day)
}

/// A single anime or manga entry for the native AniList Hub (from user lists or search/trending).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AniListListItem {
    pub entry_id: Option<u64>,
    pub media_id: u64,
    pub kind: AniListMediaKind,
    pub title: String,
    pub cover_url: Option<String>,
    pub cover_color: Option<String>,
    pub banner_url: Option<String>,
    pub format: Option<String>,
    pub media_status: Option<String>,
    pub list_status: Option<AniListListStatus>,
    pub progress: u32,
    pub progress_volumes: u32,
    pub total_episodes: Option<u32>,
    pub total_chapters: Option<u32>,
    pub total_volumes: Option<u32>,
    pub score: f32,
    pub average_score: Option<u32>,
    pub genres: Vec<String>,
    pub year: Option<u32>,
    pub start_date_label: Option<String>,
    pub description: Option<String>,
    pub next_airing_episode: Option<NextAiringEpisode>,
}

impl Default for AniListListItem {
    fn default() -> Self {
        Self {
            entry_id: None,
            media_id: 0,
            kind: AniListMediaKind::Manga,
            title: String::new(),
            cover_url: None,
            cover_color: None,
            banner_url: None,
            format: None,
            media_status: None,
            list_status: None,
            progress: 0,
            progress_volumes: 0,
            total_episodes: None,
            total_chapters: None,
            total_volumes: None,
            score: 0.0,
            average_score: None,
            genres: Vec::new(),
            year: None,
            start_date_label: None,
            description: None,
            next_airing_episode: None,
        }
    }
}

impl AniListListItem {
    /// Unified schedule pill label for cards (and hero facts):
    /// 1. Anime `nextAiringEpisode` countdown/date from AniList.
    /// 2. Upcoming (`Not Yet Released` / `Upcoming`) Anime `Ep 1` release date from AniList `startDate`.
    /// 3. Active Manga/Manhwa `Publishing` status pill.
    pub fn card_schedule_label(&self) -> Option<String> {
        if let Some(label) = self.next_airing_episode.and_then(|ae| ae.format_card_label()) {
            return Some(label);
        }
        let is_upcoming = self.media_status.as_deref().is_some_and(|st| {
            st.eq_ignore_ascii_case("Not Yet Released") || st.eq_ignore_ascii_case("Upcoming")
        });
        if self.kind == AniListMediaKind::Anime && is_upcoming {
            if let Some(date) = self.start_date_label.as_deref() {
                return Some(format!("Ep 1 · {date}"));
            }
            return Some("Upcoming".to_owned());
        }
        if self.kind == AniListMediaKind::Manga
            && self
                .media_status
                .as_deref()
                .is_some_and(|st| st.eq_ignore_ascii_case("Publishing") || st.eq_ignore_ascii_case("Releasing"))
        {
            return Some("Publishing".to_owned());
        }
        None
    }
    pub fn total_progress(&self) -> Option<u32> {
        match self.kind {
            AniListMediaKind::Anime => self.total_episodes,
            AniListMediaKind::Manga => self.total_chapters,
        }
    }

    pub fn progress_fraction(&self) -> Option<f32> {
        let total = self.total_progress()?;
        if total == 0 || self.progress == 0 {
            return None;
        }
        Some((self.progress as f32 / total as f32).clamp(0.0, 1.0))
    }

    pub fn web_url(&self) -> String {
        format!("https://anilist.co/{}/{}", self.kind.url_segment(), self.media_id)
    }
}

fn post_anilist_graphql(
    transport: &dyn TrackerTransport,
    token: Option<&str>,
    body: &str,
) -> Result<Value, TrackerError> {
    let (status, resp) = transport.request(
        Method::Post,
        TrackerProviderKind::AniList.api_endpoint(),
        token,
        Some("application/json"),
        Some(body.as_bytes()),
    )?;
    if status == 401 {
        return Err(TrackerError::Unauthorized("AniList"));
    }
    if status == 429 {
        return Err(TrackerError::RateLimited("AniList"));
    }
    if !(200..300).contains(&status) {
        return Err(TrackerError::Network(format!("HTTP {status}")));
    }
    anilist_check_graphql_errors(&resp)
}

fn format_media_format(raw: &str) -> String {
    match raw {
        "TV" => "TV".into(),
        "TV_SHORT" => "TV Short".into(),
        "MOVIE" => "Movie".into(),
        "SPECIAL" => "Special".into(),
        "OVA" => "OVA".into(),
        "ONA" => "ONA".into(),
        "MUSIC" => "Music".into(),
        "MANGA" => "Manga".into(),
        "NOVEL" => "Light Novel".into(),
        "ONE_SHOT" => "One-shot".into(),
        other => other.replace('_', " "),
    }
}

fn format_media_status(raw: &str) -> String {
    match raw {
        "FINISHED" => "Finished".into(),
        "RELEASING" => "Ongoing".into(),
        "NOT_YET_RELEASED" => "Upcoming".into(),
        "CANCELLED" => "Cancelled".into(),
        "HIATUS" => "Hiatus".into(),
        other => other.replace('_', " "),
    }
}

fn parse_hub_media_node(
    media: &Value,
    default_kind: AniListMediaKind,
    entry_id: Option<u64>,
    list_status: Option<AniListListStatus>,
    progress: u32,
    progress_volumes: u32,
    score: f32,
) -> Option<AniListListItem> {
    let media_id = media.get("id")?.as_u64()?;
    let title = media
        .pointer("/title/english")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            media
                .pointer("/title/romaji")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| media.pointer("/title/native").and_then(Value::as_str))
        .unwrap_or("Untitled")
        .to_owned();
    let kind = media
        .get("type")
        .and_then(Value::as_str)
        .map_or(default_kind, |t| {
            if t.eq_ignore_ascii_case("ANIME") {
                AniListMediaKind::Anime
            } else {
                AniListMediaKind::Manga
            }
        });
    let cover_url = media
        .pointer("/coverImage/large")
        .or_else(|| media.pointer("/coverImage/extraLarge"))
        .or_else(|| media.pointer("/coverImage/medium"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let cover_color = media
        .pointer("/coverImage/color")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let banner_url = media
        .get("bannerImage")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let format = media.get("format").and_then(Value::as_str).map(format_media_format);
    let media_status = media.get("status").and_then(Value::as_str).map(format_media_status);
    let total_episodes = media.get("episodes").and_then(Value::as_u64).map(|v| v as u32);
    let total_chapters = media.get("chapters").and_then(Value::as_u64).map(|v| v as u32);
    let total_volumes = media.get("volumes").and_then(Value::as_u64).map(|v| v as u32);
    let average_score = media.get("averageScore").and_then(Value::as_u64).map(|v| v as u32);
    let genres = media
        .get("genres")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(4)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let year = media
        .pointer("/startDate/year")
        .and_then(Value::as_u64)
        .map(|y| y as u32);
    let start_date_label = media.get("startDate").and_then(|node| {
        let y = node.get("year").and_then(Value::as_u64)?;
        let m = node.get("month").and_then(Value::as_u64);
        let d = node.get("day").and_then(Value::as_u64);
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let m_str = m.and_then(|v| MONTHS.get(v.checked_sub(1)? as usize).copied());
        match (m_str, d) {
            (Some(ms), Some(day)) => Some(format!("{ms} {day}, {y}")),
            (Some(ms), None) => Some(format!("{ms} {y}")),
            _ => Some(format!("{y}")),
        }
    });
    let description = media
        .get("description")
        .and_then(Value::as_str)
        .map(strip_html_plain_text)
        .filter(|s| !s.is_empty());
    let next_airing_episode = media.get("nextAiringEpisode").and_then(|ae| {
        let airing_at = ae.get("airingAt").and_then(Value::as_u64)?;
        let time_until_airing = ae.get("timeUntilAiring").and_then(Value::as_i64)?;
        let episode = ae.get("episode").and_then(Value::as_u64)? as u32;
        Some(NextAiringEpisode {
            airing_at,
            time_until_airing,
            episode,
        })
    });

    Some(AniListListItem {
        entry_id,
        media_id,
        kind,
        title,
        cover_url,
        cover_color,
        banner_url,
        format,
        media_status,
        list_status,
        progress,
        progress_volumes,
        total_episodes,
        total_chapters,
        total_volumes,
        score,
        average_score,
        genres,
        year,
        start_date_label,
        description,
        next_airing_episode,
    })
}

const HUB_MEDIA_FIELDS: &str = r#"id type title { english romaji native } coverImage { large medium color } bannerImage format status episodes chapters volumes averageScore genres startDate { year month day } description(asHtml: false) nextAiringEpisode { airingAt timeUntilAiring episode }"#;

/// GraphQL query for the connected viewer's anime & manga statistics.
pub fn anilist_stats_body() -> String {
    serde_json::json!({
        "query": "query { Viewer { statistics { anime { count episodesWatched minutesWatched meanScore } manga { count chaptersRead volumesRead meanScore } } } }"
    })
    .to_string()
}

/// Parse [`AniListStats`] from an AniList GraphQL response.
pub fn anilist_parse_stats(body: &str) -> Result<AniListStats, TrackerError> {
    let val = anilist_check_graphql_errors(body)?;
    let stats = val
        .pointer("/data/Viewer/statistics")
        .ok_or_else(|| TrackerError::Parse("missing Viewer.statistics".into()))?;
    let a = stats.get("anime").unwrap_or(&Value::Null);
    let m = stats.get("manga").unwrap_or(&Value::Null);
    Ok(AniListStats {
        anime_count: a.get("count").and_then(Value::as_u64).unwrap_or(0) as u32,
        episodes_watched: a.get("episodesWatched").and_then(Value::as_u64).unwrap_or(0) as u32,
        minutes_watched: a.get("minutesWatched").and_then(Value::as_u64).unwrap_or(0) as u32,
        anime_mean_score: a.get("meanScore").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        manga_count: m.get("count").and_then(Value::as_u64).unwrap_or(0) as u32,
        chapters_read: m.get("chaptersRead").and_then(Value::as_u64).unwrap_or(0) as u32,
        volumes_read: m.get("volumesRead").and_then(Value::as_u64).unwrap_or(0) as u32,
        manga_mean_score: m.get("meanScore").and_then(Value::as_f64).unwrap_or(0.0) as f32,
    })
}

pub fn fetch_anilist_stats(
    transport: &dyn TrackerTransport,
    token: &str,
) -> Result<AniListStats, TrackerError> {
    let val = post_anilist_graphql(transport, Some(token), &anilist_stats_body())?;
    let stats = val
        .pointer("/data/Viewer/statistics")
        .ok_or_else(|| TrackerError::Parse("missing Viewer.statistics".into()))?;
    let a = stats.get("anime").unwrap_or(&Value::Null);
    let m = stats.get("manga").unwrap_or(&Value::Null);
    Ok(AniListStats {
        anime_count: a.get("count").and_then(Value::as_u64).unwrap_or(0) as u32,
        episodes_watched: a.get("episodesWatched").and_then(Value::as_u64).unwrap_or(0) as u32,
        minutes_watched: a.get("minutesWatched").and_then(Value::as_u64).unwrap_or(0) as u32,
        anime_mean_score: a.get("meanScore").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        manga_count: m.get("count").and_then(Value::as_u64).unwrap_or(0) as u32,
        chapters_read: m.get("chaptersRead").and_then(Value::as_u64).unwrap_or(0) as u32,
        volumes_read: m.get("volumesRead").and_then(Value::as_u64).unwrap_or(0) as u32,
        manga_mean_score: m.get("meanScore").and_then(Value::as_f64).unwrap_or(0.0) as f32,
    })
}

/// GraphQL query for the user's anime or manga `MediaListCollection`, optionally scoped to
/// a single `status` slice (`CURRENT`, `PLANNING`, `COMPLETED`, etc.) so AniList returns only
/// the requested subset with minimal payload and latency.
pub fn anilist_collection_body(
    user_id: u64,
    kind: AniListMediaKind,
    status: Option<AniListListStatus>,
) -> String {
    match status {
        Some(st) => {
            let query = format!(
                "query($userId: Int, $type: MediaType, $status: MediaListStatus) {{ MediaListCollection(userId: $userId, type: $type, status: $status) {{ lists {{ entries {{ id status progress progressVolumes score(format: POINT_10_DECIMAL) media {{ {HUB_MEDIA_FIELDS} }} }} }} }} }}"
            );
            serde_json::json!({
                "query": query,
                "variables": {
                    "userId": user_id,
                    "type": kind.graphql_name(),
                    "status": st.graphql_name(),
                }
            })
            .to_string()
        }
        None => {
            let query = format!(
                "query($userId: Int, $type: MediaType) {{ MediaListCollection(userId: $userId, type: $type) {{ lists {{ entries {{ id status progress progressVolumes score(format: POINT_10_DECIMAL) media {{ {HUB_MEDIA_FIELDS} }} }} }} }} }}"
            );
            serde_json::json!({
                "query": query,
                "variables": {
                    "userId": user_id,
                    "type": kind.graphql_name(),
                }
            })
            .to_string()
        }
    }
}

/// Parse deduplicated [`AniListListItem`] entries from a `MediaListCollection` response.
pub fn anilist_parse_collection(
    body: &str,
    kind: AniListMediaKind,
) -> Result<Vec<AniListListItem>, TrackerError> {
    let val = anilist_check_graphql_errors(body)?;
    Ok(parse_collection_value(&val, kind))
}

fn parse_collection_value(val: &Value, kind: AniListMediaKind) -> Vec<AniListListItem> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let Some(lists) = val
        .pointer("/data/MediaListCollection/lists")
        .and_then(Value::as_array)
    else {
        return items;
    };
    for list in lists {
        let Some(entries) = list.get("entries").and_then(Value::as_array) else {
            continue;
        };
        for entry in entries {
            let entry_id = entry.get("id").and_then(Value::as_u64);
            let list_status = entry
                .get("status")
                .and_then(Value::as_str)
                .and_then(AniListListStatus::from_graphql);
            let progress = entry.get("progress").and_then(Value::as_u64).unwrap_or(0) as u32;
            let progress_volumes = entry
                .get("progressVolumes")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            let score = entry.get("score").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let Some(media) = entry.get("media") else {
                continue;
            };
            if let Some(item) = parse_hub_media_node(
                media,
                kind,
                entry_id,
                list_status,
                progress,
                progress_volumes,
                score,
            ) && seen.insert(item.media_id)
            {
                items.push(item);
            }
        }
    }
    items
}

pub fn fetch_anilist_collection(
    transport: &dyn TrackerTransport,
    token: &str,
    user_id: u64,
    kind: AniListMediaKind,
    status: Option<AniListListStatus>,
) -> Result<Vec<AniListListItem>, TrackerError> {
    let val = post_anilist_graphql(
        transport,
        Some(token),
        &anilist_collection_body(user_id, kind, status),
    )?;
    Ok(parse_collection_value(&val, kind))
}

/// GraphQL query for browsing trending titles or searching AniList for anime or manga.
pub fn anilist_browse_search_body(query: &str, kind: AniListMediaKind) -> String {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let gql = format!(
            "query($type: MediaType) {{ Page(page: 1, perPage: 30) {{ media(type: $type, sort: TRENDING_DESC, isAdult: false) {{ {HUB_MEDIA_FIELDS} mediaListEntry {{ id status progress progressVolumes score(format: POINT_10_DECIMAL) }} }} }} }}"
        );
        serde_json::json!({
            "query": gql,
            "variables": { "type": kind.graphql_name() }
        })
        .to_string()
    } else {
        let gql = format!(
            "query($search: String, $type: MediaType) {{ Page(page: 1, perPage: 30) {{ media(search: $search, type: $type, sort: POPULARITY_DESC, isAdult: false) {{ {HUB_MEDIA_FIELDS} mediaListEntry {{ id status progress progressVolumes score(format: POINT_10_DECIMAL) }} }} }} }}"
        );
        serde_json::json!({
            "query": gql,
            "variables": { "search": trimmed, "type": kind.graphql_name() }
        })
        .to_string()
    }
}

/// Parse [`AniListListItem`] results from a `Page.media` search/trending response.
pub fn anilist_parse_browse_search(
    body: &str,
    kind: AniListMediaKind,
) -> Result<Vec<AniListListItem>, TrackerError> {
    let val = anilist_check_graphql_errors(body)?;
    Ok(parse_browse_value(&val, kind))
}

fn parse_browse_value(val: &Value, kind: AniListMediaKind) -> Vec<AniListListItem> {
    let Some(arr) = val.pointer("/data/Page/media").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|media| {
            let mle = media.get("mediaListEntry").filter(|v| !v.is_null());
            let entry_id = mle.and_then(|e| e.get("id")).and_then(Value::as_u64);
            let list_status = mle
                .and_then(|e| e.get("status"))
                .and_then(Value::as_str)
                .and_then(AniListListStatus::from_graphql);
            let progress = mle
                .and_then(|e| e.get("progress"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            let progress_volumes = mle
                .and_then(|e| e.get("progressVolumes"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            let score = mle
                .and_then(|e| e.get("score"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            parse_hub_media_node(
                media,
                kind,
                entry_id,
                list_status,
                progress,
                progress_volumes,
                score,
            )
        })
        .collect()
}

pub fn fetch_anilist_browse_search(
    transport: &dyn TrackerTransport,
    token: Option<&str>,
    query: &str,
    kind: AniListMediaKind,
) -> Result<Vec<AniListListItem>, TrackerError> {
    let val = post_anilist_graphql(
        transport,
        token,
        &anilist_browse_search_body(query, kind),
    )?;
    Ok(parse_browse_value(&val, kind))
}

/// GraphQL mutation to add or update an anime/manga entry on the user's AniList.
pub fn anilist_save_entry_body(
    media_id: u64,
    status: AniListListStatus,
    progress: u32,
    progress_volumes: u32,
    score: f32,
) -> String {
    let mut vars = serde_json::json!({
        "mediaId": media_id,
        "status": status.graphql_name(),
        "progress": progress,
        "score": score,
    });
    if progress_volumes > 0
        && let Some(obj) = vars.as_object_mut()
    {
        obj.insert("progressVolumes".into(), serde_json::json!(progress_volumes));
    }
    serde_json::json!({
        "query": "mutation($mediaId: Int, $status: MediaListStatus, $progress: Int, $progressVolumes: Int, $score: Float) { SaveMediaListEntry(mediaId: $mediaId, status: $status, progress: $progress, progressVolumes: $progressVolumes, score: $score) { id status progress progressVolumes score(format: POINT_10_DECIMAL) } }",
        "variables": vars
    })
    .to_string()
}

/// Save (add or update) a user's AniList entry and return its `entry_id`.
pub fn save_anilist_list_entry(
    transport: &dyn TrackerTransport,
    token: &str,
    media_id: u64,
    status: AniListListStatus,
    progress: u32,
    progress_volumes: u32,
    score: f32,
) -> Result<u64, TrackerError> {
    let body = anilist_save_entry_body(media_id, status, progress, progress_volumes, score);
    let val = post_anilist_graphql(transport, Some(token), &body)?;
    val.pointer("/data/SaveMediaListEntry/id")
        .and_then(Value::as_u64)
        .ok_or_else(|| TrackerError::Parse("missing SaveMediaListEntry.id".into()))
}

/// GraphQL mutation to remove an entry from the user's AniList.
pub fn anilist_delete_entry_body(entry_id: u64) -> String {
    serde_json::json!({
        "query": "mutation($id: Int) { DeleteMediaListEntry(id: $id) { deleted } }",
        "variables": { "id": entry_id }
    })
    .to_string()
}

pub fn delete_anilist_list_entry(
    transport: &dyn TrackerTransport,
    token: &str,
    entry_id: u64,
) -> Result<bool, TrackerError> {
    let val = post_anilist_graphql(
        transport,
        Some(token),
        &anilist_delete_entry_body(entry_id),
    )?;
    Ok(val
        .pointer("/data/DeleteMediaListEntry/deleted")
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implicit_oauth_url_and_token_body_parse_cleanly() {
        let url = anilist_implicit_url("12345");
        assert_eq!(
            url,
            "https://anilist.co/api/v2/oauth/authorize?client_id=12345&response_type=token"
        );
        assert_eq!(
            parse_implicit_token_body("access_token=tok_abc123"),
            Ok("tok_abc123".to_owned())
        );
        assert!(matches!(
            parse_implicit_token_body("access_token="),
            Err(TrackerError::OAuthCallback(_))
        ));
        assert!(matches!(
            parse_implicit_token_body("foo=bar"),
            Err(TrackerError::OAuthCallback(_))
        ));
    }

    #[test]
    fn keychain_round_trip_uses_memory_store() {
        let creds = Credentials::memory();
        save_tracker_token_in(&creds, TrackerProviderKind::AniList, "tok_abc").expect("save");
        assert_eq!(
            load_tracker_token_in(&creds, TrackerProviderKind::AniList),
            Ok(Some("tok_abc".to_owned()))
        );
        delete_tracker_token_in(&creds, TrackerProviderKind::AniList).expect("delete");
        assert_eq!(
            load_tracker_token_in(&creds, TrackerProviderKind::AniList),
            Ok(None)
        );
    }

    #[test]
    fn extracts_ids_numbers_and_computes_monotonic_updates() {
        let meta = ComicMetadata {
            web: Some("https://anilist.co/manga/30002/Berserk/".into()),
            number: Some("12.5".into()),
            ..Default::default()
        };
        assert_eq!(
            extract_comic_info_tracker_id(&meta),
            Some((TrackerProviderKind::AniList, 30002))
        );
        assert_eq!(
            detect_volume_or_chapter_number("Berserk c12.5", &meta, SyncUnit::Chapter),
            Some(12)
        );
        assert_eq!(
            detect_volume_or_chapter_number("Berserk v03 (Digital) [Group]", &ComicMetadata::default(), SyncUnit::Volume),
            Some(3)
        );
        assert_eq!(
            clean_series_search_query("Berserk (Digital) [Group]"),
            "Berserk"
        );

        let binding = SeriesTrackerBinding {
            provider: TrackerProviderKind::AniList,
            media_id: 30002,
            title_snapshot: "Berserk".into(),
            sync_unit: SyncUnit::Volume,
            total_chapters: None,
            total_volumes: Some(42),
        };
        assert_eq!(
            compute_tracker_update(&binding, 5, 8),
            (8, TrackerMediaStatus::Current)
        );
        assert_eq!(
            compute_tracker_update(&binding, 42, 41),
            (42, TrackerMediaStatus::Completed)
        );
    }

    #[test]
    fn offline_queue_coalesces_monotonically() {
        let mut q = Vec::new();
        enqueue_tracker_update(
            &mut q,
            PendingTrackerUpdate {
                provider: TrackerProviderKind::AniList,
                media_id: 1,
                sync_unit: SyncUnit::Volume,
                progress: 3,
                status: TrackerMediaStatus::Current,
                queued_at_epoch_secs: 100,
                started_at: FuzzyDate::from_epoch_secs(1_700_000_000),
                completed_at: None,
            },
        );
        enqueue_tracker_update(
            &mut q,
            PendingTrackerUpdate {
                provider: TrackerProviderKind::AniList,
                media_id: 1,
                sync_unit: SyncUnit::Volume,
                progress: 2,
                status: TrackerMediaStatus::Current,
                queued_at_epoch_secs: 110,
                started_at: None,
                completed_at: None,
            },
        );
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].progress, 3);
        enqueue_tracker_update(
            &mut q,
            PendingTrackerUpdate {
                provider: TrackerProviderKind::AniList,
                media_id: 1,
                sync_unit: SyncUnit::Volume,
                progress: 10,
                status: TrackerMediaStatus::Completed,
                queued_at_epoch_secs: 120,
                started_at: None,
                completed_at: FuzzyDate::from_epoch_secs(1_700_100_000),
            },
        );
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].progress, 10);
        assert_eq!(q[0].status, TrackerMediaStatus::Completed);
        assert!(q[0].started_at.is_some());
        assert!(q[0].completed_at.is_some());
    }

    #[test]
    fn parses_anilist_search_response() {
        let al = r#"{"data":{"Page":{"media":[{"id":30002,"title":{"english":"Berserk","romaji":"Berserk"},"chapters":null,"volumes":42,"startDate":{"year":1989}}]}}}"#;
        let parsed = anilist_parse_search(al).expect("anilist parse");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].media_id, 30002);
        assert_eq!(parsed[0].total_volumes, Some(42));
        assert_eq!(parsed[0].year, Some(1989));

        // Numeric queries use direct GraphQL Media(id:) lookup.
        let id_body = anilist_search_body("30002");
        assert!(id_body.contains("Media(id: $id"));
        let single = r#"{"data":{"Media":{"id":30002,"title":{"english":"Berserk","romaji":"Berserk"},"chapters":null,"volumes":42,"startDate":{"year":1989}}}}"#;
        let parsed_single = anilist_parse_search(single).expect("single media parse");
        assert_eq!(parsed_single.len(), 1);
        assert_eq!(parsed_single[0].media_id, 30002);

        // HTTP 200 GraphQL errors must fail rather than silently dropping updates.
        let err_401 = r#"{"errors":[{"status":401,"message":"Invalid token"}]}"#;
        assert_eq!(
            anilist_check_graphql_errors(err_401),
            Err(TrackerError::Unauthorized("AniList"))
        );
    }

    #[test]
    fn number_detection_handles_dotted_markers_and_skips_years() {
        let empty = ComicMetadata::default();
        assert_eq!(
            detect_volume_or_chapter_number("Berserk v.04", &empty, SyncUnit::Volume),
            Some(4)
        );
        assert_eq!(
            detect_volume_or_chapter_number("Berserk c.12.5", &empty, SyncUnit::Chapter),
            Some(12)
        );
        assert_eq!(
            detect_volume_or_chapter_number("Berserk 1989", &empty, SyncUnit::Volume),
            None
        );
    }

    #[test]
    fn push_tracker_update_never_downgrades_remote_progress() {
        use std::sync::Mutex;

        struct MockTransport {
            calls: Mutex<Vec<String>>,
            remote_resp: String,
        }
        impl TrackerTransport for MockTransport {
            fn request(
                &self,
                _method: Method,
                _url: &str,
                _bearer_token: Option<&str>,
                _content_type: Option<&str>,
                body: Option<&[u8]>,
            ) -> Result<(u16, String), TrackerError> {
                let s = String::from_utf8_lossy(body.unwrap_or(&[])).into_owned();
                let mut calls = self.calls.lock().expect("lock");
                let is_first = calls.is_empty();
                calls.push(s);
                if is_first {
                    Ok((200, self.remote_resp.clone()))
                } else {
                    Ok((200, r#"{"data":{"SaveMediaListEntry":{"id":1}}}"#.to_owned()))
                }
            }
        }

        // Remote already at vol 10 COMPLETED; local finished vol 3 CURRENT -> skip mutation.
        let mock = MockTransport {
            calls: Mutex::new(Vec::new()),
            remote_resp:
                r#"{"data":{"Media":{"mediaListEntry":{"progressVolumes":10,"status":"COMPLETED"}}}}"#
                    .to_owned(),
        };
        let update = PendingTrackerUpdate {
            provider: TrackerProviderKind::AniList,
            media_id: 30002,
            sync_unit: SyncUnit::Volume,
            progress: 3,
            status: TrackerMediaStatus::Current,
            queued_at_epoch_secs: 1,
            started_at: None,
            completed_at: None,
        };
        assert_eq!(push_tracker_update(&mock, "tok", &update), Ok(()));
        assert_eq!(
            mock.calls.lock().expect("lock").len(),
            1,
            "already up-to-date COMPLETED entry should skip redundant mutation"
        );
    }

    #[test]
    fn parses_anilist_rich_details_and_strips_html() {
        let json = r#"{
            "data": {
                "Media": {
                    "id": 30002,
                    "title": { "english": "Berserk", "romaji": "Berserk" },
                    "status": "RELEASING",
                    "format": "MANGA",
                    "chapters": null,
                    "volumes": null,
                    "averageScore": 94,
                    "genres": ["Action", "Dark Fantasy", "Drama"],
                    "description": "Guts is a lone swordsman.<br><br>He fights &amp; survives.",
                    "startDate": { "year": 1989, "month": 8, "day": 25 },
                    "endDate": { "year": null, "month": null, "day": null },
                    "staff": {
                        "edges": [
                            { "role": "Story & Art", "node": { "name": { "full": "Kentaro Miura" } } },
                            { "role": "Assistant", "node": { "name": { "full": "Studio Gaga" } } }
                        ]
                    }
                }
            }
        }"#;
        let d = anilist_parse_details(json).expect("details");
        assert_eq!(d.media_id, 30002);
        assert_eq!(d.status.as_deref(), Some("Publishing"));
        assert_eq!(d.format.as_deref(), Some("Manga"));
        assert_eq!(d.start_date.as_deref(), Some("Aug 1989"));
        assert_eq!(d.end_date, None);
        assert_eq!(d.average_score, Some(94));
        assert_eq!(d.authors, vec!["Kentaro Miura"]);
        assert_eq!(d.genres, vec!["Action", "Dark Fantasy", "Drama"]);
        assert_eq!(
            d.description.as_deref(),
            Some("Guts is a lone swordsman.\n\nHe fights & survives.")
        );
    }

    #[test]
    fn parses_anilist_viewer_profile() {
        let json = r#"{"data":{"Viewer":{"id":424242,"name":"GutsReader","avatar":{"medium":"https://s4.anilist.co/file/anilistcdn/user/avatar/medium/default.png"}}}}"#;
        let v = anilist_parse_viewer(json).expect("viewer");
        assert_eq!(v.id, 424242);
        assert_eq!(v.name, "GutsReader");
        assert_eq!(
            v.avatar_url.as_deref(),
            Some("https://s4.anilist.co/file/anilistcdn/user/avatar/medium/default.png")
        );
    }

    #[test]
    fn queue_keeps_earliest_started_at_even_for_lower_progress() {
        let mut q = Vec::new();
        let later = FuzzyDate { year: 2026, month: 5, day: 10 };
        let earlier = FuzzyDate { year: 2026, month: 1, day: 2 };
        enqueue_tracker_update(
            &mut q,
            PendingTrackerUpdate {
                provider: TrackerProviderKind::AniList,
                media_id: 7,
                sync_unit: SyncUnit::Volume,
                progress: 5,
                status: TrackerMediaStatus::Current,
                queued_at_epoch_secs: 200,
                started_at: Some(later),
                completed_at: None,
            },
        );
        enqueue_tracker_update(
            &mut q,
            PendingTrackerUpdate {
                provider: TrackerProviderKind::AniList,
                media_id: 7,
                sync_unit: SyncUnit::Volume,
                progress: 2,
                status: TrackerMediaStatus::Current,
                queued_at_epoch_secs: 210,
                started_at: Some(earlier),
                completed_at: None,
            },
        );
        assert_eq!(q[0].progress, 5);
        assert_eq!(q[0].started_at, Some(earlier));
    }

    #[test]
    fn batch_remote_progress_parses_and_promotes_completed_total() {
        let body = anilist_batch_remote_progress_body(&[30002, 100]);
        assert!(body.contains("m0: Media(id: 30002"));
        assert!(body.contains("m1: Media(id: 100"));
        let resp = r#"{
            "data": {
                "m0": { "id": 30002, "chapters": null, "volumes": 42, "mediaListEntry": { "progress": 0, "progressVolumes": 41, "status": "CURRENT" } },
                "m1": { "id": 100, "chapters": 10, "volumes": null, "mediaListEntry": null }
            }
        }"#;
        let map = anilist_parse_batch_remote_progress(resp, &[30002, 100]).expect("batch parse");
        assert_eq!(map[&30002].progress_volumes, 41);
        assert_eq!(map[&30002].total_volumes, Some(42));
        assert_eq!(map[&100].total_chapters, Some(10));
        assert_eq!(map[&100].status, None);

        // Verify push_tracker_update_with_remote promotes to COMPLETED when remote total is hit
        // and maps HTTP 429 to RateLimited.
        use std::sync::Mutex;
        struct CaptureTransport {
            status: u16,
            sent: Mutex<Vec<String>>,
        }
        impl TrackerTransport for CaptureTransport {
            fn request(
                &self,
                _method: Method,
                _url: &str,
                _bearer_token: Option<&str>,
                _content_type: Option<&str>,
                body: Option<&[u8]>,
            ) -> Result<(u16, String), TrackerError> {
                self.sent.lock().expect("lock").push(String::from_utf8_lossy(body.unwrap_or(&[])).into_owned());
                Ok((self.status, r#"{"data":{"SaveMediaListEntry":{"id":1}}}"#.to_owned()))
            }
        }
        let ok = CaptureTransport { status: 200, sent: Mutex::new(Vec::new()) };
        let upd = PendingTrackerUpdate {
            provider: TrackerProviderKind::AniList,
            media_id: 30002,
            sync_unit: SyncUnit::Volume,
            progress: 42,
            status: TrackerMediaStatus::Current,
            queued_at_epoch_secs: 1_700_000_000,
            started_at: None,
            completed_at: None,
        };
        assert_eq!(push_tracker_update_with_remote(&ok, "tok", &upd, &map[&30002]), Ok(()));
        let sent = ok.sent.lock().expect("lock");
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("COMPLETED"));

        let rl = CaptureTransport { status: 429, sent: Mutex::new(Vec::new()) };
        assert_eq!(
            push_tracker_update_with_remote(&rl, "tok", &upd, &map[&30002]),
            Err(TrackerError::RateLimited("AniList"))
        );
    }

    #[test]
    fn hub_stats_collection_browse_and_save_parse_cleanly() {
        let stats_json = r#"{"data":{"Viewer":{"statistics":{
            "anime":{"count":42,"episodesWatched":512,"minutesWatched":12288,"meanScore":78.5},
            "manga":{"count":19,"chaptersRead":940,"volumesRead":68,"meanScore":82.0}
        }}}}"#;
        let stats = anilist_parse_stats(stats_json).expect("stats");
        assert_eq!(stats.anime_count, 42);
        assert_eq!(stats.episodes_watched, 512);
        assert_eq!(stats.chapters_read, 940);
        assert_eq!(stats.volumes_read, 68);

        let col_json = r#"{"data":{"MediaListCollection":{"lists":[{"entries":[
            {"id":10,"status":"CURRENT","progress":5,"progressVolumes":1,"score":8.5,
             "media":{"id":30002,"type":"MANGA","title":{"english":"Berserk","romaji":"Berserk"},
                      "coverImage":{"large":"https://img/b.jpg"},"format":"MANGA","status":"RELEASING",
                      "chapters":380,"volumes":42,"averageScore":93,"genres":["Action","Fantasy"],
                      "startDate":{"year":1989},"description":"<i>Dark</i> fantasy."}}
        ]}]}}}"#;
        let items = anilist_parse_collection(col_json, AniListMediaKind::Manga).expect("col");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Berserk");
        assert_eq!(items[0].list_status, Some(AniListListStatus::Current));
        assert_eq!(items[0].progress, 5);
        assert_eq!(items[0].description.as_deref(), Some("Dark fantasy."));

        let save_body = anilist_save_entry_body(30002, AniListListStatus::Planning, 0, 0, 0.0);
        assert!(save_body.contains("PLANNING"));
        assert!(save_body.contains("30002"));
    }

    #[test]
    fn next_airing_episode_formats_short_long_and_stale() {
        let now_ep = NextAiringEpisode {
            airing_at: 1_700_000_000,
            time_until_airing: 0,
            episode: 5,
        };
        assert_eq!(now_ep.format_card_label().as_deref(), Some("Ep 5 airing"));

        let short_ep = NextAiringEpisode {
            airing_at: 1_700_000_000,
            time_until_airing: 3 * 86_400 + 4 * 3_600,
            episode: 19,
        };
        assert_eq!(short_ep.format_card_label().as_deref(), Some("Ep 19 · 3d 4h"));

        let long_ep = NextAiringEpisode {
            airing_at: 1_700_000_000,
            time_until_airing: 10 * 86_400,
            episode: 20,
        };
        let label = long_ep.format_card_label().expect("long label");
        assert!(label.starts_with("Ep 20 · ") && label.ends_with("(10d)"), "{label}");

        let stale_ep = NextAiringEpisode {
            airing_at: 1_700_000_000,
            time_until_airing: -90_000,
            episode: 1,
        };
        assert!(stale_ep.format_card_label().is_none());
    }
}
