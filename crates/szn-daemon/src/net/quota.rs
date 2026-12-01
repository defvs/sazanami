//! Feed quotas at sync time (SPEC §6): the store that `szn-net` syncs into, which stops taking an author's entries
//! once the author is at a quota.
//!
//! The sync loop asks only the authors under their quotas ([`QuotaEntries::refresh`] counts them exactly before
//! each round). Within a round, this wrapper counts what it stores per author, so that a peer sending a whole large
//! feed at once cannot take an author far past the entry or per-day limit: once the count reaches the limit, the
//! author's further entries are not stored (they read as already known, so the sync goes on with other authors).
//! What the node holds is kept; status shows the authors at a quota.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use szn_model::codec::decode_envelope;
use szn_model::{
    EntryBundle, EntryId, EntryState, EntryStore, FindPage, FindQuery, InsertOutcome, PublicKey, Result, SignedEntry,
    SyncItem,
};
use szn_store::{QuotaUse, Store};

const DAY_MS: u64 = 86_400_000;

/// Room left for one author until the next refresh.
#[derive(Clone, Debug)]
struct Room {
    entries: u64,
    per_day: u64,
    days: HashMap<u64, u64>,
}

/// The entry store as `szn-net` sees it: the node's store, with quotas.
pub struct QuotaEntries {
    store: Arc<Store>,
    room: Mutex<HashMap<PublicKey, Room>>,
    full: Mutex<Vec<QuotaUse>>,
}

impl QuotaEntries {
    /// Wraps the store. Call [`QuotaEntries::refresh`] before syncing.
    pub fn new(store: Arc<Store>) -> Self {
        Self { store, room: Mutex::new(HashMap::new()), full: Mutex::new(Vec::new()) }
    }

    /// Counts what each replicated author uses and returns the authors to sync now (those under their quotas).
    pub fn refresh(&self) -> Result<Vec<PublicKey>> {
        let uses = self.store.replicated()?;
        let mut room = HashMap::new();
        let mut full = Vec::new();
        let mut authors = Vec::new();
        for u in uses {
            if u.full() {
                full.push(u);
                continue;
            }
            authors.push(u.author);
            if let Some(q) = u.quota {
                room.insert(
                    u.author,
                    Room { entries: q.entries - u.entries, per_day: q.per_day, days: HashMap::new() },
                );
            }
        }
        *self.room.lock().unwrap_or_else(|e| e.into_inner()) = room;
        *self.full.lock().unwrap_or_else(|e| e.into_inner()) = full;
        Ok(authors)
    }

    /// The authors at or over a quota at the last refresh.
    pub fn full(&self) -> Vec<QuotaUse> {
        self.full.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Whether one more entry of this author fits; counts it if so.
    fn take(&self, author: &PublicKey, ts: u64) -> bool {
        let full = self.full.lock().unwrap_or_else(|e| e.into_inner());
        if full.iter().any(|u| u.author == *author) {
            return false;
        }
        drop(full);
        let mut room = self.room.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = room.get_mut(author) else { return true };
        let day = r.days.entry(ts / DAY_MS).or_insert(0);
        if r.entries == 0 || *day >= r.per_day {
            return false;
        }
        r.entries -= 1;
        *day += 1;
        true
    }
}

impl EntryStore for QuotaEntries {
    fn state(&self, id: &EntryId) -> Result<EntryState> {
        self.store.state(id)
    }

    fn get(&self, id: &EntryId) -> Result<Option<SignedEntry>> {
        EntryStore::get(&*self.store, id)
    }

    fn insert(&self, entry: &SignedEntry) -> Result<InsertOutcome> {
        // Key entries (device, revoke) always go in: other entries depend on them.
        if let Ok(env) = decode_envelope(&entry.entry_bytes)
            && !szn_model::validity::root_signed(&env.type_name)
            && self.store.state(&EntryId(*blake3::hash(&entry.entry_bytes).as_bytes()))? == EntryState::Unknown
            && !self.take(&env.author, env.ts)
        {
            return Ok(InsertOutcome::Known);
        }
        self.store.insert(entry)
    }

    fn sync_items(&self, authors: &[PublicKey]) -> Result<Vec<SyncItem>> {
        self.store.sync_items(authors)
    }

    fn bundle(&self, ids: &[EntryId]) -> Result<EntryBundle> {
        self.store.bundle(ids)
    }

    fn find(&self, query: &FindQuery) -> Result<FindPage> {
        self.store.find(query)
    }
}
