//! SQLite storage for Sazanami (Phase A3).
//!
//! The library index, entries (including the IDs of rejected ones), blobs (zstd), follows, the unknown-author cache,
//! full-text search (SPEC §11), trust, album groups and ranking (§6, §7). It implements the `EntryStore` and
//! `BlobStore` traits of `szn-model`.
