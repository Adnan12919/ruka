//! Single-source-of-truth SVG icon registry for Ruka.
//!
//! Re-exports `rune_kit::glyphs` wherever Rune already provides a glyph, and defines
//! Ruka-specific comic/library `rune::Icon` statics once for reuse across all views.

use rune::Icon;

// Re-export native rune-kit glyphs directly (zero duplication).
pub use rune_kit::glyphs::{
    ARROW_RIGHT, CALENDAR, CHECK, CHEVRON_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, CHEVRON_UP,
    CIRCLE_CHECK, CIRCLE_X, CLOCK, CLOSE, EYE, EYE_OFF, FIT, FOLDER, INFO, KEYBOARD, MINUS, PLUS,
    SEARCH, STAR, STAR_FILLED, WARNING,
};

pub static LIBRARY: Icon = Icon {
    name: "ruka-library",
    view: 16.0,
    body: r#"<path d="M2.5 3h3v10h-3V3Zm4 0h3v10h-3V3Zm4.2.4 2.8-.6 2 9.6-2.8.6-2-9.6Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>"#,
};

pub static READER: Icon = Icon {
    name: "ruka-reader",
    view: 16.0,
    body: r#"<path d="M2 3.5c1.8-.6 4.2-.6 6 .5 1.8-1.1 4.2-1.1 6-.5v9c-1.8-.6-4.2-.6-6 .5-1.8-1.1-4.2-1.1-6-.5v-9Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/><path d="M8 4v9" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static SETTINGS: Icon = Icon {
    name: "ruka-settings",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.2" stroke="currentColor" stroke-width="1.25"/><path d="M8 1.8v1.4M8 12.8v1.4M1.8 8h1.4M12.8 8h1.4M3.6 3.6l1 1M11.4 11.4l1 1M12.4 3.6l-1 1M4.6 11.4l-1 1" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

pub static SIDEBAR: Icon = Icon {
    name: "ruka-sidebar",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.8" stroke="currentColor" stroke-width="1.25"/><path d="M6 2.5v11" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static SORT: Icon = Icon {
    name: "ruka-sort",
    view: 16.0,
    body: r#"<path d="M3 4.5h10M5 8h6M7 11.5h2" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

pub static FOLDER_OPEN: Icon = Icon {
    name: "ruka-folder-open",
    view: 16.0,
    body: r#"<path d="M2 4.5A1.5 1.5 0 0 1 3.5 3H6l1.3 1.5h5.2A1.5 1.5 0 0 1 14 6v5.5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 11.5v-7Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>"#,
};

pub static BOOKMARK: Icon = Icon {
    name: "ruka-bookmark",
    view: 16.0,
    body: r#"<path d="M4.5 2.5h7a1 1 0 0 1 1 1v10l-4.5-2.8L3.5 13.5v-10a1 1 0 0 1 1-1Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>"#,
};

/// Single portrait page (unmistakably distinct from double-page spread).
pub static SINGLE_PAGE: Icon = Icon {
    name: "ruka-single-page",
    view: 16.0,
    body: r#"<rect x="3.5" y="2" width="9" height="12" rx="1.4" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M6 5.5h4M6 8h4M6 10.5h2.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

/// Joined open double-page spread with crisp center spine crease.
pub static SPREAD: Icon = Icon {
    name: "ruka-spread",
    view: 16.0,
    body: r#"<path d="M1.8 3.2A1.2 1.2 0 0 1 3 2h5v12H3a1.2 1.2 0 0 1-1.2-1.2V3.2Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M8 2h5a1.2 1.2 0 0 1 1.2 1.2v9.6A1.2 1.2 0 0 1 13 14H8V2Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

/// Manga reading direction (Right → Left): bold left arrow across a page frame.
pub static DIR_RTL: Icon = Icon {
    name: "ruka-dir-rtl",
    view: 16.0,
    body: r#"<path d="M12.5 8H3.5M6.5 4.8 3.2 8l3.3 3.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M13 2.5v11" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

/// Comic reading direction (Left → Right): bold right arrow from a page edge.
pub static DIR_LTR: Icon = Icon {
    name: "ruka-dir-ltr",
    view: 16.0,
    body: r#"<path d="M3.5 8h9M9.5 4.8 12.8 8l-3.3 3.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M3 2.5v11" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

/// Vertical scroll (Webtoon): bold downward scroll arrow beside stacked strip edge.
pub static VERTICAL_SCROLL: Icon = Icon {
    name: "ruka-vertical-scroll",
    view: 16.0,
    body: r#"<path d="M8 3v10M4.8 9.8 8 13l3.2-3.2" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.8 2.5h10.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

pub static FULLSCREEN: Icon = Icon {
    name: "ruka-fullscreen",
    view: 16.0,
    body: r#"<path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static GRID: Icon = Icon {
    name: "ruka-grid",
    view: 16.0,
    body: r#"<rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.25"/><rect x="9" y="2.5" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.25"/><rect x="2.5" y="9" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.25"/><rect x="9" y="9" width="4.5" height="4.5" rx="1" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static LIST: Icon = Icon {
    name: "ruka-list",
    view: 16.0,
    body: r#"<path d="M5.5 4.2h8M5.5 8h8M5.5 11.8h8" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/><circle cx="3" cy="4.2" r="0.85" fill="currentColor"/><circle cx="3" cy="8" r="0.85" fill="currentColor"/><circle cx="3" cy="11.8" r="0.85" fill="currentColor"/>"#,
};

pub static FILTER: Icon = Icon {
    name: "ruka-filter",
    view: 16.0,
    body: r#"<path d="M2.5 3.5h11L9.4 8.2v4.1l-2.8 1.2V8.2L2.5 3.5Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>"#,
};

pub static REFRESH: Icon = Icon {
    name: "ruka-refresh",
    view: 16.0,
    body: r#"<path d="M13.2 7.2A5.2 5.2 0 1 1 11.7 4.3M13.2 2.5v2.3h-2.3" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static TRASH: Icon = Icon {
    name: "ruka-trash",
    view: 16.0,
    body: r#"<path d="M3 4.5h10M6 4.5V3h4v1.5M4.5 4.5l.6 8.5a1 1 0 0 0 1 .9h3.8a1 1 0 0 0 1-.9l.6-8.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SUN: Icon = Icon {
    name: "ruka-sun",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.6" stroke="currentColor" stroke-width="1.25"/><path d="M8 1.8v1.4M8 12.8v1.4M1.8 8h1.4M12.8 8h1.4M3.6 3.6l1 1M11.4 11.4l1 1M12.4 3.6l-1 1M4.6 11.4l-1 1" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

pub static MOON: Icon = Icon {
    name: "ruka-moon",
    view: 16.0,
    body: r#"<path d="M12.6 10.1A5.2 5.2 0 0 1 5.9 3.4a5.3 5.3 0 1 0 6.7 6.7Z" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static THEME_AUTO: Icon = Icon {
    name: "ruka-theme-auto",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.25"/><path d="M8 2.5a5.5 5.5 0 0 1 0 11Z" fill="currentColor"/>"#,
};

pub static PALETTE: Icon = Icon {
    name: "ruka-palette",
    view: 16.0,
    body: r#"<path d="M8 2.2a5.8 5.8 0 1 0 0 11.6c1 0 1.6-.6 1.6-1.4 0-.5-.3-.8-.3-1.2 0-.6.5-1 1.2-1h1.3A2 2 0 0 0 13.8 8 5.8 5.8 0 0 0 8 2.2Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/><circle cx="5.2" cy="7.2" r="0.8" fill="currentColor"/><circle cx="7.6" cy="5.1" r="0.8" fill="currentColor"/><circle cx="10.4" cy="6.2" r="0.8" fill="currentColor"/>"#,
};

pub static DOWNLOAD: Icon = Icon {
    name: "ruka-download",
    view: 16.0,
    body: r#"<path d="M8 2.5v7.5M5 7.2 8 10.2l3-3M2.8 12.8h10.4" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
