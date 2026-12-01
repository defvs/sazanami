//! Where the frames of a FLAC file are, so that pieces can pass original frames through (SPEC §9) and decoding can
//! start at any frame.

use std::io::{BufReader, SeekFrom};
use std::sync::{Arc, Mutex};

use szn_model::{FileRef, Result};

use crate::decode::flac::demux_frames;
use crate::flacmeta::{self, Keep, StreamInfo};
use crate::source::{self, ReadSeek};

/// The frames of a FLAC file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameIndex {
    /// The file's STREAMINFO.
    pub streaminfo: StreamInfo,
    /// The first sample and byte offset of each frame, then the sample count and the end of the last frame (the
    /// file's length).
    pub marks: Vec<(u64, u64)>,
}

impl FrameIndex {
    /// Indexes a FLAC stream of `len` bytes read from its start. `None` when its frames cannot be cut out exactly:
    /// bytes symphonia could not frame (the frames do not add up to the rest of the file), or sample numbers that do
    /// not follow each other from 0.
    pub fn build(r: &mut dyn ReadSeek, len: u64) -> Result<Option<Self>> {
        r.seek(SeekFrom::Start(0))?;
        let mut br = BufReader::with_capacity(256 * 1024, r);
        let meta = flacmeta::read_meta(&mut br, Keep::StreamInfo)?;
        let mut si = meta.streaminfo;
        let streaminfo = si;
        si.md5 = [0; 16];
        let mut marks = Vec::new();
        let mut off = meta.audio_offset;
        let mut next = 0u64;
        let mut ok = true;
        demux_frames(&si, &mut br, |ts, dur, n| {
            if ts != next || dur == 0 {
                ok = false;
                return Ok(false);
            }
            marks.push((ts, off));
            off += n as u64;
            next = ts + dur;
            Ok(true)
        })?;
        if !ok || off != len || (streaminfo.total_samples != 0 && next != streaminfo.total_samples) {
            return Ok(None);
        }
        marks.push((next, off));
        Ok(Some(Self { streaminfo, marks }))
    }

    /// Samples per channel in the file.
    pub fn total(&self) -> u64 {
        self.marks.last().map_or(0, |m| m.0)
    }

    /// The frames that cover samples `[a, b)`: indexes `i..j` into `marks`, so that `marks[i].0 ≤ a` and
    /// `marks[j].0 ≥ b`. `None` if the range is empty or past the end.
    pub fn covering(&self, a: u64, b: u64) -> Option<(usize, usize)> {
        if a >= b || b > self.total() {
            return None;
        }
        let i = self.marks.partition_point(|m| m.0 <= a) - 1;
        let j = self.marks.partition_point(|m| m.0 < b);
        Some((i, j))
    }

    /// The bytes of frames `i..j`.
    pub fn read_frames(&self, r: &mut dyn ReadSeek, i: usize, j: usize) -> Result<Vec<u8>> {
        let (a, b) = (self.marks[i].1, self.marks[j].1);
        r.seek(SeekFrom::Start(a))?;
        let mut buf = vec![0u8; (b - a) as usize];
        r.read_exact(&mut buf)?;
        Ok(buf)
    }
}

/// The file, its length, and the length and modification time of the file on disk.
type Key = (FileRef, u64, u64, Option<std::time::SystemTime>);

/// Recently built indexes, most recent last.
pub struct IndexCache {
    entries: Mutex<Vec<(Key, Option<Arc<FrameIndex>>)>>,
    cap: usize,
}

impl IndexCache {
    /// A cache of at most `cap` indexes.
    pub fn new(cap: usize) -> Self {
        Self { entries: Mutex::new(Vec::new()), cap: cap.max(1) }
    }

    /// The index of a FLAC file opened as `r` (`len` bytes), built on first use; `None` if its frames cannot be cut
    /// out (see [`FrameIndex::build`]).
    pub fn get(&self, file: &FileRef, r: &mut dyn ReadSeek, len: u64) -> Result<Option<Arc<FrameIndex>>> {
        let (flen, mtime) = source::stamp(file)?;
        let key = (file.clone(), len, flen, mtime);
        {
            let mut e = self.entries.lock().unwrap();
            if let Some(i) = e.iter().position(|(k, _)| *k == key) {
                let hit = e.remove(i);
                let idx = hit.1.clone();
                e.push(hit);
                return Ok(idx);
            }
        }
        let built = FrameIndex::build(r, len)?.map(Arc::new);
        let mut e = self.entries.lock().unwrap();
        e.retain(|(k, _)| k.0 != *file);
        e.push((key, built.clone()));
        if e.len() > self.cap {
            let extra = e.len() - self.cap;
            e.drain(..extra);
        }
        Ok(built)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::{BLOCK, encode_stream};
    use szn_model::PcmFormat;

    #[test]
    fn index_of_encoded_stream() {
        let format = PcmFormat { rate: 44100, bits: 16, channels: 2 };
        let n = 3 * BLOCK + 100;
        let s: Vec<i32> = (0..n * 2).map(|i| ((i * 37) % 2000) as i32 - 1000).collect();
        let flac = encode_stream(format, &s).unwrap();
        let mut c = std::io::Cursor::new(flac.clone());
        let idx = FrameIndex::build(&mut c, flac.len() as u64).unwrap().unwrap();
        assert_eq!(idx.marks.len(), 5);
        assert_eq!(idx.total(), n as u64);
        assert_eq!(idx.marks[0], (0, 42));
        assert_eq!(idx.marks[4].1, flac.len() as u64);
        assert_eq!(idx.covering(0, 1), Some((0, 1)));
        assert_eq!(idx.covering(4095, 4097), Some((0, 2)));
        assert_eq!(idx.covering(4096, 8192), Some((1, 2)));
        assert_eq!(idx.covering(12288, n as u64), Some((3, 4)));
        assert_eq!(idx.covering(0, n as u64 + 1), None);
        // Garbage after the frames: no index.
        let mut more = flac.clone();
        more.extend_from_slice(b"TAG garbage that is not a frame");
        let mut c = std::io::Cursor::new(more.clone());
        assert_eq!(FrameIndex::build(&mut c, more.len() as u64).unwrap_or(None), None);
    }
}
