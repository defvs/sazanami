//! Audio for Sazanami (Phase A1).
//!
//! Decoding of files and ZIP members, the canonical PCM stream `S` and `pcm_id` (SPEC §2), the CD checksums (§3),
//! pieces and outboards (§4), FLAC encoding and frame pass-through, the materialised track cache, tags snapshots,
//! thumbnails, and the rebuild writer (§10). It implements the `PieceSource`, `PieceDecoder`, `OutboardStore` and
//! `AudioAnalyzer` traits of `szn-model` for the user's library.
//!
//! Which code reads what:
//! - FLAC and ALAC: symphonia (pure Rust). FLAC metadata blocks are read and written by [`flacmeta`].
//! - WAV and AIFF: read directly by [`decode`] (plain PCM, so that the bit rules of SPEC §2 apply to the container
//!   values exactly).
//! - TAK, APE, WavPack, TTA: the user's own files only, through ffmpeg, after the header checks of SPEC §12
//!   ([`headers`]).

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "unit tests: plain files on the host"))]
#![warn(missing_docs)]

pub mod analyzer;
pub mod cd;
pub mod comments;
pub mod config;
pub mod decode;
pub mod dircache;
pub mod encode;
pub mod flacindex;
pub mod flacmeta;
pub mod headers;
pub mod naming;
pub mod obcache;
pub mod outboard;
pub mod pcm;
pub mod pieces;
pub mod rawkey;
pub mod rebuild;
pub mod source;
pub mod tags;
pub mod tagwrite;
pub mod thumb;
pub mod track;
pub mod trackcache;
pub mod zipread;
pub mod ziprewrite;

pub use analyzer::Analyzer;
pub use config::AudioConfig;

use szn_model::Error;

/// A malformed stream or file.
pub(crate) fn enc(msg: impl Into<String>) -> Error {
    Error::Encoding(msg.into())
}

/// A file v1 refuses (SPEC §2, §12).
pub(crate) fn unsupported(msg: impl Into<String>) -> Error {
    Error::Unsupported(msg.into())
}

/// A rule broken by the caller's input.
pub(crate) fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

/// A symphonia error on local or peer data.
pub(crate) fn sym(e: symphonia::core::errors::Error) -> Error {
    match e {
        symphonia::core::errors::Error::IoError(io) => Error::Io(io),
        other => Error::Encoding(format!("decoder: {other}")),
    }
}
