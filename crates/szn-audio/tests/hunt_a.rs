//! Bug hunt, data area, part A (writing downloads to disk). Each test is ignored and fails for the reason its
//! finding gives; run with `cargo test -p szn-audio --test hunt_a -- --ignored`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use szn_audio::naming::Template;
use szn_audio::rebuild::{Layout, Options, TrackAudio, plan_files, rebuild};
use szn_audio::{Analyzer, AudioConfig, pcm};
use szn_model::mem::MemBlobStore;
use szn_model::{CdDisc, Disc, DiscLayout, PcmFormat, PcmId, Release, ReleaseKind, TocEntry, Track, TrackShape};
use szn_sys::vfs::{Backend, Entry, Metadata, Std};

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

// DATA-15 (half 1).
/// The names a download makes never start with `.`, which the library skips as hidden (see szn-daemon/tests/hunt_a.rs
/// for the other half): a template's folder or file name from an album, artist or title that starts with `.`
/// ("...And Justice for All", "...Like Clockwork", ".38 Special") has that first `.` made full width (`．`), and so
/// have the album folder of the default layout, the folder `<artist> - <title>`, the ZIP's name and the image of
/// `--layout image`. A folder name of dots only is still dropped.
#[test]
fn download_names_never_start_with_a_dot() {
    let mut mem = Mem(HashMap::new());
    let tracks = vec![track(&mut mem, 1, 3, Some("01.flac"), ".38 Special")];
    let release = cd_release("Queens of the Stone Age", "...Like Clockwork", tracks, DiscLayout::Tracks);
    let template = |t: &str| Options { name: Some(Template::parse(t).unwrap()), ..Options::default() };
    let planned = plan_files(&release, None, &template("%artist%/%album%/%track%")).unwrap();
    assert_eq!(planned.files[0].path, "Queens of the Stone Age/\u{ff0e}..Like Clockwork/\u{ff0e}38 Special.flac");
    let mut dots = release.clone();
    dots.title = "...".into();
    let planned = plan_files(&dots, None, &template("%artist%/%album%/%tracknum%")).unwrap();
    assert_eq!(planned.files[0].path, "Queens of the Stone Age/01.flac", "a folder of dots only is dropped");

    // The default layout: the record's folder, else `<artist> - <title>`; the paths below it as published.
    let mut justice = release.clone();
    justice.folder = "...And Justice for All".into();
    let planned = plan_files(&justice, None, &Options::default()).unwrap();
    assert_eq!(planned.folder, "\u{ff0e}..And Justice for All");
    assert_eq!(planned.files[0].path, "\u{ff0e}..And Justice for All/01.flac");
    let mut no_folder = release.clone();
    (no_folder.folder, no_folder.artist) = (String::new(), ".38 Special".into());
    let planned = plan_files(&no_folder, None, &Options::default()).unwrap();
    assert_eq!(planned.folder, "\u{ff0e}38 Special - ...Like Clockwork");

    // A ZIP: `<folder>.zip`.
    let planned = plan_files(&justice, None, &Options { zip: true, ..Options::default() }).unwrap();
    assert_eq!(planned.folder, "\u{ff0e}..And Justice for All.zip");

    // `--layout image`: `<artist> - <title>.flac` and its cue.
    let mut band = release.clone();
    (band.folder, band.artist) = ("Album".into(), ".38 Special".into());
    let planned = plan_files(&band, None, &Options { layout: Layout::Image, ..Options::default() }).unwrap();
    let paths: Vec<&str> = planned.files.iter().map(|f| f.path.as_str()).collect();
    assert!(paths.contains(&"Album/\u{ff0e}38 Special - ...Like Clockwork.flac"), "{paths:?}");
    assert!(paths.contains(&"Album/\u{ff0e}38 Special - ...Like Clockwork.cue"), "{paths:?}");

    // Written so.
    let out = tempfile::tempdir().unwrap();
    let analyzer = Analyzer::new(AudioConfig::default());
    let opts = Options { threads: 1, ..Options::default() };
    let r = rebuild(&analyzer, &justice, None, &mem, &MemBlobStore::new(), out.path(), &opts).unwrap();
    assert_eq!(r.path, out.path().join("\u{ff0e}..And Justice for All"));
    assert!(r.path.join("01.flac").is_file());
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

/// Plain files, where a placing at `01.flac` waits (up to 10 s) until two are on their way: two downloads placing one
/// path at the same moment.
#[derive(Default)]
struct Together {
    arrived: Mutex<usize>,
    all: Condvar,
}

impl Together {
    fn meet(&self, to: &Path) {
        if to.file_name() != Some("01.flac".as_ref()) {
            return;
        }
        let mut n = self.arrived.lock().unwrap();
        *n += 1;
        self.all.notify_all();
        let _ = self.all.wait_timeout_while(n, Duration::from_secs(10), |n| *n < 2).unwrap();
    }
}

impl Backend for Together {
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>> {
        Std.list(dir)
    }
    fn metadata(&self, at: &Path) -> io::Result<Metadata> {
        Std.metadata(at)
    }
    fn symlink_metadata(&self, at: &Path) -> io::Result<Metadata> {
        Std.symlink_metadata(at)
    }
    fn open(&self, at: &Path) -> io::Result<File> {
        Std.open(at)
    }
    fn open_rw(&self, at: &Path) -> io::Result<File> {
        Std.open_rw(at)
    }
    fn create_new(&self, at: &Path) -> io::Result<File> {
        Std.create_new(at)
    }
    fn create_dir(&self, at: &Path) -> io::Result<()> {
        Std.create_dir(at)
    }
    fn create_private_dir(&self, at: &Path) -> io::Result<()> {
        Std.create_private_dir(at)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.meet(to);
        Std.rename(from, to)
    }
    fn rename_new(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.meet(to);
        Std.rename_new(from, to)
    }
    fn remove_file(&self, at: &Path) -> io::Result<()> {
        Std.remove_file(at)
    }
    fn remove_dir(&self, at: &Path) -> io::Result<()> {
        Std.remove_dir(at)
    }
    fn remove_dir_all(&self, at: &Path) -> io::Result<()> {
        Std.remove_dir_all(at)
    }
    fn copy_permissions(&self, from: &Path, to: &Path) -> io::Result<()> {
        Std.copy_permissions(from, to)
    }
    fn free_space(&self, at: &Path) -> io::Result<u64> {
        Std.free_space(at)
    }
    fn canonical(&self, at: &Path) -> io::Result<PathBuf> {
        Std.canonical(at)
    }
    fn watchable(&self, at: &Path) -> bool {
        Std.watchable(at)
    }
    fn local_path(&self, at: &Path) -> Option<PathBuf> {
        Std.local_path(at)
    }
}

// DATA-4.
/// With replace off, two downloads that place one path at the same moment (two versions of one album under one name
/// template) do not overwrite each other: one places its file, the other finds the name taken and fails.
#[test]
fn two_downloads_placing_one_path_at_once_do_not_overwrite() {
    let out = tempfile::tempdir().unwrap();
    let root = out.path().to_path_buf();
    szn_sys::vfs::mount(root.clone(), Arc::new(Together::default()));
    // One album, two versions: the same paths, other audio.
    let versions: Vec<(Release, Mem)> = [3, 4]
        .into_iter()
        .map(|sectors| {
            let mut mem = Mem(HashMap::new());
            let tracks = vec![track(&mut mem, 1, sectors, Some("01.flac"), "One")];
            (cd_release("Artist", "Album", tracks, DiscLayout::Tracks), mem)
        })
        .collect();
    let opts = Options { threads: 1, ..Options::default() };
    let results: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = versions
            .iter()
            .map(|(release, mem)| {
                let (root, opts) = (&root, &opts);
                s.spawn(move || {
                    let analyzer = Analyzer::new(AudioConfig::default());
                    rebuild(&analyzer, release, None, mem, &MemBlobStore::new(), root, opts)
                })
            })
            .collect();
        runs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    szn_sys::vfs::unmount(&root);
    let done: Vec<usize> = (0..2).filter(|&i| results[i].is_ok()).collect();
    eprintln!("{:?}", results.iter().map(|r| r.as_ref().map(|r| &r.written)).collect::<Vec<_>>());
    assert_eq!(done.len(), 1, "one download places 01.flac, the other is refused");
    let Err(refused) = &results[1 - done[0]] else { unreachable!() };
    assert!(refused.to_string().contains("exist with other bytes"), "{refused}");
    // The file is the one placed: written again, it is unchanged.
    let (release, mem) = &versions[done[0]];
    let analyzer = Analyzer::new(AudioConfig::default());
    let again = rebuild(&analyzer, release, None, mem, &MemBlobStore::new(), &root, &opts).unwrap();
    assert_eq!((again.written.len(), &again.unchanged), (0, &vec!["Artist - Album/01.flac".to_string()]));
    let left: Vec<_> =
        std::fs::read_dir(root.join("Artist - Album")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["01.flac"], "nothing else left");
}
