//! The `release` entry body and the tags snapshot blob (SPEC §5), as plain data.
//!
//! Field names follow the CBOR keys. Encoding and the release validity rules are A3's.

use crate::id::{BlobHash, EntryId, PcmId};

/// The body of a `release` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// `kind`
    pub kind: ReleaseKind,
    /// The original release folder, or the ZIP name without `.zip`; one path component.
    pub folder: String,
    /// Present when the release came as a ZIP.
    pub container: Option<Container>,
    /// Album title.
    pub title: String,
    /// Album artist (the circle for doujin releases).
    pub artist: String,
    /// Romanised or Latin title, for search.
    pub title_latin: Option<String>,
    /// Romanised or Latin artist, for search.
    pub artist_latin: Option<String>,
    /// Catalog number.
    pub catalog: Option<String>,
    /// Event (for example a Comiket number).
    pub event: Option<String>,
    /// Label.
    pub label: Option<String>,
    /// ISO 8601: `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
    pub date: Option<String>,
    /// External IDs.
    pub ids: Option<ReleaseIds>,
    /// Who the record says ripped it (a claim).
    pub claimed_ripper: Option<String>,
    /// Free text.
    pub comment: Option<String>,
    /// Present iff `kind` is `digital`.
    pub digital: Option<Digital>,
    /// Discs in order, `n` from 1.
    pub discs: Vec<Disc>,
    /// Every non-audio file of the release, plus the `tags` and `thumb` blobs.
    pub files: Vec<ReleaseFile>,
    /// An older release by the same author that this one replaces.
    pub supersedes: Option<EntryId>,
}

/// `kind`. An unknown value reads as `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleaseKind {
    /// `cd`
    Cd,
    /// `digital`
    Digital,
    /// `vinyl`
    Vinyl,
    /// `cassette`
    Cassette,
    /// `other`
    Other,
}

impl ReleaseKind {
    /// The `kind` text.
    pub const fn name(self) -> &'static str {
        match self {
            ReleaseKind::Cd => "cd",
            ReleaseKind::Digital => "digital",
            ReleaseKind::Vinyl => "vinyl",
            ReleaseKind::Cassette => "cassette",
            ReleaseKind::Other => "other",
        }
    }
}

/// `container {zip, root?}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    /// The ZIP's file name; one path component.
    pub zip: String,
    /// The ZIP's single top folder, if it has one; one path component.
    pub root: Option<String>,
}

/// `ids {mb_release?, mb_release_group?, vgmdb?}`
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReleaseIds {
    /// MusicBrainz release MBID.
    pub mb_release: Option<String>,
    /// MusicBrainz release group MBID.
    pub mb_release_group: Option<String>,
    /// VGMdb album ID.
    pub vgmdb: Option<String>,
}

/// `digital {store, url?, as_downloaded}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Digital {
    /// Store name (for example `Bandcamp`).
    pub store: String,
    /// Store page.
    pub url: Option<String>,
    /// True only when the importer says the files are exactly as the store sent them.
    pub as_downloaded: bool,
}

/// One disc.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disc {
    /// Disc number, from 1.
    pub n: u32,
    /// Present on every disc of a `cd` release and on no other.
    pub cd: Option<CdDisc>,
    /// Tracks in order. Track 0 (HTOA) only on discs with `cd`.
    pub tracks: Vec<Track>,
}

/// `cd {toc, leadout, layout, software?, drive?, read_offset?, gap_mode?}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CdDisc {
    /// Every track of the disc, data tracks included (SPEC §3).
    pub toc: Vec<TocEntry>,
    /// Lead-out LBA.
    pub leadout: u32,
    /// Track files or one image file.
    pub layout: DiscLayout,
    /// Ripping software, as the log names it.
    pub software: Option<String>,
    /// Drive, as the log names it.
    pub drive: Option<String>,
    /// Read offset correction in samples.
    pub read_offset: Option<i32>,
    /// Gap handling, as the log names it.
    pub gap_mode: Option<String>,
}

/// One TOC entry `{n, lba, audio}` (SPEC §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TocEntry {
    /// Track number, 1 to 99.
    pub n: u8,
    /// Index 01 position, lead-in excluded.
    pub lba: u32,
    /// Audio or data track.
    pub audio: bool,
}

/// `layout`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiscLayout {
    /// `tracks`: one file per track.
    Tracks,
    /// `image`: one file for the disc, sliced by the tracks' `frames` (SPEC §3).
    Image,
}

/// One track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    /// Track number; 0 is the hidden track one audio (HTOA).
    pub n: u32,
    /// `BLAKE3(S)`.
    pub pcm_id: PcmId,
    /// Sample rate.
    pub rate: u32,
    /// 16 or 24.
    pub bits: u16,
    /// 1 or 2.
    pub channels: u16,
    /// Number of frames.
    pub frames: u64,
    /// Track title.
    pub title: Option<String>,
    /// Track artist.
    pub artist: Option<String>,
    /// Relative path in the release; on image discs, the image file.
    pub path: Option<String>,
    /// The original file as imported.
    pub orig: Option<OrigFile>,
    /// CD values (SPEC §3), only for tracks of `cd` releases at 44100/16/2.
    pub crc32: Option<u32>,
    /// See `crc32`.
    pub crc32_skip_zero: Option<u32>,
    /// AccurateRip v1, never for track 0.
    pub ar1: Option<u32>,
    /// AccurateRip v2, never for track 0.
    pub ar2: Option<u32>,
}

/// `orig {size, blake3}`: the original audio file as imported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OrigFile {
    /// File size in bytes.
    pub size: u64,
    /// BLAKE3 of the file's bytes.
    pub blake3: [u8; 32],
}

/// One entry of `files`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseFile {
    /// Relative path with `/` separators; omitted for `tags` and `thumb`.
    pub path: Option<String>,
    /// What the file is.
    pub role: FileRole,
    /// The disc it belongs to (logs, cues).
    pub disc: Option<u32>,
    /// BLAKE3 of the bytes.
    pub blob: BlobHash,
    /// Size in bytes.
    pub size: u64,
}

/// A file's `role`. An unknown value reads as `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileRole {
    /// `log`: a ripping log.
    Log,
    /// `cue`: a cue sheet.
    Cue,
    /// `playlist`: `.m3u` and the like.
    Playlist,
    /// `cover`: the front cover image file.
    Cover,
    /// `scan`: other artwork.
    Scan,
    /// `booklet`: a booklet document.
    Booklet,
    /// `tags`: the tags snapshot blob (no path).
    Tags,
    /// `thumb`: the thumbnail (no path).
    Thumb,
    /// `other`
    Other,
}

impl FileRole {
    /// The `role` text.
    pub const fn name(self) -> &'static str {
        match self {
            FileRole::Log => "log",
            FileRole::Cue => "cue",
            FileRole::Playlist => "playlist",
            FileRole::Cover => "cover",
            FileRole::Scan => "scan",
            FileRole::Booklet => "booklet",
            FileRole::Tags => "tags",
            FileRole::Thumb => "thumb",
            FileRole::Other => "other",
        }
    }

    /// Whether the file has no `path` (`tags`, `thumb`).
    pub const fn pathless(self) -> bool {
        matches!(self, FileRole::Tags | FileRole::Thumb)
    }
}

/// The largest tags snapshot blob read (SPEC §5): a larger one is not fetched, and is refused before it is decoded.
pub const TAGS_SNAPSHOT_MAX: u64 = 16 << 20;

/// The most CBOR items a tags snapshot holds (each map, array, key and value counts): one of more is refused while it
/// is decoded, before their memory is taken.
pub const TAGS_SNAPSHOT_ITEMS: usize = 1 << 18;

/// The tags snapshot blob: `{v, files}` (SPEC §5), deterministic CBOR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagsSnapshot {
    /// 1.
    pub v: u64,
    /// One element per audio file of the release (one for an image file), in the order the tracks list them.
    pub files: Vec<TagsFile>,
}

/// The tags of one audio file, as raw bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagsFile {
    /// The audio file by path...
    pub path: Option<String>,
    /// ...or by disc and track number.
    pub disc: Option<u32>,
    /// See `disc`.
    pub n: Option<u32>,
    /// Raw vendor string (empty for non-FLAC sources).
    pub vendor: Vec<u8>,
    /// Raw `KEY=value` bytes in their original order, even when not UTF-8 or without `=`.
    pub comments: Vec<Vec<u8>>,
    /// Embedded pictures, fields copied verbatim.
    pub pictures: Vec<Picture>,
    /// The raw FLAC CUESHEET block, if any.
    pub cuesheet: Option<Vec<u8>>,
}

/// An embedded picture (FLAC PICTURE fields, never recomputed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// `type`: the picture type (3 = front cover).
    pub picture_type: u32,
    /// MIME type.
    pub mime: String,
    /// Raw description bytes.
    pub desc: Vec<u8>,
    /// As stored (the CD samples have 0).
    pub width: u32,
    /// As stored.
    pub height: u32,
    /// As stored.
    pub depth: u32,
    /// As stored.
    pub colors: u32,
    /// The picture data.
    pub blob: BlobHash,
}
