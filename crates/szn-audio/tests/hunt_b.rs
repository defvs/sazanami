//! Bug hunt, data area, reviewer B (audio readers, tag writing, ZIP rewriting). Each test shows one finding, and
//! that it is fixed:
//!
//! `cargo test -p szn-audio --test hunt_b -- --test-threads=1`
//!
//! The memory tests read the process's peak RSS (VmHWM), reset first through `/proc/self/clear_refs`: run them one
//! at a time (`--test-threads=1`). They run on Linux only.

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
#[cfg(target_os = "linux")]
fn reset_peak() -> u64 {
    std::fs::write("/proc/self/clear_refs", "5").expect("reset VmHWM (Linux only)");
    status_kib("VmRSS") * 1024
}

/// The process's peak RSS since the last reset, in bytes.
#[cfg(target_os = "linux")]
fn peak() -> u64 {
    status_kib("VmHWM") * 1024
}

#[cfg(target_os = "linux")]
fn status_kib(field: &str) -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = s.lines().find(|l| l.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// An ID3v2.4 tag holding one PRIV frame stored compressed (with its data length indicator), whose data inflates
/// to `inflated` bytes; the compressed bytes are made in a stream.
#[cfg(target_os = "linux")]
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

/// DATA-2: a RIFF INFO item whose text is not UTF-8 (the Windows code page, as many Windows taggers write it) was
/// dropped from the file when any tag of the file was fixed: lofty skipped such an item on reading and wrote the
/// INFO list anew from what it read, and the read-back check could not see the loss, since the review never showed
/// the item either. The INFO items of the names not edited now keep their bytes.
#[test]
fn b1_wav_info_item_not_utf8_is_kept_when_another_tag_is_written() {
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
    let back = read_tags(&a, &FileRef::Path(dst)).unwrap().file.comments;
    assert!(back.contains(&b"GENRE=Pop".to_vec()), "{back:?}");
}

/// DATA-5: a compressed ID3v2 frame in a WAV (or AIFF, or before WavPack/APE/TAK/TTA audio) was inflated without
/// bound when its tags were read: a 128 KiB file took the reader past 128 MiB; a file of a few MiB took the node
/// down. lofty reads every frame with `read_to_end` on a zlib decoder; `id3keep::frame` did the same. A tag whose
/// frames inflate past a bound is now not read.
#[cfg(target_os = "linux")]
#[test]
fn b2_compressed_id3_frame_inflates_within_a_bound() {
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

/// DATA-26: writing the tags of a WAV, AIFF or MP4 file held the whole file in memory (lofty's writers read the
/// file into a Vec and splice it), so memory grew with the file: a 24-bit/96 kHz disc image of 2 GB needed 2 GB or
/// more. WAV and AIFF files are now copied through in one pass (MP4 files still go through lofty). Here a 96 MiB WAV
/// with a RIFF INFO title.
#[cfg(target_os = "linux")]
#[test]
fn b3_writing_wav_tags_does_not_hold_the_file_in_memory() {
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
/// in the order of the comments the record asked for, so `tagfix::needs_write`, which compared the lists exactly,
/// took a file an earlier signing already wrote for one changed since the import: a signing that failed after its
/// renames (a later rename, the blob check, publishing) could not be done again ("its tags changed since the import;
/// import it again"), though SPEC §12 says such a file "is only checked". It now compares the values of each name
/// (`comments::same_values`), which a fixed file reads back with.
#[test]
fn b5_fixed_wav_reads_back_with_the_values_asked() {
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
    assert!(
        szn_audio::comments::same_values(&now, &want),
        "the rewritten file's tags {:?} are not the values asked for {:?}",
        show(&now),
        show(&want)
    );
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
/// wrote it) could not be read at all: lofty failed the whole file on that chunk, so the scan, the import and the
/// review all failed on a file whose audio is fine. Such a chunk is now left out of the tags read.
#[test]
fn b4_aiff_text_chunk_not_utf8_is_read_past() {
    let a = Analyzer::new(AudioConfig::default());
    let dir = tempfile::tempdir().unwrap();
    // NAME "Café" in Mac Roman (é = 0x8E).
    let src = put(dir.path(), "t.aiff", &aiff(&[chunk(b"NAME", b"Caf\x8E", false)], 4410));
    let probed = a.probe(&FileRef::Path(src.clone()));
    assert!(probed.is_ok(), "an AIFF with a Mac Roman NAME chunk: {:?}", probed.err());
    // A tag fix keeps the chunk as it is.
    let dst = dir.path().join("t.fixed.aiff");
    assert_eq!(tagwrite::write(&a, &src, &dst, &with_added(&a, &src, b"ARTIST=Someone")).unwrap(), Written::Copy);
    assert!(contains(&std::fs::read(&dst).unwrap(), b"NAME\0\0\0\x04Caf\x8E"));
}

/// An ID3v2.4 tag of these frames, each with its content as stored.
fn id3_raw(frames: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let synchsafe = |n: usize| [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F];
    let mut body = Vec::new();
    for (id, content) in frames {
        body.extend_from_slice(*id);
        body.extend(synchsafe(content.len()));
        body.extend([0, 0]);
        body.extend(content);
    }
    let mut tag = b"ID3\x04\x00\x00".to_vec();
    tag.extend(synchsafe(body.len()));
    tag.extend(body);
    tag
}

/// The contents of the frames `id` of the first ID3v2.4 tag in a file (as written: frames stored plain).
fn id3_frames_in(file: &[u8], id: &[u8; 4]) -> Vec<Vec<u8>> {
    let synchsafe = |b: &[u8]| b.iter().fold(0usize, |n, &x| (n << 7) | usize::from(x & 0x7F));
    let start = file.windows(4).position(|w| w == b"ID3\x04").expect("an ID3v2.4 tag");
    let tag = &file[start..];
    let body = &tag[10..10 + synchsafe(&tag[6..10])];
    let (mut pos, mut out) = (0, Vec::new());
    while pos + 10 <= body.len() && body[pos] != 0 {
        let size = synchsafe(&body[pos + 4..pos + 8]);
        if &body[pos..pos + 4] == id {
            out.push(body[pos + 10..pos + 10 + size].to_vec());
        }
        pos += 10 + size;
    }
    out
}

/// The comments of a file with the values of one name replaced.
fn with_set(a: &Analyzer, src: &Path, name: &str, values: &[&str]) -> Vec<Vec<u8>> {
    let old = read_tags(a, &FileRef::Path(src.to_path_buf())).unwrap().file.comments;
    let set = [(name.to_owned(), values.iter().map(|v| v.as_bytes().to_vec()).collect())];
    szn_audio::comments::replace(&old, &set)
}

/// A one-second ALAC file made by ffmpeg with these tags, or `None` without ffmpeg.
fn alac(dir: &Path, meta: &[&str]) -> Option<PathBuf> {
    let out = dir.join("t.m4a");
    let mut args = vec!["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=1:sample_rate=44100"];
    args.extend(["-ac", "2", "-sample_fmt", "s16p", "-c:a", "alac"]);
    for m in meta {
        args.extend(["-metadata", m]);
    }
    args.push(out.to_str()?);
    match std::process::Command::new("ffmpeg").args(&args).status() {
        Ok(s) if s.success() => Some(out),
        _ => {
            eprintln!("ffmpeg is missing: the MP4 part is skipped");
            None
        }
    }
}

/// DATA-41: an edit the review takes but the file's format cannot hold (a value for a name held in an ID3v2 link
/// frame; an MP4 TRACKNUMBER that is not a number) fails the whole signing with an error, where the file should only
/// be left as it is and marked not writable, as a file whose ID3v2 tag would lose frames is.
#[test]
fn b6_edit_a_format_cannot_hold_leaves_that_file_as_it_is() {
    let a = Analyzer::new(AudioConfig::default());
    let dir = tempfile::tempdir().unwrap();
    let tag = id3_raw(&[(b"TIT2", b"\x03Song".to_vec()), (b"WOAR", b"https://example.org/old".to_vec())]);
    let src = put(dir.path(), "t.wav", &wav(&[chunk(b"data", &pcm(4410), true), chunk(b"ID3 ", &tag, true)]));
    let dst = dir.path().join("t.fixed.wav");
    let new = with_set(&a, &src, "WOAR", &["https://example.org/new"]);
    assert_eq!(
        tagwrite::write(&a, &src, &dst, &new).map_err(|e| e.to_string()),
        Ok(Written::NotWritable("WOAR is held in an ID3v2 link frame, which is not written.".into()))
    );
    assert!(!dst.exists());
    let Some(m4a) = alac(dir.path(), &["title=Song", "track=3/12"]) else { return };
    let dst = dir.path().join("t.fixed.m4a");
    let new = with_set(&a, &m4a, "TRACKNUMBER", &["A1"]);
    assert_eq!(
        tagwrite::write(&a, &m4a, &dst, &new).map_err(|e| e.to_string()),
        Ok(Written::NotWritable("TRACKNUMBER must be a number in an MP4 file.".into()))
    );
    assert!(!dst.exists());
}

/// DATA-42: a COMMENT edit takes out every COMM frame and writes the new one with the description of the first
/// taken out: in a file tagged by iTunes that is "iTunNORM" (its loudness data), a frame players hide, so the
/// comment the user wrote seems to vanish.
#[test]
fn b7_new_comment_frame_has_no_description() {
    let a = Analyzer::new(AudioConfig::default());
    let dir = tempfile::tempdir().unwrap();
    let comm = |desc: &str, text: &str| [&[3u8][..], b"eng", desc.as_bytes(), &[0], text.as_bytes()].concat();
    let tag = id3_raw(&[
        (b"TIT2", b"\x03Song".to_vec()),
        (b"COMM", comm("iTunNORM", " 00000A2C 00000B1D")),
        (b"COMM", comm("", "Old note")),
    ]);
    let src = put(dir.path(), "t.wav", &wav(&[chunk(b"data", &pcm(4410), true), chunk(b"ID3 ", &tag, true)]));
    let dst = dir.path().join("t.fixed.wav");
    let new = with_set(&a, &src, "COMMENT", &["New note"]);
    assert_eq!(tagwrite::write(&a, &src, &dst, &new).unwrap(), Written::Copy);
    let comms = id3_frames_in(&std::fs::read(&dst).unwrap(), b"COMM");
    assert_eq!(comms.len(), 1, "{comms:?}");
    assert!(comms[0].starts_with(b"\x03eng\0New note"), "the new COMM frame: {:?}", String::from_utf8_lossy(&comms[0]));
}
