//! Reading library files and ZIP members: sequential streams with their `orig` hash, random-access readers, and local
//! paths for ffmpeg.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use szn_model::{FileRef, OrigFile, Result};
use szn_sys::vfs;

use crate::config::AudioConfig;
use crate::unsupported;

/// Size of the chunks a stream is read in.
const CHUNK: usize = 256 * 1024;

/// A reader that can seek, shared across threads (what symphonia and lofty need).
pub trait ReadSeek: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> ReadSeek for T {}

/// A byte range of a file read as a file of its own (a stored ZIP member).
#[derive(Debug)]
pub struct RangeReader {
    file: File,
    start: u64,
    len: u64,
    pos: u64,
}

impl RangeReader {
    /// Bytes `[start, start + len)` of `file`.
    pub fn new(file: File, start: u64, len: u64) -> Self {
        Self { file, start, len, pos: 0 }
    }
}

impl Read for RangeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.pos);
        if left == 0 || buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        self.file.seek(SeekFrom::Start(self.start + self.pos))?;
        let got = self.file.read(&mut buf[..n])?;
        self.pos += got as u64;
        Ok(got)
    }
}

impl Seek for RangeReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        let pos = pos.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.pos = pos;
        Ok(pos)
    }
}

/// A ZIP member found by its raw name.
#[derive(Clone, Debug)]
pub struct Member {
    /// Index in the archive.
    pub index: usize,
    /// Uncompressed size.
    pub size: u64,
    /// Stored without compression.
    pub stored: bool,
    /// Offset of the stored data in the ZIP file.
    pub data_start: u64,
    /// CRC-32 from the central directory.
    pub crc32: u32,
}

fn zip_err(e: zip::result::ZipError) -> szn_model::Error {
    match e {
        zip::result::ZipError::Io(io) => szn_model::Error::Io(io),
        other => crate::enc(format!("ZIP: {other}")),
    }
}

/// Opens a ZIP file and finds the member named `raw_name` (bytes as stored in the central directory).
pub fn find_member(zip: &Path, raw_name: &[u8]) -> Result<(zip::ZipArchive<File>, Member)> {
    let mut archive = zip::ZipArchive::new(vfs::open(zip)?).map_err(zip_err)?;
    for index in 0..archive.len() {
        let f = archive.by_index_raw(index).map_err(zip_err)?;
        if f.name_raw() != raw_name {
            continue;
        }
        if f.encrypted() {
            return Err(unsupported("encrypted ZIP member"));
        }
        let stored = f.compression() == zip::CompressionMethod::Stored;
        let member =
            Member { index, size: f.size(), stored, data_start: f.data_start().unwrap_or(0), crc32: f.crc32() };
        if stored && f.compressed_size() != f.size() {
            return Err(crate::enc("stored ZIP member with different sizes"));
        }
        if !stored && f.compression() != zip::CompressionMethod::Deflated {
            return Err(unsupported(format!("ZIP member compressed with {}", f.compression())));
        }
        drop(f);
        return Ok((archive, member));
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("no member {} in {}", show_raw(raw_name), zip.display()))
        .into())
}

/// A raw member name for messages.
pub fn show_raw(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

/// A file opened for random access.
pub struct Opened {
    /// The bytes of the file or member.
    pub reader: Box<dyn ReadSeek>,
    /// Their length.
    pub len: u64,
    /// `orig` when it was computed while opening (a deflated member unpacked to a temporary file).
    pub orig: Option<OrigFile>,
    /// A local path holding exactly these bytes, when there is one (plain files and unpacked members).
    pub path: Option<PathBuf>,
    _temp: Option<tempfile::TempPath>,
}

/// Opens `file` for random access. A deflated ZIP member is unpacked to a temporary file in `cfg.temp_dir`, which is
/// deleted when the result is dropped.
pub fn open(cfg: &AudioConfig, file: &FileRef) -> Result<Opened> {
    match file {
        FileRef::Path(p) => {
            let f = vfs::open(p)?;
            let len = f.metadata()?.len();
            Ok(Opened { reader: Box::new(f), len, orig: None, path: vfs::local_path(p), _temp: None })
        }
        FileRef::ZipMember { zip, raw_name } => {
            let (_, m) = find_member(zip, raw_name)?;
            if m.stored {
                let f = vfs::open(zip)?;
                let reader = RangeReader::new(f, m.data_start, m.size);
                Ok(Opened { reader: Box::new(reader), len: m.size, orig: None, path: None, _temp: None })
            } else {
                unpack(cfg, file)
            }
        }
    }
}

/// Opens `file` as a local path (for ffmpeg): plain files as they are, ZIP members and files other programs cannot
/// open by path (in a folder granted through Android's document providers) copied to a temporary file.
pub fn open_local(cfg: &AudioConfig, file: &FileRef) -> Result<Opened> {
    match file {
        FileRef::Path(p) if vfs::local_path(p).is_some() => open(cfg, file),
        _ => unpack(cfg, file),
    }
}

/// Unpacks a file to a temporary file, hashing it on the way.
fn unpack(cfg: &AudioConfig, file: &FileRef) -> Result<Opened> {
    let mut tmp = tempfile::Builder::new().prefix("szn-audio-").tempfile_in(&cfg.temp_dir)?;
    let ((), orig) = stream(file, |r| {
        io::copy(r, tmp.as_file_mut())?;
        Ok(())
    })?;
    tmp.as_file_mut().flush()?;
    let path = tmp.into_temp_path();
    // The temporary file is in `cfg.temp_dir`, the node's own folder.
    #[allow(clippy::disallowed_methods)]
    let f = File::open(&path)?;
    Ok(Opened {
        reader: Box::new(f),
        len: orig.size,
        orig: Some(orig),
        path: Some(path.to_path_buf()),
        _temp: Some(path),
    })
}

/// The consumer side of [`stream`]: the file's bytes in order.
pub struct ChannelReader {
    rx: Mutex<Receiver<io::Result<Vec<u8>>>>,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.buf.len() {
            if self.done {
                return Ok(0);
            }
            let next = self.rx.get_mut().map_err(|_| io::Error::other("poisoned stream"))?.recv();
            match next {
                Ok(Ok(chunk)) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                Ok(Err(e)) => {
                    self.done = true;
                    return Err(e);
                }
                Err(_) => self.done = true,
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Reads `file` once from start to end in a separate thread, giving its bytes to `consume` and hashing all of them
/// (also those `consume` does not read) for `orig`. ZIP members are inflated and their CRC-32 checked.
pub fn stream<R>(file: &FileRef, consume: impl FnOnce(&mut ChannelReader) -> Result<R>) -> Result<(R, OrigFile)> {
    let (tx, rx) = sync_channel::<io::Result<Vec<u8>>>(4);
    std::thread::scope(|s| {
        let producer = s.spawn(move || produce(file, tx));
        let mut reader = ChannelReader { rx: Mutex::new(rx), buf: Vec::new(), pos: 0, done: false };
        let consumed = consume(&mut reader);
        drop(reader);
        let produced = producer.join().map_err(|_| io::Error::other("reader thread panicked"))?;
        // The producer's error is the cause of any error the consumer saw.
        let orig = produced?;
        Ok((consumed?, orig))
    })
}

fn produce(file: &FileRef, tx: SyncSender<io::Result<Vec<u8>>>) -> Result<OrigFile> {
    let result = match file {
        FileRef::Path(p) => vfs::open(p).map_err(Into::into).and_then(|f| pump(f, &tx)),
        FileRef::ZipMember { zip, raw_name } => find_member(zip, raw_name).and_then(|(mut archive, m)| {
            let f = archive.by_index(m.index).map_err(zip_err)?;
            pump(f, &tx)
        }),
    };
    if let Err(e) = &result {
        let _ = tx.send(Err(io::Error::other(e.to_string())));
    }
    result
}

fn pump(mut r: impl Read, tx: &SyncSender<io::Result<Vec<u8>>>) -> Result<OrigFile> {
    let mut hasher = blake3::Hasher::new();
    let mut size = 0u64;
    let mut open = true;
    loop {
        let mut chunk = vec![0u8; CHUNK];
        let mut n = 0;
        while n < CHUNK {
            match r.read(&mut chunk[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        if n == 0 {
            break;
        }
        chunk.truncate(n);
        hasher.update(&chunk);
        size += n as u64;
        if open && tx.send(Ok(chunk)).is_err() {
            // The consumer is done; keep hashing.
            open = false;
        }
    }
    Ok(OrigFile { size, blake3: *hasher.finalize().as_bytes() })
}

/// `orig` of a file: its size and the BLAKE3 of its bytes.
pub fn hash_file(file: &FileRef) -> Result<OrigFile> {
    Ok(stream(file, |_| Ok(()))?.1)
}

/// Runs `f` on a reader of the file from its start, reading only what `f` reads (a deflated member is inflated as
/// it is read, not unpacked).
pub fn read_with<R>(file: &FileRef, f: impl FnOnce(&mut dyn Read) -> Result<R>) -> Result<R> {
    match file {
        FileRef::Path(p) => f(&mut io::BufReader::with_capacity(CHUNK, vfs::open(p)?)),
        FileRef::ZipMember { zip, raw_name } => {
            let (mut archive, m) = find_member(zip, raw_name)?;
            let member = archive.by_index(m.index).map_err(zip_err)?;
            f(&mut io::BufReader::with_capacity(CHUNK, member))
        }
    }
}

/// The first `n` bytes of a file (fewer if it is shorter).
pub fn head(file: &FileRef, n: usize) -> Result<Vec<u8>> {
    read_with(file, |r| {
        let mut buf = Vec::with_capacity(n);
        r.take(n as u64).read_to_end(&mut buf)?;
        Ok(buf)
    })
}

/// Opens `file` for random access only if that needs no unpacking (a plain file or a stored ZIP member): the reader
/// and the length. `None` for a deflated member.
pub fn open_seekable(file: &FileRef) -> Result<Option<(Box<dyn ReadSeek>, u64)>> {
    match file {
        FileRef::Path(p) => {
            let f = vfs::open(p)?;
            let len = f.metadata()?.len();
            Ok(Some((Box::new(f), len)))
        }
        FileRef::ZipMember { zip, raw_name } => {
            let (_, m) = find_member(zip, raw_name)?;
            if !m.stored {
                return Ok(None);
            }
            Ok(Some((Box::new(RangeReader::new(vfs::open(zip)?, m.data_start, m.size)), m.size)))
        }
    }
}

/// What tells a file's versions apart for in-memory caches: the length and modification time of the file on disk
/// (the ZIP for a member).
pub fn stamp(file: &FileRef) -> Result<(u64, Option<std::time::SystemTime>)> {
    let path = match file {
        FileRef::Path(p) => p,
        FileRef::ZipMember { zip, .. } => zip,
    };
    let m = vfs::metadata(path)?;
    Ok((m.len(), m.modified().ok()))
}
