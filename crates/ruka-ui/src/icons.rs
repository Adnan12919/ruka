//! Single-source-of-truth SVG icon registry for Ruka.
//!
//! Re-exports `rune_kit::glyphs` wherever Rune already provides a glyph, and defines
//! Ruka-specific comic/library `rune::Icon` statics once for reuse across all views.
//! All custom stroked `16×16` icons share `stroke-width="1.35"`, `stroke-linecap="round"`,
//! and `stroke-linejoin="round"` for one unified visual language.

use rune::Icon;

// Re-export native rune-kit glyphs directly (zero duplication).
pub use rune_kit::glyphs::{
    ARROW_RIGHT, CALENDAR, CHECK, CHEVRON_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, CHEVRON_UP,
    CIRCLE_CHECK, CIRCLE_X, CLOCK, CLOSE, EYE, EYE_OFF, FIT, FOLDER, FOLDER_OPEN, INFO, KEYBOARD,
    MINUS, PLUS, SEARCH, STAR, STAR_FILLED, WARNING,
};

pub static LIBRARY: Icon = Icon {
    name: "ruka-library",
    view: 16.0,
    body: r#"<path d="M2.5 3h3v10h-3V3Zm4 0h3v10h-3V3Zm4.2.4 2.8-.6 2 9.6-2.8.6-2-9.6Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static READER: Icon = Icon {
    name: "ruka-reader",
    view: 16.0,
    body: r#"<path d="M2 3.5c1.8-.6 4.2-.6 6 .5 1.8-1.1 4.2-1.1 6-.5v9c-1.8-.6-4.2-.6-6 .5-1.8-1.1-4.2-1.1-6-.5v-9Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 4v9" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static SETTINGS: Icon = Icon {
    name: "ruka-settings",
    view: 16.0,
    body: r#"<path d="M6.8 2h2.4l.4 1.8c.4.1.8.3 1.2.6l1.7-.7 1.2 2.1-1.3 1.2c.1.3.1.7.1 1s0 .7-.1 1l1.3 1.2-1.2 2.1-1.7-.7c-.4.3-.8.5-1.2.6L9.2 14H6.8l-.4-1.8c-.4-.1-.8-.3-1.2-.6l-1.7.7-1.2-2.1L3.6 9c-.1-.3-.1-.7-.1-1s0-.7.1-1L2.3 5.8l1.2-2.1 1.7.7c.4-.3.8-.5 1.2-.6L6.8 2Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><circle cx="8" cy="8" r="2.1" stroke="currentColor" stroke-width="1.35"/>"#,
};

pub static SIDEBAR: Icon = Icon {
    name: "ruka-sidebar",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M6 2.5v11" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static SORT: Icon = Icon {
    name: "ruka-sort",
    view: 16.0,
    body: r#"<path d="M3 4.5h10M5 8h6M7 11.5h2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SORT_ALPHA: Icon = Icon {
    name: "ruka-sort-alpha",
    view: 16.0,
    body: r#"<path d="M3 12.2 5.4 4.2l2.4 8M3.7 9.8h3.4" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M9.6 4.6h4l-4 7.2h4" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static BOOKMARK: Icon = Icon {
    name: "ruka-bookmark",
    view: 16.0,
    body: r#"<path d="M4.5 2.5h7a1 1 0 0 1 1 1v10l-4.5-2.8L3.5 13.5v-10a1 1 0 0 1 1-1Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Solid filled bookmark indicating the current page is bookmarked.
pub static BOOKMARK_FILLED: Icon = Icon {
    name: "ruka-bookmark-filled",
    view: 16.0,
    body: r#"<path d="M4.5 2.5h7a1 1 0 0 1 1 1v10l-4.5-2.8L3.5 13.5v-10a1 1 0 0 1 1-1Z" fill="currentColor" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Single portrait page (unmistakably distinct from double-page spread).
pub static SINGLE_PAGE: Icon = Icon {
    name: "ruka-single-page",
    view: 16.0,
    body: r#"<rect x="3.5" y="2" width="9" height="12" rx="1.4" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M6 5.5h4M6 8h4M6 10.5h2.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

/// Joined open double-page spread with crisp center spine crease.
pub static SPREAD: Icon = Icon {
    name: "ruka-spread",
    view: 16.0,
    body: r#"<path d="M1.8 3.2A1.2 1.2 0 0 1 3 2h5v12H3a1.2 1.2 0 0 1-1.2-1.2V3.2Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 2h5a1.2 1.2 0 0 1 1.2 1.2v9.6A1.2 1.2 0 0 1 13 14H8V2Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Manga reading direction (Right → Left): bold left arrow across a page frame.
pub static DIR_RTL: Icon = Icon {
    name: "ruka-dir-rtl",
    view: 16.0,
    body: r#"<path d="M12.5 8H3.5M6.5 4.8 3.2 8l3.3 3.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M13 2.5v11" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

/// Comic reading direction (Left → Right): bold right arrow from a page edge.
pub static DIR_LTR: Icon = Icon {
    name: "ruka-dir-ltr",
    view: 16.0,
    body: r#"<path d="M3.5 8h9M9.5 4.8 12.8 8l-3.3 3.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M3 2.5v11" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

/// Vertical scroll (Webtoon): downward scroll arrow beside stacked strip edge.
pub static VERTICAL_SCROLL: Icon = Icon {
    name: "ruka-vertical-scroll",
    view: 16.0,
    body: r#"<path d="M8 3v10M4.8 9.8 8 13l3.2-3.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.8 2.5h10.4" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static FULLSCREEN: Icon = Icon {
    name: "ruka-fullscreen",
    view: 16.0,
    body: r#"<path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Exit fullscreen: inward-pointing corner brackets.
pub static FULLSCREEN_EXIT: Icon = Icon {
    name: "ruka-fullscreen-exit",
    view: 16.0,
    body: r#"<path d="M6 2.5V6H2.5M10 2.5V6h3.5M10 13.5V10h3.5M6 13.5V10H2.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Ascending sort order: upward arrow beside bars growing taller.
pub static SORT_ASC: Icon = Icon {
    name: "ruka-sort-asc",
    view: 16.0,
    body: r#"<path d="M4.2 12.8V3.2M2.2 5.2l2-2 2 2M8.8 11.8h5M8.8 8h3.5M8.8 4.2h2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Descending sort order: downward arrow beside bars shrinking shorter.
pub static SORT_DESC: Icon = Icon {
    name: "ruka-sort-desc",
    view: 16.0,
    body: r#"<path d="M4.2 3.2v9.6M2.2 10.8l2 2 2-2M8.8 4.2h5M8.8 8h3.5M8.8 11.8h2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Stacked layers indicating series grouping is active.
pub static GROUP_STACK: Icon = Icon {
    name: "ruka-group-stack",
    view: 16.0,
    body: r#"<path d="M8 2.4 2.5 5.3 8 8.2l5.5-2.9L8 2.4Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.5 8.1 8 11l5.5-2.9M2.5 10.8 8 13.7l5.5-2.9" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Dense 3×3 grid for Compact card size.
pub static GRID_COMPACT: Icon = Icon {
    name: "ruka-grid-compact",
    view: 16.0,
    body: r#"<rect x="2.2" y="2.2" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="6.6" y="2.2" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="11" y="2.2" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="2.2" y="6.6" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="6.6" y="6.6" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="11" y="6.6" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="2.2" y="11" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="6.6" y="11" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="11" y="11" width="2.8" height="2.8" rx="0.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

/// Large single/poster card icon for Large card size.
pub static GRID_LARGE: Icon = Icon {
    name: "ruka-grid-large",
    view: 16.0,
    body: r#"<rect x="3" y="2.2" width="10" height="11.6" rx="1.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M5.5 10.6h5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

/// Filled funnel indicating a non-default library filter is active.
pub static FILTER_ACTIVE: Icon = Icon {
    name: "ruka-filter-active",
    view: 16.0,
    body: r#"<path d="M2.5 3.5h11L9.4 8.2v4.1l-2.8 1.2V8.2L2.5 3.5Z" fill="currentColor" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static GRID: Icon = Icon {
    name: "ruka-grid",
    view: 16.0,
    body: r#"<rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="9" y="2.5" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="2.5" y="9" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="9" y="9" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub static LIST: Icon = Icon {
    name: "ruka-list",
    view: 16.0,
    body: r#"<path d="M5.5 4.2h8M5.5 8h8M5.5 11.8h8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="3" cy="4.2" r="0.85" fill="currentColor"/><circle cx="3" cy="8" r="0.85" fill="currentColor"/><circle cx="3" cy="11.8" r="0.85" fill="currentColor"/>"#,
};

pub static FILTER: Icon = Icon {
    name: "ruka-filter",
    view: 16.0,
    body: r#"<path d="M2.5 3.5h11L9.4 8.2v4.1l-2.8 1.2V8.2L2.5 3.5Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static REFRESH: Icon = Icon {
    name: "ruka-refresh",
    view: 16.0,
    body: r#"<path d="M13.2 7.2A5.2 5.2 0 1 1 11.7 4.3M13.2 2.5v2.3h-2.3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static TRASH: Icon = Icon {
    name: "ruka-trash",
    view: 16.0,
    body: r#"<path d="M3 4.5h10M6 4.5V3h4v1.5M4.5 4.5l.6 8.5a1 1 0 0 0 1 .9h3.8a1 1 0 0 0 1-.9l.6-8.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SUN: Icon = Icon {
    name: "ruka-sun",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.6" stroke="currentColor" stroke-width="1.35"/><path d="M8 1.8v1.4M8 12.8v1.4M1.8 8h1.4M12.8 8h1.4M3.6 3.6l1 1M11.4 11.4l1 1M12.4 3.6l-1 1M4.6 11.4l-1 1" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static MOON: Icon = Icon {
    name: "ruka-moon",
    view: 16.0,
    body: r#"<path d="M12.6 10.1A5.2 5.2 0 0 1 5.9 3.4a5.3 5.3 0 1 0 6.7 6.7Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static THEME_AUTO: Icon = Icon {
    name: "ruka-theme-auto",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.35"/><path d="M8 2.5a5.5 5.5 0 0 1 0 11Z" fill="currentColor"/>"#,
};

pub static PALETTE: Icon = Icon {
    name: "ruka-palette",
    view: 16.0,
    body: r#"<path d="M8 2.2a5.8 5.8 0 1 0 0 11.6c1 0 1.6-.6 1.6-1.4 0-.5-.3-.8-.3-1.2 0-.6.5-1 1.2-1h1.3A2 2 0 0 0 13.8 8 5.8 5.8 0 0 0 8 2.2Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><circle cx="5.2" cy="7.2" r="0.8" fill="currentColor"/><circle cx="7.6" cy="5.1" r="0.8" fill="currentColor"/><circle cx="10.4" cy="6.2" r="0.8" fill="currentColor"/>"#,
};

pub static DOWNLOAD: Icon = Icon {
    name: "ruka-download",
    view: 16.0,
    body: r#"<path d="M8 2.5v7.5M5 7.2 8 10.2l3-3M2.8 12.8h10.4" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Open link in external browser.
pub static EXTERNAL_LINK: Icon = Icon {
    name: "ruka-external-link",
    view: 16.0,
    body: r#"<path d="M9.5 2.5h4v4M13.5 2.5 7.5 8.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M12.5 9.2v3a1.3 1.3 0 0 1-1.3 1.3H3.8a1.3 1.3 0 0 1-1.3-1.3V4.8a1.3 1.3 0 0 1 1.3-1.3h3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Link / tracker binding icon.
pub static LINK: Icon = Icon {
    name: "ruka-link",
    view: 16.0,
    body: r#"<path d="M6.8 9.2a3 3 0 0 0 4.2 0l1.9-1.9a3 3 0 0 0-4.2-4.2L7.5 4.3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M9.2 6.8a3 3 0 0 0-4.2 0L3.1 8.7a3 3 0 0 0 4.2 4.2l1.2-1.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Bar chart icon for Sort by Progress.
pub static BAR_CHART: Icon = Icon {
    name: "ruka-bar-chart",
    view: 16.0,
    body: r#"<path d="M3.5 13V8.5M8 13V3.5M12.5 13V6.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Simple hollow circle for Unread status.
pub static CIRCLE: Icon = Icon {
    name: "ruka-circle",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5" stroke="currentColor" stroke-width="1.35"/>"#,
};

/// Document icon for Details / Properties.
pub static FILE_TEXT: Icon = Icon {
    name: "ruka-file-text",
    view: 16.0,
    body: r#"<path d="M4.2 2h5l3.1 3.1V13a1 1 0 0 1-1 1H4.2a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M5.6 8h4.8M5.6 10.8h3.4M9 2v3.3h3.3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Corner rounding setting icon.
pub static CORNER_RADIUS: Icon = Icon {
    name: "ruka-corner-radius",
    view: 16.0,
    body: r#"<path d="M3 13V8.5A5.5 5.5 0 0 1 8.5 3H13" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M13 13H6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-dasharray="1.8 2.2"/>"#,
};

/// Aspect ratio icon for wide-spread threshold setting.
pub static ASPECT_RATIO: Icon = Icon {
    name: "ruka-aspect-ratio",
    view: 16.0,
    body: r#"<rect x="2" y="3.5" width="12" height="9" rx="1.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M4.8 8V6h2M11.2 8v2h-2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Horizontal padding icon for Webtoon side padding setting.
pub static PADDING_X: Icon = Icon {
    name: "ruka-padding-x",
    view: 16.0,
    body: r#"<path d="M2.5 2.5v11M13.5 2.5v11" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><rect x="5.5" y="4" width="5" height="8" rx="1" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

/// Joined vertical panels indicating gapless Webtoon strip mode.
pub static STRIP_GAPLESS: Icon = Icon {
    name: "ruka-strip-gapless",
    view: 16.0,
    body: r#"<rect x="3.5" y="2.2" width="9" height="11.6" rx="1.2" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M3.5 8h9" stroke="currentColor" stroke-width="1.35"/>"#,
};

/// Separated vertical panels indicating spaced Webtoon strip mode.
pub static STRIP_SPACED: Icon = Icon {
    name: "ruka-strip-spaced",
    view: 16.0,
    body: r#"<rect x="3.5" y="1.8" width="9" height="4.8" rx="1.1" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><rect x="3.5" y="9.4" width="9" height="4.8" rx="1.1" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

/// Cloud upload icon for pending AniList sync queue.
pub static CLOUD_UPLOAD: Icon = Icon {
    name: "ruka-cloud-upload",
    view: 16.0,
    body: r#"<path d="M4.4 11.8h-.6a2.6 2.6 0 0 1-.4-5.1A4.1 4.1 0 0 1 11.2 5a2.9 2.9 0 0 1 1 5.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 13.4V7.8M5.8 9.8 8 7.6l2.2 2.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Official full-color AniList SVG logo badge (`#1f2631` square, `#fefefe` "A", `#02a9ff` "L").
pub static ANILIST: Icon = Icon {
    name: "ruka-anilist",
    view: 24.0,
    body: r##"<rect width="24" height="24" rx="5" fill="#1f2631"/><g transform="translate(2.4 2.4) scale(0.8)"><path fill="#02a9ff" d="M11.793 4.045v15.91c0 .709.39 1.101 1.101 1.101H22.9c.71 0 1.1-.392 1.1-1.101V17.53c0-.71-.39-1.101-1.1-1.101h-6.483V4.045c0-.71-.392-1.102-1.101-1.102h-2.422c-.71 0-1.101.392-1.101 1.102Z"/><path fill="#fefefe" d="M6.361 2.943 0 21.056h4.942l1.077-3.133H11.4l1.052 3.133h4.855L10.946 2.943H6.361Zm2.324 5.948 1.688 5.018H7.144l1.541-5.018Z"/></g>"##,
};

/// Official full-color AniList app badge (`#1f2631` square, `#fefefe` "A", `#02a9ff` "L").
pub static ANILIST_BADGE: Icon = Icon {
    name: "ruka-anilist-badge",
    view: 24.0,
    body: r##"<rect width="24" height="24" rx="5" fill="#1f2631"/><g transform="translate(2.4 2.4) scale(0.8)"><path fill="#02a9ff" d="M11.793 4.045v15.91c0 .709.39 1.101 1.101 1.101H22.9c.71 0 1.1-.392 1.1-1.101V17.53c0-.71-.39-1.101-1.1-1.101h-6.483V4.045c0-.71-.392-1.102-1.101-1.102h-2.422c-.71 0-1.101.392-1.101 1.102Z"/><path fill="#fefefe" d="M6.361 2.943 0 21.056h4.942l1.077-3.133H11.4l1.052 3.133h4.855L10.946 2.943H6.361Zm2.324 5.948 1.688 5.018H7.144l1.541-5.018Z"/></g>"##,
};

/// Stacked cylinder icon for Storage and cache settings.
pub static DATABASE: Icon = Icon {
    name: "ruka-database",
    view: 16.0,
    body: r#"<ellipse cx="8" cy="3.8" rx="5" ry="1.8" stroke="currentColor" stroke-width="1.35"/><path d="M3 3.8v8.4c0 1 2.24 1.8 5 1.8s5-.8 5-1.8V3.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><path d="M3 8c0 1 2.24 1.8 5 1.8s5-.8 5-1.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

/// Padlock icon for Privacy and App Lock settings.
pub static LOCK: Icon = Icon {
    name: "ruka-lock",
    view: 16.0,
    body: r#"<rect x="3.2" y="7" width="9.6" height="6.8" rx="1.6" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M5.2 7V5.2a2.8 2.8 0 0 1 5.6 0V7" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

/// Stacked translucent planes icon for Transparency & Blur settings.
pub static LAYERS: Icon = Icon {
    name: "ruka-layers",
    view: 16.0,
    body: r#"<path d="M8 2.5 2.2 5.6 8 8.7l5.8-3.1L8 2.5Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M2.2 9.4 8 12.5l5.8-3.1" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
