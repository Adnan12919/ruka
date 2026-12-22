# Agent Instructions for Ruka

Read before making any change:
- [ruka-architecture.md](.antigravity/rules/ruka-architecture.md) — authoritative, app-wide engineering, architecture, and UI/UX rules
- [PLAN.md](PLAN.md) — living phased checklist, scope boundaries, and current status
- [CUSTOM_IMPLEMENTATIONS.md](CUSTOM_IMPLEMENTATIONS.md) — tracker for custom workarounds awaiting native Rune APIs

## Hard Boundary: Never Modify Dependencies or Rune
- **NEVER** modify, patch, fork, vendor, or edit `anomalyco/rune`, `rune-kit`, or any external dependency/crate source code. Always use official upstream APIs only. Only modify Ruka's own workspace crates (`crates/ruka-core`, `crates/ruka-ui`, `crates/ruka-app`). If a performance bottleneck or missing feature lives inside Rune or a dependency, log it in [CUSTOM_IMPLEMENTATIONS.md](CUSTOM_IMPLEMENTATIONS.md) for upstream fixing instead of patching it.

## Execution Gate (Every Task & Every Session)
1. **Inspect First:** Check the pinned `anomalyco/rune` checkout for the best native API, and search `ruka-core` / `ruka-ui` for existing owners to reuse or generalize (never duplicate a mechanism).
2. **Design Up Front:** Plan ownership, complexity, thread boundaries, caching, failure/edge states, and cohesive DPI-aware UI/UX before editing. Consult `~/Projects/yomu` only for desired product behavior and edge cases—never copy GPUI code or workarounds.
3. **Implement Once & Verify:** Ship the optimal, generalized, production-grade implementation on the first pass (no MVP pass to refactor later). Log any toolkit-gap workaround in [CUSTOM_IMPLEMENTATIONS.md](CUSTOM_IMPLEMENTATIONS.md). Verify with `devenv shell -- cargo check --workspace`, `devenv shell -- cargo test --workspace`, and `rune-headless` for UI/layout changes.

## Session Handoff
- On prompts like *"do Phase N"*, *"next"*, *"continue"*, or *"implement the rest"*, execute the named phase (or earliest incomplete phase) in [PLAN.md](PLAN.md).
- Mark implemented and verified items **`[~]`** and append a row to the Session Log in [PLAN.md](PLAN.md). Flip **`[~]` → `[x]`** only after the user confirms it looks done.
