//! DHT provider record keys (SPEC §8): `BLAKE3(namespace || id)`.

use libp2p::kad::RecordKey;
use szn_model::{Announce, PublicKey, TocId, VersionId};

/// Namespace of version announces.
pub const NS_VERSION: &str = "szn/v1/version";
/// Namespace of TOC announces.
pub const NS_TOC: &str = "szn/v1/toc";
/// Namespace of feed announces.
pub const NS_FEED: &str = "szn/v1/feed";
/// Namespace (and whole input) of the mirror key.
pub const NS_MIRROR: &str = "szn/v1/mirror";

/// A DHT key: 32 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DhtKey(pub [u8; 32]);

impl DhtKey {
    /// `BLAKE3(namespace || id)`, the namespace as ASCII bytes with no terminator.
    pub fn new(namespace: &str, id: &[u8]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(namespace.as_bytes());
        h.update(id);
        Self(*h.finalize().as_bytes())
    }

    /// The key of a version's swarm.
    pub fn version(id: &VersionId) -> Self {
        Self::new(NS_VERSION, id.as_bytes())
    }

    /// The key of the authors of records with a TOC.
    pub fn toc(id: &TocId) -> Self {
        Self::new(NS_TOC, id.as_bytes())
    }

    /// The key of the holders of an author's feed.
    pub fn feed(author: &PublicKey) -> Self {
        Self::new(NS_FEED, author.as_bytes())
    }

    /// The key of the mirror nodes.
    pub fn mirror() -> Self {
        Self::new(NS_MIRROR, &[])
    }

    /// The key of an announce.
    pub fn of(announce: &Announce) -> Self {
        match announce {
            Announce::Mirror => Self::mirror(),
            Announce::Feed { author, .. } => Self::feed(author),
            Announce::Toc(id) => Self::toc(id),
            Announce::Version { id, .. } => Self::version(id),
        }
    }

    /// As a Kademlia record key.
    pub fn record_key(&self) -> RecordKey {
        RecordKey::new(&self.0)
    }

    /// From a Kademlia record key of 32 bytes.
    pub fn from_record_key(key: &RecordKey) -> Option<Self> {
        key.as_ref().try_into().ok().map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors() {
        let v = szn_vectors::load("dht.json");
        let cases = szn_vectors::array(&v["cases"]);
        assert_eq!(cases.len(), 4);
        for case in cases {
            let ns = szn_vectors::text(&case["namespace"]);
            let id = szn_vectors::bytes(&case["id"]);
            let key = szn_vectors::hash(&case["key"]);
            let ours = match ns {
                NS_VERSION => DhtKey::version(&VersionId(id.clone().try_into().unwrap())),
                NS_TOC => DhtKey::toc(&TocId(id.clone().try_into().unwrap())),
                NS_FEED => DhtKey::feed(&PublicKey(id.clone().try_into().unwrap())),
                NS_MIRROR => {
                    assert!(id.is_empty());
                    DhtKey::mirror()
                }
                other => panic!("unknown namespace {other}"),
            };
            assert_eq!(ours.0, key, "{ns}");
            assert_eq!(DhtKey::new(ns, &id).0, key);
            assert_eq!(DhtKey::from_record_key(&ours.record_key()), Some(ours));
        }
        let of = DhtKey::of(&Announce::Feed {
            author: PublicKey(szn_vectors::hash(&cases[2]["id"])),
            class: szn_model::FeedClass::Own,
        });
        assert_eq!(of.0, szn_vectors::hash(&cases[2]["key"]));
        assert_eq!(DhtKey::of(&Announce::Mirror).0, szn_vectors::hash(&cases[3]["key"]));
    }
}
