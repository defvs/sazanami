//! `/szn/feed/1` messages from peers: the responder (`reconcile` on any message, session and authors) and the
//! initiator (a peer's reply to our first message) never panic.

#![no_main]

use std::sync::OnceLock;
use std::time::Instant;

use libfuzzer_sys::fuzz_target;
use libp2p::PeerId;
use negentropy::{Id, Negentropy};
use szn_model::mem::{EntryMeta, MemEntryStore};
use szn_model::{EntryStore, PublicKey, Signature, SignedEntry, SyncItem};
use szn_net::feed::{FeedSessions, storage};
use szn_net::limits::FRAME_SIZE_LIMIT;
use szn_net::wire::Fixed;

fn meta(e: &SignedEntry) -> szn_model::Result<EntryMeta> {
    let b = &e.entry_bytes;
    Ok(EntryMeta {
        author: PublicKey(b[..32].try_into().unwrap()),
        ts: u64::from_le_bytes(b[32..40].try_into().unwrap()),
        key_entry: false,
        device_signed: false,
        mentions: vec![],
        small_blobs: vec![],
    })
}

struct State {
    store: MemEntryStore,
    items: Vec<SyncItem>,
    sessions: FeedSessions,
    peer: PeerId,
}

fn state() -> &'static State {
    static S: OnceLock<State> = OnceLock::new();
    S.get_or_init(|| {
        let store = MemEntryStore::new(meta);
        for i in 0..3_000u64 {
            let mut b = vec![(i % 2 + 1) as u8; 32];
            b.extend((i * 7 % 1_000).to_le_bytes());
            b.extend(i.to_le_bytes());
            store.insert(&SignedEntry { entry_bytes: b, sig: Signature([0; 64]) }).unwrap();
        }
        let items = store.sync_items(&[PublicKey([1; 32]), PublicKey([2; 32])]).unwrap();
        State { store, items, sessions: FeedSessions::default(), peer: PeerId::random() }
    })
}

fuzz_target!(|data: &[u8]| {
    let Some((&sel, msg)) = data.split_first() else { return };
    let s = state();
    if sel & 1 == 0 {
        let authors = match (sel >> 1) % 3 {
            0 => vec![Fixed([1; 32])],
            1 => vec![Fixed([1; 32]), Fixed([2; 32])],
            _ => vec![],
        };
        let _ = s.sessions.reconcile(&s.store, s.peer, (sel >> 3) as u64, &authors, msg, Instant::now());
    } else {
        let set = &s.items[..s.items.len() / (1 + (sel >> 1) as usize % 4)];
        let mut neg = Negentropy::owned(storage(set).unwrap(), FRAME_SIZE_LIMIT).unwrap();
        let _ = neg.initiate().unwrap();
        let (mut have, mut need): (Vec<Id>, Vec<Id>) = (Vec::new(), Vec::new());
        if let Ok(Some(next)) = neg.reconcile_with_ids(msg, &mut have, &mut need) {
            assert!(next.len() as u64 <= FRAME_SIZE_LIMIT);
        }
    }
});
