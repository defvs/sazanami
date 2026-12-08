//! [`StoreLocator`]: library tracks for playback and for serving peers.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use szn_audio::track::{TrackLocation, TrackLocator};
use szn_model::{FileRef, PcmId, Result};
use szn_store::{Shares, Store};

/// ZIP files whose members' compression is remembered.
const ZIPS_KEPT: usize = 256;

struct ZipInfo {
    len: u64,
    mtime: Option<SystemTime>,
    stored: HashMap<Vec<u8>, bool>,
}

/// Finds library tracks by `pcm_id` in the index, best first: FLAC files and stored FLAC members of ZIP files
/// (seekable: a piece is decoded from the nearest frame), then other plain files and stored members, then deflated
/// members (unpacked from their start). Files no longer on disk are left out ([`on_disk`]).
pub struct StoreLocator {
    store: Arc<Store>,
    shares: Shares,
    zips: Mutex<HashMap<PathBuf, ZipInfo>>,
}

impl StoreLocator {
    /// A locator over the index; `shared_only` leaves out folders that are not shared (for serving peers).
    pub fn new(store: Arc<Store>, shared_only: bool) -> Self {
        Self::in_folders(store, Shares::shared_only(shared_only))
    }

    /// A locator over the folders of `shares` (a group's node serves those shared with the group, SPEC §13).
    pub fn in_folders(store: Arc<Store>, shares: Shares) -> Self {
        Self { store, shares, zips: Mutex::new(HashMap::new()) }
    }

    /// Whether a ZIP member is stored without compression; `None` when the ZIP cannot be read.
    fn stored(&self, zip: &Path, raw: &[u8]) -> Option<bool> {
        let m = std::fs::metadata(zip).ok()?;
        let (len, mtime) = (m.len(), m.modified().ok());
        let mut zips = self.zips.lock().unwrap();
        if let Some(z) = zips.get(zip)
            && (z.len, z.mtime) == (len, mtime)
        {
            return z.stored.get(raw).copied();
        }
        let mut za = zip::ZipArchive::new(BufReader::new(File::open(zip).ok()?)).ok()?;
        let mut stored = HashMap::new();
        for i in 0..za.len() {
            let Ok(f) = za.by_index_raw(i) else { continue };
            stored.insert(f.name_raw().to_vec(), f.compression() == zip::CompressionMethod::Stored);
        }
        let answer = stored.get(raw).copied();
        if zips.len() >= ZIPS_KEPT {
            zips.clear();
        }
        zips.insert(zip.to_path_buf(), ZipInfo { len, mtime, stored });
        answer
    }

    fn rank(&self, file: &FileRef) -> u8 {
        let flac = |name: &[u8]| name.len() >= 5 && name[name.len() - 5..].eq_ignore_ascii_case(b".flac");
        match file {
            FileRef::Path(p) => {
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("flac")) {
                    0
                } else {
                    1
                }
            }
            FileRef::ZipMember { zip, raw_name } => match self.stored(zip, raw_name) {
                Some(true) if flac(raw_name) => 0,
                Some(true) => 1,
                Some(false) => 2,
                None => 3,
            },
        }
    }
}

/// Whether an indexed file (the ZIP for a member) may still be on disk: anything but "not found". The index outlives
/// files deleted from a folder that is now empty, or on a drive that is not mounted (the scan keeps it then).
pub fn on_disk(file: &FileRef) -> bool {
    let path = match file {
        FileRef::Path(p) => p,
        FileRef::ZipMember { zip, .. } => zip,
    };
    !matches!(std::fs::metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Whether the library holds a track in a file that is still there.
pub fn held(store: &Store, pcm_id: &PcmId) -> Result<bool> {
    Ok(store.locations(pcm_id, false)?.iter().any(|(file, _)| on_disk(file)))
}

impl TrackLocator for StoreLocator {
    fn locate(&self, pcm_id: &PcmId) -> Result<Vec<TrackLocation>> {
        let mut found: Vec<(u8, TrackLocation)> = self
            .store
            .locations_in(pcm_id, self.shares)?
            .into_iter()
            .filter(|(file, _)| on_disk(file))
            .map(|(file, t)| {
                let rank = self.rank(&file);
                (rank, TrackLocation { file, start: t.start, frames: t.frames, format: t.format })
            })
            .collect();
        found.sort_by_key(|(r, _)| *r);
        Ok(found.into_iter().map(|(_, t)| t).collect())
    }

    /// The index alone (a shared folder for serving), without looking at the disk.
    fn vouches(&self, pcm_id: &PcmId) -> Result<bool> {
        self.store.holds_track_in(pcm_id, self.shares)
    }
}
