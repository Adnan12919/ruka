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

pub static SPREAD: Icon = Icon {
    name: "ruka-spread",
    view: 16.0,
    body: r#"<rect x="2" y="3" width="5.5" height="10" rx="1" stroke="currentColor" stroke-width="1.25"/><rect x="8.5" y="3" width="5.5" height="10" rx="1" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static VERTICAL_SCROLL: Icon = Icon {
    name: "ruka-vertical-scroll",
    view: 16.0,
    body: r#"<rect x="4" y="2" width="8" height="5" rx="1" stroke="currentColor" stroke-width="1.25"/><rect x="4" y="9" width="8" height="5" rx="1" stroke="currentColor" stroke-width="1.25"/>"#,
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
