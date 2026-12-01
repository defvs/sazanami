//! Rip records for Sazanami (Phase A2). Cue and log parsing, log scoring, the binding of a log's values to the audio
//! (SPEC §3), AccurateRip lookups, folder and ZIP classification, and the importer: a folder or ZIP becomes a
//! [`szn_model::ReleaseDraft`] (SPEC §12).

pub mod bind;
pub mod cue;
pub mod log;
pub mod text;
pub mod toc;
