//! JSON forms of entries, records and keys for the local API (SPEC §10, Local API). IDs are lowercase hex, keys
//! `szn1…` (identities) and `szd1…` (devices) with their fingerprints, times Unix ms.

use serde_json::{Map, Value, json};
use szn_model::{
    Entry, EntryBody, EntryId, KeyRole, Note, NoteKind, NoteTarget, PublicKey, Release, ReleaseFile, TagsSnapshot,
    Track, fingerprint, key_to_text,
};
use szn_store::{AuthorClass, Status, TrustSets};

/// An identity key as text.
pub fn root_text(k: &PublicKey) -> String {
    key_to_text(k, KeyRole::Identity)
}

/// A device key as text.
pub fn device_text(k: &PublicKey) -> String {
    key_to_text(k, KeyRole::Device)
}

/// A key with its fingerprint and, when known, the class of its author.
pub fn author_json(k: &PublicKey, trust: Option<&TrustSets>, name: Option<&str>) -> Value {
    let mut v = json!({ "key": root_text(k), "fp": fingerprint(k, KeyRole::Identity) });
    if let Some(t) = trust {
        v["class"] = json!(class_name(t.class(k)));
        if let Some(p) = t.priority(k) {
            v["priority"] = json!(p);
        }
    }
    if let Some(n) = name {
        v["name"] = json!(n);
    }
    v
}

/// An author class name.
pub fn class_name(c: AuthorClass) -> &'static str {
    match c {
        AuthorClass::Own => "own",
        AuthorClass::Followed => "followed",
        AuthorClass::Trusted => "trusted",
        AuthorClass::Blocked => "blocked",
        AuthorClass::Unknown => "unknown",
    }
}

/// An entry status name.
pub fn status_name(s: Status) -> &'static str {
    match s {
        Status::Valid => "valid",
        Status::Uninterpreted => "uninterpreted",
        Status::Pending(_) => "pending",
        Status::Revoked => "revoked",
        Status::Invalid => "invalid",
        Status::Refused => "refused",
    }
}

/// A note target as `{kind: hex}`.
pub fn target_json(t: &NoteTarget) -> Value {
    match t {
        NoteTarget::Entry(e) => json!({ "entry": e.to_hex() }),
        NoteTarget::Version(v) => json!({ "version": v.to_hex() }),
        NoteTarget::Track(p) => json!({ "track": p.to_hex() }),
        NoteTarget::Toc(t) => json!({ "toc": t.to_hex() }),
    }
}

/// A note kind from its name.
pub fn note_kind(name: &str) -> Option<NoteKind> {
    [NoteKind::Preferred, NoteKind::BadRip, NoteKind::Metadata, NoteKind::SameRelease, NoteKind::Comment]
        .into_iter()
        .find(|k| k.name() == name)
}

fn note_json(n: &Note) -> Value {
    let mut v = json!({ "target": target_json(&n.target), "kind": n.kind.name() });
    if let Some(t) = &n.text {
        v["text"] = json!(t);
    }
    if let Some(f) = &n.fields {
        v["fields"] = json!(f);
    }
    if let Some(o) = &n.other {
        v["other"] = target_json(o);
    }
    v
}

fn track_json(t: &Track) -> Value {
    let mut v = json!({
        "n": t.n, "pcm_id": t.pcm_id.to_hex(), "rate": t.rate, "bits": t.bits, "channels": t.channels,
        "frames": t.frames,
    });
    let o = v.as_object_mut().expect("object");
    opt(o, "title", t.title.as_ref());
    opt(o, "artist", t.artist.as_ref());
    opt(o, "path", t.path.as_ref());
    if let Some(orig) = &t.orig {
        o.insert("orig".into(), json!({ "size": orig.size, "blake3": hex::encode(orig.blake3) }));
    }
    for (k, x) in [("crc32", t.crc32), ("crc32_skip_zero", t.crc32_skip_zero), ("ar1", t.ar1), ("ar2", t.ar2)] {
        if let Some(x) = x {
            o.insert(k.into(), json!(format!("{x:08X}")));
        }
    }
    v
}

fn opt<T: serde::Serialize>(o: &mut Map<String, Value>, k: &str, v: Option<T>) {
    if let Some(v) = v {
        o.insert(k.into(), json!(v));
    }
}

/// A release file.
pub fn file_json(f: &ReleaseFile) -> Value {
    json!({ "path": f.path, "role": f.role.name(), "disc": f.disc, "blob": f.blob.to_hex(), "size": f.size })
}

/// A release body.
pub fn release_json(r: &Release) -> Value {
    let mut v = json!({
        "kind": r.kind.name(),
        "folder": r.folder,
        "title": r.title,
        "artist": r.artist,
        "version": szn_model::version_id(r).to_hex(),
        "discs": r.discs.iter().map(|d| {
            let mut dv = json!({ "n": d.n, "tracks": d.tracks.iter().map(track_json).collect::<Vec<_>>() });
            if let Some(cd) = &d.cd {
                dv["cd"] = json!({
                    "toc": cd.toc.iter().map(|t| json!({"n": t.n, "lba": t.lba, "audio": t.audio})).collect::<Vec<_>>(),
                    "leadout": cd.leadout,
                    "layout": match cd.layout { szn_model::DiscLayout::Tracks => "tracks", szn_model::DiscLayout::Image => "image" },
                    "software": cd.software, "drive": cd.drive, "read_offset": cd.read_offset, "gap_mode": cd.gap_mode,
                    "toc_id": szn_model::toc_id(&cd.toc, cd.leadout).map(|t| t.to_hex()),
                });
            }
            dv
        }).collect::<Vec<_>>(),
        "files": r.files.iter().map(file_json).collect::<Vec<_>>(),
    });
    let o = v.as_object_mut().expect("object");
    if let Some(c) = &r.container {
        o.insert("container".into(), json!({ "zip": c.zip, "root": c.root }));
    }
    opt(o, "title_latin", r.title_latin.as_ref());
    opt(o, "artist_latin", r.artist_latin.as_ref());
    opt(o, "catalog", r.catalog.as_ref());
    opt(o, "event", r.event.as_ref());
    opt(o, "label", r.label.as_ref());
    opt(o, "date", r.date.as_ref());
    opt(o, "claimed_ripper", r.claimed_ripper.as_ref());
    opt(o, "comment", r.comment.as_ref());
    if let Some(ids) = &r.ids {
        o.insert(
            "ids".into(),
            json!({ "mb_release": ids.mb_release, "mb_release_group": ids.mb_release_group, "vgmdb": ids.vgmdb }),
        );
    }
    if let Some(d) = &r.digital {
        o.insert("digital".into(), json!({ "store": d.store, "url": d.url, "as_downloaded": d.as_downloaded }));
    }
    if let Some(s) = &r.supersedes {
        o.insert("supersedes".into(), json!(s.to_hex()));
    }
    v
}

/// A tags snapshot: per audio file, its vendor string and comments (lossy UTF-8) and picture blobs.
pub fn tags_json(t: &TagsSnapshot) -> Value {
    json!(t.files.iter().map(|f| json!({
        "path": f.path, "disc": f.disc, "n": f.n,
        "vendor": String::from_utf8_lossy(&f.vendor),
        "comments": f.comments.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>(),
        "pictures": f.pictures.iter().map(|p| json!({
            "type": p.picture_type, "mime": p.mime, "width": p.width, "height": p.height, "blob": p.blob.to_hex(),
        })).collect::<Vec<_>>(),
        "cuesheet": f.cuesheet.is_some(),
    })).collect::<Vec<_>>())
}

/// A peer ID given as bytes (a `peer` entry's), as text; hex when it does not decode.
pub fn libp2p_peer_text(b: &[u8]) -> String {
    libp2p::PeerId::from_bytes(b).map(|p| p.to_string()).unwrap_or_else(|_| hex::encode(b))
}

/// A multiaddr given as bytes, as text; hex when it does not decode.
pub fn addr_text(b: &[u8]) -> String {
    libp2p::Multiaddr::try_from(b.to_vec()).map(|a| a.to_string()).unwrap_or_else(|_| hex::encode(b))
}

/// An entry's body.
pub fn body_json(b: &EntryBody) -> Value {
    match b {
        EntryBody::Device(d) => {
            json!({ "key": device_text(&d.key), "fp": fingerprint(&d.key, KeyRole::Device), "label": d.label })
        }
        EntryBody::Revoke(r) => json!({
            "key": device_text(&r.key),
            "keep": r.keep.as_ref().map(|k| k.iter().map(|e| e.to_hex()).collect::<Vec<_>>()),
            "keep_blob": r.keep_blob.map(|b| b.to_hex()),
        }),
        EntryBody::Profile(p) => json!({ "name": p.name, "about": p.about, "avatar": p.avatar.map(|a| a.to_hex()) }),
        EntryBody::Release(r) => release_json(r),
        EntryBody::Trust(t) => json!({ "key": root_text(&t.key), "note": t.note }),
        EntryBody::Untrust(k) | EntryBody::Unblock(k) => json!({ "key": root_text(&k.key) }),
        EntryBody::Block(b) => json!({ "key": root_text(&b.key), "reason": b.reason }),
        EntryBody::Note(n) => note_json(n),
        EntryBody::Retract(r) => json!({ "entry": r.entry.to_hex() }),
        EntryBody::Group(c) => json!({ "name": c.name }),
        EntryBody::Member(m) => json!({ "key": root_text(&m.key), "name": m.name }),
        EntryBody::Unmember(k) => json!({ "key": root_text(&k.key) }),
        EntryBody::Peer(p) => json!({
            "peer": libp2p_peer_text(&p.peer),
            "addrs": p.addrs.iter().map(|a| addr_text(a)).collect::<Vec<_>>(),
            "name": p.name,
        }),
        EntryBody::Uninterpreted { type_name } => json!({ "type": type_name }),
    }
}

/// An entry with its ID, author (and class), signer, ts, type and body.
pub fn entry_json(id: &EntryId, e: &Entry, trust: Option<&TrustSets>) -> Value {
    json!({
        "id": id.to_hex(),
        "type": szn_model::validity::type_name(e),
        "author": author_json(&e.author, trust, None),
        "signer": if e.signer == e.author { root_text(&e.signer) } else { device_text(&e.signer) },
        "ts": e.ts,
        "body": body_json(&e.body),
    })
}
