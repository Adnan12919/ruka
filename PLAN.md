# Ruka — Project Plan & Architecture Specification

**Ruka** is a native, GPU-accelerated manga and comic book reader written in 100% safe, idiomatic Rust using **Rune** (`anomalyco/rune` + `rune-kit`). It targets **Yomu feature parity** while presenting a clean, cohesive **macOS-inspired aesthetic**.

---

## 1. Non-Negotiable Engineering & Design Rules

1. **TOPMOST PRIORITY — Native Rune APIs First & Minimal Custom Code**
   - Always audit `rune` and `rune-kit` first and use Rune's native APIs (`ImageCache`, `SurfaceFit`, `rune_kit::shell::{Sidebar, SplitView, Titlebar, Toolbar}`, `containers::card`, `image_zoom`, `controls::find_bar`, `overlays`, `El::scroll`, `El::virtual_rows`, `El::backdrop_blur`, `El::system_material`, `tok::theme`, `Fontique`/`Parley`) **directly** with minimal lines of Rust.
   - Never write wrapper structs, custom algorithms, custom sniffers, custom shaders, custom render planes, or ad-hoc widgets for anything Rune already provides natively. Only add custom code when Rune genuinely lacks a native API.
2. **100% Safe, Idiomatic Rust**
   - Enforce `#![forbid(unsafe_code)]` across every Ruka crate.
3. **CBZ-Only Archive Scope**
   - Ruka exclusively supports **CBZ** (open-source ZIP-based comic archives) via pure-Rust zero-extraction streaming (`zip`). PDF, CBR, CB7, CBT, and other proprietary/external archive formats are explicitly out of scope.
4. **First-Party Image Formats**
   - First-party support for **JPEG**, **PNG**, **AVIF**, and **JPEG XL (`.jxl`)**, handled directly by Rune's native `ImageCache` (`avif` and `jxl` features enabled) and rendered through one shared helper (`ruka_ui::image_pipeline::{page_el, cover_el}`).
5. **Strict DRY & Single-Source-of-Truth Abstractions**
   - Every recurring UI primitive (`Sidebar`, `MediaCard`, `Tooltip`, `ContextMenu`, `ScrollView`, `ImagePipeline`) is implemented **once** in `ruka-ui` and reused across every view (Library, Reader, Settings, Dialogs).
6. **Icon-First, Polished macOS-Inspired UI**
   - Use crisp, scalable **SVG icons** (`rune` / `resvg` sanitized SVGs) on buttons and controls wherever possible; use text labels only where clarity requires them.
   - Pair icon-only controls with native **tooltips** and expose **context menus** on cards, sidebar rows, and reader pages.
7. **Dynamic System-Native Typography (Inter Fallback)**
   - Use Rune's native text stack (**Parley** + **Fontique**) to resolve the host OS system UI font by default, with Rune's bundled **Inter** (`embedded-fonts`) as fallback, maintaining a strict, consistent weight and size scale (`tok::theme`) across every view.
8. **First-Party Vim Mode (Opt-In)**
   - **Standard mode** is the default; **Vim mode** is a first-party toggle in `app::State`.
   - A single keybinding registry (`ruka-core::input`) drives input dispatch, the Settings shortcut table, tooltips, and context menus dynamically, with a focus guard when text inputs are active.
9. **Strict Separation of Concerns & Modularity**
   - `ruka-core` (domain, CBZ I/O, DB, sync, workers), `ruka-ui` (shared Rune primitives, icons, theme tokens), and `ruka-app` (state & view composition) are strictly decoupled. UI changes never impact core logic or performance, and changing a shared icon, font token, or component updates every screen at once.
10. **$O(N)$ / $O(1)$ Complexity & Correctness First**
    - Every algorithm, data structure, and database query must be designed for optimal complexity ($O(1)$ or $O(N)$ / $O(N \log N)$ for sorting) from day one—never $O(N^2)$ scans or deferred "fix it later" hacks. Correctness and performance are built in on the first pass.
11. **Multi-Threaded, Non-Blocking UI Architecture**
    - The **UI thread** handles only Rune `view(state)` rendering and input dispatch—never disk I/O, ZIP decompression, image decoding, DB writes, or network requests.
    - Dedicated background worker pools handle CBZ streaming/decoding, thumbnail generation, library indexing, SQLite persistence, and remote sync, utilizing available CPU cores so scrolling and page turns stay fluid.
12. **SSD-Friendly Persistence (Zero Constant Disk Writes)**
    - Never extract CBZ pages to disk or flush state on every scroll/frame. Keep decoded pages and preloads in RAM (`ImageCache`), batch library scan writes in single transactions, and debounce reading-progress/settings saves (flush on settle, archive close, or app exit).
13. **Security-First & AAA Zero-Bug Quality**
    - Enforce `#![forbid(unsafe_code)]`, validate CBZ entry paths (prevent Zip Slip/path traversal), enforce strict decompression size & pixel-budget limits against zip bombs/malformed images, sanitize all SVGs (`admit_icon_svg`), and never log or store remote credentials in plaintext.
    - Every phase must be tested, warning-free, and AAA-polished before moving to the next.

---

## 2. 12-Phase Implementation Roadmap

Each phase is small, self-contained, and verified before moving to the next:

- **Phase 1 — Workspace, Rules & CBZ Core (`ruka-core`)**
  - Cargo workspace (`ruka-core`, `ruka-ui`, `ruka-app`) with `#![forbid(unsafe_code)]`, `PLAN.md`, and workspace rules.
  - Zero-extraction `CbzArchive` with natural page sorting, `__MACOSX`/hidden filtering, `ComicInfo.xml` detection, and `KeybindingRegistry`.

- **Phase 2 — Unified Image Format & Pipeline (`ruka-core` + `ruka-ui`)**
  - Centralize `ImageFormat` (`Jpeg`, `Png`, `Avif`, `Jxl`) magic-byte + extension detection in `ruka-core::image_format`.
  - Build the single-source-of-truth `ImagePipeline` in `ruka-ui` wrapping Rune's `ImageCache` (`avif` + `jxl` enabled), `SurfaceFit`, and `SurfacePlace`.

- **Phase 3 — Design System, Theme Tokens & Iconography (`ruka-ui`)**
  - Audit `rune-kit::tokens` (`tok::theme`) and `rune`'s SVG icon primitives.
  - Define Ruka's shared macOS-inspired theme tokens, unified type scale (system font + Inter fallback), and shared SVG icon registry.

- **Phase 4 — Shared `ruka-ui` Primitives (DRY Foundation)**
  - Implement once and reuse everywhere: `RukaTooltip`, `RukaContextMenu`, `RukaScrollView`, `RukaMediaCard` (using `rune_kit::containers::card` + `ImagePipeline`), and `RukaSearchBar` (`rune_kit::controls::find_bar` / input).

- **Phase 5 — Responsive Application Shell (`rune_kit::shell`)**
  - Build the shared `RukaShell` using `rune_kit::shell::{Sidebar, SplitView, Titlebar, Toolbar}` and `El::backdrop_blur`.
  - Wire breakpoint-driven adaptive behavior: docked sidebar on wide windows, auto-collapse on narrow windows, full-width drawer when opened on narrow windows, and auto-hide on row selection.

- **Phase 6 — Basic Single-Page CBZ Viewer (`ruka-app`)**
  - Wire native file-open dialog (`rfd` via `rune`) and CLI path opening to load a CBZ and render pages through `ImagePipeline` + `rune_kit::image_zoom`.

- **Phase 7 — Reader Modes, Spreads & Preloading**
  - Implement Manga (RTL), Comic (LTR), and Webtoon (continuous vertical scroll via `El::virtual_rows`) reading modes, double-page spreads, fit/zoom modes (`SurfaceFit`), and background `[current - 1 .. current + 3]` page preloading into `ImageCache`.

- **Phase 8 — Reader HUD, Bookmarks & Context Menus**
  - Add translucent blurred reader HUD (`El::backdrop_blur`), icon-first controls with dynamic tooltips, page scrubber, and reader context menus.

- **Phase 9 — First-Party Vim Mode & Input Dispatcher**
  - Wire `KeybindingRegistry` to Rune's keyboard events with Standard (default) and Vim (`h`/`j`/`k`/`l`, `gg`/`G`, `/`) modes, multi-key sequence buffer, and text-input focus guard.

- **Phase 10 — Local Library, Thumbnail Cache & Metadata**
  - Folder scanning/watching, two-tier cover thumbnail cache (disk + LRU -> `ImagePipeline`), `ComicInfo.xml` parsing, local reading progress persistence, and live search/filtering via `RukaSearchBar` + `RukaMediaCard` grid.

- **Phase 11 — Settings Panel & Remote Library Sync (`LibrarySource`)**
  - Build the unified Settings panel (reusing `RukaShell` / `rune-kit` controls) with live Standard/Vim shortcut tables.
  - Implement `LibrarySource` trait for **Komga**, **OPDS**, and **WebDAV** with offline chapter caching and reading progress sync.

- **Phase 12 — Headless Verification & Polish**
  - Use Rune's headless mode (`rune-headless`) to snapshot-test and layout-tree-verify library grids, responsive narrow/wide sidebars, all reading modes, and settings views.
