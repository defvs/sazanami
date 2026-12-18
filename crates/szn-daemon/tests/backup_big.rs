//! The big case of a backup (SPEC §10, Backups): a node with 2,000 releases of its own (a log, a cue and a tags
//! snapshot each), 500 follows and 3 groups. Prints the file's size with and without the small blobs, and the save,
//! open and restore times; then the same with a 256 px thumbnail per release. Synthetic data, in process. Runs only
//! when asked:
//!
//!     cargo test --release -p szn-daemon --test backup_big -- --ignored --nocapture

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use szn_daemon::backup::{self, restore};
use szn_daemon::config::Config;
use szn_daemon::state::{Node, Paths, RootSource};
use szn_model::conformance::test_release;
use szn_model::{BlobStore, EntryBody, FileRole, PcmId, SecretKey};

const RELEASES: u64 = 2_000;
const FOLLOWS: usize = 500;
const GROUPS: usize = 3;
/// About a 256 px JPEG thumbnail (SPEC §5: the `thumb` file), which does not compress.
const THUMB: usize = 20_000;

fn node(dir: &Path, root: &SecretKey) -> Arc<Node> {
    let paths = Paths::new(dir.join("data"));
    szn_daemon::state::init(&paths, RootSource::Existing(SecretKey::from_seed(&root.seed())), None).unwrap();
    let config = dir.join("data").join("config.toml");
    let downloads = toml::Value::String(dir.join("downloads").display().to_string());
    std::fs::write(&config, format!("download_dir = {downloads}\nupload_slots = 4\n")).unwrap();
    Node::open(paths, Config::load(&config).unwrap(), config).unwrap()
}

/// Text that compresses about as a ripping log does: fixed lines with numbers and checksums that differ.
fn log_text(i: u64, rng: &mut u64) -> Vec<u8> {
    let mut next = || {
        *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *rng >> 32
    };
    let mut s = format!("Exact Audio Copy V1.6 from 23. October 2020\n\nEAC extraction logfile from {i}\n\n");
    s.push_str("Used drive  : HL-DT-STBD-RE  WH16NS40   Adapter: 1  ID: 0\n\nRead mode               : Secure\n");
    for t in 1..=12 {
        s.push_str(&format!(
            "\nTrack {t:2}\n\n     Filename C:\\Rips\\{i}\\{t:02}.wav\n\n     Peak level 98.{} %\n     Extraction speed \
             {}.{} X\n     Track quality 100.0 %\n     Test CRC {:08X}\n     Copy CRC {:08X}\n     Accurately ripped \
             (confidence {})  [{:08X}]  (AR v2)\n     Copy OK\n",
            next() % 10,
            next() % 40,
            next() % 10,
            next(),
            next(),
            next() % 200,
            next()
        ));
    }
    s.into_bytes()
}

fn cue_text(i: u64) -> Vec<u8> {
    let mut s = format!("REM GENRE Ambient\nREM DATE 2004\nPERFORMER \"Artist {i}\"\nTITLE \"Release {i}\"\n");
    s.push_str(&format!("FILE \"Artist {i} - Release {i}.flac\" WAVE\n"));
    for t in 1..=12u64 {
        s.push_str(&format!(
            "  TRACK {t:02} AUDIO\n    TITLE \"Song {i}-{t}\"\n    INDEX 01 {:02}:{:02}:00\n",
            t * 4,
            (t * 17) % 60
        ));
    }
    s.into_bytes()
}

fn tags_text(i: u64) -> Vec<u8> {
    let mut s = String::new();
    for t in 1..=12 {
        s.push_str(&format!(
            "{t:02}.flac\tARTIST=Artist {i}\tALBUM=Release {i}\tTITLE=Song {i}-{t}\tTRACKNUMBER={t}\tDATE=2004\t\
             GENRE=Ambient\tLABEL=Label {}\tCATALOGNUMBER=CAT-{i:05}\n",
            i % 97
        ));
    }
    s.into_bytes()
}

fn noise(n: usize, rng: &mut u64) -> Vec<u8> {
    (0..n)
        .map(|_| {
            *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (*rng >> 56) as u8
        })
        .collect()
}

fn mb(n: usize) -> String {
    format!("{:.1} MB", n as f64 / 1e6)
}

fn run(thumbs: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = SecretKey::generate().unwrap();
    let a = node(&dir.path().join("a"), &root);
    let started = Instant::now();
    let mut rng = 7u64;
    let mut blob_bytes = 0usize;
    for i in 0..RELEASES {
        let mut files = Vec::new();
        let mut blobs =
            vec![(FileRole::Log, log_text(i, &mut rng)), (FileRole::Cue, cue_text(i)), (FileRole::Tags, tags_text(i))];
        if thumbs {
            blobs.push((FileRole::Thumb, noise(THUMB, &mut rng)));
        }
        for (role, bytes) in blobs {
            blob_bytes += bytes.len();
            files.push((role, BlobStore::put(&*a.store, &bytes).unwrap(), bytes.len() as u64));
        }
        let mut pcm = [0u8; 32];
        pcm[..8].copy_from_slice(&(i + 1).to_le_bytes());
        pcm[8] = 0xbb;
        let r = test_release(&format!("Release {i}"), &[PcmId(pcm)], None, &files);
        a.publish(EntryBody::Release(Box::new(r))).unwrap();
    }
    for _ in 0..FOLLOWS {
        a.store.follow(&SecretKey::generate().unwrap().public()).unwrap();
    }
    for g in 0..GROUPS {
        szn_daemon::private_groups::create(&a, &format!("Group {g}"), None).unwrap();
    }
    println!(
        "big backup{}: {RELEASES} releases ({} of small blobs), {FOLLOWS} follows, {GROUPS} groups made in {:.1?}",
        if thumbs { " with thumbnails" } else { "" },
        mb(blob_bytes),
        started.elapsed()
    );

    let t = Instant::now();
    let (full, made) = backup::make(&a, true).unwrap();
    let save = t.elapsed();
    let t = Instant::now();
    let (lean, _) = backup::make(&a, false).unwrap();
    let save_lean = t.elapsed();
    assert!(made.entries.len() as u64 > RELEASES, "{} entries", made.entries.len());
    assert_eq!(made.follows.len(), FOLLOWS);
    assert_eq!(made.groups.len(), GROUPS);
    let max = backup::SYSTEM_BACKUP_MAX as usize;
    println!(
        "  file: {} with the small blobs (saved in {save:.1?}), {} without (in {save_lean:.1?}); Android's 25 MB: {} \
         and {}",
        mb(full.len()),
        mb(lean.len()),
        if full.len() <= max { "fits" } else { "does not fit" },
        if lean.len() <= max { "fits" } else { "does not fit" }
    );

    let file = dir.path().join("big.szbackup");
    backup::write_private(&file, &full).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    let t = Instant::now();
    let opened = restore::open(&bytes, &root).unwrap();
    let open = t.elapsed();
    let b = node(&dir.path().join("b"), &root);
    let t = Instant::now();
    let o = restore::RestoreOptions { settings: true, folders: true, revoke_old: false };
    let report = restore::restore_offline(&b, &opened, &root, &o).unwrap();
    let restore = t.elapsed();
    println!("  opened and checked in {open:.1?}; restored into a new node in {restore:.1?}");
    assert_eq!(report["follows"]["added"], FOLLOWS);
    assert_eq!((report["entries"]["invalid"].as_u64(), report["entries"]["refused"].as_u64()), (Some(0), Some(0)));
    assert_eq!(report["groups"].as_array().unwrap().len(), GROUPS);
    assert_eq!(b.store.follows().unwrap().len(), FOLLOWS);
}

#[test]
#[ignore = "a minute or two in a release build: cargo test --release -p szn-daemon --test backup_big -- --ignored \
            --nocapture"]
fn big_backup() {
    run(false);
    run(true);
}
