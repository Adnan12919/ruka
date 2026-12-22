#![forbid(unsafe_code)]

//! Core domain logic for Ruka: zero-extraction CBZ streaming, centralized image format
//! detection, local library indexing, remote `LibrarySource` sync, reader state,
//! and mode-aware keybinding registry.

pub mod archive;
pub mod cache_store;
pub mod cover_cache;
pub mod image_format;
pub mod input;
pub mod library;
pub mod memory;
pub mod persistence;
pub mod reader;
pub mod remote;
pub mod security;
pub mod themes;
pub mod tracker;
pub mod tracker_tls;
