//! What the importer (A2) hands to the review screen and to signing (SPEC §12).

use crate::audio::{FileRef, TrackAudioFacts};
use crate::id::BlobHash;
use crate::release::{Release, TagsSnapshot};

/// A release ready for import review, then signing.
///
/// `release` holds every field as it will be signed: blob hashes and sizes filled, tracks numbered, names mapped.
/// The review may edit fields or drop files (removing their `files` entries and `blobs`); it never changes audio or
/// log bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseDraft {
    /// The record body.
    pub release: Release,
    /// Where each track's audio comes from, in the order of `release.discs[].tracks[]`.
    pub tracks: Vec<DraftTrack>,
    /// The bytes behind every blob hash in `release` (files, the tags snapshot, the thumbnail, embedded pictures).
    pub blobs: Vec<DraftBlob>,
    /// The tags snapshot, decoded (its CBOR is in `blobs` under the `tags` file's hash).
    pub tags: Option<TagsSnapshot>,
    /// Everything the review shows besides the files themselves.
    pub findings: Vec<ReviewFinding>,
}

impl ReleaseDraft {
    /// Whether any finding blocks signing.
    pub fn blocked(&self) -> bool {
        self.findings.iter().any(|f| f.severity == Severity::Blocking)
    }
}

/// The source of one track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftTrack {
    /// Disc number.
    pub disc: u32,
    /// Track number.
    pub n: u32,
    /// The audio file (the image file on image discs).
    pub file: FileRef,
    /// On image discs, the track's frames `[start, end)` within the image.
    pub frames: Option<(u64, u64)>,
    /// The values decoding gave.
    pub facts: TrackAudioFacts,
}

/// The bytes of one blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftBlob {
    /// BLAKE3 of the bytes.
    pub hash: BlobHash,
    /// Size in bytes.
    pub size: u64,
    /// Where the bytes are.
    pub source: BlobSource,
}

/// Where a blob's bytes are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlobSource {
    /// A file of the release, as found.
    File(FileRef),
    /// A picture embedded in an audio file (the PICTURE block's data).
    Embedded {
        /// The audio file.
        file: FileRef,
        /// Index of the picture among the file's pictures.
        index: u32,
    },
    /// Made by the importer: the tags snapshot, the thumbnail.
    Made(Vec<u8>),
}

/// One item of the import review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewFinding {
    /// How much it matters.
    pub severity: Severity,
    /// What it is.
    pub kind: FindingKind,
    /// The release file it is about (its path in the release, or a role such as `tags`), if any.
    pub file: Option<String>,
    /// Where in a text file (log, cue, tags snapshot): line (from 1) and byte range within the line.
    pub span: Option<TextSpan>,
    /// One line for the user.
    pub message: String,
}

/// How much a finding matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// Shown for information.
    Info,
    /// Highlighted for the user to look at before publishing (personal data).
    Highlight,
    /// Something is probably wrong; signing is still possible.
    Warning,
    /// Signing is blocked (for example an embedded MD5 mismatch, SPEC §12).
    Blocking,
}

/// What a finding is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FindingKind {
    /// Something that looks like a file path.
    PersonalPath,
    /// Something that looks like a user name.
    PersonalUserName,
    /// Something that looks like an e-mail address.
    PersonalEmail,
    /// A URL.
    PersonalUrl,
    /// A file's own checksum (FLAC MD5, WavPack/TAK/APE MD5) does not match its decoded audio.
    ChecksumMismatch,
    /// The log's values do not match the audio (CRC binding, SPEC §3).
    LogMismatch,
    /// A log deduction (scoring).
    LogDeduction,
    /// A name was changed to meet the path rules (SPEC §10).
    NameMapped,
    /// Tracks were renumbered (SPEC §12).
    Renumbered,
    /// A file or format that cannot be imported.
    Unsupported,
    /// Anything else.
    Other,
}

/// A place in a text file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextSpan {
    /// Line number, from 1.
    pub line: u32,
    /// Byte offset of the start within the line (in the decoded UTF-8 text).
    pub start: u32,
    /// Byte offset of the end within the line.
    pub end: u32,
}
