//! Entry validity (SPEC §5): the rules that need no other entry, an author's device and revoke state (rules 3, 5, 6),
//! retracts (rule 7), clocks (rule 8) and registers.
//!
//! Rule 1 (size, encoding, signature) is checked before an entry is decoded ([`crate::codec::decode_envelope`],
//! [`crate::keys::verify`]); [`evaluate`] takes a decoded entry that passed it.
//!
//! Choices SPEC leaves open, taken on the strict side (each is reported with the code):
//! - a release has at least one disc, and each disc at least one track numbered 1 or more;
//! - a `cd` TOC has 1 to 99 entries numbered 1 to 99, strictly increasing;
//! - CD values (`crc32`, `crc32_skip_zero`, `ar1`, `ar2`) only on tracks of `cd` releases at 44100/16/2, and `ar1` and
//!   `ar2` never on track 0;
//! - at most one `tags` and one `thumb` file;
//! - a revoked device's entry listed in an available keep list is valid even while another revoke's keep-list blob
//!   is missing; an unlisted one waits for the missing blob;
//! - a keep-list blob that is not a CBOR array of 32-byte strings counts as an empty list;
//! - a retract whose target is not held is valid; it is checked again when the target arrives.

use std::collections::{HashMap, HashSet};

use crate::codec::decode_keep_list;
use crate::entry::{Device, Entry, EntryBody, EntryType, Revoke};
use crate::id::{BlobHash, EntryId, PublicKey};
use crate::paths::{check_collisions, check_component, check_path, release_paths};
use crate::release::{FileRole, Release, ReleaseKind};
use crate::store::PendingReason;

/// How far ahead of the local clock an entry's `ts` may be (SPEC §5 Clocks): 10 minutes.
pub const CLOCK_SLACK_MS: u64 = 10 * 60 * 1000;
/// Most discs in a release.
pub const MAX_DISCS: usize = 99;
/// Most tracks on a disc.
pub const MAX_TRACKS: usize = 999;
/// Most files in a release.
pub const MAX_FILES: usize = 10_000;

/// Whether entries of this `type` are signed by the root key (`device`, `revoke`), by name so that entries with an
/// unknown `v` are checked the same way (rule 3).
pub fn root_signed(type_name: &str) -> bool {
    EntryType::from_name(type_name).is_some_and(EntryType::signed_by_root)
}

/// The control types (SPEC §6): the entries a node takes from an author over its quota. They say who signs for the
/// author and what the author trusts, blocks, retracts and is called.
pub const CONTROL_TYPES: [&str; 8] = ["device", "revoke", "retract", "trust", "untrust", "block", "unblock", "profile"];

/// The key types (`device`, `revoke`): the only entries a node takes from an author at twice its quota (SPEC §6).
pub const KEY_TYPES: [&str; 2] = ["device", "revoke"];

/// Whether entries of this `type` are control entries (SPEC §6).
pub fn control(type_name: &str) -> bool {
    CONTROL_TYPES.contains(&type_name)
}

/// The `type` text of an entry.
pub fn type_name(entry: &Entry) -> &str {
    match &entry.body {
        EntryBody::Uninterpreted { type_name } => type_name,
        b => b.entry_type().expect("known type").name(),
    }
}

/// Whether `ts` is more than 10 minutes ahead of `now_ms` (rule 8).
pub fn from_the_future(ts: u64, now_ms: u64) -> bool {
    ts > now_ms.saturating_add(CLOCK_SLACK_MS)
}

/// The rules that depend on the entry alone: rule 3's signer role, rule 4, and the release conditions.
pub fn check_stateless(entry: &Entry) -> Result<(), String> {
    let name = type_name(entry);
    if root_signed(name) {
        if entry.signer != entry.author {
            return Err(format!("{name} not signed by the root key"));
        }
    } else if entry.signer == entry.author {
        return Err(format!("{name} signed by the root key"));
    }
    if entry.v != 1 {
        return Ok(());
    }
    match &entry.body {
        EntryBody::Device(Device { key, .. }) | EntryBody::Revoke(Revoke { key, .. }) if *key == entry.author => {
            Err(format!("{name} key is the author"))
        }
        EntryBody::Release(r) => check_release(r),
        EntryBody::Group(g) => check_group_name("group.name", &g.name, false),
        EntryBody::Member(m) if m.key == entry.author => Err("member key is the author".into()),
        EntryBody::Unmember(k) if k.key == entry.author => Err("unmember key is the author".into()),
        EntryBody::Member(m) => m.name.as_deref().map_or(Ok(()), |n| check_group_name("member.name", n, true)),
        EntryBody::Peer(p) => {
            if p.peer.is_empty() || p.peer.len() > MAX_PEER_ID_BYTES {
                return Err(format!("peer.peer is {} bytes", p.peer.len()));
            }
            if p.addrs.len() > MAX_PEER_ADDRS {
                return Err(format!("peer.addrs has {} addresses", p.addrs.len()));
            }
            if p.addrs.iter().any(|a| a.is_empty() || a.len() > MAX_ADDR_BYTES) {
                return Err("peer.addrs has an empty or overlong address".into());
            }
            p.name.as_deref().map_or(Ok(()), |n| check_group_name("peer.name", n, true))
        }
        _ => Ok(()),
    }
}

/// Longest group, member or peer name, in bytes (SPEC §13).
pub const MAX_GROUP_NAME: usize = 100;
/// Most addresses in a `peer` entry.
pub const MAX_PEER_ADDRS: usize = 16;
/// Longest peer ID in a `peer` entry, in bytes.
pub const MAX_PEER_ID_BYTES: usize = 64;
/// Longest address in a `peer` entry, in bytes.
pub const MAX_ADDR_BYTES: usize = 256;

/// A group, member or peer name: at most 100 bytes, no control characters, not empty unless `empty_ok`.
pub fn check_group_name(what: &str, name: &str, empty_ok: bool) -> Result<(), String> {
    if name.len() > MAX_GROUP_NAME {
        return Err(format!("{what} is over {MAX_GROUP_NAME} bytes"));
    }
    if name.chars().any(char::is_control) {
        return Err(format!("{what} has control characters"));
    }
    if !empty_ok && name.trim().is_empty() {
        return Err(format!("{what} is empty"));
    }
    Ok(())
}

/// SPEC §13 validity 2: which types carry a `group` field. A charter carries none; `member`, `unmember` and `peer`
/// carry one; the public-only types (`device`, `revoke`, `profile`, `trust`, `untrust`, `block`, `unblock`) never do.
/// Unknown types and other `v` may.
pub fn check_scope(env: &crate::codec::Envelope) -> Result<(), String> {
    let Some(t) = env.entry_type() else { return Ok(()) };
    match (t, env.group.is_some()) {
        (EntryType::Group, true) => Err("a group charter with a group field".into()),
        (EntryType::Member | EntryType::Unmember | EntryType::Peer, false) => {
            Err(format!("{} without a group field", t.name()))
        }
        (t, true) if !t.may_carry_group() => Err(format!("{} with a group field", t.name())),
        _ => Ok(()),
    }
}

/// The release conditions of SPEC §5, with the strict choices listed in the module documentation.
pub fn check_release(r: &Release) -> Result<(), String> {
    let cd_kind = r.kind == ReleaseKind::Cd;
    if r.discs.is_empty() || r.discs.len() > MAX_DISCS {
        return Err(format!("{} discs", r.discs.len()));
    }
    if (r.kind == ReleaseKind::Digital) != r.digital.is_some() {
        return Err("digital present without kind digital, or missing".into());
    }
    let one = |what: &str, s: &str| check_component(s).map_err(|e| format!("{what}: {}", e.reason()));
    one("folder", &r.folder)?;
    if let Some(c) = &r.container {
        one("container.zip", &c.zip)?;
        if let Some(root) = &c.root {
            one("container.root", root)?;
        }
    }
    for (i, d) in r.discs.iter().enumerate() {
        if d.n as usize != i + 1 {
            return Err("disc numbers not 1, 2, 3…".into());
        }
        if cd_kind != d.cd.is_some() {
            return Err(format!("disc {}: cd present on a release of kind {}, or missing", d.n, r.kind.name()));
        }
        if d.tracks.len() > MAX_TRACKS {
            return Err(format!("disc {}: {} tracks", d.n, d.tracks.len()));
        }
        if !d.tracks.iter().any(|t| t.n >= 1) {
            return Err(format!("disc {}: no track", d.n));
        }
        if let Some(cd) = &d.cd {
            if cd.toc.is_empty() || cd.toc.len() > 99 {
                return Err(format!("disc {}: TOC of {} entries", d.n, cd.toc.len()));
            }
            if cd.toc.first().is_some_and(|t| t.n == 0)
                || cd.toc.windows(2).any(|w| w[0].n >= w[1].n)
                || cd.toc.iter().any(|t| t.n > 99)
            {
                return Err(format!("disc {}: TOC numbers not increasing in 1–99", d.n));
            }
        }
        let mut prev: Option<u32> = None;
        for t in &d.tracks {
            let at = || format!("disc {} track {}", d.n, t.n);
            if prev.is_some_and(|p| p >= t.n) {
                return Err(format!("{}: track numbers not increasing", at()));
            }
            prev = Some(t.n);
            match &d.cd {
                None if t.n == 0 => return Err(format!("{}: track 0 on a disc without cd", at())),
                Some(cd) if t.n >= 1 && !cd.toc.iter().any(|e| e.audio && u32::from(e.n) == t.n) => {
                    return Err(format!("{}: not an audio track of the TOC", at()));
                }
                _ => {}
            }
            if t.rate == 0 || !matches!(t.bits, 16 | 24) || !matches!(t.channels, 1 | 2) || t.frames == 0 {
                return Err(format!(
                    "{}: format {} Hz, {} bits, {} channels, {} frames",
                    at(),
                    t.rate,
                    t.bits,
                    t.channels,
                    t.frames
                ));
            }
            let cd_values = t.crc32.is_some() || t.crc32_skip_zero.is_some() || t.ar1.is_some() || t.ar2.is_some();
            if cd_values && !(cd_kind && t.rate == 44100 && t.bits == 16 && t.channels == 2) {
                return Err(format!("{}: CD values on a track that is not CD audio", at()));
            }
            if t.n == 0 && (t.ar1.is_some() || t.ar2.is_some()) {
                return Err(format!("{}: AccurateRip values on track 0", at()));
            }
            if let Some(p) = &t.path {
                check_path(p).map_err(|e| format!("{}: path: {}", at(), e.reason()))?;
            }
        }
    }
    if r.files.len() > MAX_FILES {
        return Err(format!("{} files", r.files.len()));
    }
    let (mut tags, mut thumbs) = (0, 0);
    for f in &r.files {
        match (f.role.pathless(), &f.path) {
            (true, Some(_)) => return Err(format!("{} file with a path", f.role.name())),
            (false, None) => return Err(format!("{} file without a path", f.role.name())),
            (false, Some(p)) => check_path(p).map_err(|e| format!("file {p:?}: {}", e.reason()))?,
            (true, None) => {}
        }
        tags += (f.role == FileRole::Tags) as u32;
        thumbs += (f.role == FileRole::Thumb) as u32;
    }
    if tags > 1 || thumbs > 1 {
        return Err("more than one tags or thumb file".into());
    }
    check_collisions(release_paths(r)).map_err(|e| format!("paths: {}", e.reason()))
}

/// What one of the author's device keys allows for one entry it signed (rules 5 and 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceStatus {
    /// An authorised device that is not revoked, or a revoked one whose keep lists name the entry.
    Valid,
    /// No valid `device` entry for the key is known.
    Unknown,
    /// Revoked, the entry is in no available keep list, and this keep-list blob is missing.
    WaitingForKeepList(BlobHash),
    /// Revoked and the entry is in no keep list.
    Revoked,
}

#[derive(Clone, Debug, Default)]
struct DeviceKey {
    /// `(ts, id, label)` of the latest valid `device` entry.
    latest: Option<(u64, EntryId, Option<String>)>,
    /// The valid `revoke` entries for the key: their ID, inline keep list, and keep-list blob.
    revokes: Vec<(EntryId, HashSet<EntryId>, Option<BlobHash>)>,
}

/// One author's device keys, from their valid `device` and `revoke` entries and the keep-list blobs held.
#[derive(Clone, Debug)]
pub struct KeyState {
    author: PublicKey,
    devices: HashMap<PublicKey, DeviceKey>,
    keep_blobs: HashMap<BlobHash, HashSet<EntryId>>,
}

impl KeyState {
    /// No device known.
    pub fn new(author: PublicKey) -> Self {
        Self { author, devices: HashMap::new(), keep_blobs: HashMap::new() }
    }

    /// The author.
    pub fn author(&self) -> PublicKey {
        self.author
    }

    /// Adds a `device` or `revoke` entry of the author that is valid (it passed [`check_stateless`] and is not from
    /// the future). Other entries are ignored. Adding an entry twice changes nothing.
    pub fn add(&mut self, id: EntryId, entry: &Entry) {
        if entry.author != self.author || entry.v != 1 {
            return;
        }
        match &entry.body {
            EntryBody::Device(d) => {
                let dev = self.devices.entry(d.key).or_default();
                if dev.latest.as_ref().is_none_or(|(ts, i, _)| (entry.ts, id) > (*ts, *i)) {
                    dev.latest = Some((entry.ts, id, d.label.clone()));
                }
            }
            EntryBody::Revoke(r) => {
                let dev = self.devices.entry(r.key).or_default();
                if !dev.revokes.iter().any(|(i, _, _)| *i == id) {
                    let keep = r.keep.iter().flatten().copied().collect();
                    dev.revokes.push((id, keep, r.keep_blob));
                }
            }
            _ => {}
        }
    }

    /// Adds a keep-list blob's bytes. A blob that is not a valid keep list counts as an empty list.
    pub fn add_keep_blob(&mut self, hash: BlobHash, data: &[u8]) {
        let ids = decode_keep_list(data).map(|v| v.into_iter().collect()).unwrap_or_default();
        self.keep_blobs.insert(hash, ids);
    }

    /// The keep-list blobs named by the author's revokes that are not held.
    pub fn missing_keep_blobs(&self) -> Vec<BlobHash> {
        let mut out: Vec<BlobHash> = self
            .devices
            .values()
            .flat_map(|d| d.revokes.iter().filter_map(|(_, _, b)| *b))
            .filter(|b| !self.keep_blobs.contains_key(b))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Whether the key has a valid `revoke` (revocation is permanent, rule 5).
    pub fn is_revoked(&self, device: &PublicKey) -> bool {
        self.devices.get(device).is_some_and(|d| !d.revokes.is_empty())
    }

    /// Whether the key has a valid `device` entry.
    pub fn is_authorised(&self, device: &PublicKey) -> bool {
        self.devices.get(device).is_some_and(|d| d.latest.is_some())
    }

    /// The label of the latest `device` entry for the key.
    pub fn label(&self, device: &PublicKey) -> Option<&str> {
        self.devices.get(device)?.latest.as_ref()?.2.as_deref()
    }

    /// The device keys with a valid `device` entry, revoked or not.
    pub fn devices(&self) -> impl Iterator<Item = &PublicKey> {
        self.devices.iter().filter(|(_, d)| d.latest.is_some()).map(|(k, _)| k)
    }

    /// Rules 5 and 6 for an entry with ID `id` signed by `device`.
    pub fn device_status(&self, device: &PublicKey, id: &EntryId) -> DeviceStatus {
        let Some(dev) = self.devices.get(device).filter(|d| d.latest.is_some()) else { return DeviceStatus::Unknown };
        if dev.revokes.is_empty() {
            return DeviceStatus::Valid;
        }
        let mut missing = None;
        for (_, keep, blob) in &dev.revokes {
            if keep.contains(id) {
                return DeviceStatus::Valid;
            }
            match blob.map(|b| (b, self.keep_blobs.get(&b))) {
                Some((_, Some(list))) if list.contains(id) => return DeviceStatus::Valid,
                Some((b, None)) => missing = missing.or(Some(b)),
                _ => {}
            }
        }
        missing.map_or(DeviceStatus::Revoked, DeviceStatus::WaitingForKeepList)
    }
}

/// The outcome of the validity rules for one entry that passed rule 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Valid, and interpreted.
    Valid,
    /// Valid under rules 1–3 and 8, stored and relayed but not interpreted: an unknown `type`, a `v` other than 1, or
    /// a note with an unknown `kind` or target variant.
    Uninterpreted,
    /// Stored, not interpreted or relayed until the reason clears.
    Pending(PendingReason),
    /// Signed by a revoked device and in no keep list. Invalid, but a later `revoke` of the same key can list it, so
    /// a node keeps the bytes.
    Revoked,
    /// Breaks a rule whatever else arrives.
    Invalid(String),
}

/// What [`evaluate`] needs to know of a retract's target when it is held: its author and `type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetInfo<'a> {
    /// The target's `author`.
    pub author: PublicKey,
    /// The target's `type` text.
    pub type_name: &'a str,
}

/// Rule 7 for a retract by `author` whose target is held.
pub fn check_retract_target(author: &PublicKey, target: TargetInfo<'_>) -> Result<(), String> {
    if target.author != *author {
        return Err("retract of another author's entry".into());
    }
    if matches!(target.type_name, "device" | "revoke" | "retract" | "group" | "member" | "unmember" | "peer") {
        return Err(format!("retract of a {} entry", target.type_name));
    }
    Ok(())
}

/// Rules 2–8 for a decoded entry with ID `id` that passed rule 1, given the author's key state, the retract target
/// if the entry is a retract whose target is held, and the local clock. A body that does not fit its known type
/// ([`crate::codec::BodyError`]) is invalid before this is called.
pub fn evaluate(entry: &Entry, id: &EntryId, keys: &KeyState, target: Option<TargetInfo<'_>>, now_ms: u64) -> Verdict {
    if let Err(e) = check_stateless(entry) {
        return Verdict::Invalid(e);
    }
    if !root_signed(type_name(entry)) {
        match keys.device_status(&entry.signer, id) {
            DeviceStatus::Valid => {}
            DeviceStatus::Unknown => return Verdict::Pending(PendingReason::UnknownDevice),
            DeviceStatus::WaitingForKeepList(b) => return Verdict::Pending(PendingReason::WaitingForKeepList(b)),
            DeviceStatus::Revoked => return Verdict::Revoked,
        }
    }
    if let (EntryBody::Retract(_), Some(t)) = (&entry.body, target)
        && let Err(e) = check_retract_target(&entry.author, t)
    {
        return Verdict::Invalid(e);
    }
    if from_the_future(entry.ts, now_ms) {
        return Verdict::Pending(PendingReason::FromTheFuture);
    }
    match entry.body {
        EntryBody::Uninterpreted { .. } => Verdict::Uninterpreted,
        _ => Verdict::Valid,
    }
}

/// A register (SPEC §5 Clocks): the entries of one author that replace each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Register {
    /// `trust` and `untrust` of one key.
    Trust(PublicKey),
    /// `block` and `unblock` of one key.
    Block(PublicKey),
    /// `profile`.
    Profile,
}

impl Register {
    /// The register an entry body belongs to, if any.
    pub fn of(body: &EntryBody) -> Option<Register> {
        Some(match body {
            EntryBody::Trust(t) => Register::Trust(t.key),
            EntryBody::Untrust(k) => Register::Trust(k.key),
            EntryBody::Block(b) => Register::Block(b.key),
            EntryBody::Unblock(k) => Register::Block(k.key),
            EntryBody::Profile(_) => Register::Profile,
            _ => return None,
        })
    }
}

/// The active entry of a register among its valid, non-retracted entries `(ts, id)`: the highest `(ts, entry_id)`,
/// IDs compared bytewise.
pub fn active(entries: impl IntoIterator<Item = (u64, EntryId)>) -> Option<(u64, EntryId)> {
    entries.into_iter().max()
}

/// The `ts` a signing client gives a new entry: `max(now_ms, 1 + the highest ts in its register)`.
pub fn signing_ts(now_ms: u64, register_ts: impl IntoIterator<Item = u64>) -> u64 {
    register_ts.into_iter().map(|t| t.saturating_add(1)).fold(now_ms, u64::max)
}
