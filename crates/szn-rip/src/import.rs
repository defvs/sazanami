//! The importer (SPEC §12): a release folder or ZIP becomes a [`ReleaseDraft`] for the import review.
//!
//! What it decides, and how:
//! - **Kind**: `cd` when a log of a known ripper (EAC, XLD) with a TOC is present; `digital` (store `bandcamp`) when
//!   an audio file's comment is Bandcamp's `Visit https://<name>.bandcamp.com`; else `other`.
//! - **Discs**: one per folder holding audio files, in natural order (one disc when all audio is in one folder); a
//!   non-CD release whose files carry two or more `DISCNUMBER` values is split by that tag instead.
//! - **CD discs** take their TOC from the disc's log (the last session with a TOC table; data tracks from the cue) and
//!   are track rips, or image rips when the disc has one audio file and an image cue sheet (a `.cue` file or one
//!   embedded in the file). Track files get their numbers from the cue's `FILE` names, else the log's file names,
//!   else `TRACKNUMBER` tags, else their order, counted from the TOC's first audio track. The hidden track one
//!   audio's own file is track 0, with CRCs but no AccurateRip values; a file the cue fills with a later track's
//!   pre-gap only blocks signing (see `Importer::track_numbers`). The log's CRCs and AccurateRip values are bound to
//!   the audio (SPEC §3); deductions, mismatches and missing tracks are findings.
//!   A disc without a usable log makes the whole release `other` (with a warning).
//! - **Other discs**: each audio file is one track, numbered by `TRACKNUMBER`, or 1..N in file order when numbers
//!   are missing or repeated.
//! - Names are mapped to meet the path rules (A3's [`map_name`]); paths that collide block signing.
//! - A file v1 cannot decode or whose own checksum fails blocks signing (SPEC §12); the file stays in the list.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use szn_model::audio::{AudioAnalyzer, AudioProbe, CdValues, EmbeddedChecksum, TrackAudioFacts, TrackSlice};
use szn_model::draft::{BlobSource, DraftBlob, DraftTrack, FindingKind, ReleaseDraft, ReviewFinding, Severity};
use szn_model::paths::release_paths;
use szn_model::release::{
    CdDisc, Container, Digital, Disc, DiscLayout, FileRole, OrigFile, Release, ReleaseFile, ReleaseKind, TagsFile,
    TagsSnapshot, Track,
};
use szn_model::{BlobHash, check_collisions, map_name};

use crate::bind::{self, Value};
use crate::classify::{self, Kind, natural_cmp};
use crate::cue::{self, CueSheet};
use crate::log::{self, RipLog, Ripper, Session};
use crate::source::{Entry, Source};
use crate::toc::Toc;
use crate::{personal, text};

/// Why a release cannot be imported at all. Everything else is a finding in the draft.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// The folder or ZIP cannot be read.
    #[error("cannot read the release: {0}")]
    Io(#[from] std::io::Error),
    /// No audio file.
    #[error("the release has no audio file")]
    NoAudio,
}

/// Imports the release folder or ZIP at `path`.
pub fn import(path: &Path, analyzer: &dyn AudioAnalyzer) -> Result<ReleaseDraft, ImportError> {
    Importer::new(path, analyzer)?.run()
}

struct Importer<'a> {
    analyzer: &'a dyn AudioAnalyzer,
    src: Source,
    folder: String,
    zip: Option<(String, Option<String>)>,
    entries: Vec<Entry>,
    kinds: Vec<Kind>,
    /// Mapped release paths, by entry.
    paths: Vec<String>,
    logs: BTreeMap<usize, RipLog>,
    cues: BTreeMap<usize, CueSheet>,
    probes: BTreeMap<usize, AudioProbe>,
    findings: Vec<ReviewFinding>,
}

/// One disc as planned: its audio entries and, for a CD, its log and cue.
struct DiscPlan {
    dir: String,
    audio: Vec<usize>,
    log: Option<usize>,
    cue: Option<usize>,
    /// The cue names another file than the disc's only one (a renamed image); it is used all the same.
    cue_renamed: bool,
}

/// What an audio file of a CD track rip is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FileIs {
    /// Track n; 0 is the hidden track one audio.
    Track(u32),
    /// Only the pre-gap of track n, which belongs to the previous track (SPEC §3): not a track of the record.
    Gap(u32),
}

/// One track as built: where it comes from and what it is.
struct Built {
    disc: u32,
    n: u32,
    entry: usize,
    frames: Option<(u64, u64)>,
    orig: OrigFile,
    facts: TrackAudioFacts,
}

fn finding(severity: Severity, kind: FindingKind, file: Option<&str>, message: String) -> ReviewFinding {
    ReviewFinding { severity, kind, file: file.map(str::to_owned), span: None, message }
}

/// The start of the message of [`collision`]'s finding.
const COLLIDE: &str = "Two paths of the release collide: ";

/// The finding that blocks signing when two of a release's `paths` collide (SPEC §10), if any. The review makes it
/// again for the files kept when files are dropped.
pub fn collision<'a>(paths: impl IntoIterator<Item = &'a str>) -> Option<ReviewFinding> {
    check_collisions(paths)
        .err()
        .map(|c| finding(Severity::Blocking, FindingKind::Other, None, format!("{COLLIDE}{c}")))
}

/// Whether `f` is a finding [`collision`] makes.
pub fn is_collision(f: &ReviewFinding) -> bool {
    f.severity == Severity::Blocking
        && f.kind == FindingKind::Other
        && f.file.is_none()
        && f.message.starts_with(COLLIDE)
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

fn name_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, n)| n)
}

/// The value of the first comment `KEY=value` whose key matches (ignoring ASCII case), decoded.
pub fn tag(t: &TagsFile, key: &str) -> Option<String> {
    t.comments.iter().find_map(|c| {
        let eq = c.iter().position(|&b| b == b'=')?;
        c[..eq].eq_ignore_ascii_case(key.as_bytes()).then(|| text::decode_prefer_sjis(&c[eq + 1..]).text)
    })
}

/// The values of every comment `KEY=value` whose key matches (ignoring ASCII case), decoded, in order.
pub fn tag_values(t: &TagsFile, key: &str) -> Vec<String> {
    t.comments
        .iter()
        .filter_map(|c| {
            let eq = c.iter().position(|&b| b == b'=')?;
            c[..eq].eq_ignore_ascii_case(key.as_bytes()).then(|| text::decode_prefer_sjis(&c[eq + 1..]).text)
        })
        .collect()
}

/// The number in a `TRACKNUMBER` or `DISCNUMBER` value (`3`, `03`, `3/12`).
fn tag_number(v: &str) -> Option<u32> {
    v.split('/').next()?.trim().parse().ok()
}

/// The Bandcamp page an audio file's comment points to: `Visit https://<name>.bandcamp.com`.
fn bandcamp_url(t: &TagsFile) -> Option<String> {
    let c = tag(t, "COMMENT")?;
    let url = c.trim().strip_prefix("Visit ")?.trim();
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = host.split('/').next()?;
    (host.ends_with(".bandcamp.com") && !url.contains(char::is_whitespace)).then(|| url.to_owned())
}

/// A date tag in one of the forms the record takes (`YYYY`, `YYYY-MM`, `YYYY-MM-DD`).
pub(crate) fn iso_date(v: &str) -> Option<String> {
    let v = v.trim();
    let ok = match v.len() {
        4 => v.bytes().all(|b| b.is_ascii_digit()),
        7 | 10 => v.char_indices().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() }),
        _ => false,
    };
    ok.then(|| v.to_owned())
}

impl<'a> Importer<'a> {
    fn new(path: &Path, analyzer: &'a dyn AudioAnalyzer) -> Result<Self, ImportError> {
        let (src, listing) = Source::open(path)?;
        let mut findings = Vec::new();
        for (p, why) in &listing.left_out {
            findings.push(finding(Severity::Warning, FindingKind::Unsupported, None, format!("{p}: left out ({why})")));
        }
        if let Some(enc) = listing.name_encoding {
            findings.push(finding(
                Severity::Info,
                FindingKind::Other,
                None,
                format!("ZIP member names decoded as {enc}"),
            ));
        }
        let kinds = listing.entries.iter().map(|e| classify::classify(&e.path)).collect();
        let paths =
            listing.entries.iter().map(|e| e.path.split('/').map(map_name).collect::<Vec<_>>().join("/")).collect();
        Ok(Importer {
            analyzer,
            src,
            folder: listing.folder,
            zip: listing.zip,
            entries: listing.entries,
            kinds,
            paths,
            logs: BTreeMap::new(),
            cues: BTreeMap::new(),
            probes: BTreeMap::new(),
            findings,
        })
    }

    fn run(mut self) -> Result<ReleaseDraft, ImportError> {
        self.name_mapping();
        self.read_texts()?;
        self.probe();
        let audio: Vec<usize> = (0..self.entries.len()).filter(|&i| self.kinds[i] == Kind::Audio).collect();
        if audio.is_empty() {
            return Err(ImportError::NoAudio);
        }
        let usable: Vec<usize> = audio.iter().copied().filter(|i| self.probes.contains_key(i)).collect();
        let bandcamp = usable.iter().find_map(|i| bandcamp_url(&self.probes[i].tags));
        let cd_logs: Vec<usize> = self
            .logs
            .iter()
            .filter(|(_, l)| {
                matches!(l.ripper, Some(Ripper::Eac | Ripper::Xld)) && l.sessions.iter().any(|s| !s.toc.is_empty())
            })
            .map(|(&i, _)| i)
            .collect();
        let mut kind = if !cd_logs.is_empty() {
            ReleaseKind::Cd
        } else if bandcamp.is_some() {
            ReleaseKind::Digital
        } else {
            ReleaseKind::Other
        };
        let mut plans = self.plan_discs(&usable, &cd_logs, kind == ReleaseKind::Cd);
        if kind == ReleaseKind::Cd
            && let Some(p) = plans.iter().position(|p| p.log.is_none())
        {
            self.findings.push(finding(
                Severity::Warning,
                FindingKind::Other,
                None,
                format!("Disc {} has no log, so the release is imported as \"other\", not \"cd\"", p + 1),
            ));
            kind = if bandcamp.is_some() { ReleaseKind::Digital } else { ReleaseKind::Other };
            plans = self.plan_discs(&usable, &[], false);
        }

        let mut discs = Vec::new();
        let mut built: Vec<Built> = Vec::new();
        let mut cd_discs = Vec::new();
        if kind == ReleaseKind::Cd {
            for (d, plan) in plans.iter().enumerate() {
                match self.cd_disc(d as u32 + 1, plan) {
                    Some((cd, b)) => {
                        cd_discs.push(Some(cd));
                        built.extend(b);
                    }
                    None => {
                        kind = if bandcamp.is_some() { ReleaseKind::Digital } else { ReleaseKind::Other };
                        break;
                    }
                }
            }
            if kind != ReleaseKind::Cd {
                self.findings.push(finding(
                    Severity::Warning,
                    FindingKind::Other,
                    None,
                    "A disc's log cannot be used, so the release is imported as \"other\", not \"cd\"".into(),
                ));
                built.clear();
                cd_discs.clear();
                plans = self.plan_discs(&usable, &[], false);
            }
        }
        if kind != ReleaseKind::Cd {
            for (d, plan) in plans.iter().enumerate() {
                built.extend(self.plain_disc(d as u32 + 1, plan));
                cd_discs.push(None);
            }
        }
        for (d, cd) in cd_discs.into_iter().enumerate() {
            let n = d as u32 + 1;
            let tracks = built.iter().filter(|b| b.disc == n).map(|b| self.track(b, cd.is_some())).collect();
            discs.push(Disc { n, cd, tracks });
        }
        for &l in &cd_logs {
            self.score_log(l);
        }

        // Release fields from the first track's tags and the folder name; a hidden track one audio's file (track 0,
        // often copied by hand without tags) is the first track only when there is no other.
        let first = built.iter().find(|b| b.n >= 1).or(built.first());
        let first_tags = first.and_then(|b| self.probes.get(&b.entry)).map(|p| &p.tags);
        let scene = classify::scene_name(&self.folder);
        let tags_title = first_tags.and_then(|t| tag(t, "ALBUM"));
        let tags_artist = first_tags.and_then(|t| tag(t, "ALBUMARTIST").or_else(|| tag(t, "ARTIST")));
        let title =
            tags_title.clone().or_else(|| scene.as_ref().map(|s| s.title.clone())).unwrap_or(self.folder.clone());
        let artist = tags_artist.clone().or_else(|| scene.as_ref().map(|s| s.circle.clone())).unwrap_or_default();
        let title_latin = scene.as_ref().map(|s| s.title.clone()).filter(|t| *t != title);
        let artist_latin = scene.as_ref().map(|s| s.circle.clone()).filter(|a| *a != artist);
        let date = scene
            .as_ref()
            .map(|s| s.date.clone())
            .or_else(|| first_tags.and_then(|t| tag(t, "DATE")).and_then(|d| iso_date(&d)));
        let catalog = scene
            .as_ref()
            .map(|s| s.catalog.clone())
            .or_else(|| first_tags.and_then(|t| tag(t, "CATALOGNUMBER")).filter(|c| !c.trim().is_empty()));

        // Files, the tags snapshot, embedded pictures and the thumbnail.
        let mut files = Vec::new();
        let mut blobs: Vec<DraftBlob> = Vec::new();
        let mut have: HashSet<BlobHash> = HashSet::new();
        // A file belongs to the disc whose folder holds it, when the discs are folders; discs split by DISCNUMBER
        // tags share the release's folder, and its files belong to no disc.
        let by_folder = plans.len() > 1 && plans.iter().map(|p| &p.dir).collect::<HashSet<_>>().len() == plans.len();
        for i in 0..self.entries.len() {
            let Kind::File(role) = self.kinds[i] else { continue };
            let (hash, size) = self.src.hash(&self.entries[i].file)?;
            let disc = by_folder.then(|| plans.iter().position(|p| dir_of(&self.entries[i].path) == p.dir)).flatten();
            files.push(ReleaseFile {
                path: Some(self.paths[i].clone()),
                role,
                disc: disc.map(|d| d as u32 + 1),
                blob: BlobHash(hash),
                size,
            });
            if have.insert(BlobHash(hash)) {
                blobs.push(DraftBlob {
                    hash: BlobHash(hash),
                    size,
                    source: BlobSource::File(self.entries[i].file.clone()),
                });
            }
        }
        let mut snapshot = TagsSnapshot { v: 1, files: Vec::new() };
        let mut seen_files = HashSet::new();
        for b in &built {
            if !seen_files.insert(b.entry) {
                continue;
            }
            let mut t = self.probes[&b.entry].tags.clone();
            t.path = Some(self.paths[b.entry].clone());
            t.disc = None;
            t.n = None;
            self.findings.extend(personal::scan_comments(&self.paths[b.entry], &t.comments));
            for (k, pic) in t.pictures.iter().enumerate() {
                if have.contains(&pic.blob) {
                    continue;
                }
                let file = &self.entries[b.entry].file;
                match self.analyzer.embedded_picture(file, k as u32) {
                    Ok(data) if *blake3::hash(&data).as_bytes() == pic.blob.0 => {
                        have.insert(pic.blob);
                        blobs.push(DraftBlob {
                            hash: pic.blob,
                            size: data.len() as u64,
                            source: BlobSource::Embedded { file: file.clone(), index: k as u32 },
                        });
                    }
                    Ok(_) => self.findings.push(finding(
                        Severity::Warning,
                        FindingKind::Other,
                        Some(&self.paths[b.entry]),
                        format!("Embedded picture {k} does not match its hash"),
                    )),
                    Err(e) => self.findings.push(finding(
                        Severity::Warning,
                        FindingKind::Other,
                        Some(&self.paths[b.entry]),
                        format!("Embedded picture {k} cannot be read: {e}"),
                    )),
                }
            }
            snapshot.files.push(t);
        }
        let tags_bytes = snapshot.to_cbor();
        if let Err(e) = TagsSnapshot::from_cbor(&tags_bytes) {
            // Over the snapshot's limits (SPEC §5): nodes will not read it.
            self.findings.push(finding(
                Severity::Warning,
                FindingKind::Other,
                None,
                format!("The tags are too large to share ({e}); downloads will tag the files from the record's fields"),
            ));
        }
        let tags_hash = BlobHash(*blake3::hash(&tags_bytes).as_bytes());
        files.push(ReleaseFile {
            path: None,
            role: FileRole::Tags,
            disc: None,
            blob: tags_hash,
            size: tags_bytes.len() as u64,
        });
        blobs.push(DraftBlob { hash: tags_hash, size: tags_bytes.len() as u64, source: BlobSource::Made(tags_bytes) });
        if let Some(thumb) = self.thumbnail(&built, &snapshot)? {
            let h = BlobHash(*blake3::hash(&thumb).as_bytes());
            files.push(ReleaseFile {
                path: None,
                role: FileRole::Thumb,
                disc: None,
                blob: h,
                size: thumb.len() as u64,
            });
            if have.insert(h) {
                blobs.push(DraftBlob { hash: h, size: thumb.len() as u64, source: BlobSource::Made(thumb) });
            }
        }

        let release = Release {
            kind,
            folder: map_name(&self.folder),
            container: self
                .zip
                .as_ref()
                .map(|(zip, root)| Container { zip: map_name(zip), root: root.as_deref().map(map_name) }),
            title,
            artist,
            title_latin,
            artist_latin,
            catalog,
            event: None,
            label: None,
            date,
            ids: None,
            claimed_ripper: None,
            comment: None,
            digital: (kind == ReleaseKind::Digital).then(|| Digital {
                store: "bandcamp".into(),
                url: bandcamp.clone(),
                as_downloaded: false,
            }),
            discs,
            files,
            supersedes: None,
        };
        self.findings.extend(collision(release_paths(&release)));
        let tracks = built
            .into_iter()
            .map(|b| DraftTrack {
                disc: b.disc,
                n: b.n,
                file: self.entries[b.entry].file.clone(),
                frames: b.frames,
                facts: b.facts,
            })
            .collect();
        Ok(ReleaseDraft { release, tracks, blobs, tags: Some(snapshot), findings: self.findings })
    }

    fn name_mapping(&mut self) {
        let mut mapped = Vec::new();
        let folder = map_name(&self.folder);
        if folder != self.folder {
            mapped.push((self.folder.clone(), folder));
        }
        if let Some((zip, root)) = &self.zip {
            for n in std::iter::once(zip).chain(root) {
                let m = map_name(n);
                if m != *n {
                    mapped.push((n.clone(), m));
                }
            }
        }
        for (e, p) in self.entries.iter().zip(&self.paths) {
            if e.path != *p {
                mapped.push((e.path.clone(), p.clone()));
            }
        }
        for (from, to) in mapped {
            self.findings.push(finding(
                Severity::Info,
                FindingKind::NameMapped,
                Some(&to),
                format!("Name changed to meet the path rules: {from:?} becomes {to:?}"),
            ));
        }
    }

    /// Parses logs and cues and scans logs, cues and playlists for personal data.
    fn read_texts(&mut self) -> std::io::Result<()> {
        for i in 0..self.entries.len() {
            let role = match self.kinds[i] {
                Kind::File(r @ (FileRole::Log | FileRole::Cue | FileRole::Playlist)) => r,
                _ => continue,
            };
            let bytes = self.src.read(&self.entries[i].file)?;
            let path = self.paths[i].clone();
            match role {
                FileRole::Log => {
                    let l = log::parse(&bytes);
                    self.findings.extend(personal::scan_text(&path, &l.decoded.text));
                    self.logs.insert(i, l);
                }
                FileRole::Cue => {
                    let d = text::decode_prefer_sjis(&bytes);
                    self.findings.extend(personal::scan_text(&path, &d.text));
                    self.cues.insert(i, CueSheet::parse_decoded(&d));
                }
                _ => {
                    let d = text::decode_prefer_sjis(&bytes);
                    self.findings.extend(personal::scan_text(&path, &d.text));
                }
            }
        }
        Ok(())
    }

    fn probe(&mut self) {
        for i in 0..self.entries.len() {
            if self.kinds[i] != Kind::Audio {
                continue;
            }
            let path = self.paths[i].clone();
            match self.analyzer.probe(&self.entries[i].file) {
                Ok(p) => match &p.format {
                    Ok(_) => {
                        self.probes.insert(i, p);
                    }
                    Err(why) => self.findings.push(finding(
                        Severity::Blocking,
                        FindingKind::Unsupported,
                        Some(&path),
                        format!("This audio file cannot be imported: {why}"),
                    )),
                },
                Err(e) => self.findings.push(finding(
                    Severity::Blocking,
                    FindingKind::Unsupported,
                    Some(&path),
                    format!("This audio file cannot be read: {e}"),
                )),
            }
        }
    }

    /// Groups the audio into discs, and for a CD gives each disc its log and cue.
    fn plan_discs(&self, audio: &[usize], cd_logs: &[usize], cd: bool) -> Vec<DiscPlan> {
        let mut plans: Vec<DiscPlan> = Vec::new();
        let by_tag: Option<BTreeMap<u32, Vec<usize>>> = (!cd)
            .then(|| {
                let mut m: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
                for &i in audio {
                    m.entry(tag(&self.probes[&i].tags, "DISCNUMBER").and_then(|v| tag_number(&v))?)
                        .or_default()
                        .push(i);
                }
                Some(m)
            })
            .flatten()
            .filter(|m| m.len() > 1);
        if let Some(m) = by_tag {
            for (_, v) in m {
                plans.push(DiscPlan { dir: String::new(), audio: v, log: None, cue: None, cue_renamed: false });
            }
        } else {
            let mut dirs: Vec<&str> = audio.iter().map(|&i| dir_of(&self.entries[i].path)).collect();
            dirs.sort_by(|a, b| natural_cmp(a, b));
            dirs.dedup();
            for d in dirs {
                let v = audio.iter().copied().filter(|&i| dir_of(&self.entries[i].path) == d).collect();
                plans.push(DiscPlan { dir: d.to_owned(), audio: v, log: None, cue: None, cue_renamed: false });
            }
        }
        for p in &mut plans {
            p.audio.sort_by(|&a, &b| natural_cmp(&self.entries[a].path, &self.entries[b].path));
        }
        if cd {
            let single = plans.len() == 1;
            for p in &mut plans {
                let here = |i: &usize| single || dir_of(&self.entries[*i].path) == p.dir;
                let logs: Vec<usize> = cd_logs.iter().copied().filter(here).collect();
                let fits = |l: &usize| {
                    last_toc_session(&self.logs[l]).is_some_and(|s| {
                        // A track rip may hold one file more than the TOC: the hidden track one audio.
                        let htoa = s.toc.first().is_some_and(|r| r.n == 1 && r.start > 0);
                        if p.audio.len() == 1 {
                            s.range || s.toc.len() == 1
                        } else {
                            s.toc.len() + usize::from(htoa) >= p.audio.len()
                        }
                    })
                };
                p.log = logs.iter().copied().find(fits).or(logs.first().copied());
                let cues: Vec<usize> = self.cues.keys().copied().filter(here).collect();
                let names: Vec<&str> = p.audio.iter().map(|&i| name_of(&self.entries[i].path)).collect();
                let maps = |c: &usize| {
                    let cue = &self.cues[c];
                    let audio_files: HashSet<usize> = cue.track_files().into_iter().map(|(_, f)| f).collect();
                    !audio_files.is_empty()
                        && audio_files.iter().all(|&f| cue::match_file(&cue.files[f].name, &names).is_some())
                };
                p.cue = cues.iter().copied().find(maps);
                if p.cue.is_none() && p.audio.len() == 1 {
                    // An image renamed after ripping ("Range.flac" to "Album.flac", the cue still naming
                    // "Range.wav"): the only cue in its folder, naming one file, is the image's.
                    let dir = dir_of(&self.entries[p.audio[0]].path);
                    let beside: Vec<usize> =
                        self.cues.keys().copied().filter(|&c| dir_of(&self.entries[c].path) == dir).collect();
                    if let [c] = beside[..]
                        && self.cues[&c].files.len() == 1
                        && !self.cues[&c].track_files().is_empty()
                    {
                        p.cue = Some(c);
                        p.cue_renamed = true;
                    }
                }
            }
        }
        plans
    }

    /// Builds a CD disc: TOC, layout, track numbers, decoding, binding. `None` when its log cannot give a TOC.
    fn cd_disc(&mut self, disc: u32, plan: &DiscPlan) -> Option<(CdDisc, Vec<Built>)> {
        let li = plan.log?;
        let log_path = self.paths[li].clone();
        let session = last_toc_session(&self.logs[&li])?.clone();
        let mut cue = plan.cue.map(|c| self.cues[&c].clone());
        if cue.is_none() && plan.audio.len() == 1 {
            let t = &self.probes[&plan.audio[0]].tags;
            cue = t
                .cuesheet
                .as_deref()
                .and_then(CueSheet::from_flac_block)
                .or_else(|| tag(t, "CUESHEET").map(|c| CueSheet::parse(c.as_bytes())));
        }
        let data = cue.as_ref().map(CueSheet::data_tracks).unwrap_or_default();
        let toc = match Toc::from_rows(&session.toc, &data) {
            Ok(t) => t,
            Err(e) => {
                self.findings.push(finding(
                    Severity::Warning,
                    FindingKind::LogMismatch,
                    Some(&log_path),
                    format!("The log's TOC cannot be used: {e}"),
                ));
                return None;
            }
        };
        let image = plan.audio.len() == 1 && toc.audio_tracks() > 1;
        let mut built = Vec::new();
        let mut image_values = None;
        if image {
            let entry = plan.audio[0];
            let Some(slices) = cue.as_ref().and_then(CueSheet::image_slices) else {
                self.findings.push(finding(
                    Severity::Blocking,
                    FindingKind::Unsupported,
                    Some(&self.paths[entry]),
                    "A disc image without a cue sheet that slices it cannot be imported".into(),
                ));
                return None;
            };
            let mut req: Vec<TrackSlice> = slices
                .iter()
                .map(|s| TrackSlice { start: s.start, end: s.end, cd: true, ar_position: toc.position(s.n) })
                .collect();
            req.push(TrackSlice { start: 0, end: None, cd: true, ar_position: None });
            let (frames, orig, mut facts) = self.analyze(entry, &req)?;
            image_values = facts.pop().and_then(|f| f.cd);
            for (s, f) in slices.iter().zip(facts) {
                let frames = Some((s.start, s.end.unwrap_or(frames)));
                built.push(Built { disc, n: s.n, entry, frames, orig, facts: f });
            }
        } else {
            let numbers = self.track_numbers(plan, cue.as_ref(), &session, &toc);
            for (&entry, is) in plan.audio.iter().zip(numbers) {
                let n = match is {
                    FileIs::Track(n) => n,
                    FileIs::Gap(n) => {
                        let message = if n == 1 && !toc.has_htoa() {
                            "The cue puts only track 1's pre-gap in this file, but the log's TOC has no hidden track \
                             one audio"
                                .to_owned()
                        } else if n == 1 {
                            "The cue puts only track 1's pre-gap in this file, but not from the disc's start, so it \
                             is not the hidden track one audio"
                                .to_owned()
                        } else {
                            format!(
                                "The cue puts only the pre-gap of track {n} in this file; it belongs at the end of \
                                 track {}'s file (gaps are appended to the previous track)",
                                n - 1
                            )
                        };
                        self.findings.push(finding(
                            Severity::Blocking,
                            FindingKind::Unsupported,
                            Some(&self.paths[entry]),
                            message,
                        ));
                        continue;
                    }
                };
                // Track 0 (the HTOA) has no AccurateRip position (SPEC §3), so it gets CRCs only.
                let req = [TrackSlice { start: 0, end: None, cd: true, ar_position: toc.position(n) }];
                let Some((_, orig, mut facts)) = self.analyze(entry, &req) else { continue };
                let f = facts.remove(0);
                if n == 0 && !toc.has_htoa() {
                    self.findings.push(finding(
                        Severity::Blocking,
                        FindingKind::LogMismatch,
                        Some(&self.paths[entry]),
                        "Track 0 is a hidden track one audio, but the log's TOC has none".into(),
                    ));
                } else if n > 0 && toc.position(n).is_none() {
                    self.findings.push(finding(
                        Severity::Blocking,
                        FindingKind::LogMismatch,
                        Some(&self.paths[entry]),
                        format!("Track {n} is not an audio track of the log's TOC"),
                    ));
                } else if (n == 0 || session.settings.gaps_appended_to_previous())
                    && toc.frames(n).is_some_and(|want| want != f.frames)
                {
                    self.findings.push(finding(
                        Severity::Warning,
                        FindingKind::LogMismatch,
                        Some(&self.paths[entry]),
                        format!(
                            "Track {n} has {} frames; the log's TOC gives {}",
                            f.frames,
                            toc.frames(n).unwrap_or(0)
                        ),
                    ));
                }
                built.push(Built { disc, n, entry, frames: None, orig, facts: f });
            }
            // Files numbered by the log or the tags need not sort in track order.
            built.sort_by_key(|b| b.n);
        }
        self.bind(li, &built, image_values.as_ref());
        let s = &session.settings;
        let software = session.ripper.map(|r| {
            let name = match r {
                Ripper::Eac => "Exact Audio Copy",
                Ripper::Xld => "X Lossless Decoder",
                Ripper::Whipper => "whipper",
            };
            match &session.version {
                Some(v) => format!("{name} {v}"),
                None => name.to_owned(),
            }
        });
        let drive = s.drive.as_deref().map(|d| {
            let d = d.split("Adapter:").next().unwrap_or(d);
            d.split_whitespace().collect::<Vec<_>>().join(" ")
        });
        let cd = CdDisc {
            toc: toc.entries.clone(),
            leadout: toc.leadout,
            layout: if image { DiscLayout::Image } else { DiscLayout::Tracks },
            software,
            drive: drive.filter(|d| !d.is_empty()),
            read_offset: s.read_offset,
            gap_mode: s.gap_handling.clone(),
        };
        if let Some(c) = plan.cue.filter(|_| plan.cue_renamed) {
            let message = format!(
                "{} names {}; it is used for {}, the only audio file beside it.",
                self.paths[c],
                self.cues[&c].files[0].name,
                name_of(&self.paths[plan.audio[0]])
            );
            self.findings.push(finding(Severity::Info, FindingKind::Other, Some(&self.paths[c]), message));
        }
        Some((cd, built))
    }

    /// What each of a CD disc's track files is: numbered from the cue, the log's file names, the tags, or their order.
    ///
    /// The hidden track one audio's own file is track 0 (SPEC §12): in the cue, the file holding only track 1's
    /// `INDEX 00`, at the disc's start; by the log's file names or the tags, the first file when only it has no
    /// number (a log may list no section for it, and it may be untagged); by order, the first file when there is one file
    /// more than the TOC has audio tracks. Each needs the TOC to have an HTOA. A cue file holding only another
    /// pre-gap is [`FileIs::Gap`].
    fn track_numbers(&self, plan: &DiscPlan, cue: Option<&CueSheet>, session: &Session, toc: &Toc) -> Vec<FileIs> {
        let names: Vec<&str> = plan.audio.iter().map(|&i| name_of(&self.entries[i].path)).collect();
        let unique = |v: &[Option<FileIs>]| {
            let mut s = HashSet::new();
            v.iter().all(|n| n.is_some_and(|n| s.insert(n)))
        };
        let htoa = toc.has_htoa();
        let htoa_first = |v: &mut [Option<FileIs>]| {
            if htoa && v.len() > 1 && v[0].is_none() && v[1..].iter().all(|n| n.is_some_and(|n| n != FileIs::Track(0)))
            {
                v[0] = Some(FileIs::Track(0));
            }
        };
        if let Some(cue) = cue {
            let mut v = vec![None; names.len()];
            for (n, f) in cue.track_files() {
                if let Some(k) = cue::match_file(&cue.files[f].name, &names) {
                    v[k].get_or_insert(FileIs::Track(n));
                }
            }
            for g in cue.gap_files() {
                if let Some(k) = cue::match_file(&cue.files[g.file].name, &names) {
                    v[k].get_or_insert(if g.n == 1 && g.disc_start && htoa {
                        FileIs::Track(0)
                    } else {
                        FileIs::Gap(g.n)
                    });
                }
            }
            if unique(&v) {
                return v.into_iter().flatten().collect();
            }
        }
        let mut v = vec![None; names.len()];
        for t in &session.tracks {
            if let (Some(n), Some(f)) = (t.n, &t.filename)
                && let Some(k) = cue::match_file(f, &names)
            {
                v[k].get_or_insert(FileIs::Track(n));
            }
        }
        htoa_first(&mut v);
        if unique(&v) {
            return v.into_iter().flatten().collect();
        }
        let mut v: Vec<Option<FileIs>> = plan
            .audio
            .iter()
            .map(|i| tag(&self.probes[i].tags, "TRACKNUMBER").and_then(|t| tag_number(&t)).map(FileIs::Track))
            .collect();
        htoa_first(&mut v);
        if unique(&v) {
            return v.into_iter().flatten().collect();
        }
        let first = if htoa && names.len() == toc.audio_tracks() + 1 { 0 } else { u32::from(toc.first_audio()) };
        (0..names.len() as u32).map(|k| FileIs::Track(first + k)).collect()
    }

    /// A disc of a release other than `cd`: one track per file, numbered by tags or renumbered.
    fn plain_disc(&mut self, disc: u32, plan: &DiscPlan) -> Vec<Built> {
        let mut nums: Vec<Option<u32>> = plan
            .audio
            .iter()
            .map(|i| tag(&self.probes[i].tags, "TRACKNUMBER").and_then(|t| tag_number(&t)).filter(|&n| n > 0))
            .collect();
        let mut seen = HashSet::new();
        if !nums.iter().all(|n| n.is_some_and(|n| seen.insert(n))) {
            self.findings.push(finding(
                Severity::Info,
                FindingKind::Renumbered,
                None,
                format!(
                    "Disc {disc}: track numbers are missing or repeated, so tracks are numbered 1 to {} in file order",
                    plan.audio.len()
                ),
            ));
            nums = (1..=plan.audio.len() as u32).map(Some).collect();
        }
        let mut order: Vec<(u32, usize)> = nums.into_iter().flatten().zip(plan.audio.iter().copied()).collect();
        order.sort_by_key(|&(n, _)| n);
        let mut out = Vec::new();
        for (n, entry) in order {
            let req = [TrackSlice { start: 0, end: None, cd: false, ar_position: None }];
            if let Some((_, orig, mut facts)) = self.analyze(entry, &req) {
                out.push(Built { disc, n, entry, frames: None, orig, facts: facts.remove(0) });
            }
        }
        out
    }

    /// Decodes one file; failures and checksum mismatches become findings.
    fn analyze(&mut self, entry: usize, slices: &[TrackSlice]) -> Option<(u64, OrigFile, Vec<TrackAudioFacts>)> {
        let path = self.paths[entry].clone();
        match self.analyzer.analyze(&self.entries[entry].file, slices) {
            Ok(a) => {
                if a.checksum == EmbeddedChecksum::Mismatch {
                    self.findings.push(finding(
                        Severity::Blocking,
                        FindingKind::ChecksumMismatch,
                        Some(&path),
                        "The file's own checksum does not match its decoded audio".into(),
                    ));
                }
                (a.tracks.len() == slices.len()).then_some((a.frames, a.orig, a.tracks))
            }
            Err(e) => {
                self.findings.push(finding(
                    Severity::Blocking,
                    FindingKind::Unsupported,
                    Some(&path),
                    format!("This audio file cannot be decoded: {e}"),
                ));
                None
            }
        }
    }

    /// Binds the log to the disc's audio: the latest session listing a track decides for it.
    fn bind(&mut self, li: usize, built: &[Built], image: Option<&CdValues>) {
        let path = self.paths[li].clone();
        let values: Vec<(u32, CdValues)> = built.iter().filter_map(|b| Some((b.n, b.facts.cd?))).collect();
        let mut covered: HashSet<Option<u32>> = HashSet::new();
        let mut checks = Vec::new();
        let mut missing = Vec::new();
        for s in self.logs[&li].sessions.iter().rev().filter(|s| s.ripper.is_some()) {
            let b = bind::bind(s, &values, image);
            let here: HashSet<Option<u32>> = b.checks.iter().map(|c| c.track).collect();
            checks.extend(b.checks.into_iter().filter(|c| !covered.contains(&c.track)));
            missing.extend(b.missing.into_iter().filter(|n| !covered.contains(&Some(*n))));
            covered.extend(here);
        }
        let mut bad = 0;
        for c in checks.iter().filter(|c| !c.ok) {
            bad += 1;
            let what = match c.value {
                Value::EacCopyCrc => "Copy CRC",
                Value::XldCrc => "CRC32 hash",
                Value::XldCrcSkipZero => "CRC32 hash (skip zero)",
                Value::Ar1 => "AccurateRip v1 CRC",
                Value::Ar2 => "AccurateRip v2 CRC",
                Value::Ar => "AccurateRip CRC",
            };
            let track = c.track.map_or("Range".to_owned(), |n| format!("Track {n}"));
            self.findings.push(finding(
                Severity::Warning,
                FindingKind::LogMismatch,
                Some(&path),
                format!("{track}: the log's {what} {:08X} does not match the audio ({:08X})", c.log, c.audio),
            ));
        }
        for n in &missing {
            self.findings.push(finding(
                Severity::Warning,
                FindingKind::LogMismatch,
                Some(&path),
                format!("Track {n} of the log is not in the release"),
            ));
        }
        let (severity, message) = if checks.is_empty() {
            (Severity::Warning, "The log gives no CRC to check against the audio".to_owned())
        } else if bad == 0 && missing.is_empty() {
            (Severity::Info, format!("The log matches the audio ({} values checked)", checks.len()))
        } else {
            (Severity::Warning, format!("The log does not match the audio ({bad} of {} values differ)", checks.len()))
        };
        self.findings.push(finding(severity, FindingKind::LogMismatch, Some(&path), message));
    }

    fn score_log(&mut self, li: usize) {
        let path = self.paths[li].clone();
        let l = &self.logs[&li];
        let s = log::score::score(l);
        let checksum = l.has_checksum();
        for d in s.deductions {
            let severity = if d.points > 0 && !d.notice { Severity::Warning } else { Severity::Info };
            self.findings.push(finding(severity, FindingKind::LogDeduction, Some(&path), d.detail()));
        }
        if let Some(score) = s.score {
            self.findings.push(finding(
                Severity::Info,
                FindingKind::LogDeduction,
                Some(&path),
                format!("Log score {score}"),
            ));
        }
        self.findings.push(finding(
            Severity::Info,
            FindingKind::Other,
            Some(&path),
            if checksum {
                "The log carries a checksum (not verified)".into()
            } else {
                "The log has no checksum".into()
            },
        ));
    }

    fn track(&self, b: &Built, cd: bool) -> Track {
        let tags = &self.probes[&b.entry].tags;
        let f = &b.facts;
        let cdv = f.cd.filter(|_| cd);
        Track {
            n: b.n,
            pcm_id: f.pcm_id,
            rate: f.format.rate,
            bits: f.format.bits,
            channels: f.format.channels,
            frames: f.frames,
            title: if b.frames.is_some() { None } else { tag(tags, "TITLE") },
            artist: if b.frames.is_some() { None } else { tag(tags, "ARTIST") },
            path: Some(self.paths[b.entry].clone()),
            orig: Some(b.orig),
            crc32: cdv.map(|c| c.crc32),
            crc32_skip_zero: cdv.map(|c| c.crc32_skip_zero),
            ar1: cdv.and_then(|c| c.ar).map(|a| a.ar1),
            ar2: cdv.and_then(|c| c.ar).map(|a| a.ar2),
        }
    }

    /// The thumbnail: from the cover file, else the first front-cover picture embedded in a track, else the first
    /// embedded picture.
    fn thumbnail(&mut self, built: &[Built], snapshot: &TagsSnapshot) -> Result<Option<Vec<u8>>, ImportError> {
        let cover = (0..self.entries.len()).find(|&i| self.kinds[i] == Kind::File(FileRole::Cover));
        let bytes = match cover {
            Some(i) => Some(self.src.read(&self.entries[i].file)?),
            None => {
                let mut pick = None;
                for (k, t) in snapshot.files.iter().enumerate() {
                    if let Some(p) = t.pictures.iter().position(|p| p.picture_type == 3) {
                        pick = Some((k, p));
                        break;
                    }
                }
                let pick = pick.or_else(|| snapshot.files.iter().position(|t| !t.pictures.is_empty()).map(|k| (k, 0)));
                let entries: Vec<usize> = {
                    let mut seen = HashSet::new();
                    built.iter().map(|b| b.entry).filter(|e| seen.insert(*e)).collect()
                };
                pick.and_then(|(k, p)| self.analyzer.embedded_picture(&self.entries[entries[k]].file, p as u32).ok())
            }
        };
        let Some(bytes) = bytes else { return Ok(None) };
        match self.analyzer.thumbnail(&bytes) {
            Ok(t) => Ok(Some(t)),
            Err(e) => {
                self.findings.push(finding(
                    Severity::Warning,
                    FindingKind::Other,
                    None,
                    format!("No thumbnail could be made from the cover: {e}"),
                ));
                Ok(None)
            }
        }
    }
}

/// The last session of a log that has a TOC table.
fn last_toc_session(l: &RipLog) -> Option<&Session> {
    l.sessions.iter().rev().find(|s| s.ripper.is_some() && !s.toc.is_empty())
}
