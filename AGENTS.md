# Agent Instructions for Ruka

All agents working in this repository MUST read and follow:
- [ruka-architecture.md](.antigravity/rules/ruka-architecture.md)
- [PLAN.md](PLAN.md)

**Topmost Rule:** Always use **Rune's native APIs** (`rune` and `rune-kit`) directly with **minimal custom Rust code**. Never write wrapper structs, custom algorithms, custom parsers/sniffers, custom shaders, or ad-hoc widgets for anything Rune already provides natively. Only write custom code when Rune genuinely lacks a native API for that capability.
