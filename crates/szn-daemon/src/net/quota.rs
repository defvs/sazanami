//! Feed quotas at sync time (SPEC §6): the store that `szn-net` syncs into, which takes only an author's control
//! entries once the author is at its quota, and only its key entries at twice the quota.
//!
//! [`QuotaEntries::refresh`] counts what each replicated author uses before each round and splits the authors by
//! [`SyncScope`]: the sync loop runs full sessions for the authors under their quotas and typed sessions (SPEC §9)
//! for the others, so that the IDs of an over-quota author's other entries are never learned or fetched. Within a
//! round, this wrapper also counts what it stores per author (the entries, the bytes of the small blobs that come with
//! them, and the entries of each day on top of those held that day), so that a peer sending a whole large feed at once
//! cannot take an author far past a limit: entries past the room left are not stored (they read as already known, so
//! the sync goes on with other authors), and an entry that comes while some small-blob room is left goes in with its
//! blobs, even past the limit. The trusted keys charged to one followed author also share the room left in their
//! budget (SPEC §6). What the node holds is kept; status shows the authors near or at a quota.
//!
//! Entries of authors with no room (not replicated at the last refresh) are not taken in a sync: the round did not ask
//! for them, so their author left the replicated feeds since. `Find` answers go in through [`QuotaEntries::lookups`],
//! which stores them in the store's unknown-author cache (SPEC §9).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use szn_model::store::PendingReason;
use szn_model::validity::{CONTROL_TYPES, KEY_TYPES, control, root_signed};
use szn_model::{
    EntryBundle, EntryId, EntryState, EntryStore, FindPage, FindQuery, InsertOutcome, PublicKey, Result, SignedEntry,
    SyncItem,
};
use szn_store::trust::{MAX_KEY_ENTRIES, MAX_PENDING, MAX_PENDING_BYTES};
use szn_store::{Arrival, QuotaLevel, QuotaUse, Status, Store, SyncScope, Take};

const DAY_MS: u64 = 86_400_000;

/// The authors of one sync round, by what is synced of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncPlan {
    /// Every entry (under their quotas, or no quota).
    pub all: Vec<PublicKey>,
    /// Control entries only.
    pub control: Vec<PublicKey>,
    /// `device` and `revoke` entries only.
    pub keys: Vec<PublicKey>,
}

impl SyncPlan {
    /// Every author of the round.
    pub fn len(&self) -> usize {
        self.all.len() + self.control.len() + self.keys.len()
    }

    /// Whether the round has no author.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The sessions to run with each peer: the authors and, for typed sessions, the types.
    pub fn sessions(&self) -> Vec<(Vec<PublicKey>, Option<Vec<String>>)> {
        let typed = |t: &[&str]| Some(t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let mut out = Vec::new();
        for (authors, types) in
            [(&self.all, None), (&self.control, typed(&CONTROL_TYPES)), (&self.keys, typed(&KEY_TYPES))]
        {
            for chunk in authors.chunks(szn_net::limits::AUTHORS_PER_SESSION) {
                out.push((chunk.to_vec(), types.clone()));
            }
        }
        out
    }
}

/// Room left for one replicated author until the next refresh.
#[derive(Clone, Debug)]
struct Room {
    scope: SyncScope,
    /// Entries under the quota.
    entries: u64,
    /// Entries under twice the quota, for control entries.
    control: u64,
    /// Bytes of small blobs under the quota.
    blobs: BlobRoom,
    /// `device` and `revoke` entries under [`MAX_KEY_ENTRIES`].
    keys: u64,
    per_day: u64,
    /// The entries of each UTC day: those held at the refresh, then those taken.
    days: HashMap<u64, u64>,
    /// Entries under [`MAX_PENDING`] whose signer is unknown or revoked, or that broke a validity rule.
    pending: u64,
    /// Their bytes, under [`MAX_PENDING_BYTES`].
    pending_bytes: u64,
    /// The followed author whose budget this trusted key shares, if it does.
    pool: Option<PublicKey>,
}

/// Room left in the budget the trusted keys charged to one followed author share (SPEC §6).
#[derive(Clone, Debug)]
struct PoolRoom {
    /// Entries under the budget.
    entries: u64,
    /// Entries under twice the budget, for control entries.
    control: u64,
    /// Bytes of small blobs under the budget.
    blobs: BlobRoom,
}

/// Room left for bytes of small blobs.
#[derive(Clone, Copy, Debug)]
struct BlobRoom {
    /// Under the limit.
    under: u64,
    /// Under twice the limit, for control entries.
    control: u64,
}

impl BlobRoom {
    const UNLIMITED: BlobRoom = BlobRoom { under: u64::MAX, control: u64::MAX };

    /// The room under `limit` with `used` bytes held.
    fn of(limit: u64, used: u64) -> Self {
        BlobRoom { under: limit.saturating_sub(used), control: limit.saturating_mul(2).saturating_sub(used) }
    }

    fn charge(&mut self, bytes: u64) {
        self.under = self.under.saturating_sub(bytes);
        self.control = self.control.saturating_sub(bytes);
    }
}

/// The room of every replicated author, and of every shared budget.
#[derive(Default)]
struct Rooms {
    authors: HashMap<PublicKey, Room>,
    pools: HashMap<PublicKey, PoolRoom>,
}

impl Room {
    /// The room of an author without a quota (the node's identities): only the pending budget.
    fn unlimited() -> Self {
        Room {
            scope: SyncScope::All,
            entries: u64::MAX,
            control: u64::MAX,
            blobs: BlobRoom::UNLIMITED,
            keys: u64::MAX,
            per_day: u64::MAX,
            days: HashMap::new(),
            pending: MAX_PENDING,
            pending_bytes: MAX_PENDING_BYTES,
            pool: None,
        }
    }

    /// Whether one more entry fits; counts it, and the `blob_bytes` bytes of small blobs stored with it, if so. A valid
    /// `revoke` of a device the author has authorised always fits, whatever the quota and the key-entry cap (it is
    /// what stops a stolen device). An entry whose signer is unknown or revoked, or that breaks a validity rule, also
    /// needs room in the pending budget (anyone can sign those in the author's name); invalid ones need only that
    /// (their bytes are not kept).
    fn take(&mut self, a: &Arrival<'_>, blob_bytes: u64, mut pool: Option<&mut PoolRoom>) -> bool {
        let (type_name, ts) = (a.type_name, a.ts);
        let taken = if a.revokes_device {
            self.keys = self.keys.saturating_sub(1);
            true
        } else if root_signed(type_name) {
            take_one(&mut self.keys)
        } else if a.status == Status::Invalid {
            return take_one(&mut self.pending);
        } else {
            let pending = matches!(
                a.status,
                Status::Pending(PendingReason::UnknownDevice | PendingReason::WaitingForKeepList(_)) | Status::Revoked
            );
            if pending && (self.pending == 0 || self.pending_bytes < a.size) {
                return false;
            }
            let taken = self.take_entry(type_name, ts, pool.as_deref_mut());
            if taken && pending {
                self.pending -= 1;
                self.pending_bytes -= a.size;
            }
            taken
        };
        if taken {
            self.blobs.charge(blob_bytes);
            if let Some(p) = pool {
                p.blobs.charge(blob_bytes);
            }
        }
        taken
    }

    /// An entry counted in the author's room and, for a key that shares a budget, in the budget's. Past the room for
    /// entries or small-blob bytes, or the day's, only a control entry fits, under twice the quota.
    fn take_entry(&mut self, type_name: &str, ts: u64, pool: Option<&mut PoolRoom>) -> bool {
        if self.scope == SyncScope::All {
            let day = self.days.entry(ts / DAY_MS).or_insert(0);
            if self.entries > 0
                && self.blobs.under > 0
                && *day < self.per_day
                && pool.as_ref().is_none_or(|p| p.entries > 0 && p.blobs.under > 0)
            {
                self.entries -= 1;
                *day += 1;
                self.control = self.control.saturating_sub(1);
                if let Some(p) = pool {
                    p.entries -= 1;
                    p.control = p.control.saturating_sub(1);
                }
                return true;
            }
        }
        if self.scope == SyncScope::Keys || !control(type_name) || self.control == 0 || self.blobs.control == 0 {
            return false;
        }
        if let Some(p) = pool
            && (p.blobs.control == 0 || !take_one(&mut p.control))
        {
            return false;
        }
        take_one(&mut self.control)
    }
}

/// Whether the small blobs that come with an entry are stored with it, by the status it is stored with (as
/// `szn_net::feed::insert_answer` does): not for an entry whose signer is unknown, or that is invalid.
fn keeps_blobs(status: Status) -> bool {
    match status {
        Status::Valid | Status::Uninterpreted => true,
        Status::Pending(r) => r != PendingReason::UnknownDevice,
        Status::Revoked | Status::Invalid | Status::Refused => false,
    }
}

fn take_one(n: &mut u64) -> bool {
    let ok = *n > 0;
    *n = n.saturating_sub(1);
    ok
}

/// The entry store as `szn-net` sees it: the node's store, with quotas.
pub struct QuotaEntries {
    store: Arc<Store>,
    room: Mutex<Rooms>,
    uses: Mutex<Vec<QuotaUse>>,
}

impl QuotaEntries {
    /// Wraps the store. Call [`QuotaEntries::refresh`] before syncing.
    pub fn new(store: Arc<Store>) -> Self {
        Self { store, room: Mutex::new(Rooms::default()), uses: Mutex::new(Vec::new()) }
    }

    /// Counts what each replicated author uses and returns what to sync of each now.
    pub fn refresh(&self) -> Result<SyncPlan> {
        let uses = self.store.replicated()?;
        let mut room = HashMap::new();
        let mut pools = HashMap::new();
        let mut plan = SyncPlan::default();
        for u in &uses {
            let scope = u.scope();
            match scope {
                SyncScope::All => plan.all.push(u.author),
                SyncScope::Control => plan.control.push(u.author),
                SyncScope::Keys => plan.keys.push(u.author),
            }
            let mut r = match u.quota {
                Some(q) => Room {
                    scope,
                    entries: q.entries.saturating_sub(u.entries),
                    control: q.entries.saturating_mul(2).saturating_sub(u.entries),
                    blobs: BlobRoom::of(q.blob_bytes, u.blob_bytes),
                    keys: MAX_KEY_ENTRIES.saturating_sub(u.key_entries),
                    per_day: q.per_day,
                    // Only a full sync counts the days.
                    days: match scope {
                        SyncScope::All => self.store.held_per_day(&u.author)?,
                        _ => HashMap::new(),
                    },
                    pending: 0,
                    pending_bytes: 0,
                    pool: None,
                },
                None => Room::unlimited(),
            };
            r.pending = MAX_PENDING.saturating_sub(u.pending);
            r.pending_bytes = MAX_PENDING_BYTES.saturating_sub(u.pending_bytes);
            if let Some(p) = &u.pool {
                r.pool = Some(p.by);
                pools.entry(p.by).or_insert_with(|| PoolRoom {
                    entries: p.quota.entries.saturating_sub(p.entries),
                    control: p.quota.entries.saturating_mul(2).saturating_sub(p.entries),
                    blobs: BlobRoom::of(p.quota.blob_bytes, p.blob_bytes),
                });
            }
            room.insert(u.author, r);
        }
        *self.room.lock().unwrap_or_else(|e| e.into_inner()) = Rooms { authors: room, pools };
        *self.uses.lock().unwrap_or_else(|e| e.into_inner()) = uses;
        Ok(plan)
    }

    /// The authors near or at a quota at the last refresh.
    pub fn warnings(&self) -> Vec<QuotaUse> {
        self.uses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|u| u.level() != QuotaLevel::Ok)
            .cloned()
            .collect()
    }

    /// Where one more entry goes, with `blob_bytes` bytes of small blobs: into its author's feed if it fits (counted
    /// then, with the blobs if they are stored with it; the node's identities have only the pending budget). An author
    /// with no room is not replicated: its entries go to the store's cache, which has its own size, from a lookup, and
    /// nowhere from a sync.
    fn take(&self, a: &Arrival<'_>, blob_bytes: u64, lookup: bool) -> Take {
        let blob_bytes = if keeps_blobs(a.status) { blob_bytes } else { 0 };
        let mut room = self.room.lock().unwrap_or_else(|e| e.into_inner());
        let Rooms { authors, pools } = &mut *room;
        match authors.get_mut(a.author) {
            Some(r) => {
                let pool = r.pool.and_then(|by| pools.get_mut(&by));
                if r.take(a, blob_bytes, pool) { Take::Feed } else { Take::No }
            }
            None if lookup => Take::Cache,
            None => Take::No,
        }
    }

    /// The store that `Find` answers go into: as this one, but the entries of authors not replicated are stored in
    /// the unknown-author cache.
    pub fn lookups(&self) -> Lookups<'_> {
        Lookups(self)
    }
}

/// [`QuotaEntries`] for `Find` answers ([`QuotaEntries::lookups`]).
pub struct Lookups<'a>(&'a QuotaEntries);

impl EntryStore for Lookups<'_> {
    fn state(&self, id: &EntryId) -> Result<EntryState> {
        self.0.state(id)
    }

    fn get(&self, id: &EntryId) -> Result<Option<SignedEntry>> {
        self.0.get(id)
    }

    /// As [`QuotaEntries`] inserts, but an entry of an author not replicated goes to the store's cache.
    fn insert(&self, entry: &SignedEntry) -> Result<InsertOutcome> {
        self.insert_with_blobs(entry, 0)
    }

    fn insert_with_blobs(&self, entry: &SignedEntry, blob_bytes: u64) -> Result<InsertOutcome> {
        self.0.store.insert_if(entry, &mut |a| self.0.take(a, blob_bytes, true))
    }

    fn sync_items(&self, authors: &[PublicKey]) -> Result<Vec<SyncItem>> {
        self.0.sync_items(authors)
    }

    fn sync_items_typed(&self, authors: &[PublicKey], types: &[String]) -> Result<Vec<SyncItem>> {
        self.0.sync_items_typed(authors, types)
    }

    fn bundle(&self, ids: &[EntryId]) -> Result<EntryBundle> {
        self.0.bundle(ids)
    }

    fn find(&self, query: &FindQuery) -> Result<FindPage> {
        self.0.find(query)
    }

    fn generation(&self) -> Option<u64> {
        self.0.generation()
    }
}

impl EntryStore for QuotaEntries {
    fn state(&self, id: &EntryId) -> Result<EntryState> {
        self.store.state(id)
    }

    fn get(&self, id: &EntryId) -> Result<Option<SignedEntry>> {
        EntryStore::get(&*self.store, id)
    }

    /// Entries over the author's room, or of an author with none, are not stored and read as
    /// [`InsertOutcome::Known`]. The store checks the size, encoding and signature first (a `device` or `revoke` entry
    /// not signed by its author is rejected there and takes no room), then shows this the status the entry would have.
    fn insert(&self, entry: &SignedEntry) -> Result<InsertOutcome> {
        self.insert_with_blobs(entry, 0)
    }

    /// As [`QuotaEntries::insert`]; the small blobs count in the author's room: an entry fits while some of that room
    /// is left, even when its blobs go past it.
    fn insert_with_blobs(&self, entry: &SignedEntry, blob_bytes: u64) -> Result<InsertOutcome> {
        self.store.insert_if(entry, &mut |a| self.take(a, blob_bytes, false))
    }

    fn sync_items(&self, authors: &[PublicKey]) -> Result<Vec<SyncItem>> {
        self.store.sync_items(authors)
    }

    fn sync_items_typed(&self, authors: &[PublicKey], types: &[String]) -> Result<Vec<SyncItem>> {
        self.store.sync_items_typed(authors, types)
    }

    fn bundle(&self, ids: &[EntryId]) -> Result<EntryBundle> {
        self.store.bundle(ids)
    }

    fn find(&self, query: &FindQuery) -> Result<FindPage> {
        self.store.find(query)
    }

    fn generation(&self) -> Option<u64> {
        self.store.generation()
    }
}
