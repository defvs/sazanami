//! Rip records for Sazanami (Phase A2). Cue and log parsing, log scoring, the binding of a log's values to the audio
//! (SPEC §3), AccurateRip lookups, folder and ZIP classification, and the importer: a folder or ZIP becomes a
//! [`szn_model::ReleaseDraft`] (SPEC §12).

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "unit tests: plain files on the host"))]

pub mod accuraterip;
pub mod bind;
pub mod classify;
pub mod cue;
pub mod import;
pub mod log;
pub mod personal;
pub mod source;
pub mod tagedit;
pub mod text;
pub mod toc;
pub mod zipname;
