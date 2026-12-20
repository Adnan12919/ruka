# Ruka — Master Implementation Plan & Checklist

Clean, native `.cbz` manga and comic book reader built from scratch on **Rune** (`anomalyco/rune` + `rune-kit`, rev `2d290c8`), targeting full feature parity with `~/Projects/yomu` under the rules in [AGENTS.md](AGENTS.md) and [ruka-architecture.md](.antigravity/rules/ruka-architecture.md).

**Status Legend:** `[ ]` Not started · `[~]` Implemented & verified (awaiting user sign-off) · `[x]` Confirmed done · `[-]` Out of scope

**Last Verified:** `cargo check --workspace` passes with 0 warnings on Rune `2d290c8`; 40 unit/headless tests passing (25 `ruka-core`, 3 `ruka-ui`, 12 `ruka-app`).

---

## Phase Overview

| Phase | Title | Status | Scope |
| --- | --- | --- | --- |
| **Phase 0** | Core Foundation & Baseline App | `[x]` | CBZ streaming, RTL/LTR/Webtoon, library grid, persistence, keybinding registry |
| **Phase 1** | Modularize `ruka-app`, Reader UX & Theming | `[x]` | Decompose `main.rs`, reader UX basics, backdrops, built-in themes & custom `themes.toml` |
| **Phase 2** | Library Parity, Context Menu, Metadata & Auto-Watch | `[x]` | Series overrides, missing-file handling, `Open File Location`, full `ComicInfo.xml`, CLI/desktop flags, `rune-fs-watch` |
| **Phase 3** | Power-User Reader, Vim Engine & Spread Intelligence | `[x]` | Bookmarks drawer, full Vim engine, Webtoon ergonomics, Incognito, `SpreadPlan`, ratio threshold, zoom/pan audit |
| **Phase 4** | Motion, Input Physics & Decode/Memory Hardening | `[~]` | Interruptible slides, header probing, cancel-token prefetch, RAM-budget LRU, bounded reads |
| **Phase 5** | Remote Libraries, Trackers, Accessibility & Optional Extras | `[ ]` | Komga/OPDS/WebDAV (`rune-http`), offline cache, trackers, `rune-a11y`, headless matrix, App Lock, optional AI/audio |

*(Yomu's CBR/RAR/CB7/loose folder archives are `[-]` out of scope per Rule 10 of [ruka-architecture.md](.antigravity/rules/ruka-architecture.md).)*

---

## Phase 0 — Core Foundation & Baseline App `[x]`

- [x] `ruka-core`: `archive.rs`, `image_format.rs`, `reader.rs`, `input.rs`, `library.rs`, `cover_cache.rs`, `persistence.rs`, and `remote.rs` trait/types.
- [x] `ruka-ui`: `theme.rs`, `icons.rs`, `image_pipeline.rs`, `primitives.rs`, `shell.rs`.
- [x] `ruka-app`: library grid, series details, continue reading, reader (including Webtoon `virtual_rows`), import & preload workers, frosted toolbars/modals, context menu, Settings, Standard/Vim dispatch, basic `ZoomPan`.

---

## Phase 1 — Modularize `ruka-app`, Reader UX & Theming `[x]`

*One clean structural pass establishing modular ownership plus Yomu's core reader UX and theming foundation.*

- [x] **Modularize `crates/ruka-app/src/`** into cohesive modules (`state.rs`, `keybindings.rs`, `dialogs.rs`, `views/{mod,reader,library}.rs`, `workers.rs`) with `main.rs` as a slim entrypoint and zero behavior regressions.
- [x] **Empty archive state** — guard `total == 0` with `"No pages found in archive"`, counter `0 / 0`, progress `0.0`, and disabled page-turn actions.
- [x] **Unified Reader HUD & feedback toasts (`i`)** — single `Action::ShowReaderInfo` + shared toast path reporting page `X / Y`, `FitMode`, zoom %, direction, and spread state on `i` and on any layout/direction/spread/cover change.
- [x] **Lateral click zones & hover chevrons** — left/right third turn pages respecting RTL/LTR inversion; subtle `rune-kit` hover chevrons hidden in Webtoon mode.
- [x] **`?` Help / Shortcut cheat sheet modal** — `Action::ToggleHelp` rendering a scrollable overlay driven directly from `ruka-core::input::KEYBINDINGS` (zero duplicated tables).
- [x] **Reset Settings to Defaults** — confirmation modal (`ConfirmAction::ResetSettings`), disabled when already at defaults.
- [x] **Reader backdrop presets & built-in theme cycling** — persisted `ReaderBackdrop` (Match Theme, Pure Black, Charcoal, Sepia, Paper/Light) and semantic `Kit` theme presets in Settings → Appearance.
- [x] **Custom `$XDG_CONFIG_HOME/ruka/themes.toml` & Noctalia compatibility** — single TOML loader (check `rune-toml` first) with color/token validation, starter example creation, inline parse-error display without clobbering the active theme, live reload hook (shared watcher wired in Phase 2), and manual Reload button.
- [x] **Verification:** unit tests for TOML validation/fallback and `rune-headless` tests for empty archive, `?` cheat sheet (Standard/Vim), Reset Settings, and light/dark/backdrop/reduced-motion states.

---

## Phase 2 — Library Parity, Context Menu, Metadata & Auto-Watch `[x]`

*Complete local library management, metadata inspection, desktop integration, and live filesystem watching.*

- [x] **`Set Series…` / `Change Series…` (single & bulk)** — manual series overrides in `PersistedState` (trimmed, whitespace-collapsed, case-insensitive merge; overrides directory group; clearing reverts).
- [x] **Context menu completeness** — state-aware actions (`Open Volume`, `Start from Beginning`, `Set Series…`, `Reveal in File Manager` via native `tx.reveal_path`, `Mark as Read`/`Unread`, `Reset Progress`, `Properties…`, `Remove from Library`), with file-dependent items disabled when a `.cbz` is missing.
- [x] **Full `ComicInfo.xml` display & inspector** — surface `ComicMetadata` fields, custom series override badge, and UTC `Date Added` / `Last Read` timestamps in `properties_modal`.
- [x] **CLI flags & explicit desktop integration** — `--vim` / `--vim-mode`, `--install-desktop`, and `--install-icons` in `desktop.rs` (no unsolicited startup writes).
- [x] **Shared `rune-fs-watch` worker** — one canonical `FsWatcherService` serving both watched library folders (incremental `LibraryIndex` add/remove with Settings → Libraries toggle) and `themes.toml` live reload.
- [x] **Verification:** unit tests for series normalization/case-insensitive merging, UTC formatting, CLI flags, and desktop entry generation; `rune-headless` suite green.

---

## Phase 3 — Power-User Reader, Vim Engine & Spread Intelligence `[x]`

*Unify navigation, bookmarks, reading ergonomics, spread pairing, and native zoom/pan in one cohesive reader pass.*

- [x] **Frosted bookmarks drawer** — `bookmarks_drawer_modal` backed by `bookmarks_by_path` (jump, remove, clear all, empty state) driven by `ruka-core::input` (`Action::ToggleBookmarksDrawer`).
- [x] **Full Vim motion engine (opt-in mode)** — single `VimState` parser/dispatcher in `ruka-core::input` + `keybindings.rs`:
  - Numeric counts (`5j`, `12G`, `gg`, `G`) and `Esc`-cancels-pending-motion
  - Persistent named marks (`ma`, `'a`, `''` jump-back) in `PersistedState`
  - Layout chords (`d`/`zd`, `s`/`zs`, `w`, `zt`/`zz`/`zb`) and ex-commands (`:double`, `:single`, `:layout`, `:incognito`, `:help`, `:q`, `:<page>`) with `vim_command_bar` overlay
- [x] **Webtoon ergonomics** — configurable side padding (`0`/`40`/`80`/`140` px) in Settings → Reader and `w` Webtoon toggle remembering prior RTL/LTR mode.
- [x] **Incognito reading mode** — `Action::ToggleIncognito` with toolbar button & HUD indicator; single guard suppressing progress, Continue Reading, bookmark, and mark persistence.
- [x] **Spread intelligence** — `SpreadPlan` cache ($O(N)$ build, $O(1)$ pair/step lookups for render & nav), configurable `spread_ratio_threshold` (default `1.25`), `first_page_is_cover`, and responsive portrait fallback.
- [x] **Native zoom/pan audit** — compared `rune_kit::image_zoom` (overlay `Preview`/`Stage` lifecycle) vs `rune_kit::zoom_pan::Canvas` (embedded reader canvas); standardized on `zoom_pan::Canvas` as the single canonical owner.
- [x] **Verification:** unit tests for `VimState`/ex-commands and `SpreadPlan`; `rune-headless` test for Incognito suppression, `:double` ex-command, and bookmarks drawer.

---

## Phase 4 — Motion, Input Physics & Decode/Memory Hardening `[~]`

*Fluid 60–240 Hz interaction feel and bounded, zero-waste decode/memory/persistence paths.*

- [~] **Interruptible time-based page-turn slides** — cubic ease-out via native `El::transform_matrix` (140 ms fresh, 90 ms mid-slide interrupt, never queued, suppressed on open/Webtoon, zero idle frame redraws).
- [~] **Header-only dimension probing** — `probe_image_dimensions` in `ruka-core::archive` (PNG IHDR & JPEG SOF) populates `probed_dims` on the background worker without waiting for full GPU decode.
- [~] **Prefetch cancel-token recovery** — `Arc<AtomicBool>` tokens verified via `Arc::ptr_eq` in `workers.rs` so cancelled prefetches never permanently poison `failed_pages`.
- [~] **Adaptive RAM-budget LRU cache & bounded reads** — `ruka-core::memory` caches host RAM budget once (`OnceLock`, 512 MiB–3.0 GiB), derives GPU tiers, provides zero-alloc-under-budget `plan_eviction_with_keep`, switches `workers.rs` to scalar keep-range eviction, and caps initial page buffer allocation (`INITIAL_PAGE_BUF_CAPACITY = 8 MiB`).
- [~] **Verification:** unit tests for PNG/JPEG header probing, `/proc/meminfo` budget clamping, scalar eviction, and bounded archive reads; 40/40 workspace tests green.

---

## Phase 5 — Remote Libraries, Trackers, Accessibility & Optional Extras `[ ]`

*Self-hosted sources, offline reading, accessibility sign-off, full headless matrix, and optional advanced features.*

- [ ] **Remote `LibrarySource` backends (`rune-http`)** — Komga, OPDS, and WebDAV on background workers, OS keyring credentials (never plaintext), bounded offline `.cbz` cache with Zip Slip validation, and queue/cancel UI.
- [ ] **Progress sync & trackers** — wire `resolve_progress_conflict` across remote sources and optional AniList / MyAnimeList / Kitsu sync.
- [ ] **`rune-a11y` audit & full `rune-headless` matrix** — roles/labels/focus order/contrast across every view and modal; layout snapshots across narrow/standard/wide/high-DPI logical sizes, themes, reduced motion, and RTL/LTR/Webtoon.
- [ ] **Optional privacy & intelligence** — App Lock, smart border cropping, panel segmentation + Auto Zoom, wide-window Page-Beside-Panel `SplitView`, Read Aloud (`rune-speech`), ambient soundscapes (`rune-audio`), and pluggable OCR/translation overlay (log custom algorithms in [CUSTOM_IMPLEMENTATIONS.md](CUSTOM_IMPLEMENTATIONS.md)).

---

## Session Log

| Date | Phase | Status | Notes |
| --- | --- | --- | --- |
| 2026-12-20 | Plan Setup | `[x]` | Consolidated master checklist to Phase 0 + 5 large phases targeting `~/Projects/yomu` parity on native `rune`/`rune-kit` (`d58f7ea`); de-duplicated `AGENTS.md`, `ruka-architecture.md`, and `PLAN.md`. Baseline: 26 tests passing. |
| 2026-12-20 | Phase 1 | `[x]` | Modularized `ruka-app`, added native `rune-toml` custom themes + Noctalia-compatible loader, built-in presets, reader backdrops, empty archive state, HUD `i` + layout toasts, `?` help modal, lateral click zones, and Reset Settings confirmation. `cargo check` clean; 31 tests passing. |
| 2026-12-20 | Phase 2 | `[~]` | Added series normalization/case-insensitive merging/overrides, `Set Series…` dialog (single & bulk), missing-file disabled context menu items, native `tx.reveal_path`, UTC dates in Properties, explicit CLI/desktop flags (`desktop.rs`), and shared `FsWatcherService` (`rune-fs-watch`) for library folders + `themes.toml`. `cargo check` clean; 34 tests passing. |
| 2026-12-20 | Phase 3 | `[~]` | Updated Rune pin to `2d290c8`, added `SpreadPlan` cache + configurable ratio threshold, `VimState` (counts, persistent marks, `z` chords, ex-commands + bar), bookmarks drawer, Webtoon side padding + `w` toggle, Incognito mode guard, and standardized on `rune_kit::zoom_pan::Canvas`. `cargo check` clean; 37 tests passing. |
| 2026-12-20 | Phase 4 | `[~]` | Added `ruka-core::memory` (`OnceLock` host RAM budget, GPU tiers, scalar keep-range eviction), `INITIAL_PAGE_BUF_CAPACITY` cap & `probe_image_dimensions` (PNG/JPEG), `Arc::ptr_eq` cancel-token prefetch recovery + `failed_pages`, and interruptible time-based page-turn slides via `El::transform_matrix`. `cargo check` clean; 40 tests passing. |
| 2026-12-20 | Library Cards | `[~]` | Removed list view completely across core/state/dialogs/views/tests. Added persisted `CardSize` (default `Large`, 240×343 cover) with toolbar cycle button and Settings → Libraries `SegmentedControl`. Unified library grid onto native `El::virtual_grid` with `.virtual_keep_mounted_up_to(24)` and redesigned `media_card` with `MediaCardProps`, `El::linear_gradient` bottom scrim, pinned progress strip, corner pills, and `hover_scale`/`press_scale`. `cargo check` clean; 44 tests passing. |
| 2026-12-20 | Animation & Spread Fixes | `[~]` | Added `VirtualFill::Eager` to `library-virtual-grid` to eliminate progressive top-to-bottom redraw on sidebar toggle; isolated reader page-turn slide to an inner clipped layer so frosted glass stays stationary; keyed `reader-spread-{left}-{right}` inside `Canvas` to kill zoom/stretch springs on page turns; added WebP header probing, `median_portrait_aspect` + `is_wide_page_smart`, and `dims_fingerprint` cache invalidation in `SpreadPlanKey`. Bumped cover decode target to `288.0`. `cargo check` clean; 45 tests passing. |
| 2026-12-21 | Native Rune Optimization Pass | `[~]` | Replaced custom persistence/cover atomic writes with `rune_core::fs::write_atomic` / `write_atomic_nosync`, custom XDG dir logic with `rune_core::dirs::AppDirs`, Howard Hinnant calendar math with `rune_core::time::LocalTime`, custom PNG/JPEG/WebP header parser with `rune::probe_raster` (+AVIF/JXL/EXIF/`irot`), duplicate `FOLDER_OPEN` SVG with `rune_kit::glyphs::FOLDER_OPEN`, `properties_modal` rows with `rune_kit::DescriptionList`, manual `Instant`/`transform_matrix` page-turn slide with native `El::transition` + `Curve::tween(0.14, Easing::EASE_OUT)`, and unscheduled `poll()` timers with `tx.wake_after`. Enabled `ImageLimits::with_gpu_only(true).with_first_frame_only(true)` and rectangular `load_resized_with_limits` covers; added single-`stat()` cover lookups, filename fast-path in `watcher.rs`, `El::virtual_row_heights` in Webtoon mode, `FxHashMap`/`FxHashSet` hot caches, zero-alloc cache keys & sort timestamps, cached series-group & continue-reading queries, and `Rc<Kit>` (`main`/`glass`/`dialog`/`neutral`) caching. `cargo check` clean; 47/47 tests passing. |
