//! Cue sheets: text cues (separate files, or a `CUESHEET` Vorbis comment) and the FLAC CUESHEET metadata block.
//!
//! The parser is lenient, as cue readers are: unknown commands and malformed lines are skipped and listed in
//! [`CueSheet::problems`]. Positions are in CD sectors (1/75 s, 588 frames) from the start of their `FILE`.

use crate::text::{self, Decoded};

/// A parsed cue sheet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CueSheet {
    /// The encoding the text was decoded from (`UTF-8`, `Shift_JIS`, `UTF-16LE`, ...; `FLAC` for a CUESHEET block).
    pub encoding: &'static str,
    /// `CATALOG`.
    pub catalog: Option<String>,
    /// Disc-level `TITLE`.
    pub title: Option<String>,
    /// Disc-level `PERFORMER`.
    pub performer: Option<String>,
    /// `REM <key> <value>` lines before the first `FILE` (`DATE`, `GENRE`, `DISCID`, `COMMENT`, ...).
    pub rem: Vec<(String, String)>,
    /// `FILE` entries in order.
    pub files: Vec<CueFile>,
    /// Every track, in order.
    pub tracks: Vec<CueTrack>,
    /// Lines that were skipped, with their line numbers (from 1).
    pub problems: Vec<(u32, String)>,
}

/// One `FILE` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueFile {
    /// The file name as written.
    pub name: String,
    /// The type (`WAVE`, `BINARY`, `MP3`, ...).
    pub kind: String,
    /// Line number, from 1.
    pub line: u32,
}

/// One `TRACK`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CueTrack {
    /// Track number.
    pub n: u32,
    /// The mode as written (`AUDIO`, `MODE1/2352`, ...).
    pub mode: String,
    /// The `FILE` the `TRACK` line is under (index into [`CueSheet::files`]).
    pub file: usize,
    /// `TITLE`.
    pub title: Option<String>,
    /// `PERFORMER`.
    pub performer: Option<String>,
    /// `ISRC`.
    pub isrc: Option<String>,
    /// `FLAGS`.
    pub flags: Vec<String>,
    /// `PREGAP` in sectors (silence not in any file).
    pub pregap: Option<u32>,
    /// `INDEX` points in order.
    pub indexes: Vec<CueIndex>,
}

/// One `INDEX` point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CueIndex {
    /// Index number (0 for the pregap, 1 for the track start).
    pub number: u32,
    /// The `FILE` it is in.
    pub file: usize,
    /// Position in sectors from the start of that file.
    pub sectors: u32,
}

impl CueTrack {
    /// Whether the track is audio (`AUDIO`, or `CDDA` in the FLAC block).
    pub fn audio(&self) -> bool {
        self.mode.eq_ignore_ascii_case("AUDIO") || self.mode.eq_ignore_ascii_case("CDDA")
    }

    /// `INDEX 01`, else the first index.
    pub fn start(&self) -> Option<CueIndex> {
        self.indexes.iter().find(|i| i.number == 1).or(self.indexes.first()).copied()
    }

    /// `INDEX 00`.
    pub fn index0(&self) -> Option<CueIndex> {
        self.indexes.iter().find(|i| i.number == 0).copied()
    }
}

/// One track cut from an image file, in frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageSlice {
    /// Track number; 0 for the HTOA.
    pub n: u32,
    /// First frame.
    pub start: u64,
    /// The frame after the last; `None` for the end of the file.
    pub end: Option<u64>,
}

/// A file of a track cue that holds only a pre-gap (see [`CueSheet::gap_files`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GapFile {
    /// The track whose `INDEX 00` it holds.
    pub n: u32,
    /// The file (index into [`CueSheet::files`]).
    pub file: usize,
    /// Whether the gap starts the disc: the `INDEX 00` is at the start of the first file with an index.
    pub disc_start: bool,
}

const FRAMES_PER_SECTOR: u64 = 588;

impl CueSheet {
    /// Parses a cue file's bytes, decoding them first (byte order mark, UTF-16, UTF-8, then Shift_JIS when the bytes
    /// are valid Shift_JIS, then a guess).
    pub fn parse(bytes: &[u8]) -> CueSheet {
        let d = text::decode_prefer_sjis(bytes);
        Self::parse_decoded(&d)
    }

    /// Parses decoded text.
    pub fn parse_decoded(d: &Decoded) -> CueSheet {
        let mut c = CueSheet { encoding: d.encoding, ..CueSheet::default() };
        for (i, (_, line)) in text::lines(&d.text).into_iter().enumerate() {
            let ln = i as u32 + 1;
            let line = line.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
            if line.is_empty() {
                continue;
            }
            let (cmd, rest) = split_word(line);
            let cmd = cmd.to_ascii_uppercase();
            let ok = match cmd.as_str() {
                "REM" => {
                    let (k, v) = split_word(rest);
                    if c.files.is_empty() && !k.is_empty() {
                        c.rem.push((k.to_ascii_uppercase(), unquote(v)));
                    }
                    true
                }
                "CATALOG" => set(&mut c.catalog, rest),
                "CDTEXTFILE" | "SONGWRITER" => true,
                "TITLE" | "PERFORMER" => {
                    let v = unquote(rest);
                    let slot = match (c.tracks.last_mut(), cmd.as_str()) {
                        (Some(t), "TITLE") => &mut t.title,
                        (Some(t), _) => &mut t.performer,
                        (None, "TITLE") => &mut c.title,
                        (None, _) => &mut c.performer,
                    };
                    *slot = Some(v);
                    true
                }
                "FILE" => match file_line(rest) {
                    Some((name, kind)) => {
                        c.files.push(CueFile { name, kind, line: ln });
                        true
                    }
                    None => false,
                },
                "TRACK" => {
                    let (n, mode) = split_word(rest);
                    match (n.parse::<u32>(), c.files.len()) {
                        (Ok(n), f) if f > 0 && (1..=99).contains(&n) && !mode.is_empty() => {
                            c.tracks.push(CueTrack {
                                n,
                                mode: mode.trim().to_owned(),
                                file: f - 1,
                                ..CueTrack::default()
                            });
                            true
                        }
                        _ => false,
                    }
                }
                "INDEX" => {
                    let (num, pos) = split_word(rest);
                    match (num.parse::<u32>(), msf(pos.trim()), c.tracks.last_mut()) {
                        (Ok(number), Some(sectors), Some(t)) if number <= 99 => {
                            t.indexes.push(CueIndex { number, file: c.files.len() - 1, sectors });
                            true
                        }
                        _ => false,
                    }
                }
                "PREGAP" | "POSTGAP" => match (msf(rest.trim()), c.tracks.last_mut()) {
                    (Some(s), Some(t)) => {
                        if cmd == "PREGAP" {
                            t.pregap = Some(s);
                        }
                        true
                    }
                    _ => false,
                },
                "ISRC" => match c.tracks.last_mut() {
                    Some(t) => set(&mut t.isrc, rest),
                    None => false,
                },
                "FLAGS" => match c.tracks.last_mut() {
                    Some(t) => {
                        t.flags = rest.split_whitespace().map(str::to_owned).collect();
                        true
                    }
                    None => false,
                },
                _ => false,
            };
            if !ok {
                c.problems.push((ln, line.to_owned()));
            }
        }
        c
    }

    /// Track numbers of data tracks.
    pub fn data_tracks(&self) -> Vec<u32> {
        self.tracks.iter().filter(|t| !t.audio()).map(|t| t.n).collect()
    }

    /// The `REM` value of `key` (upper case), if any.
    pub fn rem(&self, key: &str) -> Option<&str> {
        self.rem.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Whether this is an image cue: one audio file holding every audio track.
    pub fn is_image(&self) -> bool {
        let audio: Vec<&CueTrack> = self.tracks.iter().filter(|t| t.audio()).collect();
        audio.len() > 1 && audio.iter().all(|t| t.start().is_some_and(|i| i.file == audio[0].file))
    }

    /// For an image cue, the slices of the image file (gaps appended to the previous track): each audio track from
    /// its `INDEX 01` to the next track's, the last to the end of the file, and track 0 (HTOA) from the start of the
    /// file when track 1's `INDEX 01` is above 0. `None` when this is not an image cue or the positions do not
    /// increase.
    pub fn image_slices(&self) -> Option<Vec<ImageSlice>> {
        if !self.is_image() {
            return None;
        }
        let audio: Vec<&CueTrack> = self.tracks.iter().filter(|t| t.audio()).collect();
        let starts: Vec<u64> =
            audio.iter().map(|t| u64::from(t.start().map_or(0, |i| i.sectors)) * FRAMES_PER_SECTOR).collect();
        if starts.windows(2).any(|w| w[1] <= w[0]) {
            return None;
        }
        let mut out = Vec::with_capacity(audio.len() + 1);
        if audio[0].n == 1 && starts[0] > 0 {
            out.push(ImageSlice { n: 0, start: 0, end: Some(starts[0]) });
        }
        for (i, t) in audio.iter().enumerate() {
            out.push(ImageSlice { n: t.n, start: starts[i], end: starts.get(i + 1).copied() });
        }
        Some(out)
    }

    /// For a cue with one file per track, the file of each audio track: the file of its `INDEX 01`.
    pub fn track_files(&self) -> Vec<(u32, usize)> {
        self.tracks.iter().filter(|t| t.audio()).filter_map(|t| Some((t.n, t.start()?.file))).collect()
    }

    /// For a cue with one file per track, the files that hold only a pre-gap: an audio track's `INDEX 00`, with its
    /// `INDEX 01` in a later file, in a file that holds no track's `INDEX 01`. The hidden track one audio of a track
    /// rip is such a file at the disc's start (track 1's `INDEX 00` at the start of the first file).
    pub fn gap_files(&self) -> Vec<GapFile> {
        let starts: Vec<usize> = self.track_files().into_iter().map(|(_, f)| f).collect();
        let first = self.tracks.iter().flat_map(|t| &t.indexes).map(|i| i.file).min();
        self.tracks
            .iter()
            .filter(|t| t.audio())
            .filter_map(|t| {
                let (gap, start) = (t.index0()?, t.start()?);
                (start.number == 1 && start.file > gap.file && !starts.contains(&gap.file)).then_some(GapFile {
                    n: t.n,
                    file: gap.file,
                    disc_start: Some(gap.file) == first && gap.sectors == 0,
                })
            })
            .collect()
    }

    /// Parses a FLAC CUESHEET metadata block (its body, or the block with its 4-byte header), turning sample offsets
    /// into sectors. A CD cue sheet's track offsets are multiples of 588 samples; others are rounded down.
    pub fn from_flac_block(block: &[u8]) -> Option<CueSheet> {
        let b = if block.len() >= 4
            && block[0] & 0x7F == 5
            && u32::from_be_bytes([0, block[1], block[2], block[3]]) as usize == block.len() - 4
        {
            &block[4..]
        } else {
            block
        };
        let mut r = Reader { b, p: 0 };
        let catalog = r.take(128)?;
        r.take(8 + 1 + 258)?;
        let count = r.u8()?;
        let catalog = String::from_utf8_lossy(catalog).trim_end_matches('\0').to_owned();
        let mut c = CueSheet {
            encoding: "FLAC",
            catalog: (!catalog.is_empty()).then_some(catalog),
            files: vec![CueFile { name: String::new(), kind: "FLAC".into(), line: 0 }],
            ..CueSheet::default()
        };
        for _ in 0..count {
            let offset = r.u64()?;
            let n = u32::from(r.u8()?);
            let isrc = String::from_utf8_lossy(r.take(12)?).trim_end_matches('\0').to_owned();
            let flags = r.u8()?;
            r.take(13)?;
            let points = r.u8()?;
            let mut t = CueTrack {
                n,
                mode: if flags & 0x80 == 0 { "AUDIO".into() } else { "DATA".into() },
                isrc: (!isrc.is_empty()).then_some(isrc),
                flags: if flags & 0x40 != 0 { vec!["PRE".into()] } else { Vec::new() },
                ..CueTrack::default()
            };
            for _ in 0..points {
                let o = offset.checked_add(r.u64()?)?;
                let number = u32::from(r.u8()?);
                r.take(3)?;
                t.indexes.push(CueIndex { number, file: 0, sectors: u32::try_from(o / FRAMES_PER_SECTOR).ok()? });
            }
            // The lead-out track (170 on a CD, 255 otherwise) has no index points.
            if (1..=99).contains(&n) {
                c.tracks.push(t);
            }
        }
        (r.p == b.len()).then_some(c)
    }
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|s| s[0])
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|s| u64::from_be_bytes(s.try_into().unwrap_or_default()))
    }
}

fn set(slot: &mut Option<String>, rest: &str) -> bool {
    *slot = Some(unquote(rest));
    true
}

fn split_word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim_start()),
        None => (s, ""),
    }
}

/// A quoted value without its quotes, or an unquoted one trimmed.
fn unquote(s: &str) -> String {
    let s = s.trim();
    match s.strip_prefix('"') {
        Some(r) => r.rfind('"').map_or(r, |i| &r[..i]).to_owned(),
        None => s.to_owned(),
    }
}

/// `FILE "name" TYPE` or `FILE name TYPE`.
fn file_line(rest: &str) -> Option<(String, String)> {
    let rest = rest.trim();
    let (name, kind) = if let Some(r) = rest.strip_prefix('"') {
        let i = r.rfind('"')?;
        (&r[..i], r[i + 1..].trim())
    } else {
        let i = rest.rfind(char::is_whitespace)?;
        (rest[..i].trim(), rest[i..].trim())
    };
    (!name.is_empty() && !kind.is_empty() && !kind.contains(char::is_whitespace))
        .then(|| (name.to_owned(), kind.to_owned()))
}

/// `mm:ss:ff` (ff < 75, ss < 60) in sectors.
fn msf(s: &str) -> Option<u32> {
    let mut p = s.split(':');
    let (m, sec, f) = (p.next()?, p.next()?, p.next()?);
    if p.next().is_some() || [m, sec, f].iter().any(|x| x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let (m, sec, f): (u32, u32, u32) = (m.parse().ok()?, sec.parse().ok()?, f.parse().ok()?);
    (sec < 60 && f < 75).then_some(())?;
    m.checked_mul(60 * 75)?.checked_add(sec * 75 + f)
}

/// The audio file a cue `FILE` name stands for, among `candidates` (file names without folders): the same name; else
/// the same name without its extension (EAC names the `.wav` it wrote before compressing), ignoring case; else the
/// same stem where the cue's `?` and `.` stand for any one character, and a non-ASCII character for any non-ASCII one
/// (a cue saved in a code page that could not hold the name's characters: EAC writes `.` for them, or a look-alike,
/// `·` for `・`). `None` unless exactly one candidate matches at the first step that matches any.
pub fn match_file(cue_name: &str, candidates: &[&str]) -> Option<usize> {
    let base = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or(s).to_owned();
    let stem = |s: &str| {
        let b = base(s);
        match b.rfind('.') {
            Some(i) if i > 0 => b[..i].to_owned(),
            _ => b,
        }
    };
    let name = base(cue_name);
    let unique = |f: &dyn Fn(&str) -> bool| {
        let m: Vec<usize> = candidates.iter().enumerate().filter(|(_, c)| f(c)).map(|(i, _)| i).collect();
        match m.len() {
            0 => Err(()),
            1 => Ok(Some(m[0])),
            _ => Ok(None),
        }
    };
    let cs = stem(cue_name);
    let steps: [&dyn Fn(&str) -> bool; 3] =
        [&|c: &str| base(c) == name, &|c: &str| stem(c).to_lowercase() == cs.to_lowercase(), &|c: &str| {
            let c = stem(c);
            c.chars().count() == cs.chars().count()
                && c.chars().zip(cs.chars()).all(|(a, b)| {
                    b == '?' || b == '.' || (!a.is_ascii() && !b.is_ascii()) || a.to_lowercase().eq(b.to_lowercase())
                })
        }];
    for f in steps {
        if let Ok(r) = unique(f) {
            return r;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(msf("00:00:00"), Some(0));
        assert_eq!(msf("04:10:30"), Some(4 * 4500 + 10 * 75 + 30));
        assert_eq!(msf("100:00:00"), Some(450_000));
        assert_eq!(msf("00:60:00"), None);
        assert_eq!(msf("00:00:75"), None);
        assert_eq!(msf("00:00"), None);
        assert_eq!(msf("0a:00:00"), None);
    }

    #[test]
    fn file_lines() {
        assert_eq!(file_line("\"01 - a b.wav\" WAVE"), Some(("01 - a b.wav".into(), "WAVE".into())));
        assert_eq!(file_line("track01.flac WAVE"), Some(("track01.flac".into(), "WAVE".into())));
        assert_eq!(file_line("\"x\""), None);
    }

    #[test]
    fn gap_files() {
        // The HTOA in its own file at the disc's start, and track 3's pre-gap in a file of its own.
        let c = CueSheet::parse(
            b"FILE \"00.wav\" WAVE\n  TRACK 01 AUDIO\n    INDEX 00 00:00:00\nFILE \"01.wav\" WAVE\n    INDEX 01 00:00:00\n\
              TRACK 02 AUDIO\n    INDEX 00 00:01:00\nFILE \"02.wav\" WAVE\n    INDEX 01 00:00:00\n\
              FILE \"03 gap.wav\" WAVE\n  TRACK 03 AUDIO\n    INDEX 00 00:00:00\nFILE \"03.wav\" WAVE\n    INDEX 01 00:00:00\n",
        );
        assert_eq!(c.track_files(), [(1, 1), (2, 2), (3, 4)]);
        assert_eq!(
            c.gap_files(),
            [GapFile { n: 1, file: 0, disc_start: true }, GapFile { n: 3, file: 3, disc_start: false }]
        );
        // Not at the disc's start either: an INDEX 00 past the start of the first file.
        let c = CueSheet::parse(
            b"FILE \"00.wav\" WAVE\n  TRACK 01 AUDIO\n    INDEX 00 00:00:10\nFILE \"01.wav\" WAVE\n    INDEX 01 00:00:00\n",
        );
        assert_eq!(c.gap_files(), [GapFile { n: 1, file: 0, disc_start: false }]);
        // A pre-gap in the track's own file (gaps prepended) and an image are no gap files.
        let c =
            CueSheet::parse(b"FILE \"01.wav\" WAVE\n  TRACK 01 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n");
        assert!(c.gap_files().is_empty());
        let c = CueSheet::parse(
            b"FILE \"a.wav\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 00 00:01:00\n    \
              INDEX 01 00:02:00\n",
        );
        assert!(c.gap_files().is_empty());
    }

    #[test]
    fn matching() {
        let c = ["01 - 夜明けの街.flac", "02 - 紙風船と青い月.flac", "03 - Drift.flac"];
        assert_eq!(match_file("01 - ......wav", &c), Some(0));
        assert_eq!(match_file("02 - ???????.wav", &c), Some(1));
        assert_eq!(match_file("03 - Drift.wav", &c), Some(2));
        assert_eq!(match_file("08 - .......·..... (x).wav", &["08 - ハーバーライト・メモリーズ (x).flac"]), Some(0));
        assert_eq!(match_file("03 - drift.WAV", &c), Some(2));
        assert_eq!(match_file("04 - x.wav", &c), None);
        assert_eq!(match_file("0? - ?????.wav", &["01 - abcde.flac", "02 - fghij.flac"]), None);
    }
}
