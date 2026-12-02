//! `/szn/feed/1` and `/szn/recs/1`: sync of 10,000+ entries both ways, session limits, the `entries.json` vectors
//! through both protocols unchanged, and `Find` paging.

use std::collections::HashSet;

use negentropy::Negentropy;
use szn_model::{BlobStore, EntryStore, FindKeys, InsertOutcome, PcmId, PublicKey, Signature, SignedEntry};
use szn_net::feed::storage;
use szn_net::limits::FRAME_SIZE_LIMIT;
use szn_net::wire::{Bytes, FeedRequest, FeedResponse, Fixed, H32, Refusal, WireEntry, encode};
use szn_net::{Request, Response};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(sync_both_ways, feed_sync);
over_all_nets!(session_limits, session_limits_scenario);
over_all_nets!(entries_vectors, entries_vectors_scenario);
over_all_nets!(find_paging, find_paging_scenario);

/// 12,000 entries of three authors: A lacks every 7th, B every 5th. After A syncs from B and B from A, both hold
/// the union (11,657), and no message exceeded `frame_size_limit`.
async fn feed_sync(net: Net) {
    let a = TestNode::start(net, "feed-a").await;
    let b = TestNode::start(net, "feed-b").await;
    let authors: Vec<[u8; 32]> = (1..=3u8).map(|x| [x; 32]).collect();
    for i in 0..12_000u64 {
        let e = standin(authors[(i % 3) as usize], 1_000 + i, false, i, &[]);
        if i % 7 != 0 {
            a.entries.insert(&e).unwrap();
        }
        if i % 5 != 0 {
            b.entries.insert(&e).unwrap();
        }
    }
    assert_eq!((a.entries.inner.len(), b.entries.inner.len()), (10_285, 9_600));
    a.connect(&b).await;
    let keys: Vec<PublicKey> = authors.iter().map(|a| PublicKey(*a)).collect();
    let t0 = std::time::Instant::now();
    let ra = a.node.sync_feed(b.id(), keys.clone()).await.unwrap();
    let rb = b.node.sync_feed(a.id(), keys.clone()).await.unwrap();
    let took = t0.elapsed();
    assert_eq!((ra.need, ra.stored), (1_372, 1_372));
    assert_eq!((rb.need, rb.stored), (2_057, 2_057));
    assert_eq!(a.entries.inner.len(), 11_657);
    assert_eq!(b.entries.inner.len(), 11_657);
    for r in [&ra, &rb] {
        assert!(r.max_sent as u64 <= FRAME_SIZE_LIMIT, "{r:?}");
        assert!(r.max_received as u64 <= FRAME_SIZE_LIMIT, "{r:?}");
        assert!(r.rounds >= 2, "a set this size takes more than one round: {r:?}");
    }
    let again = a.node.sync_feed(b.id(), keys).await.unwrap();
    assert_eq!((again.need, again.have), (0, 0));
    eprintln!(
        "[{}] feed sync: A<-B rounds {} max sent/received {}/{} gets {}; B<-A rounds {} max {}/{} gets {}; {:?}",
        net.name(),
        ra.rounds,
        ra.max_sent,
        ra.max_received,
        ra.gets,
        rb.rounds,
        rb.max_sent,
        rb.max_received,
        rb.gets,
        took
    );
    a.stop().await;
    b.stop().await;
}

fn reconcile(session: u64, authors: Vec<H32>, msg: Vec<u8>) -> Request {
    Request::Feed(FeedRequest::Reconcile { session, authors, msg: Bytes(msg), types: None })
}

async fn feed_answer(n: &TestNode, to: &TestNode, req: Request) -> FeedResponse {
    match n.node.request(to.id(), req).await.unwrap() {
        Response::Feed(r) => r,
        other => panic!("{other:?}"),
    }
}

/// Over the network: 8 sessions per peer, the 9th refused; a session ID reused with other authors restarts it;
/// 1,001 authors and a message over `frame_size_limit` are refused; then a sync still works.
async fn session_limits_scenario(net: Net) {
    let a = TestNode::start(net, "sess-a").await;
    let b = TestNode::start(net, "sess-b").await;
    for i in 0..100 {
        a.entries.insert(&standin([1; 32], i, false, i, &[])).unwrap();
        a.entries.insert(&standin([2; 32], i, false, i, &[])).unwrap();
    }
    b.connect(&a).await;
    let one = vec![Fixed([1; 32])];
    let init = Negentropy::owned(storage(&[]).unwrap(), FRAME_SIZE_LIMIT).unwrap().initiate().unwrap();
    for s in 0..8 {
        match feed_answer(&b, &a, reconcile(s, one.clone(), init.clone())).await {
            FeedResponse::Reconcile { session, .. } => assert_eq!(session, s),
            other => panic!("session {s}: {other:?}"),
        }
    }
    assert_eq!(
        feed_answer(&b, &a, reconcile(8, one.clone(), init.clone())).await,
        FeedResponse::Refused(Refusal::SessionLimit)
    );
    assert!(matches!(
        feed_answer(&b, &a, reconcile(3, vec![Fixed([2; 32])], init.clone())).await,
        FeedResponse::Reconcile { session: 3, .. }
    ));
    let many: Vec<H32> = (0..1001u32).map(|i| Fixed(*blake3::hash(&i.to_le_bytes()).as_bytes())).collect();
    assert_eq!(
        feed_answer(&b, &a, reconcile(3, many.clone(), init.clone())).await,
        FeedResponse::Refused(Refusal::AuthorsLimit)
    );
    assert!(matches!(
        feed_answer(&b, &a, reconcile(3, many[..1000].to_vec(), init.clone())).await,
        FeedResponse::Reconcile { .. }
    ));
    assert_eq!(
        feed_answer(&b, &a, reconcile(3, one.clone(), vec![0x61; FRAME_SIZE_LIMIT as usize + 1])).await,
        FeedResponse::Refused(Refusal::FrameLimit)
    );
    assert_eq!(
        feed_answer(&b, &a, reconcile(3, one.clone(), vec![0x01, 0x02])).await,
        FeedResponse::Refused(Refusal::BadRequest)
    );
    // A real sync reuses the IDs and restarts those sessions.
    let r = b.node.sync_feed(a.id(), vec![PublicKey([1; 32]), PublicKey([2; 32])]).await.unwrap();
    assert_eq!(r.stored, 200);
    a.stop().await;
    b.stop().await;
}

struct Vector {
    entry: SignedEntry,
    wire: Vec<u8>,
}

fn vectors() -> (PublicKey, Vec<Vector>, Vec<Vec<u8>>) {
    let v = szn_vectors::load("entries.json");
    let root = PublicKey(szn_vectors::bytes(&v["keys"]["root"]).try_into().unwrap());
    let entries = szn_vectors::array(&v["entries"])
        .iter()
        .map(|e| Vector {
            entry: SignedEntry {
                entry_bytes: szn_vectors::bytes(&e["entry_bytes"]),
                sig: Signature(szn_vectors::bytes(&e["sig"]).try_into().unwrap()),
            },
            wire: szn_vectors::bytes(&e["wire"]),
        })
        .collect();
    let blobs = szn_vectors::array(&v["blobs"]).iter().map(|b| szn_vectors::bytes(&b["bytes"])).collect();
    (root, entries, blobs)
}

/// The `entries.json` vectors go through `/szn/feed/1` (reconcile and get) and `/szn/recs/1` byte for byte.
async fn entries_vectors_scenario(net: Net) {
    let (root, vecs, blobs) = vectors();
    let a = TestNode::builder(net, "vec-a").meta(vector_meta).start().await;
    let b = TestNode::builder(net, "vec-b").meta(vector_meta).start().await;
    let c = TestNode::builder(net, "vec-c").meta(vector_meta).start().await;
    for v in &vecs {
        assert_eq!(a.entries.insert(&v.entry).unwrap(), InsertOutcome::Stored);
    }
    for bl in &blobs {
        a.blobs.put(bl).unwrap();
    }
    b.connect(&a).await;
    c.connect(&a).await;

    // Feed sync: B ends with the same bytes, and the small files of the release.
    let r = b.node.sync_feed(a.id(), vec![root]).await.unwrap();
    assert_eq!(r.stored, vecs.len());
    for v in &vecs {
        let got = b.entries.get(&entry_id(&v.entry)).unwrap().expect("synced");
        assert_eq!(got, v.entry);
        assert_eq!(encode(&WireEntry(got)), v.wire);
    }
    assert_eq!(r.blobs, 5, "log, cue, playlist, tags and thumb travel with the release");

    // A raw get: each entry in the response is the vector's wire array.
    let ids: Vec<H32> = vecs.iter().map(|v| Fixed(entry_id(&v.entry).0)).collect();
    let FeedResponse::Entries { entries, key_entries, .. } =
        feed_answer(&c, &a, Request::Feed(FeedRequest::Get { ids })).await
    else {
        panic!()
    };
    let got: HashSet<Vec<u8>> = entries.into_iter().chain(key_entries).map(|e| encode(&e)).collect();
    for v in &vecs {
        assert!(got.contains(&v.wire));
    }

    // Find by a track of the CD release: the release, its author's key entries, its small files.
    let pcm = PcmId(hex32("532554fa49f59f815f02e2d61d08a0390eafbef90931ea7ad0ab327d12cb1678"));
    let f = c.node.find(a.id(), FindKeys::Tracks(vec![pcm]), vec![], None).await.unwrap();
    let release = vecs.iter().find(|v| f.bundle.entries.first() == Some(&v.entry)).expect("the release is found");
    assert_eq!(encode(&WireEntry(f.bundle.entries[0].clone())), release.wire);
    assert_eq!(f.bundle.entries.len(), 1);
    for k in &f.bundle.key_entries {
        let v = vecs.iter().find(|v| &v.entry == k).expect("a vector key entry");
        assert_eq!(encode(&WireEntry(k.clone())), v.wire);
    }
    assert_eq!(f.bundle.key_entries.len(), 4, "two device and two revoke entries");
    assert_eq!(f.blobs.len(), 5);
    assert!(f.cursor.is_none());
    a.stop().await;
    b.stop().await;
    c.stop().await;
}

fn hex32(s: &str) -> [u8; 32] {
    let b: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect();
    b.try_into().unwrap()
}

/// 450 entries mention a track: pages of 200, 200 and 50 through the cursor, the `authors_first` author first.
async fn find_paging_scenario(net: Net) {
    let a = TestNode::start(net, "find-a").await;
    let b = TestNode::start(net, "find-b").await;
    let x = [7u8; 32];
    let first = [3u8; 32];
    for i in 0..450u64 {
        let author = if i % 9 == 4 { first } else { [(i % 2 + 1) as u8; 32] };
        a.entries.insert(&standin(author, 10 + i, false, i, &[x])).unwrap();
    }
    for i in 0..30u64 {
        a.entries.insert(&standin([1; 32], 5_000 + i, false, i, &[[8; 32]])).unwrap();
    }
    let n_first = (0..450u64).filter(|i| i % 9 == 4).count();
    b.connect(&a).await;
    let mut cursor = None;
    let mut pages = Vec::new();
    let mut all = Vec::new();
    loop {
        let f = b.node.find(a.id(), FindKeys::Tracks(vec![PcmId(x)]), vec![PublicKey(first)], cursor).await.unwrap();
        pages.push(f.bundle.entries.len());
        all.extend(f.bundle.entries);
        cursor = f.cursor;
        if cursor.is_none() {
            break;
        }
        assert!(pages.len() < 10, "the cursor ends");
    }
    assert_eq!(pages, [200, 200, 50]);
    let ids: HashSet<_> = all.iter().map(entry_id).collect();
    assert_eq!(ids.len(), 450);
    let authors: Vec<[u8; 32]> = all.iter().map(|e| e.entry_bytes[..32].try_into().unwrap()).collect();
    assert!(authors[..n_first].iter().all(|a| *a == first), "authors_first entries come first");
    assert!(authors[n_first..].iter().all(|a| *a != first));
    a.stop().await;
    b.stop().await;
}
