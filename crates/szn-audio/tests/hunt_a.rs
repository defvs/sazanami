//! Bug hunt, data area, part A (writing downloads to disk). Each test is ignored and fails for the reason its
//! finding gives; run with `cargo test -p szn-audio --test hunt_a -- --ignored`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::collections::HashMap;
use std::io::Read;

use szn_audio::naming::Template;
use szn_audio::rebuild::{Options, TrackAudio, plan_files, rebuild};
use szn_audio::{Analyzer, AudioConfig, pcm};
use szn_model::mem::MemBlobStore;
use szn_model::{CdDisc, Disc, DiscLayout, PcmFormat, PcmId, Release, ReleaseKind, TocEntry, Track, TrackShape};

const CD: PcmFormat = PcmFormat::CD;

/// `S` of each track, by `pcm_id`.
struct Mem(HashMap<PcmId, Vec<u8>>);

impl TrackAudio for Mem {
    fn open(&self, track: &TrackShape) -> szn_model::Result<Option<Box<dyn Read + '_>>> {
        Ok(self.0.get(&track.pcm_id).map(|s| Box::new(&s[..]) as Box<dyn Read>))
    }
}

/// A CD track of `sectors` sectors of synthetic audio, at `path`; its `S` goes into `mem`.
fn track(mem: &mut Mem, n: u32, sectors: u64, path: Option<&str>, title: &str) -> Track {
    let frames = sectors * 588;
    let mut s = pcm::header(&CD).to_vec();
    s.extend((0..frames * 4).map(|i| ((i * 7 + u64::from(n) * 13) % 251) as u8));
    let pcm_id = PcmId(*blake3::hash(&s).as_bytes());
    mem.0.insert(pcm_id, s);
    Track {
        n,
        pcm_id,
        rate: CD.rate,
        bits: CD.bits,
        channels: CD.channels,
        frames,
        title: Some(title.into()),
        artist: None,
        path: path.map(Into::into),
        orig: None,
        crc32: None,
        crc32_skip_zero: None,
        ar1: None,
        ar2: None,
    }
}

fn cd_release(artist: &str, title: &str, tracks: Vec<Track>, layout: DiscLayout) -> Release {
    let mut at = 0;
    let mut toc = Vec::new();
    for t in &tracks {
        toc.push(TocEntry { n: t.n as u8, lba: (at / 588) as u32, audio: true });
        at += t.frames;
    }
    let cd = CdDisc {
        toc,
        leadout: (at / 588) as u32,
        layout,
        software: None,
        drive: None,
        read_offset: None,
        gap_mode: None,
    };
    Release {
        kind: ReleaseKind::Cd,
        folder: format!("{artist} - {title}"),
        container: None,
        title: title.into(),
        artist: artist.into(),
        title_latin: None,
        artist_latin: None,
        catalog: None,
        event: None,
        label: None,
        date: Some("2013".into()),
        ids: None,
        claimed_ripper: None,
        comment: None,
        digital: None,
        discs: vec![Disc { n: 1, cd: Some(cd), tracks }],
        files: Vec::new(),
        supersedes: None,
    }
}

/// DATA-8: an image rip whose image is not FLAC (`CDImage.wav`, or APE, WavPack, TAK, TTA, which import accepts) is
/// rebuilt as FLAC bytes under the image's own name. SPEC §10: "A track whose path does not end in `.flac` (a WAV or
/// WavPack rip) is written as FLAC at that path with the extension `.flac`, and the user is told." Track rips get
/// this (`flac_path`); image discs keep the path as it is.
#[test]
#[ignore = "hunt: DATA-8"]
fn image_disc_not_in_flac_is_written_with_the_flac_extension() {
    let mut mem = Mem(HashMap::new());
    let tracks =
        vec![track(&mut mem, 1, 3, Some("CDImage.wav"), "One"), track(&mut mem, 2, 2, Some("CDImage.wav"), "Two")];
    let release = cd_release("Artist", "Album", tracks, DiscLayout::Image);
    let opts = Options { threads: 1, ..Options::default() };

    let planned = plan_files(&release, None, &opts).unwrap();
    let audio: Vec<&str> = planned.files.iter().filter(|f| !f.tracks.is_empty()).map(|f| f.path.as_str()).collect();

    let out = tempfile::tempdir().unwrap();
    let analyzer = Analyzer::new(AudioConfig::default());
    let r = rebuild(&analyzer, &release, None, &mem, &MemBlobStore::new(), out.path(), &opts).unwrap();
    let written = out.path().join(&r.written[0]);
    let head = std::fs::read(&written).unwrap()[..4].to_vec();
    eprintln!("planned {audio:?}; written {:?} starting with {:?}", r.written, String::from_utf8_lossy(&head));
    assert_eq!(&head, b"fLaC");
    assert_eq!(audio, ["Artist - Album/CDImage.flac"], "planned name");
    assert_eq!(r.written, ["Artist - Album/CDImage.flac"], "a FLAC stream written as {written:?}");
}

/// DATA-15 (half 1): a name template gives a folder or file name that starts with `.` when the album, artist or
/// title does ("...And Justice for All", "...Like Clockwork", ".38 Special", ".5: The Gray Chapter"). The library
/// treats such names as hidden and never indexes them (see szn-daemon/tests/hunt_a.rs for the other half).
#[test]
#[ignore = "hunt: DATA-15"]
fn template_names_never_start_with_a_dot() {
    let mut mem = Mem(HashMap::new());
    let tracks = vec![track(&mut mem, 1, 3, Some("01.flac"), "Keep Your Eyes Peeled")];
    let release = cd_release("Queens of the Stone Age", "...Like Clockwork", tracks, DiscLayout::Tracks);
    let name = Template::parse("%artist%/%album%/%tracknum%. %track%").unwrap();
    let opts = Options { name: Some(name), ..Options::default() };
    let planned = plan_files(&release, None, &opts).unwrap();
    let path = &planned.files[0].path;
    eprintln!("planned folder {:?}, file {path:?}", planned.folder);
    assert!(
        path.split('/').all(|c| !c.starts_with('.')),
        "{path:?} has a component starting with '.', which the library skips as hidden"
    );
}

// DATA-22.
/// A ZIP download of a release whose folder name is valid but long (252 to 255 bytes: 85 CJK characters, common in
/// doujin folder names) is written: the ZIP's name is the folder name shortened to fit `.zip`, as the folder download
/// of the same release is.
#[test]
fn a_zip_of_a_release_with_a_long_folder_name_can_be_written() {
    let mut mem = Mem(HashMap::new());
    let tracks = vec![track(&mut mem, 1, 3, Some("01.flac"), "One")];
    let mut release = cd_release("Artist", "Album", tracks, DiscLayout::Tracks);
    release.folder = "あ".repeat(85);
    assert_eq!(release.folder.len(), 255);
    let folder = plan_files(&release, None, &Options::default());
    assert!(folder.is_ok(), "folder download: {:?}", folder.err());
    let zip = plan_files(&release, None, &Options { zip: true, ..Options::default() });
    let name = format!("{}.zip", "あ".repeat(83));
    match zip {
        Ok(p) => assert_eq!(p.folder, name, "the ZIP's name"),
        Err(e) => panic!("ZIP download refused: {e}"),
    }
    let out = tempfile::tempdir().unwrap();
    let analyzer = Analyzer::new(AudioConfig::default());
    let opts = Options { zip: true, threads: 1, ..Options::default() };
    let r = rebuild(&analyzer, &release, None, &mem, &MemBlobStore::new(), out.path(), &opts).unwrap();
    assert_eq!(r.path, out.path().join(&name));
    let zip = std::fs::read(&r.path).unwrap();
    let top = format!("{}/", release.folder);
    assert!(zip.windows(top.len()).any(|w| w == top.as_bytes()), "the top folder keeps the whole folder name");
}
