//! Private groups (SPEC §13): the groups the node is in, the founder's invites, membership and group nodes as the
//! groups' entries define them, and the store as a group's node sees it ([`GroupScope`]).
//!
//! Group entries live in the one `entries` table with their group (`grp`). The public side of the store
//! (`impl EntryStore for Store`, announces, the cache) never takes, lists or serves them; a [`GroupScope`] takes and
//! serves one group's entries (and the public `device` and `revoke` entries that check their signatures), counting only
//! those of the group's members.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use szn_model::invite::{Invite, invite_id};
use szn_model::store::{EntryBundle, EntryState, EntryStore, FindPage, FindQuery, InsertOutcome, SyncItem};
use szn_model::{EntryBody, EntryId, Error, GroupId, PublicKey, Result, SignedEntry};

use crate::entries::{Arrival, IN_SYNC_SET, Take, bundle_of, find_in, i, u, underive};
use crate::library::{bytes_path, path_bytes};
use crate::{Db, Store, b32};

/// Where the node stands in a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GroupState {
    /// Waiting for the founder's node to admit it.
    Joining,
    /// A member (or the founder).
    Joined,
    /// The founder's node refused the invite, or it expired.
    Refused,
    /// The founder removed the node's identity.
    Removed,
}

impl GroupState {
    fn code(self) -> i64 {
        match self {
            GroupState::Joining => 0,
            GroupState::Joined => 1,
            GroupState::Refused => 2,
            GroupState::Removed => 3,
        }
    }

    fn from_code(c: i64) -> Self {
        match c {
            0 => GroupState::Joining,
            2 => GroupState::Refused,
            3 => GroupState::Removed,
            _ => GroupState::Joined,
        }
    }

    /// The state's name in the local API.
    pub fn name(self) -> &'static str {
        match self {
            GroupState::Joining => "joining",
            GroupState::Joined => "joined",
            GroupState::Refused => "refused",
            GroupState::Removed => "removed",
        }
    }
}

/// A group the node is in (or is joining, or was refused or removed from).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateGroup {
    /// The group's ID (its charter's entry ID).
    pub id: GroupId,
    /// Its name: the charter's, or the invite's until the charter is held.
    pub name: String,
    /// The founder's identity key.
    pub founder: PublicKey,
    /// The node's identity in the group.
    pub identity: PublicKey,
    /// Where the node stands.
    pub state: GroupState,
    /// The group folder.
    pub folder: Option<PathBuf>,
    /// When the node founded the group or started joining it (Unix ms).
    pub joined: u64,
    /// The invite, while joining.
    pub invite: Option<Invite>,
    /// Why joining failed or waits.
    pub error: Option<String>,
    /// The charter's `ts`, once it is held.
    pub created: Option<u64>,
}

impl PrivateGroup {
    /// Whether the node's identity in the group is its founder.
    pub fn is_founder(&self) -> bool {
        self.identity == self.founder
    }
}

/// An identity the founder admitted (or the founder), as the group's entries say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMemberInfo {
    /// The identity key.
    pub key: PublicKey,
    /// The founder.
    pub founder: bool,
    /// A member now (false: removed).
    pub member: bool,
    /// The `ts` of the active `member` or `unmember` entry (the charter's for the founder).
    pub since: u64,
    /// The name the founder gave the invite, from the latest certificate.
    pub cert_name: Option<String>,
    /// The name of the identity's latest `peer` entry that has one.
    pub peer_name: Option<String>,
    /// The peer IDs (bytes) of the identity's group nodes that count.
    pub peers: Vec<Vec<u8>>,
    /// The active `member` or `unmember` entry (none for the founder).
    pub last: Option<EntryId>,
}

impl GroupMemberInfo {
    /// The name to show: the `peer` entry's, else the certificate's.
    pub fn name(&self) -> Option<&str> {
        self.peer_name.as_deref().or(self.cert_name.as_deref())
    }
}

/// A group of the node that an identity is a member of ([`Store::member_of`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberOf {
    /// The group.
    pub group: GroupId,
    /// The group's name.
    pub group_name: String,
    /// The name the group knows the identity by, if any.
    pub name: Option<String>,
}

/// A member's group node, from a `peer` entry that counts (SPEC §13, validity 5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupNode {
    /// The member's identity key.
    pub author: PublicKey,
    /// The device key that signed the `peer` entry.
    pub signer: PublicKey,
    /// The node's peer ID (bytes).
    pub peer: Vec<u8>,
    /// Its multiaddrs (bytes).
    pub addrs: Vec<Vec<u8>>,
    /// The name the member shows.
    pub name: Option<String>,
    /// The entry's `ts`.
    pub ts: u64,
    /// The entry's ID.
    pub id: EntryId,
}

/// Where an invite stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InviteState {
    /// It still admits someone.
    Open,
    /// It admitted someone.
    Used,
    /// Past its expiry, unused.
    Expired,
    /// The founder cancelled it.
    Cancelled,
}

impl InviteState {
    /// The state's name in the local API.
    pub fn name(self) -> &'static str {
        match self {
            InviteState::Open => "open",
            InviteState::Used => "used",
            InviteState::Expired => "expired",
            InviteState::Cancelled => "cancelled",
        }
    }
}

/// One of the founder's invites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupInvite {
    /// Its ID: 16 hex characters of BLAKE3 of the token.
    pub id: String,
    /// The invite itself (its token admits someone: never logged).
    pub invite: Invite,
    /// Who it is for.
    pub name: Option<String>,
    /// When it was made (Unix ms).
    pub created: u64,
    /// Where it stands now.
    pub state: InviteState,
    /// The identity it admitted.
    pub used_by: Option<PublicKey>,
    /// When it admitted it.
    pub used: Option<u64>,
}

/// Why the founder's node refuses an invite token (SPEC §13 reasons).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InviteRefusal {
    /// No such token for this group.
    Unknown,
    /// It admitted someone else already.
    Used,
    /// Past its expiry.
    Expired,
    /// The founder cancelled it.
    Cancelled,
}

impl InviteRefusal {
    /// The reason's name on the wire.
    pub fn reason(self) -> &'static str {
        match self {
            InviteRefusal::Unknown => "unknown",
            InviteRefusal::Used => "used",
            InviteRefusal::Expired => "expired",
            InviteRefusal::Cancelled => "cancelled",
        }
    }
}

fn group_of(v: &[u8]) -> Result<GroupId> {
    b32(v).map(GroupId)
}

fn key_of(v: &[u8]) -> Result<PublicKey> {
    b32(v).map(PublicKey)
}

const GROUP_COLS: &str = "g.id, g.name, g.founder, g.identity, g.state, g.folder, g.joined, g.invite, g.error,
     (SELECT f.ts FROM group_founders f WHERE f.grp = g.id)";

fn read_group(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawGroup> {
    Ok(RawGroup {
        id: r.get(0)?,
        name: r.get(1)?,
        founder: r.get(2)?,
        identity: r.get(3)?,
        state: r.get(4)?,
        folder: r.get(5)?,
        joined: r.get(6)?,
        invite: r.get(7)?,
        error: r.get(8)?,
        created: r.get(9)?,
    })
}

struct RawGroup {
    id: Vec<u8>,
    name: String,
    founder: Vec<u8>,
    identity: Vec<u8>,
    state: i64,
    folder: Option<Vec<u8>>,
    joined: i64,
    invite: Option<Vec<u8>>,
    error: Option<String>,
    created: Option<i64>,
}

impl RawGroup {
    fn into_group(self) -> Result<PrivateGroup> {
        Ok(PrivateGroup {
            id: group_of(&self.id)?,
            name: self.name,
            founder: key_of(&self.founder)?,
            identity: key_of(&self.identity)?,
            state: GroupState::from_code(self.state),
            folder: self.folder.map(|f| bytes_path(&f)),
            joined: u(self.joined),
            invite: self.invite.and_then(|b| Invite::from_cbor(&b).ok()),
            error: self.error,
            created: self.created.map(u),
        })
    }
}

/// The current members of a group: the founder and each identity whose active certificate is a `member` entry.
pub(crate) fn member_keys(conn: &Connection, group: &GroupId) -> Result<HashSet<PublicKey>> {
    let mut st = conn.prepare_cached("SELECT key FROM group_members WHERE grp = ?1").db()?;
    let rows = st.query_map([group.0], |r| r.get::<_, Vec<u8>>(0)).db()?;
    rows.map(|k| key_of(&k.db()?)).collect()
}

fn invite_state(used: Option<i64>, cancelled: Option<i64>, expires: u64, now: u64) -> InviteState {
    if used.is_some() {
        InviteState::Used
    } else if cancelled.is_some() {
        InviteState::Cancelled
    } else if now > expires {
        InviteState::Expired
    } else {
        InviteState::Open
    }
}

impl Store {
    /// Records a group the node founded or is joining. Fails when the node is in it already.
    pub fn add_private_group(&self, g: &PrivateGroup) -> Result<()> {
        let n = self
            .lock()
            .conn
            .execute(
                "INSERT OR IGNORE INTO my_groups (id, name, founder, identity, state, folder, joined, invite, error)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    g.id.0,
                    g.name,
                    g.founder.0,
                    g.identity.0,
                    g.state.code(),
                    g.folder.as_deref().map(path_bytes),
                    i(g.joined),
                    g.invite.as_ref().map(Invite::to_cbor),
                    g.error,
                ],
            )
            .db()?;
        if n == 0 {
            return Err(Error::Invalid("the node is in this group already".into()));
        }
        Ok(())
    }

    /// The groups the node is in, by name.
    pub fn private_groups(&self) -> Result<Vec<PrivateGroup>> {
        let g = self.reader_fresh()?;
        let mut st = g.prepare(&format!("SELECT {GROUP_COLS} FROM my_groups g ORDER BY g.name, g.id")).db()?;
        let rows = st.query_map([], read_group).db()?;
        rows.map(|r| r.db()?.into_group()).collect()
    }

    /// One group the node is in.
    pub fn private_group(&self, id: &GroupId) -> Result<Option<PrivateGroup>> {
        let g = self.reader_fresh()?;
        let raw = g
            .query_row(&format!("SELECT {GROUP_COLS} FROM my_groups g WHERE g.id = ?1"), [id.0], read_group)
            .optional()
            .db()?;
        raw.map(RawGroup::into_group).transpose()
    }

    /// Sets where the node stands in a group, and why (for `refused`, or a joining attempt that waits). The invite is
    /// dropped once the node has joined.
    pub fn set_private_group_state(&self, id: &GroupId, state: GroupState, error: Option<&str>) -> Result<()> {
        self.lock()
            .conn
            .execute(
                "UPDATE my_groups SET state = ?2, error = ?3, invite = CASE WHEN ?2 = 0 THEN invite END WHERE id = ?1",
                params![id.0, state.code(), error],
            )
            .db()?;
        Ok(())
    }

    /// Records why joining waits, keeping the state.
    pub fn set_private_group_error(&self, id: &GroupId, error: Option<&str>) -> Result<()> {
        self.lock().conn.execute("UPDATE my_groups SET error = ?2 WHERE id = ?1", params![id.0, error]).db()?;
        Ok(())
    }

    /// Sets a group's name (the charter's, once it is held).
    pub fn set_private_group_name(&self, id: &GroupId, name: &str) -> Result<()> {
        self.lock().conn.execute("UPDATE my_groups SET name = ?2 WHERE id = ?1", params![id.0, name]).db()?;
        Ok(())
    }

    /// Sets a group's folder.
    pub fn set_private_group_folder(&self, id: &GroupId, folder: Option<&Path>) -> Result<()> {
        self.lock()
            .conn
            .execute("UPDATE my_groups SET folder = ?2 WHERE id = ?1", params![id.0, folder.map(path_bytes)])
            .db()?;
        Ok(())
    }

    /// Leaves a group: forgets it, its invites, its entries (with what they derived) and which folders were shared
    /// with it. Blobs only its entries referenced go at the next blob sweep.
    pub fn forget_private_group(&self, id: &GroupId) -> Result<()> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        let rows: Vec<i64> = tx
            .prepare("SELECT rowid FROM entries WHERE grp = ?1")
            .db()?
            .query_map([id.0], |r| r.get(0))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()?;
        for rowid in rows {
            underive(&tx, rowid)?;
            tx.execute("DELETE FROM entries WHERE rowid = ?1", [rowid]).db()?;
        }
        for table in ["my_groups WHERE id", "group_invites WHERE grp", "root_groups WHERE grp"] {
            tx.execute(&format!("DELETE FROM {table} = ?1"), [id.0]).db()?;
        }
        tx.commit().db()
    }

    /// Whether an identity is a member of a group now (the founder always is).
    pub fn is_group_member(&self, id: &GroupId, key: &PublicKey) -> Result<bool> {
        let g = self.reader_fresh()?;
        g.prepare_cached("SELECT 1 FROM group_members WHERE grp = ?1 AND key = ?2")
            .db()?
            .exists(params![id.0, key.0])
            .db()
    }

    /// The node's groups an identity is a member of now, in group ID order, each with the name the group knows it by
    /// (as [`GroupMemberInfo::name`]: its latest `peer` entry that counts and has one, else the founder's latest
    /// certificate that has one).
    pub fn member_of(&self, key: &PublicKey) -> Result<Vec<MemberOf>> {
        let g = self.reader_fresh()?;
        let mut st = g
            .prepare_cached(
                "SELECT g.id, g.name,
                    (SELECT n.name FROM group_nodes n WHERE n.grp = g.id AND n.author = ?1 AND n.name IS NOT NULL
                     ORDER BY n.ts DESC, n.id DESC LIMIT 1),
                    (SELECT c.name FROM group_certs c JOIN group_founders f ON f.grp = c.grp AND f.key = c.author
                     WHERE c.grp = g.id AND c.key = ?1 AND c.on_ = 1 AND c.name IS NOT NULL
                     ORDER BY c.ts DESC, c.id DESC LIMIT 1)
                 FROM my_groups g
                 WHERE EXISTS (SELECT 1 FROM group_members m WHERE m.grp = g.id AND m.key = ?1)
                 ORDER BY g.id",
            )
            .db()?;
        let rows = st
            .query_map([key.0], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .db()?;
        let mut out = Vec::new();
        for row in rows {
            let (id, group_name, peer, cert) = row.db()?;
            out.push(MemberOf { group: GroupId(b32(&id)?), group_name, name: peer.or(cert) });
        }
        Ok(out)
    }

    /// The current members of a group, the founder included.
    pub fn group_member_keys(&self, id: &GroupId) -> Result<Vec<PublicKey>> {
        let mut keys: Vec<PublicKey> = member_keys(&*self.reader_fresh()?, id)?.into_iter().collect();
        keys.sort();
        Ok(keys)
    }

    /// Every identity the group's entries name: the founder, and each identity the founder certified, member or
    /// removed. The founder first, then in key order.
    pub fn group_members(&self, id: &GroupId) -> Result<Vec<GroupMemberInfo>> {
        let g = self.reader_fresh()?;
        let Some((founder, created)) = g
            .query_row("SELECT key, ts FROM group_founders WHERE grp = ?1", [id.0], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))
            })
            .optional()
            .db()?
        else {
            return Ok(Vec::new());
        };
        let founder = key_of(&founder)?;
        let mut members: BTreeMap<PublicKey, GroupMemberInfo> = BTreeMap::new();
        let blank = |key: PublicKey| GroupMemberInfo {
            key,
            founder: key == founder,
            member: key == founder,
            since: if key == founder { u(created) } else { 0 },
            cert_name: None,
            peer_name: None,
            peers: Vec::new(),
            last: None,
        };
        members.insert(founder, blank(founder));
        let mut st = g
            .prepare(
                "SELECT key, on_, ts, id, name FROM group_certs WHERE grp = ?1 AND author = ?2 AND key != ?2
                 ORDER BY ts, id",
            )
            .db()?;
        let rows = st
            .query_map(params![id.0, founder.0], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .db()?;
        for row in rows {
            let (key, on, ts, eid, name) = row.db()?;
            let key = key_of(&key)?;
            let m = members.entry(key).or_insert_with(|| blank(key));
            // In (ts, id) order: the last one is the active one.
            m.member = on;
            m.since = u(ts);
            m.last = Some(EntryId(b32(&eid)?));
            if on && name.is_some() {
                m.cert_name = name;
            }
        }
        for node in nodes(&g, id)? {
            if let Some(m) = members.get_mut(&node.author) {
                m.peers.push(node.peer);
                if node.name.is_some() {
                    m.peer_name = node.name;
                }
            }
        }
        let mut out: Vec<GroupMemberInfo> = Vec::with_capacity(members.len());
        out.extend(members.remove(&founder));
        out.extend(members.into_values());
        Ok(out)
    }

    /// The group nodes of a group's members: the `peer` entries that count, oldest first.
    pub fn group_nodes(&self, id: &GroupId) -> Result<Vec<GroupNode>> {
        nodes(&*self.reader_fresh()?, id)
    }

    /// How many releases have a visible record in the group.
    pub fn group_record_count(&self, id: &GroupId) -> Result<u64> {
        let g = self.reader_fresh()?;
        let n: i64 = g
            .query_row("SELECT count(DISTINCT version) FROM visible_records WHERE grp = ?1", [id.0], |r| r.get(0))
            .db()?;
        Ok(u(n))
    }

    /// Records an invite the founder made.
    pub fn add_group_invite(&self, invite: &Invite, name: Option<&str>, created: u64) -> Result<()> {
        self.lock()
            .conn
            .execute(
                "INSERT INTO group_invites (token, grp, name, data, created, expires) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![invite.token, invite.group.0, name, invite.to_cbor(), i(created), i(invite.expires)],
            )
            .db()?;
        Ok(())
    }

    /// The founder's invites for a group, newest first.
    pub fn group_invites(&self, id: &GroupId) -> Result<Vec<GroupInvite>> {
        let now = self.now();
        let g = self.reader()?;
        let mut st = g
            .prepare(
                "SELECT data, name, created, expires, used, used_by, cancelled FROM group_invites WHERE grp = ?1
                 ORDER BY created DESC, token",
            )
            .db()?;
        let rows = st
            .query_map([id.0], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<Vec<u8>>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                ))
            })
            .db()?;
        let mut out = Vec::new();
        for row in rows {
            let (data, name, created, expires, used, used_by, cancelled) = row.db()?;
            let invite = Invite::from_cbor(&data).map_err(|e| Error::Encoding(e.0))?;
            out.push(GroupInvite {
                id: invite_id(&invite.token),
                state: invite_state(used, cancelled, u(expires), now),
                invite,
                name,
                created: u(created),
                used_by: used_by.map(|k| key_of(&k)).transpose()?,
                used: used.map(u),
            });
        }
        Ok(out)
    }

    /// Takes an invite token for the identity `by`: when it is open, marks it used by `by` and gives the name the
    /// founder gave it. A token `by` used already is taken again while `by` is a member (its answer may have been
    /// lost); once `by` was removed, it is refused as used (SPEC §13: an invite admits one identity, once).
    pub fn claim_group_invite(
        &self,
        id: &GroupId,
        token: &[u8; 16],
        by: &PublicKey,
    ) -> Result<std::result::Result<Option<String>, InviteRefusal>> {
        let now = self.now();
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        type Row = (Option<String>, i64, Option<i64>, Option<Vec<u8>>, Option<i64>);
        let row: Option<Row> = tx
            .query_row(
                "SELECT name, expires, used, used_by, cancelled FROM group_invites WHERE token = ?1 AND grp = ?2",
                params![token, id.0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .db()?;
        let Some((name, expires, used, used_by, cancelled)) = row else { return Ok(Err(InviteRefusal::Unknown)) };
        if cancelled.is_some() {
            return Ok(Err(InviteRefusal::Cancelled));
        }
        if now > u(expires) {
            return Ok(Err(InviteRefusal::Expired));
        }
        if used.is_some() {
            let again = used_by.as_deref() == Some(by.0.as_slice()) && member_keys(&tx, id)?.contains(by);
            return Ok(if again { Ok(name) } else { Err(InviteRefusal::Used) });
        }
        tx.execute("UPDATE group_invites SET used = ?2, used_by = ?3 WHERE token = ?1", params![token, i(now), by.0])
            .db()?;
        tx.commit().db()?;
        Ok(Ok(name))
    }

    /// Gives back an invite [`Store::claim_group_invite`] took, when admitting failed after all.
    pub fn release_group_invite(&self, token: &[u8; 16]) -> Result<()> {
        self.lock()
            .conn
            .execute("UPDATE group_invites SET used = NULL, used_by = NULL WHERE token = ?1", [token])
            .db()?;
        Ok(())
    }

    /// Cancels an open invite; false when it is not open.
    pub fn cancel_group_invite(&self, id: &GroupId, token: &[u8; 16]) -> Result<bool> {
        let now = self.now();
        let n = self
            .lock()
            .conn
            .execute(
                "UPDATE group_invites SET cancelled = ?3
                 WHERE token = ?1 AND grp = ?2 AND used IS NULL AND cancelled IS NULL AND expires >= ?3",
                params![token, id.0, i(now)],
            )
            .db()?;
        Ok(n > 0)
    }
}

/// Who signed a `peer` entry for a peer ID in a group, whether or not the entry counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerOwner {
    /// The identity.
    pub author: PublicKey,
    /// The device key.
    pub signer: PublicKey,
    /// The `peer` entry.
    pub id: EntryId,
}

impl Store {
    /// The `ts` of a group's `member` and `unmember` entries for `key` by the founder (a register, SPEC §13).
    pub fn group_cert_ts(&self, id: &GroupId, key: &PublicKey) -> Result<Vec<u64>> {
        let g = self.reader_fresh()?;
        let mut st = g.prepare_cached("SELECT ts FROM group_certs WHERE grp = ?1 AND key = ?2").db()?;
        let rows = st.query_map(params![id.0, key.0], |r| r.get::<_, i64>(0)).db()?;
        rows.map(|r| r.db().map(u)).collect()
    }

    /// The `ts` of a group's `peer` entries by the device `signer` (a register, SPEC §13).
    pub fn group_peer_ts(&self, id: &GroupId, signer: &PublicKey) -> Result<Vec<u64>> {
        let g = self.reader_fresh()?;
        let mut st = g.prepare_cached("SELECT ts FROM group_peers WHERE grp = ?1 AND signer = ?2").db()?;
        let rows = st.query_map(params![id.0, signer.0], |r| r.get::<_, i64>(0)).db()?;
        rows.map(|r| r.db().map(u)).collect()
    }

    /// The active `peer` entry of the device `signer` in a group, whether or not it counts yet.
    pub fn group_peer_of(&self, id: &GroupId, signer: &PublicKey) -> Result<Option<EntryId>> {
        let g = self.reader_fresh()?;
        let id: Option<Vec<u8>> = g
            .query_row(
                "SELECT id FROM group_peers WHERE grp = ?1 AND signer = ?2 ORDER BY ts DESC, id DESC LIMIT 1",
                params![id.0, signer.0],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        id.map(|b| Ok(EntryId(b32(&b)?))).transpose()
    }

    /// The identity whose active `peer` entry in a group names the peer ID `peer` (bytes), member or not.
    pub fn group_peer_owner(&self, id: &GroupId, peer: &[u8]) -> Result<Option<PeerOwner>> {
        let g = self.reader_fresh()?;
        let row: Option<(Vec<u8>, Vec<u8>, Vec<u8>)> = g
            .query_row(
                "SELECT p.author, p.signer, p.id FROM group_peers p WHERE p.grp = ?1 AND p.peer = ?2
                   AND NOT EXISTS (SELECT 1 FROM group_peers q WHERE q.grp = p.grp AND q.signer = p.signer
                                     AND (q.ts > p.ts OR (q.ts = p.ts AND q.id > p.id)))
                 ORDER BY p.ts DESC LIMIT 1",
                params![id.0, peer],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .db()?;
        row.map(|(a, s, e)| Ok(PeerOwner { author: key_of(&a)?, signer: key_of(&s)?, id: EntryId(b32(&e)?) }))
            .transpose()
    }

    /// The valid `device` and `revoke` entries of an identity, oldest first.
    pub fn key_entries(&self, author: &PublicKey) -> Result<Vec<SignedEntry>> {
        let g = self.reader_fresh()?;
        let mut st = g
            .prepare_cached(
                "SELECT bytes, sig FROM entries
                 WHERE author = ?1 AND status = 0 AND v = 1 AND type IN ('device', 'revoke') AND bytes IS NOT NULL
                   AND grp IS NULL
                 ORDER BY ts, id",
            )
            .db()?;
        let rows = st.query_map([author.0], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))).db()?;
        rows.map(|r| {
            let (b, s) = r.db()?;
            let sig: [u8; 64] =
                s.try_into().map_err(|_| Error::Backend("stored signature of the wrong length".into()))?;
            Ok(SignedEntry { entry_bytes: b, sig: szn_model::Signature(sig) })
        })
        .collect()
    }

    /// The library folders shared with each group: `(root ID, group)`.
    pub fn root_groups(&self) -> Result<Vec<(i64, GroupId)>> {
        let g = self.reader()?;
        let mut st = g.prepare_cached("SELECT root, grp FROM root_groups ORDER BY root, grp").db()?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))).db()?;
        rows.map(|r| {
            let (root, grp) = r.db()?;
            Ok((root, GroupId(b32(&grp)?)))
        })
        .collect()
    }

    /// Shares a library folder with exactly these groups; true when that changed.
    pub fn set_root_groups(&self, root: i64, groups: &[GroupId]) -> Result<bool> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        let before: HashSet<Vec<u8>> = {
            let mut st = tx.prepare("SELECT grp FROM root_groups WHERE root = ?1").db()?;
            let rows = st.query_map([root], |r| r.get::<_, Vec<u8>>(0)).db()?;
            rows.collect::<rusqlite::Result<_>>().db()?
        };
        let after: HashSet<Vec<u8>> = groups.iter().map(|g| g.0.to_vec()).collect();
        if before == after {
            return Ok(false);
        }
        tx.execute("DELETE FROM root_groups WHERE root = ?1", [root]).db()?;
        for grp in &after {
            tx.execute("INSERT INTO root_groups (root, grp) VALUES (?1, ?2)", params![root, grp]).db()?;
        }
        tx.commit().db()?;
        Ok(true)
    }
}

fn nodes(conn: &Connection, id: &GroupId) -> Result<Vec<GroupNode>> {
    let mut st = conn
        .prepare_cached(
            "SELECT n.author, n.signer, n.peer, n.name, n.ts, n.id, e.bytes FROM group_nodes n
             JOIN entries e ON e.id = n.id WHERE n.grp = ?1 ORDER BY n.ts, n.id",
        )
        .db()?;
    let rows = st
        .query_map([id.0], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Vec<u8>>(5)?,
                r.get::<_, Option<Vec<u8>>>(6)?,
            ))
        })
        .db()?;
    let mut out = Vec::new();
    for row in rows {
        let (author, signer, peer, name, ts, eid, bytes) = row.db()?;
        let addrs = match bytes.as_deref().map(szn_model::decode_entry) {
            Some(Ok(szn_model::Entry { body: EntryBody::Peer(p), .. })) => p.addrs,
            _ => Vec::new(),
        };
        out.push(GroupNode {
            author: key_of(&author)?,
            signer: key_of(&signer)?,
            peer,
            addrs,
            name,
            ts: u(ts),
            id: EntryId(b32(&eid)?),
        });
    }
    Ok(out)
}

/// The store as one group's node sees it (SPEC §13): it takes that group's entries (and the public `device` and
/// `revoke` entries that check signatures), and lists, bundles and finds only the group's entries by its members.
#[derive(Clone)]
pub struct GroupScope {
    store: Arc<Store>,
    group: GroupId,
}

impl GroupScope {
    /// The scope of `group` in `store`.
    pub fn new(store: Arc<Store>, group: GroupId) -> Self {
        Self { store, group }
    }

    /// The group.
    pub fn group(&self) -> &GroupId {
        &self.group
    }

    /// The whole store.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// Several entries in one go, `device` and `revoke` entries first (as a response's entries go in).
    pub fn insert_all(&self, entries: &[SignedEntry]) -> Result<Vec<InsertOutcome>> {
        self.store.insert_all_in(entries, Some(&self.group))
    }

    /// The held entries of the group among `ids` (by anyone: credentials are checked by the receiver), after the
    /// public `device` and `revoke` entries of their authors, for `/szn/group/1` messages.
    pub fn credentials(&self, ids: &[EntryId]) -> Result<Vec<SignedEntry>> {
        let mut entries = Vec::new();
        let mut authors = Vec::new();
        for id in ids {
            if let Some(e) = EntryStore::get(self, id)?
                && !entries.contains(&e)
            {
                if let Ok(env) = szn_model::codec::decode_envelope(&e.entry_bytes)
                    && !authors.contains(&env.author)
                {
                    authors.push(env.author);
                }
                entries.push(e);
            }
        }
        let mut out = Vec::new();
        for a in &authors {
            out.extend(self.store.key_entries(a)?);
        }
        out.extend(entries);
        Ok(out)
    }

    fn items(&self, authors: &[PublicKey], types: Option<&[String]>) -> Result<Vec<SyncItem>> {
        let g = self.store.reader_fresh()?;
        let members = member_keys(&g, &self.group)?;
        let mut st = g
            .prepare_cached(&format!(
                "SELECT ts, id, type FROM entries WHERE author = ?1 AND grp = ?2 AND {IN_SYNC_SET}"
            ))
            .db()?;
        let mut items = Vec::new();
        for a in authors.iter().collect::<HashSet<_>>() {
            if !members.contains(a) {
                continue;
            }
            let rows = st
                .query_map(params![a.0, self.group.0], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, String>(2)?))
                })
                .db()?;
            for row in rows {
                let (ts, id, t) = row.db()?;
                if types.is_none_or(|types| types.contains(&t)) {
                    items.push(SyncItem { ts: u(ts), id: EntryId(b32(&id)?) });
                }
            }
        }
        items.sort();
        Ok(items)
    }
}

impl EntryStore for GroupScope {
    fn generation(&self) -> Option<u64> {
        self.store.generation()
    }

    fn state(&self, id: &EntryId) -> Result<EntryState> {
        self.store.state(id)
    }

    /// The group's held entries, and public `device` and `revoke` entries.
    fn get(&self, id: &EntryId) -> Result<Option<SignedEntry>> {
        let g = self.store.reader()?;
        let row: Option<(Vec<u8>, Vec<u8>)> = g
            .prepare_cached(
                "SELECT bytes, sig FROM entries WHERE id = ?1 AND status IN (0, 1, 2, 3, 4)
                   AND (grp = ?2 OR (grp IS NULL AND v = 1 AND type IN ('device', 'revoke')))",
            )
            .db()?
            .query_row(params![id.0, self.group.0], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .db()?;
        row.map(|(b, s)| {
            let sig: [u8; 64] =
                s.try_into().map_err(|_| Error::Backend("stored signature of the wrong length".into()))?;
            Ok(SignedEntry { entry_bytes: b, sig: szn_model::Signature(sig) })
        })
        .transpose()
    }

    /// The group's entries, and the public `device` and `revoke` entries; anything else is rejected
    /// ([`szn_model::RejectReason::Scope`]). No quota applies.
    fn insert(&self, entry: &SignedEntry) -> Result<InsertOutcome> {
        self.store.insert_checked(entry, None, Some(&mut |_: &Arrival<'_>| Take::Feed), Some(&self.group))
    }

    /// The group's entries by those of `authors` who are members now.
    fn sync_items(&self, authors: &[PublicKey]) -> Result<Vec<SyncItem>> {
        self.items(authors, None)
    }

    fn sync_items_typed(&self, authors: &[PublicKey], types: &[String]) -> Result<Vec<SyncItem>> {
        self.items(authors, Some(types))
    }

    fn bundle(&self, ids: &[EntryId]) -> Result<EntryBundle> {
        let g = self.store.reader_fresh()?;
        bundle_of(&g, ids.iter().copied(), Some(&self.group))
    }

    fn find(&self, query: &FindQuery) -> Result<FindPage> {
        let g = self.store.reader_fresh()?;
        find_in(&g, query, Some(&self.group))
    }
}
