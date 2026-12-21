//! The nodes of private groups (SPEC §13, Group nodes): one `szn-net` node per group the node founded or joins, with
//! its own peer key, the group's entries only ([`GroupScope`]), no DHT, and a gate that runs the peer protocols only
//! with the group nodes of the group's members.
//!
//! Each node has a loop: while joining, it sends `Join` to the founder's node (backing off from 30 s to 5 minutes until
//! the invite expires); once joined, every `sync_interval_secs` and when woken, it updates the gate from the group's
//! `peer` entries, signs a new `peer` entry when its addresses changed, presents its credentials (`Admit`) to each
//! member's node it is not admitted by, and syncs the group's feed with the connected members.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, RwLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};
use serde_json::{Value, json};
use szn_audio::obcache::OutboardCache;
use szn_audio::pieces::{FlacPieceDecoder, LibraryPieces};
use szn_audio::track::TrackLocator;
use szn_model::keys::signing_input;
use szn_model::validity::{KeyState, Verdict, check_stateless, evaluate, from_the_future, root_signed};
use szn_model::{
    Announce, AnnounceSource, BlobStore, EntryBody, EntryId, Envelope, GroupId, InsertOutcome, PublicKey, SignedEntry,
    decode_entry, decode_envelope, entry_id, verify,
};
use szn_net::wire::{Fixed, GroupRefusal, GroupRequest, GroupResponse, WireEntry};
use szn_net::{Gate, GroupHandler, GroupMode, NodeConfig, Request, Response, Stores};
use szn_store::{GroupScope, GroupState, InviteRefusal, InviteState, PrivateGroup, Shares};
use tokio::runtime::Handle;
use tokio::sync::{Notify, watch};

use crate::library::StoreLocator;
use crate::private_groups::{self as pg, GroupNetView};
use crate::state::{Node, now_ms};

/// The first wait after a `Join` the founder's node did not answer; it doubles up to [`JOIN_WAIT_MAX`].
const JOIN_WAIT: Duration = Duration::from_secs(30);
const JOIN_WAIT_MAX: Duration = Duration::from_secs(300);
/// The shortest time between two `peer` entries of a node.
const PEER_RESIGN: Duration = Duration::from_secs(600);
/// How long a `/szn/group/1` exchange or a peer's feed sync may take in a round.
const ASK_WAIT: Duration = Duration::from_secs(30);
const SYNC_WAIT: Duration = Duration::from_secs(120);
/// The `listen` file: the listen addresses with the ports chosen at the first start.
const LISTEN_FILE: &str = "listen";

/// A group node announces nothing.
struct NoAnnounces;

impl AnnounceSource for NoAnnounces {
    fn announces(&self) -> szn_model::Result<Vec<Announce>> {
        Ok(Vec::new())
    }
}

fn wire(entries: Vec<SignedEntry>) -> Vec<WireEntry> {
    entries.into_iter().map(WireEntry).collect()
}

fn refused(reason: GroupRefusal) -> GroupResponse {
    GroupResponse::Refused { reason, entries: Vec::new() }
}

/// Runs store work on a blocking thread.
async fn db<T, E>(node: &Arc<Node>, f: impl FnOnce(&Node) -> std::result::Result<T, E> + Send + 'static) -> Result<T>
where
    T: Send + 'static,
    E: Into<anyhow::Error> + Send + 'static,
{
    let n = node.clone();
    tokio::task::spawn_blocking(move || f(&n)).await.map_err(|e| anyhow!("task failed: {e}"))?.map_err(Into::into)
}

/// The entries a node presents to another member's node: the charter, its certificate, its `peer` entry and the
/// founder's `peer` entries, after the `device` and `revoke` entries they need.
fn credentials(node: &Node, g: &PrivateGroup) -> Result<Vec<SignedEntry>> {
    let mut ids = vec![EntryId(g.id.0)];
    if let Some(m) = node.store.group_members(&g.id)?.into_iter().find(|m| m.key == g.identity)
        && let Some(last) = m.last
    {
        ids.push(last);
    }
    if let Some(dev) = node.device_of(&g.identity)
        && let Some(p) = node.store.group_peer_of(&g.id, &dev)?
    {
        ids.push(p);
    }
    ids.extend(node.store.group_nodes(&g.id)?.into_iter().filter(|n| n.author == g.founder).map(|n| n.id));
    Ok(GroupScope::new(node.store.clone(), g.id).credentials(&ids)?)
}

/// An entry a peer presents over `/szn/group/1` that passed the checks the store runs before it takes one.
struct Shown {
    entry: SignedEntry,
    env: Envelope,
}

/// What a peer presents over `/szn/group/1`, checked in memory: nothing it sends is stored before its token or its
/// membership is checked, and then only what admits it (SPEC §13).
struct Presented {
    group: GroupId,
    /// The entries that pass the size, encoding, signature and scope checks.
    shown: Vec<Shown>,
    /// Whether one did not.
    bad: bool,
}

impl Presented {
    fn check(group: GroupId, entries: Vec<WireEntry>) -> Self {
        let mut p = Self { group, shown: Vec::new(), bad: false };
        for WireEntry(entry) in entries {
            match decode_envelope(&entry.entry_bytes) {
                Ok(env) if p.fits(&entry, &env) => p.shown.push(Shown { entry, env }),
                _ => p.bad = true,
            }
        }
        p
    }

    /// The store's checks before it takes an entry through the group's scope: the signature (by the root key for
    /// `device` and `revoke`), and only the group's entries or public `device` and `revoke` entries.
    fn fits(&self, e: &SignedEntry, env: &Envelope) -> bool {
        let root = root_signed(&env.type_name);
        verify(&env.signer, &signing_input(&e.entry_bytes), &e.sig)
            && (!root || env.signer == env.author)
            && (env.scope(&entry_id(&e.entry_bytes)) == Some(self.group)
                || (!env.is_group_entry() && env.v == 1 && root))
    }

    /// The group's `peer` entry that names `peer` (the latest, when several do).
    fn peer_entry(&self, peer: &[u8]) -> Option<&Shown> {
        self.shown
            .iter()
            .filter(|s| s.env.group == Some(self.group))
            .filter(|s| matches!(s.env.body(), Ok(EntryBody::Peer(p)) if p.peer == peer))
            .max_by_key(|s| s.env.ts)
    }

    /// The identity whose node `peer` is, by the `peer` entry presented for it and that identity's presented `device`
    /// and `revoke` entries, checked in memory by the store's rules (SPEC §5): a removed member's own entries are no
    /// longer held (its feed goes at the next sync round), yet its node is told it was removed.
    fn presenter(&self, peer: &[u8], now: u64) -> Option<PublicKey> {
        let own = self.peer_entry(peer)?;
        let key = own.env.author;
        let mut keys = KeyState::new(key);
        for s in self.keys_of(key) {
            if let Ok(e) = s.env.to_entry()
                && check_stateless(&e).is_ok()
                && !from_the_future(e.ts, now)
            {
                keys.add(entry_id(&s.entry.entry_bytes), &e);
            }
        }
        let e = own.env.to_entry().ok()?;
        (evaluate(&e, &entry_id(&own.entry.entry_bytes), &keys, None, now) == Verdict::Valid).then_some(key)
    }

    /// The `device` and `revoke` entries of `author`.
    fn keys_of(&self, author: PublicKey) -> impl Iterator<Item = &Shown> {
        self.shown
            .iter()
            .filter(move |s| s.env.group.is_none() && s.env.author == author && root_signed(&s.env.type_name))
    }

    /// The founder's certificates and revocations of `key`.
    fn certs_of(&self, founder: PublicKey, key: PublicKey) -> impl Iterator<Item = &Shown> {
        self.shown.iter().filter(move |s| {
            s.env.group == Some(self.group)
                && s.env.author == founder
                && matches!(s.env.body(), Ok(EntryBody::Member(szn_model::Member { key: k, .. })
                    | EntryBody::Unmember(szn_model::KeyTarget { key: k })) if k == key)
        })
    }
}

/// Answers `/szn/group/1` for a group's node: `Join` (the founder's node) and `Admit`.
struct Door {
    node: Arc<Node>,
    id: GroupId,
    gate: Gate,
    wake: Arc<Notify>,
}

impl Door {
    fn scope(&self) -> GroupScope {
        GroupScope::new(self.node.store.clone(), self.id)
    }

    /// Stores entries a peer presented; false when the store refused one. An error is the node's own (a full disk, a
    /// database fault): the answer is then `busy`, and the peer asks again later.
    fn store<'a>(&self, list: impl IntoIterator<Item = &'a Shown>) -> Result<bool> {
        let list: Vec<SignedEntry> = list.into_iter().map(|s| s.entry.clone()).collect();
        let outs = self.scope().insert_all(&list)?;
        Ok(!outs.iter().any(|o| matches!(o, InsertOutcome::Rejected(_))))
    }

    /// Why the token cannot admit `key`, from the invites as they are (nothing is taken): the checks of
    /// [`szn_store::Store::claim_group_invite`], made before anything the joiner sent is stored.
    fn token_refusal(&self, token: &[u8; 16], key: &PublicKey) -> Result<Option<GroupRefusal>> {
        let store = &self.node.store;
        let Some(i) = store.group_invites(&self.id)?.into_iter().find(|i| i.invite.token == *token) else {
            return Ok(Some(GroupRefusal::Unknown));
        };
        Ok(match i.state {
            InviteState::Open => None,
            // Its answer may have been lost: taken again by the identity it admitted, while that is a member.
            InviteState::Used if i.used_by == Some(*key) && store.is_group_member(&self.id, key)? => None,
            InviteState::Used => Some(GroupRefusal::Used),
            InviteState::Expired => Some(GroupRefusal::Expired),
            InviteState::Cancelled => Some(GroupRefusal::Cancelled),
        })
    }

    fn join(&self, peer: PeerId, token: [u8; 16], entries: Vec<WireEntry>) -> Result<GroupResponse> {
        let store = &self.node.store;
        let Some(g) = store.private_group(&self.id)? else { return Ok(refused(GroupRefusal::WrongGroup)) };
        if !g.is_founder() || g.state != GroupState::Joined {
            return Ok(refused(GroupRefusal::NotFounder));
        }
        // The joiner's `peer` entry names the node that asks; its author is who joins. It is stored, with that
        // identity's `device` and `revoke` entries (nothing else sent), once the token was checked.
        let shown = Presented::check(self.id, entries);
        let pb = peer.to_bytes();
        let Some(own) = shown.peer_entry(&pb).filter(|_| !shown.bad) else {
            return Ok(refused(GroupRefusal::BadEntries));
        };
        let key = own.env.author;
        if key == g.founder {
            return Ok(refused(GroupRefusal::BadEntries));
        }
        if let Some(r) = self.token_refusal(&token, &key)? {
            return Ok(refused(r));
        }
        if !self.store(shown.keys_of(key).chain([own]))? {
            return Ok(refused(GroupRefusal::BadEntries));
        }
        // The store checked that a device of that identity signed it.
        if store.group_peer_owner(&self.id, &pb)?.is_none_or(|o| o.author != key) {
            return Ok(refused(GroupRefusal::BadEntries));
        }
        let name = match store.claim_group_invite(&self.id, &token, &key)? {
            Ok(name) => name,
            Err(r) => {
                return Ok(refused(match r {
                    InviteRefusal::Unknown => GroupRefusal::Unknown,
                    InviteRefusal::Used => GroupRefusal::Used,
                    InviteRefusal::Expired => GroupRefusal::Expired,
                    InviteRefusal::Cancelled => GroupRefusal::Cancelled,
                }));
            }
        };
        if !store.is_group_member(&self.id, &key)? {
            let body = EntryBody::Member(szn_model::Member { key, name });
            if let Err(e) = self.node.publish_in(&g.identity, body, Some(&self.id)) {
                tracing::warn!("group {}: signing a certificate: {e:#}", g.name);
                store.release_group_invite(&token)?;
                return Ok(GroupResponse::Busy);
            }
        }
        self.gate.admit(peer);
        self.wake.notify_one();
        let mut ids = vec![EntryId(self.id.0)];
        if let Some(m) = store.group_members(&self.id)?.into_iter().find(|m| m.key == key)
            && let Some(last) = m.last
        {
            ids.push(last);
        }
        ids.extend(store.group_nodes(&self.id)?.into_iter().filter(|n| n.author == g.founder).map(|n| n.id));
        tracing::info!("group {}: admitted {}", g.name, self.node.label(&key));
        Ok(GroupResponse::Joined { entries: wire(self.scope().credentials(&ids)?) })
    }

    fn admit(&self, peer: PeerId, entries: Vec<WireEntry>) -> Result<GroupResponse> {
        let store = &self.node.store;
        let Some(g) = store.private_group(&self.id)? else { return Ok(refused(GroupRefusal::WrongGroup)) };
        if g.state != GroupState::Joined {
            return Ok(refused(GroupRefusal::NotMember));
        }
        let pb = peer.to_bytes();
        let admitted = || -> Result<bool> { Ok(store.group_nodes(&self.id)?.iter().any(|n| n.peer == pb)) };
        // Stored only for a member: its `peer` entry naming the node that asks and its `device` and `revoke` entries.
        // The founder's certificates for it (with the founder's keys that check them) may make it one first.
        let shown = Presented::check(self.id, entries);
        if !admitted()?
            && let Some(own) = shown.peer_entry(&pb)
        {
            let key = own.env.author;
            if shown.certs_of(g.founder, key).next().is_some() {
                self.store(shown.keys_of(g.founder).chain(shown.certs_of(g.founder, key)))?;
            }
            if store.is_group_member(&self.id, &key)? {
                self.store(shown.keys_of(key).chain([own]))?;
            }
        }
        if admitted()? {
            self.gate.admit(peer);
            self.wake.notify_one();
            return Ok(GroupResponse::Admitted { fresh: false });
        }
        // A removed member's node is told so, with the revocation: its identity is that of the `peer` entry held for
        // the node, else of the one it presented (checked, not stored).
        let owner = match store.group_peer_owner(&self.id, &pb)? {
            Some(o) => Some(o.author),
            None => shown.presenter(&pb, now_ms()),
        };
        if let Some(key) = owner
            && let Some(m) = store.group_members(&self.id)?.into_iter().find(|m| m.key == key && !m.member)
        {
            let ids: Vec<EntryId> = [Some(EntryId(self.id.0)), m.last].into_iter().flatten().collect();
            return Ok(GroupResponse::Refused {
                reason: GroupRefusal::Removed,
                entries: wire(self.scope().credentials(&ids)?),
            });
        }
        Ok(refused(if shown.bad { GroupRefusal::BadEntries } else { GroupRefusal::NotMember }))
    }
}

impl GroupHandler for Door {
    fn handle(&self, peer: PeerId, req: GroupRequest) -> GroupResponse {
        let r = match req {
            GroupRequest::Join { group, .. } | GroupRequest::Admit { group, .. } if group.0 != self.id.0 => {
                Ok(refused(GroupRefusal::WrongGroup))
            }
            GroupRequest::Join { token, entries, .. } => self.join(peer, token.0, entries),
            GroupRequest::Admit { entries, .. } => self.admit(peer, entries),
        };
        r.unwrap_or_else(|e| {
            tracing::warn!("group request of {peer}: {e:#}");
            GroupResponse::Busy
        })
    }
}

/// What a group node's loop keeps between rounds.
struct Rounds {
    /// When to send `Join` next, and the wait after that.
    join_at: Instant,
    join_wait: Duration,
    /// When the node last signed its `peer` entry.
    signed: Option<Instant>,
    /// The peers that admitted this node over the connection open now.
    admitted_by: HashSet<PeerId>,
    /// The node is done (refused or removed): the loop stops it.
    retire: bool,
}

/// One group's running node.
pub struct GroupNet {
    id: GroupId,
    p2p: RwLock<Option<Arc<szn_net::Node>>>,
    gate: Gate,
    wake: Arc<Notify>,
    stop: watch::Sender<bool>,
    rounds: tokio::sync::Mutex<Rounds>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    /// The node's folder, which keeps its ports in `listen`.
    dir: PathBuf,
    /// The addresses the node was asked to listen on (port 0: any).
    asked: Vec<Multiaddr>,
}

impl GroupNet {
    /// The group's `szn-net` node.
    pub fn p2p(&self) -> Result<Arc<szn_net::Node>> {
        self.p2p.read().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| anyhow!("the group node has stopped"))
    }

    /// Admits exactly the group nodes of the members (and, while joining, the founder's node of the invite); closes
    /// the connections of peers no longer admitted, and those opened before their peer was admitted.
    fn refresh_gate(&self, node: &Node, own: &PeerId) -> Result<()> {
        let Some(g) = node.store.private_group(&self.id)? else { return Ok(()) };
        let mut peers: HashSet<PeerId> = node
            .store
            .group_nodes(&self.id)?
            .iter()
            .filter_map(|n| PeerId::from_bytes(&n.peer).ok())
            .filter(|p| p != own)
            .collect();
        if g.state == GroupState::Joining
            && let Some(p) = g.invite.as_ref().and_then(|i| PeerId::from_bytes(&i.peer).ok())
        {
            peers.insert(p);
        }
        let p2p = self.p2p()?;
        for gone in self.gate.set(peers) {
            tracing::info!("group {}: closing the connections of {gone}, no longer a member's node", g.name);
            p2p.disconnect(gone);
        }
        for p in self.gate.admitted() {
            if self.gate.shut_out(&p) {
                p2p.disconnect(p);
            }
        }
        Ok(())
    }

    /// What the API shows of the node.
    pub async fn view(&self) -> Option<GroupNetView> {
        let p2p = self.p2p().ok()?;
        let listen = p2p.listen_addrs().await.unwrap_or_default();
        let external = p2p
            .net_status()
            .await
            .map(|s| s.external_addrs.iter().filter_map(|a| a.parse().ok()).collect())
            .unwrap_or_default();
        let connected = p2p
            .connected()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|c| (c.peer, c.addrs.first().cloned(), c.relayed_only))
            .collect();
        Some(GroupNetView { peer: p2p.peer_id(), listen, external, connected })
    }

    async fn run(self: Arc<Self>, node: Arc<Node>, nets: Weak<GroupNets>, mut stop: watch::Receiver<bool>) {
        let mut wait = Duration::from_millis(200);
        loop {
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.wake.notified() => tokio::time::sleep(Duration::from_millis(300)).await,
                _ = stop.changed() => return,
            }
            if let Err(e) = self.round(&node).await {
                tracing::warn!("group {}: {e:#}", self.id.to_hex());
            }
            let r = self.rounds.lock().await;
            if r.retire {
                break;
            }
            wait = Duration::from_secs(node.settings().sync_interval_secs.max(5));
            let joining =
                node.store.private_group(&self.id).ok().flatten().is_some_and(|g| g.state == GroupState::Joining);
            if joining {
                wait = wait.min(r.join_at.saturating_duration_since(Instant::now()).max(Duration::from_secs(1)));
            }
        }
        // Refused or removed: the node stops (the group stays listed).
        if let Some(n) = nets.upgrade() {
            let id = self.id;
            tokio::task::spawn_blocking(move || n.stop(&id));
        }
    }

    /// One round; the answer is what `POST /api/groups/{id}/sync` gives.
    pub async fn round(&self, node: &Arc<Node>) -> Result<Value> {
        let mut r = self.rounds.lock().await;
        let p2p = self.p2p()?;
        let own = p2p.peer_id();
        let id = self.id;
        let g = db(node, move |n| n.store.private_group(&id)).await?.ok_or_else(|| anyhow!("no such group"))?;
        match g.state {
            GroupState::Joining => {
                self.refresh_gate(node, &own)?;
                if !self.try_join(node, &p2p, &g, &mut r).await? {
                    return Ok(json!({ "peers": [], "stored": 0, "state": "joining" }));
                }
            }
            GroupState::Refused | GroupState::Removed => {
                r.retire = true;
                return Ok(json!({ "peers": [], "stored": 0, "state": g.state.name() }));
            }
            GroupState::Joined => {}
        }
        let g = db(node, move |n| n.store.private_group(&id)).await?.ok_or_else(|| anyhow!("no such group"))?;
        self.refresh_gate(node, &own)?;
        // Listeners report their ports after the node starts: they are kept once known.
        save_listen(&self.dir, &self.asked, &p2p.listen_addrs().await.unwrap_or_default());
        self.resign(node, &p2p, &g, &mut r).await?;
        if self.admit_all(node, &p2p, &g, &mut r).await? {
            tracing::warn!("group {}: the founder removed this node's identity", g.name);
            db(node, move |n| n.store.set_private_group_state(&id, GroupState::Removed, None)).await?;
            r.retire = true;
            return Ok(json!({ "peers": [], "stored": 0, "state": "removed" }));
        }
        let results = self.sync(node, &p2p, &mut r).await?;
        let stored: u64 = results.iter().filter_map(|v| v["stored"].as_u64()).sum();
        self.refresh_gate(node, &own)?;
        // An `unmember` entry for this node's identity may have come with the sync.
        let (identity, founder) = (g.identity, g.founder);
        let member = db(node, move |n| n.store.is_group_member(&id, &identity)).await?;
        if !member && identity != founder {
            db(node, move |n| n.store.set_private_group_state(&id, GroupState::Removed, None)).await?;
            r.retire = true;
        }
        if stored > 0 {
            tracing::info!("group {}: {stored} new entries", g.name);
        }
        Ok(json!({ "peers": results, "stored": stored, "state": if r.retire { "removed" } else { "joined" } }))
    }

    /// Sends `Join` to the founder's node when it is time; true once joined.
    async fn try_join(
        &self,
        node: &Arc<Node>,
        p2p: &Arc<szn_net::Node>,
        g: &PrivateGroup,
        r: &mut Rounds,
    ) -> Result<bool> {
        let id = g.id;
        let Some(inv) = g.invite.clone() else {
            db(node, move |n| n.store.set_private_group_state(&id, GroupState::Refused, Some("no invite"))).await?;
            r.retire = true;
            return Ok(false);
        };
        if inv.expires <= now_ms() {
            db(node, move |n| n.store.set_private_group_state(&id, GroupState::Refused, Some("expired"))).await?;
            r.retire = true;
            return Ok(false);
        }
        if Instant::now() < r.join_at {
            return Ok(false);
        }
        let founder = PeerId::from_bytes(&inv.peer).map_err(|_| anyhow!("the invite names no valid peer"))?;
        for a in &inv.addrs {
            if let Ok(m) = Multiaddr::try_from(a.clone()) {
                p2p.add_address(founder, m);
            }
        }
        let gc = g.clone();
        let entries = db(node, move |n| {
            let dev = n.device_of(&gc.identity).ok_or_else(|| anyhow!("no device key for the group's identity"))?;
            let ids: Vec<EntryId> = n.store.group_peer_of(&gc.id, &dev)?.into_iter().collect();
            Ok::<_, anyhow::Error>(GroupScope::new(n.store.clone(), gc.id).credentials(&ids)?)
        })
        .await?;
        let req =
            Request::Group(GroupRequest::Join { group: Fixed(id.0), token: Fixed(inv.token), entries: wire(entries) });
        let answer = tokio::time::timeout(ASK_WAIT, p2p.request(founder, req)).await;
        let wait = |r: &mut Rounds| {
            r.join_at = Instant::now() + r.join_wait;
            r.join_wait = (r.join_wait * 2).min(JOIN_WAIT_MAX);
        };
        match answer {
            Ok(Ok(Response::Group(GroupResponse::Joined { entries }))) => {
                let gc = g.clone();
                let checked = db(node, move |n| joined(n, &gc, entries)).await?;
                match checked {
                    Ok(()) => {
                        tracing::info!("group {}: joined", g.name);
                        r.admitted_by.clear();
                        Ok(true)
                    }
                    Err(why) => {
                        tracing::warn!("group {}: {why}", g.name);
                        db(node, move |n| n.store.set_private_group_state(&id, GroupState::Refused, Some(&why)))
                            .await?;
                        r.retire = true;
                        Ok(false)
                    }
                }
            }
            Ok(Ok(Response::Group(GroupResponse::Refused { reason, .. }))) => {
                tracing::info!("group {}: the founder's node refused the invite: {}", g.name, reason.name());
                let why = reason.name();
                db(node, move |n| n.store.set_private_group_state(&id, GroupState::Refused, Some(why))).await?;
                r.retire = true;
                Ok(false)
            }
            other => {
                let why = match other {
                    Ok(Ok(Response::Group(GroupResponse::Busy))) => "the founder's node is busy".to_owned(),
                    Ok(Ok(_)) => "the founder's node gave another answer".to_owned(),
                    Ok(Err(e)) => format!("the founder's node cannot be reached ({e})"),
                    Err(_) => "the founder's node did not answer".to_owned(),
                };
                tracing::debug!("group {}: {why}", g.name);
                db(node, move |n| n.store.set_private_group_error(&id, Some(&why))).await?;
                wait(r);
                Ok(false)
            }
        }
    }

    /// Signs a new `peer` entry when the node's addresses changed (at once the first time, then at most every 10
    /// minutes).
    async fn resign(&self, node: &Arc<Node>, p2p: &szn_net::Node, g: &PrivateGroup, r: &mut Rounds) -> Result<()> {
        if r.signed.is_some_and(|t| t.elapsed() < PEER_RESIGN) {
            return Ok(());
        }
        let mut addrs: Vec<Vec<u8>> = Vec::new();
        let external: Vec<Multiaddr> = p2p
            .net_status()
            .await
            .map(|s| s.external_addrs.iter().filter_map(|a| a.parse().ok()).collect())
            .unwrap_or_default();
        for a in external.into_iter().chain(p2p.listen_addrs().await.unwrap_or_default()) {
            let b = a.to_vec();
            if b.len() <= szn_model::validity::MAX_ADDR_BYTES && !addrs.contains(&b) {
                addrs.push(b);
            }
        }
        addrs.truncate(szn_model::validity::MAX_PEER_ADDRS);
        let gc = g.clone();
        let signed = db(node, move |n| {
            let dev = n.device_of(&gc.identity).ok_or_else(|| anyhow!("no device key for the group's identity"))?;
            let held = n.store.group_nodes(&gc.id)?.into_iter().find(|x| x.signer == dev).map(|x| x.addrs);
            let same = held.is_some_and(|h| {
                h.len() == addrs.len() && h.iter().collect::<HashSet<_>>() == addrs.iter().collect::<HashSet<_>>()
            });
            if same {
                return Ok(false);
            }
            pg::sign_peer(n, &gc, addrs)?;
            Ok::<_, anyhow::Error>(true)
        })
        .await?;
        if signed {
            r.signed = Some(Instant::now());
        }
        Ok(())
    }

    /// Presents the node's credentials to each member's node it is not admitted by (dialling it); true when a node
    /// answered that this node's identity was removed (and the store holds that `unmember` entry).
    async fn admit_all(
        &self,
        node: &Arc<Node>,
        p2p: &Arc<szn_net::Node>,
        g: &PrivateGroup,
        r: &mut Rounds,
    ) -> Result<bool> {
        let own = p2p.peer_id();
        let gc = g.clone();
        let (targets, creds) = db(node, move |n| {
            let targets: Vec<(PeerId, Vec<Multiaddr>)> = n
                .store
                .group_nodes(&gc.id)?
                .into_iter()
                .filter_map(|x| {
                    let p = PeerId::from_bytes(&x.peer).ok()?;
                    let addrs = x.addrs.into_iter().filter_map(|a| Multiaddr::try_from(a).ok()).collect();
                    Some((p, addrs))
                })
                .filter(|(p, _)| *p != own)
                .collect();
            Ok::<_, anyhow::Error>((targets, credentials(n, &gc)?))
        })
        .await?;
        let connected: HashSet<PeerId> =
            p2p.connected().await.unwrap_or_default().into_iter().filter(|c| !c.relayed_only).map(|c| c.peer).collect();
        r.admitted_by.retain(|p| connected.contains(p));
        let mut asks = tokio::task::JoinSet::new();
        let mut seen = HashSet::new();
        for (peer, addrs) in targets {
            if r.admitted_by.contains(&peer) || !seen.insert(peer) {
                continue;
            }
            for a in addrs {
                p2p.add_address(peer, a);
            }
            let (p2p, creds, group) = (p2p.clone(), creds.clone(), g.id);
            asks.spawn(async move { (peer, admit(&p2p, peer, group, creds).await) });
        }
        let mut removed = false;
        while let Some(done) = asks.join_next().await {
            let Ok((peer, answer)) = done else { continue };
            match answer {
                Some(GroupResponse::Admitted { .. }) => {
                    r.admitted_by.insert(peer);
                }
                Some(GroupResponse::Refused { reason: GroupRefusal::Removed, entries }) => {
                    let gc = g.clone();
                    let out = db(node, move |n| {
                        let list: Vec<SignedEntry> = entries.into_iter().map(|w| w.0).collect();
                        GroupScope::new(n.store.clone(), gc.id).insert_all(&list)?;
                        Ok::<_, anyhow::Error>(!n.store.is_group_member(&gc.id, &gc.identity)?)
                    })
                    .await?;
                    removed |= out && g.identity != g.founder;
                }
                Some(GroupResponse::Refused { reason, .. }) => {
                    tracing::debug!("group {}: {peer} refused this node: {}", g.name, reason.name());
                }
                _ => {}
            }
        }
        Ok(removed)
    }

    /// Syncs the group's feed with each connected peer the gate admits. A peer whose sync failed is asked to admit this
    /// node again next round: the request may have dialled a new connection, which the peer has not admitted (the one
    /// it admitted closed meanwhile, as when the founder drops a removed member's node).
    async fn sync(&self, node: &Arc<Node>, p2p: &Arc<szn_net::Node>, r: &mut Rounds) -> Result<Vec<Value>> {
        let id = self.id;
        let authors: Vec<PublicKey> = db(node, move |n| n.store.group_member_keys(&id)).await?;
        let connected = p2p.connected().await.unwrap_or_default();
        let mut syncs = tokio::task::JoinSet::new();
        for c in connected {
            if !self.gate.admits(&c.peer) || c.relayed_only {
                continue;
            }
            let (p2p, authors, peer) = (p2p.clone(), authors.clone(), c.peer);
            syncs.spawn(async move {
                let mut out = json!({ "peer": peer.to_string(), "stored": 0 });
                match tokio::time::timeout(SYNC_WAIT, p2p.sync_feed(peer, authors)).await {
                    Ok(Ok(r)) => {
                        out["stored"] = json!(r.stored);
                        out["invalid"] = json!(r.invalid);
                    }
                    Ok(Err(e)) => {
                        out["stored"] = json!(e.report.stored);
                        out["invalid"] = json!(e.report.invalid);
                        out["error"] = json!(e.to_string());
                    }
                    Err(_) => out["error"] = json!("timed out"),
                }
                (peer, out)
            });
        }
        let mut results = Vec::new();
        while let Some(done) = syncs.join_next().await {
            if let Ok((peer, v)) = done {
                if v.get("error").is_some() {
                    r.admitted_by.remove(&peer);
                }
                results.push(v);
            }
        }
        results.sort_by(|a, b| a["peer"].as_str().cmp(&b["peer"].as_str()));
        Ok(results)
    }
}

/// `Admit` to one member's node; when the answer asks for a new connection, closes the one open and asks again.
async fn admit(p2p: &szn_net::Node, peer: PeerId, group: GroupId, creds: Vec<SignedEntry>) -> Option<GroupResponse> {
    let ask = || {
        let req = Request::Group(GroupRequest::Admit { group: Fixed(group.0), entries: wire(creds.clone()) });
        async move {
            match tokio::time::timeout(ASK_WAIT, p2p.request(peer, req)).await {
                Ok(Ok(Response::Group(r))) => Some(r),
                Ok(Err(e)) => {
                    tracing::debug!("group admit {peer}: {e}");
                    None
                }
                _ => None,
            }
        }
    };
    match ask().await? {
        GroupResponse::Admitted { fresh: true } => {
            p2p.disconnect(peer);
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(10)
                && p2p.connected().await.unwrap_or_default().iter().any(|c| c.peer == peer)
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            match ask().await? {
                GroupResponse::Admitted { fresh: false } => Some(GroupResponse::Admitted { fresh: false }),
                other => {
                    tracing::debug!("group admit {peer}: {other:?} on a new connection");
                    None
                }
            }
        }
        other => Some(other),
    }
}

/// Checks and stores the founder's answer to `Join`: the charter (the group's ID, by the invite's founder) and a
/// certificate for the node's identity. `Err` is why the answer was refused.
fn joined(node: &Node, g: &PrivateGroup, entries: Vec<WireEntry>) -> Result<std::result::Result<(), String>> {
    let list: Vec<SignedEntry> = entries.into_iter().map(|w| w.0).collect();
    let Some(charter) = list.iter().find(|e| entry_id(&e.entry_bytes).0 == g.id.0) else {
        return Ok(Err("the founder's node sent no charter".into()));
    };
    let name = match decode_entry(&charter.entry_bytes) {
        Ok(e) if e.author == g.founder => match e.body {
            EntryBody::Group(c) => c.name,
            _ => return Ok(Err("the group's ID names no charter".into())),
        },
        _ => return Ok(Err("the charter is not by the invite's founder".into())),
    };
    GroupScope::new(node.store.clone(), g.id).insert_all(&list)?;
    if !node.store.is_group_member(&g.id, &g.identity)? {
        return Ok(Err("the founder's node sent no certificate for this identity".into()));
    }
    node.store.set_private_group_name(&g.id, &name)?;
    node.store.set_private_group_state(&g.id, GroupState::Joined, None)?;
    Ok(Ok(()))
}

// ---- Starting and stopping ----

fn zero_port(a: &Multiaddr) -> Multiaddr {
    a.iter()
        .map(|p| match p {
            Protocol::Tcp(_) => Protocol::Tcp(0),
            Protocol::Udp(_) => Protocol::Udp(0),
            p => p,
        })
        .collect()
}

/// The transport of an address, to match a configured listen address with the ones bound: IP version, TCP or UDP.
fn kind(a: &Multiaddr) -> (bool, bool) {
    let mut v6 = false;
    let mut tcp = false;
    for p in a.iter() {
        match p {
            Protocol::Ip6(_) => v6 = true,
            Protocol::Tcp(_) => tcp = true,
            _ => {}
        }
    }
    (v6, tcp)
}

fn port(a: &Multiaddr) -> Option<u16> {
    a.iter().find_map(|p| match p {
        Protocol::Tcp(n) | Protocol::Udp(n) => Some(n),
        _ => None,
    })
}

fn with_port(a: &Multiaddr, n: u16) -> Multiaddr {
    a.iter()
        .map(|p| match p {
            Protocol::Tcp(_) => Protocol::Tcp(n),
            Protocol::Udp(_) => Protocol::Udp(n),
            p => p,
        })
        .collect()
}

/// The kept listen addresses; `None` when there are none (blank lines are skipped).
#[allow(clippy::disallowed_methods, reason = "the data folder")]
fn read_listen(dir: &Path) -> Option<Vec<Multiaddr>> {
    let text = std::fs::read_to_string(dir.join(LISTEN_FILE)).ok()?;
    let list: Vec<Multiaddr> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.parse().ok())
        .filter(|a: &Multiaddr| port(a).is_some())
        .collect();
    (!list.is_empty()).then_some(list)
}

/// Keeps the ports the node took, for its next start: each asked address with the port bound for its transport (an
/// asked address not bound yet stays at port 0). Writes only when that changes something, and never an empty list.
#[allow(clippy::disallowed_methods, reason = "the data folder")]
fn save_listen(dir: &Path, asked: &[Multiaddr], bound: &[Multiaddr]) {
    let bound: Vec<&Multiaddr> = bound.iter().filter(|a| !a.iter().any(|p| p == Protocol::P2pCircuit)).collect();
    let mut lines = Vec::new();
    for a in asked {
        let got = match port(a) {
            Some(0) => {
                bound.iter().find(|b| kind(b) == kind(a)).and_then(|b| port(b)).map_or(a.clone(), |n| with_port(a, n))
            }
            Some(_) => a.clone(),
            None => continue,
        };
        lines.push(got.to_string());
    }
    if lines.is_empty() {
        return;
    }
    let text = lines.join("\n") + "\n";
    let file = dir.join(LISTEN_FILE);
    if std::fs::read_to_string(&file).is_ok_and(|t| t == text) {
        return;
    }
    if let Err(e) = std::fs::write(&file, text) {
        tracing::warn!("saving {}: {e}", file.display());
    }
}

/// The group node's settings: the public node's listen addresses with ports of its own, no external addresses,
/// bootstrap list, DHT or mDNS, a relay for hole punching.
fn group_config(
    node: &Node,
    network: &super::phone::Network,
    dir: &Path,
    mode: GroupMode,
    kept: Option<Vec<Multiaddr>>,
) -> Result<NodeConfig> {
    let c = &node.config;
    let live = node.settings();
    let mut cfg = if c.is_phone() { NodeConfig::phone(dir) } else { NodeConfig::new(dir) };
    if !c.p2p_listen.is_empty() {
        cfg.listen = super::multiaddrs(&c.p2p_listen, "p2p_listen")?.iter().map(zero_port).collect();
    }
    if let Some(k) = kept {
        cfg.listen = k;
    }
    cfg.external = Vec::new();
    cfg.bootstrap = Vec::new();
    cfg.mdns = false;
    cfg.upnp = c.upnp;
    // A phone relays for its group only when told to (docs/android/platform.md).
    cfg.relay_server = !c.is_phone() || c.relay_server;
    cfg.hole_punching = c.hole_punching;
    cfg.assume_reachable = c.assume_reachable;
    cfg.upload_slots = live.upload_slots as usize;
    cfg.upload_rate = (live.upload_rate > 0).then_some(live.upload_rate);
    cfg.download_dir = None;
    cfg.resume = true;
    cfg.group = Some(mode);
    cfg.switches = network.switches(&live);
    Ok(cfg)
}

/// The nodes of the node's groups.
pub struct GroupNets {
    node: Arc<Node>,
    rt: Handle,
    /// The public node's outboard cache: each group's node uses its files, vouching for what it serves.
    outboards: Arc<OutboardCache>,
    /// The network the app reports: a group node starts with its switches.
    network: Arc<super::phone::Network>,
    nets: Mutex<HashMap<GroupId, Arc<GroupNet>>>,
    /// The groups whose node is stopping (out of `nets`, its files still open), and a signal when one stopped.
    stopping: (Mutex<HashSet<GroupId>>, Condvar),
    me: std::sync::OnceLock<Weak<GroupNets>>,
}

impl GroupNets {
    /// No group node yet.
    pub fn new(
        node: Arc<Node>,
        rt: Handle,
        outboards: Arc<OutboardCache>,
        network: Arc<super::phone::Network>,
    ) -> Arc<Self> {
        let n = Arc::new(Self {
            node,
            rt,
            outboards,
            network,
            nets: Mutex::new(HashMap::new()),
            stopping: (Mutex::new(HashSet::new()), Condvar::new()),
            me: std::sync::OnceLock::new(),
        });
        let _ = n.me.set(Arc::downgrade(&n));
        n
    }

    /// Starts the nodes of the groups the node founded, joined or is joining.
    pub fn start_all(&self) {
        let groups = match self.node.store.private_groups() {
            Ok(g) => g,
            Err(e) => {
                tracing::warn!("reading the groups: {e:#}");
                return;
            }
        };
        for g in groups {
            if matches!(g.state, GroupState::Joining | GroupState::Joined)
                && let Err(e) = self.start(&g.id)
            {
                tracing::warn!("group {}: starting its node: {e:#}", g.name);
            }
        }
    }

    /// The running node of a group.
    pub fn get(&self, id: &GroupId) -> Option<Arc<GroupNet>> {
        self.nets.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }

    /// The running groups.
    pub fn running(&self) -> Vec<(GroupId, Arc<GroupNet>)> {
        self.nets.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, v)| (*k, v.clone())).collect()
    }

    /// Starts a group's node (or wakes it when it runs). Runs on a blocking thread.
    pub fn start(&self, id: &GroupId) -> Result<()> {
        if let Some(n) = self.get(id) {
            n.wake.notify_one();
            return Ok(());
        }
        // A node stopping still holds the group's folder.
        self.wait_stopped(id);
        let g = self.node.store.private_group(id)?.ok_or_else(|| anyhow!("no such group"))?;
        if !matches!(g.state, GroupState::Joining | GroupState::Joined) {
            return Ok(());
        }
        let dir = pg::net_dir(&self.node, id)?;
        let gate = Gate::new();
        let wake = Arc::new(Notify::new());
        let door = Arc::new(Door { node: self.node.clone(), id: *id, gate: gate.clone(), wake: wake.clone() });
        let mode = GroupMode { gate: gate.clone(), handler: door };
        // What the group's node serves (SPEC §13, Sharing folders with groups): the tracks and files of the folders
        // shared with the group, and the stored blobs its entries name.
        let shares = Shares::Group(*id);
        let blobs: Arc<dyn BlobStore> = Arc::new(self.node.blobs.scoped(shares));
        let locator: Arc<dyn TrackLocator> = Arc::new(StoreLocator::in_folders(self.node.store.clone(), shares));
        let outboards = Arc::new(self.outboards.scoped(locator.clone(), blobs.clone()));
        let library = LibraryPieces::new(self.node.analyzer.clone(), locator, self.node.track_cache()?)
            .with_outboards(outboards.clone());
        let stores = Stores {
            entries: Arc::new(GroupScope::new(self.node.store.clone(), *id)),
            blobs,
            outboards,
            library: Arc::new(library),
            decoder: Arc::new(FlacPieceDecoder),
            announces: Arc::new(NoAnnounces),
        };
        let kept = read_listen(&dir);
        let cfg = group_config(&self.node, &self.network, &dir, mode.clone(), kept.clone())?;
        let asked = cfg.listen.clone();
        let (p2p, asked) = match self.rt.block_on(szn_net::Node::start(cfg, stores.clone())) {
            Ok(p) => (p, asked),
            Err(e) if kept.is_some() => {
                tracing::info!("group {}: the kept ports are taken ({e}); taking others", g.name);
                let cfg = group_config(&self.node, &self.network, &dir, mode, None)?;
                let asked = cfg.listen.clone();
                (self.rt.block_on(szn_net::Node::start(cfg, stores)).map_err(|e| anyhow!("{e}"))?, asked)
            }
            Err(e) => return Err(anyhow!("{e}")),
        };
        let bound = self.rt.block_on(p2p.listen_addrs()).unwrap_or_default();
        save_listen(&dir, &asked, &bound);
        tracing::info!("group {}: node {} started", g.name, p2p.peer_id());
        let (stop, rx) = watch::channel(false);
        let net = Arc::new(GroupNet {
            id: *id,
            p2p: RwLock::new(Some(Arc::new(p2p))),
            gate,
            wake,
            stop,
            rounds: tokio::sync::Mutex::new(Rounds {
                join_at: Instant::now(),
                join_wait: JOIN_WAIT,
                signed: None,
                admitted_by: HashSet::new(),
                retire: false,
            }),
            tasks: Mutex::new(Vec::new()),
            dir: dir.clone(),
            asked,
        });
        let own = net.p2p()?.peer_id();
        net.refresh_gate(&self.node, &own).context("the group node's gate")?;
        let weak = self.me.get().cloned().unwrap_or_default();
        let h = self.rt.spawn(net.clone().run(self.node.clone(), weak, rx));
        net.tasks.lock().unwrap_or_else(|e| e.into_inner()).push(h.abort_handle());
        self.nets.lock().unwrap_or_else(|e| e.into_inner()).insert(*id, net);
        Ok(())
    }

    /// Wakes a group's node (an entry was signed for the group, or a member removed).
    pub fn wake(&self, id: &GroupId) {
        if let Some(n) = self.get(id) {
            n.wake.notify_one();
        }
    }

    /// Stops a group's node; returns once its files are closed, also when another call (the node's loop, once refused
    /// or removed) was stopping it already. Runs on a blocking thread.
    pub fn stop(&self, id: &GroupId) {
        let net = {
            let mut nets = self.nets.lock().unwrap_or_else(|e| e.into_inner());
            let net = nets.remove(id);
            if net.is_some() {
                self.stopping.0.lock().unwrap_or_else(|e| e.into_inner()).insert(*id);
            }
            net
        };
        let Some(net) = net else {
            self.wait_stopped(id);
            return;
        };
        self.shut(id, &net);
        self.stopping.0.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        self.stopping.1.notify_all();
    }

    /// Waits (a while at most) until no call is stopping a group's node.
    fn wait_stopped(&self, id: &GroupId) {
        let (set, done) = &self.stopping;
        let set = set.lock().unwrap_or_else(|e| e.into_inner());
        let _ = done.wait_timeout_while(set, Duration::from_secs(20), |s| s.contains(id));
    }

    fn shut(&self, id: &GroupId, net: &GroupNet) {
        let _ = net.stop.send(true);
        for t in net.tasks.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            t.abort();
        }
        let Some(p2p) = net.p2p.write().unwrap_or_else(|e| e.into_inner()).take() else { return };
        // Stopped also while others hold it (a task waiting on one of its downloads, a rebuild, a `get`): its
        // downloads stop, and they let it go.
        self.rt.block_on(p2p.shutdown());
        tracing::info!("group {}: node stopped", id.to_hex());
        // Its files close with the last holder.
        for _ in 0..50 {
            if Arc::strong_count(&p2p) == 1 {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        tracing::warn!("group {}: the stopped node is still held, its files open", id.to_hex());
    }

    /// Stops every group node.
    pub fn stop_all(&self) {
        let ids: Vec<GroupId> = self.running().into_iter().map(|(id, _)| id).collect();
        for id in ids {
            self.stop(&id);
        }
    }

    /// A round of one group's node now. Runs on a blocking thread.
    pub fn sync(&self, id: &GroupId) -> Result<Value> {
        let net = self.get(id).ok_or_else(|| anyhow!("the group's node is not running"))?;
        self.rt.block_on(net.round(&self.node))
    }

    /// What the API shows of a group's node. Runs on a blocking thread.
    pub fn view(&self, id: &GroupId) -> Option<GroupNetView> {
        let net = self.get(id)?;
        self.rt.block_on(net.view())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addrs(l: &[&str]) -> Vec<Multiaddr> {
        l.iter().map(|a| a.parse().unwrap()).collect()
    }

    #[test]
    fn kept_ports() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        // The file the old code wrote when nothing was bound yet: no addresses kept.
        std::fs::write(d.join(LISTEN_FILE), "\n").unwrap();
        assert_eq!(read_listen(d), None);
        let asked = addrs(&["/ip4/0.0.0.0/tcp/0", "/ip4/0.0.0.0/udp/0/quic-v1", "/ip6/::/tcp/0"]);
        // Just after the start nothing is reported: the asked addresses stay at port 0.
        save_listen(d, &asked, &[]);
        assert_eq!(read_listen(d), Some(asked.clone()));
        // Bound on every interface, IPv6 not (yet), a relayed address beside them.
        let bound = addrs(&[
            "/ip4/127.0.0.1/tcp/4001",
            "/ip4/192.168.1.2/tcp/4001",
            "/ip4/192.168.1.2/udp/4002/quic-v1",
            "/ip4/1.2.3.4/tcp/7000/p2p/12D3KooWAQjzBWMQ4p8xVPQ8C3s8qmpWhHxYcwGvrF13wrpzz2m6/p2p-circuit",
        ]);
        save_listen(d, &asked, &bound);
        let kept = addrs(&["/ip4/0.0.0.0/tcp/4001", "/ip4/0.0.0.0/udp/4002/quic-v1", "/ip6/::/tcp/0"]);
        assert_eq!(read_listen(d), Some(kept.clone()));
        // Started again on the kept ports: they stay, and IPv6 now bound is kept too.
        save_listen(d, &kept, &addrs(&["/ip4/192.168.1.2/tcp/4001", "/ip6/::1/tcp/4003"]));
        let kept = addrs(&["/ip4/0.0.0.0/tcp/4001", "/ip4/0.0.0.0/udp/4002/quic-v1", "/ip6/::/tcp/4003"]);
        assert_eq!(read_listen(d), Some(kept));
        // An empty list never replaces the kept one.
        save_listen(d, &[], &[]);
        assert!(read_listen(d).is_some());
    }
}
