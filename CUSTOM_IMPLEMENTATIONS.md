# Custom Implementations Tracker

**Scope:** Log only custom code written because `rune` / `rune-kit` lacks a UI, rendering, platform, media, motion, or networking API (or has an upstream bug). Do **not** log Ruka's own domain logic (e.g., CBZ indexing, `ComicInfo.xml` parsing, reading order).

**Maintenance rule:**
- Whenever you add custom code for something the toolkit doesn't natively provide, add a row here.
- After every `rune` / `rune-kit` update, review every row below. If the toolkit now provides a native API, replace the custom implementation and remove the row.

| Feature / Workaround | Files | Why Custom Was Needed | Native Replacement to Watch For | Added (Toolkit Rev) |
| --- | --- | --- | --- | --- |
| `virtual_grid` horizontal centering (`cols`, `grid_w` + `items_center()`) | `crates/ruka-app/src/views/library.rs` | `El::virtual_grid` left-aligns fixed-width tracks and has no CSS `justify-content: center` option yet. | Native track centering on `El::virtual_grid` | 2026-12-20 (`2ce0f68`) |
