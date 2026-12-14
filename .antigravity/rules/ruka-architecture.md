# Ruka Architecture & Design Rules

**TOPMOST PRIORITY — READ FIRST BEFORE WRITING ANY CODE:**

1. **ALWAYS Use Rune's Native APIs First (Minimal Custom Code)**:
   - Before writing *any* code, audit `rune` and `rune-kit` to see what Rune already provides.
   - Use Rune's native APIs (`ImageCache`, `SurfaceFit`, `rune_kit::shell::{Sidebar, SplitView, Titlebar, Toolbar}`, `containers::card`, `image_zoom`, `controls::find_bar`, `overlays`, `El::scroll`, `El::virtual_rows`, `El::backdrop_blur`, `El::system_material`, `tok::theme`, `Fontique`/`Parley`, SVG icons) **directly**.
   - **DO NOT** write wrapper structs, custom algorithms, custom magic-byte sniffers, custom shaders, custom render planes, or ad-hoc widgets for anything Rune already implements natively. Always write the **minimal** lines of Rust needed to wire Rune's native APIs.
   - Only write custom code when Rune genuinely has no native API for that capability.

2. **Safe Idiomatic Rust Only**: All Ruka crates must include `#![forbid(unsafe_code)]`. Never introduce `unsafe` blocks.
3. **CBZ-Only Archive Scope**: Ruka exclusively supports `.cbz` (ZIP) archives via pure-Rust zero-extraction streaming. Do not add PDF, CBR, CB7, CBT, or other archive formats.
4. **First-Party Image Formats**: Support **JPEG, PNG, AVIF, and JPEG XL (`.jxl`)** directly via Rune's native `ImageCache` (`avif` and `jxl` features).
5. **Strict DRY / Single Source of Truth**: Implement each recurring UI primitive (`Sidebar`, `MediaCard`, `Tooltip`, `ContextMenu`, `ScrollView`, `page_el`/`cover_el`) **once** in `ruka-ui` and reuse it across every view (Library, Reader, Settings, Dialogs).
6. **Icon-First Design**: Use scalable SVG icons on buttons and controls wherever possible; pair icon-only controls with native tooltips; use text only where necessary.
7. **Dynamic System Fonts + Inter Fallback**: Use Rune's native `Fontique`/`Parley` system font resolution by default, with Rune's bundled Inter as fallback; keep weight/size hierarchy strictly consistent across all views via shared theme tokens.
8. **First-Party Vim Mode & Dynamic Shortcuts**: Keep Standard shortcuts as default and Vim mode as a first-party toggle in `app::State`. Drive input dispatch, Settings shortcut tables, tooltips, and context menus from a single keybinding registry.
9. **Strict Separation of Concerns**: Keep `ruka-core` (domain/I/O/DB/workers), `ruka-ui` (shared Rune primitives, single icon registry, theme tokens), and `ruka-app` (state/views) strictly decoupled. Changing an icon, font token, or UI layout must never break core logic or require per-screen edits.
10. **$O(N)$ / $O(1)$ Optimal Complexity & Correctness First**: For custom domain logic where Rune has no API, never write $O(N^2)$ loops, unindexed lookups, or temporary unoptimized code. Use hash maps, indexed SQLite schemas, pre-sorted/indexed structures, and bounded LRU caches from the start.
11. **Multi-Threaded, Non-Blocking UI**: Keep the UI thread strictly for Rune `view(state)` and input dispatch. Offload all CBZ I/O, library scanning, DB writes, and network sync to multi-threaded background worker pools.
12. **SSD-Friendly Persistence**: Never extract CBZ pages to disk or write on every scroll/frame. Keep active page caches in RAM, batch DB writes in transactions, and debounce progress/settings saves.
13. **Security-First & Zero-Bug Correctness**: Guard against Zip Slip/path traversal, enforce bounded decompression limits (zip-bomb protection), sanitize SVGs via Rune, never store/log plaintext credentials, and verify every phase with unit/headless tests before advancing.
