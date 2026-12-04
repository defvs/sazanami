//! Where the tracks of an audio file are: the whole file, or the slices of a disc image its cue sheet gives.

use std::io::Read;

use szn_audio::Analyzer;
use szn_audio::decode::Kind;
use szn_model::{AudioAnalyzer, FileRef, OrigFile, Result, TrackSlice};
use szn_rip::cue::{self, CueSheet};
use szn_store::TrackLocation;

/// The bytes of a cue sheet read.
const CUE_MAX: u64 = 16 << 20;

/// One track of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Slice {
    /// The cue's track number, for an image.
    pub n: Option<u32>,
    /// First frame.
    pub start: u64,
    /// The frame after the last; `None` for the end of the file.
    pub end: Option<u64>,
}

impl Slice {
    pub const WHOLE: Slice = Slice { n: None, start: 0, end: None };
}

/// The audio files and cue sheets of one folder (a folder on disk, or a folder inside a ZIP file).
#[derive(Clone, Debug, Default)]
pub(crate) struct Folder {
    /// File names of the audio files (by extension).
    pub audio: Vec<String>,
    /// Cue sheets: file name and where to read it.
    pub cues: Vec<(String, FileRef)>,
}

impl Folder {
    /// Adds a file by name, if it is audio or a cue sheet.
    pub fn add(&mut self, name: &str, file: impl FnOnce() -> FileRef) {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        if ext == "cue" {
            self.cues.push((name.to_owned(), file()));
        } else if szn_rip::classify::AUDIO.contains(&ext.as_str()) {
            self.audio.push(name.to_owned());
        }
    }

    /// Sorts the names (cue sheets are tried in name order).
    pub fn sort(&mut self) {
        self.audio.sort_by(|a, b| szn_rip::classify::natural_cmp(a, b));
        self.cues.sort_by(|a, b| szn_rip::classify::natural_cmp(&a.0, &b.0));
    }
}

/// The slices as the analyzer takes them (no CD values: the library needs only `pcm_id`s).
pub(crate) fn request(slices: &[Slice]) -> Vec<TrackSlice> {
    slices.iter().map(|s| TrackSlice { start: s.start, end: s.end, cd: false, ar_position: None }).collect()
}

/// Whether a file name is a cue sheet's.
pub(crate) fn is_cue(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case("cue"))
}

/// Whether the tracks stored for a file are at the places `slices` gives.
pub(crate) fn spans_match(tracks: &[TrackLocation], slices: &[Slice]) -> bool {
    tracks.len() == slices.len() && tracks.iter().zip(slices).all(|(t, s)| t.start == s.start && t.stop == s.end)
}

fn image(sheet: &CueSheet, from: &str, notes: &mut Vec<String>) -> Vec<Slice> {
    match sheet.image_slices() {
        Some(s) => s.into_iter().map(|s| Slice { n: Some(s.n), start: s.start, end: s.end }).collect(),
        None => {
            notes.push(format!("the track positions of {from} do not increase; the file is indexed as one track"));
            vec![Slice::WHOLE]
        }
    }
}

/// The tracks of audio file `file` (named `name`, of format `kind`) in `folder`: the slices of the first image cue
/// sheet of the folder whose audio file is this one (as `szn_rip::cue::match_file` finds it among the folder's audio
/// files), else of an image cue sheet embedded in the file (FLAC CUESHEET block, else a `CUESHEET` tag), else the
/// whole file. Notes say why a cue sheet was not used. A cue sheet a download wrote besides the release's tracks
/// (`extra` says so by its BLAKE3 and size) is not used.
pub(crate) fn slices_for(
    analyzer: &Analyzer,
    file: &FileRef,
    kind: Kind,
    name: &str,
    folder: &Folder,
    extra: &dyn Fn(&[u8; 32], u64) -> Result<bool>,
) -> Result<(Vec<Slice>, Vec<String>)> {
    let mut notes = Vec::new();
    let names: Vec<&str> = folder.audio.iter().map(String::as_str).collect();
    for (cue_name, cue_file) in &folder.cues {
        let bytes = match szn_audio::source::read_with(cue_file, |r| {
            let mut b = Vec::new();
            r.take(CUE_MAX).read_to_end(&mut b)?;
            Ok(b)
        }) {
            Ok(b) => b,
            Err(e) => {
                notes.push(format!("cannot read {cue_name}: {e}"));
                continue;
            }
        };
        let whole = if (bytes.len() as u64) < CUE_MAX {
            OrigFile { size: bytes.len() as u64, blake3: *blake3::hash(&bytes).as_bytes() }
        } else {
            match szn_audio::source::hash_file(cue_file) {
                Ok(h) => h,
                Err(e) => {
                    notes.push(format!("cannot read {cue_name}: {e}"));
                    continue;
                }
            }
        };
        if extra(&whole.blake3, whole.size)? {
            continue;
        }
        let sheet = CueSheet::parse(&bytes);
        if !sheet.is_image() {
            continue;
        }
        let Some(first) = sheet.tracks.iter().find(|t| t.audio()).and_then(|t| t.start()) else { continue };
        let Some(f) = sheet.files.get(first.file) else { continue };
        if cue::match_file(&f.name, &names).map(|i| names[i]) != Some(name) {
            continue;
        }
        return Ok((image(&sheet, cue_name, &mut notes), notes));
    }
    if matches!(kind, Kind::Flac | Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta) {
        let tags = analyzer.probe(file)?.tags;
        let sheet = tags
            .cuesheet
            .as_deref()
            .and_then(CueSheet::from_flac_block)
            .filter(CueSheet::is_image)
            .or_else(|| szn_rip::import::tag(&tags, "CUESHEET").map(|c| CueSheet::parse(c.as_bytes())));
        if let Some(sheet) = sheet
            && sheet.is_image()
        {
            return Ok((image(&sheet, "the embedded cue sheet", &mut notes), notes));
        }
    }
    Ok((vec![Slice::WHOLE], notes))
}
