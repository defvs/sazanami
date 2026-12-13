//! Shared tests for the storage traits (feature `test-util`): every implementation runs the same functions, the
//! in-memory doubles of [`crate::mem`] here and the SQLite store in `szn-store`.
//!
//! The entries are real signed entries, valid under SPEC §5, so that a validating store accepts them too.

use crate::codec::blob_hash;
use crate::entry::{Device, Entry, EntryBody, SignedEntry};
use crate::id::{BlobHash, EntryId, PcmId, PublicKey, TocId};
use crate::keys::SecretKey;
use crate::release::{
    CdDisc, Container, Digital, Disc, DiscLayout, FileRole, Release, ReleaseFile, ReleaseKind, TocEntry, Track,
};
use crate::store::{
    Announce, AnnounceSource, BlobStore, EntryState, EntryStore, FindKeys, FindQuery, InsertOutcome, RejectReason,
    SyncItem,
};

/// 2026-12-01T12:00:00Z, the `ts` base of the test entries.
pub const T0: u64 = 1_796_126_400_000;

/// An identity with one device, signing test entries.
pub struct TestIdentity {
    /// The root key.
    pub root: SecretKey,
    /// The device key.
    pub device: SecretKey,
}

impl TestIdentity {
    /// The identity whose root and device seeds are `[n; 32]` and `[n + 100; 32]`.
    pub fn new(n: u8) -> Self {
        Self { root: SecretKey::from_seed(&[n; 32]), device: SecretKey::from_seed(&[n.wrapping_add(100); 32]) }
    }

    /// The identity key.
    pub fn key(&self) -> PublicKey {
        self.root.public()
    }

    /// The root-signed `device` entry for the device key.
    pub fn device_entry(&self, ts: u64) -> SignedEntry {
        let e = Entry {
            v: 1,
            author: self.key(),
            signer: self.key(),
            ts,
            body: EntryBody::Device(Device { key: self.device.public(), label: None }),
        };
        self.root.sign_entry(&e).expect("known type")
    }

    /// An entry with this body signed by the device key (or by the root for `device` and `revoke`).
    pub fn sign(&self, ts: u64, body: EntryBody) -> SignedEntry {
        self.sign_in(ts, body, None)
    }

    /// [`TestIdentity::sign`] with a `group` field (SPEC §13).
    pub fn sign_in(&self, ts: u64, body: EntryBody, group: Option<&crate::id::GroupId>) -> SignedEntry {
        let root = body.entry_type().is_some_and(|t| t.signed_by_root());
        let signer = if root { &self.root } else { &self.device };
        let e = Entry { v: 1, author: self.key(), signer: signer.public(), ts, body };
        signer.sign_entry_in(&e, group).expect("known type")
    }
}

/// The ID of a signed entry.
pub fn id_of(e: &SignedEntry) -> EntryId {
    crate::codec::entry_id(&e.entry_bytes)
}

/// A valid one-disc release: a `cd` release with the given TOC LBAs when `toc` is given (one audio track per LBA,
/// lead-out 100 after the last), else a digital release, with tracks `pcm_ids` and the given small files.
pub fn test_release(
    title: &str,
    pcm_ids: &[PcmId],
    toc: Option<&[u32]>,
    files: &[(FileRole, BlobHash, u64)],
) -> Release {
    let cd = toc.map(|lbas| CdDisc {
        toc: lbas.iter().enumerate().map(|(i, &lba)| TocEntry { n: i as u8 + 1, lba, audio: true }).collect(),
        leadout: lbas.last().copied().unwrap_or(0) + 100,
        layout: DiscLayout::Tracks,
        software: None,
        drive: None,
        read_offset: None,
        gap_mode: None,
    });
    let (rate, kind) = if cd.is_some() { (44100, ReleaseKind::Cd) } else { (48000, ReleaseKind::Digital) };
    let tracks = pcm_ids
        .iter()
        .enumerate()
        .map(|(i, p)| Track {
            n: i as u32 + 1,
            pcm_id: *p,
            rate,
            bits: 16,
            channels: 2,
            frames: 1000 + i as u64,
            title: Some(format!("{title} {}", i + 1)),
            artist: None,
            path: Some(format!("{:02}.flac", i + 1)),
            orig: None,
            crc32: None,
            crc32_skip_zero: None,
            ar1: None,
            ar2: None,
        })
        .collect();
    let files = files
        .iter()
        .enumerate()
        .map(|(i, &(role, blob, size))| ReleaseFile {
            path: (!role.pathless()).then(|| format!("file{i}.{}", role.name())),
            role,
            disc: None,
            blob,
            size,
        })
        .collect();
    Release {
        kind,
        folder: title.to_string(),
        container: Some(Container { zip: format!("{title}.zip"), root: None }),
        title: title.to_string(),
        artist: "Artist".into(),
        title_latin: None,
        artist_latin: None,
        catalog: None,
        event: None,
        label: None,
        date: None,
        ids: None,
        claimed_ripper: None,
        comment: None,
        digital: (kind == ReleaseKind::Digital).then(|| Digital {
            store: "Store".into(),
            url: None,
            as_downloaded: false,
        }),
        discs: vec![Disc { n: 1, cd, tracks }],
        files,
        supersedes: None,
    }
}

fn sorted<T: Ord + Clone>(v: &[T]) -> Vec<T> {
    let mut v = v.to_vec();
    v.sort();
    v
}

fn entry_key(e: &SignedEntry) -> EntryId {
    id_of(e)
}

/// The shared `EntryStore` test. `blobs` is where the store looks for small blobs (the same object for a store that
/// implements both traits).
pub fn entry_store(s: &dyn EntryStore, blobs: &dyn BlobStore) {
    let a = TestIdentity::new(1);
    let b = TestIdentity::new(2);
    let log = blobs.put(b"a log").unwrap();
    let thumb = blobs.put(b"a thumbnail").unwrap();
    assert_eq!(log, blob_hash(b"a log"));
    let x = PcmId([0x11; 32]);
    let y = PcmId([0x22; 32]);
    let toc = [0u32, 5000];
    let rel_a = test_release("A", &[x, y], Some(&toc), &[(FileRole::Log, log, 5), (FileRole::Thumb, thumb, 11)]);
    let toc_id: TocId = rel_a.discs[0].cd.as_ref().unwrap().toc_id().unwrap();
    let rel_b = test_release("B", &[PcmId([0x33; 32]), PcmId([0x44; 32])], Some(&toc), &[]);

    let da = a.device_entry(T0);
    let ra = a.sign(T0 + 1, EntryBody::Release(Box::new(rel_a)));
    let db = b.device_entry(T0 + 2);
    let rb = b.sign(T0 + 3, EntryBody::Release(Box::new(rel_b)));
    for e in [&da, &ra, &db, &rb] {
        assert_eq!(s.state(&id_of(e)).unwrap(), EntryState::Unknown);
        assert_eq!(s.insert(e).unwrap(), InsertOutcome::Stored);
        assert_eq!(s.state(&id_of(e)).unwrap(), EntryState::Held);
    }
    assert_eq!(s.insert(&ra).unwrap(), InsertOutcome::Known);
    assert_eq!(s.get(&id_of(&ra)).unwrap().as_ref(), Some(&ra));
    assert_eq!(s.get(&EntryId([0; 32])).unwrap(), None);

    // Bytes that are not an entry are refused and not stored.
    let junk = SignedEntry { entry_bytes: vec![0xa1, 0x61, 0x76], sig: ra.sig };
    assert_eq!(s.insert(&junk).unwrap(), InsertOutcome::Rejected(RejectReason::Encoding));
    assert_eq!(s.state(&id_of(&junk)).unwrap(), EntryState::Unknown);
    let unsorted = SignedEntry { entry_bytes: vec![0xa2, 0x61, 0x76, 0x01, 0x61, 0x61, 0x01], sig: ra.sig };
    assert_eq!(s.insert(&unsorted).unwrap(), InsertOutcome::Rejected(RejectReason::Encoding));

    let item = |e: &SignedEntry, ts| SyncItem { ts, id: id_of(e) };
    assert_eq!(s.sync_items(&[a.key()]).unwrap(), sorted(&[item(&da, T0), item(&ra, T0 + 1)]));
    assert_eq!(
        s.sync_items(&[a.key(), b.key()]).unwrap(),
        sorted(&[item(&da, T0), item(&ra, T0 + 1), item(&db, T0 + 2), item(&rb, T0 + 3)])
    );
    assert!(s.sync_items(&[TestIdentity::new(3).key()]).unwrap().is_empty());

    // A bundle carries the author's key entries and the small blobs.
    let bundle = s.bundle(&[id_of(&ra), EntryId([0; 32])]).unwrap();
    assert_eq!(bundle.entries, std::slice::from_ref(&ra));
    assert_eq!(bundle.key_entries, std::slice::from_ref(&da));
    assert_eq!(sorted(&bundle.blobs), sorted(&[log, thumb]));
    let both = s.bundle(&[id_of(&ra), id_of(&rb)]).unwrap();
    assert_eq!(sorted(&both.entries.iter().map(entry_key).collect::<Vec<_>>()), sorted(&[id_of(&ra), id_of(&rb)]));
    assert_eq!(sorted(&both.key_entries.iter().map(entry_key).collect::<Vec<_>>()), sorted(&[id_of(&da), id_of(&db)]));
    // Key entries asked for by ID come as entries; root-signed entries need no key entries.
    let keys_only = s.bundle(&[id_of(&da)]).unwrap();
    assert_eq!(keys_only.entries, std::slice::from_ref(&da));
    assert!(keys_only.key_entries.is_empty());

    // Find: by track, by TOC, `authors_first` first, paged with the cursor.
    let q = FindQuery { keys: FindKeys::Tracks(vec![x]), authors_first: vec![], cursor: None, limit: 10 };
    let p = s.find(&q).unwrap();
    assert_eq!(p.bundle.entries, std::slice::from_ref(&ra));
    assert_eq!(p.bundle.key_entries, std::slice::from_ref(&da));
    assert_eq!(p.cursor, None);
    let q = FindQuery { keys: FindKeys::Tocs(vec![toc_id]), authors_first: vec![b.key()], cursor: None, limit: 1 };
    let p1 = s.find(&q).unwrap();
    assert_eq!(p1.bundle.entries, std::slice::from_ref(&rb));
    assert_eq!(p1.bundle.key_entries, std::slice::from_ref(&db));
    assert!(p1.cursor.is_some());
    let p2 = s.find(&FindQuery { cursor: p1.cursor.clone(), ..q.clone() }).unwrap();
    assert_eq!(p2.bundle.entries, std::slice::from_ref(&ra));
    assert_eq!(p2.cursor, None);
    let q = FindQuery { authors_first: vec![a.key()], ..q };
    assert_eq!(s.find(&q).unwrap().bundle.entries, std::slice::from_ref(&ra));
    let none = FindQuery { keys: FindKeys::Tocs(vec![TocId([9; 32])]), authors_first: vec![], cursor: None, limit: 10 };
    assert!(s.find(&none).unwrap().bundle.entries.is_empty());
}

/// The shared `BlobStore` test.
pub fn blob_store(s: &dyn BlobStore) {
    let h = s.put(b"hello world").unwrap();
    assert_eq!(h, blob_hash(b"hello world"));
    assert_eq!(s.size(&h).unwrap(), Some(11));
    assert_eq!(s.get(&h).unwrap().as_deref(), Some(b"hello world".as_slice()));
    assert_eq!(s.read(&h, 6, 100).unwrap().as_deref(), Some(b"world".as_slice()));
    assert_eq!(s.read(&h, 0, 5).unwrap().as_deref(), Some(b"hello".as_slice()));
    assert_eq!(s.read(&h, 11, 1).unwrap().as_deref(), Some(b"".as_slice()));
    assert_eq!(s.read(&h, 20, 1).unwrap().as_deref(), Some(b"".as_slice()));
    assert_eq!(s.put(b"hello world").unwrap(), h);
    let missing = BlobHash([7; 32]);
    assert_eq!(s.size(&missing).unwrap(), None);
    assert_eq!(s.get(&missing).unwrap(), None);
    assert_eq!(s.read(&missing, 0, 1).unwrap(), None);
    let empty = s.put(b"").unwrap();
    assert_eq!(empty, blob_hash(b""));
    assert_eq!(s.size(&empty).unwrap(), Some(0));
    assert_eq!(s.get(&empty).unwrap(), Some(vec![]));
    // A blob of 2.5 MiB read by pieces of 1 MiB.
    let big: Vec<u8> = (0..(5u32 << 19)).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let hb = s.put(&big).unwrap();
    assert_eq!(s.size(&hb).unwrap(), Some(big.len() as u64));
    for k in 0..3u64 {
        let piece = s.read(&hb, k << 20, 1 << 20).unwrap().unwrap();
        let start = (k << 20) as usize;
        assert_eq!(piece, big[start..(start + (1 << 20)).min(big.len())]);
    }
    assert_eq!(s.get(&hb).unwrap().unwrap(), big);
    // Stored piece by piece: only pieces that are the blob.
    let other: Vec<u8> = big.iter().map(|b| b ^ 0x5a).collect();
    let ho = blob_hash(&other);
    let mut pieces = |k: u64| Ok(other[(k << 20) as usize..((k + 1) << 20).min(other.len() as u64) as usize].to_vec());
    assert!(s.put_pieces(&BlobHash([8; 32]), other.len() as u64, &mut pieces).is_err());
    assert_eq!(s.size(&BlobHash([8; 32])).unwrap(), None);
    assert!(s.put_pieces(&ho, other.len() as u64 + 1, &mut pieces).is_err());
    assert_eq!(s.size(&ho).unwrap(), None);
    s.put_pieces(&ho, other.len() as u64, &mut pieces).unwrap();
    assert_eq!(s.get(&ho).unwrap().unwrap(), other);
    s.put_pieces(&ho, other.len() as u64, &mut pieces).unwrap();
}

/// The shared `AnnounceSource` test: the source gives `expected`, in any order, without duplicates.
pub fn announce_source(s: &dyn AnnounceSource, expected: &[Announce]) {
    let got = s.announces().unwrap();
    let key = |a: &Announce| format!("{a:?}");
    let mut g: Vec<String> = got.iter().map(key).collect();
    let mut e: Vec<String> = expected.iter().map(key).collect();
    g.sort();
    e.sort();
    let n = g.len();
    g.dedup();
    assert_eq!(g.len(), n, "duplicate announces: {got:?}");
    assert_eq!(g, e);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::{MemAnnounceSource, MemBlobStore, MemEntryStore, entry_meta};
    use crate::store::FeedClass;

    #[test]
    fn mem_entry_store() {
        entry_store(&MemEntryStore::new(entry_meta), &MemBlobStore::new());
    }

    #[test]
    fn mem_blob_store() {
        blob_store(&MemBlobStore::new());
    }

    #[test]
    fn mem_announce_source() {
        let s = MemAnnounceSource::default();
        let list = vec![Announce::Mirror, Announce::Feed { author: PublicKey([1; 32]), class: FeedClass::Own }];
        *s.announces.lock().unwrap() = list.clone();
        announce_source(&s, &list);
    }
}
