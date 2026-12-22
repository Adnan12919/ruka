# Custom Implementations Tracker

**Scope:** Log only custom code written because `rune` / `rune-kit` lacks a UI, rendering, platform, media, motion, or networking API (or has an upstream bug). Do **not** log Ruka's own domain logic (e.g., CBZ indexing, `ComicInfo.xml` parsing, reading order).

**Maintenance rule:**
- Whenever you add custom code for something the toolkit doesn't natively provide, add a row here.
- After every `rune` / `rune-kit` update, review every row below. If the toolkit now provides a native API, replace the custom implementation and remove the row.

| Feature / Workaround | Files | Why Custom Was Needed | Native Replacement to Watch For | Added (Toolkit Rev) |
| --- | --- | --- | --- | --- |
| `virtual_grid` horizontal centering (`cols`, `grid_w` + `items_center()`) | `crates/ruka-app/src/views/library.rs` | `El::virtual_grid` left-aligns fixed-width tracks and has no CSS `justify-content: center` option yet. | Native track centering on `El::virtual_grid` | 2026-12-20 (`2ce0f68`) |
| Pluggable TLS connector (`RustlsConnector` via `rustls` + `webpki-roots`) for `rune-http` AniList sync | `Cargo.toml`, `crates/ruka-core/Cargo.toml`, `crates/ruka-core/src/tracker_tls.rs`, `crates/ruka-core/src/tracker.rs`, `crates/ruka-app/src/tracker_worker.rs` | `rune-http` is zero-dependency and requires a caller-supplied `TlsConnector` for `https://` (`rune-update`'s internal TLS connector is private). Added minimal third-party `rustls` (`ring`, `std`, `tls12`) + `webpki-roots` adapter so live AniList HTTPS search/sync works cross-platform. | Public native `TlsConnector` (or built-in HTTPS client) exported by `anomalyco/rune` — when available, delete `tracker_tls.rs`, drop `rustls` and `webpki-roots` from `Cargo.toml` / `ruka-core/Cargo.toml`, and pass Rune's native connector in `tracker_worker.rs`. | 2026-12-21 (`7acda44`) |
| Unmasked `TextInput` for App Lock passcode | `crates/ruka-app/src/dialogs.rs` | `rune_kit::TextInput` does not yet expose a masked/password echo mode on `2ce0f68`. | `TextInput::password(true)` / masked echo mode | 2026-12-21 (`2ce0f68`) |
