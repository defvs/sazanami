//! Listing ZIP archives with their raw member names.

use std::io::{Read, Seek};

use szn_model::Result;

/// One member of a ZIP archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The name exactly as stored in the central directory.
    pub raw_name: Vec<u8>,
    /// Uncompressed size.
    pub size: u64,
    /// Stored without compression.
    pub stored: bool,
    /// A folder entry.
    pub is_dir: bool,
}

/// The members of a ZIP archive in central directory order.
pub fn list(r: impl Read + Seek) -> Result<Vec<Entry>> {
    let mut archive = zip::ZipArchive::new(r).map_err(|e| crate::enc(format!("ZIP: {e}")))?;
    let mut out = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let f = archive.by_index_raw(i).map_err(|e| crate::enc(format!("ZIP: {e}")))?;
        out.push(Entry {
            raw_name: f.name_raw().to_vec(),
            size: f.size(),
            stored: f.compression() == zip::CompressionMethod::Stored,
            is_dir: f.is_dir(),
        });
    }
    Ok(out)
}

/// Reads every member of a ZIP archive in full (checking their CRC-32), returning `(raw name, bytes)`.
pub fn read_all(r: impl Read + Seek) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut archive = zip::ZipArchive::new(r).map_err(|e| crate::enc(format!("ZIP: {e}")))?;
    let mut out = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).map_err(|e| crate::enc(format!("ZIP: {e}")))?;
        let name = f.name_raw().to_vec();
        let mut data = Vec::new();
        f.read_to_end(&mut data)?;
        out.push((name, data));
    }
    Ok(out)
}
