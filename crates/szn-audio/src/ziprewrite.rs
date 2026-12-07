//! Rewriting a ZIP with some members replaced and the others copied byte for byte (SPEC §12).
//!
//! Tag fixes are written into audio files that live inside a ZIP. The zip crate addresses members by name and writes
//! names as UTF-8, but the names in the user's archives may be Shift_JIS or CP437 without the UTF-8 flag, and every
//! member the user did not ask to change must stay exactly as it was. So [`rewrite`] works on the records themselves:
//! it reads the end records and the central directory, copies each unchanged member's local record (header, name,
//! extra field, data and data descriptor) as raw bytes, writes a fresh local record for each replaced member, and
//! writes the central directory again with the new offsets. [`check`] reads the result back with the zip crate.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use szn_model::{Error, Result};

use crate::source::show_raw;
use crate::{enc, invalid, unsupported};

const LOCAL_SIG: u32 = 0x0403_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const END_SIG: u32 = 0x0605_4b50;
const END64_SIG: u32 = 0x0606_4b50;
const LOCATOR_SIG: u32 = 0x0706_4b50;

/// Fixed lengths of the records, signatures included.
const LOCAL_LEN: usize = 30;
const CENTRAL_LEN: usize = 46;
const END_LEN: usize = 22;
const END64_LEN: usize = 56;
const LOCATOR_LEN: usize = 20;
/// The part of the ZIP64 end record its size field counts when it has no extensible data.
const END64_BODY: u64 = 44;

/// The extra field record of ZIP64 values.
const ZIP64_ID: u16 = 0x0001;
/// The version needed to extract an entry with ZIP64 values (4.5).
const ZIP64_VERSION: u16 = 45;
const MAX16: u16 = 0xFFFF;
const MAX32: u32 = 0xFFFF_FFFF;

const FLAG_ENCRYPTED: u16 = 1;
const FLAG_DESCRIPTOR: u16 = 1 << 3;
const FLAG_STRONG_ENCRYPTION: u16 = 1 << 6;

const STORED: u16 = 0;
const DEFLATED: u16 = 8;

/// Size of the copy buffers.
const BUF: usize = 256 * 1024;

/// Writes a copy of the ZIP `src` to `dst` in which each member named in `replace` (raw name, as the central
/// directory stores it) holds the bytes of the given file; every other member is copied byte for byte.
///
/// A replaced member keeps its name bytes, flags (but for the data descriptor bit), compression method (stored or
/// deflated), time and extra fields; it gets a new CRC-32 and sizes, and no data descriptor. The central directory
/// keeps its order, its comments and extra fields; the archive keeps its comment and any bytes before the first
/// member. `dst` must not exist; it is complete and synced to disk when this returns, and removed on error.
pub fn rewrite(src: &Path, dst: &Path, replace: &[(Vec<u8>, PathBuf)]) -> Result<()> {
    let mut input = Src::open(src)?;
    let archive = read_archive(&mut input)?;
    let with = resolve(&archive, replace)?;
    let file = OpenOptions::new().write(true).create_new(true).open(dst)?;
    let done = write_copy(&mut input, &archive, &with, file);
    if done.is_err() {
        let _ = fs::remove_file(dst);
    }
    done
}

/// Opens `zip` with the zip crate, reads every member to its end (so every CRC is checked) and checks that each
/// member named in `expect` holds exactly the bytes of the given file.
///
/// The members named in `expect` must each appear once, and their local headers must agree with the central
/// directory. Members the zip crate cannot decode (encrypted, or compressed with a method other than stored or
/// deflated) are read raw, without a CRC check.
pub fn check(zip: &Path, expect: &[(Vec<u8>, PathBuf)]) -> Result<()> {
    for (k, (name, _)) in expect.iter().enumerate() {
        if expect[..k].iter().any(|(n, _)| n == name) {
            return Err(invalid(format!("ZIP member {} is listed twice", show_raw(name))));
        }
    }
    let mut archive = zip::ZipArchive::new(BufReader::new(File::open(zip)?)).map_err(zip_err)?;
    let mut seen = vec![0usize; expect.len()];
    let mut a = vec![0u8; BUF];
    let mut b = vec![0u8; BUF];
    for i in 0..archive.len() {
        let (name, decodable) = {
            let f = archive.by_index_raw(i).map_err(zip_err)?;
            let method = f.compression();
            let decodable = !f.encrypted()
                && (method == zip::CompressionMethod::Stored || method == zip::CompressionMethod::Deflated);
            (f.name_raw().to_vec(), decodable)
        };
        let read_err = |e: io::Error| member_err(&name, e);
        if let Some(k) = expect.iter().position(|(n, _)| *n == name) {
            seen[k] += 1;
            let path = &expect[k].1;
            let options = zip::ZipReadOptions::new().enforce_header_consistency(true);
            let mut f = archive.by_index_with_options(i, options).map_err(zip_err)?;
            let mut file = File::open(path)?;
            loop {
                let n = fill(&mut f, &mut a).map_err(read_err)?;
                let m = fill(&mut file, &mut b)?;
                if n != m || a[..n] != b[..m] {
                    return Err(Error::Verify(format!(
                        "ZIP member {} does not hold the bytes of {}",
                        show_raw(&name),
                        path.display()
                    )));
                }
                if n == 0 {
                    break;
                }
            }
        } else {
            let mut f = if decodable { archive.by_index(i) } else { archive.by_index_raw(i) }.map_err(zip_err)?;
            while fill(&mut f, &mut a).map_err(read_err)? > 0 {}
        }
    }
    for (k, (name, _)) in expect.iter().enumerate() {
        match seen[k] {
            1 => {}
            0 => return Err(invalid(format!("no ZIP member {} in {}", show_raw(name), zip.display()))),
            _ => return Err(invalid(format!("several ZIP members named {} in {}", show_raw(name), zip.display()))),
        }
    }
    Ok(())
}

fn zip_err(e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::Io(io) => Error::Io(io),
        other => enc(format!("ZIP: {other}")),
    }
}

/// An error while reading a member's bytes: bad data (a CRC that does not match) fails verification.
fn member_err(name: &[u8], e: io::Error) -> Error {
    if e.kind() == io::ErrorKind::InvalidData {
        Error::Verify(format!("ZIP member {}: {e}", show_raw(name)))
    } else {
        Error::Io(e)
    }
}

/// Reads until `buf` is full or the reader ends; returns the number of bytes read.
fn fill(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// A central directory entry.
#[derive(Clone, Debug)]
struct Entry {
    made_by: u16,
    needed: u16,
    flags: u16,
    method: u16,
    time: u16,
    date: u16,
    crc: u32,
    /// The 32-bit fields as stored: 0xFFFF(FFFF) when the value is in the ZIP64 record.
    raw_csize: u32,
    raw_size: u32,
    raw_disk: u16,
    raw_offset: u32,
    internal: u16,
    external: u32,
    name: Vec<u8>,
    extra: Vec<u8>,
    comment: Vec<u8>,
    /// The values, from the ZIP64 record where the 32-bit field points there.
    csize: u64,
    size: u64,
    disk: u32,
    /// Where the local header is in the file (any archive shift included).
    offset: u64,
    /// The extra field holds a ZIP64 record.
    zip64: bool,
}

/// The end of central directory record and what goes with it.
#[derive(Debug)]
struct End {
    /// The 32-bit fields as stored, to keep the 0xFFFF(FFFF) markers of a ZIP64 archive.
    raw_disk: u16,
    raw_cd_disk: u16,
    raw_entries: u16,
    raw_cd_size: u32,
    raw_cd_offset: u32,
    comment: Vec<u8>,
    /// Bytes after the archive comment (some tools leave some), as (offset, length) in the source.
    trailing: (u64, u64),
    zip64: Option<End64>,
}

/// What is kept of a ZIP64 end record and its locator.
#[derive(Debug)]
struct End64 {
    made_by: u16,
    needed: u16,
    /// The extensible data sector.
    ext: Vec<u8>,
    /// The total number of disks in the locator (1, or 0 from some writers).
    disks: u32,
}

/// A parsed archive.
#[derive(Debug)]
struct Archive {
    /// In central directory order.
    entries: Vec<Entry>,
    /// Where the central directory starts in the file.
    cd_start: u64,
    /// Bytes of the central directory after its last entry (a digital signature record, if any).
    cd_tail: Vec<u8>,
    end: End,
}

/// Where an entry's member went and what its central entry says about it.
#[derive(Clone, Copy, Debug)]
struct Placed {
    offset: u64,
    crc: u32,
    size: u64,
    csize: u64,
    flags: u16,
}

/// A local header and the bytes that follow it up to the data.
#[derive(Debug)]
struct Local {
    needed: u16,
    flags: u16,
    method: u16,
    time: u16,
    date: u16,
    name: Vec<u8>,
    extra: Vec<u8>,
}

/// Little-endian fields read from a byte slice, with bounds checks.
struct Fields<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Fields<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, at: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len()).ok_or_else(|| enc("ZIP: record cut short"))?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }

    fn u16(&mut self) -> Result<u16> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn u32(&mut self) -> Result<u32> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn u64(&mut self) -> Result<u64> {
        let s = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        Ok(u64::from_le_bytes(a))
    }
}

fn put16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn put32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn put64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// A length for a 16-bit length field.
fn len16(n: usize, what: &str) -> Result<u16> {
    u16::try_from(n).map_err(|_| unsupported(format!("ZIP {what} longer than 65535 bytes")))
}

/// A value for a 32-bit size or offset field: the value itself, or 0xFFFFFFFF when it is in the ZIP64 record.
fn narrow(v: u64, wide: bool) -> u32 {
    if wide { MAX32 } else { u32::try_from(v).unwrap_or(MAX32) }
}

/// Too large for a 32-bit size or offset field.
fn big(v: u64) -> bool {
    v >= u64::from(MAX32)
}

/// A version-needed value raised to 4.5 (ZIP64) if it is lower.
fn at_least_zip64(v: u16) -> u16 {
    if v & 0xFF < ZIP64_VERSION { (v & 0xFF00) | ZIP64_VERSION } else { v }
}

/// An upper bound on the deflated size of `n` bytes (zlib's bound for any settings, with some room).
fn deflate_bound(n: u64) -> u64 {
    n.saturating_add(n.div_ceil(8)).saturating_add(n.div_ceil(64)).saturating_add(64)
}

/// The records of an extra field as (id, data), and the bytes after the last whole record.
fn split_extra(extra: &[u8]) -> (Vec<(u16, &[u8])>, &[u8]) {
    let mut out = Vec::new();
    let mut at = 0;
    while extra.len() - at >= 4 {
        let id = u16::from_le_bytes([extra[at], extra[at + 1]]);
        let len = usize::from(u16::from_le_bytes([extra[at + 2], extra[at + 3]]));
        if extra.len() - at - 4 < len {
            break;
        }
        out.push((id, &extra[at + 4..at + 4 + len]));
        at += 4 + len;
    }
    (out, &extra[at..])
}

/// The data of the first ZIP64 record of an extra field.
fn find_zip64(extra: &[u8]) -> Option<&[u8]> {
    split_extra(extra).0.into_iter().find(|(id, _)| *id == ZIP64_ID).map(|(_, data)| data)
}

/// `extra` without its ZIP64 records, and with a ZIP64 record holding `zip64` when given: where the first one was,
/// or first. Other records and any bytes after the last whole record are kept in order.
fn with_zip64(extra: &[u8], zip64: Option<&[u8]>) -> Result<Vec<u8>> {
    fn record(out: &mut Vec<u8>, id: u16, data: &[u8]) -> Result<()> {
        put16(out, id);
        put16(out, len16(data.len(), "extra field record")?);
        out.extend_from_slice(data);
        Ok(())
    }
    let (records, tail) = split_extra(extra);
    let mut out = Vec::with_capacity(extra.len() + 32);
    let mut pending = zip64;
    if !records.iter().any(|(id, _)| *id == ZIP64_ID)
        && let Some(z) = pending.take()
    {
        record(&mut out, ZIP64_ID, z)?;
    }
    for (id, data) in records {
        if id == ZIP64_ID {
            if let Some(z) = pending.take() {
                record(&mut out, ZIP64_ID, z)?;
            }
            continue;
        }
        record(&mut out, id, data)?;
    }
    out.extend_from_slice(tail);
    len16(out.len(), "extra field")?;
    Ok(out)
}

/// Which values of a central entry go into its ZIP64 record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Wide {
    /// Both sizes (they travel together).
    sizes: bool,
    offset: bool,
    disk: bool,
}

/// The ZIP64 values a central entry holding these values needs, or `None` when it needs no ZIP64 record. An entry
/// that had a record keeps one, with the values it marked plus those that need it now.
fn central_wide(e: &Entry, size: u64, csize: u64, offset: u64) -> Option<Wide> {
    let mut w = Wide {
        sizes: big(size) || big(csize) || (e.zip64 && (e.raw_size == MAX32 || e.raw_csize == MAX32)),
        offset: big(offset) || (e.zip64 && e.raw_offset == MAX32),
        disk: e.zip64 && e.raw_disk == MAX16,
    };
    if !(e.zip64 || w.sizes || w.offset) {
        return None;
    }
    if w == Wide::default() {
        w.sizes = true;
    }
    Some(w)
}

/// The bytes of a central entry for `e` placed as `p`.
fn central_record(e: &Entry, p: &Placed) -> Result<Vec<u8>> {
    let wide = central_wide(e, p.size, p.csize, p.offset);
    let (extra, needed) = match wide {
        None => (e.extra.clone(), e.needed),
        Some(w) => {
            let mut z = Vec::with_capacity(28);
            if w.sizes {
                put64(&mut z, p.size);
                put64(&mut z, p.csize);
            }
            if w.offset {
                put64(&mut z, p.offset);
            }
            if w.disk {
                put32(&mut z, e.disk);
            }
            (with_zip64(&e.extra, Some(&z))?, at_least_zip64(e.needed))
        }
    };
    let w = wide.unwrap_or_default();
    let mut out = Vec::with_capacity(CENTRAL_LEN + e.name.len() + extra.len() + e.comment.len());
    put32(&mut out, CENTRAL_SIG);
    put16(&mut out, e.made_by);
    put16(&mut out, needed);
    put16(&mut out, p.flags);
    put16(&mut out, e.method);
    put16(&mut out, e.time);
    put16(&mut out, e.date);
    put32(&mut out, p.crc);
    put32(&mut out, narrow(p.csize, w.sizes));
    put32(&mut out, narrow(p.size, w.sizes));
    put16(&mut out, len16(e.name.len(), "member name")?);
    put16(&mut out, len16(extra.len(), "extra field")?);
    put16(&mut out, len16(e.comment.len(), "member comment")?);
    put16(&mut out, e.raw_disk);
    put16(&mut out, e.internal);
    put32(&mut out, e.external);
    put32(&mut out, narrow(p.offset, w.offset));
    out.extend_from_slice(&e.name);
    out.extend_from_slice(&extra);
    out.extend_from_slice(&e.comment);
    Ok(out)
}

/// The bytes of a local header for a replaced member; `wide` puts both sizes in a ZIP64 record.
fn local_record(l: &Local, crc: u32, size: u64, csize: u64, wide: bool) -> Result<Vec<u8>> {
    let extra = if wide {
        let mut z = Vec::with_capacity(16);
        put64(&mut z, size);
        put64(&mut z, csize);
        with_zip64(&l.extra, Some(&z))?
    } else {
        with_zip64(&l.extra, None)?
    };
    let mut out = Vec::with_capacity(LOCAL_LEN + l.name.len() + extra.len());
    put32(&mut out, LOCAL_SIG);
    put16(&mut out, if wide { at_least_zip64(l.needed) } else { l.needed });
    put16(&mut out, l.flags & !FLAG_DESCRIPTOR);
    put16(&mut out, l.method);
    put16(&mut out, l.time);
    put16(&mut out, l.date);
    put32(&mut out, crc);
    put32(&mut out, narrow(csize, wide));
    put32(&mut out, narrow(size, wide));
    put16(&mut out, len16(l.name.len(), "member name")?);
    put16(&mut out, len16(extra.len(), "extra field")?);
    out.extend_from_slice(&l.name);
    out.extend_from_slice(&extra);
    Ok(out)
}

/// The ZIP64 end record and locator when needed, then the end of central directory record with the comment.
fn end_records(end: &End, count: u64, cd_offset: u64, cd_size: u64, at: u64) -> Result<Vec<u8>> {
    let wide = end.zip64.is_some() || count >= u64::from(MAX16) || big(cd_size) || big(cd_offset);
    let mut out = Vec::with_capacity(END64_LEN + LOCATOR_LEN + END_LEN + end.comment.len());
    if wide {
        let (made_by, needed, ext, disks) = match &end.zip64 {
            Some(z) => (z.made_by, z.needed, &z.ext[..], z.disks),
            None => (ZIP64_VERSION, ZIP64_VERSION, &[][..], 1),
        };
        put32(&mut out, END64_SIG);
        put64(&mut out, END64_BODY + ext.len() as u64);
        put16(&mut out, made_by);
        put16(&mut out, needed);
        put32(&mut out, 0);
        put32(&mut out, 0);
        put64(&mut out, count);
        put64(&mut out, count);
        put64(&mut out, cd_size);
        put64(&mut out, cd_offset);
        out.extend_from_slice(ext);
        put32(&mut out, LOCATOR_SIG);
        put32(&mut out, 0);
        put64(&mut out, at);
        put32(&mut out, disks);
    }
    // In a ZIP64 archive, a field the original marked keeps its marker.
    let disk = if wide && end.raw_disk == MAX16 { MAX16 } else { 0 };
    let cd_disk = if wide && end.raw_cd_disk == MAX16 { MAX16 } else { 0 };
    let entries = if wide && end.raw_entries == MAX16 { MAX16 } else { u16::try_from(count).unwrap_or(MAX16) };
    let size = narrow(cd_size, wide && end.raw_cd_size == MAX32);
    let offset = narrow(cd_offset, wide && end.raw_cd_offset == MAX32);
    put32(&mut out, END_SIG);
    put16(&mut out, disk);
    put16(&mut out, cd_disk);
    put16(&mut out, entries);
    put16(&mut out, entries);
    put32(&mut out, size);
    put32(&mut out, offset);
    put16(&mut out, len16(end.comment.len(), "archive comment")?);
    out.extend_from_slice(&end.comment);
    Ok(out)
}

/// The source archive.
struct Src {
    f: File,
    len: u64,
}

impl Src {
    fn open(path: &Path) -> Result<Self> {
        let f = File::open(path)?;
        let len = f.metadata()?.len();
        Ok(Self { f, len })
    }

    fn read_at(&mut self, at: u64, n: usize) -> Result<Vec<u8>> {
        if at.checked_add(n as u64).is_none_or(|end| end > self.len) {
            return Err(enc("ZIP: a record runs past the end of the file"));
        }
        let mut v = vec![0u8; n];
        self.f.seek(SeekFrom::Start(at))?;
        self.f.read_exact(&mut v).map_err(cut)?;
        Ok(v)
    }

    /// The 4 bytes at `at` as a signature, or `None` past the end of the file.
    fn sig_at(&mut self, at: u64) -> Result<Option<u32>> {
        if at.checked_add(4).is_none_or(|end| end > self.len) {
            return Ok(None);
        }
        let b = self.read_at(at, 4)?;
        Ok(Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
    }

    /// Copies `len` bytes from `from` to `out`; `sig` is the signature they must start with.
    fn copy(&mut self, from: u64, len: u64, out: &mut Out, buf: &mut [u8], sig: Option<u32>) -> Result<()> {
        if from.checked_add(len).is_none_or(|end| end > self.len) {
            return Err(enc("ZIP: a member runs past the end of the file"));
        }
        if let Some(sig) = sig
            && (len < 4 || self.sig_at(from)? != Some(sig))
        {
            return Err(enc(format!("ZIP: no local header at offset {from}")));
        }
        self.f.seek(SeekFrom::Start(from))?;
        let mut left = len;
        while left > 0 {
            let n = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            self.f.read_exact(&mut buf[..n]).map_err(cut)?;
            out.write_all(&buf[..n])?;
            left -= n as u64;
        }
        Ok(())
    }
}

/// The end of the file inside a record is a malformed archive.
fn cut(e: io::Error) -> Error {
    if e.kind() == io::ErrorKind::UnexpectedEof { enc("ZIP: the file ends inside a record") } else { e.into() }
}

/// The output file, with the position written so far.
struct Out {
    w: BufWriter<File>,
    pos: u64,
}

impl Out {
    fn new(f: File) -> Self {
        Self { w: BufWriter::with_capacity(BUF, f), pos: 0 }
    }

    /// Overwrites bytes already written at `at`, then goes back to the end.
    fn patch(&mut self, at: u64, bytes: &[u8]) -> io::Result<()> {
        self.w.seek(SeekFrom::Start(at))?;
        self.w.write_all(bytes)?;
        self.w.seek(SeekFrom::Start(self.pos))?;
        Ok(())
    }

    fn finish(self) -> io::Result<File> {
        self.w.into_inner().map_err(|e| e.into_error())
    }
}

impl Write for Out {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.w.write(b)?;
        self.pos += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

/// Finds and reads the end records and the central directory.
fn read_archive(src: &mut Src) -> Result<Archive> {
    let window = src.len.min(END_LEN as u64 + u64::from(MAX16));
    let base = src.len - window;
    let tail = src.read_at(base, usize::try_from(window).unwrap_or(0))?;
    // The last record whose comment ends at the end of the file, else the last whose comment fits.
    let mut exact = None;
    let mut loose = None;
    for i in (0..=tail.len().saturating_sub(END_LEN)).rev() {
        if tail.len() < END_LEN || tail[i..i + 4] != END_SIG.to_le_bytes() {
            continue;
        }
        let end = i + END_LEN + usize::from(u16::from_le_bytes([tail[i + 20], tail[i + 21]]));
        if end == tail.len() {
            exact = Some(i);
            break;
        }
        if end < tail.len() && loose.is_none() {
            loose = Some(i);
        }
    }
    let i = exact.or(loose).ok_or_else(|| enc("ZIP: no end of central directory record"))?;
    read_from_end(src, base + i as u64, &tail[i..])
}

/// Reads the archive whose end of central directory record is at `pos` (`rec` holds it and what follows).
fn read_from_end(src: &mut Src, pos: u64, rec: &[u8]) -> Result<Archive> {
    let several = || unsupported("ZIP split over several disks");
    let mut r = Fields::new(rec);
    r.u32()?;
    let raw_disk = r.u16()?;
    let raw_cd_disk = r.u16()?;
    let raw_disk_entries = r.u16()?;
    let raw_entries = r.u16()?;
    let raw_cd_size = r.u32()?;
    let raw_cd_offset = r.u32()?;
    let comment_len = r.u16()?;
    let comment = r.take(usize::from(comment_len))?.to_vec();
    let after = pos + END_LEN as u64 + u64::from(comment_len);

    let mut disks = (u32::from(raw_disk), u32::from(raw_cd_disk));
    let mut counts = (u64::from(raw_disk_entries), u64::from(raw_entries));
    let mut cd_size = u64::from(raw_cd_size);
    let mut cd_offset = u64::from(raw_cd_offset);
    // The central directory ends at the latest where the end records start.
    let mut end_at = pos;
    let mut zip64 = None;
    if let Some(loc_at) = pos.checked_sub(LOCATOR_LEN as u64)
        && src.sig_at(loc_at)? == Some(LOCATOR_SIG)
    {
        let loc = src.read_at(loc_at, LOCATOR_LEN)?;
        let mut r = Fields::new(&loc);
        r.u32()?;
        let z_disk = r.u32()?;
        let z_offset = r.u64()?;
        let total = r.u32()?;
        if z_disk != 0 || total > 1 {
            return Err(several());
        }
        let z_at = find_end64(src, z_offset, loc_at)?;
        let head = src.read_at(z_at, END64_LEN)?;
        let mut r = Fields::new(&head);
        r.u32()?;
        let rec_size = r.u64()?;
        let made_by = r.u16()?;
        let needed = r.u16()?;
        disks = (r.u32()?, r.u32()?);
        counts = (r.u64()?, r.u64()?);
        cd_size = r.u64()?;
        cd_offset = r.u64()?;
        let ext_len = rec_size.checked_sub(END64_BODY).ok_or_else(|| enc("ZIP: ZIP64 end record too short"))?;
        let ext_end = (z_at + END64_LEN as u64).checked_add(ext_len);
        if ext_end.is_none_or(|e| e > loc_at) {
            return Err(enc("ZIP: ZIP64 end record runs into its locator"));
        }
        let ext = src.read_at(z_at + END64_LEN as u64, usize::try_from(ext_len).unwrap_or(usize::MAX))?;
        end_at = z_at;
        zip64 = Some(End64 { made_by, needed, ext, disks: total });
    }
    if disks != (0, 0) || counts.0 != counts.1 {
        return Err(several());
    }
    let count = counts.1;

    // Offsets are from the start of the file, or (an archive appended to other data without fixing them) from the
    // start of the archive: then they are all off by the same `shift`.
    let cd_end = cd_offset.checked_add(cd_size).ok_or_else(|| enc("ZIP: bad central directory size"))?;
    let shift = if count == 0 {
        end_at.checked_sub(cd_end).ok_or_else(|| enc("ZIP: central directory runs into the end records"))?
    } else if src.sig_at(cd_offset)? == Some(CENTRAL_SIG) {
        0
    } else {
        match end_at.checked_sub(cd_end) {
            Some(s) if s > 0 && src.sig_at(cd_offset + s)? == Some(CENTRAL_SIG) => s,
            _ => return Err(enc("ZIP: central directory not found")),
        }
    };
    let cd_start = cd_offset + shift;
    if cd_start + cd_size > end_at {
        return Err(enc("ZIP: central directory runs into the end records"));
    }
    let cd = src.read_at(cd_start, usize::try_from(cd_size).map_err(|_| enc("ZIP: central directory too large"))?)?;
    let mut r = Fields::new(&cd);
    let cap = usize::try_from(count.min(cd_size / CENTRAL_LEN as u64)).unwrap_or(0);
    let mut entries = Vec::with_capacity(cap);
    for _ in 0..count {
        let e = read_entry(&mut r, shift)?;
        if e.offset >= cd_start {
            return Err(enc(format!("ZIP: member {} starts past the central directory", show_raw(&e.name))));
        }
        entries.push(e);
    }
    let cd_tail = cd[r.at..].to_vec();
    let end = End {
        raw_disk,
        raw_cd_disk,
        raw_entries,
        raw_cd_size,
        raw_cd_offset,
        comment,
        trailing: (after, src.len - after),
        zip64,
    };
    Ok(Archive { entries, cd_start, cd_tail, end })
}

/// Where the ZIP64 end record is: at the offset its locator gives, or (in a shifted archive) right before the
/// locator.
fn find_end64(src: &mut Src, declared: u64, loc_at: u64) -> Result<u64> {
    if declared.checked_add(END64_LEN as u64).is_some_and(|e| e <= loc_at) && src.sig_at(declared)? == Some(END64_SIG) {
        return Ok(declared);
    }
    if let Some(at) = loc_at.checked_sub(END64_LEN as u64)
        && src.sig_at(at)? == Some(END64_SIG)
    {
        return Ok(at);
    }
    Err(enc("ZIP: no ZIP64 end of central directory record"))
}

/// Reads one central directory entry; `shift` is added to its local header offset.
fn read_entry(r: &mut Fields<'_>, shift: u64) -> Result<Entry> {
    if r.u32()? != CENTRAL_SIG {
        return Err(enc("ZIP: bad central directory entry"));
    }
    let made_by = r.u16()?;
    let needed = r.u16()?;
    let flags = r.u16()?;
    let method = r.u16()?;
    let time = r.u16()?;
    let date = r.u16()?;
    let crc = r.u32()?;
    let raw_csize = r.u32()?;
    let raw_size = r.u32()?;
    let name_len = r.u16()?;
    let extra_len = r.u16()?;
    let comment_len = r.u16()?;
    let raw_disk = r.u16()?;
    let internal = r.u16()?;
    let external = r.u32()?;
    let raw_offset = r.u32()?;
    let name = r.take(usize::from(name_len))?.to_vec();
    let extra = r.take(usize::from(extra_len))?.to_vec();
    let comment = r.take(usize::from(comment_len))?.to_vec();
    let mut e = Entry {
        made_by,
        needed,
        flags,
        method,
        time,
        date,
        crc,
        raw_csize,
        raw_size,
        raw_disk,
        raw_offset,
        internal,
        external,
        csize: u64::from(raw_csize),
        size: u64::from(raw_size),
        disk: u32::from(raw_disk),
        offset: u64::from(raw_offset),
        zip64: false,
        name,
        extra,
        comment,
    };
    if let Some(data) = find_zip64(&e.extra) {
        // The record holds, in this order, the values whose 32-bit fields are all ones.
        let bad = || enc(format!("ZIP: bad ZIP64 record for {}", show_raw(&e.name)));
        let mut z = Fields::new(data);
        let size = if raw_size == MAX32 { Some(z.u64().map_err(|_| bad())?) } else { None };
        let csize = if raw_csize == MAX32 { Some(z.u64().map_err(|_| bad())?) } else { None };
        let offset = if raw_offset == MAX32 { Some(z.u64().map_err(|_| bad())?) } else { None };
        let disk = if raw_disk == MAX16 { Some(z.u32().map_err(|_| bad())?) } else { None };
        e.size = size.unwrap_or(e.size);
        e.csize = csize.unwrap_or(e.csize);
        e.offset = offset.unwrap_or(e.offset);
        e.disk = disk.unwrap_or(e.disk);
        e.zip64 = true;
    }
    e.offset = e.offset.checked_add(shift).ok_or_else(|| enc("ZIP: bad local header offset"))?;
    Ok(e)
}

/// For each entry, the file it is replaced with.
fn resolve<'a>(a: &Archive, replace: &'a [(Vec<u8>, PathBuf)]) -> Result<Vec<Option<&'a Path>>> {
    let mut with = vec![None; a.entries.len()];
    for (k, (name, path)) in replace.iter().enumerate() {
        if replace[..k].iter().any(|(n, _)| n == name) {
            return Err(invalid(format!("ZIP member {} is listed twice", show_raw(name))));
        }
        let mut hits = a.entries.iter().enumerate().filter(|(_, e)| e.name == *name);
        let Some((i, e)) = hits.next() else {
            return Err(invalid(format!("no ZIP member {}", show_raw(name))));
        };
        if hits.next().is_some() {
            return Err(invalid(format!("several ZIP members named {}", show_raw(name))));
        }
        if e.flags & (FLAG_ENCRYPTED | FLAG_STRONG_ENCRYPTION) != 0 {
            return Err(unsupported(format!("encrypted ZIP member {}", show_raw(name))));
        }
        if e.method != STORED && e.method != DEFLATED {
            return Err(unsupported(format!("ZIP member {} compressed with method {}", show_raw(name), e.method)));
        }
        if a.entries.iter().filter(|o| o.offset == e.offset).count() > 1 {
            return Err(unsupported(format!("ZIP member {} shares its data with another member", show_raw(name))));
        }
        with[i] = Some(path.as_path());
    }
    Ok(with)
}

/// Writes the new archive into `file`.
fn write_copy(src: &mut Src, a: &Archive, with: &[Option<&Path>], file: File) -> Result<()> {
    let mut out = Out::new(file);
    let mut buf = vec![0u8; BUF];
    let mut starts: Vec<u64> = a.entries.iter().map(|e| e.offset).collect();
    starts.sort_unstable();
    starts.dedup();
    let replaced: HashMap<u64, (usize, &Path)> =
        with.iter().enumerate().filter_map(|(i, p)| p.map(|p| (a.entries[i].offset, (i, p)))).collect();

    // Bytes before the first member, then each member up to the next one (or the central directory).
    let first = starts.first().copied().unwrap_or(a.cd_start);
    src.copy(0, first, &mut out, &mut buf, None)?;
    let mut moved = HashMap::with_capacity(starts.len());
    let mut placed: Vec<Option<Placed>> = vec![None; a.entries.len()];
    for (k, &at) in starts.iter().enumerate() {
        let end = starts.get(k + 1).copied().unwrap_or(a.cd_start);
        moved.insert(at, out.pos);
        match replaced.get(&at) {
            Some(&(i, path)) => placed[i] = Some(write_replaced(src, &a.entries[i], path, &mut out, &mut buf)?),
            None => src.copy(at, end - at, &mut out, &mut buf, Some(LOCAL_SIG))?,
        }
    }

    let cd_start = out.pos;
    for (e, p) in a.entries.iter().zip(&placed) {
        let p = match p {
            Some(p) => *p,
            None => Placed { offset: moved[&e.offset], crc: e.crc, size: e.size, csize: e.csize, flags: e.flags },
        };
        out.write_all(&central_record(e, &p)?)?;
    }
    out.write_all(&a.cd_tail)?;
    let cd_size = out.pos - cd_start;
    let ends = end_records(&a.end, a.entries.len() as u64, cd_start, cd_size, out.pos)?;
    out.write_all(&ends)?;
    let (trail_at, trail_len) = a.end.trailing;
    src.copy(trail_at, trail_len, &mut out, &mut buf, None)?;
    let file = out.finish()?;
    file.sync_all()?;
    Ok(())
}

/// Reads the local header of the member at `offset`.
fn read_local(src: &mut Src, offset: u64) -> Result<Local> {
    let head = src.read_at(offset, LOCAL_LEN)?;
    let mut r = Fields::new(&head);
    if r.u32()? != LOCAL_SIG {
        return Err(enc(format!("ZIP: no local header at offset {offset}")));
    }
    let needed = r.u16()?;
    let flags = r.u16()?;
    let method = r.u16()?;
    let time = r.u16()?;
    let date = r.u16()?;
    r.take(12)?;
    let name_len = usize::from(r.u16()?);
    let extra_len = usize::from(r.u16()?);
    let rest = src.read_at(offset + LOCAL_LEN as u64, name_len + extra_len)?;
    let (name, extra) = rest.split_at(name_len);
    Ok(Local { needed, flags, method, time, date, name: name.to_vec(), extra: extra.to_vec() })
}

/// Writes a fresh local record for `e` holding the bytes of `path`.
fn write_replaced(src: &mut Src, e: &Entry, path: &Path, out: &mut Out, buf: &mut [u8]) -> Result<Placed> {
    let local = read_local(src, e.offset)?;
    if local.flags & (FLAG_ENCRYPTED | FLAG_STRONG_ENCRYPTION) != 0 {
        return Err(unsupported(format!("encrypted ZIP member {}", show_raw(&e.name))));
    }
    if local.method != e.method {
        return Err(enc(format!("ZIP: the local header of {} has another method", show_raw(&e.name))));
    }
    let mut input = File::open(path)?;
    let expected = input.metadata()?.len();
    // Whether the sizes go into a ZIP64 record is settled before the data is written.
    let wide = big(expected) || (e.method == DEFLATED && big(deflate_bound(expected)));
    let at = out.pos;
    out.write_all(&local_record(&local, 0, expected, expected, wide)?)?;
    let start = out.pos;
    let mut crc = crc32fast::Hasher::new();
    let mut size = 0u64;
    match e.method {
        STORED => loop {
            let n = fill(&mut input, buf)?;
            if n == 0 {
                break;
            }
            crc.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            size += n as u64;
        },
        DEFLATED => {
            let mut z = flate2::write::DeflateEncoder::new(&mut *out, flate2::Compression::default());
            loop {
                let n = fill(&mut input, buf)?;
                if n == 0 {
                    break;
                }
                crc.update(&buf[..n]);
                z.write_all(&buf[..n])?;
                size += n as u64;
            }
            z.finish()?;
        }
        other => return Err(unsupported(format!("ZIP member compressed with method {other}"))),
    }
    let csize = out.pos - start;
    if !wide && (big(size) || big(csize)) {
        return Err(invalid(format!("{} grew while it was written into the ZIP", path.display())));
    }
    let crc = crc.finalize();
    out.patch(at, &local_record(&local, crc, size, csize, wide)?)?;
    Ok(Placed { offset: at, crc, size, csize, flags: e.flags & !FLAG_DESCRIPTOR })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::process::Command;

    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, DateTime, ZipWriter};

    use super::*;

    const STORE: CompressionMethod = CompressionMethod::Stored;
    const DEFLATE: CompressionMethod = CompressionMethod::Deflated;

    /// A member for the zip crate's writer: name (a folder when it ends in `/`), bytes, method, `large_file`.
    type Member = (&'static str, Vec<u8>, CompressionMethod, bool);

    fn opts(method: CompressionMethod) -> SimpleFileOptions {
        SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(DateTime::from_date_and_time(2024, 5, 6, 7, 8, 10).unwrap())
    }

    /// Bytes deflate cannot shrink.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    /// Bytes deflate shrinks well.
    fn text(n: usize, words: &str) -> Vec<u8> {
        words.bytes().cycle().take(n).collect()
    }

    fn add_members<W: Write + Seek>(z: &mut ZipWriter<W>, members: &[Member]) {
        for (name, data, method, large) in members {
            if name.ends_with('/') {
                z.add_directory(*name, opts(*method)).unwrap();
            } else {
                z.start_file(*name, opts(*method).large_file(*large)).unwrap();
                z.write_all(data).unwrap();
            }
        }
    }

    /// Writes `members` with the zip crate's seeking writer.
    fn write_zip<W: Write + Seek>(w: W, members: &[Member], comment: &str) -> W {
        let mut z = ZipWriter::new(w);
        z.set_comment(comment).unwrap();
        add_members(&mut z, members);
        z.finish().unwrap()
    }

    fn zip_bytes(members: &[Member], comment: &str) -> Vec<u8> {
        write_zip(Cursor::new(Vec::new()), members, comment).into_inner()
    }

    fn put(dir: &Path, name: &str, data: &[u8]) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, data).unwrap();
        p
    }

    fn archive(path: &Path) -> Archive {
        read_archive(&mut Src::open(path).unwrap()).unwrap()
    }

    /// Every member's (raw name, bytes) as the zip crate reads them, CRCs checked.
    fn contents(path: &Path) -> Vec<(Vec<u8>, Vec<u8>)> {
        crate::zipread::read_all(File::open(path).unwrap()).unwrap()
    }

    /// Every member's local record from its header through its data, at the zip crate's offsets.
    fn records(path: &Path) -> Vec<(Vec<u8>, Vec<u8>)> {
        let bytes = fs::read(path).unwrap();
        let mut a = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        (0..a.len())
            .map(|i| {
                let f = a.by_index_raw(i).unwrap();
                let start = f.header_start() as usize;
                let end = (f.data_start().unwrap() + f.compressed_size()) as usize;
                (f.name_raw().to_vec(), bytes[start..end].to_vec())
            })
            .collect()
    }

    /// Every member's bytes from its local header to the next one (or the central directory), in central order.
    fn spans(path: &Path) -> Vec<Vec<u8>> {
        let bytes = fs::read(path).unwrap();
        let a = archive(path);
        let mut starts: Vec<u64> = a.entries.iter().map(|e| e.offset).collect();
        starts.sort_unstable();
        a.entries
            .iter()
            .map(|e| {
                let k = starts.binary_search(&e.offset).unwrap();
                let end = starts.get(k + 1).copied().unwrap_or(a.cd_start);
                bytes[e.offset as usize..end as usize].to_vec()
            })
            .collect()
    }

    /// Runs `python3 -m zipfile -t` on `path`, when a working python3 is there.
    fn python_ok(path: &Path) {
        let probe = Command::new("python3").args(["-I", "-c", "import zipfile"]).output();
        if !probe.is_ok_and(|o| o.status.success()) {
            return;
        }
        let out = Command::new("python3").args(["-I", "-m", "zipfile", "-t"]).arg(path).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && said.contains("Done testing") && !said.contains("corrupted"),
            "python zipfile -t {}: {said} {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Rewrites `src` into `dir/<name>` and checks the result every way: `check`, the zip crate's contents, raw bytes
    /// of unchanged members, the headers of replaced ones, and python's zipfile.
    fn rewrite_ok(src: &Path, dir: &Path, name: &str, replace: &[(Vec<u8>, PathBuf)]) -> PathBuf {
        let dst = dir.join(name);
        rewrite(src, &dst, replace).unwrap();
        check(&dst, replace).unwrap();
        let replaced = |n: &[u8]| replace.iter().find(|(r, _)| r == n).map(|(_, p)| fs::read(p).unwrap());

        let (old, new) = (contents(src), contents(&dst));
        assert_eq!(old.len(), new.len());
        for ((name, o), (n_name, n)) in old.iter().zip(&new) {
            assert_eq!(name, n_name);
            assert_eq!(*n, replaced(name).unwrap_or_else(|| o.clone()), "bytes of {}", show_raw(name));
        }
        for ((name, o), (_, n)) in records(src).iter().zip(&records(&dst)) {
            if replaced(name).is_none() {
                assert_eq!(o, n, "local record of {}", show_raw(name));
            }
        }

        let (a_old, a_new) = (archive(src), archive(&dst));
        let mut out = Src::open(&dst).unwrap();
        for ((eo, en), (so, sn)) in a_old.entries.iter().zip(&a_new.entries).zip(spans(src).iter().zip(&spans(&dst))) {
            assert_eq!(eo.name, en.name);
            assert_eq!((eo.method, eo.time, eo.date, eo.external), (en.method, en.time, en.date, en.external));
            assert_eq!(eo.comment, en.comment);
            match replaced(&eo.name) {
                None => {
                    assert_eq!(so, sn, "span of {}", show_raw(&eo.name));
                    assert_eq!((eo.flags, eo.crc, eo.size, eo.csize), (en.flags, en.crc, en.size, en.csize));
                }
                Some(data) => {
                    assert_eq!(en.flags, eo.flags & !FLAG_DESCRIPTOR);
                    assert_eq!(en.size, data.len() as u64);
                    let local = read_local(&mut out, en.offset).unwrap();
                    assert_eq!(local.name, eo.name);
                    assert_eq!(local.flags & FLAG_DESCRIPTOR, 0);
                    // No data descriptor or gap after the data.
                    let len = LOCAL_LEN + local.name.len() + local.extra.len() + en.csize as usize;
                    assert_eq!(sn.len(), len, "span of {}", show_raw(&eo.name));
                }
            }
        }
        assert_eq!(a_old.end.comment, a_new.end.comment);
        python_ok(&dst);
        dst
    }

    #[test]
    fn stored_and_deflated_members_with_a_top_folder_and_a_comment() {
        let dir = tempfile::tempdir().unwrap();
        let members: Vec<Member> = vec![
            ("Album/", vec![], STORE, false),
            ("Album/01 Opening.flac", noise(3000, 1), STORE, false),
            ("Album/02 Theme.flac", text(5000, "fLaC theme "), DEFLATE, false),
            ("Album/cover.jpg", noise(2000, 2), STORE, false),
            ("Album/notes.txt", text(1500, "liner notes "), DEFLATE, false),
            ("readme.txt", text(300, "read me "), DEFLATE, false),
        ];
        let src = put(dir.path(), "src.zip", &zip_bytes(&members, "Ripped in 2024"));
        let replace = vec![
            (b"Album/01 Opening.flac".to_vec(), put(dir.path(), "new1", &noise(4321, 3))),
            (b"Album/notes.txt".to_vec(), put(dir.path(), "new2", &text(2222, "new notes "))),
        ];
        let dst = rewrite_ok(&src, dir.path(), "dst.zip", &replace);
        let a = zip::ZipArchive::new(File::open(&dst).unwrap()).unwrap();
        assert_eq!(a.comment(), b"Ripped in 2024");
        let methods: Vec<_> =
            crate::zipread::list(File::open(&dst).unwrap()).unwrap().iter().map(|e| e.stored).collect();
        assert_eq!(methods, [true, true, false, true, false, false]);

        // Nothing replaced: the same archive.
        let same = rewrite_ok(&src, dir.path(), "same.zip", &[]);
        assert_eq!(fs::read(&same).unwrap(), fs::read(&src).unwrap());
    }

    #[test]
    fn members_with_data_descriptors() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.zip");
        let mut z = ZipWriter::new_stream(File::create(&src).unwrap());
        z.set_comment("streamed").unwrap();
        add_members(
            &mut z,
            &[
                ("a.flac", noise(4000, 4), DEFLATE, false),
                ("b.flac", noise(3000, 5), STORE, false),
                ("c.txt", text(2500, "descriptor "), DEFLATE, false),
                ("d.flac", noise(1000, 6), DEFLATE, false),
            ],
        );
        z.finish().unwrap();
        let a = archive(&src);
        assert!(a.entries.iter().filter(|e| e.method == DEFLATED).all(|e| e.flags & FLAG_DESCRIPTOR != 0));

        let replace = vec![
            (b"a.flac".to_vec(), put(dir.path(), "new-a", &noise(5000, 7))),
            (b"b.flac".to_vec(), put(dir.path(), "new-b", &noise(10, 8))),
        ];
        rewrite_ok(&src, dir.path(), "dst.zip", &replace);
    }

    #[test]
    fn zip64_records_on_small_members() {
        let dir = tempfile::tempdir().unwrap();
        let members: Vec<Member> = vec![
            ("a.flac", noise(3000, 9), STORE, true),
            ("b.flac", noise(2000, 10), DEFLATE, true),
            ("c.txt", text(1000, "small "), DEFLATE, false),
            ("d.flac", noise(1500, 11), STORE, true),
        ];
        let src = put(dir.path(), "src.zip", &zip_bytes(&members, ""));
        let a_old = archive(&src);
        assert_eq!(a_old.entries.iter().map(|e| e.zip64).collect::<Vec<_>>(), [true, true, false, true]);

        let replace = vec![
            (b"a.flac".to_vec(), put(dir.path(), "new-a", &noise(3500, 12))),
            (b"b.flac".to_vec(), put(dir.path(), "new-b", &noise(100, 13))),
        ];
        let dst = rewrite_ok(&src, dir.path(), "dst.zip", &replace);
        let a_new = archive(&dst);
        // Central entries keep their ZIP64 records; replaced local headers have none, as none is needed.
        assert_eq!(a_new.entries.iter().map(|e| e.zip64).collect::<Vec<_>>(), [true, true, false, true]);
        let mut out = Src::open(&dst).unwrap();
        for e in &a_new.entries[..2] {
            assert_eq!((e.raw_size, e.raw_csize), (MAX32, MAX32));
            assert!(find_zip64(&read_local(&mut out, e.offset).unwrap().extra).is_none());
        }
        assert_eq!(a_new.entries[0].size, 3500);
        assert_eq!(a_new.entries[1].size, 100);
    }

    /// Moves the end of central directory values of `bytes` into a ZIP64 end record (with `ext` as its extensible
    /// data) and locator.
    fn add_zip64_end(bytes: &[u8], ext: &[u8]) -> Vec<u8> {
        let pos = bytes.windows(4).rposition(|w| w == END_SIG.to_le_bytes()).unwrap();
        let mut r = Fields::new(&bytes[pos..]);
        r.take(8).unwrap();
        let count = u64::from(r.u16().unwrap());
        r.u16().unwrap();
        let size = u64::from(r.u32().unwrap());
        let offset = u64::from(r.u32().unwrap());
        let comment_len = usize::from(r.u16().unwrap());
        let comment = r.take(comment_len).unwrap().to_vec();
        let end = End {
            raw_disk: 0,
            raw_cd_disk: 0,
            raw_entries: MAX16,
            raw_cd_size: MAX32,
            raw_cd_offset: MAX32,
            comment,
            trailing: (0, 0),
            zip64: Some(End64 { made_by: 45, needed: 45, ext: ext.to_vec(), disks: 1 }),
        };
        let mut out = bytes[..pos].to_vec();
        out.extend(end_records(&end, count, offset, size, pos as u64).unwrap());
        out
    }

    #[test]
    fn zip64_end_records_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let members: Vec<Member> = vec![
            ("Disc/01.flac", noise(2000, 14), STORE, false),
            ("Disc/02.flac", text(3000, "zip64 end "), DEFLATE, false),
        ];
        let plain = zip_bytes(&members, "comment");
        let replace = vec![(b"Disc/02.flac".to_vec(), put(dir.path(), "new", &text(4000, "other ")))];
        let kept = |dst: &Path, ext: &[u8]| {
            let a = archive(dst);
            let z = a.end.zip64.as_ref().unwrap();
            assert_eq!((z.made_by, z.needed, &z.ext[..], z.disks), (45, 45, ext, 1));
            assert_eq!((a.end.raw_entries, a.end.raw_cd_size, a.end.raw_cd_offset), (MAX16, MAX32, MAX32));
            assert_eq!(a.end.comment, b"comment");
        };

        let src = put(dir.path(), "src.zip", &add_zip64_end(&plain, b""));
        assert!(archive(&src).end.zip64.is_some());
        kept(&rewrite_ok(&src, dir.path(), "dst.zip", &replace), b"");

        // With extensible data (which python's zipfile does not read).
        let src = put(dir.path(), "ext.zip", &add_zip64_end(&plain, b"ext"));
        let dst = dir.path().join("ext-out.zip");
        rewrite(&src, &dst, &replace).unwrap();
        check(&dst, &replace).unwrap();
        kept(&dst, b"ext");
        assert_eq!(contents(&dst)[0], contents(&src)[0]);
    }

    #[test]
    fn more_than_65535_members() {
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..65_540).map(|i| format!("f/{i:05}")).collect();
        let mut z = ZipWriter::new(Cursor::new(Vec::new()));
        let options = opts(STORE);
        for (i, name) in names.iter().enumerate() {
            z.start_file(name.as_str(), options).unwrap();
            z.write_all(&[i as u8]).unwrap();
        }
        let src = put(dir.path(), "src.zip", &z.finish().unwrap().into_inner());
        assert!(archive(&src).end.zip64.is_some());
        let replace = vec![(b"f/65537".to_vec(), put(dir.path(), "new", b"ten bytes!"))];
        // Fewer checks than `rewrite_ok`, which takes long on this many members.
        let dst = dir.path().join("dst.zip");
        rewrite(&src, &dst, &replace).unwrap();
        check(&dst, &replace).unwrap();
        let (old, new) = (spans(&src), spans(&dst));
        assert_eq!(old.len(), new.len());
        let changed: Vec<usize> = (0..old.len()).filter(|&i| old[i] != new[i]).collect();
        assert_eq!(changed, [65_537]);
        let a = archive(&dst);
        assert_eq!(a.entries.len(), 65_540);
        assert_eq!(a.end.raw_entries, MAX16);
        assert!(a.end.zip64.is_some());
        python_ok(&dst);
    }

    /// Calls `f` on the local and the central header of the member named `name` (`true` for the central one).
    fn patch_headers(bytes: &mut [u8], name: &[u8], f: impl Fn(&mut [u8], bool)) {
        let at: Vec<usize> =
            bytes.windows(name.len()).enumerate().filter(|(_, w)| *w == name).map(|(i, _)| i).collect();
        let mut found = (false, false);
        for p in at {
            if p >= LOCAL_LEN && bytes[p - LOCAL_LEN..p - LOCAL_LEN + 4] == LOCAL_SIG.to_le_bytes() {
                f(&mut bytes[p - LOCAL_LEN..], false);
                found.0 = true;
            } else if p >= CENTRAL_LEN && bytes[p - CENTRAL_LEN..p - CENTRAL_LEN + 4] == CENTRAL_SIG.to_le_bytes() {
                f(&mut bytes[p - CENTRAL_LEN..], true);
                found.1 = true;
            }
        }
        assert_eq!(found, (true, true), "headers of {}", show_raw(name));
    }

    /// Replaces the name `from` with `to` (same length) in both headers.
    fn rename(bytes: &mut [u8], from: &[u8], to: &[u8]) {
        patch_headers(bytes, from, |h, central| {
            let at = if central { CENTRAL_LEN } else { LOCAL_LEN };
            h[at..at + to.len()].copy_from_slice(to);
        });
    }

    #[test]
    fn shift_jis_name_without_the_utf8_flag() {
        let dir = tempfile::tempdir().unwrap();
        let sjis = encoding_rs::SHIFT_JIS.encode("東方アルバム/01 曲名.flac").0.into_owned();
        assert!(std::str::from_utf8(&sjis).is_err());
        let placeholder: &'static str = Box::leak(format!("{}.flac", "Q".repeat(sjis.len() - 5)).into_boxed_str());
        let members: Vec<Member> = vec![
            ("cover.jpg", noise(800, 15), STORE, false),
            (placeholder, noise(1200, 16), STORE, false),
            ("info.txt", text(700, "info "), DEFLATE, false),
        ];
        let mut bytes = zip_bytes(&members, "");
        rename(&mut bytes, placeholder.as_bytes(), &sjis);
        let src = put(dir.path(), "src.zip", &bytes);
        let names: Vec<Vec<u8>> =
            crate::zipread::list(File::open(&src).unwrap()).unwrap().into_iter().map(|e| e.raw_name).collect();
        assert_eq!(names[1], sjis);

        let replace = vec![(sjis.clone(), put(dir.path(), "new", &noise(1700, 17)))];
        let dst = rewrite_ok(&src, dir.path(), "dst.zip", &replace);
        let a = archive(&dst);
        assert_eq!(a.entries[1].name, sjis);
        assert_eq!(a.entries[1].flags & (1 << 11), 0);
        let local = read_local(&mut Src::open(&dst).unwrap(), a.entries[1].offset).unwrap();
        assert_eq!(local.name, sjis);
        assert_eq!(local.flags & (1 << 11), 0);
    }

    #[test]
    fn bytes_before_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = text(777, "#!self-extractor ");
        let members: Vec<Member> =
            vec![("x/1.flac", noise(1000, 18), STORE, false), ("x/2.flac", text(2000, "two "), DEFLATE, false)];
        let replace = vec![(b"x/1.flac".to_vec(), put(dir.path(), "new", &noise(1100, 19)))];

        // Offsets from the start of the file.
        let mut f = File::create(dir.path().join("abs.zip")).unwrap();
        f.write_all(&prefix).unwrap();
        write_zip(f, &members, "abs");
        let src = dir.path().join("abs.zip");
        assert_eq!(zip::ZipArchive::new(File::open(&src).unwrap()).unwrap().offset(), 0);
        let dst = rewrite_ok(&src, dir.path(), "abs-out.zip", &replace);
        assert_eq!(fs::read(&dst).unwrap()[..prefix.len()], prefix[..]);

        // Offsets from the start of the archive: the result has them from the start of the file.
        let src = put(dir.path(), "rel.zip", &[prefix.clone(), zip_bytes(&members, "rel")].concat());
        assert_eq!(zip::ZipArchive::new(File::open(&src).unwrap()).unwrap().offset(), prefix.len() as u64);
        let dst = rewrite_ok(&src, dir.path(), "rel-out.zip", &replace);
        assert_eq!(fs::read(&dst).unwrap()[..prefix.len()], prefix[..]);
        assert_eq!(zip::ZipArchive::new(File::open(&dst).unwrap()).unwrap().offset(), 0);
    }

    #[test]
    fn errors() {
        let dir = tempfile::tempdir().unwrap();
        let members: Vec<Member> = vec![
            ("a.flac", noise(1000, 20), STORE, false),
            ("b.flac", noise(1000, 21), DEFLATE, false),
            ("c.flac", text(900, "c "), DEFLATE, false),
        ];
        let bytes = zip_bytes(&members, "");
        let src = put(dir.path(), "src.zip", &bytes);
        let new = put(dir.path(), "new", b"new bytes");
        let dst = dir.path().join("dst.zip");
        let one = |name: &str| vec![(name.as_bytes().to_vec(), new.clone())];

        // A name not in the ZIP, or listed twice.
        assert!(matches!(rewrite(&src, &dst, &one("nope.flac")), Err(Error::Invalid(_))));
        assert!(matches!(rewrite(&src, &dst, &[one("a.flac"), one("a.flac")].concat()), Err(Error::Invalid(_))));
        assert!(!dst.exists());

        // `dst` exists: it is left as it is.
        fs::write(&dst, b"keep").unwrap();
        assert!(matches!(rewrite(&src, &dst, &one("a.flac")), Err(Error::Io(_))));
        assert_eq!(fs::read(&dst).unwrap(), b"keep");
        fs::remove_file(&dst).unwrap();

        // A replacement that cannot be read: the partial `dst` is removed.
        let missing = vec![(b"b.flac".to_vec(), dir.path().join("missing"))];
        assert!(matches!(rewrite(&src, &dst, &missing), Err(Error::Io(_))));
        assert!(!dst.exists());

        // Two members with the same name.
        let mut b = bytes.clone();
        rename(&mut b, b"c.flac", b"b.flac");
        let dup = put(dir.path(), "dup.zip", &b);
        assert!(matches!(rewrite(&dup, &dst, &one("b.flac")), Err(Error::Invalid(_))));
        assert!(!dst.exists());

        // An encrypted member cannot be replaced, but is carried over.
        let mut b = bytes.clone();
        patch_headers(&mut b, b"b.flac", |h, central| h[if central { 8 } else { 6 }] |= FLAG_ENCRYPTED as u8);
        let locked = put(dir.path(), "locked.zip", &b);
        assert!(matches!(rewrite(&locked, &dst, &one("b.flac")), Err(Error::Unsupported(_))));
        assert!(!dst.exists());
        rewrite(&locked, &dst, &one("a.flac")).unwrap();
        check(&dst, &one("a.flac")).unwrap();
        assert_eq!(spans(&locked)[1], spans(&dst)[1]);
        fs::remove_file(&dst).unwrap();

        // A method other than stored or deflated.
        let mut b = bytes.clone();
        patch_headers(&mut b, b"c.flac", |h, central| {
            let at = if central { 10 } else { 8 };
            h[at..at + 2].copy_from_slice(&12u16.to_le_bytes());
        });
        let bzip = put(dir.path(), "bzip.zip", &b);
        assert!(matches!(rewrite(&bzip, &dst, &one("c.flac")), Err(Error::Unsupported(_))));
        assert!(!dst.exists());

        // Several disks.
        let mut b = bytes.clone();
        let end = b.windows(4).rposition(|w| w == END_SIG.to_le_bytes()).unwrap();
        b[end + 4] = 1;
        let split = put(dir.path(), "split.zip", &b);
        assert!(matches!(rewrite(&split, &dst, &one("a.flac")), Err(Error::Unsupported(_))));

        // Not a ZIP.
        let junk = put(dir.path(), "junk.zip", &noise(5000, 22));
        assert!(matches!(rewrite(&junk, &dst, &one("a.flac")), Err(Error::Encoding(_))));
        assert!(!dst.exists());
    }

    #[test]
    fn check_finds_bad_results() {
        let dir = tempfile::tempdir().unwrap();
        let members: Vec<Member> =
            vec![("a.flac", noise(1000, 23), STORE, false), ("b.flac", noise(1000, 24), STORE, false)];
        let src = put(dir.path(), "src.zip", &zip_bytes(&members, ""));
        let new = put(dir.path(), "new", &noise(1234, 25));
        let replace = vec![(b"a.flac".to_vec(), new.clone())];
        let dst = rewrite_ok(&src, dir.path(), "dst.zip", &replace);

        // The wrong bytes, a name not there, a name twice.
        let other = put(dir.path(), "other", &noise(1234, 26));
        assert!(matches!(check(&dst, &[(b"a.flac".to_vec(), other)]), Err(Error::Verify(_))));
        let short = put(dir.path(), "short", &fs::read(&new).unwrap()[..1000]);
        assert!(matches!(check(&dst, &[(b"a.flac".to_vec(), short)]), Err(Error::Verify(_))));
        assert!(matches!(check(&dst, &[(b"zzz".to_vec(), new.clone())]), Err(Error::Invalid(_))));
        assert!(matches!(check(&dst, &[replace.clone(), replace.clone()].concat()), Err(Error::Invalid(_))));

        // A flipped byte in an unchanged member fails its CRC.
        let data_at = {
            let mut a = zip::ZipArchive::new(File::open(&dst).unwrap()).unwrap();
            a.by_index_raw(1).unwrap().data_start().unwrap() as usize
        };
        let mut bytes = fs::read(&dst).unwrap();
        bytes[data_at + 10] ^= 0x40;
        let bad = put(dir.path(), "bad.zip", &bytes);
        assert!(matches!(check(&bad, &[]), Err(Error::Verify(_))));
        assert!(matches!(check(&bad, &replace), Err(Error::Verify(_))));
        check(&dst, &replace).unwrap();
    }

    #[test]
    fn values_past_4_gib() {
        let e = Entry {
            made_by: 0x031E,
            needed: 20,
            flags: 0,
            method: STORED,
            time: 1,
            date: 2,
            crc: 3,
            raw_csize: 10,
            raw_size: 10,
            raw_disk: 0,
            raw_offset: 0,
            internal: 0,
            external: 0,
            name: b"x.flac".to_vec(),
            extra: vec![0x55, 0x54, 1, 0, 7],
            comment: b"note".to_vec(),
            csize: 10,
            size: 10,
            disk: 0,
            offset: 0,
            zip64: false,
        };
        let back = |e: &Entry, p: Placed| {
            let rec = central_record(e, &p).unwrap();
            let mut r = Fields::new(&rec);
            let back = read_entry(&mut r, 0).unwrap();
            assert_eq!(r.at, rec.len());
            assert_eq!((back.offset, back.size, back.csize, back.crc), (p.offset, p.size, p.csize, p.crc));
            assert_eq!((&back.name, &back.comment), (&e.name, &e.comment));
            back
        };
        let small = Placed { offset: 100, crc: 3, size: 10, csize: 10, flags: 0 };
        let far = 5u64 << 30;

        // Small values: the extra field stays as it was.
        let b = back(&e, small);
        assert!(!b.zip64);
        assert_eq!((b.extra, b.needed), (e.extra.clone(), 20));

        // An offset past 4 GiB: in a ZIP64 record put first, the other record kept.
        let b = back(&e, Placed { offset: far, ..small });
        assert!(b.zip64);
        assert_eq!((b.raw_offset, b.raw_size, b.raw_csize, b.needed), (MAX32, 10, 10, 45));
        assert_eq!(b.extra[..4], [1, 0, 8, 0]);
        assert_eq!(b.extra[12..], e.extra[..]);

        // That entry moved back below 4 GiB keeps its record, with the offset in it.
        let b = back(&b, small);
        assert_eq!((b.zip64, b.raw_offset, b.raw_size), (true, MAX32, 10));
        assert_eq!(find_zip64(&b.extra).unwrap().len(), 8);

        // Sizes past 4 GiB: both sizes in the record.
        let b = back(&e, Placed { size: 6 << 30, csize: far, ..small });
        assert_eq!((b.raw_size, b.raw_csize, b.raw_offset), (MAX32, MAX32, 100));
        assert_eq!(find_zip64(&b.extra).unwrap().len(), 16);

        // A local header with sizes in a ZIP64 record, the old record dropped.
        let local = Local {
            needed: 20,
            flags: FLAG_DESCRIPTOR,
            method: DEFLATED,
            time: 1,
            date: 2,
            name: b"x".to_vec(),
            extra: [&[1, 0, 16, 0][..], &[0; 16], &[0x55, 0x54, 1, 0, 7]].concat(),
        };
        let rec = local_record(&local, 9, far, far + 1, true).unwrap();
        assert_eq!(u16::from_le_bytes([rec[4], rec[5]]), 45);
        assert_eq!(u16::from_le_bytes([rec[6], rec[7]]), 0);
        assert_eq!(rec[18..26], [0xFF; 8]);
        let extra = &rec[LOCAL_LEN + 1..];
        assert_eq!(find_zip64(extra).unwrap(), [far.to_le_bytes(), (far + 1).to_le_bytes()].concat());
        assert_eq!(split_extra(extra).0.len(), 2);
        let rec = local_record(&local, 9, 10, 12, false).unwrap();
        assert_eq!(rec[LOCAL_LEN + 1..], [0x55, 0x54, 1, 0, 7]);

        // A central directory past 4 GiB: ZIP64 end records, the marker in the old record.
        let end = End {
            raw_disk: 0,
            raw_cd_disk: 0,
            raw_entries: 2,
            raw_cd_size: 100,
            raw_cd_offset: 1000,
            comment: b"c".to_vec(),
            trailing: (0, 0),
            zip64: None,
        };
        assert_eq!(end_records(&end, 2, 1000, 100, 1100).unwrap().len(), END_LEN + 1);
        let rec = end_records(&end, 2, far, 100, far + 100).unwrap();
        assert_eq!(rec.len(), END64_LEN + LOCATOR_LEN + END_LEN + 1);
        assert_eq!(rec[..4], END64_SIG.to_le_bytes());
        assert_eq!(rec[48..56], far.to_le_bytes());
        assert_eq!(rec[END64_LEN..END64_LEN + 4], LOCATOR_SIG.to_le_bytes());
        assert_eq!(rec[END64_LEN + 8..END64_LEN + 16], (far + 100).to_le_bytes());
        let eocd = &rec[END64_LEN + LOCATOR_LEN..];
        assert_eq!(eocd[8..10], 2u16.to_le_bytes());
        assert_eq!(eocd[12..16], 100u32.to_le_bytes());
        assert_eq!(eocd[16..20], [0xFF; 4]);
        assert!(deflate_bound(u64::from(MAX32) - 1000) > u64::from(MAX32));
    }
}
