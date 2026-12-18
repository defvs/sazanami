//! Private groups (SPEC §13): founding, invites, joining, removal, leaving and the group folder, and the API's views
//! of groups. The groups' nodes run in [`crate::net::group_nodes`]; this module only reads and writes the store and
//! the data folder.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use libp2p::{Multiaddr, PeerId};
use serde_json::{Value, json};
use szn_model::invite::{INVITE_LIFETIME_MS, Invite, MAX_INVITE_ADDRS};
use szn_model::validity::check_group_name;
use szn_model::{
    Charter, EntryBody, EntryId, GroupId, KeyRole, KeyTarget, PeerNode, PublicKey, fingerprint, key_to_text,
};
use szn_store::{GroupInvite, GroupMemberInfo, GroupState, PrivateGroup};

use crate::state::{Node, now_ms};

/// What the network says of a group's node, for the views.
#[derive(Clone, Debug)]
pub struct GroupNetView {
    /// The node's peer ID.
    pub peer: PeerId,
    /// Its listen addresses.
    pub listen: Vec<Multiaddr>,
    /// Its confirmed external addresses.
    pub external: Vec<Multiaddr>,
    /// Connected peers: peer ID, the address of a connection, and whether every connection is relayed.
    pub connected: Vec<(PeerId, Option<Multiaddr>, bool)>,
}

/// The group named by `text`: 64 hex characters, a prefix of at least 8, or its name (any case) when one group of
/// the node has it.
pub fn resolve(node: &Node, text: &str) -> Result<PrivateGroup> {
    let t = text.trim();
    let groups = node.store.private_groups()?;
    let lower = t.to_lowercase();
    if lower.len() >= 8 && lower.len() <= 64 && lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        let found: Vec<&PrivateGroup> = groups.iter().filter(|g| g.id.to_hex().starts_with(&lower)).collect();
        match found.as_slice() {
            [g] => return Ok((*g).clone()),
            [] => {}
            _ => bail!("{t} names more than one group: give more of its ID"),
        }
    }
    let named: Vec<&PrivateGroup> = groups.iter().filter(|g| g.name.to_lowercase() == lower).collect();
    match named.as_slice() {
        [g] => Ok((*g).clone()),
        [] => bail!("this node is in no group {t} (szn group list)"),
        _ => bail!("{t} names more than one group: give its ID"),
    }
}

/// The group a record, note or retract is signed for (`group` in the API): a group the node has joined, and the
/// node's identity in it, which `as_` (when given) must name.
pub fn signing_in(node: &Node, text: &str, as_: Option<&str>) -> Result<PrivateGroup> {
    let g = resolve(node, text)?;
    if g.state != GroupState::Joined {
        bail!("the group {} is {}: nothing can be signed for it", g.name, g.state.name());
    }
    if as_.is_some_and(|a| !a.trim().is_empty()) && node.resolve_as(as_)? != g.identity {
        bail!(
            "this node is in the group {} as {}: sign for it without --as, or with that identity",
            g.name,
            fingerprint(&g.identity, KeyRole::Identity)
        );
    }
    node.can_sign(&g.identity)?;
    Ok(g)
}

/// The group of an entry the node holds (`None` for a public one, or one it does not hold).
pub fn entry_group(node: &Node, id: &EntryId) -> Result<Option<GroupId>> {
    Ok(node.store.entry_info(id)?.and_then(|i| i.group))
}

/// `group` of an entry in the views: `{id, name}` of its group, or null for a public entry.
pub fn entry_group_ref(node: &Node, id: &EntryId) -> Value {
    group_ref(node, entry_group(node, id).ok().flatten().as_ref())
}

/// `{id, name}` of a group for the views (the name as the node knows it, or null), or null for none.
pub fn group_ref(node: &Node, g: Option<&GroupId>) -> Value {
    match g {
        None => Value::Null,
        Some(id) => {
            let name = node.store.private_group(id).ok().flatten().map(|g| g.name);
            json!({ "id": id.to_hex(), "name": name })
        }
    }
}

/// The group's node folder, `groups/<id>/net/`, made private.
#[allow(clippy::disallowed_methods, reason = "the data folder")]
pub fn net_dir(node: &Node, id: &GroupId) -> Result<PathBuf> {
    let dir = node.paths.group_net(id);
    if !dir.exists() {
        szn_sys::private::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    Ok(dir)
}

/// The peer ID of the node's group node for `id` (its key is made at the first call).
pub fn peer_id(node: &Node, id: &GroupId) -> Result<PeerId> {
    let dir = net_dir(node, id)?;
    let key = szn_net::load_keypair(&dir).map_err(|e| anyhow!("the group node's key: {e}"))?;
    Ok(key.public().to_peer_id())
}

/// Signs the node's `peer` entry for a group: its group node's peer ID, `addrs`, and the identity's profile name.
pub fn sign_peer(node: &Node, g: &PrivateGroup, addrs: Vec<Vec<u8>>) -> Result<EntryId> {
    let peer = peer_id(node, &g.id)?.to_bytes();
    let name = crate::show::name_of(node, &g.identity).filter(|n| check_group_name("name", n, true).is_ok());
    node.publish_in(&g.identity, EntryBody::Peer(PeerNode { peer, addrs, name }), Some(&g.id))
}

/// A folder for a new group: `<download_dir>/Groups/<name>`, with a number added when the name is taken.
fn new_folder(node: &Node, name: &str) -> Result<PathBuf> {
    let base = node.download_dir().join("Groups");
    let stem = szn_model::map_name(name);
    let taken: HashSet<PathBuf> = node.store.private_groups()?.into_iter().filter_map(|g| g.folder).collect();
    let roots: HashSet<PathBuf> = node.store.roots()?.into_iter().map(|r| r.path).collect();
    for n in 1u32.. {
        let p = if n == 1 { base.join(&stem) } else { base.join(format!("{stem} ({n})")) };
        if !szn_sys::vfs::exists(&p) && !taken.contains(&p) && !roots.contains(&p) {
            return Ok(p);
        }
    }
    unreachable!()
}

/// Shares a library folder with one more group (adding it as a library folder, not shared publicly, when it is not
/// one); returns its root ID and canonical path.
pub(crate) fn share_with(node: &Node, path: &Path, id: &GroupId) -> Result<(i64, PathBuf)> {
    szn_sys::vfs::create_dir_all(path).with_context(|| format!("creating {}", path.display()))?;
    let existing =
        szn_sys::path::canonical(path).ok().and_then(|p| node.store.roots().ok()?.into_iter().find(|r| r.path == p));
    let (root, p) = match existing {
        Some(r) => (r.id, r.path),
        None => {
            let v = crate::librarian::add(node, path, false, true)?;
            let id = v["id"].as_i64().ok_or_else(|| anyhow!("adding {}: no folder ID", path.display()))?;
            let p = v["path"].as_str().map(PathBuf::from).unwrap_or_else(|| path.to_path_buf());
            (id, p)
        }
    };
    let mut groups = groups_of_root(node, root)?;
    if !groups.contains(id) {
        groups.push(*id);
        node.store.set_root_groups(root, &groups)?;
    }
    Ok((root, p))
}

/// The groups a library folder is shared with.
pub fn groups_of_root(node: &Node, root: i64) -> Result<Vec<GroupId>> {
    Ok(node.store.root_groups()?.into_iter().filter(|(r, _)| *r == root).map(|(_, g)| g).collect())
}

/// Makes the group folder of a group the node founded or joins.
pub(crate) fn make_folder(node: &Node, g: &PrivateGroup) -> Result<()> {
    let path = new_folder(node, &g.name)?;
    let (_, p) = share_with(node, &path, &g.id)?;
    node.store.set_private_group_folder(&g.id, Some(&p))?;
    Ok(())
}

/// `POST /api/groups`: the charter, the group folder and the founder's `peer` entry.
pub fn create(node: &Node, name: &str, as_: Option<&str>) -> Result<GroupId> {
    let name = name.trim();
    check_group_name("name", name, false).map_err(|e| anyhow!("{e}"))?;
    let identity = node.signer(as_)?;
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|e| anyhow!("random: {e}"))?;
    let charter = node.publish_in(&identity, EntryBody::Group(Charter { name: name.to_owned(), nonce }), None)?;
    let id = GroupId(charter.0);
    let g = PrivateGroup {
        id,
        name: name.to_owned(),
        founder: identity,
        identity,
        state: GroupState::Joined,
        folder: None,
        joined: now_ms(),
        invite: None,
        error: None,
        created: None,
    };
    node.store.add_private_group(&g)?;
    sign_peer(node, &g, Vec::new())?;
    make_folder(node, &g)?;
    Ok(id)
}

/// The addresses an invite gives: external ones first, then the others, loopback last; at most 8.
pub fn invite_addrs(view: Option<&GroupNetView>, stored: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut list: Vec<Multiaddr> = Vec::new();
    match view {
        Some(v) => {
            let loopback = |a: &Multiaddr| {
                a.iter().any(|p| match p {
                    libp2p::multiaddr::Protocol::Ip4(ip) => ip.is_loopback(),
                    libp2p::multiaddr::Protocol::Ip6(ip) => ip.is_loopback(),
                    _ => false,
                })
            };
            let mut rest: Vec<Multiaddr> = v.listen.iter().filter(|a| !v.external.contains(a)).cloned().collect();
            rest.sort_by_key(loopback);
            list.extend(v.external.iter().cloned());
            list.extend(rest);
        }
        None => list.extend(stored.iter().filter_map(|b| Multiaddr::try_from(b.clone()).ok())),
    }
    let mut out: Vec<Vec<u8>> = Vec::new();
    for a in list {
        let b = a.to_vec();
        if !out.contains(&b) && b.len() <= szn_model::validity::MAX_ADDR_BYTES {
            out.push(b);
        }
    }
    out.truncate(MAX_INVITE_ADDRS);
    out
}

/// `POST /api/groups/{id}/invite` (founder only).
pub fn invite(node: &Node, g: &PrivateGroup, name: Option<&str>, view: Option<&GroupNetView>) -> Result<Value> {
    if !g.is_founder() {
        bail!("only the founder of {} makes invites", g.name);
    }
    if g.state != GroupState::Joined {
        bail!("{} is {}", g.name, g.state.name());
    }
    let name = name.map(str::trim).filter(|n| !n.is_empty());
    if let Some(n) = name {
        check_group_name("name", n, true).map_err(|e| anyhow!("{e}"))?;
    }
    let own = node.device_of(&g.identity).ok_or_else(|| anyhow!("no device key for the group's identity"))?;
    let stored = node.store.group_nodes(&g.id)?.into_iter().find(|n| n.signer == own).map(|n| n.addrs);
    let stored = stored.unwrap_or_default();
    let mut token = [0u8; 16];
    getrandom::fill(&mut token).map_err(|e| anyhow!("random: {e}"))?;
    let now = now_ms();
    let inv = Invite {
        group: g.id,
        name: g.name.clone(),
        founder: g.founder,
        peer: peer_id(node, &g.id)?.to_bytes(),
        addrs: invite_addrs(view, &stored),
        token,
        expires: now + INVITE_LIFETIME_MS,
    };
    node.store.add_group_invite(&inv, name, now)?;
    let made = node.store.group_invites(&g.id)?.into_iter().find(|i| i.invite.token == token);
    made.map(|i| invite_json(node, g, &i)).ok_or_else(|| anyhow!("the new invite was not stored"))
}

/// The invite named by `text` (16 hex characters, or a prefix of at least 8).
fn find_invite(node: &Node, g: &PrivateGroup, text: &str) -> Result<GroupInvite> {
    let t = text.trim().to_lowercase();
    if t.len() < 8 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{text} is not an invite ID (8 to 16 hex characters)");
    }
    let found: Vec<GroupInvite> =
        node.store.group_invites(&g.id)?.into_iter().filter(|i| i.id.starts_with(&t)).collect();
    match found.len() {
        1 => Ok(found.into_iter().next().unwrap_or_else(|| unreachable!())),
        0 => bail!("{} has no invite {text}", g.name),
        _ => bail!("{text} names more than one invite: give more of its ID"),
    }
}

/// `POST /api/groups/{id}/invites/{invite}/cancel` (founder only).
pub fn cancel(node: &Node, g: &PrivateGroup, text: &str) -> Result<Value> {
    if !g.is_founder() {
        bail!("only the founder of {} has invites", g.name);
    }
    let i = find_invite(node, g, text)?;
    if !node.store.cancel_group_invite(&g.id, &i.invite.token)? {
        bail!("the invite {} is {}", i.id, i.state.name());
    }
    let i = find_invite(node, g, &i.id)?;
    Ok(invite_json(node, g, &i))
}

/// `POST /api/groups/join`: records the group as joining (its node joins in the background).
pub fn join(node: &Node, link: &str, as_: Option<&str>) -> Result<GroupId> {
    let inv = Invite::parse(link).map_err(|e| anyhow!("{e}"))?;
    if inv.expires <= now_ms() {
        bail!("this invite to {} has expired", inv.name);
    }
    PeerId::from_bytes(&inv.peer).map_err(|_| anyhow!("the invite names no valid peer"))?;
    if let Some(g) = node.store.private_group(&inv.group)? {
        bail!("this node is in {} already ({})", g.name, g.state.name());
    }
    let identity = node.signer(as_)?;
    if identity == inv.founder {
        bail!("this invite is from {} itself", node.label(&identity));
    }
    let name = if check_group_name("name", &inv.name, false).is_ok() { inv.name.clone() } else { "group".into() };
    let g = PrivateGroup {
        id: inv.group,
        name,
        founder: inv.founder,
        identity,
        state: GroupState::Joining,
        folder: None,
        joined: now_ms(),
        invite: Some(inv),
        error: None,
        created: None,
    };
    node.store.add_private_group(&g)?;
    sign_peer(node, &g, Vec::new())?;
    make_folder(node, &g)?;
    Ok(g.id)
}

/// The member of a group named by `text`: an identity key or follow link, the start of its fingerprint (4 characters
/// or more), or its name in the group (any case).
fn find_member(node: &Node, g: &PrivateGroup, text: &str) -> Result<GroupMemberInfo> {
    let members = node.store.group_members(&g.id)?;
    if let Ok(k) = crate::resolve::identity_key(text) {
        return members.into_iter().find(|m| m.key == k).ok_or_else(|| anyhow!("{text} is not in {}", g.name));
    }
    let lower = text.trim().to_lowercase();
    let prefix = lower.strip_prefix("szn1").unwrap_or(&lower);
    let found: Vec<GroupMemberInfo> = members
        .into_iter()
        .filter(|m| {
            (prefix.len() >= 4 && fingerprint(&m.key, KeyRole::Identity).starts_with(prefix))
                || member_name(node, g, m).is_some_and(|n| n.to_lowercase() == lower)
        })
        .collect();
    match found.len() {
        1 => Ok(found.into_iter().next().unwrap_or_else(|| unreachable!())),
        0 => bail!("{text} is not in {}", g.name),
        _ => bail!("{text} names more than one member of {}: give their key", g.name),
    }
}

/// `POST /api/groups/{id}/remove` (founder only): signs the `unmember` entry; the answer is the member row.
pub fn remove(node: &Node, g: &PrivateGroup, text: &str, online: &HashSet<PublicKey>) -> Result<Value> {
    if !g.is_founder() {
        bail!("only the founder of {} removes members", g.name);
    }
    let m = find_member(node, g, text)?;
    if m.founder {
        bail!("the founder cannot be removed from {}", g.name);
    }
    if !m.member {
        bail!("{} was removed from {} already", member_label(node, g, &m), g.name);
    }
    node.publish_in(&g.identity, EntryBody::Unmember(KeyTarget { key: m.key }), Some(&g.id))?;
    let m = node
        .store
        .group_members(&g.id)?
        .into_iter()
        .find(|x| x.key == m.key)
        .ok_or_else(|| anyhow!("the member is gone"))?;
    Ok(member_json(node, g, &m, online))
}

/// `POST /api/groups/{id}/leave`: forgets the group and removes its node's folder (the caller stops its node
/// first). The group folder stays a library folder, shared with nobody; its files are untouched.
#[allow(clippy::disallowed_methods, reason = "the group's node folder, in the data folder")]
pub fn leave(node: &Node, g: &PrivateGroup) -> Result<Value> {
    if g.is_founder() {
        bail!("the founder cannot leave {}", g.name);
    }
    node.store.forget_private_group(&g.id)?;
    let dir = node.paths.group(&g.id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
    }
    crate::librarian::sweep(node);
    Ok(json!({ "left": g.id.to_hex() }))
}

/// `POST /api/groups/{id}/folder`: moves the group folder (the old one stays a library folder, no longer shared with
/// the group).
pub fn set_folder(node: &Node, g: &PrivateGroup, path: &Path) -> Result<()> {
    if !path.is_absolute() {
        bail!("{}: give an absolute path", path.display());
    }
    let (root, p) = share_with(node, path, &g.id)?;
    if let Some(old) = &g.folder
        && *old != p
        && let Some(r) = node.store.roots()?.into_iter().find(|r| r.path == *old)
        && r.id != root
    {
        let rest: Vec<GroupId> = groups_of_root(node, r.id)?.into_iter().filter(|x| *x != g.id).collect();
        node.store.set_root_groups(r.id, &rest)?;
        crate::librarian::sweep(node);
    }
    node.store.set_private_group_folder(&g.id, Some(&p))?;
    Ok(())
}

// ---- Views ----

/// The name of a member: their `peer` entry's, else the certificate's; the node's own identity falls back to its
/// profile name.
fn member_name(node: &Node, g: &PrivateGroup, m: &GroupMemberInfo) -> Option<String> {
    m.name().map(str::to_owned).or_else(|| (m.key == g.identity).then(|| crate::show::name_of(node, &m.key)).flatten())
}

fn member_label(node: &Node, g: &PrivateGroup, m: &GroupMemberInfo) -> String {
    let fp = fingerprint(&m.key, KeyRole::Identity);
    match member_name(node, g, m) {
        Some(n) => format!("{n} ({fp})"),
        None => fp,
    }
}

/// `{key, fp, name}` of an identity in a group.
fn person(node: &Node, g: &PrivateGroup, members: &[GroupMemberInfo], k: &PublicKey) -> Value {
    let name = match members.iter().find(|m| m.key == *k) {
        Some(m) => member_name(node, g, m),
        None => (*k == g.identity).then(|| crate::show::name_of(node, k)).flatten(),
    };
    json!({ "key": key_to_text(k, KeyRole::Identity), "fp": fingerprint(k, KeyRole::Identity), "name": name })
}

/// The identities with a group node connected now; the node's own identity while its group node runs.
pub fn online(g: &PrivateGroup, members: &[GroupMemberInfo], view: Option<&GroupNetView>) -> HashSet<PublicKey> {
    let Some(v) = view else { return HashSet::new() };
    let connected: HashSet<Vec<u8>> = v.connected.iter().map(|(p, _, _)| p.to_bytes()).collect();
    let mut out: HashSet<PublicKey> =
        members.iter().filter(|m| m.member && m.peers.iter().any(|p| connected.contains(p))).map(|m| m.key).collect();
    out.insert(g.identity);
    out
}

/// A member row (SPEC §13, Local API).
pub fn member_json(node: &Node, g: &PrivateGroup, m: &GroupMemberInfo, online: &HashSet<PublicKey>) -> Value {
    json!({
        "key": key_to_text(&m.key, KeyRole::Identity),
        "fp": fingerprint(&m.key, KeyRole::Identity),
        "name": member_name(node, g, m),
        "role": if m.founder { "founder" } else { "member" },
        "state": if m.member { "member" } else { "removed" },
        "since_ms": m.since,
        "online": m.member && online.contains(&m.key),
        "peers": m.peers.iter().map(|p| crate::views::libp2p_peer_text(p)).collect::<Vec<_>>(),
        "you": m.key == g.identity,
    })
}

/// An invite row.
pub fn invite_json(node: &Node, g: &PrivateGroup, i: &GroupInvite) -> Value {
    let members = node.store.group_members(&g.id).unwrap_or_default();
    let open = i.state == szn_store::InviteState::Open;
    json!({
        "id": i.id,
        "name": i.name,
        "link": open.then(|| i.invite.to_link()),
        "created_ms": i.created,
        "expires_ms": i.invite.expires,
        "state": i.state.name(),
        "used_by": i.used_by.map(|k| person(node, g, &members, &k)),
        "used_ms": i.used,
    })
}

/// A group summary (SPEC §13, Local API).
pub fn summary(node: &Node, g: &PrivateGroup, view: Option<&GroupNetView>) -> Result<Value> {
    let members = node.store.group_members(&g.id)?;
    let online = online(g, &members, view);
    let current = members.iter().filter(|m| m.member).count();
    Ok(json!({
        "id": g.id.to_hex(),
        "name": g.name,
        "role": if g.is_founder() { "founder" } else { "member" },
        "state": g.state.name(),
        "founder": person(node, g, &members, &g.founder),
        "as": person(node, g, &members, &g.identity),
        "members": current.max(usize::from(g.state == GroupState::Joined)),
        "online": online.len(),
        "folder": g.folder,
        "created_ms": g.created,
        "joined_ms": g.joined,
        "error": g.error,
        "expires_ms": (g.state == GroupState::Joining).then(|| g.invite.as_ref().map(|i| i.expires)).flatten(),
    }))
}

/// `GET /api/groups/{id}`: the summary with `members`, `invites`, `net` and `records`.
pub fn show(node: &Node, g: &PrivateGroup, view: Option<&GroupNetView>) -> Result<Value> {
    let mut v = summary(node, g, view)?;
    let mut members = node.store.group_members(&g.id)?;
    let online = online(g, &members, view);
    let key = |m: &GroupMemberInfo| {
        (!m.founder, member_name(node, g, m).map(|n| n.to_lowercase()).unwrap_or_else(|| "\u{10ffff}".into()), m.key)
    };
    members.sort_by_cached_key(key);
    v["members"] = members.iter().map(|m| member_json(node, g, m, &online)).collect();
    let invites = if g.is_founder() { node.store.group_invites(&g.id)? } else { Vec::new() };
    v["invites"] = invites.iter().map(|i| invite_json(node, g, i)).collect();
    v["net"] = match view {
        Some(n) => {
            let owner = |p: &PeerId| {
                let b = p.to_bytes();
                members
                    .iter()
                    .find(|m| m.peers.contains(&b))
                    .map(|m| json!(key_to_text(&m.key, KeyRole::Identity)))
                    .unwrap_or(Value::Null)
            };
            json!({
                "peer": n.peer.to_string(),
                "listen": n.listen.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                "external": n.external.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                "connected": n.connected.iter().map(|(p, a, relayed)| json!({
                    "peer": p.to_string(), "key": owner(p), "addr": a.as_ref().map(|a| a.to_string()),
                    "relayed": relayed,
                })).collect::<Vec<_>>(),
            })
        }
        None => Value::Null,
    };
    v["records"] = json!(node.store.group_record_count(&g.id)?);
    Ok(v)
}
