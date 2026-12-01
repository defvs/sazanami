//! IDs and keys typed by the user: hex IDs or prefixes of 8+ characters (`entry:`, `version:`, `track:`, `toc:`,
//! `blob:` force a kind), identity keys as `szn1…` or follow links.

use anyhow::{Result, anyhow, bail};
use szn_model::{
    BlobHash, EntryBody, EntryId, HexPrefix, KeyRole, NoteTarget, PcmId, PublicKey, TocId, VersionId, key_from_text,
    parse_follow,
};
use szn_store::Resolved;

use crate::state::Node;

/// An identity key from `szn1…` text or a follow link.
pub fn identity_key(text: &str) -> Result<PublicKey> {
    let t = text.trim();
    parse_follow(t)
        .or_else(|_| key_from_text(t, KeyRole::Identity))
        .map_err(|e| anyhow!("{t} is not an identity key or follow link: {}", e.reason()))
}

/// A device key from `szd1…` text.
pub fn device_key(text: &str) -> Result<PublicKey> {
    key_from_text(text.trim(), KeyRole::Device).map_err(|e| anyhow!("{text} is not a device key: {}", e.reason()))
}

fn full<T>(hex: &str, make: fn([u8; 32]) -> T) -> Option<T> {
    let b: [u8; 32] = hex::decode(hex).ok()?.try_into().ok()?;
    Some(make(b))
}

/// What an ID typed by the user names. A full 64-character ID of a forced kind is taken as is; otherwise the store
/// resolves the prefix, and it must name exactly one thing (of the forced kind, if any).
pub fn resolve(node: &Node, text: &str) -> Result<Resolved> {
    let (kind, hex) = match text.split_once(':') {
        Some((k, h)) => (Some(k), h),
        None => (None, text),
    };
    let hex = hex.trim().to_ascii_lowercase();
    if hex.len() == 64 {
        let r = match kind {
            Some("version") => full(&hex, |b| Resolved::Version(VersionId(b))),
            Some("track") => full(&hex, |b| Resolved::Track(PcmId(b))),
            Some("blob") => full(&hex, |b| Resolved::Blob(BlobHash(b))),
            _ => None,
        };
        if let Some(r) = r {
            return Ok(r);
        }
    }
    let prefix: HexPrefix = hex.parse().map_err(|_| anyhow!("{text}: an ID is at least 8 hex characters"))?;
    let mut found = node.store.resolve(&prefix)?;
    if let Some(k) = kind {
        found.retain(|r| {
            matches!(
                (k, r),
                ("entry", Resolved::Entry(..))
                    | ("version", Resolved::Version(_))
                    | ("track", Resolved::Track(_))
                    | ("blob", Resolved::Blob(_))
            )
        });
    }
    match found.len() {
        0 => bail!("nothing known has the ID {text}"),
        1 => Ok(found.remove(0)),
        n => bail!("{text} names {n} things; give more characters or a kind (entry:, version:, track:)"),
    }
}

/// An entry the store holds.
pub fn entry(node: &Node, text: &str) -> Result<EntryId> {
    let t = text.strip_prefix("entry:").unwrap_or(text);
    match resolve(node, &format!("entry:{t}"))? {
        Resolved::Entry(id, _) => Ok(id),
        _ => unreachable!("filtered by kind"),
    }
}

/// A release by one of the node's identities (for `supersedes`; signing checks it is the identity acted as).
pub fn own_release(node: &Node, text: &str) -> Result<EntryId> {
    let id = entry(node, text)?;
    match crate::show::valid_entry(node, &id)? {
        Some(e) if node.device_of(&e.author).is_some() && matches!(e.body, EntryBody::Release(_)) => Ok(id),
        Some(_) => bail!("{text} is not one of your releases"),
        None => bail!("{text} is not a valid entry"),
    }
}

/// A note target: `toc:<64 hex>`, or an ID of an entry, version or track.
pub fn note_target(node: &Node, text: &str) -> Result<NoteTarget> {
    if let Some(h) = text.strip_prefix("toc:") {
        return full(&h.to_ascii_lowercase(), |b| NoteTarget::Toc(TocId(b)))
            .ok_or_else(|| anyhow!("a TOC ID is 64 hex characters"));
    }
    Ok(match resolve(node, text)? {
        Resolved::Entry(e, _) => NoteTarget::Entry(e),
        Resolved::Version(v) => NoteTarget::Version(v),
        Resolved::Track(p) => NoteTarget::Track(p),
        Resolved::Blob(_) => bail!("a note cannot target a blob"),
    })
}
