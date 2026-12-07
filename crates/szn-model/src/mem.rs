//! In-memory implementations of the shared traits, for tests in other crates (feature `test-util`).
//!
//! They keep data in maps behind a mutex and do no validation beyond hashing. [`MemEntryStore`] cannot decode
//! entries itself: it takes a function that extracts what it needs ([`EntryMeta`]), so that `szn-net` can test with a
//! stand-in before the real decoder exists, and with the real one after.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::audio::{PieceAudio, PieceSource, TrackHolding};
use crate::entry::SignedEntry;
use crate::error::Result;
use crate::id::{BlobHash, ContentId, EntryId, PcmId, PublicKey};
use crate::store::{
    Announce, AnnounceSource, BlobStore, EntryBundle, EntryState, EntryStore, FindKeys, FindPage, FindQuery,
    InsertOutcome, OutboardSlice, OutboardStore, RejectReason, SyncItem,
};

fn slice(data: &[u8], offset: u64, len: u32) -> Vec<u8> {
    let start = (offset as usize).min(data.len());
    let end = start.saturating_add(len as usize).min(data.len());
    data[start..end].to_vec()
}

/// Blobs in a map.
#[derive(Default)]
pub struct MemBlobStore {
    blobs: Mutex<HashMap<BlobHash, Vec<u8>>>,
}

impl MemBlobStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

impl BlobStore for MemBlobStore {
    fn size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        Ok(self.blobs.lock().unwrap().get(hash).map(|b| b.len() as u64))
    }

    fn get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
        Ok(self.blobs.lock().unwrap().get(hash).cloned())
    }

    fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> Result<Option<Vec<u8>>> {
        Ok(self.blobs.lock().unwrap().get(hash).map(|b| slice(b, offset, len)))
    }

    fn put(&self, data: &[u8]) -> Result<BlobHash> {
        let hash = BlobHash(*blake3::hash(data).as_bytes());
        self.blobs.lock().unwrap().insert(hash, data.to_vec());
        Ok(hash)
    }
}

/// Outboards in a map. Does not check roots.
#[derive(Default)]
pub struct MemOutboardStore {
    outboards: Mutex<HashMap<ContentId, (u64, Vec<u8>)>>,
}

impl MemOutboardStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

impl OutboardStore for MemOutboardStore {
    fn outboard(&self, id: &ContentId, offset: u64, len: u32) -> Result<Option<OutboardSlice>> {
        let map = self.outboards.lock().unwrap();
        Ok(map.get(id).map(|(size, ob)| OutboardSlice { size: *size, data: slice(ob, offset, len) }))
    }

    fn put_outboard(&self, id: &ContentId, size: u64, outboard: &[u8]) -> Result<()> {
        self.outboards.lock().unwrap().insert(*id, (size, outboard.to_vec()));
        Ok(())
    }
}

/// A track's holding and the pieces served, by piece number.
type MemTrack = (TrackHolding, HashMap<u32, PieceAudio>);

/// Pieces in a map, as given by the test.
#[derive(Default)]
pub struct MemPieceSource {
    tracks: Mutex<HashMap<PcmId, MemTrack>>,
}

impl MemPieceSource {
    /// An empty source.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets what the source reports for a track and the pieces it serves.
    pub fn insert(&self, pcm_id: PcmId, holding: TrackHolding, pieces: HashMap<u32, PieceAudio>) {
        self.tracks.lock().unwrap().insert(pcm_id, (holding, pieces));
    }
}

impl PieceSource for MemPieceSource {
    fn holding(&self, pcm_id: &PcmId) -> Result<Option<TrackHolding>> {
        Ok(self.tracks.lock().unwrap().get(pcm_id).map(|(h, _)| h.clone()))
    }

    fn piece_audio(&self, pcm_id: &PcmId, k: u32) -> Result<Option<PieceAudio>> {
        Ok(self.tracks.lock().unwrap().get(pcm_id).and_then(|(_, p)| p.get(&k).cloned()))
    }
}

/// What [`MemEntryStore`] needs to know of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryMeta {
    /// The `author`.
    pub author: PublicKey,
    /// The `ts`.
    pub ts: u64,
    /// A `device` or `revoke` entry.
    pub key_entry: bool,
    /// Signed by a device key (so bundles add the author's key entries).
    pub device_signed: bool,
    /// The `pcm_id`s and `toc_id`s the entry mentions, for `find`.
    pub mentions: Vec<[u8; 32]>,
    /// The small blobs that travel with the entry.
    pub small_blobs: Vec<BlobHash>,
}

/// [`EntryMeta`] read with the real decoder ([`crate::codec`]): bytes that fail the size or encoding check are an
/// error; the signature and the validity rules are not checked.
pub fn entry_meta(e: &SignedEntry) -> Result<EntryMeta> {
    let env = crate::codec::decode_envelope(&e.entry_bytes).map_err(|err| crate::Error::Encoding(err.to_string()))?;
    let entry = env.to_entry().ok();
    Ok(EntryMeta {
        author: env.author,
        ts: env.ts,
        key_entry: env.v == 1 && crate::validity::root_signed(&env.type_name),
        device_signed: env.signer != env.author,
        mentions: entry.as_ref().map(crate::refs::mentions).unwrap_or_default(),
        small_blobs: entry.as_ref().map(crate::refs::small_blobs).unwrap_or_default(),
    })
}

type MetaFn = dyn Fn(&SignedEntry) -> Result<EntryMeta> + Send + Sync;

/// Entries in a map. `insert` stores whatever the meta function accepts (an error from it reads as an encoding
/// reject); [`MemEntryStore::mark_invalid`] records invalid IDs.
pub struct MemEntryStore {
    meta: Box<MetaFn>,
    entries: Mutex<BTreeMap<EntryId, (SignedEntry, EntryMeta)>>,
    invalid: Mutex<HashSet<EntryId>>,
    /// Bumped by every change ([`EntryStore::generation`]).
    generation: AtomicU64,
}

impl MemEntryStore {
    /// A store that learns entries' authors, timestamps and references with `meta`.
    pub fn new(meta: impl Fn(&SignedEntry) -> Result<EntryMeta> + Send + Sync + 'static) -> Self {
        Self {
            meta: Box::new(meta),
            entries: Mutex::default(),
            invalid: Mutex::default(),
            generation: AtomicU64::new(0),
        }
    }

    /// Records an ID as invalid (and drops the entry if held).
    pub fn mark_invalid(&self, id: EntryId) {
        self.entries.lock().unwrap().remove(&id);
        self.invalid.lock().unwrap().insert(id);
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// Number of held entries.
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }

    /// Whether no entry is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn bundle_of(&self, ids: impl IntoIterator<Item = EntryId>) -> EntryBundle {
        let map = self.entries.lock().unwrap();
        let mut bundle = EntryBundle::default();
        let mut authors = Vec::new();
        let mut blobs = Vec::new();
        for id in ids {
            if let Some((e, m)) = map.get(&id) {
                bundle.entries.push(e.clone());
                blobs.extend(m.small_blobs.iter().copied());
                if m.device_signed && !authors.contains(&m.author) {
                    authors.push(m.author);
                }
            }
        }
        for (e, m) in map.values() {
            if m.key_entry && authors.contains(&m.author) {
                bundle.key_entries.push(e.clone());
                blobs.extend(m.small_blobs.iter().copied());
            }
        }
        let mut seen = HashSet::new();
        bundle.blobs = blobs.into_iter().filter(|b| seen.insert(*b)).collect();
        bundle
    }
}

impl EntryStore for MemEntryStore {
    fn state(&self, id: &EntryId) -> Result<EntryState> {
        Ok(if self.invalid.lock().unwrap().contains(id) {
            EntryState::Invalid
        } else if self.entries.lock().unwrap().contains_key(id) {
            EntryState::Held
        } else {
            EntryState::Unknown
        })
    }

    fn get(&self, id: &EntryId) -> Result<Option<SignedEntry>> {
        Ok(self.entries.lock().unwrap().get(id).map(|(e, _)| e.clone()))
    }

    fn insert(&self, entry: &SignedEntry) -> Result<InsertOutcome> {
        let id = EntryId(*blake3::hash(&entry.entry_bytes).as_bytes());
        if self.state(&id)? != EntryState::Unknown {
            return Ok(InsertOutcome::Known);
        }
        let Ok(meta) = (self.meta)(entry) else {
            return Ok(InsertOutcome::Rejected(RejectReason::Encoding));
        };
        self.entries.lock().unwrap().insert(id, (entry.clone(), meta));
        self.generation.fetch_add(1, Ordering::Release);
        Ok(InsertOutcome::Stored)
    }

    fn generation(&self) -> Option<u64> {
        Some(self.generation.load(Ordering::Acquire))
    }

    fn sync_items(&self, authors: &[PublicKey]) -> Result<Vec<SyncItem>> {
        let map = self.entries.lock().unwrap();
        let mut items: Vec<SyncItem> = map
            .iter()
            .filter(|(_, (_, m))| authors.contains(&m.author))
            .map(|(id, (_, m))| SyncItem { ts: m.ts, id: *id })
            .collect();
        items.sort();
        Ok(items)
    }

    fn bundle(&self, ids: &[EntryId]) -> Result<EntryBundle> {
        Ok(self.bundle_of(ids.iter().copied()))
    }

    /// Matches in ID order, `authors_first` first; the cursor is the number of matches already returned (u64 LE).
    fn find(&self, query: &FindQuery) -> Result<FindPage> {
        let wanted: Vec<[u8; 32]> = match &query.keys {
            FindKeys::Tracks(ids) => ids.iter().map(|i| i.0).collect(),
            FindKeys::Tocs(ids) => ids.iter().map(|i| i.0).collect(),
        };
        let mut matches: Vec<(bool, EntryId)> = {
            let map = self.entries.lock().unwrap();
            map.iter()
                .filter(|(_, (_, m))| m.mentions.iter().any(|x| wanted.contains(x)))
                .map(|(id, (_, m))| (!query.authors_first.contains(&m.author), *id))
                .collect()
        };
        matches.sort();
        let skip = match &query.cursor {
            Some(c) => {
                u64::from_le_bytes(c.as_slice().try_into().map_err(|_| crate::Error::Encoding("bad cursor".into()))?)
                    as usize
            }
            None => 0,
        };
        let page: Vec<EntryId> = matches.iter().skip(skip).take(query.limit as usize).map(|(_, id)| *id).collect();
        let next = skip + page.len();
        let cursor = (next < matches.len()).then(|| (next as u64).to_le_bytes().to_vec());
        Ok(FindPage { bundle: self.bundle_of(page), cursor })
    }
}

/// A fixed list of announces.
#[derive(Default)]
pub struct MemAnnounceSource {
    /// What `announces` returns.
    pub announces: Mutex<Vec<Announce>>,
}

impl AnnounceSource for MemAnnounceSource {
    fn announces(&self) -> Result<Vec<Announce>> {
        Ok(self.announces.lock().unwrap().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{Signature, TocId};

    /// A stand-in entry format for the test: author (32) || ts (8, LE) || key flag (1) || mentioned ids (32 each).
    fn meta(e: &SignedEntry) -> Result<EntryMeta> {
        let b = &e.entry_bytes;
        if b.len() < 41 || !(b.len() - 41).is_multiple_of(32) {
            return Err(crate::Error::Encoding("short".into()));
        }
        Ok(EntryMeta {
            author: PublicKey(b[..32].try_into().unwrap()),
            ts: u64::from_le_bytes(b[32..40].try_into().unwrap()),
            key_entry: b[40] == 1,
            device_signed: b[40] == 0,
            mentions: b[41..].chunks(32).map(|c| c.try_into().unwrap()).collect(),
            small_blobs: vec![],
        })
    }

    fn entry(author: u8, ts: u64, key: bool, mentions: &[[u8; 32]]) -> SignedEntry {
        let mut b = vec![author; 32];
        b.extend(ts.to_le_bytes());
        b.push(key as u8);
        mentions.iter().for_each(|m| b.extend(m));
        SignedEntry { entry_bytes: b, sig: Signature([0; 64]) }
    }

    #[test]
    fn entry_store() {
        let s = MemEntryStore::new(meta);
        let dev = entry(1, 5, true, &[]);
        let rel = entry(1, 7, false, &[[9; 32]]);
        let other = entry(2, 6, false, &[[9; 32]]);
        for e in [&dev, &rel, &other] {
            assert_eq!(s.insert(e).unwrap(), InsertOutcome::Stored);
        }
        assert_eq!(s.insert(&rel).unwrap(), InsertOutcome::Known);
        let bad = SignedEntry { entry_bytes: vec![1], sig: Signature([0; 64]) };
        assert_eq!(s.insert(&bad).unwrap(), InsertOutcome::Rejected(RejectReason::Encoding));
        assert_eq!(s.sync_items(&[PublicKey([1; 32])]).unwrap().iter().map(|i| i.ts).collect::<Vec<_>>(), [5, 7]);

        let q = FindQuery {
            keys: FindKeys::Tocs(vec![TocId([9; 32])]),
            authors_first: vec![PublicKey([2; 32])],
            cursor: None,
            limit: 1,
        };
        let p1 = s.find(&q).unwrap();
        assert_eq!(p1.bundle.entries, std::slice::from_ref(&other));
        assert!(p1.bundle.key_entries.is_empty());
        let p2 = s.find(&FindQuery { cursor: p1.cursor, ..q }).unwrap();
        assert_eq!(p2.bundle.entries, std::slice::from_ref(&rel));
        assert_eq!(p2.bundle.key_entries, [dev]);
        assert_eq!(p2.cursor, None);

        let id = EntryId(*blake3::hash(&rel.entry_bytes).as_bytes());
        s.mark_invalid(id);
        assert_eq!(s.state(&id).unwrap(), EntryState::Invalid);
        assert_eq!(s.insert(&rel).unwrap(), InsertOutcome::Known);
    }

    #[test]
    fn blob_store() {
        let s = MemBlobStore::new();
        let h = s.put(b"hello world").unwrap();
        assert_eq!(h.0, *blake3::hash(b"hello world").as_bytes());
        assert_eq!(s.read(&h, 6, 100).unwrap().unwrap(), b"world");
        assert_eq!(s.read(&h, 20, 1).unwrap().unwrap(), b"");
        assert_eq!(s.size(&h).unwrap(), Some(11));
    }
}
