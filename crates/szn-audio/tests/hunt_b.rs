//! Bug hunt, data area, reviewer B (audio readers, tag writing, ZIP rewriting). Each test shows one finding and
//! fails until it is fixed; all are ignored so that the suite stays green:
//!
//! `cargo test -p szn-audio --test hunt_b -- --ignored --test-threads=1`
//!
//! The memory tests read the process's peak RSS (VmHWM), reset first through `/proc/self/clear_refs`: run them one
//! at a time (`--test-threads=1`). Linux only.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::io::Write;
use std::path::{Path, PathBuf};

use szn_audio::analyzer::read_tags;
use szn_audio::tagwrite::{self, Written};
use szn_audio::{Analyzer, AudioConfig};
use szn_model::{AudioAnalyzer, FileRef};

const MIB: u64 = 1 << 20;

/// A chunk of a RIFF (little-endian sizes) or IFF (big-endian) file, padded to an even length.
fn chunk(id: &[u8; 4], data: &[u8], little: bool) -> Vec<u8> {
    let n = data.len() as u32;
    let mut out = id.to_vec();
    out.extend(if little { n.to_le_bytes() } else { n.to_be_bytes() });
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// PCM, 2 channels, 44100 Hz, 16 bits.
fn fmt_chunk() -> Vec<u8> {
    chunk(b"fmt ", &[1, 0, 2, 0, 0x44, 0xAC, 0, 0, 0x10, 0xB1, 2, 0, 4, 0, 16, 0], true)
}

/// Some 16-bit stereo frames that are not silence.
fn pcm(frames: usize) -> Vec<u8> {
    (0..frames * 2).flat_map(|i| (((i * 7919) % 20000) as i16 - 10000).to_le_bytes()).collect()
}

/// A RIFF WAV file of these chunks after `fmt `.
fn wav(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut body = b"WAVE".to_vec();
    body.extend(fmt_chunk());
    for c in chunks {
        body.extend_from_slice(c);
    }
    let mut out = b"RIFF".to_vec();
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

/// A `LIST` `INFO` chunk with these items, each as given (NUL-terminated).
fn info(items: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut body = b"INFO".to_vec();
    for (id, v) in items {
        let mut z = v.to_vec();
        z.push(0);
        body.extend(chunk(id, &z, true));
    }
    chunk(b"LIST", &body, true)
}

fn put(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// The comments the review shows for a file, with one comment added.
fn with_added(a: &Analyzer, src: &Path, comment: &[u8]) -> Vec<Vec<u8>> {
    let mut c = read_tags(a, &FileRef::Path(src.to_path_buf())).unwrap().file.comments;
    c.push(comment.to_vec());
    c
}

/// Resets the process's peak RSS to its current RSS and answers that RSS, in bytes.
fn reset_peak() -> u64 {
    std::fs::write("/proc/self/clear_refs", "5").expect("reset VmHWM (Linux only)");
    status_kib("VmRSS") * 1024
}

/// The process's peak RSS since the last reset, in bytes.
fn peak() -> u64 {
    status_kib("VmHWM") * 1024
}

fn status_kib(field: &str) -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = s.lines().find(|l| l.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// An ID3v2.4 tag holding one PRIV frame stored compressed (with its data length indicator), whose data inflates
/// to `inflated` bytes; the compressed bytes are made in a stream.
fn id3_with_compressed_priv(inflated: u64) -> Vec<u8> {
    let synchsafe = |n: u64| -> [u8; 4] {
        assert!(n < 1 << 28);
        [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]
    };
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(b"hunt\0").unwrap();
    let zeros = vec![0u8; MIB as usize];
    let mut left = inflated - 5;
    while left > 0 {
        let n = left.min(MIB);
        z.write_all(&zeros[..n as usize]).unwrap();
        left -= n;
    }
    let packed = z.finish().unwrap();
    let mut frame = b"PRIV".to_vec();
    frame.extend(synchsafe(4 + packed.len() as u64));
    // Format flags: compression (0x08) and data length indicator (0x01).
    frame.extend([0x00, 0x09]);
    frame.extend(synchsafe(inflated));
    frame.extend(&packed);
    let mut tag = b"ID3\x04\x00\x00".to_vec();
    tag.extend(synchsafe(frame.len() as u64));
    tag.extend(frame);
    tag
}

/// DATA-2: a RIFF INFO item whose text is not UTF-8 (the Windows code page, as many Windows taggers write it) is
/// dropped from the file when any tag of the file is fixed. lofty skips such an item on reading (ParsingMode::
/// BestAttempt) and writes the INFO list anew from what it read; the read-back check cannot see the loss, since the
/// review never showed the item either.
#[test]
#[ignore = "hunt: DATA-2"]
fn b1_wav_info_item_not_utf8_is_lost_when_another_tag_is_written() {
    let a = Analyzer::new(AudioConfig::default());
    let dir = tempfile::tempdir().unwrap();
    // IART "Björk" in Windows-1252; INAM plain ASCII.
    let src = put(
        dir.path(),
        "t.wav",
        &wav(&[info(&[(b"INAM", b"Joga"), (b"IART", b"Bj\xF6rk")]), chunk(b"data", &pcm(4410), true)]),
    );
    let shown = read_tags(&a, &FileRef::Path(src.clone())).unwrap().file.comments;
    eprintln!("the review shows: {:?}", shown.iter().map(|c| String::from_utf8_lossy(c)).collect::<Vec<_>>());
    let dst = dir.path().join("t.fixed.wav");
    let new = with_added(&a, &src, b"GENRE=Pop");
    assert_eq!(tagwrite::write(&a, &src, &dst, &new).unwrap(), Written::Copy);
    let out = std::fs::read(&dst).unwrap();
    assert!(contains(&out, b"Bj\xF6rk"), "the IART item (Windows-1252 \"Bj\\xF6rk\") is gone from the rewritten WAV");
}

/// DATA-5: a compressed ID3v2 frame in a WAV (or AIFF, or before WavPack/APE/TAK/TTA audio) is inflated without
/// bound when its tags are read: here a 128 KiB file takes the reader past 128 MiB; a file of a few MiB takes the
/// node down. lofty reads every frame with `read_to_end` on a zlib decoder; `id3keep::frame` does the same.
#[test]
#[ignore = "hunt: DATA-5"]
fn b2_compressed_id3_frame_inflates_without_bound() {
    let a = Analyzer::new(AudioConfig::default());
    let dir = tempfile::tempdir().unwrap();
    let tag = id3_with_compressed_priv(128 * MIB);
    let src = put(dir.path(), "bomb.wav", &wav(&[chunk(b"data", &pcm(4410), true), chunk(b"ID3 ", &tag, true)]));
    let size = std::fs::metadata(&src).unwrap().len();
    let base = reset_peak();
    let probed = a.probe(&FileRef::Path(src.clone()));
    let grew = peak().saturating_sub(base);
    eprintln!("file {size} bytes; probe ok: {}; peak RSS grew by {} MiB", probed.is_ok(), grew / MIB);
    assert!(grew < 32 * MIB, "reading the tags of a {size}-byte WAV took {} MiB more memory", grew / MIB);
}

/// DATA-26: writing the tags of a WAV, AIFF or MP4 file holds the whole file in memory (lofty's writers read the
/// file into a Vec and splice it), so memory grows with the file: a 24-bit/96 kHz disc image of 2 GB needs 2 GB or
/// more. Here a 96 MiB WAV with a RIFF INFO title.
#[test]
#[ignore = "hunt: DATA-26"]
fn b3_writing_wav_tags_holds_the_whole_file_in_memory() {
    let a = Analyzer::new(AudioConfig::default());
    let dir = tempfile::tempdir().unwrap();
    let frames = (96 * MIB / 4) as usize;
    let src = put(dir.path(), "big.wav", &wav(&[info(&[(b"INAM", b"Old")]), chunk(b"data", &pcm(frames), true)]));
    let size = std::fs::metadata(&src).unwrap().len();
    let mut new: Vec<Vec<u8>> = read_tags(&a, &FileRef::Path(src.clone())).unwrap().file.comments;
    new.retain(|c| !c.starts_with(b"TITLE="));
    new.push(b"TITLE=New".to_vec());
    let dst = dir.path().join("big.fixed.wav");
    let base = reset_peak();
    let written = tagwrite::write(&a, &src, &dst, &new).unwrap();
    let grew = peak().saturating_sub(base);
    eprintln!("{written:?}; file {} MiB; peak RSS grew by {} MiB", size / MIB, grew / MIB);
    assert!(grew < 32 * MIB, "writing one tag of a {} MiB WAV took {} MiB more memory", size / MIB, grew / MIB);
}

/// An ID3v2.4 tag of UTF-8 text frames, in this order.
fn id3_text(frames: &[(&[u8; 4], &str)]) -> Vec<u8> {
    let synchsafe = |n: usize| [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F];
    let mut body = Vec::new();
    for (id, text) in frames {
        body.extend_from_slice(*id);
        body.extend(synchsafe(1 + text.len()));
        body.extend([0, 0, 3]);
        body.extend(text.as_bytes());
    }
    let mut tag = b"ID3\x04\x00\x00".to_vec();
    tag.extend(synchsafe(body.len()));
    tag.extend(body);
    tag
}

/// DATA-17: a fixed WAV (likewise AIFF and MP4: lofty puts a frame or atom written anew last) does not read back
/// in the order of the comments the record asked for, so `tagfix::needs_write`, which compares the lists exactly,
/// takes a file an earlier signing already wrote for one changed since the import: a signing that failed after its
/// renames (a later rename, the blob check, publishing) cannot be done again ("its tags changed since the import;
/// import it again"), though SPEC §12 says such a file "is only checked".
#[test]
#[ignore = "hunt: DATA-17"]
fn b5_fixed_wav_reads_back_in_another_order_than_asked() {
    let a = Analyzer::new(AudioConfig::default());
    let dir = tempfile::tempdir().unwrap();
    let tag = id3_text(&[(b"TIT2", "Song"), (b"TPE1", "Old"), (b"TALB", "Album")]);
    let src = put(dir.path(), "t.wav", &wav(&[chunk(b"data", &pcm(4410), true), chunk(b"ID3 ", &tag, true)]));
    let old = read_tags(&a, &FileRef::Path(src.clone())).unwrap().file.comments;
    // What the review plans for the file (szn_rip::tagedit::plan): the same `comments::replace`.
    let want = szn_audio::comments::replace(&old, &[("ARTIST".into(), vec![b"New".to_vec()])]);
    let dst = dir.path().join("t.fixed.wav");
    assert_eq!(tagwrite::write(&a, &src, &dst, &want).unwrap(), Written::Copy);
    let now = read_tags(&a, &FileRef::Path(dst)).unwrap().file.comments;
    let show = |l: &[Vec<u8>]| l.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>();
    assert_eq!(show(&now), show(&want), "the rewritten file's tags (left) are not the list asked for (right)");
}

/// An AIFF file (2 channels, 44100 Hz, 16 bits) of these chunks after `COMM` and before `SSND`.
fn aiff(chunks: &[Vec<u8>], frames: u32) -> Vec<u8> {
    let mut comm = vec![0, 2];
    comm.extend(frames.to_be_bytes());
    comm.extend([0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
    let mut ssnd = vec![0u8; 8];
    ssnd.extend((0..frames * 2).flat_map(|i| (((i * 7919) % 20000) as i16 - 10000).to_be_bytes()));
    let mut body = b"AIFF".to_vec();
    body.extend(chunk(b"COMM", &comm, false));
    for c in chunks {
        body.extend_from_slice(c);
    }
    body.extend(chunk(b"SSND", &ssnd, false));
    let mut out = b"FORM".to_vec();
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
    out
}

/// DATA-10: an AIFF file whose NAME, AUTH, ANNO or `(c) ` chunk is not UTF-8 (Mac Roman, as classic Mac software
/// wrote it) cannot be read at all: lofty fails the whole file on that chunk, so the scan, the import and the
/// review all fail on a file whose audio is fine.
#[test]
#[ignore = "hunt: DATA-10"]
fn b4_aiff_text_chunk_not_utf8_makes_the_file_unreadable() {
    let a = Analyzer::new(AudioConfig::default());
    let dir = tempfile::tempdir().unwrap();
    // NAME "Café" in Mac Roman (é = 0x8E).
    let src = put(dir.path(), "t.aiff", &aiff(&[chunk(b"NAME", b"Caf\x8E", false)], 4410));
    let probed = a.probe(&FileRef::Path(src));
    assert!(probed.is_ok(), "an AIFF with a Mac Roman NAME chunk: {:?}", probed.err());
}
